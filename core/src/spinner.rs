use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    IntoElement, LayoutId, ParentElement, Pixels, Point, SharedString, Styled, TextAlign, TransformationMatrix, Window,
    canvas, div, point, px, radians, size,
};

use crate::icons;

pub const MARK: &str = icons::SPINNER[0];

const TURN: Duration = Duration::from_millis(900);
const SETTLED: Duration = Duration::from_millis(250);
const STEP: Duration = Duration::from_millis(12);

const RING: f32 = 0.285;
const LINE: f32 = 0.1;
const ARC: f32 = 0.3;
const TRACK: f32 = 0.25;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

thread_local! {
    static STAGE: RefCell<Stage> = RefCell::default();
}

#[derive(Clone, Default)]
struct Stage(Rc<RefCell<Spots>>);

#[derive(Default)]
struct Spots {
    last: Vec<Spot>,
    now: Vec<Spot>,
    covers: Vec<(usize, Bounds<Pixels>)>,
    frame: (Pixels, f32),
    waiting: bool,
}

struct Spot {
    place: Place,
    since: Instant,
    hitbox: Hitbox,
    layer: Option<layer::Layer>,
    lifted: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Place {
    ring: Bounds<Pixels>,
    seen: Bounds<Pixels>,
    color: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    Keep,
    Lift,
    Lower,
    Drop,
}

fn next(free: bool, layer: bool, lifted: bool) -> Next {
    match (free, layer, lifted) {
        (true, _, false) => Next::Lift,
        (false, true, true) => Next::Lower,
        (false, true, false) => Next::Drop,
        _ => Next::Keep,
    }
}

impl Spots {
    fn begin(&mut self, frame: (Pixels, f32)) {
        self.last = std::mem::take(&mut self.now);
        self.covers.clear();
        if self.frame != frame {
            self.frame = frame;
            self.last.clear();
        }
    }

    fn drawn(&mut self, place: Place, hitbox: Hitbox) -> bool {
        let old = self.last.iter().position(|spot| spot.place == place).map(|at| self.last.swap_remove(at));
        let spot = match old {
            Some(old) => Spot { hitbox, ..old },
            None => Spot { place, since: Instant::now(), hitbox, layer: None, lifted: false },
        };
        let lifted = spot.lifted;
        self.now.push(spot);
        !lifted
    }

    fn settle(&mut self, dragging: bool, window: &Window) -> (bool, bool) {
        self.last.clear();
        let (mut soon, mut later) = (false, false);
        for (index, spot) in self.now.iter_mut().enumerate() {
            let seen = spot.place.seen;
            if seen.is_empty() {
                spot.layer = None;
                spot.lifted = false;
                continue;
            }
            if spot.lifted && spot.layer.as_ref().is_some_and(|layer| !layer.turning()) {
                spot.layer = None;
                spot.lifted = false;
                soon = true;
            }
            let covers = || self.covers.iter().filter(|(after, _)| *after > index).map(|(_, cover)| cover);
            let over = covers().any(|cover| !cover.intersect(&seen).is_empty());
            let hidden = covers().any(|cover| cover.intersect(&seen) == seen);
            let clear = !dragging && !over && points(seen).iter().all(|at| spot.hitbox.is_hovered_at(*at, window));
            let settled = spot.since.elapsed() >= SETTLED;
            match next(clear && settled && layer::WORKS, spot.layer.is_some(), spot.lifted) {
                Next::Keep => {}
                Next::Lift => {
                    if spot.layer.is_none() {
                        spot.layer = layer::Layer::new(&spot.place, window);
                    }
                    spot.lifted = spot.layer.is_some();
                    soon |= spot.lifted;
                }
                Next::Lower => {
                    spot.lifted = false;
                    soon = true;
                }
                Next::Drop => spot.layer = None,
            }
            soon |= !settled && !hidden;
            later |= !spot.lifted && !hidden;
        }
        (soon, later)
    }
}

fn points(seen: Bounds<Pixels>) -> [Point<Pixels>; 5] {
    let inner = seen.inset(px(1.0).min(seen.size.width / 4.0).min(seen.size.height / 4.0));
    [inner.center(), inner.origin, inner.top_right(), inner.bottom_left(), inner.bottom_right()]
}

pub fn begin_draw(window: &mut Window, cx: &mut App) {
    let stage = window.use_keyed_state("spinner-stage", cx, |_, _| Stage::default()).read(cx).clone();
    stage.0.borrow_mut().begin((window.viewport_size().height, window.scale_factor()));
    STAGE.with(|current| *current.borrow_mut() = stage.clone());
    window.defer(cx, move |window, cx| settle(stage, window, cx));
}

fn settle(stage: Stage, window: &mut Window, cx: &mut App) {
    let (soon, later) = stage.0.borrow_mut().settle(cx.has_active_drag(), window);
    if soon {
        window.on_next_frame(|window, _| window.refresh());
    } else if later && !std::mem::replace(&mut stage.0.borrow_mut().waiting, true) {
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(STEP).await;
                stage.0.borrow_mut().waiting = false;
                let _ = cx.update(|window, _| window.refresh());
            })
            .detach();
    }
}

pub fn cover() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds, _, _, _| {
            STAGE.with(|stage| {
                let stage = stage.borrow();
                let mut spots = stage.0.borrow_mut();
                let after = spots.now.len();
                spots.covers.push((after, bounds));
            })
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn text(text: impl Into<SharedString>) -> AnyElement {
    let text = text.into();
    match text.strip_prefix(MARK) {
        Some("") => spinner().into_any_element(),
        Some(rest) => {
            let rest = SharedString::from(rest.to_string());
            div()
                .flex()
                .min_w_0()
                .child(div().flex_none().child(spinner()))
                .child(div().min_w_0().child(rest))
                .into_any_element()
        }
        None => text.into_any_element(),
    }
}

pub fn spinner() -> Spinner {
    Spinner(" ".into_any_element())
}

pub struct Spinner(AnyElement);

impl IntoElement for Spinner {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Spinner {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.0.prepaint(window, cx);
        window.insert_hitbox(ring(bounds, window), HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let ring = hitbox.bounds;
        let place =
            Place { ring, seen: ring.intersect(&window.content_mask().bounds), color: window.text_style().color };
        if cx.reduce_motion() {
            draw(&place, 0.0, window, cx);
        } else if STAGE.with(|stage| stage.borrow().0.borrow_mut().drawn(place, hitbox.clone())) {
            draw(&place, turned(), window, cx);
        }
    }
}

fn ring(bounds: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
    let scale = window.scale_factor();
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let em = f32::from(font_size);
    let font = window.text_system().resolve_font(&style.font());
    let cell = window.text_system().ch_advance(font, font_size).unwrap_or(bounds.size.width);
    let half = (em * (RING + LINE) * scale).ceil() / scale;
    let snap = |at: Pixels| px((f32::from(at) * scale).round() / scale);
    let center = point(snap(middle(bounds, cell, style.text_align)), snap(bounds.center().y));
    Bounds::new(center - point(px(half), px(half)), size(px(half * 2.0), px(half * 2.0)))
}

fn middle(bounds: Bounds<Pixels>, cell: Pixels, align: TextAlign) -> Pixels {
    match align {
        TextAlign::Left => bounds.left() + cell / 2.0,
        TextAlign::Center => bounds.center().x,
        TextAlign::Right => bounds.right() - cell / 2.0,
    }
}

fn turned() -> f32 {
    START.elapsed().as_secs_f32() % TURN.as_secs_f32() / TURN.as_secs_f32()
}

fn draw(place: &Place, turned: f32, window: &mut Window, cx: &App) {
    let radius = 100.0 * RING / (RING + LINE);
    let end = ARC * std::f32::consts::TAU;
    let (x, y) = (100.0 + radius * end.sin(), 100.0 - radius * end.cos());
    let (top, line) = (100.0 - radius, 100.0 * LINE / (RING + LINE));
    let art = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200" fill="none" stroke="black" stroke-width="{line}" stroke-linecap="round"><circle cx="100" cy="100" r="{radius}" stroke-opacity="{TRACK}"/><path d="M100 {top}A{radius} {radius} 0 0 1 {x} {y}"/></svg>"#
    );
    let center = place.ring.center().scale(window.scale_factor());
    let turn = TransformationMatrix::unit()
        .translate(center)
        .rotate(radians(turned * std::f32::consts::TAU))
        .translate(place.ring.center().scale(-window.scale_factor()));
    let _ = window.paint_svg(place.ring, "spinner".into(), Some(art.as_bytes()), turn, place.color, cx);
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
mod layer {
    pub const WORKS: bool = false;

    pub struct Layer;

    impl Layer {
        pub fn new(_: &super::Place, _: &gpui::Window) -> Option<Layer> {
            None
        }

        pub fn turning(&self) -> bool {
            false
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[allow(unexpected_cfgs)]
mod layer {
    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
    use gpui::{Bounds, Pixels, Rgba, Window};
    use objc::runtime::{NO, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{ARC, LINE, Place, RING, START, TRACK, TURN};

    pub const WORKS: bool = true;
    const RATE: f32 = 60.0;
    const DOWN: bool = cfg!(target_os = "ios");

    fn view(window: &Window) -> Option<*mut Object> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr() as *mut Object),
            #[cfg(target_os = "ios")]
            RawWindowHandle::UiKit(handle) => Some(handle.ui_view.as_ptr() as *mut Object),
            _ => None,
        }
    }

    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {
        fn CACurrentMediaTime() -> f64;
        fn CGPathCreateMutable() -> *mut std::ffi::c_void;
        fn CGPathAddArc(
            path: *mut std::ffi::c_void,
            transform: *const std::ffi::c_void,
            x: f64,
            y: f64,
            radius: f64,
            start: f64,
            end: f64,
            clockwise: bool,
        );
        fn CGPathRelease(path: *mut std::ffi::c_void);
        fn CGColorCreateSRGB(red: f64, green: f64, blue: f64, alpha: f64) -> *mut std::ffi::c_void;
        fn CGColorRelease(color: *mut std::ffi::c_void);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rates {
        least: f32,
        most: f32,
        preferred: f32,
    }

    pub struct Layer {
        clip: *mut Object,
        arc: *mut Object,
    }

    unsafe fn at_once(change: impl FnOnce()) {
        unsafe {
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: YES];
            change();
            let _: () = msg_send![class!(CATransaction), commit];
        }
    }

    impl Drop for Layer {
        fn drop(&mut self) {
            unsafe {
                at_once(|| {
                    let _: () = msg_send![self.clip, removeFromSuperlayer];
                });
                let _: () = msg_send![self.clip, release];
            }
        }
    }

    impl Layer {
        pub fn turning(&self) -> bool {
            unsafe {
                let key: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"turn".as_ptr()];
                let animation: *mut Object = msg_send![self.arc, animationForKey: key];
                !animation.is_null()
            }
        }

        pub fn new(place: &Place, window: &Window) -> Option<Layer> {
            let view = view(window)?;
            let height = f64::from(f32::from(window.viewport_size().height));
            let flat = |bounds: Bounds<Pixels>, top: f64| {
                let [x, y, width, tall] = [bounds.left(), bounds.bottom(), bounds.size.width, bounds.size.height]
                    .map(|at| f64::from(f32::from(at)));
                let y = if DOWN { y - tall } else { top - y };
                CGRect::new(&CGPoint::new(x, y), &CGSize::new(width, tall))
            };
            let (seen, ring) = (flat(place.seen, height), flat(place.ring, height));
            let side = ring.size.width;
            let unit = side / 2.0 / f64::from(RING + LINE);
            let color = Rgba::from(place.color);
            let [red, green, blue, alpha] = [color.r, color.g, color.b, color.a].map(f64::from);
            let turn = std::f64::consts::TAU;
            unsafe {
                let text = |text: &std::ffi::CStr| -> *mut Object {
                    msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()]
                };
                let base: *mut Object = msg_send![view, layer];
                if base.is_null() {
                    return None;
                }
                let clip: *mut Object = msg_send![class!(CALayer), new];
                let mut layer = Layer { clip, arc: std::ptr::null_mut() };
                let _: () = msg_send![clip, setFrame: seen];
                let _: () = msg_send![clip, setMasksToBounds: YES];
                let center = CGPoint::new(
                    ring.origin.x - seen.origin.x + side / 2.0,
                    ring.origin.y - seen.origin.y + side / 2.0,
                );
                let scale = f64::from(window.scale_factor());
                let shape = |part: f32, alpha: f64| -> *mut Object {
                    let shape: *mut Object = msg_send![class!(CAShapeLayer), layer];
                    let _: () = msg_send![shape, setBounds: CGRect::new(&CGPoint::new(0.0, 0.0), &ring.size)];
                    let _: () = msg_send![shape, setPosition: center];
                    let (middle, radius) = (side / 2.0, unit * f64::from(RING));
                    let way = if DOWN { 1.0 } else { -1.0 };
                    let from = way * turn / 4.0;
                    let to = from + way * turn * f64::from(part);
                    let path = CGPathCreateMutable();
                    CGPathAddArc(path, std::ptr::null(), middle, middle, radius, from, to, !DOWN);
                    let _: () = msg_send![shape, setPath: path];
                    CGPathRelease(path);
                    let stroke = CGColorCreateSRGB(red, green, blue, alpha);
                    let _: () = msg_send![shape, setStrokeColor: stroke];
                    CGColorRelease(stroke);
                    let none: *mut Object = std::ptr::null_mut();
                    let _: () = msg_send![shape, setFillColor: none];
                    let _: () = msg_send![shape, setLineWidth: unit * f64::from(LINE)];
                    let _: () = msg_send![shape, setLineCap: text(c"round")];
                    let _: () = msg_send![shape, setContentsScale: scale];
                    let _: () = msg_send![shape, setRasterizationScale: scale];
                    let _: () = msg_send![shape, setShouldRasterize: YES];
                    let _: () = msg_send![clip, addSublayer: shape];
                    shape
                };
                shape(1.0, alpha * f64::from(TRACK));
                let arc = shape(ARC, alpha);
                let spin: *mut Object =
                    msg_send![class!(CABasicAnimation), animationWithKeyPath: text(c"transform.rotation.z")];
                let number = |value: f64| -> *mut Object { msg_send![class!(NSNumber), numberWithDouble: value] };
                let _: () = msg_send![spin, setFromValue: number(0.0)];
                let _: () = msg_send![spin, setToValue: number(if DOWN { turn } else { -turn })];
                let _: () = msg_send![spin, setDuration: TURN.as_secs_f64()];
                let _: () = msg_send![spin, setRepeatCount: f32::INFINITY];
                let _: () = msg_send![spin, setBeginTime: CACurrentMediaTime() - START.elapsed().as_secs_f64()];
                let _: () = msg_send![spin, setRemovedOnCompletion: NO];
                let _: () =
                    msg_send![spin, setPreferredFrameRateRange: Rates { least: RATE, most: RATE, preferred: RATE }];
                let _: () = msg_send![arc, addAnimation: spin forKey: text(c"turn")];
                layer.arc = arc;
                at_once(|| {
                    let _: () = msg_send![base, addSublayer: clip];
                });
                Some(layer)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spinner_is_always_drawn_by_the_window_or_by_its_layer() {
        assert_eq!(next(true, false, false), Next::Lift);
        assert_eq!(next(true, true, true), Next::Keep);
        assert_eq!(next(false, true, true), Next::Lower);
        assert_eq!(next(false, true, false), Next::Drop);
        assert_eq!(next(true, true, false), Next::Lift);
        assert_eq!(next(false, false, false), Next::Keep);
    }

    #[test]
    fn a_spinner_in_a_wide_slot_sits_where_a_glyph_would() {
        let slot = Bounds::new(point(px(10.0), px(0.0)), size(px(20.0), px(16.0)));
        assert_eq!(middle(slot, px(8.0), TextAlign::Left), px(14.0));
        assert_eq!(middle(slot, px(8.0), TextAlign::Center), px(20.0));
        assert_eq!(middle(slot, px(8.0), TextAlign::Right), px(26.0));
    }

    #[test]
    fn a_cover_is_tested_at_the_middle_and_inside_every_corner() {
        let seen = Bounds::new(point(px(10.0), px(20.0)), size(px(8.0), px(8.0)));
        assert!(points(seen).iter().all(|at| seen.contains(at)));
        assert_eq!(points(seen)[0], seen.center());
        assert!(points(Bounds::new(point(px(0.0), px(0.0)), size(px(1.0), px(8.0)))).iter().all(|at| at.x < px(1.0)));
    }
}
