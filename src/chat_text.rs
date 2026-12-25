use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FontFeatures, FontWeight, HighlightStyle, Hsla, InteractiveText, IntoElement,
    ParentElement, Pixels, Point, RenderOnce, Rgba, SharedString, StyledText, TextLayout, TextRun, TextStyle,
    UnderlineStyle, WeakEntity, Window, div, px,
};

use crate::acts::Act;
use crate::highlight::Token;
use crate::messages::{Command, Message, Picture, Role, bare, command};
use crate::session::{Session, SessionEvent};
use crate::terminal::links::{Target, tokens};
use crate::theme::Theme;
pub use nucli_core::markdown::{Block, Inline, block, dedent, image_label, image_tags, marked, marks, quoted};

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

    fn clicked(&self, position: Point<Pixels>) -> bool {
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

fn target(url: &str) -> Target {
    nucli_core::markdown::file_link(url)
        .map_or_else(|| Target::Url(url.to_string()), |(path, line)| Target::File(path.into(), line))
}

pub fn file_label(token: &str, path: &std::path::Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let suffix = token.rfind(name.as_str()).map_or("", |at| &token[at + name.len()..]);
    let suffix = if suffix.starts_with(':') { suffix } else { "" };
    format!("{}{name}{suffix}", if token.starts_with('@') { "@" } else { "" })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Swap {
    pub raw: Range<usize>,
    pub shown: Range<usize>,
    pub text: String,
    pub image: Option<usize>,
}

pub fn padded(before: &str, label: &str, after: &str) -> String {
    let touches = |side: Option<char>| if side.is_some_and(|side| !side.is_whitespace()) { " " } else { "" };
    format!("{}{label}{}", touches(before.chars().next_back()), touches(after.chars().next()))
}

pub fn display(text: &str, links: &HashMap<String, Target>) -> (String, Vec<Swap>) {
    let mut found: Vec<(Range<usize>, String, Option<usize>)> = tokens(text)
        .into_iter()
        .filter_map(|(range, token)| match links.get(token) {
            Some(Target::File(path, _)) => Some((range, file_label(token, path), None)),
            _ => None,
        })
        .filter(|(range, label, _)| text[range.clone()] != *label)
        .collect();
    for (range, number) in image_tags(text) {
        found.retain(|(other, _, _)| other.end <= range.start || range.end <= other.start);
        found.push((range, image_label(number), Some(number)));
    }
    found.sort_by_key(|(range, _, _)| range.start);
    let mut shown = String::new();
    let mut swaps = Vec::new();
    let mut at = 0;
    for (range, label, image) in found {
        shown.push_str(&text[at..range.start]);
        let start = shown.len();
        let label = if image.is_some() { padded(&shown, &label, &text[range.end..]) } else { label };
        shown.push_str(&label);
        swaps.push(Swap {
            raw: range.clone(),
            shown: start..shown.len(),
            text: text[range.clone()].to_string(),
            image,
        });
        at = range.end;
    }
    shown.push_str(&text[at..]);
    (shown, swaps)
}

fn moved(at: usize, swaps: &[Swap]) -> usize {
    let mut shift = 0isize;
    for swap in swaps {
        if at >= swap.raw.end {
            shift = swap.shown.end as isize - swap.raw.end as isize;
        } else if at > swap.raw.start {
            return swap.shown.start;
        } else {
            break;
        }
    }
    (at as isize + shift) as usize
}

fn moved_range(range: &Range<usize>, swaps: &[Swap]) -> Range<usize> {
    moved(range.start, swaps)..moved(range.end, swaps)
}

pub fn expand(text: &str, swaps: &[Swap], range: Range<usize>) -> String {
    let mut out = String::new();
    let mut at = range.start;
    for swap in swaps.iter().filter(|swap| range.start <= swap.shown.start && swap.shown.end <= range.end) {
        out.push_str(text.get(at..swap.shown.start).unwrap_or_default());
        out.push_str(&swap.text);
        at = swap.shown.end;
    }
    out.push_str(text.get(at..range.end).unwrap_or_default());
    out
}

pub fn table_start(line: &str, next: Option<&&str>) -> bool {
    line.trim_start().starts_with('|') && next.is_some_and(|next| crate::chat::alignments(next).is_some())
}

pub type Shown = (Line, String, Vec<Swap>);

pub struct EventLine {
    pub text: String,
    pub tab: Option<(String, String)>,
}

pub struct Event {
    pub acts: Vec<Act>,
    pub lines: Vec<EventLine>,
    pub acts_first: bool,
}

impl Event {
    pub fn said(&self) -> impl Iterator<Item = (usize, &Act, &str)> {
        let mut next = self.lines.len();
        self.acts.iter().filter_map(move |act| {
            let text = act.text.as_deref()?;
            let first = next;
            next += text.lines().count();
            Some((first, act, text))
        })
    }
}

pub fn event(text: &str) -> Option<Event> {
    let told = text.starts_with("[nucli]");
    if !told && !crate::idea_view::is_reply(text) {
        return None;
    }
    let (acts, rest) = crate::acts::from_user(text);
    if !told && acts.is_empty() {
        return None;
    }
    let rest = unasked(&rest);
    let lines = crate::nucleus::report::headlines(&rest).map(event_line).filter(|line| !line.text.is_empty()).collect();
    Some(Event { acts_first: text.lines().next() != rest.lines().next(), acts, lines })
}

fn unasked(text: &str) -> String {
    let mut text = text.to_string();
    while let Some(start) = text.find(". Answer it with `nucli idea answer ") {
        let end = text[start..].find('\n').map_or(text.len(), |end| start + end);
        let options = text[..start].rfind(" (options: ").filter(|_| text[..start].ends_with(')'));
        text.replace_range(options.unwrap_or(start)..end, "");
    }
    text
}

fn about_idea(line: &str) -> Option<EventLine> {
    let said = |text: String| Some(EventLine { text, tab: None });
    if let Some(rest) = line.strip_prefix("handoff ") {
        let (_, rest) = rest.split_once(" from idea ")?;
        let (_, titled) = rest.split_once(": ")?;
        return said(titled.to_string());
    }
    let rest = line.strip_prefix("idea ")?;
    if let Some((_, asked)) = rest.split_once(": tab ") {
        let (id, asked) = asked.split_once(" (")?;
        let (title, asked) = asked.split_once(") asks")?;
        let (_, question) = asked.split_once(": ")?;
        let text = format!("{} asks: {question}", crate::acts::short(title));
        return Some(EventLine { text, tab: Some((id.to_string(), title.to_string())) });
    }
    if rest.split_once(' ').is_some_and(|(_, rest)| rest.starts_with("is assigned to you.")) {
        return said("An idea is assigned to you".into());
    }
    if let Some((title, blocker)) = rest.split_once(" (").and_then(|(_, rest)| rest.split_once(") is blocked: ")) {
        return said(format!("{} is blocked: {blocker}", crate::acts::short(title)));
    }
    let (_, blocker) = rest.split_once(" is blocked: ")?;
    said(format!("Blocked: {blocker}"))
}

fn event_line(line: &str) -> EventLine {
    let line = line.strip_prefix("[nucli]").unwrap_or(line).trim();
    let line = line.split(" See it with `nucli ").next().unwrap_or(line);
    let line = line.split_once(crate::nucleus::report::MARK).map_or(line, |(head, _)| head);
    let line = crate::acts::unhinted(line);
    if let Some(told) = about_idea(line) {
        return told;
    }
    let about_tab = || {
        let (id, rest) = line.strip_prefix("tab ")?.split_once(" (")?;
        let (title, rest) = rest.split_once("): ")?;
        (!id.contains(' ')).then_some((id, title, rest.strip_suffix('.').unwrap_or(rest)))
    };
    let Some((id, title, rest)) = about_tab() else { return EventLine { text: line.to_string(), tab: None } };
    let name = crate::acts::short(title);
    let did = [" finished", " is waiting"].iter().filter_map(|did| rest.find(did)).min();
    let text = match did.filter(|at| !rest[..*at].contains(['.', ','])) {
        Some(at) => format!("{name}{}", &rest[at..]),
        None => format!("{name}: {rest}"),
    };
    EventLine { text, tab: Some((id.to_string(), title.to_string())) }
}

pub fn shown(message: &Message, links: &HashMap<String, Target>) -> Vec<Shown> {
    if message.role != Role::User {
        return rendered(&message.text, 0, links);
    }
    let slash = command(&message.text) == Some(Command::Slash);
    if let Some(event) = event(&message.text) {
        let said = event.said().flat_map(|(_, _, text)| text.lines()).map(|line| quoted(line).unwrap_or(line));
        return event
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .chain(said)
            .enumerate()
            .map(|(at, line)| {
                let (text, swaps) = display(line, links);
                ((at, 0), text, swaps)
            })
            .collect();
    }
    let mut out: Vec<Shown> = bare(&message.text)
        .lines()
        .map(|line| quoted(line).unwrap_or(line))
        .chain(if slash { "" } else { &message.output }.lines())
        .enumerate()
        .map(|(at, line)| {
            let (text, swaps) = display(line, links);
            ((at, 0), text, swaps)
        })
        .collect();
    if slash {
        out.extend(rendered(&message.output, out.len(), links));
    }
    out
}

fn rendered(text: &str, offset: usize, links: &HashMap<String, Target>) -> Vec<Shown> {
    let short = |text: &str| display(text, links);
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Shown> = Vec::new();
    let mut fenced: Option<(usize, char, usize)> = None;
    let mut at = 0;
    while at < lines.len() {
        let (index, line) = (offset + at, lines[at]);
        at += 1;
        if fenced.is_none()
            && table_start(line, lines.get(at))
            && let Some(aligns) = lines.get(at).and_then(|next| crate::chat::alignments(next))
        {
            let row = |out: &mut Vec<Shown>, index: usize, line: &str| {
                let cells = crate::chat::cells(line);
                out.extend((0..aligns.len()).map(|cell| {
                    let (text, swaps) = short(&marks(cells.get(cell).map_or("", String::as_str)).0);
                    ((index, cell), text, swaps)
                }));
            };
            row(&mut out, index, line);
            at += 1;
            while let Some(next) = lines.get(at).filter(|row| row.trim_start().starts_with('|')) {
                row(&mut out, offset + at, next);
                at += 1;
            }
            continue;
        }
        if let Some((indent, marker, length)) = fenced {
            if crate::chat::closing_fence(line, marker, length) {
                fenced = None;
            } else {
                out.push(((index, 0), dedent(line, indent).to_string(), Vec::new()));
            }
            continue;
        }
        if let Some((marker, length, _)) = crate::chat::fence(line) {
            fenced = Some((line.len() - line.trim_start().len(), marker, length));
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let body = match block(line) {
            Block::Heading(text) | Block::Item(_, _, text) | Block::Quote(text) | Block::Text(text) => text,
            Block::Rule => continue,
        };
        let (text, swaps) = short(&marks(body).0);
        out.push(((index, 0), text, swaps));
    }
    out
}

pub fn copied(messages: &[Message], links: &HashMap<String, Target>, from: Spot, to: Spot) -> String {
    let (first, last) = ((from.message, from.line, from.cell), (to.message, to.line, to.cell));
    let mut parts: Vec<String> = Vec::new();
    for (index, message) in messages.iter().enumerate().take(to.message + 1).skip(from.message) {
        let mut lines: Vec<(usize, String)> = Vec::new();
        for ((line, cell), text, swaps) in shown(message, links) {
            let key = (index, line, cell);
            if key < first || key > last {
                continue;
            }
            let start = if key == first { from.offset.min(text.len()) } else { 0 };
            let end = if key == last { to.offset.min(text.len()) } else { text.len() };
            let text = expand(&text, &swaps, start..end.max(start));
            match lines.last_mut() {
                Some((previous, joined)) if *previous == line => {
                    joined.push_str(" | ");
                    joined.push_str(&text);
                }
                _ => lines.push((line, text)),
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

#[derive(Clone)]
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
    pub images: &'a [(usize, Picture)],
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
    draw(text, key, markdown, true, &[], paint)
}

pub fn ansi(text: &str, theme: &Theme) -> AnyElement {
    let (shown, spans) = ansi_spans(text, theme);
    let highlights: Vec<(Range<usize>, HighlightStyle)> = spans
        .into_iter()
        .filter_map(|(range, fg, bg)| {
            (fg.is_some() || bg.is_some())
                .then(|| (range, HighlightStyle { color: fg, background_color: bg, ..Default::default() }))
        })
        .collect();
    let plain = urls(&shown);
    deferred(move |window| {
        styled(StyledText::new(shown.clone()), shown.into(), highlights, &plain, window).into_any_element()
    })
}

#[derive(IntoElement)]
struct Deferred(Box<dyn FnOnce(&mut Window) -> AnyElement>);

impl RenderOnce for Deferred {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        (self.0)(window)
    }
}

fn deferred(build: impl FnOnce(&mut Window) -> AnyElement + 'static) -> AnyElement {
    Deferred(Box::new(build)).into_any_element()
}

pub fn urls(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    text.split_inclusive(char::is_whitespace)
        .filter_map(|word| {
            let start = at;
            at += word.len();
            word.contains("://").then(|| start..start + word.trim_end().len())
        })
        .collect()
}

fn styled(
    element: StyledText,
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    plain: &[Range<usize>],
    window: &Window,
) -> StyledText {
    if plain.is_empty() {
        return element.with_highlights(highlights);
    }
    let runs = unjoined(&window.text_style(), text.len(), &highlights, plain);
    element.with_runs(runs)
}

fn unjoined(
    base: &TextStyle,
    len: usize,
    highlights: &[(Range<usize>, HighlightStyle)],
    plain: &[Range<usize>],
) -> Vec<TextRun> {
    let mut points = vec![0, len];
    points.extend(highlights.iter().flat_map(|(range, _)| [range.start, range.end]));
    points.extend(plain.iter().flat_map(|range| [range.start, range.end]));
    points.sort();
    points.dedup();
    points
        .windows(2)
        .map(|pair| {
            let style = highlights.iter().find(|(range, _)| range.contains(&pair[0]));
            let style = style.map(|(_, style)| *style).unwrap_or_default();
            let mut run = base.clone().highlight(style).to_run(pair[1] - pair[0]);
            if plain.iter().any(|range| range.contains(&pair[0])) {
                run.font.features = FontFeatures::disable_ligatures();
            }
            run
        })
        .collect()
}

type AnsiSpan = (Range<usize>, Option<Hsla>, Option<Hsla>);

pub fn ansi_spans(text: &str, theme: &Theme) -> (String, Vec<AnsiSpan>) {
    let table = crate::terminal::view::color_table(theme);
    let hsla = |c: alacritty_terminal::vte::ansi::Rgb| {
        Rgba { r: c.r as f32 / 255.0, g: c.g as f32 / 255.0, b: c.b as f32 / 255.0, a: 1.0 }.into()
    };
    let chars: Vec<char> = text.chars().collect();
    let mut shown = String::new();
    let mut marks: Vec<(usize, Option<Hsla>, Option<Hsla>)> = vec![(0, None, None)];
    let mut fg: Option<Hsla> = None;
    let mut bg: Option<Hsla> = None;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if c != '\x1b' {
            shown.push(c);
            index += 1;
            continue;
        }
        index += 1;
        if index >= chars.len() {
            break;
        }
        match chars[index] {
            '[' => {
                index += 1;
                let start = index;
                while index < chars.len() && !('\u{40}'..='\u{7e}').contains(&chars[index]) {
                    index += 1;
                }
                if index >= chars.len() {
                    break;
                }
                let (body, last) = (chars[start..index].to_vec(), chars[index]);
                index += 1;
                if last == 'm' {
                    let params: Vec<u32> =
                        body.iter().collect::<String>().split(';').filter_map(|part| part.parse().ok()).collect();
                    let mut at = 0;
                    while at < params.len() {
                        let mut step = 1;
                        match params[at] {
                            0 => (fg, bg) = (None, None),
                            30..=37 => fg = Some(hsla(table[(params[at] - 30) as usize])),
                            90..=97 => fg = Some(hsla(table[(params[at] - 90 + 8) as usize])),
                            39 => fg = None,
                            40..=47 => bg = Some(hsla(table[(params[at] - 40) as usize])),
                            100..=107 => bg = Some(hsla(table[(params[at] - 100 + 8) as usize])),
                            49 => bg = None,
                            38 | 48 => {
                                let color = match (params.get(at + 1), params.get(at + 2)) {
                                    (Some(5), Some(n)) if *n < 256 => {
                                        step = 3;
                                        Some(hsla(table[*n as usize]))
                                    }
                                    (Some(2), Some(_)) if at + 4 < params.len() => {
                                        step = 5;
                                        Some(hsla(alacritty_terminal::vte::ansi::Rgb {
                                            r: params[at + 2] as u8,
                                            g: params[at + 3] as u8,
                                            b: params[at + 4] as u8,
                                        }))
                                    }
                                    _ => None,
                                };
                                if params[at] == 38 {
                                    fg = color.or(fg);
                                } else {
                                    bg = color.or(bg);
                                }
                            }
                            _ => {}
                        }
                        at += step;
                    }
                    let line = shown.len();
                    if marks.last().is_none_or(|(_, last_fg, last_bg)| *last_fg != fg || *last_bg != bg) {
                        marks.push((line, fg, bg));
                    }
                }
            }
            ']' => {
                index += 1;
                while index < chars.len() && chars[index] != '\u{7}' && chars[index] != '\x1b' {
                    index += 1;
                }
                index += if chars.get(index) == Some(&'\x1b') { 2 } else { 1 };
            }
            _ => index += 1,
        }
    }
    let mut spans = Vec::new();
    for pair in marks.windows(2) {
        let (start, fg, bg) = pair[0];
        let end = pair[1].0;
        if end > start {
            spans.push((start..end, fg, bg));
        }
    }
    (shown, spans)
}

pub fn colored(
    text: &str,
    key: Option<Key>,
    markdown: bool,
    syntax: &[(Range<usize>, Token)],
    paint: &Paint,
) -> AnyElement {
    draw(text, key, markdown, false, syntax, paint)
}

enum Hit {
    Link(Target),
    Image(Option<Picture>),
    Tab(String, Entity<Session>),
}

fn draw(
    text: &str,
    key: Option<Key>,
    markdown: bool,
    short: bool,
    syntax: &[(Range<usize>, Token)],
    paint: &Paint,
) -> AnyElement {
    let theme = paint.theme;
    let (raw, spans, named) = if markdown { marked(text) } else { (text.to_string(), Vec::new(), Vec::new()) };
    let (shown, swaps) = if short { display(&raw, paint.links) } else { (raw.clone(), Vec::new()) };
    let spans: Vec<(Range<usize>, Inline)> =
        spans.into_iter().map(|(range, inline)| (moved_range(&range, &swaps), inline)).collect();
    let named: Vec<(Range<usize>, String)> =
        named.into_iter().map(|(range, url)| (moved_range(&range, &swaps), url)).collect();
    let selected = key.and_then(|key| selected(paint.range, key, shown.len()));
    let overlaps =
        |range: &Range<usize>| named.iter().any(|(name, _)| range.start < name.end && name.start < range.end);
    let raw_tokens: Vec<(Range<usize>, &str)> =
        tokens(&raw).into_iter().map(|(range, token)| (moved_range(&range, &swaps), token)).collect();
    let mut targets: Vec<(Range<usize>, Hit)> = raw_tokens
        .iter()
        .filter(|(range, _)| !overlaps(range))
        .filter_map(|(range, token)| paint.links.get(*token).map(|target| (range.clone(), Hit::Link(target.clone()))))
        .chain(named.iter().map(|(range, url)| (range.clone(), Hit::Link(target(url)))))
        .collect();
    targets.extend(swaps.iter().filter_map(|swap| {
        let number = swap.image?;
        let picture = paint.images.iter().find(|(known, _)| *known == number).map(|(_, picture)| picture.clone());
        let label = &shown[swap.shown.clone()];
        let start = swap.shown.start + label.len() - label.trim_start().len();
        Some((start..start + label.trim().len(), Hit::Image(picture)))
    }));
    targets.extend(
        raw_tokens.iter().filter(|(range, token)| !overlaps(range) && !paint.links.contains_key(*token)).filter_map(
            |(range, token)| {
                paint.tabs.get(*token).map(|tab| (range.clone(), Hit::Tab(token.to_string(), tab.clone())))
            },
        ),
    );
    let mut points: Vec<usize> = vec![0, shown.len()];
    points.extend(spans.iter().flat_map(|(range, _)| [range.start, range.end]));
    points.extend(selected.iter().flat_map(|range| [range.start, range.end]));
    points.extend(targets.iter().flat_map(|(range, _)| [range.start, range.end]));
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
            let link = targets.iter().any(|(link, _)| within(link, &range));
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
    let mut plain = urls(&shown);
    plain.extend(targets.iter().filter(|(_, hit)| matches!(hit, Hit::Link(_))).map(|(range, _)| range.clone()));
    let text = SharedString::from(shown);
    let styled_text = StyledText::new(text.clone());
    let layout = styled_text.layout().clone();
    let element = if targets.is_empty() {
        deferred(move |window| styled(styled_text, text, highlights, &plain, window).into_any_element())
    } else {
        let session = paint.session.clone();
        let (ranges, targets): (Vec<Range<usize>>, Vec<Hit>) = targets.into_iter().unzip();
        let targets = Rc::new(targets);
        let tips = targets.clone();
        let hovered = session.clone();
        let spans = ranges.clone();
        deferred(move |window| {
            InteractiveText::new(id, styled(styled_text, text, highlights, &plain, window))
                .on_click(ranges, move |index, window, cx| {
                    let _ = session.update(cx, |session, cx| {
                        if !session.chat.selection.clicked(window.mouse_position()) {
                            return;
                        }
                        session.chat.selection.clear();
                        cx.stop_propagation();
                        match targets.get(index) {
                            Some(Hit::Link(Target::Url(url))) => match url.strip_prefix("conversation://") {
                                Some(id) => session.open_conversation(id, window, cx),
                                None => cx.open_url(url),
                            },
                            Some(Hit::Link(Target::File(path, line))) => {
                                cx.emit(SessionEvent::OpenPath(path.clone(), *line))
                            }
                            Some(Hit::Image(Some(picture))) => session.open_image(picture.image.clone(), cx),
                            Some(Hit::Tab(tab, _)) => cx.emit(SessionEvent::Watch(tab.clone())),
                            _ => {}
                        }
                    });
                })
                .tooltip(move |at, _, cx| {
                    let index = spans.iter().position(|range| range.contains(&at))?;
                    match &tips[index] {
                        Hit::Link(Target::File(path, line)) => {
                            let remote = crate::chat_preview::host(&hovered, cx);
                            Some(crate::chat_preview::file(path.clone(), *line, remote, cx))
                        }
                        Hit::Image(Some(picture)) => Some(crate::chat_preview::picture(picture.clone(), cx)),
                        Hit::Tab(_, tab) => Some(crate::chat::preview(tab, cx)),
                        _ => None,
                    }
                })
                .into_any_element()
        })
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
    fn visualization_source_keeps_message_order_and_nested_fences() {
        let text = "Before\n````markdown\n```viz\nbar\n1 Example\n```\n````\nBetween\n```viz\ntable\n|A|B|\n||a\\|b|\n```\nAfter";
        let message = Message::new(Role::Assistant, text);
        let lines = shown(&message, &HashMap::new());
        let visible: Vec<_> = lines.iter().map(|(_, text, _)| text.as_str()).collect();
        assert_eq!(
            visible,
            vec!["Before", "```viz", "bar", "1 Example", "```", "Between", "table", "|A|B|", "||a\\|b|", "After"]
        );
        assert_eq!(crate::chat::message_markdown(&message), text);
    }

    #[test]
    fn draws_only_links_and_urls_without_ligatures() {
        let text = "a -> b https://x.invalid/c != d";
        assert_eq!(urls(text), vec![7..26]);
        let bold = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() };
        let runs = unjoined(&TextStyle::default(), text.len(), &[(0..15, bold)], &urls(text));
        let plain = FontFeatures::disable_ligatures();
        let seen: Vec<_> =
            runs.iter().map(|run| (run.len, run.font.weight == FontWeight::BOLD, run.font.features == plain)).collect();
        assert_eq!(seen, vec![(7, true, false), (8, true, true), (11, false, true), (5, false, false)]);
    }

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
    fn opens_targets_only_on_a_single_click_without_selection() {
        let mut selection = Selection::default();
        let start = gpui::point(px(10.0), px(10.0));
        selection.press(start, 1);
        assert!(selection.clicked(start));
        assert!(!selection.clicked(gpui::point(px(20.0), px(10.0))));
        selection.range = Some((Spot::default(), Spot { offset: 1, ..Spot::default() }));
        assert!(!selection.clicked(start));
        selection.release(start);
        assert!(!selection.clicked(start));
        selection.press(start, 2);
        assert!(!selection.clicked(start));
    }

    #[test]
    fn no_line_of_nucli_shows_ids_or_instructions() {
        let told = [
            "[nucli] idea beds: tab 1234abcd (Autumn beds) asks about idea soil: Which dot?\nOr none (options: 1 | 2). Answer it with `nucli idea answer beds dot <answer>` once the user decides or when it is routine. Skill: nucli-ideas.",
            "[nucli] tab 1234abcd (Rake): the user did not answer in 5m, decide now. Skill: nucli-agent-events.",
            "[nucli] idea beds (Autumn beds) is blocked: no seeds",
            "[nucli] idea beds is blocked: no seeds",
            "[nucli] idea beds is assigned to you. Your last message of a turn is recorded as its result.",
            "[nucli] handoff 9a8b from idea beds: Autumn beds: water them",
        ];
        let shown = event(&told.join("\n")).unwrap();
        let lines: Vec<&str> = shown.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            lines,
            [
                "Autumn beds asks: Which dot?",
                "Or none",
                "Rake: the user did not answer in 5m, decide now",
                "Autumn beds is blocked: no seeds",
                "Blocked: no seeds",
                "An idea is assigned to you",
                "Autumn beds: water them",
            ]
        );
    }

    #[test]
    fn copies_an_event_and_the_words_of_the_user_at_their_displayed_offsets() {
        let event = Message::new(
            Role::User,
            "[nucli] tab 1234abcd (Rake): done. See it with `nucli read 1234abcd`.\n[nucli] idea soil: the user answered question bed: The north one\nand the pond",
        );
        assert_eq!(
            texts(&event),
            vec![
                ((0, 0), "Rake: done".to_string()),
                ((1, 0), "The north one".to_string()),
                ((2, 0), "and the pond".to_string())
            ]
        );
        let from = Spot { offset: 6, ..Spot::default() };
        let to = Spot { line: 1, offset: 3, ..Spot::default() };
        assert_eq!(copied(&[event], &HashMap::new(), from, to), "done\nThe");
        let reply = Message::new(Role::User, "In reply to question: Which bed? on idea soil\n\n> old\nThe north one");
        assert_eq!(texts(&reply), vec![((0, 0), "old".to_string()), ((1, 0), "The north one".to_string())]);
        let typed = Message::new(Role::User, "In reply to your note\n\nyes");
        assert_eq!(texts(&typed).len(), 3);
    }

    #[test]
    fn colors_ansi_output_like_a_dev_log() {
        let theme = nucli_core::theme::resolve("nucli-dark", true, &[]);
        let color = |hex: u32| {
            Rgba {
                r: ((hex >> 16) & 0xFF) as f32 / 255.0,
                g: ((hex >> 8) & 0xFF) as f32 / 255.0,
                b: (hex & 0xFF) as f32 / 255.0,
                a: 1.0,
            }
            .into()
        };
        let (shown, spans) = ansi_spans(
            "\x1b[32m  READY\x1b[0m in \x1b[1m32\x1b[0m ms \x1b[38;2;10;200;30mtrue\x1b[0m \x1b[41mbg\x1b[0m \x1b]8;;https://a\x07link\x1b]8;;\x07\x1b[Ktail",
            &theme,
        );
        assert_eq!(shown, "  READY in 32 ms true bg linktail");
        let (range, fg, bg) = &spans[0];
        assert_eq!((range.clone(), *fg, *bg), (0..7, Some(color(0x87AF87)), None));
        let true_color = spans.iter().find(|(_, fg, _)| fg == &Some(color(0x0AC81E))).unwrap();
        assert_eq!(shown[true_color.0.clone()].to_string(), "true");
        let (_, fg, bg) = spans.iter().find(|(_, _, bg)| bg.is_some()).unwrap();
        assert!(fg.is_none() && *bg == Some(color(0xD75F5F)));
    }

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
        let lines = texts(&message);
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
        let shell = Message { output: " M a.rs\n# b".into(), ..Message::new(Role::User, "!! git status") };
        assert_eq!(
            texts(&shell),
            vec![((0, 0), "git status".to_string()), ((1, 0), " M a.rs".to_string()), ((2, 0), "# b".to_string())]
        );
        let slash = Message {
            output: "# Usage\n\n| a | b |\n|---|---|\n| 1 | 2 |".into(),
            ..Message::new(Role::User, "/cost")
        };
        assert_eq!(
            texts(&slash),
            vec![
                ((0, 0), "/cost".to_string()),
                ((1, 0), "Usage".to_string()),
                ((3, 0), "a".to_string()),
                ((3, 1), "b".to_string()),
                ((5, 0), "1".to_string()),
                ((5, 1), "2".to_string())
            ]
        );
    }

    #[test]
    fn reads_markdown_link_targets() {
        assert_eq!(target("file:///x/a%20b.rs#L5-L9"), Target::File("/x/a b.rs".into(), Some(5)));
        assert_eq!(target("https://y.io"), Target::Url("https://y.io".into()));
    }

    #[test]
    fn strips_quote_marks() {
        let user = Message::new(Role::User, "> quoted line\n>\nmy answer");
        assert_eq!(
            texts(&user),
            vec![((0, 0), "quoted line".to_string()), ((1, 0), String::new()), ((2, 0), "my answer".to_string())]
        );
        let agent = Message::new(Role::Assistant, "> **note**\ntext");
        assert_eq!(texts(&agent), vec![((0, 0), "note".to_string()), ((1, 0), "text".to_string())]);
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
        assert_eq!(copied(&messages, &HashMap::new(), from, to), "ond\n\nreply here\nmore");
        let table =
            vec![Message::new(Role::Assistant, "| Tool | Who |\n|---|:---:|\n| `edit` | **the** agent |\n| x |")];
        let from = Spot { line: 0, cell: 1, ..Spot::default() };
        let to = Spot { line: 3, cell: 1, offset: 0, ..Spot::default() };
        assert_eq!(copied(&table, &HashMap::new(), from, to), "Who\nedit | the agent\nx | ");
    }

    fn texts(message: &Message) -> Vec<(Line, String)> {
        shown(message, &HashMap::new()).into_iter().map(|(line, text, _)| (line, text)).collect()
    }

    #[test]
    fn shortens_file_links_and_images() {
        let file = |path: &str, line| Target::File(std::path::PathBuf::from(path), line);
        let links: HashMap<String, Target> = [
            ("/var/www/html/index.html".to_string(), file("/var/www/html/index.html", None)),
            ("@src/ui.rs".to_string(), file("/p/src/ui.rs", None)),
            ("src/chat.rs:12:4".to_string(), file("/p/src/chat.rs", Some(12))),
            ("README.md".to_string(), file("/p/README.md", None)),
            ("https://x.io/a/b.html".to_string(), Target::Url("https://x.io/a/b.html".to_string())),
        ]
        .into();
        let image = crate::icons::file("image.png").0;
        let text = "see /var/www/html/index.html, @src/ui.rs and `src/chat.rs:12:4` in README.md https://x.io/a/b.html";
        let (shown, swaps) = display(text, &links);
        assert_eq!(shown, "see index.html, @ui.rs and `chat.rs:12:4` in README.md https://x.io/a/b.html");
        assert_eq!(swaps.len(), 3);
        assert_eq!(&shown[swaps[1].shown.clone()], "@ui.rs");
        assert_eq!(expand(&shown, &swaps, 0..shown.len()), text);
        assert_eq!(expand(&shown, &swaps, 4..8), "inde");
        let (glued, glued_swaps) = display("see[Image #3]also [Image #4]", &links);
        assert_eq!(glued, format!("see {image} Image #3 also {image} Image #4"));
        assert_eq!(expand(&glued, &glued_swaps, 0..glued.len()), "see[Image #3]also [Image #4]");
        let (shown, swaps) = display("look [Image #3] and [Image #x]", &links);
        assert_eq!(shown, format!("look {image} Image #3 and [Image #x]"));
        assert_eq!((swaps[0].image, swaps[0].text.as_str()), (Some(3), "[Image #3]"));
        assert_eq!(moved(15, &swaps), swaps[0].shown.end);
        assert_eq!(moved(7, &swaps), swaps[0].shown.start);
        let messages = vec![Message::new(Role::User, "fix @src/ui.rs now")];
        let from = Spot::default();
        let to = Spot { offset: "fix @ui.rs now".len(), ..Spot::default() };
        assert_eq!(copied(&messages, &links, from, to), "fix @src/ui.rs now");
        assert_eq!(image_tags("a [Image #12] b [Image #] [Image #4"), vec![(2..13, 12)]);
    }

    #[test]
    fn finds_words() {
        assert_eq!(word("say hello_there now", 6), (4, 15));
        assert_eq!(word("héllo wörld", 10), (7, 13));
        assert_eq!(word("a  b", 2), (2, 2));
    }
}
