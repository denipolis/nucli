use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use comrak::nodes::{AlertType, ListType, NodeValue, TableAlignment};
use comrak::{Anchorizer, Arena, Options, arena_tree::NodeEdge, parse_document};

use super::html::{self, Token, attribute};
use super::{
    Alert, Align, Code, Frame, Kind, Length, Marker, Page, Picture, Piece, Rich, Row, Style, TIGHT, Table, Text,
};

const CHUNK: usize = 40;
const DEEPEST: usize = 12;
const PARAGRAPH: f32 = 12.0;
const MARKDOWN: &str = "";

fn options() -> Options<'static> {
    let mut options = Options::default();
    let extension = &mut options.extension;
    extension.strikethrough = true;
    extension.table = true;
    extension.autolink = true;
    extension.tasklist = true;
    extension.footnotes = true;
    extension.inline_footnotes = true;
    extension.description_lists = true;
    extension.front_matter_delimiter = Some("---".into());
    extension.multiline_block_quotes = true;
    extension.alerts = true;
    extension.math_dollars = true;
    extension.math_dollars_block = true;
    extension.math_code = true;
    extension.shortcodes = true;
    extension.wikilinks_title_after_pipe = true;
    extension.highlight = true;
    options
}

struct Open {
    tag: String,
    frames: usize,
    folds: usize,
    align: Align,
    tight: bool,
    next: Option<usize>,
}

#[derive(Default)]
struct Cells {
    columns: Vec<Align>,
    rows: Vec<(bool, usize, Vec<Rich>)>,
    head: bool,
    inside: bool,
    nested: usize,
}

#[derive(Default)]
struct Builder {
    page: Page,
    line: usize,
    open: Vec<Open>,
    frames: Vec<(usize, Frame)>,
    last: Vec<usize>,
    frame: usize,
    folds: Vec<u64>,
    summaries: HashMap<u64, u64>,
    summary: Option<u64>,
    align: Align,
    tight: bool,
    lead: f32,
    heading: u8,
    rich: Rich,
    styles: [usize; 7],
    small: Option<bool>,
    link: Option<String>,
    raw: Option<String>,
    skip: Option<String>,
    video: Option<Picture>,
    cells: Option<Cells>,
    pending: Vec<String>,
    slugs: Anchorizer,
    notes: usize,
}

const BOLD: usize = 0;
const ITALIC: usize = 1;
const STRIKE: usize = 2;
const UNDERLINE: usize = 3;
const CODE: usize = 4;
const KEY: usize = 5;
const MARK: usize = 6;

fn mark_of(tag: &str) -> Option<usize> {
    Some(match tag {
        "b" | "strong" => BOLD,
        "i" | "em" | "cite" | "var" | "dfn" => ITALIC,
        "s" | "del" | "strike" => STRIKE,
        "u" | "ins" => UNDERLINE,
        "code" | "tt" | "samp" => CODE,
        "kbd" => KEY,
        "mark" => MARK,
        _ => return None,
    })
}

const DROPPED: [&str; 13] = [
    "script", "style", "template", "iframe", "object", "svg", "math", "textarea", "select", "title", "noscript",
    "canvas", "noembed",
];

fn media(name: &str) -> bool {
    let name = name.split(['?', '#']).next().unwrap_or(name).to_ascii_lowercase();
    [".mp4", ".mov", ".m4v", ".webm"].iter().any(|end| name.ends_with(end))
}

fn hash(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn blank(rich: &Rich) -> bool {
    rich.iter().all(|piece| matches!(piece, Piece::Text(text) if text.text.trim().is_empty()))
}

fn trimmed(rich: &mut Rich) {
    while let Some(Piece::Text(text)) = rich.last_mut() {
        let end = text.text.trim_end_matches([' ', '\n', '\t']).len();
        text.text.truncate(end);
        text.styles.retain_mut(|(range, _)| {
            range.end = range.end.min(end);
            range.start < range.end
        });
        text.links.retain_mut(|(range, _)| {
            range.end = range.end.min(end);
            range.start < range.end
        });
        if end > 0 {
            break;
        }
        rich.pop();
    }
}

fn lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().map(|line| line.replace('\t', "    ")).collect();
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn length(text: &str) -> Option<Length> {
    let text = text.trim();
    let number = |text: &str| text.trim().parse::<f32>().ok().filter(|value| value.is_finite() && *value > 0.0);
    match text.strip_suffix('%') {
        Some(share) => number(share).map(|share| Length::Share((share / 100.0).min(1.0))),
        None => number(text.trim_end_matches("px")).map(Length::Pixels),
    }
}

fn aligned(name: &str) -> Option<Align> {
    match name.to_ascii_lowercase().as_str() {
        "center" | "middle" => Some(Align::Center),
        "right" | "end" => Some(Align::Right),
        "left" | "start" => Some(Align::Left),
        _ => None,
    }
}

impl Builder {
    fn style(&self) -> Style {
        let on = |mark: usize| self.styles[mark] > 0;
        Style {
            bold: on(BOLD),
            italic: on(ITALIC),
            strike: on(STRIKE),
            underline: on(UNDERLINE),
            code: on(CODE),
            key: on(KEY),
            mark: on(MARK),
        }
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() || self.skip.is_some() {
            return;
        }
        if let Some(raw) = &mut self.raw {
            raw.push_str(text);
            return;
        }
        if let Some(up) = self.small {
            self.rich.push(Piece::Small { text: text.to_string(), up, link: self.link.clone() });
            return;
        }
        let style = self.style();
        if !matches!(self.rich.last(), Some(Piece::Text(_))) {
            self.rich.push(Piece::Text(Text::default()));
        }
        let Some(Piece::Text(last)) = self.rich.last_mut() else { return };
        let start = last.text.len();
        last.text.push_str(text);
        let end = last.text.len();
        if style != Style::default() {
            match last.styles.last_mut().filter(|(range, known)| range.end == start && *known == style) {
                Some((range, _)) => range.end = end,
                None => last.styles.push((start..end, style)),
            }
        }
        if let Some(link) = &self.link {
            match last.links.last_mut().filter(|(range, known)| range.end == start && known == link) {
                Some((range, _)) => range.end = end,
                None => last.links.push((start..end, link.clone())),
            }
        }
    }

    fn flowing(&mut self, text: &str) {
        if self.raw.is_some() {
            return self.text(text);
        }
        let mut out = String::with_capacity(text.len());
        let open = match self.rich.last() {
            None => true,
            Some(Piece::Text(text)) => text.text.ends_with([' ', '\n']),
            Some(_) => false,
        };
        let mut space = open;
        for character in text.chars() {
            let white = matches!(character, ' ' | '\n' | '\t' | '\r');
            if !(white && space) {
                out.push(if white { ' ' } else { character });
            }
            space = white;
        }
        self.text(&out);
    }

    fn emit(&mut self, kind: Kind, gap: f32) {
        if self.cells.as_ref().is_some_and(|cells| cells.inside) {
            return;
        }
        let titled = matches!(self.page.rows.last(), Some(Row { kind: Kind::Title(..), .. }));
        let gap = if titled { TIGHT } else { gap.max(std::mem::take(&mut self.lead)) };
        let ids: Vec<usize> = self.frames.iter().map(|(id, _)| *id).collect();
        let shared = ids.iter().zip(&self.last).take_while(|(new, old)| new == old).count();
        let index = self.page.rows.len();
        for name in std::mem::take(&mut self.pending) {
            self.page.anchors.entry(name).or_insert(index);
        }
        self.page.rows.push(Row {
            line: self.line,
            frames: self.frames.iter().map(|(_, frame)| frame.clone()).collect(),
            shared,
            gap: if index == 0 { 0.0 } else { gap },
            align: self.align,
            folds: self.folds.clone(),
            kind,
        });
        self.last = ids;
        for (_, frame) in &mut self.frames {
            if let Frame::Item(marker, _) = frame {
                *marker = None;
            }
        }
    }

    fn gap(&self) -> f32 {
        if self.tight { TIGHT } else { PARAGRAPH }
    }

    fn flush(&mut self) {
        trimmed(&mut self.rich);
        if self.cells.as_ref().is_some_and(|cells| cells.inside) {
            if !blank(&self.rich) {
                self.text("\n");
            }
            return;
        }
        let rich = std::mem::take(&mut self.rich);
        if blank(&rich) {
            return;
        }
        if let Some(fold) = self.summary {
            self.rich = rich;
            self.summary = Some(fold);
            return;
        }
        let gap = match self.heading {
            1 | 2 => 24.0,
            3.. => 18.0,
            0 => self.gap(),
        };
        if self.heading > 0 {
            let slug = self.slugs.anchorize(&super::plain(&rich));
            self.pending.push(slug);
        }
        self.emit(Kind::Text { heading: self.heading, rich }, gap);
    }

    fn enter(&mut self, tag: &str, frame: Option<Frame>) {
        self.flush();
        self.open.push(Open {
            tag: tag.to_string(),
            frames: self.frames.len(),
            folds: self.folds.len(),
            align: self.align,
            tight: self.tight,
            next: None,
        });
        if let Some(frame) = frame.filter(|_| self.frames.len() < DEEPEST) {
            self.frame += 1;
            self.frames.push((self.frame, frame));
        }
    }

    fn leave(&mut self, tag: &str) {
        let floor = match tag {
            MARKDOWN => 0,
            _ => self.open.iter().rposition(|open| open.tag == MARKDOWN).map_or(0, |at| at + 1),
        };
        let Some(at) = self.open[floor..].iter().rposition(|open| open.tag == tag).map(|at| floor + at) else {
            return;
        };
        self.flush();
        if self.open[at..].iter().any(|open| open.tag == "summary") {
            self.fold();
        }
        let waiting = |(_, frame): &(usize, Frame)| matches!(frame, Frame::Item(Some(_), _));
        if self.cells.is_none() && self.frames[self.open[at].frames..].iter().any(waiting) {
            self.emit(Kind::Text { heading: 0, rich: Vec::new() }, self.gap());
        }
        let open = &self.open[at];
        (self.align, self.tight) = (open.align, open.tight);
        self.frames.truncate(open.frames);
        self.folds.truncate(open.folds);
        self.open.truncate(at);
    }

    fn fold(&mut self) {
        let Some(open) = self.summary.take() else { return };
        trimmed(&mut self.rich);
        let mut rich = std::mem::take(&mut self.rich);
        if blank(&rich) {
            rich = vec![Piece::Text(Text { text: "Details".into(), ..Text::default() })];
        }
        let name = hash(super::plain(&rich));
        let count = self.summaries.entry(name).or_insert(0);
        *count += 1;
        let fold = hash((name, *count));
        if open == 1 {
            self.page.open.push(fold);
        }
        self.emit(Kind::Summary { fold, rich }, PARAGRAPH);
        self.folds.push(fold);
        if self.frames.len() < DEEPEST {
            self.frame += 1;
            self.frames.push((self.frame, Frame::Fold));
        }
        if let Some(details) = self.open.iter_mut().rev().find(|open| open.tag == "summary") {
            details.folds = self.folds.len();
            details.frames = self.frames.len();
        }
    }

    fn code(&mut self, language: &str, text: &str) {
        let language = language.split([' ', ',', '\t']).next().unwrap_or("").trim_matches(['{', '}', '.']);
        self.flush();
        if self.cells.is_some() {
            self.styles[CODE] += 1;
            self.text(text.trim_end());
            self.styles[CODE] -= 1;
            return;
        }
        let gap = self.gap().max(8.0);
        match language.to_ascii_lowercase().as_str() {
            "mermaid" => return self.emit(Kind::Diagram(text.to_string()), gap),
            "math" | "latex-math" => return self.emit(Kind::Math(text.trim().to_string()), gap),
            _ => {}
        }
        let code = Arc::new(Code { language: language.to_string(), text: text.to_string(), lines: lines(text) });
        let (count, line) = (code.lines.len(), self.line);
        for start in (0..count).step_by(CHUNK) {
            self.line = line + start + usize::from(start > 0);
            let lines = start..(start + CHUNK).min(count);
            self.emit(Kind::Code { code: code.clone(), lines }, if start == 0 { gap } else { 0.0 });
        }
        self.line = line;
    }

    fn cell(&mut self, inside: bool) {
        trimmed(&mut self.rich);
        let rich = std::mem::take(&mut self.rich);
        let Some(cells) = &mut self.cells else { return };
        if cells.inside
            && let Some((_, _, row)) = cells.rows.last_mut()
        {
            row.push(rich);
        }
        cells.inside = inside;
    }

    fn row(&mut self, header: bool) {
        self.cell(false);
        let line = self.line;
        if let Some(cells) = &mut self.cells {
            cells.rows.push((header, line, Vec::new()));
        }
    }

    fn table(&mut self) {
        self.cell(false);
        let Some(mut cells) = self.cells.take() else { return };
        cells.rows.retain(|(_, _, row)| !row.is_empty());
        let count = cells.rows.iter().map(|(_, _, row)| row.len()).max().unwrap_or(0).min(200);
        let widest = |column: usize, measure: fn(&str) -> usize| {
            let texts = cells.rows.iter().filter_map(|(_, _, row)| row.get(column)).map(super::plain);
            texts.map(|text| measure(&text)).max().unwrap_or(0).max(1)
        };
        let columns = (0..count)
            .map(|column| {
                let align = cells.columns.get(column).copied().unwrap_or_default();
                let natural = widest(column, |text| text.lines().map(|line| line.chars().count()).max().unwrap_or(0));
                let word =
                    widest(column, |text| text.split_whitespace().map(|word| word.chars().count()).max().unwrap_or(0));
                (align, natural, word)
            })
            .collect();
        let table = Arc::new(Table { columns, rows: cells.rows.len() });
        let line = self.line;
        for (index, (header, at, mut row)) in cells.rows.into_iter().enumerate() {
            row.resize(count, Vec::new());
            self.line = at;
            let gap = if index == 0 { self.gap().max(8.0) } else { 0.0 };
            self.emit(Kind::Cells { table: table.clone(), row: index, header, cells: row }, gap);
        }
        self.line = line;
    }

    fn picture(&mut self, src: &str, alt: String, width: Option<Length>, height: Option<f32>) {
        if self.skip.is_some() || self.raw.is_some() || src.trim().is_empty() {
            return;
        }
        let (src, video, link) = (src.trim().to_string(), media(src), self.link.clone());
        self.rich.push(Piece::Media(Picture { src, alt, width, height, link, video }));
    }

    fn html(&mut self, source: &str) {
        for token in html::tokens(source) {
            match token {
                Token::Text(text) if self.skip.is_none() && self.video.is_none() => self.flowing(&text),
                Token::Text(_) => {}
                Token::Close(name) => self.close(&name),
                Token::Open { name, attributes } => {
                    if self.skip.is_none() {
                        self.start(&name, &attributes);
                    }
                }
            }
        }
    }

    fn start(&mut self, name: &str, attributes: &[(String, String)]) {
        if DROPPED.contains(&name) {
            self.skip = Some(name.to_string());
            return;
        }
        if let Some(id) = attribute(attributes, "id").or(attribute(attributes, "name")).filter(|id| !id.is_empty()) {
            self.pending.push(id.to_string());
        }
        if let Some(mark) = mark_of(name) {
            self.styles[mark] += 1;
            return;
        }
        let align = attribute(attributes, "align").and_then(aligned);
        match name {
            "br" => {
                trimmed(&mut self.rich);
                if !self.rich.is_empty() {
                    self.text("\n");
                }
            }
            "hr" => {
                self.flush();
                self.emit(Kind::Rule, 16.0);
            }
            "sub" | "sup" => self.small = Some(name == "sup"),
            "a" => self.link = attribute(attributes, "href").map(str::to_string),
            "img" => {
                let size = |name: &str| attribute(attributes, name).and_then(length);
                let height = match size("height") {
                    Some(Length::Pixels(height)) => Some(height),
                    _ => None,
                };
                let alt = attribute(attributes, "alt").unwrap_or_default().to_string();
                self.picture(attribute(attributes, "src").unwrap_or_default(), alt, size("width"), height);
            }
            "video" => {
                let src = attribute(attributes, "src").unwrap_or_default().to_string();
                let width = attribute(attributes, "width").and_then(length);
                let picture = Picture { src, alt: String::new(), width, height: None, link: None, video: true };
                self.video = Some(picture);
            }
            "source" => {
                if let Some(video) = self.video.as_mut().filter(|video| video.src.is_empty()) {
                    video.src = attribute(attributes, "src").unwrap_or_default().to_string();
                }
            }
            "table" => match &mut self.cells {
                Some(cells) => cells.nested += 1,
                None => {
                    self.flush();
                    self.cells = Some(Cells::default());
                }
            },
            "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" if self.cells.is_some() => {
                let Some(cells) = &mut self.cells else { return };
                if cells.nested > 0 {
                    return self.text(" ");
                }
                match name {
                    "tr" => {
                        let head = cells.head;
                        self.row(head);
                    }
                    "td" | "th" => {
                        if cells.rows.is_empty() {
                            cells.rows.push((false, self.line, Vec::new()));
                        }
                        self.cell(true);
                        let Some(cells) = &mut self.cells else { return };
                        let Some((header, _, row)) = cells.rows.last_mut() else { return };
                        *header |= name == "th" && row.is_empty();
                        if let Some(align) = align {
                            cells.columns.resize(cells.columns.len().max(row.len() + 1).min(200), Align::Left);
                            if let Some(column) = cells.columns.get_mut(row.len()) {
                                *column = align;
                            }
                        }
                    }
                    _ => cells.head = name == "thead",
                }
            }
            "pre" => {
                self.flush();
                self.raw = Some(String::new());
            }
            _ if self.cells.is_some() => {
                if matches!(name, "p" | "div" | "li" | "ul" | "ol") {
                    self.flush();
                }
                if name == "li" {
                    self.text("• ");
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.enter(name, None);
                self.align = align.unwrap_or(self.align);
                self.heading = name.as_bytes()[1] - b'0';
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "figure" | "figcaption"
            | "center" | "dl" | "dt" | "address" | "aside" => {
                self.enter(name, None);
                self.align = align.unwrap_or(if name == "center" { Align::Center } else { self.align });
                if name == "dt" {
                    self.styles[BOLD] += 1;
                }
            }
            "dd" => self.enter(name, Some(Frame::Indent)),
            "blockquote" => {
                self.enter(name, Some(Frame::Quote));
                self.tight = false;
            }
            "ul" | "ol" => {
                self.enter(name, None);
                self.lead = self.gap();
                self.tight = true;
                let first = attribute(attributes, "start").and_then(|start| start.parse().ok()).unwrap_or(1);
                if let Some(open) = self.open.last_mut().filter(|_| name == "ol") {
                    open.next = Some(first);
                }
            }
            "li" => {
                let inside = self.open.iter().rposition(|open| open.tag == "ul" || open.tag == "ol").unwrap_or(0);
                if self.open.iter().rposition(|open| open.tag == "li").is_some_and(|item| item > inside) {
                    self.leave("li");
                }
                let list = self.open.iter_mut().rev().find(|open| open.tag == "ul" || open.tag == "ol");
                let marker = match list.and_then(|open| open.next.as_mut()) {
                    Some(next) => {
                        *next = next.saturating_add(1);
                        Marker::Number(format!("{}.", *next - 1))
                    }
                    None => Marker::Bullet,
                };
                let width = width(&marker);
                self.enter(name, Some(Frame::Item(Some(marker), width)));
            }
            "details" => {
                self.enter(name, None);
                self.tight = false;
                self.summary = None;
                let open = attribute(attributes, "open").is_some();
                if let Some(entry) = self.open.last_mut() {
                    entry.next = Some(usize::from(open));
                }
            }
            "summary" => {
                let open = self.open.iter().rev().find(|open| open.tag == "details").and_then(|open| open.next);
                self.enter(name, None);
                self.summary = Some(open.unwrap_or(0) as u64);
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &str) {
        if let Some(skipped) = &self.skip {
            if skipped == name {
                self.skip = None;
            }
            return;
        }
        if let Some(mark) = mark_of(name) {
            self.styles[mark] = self.styles[mark].saturating_sub(1);
            return;
        }
        match name {
            "sub" | "sup" => self.small = None,
            "a" => self.link = None,
            "video" => {
                if let Some(video) = self.video.take() {
                    self.picture(&video.src, video.alt, video.width, None);
                }
            }
            "table" => match &mut self.cells {
                Some(cells) if cells.nested > 0 => cells.nested -= 1,
                Some(_) => self.table(),
                None => {}
            },
            "td" | "th" | "tr" if self.cells.as_ref().is_some_and(|cells| cells.nested == 0) => self.cell(false),
            "thead" => {
                if let Some(cells) = &mut self.cells {
                    cells.head = false;
                }
            }
            "pre" => {
                if let Some(raw) = self.raw.take() {
                    self.code("", raw.trim_start_matches('\n'));
                }
            }
            _ if self.cells.is_some() => {
                if matches!(name, "p" | "div" | "li") {
                    self.flush();
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.leave(name);
                self.heading = 0;
            }
            "dt" => {
                self.leave(name);
                self.styles[BOLD] = self.styles[BOLD].saturating_sub(1);
            }
            _ => self.leave(name),
        }
    }

    fn settle(&mut self) {
        self.flush();
        if self.cells.is_some() {
            return;
        }
        self.styles = [0; 7];
        self.heading = 0;
        (self.small, self.link, self.skip, self.video) = (None, None, None, None);
    }
}

fn width(marker: &Marker) -> usize {
    match marker {
        Marker::Bullet | Marker::Task(_) => 2,
        Marker::Number(number) => number.chars().count() + 1,
    }
}

fn note(name: &str) -> String {
    format!("fn-{name}")
}

pub fn read(source: &str) -> Page {
    let arena = Arena::new();
    let root = parse_document(&arena, source, &options());
    let mut builder = Builder { slugs: Anchorizer::new(), ..Builder::default() };
    let mut alt: Option<(String, String)> = None;
    for edge in root.traverse() {
        let (node, start) = match edge {
            NodeEdge::Start(node) => (node, true),
            NodeEdge::End(node) => (node, false),
        };
        let data = node.data();
        if start && data.value.block() {
            builder.line = data.sourcepos.start.line;
        }
        if let Some((_, alt)) = &mut alt {
            match &data.value {
                NodeValue::Text(text) if start => alt.push_str(text),
                NodeValue::Code(code) if start => alt.push_str(&code.literal),
                NodeValue::SoftBreak | NodeValue::LineBreak if start => alt.push(' '),
                NodeValue::Image(_) if !start => {}
                _ => continue,
            }
            if !matches!(data.value, NodeValue::Image(_)) {
                continue;
            }
        }
        walk(&mut builder, &data.value, start, &mut alt);
        let top = node.parent().is_some_and(|parent| matches!(parent.data().value, NodeValue::Document));
        if !start && top {
            builder.settle();
        }
    }
    builder.table();
    while let Some(open) = builder.open.last() {
        let tag = open.tag.clone();
        if tag == MARKDOWN {
            builder.leave(MARKDOWN);
        } else {
            builder.close(&tag);
        }
    }
    builder.settle();
    builder.page
}

fn walk(builder: &mut Builder, value: &NodeValue, start: bool, alt: &mut Option<(String, String)>) {
    let mut style = |mark: usize| {
        builder.styles[mark] = if start { builder.styles[mark] + 1 } else { builder.styles[mark].saturating_sub(1) };
    };
    match value {
        NodeValue::Emph(_) => style(ITALIC),
        NodeValue::Strong(_) => style(BOLD),
        NodeValue::Strikethrough(_) => style(STRIKE),
        NodeValue::Highlight => style(MARK),
        NodeValue::Insert | NodeValue::Underline => style(UNDERLINE),
        NodeValue::Superscript | NodeValue::Subscript => {
            builder.small = start.then_some(matches!(value, NodeValue::Superscript));
        }
        NodeValue::Link(link) => builder.link = start.then(|| link.url.clone()),
        NodeValue::WikiLink(link) => builder.link = start.then(|| link.url.clone()),
        NodeValue::Image(link) => match (start, alt.take()) {
            (true, _) => *alt = Some((link.url.clone(), String::new())),
            (false, Some((src, alt))) => builder.picture(&src, alt, None, None),
            (false, None) => {}
        },
        NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => match start {
            true => {
                builder.enter(MARKDOWN, Some(Frame::Quote));
                builder.tight = false;
            }
            false => builder.leave(MARKDOWN),
        },
        NodeValue::Alert(alert) => match start {
            true => {
                let (kind, name) = match alert.alert_type {
                    AlertType::Note => (Alert::Note, "Note"),
                    AlertType::Tip => (Alert::Tip, "Tip"),
                    AlertType::Important => (Alert::Important, "Important"),
                    AlertType::Caution => (Alert::Caution, "Caution"),
                    _ => (Alert::Warning, "Warning"),
                };
                builder.enter(MARKDOWN, Some(Frame::Alert(kind)));
                let title = alert.title.clone().unwrap_or_else(|| name.to_string());
                builder.emit(Kind::Title(kind, title), PARAGRAPH);
                builder.tight = false;
            }
            false => builder.leave(MARKDOWN),
        },
        NodeValue::List(list) => match start {
            true => {
                builder.enter(MARKDOWN, None);
                builder.lead = builder.gap();
                builder.tight = list.tight;
                let first = (list.list_type == ListType::Ordered).then_some(list.start);
                if let Some(open) = builder.open.last_mut() {
                    open.next = first;
                }
            }
            false => builder.leave(MARKDOWN),
        },
        NodeValue::Item(_) | NodeValue::TaskItem(_) => match start {
            true => {
                let marker = match (value, builder.open.last_mut().and_then(|open| open.next.as_mut())) {
                    (NodeValue::TaskItem(item), _) => Marker::Task(item.symbol.is_some()),
                    (_, Some(next)) => {
                        *next = next.saturating_add(1);
                        Marker::Number(format!("{}.", *next - 1))
                    }
                    _ => Marker::Bullet,
                };
                let width = width(&marker);
                builder.enter(MARKDOWN, Some(Frame::Item(Some(marker), width)));
                if builder.cells.is_some() {
                    builder.text("• ");
                }
            }
            false => builder.leave(MARKDOWN),
        },
        NodeValue::DescriptionTerm => {
            builder.flush();
            style_term(builder, start);
        }
        NodeValue::DescriptionDetails => match start {
            true => {
                builder.enter(MARKDOWN, Some(Frame::Indent));
                builder.tight = true;
            }
            false => builder.leave(MARKDOWN),
        },
        NodeValue::FootnoteDefinition(definition) => match start {
            true => {
                builder.settle();
                builder.notes += 1;
                if builder.notes == 1 {
                    builder.emit(Kind::Rule, 24.0);
                }
                builder.pending.push(note(&definition.name));
                let marker = Marker::Number(format!("{}.", builder.notes));
                let width = width(&marker);
                builder.enter(MARKDOWN, Some(Frame::Item(Some(marker), width)));
                builder.tight = true;
            }
            false => {
                builder.leave(MARKDOWN);
                let back = Piece::Text(Text {
                    text: " ↑".into(),
                    styles: Vec::new(),
                    links: vec![(1.." ↑".len(), format!("#fnref-{}", definition.name))],
                });
                if let Some(Row { kind: Kind::Text { rich, .. }, .. }) = builder.page.rows.last_mut() {
                    rich.push(back);
                }
            }
        },
        NodeValue::Heading(heading) => {
            builder.flush();
            builder.heading = if start { heading.level } else { 0 };
        }
        NodeValue::Paragraph => builder.flush(),
        NodeValue::Table(_) if builder.cells.as_ref().is_some_and(|cells| start || cells.nested > 0) => {
            builder.flush();
            if let Some(cells) = &mut builder.cells {
                cells.nested = if start { cells.nested + 1 } else { cells.nested - 1 };
            }
        }
        NodeValue::TableRow(_) if builder.cells.as_ref().is_some_and(|cells| cells.nested > 0) => builder.flush(),
        NodeValue::TableCell if builder.cells.as_ref().is_some_and(|cells| cells.nested > 0) => {
            if !start {
                builder.text("  ");
            }
        }
        NodeValue::Table(table) => match start {
            true => {
                builder.flush();
                let columns = table.alignments.iter().map(|align| match align {
                    TableAlignment::Center => Align::Center,
                    TableAlignment::Right => Align::Right,
                    _ => Align::Left,
                });
                builder.cells = Some(Cells { columns: columns.collect(), ..Cells::default() });
            }
            false => builder.table(),
        },
        NodeValue::TableRow(row) if start => builder.row(row.header),
        NodeValue::TableCell => builder.cell(start),
        _ if !start => {}
        NodeValue::FrontMatter(text) => {
            let text = text.trim().trim_start_matches("---").trim_end_matches("---").trim_matches('\n');
            let code = Code { language: "front matter".into(), text: text.into(), lines: lines(text) };
            let count = code.lines.len();
            builder.emit(Kind::Code { code: Arc::new(code), lines: 0..count }, 0.0);
        }
        NodeValue::CodeBlock(code) => builder.code(&code.info, &code.literal),
        NodeValue::HtmlBlock(html) => builder.html(&html.literal),
        NodeValue::HtmlInline(html) => builder.html(html),
        NodeValue::ThematicBreak(_) => {
            builder.flush();
            builder.emit(Kind::Rule, 16.0);
        }
        NodeValue::Text(text) => match builder.video.is_some() {
            true => {}
            false => builder.text(text),
        },
        NodeValue::ShortCode(code) => builder.text(&code.emoji),
        NodeValue::SoftBreak => builder.text(" "),
        NodeValue::LineBreak => builder.text("\n"),
        NodeValue::Code(code) => {
            builder.styles[CODE] += 1;
            builder.text(&code.literal);
            builder.styles[CODE] -= 1;
        }
        NodeValue::Math(math) => {
            let tex = math.literal.trim().to_string();
            if math.display_math && builder.cells.is_none() {
                builder.flush();
                builder.emit(Kind::Math(tex), builder.gap());
            } else {
                builder.rich.push(Piece::Math(tex));
            }
        }
        NodeValue::MathBlock(math) => {
            builder.flush();
            builder.emit(Kind::Math(math.literal.trim().to_string()), builder.gap());
        }
        NodeValue::FootnoteReference(reference) => {
            if reference.ix == 1 {
                builder.pending.push(format!("fnref-{}", reference.name));
            }
            let (text, link) = (format!("[{}]", reference.ref_num), Some(format!("#{}", note(&reference.name))));
            builder.rich.push(Piece::Small { text, up: true, link });
        }
        _ => {}
    }
}

fn style_term(builder: &mut Builder, start: bool) {
    builder.styles[BOLD] = if start { builder.styles[BOLD] + 1 } else { builder.styles[BOLD].saturating_sub(1) };
}
