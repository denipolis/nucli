use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Div, IntoElement, ListState, ParentElement, Pixels, Point, Styled, Window, canvas, div, px,
};

use crate::motion;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    Agent,
    Status,
    Question,
    CacheDialog,
    Approval,
    PendingQuestions,
    Tasks,
    TaskList,
    Edits,
    EditList,
    Completion,
    Reply,
    Attachments,
    Run(usize),
    Call(usize),
    Message(usize),
    NewCall(usize),
    Reacting,
    Reaction(usize),
}

const BLINK: Duration = Duration::from_millis(400);

#[derive(Clone, Copy)]
enum Glide {
    Held { since: Instant, drawn: bool },
    Running { since: Instant, distance: Pixels },
}

#[derive(Clone, Default)]
pub struct Entering {
    parts: HashMap<Part, Option<Instant>>,
    left: HashMap<Part, Instant>,
    primed: bool,
    still: bool,
    glide: Option<Glide>,
    pub latest: motion::Kept<usize>,
    pub selection: motion::Kept<Point<Pixels>>,
}

impl Entering {
    pub fn begin(&mut self, cx: &App) {
        self.still = cx.reduce_motion();
        self.parts.retain(|part, born| {
            let passing =
                matches!(part, Part::Run(_) | Part::Call(_) | Part::Message(_) | Part::NewCall(_) | Part::Reaction(_));
            !passing || running(*born)
        });
    }

    pub fn end(&mut self, loaded: bool, window: &mut Window) {
        self.primed |= loaded;
        if !self.still && self.parts.values().any(|born| running(*born)) {
            window.request_animation_frame();
        }
    }

    pub fn show(&mut self, part: Part, on: bool) -> Option<Instant> {
        if !on {
            if self.parts.remove(&part).is_some() {
                self.left.insert(part, Instant::now());
            }
            return None;
        }
        let blinked = self.left.remove(&part).is_some_and(|left| left.elapsed() < BLINK);
        let born = (self.primed && !self.still && !blinked).then(Instant::now);
        *self.parts.entry(part).or_insert(born)
    }

    pub fn start(&mut self, part: Part) {
        self.parts.insert(part, (!self.still).then(Instant::now));
    }

    pub fn born(&self, part: Part) -> Option<Instant> {
        self.parts.get(&part).copied().flatten()
    }

    pub fn enter(
        &mut self,
        part: Part,
        element: Option<AnyElement>,
        duration: Duration,
        rise: Pixels,
    ) -> Option<AnyElement> {
        let born = self.show(part, element.is_some());
        element.map(|element| motion::born(div().flex_none(), born, duration, rise).child(element).into_any_element())
    }

    pub fn glide_to_latest(&mut self, list: &ListState) {
        let distance = distance(list);
        self.glide = (!self.still && distance > px(0.0)).then(|| Glide::Running { since: Instant::now(), distance });
    }

    pub fn hold(&mut self, list: &ListState, first: usize) {
        if self.still || !self.primed || list.max_offset_for_scrollbar().y <= px(0.0) {
            return;
        }
        let following = list.logical_scroll_top().item_ix >= list.item_count();
        if following {
            list.scroll_to_end();
            list.scroll_by(-list.viewport_bounds().size.height);
        } else if self.glide.is_none() {
            return;
        }
        if list.logical_scroll_top().item_ix < first {
            self.glide = Some(Glide::Held { since: Instant::now(), drawn: false });
        } else {
            self.glide = None;
            list.scroll_to_end();
        }
    }

    pub fn stop_glide(&mut self) {
        self.glide = None;
    }

    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    pub fn glide(&mut self, list: &ListState, window: &mut Window) {
        let (since, distance) = match self.glide {
            None => return,
            Some(Glide::Held { since, drawn: false }) if since.elapsed() < motion::SLOW && !self.still => {
                self.glide = Some(Glide::Held { since, drawn: true });
                window.request_animation_frame();
                return;
            }
            Some(Glide::Held { drawn: false, .. }) => (Instant::now(), px(0.0)),
            Some(Glide::Held { .. }) => {
                let distance = distance(list);
                let since = Instant::now();
                self.glide = Some(Glide::Running { since, distance });
                (since, distance)
            }
            Some(Glide::Running { since, distance }) => (since, distance),
        };
        let left = distance * motion::slide(since.elapsed());
        list.scroll_to_end();
        if left > px(0.5) {
            list.scroll_by(-(list.viewport_bounds().size.height + left));
            window.request_animation_frame();
        } else {
            self.glide = None;
        }
    }
}

#[derive(Clone, Default)]
pub struct Settling {
    text: Option<String>,
    height: Rc<Cell<Pixels>>,
    from: Pixels,
    born: Option<Instant>,
}

impl Settling {
    pub fn follow(&mut self, text: Option<String>, born: Option<Instant>) {
        if self.text != text {
            self.from = self.height.take();
            self.text = text;
        }
        self.born = born;
    }

    pub fn follows(&self) -> bool {
        self.text.is_some()
    }

    pub fn show(&self) -> Option<Div> {
        let text = self.text.clone()?;
        Some(self.settle(motion::born(div(), self.born, motion::SLOW, px(0.0)).child(text)))
    }

    pub fn settle(&self, shown: impl IntoElement) -> Div {
        let height = self.height.clone();
        let left = self.born.map_or(0.0, |born| motion::slide(born.elapsed()));
        let measure = canvas(move |bounds, _, _| height.set(bounds.size.height), |_, _, _, _| {});
        div().relative().min_h(self.from * left).child(measure.absolute().top_0().left_0().size_full()).child(shown)
    }
}

fn distance(list: &ListState) -> Pixels {
    let behind = list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y;
    behind.min(list.viewport_bounds().size.height * 0.5).max(px(0.0))
}

fn running(born: Option<Instant>) -> bool {
    born.is_some_and(|born| born.elapsed() < motion::SLOW)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_thought_starts_at_the_height_of_the_one_it_replaces() {
        let mut thought = Settling::default();
        thought.follow(Some("long".into()), None);
        thought.height.set(px(80.0));
        thought.follow(Some("long".into()), None);
        assert_eq!(thought.from, px(0.0));
        thought.follow(Some("short".into()), None);
        assert_eq!(thought.from, px(80.0));
        thought.follow(None, None);
        assert!(thought.show().is_none());
        thought.follow(Some("next".into()), None);
        assert_eq!(thought.from, px(0.0));
    }

    #[test]
    fn animates_only_what_appears_after_the_chat_loaded() {
        let mut entering = Entering::default();
        assert_eq!(entering.show(Part::Edits, true), None);
        entering.primed = true;
        assert_eq!(entering.show(Part::Edits, true), None);
        let born = entering.show(Part::Question, true);
        assert!(born.is_some());
        assert_eq!(entering.show(Part::Question, true), born);
        entering.show(Part::Question, false);
        assert_eq!(entering.born(Part::Question), None);
        assert_eq!(entering.show(Part::Question, true), None);
        entering.show(Part::Question, false);
        entering.left.insert(Part::Question, Instant::now() - BLINK);
        assert!(entering.show(Part::Question, true).is_some());
    }
}
