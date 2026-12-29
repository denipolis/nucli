use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use gpui::prelude::FluentBuilder;
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, StatefulInteractiveElement, Styled, Window, WindowControlArea, anchored, canvas, deferred,
    div, fill, point, px,
};

use crate::chat::act_view::Mark;
use crate::commands;
use crate::motion::{self, Appear, Pose};
use crate::session::{Activity, Kind, Session};
use crate::settings;
use crate::store::{PROGRESS_DELAY, Store, Workspace};
use crate::ui;
use crate::update::Phase;
use crate::uplink::mark::{self, Elsewhere};
use crate::window::WorkspaceView;
use crate::{icons, spinner};

const TRAFFIC_LIGHT_CENTER: f32 = 17.0;
pub const PARTS: [(&str, &str); 4] = [
    ("status", "Status of agents"),
    ("mode", "Nucleus and Direct"),
    ("usage", "Usage limits"),
    ("awake", "Keep awake"),
];
const CAPTION_BUTTON_WIDTH: f32 = 46.0;
const NARROW: f32 = 720.0;
const IDLE_LISTED: Duration = Duration::from_secs(3600);
const ROW_LEFT: f32 = 10.0;
const ROW_TOP: f32 = 4.0;
const NEST: f32 = 20.0;
const MAX_NEST: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Status {
    Failed,
    Waiting,
    Retrying,
    Done,
    Working,
    Limited,
    Offline,
    Idle,
}

pub(crate) struct AgentRow<S = Entity<Session>> {
    pub status: Status,
    session: S,
    pub place: Option<Elsewhere>,
    project: String,
    pub title: String,
    depth: usize,
    pub listed: bool,
}

fn listed(status: Status, held: bool, idle_since: SystemTime, now: SystemTime) -> bool {
    let idle = now.duration_since(idle_since).unwrap_or_default();
    !matches!(status, Status::Idle | Status::Offline) || held || idle <= IDLE_LISTED
}

fn arranged<S>(rows: Vec<AgentRow<S>>) -> Vec<AgentRow<S>> {
    let mut below = 0;
    let mut kept: Vec<_> = rows
        .into_iter()
        .rev()
        .filter(|row| {
            let keep = row.listed || row.depth < below;
            below = if keep { row.depth } else { below };
            keep
        })
        .collect();
    kept.reverse();
    let mut groups: Vec<Vec<AgentRow<S>>> = Vec::new();
    for row in kept {
        match groups.last_mut().filter(|_| row.depth > 0) {
            Some(group) => group.push(row),
            None => groups.push(vec![row]),
        }
    }
    groups.sort_by_key(|group| group.iter().map(|row| row.status).min());
    groups.into_iter().flatten().collect()
}

fn branches(depths: &[usize], index: usize) -> Vec<bool> {
    let below = &depths[index + 1..];
    (1..=depths[index] + 1).map(|child| below.iter().find(|depth| **depth <= child) == Some(&child)).collect()
}

fn tree(branches: Vec<bool>, color: Hsla) -> impl IntoElement {
    let measure = |_, window: &mut Window, _: &mut App| {
        (window.text_style().font_size.to_pixels(window.rem_size()), window.line_height())
    };
    let paint = move |row: Bounds<Pixels>, (icon, line_height): (Pixels, Pixels), window: &mut Window, _: &mut App| {
        let clear = icon / 2.0 + px(2.0);
        let column = |level: usize| row.left() + px(ROW_LEFT + NEST * level as f32) + icon / 2.0;
        let middle = row.top() + px(ROW_TOP) + line_height / 2.0;
        let half = px(0.5);
        let mut line = |left: Pixels, top: Pixels, right: Pixels, bottom: Pixels| {
            window.paint_quad(fill(Bounds::from_corners(point(left, top), point(right, bottom)), color));
        };
        let own = branches.len() - 1;
        for (level, more) in branches.iter().enumerate() {
            let top = if level == own { middle + clear } else { row.top() };
            let bottom = if *more { row.bottom() } else { middle + half };
            if *more || level + 1 == own {
                line(column(level) - half, top, column(level) + half, bottom);
            }
        }
        if own > 0 {
            line(column(own - 1) + half, middle - half, column(own) - clear, middle + half);
        }
    };
    canvas(measure, paint).absolute().top_0().left_0().size_full()
}

pub(crate) fn agents(state: &Workspace, store: &Store, cx: &App) -> Vec<AgentRow> {
    let mut ids: Vec<_> = state
        .all_projects()
        .flat_map(|project| project.tabs.iter().chain(&project.terminals).cloned())
        .chain(state.nucleus.tab.iter().cloned())
        .chain(state.nucleus.ideas.iter().filter_map(|idea| idea.fork.as_ref()?.tab.clone()))
        .chain(state.nucleus.ideas.iter().filter_map(|idea| idea.tab.clone()))
        .collect();
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    let mut index = 0;
    while let Some(parent) = ids.get(index).cloned() {
        let mut children = crate::subagents::children(store, &parent, cx);
        let ordered = store.session(&parent).map(|session| &session.read(cx).subagents);
        children.sort_by_key(|child| {
            (
                ordered.and_then(|agents| agents.iter().position(|agent| &agent.id == child)).unwrap_or(usize::MAX),
                child.clone(),
            )
        });
        for child in children {
            if seen.insert(child.clone()) {
                ids.push(child);
            }
        }
        index += 1;
    }
    ids.retain(|id| {
        store.session(id).is_some_and(|session| {
            let data = session.read(cx);
            (data.is_running() || data.failed().is_some()) && (data.kind == Kind::Agent || data.running_agent.is_some())
        })
    });
    let parents = crate::subagents::parents(store, &ids, cx);
    crate::subagents::nest(&ids, &parents)
        .into_iter()
        .filter_map(|(id, depth)| {
            let session = store.session(&id)?.clone();
            let data = session.read(cx);
            let away = data.is_offline();
            let status = match data.activity {
                Activity::Waiting | Activity::Working if away => Status::Offline,
                Activity::Waiting => Status::Waiting,
                Activity::Working if data.retrying().is_some() => Status::Retrying,
                Activity::Working => Status::Working,
                Activity::Idle if data.failed().is_some() => Status::Failed,
                Activity::Idle if data.limited_until().is_some() => Status::Limited,
                Activity::Idle if data.attention => Status::Done,
                Activity::Idle if away => Status::Offline,
                Activity::Idle => Status::Idle,
            };
            let root = crate::subagents::root(&ids, &parents, &id);
            let project = state
                .project_of(&root)
                .filter(|project| !project.is_scratch())
                .map(|project| project.display_name())
                .unwrap_or_default();
            let title = if state.nucleus.tab.as_deref() == Some(id.as_str()) {
                "Nucleus".into()
            } else if let Some(idea) = state
                .nucleus
                .ideas
                .iter()
                .find(|idea| idea.fork.as_ref().and_then(|fork| fork.tab.as_deref()) == Some(id.as_str()))
            {
                format!("Idea chat · {}", idea.title())
            } else {
                data.display_title()
            };
            let held = data.background || data.remote.as_ref().is_some_and(|remote| remote.cut);
            let listed = listed(status, held, data.idle_since, SystemTime::now());
            let place = mark::of_session(state, data, cx);
            Some(AgentRow { status, session, place, project, title, depth, listed })
        })
        .collect()
}

fn open_agent(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    if let Some(idea) = crate::ideas::work(&state.nucleus.ideas)
        .into_iter()
        .find(|idea| idea.fork.as_ref().and_then(|fork| fork.tab.as_deref()) == Some(id))
    {
        let idea = idea.id.clone();
        crate::nucleus::open_task(view, &idea, window, cx);
    } else if state.project_of(id).is_none() && state.nucleus.tab.as_deref() != Some(id) {
        crate::nucleus::show(view, window, cx);
        crate::nucleus::watch(view, Some(id.to_owned()), window, cx);
    } else {
        view.reveal_tab(id, window, cx);
    }
}

fn messages(view: &WorkspaceView, cx: &App) -> Vec<String> {
    let store = view.store(cx);
    let mut messages: Vec<String> = store
        .progress
        .iter()
        .filter(|item| item.started.elapsed() >= PROGRESS_DELAY)
        .map(|item| item.text.clone())
        .collect();
    messages.extend(
        store
            .sessions
            .values()
            .map(|session| session.read(cx))
            .filter(|session| session.is_starting())
            .map(|session| format!("starting {}", session.display_title())),
    );
    messages
}

fn dropdown(
    pose: Pose,
    messages: &[String],
    agents: &[AgentRow],
    hidden: usize,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let mut list = div()
        .id("status-list")
        .occlude()
        .w(px(420.0))
        .max_h(px(480.0))
        .overflow_y_scroll()
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .when(pose.open, |this| {
            this.on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.status_open = false;
                cx.notify();
            }))
        });
    for message in messages {
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_none().w(px(14.0)).child(Mark(spinner::MARK, theme.accent)))
                .child(div().min_w_0().truncate().text_color(theme.muted).child(message.clone())),
        );
    }
    let depths: Vec<usize> = agents.iter().map(|row| row.depth.min(MAX_NEST)).collect();
    for (index, row) in agents.iter().enumerate() {
        let branches = branches(&depths, index);
        let data = row.session.read(cx);
        let (glyph, color) = crate::sidebar::status_glyph(data, &theme).unwrap_or((icons::DOT.into(), theme.muted));
        let (glyph, color) = match row.status {
            Status::Offline => (icons::DISCONNECT.into(), theme.faint),
            _ => (glyph, color),
        };
        let notice = data.notice.as_ref().filter(|_| data.attention);
        let text = match (row.status, notice) {
            (Status::Retrying, _) => data.retrying().unwrap_or("retrying").to_string(),
            (Status::Working, _) => crate::subagents::working(data.subagents.len()),
            (Status::Offline, _) if row.place.is_some() => String::new(),
            (Status::Offline, _) => "offline".into(),
            (Status::Failed, _) => data.failure_words().unwrap_or_else(|| "failed".into()),
            (_, Some((text, _))) => text.clone(),
            (Status::Waiting, None) => "waiting for input".to_string(),
            (Status::Done, None) => "finished".to_string(),
            (Status::Limited, _) => data.limited_until().map(crate::limit::status).unwrap_or_else(|| "idle".into()),
            (Status::Idle, None) if data.background => "background tasks running".into(),
            (Status::Idle, None) => "idle".into(),
        };
        let idle = (row.status == Status::Idle && row.listed && !data.background).then_some(data.idle_since);
        let age = notice.map(|(_, time)| *time).or(idle).map(crate::history::relative_age);
        let id = data.id.clone();
        list = list.child(
            div()
                .id(gpui::SharedString::from(format!("status-agent-{id}")))
                .relative()
                .flex()
                .flex_col()
                .pl(px(ROW_LEFT + NEST * depths[index] as f32))
                .pr(px(10.0))
                .py(px(ROW_TOP))
                .when(depths.get(index + 1).is_none_or(|depth| *depth == 0), |this| {
                    this.border_b_1().border_color(theme.border)
                })
                .hover(|style| style.bg(theme.hover))
                .cursor_pointer()
                .child(tree(branches, theme.faint))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().flex_none().w(px(14.0)).child(Mark(glyph, color)))
                        .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
                        .children(age.map(|age| div().flex_none().text_color(theme.faint).child(age))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .pl(px(20.0))
                        .children(row.place.as_ref().map(|place| place.label(None, &theme).flex_none()))
                        .when(!row.project.is_empty(), |this| {
                            this.child(div().flex_none().text_color(theme.faint).child(row.project.clone()))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(if row.status == Status::Failed { theme.red } else { theme.muted })
                                .child(text),
                        ),
                )
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.status_open = false;
                    open_agent(view, &id, window, cx);
                    cx.notify();
                })),
        );
    }
    let empty = match hidden {
        0 => messages.is_empty().then(|| "no activity".to_string()),
        1 => Some("1 agent idle for over an hour".into()),
        count => Some(format!("{count} agents idle for over an hour")),
    };
    if let Some(empty) = empty.filter(|_| agents.is_empty()) {
        list = list.child(div().px(px(10.0)).py(px(4.0)).text_color(theme.faint).child(empty));
    }
    deferred(
        anchored()
            .anchor(Anchor::TopRight)
            .offset(point(px(0.0), px(1.0)))
            .snap_to_window_with_margin(px(8.0))
            .child(div().child(pose.show(list, -motion::NEAR))),
    )
    .with_priority(2)
    .into_any_element()
}

fn status(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Div {
    let theme = ui::theme(cx);
    let line = div().flex().flex_1().w_0().h_full().justify_end().min_w_0();
    let messages = messages(view, cx);
    let agents = view.state(cx).map(|state| agents(state, view.store(cx), cx)).unwrap_or_default();
    let running = agents.len();
    let agents = arranged(agents);
    let hidden = running - agents.len();
    if messages.is_empty() && running == 0 && view.status_fade.pose().is_none() {
        return line;
    }
    let failed = agents.iter().filter(|row| row.status == Status::Failed).count();
    let mut chip = div()
        .id("status")
        .occlude()
        .relative()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_w_0()
        .h_full()
        .px(px(8.0))
        .when(view.status_open, |this| this.bg(theme.hover))
        .hover(|style| style.bg(theme.hover))
        .capture_any_mouse_down(cx.listener(|view, _, _, cx| {
            view.status_open = !view.status_open;
            cx.stop_propagation();
            cx.notify();
        }))
        .tooltip(ui::tooltip("List the agents"))
        .when(failed > 0, |this| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.red)
                    .child(icons::CROSS)
                    .child(format!("{failed} failed")),
            )
        });
    if let Some(message) = messages.last() {
        let others = messages.len() - 1;
        chip = chip
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .text_color(theme.muted)
                    .child(div().flex_none().text_color(theme.accent).child(spinner::spinner()))
                    .child(div().min_w_0().truncate().child(message.clone()))
                    .appear(gpui::SharedString::from(format!("status-message-{message}")), motion::BASE, px(0.0)),
            )
            .when(others > 0, |this| this.child(div().flex_none().text_color(theme.faint).child(format!("+{others}"))));
    } else {
        let count = |status: Status, glyph: &'static str, color, label: &str| {
            let count = match status {
                Status::Idle if agents.is_empty() => hidden,
                _ => agents.iter().filter(|row| row.status == status).count(),
            };
            (count > 0).then(|| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.muted)
                    .child(div().text_color(color).child(spinner::text(glyph)))
                    .child(format!("{count} {label}"))
            })
        };
        chip = chip
            .children(count(Status::Working, spinner::MARK, theme.accent, "working"))
            .children(count(Status::Retrying, spinner::MARK, theme.red, "retrying"))
            .children(count(Status::Waiting, icons::QUESTION, theme.orange, "waiting"))
            .children(count(Status::Limited, icons::LIMITS, theme.orange, "limited"))
            .children(count(Status::Offline, icons::DISCONNECT, theme.muted, "offline"))
            .children(count(Status::Done, icons::CHECK, theme.green, "done"))
            .when(
                agents.iter().all(|row| matches!(row.status, Status::Idle | Status::Failed | Status::Offline)),
                |chip| chip.children(count(Status::Idle, icons::DOT, theme.muted, "idle")),
            );
    }
    if let Some(pose) = view.status_fade.pose() {
        chip = chip.child(div().absolute().right_0().bottom_0().child(dropdown(pose, &messages, &agents, hidden, cx)));
    }
    line.child(chip)
}

fn mode_switch(view: &WorkspaceView, height: gpui::Pixels, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let state = view.state(cx).filter(|state| state.host.is_none() || state.nucleus.hosted)?;
    let on = state.nucleus.shown;
    let theme = ui::theme(cx);
    let reviews = crate::review::count(view, cx);
    let status = crate::nucleus_view::nucleus_glyph(view, cx);
    let working = status.is_some();
    let attention = crate::nucleus::session(view, cx).is_some_and(|session| session.read(cx).attention);
    let cache = crate::nucleus::session(view, cx).and_then(|session| {
        let session = session.read(cx);
        ui::cache_line(session.agent_info.as_ref())
    });
    let tip = "Recommended: one agent coordinates the workspace";
    let tip = cache.map_or_else(|| tip.to_string(), |cache| format!("{tip}\n{cache}"));
    let segment = |id: &'static str, active: bool| {
        div()
            .id(id)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h_full()
            .px(px(7.0))
            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(!active, |this| {
                this.text_color(theme.muted).hover(|style| style.bg(theme.hover).text_color(theme.text))
            })
    };
    Some(
        div()
            .grid()
            .grid_cols(2)
            .flex_none()
            .h(height - px(10.0))
            .border_1()
            .border_color(if on { theme.accent } else { theme.border })
            .child(
                segment("mode-nucleus", on)
                    .when(!on, |this| this.text_color(theme.accent))
                    .child(icons::NUCLEUS)
                    .child("Nucleus")
                    .children(status.map(|(glyph, color)| {
                        div().text_color(if on { theme.on_accent } else { color }).child(spinner::text(glyph))
                    }))
                    .when(attention && !working && !on, |this| this.child(div().text_color(theme.green).child("●")))
                    .when(reviews > 0, |this| {
                        this.child(
                            div()
                                .px(px(4.0))
                                .bg(if on { theme.on_accent } else { theme.orange })
                                .text_color(if on { theme.accent } else { theme.on_accent })
                                .child(reviews.to_string()),
                        )
                    })
                    .tooltip(ui::tooltip(tip))
                    .on_click(cx.listener(|view, _, window, cx| crate::nucleus::show(view, window, cx))),
            )
            .child(
                segment("mode-direct", !on)
                    .child("Direct")
                    .tooltip(ui::tooltip("Manage projects, agents and tabs directly"))
                    .on_click(cx.listener(|view, _, window, cx| crate::nucleus::show_direct(view, window, cx))),
            )
            .into_any_element(),
    )
}

fn update(cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let (version, phase) = crate::update::pending(cx)?;
    let theme = ui::theme(cx);
    let (glyph, color, tip) = match phase {
        Phase::Downloading => (spinner::MARK, theme.accent, "downloading"),
        Phase::Ready => (icons::ARROW_UP, theme.green, "restart to install"),
        Phase::Failed(_) => (icons::ARROW_UP, theme.orange, "the download failed"),
        Phase::Idle => (icons::ARROW_UP, theme.accent, "available"),
    };
    Some(
        div()
            .id("update")
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .h_full()
            .px(px(8.0))
            .text_color(theme.muted)
            .hover(|style| style.bg(theme.hover).text_color(theme.text))
            .child(div().text_color(color).child(spinner::text(glyph)))
            .child(version.clone())
            .tooltip(ui::tooltip(format!("Nucli {version}: {tip}")))
            .on_click(|_, window, cx| crate::update::show(window, cx))
            .into_any_element(),
    )
}

fn keep_awake(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let remote = view.state(cx).is_some_and(|state| state.host.is_some());
    let catalog = crate::uplink::remote_actions::keep_awake_catalog(&view.workspace, cx);
    let on = if remote { catalog.and_then(|catalog| catalog.keep_awake) } else { Some(crate::awake::is_on(cx)) };
    let for_work = !remote && on == Some(false) && crate::awake::is_held(cx);
    let control = !remote || catalog.is_some_and(|catalog| catalog.keep_awake_request().is_some());
    let tip = match (remote, on, control) {
        (true, None, _) => "Remote Keep awake unavailable",
        (true, Some(true), false) => "Remote Keep awake on (view only)",
        (true, Some(false), false) => "Remote Keep awake off (view only)",
        (true, Some(true), true) => "Turn off remote Keep awake",
        (true, Some(false), true) => "Turn on remote Keep awake",
        (_, Some(true), _) => "Keeping the computer awake",
        _ if for_work => "Keeping the computer awake while agents work",
        _ => "Keep the computer awake",
    };
    let active = on == Some(true) || for_work;
    div()
        .id("keep-awake")
        .occlude()
        .flex()
        .flex_none()
        .items_center()
        .h_full()
        .px(px(8.0))
        .text_color(if active { theme.accent } else { theme.faint })
        .child(if active { icons::COFFEE } else { icons::COFFEE_OUTLINE })
        .tooltip(ui::tooltip(tip))
        .when(control, |this| {
            this.hover(|style| style.bg(theme.hover).text_color(if active { theme.accent } else { theme.text }))
                .on_click(cx.listener(|view, _, _, cx| crate::actions::toggle_keep_awake(view, cx)))
        })
        .into_any_element()
}

fn open_menu(view: &mut WorkspaceView, index: usize, cx: &mut Context<WorkspaceView>) {
    let Some(bounds) = view.title_menu_bounds.borrow().get(index).copied() else { return };
    let items = crate::menu::from_commands(view, &commands::window_menu(index), cx);
    view.open_menu(point(bounds.left(), bounds.bottom()), items, cx);
    view.title_menu = Some(index);
}

fn menu_bar(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Div {
    let theme = ui::theme(cx);
    let bounds = view.title_menu_bounds.clone();
    let mut row = div().flex().flex_none().h_full().on_children_prepainted(move |children, _, _| {
        *bounds.borrow_mut() = children;
    });
    for (index, name) in commands::WINDOW_MENUS.iter().enumerate() {
        let open = view.title_menu == Some(index);
        row = row.child(
            div()
                .id(("title-menu", index))
                .occlude()
                .flex()
                .items_center()
                .h_full()
                .px(px(7.0))
                .when(open, |this| this.bg(theme.accent).text_color(theme.on_accent))
                .when(!open, |this| {
                    this.text_color(theme.muted).hover(|style| style.bg(theme.hover).text_color(theme.text))
                })
                .child(*name)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _, cx| {
                        if view.title_menu == Some(index) {
                            view.title_menu = None;
                            view.menu = None;
                            cx.notify();
                        } else {
                            open_menu(view, index, cx);
                        }
                    }),
                )
                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                    if *hovered && view.menu.is_some() && view.title_menu.is_some_and(|open| open != index) {
                        open_menu(view, index, cx);
                    }
                })),
        );
    }
    row
}

pub fn height(cx: &App) -> Pixels {
    px(settings::here(cx).ui_line(2.4))
}

pub fn render(view: &WorkspaceView, window: &Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let _layer = ui::within(ui::Layer::Dialog);
    let theme = ui::theme(cx);
    let elsewhere = view.state(cx).and_then(|state| mark::of_window(state, cx));
    let offline = elsewhere.as_ref().is_some_and(Elsewhere::cut_off);
    let name = view.state(cx).map(|state| state.title()).unwrap_or_default();
    let name = if offline { format!("{name} · offline") } else { name };
    let height = height(cx);
    let client_decorated = matches!(window.window_decorations(), gpui::Decorations::Client { .. });
    let settings = settings::here(cx);
    let shows = |part: &str| !settings.titlebar_hidden.iter().any(|hidden| hidden == part);
    let [shows_status, shows_mode, shows_usage, shows_awake] = PARTS.map(|(id, _)| shows(id));
    let color = if settings.titlebar_color { theme.tinted_bar() } else { theme.surface };
    let narrow = window.viewport_size().width < px(NARROW);
    let status = (shows_status && !narrow).then(|| status(view, cx));
    let menus = (!cfg!(target_os = "macos")).then(|| menu_bar(view, cx).when(cfg!(windows), |this| this.ml(px(8.0))));
    div()
        .id("titlebar")
        .occlude()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .h(height)
        .px(px(if cfg!(windows) { 0.0 } else { 8.0 }))
        .gap(px(10.0))
        .when(cfg!(windows), |this| this.window_control_area(WindowControlArea::Drag))
        .bg(color)
        .border_b_1()
        .border_color(theme.border)
        .on_mouse_down(MouseButton::Left, cx.listener(|view, _, _, _| view.dragging_titlebar = true))
        .on_mouse_up(MouseButton::Left, cx.listener(|view, _, _, _| view.dragging_titlebar = false))
        .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, window, _| {
            if view.dragging_titlebar && event.pressed_button == Some(MouseButton::Left) {
                view.dragging_titlebar = false;
                window.start_window_move();
            }
        }))
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                if cfg!(target_os = "macos") { window.titlebar_double_click() } else { window.zoom_window() }
            }
        })
        .child(
            div()
                .flex()
                .flex_1()
                .when(narrow, |this| this.min_w_0().overflow_hidden())
                .gap(px(10.0))
                .children(menus)
                .child(
                    div()
                        .id("workspace-name")
                        .occlude()
                        .flex()
                        .gap(px(6.0))
                        .min_w_0()
                        .when(cfg!(target_os = "macos"), |this| {
                            this.ml(px(70.0)).relative().top(px(TRAFFIC_LIGHT_CENTER) - (height - px(1.0)) / 2.0)
                        })
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme.text)
                        .children(elsewhere.map(|place| place.icon("workspace-place", None, &theme)))
                        .child(div().min_w_0().truncate().child(name))
                        .on_click(cx.listener(|view, event: &gpui::ClickEvent, _, cx| {
                            let position = event.position();
                            let items = crate::actions::workspace_menu(view, cx);
                            view.open_menu(position, items, cx);
                        })),
                )
                .when(!cfg!(target_os = "macos"), |this| this.h_full().items_center()),
        )
        .children(shows_mode.then(|| mode_switch(view, height, cx)).flatten())
        .child(
            div()
                .flex()
                .map(|this| if narrow { this.flex_none() } else { this.flex_1() })
                .h_full()
                .items_center()
                .justify_end()
                .children(status)
                .children(update(cx))
                .children(shows_usage.then(|| crate::usage_view::button(view, window, cx)).flatten())
                .children(shows_awake.then(|| keep_awake(view, cx)))
                .when(client_decorated, |this| {
                    let control = |id: &'static str, glyph: &'static str| {
                        div()
                            .id(id)
                            .px(px(6.0))
                            .text_color(theme.muted)
                            .hover(|style| style.text_color(theme.accent))
                            .child(glyph)
                    };
                    let id = view.workspace.clone();
                    this.child(
                        control("window-minimize", icons::REMOVE).on_click(|_, window, _| window.minimize_window()),
                    )
                    .child(control("window-zoom", icons::MAXIMIZE).on_click(|_, window, _| window.zoom_window()))
                    .child(control("window-close", icons::CLOSE).on_click(move |_, window, cx| {
                        crate::actions::close_workspace_window(&id, window, cx);
                    }))
                })
                .when(cfg!(windows), |this| {
                    let control = |id: &'static str, glyph: &'static str, area: WindowControlArea| {
                        let (hover, hover_text) = if area == WindowControlArea::Close {
                            (theme.red, theme.on_accent)
                        } else {
                            (theme.hover, theme.text)
                        };
                        div()
                            .id(id)
                            .occlude()
                            .window_control_area(area)
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(CAPTION_BUTTON_WIDTH))
                            .h_full()
                            .text_color(theme.muted)
                            .hover(|style| style.bg(hover).text_color(hover_text))
                            .child(glyph)
                    };
                    let zoom = if window.is_maximized() { icons::CAPTION_RESTORE } else { icons::CAPTION_MAXIMIZE };
                    this.child(control("caption-minimize", icons::CAPTION_MINIMIZE, WindowControlArea::Min))
                        .child(control("caption-zoom", zoom, WindowControlArea::Max))
                        .child(control("caption-close", icons::CAPTION_CLOSE, WindowControlArea::Close))
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, status: Status, depth: usize, listed: bool) -> AgentRow<()> {
        AgentRow { status, session: (), place: None, project: String::new(), title: title.into(), depth, listed }
    }

    fn titles(rows: Vec<AgentRow<()>>) -> Vec<String> {
        arranged(rows).into_iter().map(|row| row.title).collect()
    }

    #[test]
    fn only_an_agent_idle_for_over_an_hour_leaves_the_list() {
        let now = SystemTime::now();
        let ago = |minutes: u64| now - Duration::from_secs(minutes * 60);
        assert!(listed(Status::Idle, false, ago(60), now) && !listed(Status::Idle, false, ago(61), now));
        assert!(!listed(Status::Idle, false, SystemTime::UNIX_EPOCH, now));
        assert!(listed(Status::Idle, true, ago(600), now) && listed(Status::Offline, true, ago(600), now));
        assert!(!listed(Status::Offline, false, ago(61), now));
        assert!(listed(Status::Idle, false, now + Duration::from_secs(60), now));
        for status in [Status::Waiting, Status::Done, Status::Working, Status::Limited] {
            assert!(listed(status, false, SystemTime::UNIX_EPOCH, now));
        }
    }

    #[test]
    fn agents_sort_by_status_and_keep_their_subagents() {
        let rows = vec![
            row("quiet", Status::Idle, 0, true),
            row("done", Status::Done, 0, true),
            row("old", Status::Idle, 0, false),
            row("parent", Status::Idle, 0, false),
            row("old child", Status::Idle, 1, false),
            row("child", Status::Working, 1, true),
            row("working", Status::Working, 0, true),
            row("retries", Status::Retrying, 0, true),
            row("asks", Status::Waiting, 0, true),
        ];
        assert_eq!(titles(rows), ["asks", "retries", "done", "parent", "child", "working", "quiet"]);
        assert!(titles(vec![row("old", Status::Idle, 0, false)]).is_empty());
    }

    #[test]
    fn a_line_goes_on_until_the_last_subagent_of_its_agent() {
        let depths = [0, 1, 2, 1, 0, 0, 1];
        let lines: Vec<_> = (0..depths.len()).map(|index| branches(&depths, index)).collect();
        assert_eq!(lines[..4], [vec![true], vec![true, true], vec![true, false, false], vec![false, false]]);
        assert_eq!(lines[4..], [vec![false], vec![true], vec![false, false]]);
    }
}
