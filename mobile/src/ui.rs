use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    Animation, App, Bounds, ClipboardItem, Div, ElementId, FocusHandle, FontWeight, HitboxBehavior, Hsla,
    InteractiveElement, IntoElement, LongPressEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, PlatformInput,
    Point, Rems, ScrollEvent, ScrollHandle, ScrollSource, SharedString, Stateful, StatefulInteractiveElement, Styled,
    TouchEvent, TouchId, TouchPhase, Window, WindowAppearance, canvas, div, point, px, rems,
};
use nucli_core::icons;
use nucli_core::theme::{self, Theme};

use crate::prefs::{self, Appearance};

pub const ROW: f32 = 50.0;
pub const HEADER: f32 = 56.0;
pub const BAR: f32 = 53.0;
pub const WELCOME_TICK: Duration = Duration::from_millis(110);
pub const TICK: Duration = Duration::from_millis(500);
const CONFIRMED: Duration = Duration::from_millis(1500);

thread_local! {
    static FOCUS: RefCell<HashMap<ElementId, FocusHandle>> = RefCell::default();
    static SCROLL: RefCell<Option<ScrollHandle>> = const { RefCell::new(None) };
    static REVEAL: Cell<bool> = const { Cell::new(false) };
    static SETTLED: Cell<Option<(Point<Pixels>, Instant)>> = const { Cell::new(None) };
    static CAUGHT: Cell<Option<Point<Pixels>>> = const { Cell::new(None) };
    static ENDED: Cell<bool> = const { Cell::new(false) };
    static COPIED: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
}

pub fn end_scroll() {
    ENDED.set(true);
}

pub fn type_into(focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus(focus, cx);
    window.request_virtual_keyboard();
}

pub fn keyboard_open(window: &Window) -> bool {
    !cfg!(target_os = "ios") || window.insets().ime.bottom > px(0.0)
}

pub fn copied(id: &str) -> bool {
    COPIED.with_borrow(|copied| copied.as_ref().is_some_and(|(last, at)| last == id && at.elapsed() < CONFIRMED))
}

pub fn copy(id: &str, text: String, window: &mut Window, cx: &mut App) {
    crate::haptic::success();
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    COPIED.set(Some((id.to_string(), Instant::now())));
    window.refresh();
    let shown = window.window_handle();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(CONFIRMED).await;
        let _ = shown.update(cx, |_, window, _| window.refresh());
    })
    .detach();
}

pub fn reveal() {
    REVEAL.set(true);
}

pub fn focusable(id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
    let id = id.into();
    let handle = FOCUS.with_borrow(|focus| focus.get(&id).cloned());
    let (selection, text, watched) = (theme.selection, theme.text, id.clone());
    div()
        .id(id)
        .when_some(handle.clone(), |this, handle| this.track_focus(&handle))
        .focus_visible(move |style| style.bg(selection).text_color(text))
        .child(
            canvas(move |bounds, window, cx| watch(watched, handle, bounds, window, cx), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
}

fn watch(id: ElementId, handle: Option<FocusHandle>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(handle) = handle else {
        FOCUS.with_borrow_mut(|focus| focus.insert(id, cx.focus_handle().tab_stop(true)));
        window.request_animation_frame();
        return;
    };
    if !handle.is_focused(window) || !REVEAL.take() {
        return;
    }
    let Some(scroll) = SCROLL.with_borrow(Clone::clone) else { return };
    let visible = window.content_mask().bounds;
    let shift = if bounds.top() < visible.top() {
        visible.top() - bounds.top()
    } else if bounds.bottom() > visible.bottom() {
        visible.bottom() - bounds.bottom()
    } else {
        return;
    };
    let offset = scroll.offset();
    scroll.set_offset(point(offset.x, offset.y + shift));
    window.request_animation_frame();
}

pub fn hold(on: impl Fn(&(), &mut Window, &mut App) + 'static) -> impl IntoElement {
    let on = Rc::new(on);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let (pressed, clicked, held) = (on.clone(), on.clone(), hitbox.clone());
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase.bubble()
                    && event.phase == TouchPhase::Started
                    && held.is_hovered_at(event.start_position, window)
                    && !window.default_prevented()
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    pressed(&(), window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && event.button == MouseButton::Right && hitbox.is_hovered(window) {
                    cx.stop_propagation();
                    clicked(&(), window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

pub fn taps() -> impl IntoElement {
    canvas(
        |_, _, _| SCROLL.set(None),
        |_, _, window, _| {
            window.on_mouse_event(|event: &ScrollEvent, phase, window, cx| {
                if !phase.capture() || event.source != ScrollSource::Touch {
                    return;
                }
                if ENDED.get() && event.touch_phase != TouchPhase::Started {
                    return cx.stop_propagation();
                }
                ENDED.set(false);
                caught(event, window, cx);
            })
        },
    )
    .absolute()
}

fn caught(event: &ScrollEvent, window: &mut Window, cx: &mut App) {
    let Some(offset) = SCROLL.with_borrow(|scroll| scroll.as_ref().map(ScrollHandle::offset)) else {
        CAUGHT.set(None);
        return;
    };
    let now = Instant::now();
    let still = match SETTLED.get() {
        Some((anchor, since)) if (offset - anchor).magnitude() < 2.0 => now - since > Duration::from_millis(100),
        _ => {
            SETTLED.set(Some((offset, now)));
            false
        }
    };
    let resting = event.delta.pixel_delta(px(1.0)) == Point::default();
    match event.touch_phase {
        TouchPhase::Started if resting => CAUGHT.set(still.then_some(event.position)),
        TouchPhase::Ended if resting && CAUGHT.take() == Some(event.position) => {
            let position = event.position;
            window.defer(cx, move |window, cx| {
                for phase in [TouchPhase::Started, TouchPhase::Ended] {
                    let touch =
                        TouchEvent { id: TouchId(u64::MAX), phase, position, predicted_position: None, force: None };
                    window.dispatch_event(PlatformInput::Touch(touch), cx);
                }
            });
        }
        _ => CAUGHT.set(None),
    }
}

pub fn scroll(id: impl Into<ElementId>, handle: &ScrollHandle) -> Stateful<Div> {
    let current = handle.clone();
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
        .track_scroll(handle)
        .child(canvas(move |_, _, _| SCROLL.set(Some(current)), |_, _, _, _| {}).absolute().inset_0())
}

pub fn theme(window: &Window, cx: &App) -> Theme {
    let prefs = prefs::get(cx);
    let dark = match prefs.appearance {
        Appearance::Dark => true,
        Appearance::Light => false,
        Appearance::System => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    let theme = theme::resolve(&prefs.theme, dark, &[]);
    status_bar(theme.dark);
    theme
}

#[cfg(target_os = "ios")]
fn status_bar(dark: bool) {
    use gpui_ios::StatusBarContentStyle::{Dark, Light};
    gpui_ios::ios::set_status_bar_style(if dark { Light } else { Dark });
}

#[cfg(not(target_os = "ios"))]
fn status_bar(_: bool) {}

#[cfg(target_os = "ios")]
pub fn dress(cx: &App) {
    use objc2_ui_kit::UIUserInterfaceStyle;
    let style = match prefs::get(cx).appearance {
        Appearance::System => UIUserInterfaceStyle::Unspecified,
        Appearance::Light => UIUserInterfaceStyle::Light,
        Appearance::Dark => UIUserInterfaceStyle::Dark,
    };
    cx.spawn(async move |_| {
        let Some(main) = objc2::MainThreadMarker::new() else { return };
        #[allow(deprecated)]
        let windows = objc2_ui_kit::UIApplication::sharedApplication(main).windows();
        windows.iter().for_each(|window| window.setOverrideUserInterfaceStyle(style));
    })
    .detach();
}

#[cfg(not(target_os = "ios"))]
pub fn dress(_: &App) {}

#[cfg(target_os = "ios")]
pub fn reduced_motion() -> bool {
    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {
        fn UIAccessibilityIsReduceMotionEnabled() -> bool;
    }
    unsafe { UIAccessibilityIsReduceMotionEnabled() }
}

#[cfg(not(target_os = "ios"))]
pub fn reduced_motion() -> bool {
    false
}

pub fn small() -> Rems {
    rems(0.84)
}

pub fn tiny() -> Rems {
    rems(0.74)
}

pub fn large() -> Rems {
    rems(1.27)
}

pub fn bar(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .h(px(HEADER))
        .px(px(4.0))
        .border_b_1()
        .border_color(theme.border)
}

pub fn title(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().px(px(6.0)).truncate().font_weight(FontWeight::BOLD).child(text.into())
}

pub fn headline(title: impl Into<SharedString>, detail: impl IntoElement, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .px(px(6.0))
        .child(div().truncate().font_weight(FontWeight::BOLD).child(title.into()))
        .child(div().truncate().text_size(small()).text_color(theme.muted).child(detail))
}

pub fn button(id: impl Into<ElementId>, glyph: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    focusable(id, theme)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(44.0))
        .text_size(large())
        .text_color(theme.muted)
        .active(|style| style.bg(theme.hover).text_color(theme.text))
        .child(glyph.into())
}

pub fn key(id: impl Into<ElementId>, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(38.0))
        .h(px(44.0))
        .px(px(8.0))
        .text_color(theme.muted)
        .active(|style| style.bg(theme.hover).text_color(theme.text))
        .child(label.into())
}

fn labeled(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    focusable(id, theme)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .min_h(px(ROW - 4.0))
        .px(px(12.0))
        .when(!glyph.is_empty(), |this| this.child(icon(glyph)))
        .child(div().min_w_0().truncate().child(label.into()))
}

pub fn primary(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    labeled(id, glyph, label, theme)
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .active(|style| style.bg(theme.text).text_color(theme.background))
}

pub fn secondary(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    labeled(id, glyph, label, theme).border_1().border_color(theme.border).active(|style| style.bg(theme.hover))
}

pub fn section(text: impl Into<SharedString>, theme: &Theme) -> Div {
    group("", text, None, theme.muted, theme)
}

pub fn group(
    glyph: &'static str,
    title: impl Into<SharedString>,
    count: Option<usize>,
    color: Hsla,
    theme: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .pt(px(18.0))
        .pb(px(7.0))
        .border_b_1()
        .border_color(theme.border)
        .text_size(small())
        .text_color(theme.muted)
        .when(!glyph.is_empty(), |this| this.child(icon(nucli_core::spinner::text(glyph)).text_color(color)))
        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).text_color(color).child(title.into()))
        .children(count.map(|count| div().flex_none().child(count.to_string())))
}

pub fn badge(count: usize, theme: &Theme) -> Div {
    div()
        .flex_none()
        .min_w(px(15.0))
        .h(px(14.0))
        .px(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.orange)
        .text_color(theme.background)
        .text_size(rems(0.67))
        .font_weight(FontWeight::BOLD)
        .child(count.to_string())
}

pub fn row(id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
    focusable(id, theme)
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(ROW))
        .px(px(16.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .active(|style| style.bg(theme.hover))
}

pub fn icon(glyph: impl IntoElement) -> Div {
    div().flex_none().w(rems(1.15)).flex().justify_center().child(glyph)
}

pub fn mark(glyph: impl IntoElement, color: Hsla) -> Div {
    div().flex_none().w(px(20.0)).flex().justify_center().text_size(rems(1.13)).text_color(color).child(glyph)
}

pub fn lines(title: impl Into<SharedString>, detail: impl Into<SharedString>, theme: &Theme) -> Div {
    let detail = detail.into();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(div().truncate().child(title.into()))
        .when(!detail.is_empty(), |this| {
            this.child(div().truncate().text_size(small()).text_color(theme.muted).child(detail))
        })
}

pub fn hint(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div().px(px(16.0)).py(px(8.0)).text_size(small()).text_color(theme.muted).child(text.into())
}

pub fn empty(glyph: &'static str, title: &'static str, detail: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .px(px(32.0))
        .pt(px(72.0))
        .pb(px(24.0))
        .text_center()
        .child(div().text_size(rems(2.2)).line_height(rems(3.0)).text_color(theme.faint).child(glyph))
        .child(div().child(title))
        .child(div().text_size(small()).text_color(theme.muted).child(detail.into()))
}

pub fn choice(on: bool, theme: &Theme) -> Div {
    div().flex_none().text_color(if on { theme.accent } else { theme.faint }).child(icons::checkbox(on))
}

pub fn segments(theme: &Theme) -> Stateful<Div> {
    div()
        .id("segments")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .h(px(46.0))
        .px(px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .overflow_x_scroll()
}

pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: usize,
    on: bool,
    theme: &Theme,
) -> Stateful<Div> {
    focusable(id, theme)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.0))
        .h(px(32.0))
        .px(px(9.0))
        .text_size(rems(0.92))
        .text_color(if on { theme.on_accent } else { theme.muted })
        .when(on, |this| this.bg(theme.accent))
        .child(label.into())
        .when(count > 0, |this| this.child(count.to_string()))
}

pub fn diff(added: usize, removed: usize, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(6.0))
        .text_size(small())
        .when(added > 0, |this| this.child(div().text_color(theme.green).child(format!("+{added}"))))
        .when(removed > 0, |this| this.child(div().text_color(theme.red).child(format!("-{removed}"))))
}

pub fn label_value(label: &'static str, value: impl IntoElement, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_h(px(ROW))
        .px(px(16.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().w(px(110.0)).text_color(theme.muted).child(label))
        .child(div().flex_1().min_w_0().child(value))
}

pub fn count(number: usize, noun: &str) -> String {
    if number == 1 { format!("1 {noun}") } else { format!("{number} {noun}s") }
}

pub fn motion() -> Animation {
    Animation::new(std::time::Duration::from_millis(220)).with_easing(gpui::ease_out_quint())
}
