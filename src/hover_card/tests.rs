use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AppContext, Bounds, Context, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseExitEvent,
    ParentElement, Pixels, Render, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, StyledText, TestAppContext, VisualTestContext, Window, div, point, px, size,
};

use super::{Build, HoverCard, Preview, Spot, area, card, layer, words};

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

struct Notes {
    scroll: ScrollHandle,
    opened: Rc<Cell<usize>>,
}

impl Render for Notes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let opened = self.opened.clone();
        div()
            .w(px(400.0))
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("open")
                    .flex_none()
                    .h(px(20.0))
                    .on_click(move |_, _, _| opened.set(opened.get() + 1))
                    .child("open"),
            )
            .child(
                div()
                    .id("notes")
                    .min_h_0()
                    .h(px(200.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children((0..40).map(|_| div().h(px(20.0)))),
            )
    }
}

struct Yard {
    scroll: ScrollHandle,
    opened: Rc<Cell<usize>>,
    built: Rc<Cell<usize>>,
    peek: Option<gpui::Entity<HoverCard>>,
}

impl Render for Yard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let peek = window.use_keyed_state("yard", cx, |window, _| HoverCard::new(window));
        self.peek = Some(peek.clone());
        let card = peek.downgrade();
        let spot = |name: &'static str| {
            let (scroll, opened, built) = (self.scroll.clone(), self.opened.clone(), self.built.clone());
            let build: Build = Rc::new(move |_, cx| {
                built.set(built.get() + 1);
                let view = cx.new(|_| Notes { scroll: scroll.clone(), opened: opened.clone() });
                Preview { view: view.into(), selected: Rc::new(|_| Some("beans".to_string())) }
            });
            Spot { key: name.into(), build }
        };
        let name = |name: &'static str, left: f32, top: f32| {
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(100.0))
                .h(px(20.0))
                .child(name)
                .child(area(&card, spot(name)))
        };
        let text = StyledText::new("water the beans today");
        let layout = text.layout().clone();
        let line = div().absolute().left(px(20.0)).top(px(300.0)).child(text).child(words(
            &card,
            layout,
            vec![(10..15, spot("words"))],
        ));
        let names = [name("beds", 20.0, 40.0), name("seeds", 140.0, 40.0), name("rakes", 700.0, 700.0)];
        div().relative().size_full().children(names).child(line).child(layer(&peek, window, cx))
    }
}

fn yard(cx: &mut TestAppContext) -> (gpui::Entity<Yard>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, _| Yard {
        scroll: ScrollHandle::new(),
        opened: Default::default(),
        built: Default::default(),
        peek: None,
    });
    cx.simulate_resize(size(px(900.0), px(750.0)));
    cx.run_until_parked();
    (view, cx)
}

fn seen(view: &gpui::Entity<Yard>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| view.read(cx).peek.as_ref()?.read(cx).shown().map(ToString::to_string))
}

fn place(view: &gpui::Entity<Yard>, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.read(|cx| view.read(cx).peek.as_ref().unwrap().read(cx).place)
}

fn rest(cx: &mut VisualTestContext, x: f32, y: f32) {
    move_to(cx, x, y);
    wait(cx, 600);
}

#[gpui::test]
fn a_name_opens_its_preview_only_when_the_pointer_rests_on_it(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    move_to(cx, 60.0, 50.0);
    wait(cx, 300);
    move_to(cx, 60.0, 200.0);
    wait(cx, 1000);
    assert_eq!(seen(&view, cx), None);
    assert_eq!(cx.read(|cx| view.read(cx).built.get()), 0);
    rest(cx, 60.0, 50.0);
    assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
}

#[gpui::test]
fn the_preview_touches_its_name_and_never_covers_it(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    rest(cx, 60.0, 50.0);
    let below = place(&view, cx);
    assert_eq!((below.left(), below.top(), below.size.height), (px(20.0), px(60.0), px(220.0)));
    move_to(cx, 600.0, 400.0);
    wait(cx, 400);
    assert_eq!(seen(&view, cx), None);
    rest(cx, 790.0, 710.0);
    let above = place(&view, cx);
    assert_eq!((above.right(), above.bottom()), (px(892.0), px(700.0)));
}

#[gpui::test]
fn a_slow_way_across_another_name_reaches_the_preview(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    rest(cx, 110.0, 42.0);
    for step in 1..=8 {
        move_to(cx, 110.0 + 10.0 * step as f32, 42.0 + 2.0 * step as f32);
        wait(cx, 120);
        assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
    }
    move_to(cx, 200.0, 100.0);
    wait(cx, 2000);
    assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
    let scroll = ScrollEvent {
        position: point(px(200.0), px(100.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
        ..Default::default()
    };
    cx.simulate_event(scroll);
    assert_eq!(cx.read(|cx| view.read(cx).scroll.offset().y), px(-60.0));
    cx.simulate_click(point(px(200.0), px(65.0)), Modifiers::default());
    assert_eq!(cx.read(|cx| view.read(cx).opened.get()), 1);
    assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
    assert_eq!(cx.read(|cx| view.read(cx).built.get()), 1);
}

#[gpui::test]
fn the_preview_closes_after_the_pointer_left_both(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    rest(cx, 60.0, 50.0);
    move_to(cx, 60.0, 100.0);
    move_to(cx, 600.0, 400.0);
    wait(cx, 200);
    assert!(seen(&view, cx).is_some());
    wait(cx, 200);
    assert_eq!(seen(&view, cx), None);

    rest(cx, 60.0, 50.0);
    move_to(cx, 200.0, 50.0);
    wait(cx, 200);
    assert_eq!(seen(&view, cx).as_deref(), Some("seeds"));

    let exit =
        MouseExitEvent { position: point(px(200.0), px(50.0)), pressed_button: None, modifiers: Default::default() };
    cx.simulate_event(exit);
    wait(cx, 400);
    assert_eq!(seen(&view, cx), None);
}

#[gpui::test]
fn escape_a_click_and_scrolling_elsewhere_close_it_until_the_pointer_comes_back(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    let outside = |cx: &mut VisualTestContext| {
        cx.simulate_event(ScrollEvent {
            position: point(px(60.0), px(50.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
            ..Default::default()
        })
    };
    let closers: [&dyn Fn(&mut VisualTestContext); 3] = [
        &|cx| cx.simulate_keystrokes("escape"),
        &|cx| cx.simulate_click(point(px(60.0), px(50.0)), Modifiers::default()),
        &outside,
    ];
    for close in closers {
        rest(cx, 60.0, 50.0);
        assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
        close(cx);
        assert_eq!(seen(&view, cx), None);
        rest(cx, 62.0, 50.0);
        assert_eq!(seen(&view, cx), None);
        move_to(cx, 600.0, 400.0);
    }
    rest(cx, 60.0, 50.0);
    assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
}

#[gpui::test]
fn a_drag_neither_opens_nor_closes_it_and_the_marked_text_is_copied(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    let drag = |cx: &mut VisualTestContext, x, y| {
        cx.simulate_mouse_move(point(px(x), px(y)), MouseButton::Left, Modifiers::default());
        wait(cx, 1000);
    };
    drag(cx, 60.0, 50.0);
    assert_eq!(seen(&view, cx), None);
    rest(cx, 60.0, 50.0);
    move_to(cx, 60.0, 100.0);
    drag(cx, 600.0, 400.0);
    assert_eq!(seen(&view, cx).as_deref(), Some("beds"));
    cx.simulate_keystrokes(crate::commands::primary!("c"));
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("beans"));
}

#[gpui::test]
fn only_the_linked_words_of_a_line_open_a_preview(cx: &mut TestAppContext) {
    let (view, cx) = yard(cx);
    rest(cx, 24.0, 305.0);
    assert_eq!(seen(&view, cx), None);
    let mut x = 24.0;
    while seen(&view, cx).is_none() && x < 400.0 {
        x += 8.0;
        rest(cx, x, 305.0);
    }
    assert_eq!(seen(&view, cx).as_deref(), Some("words"));
    let card = place(&view, cx);
    assert!(card.left() > px(24.0) && card.left() <= px(x));
    assert!(card.top() >= px(305.0) || card.bottom() <= px(305.0));
}
