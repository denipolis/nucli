use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, IntoElement, ListState, ParentElement, Pixels, Point, Styled, Window, div, px};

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
            !matches!(part, Part::Run(_) | Part::Call(_) | Part::Message(_) | Part::NewCall(_)) || running(*born)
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
