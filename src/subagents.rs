use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Context, prelude::*};

use crate::agents::AgentKind;
use crate::claude::Subagent;
use crate::session::{Activity, Link, Session};
use crate::store::Store;
use crate::transcript::Format;

const TITLE: usize = 60;

pub fn working(count: usize) -> String {
    match count {
        0 => "working".into(),
        1 => "working, 1 subagent".into(),
        _ => format!("working, {count} subagents"),
    }
}

pub fn format(kind: AgentKind) -> Format {
    match kind {
        AgentKind::Codex => Format::Codex,
        AgentKind::Agy => Format::Antigravity,
        _ => Format::Claude,
    }
}

pub fn codex_children(dir: &Path, ids: &[String]) -> Vec<Subagent> {
    if ids.is_empty() {
        return Vec::new();
    }
    let files = crate::history::codex_files(dir);
    ids.iter()
        .filter_map(|id| {
            let path = files
                .iter()
                .map(|(path, _)| path)
                .find(|path| path.file_stem().is_some_and(|stem| stem.to_string_lossy().ends_with(id.as_str())))?;
            if codex_finished(path) {
                return None;
            }
            Some(Subagent {
                id: id.clone(),
                description: codex_task(path).or_else(|| codex_title(path)).unwrap_or_else(|| "agent".into()),
                kind: "codex".into(),
                latest: None,
                path: path.clone(),
                waiting: false,
            })
        })
        .collect()
}

pub fn antigravity_children(transcript: &Path, shown: Option<usize>) -> Vec<Subagent> {
    let running: Vec<crate::messages::Task> = crate::messages::read(transcript, Format::Antigravity)
        .into_iter()
        .filter_map(|message| message.task)
        .filter(|task| task.kind == crate::messages::TaskKind::Agent && task.status.is_none())
        .collect();
    let hidden = running.len().saturating_sub(shown.unwrap_or(running.len()));
    running
        .into_iter()
        .skip(hidden)
        .map(|task| Subagent {
            latest: crate::messages::read(&task.output, Format::Antigravity)
                .into_iter()
                .rev()
                .find_map(|message| message.call.map(|call| format!("{} {}", call.name, call.detail))),
            id: task.id,
            description: task.label,
            kind: "agy".into(),
            path: task.output,
            waiting: false,
        })
        .collect()
}

fn codex_finished(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let size = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(size.saturating_sub(65536))).is_err() || file.read_to_end(&mut bytes).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);
    let kind = |line: &str| -> Option<bool> {
        let json: serde_json::Value = serde_json::from_str(line).ok()?;
        if json["type"] != "event_msg" {
            return None;
        }
        match json["payload"]["type"].as_str()? {
            "task_started" | "turn_started" => Some(false),
            "task_complete" | "turn_complete" | "turn_aborted" => Some(true),
            _ => None,
        }
    };
    text.lines().rev().find_map(kind).unwrap_or(false)
}

fn codex_task(path: &Path) -> Option<String> {
    use std::io::{BufRead, BufReader};
    let mut line = String::new();
    BufReader::new(std::fs::File::open(path).ok()?).read_line(&mut line).ok()?;
    let json: serde_json::Value = serde_json::from_str(&line).ok()?;
    let task = json["payload"]["agent_path"].as_str()?.rsplit('/').next()?;
    first_line(task)
}

fn codex_title(path: &Path) -> Option<String> {
    use std::io::{BufRead, BufReader};
    let file = std::fs::File::open(path).ok()?;
    BufReader::new(file).lines().map_while(Result::ok).take(200).find_map(|line| {
        let json: serde_json::Value = serde_json::from_str(&line).ok()?;
        let payload = &json["payload"];
        let text = match payload["type"].as_str()? {
            "message" if payload["role"] == "user" => crate::messages::text_of(&payload["content"]),
            "item_completed" if payload["item"]["type"] == "UserMessage" => {
                crate::messages::text_of(&payload["item"]["content"])
            }
            "user_message" => payload["message"].as_str()?.to_string(),
            _ => return None,
        };
        first_line(&crate::messages::codex_user_text(&text)?)
    })
}

pub fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with('<'))?;
    Some(match line.char_indices().nth(TITLE) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    })
}

pub fn mention(description: &str, id: &str, text: &str) -> String {
    format!("To your subagent \"{description}\" ({id}): {text}")
}

#[derive(Debug, PartialEq)]
pub enum Fate {
    Finish,
    Remove,
}

pub struct Known {
    pub id: String,
    pub selected: bool,
    pub running: bool,
    pub parent_alive: bool,
}

pub fn settle(alive: &HashSet<String>, known: &[Known]) -> Vec<(String, Fate)> {
    known
        .iter()
        .filter_map(|tab| {
            if !tab.parent_alive {
                Some((tab.id.clone(), Fate::Remove))
            } else if alive.contains(&tab.id) {
                None
            } else if !tab.selected {
                Some((tab.id.clone(), Fate::Remove))
            } else if tab.running {
                Some((tab.id.clone(), Fate::Finish))
            } else {
                None
            }
        })
        .collect()
}

pub fn place(tabs: &mut Vec<String>, parent: &str, siblings: &HashSet<String>, id: &str) -> bool {
    let Some(mut index) = tabs.iter().position(|tab| tab == parent) else { return false };
    index += 1;
    while tabs.get(index).is_some_and(|tab| siblings.contains(tab)) {
        index += 1;
    }
    tabs.insert(index, id.to_string());
    true
}

pub fn parents(store: &Store, ids: &[String], cx: &gpui::App) -> HashMap<String, String> {
    ids.iter()
        .filter_map(|id| {
            let session = store.sessions.get(id)?.read(cx);
            Some((id.clone(), session.subagent.as_ref()?.parent.clone()))
        })
        .collect()
}

pub fn nest(ids: &[String], parents: &HashMap<String, String>) -> Vec<(String, usize)> {
    let mut rows = Vec::with_capacity(ids.len());
    let mut seen = HashSet::new();
    for id in ids.iter().filter(|id| parents.get(*id).is_none_or(|parent| !ids.contains(parent))) {
        visit(id, 0, ids, parents, &mut seen, &mut rows);
    }
    for id in ids {
        visit(id, 0, ids, parents, &mut seen, &mut rows);
    }
    rows
}

fn visit(
    id: &String,
    depth: usize,
    ids: &[String],
    parents: &HashMap<String, String>,
    seen: &mut HashSet<String>,
    rows: &mut Vec<(String, usize)>,
) {
    if !seen.insert(id.clone()) {
        return;
    }
    rows.push((id.clone(), depth));
    for child in ids.iter().filter(|child| parents.get(*child) == Some(id)) {
        visit(child, depth + 1, ids, parents, seen, rows);
    }
}

pub fn family(ids: &[String], parents: &HashMap<String, String>, id: &str) -> Vec<String> {
    let rows = nest(ids, parents);
    let Some(start) = rows.iter().position(|(tab, _)| tab == id) else { return vec![id.to_string()] };
    let depth = rows[start].1;
    rows[start..]
        .iter()
        .enumerate()
        .take_while(|(index, (_, d))| *index == 0 || *d > depth)
        .map(|(_, (tab, _))| tab.clone())
        .collect()
}

pub fn root(ids: &[String], parents: &HashMap<String, String>, id: &str) -> String {
    let mut id = id;
    for _ in 0..ids.len() {
        let Some(parent) = parents.get(id).filter(|parent| ids.contains(parent)) else { break };
        id = parent;
    }
    id.to_string()
}

impl Store {
    pub fn subagent_link(&self, id: &str, cx: &gpui::App) -> Option<(String, Link, String)> {
        let session = self.sessions.get(id)?.read(cx);
        let link = session.subagent.clone()?;
        Some((link.parent.clone(), link, session.display_title()))
    }

    pub fn tell_parent(&mut self, id: &str, text: &str, cx: &mut Context<Self>) -> Option<String> {
        let (parent, link, description) = self.subagent_link(id, cx)?;
        let parent_session = self.sessions.get(&parent)?.clone();
        let text = mention(&description, &link.id, text);
        parent_session.update(cx, |session, cx| {
            let text = session.with_reactions(&text, cx);
            session.type_message(&text, cx)
        });
        Some(parent)
    }

    pub fn stop_subagent(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((parent, link, description)) = self.subagent_link(id, cx) else { return };
        let Some(parent) = self.sessions.get(&parent).cloned() else { return };
        let task = crate::messages::Task {
            id: link.id,
            kind: crate::messages::TaskKind::Agent,
            label: description,
            detail: String::new(),
            output: link.path,
            status: None,
            at: None,
            owner: None,
        };
        parent.update(cx, |session, cx| session.stop_task(task, cx));
    }

    pub fn without_subagent(&self, id: &str, cx: &gpui::App) -> String {
        match self.sessions.get(id).and_then(|session| session.read(cx).subagent.as_ref()) {
            Some(link) => link.parent.clone(),
            None => id.to_string(),
        }
    }

    pub fn dismiss_subagent(&mut self, id: &str) {
        self.subagent_closed.insert(id.to_string());
    }

    pub fn poll_subagents(&mut self, cx: &mut Context<Self>) {
        self.sync_subagents(cx);
        let reads: Vec<(String, PathBuf, Format, Option<u64>)> = self
            .sessions
            .values()
            .filter_map(|entity| {
                let session = entity.read(cx);
                let link = session.subagent.as_ref()?;
                Some((session.id.clone(), link.path.clone(), format(link.kind), session.chat.length))
            })
            .collect();
        if reads.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let results: Vec<(String, u64, Vec<crate::messages::Message>)> = cx
                .background_executor()
                .spawn(async move {
                    reads
                        .into_iter()
                        .filter_map(|(id, path, format, known)| {
                            let length = std::fs::metadata(&path).ok()?.len();
                            (Some(length) != known).then(|| (id, length, crate::messages::read(&path, format)))
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                for (id, length, messages) in results {
                    let Some(entity) = store.sessions.get(&id).cloned() else { continue };
                    entity.update(cx, |session, cx| {
                        session.chat.update(length, messages);
                        session.scan_links(cx);
                        cx.notify();
                    });
                }
            });
        })
        .detach();
    }

    fn sync_subagents(&mut self, cx: &mut Context<Self>) {
        let mut live: Vec<(String, Subagent, AgentKind)> = Vec::new();
        for entity in self.sessions.values() {
            let session = entity.read(cx);
            if session.subagent.is_some() || session.remote.is_some() {
                continue;
            }
            let Some(kind) = session.running_agent.as_deref().and_then(AgentKind::from_executable) else { continue };
            for subagent in &session.subagents {
                live.push((session.id.clone(), subagent.clone(), kind));
            }
        }
        let alive: HashSet<String> = live.iter().map(|(_, subagent, _)| subagent.id.clone()).collect();
        let mut created = false;
        for (parent, subagent, kind) in live {
            if self.subagent_closed.contains(&subagent.id) {
                continue;
            }
            if let Some(entity) = self.sessions.get(&subagent.id).cloned() {
                entity.update(cx, |session, cx| {
                    if session.exit.is_some() || session.activity != Activity::Working {
                        session.exit = None;
                        session.activity = Activity::Working;
                        cx.notify();
                    }
                });
                continue;
            }
            let Some(parent_entity) = self.sessions.get(&parent).cloned() else { continue };
            let inherited = parent_entity.read(cx).inheritance();
            let link = Link { parent: parent.clone(), id: subagent.id.clone(), path: subagent.path.clone(), kind };
            let entity = Session::for_subagent(inherited, link, &subagent.description, cx);
            self.sessions.insert(subagent.id.clone(), entity);
            self.place_subagent(&parent, &subagent.id, cx);
            created = true;
        }
        self.subagent_closed.retain(|id| alive.contains(id));
        let selected: Vec<String> =
            self.every_workspace().filter_map(|workspace| workspace.selected_tab().map(String::from)).collect();
        let mut known = Vec::new();
        for entity in self.sessions.values() {
            let session = entity.read(cx);
            let Some(link) = session.subagent.as_ref().filter(|_| session.remote.is_none()) else { continue };
            known.push(Known {
                id: session.id.clone(),
                selected: selected.contains(&session.id),
                running: session.exit.is_none(),
                parent_alive: self.sessions.contains_key(&link.parent),
            });
        }
        for (id, fate) in settle(&alive, &known) {
            match fate {
                Fate::Finish => {
                    if let Some(entity) = self.sessions.get(&id).cloned() {
                        entity.update(cx, |session, cx| {
                            session.exit = Some(Some(0));
                            session.activity = Activity::Idle;
                            cx.notify();
                        });
                    }
                }
                Fate::Remove => self.remove_tab(&id, cx),
            }
        }
        if created {
            self.changed(cx);
        }
    }

    fn place_subagent(&mut self, parent: &str, id: &str, cx: &Context<Self>) {
        let siblings: HashSet<String> = children(self, parent, cx).into_iter().collect();
        for workspace in self.workspaces.iter_mut() {
            let Some(project) = workspace.project_of_mut(parent) else { continue };
            if place(&mut project.tabs, parent, &siblings, id) {
                return;
            }
        }
    }
}

pub fn header(session: &Session, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> Option<gpui::AnyElement> {
    use gpui::{
        InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
        div, px,
    };
    let link = session.subagent.as_ref()?;
    let parent_title = crate::store::store(cx)
        .read(cx)
        .session(&link.parent)
        .map(|parent| parent.read(cx).display_title())
        .unwrap_or_default();
    let (parent, id) = (link.parent.clone(), session.id.clone());
    let running = session.is_running();
    let reached = session.remote.as_ref().is_none_or(|remote| {
        let protocol = crate::uplink::uplink(cx).map_or(0, |uplink| uplink.read(cx).protocol(&remote.key));
        remote.control && protocol >= crate::uplink::protocol::STOP_SUBAGENT_PROTOCOL
    });
    let stoppable = running && reached && matches!(link.kind, AgentKind::Claude | AgentKind::Agy);
    let (open_id, stop_id) = (id.clone(), id.clone());
    Some(
        div()
            .flex_none()
            .flex()
            .gap(px(12.0))
            .px(crate::chat::EDGE)
            .py(px(2.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .id(SharedString::from(format!("subagent-parent-{open_id}")))
                    .flex_none()
                    .text_color(theme.muted)
                    .hover(|style| style.text_color(theme.accent))
                    .child(format!("{} subagent of {parent_title}", nucli_core::icons::REPLY))
                    .tooltip(crate::ui::tooltip("Open the parent agent"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let parent = parent.clone();
                        cx.defer(move |cx| crate::store::store(cx).update(cx, |store, cx| store.show_tab(&parent, cx)));
                    })),
            )
            .child(div().flex_1().text_color(theme.faint).map(|this| match running {
                true => this.child(crate::ui::loading("subagent-running", "Running", theme)),
                false => this.child("finished"),
            }))
            .when(stoppable, |this| {
                this.child(
                    div()
                        .id(SharedString::from(format!("subagent-stop-{stop_id}")))
                        .flex_none()
                        .text_color(theme.faint)
                        .hover(|style| style.text_color(theme.red))
                        .child(format!("{} stop", nucli_core::icons::STOP))
                        .tooltip(crate::ui::tooltip("Stop the subagent"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let id = stop_id.clone();
                            cx.defer(move |cx| stop(&id, cx));
                        })),
                )
            })
            .into_any_element(),
    )
}

fn stop(id: &str, cx: &mut gpui::App) {
    let store = crate::store::store(cx);
    if !crate::uplink::is_mirror(id) {
        return store.update(cx, |store, cx| store.stop_subagent(id, cx));
    }
    let shown = store.read(cx).shower_of(id).map(|workspace| workspace.id.clone()).unwrap_or_default();
    crate::uplink::remote_actions::tab_action(&shown, id, crate::uplink::protocol::TabAction::StopSubagent, cx);
}

pub fn children(store: &Store, parent: &str, cx: &gpui::App) -> Vec<String> {
    store
        .sessions
        .iter()
        .filter(|(_, entity)| entity.read(cx).subagent.as_ref().is_some_and(|link| link.parent == parent))
        .map(|(id, _)| id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn tab(id: &str, selected: bool, running: bool, parent_alive: bool) -> Known {
        Known { id: id.into(), selected, running, parent_alive }
    }

    #[test]
    fn places_new_tabs_after_the_parent_and_its_earlier_subagents() {
        let mut tabs: Vec<String> = ["a", "p", "z"].iter().map(|id| id.to_string()).collect();
        let mut siblings = HashSet::new();
        for id in ["s1", "s2", "s3"] {
            assert!(place(&mut tabs, "p", &siblings, id));
            siblings.insert(id.to_string());
        }
        assert_eq!(tabs, ["a", "p", "s1", "s2", "s3", "z"]);
        assert!(!place(&mut tabs, "missing", &siblings, "s4"));
    }

    fn nested(tabs: &[&str], links: &[(&str, &str)]) -> Vec<(String, usize)> {
        let ids: Vec<String> = tabs.iter().map(|id| id.to_string()).collect();
        let parents = links.iter().map(|(child, parent)| (child.to_string(), parent.to_string())).collect();
        nest(&ids, &parents)
    }

    fn rows(pairs: &[(&str, usize)]) -> Vec<(String, usize)> {
        pairs.iter().map(|(id, depth)| (id.to_string(), *depth)).collect()
    }

    #[test]
    fn a_parent_is_followed_by_its_subagents() {
        let order = nested(&["p", "s1", "s2"], &[("s1", "p"), ("s2", "p")]);
        assert_eq!(order, rows(&[("p", 0), ("s1", 1), ("s2", 1)]));
    }

    #[test]
    fn two_parents_keep_their_own_subagents() {
        let order = nested(&["a", "b", "b1", "a1"], &[("a1", "a"), ("b1", "b")]);
        assert_eq!(order, rows(&[("a", 0), ("a1", 1), ("b", 0), ("b1", 1)]));
    }

    #[test]
    fn a_subagent_without_its_parent_is_a_plain_row() {
        let order = nested(&["x", "s1", "y"], &[("s1", "gone")]);
        assert_eq!(order, rows(&[("x", 0), ("s1", 0), ("y", 0)]));
    }

    #[test]
    fn a_subagent_of_a_subagent_goes_one_step_deeper() {
        let order = nested(&["p", "s1", "s2", "s3"], &[("s1", "p"), ("s2", "s1"), ("s3", "p")]);
        assert_eq!(order, rows(&[("p", 0), ("s1", 1), ("s2", 2), ("s3", 1)]));
    }

    #[test]
    fn a_loop_of_parents_still_lists_every_tab_once() {
        let order = nested(&["a", "b"], &[("a", "b"), ("b", "a")]);
        assert_eq!(order, rows(&[("a", 0), ("b", 1)]));
    }

    #[test]
    fn a_family_is_the_tab_and_everything_below_it() {
        let ids: Vec<String> = ["p", "s1", "s2", "q"].iter().map(|id| id.to_string()).collect();
        let parents: HashMap<String, String> =
            [("s1", "p"), ("s2", "s1")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(family(&ids, &parents, "p"), ["p", "s1", "s2"]);
        assert_eq!(family(&ids, &parents, "s1"), ["s1", "s2"]);
        assert_eq!(family(&ids, &parents, "q"), ["q"]);
        assert_eq!(family(&ids, &parents, "unknown"), ["unknown"]);
        assert_eq!(root(&ids, &parents, "s2"), "p");
        assert_eq!(root(&ids, &parents, "q"), "q");
    }

    #[test]
    fn twelve_subagents_keep_their_start_order() {
        let mut tabs: Vec<String> = vec!["p".into(), "other".into()];
        let mut siblings = HashSet::new();
        let ids: Vec<String> = (0..12).map(|index| format!("s{index}")).collect();
        for id in &ids {
            place(&mut tabs, "p", &siblings, id);
            siblings.insert(id.clone());
        }
        let mut expected = vec!["p".to_string()];
        expected.extend(ids);
        expected.push("other".into());
        assert_eq!(tabs, expected);
    }

    #[test]
    fn a_finished_subagent_leaves_unless_it_is_shown() {
        let known = [tab("s1", false, true, true), tab("s2", true, true, true), tab("s3", false, true, true)];
        let fates = settle(&set(&["s3"]), &known);
        assert_eq!(fates, [("s1".to_string(), Fate::Remove), ("s2".to_string(), Fate::Finish)]);
    }

    #[test]
    fn a_finished_subagent_that_was_shown_leaves_once_another_tab_is_selected() {
        let shown = [tab("s1", true, false, true)];
        assert!(settle(&set(&[]), &shown).is_empty());
        let left = [tab("s1", false, false, true)];
        assert_eq!(settle(&set(&[]), &left), [("s1".to_string(), Fate::Remove)]);
    }

    #[test]
    fn a_running_or_continued_subagent_stays() {
        let known = [tab("s1", false, true, true), tab("s2", true, true, true), tab("s3", false, false, true)];
        assert_eq!(settle(&set(&["s1", "s2", "s3"]), &known), []);
    }

    #[test]
    fn closing_the_parent_removes_every_subagent() {
        let known = [tab("s1", true, true, false), tab("s2", false, false, false), tab("s3", true, true, true)];
        let fates = settle(&set(&["s1", "s3"]), &known);
        assert_eq!(fates, [("s1".to_string(), Fate::Remove), ("s2".to_string(), Fate::Remove)]);
    }

    #[test]
    fn titles_are_the_first_plain_line() {
        assert_eq!(first_line("\n<context>\n  Fix the parser \nmore"), Some("Fix the parser".into()));
        assert_eq!(first_line("   \n"), None);
        let long = "x".repeat(100);
        assert_eq!(first_line(&long).map(|title| title.chars().count()), Some(TITLE + 1));
    }

    #[test]
    fn a_message_to_a_subagent_names_it() {
        assert_eq!(mention("Check module", "a1", "use sqlite"), "To your subagent \"Check module\" (a1): use sqlite");
    }

    #[test]
    fn a_codex_child_is_named_by_its_task() {
        let path = std::env::temp_dir().join(format!("nucli-codex-task-{}.jsonl", std::process::id()));
        std::fs::write(&path, "{\"type\":\"session_meta\",\"payload\":{\"agent_path\":\"/root/list_files\"}}\n")
            .unwrap();
        assert_eq!(codex_task(&path).as_deref(), Some("list_files"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reads_codex_children_by_their_agent_id() {
        let home = std::env::temp_dir().join(format!("nucli-subagents-codex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let day = home.join("sessions/2026/01/02");
        std::fs::create_dir_all(&day).unwrap();
        let line = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Review the sample parser"}]}}"#;
        std::fs::write(day.join("rollout-2026-01-02T03-04-05-child-one.jsonl"), format!("{line}\n")).unwrap();
        std::fs::write(day.join("rollout-2026-01-02T03-04-06-other.jsonl"), format!("{line}\n")).unwrap();
        let found = codex_children(&home, &["child-one".into(), "missing".into()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "child-one");
        assert_eq!(found[0].description, "Review the sample parser");
        assert_eq!(found[0].kind, "codex");
        assert!(found[0].path.ends_with("rollout-2026-01-02T03-04-05-child-one.jsonl"));
        assert!(codex_children(&home, &[]).is_empty());
        let event = |kind: &str| format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"{kind}\"}}}}\n");
        let child = day.join("rollout-2026-01-02T03-04-05-child-one.jsonl");
        let ids = ["child-one".to_string()];
        std::fs::write(&child, format!("{line}\n{}", event("task_started"))).unwrap();
        assert_eq!(codex_children(&home, &ids).len(), 1);
        std::fs::write(&child, format!("{line}\n{}{}", event("task_started"), event("task_complete"))).unwrap();
        assert!(codex_children(&home, &ids).is_empty());
        std::fs::write(&child, format!("{line}\n{}{}", event("task_started"), event("turn_aborted"))).unwrap();
        assert!(codex_children(&home, &ids).is_empty());
        std::fs::write(
            &child,
            format!("{line}\n{}{}{}", event("task_started"), event("task_complete"), event("task_started")),
        )
        .unwrap();
        assert_eq!(codex_children(&home, &ids).len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_child_titles_use_the_task_after_injected_instructions() {
        let root = std::env::temp_dir().join(format!("nucli-subagent-title-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("child.jsonl");
        let instructions = r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /work\nUse the project conventions."}]}}"##;
        let environment = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>\nLocal project\n</environment_context>"}]}}"#;
        let modern = r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":"Review the modern parser"}]}}}"#;
        let legacy = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Review the legacy parser"}]}}"#;
        for (record, expected) in [(modern, "Review the modern parser"), (legacy, "Review the legacy parser")] {
            std::fs::write(&path, format!("{instructions}\n{environment}\n{record}\n")).unwrap();
            assert_eq!(codex_title(&path).as_deref(), Some(expected));
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
