use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use std::path::{Path, PathBuf};

use crate::icons;
use crate::motion;
use crate::persist::View;
use crate::store::{self, Project};
use crate::ui;
use crate::window::WorkspaceView;

#[derive(Default)]
pub struct PanelState {
    pub files: Option<gpui::Entity<crate::files::FilesPanel>>,
    pub changes: Option<gpui::Entity<crate::changes::ChangesPanel>>,
    pub commits: Option<gpui::Entity<crate::commits::CommitsPanel>>,
    pub search: Option<gpui::Entity<crate::search_view::SearchPanel>>,
    terminal_tabs: gpui::ScrollHandle,
    revealed_terminal: Option<String>,
}

fn panel_project(view: &WorkspaceView, cx: &App) -> Option<PathBuf> {
    view.current_project_path(cx).filter(|path| !path.as_os_str().is_empty())
}

pub fn render(
    view: &mut WorkspaceView,
    kind: View,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    match panel_project(view, cx) {
        None => div().p(px(10.0)).text_color(theme.faint).child("no project selected").into_any_element(),
        Some(path) => match kind {
            View::Changes => crate::changes::panel(view, &path, window, cx),
            View::Commits => crate::commits::panel(view, &path, window, cx),
            View::Search => crate::search_view::panel(view, &path, window, cx),
            _ => crate::files::panel(view, &path, window, cx),
        },
    }
}

pub fn terminal_panel(
    view: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let theme = ui::theme(cx);
    let nucleus = crate::nucleus::shown(view, cx);
    let project = terminal_project(view, cx)?.clone();
    let keys = project.terminals.iter().map(|id| SharedString::from(id.clone())).collect();
    let scope = SharedString::from(format!("terminal-tabs-{}", project.path.display()));
    let list = motion::strip(scope, keys, window, cx);
    let active = project.selected_terminal().cloned();
    let session = active.as_ref().and_then(|id| view.store(cx).session(id)).cloned();
    if !nucleus && session.is_none() {
        return None;
    }
    let shown =
        session.is_some() && if nucleus { !view.state(cx)?.nucleus.terminal_collapsed } else { project.terminal_shown };
    let scope = SharedString::from(format!("terminal-shown-{}", project.path.display()));
    let opened = motion::changed(scope, if shown { "shown" } else { "hidden" }, window, cx);
    let height = view.state(cx)?.window.terminal_height;
    let height = if nucleus { crate::resize::terminal_height(height, window) } else { height };
    if view.panel.revealed_terminal != active {
        if let Some(index) = project.terminals.iter().position(|id| Some(id) == active.as_ref()) {
            view.panel.terminal_tabs.scroll_to_item(index + 1);
        }
        view.panel.revealed_terminal = active.clone();
    }
    let mut tabs = div()
        .id("terminal-tabs")
        .flex()
        .flex_shrink(1.)
        .min_w_0()
        .items_center()
        .gap(px(2.0))
        .track_scroll(&view.panel.terminal_tabs)
        .overflow_x_scroll();
    tabs = tabs.child(list.mark());
    for (index, id) in project.terminals.iter().enumerate() {
        let Some(entity) = view.store(cx).session(id) else { continue };
        let data = entity.read(cx);
        let current = active.as_ref() == Some(id);
        let selected = shown && current;
        let (glyph, glyph_color) = match (crate::sidebar::tab_glyph(data), data.program()) {
            ((glyph, Some(color)), _) => (glyph, color.color(theme.dark)),
            (_, Some(_)) => (icons::PLAY, theme.green),
            ((glyph, None), None) => (glyph, theme.faint),
        };
        let text_color = if data.failed().is_some() {
            theme.red
        } else if data.attention {
            theme.green
        } else if !data.is_running() {
            theme.faint
        } else if current {
            theme.text
        } else {
            theme.muted
        };
        let tint = data.color.map(|color| color.color(theme.dark));
        let title = data.terminal_title();
        let place = view.state(cx).and_then(|state| crate::uplink::mark::of_session(state, data, cx));
        let (select_id, menu_id, close_id, middle_id) = (id.clone(), id.clone(), id.clone(), id.clone());
        let dragged = crate::sidebar::DraggedTab { id: id.clone(), title: title.clone() };
        let path = project.path.clone();
        let group = SharedString::from(format!("terminal-tab-{id}"));
        tabs = tabs.child(
            list.item(
                index,
                px(0.0),
                div()
                    .id(SharedString::from(format!("terminal-tab-{id}")))
                    .group(group.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .when(selected, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .when(!selected, |this| {
                        this.text_color(tint.unwrap_or(text_color)).hover(|style| style.bg(theme.hover))
                    })
                    .child(div().flex_none().when(!selected, |this| this.text_color(glyph_color)).child(glyph))
                    .child(title)
                    .children(place.map(|place| {
                        place.icon(format!("terminal-place-{id}"), selected.then_some(theme.on_accent), &theme)
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("terminal-close-{id}")))
                            .flex_none()
                            .text_color(if selected { theme.on_accent } else { theme.faint })
                            .when(!selected, |this| this.invisible().group_hover(group, |style| style.visible()))
                            .child(icons::CLOSE)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                cx.stop_propagation();
                                close_terminal(view, &close_id, window, cx);
                            })),
                    )
                    .on_drag(dragged, |drag: &crate::sidebar::DraggedTab, _, _, cx| {
                        cx.new(|_| crate::sidebar::DragPreview(drag.title.clone()))
                    })
                    .on_click(cx.listener(move |view, _, window, cx| {
                        cx.stop_propagation();
                        select_terminal(view, &path, &select_id, window, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |view, _, window, cx| {
                            window.prevent_default();
                            close_terminal(view, &middle_id, window, cx)
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                            let items = crate::actions::tab_menu(view, &menu_id, cx);
                            view.open_menu(event.position, items, cx);
                        }),
                    ),
            ),
        );
    }
    let button = |id: &'static str, glyph: &'static str| {
        div().id(id).px(px(6.0)).text_color(theme.muted).hover(|style| style.text_color(theme.accent)).child(glyph)
    };
    let new_path = project.path.clone();
    let start = button("terminal-new", icons::ADD)
        .flex_none()
        .when(session.is_none(), |this| this.flex().gap(px(8.0)).text_color(theme.faint).child("start a shell"))
        .on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            crate::actions::new_terminal_in(view, &new_path, window, cx)
        }));
    let collapsible = session.is_some();
    let strip = div()
        .id("terminal-bar")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .px(px(6.0))
        .py(px(3.0))
        .child(tabs)
        .child(start)
        .child(div().flex_1())
        .when(collapsible, |this| {
            this.child(
                button("terminal-toggle", if shown { icons::CHEVRON_DOWN } else { icons::CHEVRON_UP })
                    .flex_none()
                    .on_click(cx.listener(move |view, _, window, cx| {
                        cx.stop_propagation();
                        toggle_terminal_panel(view, !shown, window, cx)
                    })),
            )
        })
        .when(nucleus && collapsible, |this| {
            this.on_click(cx.listener(move |view, _, window, cx| toggle_terminal_panel(view, !shown, window, cx)))
        });
    let panel =
        div().flex().flex_col().flex_none().w_full().bg(theme.background).border_t_1().border_color(theme.border);
    let panel = match session.filter(|_| shown) {
        Some(session) => panel
            .h(px(height))
            .child(crate::resize::handle_vertical(crate::resize::Drag::Terminal, cx))
            .child(strip)
            .child(motion::born(div(), opened, motion::BASE, px(0.0)).flex_1().min_h_0().child(session)),
        None => panel.child(strip),
    };
    Some(panel.into_any_element())
}

fn close_terminal(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::actions::closes_terminal_as_tab(view, id, cx) {
        crate::actions::close_tab(view, id, window, cx);
        return;
    }
    store::store(cx).update(cx, |store, cx| store.close_tab(id, cx));
    view.focus_current(window, cx);
}

fn toggle_terminal_panel(view: &mut WorkspaceView, shown: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    set_shown(view, shown, cx);
    if !shown {
        view.focus_current(window, cx);
        return;
    }
    focus_active_terminal(view, window, cx);
    cx.notify();
}

pub fn select_terminal(
    view: &mut WorkspaceView,
    path: &Path,
    id: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let workspace = view.workspace.clone();
    let nucleus = crate::nucleus::shown(view, cx);
    store::store(cx).update(cx, |store, cx| {
        if let Some(state) = store.workspace_mut(&workspace)
            && let Some(project) = state.project_mut(path)
        {
            project.active_terminal = Some(id.to_string());
            if nucleus {
                state.nucleus.terminal_project = Some(path.to_path_buf());
                state.nucleus.terminal_collapsed = false;
            } else {
                project.terminal_shown = true;
            }
        }
        store.changed(cx);
    });
    if let Some(session) = view.store(cx).session(id) {
        let focus = session.read(cx).focus.clone();
        window.focus(&focus, cx);
    }
}

fn focus_active_terminal(view: &WorkspaceView, window: &mut Window, cx: &mut App) -> bool {
    let path = panel_target(view, cx);
    let active =
        view.state(cx).and_then(|state| state.project(&path)).and_then(|project| project.selected_terminal().cloned());
    let Some(session) = active.and_then(|id| view.store(cx).session(&id).cloned()) else { return false };
    let focus = session.read(cx).focus.clone();
    window.focus(&focus, cx);
    true
}

fn panel_terminals(view: &WorkspaceView, cx: &App) -> Vec<String> {
    let path = panel_target(view, cx);
    view.state(cx).and_then(|state| state.project(&path)).map(|project| project.terminals.clone()).unwrap_or_default()
}

pub fn close_focused(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> bool {
    let Some(id) = focused_terminal(view, window, cx) else { return false };
    if crate::actions::closes_terminal_as_tab(view, &id, cx) {
        crate::actions::close_tab(view, &id, window, cx);
        return true;
    }
    store::store(cx).update(cx, |store, cx| store.close_tab(&id, cx));
    if panel_terminals(view, cx).is_empty() || !focus_active_terminal(view, window, cx) {
        view.focus_current(window, cx);
    }
    true
}

pub fn cycle_focused(
    view: &mut WorkspaceView,
    delta: i32,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> bool {
    let Some(current) = focused_terminal(view, window, cx) else { return false };
    let terminals = panel_terminals(view, cx);
    let index = terminals.iter().position(|id| *id == current).unwrap_or(0) as i32;
    let next = (index + delta).rem_euclid(terminals.len() as i32) as usize;
    select_terminal(view, &panel_target(view, cx), &terminals[next], window, cx);
    true
}

pub fn run(view: &mut WorkspaceView, command: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let path = panel_target(view, cx);
    if panel_terminals(view, cx).is_empty() {
        crate::actions::new_terminal_in(view, &path, window, cx);
    } else {
        set_shown(view, true, cx);
        focus_active_terminal(view, window, cx);
    }
    let active =
        view.state(cx).and_then(|state| state.project(&path)).and_then(|project| project.selected_terminal().cloned());
    let Some(session) = active.and_then(|id| view.store(cx).session(&id).cloned()) else { return };
    session.update(cx, |session, cx| {
        session.paste_text(command, cx);
        if !command.contains('\n') {
            session.input(b"\r", cx);
        }
    });
    cx.notify();
}

pub fn panel_target(view: &WorkspaceView, cx: &App) -> PathBuf {
    if crate::nucleus::shown(view, cx)
        && let Some(state) = view.state(cx)
    {
        return state.nucleus_terminal_project().path.clone();
    }
    view.current_project_path(cx).unwrap_or_default()
}

fn set_shown(view: &WorkspaceView, shown: bool, cx: &mut App) {
    let workspace = view.workspace.clone();
    let path = panel_target(view, cx);
    let nucleus = crate::nucleus::shown(view, cx);
    store::store(cx).update(cx, |store, cx| {
        if let Some(state) = store.workspace_mut(&workspace) {
            if nucleus {
                state.nucleus.terminal_project = Some(path);
                state.nucleus.terminal_collapsed = !shown;
            } else if let Some(project) = state.project_mut(&path) {
                project.terminal_shown = shown;
            }
        }
        store.changed(cx);
    });
}

fn terminal_project<'a>(view: &WorkspaceView, cx: &'a App) -> Option<&'a Project> {
    let state = view.state(cx)?;
    if crate::nucleus::shown(view, cx) {
        return Some(state.nucleus_terminal_project());
    }
    match &state.selected {
        Some(_) => state.current_project(),
        None => Some(&state.scratch),
    }
}

pub fn focused_terminal(view: &WorkspaceView, window: &Window, cx: &App) -> Option<String> {
    let project = terminal_project(view, cx)?;
    let hidden = if crate::nucleus::shown(view, cx) {
        view.state(cx)?.nucleus.terminal_collapsed
    } else {
        !project.terminal_shown
    };
    if hidden {
        return None;
    }
    let id = project.selected_terminal()?;
    let session = view.store(cx).session(id)?;
    session.read(cx).focus.contains_focused(window, cx).then(|| id.clone())
}

pub fn toggle_terminal(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let path = panel_target(view, cx);
    let Some(project) = view.state(cx).and_then(|state| state.project(&path)) else { return };
    let hide = if crate::nucleus::shown(view, cx) {
        view.state(cx).is_some_and(|state| state.nucleus_terminal().is_some())
    } else {
        focused_terminal(view, window, cx).is_some()
    };
    if hide {
        toggle_terminal_panel(view, false, window, cx);
    } else if project.terminals.is_empty() {
        crate::actions::new_terminal_in(view, &path, window, cx);
    } else {
        toggle_terminal_panel(view, true, window, cx);
    }
}
