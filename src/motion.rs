use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, AnyElement, App, Bounds, ContentMask, Div, Element, ElementId,
    GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Point, SharedString,
    SpringAnimation, SpringConfig, Styled, Window, black, canvas, div, ease_out_quint, point, px,
};

use crate::settings::Settings;

pub const FAST: Duration = Duration::from_millis(90);
pub const BASE: Duration = Duration::from_millis(140);
pub const SLOW: Duration = Duration::from_millis(200);

const LEAVE: Duration = Duration::from_millis(110);
const SLIDE: Duration = Duration::from_millis(190);

pub const NEAR: Pixels = px(4.0);
pub const FAR: Pixels = px(10.0);

const GLIDE: SpringConfig = SpringConfig::new(1700.0, 82.0, 1.0);
const PULL: f32 = 41.0;
const LEAD: f32 = 0.06;

pub fn init(cx: &mut App) {
    follow(cx);
    cx.observe_global::<Settings>(follow).detach();
}

fn follow(cx: &mut App) {
    cx.set_reduce_motion(crate::settings::get(cx).reduce_motion);
}

pub trait Appear: Styled + IntoElement + Sized + 'static {
    fn appear(self, id: impl Into<ElementId>, duration: Duration, rise: Pixels) -> AnimationElement<Self> {
        let animation = Animation::new(duration).with_easing(ease);
        self.with_animation(id, animation, move |this, delta| place(this, delta, rise))
    }
}

impl<E: Styled + IntoElement + 'static> Appear for E {}

pub fn glide(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(GLIDE).to(target)
}

pub fn since<E: Styled>(element: E, born: Instant, rise: Pixels, window: &mut Window, cx: &App) -> E {
    if born.elapsed() >= SLOW || cx.reduce_motion() {
        return element;
    }
    window.request_animation_frame();
    place(element, eased(born, SLOW), rise)
}

pub fn born<E: Styled>(element: E, born: Option<Instant>, duration: Duration, rise: Pixels) -> E {
    match born.filter(|born| born.elapsed() < duration) {
        Some(born) => place(element, eased(born, duration), rise),
        None => element,
    }
}

pub fn eased(born: Instant, duration: Duration) -> f32 {
    ease((born.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0))
}

pub fn slide(passed: Duration) -> f32 {
    let pulled = PULL * passed.as_secs_f32();
    if passed < SLIDE { (1.0 + pulled) * (-pulled).exp() } else { 0.0 }
}

fn ease(done: f32) -> f32 {
    ease_out_quint()(LEAD + (1.0 - LEAD) * done)
}

fn place<E: Styled>(element: E, delta: f32, rise: Pixels) -> E {
    element.opacity(delta).relative().top(rise * (1.0 - delta))
}

#[derive(Clone)]
pub struct Fade {
    open: bool,
    from: f32,
    turned: Option<Instant>,
    enter: Duration,
}

impl Default for Fade {
    fn default() -> Fade {
        Fade::new(FAST)
    }
}

impl Fade {
    pub fn new(enter: Duration) -> Fade {
        Fade { open: false, from: 0.0, turned: None, enter }
    }

    pub fn follow(&mut self, open: bool, window: &Window, cx: &App) -> Option<Pose> {
        self.turn(open, cx.reduce_motion(), Instant::now());
        if self.turned.is_some() {
            window.request_animation_frame();
        }
        self.pose()
    }

    pub fn pose(&self) -> Option<Pose> {
        let level = self.level(Instant::now());
        (self.open || self.turned.is_some()).then_some(Pose { level, open: self.open })
    }

    pub fn restart(&mut self) {
        (self.open, self.from, self.turned) = (false, 0.0, None);
    }

    fn turn(&mut self, open: bool, still: bool, now: Instant) {
        if self.open != open {
            (self.from, self.open, self.turned) = (self.level(now), open, Some(now));
        }
        if still || self.turned.is_some_and(|turned| now.duration_since(turned) >= self.length()) {
            self.turned = None;
        }
    }

    fn length(&self) -> Duration {
        if self.open { self.enter } else { LEAVE }
    }

    fn level(&self, now: Instant) -> f32 {
        let target = if self.open { 1.0 } else { 0.0 };
        let Some(turned) = self.turned else { return target };
        let done = (now.duration_since(turned).as_secs_f32() / self.length().as_secs_f32()).min(1.0);
        let done = if self.open { ease_out_quint()(done) } else { 1.0 - (1.0 - done).powi(2) };
        self.from + (target - self.from) * done
    }
}

#[derive(Clone, Default)]
pub struct Kept<T> {
    fade: Fade,
    value: Option<T>,
}

impl<T: Clone> Kept<T> {
    pub fn new(enter: Duration) -> Kept<T> {
        Kept { fade: Fade::new(enter), value: None }
    }

    pub fn follow(
        &mut self,
        value: Option<&T>,
        same: impl Fn(&T, &T) -> bool,
        window: &Window,
        cx: &App,
    ) -> Option<(T, Pose)> {
        if let Some(value) = value {
            if !self.fade.open && self.value.as_ref().is_some_and(|old| !same(old, value)) {
                self.fade.restart();
            }
            self.value = Some(value.clone());
        }
        let pose = self.fade.follow(value.is_some(), window, cx);
        if pose.is_none() {
            self.value = None;
        }
        self.value.clone().zip(pose)
    }
}

pub struct Trail<T> {
    last: Vec<T>,
    gone: Vec<(usize, T, Fade)>,
}

impl<T> Default for Trail<T> {
    fn default() -> Trail<T> {
        Trail { last: Vec::new(), gone: Vec::new() }
    }
}

impl<T: Clone> Trail<T> {
    pub fn follow(
        &mut self,
        now: &[T],
        same: impl Fn(&T, &T) -> bool,
        window: &Window,
        cx: &App,
    ) -> Vec<(T, Option<Pose>)> {
        self.sort_out(now, same);
        self.gone.retain_mut(|(_, _, fade)| fade.follow(false, window, cx).is_some());
        let mut rows: Vec<_> = now.iter().map(|item| (item.clone(), None)).collect();
        for (at, item, fade) in &self.gone {
            rows.insert((*at).min(rows.len()), (item.clone(), fade.pose()));
        }
        rows
    }

    fn sort_out(&mut self, now: &[T], same: impl Fn(&T, &T) -> bool) {
        let left = |item: &T| !now.iter().any(|known| same(known, item));
        self.gone.retain(|(_, item, _)| left(item));
        let last = std::mem::replace(&mut self.last, now.to_vec());
        self.gone.extend(last.into_iter().enumerate().filter(|(_, item)| left(item)).map(|(at, item)| {
            let fade = Fade { open: true, ..Default::default() };
            (at, item, fade)
        }));
    }
}

#[derive(Clone, Copy)]
pub struct Pose {
    level: f32,
    pub open: bool,
}

impl Pose {
    pub fn place<E: Styled>(self, element: E, rise: Pixels) -> E {
        place(element, self.level, rise)
    }

    pub fn dim<E: Styled>(self, element: E, alpha: f32) -> E {
        element.bg(black().opacity(alpha * self.level))
    }

    pub fn veil(self, element: impl IntoElement) -> Veil {
        Veil { child: element.into_any_element(), open: self.open }
    }

    pub fn over(self, element: impl IntoElement) -> impl IntoElement {
        div().flex_none().h(px(0.0)).child(self.show(div().child(element), px(0.0)))
    }

    pub fn show(self, element: impl Styled + IntoElement, rise: Pixels) -> Veil {
        self.veil(self.place(element, rise))
    }
}

pub struct Veil {
    child: AnyElement,
    open: bool,
}

impl IntoElement for Veil {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Veil {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let nowhere = (!self.open).then(|| ContentMask { bounds: Bounds::default() });
        window.with_content_mask(nowhere, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[derive(Default)]
struct Seen {
    born: HashMap<SharedString, Option<Instant>>,
    order: Vec<SharedString>,
    drawn: bool,
}

impl Seen {
    fn arrive(&mut self, keys: &[SharedString], still: bool) -> Vec<Option<Instant>> {
        let new = keys.iter().filter(|key| !self.born.contains_key(*key)).count();
        let bulk = !self.drawn || (new > 1 && new == keys.len());
        let now = (!still && !bulk).then(Instant::now);
        let born: Vec<_> = keys.iter().map(|key| self.born.get(key).copied().unwrap_or(now)).collect();
        self.born = keys.iter().cloned().zip(born.iter().copied()).collect();
        self.drawn = true;
        born
    }

    fn rearranged(&mut self, keys: &[SharedString]) -> bool {
        let same = self.order == keys;
        if !same {
            self.order = keys.to_vec();
        }
        !same
    }
}

pub struct List {
    keys: Vec<SharedString>,
    born: Vec<Option<Instant>>,
    lane: Lane,
}

pub fn list(scope: impl Into<ElementId>, keys: Vec<SharedString>, window: &mut Window, cx: &mut App) -> List {
    listed(scope.into(), keys, false, window, cx)
}

pub fn strip(scope: impl Into<ElementId>, keys: Vec<SharedString>, window: &mut Window, cx: &mut App) -> List {
    listed(scope.into(), keys, true, window, cx)
}

fn listed(scope: ElementId, keys: Vec<SharedString>, strip: bool, window: &mut Window, cx: &mut App) -> List {
    let still = cx.reduce_motion();
    let lane_id = ElementId::NamedChild(Arc::new(scope.clone()), "lane".into());
    let seen = window.use_keyed_state(scope, cx, |_, _| Seen::default());
    let (born, rearranged) = seen.update(cx, |seen, _| (seen.arrive(&keys, still), seen.rearranged(&keys)));
    let rows = lane(lane_id, strip && !rearranged, window, cx);
    if !still && born.iter().flatten().any(|born| born.elapsed() < SLOW) {
        window.request_animation_frame();
    }
    List { keys, born, lane: rows }
}

impl List {
    pub fn mark(&self) -> impl IntoElement + use<> {
        self.lane.mark()
    }

    pub fn born(&self, index: usize) -> Option<Instant> {
        self.born.get(index).copied().flatten()
    }

    pub fn item(&self, index: usize, rise: Pixels, child: impl IntoElement) -> AnyElement {
        self.item_in(div().flex_none(), index, rise, child)
    }

    pub fn item_in(&self, wrapper: Div, index: usize, rise: Pixels, child: impl IntoElement) -> AnyElement {
        let Some(key) = self.keys.get(index) else { return child.into_any_element() };
        let shown = born(wrapper, self.born(index), BASE, rise).child(child);
        self.lane.slide(key.clone(), shown).into_any_element()
    }
}

pub fn changed(
    scope: impl Into<ElementId>,
    value: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Instant> {
    list(scope, vec![value.into()], window, cx).born(0)
}

pub fn blocks(
    scope: impl Into<ElementId>,
    rows: &mut Vec<AnyElement>,
    marks: Vec<(usize, String)>,
    gap: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(&(first, _)) = marks.first() else {
        list(scope, Vec::new(), window, cx);
        return;
    };
    let mut times = HashMap::new();
    let keys = marks
        .iter()
        .map(|(_, key)| {
            let time = times.entry(key).or_insert(0);
            *time += 1;
            SharedString::from(format!("{time}:{key}"))
        })
        .collect();
    let list = list(scope, keys, window, cx);
    let mut rest = rows.split_off(first.min(rows.len())).into_iter();
    rows.insert(0, list.mark().into_any_element());
    let ends = marks.iter().skip(1).map(|(start, _)| *start).chain([usize::MAX]);
    for (index, ((start, _), end)) in marks.iter().zip(ends).enumerate() {
        let block: Vec<_> = rest.by_ref().take(end - start).collect();
        if !block.is_empty() {
            rows.push(list.item(index, px(0.0), div().flex().flex_col().gap(gap).children(block)));
        }
    }
}

pub fn veil(born: Option<Instant>, color: Hsla) -> Option<Div> {
    let born = born.filter(|born| born.elapsed() < SLOW)?;
    let color = color.opacity(1.0 - eased(born, SLOW));
    Some(div().absolute().top_0().left_0().size_full().bg(color))
}

#[derive(Default)]
struct Spot {
    seen: u64,
    at: Option<Point<Pixels>>,
    width: Pixels,
    from: Point<Pixels>,
    moved: Option<Instant>,
    born: Option<Instant>,
}

impl Spot {
    fn settle(&mut self, at: Point<Pixels>, width: Pixels, still: bool, now: Instant) -> Point<Pixels> {
        if let Some(old) = self.at.replace(at)
            && (old - at).magnitude() > 0.5
        {
            self.from = old + self.left(now) - at;
            self.moved = (!still && self.width == width).then_some(now);
        }
        self.width = width;
        let left = self.left(now);
        if left == Point::default() {
            self.moved = None;
        }
        left
    }

    fn left(&self, now: Instant) -> Point<Pixels> {
        let left = self.moved.map_or(0.0, |moved| slide(now.duration_since(moved)));
        point(self.from.x * left, self.from.y * left)
    }
}

#[derive(Default)]
struct Spots {
    frame: Cell<Option<Bounds<Pixels>>>,
    drawn: Cell<u64>,
    still: Cell<bool>,
    known: RefCell<HashMap<SharedString, Spot>>,
}

#[derive(Clone, Default)]
pub struct Lane(Rc<Spots>);

pub fn lane(id: impl Into<ElementId>, still: bool, window: &mut Window, cx: &mut App) -> Lane {
    let lane = window.use_keyed_state(id, cx, |_, _| Lane::default()).read(cx).clone();
    let drawn = lane.0.drawn.get() + 1;
    lane.0.drawn.set(drawn);
    lane.0.still.set(still || cx.reduce_motion());
    lane.0.known.borrow_mut().retain(|_, spot| spot.seen + 1 == drawn);
    lane
}

impl Lane {
    pub fn mark(&self) -> impl IntoElement + use<> {
        let spots = self.0.clone();
        canvas(move |bounds, _, _| spots.frame.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(0.0))
    }

    pub fn item(&self, key: impl Into<SharedString>, element: impl IntoElement) -> Moving {
        self.moving(key.into(), |arrived| {
            (born(div(), arrived, BASE, px(0.0)).child(element).into_any_element(), arrived.is_some())
        })
    }

    pub fn slide(&self, key: impl Into<SharedString>, element: impl IntoElement) -> Moving {
        self.moving(key.into(), |_| (element.into_any_element(), false))
    }

    fn moving(&self, mut key: SharedString, wrap: impl FnOnce(Option<Instant>) -> (AnyElement, bool)) -> Moving {
        let (drawn, still) = (self.0.drawn.get(), self.0.still.get());
        let mut known = self.0.known.borrow_mut();
        while known.get(&key).is_some_and(|spot| spot.seen == drawn) {
            key = format!("{key}'").into();
        }
        let spot = known
            .entry(key.clone())
            .or_insert_with(|| Spot { born: (drawn > 1 && !still).then(Instant::now), ..Default::default() });
        spot.seen = drawn;
        spot.born = spot.born.filter(|born| born.elapsed() < BASE);
        let (child, fading) = wrap(spot.born);
        Moving { lane: self.clone(), key, child, fading }
    }
}

pub struct Moving {
    lane: Lane,
    key: SharedString,
    child: AnyElement,
    fading: bool,
}

impl IntoElement for Moving {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Moving {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let spots = &self.lane.0;
        let outer = spots.frame.get();
        let left = match (outer, spots.known.borrow_mut().get_mut(&self.key)) {
            (Some(outer), Some(spot)) => {
                spot.settle(bounds.origin - outer.origin, outer.size.width, spots.still.get(), Instant::now())
            }
            _ => Point::default(),
        };
        if self.fading || left != Point::default() {
            window.request_animation_frame();
        }
        spots.frame.set(outer.map(|_| Bounds::new(bounds.origin + left, bounds.size)));
        window.with_element_offset(left, |window| self.child.prepaint(window, cx));
        spots.frame.set(outer);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &[&'static str]) -> Vec<SharedString> {
        names.iter().map(|name| SharedString::from(*name)).collect()
    }

    #[test]
    fn only_what_is_added_to_a_drawn_list_arrives() {
        let mut seen = Seen::default();
        assert_eq!(seen.arrive(&keys(&["a", "b"]), false), [None, None]);
        let born = seen.arrive(&keys(&["a", "c", "b"]), false);
        assert!(born[0].is_none() && born[1].is_some() && born[2].is_none());
        assert_eq!(seen.arrive(&keys(&["a", "c"]), false)[1], born[1]);
        assert!(seen.rearranged(&keys(&["a", "c"])) && !seen.rearranged(&keys(&["a", "c"])));
        assert!(seen.rearranged(&keys(&["c", "a"])));
    }

    #[test]
    fn a_list_filled_at_once_stays_still() {
        let mut seen = Seen::default();
        seen.arrive(&[], false);
        assert_eq!(seen.arrive(&keys(&["a", "b"]), false), [None, None]);
        assert_eq!(seen.arrive(&keys(&["a", "b", "c"]), true), [None, None, None]);
    }

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_popup_that_opens_again_goes_on_from_where_it_was() {
        let start = Instant::now();
        let mut fade = Fade::new(BASE);
        fade.turn(true, false, start);
        assert_eq!(fade.level(start), 0.0);
        fade.turn(true, false, after(start, 200));
        assert_eq!((fade.level(after(start, 200)), fade.turned), (1.0, None));
        fade.turn(false, false, after(start, 300));
        let half = fade.level(after(start, 340));
        assert!(half > 0.1 && half < 0.9);
        fade.turn(true, false, after(start, 340));
        assert_eq!(fade.level(after(start, 340)), half);
        assert!(fade.level(after(start, 360)) > half);
    }

    #[test]
    fn a_closed_popup_ends_and_reduced_motion_ends_it_at_once() {
        let start = Instant::now();
        let mut fade = Fade::new(FAST);
        fade.turn(true, true, start);
        assert_eq!((fade.level(start), fade.turned), (1.0, None));
        fade.turn(false, false, start);
        assert!(fade.pose().is_some_and(|pose| !pose.open));
        fade.turn(false, false, after(start, 200));
        assert!(fade.pose().is_none());
        fade.turn(true, true, start);
        fade.turn(false, true, start);
        assert!(fade.pose().is_none());
    }

    #[test]
    fn a_removed_row_leaves_from_its_place_and_can_come_back() {
        let mut trail = Trail::default();
        let same = |a: &&str, b: &&str| a == b;
        trail.sort_out(&["mint", "sage", "thyme"], same);
        assert!(trail.gone.is_empty());
        trail.sort_out(&["mint", "thyme"], same);
        assert_eq!(trail.gone.iter().map(|(at, item, _)| (*at, *item)).collect::<Vec<_>>(), [(1, "sage")]);
        trail.sort_out(&["mint", "thyme"], same);
        assert_eq!(trail.gone.len(), 1);
        trail.sort_out(&["mint", "sage", "thyme"], same);
        assert!(trail.gone.is_empty());
    }

    #[test]
    fn a_moved_row_starts_at_its_old_place_and_turns_midway() {
        let start = Instant::now();
        let at = |y: f32| point(px(0.0), px(y));
        let mut spot = Spot::default();
        assert_eq!(spot.settle(at(10.0), px(100.0), false, start), at(0.0));
        assert_eq!(spot.settle(at(50.0), px(100.0), false, start), at(-40.0));
        let left = spot.settle(at(50.0), px(100.0), false, after(start, 50)).y;
        assert!(left > px(-40.0) && left < px(0.0));
        let back = spot.settle(at(10.0), px(100.0), false, after(start, 50)).y;
        assert!((back - (px(40.0) + left)).abs() < px(0.01));
        assert_eq!(spot.settle(at(10.0), px(100.0), false, after(start, 400)), at(0.0));
        assert!(spot.moved.is_none());
        assert_eq!(spot.settle(at(90.0), px(120.0), false, after(start, 400)), at(0.0));
        assert_eq!(spot.settle(at(10.0), px(120.0), true, after(start, 400)), at(0.0));
    }
}
