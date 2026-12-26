use std::ops::Range;

use gpui::{App, Bounds, Pixels, Point, SharedString, TextAlign, TextRun, Window, WrappedLine, point, px};

pub struct TextLines {
    lines: Vec<(usize, WrappedLine)>,
    pub line_height: Pixels,
}

impl TextLines {
    pub fn shape(
        text: SharedString,
        runs: &[TextRun],
        font_size: Pixels,
        width: Option<Pixels>,
        line_height: Pixels,
        window: &Window,
    ) -> TextLines {
        let lines = window.text_system().shape_text(text, font_size, runs, width, None).unwrap_or_default();
        let mut start = 0;
        let lines = lines.into_iter().map(|line| {
            let entry = (start, line);
            start += entry.1.len() + 1;
            entry
        });
        TextLines { lines: lines.collect(), line_height }
    }

    pub fn rows(&self) -> usize {
        self.lines.iter().map(|(_, line)| line.wrap_boundaries().len() + 1).sum()
    }

    pub fn height(&self) -> Pixels {
        self.lines.iter().map(|(_, line)| line.size(self.line_height).height).sum()
    }

    pub fn width(&self) -> Pixels {
        self.lines.iter().map(|(_, line)| line.width()).fold(px(0.0), Pixels::max)
    }

    pub fn position(&self, offset: usize) -> Point<Pixels> {
        let mut top = px(0.0);
        for (start, line) in &self.lines {
            if offset <= start + line.len() {
                let index = offset.saturating_sub(*start);
                if let Some(row) = line
                    .wrap_boundaries()
                    .iter()
                    .position(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index == index)
                {
                    return point(px(0.0), top + self.line_height * (row + 1));
                }
                let at = line.position_for_index(index, self.line_height);
                return at.map_or(point(px(0.0), top), |at| point(at.x, top + at.y));
            }
            top += line.size(self.line_height).height;
        }
        point(px(0.0), top)
    }

    pub fn index_at(&self, position: Point<Pixels>) -> usize {
        let mut top = px(0.0);
        for (index, (start, line)) in self.lines.iter().enumerate() {
            let height = line.size(self.line_height).height;
            if position.y < top + height || index + 1 == self.lines.len() {
                let y = (position.y - top).max(px(0.0)).min(height - px(1.0));
                return start
                    + match line.closest_index_for_position(point(position.x, y), self.line_height) {
                        Ok(index) | Err(index) => index,
                    };
            }
            top += height;
        }
        0
    }

    pub fn quads(&self, range: &Range<usize>, width: Pixels) -> Vec<Bounds<Pixels>> {
        let (start, end) = (self.position(range.start), self.position(range.end));
        let height = self.line_height;
        let row = |left: Pixels, right: Pixels, top: Pixels| {
            Bounds::from_corners(point(left, top), point(right.max(left + px(4.0)), top + height))
        };
        if start.y == end.y {
            return vec![row(start.x, end.x, start.y)];
        }
        let mut quads = vec![row(start.x, width, start.y)];
        if end.y - start.y > height {
            quads.push(Bounds::from_corners(point(px(0.0), start.y + height), point(width, end.y)));
        }
        quads.push(row(px(0.0), end.x, end.y));
        quads
    }

    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let mut top = origin.y;
        for (_, line) in &self.lines {
            let _ = line.paint(point(origin.x, top), self.line_height, TextAlign::Left, None, window, cx);
            top += line.size(self.line_height).height;
        }
    }
}

pub fn scrolled(scroll: Pixels, size: Pixels, content: Pixels, caret: Option<Range<Pixels>>) -> Pixels {
    let scroll = caret.map_or(scroll, |caret| scroll.min(caret.start).max(caret.end - size));
    scroll.min(content - size).max(px(0.0))
}

pub fn word_start(text: &str, offset: usize) -> usize {
    let trimmed = text[..offset].trim_end_matches(|c: char| !c.is_alphanumeric());
    trimmed.char_indices().rev().find(|(_, c)| !c.is_alphanumeric()).map(|(index, c)| index + c.len_utf8()).unwrap_or(0)
}

pub fn word_end(text: &str, offset: usize) -> usize {
    let after = &text[offset..];
    let skipped = after.len() - after.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
    let rest = &after[skipped..];
    offset + skipped + rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len())
}

pub fn word_at(text: &str, offset: usize) -> Range<usize> {
    let inside = |c: char| c.is_alphanumeric() || c == '_';
    let start = offset - text[..offset].chars().rev().take_while(|c| inside(*c)).map(char::len_utf8).sum::<usize>();
    let end = offset + text[offset..].chars().take_while(|c| inside(*c)).map(char::len_utf8).sum::<usize>();
    if start < end {
        return start..end;
    }
    match text[offset..].chars().next().or_else(|| text[..offset].chars().next_back()) {
        Some(c) if offset < text.len() => offset..offset + c.len_utf8(),
        Some(c) => offset - c.len_utf8()..offset,
        None => offset..offset,
    }
}

pub fn from_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    for (index, c) in text.char_indices() {
        if utf16 >= offset {
            return index;
        }
        utf16 += c.len_utf16();
    }
    text.len()
}

pub fn to_utf16(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_word_starts_after_wide_characters() {
        assert_eq!(word_start("a ×b", 5), 4);
        assert_eq!(word_start("a×b", 4), 3);
        assert_eq!(word_start("привіт світ", "привіт світ".len()), "привіт ".len());
        assert_eq!(word_start("word", 4), 0);
    }

    #[test]
    fn picks_the_word_under_a_finger() {
        assert_eq!(word_at("run the tests", 5), 4..7);
        assert_eq!(word_at("run the tests", 13), 8..13);
        assert_eq!(word_at("a, b", 1), 0..1);
        assert_eq!(word_at("a -- b", 3), 3..4);
        assert_eq!(word_at("світ-", "світ-".len()), 8..9);
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn counts_utf16_units() {
        let text = "a😀é";
        assert_eq!([0, 1, 5, 7].map(|at| to_utf16(text, at)), [0, 1, 3, 4]);
        assert_eq!([0, 1, 3, 4, 9].map(|at| from_utf16(text, at)), [0, 1, 5, 7, 7]);
    }

    #[test]
    fn scrolls_within_content_and_follows_the_caret() {
        let at = |scroll: f32, caret: Option<Range<f32>>| {
            scrolled(px(scroll), px(100.0), px(300.0), caret.map(|caret| px(caret.start)..px(caret.end)))
        };
        assert_eq!(at(50.0, None), px(50.0));
        assert_eq!(at(-30.0, None), px(0.0));
        assert_eq!(at(500.0, None), px(200.0));
        assert_eq!(at(150.0, Some(40.0..60.0)), px(40.0));
        assert_eq!(at(0.0, Some(280.0..300.0)), px(200.0));
        assert_eq!(at(30.0, Some(60.0..80.0)), px(30.0));
        assert_eq!(scrolled(px(40.0), px(100.0), px(60.0), None), px(0.0));
    }
}
