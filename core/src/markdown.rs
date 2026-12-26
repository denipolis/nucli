use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Bold,
    Code,
    Italic,
    Strike,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inline {
    pub bold: bool,
    pub code: bool,
    pub italic: bool,
    pub strike: bool,
}

fn emphasis(line: &str, at: usize, marker: char) -> bool {
    let word = |character: Option<char>| character.is_some_and(char::is_alphanumeric);
    let before = line[..at].chars().next_back();
    let after = line[at + 1..].chars().next();
    if after.is_none_or(|after| after.is_whitespace() || after == marker) || (marker == '_' && word(before)) {
        return false;
    }
    line[at + 1..].char_indices().any(|(offset, character)| {
        let close = at + 1 + offset;
        let before = line[..close].chars().next_back();
        let after = line[close + character.len_utf8()..].chars().next();
        character == marker
            && offset > 0
            && before.is_some_and(|before| !before.is_whitespace() && before != marker)
            && after != Some(marker)
            && (marker == '*' || !word(after))
    })
}

pub fn marks(line: &str) -> (String, Spans) {
    let (text, spans, _) = marked(line);
    (text, spans)
}

fn link(rest: &str) -> Option<(&str, &str, usize)> {
    let close = rest.find("](")?;
    let label = rest.get(1..close)?;
    let tail = rest.get(close + 2..)?;
    let end = if tail.starts_with('<') {
        tail.find(">)")? + 1
    } else {
        let mut depth = 0;
        tail.char_indices().find_map(|(index, character)| match character {
            '(' => {
                depth += 1;
                None
            }
            ')' if depth == 0 => Some(index),
            ')' => {
                depth -= 1;
                None
            }
            _ => None,
        })?
    };
    let raw = &tail[..end];
    let enclosed = raw.strip_prefix('<').and_then(|path| path.strip_suffix('>'));
    let url = enclosed.unwrap_or(raw);
    let fine = !label.is_empty()
        && !label.contains(['[', ']'])
        && (["http://", "https://", "conversation://"].iter().any(|scheme| url.starts_with(scheme))
            || file_link(url).is_some())
        && (enclosed.is_some() || !url.contains(char::is_whitespace));
    let label = label.strip_prefix('`').and_then(|inner| inner.strip_suffix('`')).unwrap_or(label);
    fine.then_some((label, url, close + 2 + end + 1))
}

pub fn file_link(url: &str) -> Option<(String, Option<usize>)> {
    let path = url.strip_prefix("file://").unwrap_or(url);
    let absolute = path.starts_with('/') && !path.starts_with("//")
        || path.starts_with("\\\\")
        || path.as_bytes().get(0..3).is_some_and(|drive| {
            drive[0].is_ascii_alphabetic() && drive[1] == b':' && matches!(drive[2], b'/' | b'\\')
        });
    if !absolute && !url.starts_with("file://") {
        return None;
    }
    let (path, line) = if let Some((path, line)) =
        path.rsplit_once("#L").and_then(|(path, fragment)| Some((path, fragment.split('-').next()?.parse().ok()?)))
    {
        (path, Some(line))
    } else {
        crate::links::split_position(path)
    };
    let mut decoded = Vec::with_capacity(path.len());
    let bytes = path.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = bytes
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok())
        {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some((String::from_utf8_lossy(&decoded).into_owned(), line))
}

pub type Links = Vec<(Range<usize>, String)>;
pub type Spans = Vec<(Range<usize>, Inline)>;

pub fn marked(line: &str) -> (String, Spans, Links) {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut links = Vec::new();
    let (mut bold, mut code): (Option<usize>, Option<usize>) = (None, None);
    let (mut italic, mut strike): (Option<(usize, char)>, Option<usize>) = (None, None);
    let mut index = 0;
    while let Some(rest) = line.get(index..).filter(|rest| !rest.is_empty()) {
        if code.is_none()
            && rest.starts_with('[')
            && let Some((label, url, length)) = link(rest)
        {
            let start = text.len();
            text.push_str(label);
            links.push((start..text.len(), url.to_string()));
            index += length;
            continue;
        }
        if code.is_none() && rest.starts_with("**") {
            match bold.take() {
                Some(start) => spans.push((start..text.len(), Mark::Bold)),
                None => bold = Some(text.len()),
            }
            index += 2;
            continue;
        }
        if code.is_none() && rest.starts_with("~~") && (strike.is_some() || rest[2..].contains("~~")) {
            match strike.take() {
                Some(start) => spans.push((start..text.len(), Mark::Strike)),
                None => strike = Some(text.len()),
            }
            index += 2;
            continue;
        }
        if code.is_none()
            && let Some(marker) = rest.chars().next().filter(|marker| matches!(marker, '*' | '_'))
        {
            match italic {
                Some((start, open)) if open == marker => {
                    spans.push((start..text.len(), Mark::Italic));
                    italic = None;
                    index += 1;
                    continue;
                }
                None if emphasis(line, index, marker) => {
                    italic = Some((text.len(), marker));
                    index += 1;
                    continue;
                }
                _ => {}
            }
        }
        if rest.starts_with('`') {
            match code.take() {
                Some(start) => spans.push((start..text.len(), Mark::Code)),
                None => code = Some(text.len()),
            }
            index += 1;
            continue;
        }
        let character = rest.chars().next().unwrap_or(' ');
        text.push(character);
        index += character.len_utf8();
    }
    spans.retain(|(range, _)| !range.is_empty());
    let mut points: Vec<usize> = spans.iter().flat_map(|(range, _)| [range.start, range.end]).collect();
    points.sort();
    points.dedup();
    let flat = points
        .windows(2)
        .filter_map(|pair| {
            let range = pair[0]..pair[1];
            let covers = |mark: Mark| {
                spans.iter().any(|(span, kind)| *kind == mark && span.start <= range.start && range.end <= span.end)
            };
            let inline = Inline {
                bold: covers(Mark::Bold),
                code: covers(Mark::Code),
                italic: covers(Mark::Italic),
                strike: covers(Mark::Strike),
            };
            (inline != Inline::default()).then_some((range, inline))
        })
        .collect();
    (text, flat, links)
}

pub enum Block<'a> {
    Heading(&'a str),
    Item(usize, &'a str, &'a str),
    Quote(&'a str),
    Rule,
    Text(&'a str),
}

pub fn quoted(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    trimmed.strip_prefix("> ").or_else(|| (trimmed == ">").then_some(""))
}

pub fn block(line: &str) -> Block<'_> {
    let trimmed = line.trim_start();
    if let Some(quote) = quoted(line) {
        Block::Quote(quote)
    } else if let Some(heading) =
        trimmed.strip_prefix("### ").or(trimmed.strip_prefix("## ")).or(trimmed.strip_prefix("# "))
    {
        Block::Heading(heading)
    } else if trimmed.trim_end().len() >= 3
        && ['-', '*', '_'].iter().any(|mark| trimmed.trim_end().chars().all(|c| c == *mark))
    {
        Block::Rule
    } else if let Some(item) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
        let depth = line.len() - trimmed.len();
        match (item.strip_prefix("[ ] "), item.strip_prefix("[x] ").or(item.strip_prefix("[X] "))) {
            (Some(open), _) => Block::Item(depth, "○", open),
            (_, Some(done)) => Block::Item(depth, "✓", done),
            _ => Block::Item(depth, "•", item),
        }
    } else if let Some((number, item)) = trimmed.split_once(". ").filter(|(number, _)| {
        !number.is_empty() && number.len() <= 3 && number.bytes().all(|byte| byte.is_ascii_digit())
    }) {
        Block::Item(line.len() - trimmed.len(), &trimmed[..number.len() + 1], item)
    } else {
        Block::Text(line)
    }
}

pub fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.replace("\\|", "\u{0}").split('|').map(|cell| cell.trim().replace('\u{0}', "|")).collect()
}

pub fn alignments(line: &str) -> Option<Vec<(bool, bool)>> {
    let cells = cells(line);
    cells
        .iter()
        .all(|cell| cell.contains('-') && cell.chars().all(|character| character == '-' || character == ':'))
        .then(|| cells.iter().map(|cell| (cell.starts_with(':'), cell.ends_with(':'))).collect())
}

pub fn dedent(line: &str, indent: usize) -> &str {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    &line[spaces.min(indent)..]
}

pub fn image_tags(text: &str) -> Vec<(Range<usize>, usize)> {
    text.match_indices("[Image #")
        .filter_map(|(start, tag)| {
            let tail = &text[start + tag.len()..];
            let digits = tail.len() - tail.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let number = tail[..digits].parse().ok()?;
            tail[digits..].starts_with(']').then_some((start..start + tag.len() + digits + 1, number))
        })
        .collect()
}

pub fn image_label(number: usize) -> String {
    format!("{} Image #{number}", crate::icons::file("image.png").0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_list_items() {
        assert!(matches!(block("  - one"), Block::Item(2, "•", "one")));
        assert!(matches!(block("12. twelve"), Block::Item(0, "12.", "twelve")));
        assert!(matches!(block("3.5 is a number"), Block::Text(_)));
        assert!(matches!(block("2026. A year"), Block::Text(_)));
        assert!(matches!(block("- [ ] docs"), Block::Item(0, "○", "docs")));
        assert!(matches!(block("  - [x] crash"), Block::Item(2, "✓", "crash")));
        assert!(matches!(block("---"), Block::Rule));
        assert_eq!((dedent("   cargo", 3), dedent(" x", 3), dedent("     y", 3)), ("cargo", "x", "  y"));
        assert!(matches!(block("***"), Block::Rule));
        assert!(matches!(block("--"), Block::Text(_)));
        assert!(matches!(block("-*-"), Block::Text(_)));
    }

    #[test]
    fn reads_table_rows() {
        assert_eq!(cells("| Day | High \\| Low |  |"), ["Day", "High | Low", ""]);
        assert_eq!(alignments("|---|:---:|--:|"), Some(vec![(false, false), (true, true), (false, true)]));
        assert_eq!(alignments("| a | b |"), None);
    }

    #[test]
    fn reads_markdown_links() {
        let (text, spans, links) = marked("see **[the docs](https://x.dev/a)** and [b](not a url) [c](https://y.io)");
        assert_eq!(text, "see the docs and [b](not a url) c");
        assert_eq!(spans, vec![(4..12, Inline { bold: true, ..Inline::default() })]);
        assert_eq!(links, vec![(4..12, "https://x.dev/a".to_string()), (32..33, "https://y.io".to_string())]);
        assert_eq!(marked("`[a](https://x)`").2, Vec::new());
        assert_eq!(marked("[a.rs](file:///x/a.rs#L5-L9)").0, "a.rs");
        assert_eq!(marked("[a-1](conversation://a-1) done").0, "a-1 done");
        assert_eq!(marked("[`12c06cc`](https://x)").0, "12c06cc");
    }

    #[test]
    fn reads_absolute_file_links_in_agent_messages() {
        let (text, _, links) = marked("[Desktop preview](/tmp/mixed.png) · [drawing guide](/tmp/example/guide.md:12)");
        assert_eq!(text, "Desktop preview · drawing guide");
        assert_eq!(links.len(), 2);
        assert_eq!(file_link(&links[0].1), Some(("/tmp/mixed.png".into(), None)));
        assert_eq!(file_link(&links[1].1), Some(("/tmp/example/guide.md".into(), Some(12))));
        assert_eq!(file_link("/tmp/a.rs:12:4"), Some(("/tmp/a.rs".into(), Some(12))));
        assert_eq!(file_link("/tmp/a.rs:12-14"), Some(("/tmp/a.rs".into(), Some(12))));
        assert_eq!(marked("[report](</tmp/my report.md:3>)").0, "report");
        assert_eq!(marked("[report](</tmp/report (draft).md:3>)").2[0].1, "/tmp/report (draft).md:3");
        assert_eq!(marked("[report](/tmp/report(draft).md:3)").2[0].1, "/tmp/report(draft).md:3");
        assert_eq!(file_link("/tmp/tag#Latest.md"), Some(("/tmp/tag#Latest.md".into(), None)));
        assert_eq!(file_link("file:///tmp/my%20report.md#L3-L5"), Some(("/tmp/my report.md".into(), Some(3))));
        assert_eq!(file_link(r"C:\work\file.rs:7"), Some((r"C:\work\file.rs".into(), Some(7))));
        assert_eq!(file_link(r"\\server\share\file.rs:7"), Some((r"\\server\share\file.rs".into(), Some(7))));
    }

    #[test]
    fn reads_marks_around_multibyte_text() {
        for line in ["*é", "_ж_", "[_é", "*привет* і _світ_", "[é](https://x) *ü*"] {
            marked(line);
        }
        assert_eq!(marked("*привет*").0, "привет");
    }
}
