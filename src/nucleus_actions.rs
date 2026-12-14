use gpui::{App, AppContext, Context, Window};

use crate::control::{escape, short};
use crate::menu;
use crate::note_text::{DONE, Edit, Pick, about, linked, plain, target};
use crate::palette::{self, Palette};
use crate::persist::{Check, Note};
use crate::session::Activity;
use crate::store::{self, Workspace};
use crate::window::WorkspaceView;
use crate::{icons, nucleus, ui};

const GROUPS: [&str; 3] = ["Working", "Has Blockers", "To Do"];

pub fn added(item: &str, group: Option<&str>, note: &str) -> String {
    match group {
        Some(group) => format!("[nucli] the user added {} under {group}.", about(item, note)),
        None => format!("[nucli] the user added {}.", about(item, note)),
    }
}

pub fn moved(item: &str, group: &str, note: &str) -> String {
    format!("[nucli] the user moved {} to {group}.", about(item, note))
}

pub fn removed(item: &str, note: &str) -> String {
    format!("[nucli] the user removed {}.", about(item, note))
}

pub fn started(item: &str, note: &str, reply: &str) -> String {
    format!("[nucli] the user started an agent for {}: {reply}", about(item, note))
}

pub fn sent(tab: &str, title: &str, text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    let line = match line.char_indices().nth(160) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    };
    format!("[nucli] the user sent tab {} ({title}): {line}", short(tab))
}

pub fn closed(tab: &str, title: &str, reply: &str) -> String {
    format!("[nucli] the user closed tab {} ({title}): {reply}", short(tab))
}

pub fn landed(tab: &str, title: &str, reply: &str) -> String {
    format!("[nucli] the user landed tab {} ({title}): {reply}", short(tab))
}

pub fn assigned(idea: &str, tab: &str, title: &str) -> String {
    format!("[nucli] the user assigned the idea {idea} to tab {} ({title}).", short(tab))
}

pub fn started_id(reply: &str) -> Option<&str> {
    reply.strip_prefix("Started ")?.split_whitespace().next()
}

pub fn default_group(text: &str) -> Option<&'static str> {
    let grouped = crate::note_text::outline(text).iter().any(|group| group.title.is_some_and(|title| title != DONE));
    grouped.then_some("To Do")
}

fn run(
    workspace: &str,
    args: Vec<String>,
    cx: &mut App,
    then: impl FnOnce(String, &mut App) -> Option<String> + 'static,
) {
    let task = crate::control::user(workspace, args, cx);
    let workspace = workspace.to_string();
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| match result {
            Ok(reply) => {
                if let Some(line) = then(reply, cx) {
                    store::store(cx).update(cx, |store, cx| store.tell_nucleus(&workspace, line, cx));
                }
            }
            Err(error) => crate::actions::alert(&workspace, "Not done", error, cx),
        })
    })
    .detach();
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

pub fn add_item(workspace: &str, note: &str, item: String, group: Option<String>, cx: &mut App) {
    if item.trim().is_empty() {
        return;
    }
    let mut args = strings(&["note", note, "--add", item.trim()]);
    args.extend(group.iter().flat_map(|group| ["--group".to_string(), group.clone()]));
    let note = note.to_string();
    run(workspace, args, cx, move |_, _| Some(added(item.trim(), group.as_deref(), &note)));
}

fn move_item(workspace: &str, note: &str, item: &str, group: &str, cx: &mut App) {
    let args = strings(&["note", note, "--move", item, "--group", group]);
    let (note, item, group) = (note.to_string(), item.to_string(), group.to_string());
    run(workspace, args, cx, move |_, _| Some(moved(&item, &group, &note)));
}

fn remove_item(workspace: &str, note: &str, item: &str, cx: &mut App) {
    let args = strings(&["note", note, "--remove", item]);
    let (note, item) = (note.to_string(), item.to_string());
    run(workspace, args, cx, move |_, _| Some(removed(&item, &note)));
}

pub fn prompt_item(
    view: &mut WorkspaceView,
    note: String,
    group: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let title = match &group {
        Some(group) => format!("new item under {group}"),
        None => "new item".to_string(),
    };
    crate::actions::prompt(view, &title, "", window, cx, move |text, view, _, cx| {
        add_item(&view.workspace, &note, text, group.clone(), cx)
    });
}

fn title_of(tab: &str, cx: &App) -> String {
    store::store(cx).read(cx).session(tab).map(|session| session.read(cx).display_title()).unwrap_or_default()
}

fn send(workspace: &str, tab: &str, text: String, cx: &mut App) {
    if text.trim().is_empty() {
        return;
    }
    let title = title_of(tab, cx);
    let tab = tab.to_string();
    run(workspace, vec!["send".into(), tab.clone(), text.clone()], cx, move |_, _| Some(sent(&tab, &title, &text)));
}

fn close(workspace: &str, tab: &str, cx: &mut App) {
    let title = title_of(tab, cx);
    let tab = tab.to_string();
    run(workspace, vec!["close".into(), tab.clone()], cx, move |reply, _| Some(closed(&tab, &title, &reply)));
}

fn land(workspace: &str, tab: &str, cx: &mut App) {
    let title = title_of(tab, cx);
    let tab = tab.to_string();
    run(workspace, vec!["land".into(), tab.clone()], cx, move |reply, _| Some(landed(&tab, &title, &reply)));
}

fn assign(workspace: &str, tab: &str, idea: String, note: Option<String>, cx: &mut App) {
    if idea.trim().is_empty() {
        return;
    }
    let title = title_of(tab, cx);
    let mut args = vec!["idea".into(), "assign".into(), idea.trim().to_string(), tab.to_string()];
    args.extend(note);
    let tab = tab.to_string();
    run(workspace, args, cx, move |_, _| Some(assigned(idea.trim(), &tab, &title)));
}

fn start(workspace: &str, note: &str, item: &str, project: String, profile: String, cx: &mut App) {
    let prompt = plain(linked(item).0).to_string();
    let args = vec!["new".into(), profile, "-p".into(), project, prompt.clone()];
    let (workspace, note, item) = (workspace.to_string(), note.to_string(), item.to_string());
    run(&workspace.clone(), args, cx, move |reply, cx| {
        let id = started_id(&reply)?.to_string();
        let entity = store::store(cx)
            .read(cx)
            .workspace(&workspace)
            .into_iter()
            .flat_map(|state| state.all_projects().flat_map(|project| project.tabs.clone()))
            .find(|tab| tab.starts_with(&id))
            .and_then(|tab| store::store(cx).read(cx).session(&tab).cloned());
        if let Some(entity) = entity {
            entity.update(cx, |session, _| session.supervised = true);
        }
        let text = store::store(cx)
            .read(cx)
            .workspace(&workspace)
            .and_then(|state| state.nucleus.notes.iter().find(|known| known.name == note))
            .map(|known| known.text.clone())
            .unwrap_or_default();
        if let Ok(text) = crate::note_text::edit(&text, &Edit::Link(item.clone(), id.clone())) {
            run(&workspace, strings(&["note", &note, &escape(&text)]), cx, |_, _| None);
        }
        run(&workspace, strings(&["note", &id, "--tab", &id, "--title", &prompt]), cx, |_, _| None);
        Some(started(&item, &note, &reply))
    });
}

fn pick_start(
    view: &mut WorkspaceView,
    note: String,
    item: String,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(state) = view.state(cx) else { return };
    let theme = ui::theme(cx);
    let items: Vec<palette::Item> = state
        .all_projects()
        .filter(|project| !project.is_scratch())
        .map(|project| {
            let (path, note, item) = (project.path.to_string_lossy().to_string(), note.clone(), item.clone());
            palette::Item::new(project.display_name(), move |view, window, cx| {
                pick_profile(view, note.clone(), item.clone(), path.clone(), window, cx)
            })
            .glyph(icons::FOLDER, Some(theme.accent))
            .detail(crate::paths::display(&project.path))
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("start an agent", "in which project?", items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn pick_profile(
    view: &mut WorkspaceView,
    note: String,
    item: String,
    project: String,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let default = crate::nucleus::agents_of(&view.workspace, cx).and_then(|agents| agents.default);
    let mut profiles = crate::nucleus::profiles(cx);
    profiles.sort_by_key(|profile| Some(&profile.name) != default.as_ref());
    let items: Vec<palette::Item> = profiles
        .into_iter()
        .map(|profile| {
            let (note, item, project) = (note.clone(), item.clone(), project.clone());
            let detail = if Some(&profile.name) == default.as_ref() { "default" } else { "" };
            palette::Item::new(profile.name.clone(), move |view, _, cx| {
                start(&view.workspace, &note, &item, project.clone(), profile.name.clone(), cx)
            })
            .glyph(icons::AGENT, None)
            .detail(detail)
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("start an agent", "which agent?", items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn pick_idea(
    view: &mut WorkspaceView,
    tab: String,
    note: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let ideas: Vec<String> = store::store(cx)
        .read(cx)
        .workspace(&view.workspace)
        .map(|state| state.nucleus.ideas.iter().map(|idea| idea.id.clone()).collect())
        .unwrap_or_default();
    let fresh = (tab.clone(), note.clone());
    let mut items: Vec<palette::Item> = ideas
        .into_iter()
        .map(|idea| {
            let (tab, note) = (tab.clone(), note.clone());
            palette::Item::new(idea.clone(), move |view, _, cx| {
                assign(&view.workspace, &tab, idea.clone(), note.clone(), cx)
            })
        })
        .collect();
    items.push(
        palette::Item::new("New Idea…", move |view, window, cx| {
            let (tab, note) = fresh.clone();
            crate::actions::prompt(view, "new idea id", "", window, cx, move |text, view, _, cx| {
                assign(&view.workspace, &tab, text, note.clone(), cx)
            });
        })
        .glyph(icons::ADD, None),
    );
    let palette = cx.new(|cx| Palette::new("assign an idea", "which idea?", items, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn linked_tab(state: &Workspace, item: &str, cx: &App) -> Option<String> {
    let store = store::store(cx).read(cx);
    crate::note_text::link_tab(state, item).filter(|tab| store.session(tab).is_some())
}

pub fn session_menu(view: &WorkspaceView, tab: &str, show: bool, cx: &App) -> Vec<menu::Item> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let note = state.nucleus.notes.iter().find(|note| note.tab.as_deref() == Some(tab));
    agent_menu(state, tab, note.map(|note| note.name.as_str()), show, cx)
}

pub fn agent_menu(state: &Workspace, tab: &str, note: Option<&str>, show: bool, cx: &App) -> Vec<menu::Item> {
    let Some(session) = store::store(cx).read(cx).session(tab).map(|session| session.read(cx)) else {
        return Vec::new();
    };
    let lands = session.worktree.is_some() && session.activity != Activity::Working;
    let mut items = Vec::new();
    let id = tab.to_string();
    if show {
        let watch = id.clone();
        items.push(menu::action("Show Agent", move |view, window, cx| {
            nucleus::show(view, window, cx);
            nucleus::watch(view, Some(watch.clone()), window, cx)
        }));
        let open = id.clone();
        items.push(menu::action("Open in Tabs", move |view, window, cx| {
            nucleus::show_direct(view, window, cx);
            view.select_tab(&open, window, cx)
        }));
    }
    items.push(menu::copy("Copy Tab ID", crate::uplink::plain_id(tab)));
    if state.host.is_some() || (session.kind != crate::session::Kind::Agent && session.running_agent.is_none()) {
        return items;
    }
    let message = id.clone();
    items.push(menu::action("Message Agent…", move |view, window, cx| {
        let tab = message.clone();
        let title = format!("message {}", title_of(&tab, cx));
        crate::actions::prompt(view, &title, "", window, cx, move |text, view, _, cx| {
            send(&view.workspace, &tab, text, cx)
        });
    }));
    let (idea, note) = (id.clone(), note.map(String::from));
    items.push(menu::action("Assign Idea…", move |view, window, cx| {
        pick_idea(view, idea.clone(), note.clone(), window, cx)
    }));
    if lands {
        let land_tab = id.clone();
        items.push(menu::action("Land Branch", move |view, _, cx| land(&view.workspace, &land_tab, cx)));
    }
    items.push(menu::action("Close Agent", move |view, _, cx| close(&view.workspace, &id, cx)));
    items
}

pub fn picks(open: bool, pending: bool) -> Vec<(Pick, &'static str)> {
    match (open, pending) {
        (true, true) => vec![(Pick::Withdraw, "Take Check Back")],
        (true, false) => vec![(Pick::Check, "Check"), (Pick::Close, "Close as Not Needed")],
        (false, _) => vec![(Pick::Reopen, "Reopen")],
    }
}

pub fn item_menu(
    state: &Workspace,
    note: &Note,
    group: Option<&str>,
    open: Option<bool>,
    key: &str,
    cx: &App,
) -> Vec<menu::Item> {
    let mut items = Vec::new();
    let name = note.name.clone();
    let local = state.host.is_none();
    let (text, link) = linked(key);
    let found = link.and_then(|link| target(&state.nucleus.notes, link));
    if let Some(found) = found {
        let shown = found.name.clone();
        items.push(menu::action("Open Note", move |view, window, cx| {
            nucleus::go_to_chat(view, window, cx);
            crate::nucleus_view::flash(view, shown.clone(), cx)
        }));
    }
    match linked_tab(state, key, cx) {
        Some(tab) => items.extend(agent_menu(state, &tab, None, true, cx)),
        None if local && open == Some(true) && found.is_none() => {
            let (note, item) = (name.clone(), key.to_string());
            items.push(menu::action("Start Agent…", move |view, window, cx| {
                pick_start(view, note.clone(), item.clone(), window, cx)
            }));
        }
        None => {}
    }
    if !items.is_empty() {
        items.push(menu::Item::Separator);
    }
    if let Some(open) = open {
        let pending = note.checks.get(key) == Some(&Check::Pending);
        for (pick, label) in picks(open, pending) {
            let (note, item) = (name.clone(), key.to_string());
            items.push(menu::action(label, move |view, _, cx| crate::note_text::picked(view, &note, &item, pick, cx)));
        }
        if local && open {
            for group in GROUPS.into_iter().filter(|known| Some(*known) != group) {
                let (note, item) = (name.clone(), key.to_string());
                items.push(menu::action(format!("Move to {group}"), move |view, _, cx| {
                    move_item(&view.workspace, &note, &item, group, cx)
                }));
            }
        }
        if local {
            let item = key.to_string();
            items.push(menu::action("Remove Item", move |view, _, cx| remove_item(&view.workspace, &name, &item, cx)));
        }
        items.push(menu::Item::Separator);
    }
    items.push(menu::copy("Copy Text", plain(text)));
    items
}

fn as_palette(
    title: &str,
    items: Vec<menu::Item>,
    window: &mut Window,
    view: &mut WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) {
    let rows: Vec<palette::Item> = items
        .into_iter()
        .filter_map(|item| match item {
            menu::Item::Action { label, run, .. } => {
                Some(palette::Item::new(label, move |view, window, cx| run(view, window, cx)))
            }
            _ => None,
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new(title, "what to do?", rows, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn item_actions(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx).filter(|state| state.host.is_none()) else { return };
    let theme = ui::theme(cx);
    let mut rows = Vec::new();
    for note in &state.nucleus.notes {
        let title = if note.title.is_empty() { note.name.clone() } else { note.title.clone() };
        for listed in crate::note_text::items(note) {
            let (name, key) = (note.name.clone(), listed.key.clone());
            let (glyph, color) = if listed.open { ("○", theme.muted) } else { ("✓", theme.green) };
            let text = plain(linked(&listed.key).0).to_string();
            rows.push(
                palette::Item::new(text.clone(), move |view, window, cx| {
                    let Some(state) = view.state(cx) else { return };
                    let Some(note) = state.nucleus.notes.iter().find(|known| known.name == name) else { return };
                    let Some(found) = crate::note_text::items(note).into_iter().find(|item| item.key == key) else {
                        return;
                    };
                    let items = item_menu(state, note, found.group.as_deref(), Some(found.open), &key, cx);
                    as_palette(&text, items, window, view, cx);
                })
                .glyph(glyph, Some(color))
                .detail(title.clone()),
            );
        }
    }
    if rows.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("item actions", "pick an item of a note", rows, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn agent_actions(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx).filter(|state| state.host.is_none()) else { return };
    let watched = state.nucleus.watching().cloned().filter(|_| state.nucleus.shown);
    if let Some(tab) = watched {
        let note =
            state.nucleus.notes.iter().find(|note| note.tab.as_ref() == Some(&tab)).map(|note| note.name.clone());
        let items = agent_menu(state, &tab, note.as_deref(), false, cx);
        as_palette(&title_of(&tab, cx), items, window, view, cx);
        return;
    }
    let store = store::store(cx).read(cx);
    let rows: Vec<palette::Item> = state
        .nucleus
        .notes
        .iter()
        .filter_map(|note| {
            let tab = note.tab.clone().filter(|tab| store.session(tab).is_some())?;
            let (name, title) = (note.name.clone(), title_of(&tab, cx));
            Some(
                palette::Item::new(title.clone(), move |view, window, cx| {
                    let Some(state) = view.state(cx) else { return };
                    let items = agent_menu(state, &tab, Some(&name), true, cx);
                    as_palette(&title, items, window, view, cx);
                })
                .glyph(icons::AGENT, None),
            )
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("agent actions", "pick an agent of a task note", rows, 0, cx));
    view.show_palette(palette, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_picks_follow_the_check_state() {
        let labels = |open, pending| picks(open, pending).into_iter().map(|(_, label)| label).collect::<Vec<_>>();
        assert_eq!(labels(true, false), ["Check", "Close as Not Needed"]);
        assert_eq!(labels(true, true), ["Take Check Back"]);
        assert_eq!(labels(false, false), ["Reopen"]);
        assert_eq!(picks(true, false)[0].0, Pick::Check);
        assert_eq!(picks(true, true)[0].0, Pick::Withdraw);
    }

    #[test]
    fn tells_the_nucleus_what_the_user_did() {
        assert_eq!(
            added("Logout", Some("To Do"), "auth"),
            "[nucli] the user added \"Logout\" in the note auth under To Do."
        );
        assert_eq!(
            moved("Login form @2b019cf8", "Has Blockers", "auth"),
            "[nucli] the user moved \"Login form\" (linked to @2b019cf8) in the note auth to Has Blockers."
        );
        assert_eq!(removed("~~Logout~~", "auth"), "[nucli] the user removed \"Logout\" in the note auth.");
        assert_eq!(
            started("Logout", "auth", "Started 3f2a9c1d (claude) in proj."),
            "[nucli] the user started an agent for \"Logout\" in the note auth: Started 3f2a9c1d (claude) in proj."
        );
        let tab = "3f2a9c1d-0000-0000-0000-000000000000";
        assert_eq!(sent(tab, "Docs", "fix it\nnow"), "[nucli] the user sent tab 3f2a9c1d (Docs): fix it");
        assert_eq!(
            closed(tab, "Docs", "Closed 3f2a9c1d."),
            "[nucli] the user closed tab 3f2a9c1d (Docs): Closed 3f2a9c1d."
        );
        assert_eq!(
            landed(tab, "Docs", "Landed docs on main."),
            "[nucli] the user landed tab 3f2a9c1d (Docs): Landed docs on main."
        );
        assert_eq!(assigned("auth", tab, "Docs"), "[nucli] the user assigned the idea auth to tab 3f2a9c1d (Docs).");
        assert!(sent(tab, "Docs", &"x".repeat(200)).ends_with(&format!("{}…", "x".repeat(160))));
    }

    #[test]
    fn reads_the_started_tab() {
        assert_eq!(started_id("Started 3f2a9c1d (claude) in proj."), Some("3f2a9c1d"));
        assert_eq!(started_id("Typed into 3f2a9c1d."), None);
    }

    #[test]
    fn adds_to_do_items_to_a_grouped_note() {
        assert_eq!(default_group("## Working\n- [ ] a"), Some("To Do"));
        assert_eq!(default_group("- [ ] a\n- [x] b"), None);
    }
}
