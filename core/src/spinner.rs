use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Point, RenderOnce, SharedString, Styled,
    TextAlign, TransformationMatrix, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, px, radians,
    size,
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

const PASS: Duration = Duration::from_millis(2200);
const SHADE: f32 = 0.5;
const BEAM: f32 = 2.5;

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
enum Sign {
    Ring,
    Light,
}

#[derive(Clone, Copy, PartialEq)]
struct Place {
    sign: Sign,
    area: Bounds<Pixels>,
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
            later |= !spot.lifted && !hidden && spot.place.drawn_by_window();
        }
        (soon, later)
    }
}

impl Place {
    fn new(sign: Sign, area: Bounds<Pixels>, color: Hsla, window: &Window) -> Place {
        Place { sign, area, seen: area.intersect(&window.content_mask().bounds), color }
    }

    fn drawn_by_window(&self) -> bool {
        self.sign == Sign::Ring || !layer::WORKS
    }
}

fn points(seen: Bounds<Pixels>) -> Vec<Point<Pixels>> {
    let inner = seen.inset(px(1.0).min(seen.size.width / 4.0).min(seen.size.height / 4.0));
    let steps = (f32::from(inner.size.width) / 16.0).ceil().max(1.0);
    let columns = (0..=steps as usize).map(|step| inner.left() + inner.size.width * (step as f32 / steps));
    let edges = columns.flat_map(|x| [point(x, inner.top()), point(x, inner.bottom())]);
    std::iter::once(inner.center()).chain(edges).collect()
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

pub fn loading(word: impl Into<SharedString>) -> Loading {
    Loading(word.into())
}

#[derive(IntoElement)]
pub struct Loading(SharedString);

impl RenderOnce for Loading {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let word = cx.reduce_motion().then(|| div().min_w_0().child(self.0.to_lowercase()));
        div().flex().gap(px(6.0)).child(div().flex_none().child(spinner())).children(word)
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
        let place = Place::new(Sign::Ring, hitbox.bounds, window.text_style().color, window);
        if cx.reduce_motion() {
            draw(&place, 0.0, window, cx);
        } else if STAGE.with(|stage| stage.borrow().0.borrow_mut().drawn(place, hitbox.clone())) {
            draw(&place, turned(), window, cx);
        }
    }
}

pub fn lit(text: impl IntoElement, background: Hsla) -> Lit {
    Lit(text.into_any_element(), background)
}

pub struct Lit(AnyElement, Hsla);

impl IntoElement for Lit {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Lit {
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
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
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
        self.0.paint(window, cx);
        if cx.reduce_motion() || hitbox.bounds.is_empty() {
            return;
        }
        let place = Place::new(Sign::Light, hitbox.bounds, self.1.opacity(SHADE), window);
        let window_draws = STAGE.with(|stage| stage.borrow().0.borrow_mut().drawn(place, hitbox.clone()));
        if window_draws && place.drawn_by_window() {
            shade(&place, window);
        }
    }
}

fn beam(place: &Place) -> (Pixels, Pixels) {
    let half = place.area.size.height * BEAM;
    (half, (place.area.size.width + half * 2.0))
}

fn shade(place: &Place, window: &mut Window) {
    let passed = START.elapsed().as_secs_f32() % PASS.as_secs_f32() / PASS.as_secs_f32();
    let (half, way) = beam(place);
    let (area, dark, clear) = (place.area, place.color, place.color.opacity(0.0));
    let middle = area.left() - half + way * passed;
    let ramp = |from, to| linear_gradient(90.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0));
    let parts = [
        (area.left().min(middle - half), middle - half, ramp(dark, dark)),
        (middle - half, middle, ramp(dark, clear)),
        (middle, middle + half, ramp(clear, dark)),
        (middle + half, area.right().max(middle + half), ramp(dark, dark)),
    ];
    window.with_content_mask(Some(ContentMask { bounds: place.seen }), |window| {
        for (left, right, color) in parts {
            let bounds = Bounds::from_corners(point(left, area.top()), point(right, area.bottom()));
            window.paint_quad(fill(bounds, color));
        }
    });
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
    let center = place.area.center().scale(window.scale_factor());
    let turn = TransformationMatrix::unit()
        .translate(center)
        .rotate(radians(turned * std::f32::consts::TAU))
        .translate(place.area.center().scale(-window.scale_factor()));
    let _ = window.paint_svg(place.area, "spinner".into(), Some(art.as_bytes()), turn, place.color, cx);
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
    use gpui::{Bounds, Hsla, Pixels, Rgba, Window};
    use objc::runtime::{NO, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{ARC, LINE, PASS, Place, RING, START, Sign, TRACK, TURN};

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
        moving: *mut Object,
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
                let animation: *mut Object = msg_send![self.moving, animationForKey: key];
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
            let (seen, area) = (flat(place.seen, height), flat(place.area, height));
            let origin = CGPoint::new(area.origin.x - seen.origin.x, area.origin.y - seen.origin.y);
            unsafe {
                let base: *mut Object = msg_send![view, layer];
                if base.is_null() {
                    return None;
                }
                let clip: *mut Object = msg_send![class!(CALayer), new];
                let mut layer = Layer { clip, moving: std::ptr::null_mut() };
                let _: () = msg_send![clip, setFrame: seen];
                let _: () = msg_send![clip, setMasksToBounds: YES];
                let area = CGRect::new(&origin, &area.size);
                layer.moving = match place.sign {
                    Sign::Ring => ring(clip, area, place, f64::from(window.scale_factor())),
                    Sign::Light => light(clip, area, place),
                };
                at_once(|| {
                    let _: () = msg_send![base, addSublayer: clip];
                });
                Some(layer)
            }
        }
    }

    unsafe fn text(text: &std::ffi::CStr) -> *mut Object {
        unsafe { msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()] }
    }

    unsafe fn number(value: f64) -> *mut Object {
        unsafe { msg_send![class!(NSNumber), numberWithDouble: value] }
    }

    fn painted(color: Hsla, strength: f64) -> *mut std::ffi::c_void {
        let color = Rgba::from(color);
        let [red, green, blue, alpha] = [color.r, color.g, color.b, color.a].map(f64::from);
        unsafe { CGColorCreateSRGB(red, green, blue, alpha * strength) }
    }

    unsafe fn repeat(layer: *mut Object, path: &std::ffi::CStr, from: f64, to: f64, every: f64) {
        unsafe {
            let turn: *mut Object = msg_send![class!(CABasicAnimation), animationWithKeyPath: text(path)];
            let _: () = msg_send![turn, setFromValue: number(from)];
            let _: () = msg_send![turn, setToValue: number(to)];
            let _: () = msg_send![turn, setDuration: every];
            let _: () = msg_send![turn, setRepeatCount: f32::INFINITY];
            let _: () = msg_send![turn, setBeginTime: CACurrentMediaTime() - START.elapsed().as_secs_f64()];
            let _: () = msg_send![turn, setRemovedOnCompletion: NO];
            let _: () = msg_send![turn, setPreferredFrameRateRange: Rates { least: RATE, most: RATE, preferred: RATE }];
            let _: () = msg_send![layer, addAnimation: turn forKey: text(c"turn")];
        }
    }

    unsafe fn ring(clip: *mut Object, area: CGRect, place: &Place, scale: f64) -> *mut Object {
        let side = area.size.width;
        let unit = side / 2.0 / f64::from(RING + LINE);
        let turn = std::f64::consts::TAU;
        let center = CGPoint::new(area.origin.x + side / 2.0, area.origin.y + side / 2.0);
        unsafe {
            let shape = |part: f32, strength: f32| -> *mut Object {
                let shape: *mut Object = msg_send![class!(CAShapeLayer), layer];
                let _: () = msg_send![shape, setBounds: CGRect::new(&CGPoint::new(0.0, 0.0), &area.size)];
                let _: () = msg_send![shape, setPosition: center];
                let (middle, radius) = (side / 2.0, unit * f64::from(RING));
                let way = if DOWN { 1.0 } else { -1.0 };
                let from = way * turn / 4.0;
                let to = from + way * turn * f64::from(part);
                let path = CGPathCreateMutable();
                CGPathAddArc(path, std::ptr::null(), middle, middle, radius, from, to, !DOWN);
                let _: () = msg_send![shape, setPath: path];
                CGPathRelease(path);
                let stroke = painted(place.color, f64::from(strength));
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
            shape(1.0, TRACK);
            let arc = shape(ARC, 1.0);
            repeat(arc, c"transform.rotation.z", 0.0, if DOWN { turn } else { -turn }, TURN.as_secs_f64());
            arc
        }
    }

    unsafe fn light(clip: *mut Object, area: CGRect, place: &Place) -> *mut Object {
        let (half, way) = super::beam(place);
        let (half, way) = (f64::from(f32::from(half)), f64::from(f32::from(way)));
        let size = CGSize::new(way * 2.0, area.size.height);
        let edge = half / size.width;
        unsafe {
            let shade: *mut Object = msg_send![class!(CAGradientLayer), layer];
            let _: () = msg_send![shade, setBounds: CGRect::new(&CGPoint::new(0.0, 0.0), &size)];
            let from = area.origin.x - half;
            let _: () = msg_send![shade, setPosition: CGPoint::new(from, area.origin.y + size.height / 2.0)];
            let _: () = msg_send![shade, setStartPoint: CGPoint::new(0.0, 0.5)];
            let _: () = msg_send![shade, setEndPoint: CGPoint::new(1.0, 0.5)];
            let colors: *mut Object = msg_send![class!(NSMutableArray), array];
            let stops: *mut Object = msg_send![class!(NSMutableArray), array];
            for (at, strength) in [(0.0, 1.0), (0.5 - edge, 1.0), (0.5, 0.0), (0.5 + edge, 1.0), (1.0, 1.0)] {
                let color = painted(place.color, strength);
                let _: () = msg_send![colors, addObject: color];
                CGColorRelease(color);
                let _: () = msg_send![stops, addObject: number(at)];
            }
            let _: () = msg_send![shade, setColors: colors];
            let _: () = msg_send![shade, setLocations: stops];
            let _: () = msg_send![clip, addSublayer: shade];
            repeat(shade, c"position.x", from, from + way, PASS.as_secs_f64());
            let dusk: *mut Object = msg_send![class!(CABasicAnimation), animationWithKeyPath: text(c"opacity")];
            let _: () = msg_send![dusk, setFromValue: number(0.0)];
            let _: () = msg_send![dusk, setToValue: number(1.0)];
            let _: () = msg_send![dusk, setDuration: 0.3f64];
            let _: () = msg_send![clip, addAnimation: dusk forKey: text(c"dusk")];
            shade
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
        assert_eq!((points(seen)[0], points(seen).len()), (seen.center(), 5));
        assert_eq!(points(Bounds::new(seen.origin, size(px(66.0), px(8.0)))).len(), 11);
        assert!(points(Bounds::new(point(px(0.0), px(0.0)), size(px(1.0), px(8.0)))).iter().all(|at| at.x < px(1.0)));
    }
}
