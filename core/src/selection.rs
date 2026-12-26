use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{Pixels, Point, TextLayout};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Spot {
    pub message: usize,
    pub line: usize,
    pub cell: usize,
    pub offset: usize,
}

pub type Key = (usize, usize, usize);
pub type Runs = Rc<RefCell<Vec<(Key, TextLayout)>>>;

#[derive(Default)]
pub struct Selection {
    pub range: Option<(Spot, Spot)>,
    pub pressed: Option<Point<Pixels>>,
    pub menu: Option<Point<Pixels>>,
    pub runs: Runs,
}

fn run_at(mut runs: impl Iterator<Item = gpui::Bounds<Pixels>>, position: Point<Pixels>, exact: bool) -> Option<usize> {
    if exact {
        return runs.position(|bounds| bounds.contains(&position));
    }
    runs.enumerate()
        .min_by_key(|(_, bounds)| {
            let dx = (position.x - position.x.clamp(bounds.left(), bounds.right())).abs();
            let dy = (position.y - position.y.clamp(bounds.top(), bounds.bottom())).abs();
            (dx + dy, dy, !bounds.contains(&position))
        })
        .map(|(index, _)| index)
}

impl Selection {
    pub fn ordered(&self) -> Option<(Spot, Spot)> {
        let (anchor, head) = self.range?;
        match anchor.cmp(&head) {
            std::cmp::Ordering::Less => Some((anchor, head)),
            std::cmp::Ordering::Greater => Some((head, anchor)),
            std::cmp::Ordering::Equal => None,
        }
    }

    fn spot_at(&self, position: Point<Pixels>, exact: bool) -> Option<Spot> {
        let runs = self.runs.borrow();
        let index = run_at(runs.iter().map(|(_, layout)| layout.bounds()), position, exact)?;
        let (key, layout) = &runs[index];
        let bounds = layout.bounds();
        let offset = if position.y < bounds.top() {
            0
        } else if position.y > bounds.bottom() {
            layout.len()
        } else {
            let clamped = Point::new(position.x.clamp(bounds.left(), bounds.right()), position.y);
            match layout.index_for_position(clamped) {
                Ok(index) | Err(index) => index.min(layout.len()),
            }
        };
        Some(Spot { message: key.0, line: key.1, cell: key.2, offset })
    }

    fn text_of(&self, key: Key) -> Option<String> {
        self.runs.borrow().iter().find(|(other, _)| *other == key).map(|(_, layout)| layout.text())
    }

    pub fn press(&mut self, position: Point<Pixels>, clicks: usize) {
        self.menu = None;
        self.pressed = (clicks == 1).then_some(position);
        let Some(spot) = self.spot_at(position, true) else {
            self.range = None;
            return;
        };
        let text = self.text_of((spot.message, spot.line, spot.cell)).unwrap_or_default();
        let (start, end) = match clicks {
            2 => word(&text, spot.offset),
            3.. => (0, text.len()),
            _ => (spot.offset, spot.offset),
        };
        self.range = Some((Spot { offset: start, ..spot }, Spot { offset: end, ..spot }));
    }

    pub fn start_near(&mut self, position: Point<Pixels>) {
        if self.range.is_none() && self.pressed.is_some() {
            self.range = self.spot_at(position, false).map(|spot| (spot, spot));
        }
    }

    pub fn clicked(&self, position: Point<Pixels>) -> bool {
        self.pressed.is_some_and(|start| (position - start).magnitude() <= 2.0) && self.ordered().is_none()
    }

    pub fn drag(&mut self, position: Point<Pixels>) {
        if let (Some((anchor, _)), Some(head)) = (self.range, self.spot_at(position, false)) {
            self.range = Some((anchor, head));
        }
    }

    pub fn release(&mut self, position: Point<Pixels>) {
        if self.pressed.take().is_some() {
            self.drag(position);
        }
        self.menu = self.ordered().map(|_| position);
    }

    pub fn clear(&mut self) {
        self.range = None;
        self.menu = None;
        self.pressed = None;
    }
}

pub fn selected(range: Option<(Spot, Spot)>, key: Key, len: usize) -> Option<Range<usize>> {
    let (from, to) = range?;
    let (from, to, key) =
        ((from.message, from.line, from.cell, from.offset), (to.message, to.line, to.cell, to.offset), key);
    let (first, last) = ((from.0, from.1, from.2), (to.0, to.1, to.2));
    if key < first || key > last {
        return None;
    }
    let start = if key == first { from.3 } else { 0 };
    let end = if key == last { to.3 } else { len };
    (start < end).then_some(start.min(len)..end.min(len))
}

fn word(text: &str, offset: usize) -> (usize, usize) {
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let start = text[..offset.min(text.len())]
        .char_indices()
        .rev()
        .take_while(|(_, character)| is_word(*character))
        .last()
        .map_or(offset, |(index, _)| index);
    let end = text[offset.min(text.len())..]
        .char_indices()
        .find(|(_, character)| !is_word(*character))
        .map_or(text.len(), |(index, _)| offset + index);
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    #[test]
    fn hits_the_visible_run_at_shared_edges_and_snaps_only_while_dragging() {
        let bounds = |x, y| gpui::Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(40.0), px(20.0)));
        let runs = [bounds(10.0, 10.0), bounds(10.0, 30.0), bounds(60.0, 30.0)];
        let hit = |x, y, exact| run_at(runs.into_iter(), gpui::point(px(x), px(y)), exact);
        assert_eq!(hit(10.0, 30.0, true), Some(1));
        assert_eq!(hit(10.0, 30.0, false), Some(1));
        assert_eq!(hit(58.0, 35.0, true), None);
        assert_eq!(hit(58.0, 35.0, false), Some(2));
        assert_eq!(hit(50.0, 20.0, true), None);
        assert_eq!(hit(20.0, 0.0, false), Some(0));
    }

    #[test]
    fn finds_words() {
        assert_eq!(word("say hello_there now", 6), (4, 15));
        assert_eq!(word("héllo wörld", 10), (7, 13));
        assert_eq!(word("a  b", 2), (2, 2));
    }
}
