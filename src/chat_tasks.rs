use std::collections::HashSet;
use std::time::Duration;

use alacritty_terminal::term::TermMode;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AsyncApp, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, div, px,
};

use crate::chat::Chat;
use crate::messages::{Task, TaskKind};
use crate::session::Session;
use crate::strip::TaskDialog;
use crate::{icons, ui};

const STOP: char = 'x';
const OUTPUT_LINES: usize = 12;
const AGENT_NAME: usize = 24;

#[derive(Default)]
pub struct Tasks {
    pub footer: Vec<(char, String)>,
    pub nested: Vec<Task>,
    pub live: HashSet<String>,
    pub stopped: HashSet<String>,
    pub(crate) open: bool,
    shown: Option<String>,
    managing: Option<String>,
    error: Option<String>,
}

impl Tasks {
    pub fn busy(&self) -> bool {
        self.managing.is_some()
    }

    pub fn note_stopped(&mut self, subagents: &[crate::claude::Subagent], lines: &[String]) {
        let Some((_, rows)) = crate::strip::agent_list(lines) else { return };
        for subagent in subagents {
            let name: String = subagent.description.chars().take(AGENT_NAME).collect();
            if rows.iter().any(|row| row.contains(name.as_str()) && row.contains(" stopped")) {
                self.stopped.insert(subagent.id.clone());
            }
        }
    }

    fn counts(&self) -> Vec<(Option<TaskKind>, usize)> {
        self.footer
            .iter()
            .filter(|(key, _)| *key != '←')
            .filter_map(|(_, task)| {
                let (count, noun) = task.split_once(' ')?;
                let kind = match noun {
                    _ if noun.starts_with("shell") => Some(TaskKind::Shell),
                    _ if noun.starts_with("monitor") => Some(TaskKind::Monitor),
                    _ if noun.contains("agent") => Some(TaskKind::Agent),
                    _ => None,
                };
                Some((kind, count.parse::<usize>().ok()?))
            })
            .collect()
    }
}

impl Chat {
    fn running(&self) -> impl Iterator<Item = Task> + '_ {
        self.messages
            .iter()
            .filter_map(|message| message.task.clone())
            .filter(|task| task.status.is_none() && !self.tasks.stopped.contains(&task.id))
    }

    fn agents(&self) -> Vec<Task> {
        self.messages
            .iter()
            .filter_map(|message| message.task.clone())
            .filter(|task| task.kind == TaskKind::Agent && self.tasks.live.contains(&task.id))
            .filter(|task| !self.tasks.stopped.contains(&task.id))
            .map(|task| Task { status: None, ..task })
            .collect()
    }

    pub fn needs_nested(&self) -> bool {
        let known = self.running().filter(|task| task.kind != TaskKind::Agent).count();
        self.tasks.counts().iter().map(|(_, count)| count).sum::<usize>() > known
    }

    pub fn background(&self) -> Vec<Task> {
        let mut known: Vec<Task> = self
            .running()
            .chain(self.tasks.nested.iter().filter(|task| !self.tasks.stopped.contains(&task.id)).cloned())
            .collect();
        known.sort_by_key(|task| task.at);
        let mut chosen: Vec<Task> = Vec::new();
        for (kind, count) in self.tasks.counts() {
            let picked: Vec<Task> = known
                .iter()
                .rev()
                .filter(|task| kind.is_none_or(|kind| task.kind == kind))
                .filter(|task| !chosen.iter().any(|other| other.id == task.id))
                .take(count)
                .cloned()
                .collect();
            chosen.extend(picked);
        }
        let agents: Vec<Task> =
            self.agents().into_iter().filter(|task| !chosen.iter().any(|other| other.id == task.id)).collect();
        chosen.extend(agents);
        chosen.sort_by_key(|task| task.at);
        chosen
    }
}

fn same(shown: &str, label: &str) -> bool {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (shown, label) = (words(shown.trim_end_matches('…')), words(label));
    !shown.is_empty() && !label.is_empty() && (label.starts_with(&shown) || shown.starts_with(&label))
}

async fn screen(
    session: &WeakEntity<Session>,
    cx: &mut AsyncApp,
    wait: u64,
    wanted: impl Fn(&[String]) -> bool,
) -> Option<Vec<String>> {
    for _ in 0..=wait / 40 {
        let lines = session.update(cx, |session, _| session.terminal.screen_lines()).ok()?;
        if wanted(&lines) {
            return Some(lines);
        }
        cx.background_executor().timer(Duration::from_millis(40)).await;
    }
    None
}

fn press(session: &WeakEntity<Session>, cx: &mut AsyncApp, keys: &[char]) -> Option<()> {
    session
        .update(cx, |session, _| {
            let application = session.terminal.mode().contains(TermMode::APP_CURSOR);
            for key in keys {
                match key {
                    '↑' | '↓' | '←' | '→' => session.terminal.write(&crate::strip::arrow(*key, application)),
                    key => session.terminal.write(key.to_string().as_bytes()),
                }
            }
        })
        .ok()
}

async fn open(session: &WeakEntity<Session>, cx: &mut AsyncApp) -> Option<()> {
    let lines = screen(session, cx, 0, |_| true).await?;
    if crate::strip::task_dialog(&lines).is_some() {
        return Some(());
    }
    crate::strip::input_rows(&lines)?;
    press(session, cx, &['↓'])?;
    screen(session, cx, 3000, |lines| lines.iter().any(|line| line.contains("to view tasks"))).await?;
    press(session, cx, &['\r'])?;
    screen(session, cx, 3000, |lines| crate::strip::task_dialog(lines).is_some()).await?;
    Some(())
}

async fn select(session: &WeakEntity<Session>, cx: &mut AsyncApp, label: &str, newer: usize) -> Option<()> {
    for _ in 0..3 {
        let lines = screen(session, cx, 3000, |lines| crate::strip::task_dialog(lines).is_some()).await?;
        match crate::strip::task_dialog(&lines)? {
            TaskDialog::Detail { title } if same(&title, label) => return Some(()),
            TaskDialog::Detail { .. } => {
                press(session, cx, &['←'])?;
                screen(session, cx, 3000, |lines| {
                    matches!(crate::strip::task_dialog(lines), Some(TaskDialog::List { .. }))
                })
                .await?;
            }
            TaskDialog::List { current, rows, .. } => {
                let target = rows.iter().filter(|(_, shown)| same(shown, label)).nth(newer)?.0;
                let mut stops: Vec<usize> = rows.iter().map(|(row, _)| *row).collect();
                if let Some(current) = current.filter(|current| !stops.contains(current)) {
                    stops.push(current);
                    stops.sort_unstable();
                }
                let from = stops.iter().position(|row| Some(*row) == current)? as isize;
                let to = stops.iter().position(|row| *row == target)? as isize;
                let key = if to > from { '↓' } else { '↑' };
                press(session, cx, &vec![key; (to - from).unsigned_abs()])?;
                return screen(session, cx, 3000, |lines| match crate::strip::task_dialog(lines) {
                    Some(TaskDialog::List { current: Some(current), rows, .. }) => {
                        rows.iter().any(|(row, shown)| *row == current && same(shown, label))
                    }
                    _ => false,
                })
                .await
                .map(|_| ());
            }
        }
    }
    None
}

async fn close(session: &WeakEntity<Session>, cx: &mut AsyncApp) {
    for _ in 0..3 {
        cx.background_executor().timer(Duration::from_millis(250)).await;
        let Some(lines) = screen(session, cx, 0, |_| true).await else { return };
        if crate::strip::task_dialog(&lines).is_none() || press(session, cx, &['\x1b']).is_none() {
            return;
        }
        screen(session, cx, 1000, |lines| crate::strip::task_dialog(lines).is_none()).await;
    }
}

async fn stop(session: &WeakEntity<Session>, cx: &mut AsyncApp, label: &str, newer: usize) -> bool {
    if open(session, cx).await.is_none() {
        close(session, cx).await;
        return false;
    }
    let chosen = select(session, cx, label, newer).await.is_some();
    if chosen && let Some(before) = screen(session, cx, 0, |_| true).await {
        let before = crate::strip::task_dialog(&before);
        if press(session, cx, &[STOP]).is_some() {
            screen(session, cx, 1500, |lines| crate::strip::task_dialog(lines) != before).await;
        }
    }
    close(session, cx).await;
    chosen
}

fn focused(lines: &[String]) -> bool {
    crate::strip::agent_list(lines).is_some_and(|(current, _)| current.is_some())
        || lines.iter().any(|line| line.contains("to view tasks"))
}

async fn leave(session: &WeakEntity<Session>, cx: &mut AsyncApp) {
    for _ in 0..3 {
        let Some(lines) = screen(session, cx, 0, |_| true).await else { return };
        if !focused(&lines) || press(session, cx, &['\x1b']).is_none() {
            return;
        }
        screen(session, cx, 1000, |now| now != lines).await;
    }
}

async fn stop_agent(session: &WeakEntity<Session>, cx: &mut AsyncApp, label: &str) -> bool {
    let name: String = label.chars().take(AGENT_NAME).collect();
    let named = |row: &String| row.contains(name.as_str());
    let mut done = false;
    for _ in 0..8 {
        let Some(lines) = screen(session, cx, 0, |_| true).await else { return false };
        let key = match crate::strip::agent_list(&lines) {
            Some((Some(current), rows)) => {
                let Some(target) = rows.iter().position(named) else { break };
                if current == target {
                    press(session, cx, &[STOP]);
                    done = screen(session, cx, 2000, |lines| {
                        crate::strip::agent_list(lines).is_some_and(|(_, rows)| {
                            rows.iter().filter(|row| named(row)).all(|row| row.contains("stopped"))
                        })
                    })
                    .await
                    .is_some();
                    break;
                }
                if target > current { '↓' } else { '↑' }
            }
            Some((None, _)) if focused(&lines) || crate::strip::input_rows(&lines).is_some() => '↓',
            _ => break,
        };
        press(session, cx, &[key]);
        screen(session, cx, 1000, |now| now != lines).await;
    }
    leave(session, cx).await;
    done
}

async fn stop_antigravity(session: &WeakEntity<Session>, cx: &mut AsyncApp, kind: TaskKind, label: &str) -> bool {
    let (command, step, label) = match kind {
        TaskKind::Agent => ("/agents", '↑', format!(": {label})")),
        _ => ("/tasks", '↓', label.chars().take(AGENT_NAME).collect()),
    };
    let manager = |lines: &[String]| lines.iter().any(|line| line.contains("k Kill "));
    let listed = |line: &String| {
        line.contains(&label)
            && !["Killed", "· worked", " completed", " failed", " cancelled"].iter().any(|end| line.contains(end))
    };
    let chosen = |lines: &[String]| lines.iter().any(|line| line.starts_with('>') && listed(line));
    let _ = session.update(cx, |session, _| session.terminal.write(command.as_bytes()));
    screen(session, cx, 1000, |lines| lines.iter().any(|line| line.trim_end().ends_with(command))).await;
    press(session, cx, &['\r']);
    let mut done = false;
    if screen(session, cx, 3000, manager).await.is_some() {
        for _ in 0..30 {
            let Some(lines) = screen(session, cx, 0, |_| true).await else { return false };
            if chosen(&lines) {
                press(session, cx, &['k']);
                done = screen(session, cx, 3000, |lines| !chosen(lines)).await.is_some();
                break;
            }
            press(session, cx, &[step]);
            screen(session, cx, 300, |now| now != lines).await;
        }
    }
    for _ in 0..3 {
        if screen(session, cx, 0, manager).await.is_none() || press(session, cx, &['\x1b']).is_none() {
            break;
        }
        screen(session, cx, 1000, |lines| !manager(lines)).await;
    }
    done
}

impl Session {
    pub(crate) fn stop_task(&mut self, task: Task, cx: &mut Context<Self>) {
        if self.chat.tasks.managing.is_some() || !self.is_running() {
            return;
        }
        self.stop_mirroring();
        let tasks = self.chat.background();
        let after = tasks.iter().position(|other| other.id == task.id).map_or(tasks.len(), |at| at + 1);
        let newer = tasks[after..].iter().filter(|other| other.kind == task.kind && other.label == task.label).count();
        self.chat.tasks.managing = Some(task.id.clone());
        self.chat.tasks.error = None;
        cx.notify();
        let antigravity = self.agent().is_some_and(|agent| agent.kind == crate::agents::AgentKind::Agy);
        cx.spawn(async move |session, cx| {
            let done = match task.kind {
                kind if antigravity => stop_antigravity(&session, cx, kind, &task.label).await,
                TaskKind::Agent => stop_agent(&session, cx, &task.label).await,
                _ => stop(&session, cx, &task.label, newer).await,
            };
            let _ = session.update(cx, |session, cx| {
                session.chat.tasks.managing = None;
                match done {
                    true => drop(session.chat.tasks.stopped.insert(task.id.clone())),
                    false => session.chat.tasks.error = Some(format!("could not stop {}", task.label)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn action(
    key: String,
    text: String,
    tip: &'static str,
    color: gpui::Hsla,
    theme: &crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(key))
        .flex_none()
        .px(px(4.0))
        .text_color(theme.faint)
        .hover(move |style| style.text_color(color))
        .child(text)
        .tooltip(ui::tooltip(tip))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn row(
    session: &Session,
    task: &Task,
    index: usize,
    theme: &crate::theme::Theme,
    spinner: &'static str,
    cx: &mut Context<Session>,
) -> AnyElement {
    let id = &session.id;
    let kind = task.kind;
    let project = format!("{}/", session.project.display());
    let output: Vec<String> = session
        .outputs
        .iter()
        .find(|(path, _)| *path == task.output)
        .map(|(_, text)| text.lines().filter(|line| !line.trim().is_empty()).map(String::from).collect())
        .unwrap_or_default();
    let subagent = session.subagents.iter().find(|subagent| subagent.id == task.id);
    let progress = subagent.and_then(|subagent| subagent.latest.as_ref()).map(|step| step.replace(&project, ""));
    let shown = session.chat.tasks.shown.as_ref() == Some(&task.id);
    let last = match kind {
        TaskKind::Shell => output.last().cloned(),
        TaskKind::Agent => progress,
        TaskKind::Monitor => None,
    };
    let managing = session.chat.tasks.managing.as_ref() == Some(&task.id);
    let busy = session.chat.tasks.managing.is_some();
    let runtime = task.at.and_then(|at| at.elapsed().ok()).map(|age| nucli_core::chips::duration(age.as_secs()));
    let mut actions: Vec<AnyElement> = Vec::new();
    if managing {
        actions.push(div().flex_none().text_color(theme.faint).child(format!("{spinner} stopping")).into_any_element());
    } else if !busy {
        let task = task.clone();
        actions.push(
            action(
                format!("chat-task-stop-{id}-{index}"),
                format!("{} stop", icons::STOP),
                match kind {
                    TaskKind::Shell => "Stop the shell",
                    TaskKind::Agent => "Stop the agent",
                    TaskKind::Monitor => "Stop the monitor",
                },
                theme.red,
                theme,
            )
            .on_click(cx.listener(move |session, _, _, cx| session.stop_task(task.clone(), cx)))
            .into_any_element(),
        );
    }
    let glyph = match kind {
        TaskKind::Shell => icons::TERMINAL,
        TaskKind::Agent => icons::AGENT,
        TaskKind::Monitor => icons::EYE,
    };
    let tip = match kind {
        TaskKind::Shell => format!("Show the output, {} open the whole file", icons::secondary_click()),
        TaskKind::Agent => "Open the agent's conversation".to_string(),
        TaskKind::Monitor => "Show the command".to_string(),
    };
    let (path, key) = (task.output.clone(), task.id.clone());
    let agent = (task.id.clone(), task.label.clone(), subagent.map(|subagent| subagent.kind.clone()));
    let transcript = subagent.map_or(task.output.clone(), |subagent| subagent.path.clone());
    let head = div()
        .id(SharedString::from(format!("chat-task-{id}-{index}")))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .pl(px(24.0))
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().text_color(theme.cyan).child(glyph))
        .child(div().flex_none().max_w(px(320.0)).truncate().child(task.label.replace(&project, "")))
        .children(
            task.owner
                .clone()
                .map(|owner| div().flex_none().text_color(theme.faint).child(format!("{} {owner}", icons::AGENT))),
        )
        .children(
            (!shown)
                .then_some(last)
                .flatten()
                .map(|line| div().min_w_0().truncate().text_color(theme.faint).child(line)),
        )
        .child(div().flex_1())
        .children(runtime.map(|runtime| div().flex_none().text_color(theme.faint).child(runtime)))
        .children(actions)
        .child(div().flex_none().text_color(theme.faint).child(if shown {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        }))
        .tooltip(ui::tooltip(tip))
        .on_click(cx.listener(move |session, event: &gpui::ClickEvent, window, cx| {
            if kind == TaskKind::Agent {
                let (id, label, kind) = agent.clone();
                if crate::store::store(cx).read(cx).sessions.contains_key(&id) {
                    crate::store::store(cx).update(cx, |store, cx| store.show_tab(&id, cx));
                    return;
                }
                session.view_agent(id, label, kind.unwrap_or_default(), transcript.clone(), window, cx);
                return;
            }
            if kind == TaskKind::Shell && event.modifiers().secondary(cx) {
                cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), None));
                return;
            }
            let tasks = &mut session.chat.tasks;
            tasks.shown = (tasks.shown.as_ref() != Some(&key)).then(|| key.clone());
            cx.notify();
        }));
    let lines: Vec<String> = match kind {
        TaskKind::Shell => output[output.len().saturating_sub(OUTPUT_LINES)..].to_vec(),
        _ => task.detail.lines().filter(|line| !line.trim().is_empty()).take(OUTPUT_LINES).map(String::from).collect(),
    };
    let body = shown.then(|| {
        div()
            .flex()
            .flex_col()
            .mx(px(8.0))
            .ml(px(24.0))
            .mb(px(4.0))
            .px(px(8.0))
            .border_l_1()
            .border_color(theme.border)
            .text_color(theme.muted)
            .when(lines.is_empty(), |this| this.child(div().text_color(theme.faint).child("no output yet")))
            .children(lines.into_iter().map(|text| div().min_w_0().truncate().child(text)))
    });
    div().child(head).children(body).into_any_element()
}

pub fn strip(session: &Session, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> Option<AnyElement> {
    let mut summary: Vec<String> =
        session.chat.tasks.footer.iter().filter(|(key, _)| *key != '←').map(|(_, task)| task.clone()).collect();
    match session.chat.agents().len() {
        0 => {}
        1 => summary.push("1 agent".to_string()),
        count => summary.push(format!("{count} agents")),
    }
    if summary.is_empty() {
        return None;
    }
    let open = session.chat.tasks.open;
    let id = session.id.clone();
    let tick = crate::store::store(cx).read(cx).tick_fast;
    let spinner = icons::SPINNER[tick % icons::SPINNER.len()];
    let header = div()
        .id(SharedString::from(format!("chat-tasks-{id}")))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().text_color(theme.cyan).child(spinner))
        .child(div().flex_none().text_color(theme.muted).child(summary.join(" · ")))
        .child(div().flex_none().text_color(theme.faint).child(if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        }))
        .children(
            session.chat.tasks.error.clone().map(|error| div().min_w_0().truncate().text_color(theme.red).child(error)),
        )
        .on_click(cx.listener(|session, _, _, cx| {
            let tasks = &mut session.chat.tasks;
            tasks.open = !tasks.open;
            tasks.error = None;
            cx.notify();
        }));
    let tasks = session.chat.background();
    let born = session.chat.task_list_born();
    let rows = open.then(|| {
        crate::motion::born(div(), born, crate::motion::BASE, px(0.0))
            .id(SharedString::from(format!("chat-tasks-list-{id}")))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .when(tasks.is_empty(), |this| {
                this.child(div().pl(px(24.0)).text_color(theme.faint).child("not in the conversation"))
            })
            .children(
                tasks
                    .iter()
                    .enumerate()
                    .map(|(index, task)| row(session, task, index, theme, spinner, cx))
                    .collect::<Vec<_>>(),
            )
    });
    Some(
        div()
            .flex_none()
            .mx(px(10.0))
            .mt(px(4.0))
            .mb(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(header)
            .children(rows)
            .into_any_element(),
    )
}
