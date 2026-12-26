use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    ScrollStrategy, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, WeakEntity, Window, div,
    px, uniform_list,
};
use nucli_core::react;

use crate::session::Session;
use crate::text_input::{InputEvent, TextInput};
use crate::window::WorkspaceView;
use crate::{icons, motion, ui};

const COLUMNS: usize = 9;
const ROWS: f32 = 6.5;
const CELL: f32 = 38.0;
const SIZE: f32 = 24.0;
const NEAR: f32 = 30.0;

struct All {
    input: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    born: Instant,
    _subscription: Subscription,
}

pub struct Picker {
    session: WeakEntity<Session>,
    index: usize,
    shown: Vec<&'static str>,
    over: Option<usize>,
    all: Option<All>,
}

fn stepped(over: Option<usize>, delta: isize, count: usize) -> Option<usize> {
    let Some(over) = over else { return (count > 0).then_some(0) };
    let next = over as isize + delta;
    Some(if (0..count as isize).contains(&next) { next as usize } else { over })
}

impl Picker {
    pub fn new(session: WeakEntity<Session>, index: usize) -> Self {
        Picker { session, index, shown: react::ROW.to_vec(), over: None, all: None }
    }

    fn unfold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new("search emoji", cx));
        let _subscription = cx.subscribe_in(&input, window, |picker, _, event, window, cx| match event {
            InputEvent::Changed => picker.filter(cx),
            InputEvent::Up => picker.step(-(COLUMNS as isize), cx),
            InputEvent::Down => picker.step(COLUMNS as isize, cx),
            InputEvent::NextField => picker.step(1, cx),
            InputEvent::Submit => picker.pick(picker.over.unwrap_or(0), window, cx),
            InputEvent::Cancel => picker.close(window, cx),
        });
        window.focus(&input.focus_handle(cx), cx);
        self.all = Some(All { input, scroll: UniformListScrollHandle::new(), born: Instant::now(), _subscription });
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let Some(all) = &self.all else { return };
        let query = all.input.read(cx).text.clone();
        self.shown = react::search(&query).into_iter().map(|emoji| emoji.as_str()).collect();
        self.over = (!query.trim().is_empty() && !self.shown.is_empty()).then_some(0);
        all.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.over = stepped(self.over, delta, self.shown.len());
        if let Some((all, over)) = self.all.as_ref().zip(self.over) {
            all.scroll.scroll_to_item(over / COLUMNS, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn pick(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(emoji) = self.shown.get(at) else { return };
        let _ = self.session.update(cx, |session, cx| session.react(self.index, emoji, cx));
        self.close(window, cx);
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = window.root::<WorkspaceView>().flatten() {
            root.update(cx, |view, cx| {
                view.menu = None;
                cx.notify();
            });
        }
        let _ = self.session.update(cx, |session, cx| session.focus_view(window, cx));
    }

    fn cell(&self, at: usize, scale: f32, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let emoji = self.shown.get(at)?;
        let theme = ui::theme(cx);
        let near = self.over == Some(at);
        Some(
            div()
                .id(at)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(CELL * scale))
                .cursor_pointer()
                .when(near, |this| this.bg(theme.selection))
                .child(react::glyph(emoji, px(if near { NEAR } else { SIZE } * scale)))
                .on_hover(cx.listener(move |picker, over: &bool, _, cx| {
                    if *over {
                        picker.over = Some(at);
                    } else if picker.over == Some(at) {
                        picker.over = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |picker, _, window, cx| picker.pick(at, window, cx))),
        )
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _layer = ui::within(ui::Layer::Popup);
        let theme = ui::theme(cx);
        let scale = crate::settings::here(cx).ui_font_size() / 13.0;
        let Some(all) = &self.all else {
            return div()
                .flex()
                .items_center()
                .px(px(4.0))
                .children((0..self.shown.len()).filter_map(|at| self.cell(at, scale, cx)).collect::<Vec<_>>())
                .child(
                    div()
                        .id("all-emoji")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(px(30.0 * scale))
                        .h(px(CELL * scale))
                        .text_color(theme.muted)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.accent))
                        .child(icons::CHEVRON_DOWN)
                        .tooltip(ui::tooltip("All emoji"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|picker, _, window, cx| picker.unfold(window, cx))),
                )
                .into_any_element();
        };
        let rows = self.shown.len().div_ceil(COLUMNS);
        let grid = uniform_list(
            "emoji",
            rows,
            cx.processor(move |picker, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|row| {
                        let cells: Vec<_> =
                            (row * COLUMNS..(row + 1) * COLUMNS).filter_map(|at| picker.cell(at, scale, cx)).collect();
                        div().flex().h(px(CELL * scale)).children(cells)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&all.scroll)
        .h(px(CELL * scale * ROWS));
        motion::since(div(), all.born, motion::NEAR, window, cx)
            .w(px(CELL * scale * COLUMNS as f32 + 8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .pt(px(2.0))
                    .pb(px(6.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().flex_none().text_color(theme.faint).child(icons::SEARCH))
                    .child(div().flex_1().min_w_0().child(all.input.clone())),
            )
            .child(if self.shown.is_empty() {
                div().px(px(10.0)).py(px(6.0)).text_color(theme.faint).child("no emoji found").into_any_element()
            } else {
                grid.mx(px(4.0)).mt(px(4.0)).into_any_element()
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_through_the_grid_without_leaving_it() {
        assert_eq!(stepped(None, 9, 20), Some(0));
        assert_eq!(stepped(Some(3), 9, 20), Some(12));
        assert_eq!(stepped(Some(12), 9, 20), Some(12));
        assert_eq!(stepped(Some(3), -9, 20), Some(3));
        assert_eq!(stepped(None, 1, 0), None);
    }
}
