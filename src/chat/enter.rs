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

#[derive(Clone, Default)]
pub struct Entering {
    parts: HashMap<Part, Option<Instant>>,
    primed: bool,
    still: bool,
    glide: Option<(Instant, Pixels)>,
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
            self.parts.remove(&part);
            return None;
        }
        let born = (self.primed && !self.still).then(Instant::now);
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
        let behind = list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y;
        let distance = behind.min(list.viewport_bounds().size.height * 0.5).max(px(0.0));
        self.glide = (!self.still && distance > px(0.0)).then(|| (Instant::now(), distance));
    }

    pub fn stop_glide(&mut self) {
        self.glide = None;
    }

    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    pub fn glide(&mut self, list: &ListState, window: &mut Window) {
        let Some((born, distance)) = self.glide else {
            return;
        };
        let left = distance * (1.0 - motion::eased(born, motion::SLOW));
        list.scroll_to_end();
        if left > px(0.5) {
            list.scroll_by(-(list.viewport_bounds().size.height + left));
            window.request_animation_frame();
        } else {
            self.glide = None;
        }
    }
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
    }
}
