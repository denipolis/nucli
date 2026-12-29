use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div,
    prelude::FluentBuilder, px,
};

use crate::motion::{self, Pose};
use crate::theme::ItemColor;
use crate::ui;
use crate::window::WorkspaceView;

pub type Run = Rc<dyn Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>)>;

pub type ColorRun = Rc<dyn Fn(Option<ItemColor>, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>)>;

#[derive(Clone)]
pub enum Item {
    Action { label: SharedString, key: String, run: Run },
    Off { label: SharedString, detail: SharedString },
    Colors { current: Option<ItemColor>, run: ColorRun },
    Header(SharedString),
    Meter { label: SharedString, percent: u64, high: u64, detail: SharedString },
    React { session: gpui::WeakEntity<crate::session::Session>, index: usize },
    Separator,
}

pub fn action(
    label: impl Into<SharedString>,
    run: impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) -> Item {
    Item::Action { label: label.into(), key: String::new(), run: Rc::new(run) }
}

pub fn copy(label: impl Into<SharedString>, text: impl Into<String>) -> Item {
    let text = text.into();
    action(label, move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

pub fn command(label: impl Into<SharedString>, name: &str, cx: &App) -> Item {
    let command = crate::commands::find(name);
    let key = crate::commands::key_for(name, cx);
    Item::Action {
        label: label.into(),
        key,
        run: Rc::new(move |_, window, cx| {
            if let Some(command) = command {
                window.dispatch_action((command.action)(), cx);
            }
        }),
    }
}

pub fn offered(view: &WorkspaceView, label: &'static str, name: &str, cx: &App) -> Item {
    match crate::uplink::blocked::reason(view, name, cx) {
        Some(reason) => Item::Off { label: label.into(), detail: reason.into() },
        None => command(label, name, cx),
    }
}

pub fn view_only(items: Vec<Item>) -> Vec<Item> {
    let off = |item| match item {
        Item::Action { label, .. } => Item::Off { label, detail: "view only".into() },
        item => item,
    };
    items.into_iter().map(off).collect()
}

pub fn from_commands(view: &WorkspaceView, names: &[&str], cx: &App) -> Vec<Item> {
    names
        .iter()
        .map(|name| match crate::commands::find(name) {
            Some(found) => offered(view, found.title, name, cx),
            None => Item::Separator,
        })
        .collect()
}

pub const TEXT: Pixels = px(11.0);
pub const MARGIN: Pixels = px(8.0);

pub struct Menu {
    pub position: Point<Pixels>,
    pub anchor: Anchor,
    pub list: bool,
    pub lit: Cell<Option<usize>>,
    pub items: Vec<Item>,
    pub picker: Option<gpui::Entity<crate::reactions::Picker>>,
}

pub fn render(menu: &Menu, room: Pixels, pose: Pose, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let mut list = div()
        .id("menu")
        .min_w(px(220.0))
        .max_h(room)
        .overflow_y_scroll()
        .py(px(4.0))
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .occlude()
        .on_mouse_down_out(cx.listener(|view, _, window, cx| {
            if view.menu.take().is_some_and(|menu| menu.picker.is_some()) {
                view.focus_current(window, cx);
            }
            cx.notify();
        }));
    for (index, item) in menu.items.iter().enumerate() {
        let element: AnyElement = match item {
            Item::Action { label, key, run } => {
                let run = run.clone();
                let lit = menu.lit.get() == Some(index);
                div()
                    .id(("menu-item", index))
                    .flex()
                    .justify_between()
                    .gap(px(24.0))
                    .px(px(10.0))
                    .py(px(2.0))
                    .when(lit, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                        let Some(menu) = &view.menu else { return };
                        if *hovered || menu.lit.get() == Some(index) {
                            menu.lit.set(hovered.then_some(index));
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.menu = None;
                        run(view, window, cx);
                        cx.notify();
                    }))
                    .child(label.clone())
                    .child(div().text_color(if lit { theme.on_accent } else { theme.faint }).child(key.clone()))
                    .into_any_element()
            }
            Item::Off { label, detail } => div()
                .flex()
                .justify_between()
                .gap(px(24.0))
                .px(px(10.0))
                .py(px(2.0))
                .text_color(theme.faint)
                .child(label.clone())
                .child(detail.clone())
                .into_any_element(),
            Item::Colors { current, run } => {
                let mut row = div().flex().gap(px(4.0)).px(px(10.0)).py(px(4.0));
                let none_run = run.clone();
                row = row.child(
                    div()
                        .id(("color-none", index))
                        .w(px(14.0))
                        .h(px(14.0))
                        .border_1()
                        .border_color(if current.is_none() { theme.text } else { theme.border })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .child("×")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.menu = None;
                            none_run(None, view, window, cx);
                        })),
                );
                for color in ItemColor::ALL {
                    let run = run.clone();
                    let selected = *current == Some(color);
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("color-{}", color.title())))
                            .w(px(14.0))
                            .h(px(14.0))
                            .bg(color.color(theme.dark))
                            .border_1()
                            .border_color(if selected { theme.text } else { color.color(theme.dark) })
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.menu = None;
                                run(Some(color), view, window, cx);
                            })),
                    );
                }
                row.into_any_element()
            }
            Item::Header(label) => {
                div().px(px(10.0)).pt(px(4.0)).text_color(theme.faint).child(ui::title(label)).into_any_element()
            }
            Item::Meter { label, percent, high, detail } => {
                let color = nucli_core::chips::level_from(*percent, *high, &theme);
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(2.0))
                    .child(div().text_color(theme.muted).child(label.clone()))
                    .child(
                        div()
                            .w(px(160.0))
                            .h(px(10.0))
                            .bg(theme.border)
                            .child(div().h_full().w(px(1.6 * (*percent).min(100) as f32)).bg(color)),
                    )
                    .child(div().w(px(36.0)).text_color(color).child(format!("{percent}%")))
                    .child(div().text_color(theme.faint).child(detail.clone()))
                    .into_any_element()
            }
            Item::React { .. } => div().children(menu.picker.clone()).into_any_element(),
            Item::Separator => div().my(px(4.0)).h(px(1.0)).bg(theme.border).into_any_element(),
        };
        list = list.child(element);
    }
    let rise = if menu.anchor == Anchor::BottomLeft { motion::NEAR } else { -motion::NEAR };
    let list = anchored()
        .position(menu.position)
        .anchor(menu.anchor)
        .snap_to_window_with_margin(MARGIN)
        .child(div().child(pose.show(list, rise)));
    let layer =
        div().when(menu.list && pose.open, |this| this.absolute().top_0().left_0().size_full().occlude()).child(list);
    deferred(layer).with_priority(2).into_any_element()
}
