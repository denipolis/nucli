use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::{App, Div, Pixels, ScrollHandle, Window, px};

use super::{COLUMNS, Card};

pub(super) const GAP: f32 = 8.0;

const GUESS: Pixels = px(130.0);
const SPARE: Pixels = px(200.0);
const BATCH: usize = 6;

#[derive(Clone, Copy)]
struct Height {
    looks: u64,
    height: Pixels,
}

#[derive(Default)]
pub(super) struct Rows {
    heights: Rc<RefCell<HashMap<String, Height>>>,
    pub jumped: [bool; COLUMNS.len()],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Row {
    Drawn(u64),
    Away(Pixels),
}

impl Rows {
    pub fn plan<'a>(
        &self,
        cards: impl Iterator<Item = &'a Card>,
        width: Pixels,
        scroll: &ScrollHandle,
        jumped: bool,
        window: &Window,
        cx: &App,
    ) -> Vec<Row> {
        let size = crate::settings::here(cx).ui_font_size();
        let heights = self.heights.borrow();
        let known: Vec<_> = cards
            .map(|card| {
                let looks = looks(card, width, size);
                let old = heights.get(&card.key);
                (looks, old.map_or(GUESS, |old| old.height), old.is_some_and(|old| old.looks == looks))
            })
            .collect();
        let top = -scroll.offset().y;
        let all = jumped || top > px(0.0);
        let (rows, unknown) = visible(&known, top, window.viewport_size().height, if all { usize::MAX } else { BATCH });
        if unknown {
            window.request_animation_frame();
        }
        rows
    }

    pub fn measured(&self, holder: Div, key: &str, looks: u64) -> Div {
        let (heights, key) = (self.heights.clone(), key.to_owned());
        holder.on_children_prepainted(move |children, _, _| {
            if let Some(tile) = children.first() {
                heights.borrow_mut().insert(key.clone(), Height { looks, height: tile.size.height });
            }
        })
    }
}

fn looks(card: &Card, width: Pixels, size: f32) -> u64 {
    let mut hasher = DefaultHasher::new();
    (&card.title, f32::from(width).to_bits(), size.to_bits()).hash(&mut hasher);
    card.rows().for_each(|row| row.hash(&mut hasher));
    hasher.finish()
}

fn visible(known: &[(u64, Pixels, bool)], top: Pixels, view: Pixels, mut spare: usize) -> (Vec<Row>, bool) {
    let total = known.iter().fold(px(0.0), |total, (_, height, _)| total + *height + px(GAP));
    let top = top.min(total - view).max(px(0.0));
    let (mut at, mut unknown) = (px(0.0), false);
    let rows = known
        .iter()
        .map(|&(looks, height, sure)| {
            let seen = at + height > top - SPARE && at < top + view;
            at += height + px(GAP);
            if seen || (!sure && spare > 0) {
                spare -= usize::from(!seen);
                return Row::Drawn(looks);
            }
            unknown |= !sure;
            Row::Away(height)
        })
        .collect();
    (rows, unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(known: &[(u64, Pixels, bool)], top: f32, spare: usize) -> (Vec<usize>, bool) {
        let (rows, unknown) = visible(known, px(top), px(400.0), spare);
        assert_eq!(rows.len(), known.len());
        let drawn = rows.iter().enumerate().filter(|(_, row)| matches!(row, Row::Drawn(_)));
        (drawn.map(|(index, _)| index).collect(), unknown)
    }

    #[test]
    fn only_cards_near_the_view_are_drawn() {
        let known = vec![(0, px(92.0), true); 50];
        assert_eq!(drawn(&known, 0.0, 6), ((0..4).collect(), false));
        assert_eq!(drawn(&known, 2000.0, 6), ((18..24).collect(), false));
    }

    #[test]
    fn a_list_that_got_shorter_shows_its_end() {
        let known = vec![(0, px(92.0), true); 5];
        assert_eq!(drawn(&known, 4000.0, 6), ((0..5).collect(), false));
    }

    #[test]
    fn unknown_heights_are_measured_in_batches_or_at_once() {
        let known = vec![(0, px(92.0), false); 20];
        assert_eq!(drawn(&known, 0.0, 6), ((0..10).collect(), true));
        assert_eq!(drawn(&known, 0.0, usize::MAX), ((0..20).collect(), false));
    }
}
