use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement, Render, ScrollDelta, ScrollEvent,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div,
    point, px,
};

use super::{HoverCard, card};

struct Strip {
    scroll: ScrollHandle,
    opened: Rc<Cell<usize>>,
    peek: Option<gpui::Entity<HoverCard>>,
    listed: bool,
}

impl Render for Strip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.listed {
            return div();
        }
        let peek = window.use_keyed_state("peek-state", cx, |window, _| HoverCard::new(window));
        self.peek = Some(peek.clone());
        let opened = self.opened.clone();
        let content = div()
            .child(div().id("open").h(px(20.0)).on_click(move |_, _, _| opened.set(opened.get() + 1)).child("open"))
            .child(
                div()
                    .id("diff")
                    .h(px(100.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children((0..40).map(|_| div().h(px(20.0)))),
            );
        let shown = peek.read(cx).shown().map(|_| card(&peek, content));
        let rows = ["beds", "seeds"].map(|name| {
            let peek = peek.clone();
            div().id(name).h(px(20.0)).on_hover(move |inside, _, cx| {
                peek.update(cx, |peek, cx| peek.over_row(SharedString::from(name), *inside, cx))
            })
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().h(px(300.0)))
            .child(div().relative().w(px(400.0)).children(rows).children(shown))
    }
}

fn open(cx: &mut TestAppContext) -> (gpui::Entity<Strip>, &mut VisualTestContext) {
    cx.add_window_view(|_, _| Strip {
        scroll: ScrollHandle::new(),
        opened: Default::default(),
        peek: None,
        listed: true,
    })
}

fn move_to(cx: &mut VisualTestContext, x: f32, y: f32) {
    cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::default());
    cx.run_until_parked();
}

fn wait(cx: &mut VisualTestContext, millis: u64) {
    cx.executor().advance_clock(Duration::from_millis(millis));
    cx.run_until_parked();
}

fn shown(view: &gpui::Entity<Strip>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| view.read(cx).peek.as_ref()?.read(cx).shown().map(ToString::to_string))
}

#[gpui::test]
fn the_pointer_reaches_the_preview_and_uses_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    move_to(cx, 200.0, 330.0);
    assert_eq!(shown(&view, cx).as_deref(), Some("seeds"));
    move_to(cx, 100.0, 310.0);
    wait(cx, 50);
    move_to(cx, 20.0, 260.0);
    wait(cx, 1000);
    assert_eq!(shown(&view, cx).as_deref(), Some("seeds"));
    let scroll = ScrollEvent {
        position: point(px(20.0), px(260.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
        ..Default::default()
    };
    cx.simulate_event(scroll);
    assert_eq!(cx.read(|cx| view.read(cx).scroll.offset().y), px(-60.0));
    cx.simulate_click(point(px(20.0), px(190.0)), Modifiers::default());
    assert_eq!(cx.read(|cx| view.read(cx).opened.get()), 1);
}

#[gpui::test]
fn the_preview_closes_when_the_pointer_leaves_on_escape_and_on_a_click_elsewhere(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    move_to(cx, 200.0, 310.0);
    move_to(cx, 600.0, 310.0);
    wait(cx, 100);
    assert!(shown(&view, cx).is_some());
    wait(cx, 300);
    assert_eq!(shown(&view, cx), None);

    move_to(cx, 200.0, 310.0);
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(&view, cx), None);

    move_to(cx, 600.0, 310.0);
    move_to(cx, 200.0, 310.0);
    move_to(cx, 200.0, 260.0);
    cx.simulate_mouse_down(point(px(600.0), px(50.0)), MouseButton::Left, Modifiers::default());
    assert_eq!(shown(&view, cx), None);
}

#[gpui::test]
fn another_row_takes_over_only_after_the_pointer_rests_on_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    move_to(cx, 200.0, 330.0);
    move_to(cx, 200.0, 310.0);
    wait(cx, 100);
    assert_eq!(shown(&view, cx).as_deref(), Some("seeds"));
    wait(cx, 100);
    assert_eq!(shown(&view, cx).as_deref(), Some("beds"));
}

#[gpui::test]
fn the_preview_does_not_outlive_its_list(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    move_to(cx, 200.0, 310.0);
    for listed in [false, true] {
        move_to(cx, 600.0, 310.0);
        view.update(cx, |view, cx| {
            view.listed = listed;
            cx.notify();
        });
        cx.run_until_parked();
    }
    assert_eq!(shown(&view, cx), None);
}
