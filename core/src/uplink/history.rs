use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use super::protocol::Held;

const BLOCK: usize = 32;
const LONGEST: usize = 1000000;

pub fn mark(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish().max(1)
}

pub fn fold(marks: impl IntoIterator<Item = u64>) -> u64 {
    let mut hasher = DefaultHasher::new();
    marks.into_iter().for_each(|mark| mark.hash(&mut hasher));
    hasher.finish()
}

pub fn held(marks: &[u64]) -> Vec<Held> {
    let mut held = Vec::new();
    let mut start = 0;
    while start < marks.len() {
        let size = if start + 2 * BLOCK <= marks.len() { BLOCK } else { 1 };
        let block = &marks[start..start + size];
        match block.contains(&0) {
            false => held.push((start, size, fold(block.iter().copied()))),
            true => {
                let marked = block.iter().enumerate().filter(|(_, mark)| **mark != 0);
                held.extend(marked.map(|(index, mark)| (start + index, 1, fold([*mark]))));
            }
        }
        start += size;
    }
    held
}

pub fn lay<T>(
    known: &mut Vec<T>,
    start: usize,
    added: Vec<T>,
    total: Option<usize>,
    kept: Option<usize>,
    blank: impl Fn() -> T,
) -> Range<usize> {
    if let Some(kept) = kept {
        known.iter_mut().take(kept).for_each(|item| *item = blank());
    }
    let Some(total) = total else {
        let start = start.min(known.len());
        known.truncate(start);
        known.extend(added);
        return start..known.len();
    };
    known.resize_with(total.min(LONGEST), blank);
    let (start, mut end) = (start.min(known.len()), start.min(known.len()));
    for (place, item) in known[start..].iter_mut().zip(added) {
        *place = item;
        end += 1;
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covered(held: &[Held]) -> Vec<usize> {
        held.iter().flat_map(|(start, count, _)| *start..start + count).collect()
    }

    #[test]
    fn names_what_it_holds_in_blocks_with_a_fine_end() {
        let marks: Vec<u64> = (1..=200).collect();
        let all = held(&marks);
        assert_eq!(covered(&all), (0..200).collect::<Vec<_>>());
        assert!(all.len() < 50 && all.last() == Some(&(199, 1, fold([200]))));
        let mut gaps = marks.clone();
        gaps[..40].fill(0);
        gaps[70] = 0;
        assert_eq!(covered(&held(&gaps)), (40..200).filter(|at| *at != 70).collect::<Vec<_>>());
        assert!(held(&[]).is_empty() && held(&[0, 0]).is_empty());
    }

    #[test]
    fn puts_parts_in_their_place_from_the_end() {
        let mut known: Vec<u8> = Vec::new();
        assert_eq!(lay(&mut known, 3, vec![4, 5], Some(5), None, || 0), 3..5);
        assert_eq!(known, vec![0, 0, 0, 4, 5]);
        assert_eq!(lay(&mut known, 1, vec![2, 3], Some(5), None, || 0), 1..3);
        assert_eq!(known, vec![0, 2, 3, 4, 5]);
        lay(&mut known, 6, vec![7], Some(7), Some(2), || 0);
        assert_eq!(known, vec![0, 0, 3, 4, 5, 0, 7]);
        lay(&mut known, 3, vec![], Some(3), None, || 0);
        assert_eq!(known, vec![0, 0, 3]);
        lay(&mut known, usize::MAX, vec![9, 9], Some(2), None, || 0);
        assert_eq!(known, vec![0, 0]);
        assert_eq!(lay(&mut known, 1, vec![8, 9], None, None, || 0), 1..3);
        assert_eq!(known, vec![0, 8, 9]);
    }
}
