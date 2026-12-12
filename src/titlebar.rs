use gpui::prelude::FluentBuilder;
use gpui::{
    Anchor, AnyElement, App, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, anchored, deferred, div, point, px,
};

use crate::commands;
use crate::icons;
use crate::session::{Activity, Kind, Session};
use crate::settings;
use crate::store::PROGRESS_DELAY;
use crate::ui;
use crate::update::Phase;
use crate::window::WorkspaceView;

const TRAFFIC_LIGHT_CENTER: f32 = 17.0;
const LOCATION_WIDTH: f32 = 427.0;
const CAPTION_BUTTON_WIDTH: f32 = 46.0;

fn location(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let project = view.state(cx).map(|state| state.current_project().unwrap_or(&state.scratch));
    let mut tint = project.and_then(|project| project.color).map(|color| color.color(theme.dark));
    let mut name = project.map(|project| project.display_name()).unwrap_or_default();
    let remote = view.selected_session(cx).and_then(|session| session.read(cx).remote.clone());
    let mut glyph = if remote.is_some() { icons::UPLINK } else { icons::FOLDER };
    let nucleus = crate::nucleus::shown(view, cx);
    let detail = if nucleus {
        glyph = icons::NUCLEUS;
        tint = None;
        name = "nucleus".into();
        let state = view.state(cx);
        let watched = state.and_then(|state| state.nucleus.watching.as_ref()).and_then(|id| view.store(cx).session(id));
        match watched {
            Some(session) => Some(session.read(cx).display_title()),
            None => state.and_then(|state| state.nucleus.profile.clone()),
        }
    } else if let Some(remote) = remote.as_ref() {
        name = remote.device.clone();
        let title = view.selected_session(cx).map(|session| session.read(cx).display_title()).unwrap_or_default();
        Some(if remote.project.is_empty() { title } else { format!("{} › {title}", remote.project) })
    } else if view.file_shown(cx) {
        project.and_then(|project| project.active_file().map(String::as_str)).map(|file| {
            let path = file.split("@@").next().unwrap_or(file);
            path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
        })
    } else {
        view.selected_session(cx).map(|session| session.read(cx).display_title())
    };
    div()
        .id("location")
        .occlude()
        .flex()
        .items_center()
        .gap(px(8.0))
        .flex_shrink(1.)
        .min_w_0()
        .w(px(LOCATION_WIDTH))
        .overflow_hidden()
        .px(px(10.0))
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .hover(|style| style.border_color(theme.muted))
        .child(div().flex_none().text_color(tint.unwrap_or(theme.accent)).child(glyph))
        .child(div().flex_none().child(name))
        .when_some(detail, |this, detail| {
            this.child(div().flex_none().text_color(theme.faint).child("›"))
                .child(div().min_w_0().truncate().text_color(theme.muted).child(detail))
        })
        .on_click(cx.listener(|view, _, window, cx| crate::palettes::command_palette(view, false, window, cx)))
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Waiting,
    Done,
    Working,
}

fn agents(view: &WorkspaceView, cx: &App) -> Vec<(Status, Entity<Session>, String)> {
    let store = view.store(cx);
    let mut agents = Vec::new();
    for project in view.state(cx).into_iter().flat_map(|state| state.all_projects()) {
        let name = if project.is_scratch() { String::new() } else { project.display_name() };
        for session in project.tabs.iter().chain(&project.terminals).filter_map(|id| store.session(id)) {
            let data = session.read(cx);
            let agent = data.kind == Kind::Agent || data.running_agent.is_some();
            let status = match data.activity {
                Activity::Waiting => Status::Waiting,
                Activity::Working => Status::Working,
                Activity::Idle if data.attention && agent => Status::Done,
                Activity::Idle => continue,
            };
            agents.push((status, session.clone(), name.clone()));
        }
    }
    agents.sort_by_key(|(status, ..)| *status);
    agents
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
    view: &WorkspaceView,
    messages: &[String],
    agents: &[(Status, Entity<Session>, String)],
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let tick = view.store(cx).tick_fast;
    let spinner = icons::SPINNER[tick % icons::SPINNER.len()];
    let mut list = div()
        .id("status-list")
        .occlude()
        .w(px(420.0))
        .max_h(px(480.0))
        .overflow_y_scroll()
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .on_mouse_down_out(cx.listener(|view, _, _, cx| {
            view.status_open = false;
            cx.notify();
        }));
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
                .child(div().flex_none().w(px(14.0)).text_color(theme.accent).child(spinner))
                .child(div().min_w_0().truncate().text_color(theme.muted).child(message.clone())),
        );
    }
    for (index, (status, session, project)) in agents.iter().enumerate() {
        let data = session.read(cx);
        let (glyph, color) =
            crate::sidebar::status_glyph(data, &theme, tick).unwrap_or((icons::CHECK.into(), theme.green));
        let (agent, agent_color) = crate::sidebar::tab_glyph(data);
        let agent_color = agent_color.map(|color| color.color(theme.dark)).unwrap_or(theme.muted);
        let notice = data.notice.as_ref().filter(|_| data.attention);
        let text = match (status, notice) {
            (Status::Working, _) if data.subagents.is_empty() => "working".to_string(),
            (Status::Working, _) => format!("working, {} subagents", data.subagents.len()),
            (_, Some((text, _))) => text.clone(),
            (Status::Waiting, None) => "waiting for input".to_string(),
            (Status::Done, None) => "finished".to_string(),
        };
        let age = notice.map(|(_, time)| crate::history::relative_age(*time));
        let id = data.id.clone();
        list = list.child(
            div()
                .id(("status-agent", index))
                .flex()
                .flex_col()
                .px(px(10.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(theme.border)
                .hover(|style| style.bg(theme.hover))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().flex_none().w(px(14.0)).text_color(color).child(glyph))
                        .child(div().flex_none().text_color(agent_color).child(agent))
                        .child(div().flex_1().min_w_0().truncate().child(data.display_title()))
                        .children(age.map(|age| div().flex_none().text_color(theme.faint).child(age))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .pl(px(20.0))
                        .when(!project.is_empty(), |this| {
                            this.child(div().flex_none().text_color(theme.faint).child(project.clone()))
                        })
                        .child(div().min_w_0().truncate().text_color(theme.muted).child(text)),
                )
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.status_open = false;
                    view.reveal_tab(&id, window, cx);
                    cx.notify();
                })),
        );
    }
    if messages.is_empty() && agents.is_empty() {
        list = list.child(div().px(px(10.0)).py(px(4.0)).text_color(theme.faint).child("no activity"));
    }
    deferred(
        anchored()
            .anchor(Anchor::TopRight)
            .offset(point(px(0.0), px(1.0)))
            .snap_to_window_with_margin(px(8.0))
            .child(list),
    )
    .with_priority(2)
    .into_any_element()
}

fn status(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Div {
    let theme = ui::theme(cx);
    let line = div().flex().flex_1().w_0().h_full().justify_end().min_w_0();
    let messages = messages(view, cx);
    let agents = agents(view, cx);
    if messages.is_empty() && agents.is_empty() && !view.status_open {
        return line;
    }
    let spinner = icons::SPINNER[view.store(cx).tick_fast % icons::SPINNER.len()];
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
        }));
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
                    .child(div().flex_none().text_color(theme.accent).child(spinner))
                    .child(div().min_w_0().truncate().child(message.clone())),
            )
            .when(others > 0, |this| this.child(div().flex_none().text_color(theme.faint).child(format!("+{others}"))));
    } else {
        let count = |status: Status, glyph: &'static str, color, label: &str| {
            let count = agents.iter().filter(|(item, ..)| *item == status).count();
            (count > 0).then(|| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(theme.muted)
                    .child(div().text_color(color).child(glyph))
                    .child(format!("{count} {label}"))
            })
        };
        chip = chip
            .children(count(Status::Working, spinner, theme.accent, "working"))
            .children(count(Status::Waiting, icons::QUESTION, theme.orange, "waiting"))
            .children(count(Status::Done, icons::CHECK, theme.green, "done"));
    }
    if view.status_open {
        chip = chip.child(div().absolute().right_0().bottom_0().child(dropdown(view, &messages, &agents, cx)));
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
    let segment = |id: &'static str, active: bool| {
        div()
            .id(id)
            .occlude()
            .flex()
            .items_center()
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
            .flex()
            .flex_none()
            .h(height - px(10.0))
            .when(cfg!(target_os = "macos"), |this| {
                this.relative().top(px(TRAFFIC_LIGHT_CENTER) - (height - px(1.0)) / 2.0)
            })
            .border_1()
            .border_color(if on { theme.accent } else { theme.border })
            .child(
                segment("mode-normal", !on)
                    .child("tabs")
                    .on_click(cx.listener(|view, _, window, cx| crate::nucleus::set_shown(view, false, window, cx))),
            )
            .child(
                segment("mode-nucleus", on)
                    .child(icons::NUCLEUS)
                    .child("nucleus")
                    .children(
                        status.map(|(glyph, color)| {
                            div().text_color(if on { theme.on_accent } else { color }).child(glyph)
                        }),
                    )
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
                    .tooltip(ui::tooltip("Nucleus: one agent that runs the whole workspace"))
                    .on_click(cx.listener(|view, _, window, cx| crate::nucleus::set_shown(view, true, window, cx))),
            )
            .into_any_element(),
    )
}

fn update(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let (version, phase) = crate::update::pending(cx)?;
    let theme = ui::theme(cx);
    let (glyph, color, tip) = match phase {
        Phase::Downloading => {
            (icons::SPINNER[view.store(cx).tick_fast % icons::SPINNER.len()], theme.accent, "downloading")
        }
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
            .child(div().text_color(color).child(glyph))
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
    let control = !remote || catalog.is_some_and(|catalog| catalog.keep_awake_request().is_some());
    let tip = match (remote, on, control) {
        (true, None, _) => "Remote Keep awake unavailable",
        (true, Some(true), false) => "Remote Keep awake on (view only)",
        (true, Some(false), false) => "Remote Keep awake off (view only)",
        (true, Some(true), true) => "Turn off remote Keep awake",
        (true, Some(false), true) => "Turn on remote Keep awake",
        (_, Some(true), _) => "Keeping the computer awake",
        _ => "Keep the computer awake",
    };
    let active = on == Some(true);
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
    let items = crate::menu::from_commands(&commands::window_menu(index), cx);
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

pub fn render(view: &WorkspaceView, window: &Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let offline = view
        .state(cx)
        .and_then(|state| state.host.as_ref())
        .and_then(|host| crate::uplink::wire::decode_key(&host.key))
        .is_some_and(|key| crate::uplink::uplink(cx).is_none_or(|uplink| !uplink.read(cx).links.contains_key(&key)));
    let name = view.state(cx).map(|state| state.title()).unwrap_or_default();
    let name = if offline { format!("{name} · offline") } else { name };
    let height = px((settings::get(cx).ui_font_size() * 2.4).round());
    let client_decorated = matches!(window.window_decorations(), gpui::Decorations::Client { .. });
    let location = location(view, cx);
    let status = status(view, cx);
    let menus = (!cfg!(target_os = "macos")).then(|| menu_bar(view, cx));
    div()
        .id("titlebar")
        .occlude()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .h(height)
        .pl(px(if cfg!(target_os = "macos") { 78.0 } else { 8.0 }))
        .pr(px(if cfg!(windows) { 0.0 } else { 8.0 }))
        .gap(px(10.0))
        .when(cfg!(windows), |this| this.window_control_area(WindowControlArea::Drag))
        .bg(theme.surface)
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
                .gap(px(10.0))
                .children(menus)
                .child(
                    div()
                        .id("workspace-name")
                        .occlude()
                        .flex_none()
                        .when(cfg!(target_os = "macos"), |this| {
                            this.relative().top(px(TRAFFIC_LIGHT_CENTER) - (height - px(1.0)) / 2.0)
                        })
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme.text)
                        .child(name)
                        .on_click(cx.listener(|view, event: &gpui::ClickEvent, _, cx| {
                            let position = event.position();
                            let items = crate::actions::workspace_menu(view, cx);
                            view.open_menu(position, items, cx);
                        })),
                )
                .children(mode_switch(view, height, cx).map(|switch| div().flex().items_center().child(switch)))
                .when(!cfg!(target_os = "macos"), |this| this.h_full().items_center()),
        )
        .child(location)
        .child(
            div()
                .flex()
                .flex_1()
                .h_full()
                .items_center()
                .child(status)
                .children(update(view, cx))
                .child(keep_awake(view, cx))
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
