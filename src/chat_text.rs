use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, Entity, FontWeight, HighlightStyle, InteractiveText, IntoElement, ParentElement, Pixels, Point,
    SharedString, StyledText, TextLayout, UnderlineStyle, WeakEntity, div, px,
};

use crate::highlight::Token;
use crate::messages::{Message, Role};
use crate::session::{Session, SessionEvent};
use crate::terminal::links::{Target, tokens};
use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Spot {
    pub message: usize,
    pub line: usize,
    pub cell: usize,
    pub offset: usize,
}

type Key = (usize, usize, usize);
pub type Line = (usize, usize);

#[derive(Default)]
pub struct Selection {
    pub range: Option<(Spot, Spot)>,
    pub dragging: bool,
    pub menu: Option<Point<Pixels>>,
    pub runs: Runs,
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
        let gap = |at: Pixels, start: Pixels, end: Pixels| {
            f32::from(if at < start {
                start - at
            } else if at > end {
                at - end
            } else {
                px(0.0)
            })
        };
        let distance = |layout: &TextLayout| {
            let bounds = layout.bounds();
            (gap(position.y, bounds.top(), bounds.bottom()), gap(position.x, bounds.left(), bounds.right()))
        };
        let (key, layout) = runs.iter().min_by(|a, b| {
            let ((ay, ax), (by, bx)) = (distance(&a.1), distance(&b.1));
            (ay + ax).total_cmp(&(by + bx)).then(ay.total_cmp(&by))
        })?;
        let bounds = layout.bounds();
        if exact && !bounds.contains(&position) {
            return None;
        }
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
        self.dragging = clicks < 3;
    }

    pub fn drag(&mut self, position: Point<Pixels>) {
        if let (Some((anchor, _)), Some(head)) = (self.range, self.spot_at(position, false)) {
            self.range = Some((anchor, head));
        }
    }

    pub fn release(&mut self, position: Point<Pixels>) {
        if self.dragging {
            self.drag(position);
        }
        self.dragging = false;
        self.menu = self.ordered().map(|_| position);
    }

    pub fn clear(&mut self) {
        self.range = None;
        self.menu = None;
        self.dragging = false;
    }
}

fn selected(range: Option<(Spot, Spot)>, key: Key, len: usize) -> Option<Range<usize>> {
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
    let end = tail.find(')')?;
    let url = &tail[..end];
    let fine = !label.is_empty()
        && !label.contains(['[', ']'])
        && (url.starts_with("http") || url.starts_with("file://"))
        && !url.contains(char::is_whitespace);
    let label = label.strip_prefix('`').and_then(|inner| inner.strip_suffix('`')).unwrap_or(label);
    fine.then_some((label, url, close + 2 + end + 1))
}

fn target(url: &str) -> Target {
    let (path, fragment) = url.split_once('#').unwrap_or((url, ""));
    let line = fragment.strip_prefix('L').and_then(|lines| lines.split('-').next()?.parse().ok());
    crate::folder_from_url(path).map_or_else(|| Target::Url(url.to_string()), |path| Target::File(path, line))
}

type Links = Vec<(Range<usize>, String)>;
type Spans = Vec<(Range<usize>, Inline)>;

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

pub fn dedent(line: &str, indent: usize) -> &str {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    &line[spaces.min(indent)..]
}

pub fn table_start(line: &str, next: Option<&&str>) -> bool {
    line.trim_start().starts_with('|') && next.is_some_and(|next| crate::chat::alignments(next).is_some())
}

pub fn shown(message: &Message) -> Vec<(Line, String)> {
    if message.role == Role::User {
        return message
            .text
            .lines()
            .enumerate()
            .map(|(at, line)| ((at, 0), quoted(line).unwrap_or(line).to_string()))
            .collect();
    }
    let lines: Vec<&str> = message.text.lines().collect();
    let mut out = Vec::new();
    let mut fenced: Option<usize> = None;
    let mut at = 0;
    while at < lines.len() {
        let (index, line) = (at, lines[at]);
        at += 1;
        if fenced.is_none()
            && table_start(line, lines.get(at))
            && let Some(aligns) = lines.get(at).and_then(|next| crate::chat::alignments(next))
        {
            let row = |out: &mut Vec<(Line, String)>, index: usize, line: &str| {
                let cells = crate::chat::cells(line);
                out.extend(
                    (0..aligns.len()).map(|cell| ((index, cell), marks(cells.get(cell).map_or("", String::as_str)).0)),
                );
            };
            row(&mut out, index, line);
            at += 1;
            while let Some(next) = lines.get(at).filter(|row| row.trim_start().starts_with('|')) {
                row(&mut out, at, next);
                at += 1;
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            fenced = match fenced {
                Some(_) => None,
                None => Some(line.len() - line.trim_start().len()),
            };
            continue;
        }
        if let Some(indent) = fenced {
            out.push(((index, 0), dedent(line, indent).to_string()));
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let body = match block(line) {
            Block::Heading(text) | Block::Item(_, _, text) | Block::Quote(text) | Block::Text(text) => text,
            Block::Rule => continue,
        };
        out.push(((index, 0), marks(body).0));
    }
    out
}

pub fn copied(messages: &[Message], from: Spot, to: Spot) -> String {
    let (first, last) = ((from.message, from.line, from.cell), (to.message, to.line, to.cell));
    let mut parts: Vec<String> = Vec::new();
    for (index, message) in messages.iter().enumerate().take(to.message + 1).skip(from.message) {
        let mut lines: Vec<(usize, String)> = Vec::new();
        for ((line, cell), text) in shown(message) {
            let key = (index, line, cell);
            if key < first || key > last {
                continue;
            }
            let start = if key == first { from.offset.min(text.len()) } else { 0 };
            let end = if key == last { to.offset.min(text.len()) } else { text.len() };
            let text = text.get(start..end.max(start)).unwrap_or_default();
            match lines.last_mut() {
                Some((previous, joined)) if *previous == line => {
                    joined.push_str(" | ");
                    joined.push_str(text);
                }
                _ => lines.push((line, text.to_string())),
            }
        }
        if !lines.is_empty() {
            parts.push(lines.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("\n"));
        }
    }
    parts.join("\n\n")
}

pub type Runs = Rc<RefCell<Vec<(Key, TextLayout)>>>;
pub type Tabs = HashMap<String, Entity<Session>>;

pub struct Paint<'a> {
    pub theme: &'a Theme,
    pub range: Option<(Spot, Spot)>,
    pub runs: &'a Runs,
    pub links: &'a HashMap<String, Target>,
    pub tabs: &'a Tabs,
    pub size: f32,
    pub session: WeakEntity<Session>,
    pub query: &'a str,
    pub current: Option<Spot>,
    pub code: &'a Code,
}

pub type Colors = Vec<Vec<(Range<usize>, Token)>>;
pub type Code = RefCell<HashMap<u64, Rc<Colors>>>;

pub fn code_tokens(language: &str, lines: &[&str], paint: &Paint) -> Option<Rc<Colors>> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (language, lines).hash(&mut hasher);
    let key = hasher.finish();
    if let Some(found) = paint.code.borrow().get(&key) {
        return Some(found.clone());
    }
    let found = Rc::new(line_tokens(language, lines)?);
    paint.code.borrow_mut().insert(key, found.clone());
    Some(found)
}

fn line_tokens(language: &str, lines: &[&str]) -> Option<Colors> {
    let ranges = crate::highlight::highlight(crate::highlight::language_for(language)?, &lines.join("\n"))?;
    let mut start = 0;
    Some(
        lines
            .iter()
            .map(|line| {
                let end = start + line.len();
                let inside = ranges
                    .iter()
                    .filter(|(range, _)| range.start < end && start < range.end)
                    .map(|(range, token)| (range.start.max(start) - start..range.end.min(end) - start, *token))
                    .collect();
                start = end + 1;
                inside
            })
            .collect(),
    )
}

pub fn hits(text: &str, query: &str) -> Vec<usize> {
    if query.is_empty() {
        return Vec::new();
    }
    let (text, query) = (text.to_ascii_lowercase(), query.to_ascii_lowercase());
    text.match_indices(&query).map(|(at, _)| at).collect()
}

pub fn run(text: &str, key: Option<Key>, markdown: bool, paint: &Paint) -> AnyElement {
    colored(text, key, markdown, &[], paint)
}

pub fn colored(
    text: &str,
    key: Option<Key>,
    markdown: bool,
    syntax: &[(Range<usize>, Token)],
    paint: &Paint,
) -> AnyElement {
    let theme = paint.theme;
    let (shown, spans, named) = if markdown { marked(text) } else { (text.to_string(), Vec::new(), Vec::new()) };
    let selected = key.and_then(|key| selected(paint.range, key, shown.len()));
    let overlaps =
        |range: &Range<usize>| named.iter().any(|(name, _)| range.start < name.end && name.start < range.end);
    let links: Vec<(Range<usize>, Target)> = tokens(&shown)
        .into_iter()
        .filter(|(range, _)| !overlaps(range))
        .filter_map(|(range, token)| paint.links.get(token).map(|target| (range, target.clone())))
        .chain(named.iter().map(|(range, url)| (range.clone(), target(url))))
        .collect();
    let tabs: Vec<(Range<usize>, String, Entity<Session>)> = tokens(&shown)
        .into_iter()
        .filter(|(range, token)| !overlaps(range) && !paint.links.contains_key(*token))
        .filter_map(|(range, token)| paint.tabs.get(token).map(|tab| (range, token.to_string(), tab.clone())))
        .collect();
    let mut points: Vec<usize> = vec![0, shown.len()];
    points.extend(spans.iter().flat_map(|(range, _)| [range.start, range.end]));
    points.extend(selected.iter().flat_map(|range| [range.start, range.end]));
    points.extend(links.iter().flat_map(|(range, _)| [range.start, range.end]));
    points.extend(tabs.iter().flat_map(|(range, _, _)| [range.start, range.end]));
    let found: Vec<Range<usize>> = match key {
        Some(_) => hits(&shown, paint.query).into_iter().map(|at| at..at + paint.query.len()).collect(),
        None => Vec::new(),
    };
    let now = key.and_then(|key| {
        paint.current.filter(|spot| (spot.message, spot.line, spot.cell) == key).map(|spot| spot.offset)
    });
    points.extend(found.iter().flat_map(|range| [range.start, range.end]));
    points.extend(syntax.iter().flat_map(|(range, _)| [range.start, range.end]).filter(|point| *point <= shown.len()));
    points.sort();
    points.dedup();
    let within = |outer: &Range<usize>, inner: &Range<usize>| outer.start <= inner.start && inner.end <= outer.end;
    let highlights: Vec<(Range<usize>, HighlightStyle)> = points
        .windows(2)
        .filter_map(|pair| {
            let range = pair[0]..pair[1];
            let inline =
                spans.iter().find(|(span, _)| within(span, &range)).map(|(_, inline)| *inline).unwrap_or_default();
            let Inline { bold, code, italic, strike } = inline;
            let link = links
                .iter()
                .map(|(link, _)| link)
                .chain(tabs.iter().map(|(tab, _, _)| tab))
                .any(|link| within(link, &range));
            let chosen = selected.as_ref().is_some_and(|selected| within(selected, &range));
            let hit = found.iter().find(|found| within(found, &range));
            let current = hit.is_some_and(|hit| Some(hit.start) == now);
            let token = syntax.iter().find(|(token, _)| within(token, &range)).map(|(_, token)| *token);
            (inline != Inline::default() || link || chosen || hit.is_some() || token.is_some()).then(|| {
                let style = HighlightStyle {
                    font_weight: bold.then_some(FontWeight::BOLD),
                    font_style: italic.then_some(gpui::FontStyle::Italic),
                    strikethrough: strike
                        .then_some(gpui::StrikethroughStyle { thickness: px(1.0), color: Some(theme.muted) }),
                    color: if code || link {
                        Some(theme.accent)
                    } else {
                        token.map(|token| crate::editor::token_color(token, theme))
                    },
                    background_color: if chosen {
                        Some(theme.accent.opacity(0.3))
                    } else if current {
                        Some(theme.yellow.opacity(0.7))
                    } else {
                        hit.map(|_| theme.yellow.opacity(0.3))
                    },
                    underline: link.then_some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(theme.accent.opacity(0.6)),
                        wavy: false,
                    }),
                    ..Default::default()
                };
                (range, style)
            })
        })
        .collect();
    let id = SharedString::from(format!("chat-run-{key:?}-{shown}"));
    let styled = StyledText::new(shown).with_highlights(highlights);
    let layout = styled.layout().clone();
    let element = if links.is_empty() && tabs.is_empty() {
        styled.into_any_element()
    } else {
        let session = paint.session.clone();
        let (mut ranges, targets): (Vec<Range<usize>>, Vec<Target>) = links.into_iter().unzip();
        ranges.extend(tabs.iter().map(|(range, _, _)| range.clone()));
        let ids: Vec<String> = tabs.iter().map(|(_, id, _)| id.clone()).collect();
        let files: Vec<(Range<usize>, std::path::PathBuf, Option<usize>)> = ranges
            .iter()
            .zip(&targets)
            .filter_map(|(range, target)| match target {
                Target::File(path, line) => Some((range.clone(), path.clone(), *line)),
                Target::Url(_) => None,
            })
            .collect();
        let text = InteractiveText::new(id, styled).on_click(ranges, move |index, window, cx| {
            match targets.get(index).cloned() {
                Some(Target::Url(url)) => cx.open_url(&url),
                Some(Target::File(path, line)) => {
                    let _ = session.update(cx, |_, cx| cx.emit(SessionEvent::OpenPath(path, line)));
                }
                None if window.modifiers().secondary(cx) => {
                    if let Some(tab) = ids.get(index - targets.len()).cloned() {
                        let _ = session.update(cx, |_, cx| cx.emit(SessionEvent::Watch(tab)));
                    }
                }
                None => {}
            }
        });
        if tabs.is_empty() && files.is_empty() {
            text.into_any_element()
        } else {
            text.tooltip(move |at, _, cx| {
                if let Some((_, path, line)) = files.iter().find(|(range, _, _)| range.contains(&at)) {
                    return Some(crate::chat_preview::file(path.clone(), *line, cx));
                }
                tabs.iter().find(|(range, _, _)| range.contains(&at)).map(|(_, _, tab)| crate::chat::preview(tab, cx))
            })
            .into_any_element()
        }
    };
    let Some(key) = key else { return element };
    let runs = paint.runs.clone();
    div()
        .child(element)
        .on_children_prepainted(move |_, _, _| runs.borrow_mut().push((key, layout.clone())))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_code_by_line() {
        let lines = line_tokens("rust", &["fn main() {", "    let x = 1;", "}"]).unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains(&(0..2, Token::Keyword)));
        assert!(lines[1].contains(&(4..7, Token::Keyword)));
        assert!(lines[1].iter().all(|(range, _)| range.end <= "    let x = 1;".len()));
        assert!(line_tokens("nonsense", &["x"]).is_none());
    }

    #[test]
    fn shows_the_selectable_lines() {
        let message = Message::new(
            Role::Assistant,
            "# Title\n\nrun `cargo test`\n- **one**\n```\nfn a() {}\n```\n| a | b |\n|---|---|\n| 1 | 2 |\nend",
        );
        let lines = shown(&message);
        assert_eq!(
            lines,
            vec![
                ((0, 0), "Title".to_string()),
                ((2, 0), "run cargo test".to_string()),
                ((3, 0), "one".to_string()),
                ((5, 0), "fn a() {}".to_string()),
                ((7, 0), "a".to_string()),
                ((7, 1), "b".to_string()),
                ((9, 0), "1".to_string()),
                ((9, 1), "2".to_string()),
                ((10, 0), "end".to_string())
            ]
        );
    }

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
    fn reads_markdown_links() {
        let (text, spans, links) = marked("see **[the docs](https://x.dev/a)** and [b](not a url) [c](https://y.io)");
        assert_eq!(text, "see the docs and [b](not a url) c");
        assert_eq!(spans, vec![(4..12, Inline { bold: true, ..Inline::default() })]);
        assert_eq!(links, vec![(4..12, "https://x.dev/a".to_string()), (32..33, "https://y.io".to_string())]);
        assert_eq!(marked("`[a](https://x)`").2, Vec::new());
        assert_eq!(marked("[a.rs](file:///x/a.rs#L5-L9)").0, "a.rs");
        assert_eq!(marked("[`12c06cc`](https://x)").0, "12c06cc");
        assert_eq!(target("file:///x/a%20b.rs#L5-L9"), Target::File("/x/a b.rs".into(), Some(5)));
        assert_eq!(target("https://y.io"), Target::Url("https://y.io".into()));
    }

    #[test]
    fn reads_marks_around_multibyte_text() {
        for line in ["*é", "_ж_", "[_é", "*привет* і _світ_", "[é](https://x) *ü*"] {
            marked(line);
        }
        assert_eq!(marked("*привет*").0, "привет");
    }

    #[test]
    fn strips_quote_marks() {
        let user = Message::new(Role::User, "> quoted line\n>\nmy answer");
        assert_eq!(
            shown(&user),
            vec![((0, 0), "quoted line".to_string()), ((1, 0), String::new()), ((2, 0), "my answer".to_string())]
        );
        let agent = Message::new(Role::Assistant, "> **note**\ntext");
        assert_eq!(shown(&agent), vec![((0, 0), "note".to_string()), ((1, 0), "text".to_string())]);
        assert_eq!(quoted("a > b"), None);
    }

    #[test]
    fn finds_hits_ignoring_case() {
        assert_eq!(hits("Foo bar foo", "foo"), vec![0, 8]);
        assert_eq!(hits("Foo", ""), Vec::<usize>::new());
        assert_eq!(hits("aaa", "aa"), vec![0]);
    }

    #[test]
    fn copies_across_messages() {
        let messages = vec![
            Message::new(Role::User, "first line\nsecond"),
            Message::new(Role::Assistant, "reply **here**\n\nmore text"),
        ];
        let from = Spot { message: 0, line: 1, offset: 3, ..Spot::default() };
        let to = Spot { message: 1, line: 2, offset: 4, ..Spot::default() };
        assert_eq!(copied(&messages, from, to), "ond\n\nreply here\nmore");
        let table =
            vec![Message::new(Role::Assistant, "| Tool | Who |\n|---|:---:|\n| `edit` | **the** agent |\n| x |")];
        let from = Spot { line: 0, cell: 1, ..Spot::default() };
        let to = Spot { line: 3, cell: 1, offset: 0, ..Spot::default() };
        assert_eq!(copied(&table, from, to), "Who\nedit | the agent\nx | ");
    }

    #[test]
    fn finds_words() {
        assert_eq!(word("say hello_there now", 6), (4, 15));
        assert_eq!(word("héllo wörld", 10), (7, 13));
        assert_eq!(word("a  b", 2), (2, 2));
    }
}
