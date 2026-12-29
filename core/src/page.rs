use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

mod build;
pub(crate) mod draw;
mod html;
mod view;

pub use build::read;
pub use draw::{Drawing, picture, still};
pub use view::{BAR, EDGE, Highlighter, Look, Matcher, Reader, ReaderEvent, Source};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
    pub code: bool,
    pub key: bool,
    pub mark: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(Text),
    Small { text: String, up: bool, link: Option<String> },
    Math(String),
    Media(Picture),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Pixels(f32),
    Share(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub src: String,
    pub alt: String,
    pub width: Option<Length>,
    pub height: Option<f32>,
    pub link: Option<String>,
    pub video: bool,
}

pub type Rich = Vec<Piece>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    Bullet,
    Number(String),
    Task(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    Quote,
    Alert(Alert),
    Item(Option<Marker>, usize),
    Indent,
    Fold,
}

#[derive(Debug, PartialEq)]
pub struct Code {
    pub language: String,
    pub text: String,
    pub lines: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Table {
    pub columns: Vec<(Align, usize, usize)>,
    pub rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text { heading: u8, rich: Rich },
    Title(Alert, String),
    Code { code: Arc<Code>, lines: Range<usize> },
    Cells { table: Arc<Table>, row: usize, header: bool, cells: Vec<Rich> },
    Rule,
    Math(String),
    Diagram(String),
    Summary { fold: u64, rich: Rich },
}

#[derive(Clone, Debug)]
pub struct Row {
    pub line: usize,
    pub frames: Vec<Frame>,
    pub shared: usize,
    pub gap: f32,
    pub align: Align,
    pub folds: Vec<u64>,
    pub kind: Kind,
}

impl PartialEq for Row {
    fn eq(&self, other: &Row) -> bool {
        self.kind == other.kind
            && self.frames == other.frames
            && self.shared == other.shared
            && self.gap == other.gap
            && self.align == other.align
            && self.folds == other.folds
    }
}

#[derive(Debug, Default)]
pub struct Page {
    pub rows: Vec<Row>,
    pub anchors: HashMap<String, usize>,
    pub open: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Words(usize, Range<usize>),
    Whole(usize),
    Break,
}

pub fn segments(rich: &Rich, align: Align) -> Vec<Segment> {
    if let ([Piece::Text(text)], Align::Left) = (rich.as_slice(), align) {
        return vec![Segment::Words(0, 0..text.text.len())];
    }
    let mut out = Vec::new();
    for (index, piece) in rich.iter().enumerate() {
        let Piece::Text(text) = piece else {
            out.push(Segment::Whole(index));
            continue;
        };
        let mut at = 0;
        for word in text.text.split_inclusive([' ', '\n']) {
            let end = at + word.len();
            let shown = at..end - usize::from(word.ends_with('\n'));
            if !shown.is_empty() {
                out.push(Segment::Words(index, shown));
            }
            if word.ends_with('\n') {
                out.push(Segment::Break);
            }
            at = end;
        }
    }
    out
}

pub fn plain(rich: &Rich) -> String {
    rich.iter()
        .map(|piece| match piece {
            Piece::Text(text) => text.text.as_str(),
            Piece::Small { text, .. } | Piece::Math(text) => text.as_str(),
            Piece::Media(picture) => picture.alt.as_str(),
        })
        .collect()
}

fn runs_of(rich: &Rich, align: Align) -> Vec<String> {
    segments(rich, align)
        .into_iter()
        .map(|segment| match segment {
            Segment::Break => "\n".to_string(),
            Segment::Words(index, range) => match &rich[index] {
                Piece::Text(text) => text.text[range].to_string(),
                _ => String::new(),
            },
            Segment::Whole(index) => match &rich[index] {
                Piece::Small { text, .. } => text.clone(),
                Piece::Math(tex) => format!("${tex}$"),
                Piece::Media(picture) => picture.alt.clone(),
                Piece::Text(_) => String::new(),
            },
        })
        .collect()
}

impl Row {
    fn runs(&self) -> Vec<Vec<String>> {
        match &self.kind {
            Kind::Text { rich, .. } => vec![runs_of(rich, self.align)],
            Kind::Summary { rich, .. } => vec![runs_of(rich, Align::Left)],
            Kind::Title(_, title) => vec![vec![title.clone()]],
            Kind::Code { code, lines } => code.lines[lines.clone()].iter().map(|line| vec![line.clone()]).collect(),
            Kind::Cells { table, cells, .. } => {
                cells.iter().zip(&table.columns).map(|(cell, (align, ..))| runs_of(cell, *align)).collect()
            }
            Kind::Math(source) | Kind::Diagram(source) => vec![vec![source.trim_end().to_string()]],
            Kind::Rule => Vec::new(),
        }
    }
}

type Point = (usize, usize, usize, usize);

impl Page {
    pub fn copied(&self, from: Point, to: Point, hidden: impl Fn(&Row) -> bool) -> String {
        let (first, last) = ((from.0, from.1, from.2), (to.0, to.1, to.2));
        let mut out = String::new();
        for (index, row) in self.rows.iter().enumerate().take(to.0.saturating_add(1)).skip(from.0) {
            if hidden(row) {
                continue;
            }
            let between = if matches!(row.kind, Kind::Cells { .. }) { "\t" } else { "\n" };
            let mut started = false;
            for (line, cells) in row.runs().into_iter().enumerate() {
                let mut entered = false;
                for (cell, text) in cells.into_iter().enumerate() {
                    let key = (index, line, cell);
                    if key < first || key > last {
                        continue;
                    }
                    let start = if key == first { from.3.min(text.len()) } else { 0 };
                    let end = if key == last { to.3.min(text.len()) } else { text.len() };
                    if !entered && started {
                        out.push_str(between);
                    } else if !entered && !out.is_empty() {
                        out.push_str(if row.gap <= TIGHT { "\n" } else { "\n\n" });
                    }
                    (entered, started) = (true, true);
                    out.push_str(text.get(start..end.max(start)).unwrap_or_default());
                }
            }
        }
        out
    }

    pub fn row_at(&self, line: usize) -> usize {
        let best = self.rows.iter().map(|row| row.line).filter(|at| *at <= line).max();
        best.and_then(|best| self.rows.iter().position(|row| row.line == best)).unwrap_or(0)
    }

    pub fn anchor(&self, name: &str) -> Option<usize> {
        self.anchors.get(name).or_else(|| self.anchors.get(&name.to_lowercase())).copied()
    }
}

pub const TIGHT: f32 = 4.0;

pub fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = (bytes[index] == b'%').then(|| bytes.get(index + 1..index + 3)).flatten();
        match hex.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                index += 3;
            }
            None => {
                out.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Web(String),
    Here(String),
    File { path: String, anchor: Option<String> },
    Blocked,
}

pub fn place(url: &str) -> Place {
    let url = url.trim();
    if let Some(anchor) = url.strip_prefix('#') {
        return Place::Here(decoded(anchor));
    }
    let scheme = url.split_once(':').map(|(scheme, _)| scheme).filter(|scheme| {
        scheme.len() > 1 && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    match scheme.map(str::to_ascii_lowercase).as_deref() {
        Some("http" | "https" | "mailto") => return Place::Web(url.to_string()),
        Some("file") | None => {}
        Some(_) => return Place::Blocked,
    }
    let path = url.get(..7).filter(|start| start.eq_ignore_ascii_case("file://")).map_or(url, |_| &url[7..]);
    let (path, anchor) = path.split_once('#').map_or((path, None), |(path, anchor)| (path, Some(decoded(anchor))));
    let path = decoded(path.split('?').next().unwrap_or(path));
    if path.is_empty() || network(&path) || path.contains('\0') {
        return if path.is_empty() { Place::Here(anchor.unwrap_or_default()) } else { Place::Blocked };
    }
    Place::File { path, anchor }
}

pub fn beside(file: &str, target: &str) -> Option<String> {
    let folder = file.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { folder.split('/').collect() };
    for part in target.split('/') {
        match part {
            ".." => {
                parts.retain(|part| !part.is_empty());
                parts.pop()?;
            }
            "." => {}
            part => parts.push(part),
        }
    }
    parts.retain(|part| !part.is_empty());
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn network(path: &str) -> bool {
    let mut start = path.chars();
    matches!((start.next(), start.next()), (Some('/' | '\\'), Some('/' | '\\')))
}

#[cfg(test)]
mod tests;
