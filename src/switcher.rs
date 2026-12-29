use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ModifiersChangedEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, deferred, div, px,
};

use crate::icons;
use crate::persist::Selected;
use crate::store::Recent;
use crate::ui;
use crate::uplink::mark;
use crate::window::WorkspaceView;

pub struct Switcher {
    pub entries: Vec<Recent>,
    pub highlighted: usize,
}

pub fn open(view: &mut WorkspaceView, delta: i32, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if let Some(switcher) = view.switcher.as_mut() {
        let count = switcher.entries.len() as i32;
        if count > 0 {
            switcher.highlighted = (switcher.highlighted as i32 + delta).rem_euclid(count) as usize;
        }
        cx.notify();
        return;
    }
    if crate::panel::cycle_focused(view, delta, window, cx) {
        return;
    }
    let Some(state) = view.state(cx) else { return };
    let tabs = state.ordered_tabs();
    let open = |entry: &Recent| match entry {
        Recent::Tab(id) => tabs.contains(id),
        Recent::File(path, file) => state.project(path).is_some_and(|project| project.group_of(file).is_some()),
    };
    let mut entries: Vec<Recent> = state.mru.iter().filter(|entry| open(entry)).cloned().collect();
    let rest = tabs.iter().map(|id| Recent::Tab(id.clone())).chain(
        state
            .projects
            .iter()
            .filter_map(|project| project.active_file().map(|file| Recent::File(project.path.clone(), file.clone()))),
    );
    for entry in rest {
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        return;
    }
    let current = state.shown();
    let highlighted = match entries.iter().position(|entry| Some(entry) == current.as_ref()) {
        Some(start) => (start as i32 + delta).rem_euclid(entries.len() as i32) as usize,
        None if delta > 0 => 0,
        None => entries.len() - 1,
    };
    view.switcher = Some(Switcher { entries, highlighted });
    cx.notify();
}

pub fn commit(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(switcher) = view.switcher.take() else { return };
    match switcher.entries.get(switcher.highlighted).cloned() {
        Some(Recent::File(path, file)) => crate::file_view::open_file(view, &path, &file, None, window, cx),
        Some(Recent::Tab(id)) => view.select(Some(Selected::Tab(id)), window, cx),
        None => {}
    }
    cx.notify();
}

pub fn modifiers_changed(
    view: &mut WorkspaceView,
    event: &ModifiersChangedEvent,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if view.switcher.is_some() && !event.modifiers.control && !event.modifiers.platform {
        commit(view, window, cx);
    }
}

pub fn render(view: &WorkspaceView, switcher: &Switcher, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let store = view.store(cx);
    let state = view.state(cx);
    let mut list = div().occlude().w(px(520.0)).bg(theme.elevated).border_1().border_color(theme.accent).py(px(4.0));
    list = list.child(div().px(px(10.0)).pb(px(4.0)).text_color(theme.faint).child(format!(
        "SWITCH  {} release to open  {} cancel {}",
        icons::OPEN,
        icons::CLOSE,
        icons::KEY_ESC
    )));
    for (index, entry) in switcher.entries.iter().enumerate() {
        let active = index == switcher.highlighted;
        let (glyph, color, title, subtitle, mark, place) = match entry {
            Recent::Tab(id) => {
                let Some(session) = store.session(id) else { continue };
                let session = session.read(cx);
                let project = state
                    .and_then(|state| state.project_of(id))
                    .map(|project| project.display_name())
                    .unwrap_or_default();
                let (glyph, color) = crate::sidebar::tab_glyph(session);
                let place = state.and_then(|state| mark::of_session(state, session, cx));
                (glyph, color, session.display_title(), project, crate::sidebar::mark(session, &theme), place)
            }
            Recent::File(path, file) => {
                let name = state
                    .and_then(|state| state.project(path))
                    .map(|project| project.display_name())
                    .unwrap_or_default();
                let place = state.and_then(|state| mark::of_path(state, path, cx));
                (icons::FILE, None, file.clone(), name, None, place)
            }
        };
        let row_index = index;
        list = list.child(
            div()
                .id(("switcher", index))
                .flex()
                .gap(px(8.0))
                .px(px(10.0))
                .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
                .child(
                    div()
                        .w(px(16.0))
                        .when_some(color.filter(|_| !active), |this, color| this.text_color(color.color(theme.dark)))
                        .child(glyph),
                )
                .child(div().flex_1().truncate().child(SharedString::from(title)))
                .child(div().text_color(if active { theme.on_accent } else { theme.faint }).child(subtitle))
                .children(place.map(|place| place.label(active.then_some(theme.on_accent), &theme).flex_none()))
                .children(mark.map(|color| div().text_color(color).child(icons::DOT)))
                .on_click(cx.listener(move |view, _, window, cx| {
                    if let Some(switcher) = view.switcher.as_mut() {
                        switcher.highlighted = row_index;
                    }
                    commit(view, window, cx);
                })),
        );
    }
    deferred(
        div()
            .id("switcher-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    view.switcher = None;
                    cx.notify();
                }),
            )
            .child(list),
    )
    .with_priority(3)
    .into_any_element()
}

use gpui::prelude::FluentBuilder;
