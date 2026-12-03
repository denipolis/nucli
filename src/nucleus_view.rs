use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::commands::*;
use crate::session::{Activity, Kind, Session};
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, nucleus, ui};

fn board_width(window: &Window) -> gpui::Pixels {
    (window.viewport_size().width * 0.3).clamp(px(260.0), px(400.0))
}

pub struct Diff {
    pub project: std::path::PathBuf,
    pub file: String,
    pub lines: Option<Vec<crate::git::DiffLine>>,
}

pub fn open_diff(view: &mut WorkspaceView, project: std::path::PathBuf, file: String, cx: &mut Context<WorkspaceView>) {
    view.diff = Some(Diff { project: project.clone(), file: file.clone(), lines: None });
    cx.notify();
    cx.spawn(async move |view, cx| {
        let (dir, path) = (project.clone(), file.clone());
        let lines = cx.background_executor().spawn(async move { crate::git::file_diff(&dir, &path, None) }).await;
        let _ = view.update(cx, |view, cx| {
            if let Some(diff) = view.diff.as_mut().filter(|diff| diff.project == project && diff.file == file) {
                diff.lines = Some(lines.unwrap_or_default());
                cx.notify();
            }
        });
    })
    .detach();
}

fn diff_view(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    use crate::git::LineKind;
    let diff = view.diff.as_ref()?;
    let theme = ui::theme(cx);
    let (glyph, color) = icons::file(&diff.file);
    let project = view
        .state(cx)
        .and_then(|state| state.project(&diff.project))
        .map(|project| project.display_name())
        .unwrap_or_default();
    let lines = diff.lines.clone();
    let (added, removed) = lines.iter().flatten().fold((0, 0), |(added, removed), line| match line.kind {
        LineKind::Added => (added + 1, removed),
        LineKind::Removed => (added, removed + 1),
        LineKind::Context => (added, removed),
    });
    let (path, file) = (diff.project.clone(), diff.project.join(&diff.file));
    let header = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(4.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .id("nucleus-diff-back")
                .flex_none()
                .flex()
                .gap(px(6.0))
                .text_color(theme.accent)
                .hover(|style| style.bg(theme.hover))
                .child("‹")
                .child(icons::NUCLEUS)
                .child("nucleus")
                .on_click(cx.listener(|view, _, window, cx| nucleus::watch(view, None, window, cx))),
        )
        .child(div().flex_none().text_color(theme.faint).child("│"))
        .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
        .child(div().flex_none().max_w(px(420.0)).truncate().child(diff.file.clone()))
        .child(div().flex_none().text_color(theme.faint).child(project))
        .child(div().flex_none().text_color(theme.green).child(format!("+{added}")))
        .child(div().flex_none().text_color(theme.red).child(format!("-{removed}")))
        .child(div().flex_1())
        .child(
            div()
                .id("nucleus-diff-open")
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child("[open in tabs]")
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.diff = None;
                    crate::actions::show_project(view, &path, window, cx);
                    view.open_path(&file, None, window, cx);
                })),
        );
    let body = match lines {
        None => div().p(px(12.0)).text_color(theme.faint).child("reading the diff…").into_any_element(),
        Some(lines) if lines.is_empty() => {
            div().p(px(12.0)).text_color(theme.faint).child("no changes to show").into_any_element()
        }
        Some(lines) => {
            let count = lines.len();
            let digits = lines.iter().filter_map(|line| line.new.or(line.old)).max().unwrap_or(1).to_string().len();
            let height = px((crate::settings::get(cx).font_size() * crate::settings::get(cx).line_height()).round());
            gpui::uniform_list(
                "nucleus-diff",
                count,
                cx.processor(move |_: &mut WorkspaceView, range: std::ops::Range<usize>, _, cx| {
                    let theme = ui::theme(cx);
                    range
                        .map(|index| {
                            let line = &lines[index];
                            let (marker, background, text) = match line.kind {
                                LineKind::Added => ("+", Some(theme.added), theme.text),
                                LineKind::Removed => ("-", Some(theme.removed), theme.text),
                                LineKind::Context => (" ", None, theme.muted),
                            };
                            let number = |value: Option<usize>| {
                                format!("{:>digits$}", value.map(|value| value.to_string()).unwrap_or_default())
                            };
                            div()
                                .h(height)
                                .w_full()
                                .flex()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .when_some(background, |this, color| this.bg(color))
                                .child(div().flex_none().text_color(theme.faint).child(number(line.old)))
                                .child(div().flex_none().text_color(theme.faint).child(number(line.new)))
                                .child(div().flex_none().text_color(text).child(marker))
                                .child(div().flex_1().min_w_0().truncate().text_color(text).child(line.text.clone()))
                                .into_any_element()
                        })
                        .collect()
                }),
            )
            .flex_1()
            .font_family(crate::settings::get(cx).font.clone())
            .text_size(px(crate::settings::get(cx).font_size()))
            .into_any_element()
        }
    };
    Some(div().size_full().flex().flex_col().child(header).child(body).into_any_element())
}

pub struct Agent {
    pub session: Entity<Session>,
    pub project: String,
    pub path: std::path::PathBuf,
}

pub fn agents(state: &Workspace, cx: &App) -> Vec<Agent> {
    let store = crate::store::store(cx).read(cx);
    state
        .projects
        .iter()
        .chain(std::iter::once(&state.scratch))
        .flat_map(|project| {
            project.tabs.iter().filter_map(|id| store.session(id)).filter_map(move |session| {
                let data = session.read(cx);
                (data.kind == Kind::Agent || data.running_agent.is_some()).then(|| Agent {
                    session: session.clone(),
                    project: if project.is_scratch() { String::new() } else { project.display_name() },
                    path: project.path.clone(),
                })
            })
        })
        .collect()
}

fn status_text(session: &Session) -> String {
    let notice = session.notice.as_ref().filter(|_| session.attention);
    match (session.exit, session.activity, notice) {
        (Some(Some(code)), ..) if code != 0 => format!("exited with code {code}"),
        (Some(_), ..) => "exited".into(),
        (_, Activity::Working, _) if !session.subagents.is_empty() => {
            format!("working, {} subagents", session.subagents.len())
        }
        (_, Activity::Working, _) => "working".into(),
        (_, Activity::Waiting, Some((text, _))) => text.clone(),
        (_, Activity::Waiting, None) => "waiting for a decision".into(),
        (_, _, Some((text, time))) => format!("{text} · {}", crate::history::relative_age(*time)),
        _ => "idle".into(),
    }
}

pub fn latest(session: &Session) -> Option<String> {
    use crate::messages::Role;
    let message = session.chat.messages.last()?;
    let line = message.text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(match message.role {
        Role::Tool => format!("$ {line}"),
        Role::User => format!("› {line}"),
        Role::Assistant => line.to_string(),
    })
}

fn short_status(session: &Session) -> String {
    match (session.exit, session.activity, session.notice.as_ref().filter(|_| session.attention)) {
        (None, Activity::Idle, Some((_, time))) => format!("done {}", crate::history::relative_age(*time)),
        _ => status_text(session),
    }
}

fn context(session: &Session, theme: &crate::theme::Theme) -> Option<(String, Hsla)> {
    let info = session.agent_info.as_ref()?;
    let percent = info.tokens? * 100 / info.window.filter(|window| *window > 0)?;
    let color = match percent {
        80.. => theme.red,
        60.. => theme.orange,
        _ => theme.faint,
    };
    Some((format!("{percent}%"), color))
}

fn glyph(session: &Session, theme: &crate::theme::Theme, tick: usize) -> (SharedString, Hsla) {
    crate::sidebar::status_glyph(session, theme, tick).unwrap_or_else(|| ("·".into(), theme.faint))
}

pub fn nucleus_glyph(view: &WorkspaceView, cx: &App) -> Option<(SharedString, Hsla)> {
    let theme = ui::theme(cx);
    let tick = view.store(cx).tick_fast;
    let session = nucleus::session(view, cx)?;
    let session = session.read(cx);
    crate::sidebar::status_glyph(session, &theme, tick)
}

fn plan(state: &Workspace, theme: &crate::theme::Theme) -> Vec<AnyElement> {
    let Some((_, text)) = &state.nucleus.notes else { return Vec::new() };
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .take(40)
        .map(|line| {
            let trimmed = line.trim_start();
            let (glyph, rest, color, done) =
                if let Some(rest) = trimmed.strip_prefix("- [x] ").or(trimmed.strip_prefix("- [X] ")) {
                    (icons::CHECK, rest, theme.green, true)
                } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
                    ("○", rest, theme.muted, false)
                } else if let Some(rest) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
                    ("·", rest, theme.faint, false)
                } else {
                    ("", trimmed.trim_start_matches('#').trim(), theme.text, false)
                };
            let heading = glyph.is_empty();
            div()
                .flex()
                .gap(px(6.0))
                .px(px(12.0))
                .when(!heading, |this| this.pl(px(20.0)))
                .when(!glyph.is_empty(), |this| {
                    this.child(div().flex_none().w(px(14.0)).text_color(color).child(glyph))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(heading, |this| this.font_weight(FontWeight::BOLD))
                        .text_color(if done {
                            theme.faint
                        } else if heading {
                            theme.text
                        } else {
                            theme.muted
                        })
                        .child(rest.to_string()),
                )
                .into_any_element()
        })
        .collect()
}

fn label(text: &str, theme: &crate::theme::Theme) -> gpui::Div {
    div().px(px(12.0)).pt(px(12.0)).pb(px(4.0)).text_color(theme.faint).child(text.to_string())
}

fn nucleus_row(view: &WorkspaceView, state: &Workspace, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let selected = state.nucleus.watching.is_none() && view.diff.is_none();
    let session = nucleus::session(view, cx);
    let (text, muted) = if selected { (theme.on_accent, theme.on_accent) } else { (theme.text, theme.muted) };
    let detail = match &session {
        Some(session) => {
            let data = session.read(cx);
            format!("{} · {}", data.profile.clone().unwrap_or_default(), status_text(data))
        }
        None if state.nucleus.starting => "starting…".into(),
        None => "not running".into(),
    };
    let tick = view.store(cx).tick_fast;
    let status = session.as_ref().and_then(|session| crate::sidebar::status_glyph(session.read(cx), &theme, tick));
    div()
        .id("nucleus-row")
        .flex()
        .items_center()
        .gap(px(8.0))
        .mx(px(8.0))
        .mt(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .border_1()
        .border_color(if selected { theme.accent } else { theme.border })
        .when(selected, |this| this.bg(theme.accent))
        .when(!selected, |this| this.hover(|style| style.bg(theme.hover)))
        .child(
            div().flex_none().text_color(if selected { theme.on_accent } else { theme.accent }).child(icons::NUCLEUS),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::BOLD).text_color(text).child("nucleus"))
                .child(div().truncate().text_color(muted).child(detail)),
        )
        .children(session.as_ref().and_then(|session| context(session.read(cx), &theme)).map(|(text, color)| {
            div().flex_none().text_color(if selected { theme.on_accent } else { color }).child(text)
        }))
        .children(status.map(|(glyph, color)| {
            div().flex_none().text_color(if selected { theme.on_accent } else { color }).child(glyph)
        }))
        .on_click(cx.listener(|view, _, window, cx| nucleus::watch(view, None, window, cx)))
        .into_any_element()
}

fn agent_row(
    view: &WorkspaceView,
    index: usize,
    agent: &Agent,
    watching: bool,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let tick = view.store(cx).tick_fast;
    let data = agent.session.read(cx);
    let (status, color) = glyph(data, &theme, tick);
    let (kind, kind_color) = crate::sidebar::tab_glyph(data);
    let kind_color = kind_color.map(|color| color.color(theme.dark)).unwrap_or(theme.muted);
    let (text, muted) = if watching { (theme.on_accent, theme.on_accent) } else { (theme.text, theme.muted) };
    let id = data.id.clone();
    let open = data.id.clone();
    let (stop, close) = (data.id.clone(), data.id.clone());
    let working = data.activity == Activity::Working;
    let group = SharedString::from(format!("nucleus-agent-group-{id}"));
    let used = context(data, &theme);
    let action = |name: &'static str, label: &'static str| {
        div()
            .id(SharedString::from(format!("{name}-{}", data.id)))
            .flex_none()
            .invisible()
            .group_hover(group.clone(), |style| style.visible())
            .text_color(if watching { text } else { theme.faint })
            .hover(|style| style.text_color(theme.accent))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(label)
    };
    div()
        .id(SharedString::from(format!("nucleus-agent-{id}")))
        .group(group.clone())
        .flex()
        .flex_col()
        .px(px(12.0))
        .py(px(3.0))
        .when(watching, |this| this.bg(theme.accent))
        .when(!watching, |this| this.hover(|style| style.bg(theme.hover)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().flex_none().w(px(14.0)).text_color(if watching { text } else { color }).child(status))
                .child(div().flex_none().text_color(if watching { text } else { kind_color }).child(kind))
                .child(div().flex_1().min_w_0().truncate().text_color(text).child(data.display_title()))
                .when(working, |this| {
                    this.child(action("nucleus-stop", "[esc]").on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(session) = view.store(cx).session(&stop).cloned() {
                            session.update(cx, |session, _| session.terminal.write(b"\x1b"));
                        }
                    })))
                })
                .child(action("nucleus-close", "[×]").on_click(
                    cx.listener(move |view, _, window, cx| crate::actions::close_tab(view, &close, window, cx)),
                ))
                .children(used.map(|(text, color)| {
                    div().flex_none().text_color(if watching { theme.on_accent } else { color }).child(text)
                }))
                .when(data.supervised, |this| this.child(div().flex_none().text_color(muted).child(icons::NUCLEUS)))
                .when(index < 9, |this| {
                    this.child(div().flex_none().text_color(if watching { text } else { theme.faint }).child(format!(
                        "{}{}",
                        if cfg!(target_os = "macos") { "⌘" } else { "^" },
                        index + 1
                    )))
                }),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .pl(px(20.0))
                .child(
                    div()
                        .flex_none()
                        .text_color(if data.activity == Activity::Waiting && !watching { theme.orange } else { muted })
                        .child(short_status(data)),
                )
                .children(latest(data).map(|line| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if watching { text } else { theme.faint })
                        .child(line)
                })),
        )
        .on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
            if event.click_count() == 2 {
                open_in_normal(view, &open, window, cx);
            } else {
                nucleus::watch(view, Some(id.clone()), window, cx);
            }
        }))
        .into_any_element()
}

fn open_in_normal(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    nucleus::watch(view, None, window, cx);
    view.select_tab(id, window, cx);
}

fn board(view: &WorkspaceView, state: &Workspace, width: gpui::Pixels, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let agents = agents(state, cx);
    let diffstats = view.store(cx).diffstats.clone();
    let count = |activity: Activity| agents.iter().filter(|agent| agent.session.read(cx).activity == activity).count();
    let (working, waiting) = (count(Activity::Working), count(Activity::Waiting));
    let summary = [(working, "working"), (waiting, "waiting")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, text)| format!("{count} {text}"))
        .collect::<Vec<_>>()
        .join(" · ");
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut last: Option<std::path::PathBuf> = None;
    for (index, agent) in agents.iter().enumerate() {
        if last.as_ref() != Some(&agent.path) {
            last = Some(agent.path.clone());
            let stat = diffstats.get(&agent.path).copied().filter(|stat| stat.added + stat.removed > 0);
            let tint = state
                .project(&agent.path)
                .and_then(|project| project.color)
                .map(|color| color.color(theme.dark))
                .unwrap_or(theme.accent);
            let name = if agent.project.is_empty() { "no project".to_string() } else { agent.project.clone() };
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .pt(px(8.0))
                    .child(div().flex_none().text_color(tint).child(icons::FOLDER))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(name))
                    .children(stat.map(|stat| {
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(4.0))
                            .child(div().text_color(theme.green).child(format!("+{}", stat.added)))
                            .child(div().text_color(theme.red).child(format!("-{}", stat.removed)))
                    }))
                    .into_any_element(),
            );
        }
        let watching = state.nucleus.watching.as_ref() == Some(&agent.session.read(cx).id);
        rows.push(agent_row(view, index, agent, watching, cx));
    }
    if agents.is_empty() {
        rows.push(
            div()
                .px(px(12.0))
                .py(px(4.0))
                .text_color(theme.faint)
                .child("no agents yet. Ask the nucleus to start one.")
                .into_any_element(),
        );
    }
    let reviews = crate::review::cards(view, cx);
    let plan = plan(state, &theme);
    let nucleus = nucleus_row(view, state, cx);
    div()
        .id("nucleus-board")
        .flex_none()
        .w(width)
        .h_full()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .bg(theme.surface)
        .border_l_1()
        .border_color(theme.border)
        .child(nucleus)
        .when(!plan.is_empty(), |this| this.child(label("plan", &theme)).children(plan))
        .when(!reviews.is_empty(), |this| {
            this.child(label(&format!("reviews · {}", reviews.len()), &theme)).children(reviews)
        })
        .child(
            label("agents", &theme)
                .flex()
                .gap(px(8.0))
                .child(div().flex_1())
                .when(!summary.is_empty(), |this| this.child(div().text_color(theme.muted).child(summary))),
        )
        .children(rows)
        .child(div().h(px(12.0)))
        .into_any_element()
}

fn header(view: &WorkspaceView, session: &Entity<Session>, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let data = session.read(cx);
    let tick = view.store(cx).tick_fast;
    let (status, color) = glyph(data, &theme, tick);
    let (kind, kind_color) = crate::sidebar::tab_glyph(data);
    let kind_color = kind_color.map(|color| color.color(theme.dark)).unwrap_or(theme.muted);
    let project = view
        .state(cx)
        .and_then(|state| state.project_of(&data.id))
        .filter(|project| !project.is_scratch())
        .map(|project| project.display_name());
    let id = data.id.clone();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(4.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .id("nucleus-back")
                .flex_none()
                .flex()
                .gap(px(6.0))
                .text_color(theme.accent)
                .hover(|style| style.bg(theme.hover))
                .child("‹")
                .child(icons::NUCLEUS)
                .child("nucleus")
                .on_click(cx.listener(|view, _, window, cx| nucleus::watch(view, None, window, cx))),
        )
        .child(div().flex_none().text_color(theme.faint).child("│"))
        .child(div().flex_none().text_color(color).child(status))
        .child(div().flex_none().text_color(kind_color).child(kind))
        .child(div().flex_none().max_w(px(320.0)).truncate().child(data.display_title()))
        .children(project.map(|project| div().flex_none().text_color(theme.faint).child(project)))
        .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(status_text(data)))
        .child(
            div()
                .id("nucleus-open")
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child("[open in tabs]")
                .on_click(cx.listener(move |view, _, window, cx| open_in_normal(view, &id, window, cx))),
        )
        .into_any_element()
}

fn welcome(view: &WorkspaceView, state: &Workspace, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let starting = state.nucleus.starting || state.nucleus.saved.is_some();
    let profile = state.nucleus.profile.clone();
    let tick = view.store(cx).tick_fast;
    let line = |text: &str, color: Hsla| div().text_color(color).child(text.to_string());
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(div().text_size(px(48.0)).line_height(px(56.0)).text_color(theme.accent).child(icons::NUCLEUS))
        .child(div().font_weight(FontWeight::BOLD).child("NUCLEUS"))
        .child(line("one agent that runs this whole workspace", theme.muted))
        .child(div().h(px(12.0)))
        .child(if starting {
            line(
                &format!(
                    "{} starting {}…",
                    icons::SPINNER[tick % icons::SPINNER.len()],
                    profile.unwrap_or_else(|| "the nucleus".into())
                ),
                theme.accent,
            )
            .into_any_element()
        } else {
            let button = |id: &'static str, text: String| {
                div()
                    .id(id)
                    .px(px(8.0))
                    .border_1()
                    .border_color(theme.accent)
                    .text_color(theme.accent)
                    .hover(|style| style.bg(theme.accent).text_color(theme.on_accent))
                    .child(text)
            };
            let remembered = profile.filter(|name| nucleus::profiles(cx).iter().any(|item| &item.name == name));
            match remembered {
                Some(name) => div()
                    .flex()
                    .gap(px(12.0))
                    .child(button("nucleus-start", format!("[start with {name}]")).on_click(cx.listener(
                        |view, _, window, cx| {
                            let id = view.workspace.clone();
                            crate::store::store(cx).update(cx, |store, cx| store.restart_nucleus(&id, true, None, cx));
                            view.focus_current(window, cx);
                        },
                    )))
                    .child(
                        div()
                            .id("nucleus-choose")
                            .text_color(theme.faint)
                            .hover(|style| style.text_color(theme.accent))
                            .child("[another agent]")
                            .on_click(cx.listener(|view, _, window, cx| nucleus::choose(view, window, cx))),
                    )
                    .into_any_element(),
                None => button("nucleus-choose", "[choose the agent that runs it]".into())
                    .on_click(cx.listener(|view, _, window, cx| nucleus::choose(view, window, cx)))
                    .into_any_element(),
            }
        })
        .into_any_element()
}

pub fn render(view: &mut WorkspaceView, window: &Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let Some(state) = view.state(cx).cloned() else { return div().into_any_element() };
    let watched = state.nucleus.watching.as_ref().and_then(|id| view.store(cx).session(id)).cloned();
    let main = match (watched, nucleus::session(view, cx)) {
        _ if view.diff.is_some() => diff_view(view, cx).unwrap_or_else(|| div().into_any_element()),
        (Some(session), _) => div()
            .size_full()
            .flex()
            .flex_col()
            .child(header(view, &session, cx))
            .child(div().flex_1().min_h_0().child(session))
            .into_any_element(),
        (None, Some(session)) => div().size_full().child(session).into_any_element(),
        (None, None) => welcome(view, &state, cx),
    };
    let board = board(view, &state, board_width(window), cx);
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .bg(theme.background)
        .child(div().flex_1().min_w_0().h_full().child(main))
        .child(board)
        .into_any_element()
}

fn shown_session(view: &WorkspaceView, cx: &App) -> Option<Entity<Session>> {
    if nucleus::shown(view, cx) {
        let tab = view.state(cx).and_then(|state| state.nucleus.shown_tab().cloned());
        tab.and_then(|id| view.store(cx).session(&id).cloned())
    } else {
        view.selected_session(cx)
    }
}

pub fn toggle_chat(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if let Some(session) = shown_session(view, cx) {
        session.update(cx, |session, cx| session.toggle_chat(window, cx));
    }
}

pub fn copy_chat(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(session) = shown_session(view, cx) else { return };
    let session = session.read(cx);
    if session.chat.messages.is_empty() {
        return;
    }
    let text = session.chat.markdown(&session.display_title());
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
}

fn pick(
    view: &mut WorkspaceView,
    offset: isize,
    number: Option<usize>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(state) = view.state(cx).cloned() else { return };
    let ids: Vec<String> = agents(&state, cx).iter().map(|agent| agent.session.read(cx).id.clone()).collect();
    let target = match number {
        Some(number) => ids.get(number - 1).cloned(),
        None => {
            let current = state.nucleus.watching.as_ref().and_then(|id| ids.iter().position(|item| item == id));
            let slots = ids.len() as isize + 1;
            let now = current.map_or(0, |index| index as isize + 1);
            let next = (now + offset).rem_euclid(slots);
            if next == 0 { None } else { ids.get(next as usize - 1).cloned() }
        }
    };
    if number.is_some() && target.is_none() {
        return;
    }
    nucleus::watch(view, target, window, cx);
}

fn leave<A: gpui::Action>(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    root.on_action(cx.listener(|view, action: &A, window, cx| {
        nucleus::set_shown(view, false, window, cx);
        let action = action.boxed_clone();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| window.dispatch_action(action, cx));
        });
    }))
}

pub fn register(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    let root = root
        .on_action(cx.listener(|view, _: &Close, window, cx| {
            if view.diff.take().is_some() {
                cx.notify();
            } else {
                nucleus::watch(view, None, window, cx);
            }
        }))
        .on_action(cx.listener(|view, _: &NextTab, window, cx| pick(view, 1, None, window, cx)))
        .on_action(cx.listener(|view, _: &PreviousTab, window, cx| pick(view, -1, None, window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab1, window, cx| pick(view, 0, Some(1), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab2, window, cx| pick(view, 0, Some(2), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab3, window, cx| pick(view, 0, Some(3), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab4, window, cx| pick(view, 0, Some(4), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab5, window, cx| pick(view, 0, Some(5), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab6, window, cx| pick(view, 0, Some(6), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab7, window, cx| pick(view, 0, Some(7), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab8, window, cx| pick(view, 0, Some(8), window, cx)))
        .on_action(cx.listener(|view, _: &SelectTab9, window, cx| pick(view, 0, Some(9), window, cx)));
    let root = leave::<NewShell>(root, cx);
    let root = leave::<NewAgent>(root, cx);
    let root = leave::<NewShellPicker>(root, cx);
    let root = leave::<NewAgentPicker>(root, cx);
    let root = leave::<NewTabPicker>(root, cx);
    let root = leave::<NewTabWithoutProject>(root, cx);
    let root = leave::<NewTabInFolder>(root, cx);
    let root = leave::<OpenProject>(root, cx);
    let root = leave::<QuickOpen>(root, cx);
    let root = leave::<ShowProjects>(root, cx);
    let root = leave::<ShowAgents>(root, cx);
    let root = leave::<ShowHistory>(root, cx);
    let root = leave::<ShowFiles>(root, cx);
    let root = leave::<ShowChanges>(root, cx);
    let root = leave::<ShowCommits>(root, cx);
    let root = leave::<FindInFiles>(root, cx);
    let root = leave::<ReplaceInFiles>(root, cx);
    let root = leave::<FilterList>(root, cx);
    let root = leave::<ToggleLeftDock>(root, cx);
    let root = leave::<ToggleRightDock>(root, cx);
    let root = leave::<ToggleTopDock>(root, cx);
    let root = leave::<ToggleBottomDock>(root, cx);
    let root = leave::<OpenSettings>(root, cx);
    let root = leave::<OpenSettingsFile>(root, cx);
    let root = leave::<OpenKeybindings>(root, cx);
    let root = leave::<OpenKeybindingsFile>(root, cx);
    let root = leave::<ToggleTerminal>(root, cx);
    let root = leave::<NewTerminal>(root, cx);
    let root = leave::<TabSwitcher>(root, cx);
    leave::<TabSwitcherBack>(root, cx)
}
