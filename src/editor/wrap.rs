use super::{Row, advance, text_width};

const LONGEST: usize = 20000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visual {
    pub row: usize,
    pub start: usize,
    pub end: usize,
}

fn starts(text: &str, columns: usize) -> Vec<usize> {
    let mut starts = vec![0];
    if text.len() > LONGEST || (text.len() <= columns && !text.contains('\t')) {
        return starts;
    }
    let columns = columns as f32;
    let (mut width, mut base) = (0.0, 0.0);
    let mut space: Option<(usize, f32)> = None;
    let indent = text.len() - text.trim_start().len();
    for (index, character) in text.char_indices() {
        let step = advance(width, character);
        let start = starts[starts.len() - 1];
        if width + step - base > columns && index > start {
            let (cut, at) = space.filter(|(cut, _)| *cut > start).unwrap_or((index, width));
            starts.push(cut);
            base = at;
        }
        width += step;
        if character.is_whitespace() && index >= indent {
            space = Some((index + character.len_utf8(), width));
        }
    }
    starts
}

pub fn lines(rows: &[Row], columns: usize) -> Vec<Visual> {
    let mut lines = Vec::with_capacity(rows.len());
    for (row, content) in rows.iter().enumerate() {
        let starts = starts(&content.text, columns);
        for (index, start) in starts.iter().enumerate() {
            let end = starts.get(index + 1).copied().unwrap_or(content.text.len());
            lines.push(Visual { row, start: *start, end });
        }
    }
    lines
}

pub fn column_at(text: &str, line: Visual, offset: f32, nearest: bool) -> usize {
    let base = text_width(&text[..line.start]);
    let target = base + offset;
    let mut width = base;
    let mut last = line.start;
    for (index, character) in text[line.start..line.end].char_indices() {
        let step = advance(width, character);
        let edge = if nearest { width + step / 2.0 } else { width + step - 0.5 };
        if edge > target {
            return line.start + index;
        }
        last = line.start + index;
        width += step;
    }
    if line.end < text.len() { last } else { line.end }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(text: &str, columns: usize) -> Vec<&str> {
        let starts = starts(text, columns);
        let ends = starts.iter().skip(1).copied().chain([text.len()]);
        starts.iter().zip(ends).map(|(start, end)| &text[*start..end]).collect()
    }

    #[test]
    fn breaks_after_spaces_and_inside_long_words() {
        assert_eq!(pieces("one two three", 8), ["one two ", "three"]);
        assert_eq!(pieces("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(pieces("\tab cd", 6), ["\tab", " cd"]);
        assert_eq!(pieces("", 4), [""]);
        assert_eq!(pieces("    abcdefgh", 8), ["    abcd", "efgh"]);
        assert_eq!(pieces("你好世界", 4), ["你好", "世界"]);
        assert_eq!(pieces(&"a".repeat(LONGEST + 1), 10).len(), 1);
    }

    #[test]
    fn finds_the_column_in_a_wrapped_line() {
        let text = "one two three";
        let first = Visual { row: 0, start: 0, end: 8 };
        let second = Visual { row: 0, start: 8, end: 13 };
        assert_eq!(column_at(text, first, 99.0, true), 7);
        assert_eq!(column_at(text, second, 0.0, true), 8);
        assert_eq!(column_at(text, second, 99.0, true), 13);
        assert_eq!(column_at(text, second, 2.0, false), 10);
    }
}
