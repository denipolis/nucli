use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, AnyView, AnyWindowHandle, App, Bounds, ClipboardItem, Context, Edges, Entity, HitboxBehavior,
    InteractiveElement, IntoElement, MouseDownEvent, MouseExitEvent, MouseMoveEvent, ParentElement, Pixels, Point,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TextLayout, WeakEntity, Window,
    anchored, canvas, deferred, div, point, px, relative,
};

use crate::motion::{self, Appear};

const REST: Duration = Duration::from_millis(500);
const SWITCH: Duration = Duration::from_millis(150);
const LEAVE: Duration = Duration::from_millis(300);
const ROOM: Pixels = px(450.0);
const REACH: Pixels = px(160.0);
const MARGIN: Pixels = px(8.0);
const TOP: Pixels = px(36.0);
const AWAY: Point<Pixels> = Point { x: px(-1.0e6), y: px(-1.0e6) };

pub type Act = Rc<dyn Fn(&mut App)>;
pub type Build = Rc<dyn Fn(Act, &mut App) -> Preview>;
pub type Picked = Rc<dyn Fn(&App) -> Option<String>>;

#[derive(Clone)]
pub struct Preview {
    pub view: AnyView,
    pub selected: Picked,
}

#[derive(Clone)]
pub struct Spot {
    pub key: SharedString,
    pub build: Build,
}

pub struct HoverCard {
    window: AnyWindowHandle,
    shown: Option<SharedString>,
    row: Option<SharedString>,
    card: bool,
    wait: Option<Task<()>>,
    keys: Option<Subscription>,
    hit: Option<(Spot, Bounds<Pixels>)>,
    spot: Option<(Spot, Bounds<Pixels>)>,
    muted: Option<SharedString>,
    preview: Option<(Point<Pixels>, Bounds<Pixels>, Preview)>,
    place: Bounds<Pixels>,
    pointer: Point<Pixels>,
}

impl HoverCard {
    pub fn new(window: &Window) -> Self {
        HoverCard {
            window: window.window_handle(),
            shown: None,
            row: None,
            card: false,
            wait: None,
            keys: None,
            hit: None,
            spot: None,
            muted: None,
            preview: None,
            place: Bounds::default(),
            pointer: Point::default(),
        }
    }

    pub fn shown(&self) -> Option<&SharedString> {
        self.shown.as_ref()
    }

    pub fn over_row(&mut self, key: SharedString, inside: bool, cx: &mut Context<Self>) {
        if inside {
            self.row = Some(key);
        } else if self.row.as_ref() == Some(&key) {
            self.row = None;
        }
        self.settle(cx);
    }

    fn over_card(&mut self, inside: bool, cx: &mut Context<Self>) {
        self.card = inside;
        self.settle(cx);
    }

    fn moved(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let hit = self.hit.take();
        if hit.as_ref().map(|(spot, _)| &spot.key) != self.muted.as_ref() {
            self.muted = None;
        }
        self.spot = hit.filter(|_| self.muted.is_none());
        let row = self.spot.as_ref().map(|(spot, _)| spot.key.clone());
        let card = self.preview.is_some() && self.place.contains(&pointer);
        let nearer = self.shown.is_some() && gap(self.place, pointer) < gap(self.place, self.pointer);
        self.pointer = pointer;
        let changed = row != self.row || card != self.card;
        (self.row, self.card) = (row, card);
        if changed || nearer && self.wait.is_some() {
            self.settle(cx);
        }
    }

    fn pressed(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let inside = self.preview.is_some() && self.place.contains(&pointer);
        if !inside && (self.shown.is_some() || self.row.is_some()) {
            self.close(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.muted = self.row.take();
        self.show(None, cx);
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let wanted = if self.card { self.shown.clone() } else { self.row.clone() };
        if wanted == self.shown {
            self.wait = None;
        } else if self.shown.is_none() && self.spot.is_none() {
            self.show(wanted, cx);
        } else {
            let delay = match (&self.shown, &wanted) {
                (None, _) => REST,
                (_, Some(_)) => SWITCH,
                (_, None) => LEAVE,
            };
            self.wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |this, cx| this.show(wanted, cx));
            }));
        }
    }

    fn show(&mut self, key: Option<SharedString>, cx: &mut Context<Self>) {
        self.wait = None;
        self.card = false;
        self.place = Bounds::default();
        self.preview = self.spot.clone().filter(|(spot, _)| Some(&spot.key) == key.as_ref()).map(|(spot, area)| {
            let this = cx.weak_entity();
            let close: Act = Rc::new(move |cx| {
                let _ = this.update(cx, |this, cx| this.close(cx));
            });
            (self.pointer, area, (spot.build)(close, cx))
        });
        self.keys = key.is_some().then(|| {
            let (this, window) = (cx.weak_entity(), self.window);
            cx.intercept_keystrokes(move |event, current, cx| {
                if current.window_handle() != window {
                    return;
                }
                let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
                if key == "escape" && !modifiers.modified() {
                    cx.stop_propagation();
                    let _ = this.update(cx, |this, cx| this.close(cx));
                } else if key == "c" && modifiers.secondary(cx) && modifiers.number_of_modifiers() == 1 {
                    let selected = this.read_with(cx, |this, _| Some(this.preview.as_ref()?.2.selected.clone()));
                    if let Some(text) = selected.ok().flatten().and_then(|selected| selected(cx)) {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
            })
        });
        self.shown = key;
        cx.notify();
    }
}

fn gap(area: Bounds<Pixels>, pointer: Point<Pixels>) -> f32 {
    let x = pointer.x - pointer.x.clamp(area.left(), area.right());
    let y = pointer.y - pointer.y.clamp(area.top(), area.bottom());
    point(x, y).magnitude() as f32
}

fn watch(
    card: WeakEntity<HoverCard>,
    find: impl Fn(Point<Pixels>, Bounds<Pixels>) -> Option<(Spot, Bounds<Pixels>)> + 'static,
) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture()
                    && hitbox.is_hovered(window)
                    && let Some(hit) = find(event.position, bounds)
                {
                    let _ = card.update(cx, |card, _| card.hit = Some(hit));
                }
            })
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn area(card: &WeakEntity<HoverCard>, spot: Spot) -> impl IntoElement + use<> {
    watch(card.clone(), move |_, bounds| Some((spot.clone(), bounds)))
}

pub fn words(
    card: &WeakEntity<HoverCard>,
    layout: TextLayout,
    spots: Vec<(Range<usize>, Spot)>,
) -> impl IntoElement + use<> {
    watch(card.clone(), move |pointer, _| {
        spots.iter().find_map(|(range, spot)| {
            let lines = lines_of(&layout, range);
            let left = lines.iter().find(|line| line.contains(&pointer))?.left();
            let (top, bottom) = (lines.first()?.top(), lines.last()?.bottom());
            Some((spot.clone(), Bounds::from_corners(point(left, top), point(left, bottom))))
        })
    })
}

fn lines_of(layout: &TextLayout, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let (bounds, height) = (layout.bounds(), layout.line_height());
    let (Some(start), Some(end)) = (layout.position_for_index(range.start), layout.position_for_index(range.end))
    else {
        return Vec::new();
    };
    let count = ((end.y - start.y) / height).round() as usize;
    (0..=count)
        .map(|line| {
            let top = start.y + height * line as f32;
            let left = if line == 0 { start.x } else { bounds.left() };
            let right = if line == count { end.x } else { bounds.right() };
            Bounds::from_corners(point(left, top), point(right, top + height))
        })
        .collect()
}

pub fn layer(card: &Entity<HoverCard>, window: &Window, cx: &App) -> AnyElement {
    let events = {
        let card = card.downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let (moved, left, pressed, scrolled) = (card.clone(), card.clone(), card.clone(), card);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = moved.update(cx, |card, cx| match event.pressed_button {
                            Some(_) => card.hit = None,
                            None => card.moved(event.position, cx),
                        });
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = left.update(cx, |card, cx| card.moved(AWAY, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = pressed.update(cx, |card, cx| card.pressed(event.position, cx));
                    }
                });
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = scrolled.update(cx, |card, cx| card.pressed(event.position, cx));
                    }
                });
            },
        )
    };
    let shown = card.read(cx).preview.as_ref().map(|(pointer, area, preview)| {
        let (above, below) = (area.top() - TOP, window.viewport_size().height - area.bottom());
        let (anchor, top, room) = if below >= ROOM || below >= above {
            (Anchor::TopLeft, area.bottom(), below)
        } else {
            (Anchor::BottomLeft, area.top(), above)
        };
        let place = card.downgrade();
        let body = div()
            .id("hover-card")
            .relative()
            .occlude()
            .flex()
            .flex_col()
            .max_h(room - px(4.0))
            .child(preview.view.clone())
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = place.update(cx, |card, _| card.place = bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        anchored()
            .anchor(anchor)
            .position(point(area.left().max(pointer.x - REACH), top))
            .snap_to_window_with_margin(Edges { left: MARGIN, right: MARGIN, ..Default::default() })
            .child(body.appear("hover-card-appear", motion::FAST, px(0.0)))
    });
    deferred(div().absolute().child(events).children(shown)).with_priority(1).into_any_element()
}

pub fn card(peek: &Entity<HoverCard>, content: impl IntoElement) -> AnyElement {
    let (hover, out) = (peek.clone(), peek.clone());
    let card = div()
        .id("peek")
        .occlude()
        .on_hover(move |inside, _, cx| hover.update(cx, |peek, cx| peek.over_card(*inside, cx)))
        .on_mouse_down_out(move |_, _, cx| {
            out.update(cx, |peek, cx| {
                if peek.row.is_none() {
                    peek.close(cx)
                }
            })
        })
        .child(content);
    div().absolute().left_0().right_0().bottom(relative(1.0)).child(deferred(card).with_priority(1)).into_any_element()
}

#[cfg(test)]
mod tests;
