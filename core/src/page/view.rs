use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AnyView, App, Bounds, ClipboardItem, Context, Div, EventEmitter, Font, FontStyle, FontWeight,
    HighlightStyle, Hsla, InteractiveElement, InteractiveText, IntoElement, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, RenderImage,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, StrikethroughStyle, Styled, StyledText, Task,
    UnderlineStyle, WeakEntity, Window, canvas, div, img, list, px,
};

use super::draw::{self, Colors, Drawing};
use super::{
    Alert, Align, Code, Frame, Kind, Length, Marker, Page, Picture, Piece, Place, Rich, Row, Segment, Style, Table,
    Text, place, segments,
};
use crate::icons;
use crate::selection::{Key, Selection, Spot, selected};
use crate::spinner;
use crate::theme::{Theme, Token};

const WIDEST: f32 = 900.0;
pub const EDGE: f32 = 24.0;
const CELL: f32 = 10.0;
const BUDGET: usize = 256 * 1024 * 1024;
pub const BAR: f32 = 8.0;
const COLUMN: usize = 48;
const WORD: usize = 12;
const CODE_LINE: f32 = 1.45;

pub type Tokens = Vec<Vec<(Range<usize>, Token)>>;
pub type Highlighter = fn(&str, &[&str]) -> Option<Tokens>;
pub type Tip = Rc<dyn Fn(SharedString, &mut Window, &mut App) -> AnyView>;
pub type Matcher = Rc<dyn Fn(&str) -> Vec<Range<usize>>>;

#[derive(Clone)]
pub struct Look {
    pub theme: Rc<Theme>,
    pub font: Font,
    pub size: f32,
    pub advance: f32,
    pub selectable: bool,
    pub centered: bool,
    pub tip: Option<Tip>,
}

pub trait Source {
    fn look(&self, window: &Window, cx: &App) -> Look;
    fn media(&self, picture: &Picture, cx: &mut App) -> Task<Result<Drawing, String>>;
    fn highlighter(&self) -> Option<Highlighter> {
        None
    }
}

pub enum ReaderEvent {
    Open(String),
    Menu(Point<Pixels>),
    Scrolled,
}

enum State {
    Loading(Task<()>),
    Ready(Arc<RenderImage>),
    Resting,
    Failed(String),
}

struct Drawn {
    state: State,
    width: f32,
    height: f32,
    depth: f32,
    seen: u64,
}

enum Goal {
    Line(usize),
    Anchor(String),
}

pub struct Reader {
    source: Box<dyn Source>,
    page: Rc<Page>,
    ready: bool,
    generation: u64,
    shown: Vec<usize>,
    list: ListState,
    toggled: HashSet<u64>,
    selection: Selection,
    matcher: Option<Matcher>,
    current: Option<usize>,
    tokens: HashMap<u64, Rc<Tokens>>,
    drawn: HashMap<u64, Drawn>,
    frame: u64,
    goal: Option<Goal>,
    grabbed: bool,
    sideways: HashMap<usize, ScrollHandle>,
    measured: (f32, f32),
}

impl EventEmitter<ReaderEvent> for Reader {}

fn key_of(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn code_key(code: &Code) -> u64 {
    key_of((&code.language, &code.text))
}

fn changed(old: &[&Row], new: &[&Row]) -> (Range<usize>, usize) {
    let start = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(old, new)| old == new).count();
    (start..old.len() - end, new.len() - end - start)
}

impl Reader {
    pub fn new(source: impl Source + 'static, cx: &mut Context<Self>) -> Reader {
        let list = ListState::new(0, ListAlignment::Top, px(600.0));
        let this = cx.weak_entity();
        list.set_scroll_handler(move |_, _, cx| {
            let _ = this.update(cx, |_, cx| cx.emit(ReaderEvent::Scrolled));
        });
        cx.on_release(|reader, cx| {
            for (_, drawn) in reader.drawn.drain() {
                if let State::Ready(image) = drawn.state {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        Reader {
            source: Box::new(source),
            page: Rc::default(),
            ready: false,
            generation: 0,
            shown: Vec::new(),
            list,
            toggled: HashSet::new(),
            selection: Selection::default(),
            matcher: None,
            current: None,
            tokens: HashMap::new(),
            drawn: HashMap::new(),
            frame: 0,
            goal: None,
            grabbed: false,
            sideways: HashMap::new(),
            measured: (0.0, 0.0),
        }
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let page = cx.background_executor().spawn(async move { super::read(&text) }).await;
            let _ = this.update(cx, |reader, cx| {
                if reader.generation == generation {
                    reader.apply(page, cx);
                }
            });
        })
        .detach();
    }

    fn is_open(&self, page: &Page, fold: u64) -> bool {
        page.open.contains(&fold) != self.toggled.contains(&fold)
    }

    fn visible(&self, page: &Page) -> Vec<usize> {
        let rows = page.rows.iter().enumerate();
        rows.filter(|(_, row)| row.folds.iter().all(|fold| self.is_open(page, *fold))).map(|(at, _)| at).collect()
    }

    fn relist(&mut self, page: Rc<Page>) {
        let shown = self.visible(&page);
        let (range, count) = {
            let old: Vec<&Row> = self.shown.iter().map(|at| &self.page.rows[*at]).collect();
            let new: Vec<&Row> = shown.iter().map(|at| &page.rows[*at]).collect();
            changed(&old, &new)
        };
        let top = self.list.logical_scroll_top();
        self.list.splice(range.clone(), count);
        if top.item_ix == 0 && top.offset_in_item <= px(0.0) {
            self.list.scroll_to(ListOffset::default());
        } else if range.contains(&top.item_ix) && range.start < shown.len() {
            let item_ix = top.item_ix.min(range.start + count.saturating_sub(1));
            self.list.scroll_to(ListOffset { item_ix, offset_in_item: top.offset_in_item });
        }
        if self.selection.range.is_some_and(|(from, to)| {
            let last = from.message.max(to.message);
            self.shown.get(range.start).is_none_or(|first| last >= *first) && !range.is_empty()
        }) {
            self.selection.clear();
        }
        (self.page, self.shown) = (page, shown);
    }

    fn apply(&mut self, page: Page, cx: &mut Context<Self>) {
        self.relist(Rc::new(page));
        self.ready = true;
        self.sideways.clear();
        self.highlight(cx);
        self.reach(cx);
        cx.notify();
    }

    fn highlight(&mut self, cx: &mut Context<Self>) {
        let Some(highlighter) = self.source.highlighter() else { return };
        let mut wanted: HashMap<u64, Arc<Code>> = HashMap::new();
        for row in &self.page.rows {
            if let Kind::Code { code, lines } = &row.kind
                && lines.start == 0
                && !code.language.is_empty()
            {
                wanted.insert(code_key(code), code.clone());
            }
        }
        self.tokens.retain(|key, _| wanted.contains_key(key));
        wanted.retain(|key, _| !self.tokens.contains_key(key));
        if wanted.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            for (key, code) in wanted {
                let found = cx.background_executor().spawn(async move {
                    let lines: Vec<&str> = code.lines.iter().map(String::as_str).collect();
                    let language = if code.language == "front matter" { "yaml" } else { &code.language };
                    highlighter(language, &lines)
                });
                let found = found.await;
                let alive = this.update(cx, |reader, cx| {
                    reader.tokens.insert(key, Rc::new(found.unwrap_or_default()));
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn reach(&mut self, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        let (row, wanted) = match self.goal.take() {
            Some(Goal::Line(line)) => {
                let row = self.page.row_at(line);
                (row, Some(line.max(self.page.rows.get(row).map_or(0, |row| row.line))))
            }
            Some(Goal::Anchor(name)) => match self.page.anchor(&name) {
                Some(row) => (row, None),
                None => return,
            },
            None => return,
        };
        let Some(folds) = self.page.rows.get(row).map(|row| row.folds.clone()) else { return };
        for fold in folds {
            if !self.is_open(&self.page, fold) {
                self.toggle(fold);
            }
        }
        if let Some(item_ix) = self.shown.iter().position(|at| *at == row) {
            let line = px(self.measured.0 * CODE_LINE);
            let inside = match &self.page.rows[row].kind {
                Kind::Code { .. } => line * wanted.map_or(0, |wanted| wanted - self.page.rows[row].line) as f32,
                _ => px(0.0),
            };
            let view = self.list.viewport_bounds();
            let near = wanted.is_some()
                && self.list.bounds_for_item(item_ix).is_some_and(|item| {
                    let top = item.top() + inside;
                    top >= view.top() && top + line * 2.0 <= view.bottom()
                });
            if !near {
                self.list.scroll_to(ListOffset { item_ix, offset_in_item: inside });
            }
        }
        if wanted.is_none() {
            cx.emit(ReaderEvent::Scrolled);
        }
        cx.notify();
    }

    fn toggle(&mut self, fold: u64) {
        if !self.toggled.remove(&fold) {
            self.toggled.insert(fold);
        }
        self.relist(self.page.clone());
    }

    pub fn show_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.goal = Some(Goal::Line(line));
        self.reach(cx);
    }

    pub fn show_anchor(&mut self, name: &str, cx: &mut Context<Self>) {
        self.goal = Some(Goal::Anchor(name.to_string()));
        self.reach(cx);
    }

    pub fn top_line(&self) -> Option<usize> {
        let row = self.shown.get(self.list.logical_scroll_top().item_ix)?;
        Some(self.page.rows[*row].line)
    }

    pub fn scroll(&mut self, by: Pixels, cx: &mut Context<Self>) {
        self.list.scroll_by(by);
        cx.emit(ReaderEvent::Scrolled);
        cx.notify();
    }

    pub fn scroll_page(&mut self, down: bool, cx: &mut Context<Self>) {
        let by = self.list.viewport_bounds().size.height * 0.9;
        self.scroll(if down { by } else { -by }, cx);
    }

    pub fn scroll_to_edge(&mut self, end: bool, cx: &mut Context<Self>) {
        match end {
            true => self.list.scroll_to_end(),
            false => self.list.scroll_to(ListOffset::default()),
        }
        cx.emit(ReaderEvent::Scrolled);
        cx.notify();
    }

    pub fn set_matcher(&mut self, matcher: Option<Matcher>, line: Option<usize>) {
        self.current = matcher.as_ref().and(line).map(|line| self.page.row_at(line));
        self.matcher = matcher;
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let end = Spot { message: usize::MAX, ..Spot::default() };
        self.selection.range = Some((Spot::default(), end));
        cx.notify();
    }

    pub fn selected_lines(&self) -> Option<(usize, Option<usize>)> {
        let (from, to) = self.selection.ordered()?;
        let rows = &self.page.rows;
        let coded = |spot: Spot| match rows.get(spot.message) {
            Some(Row { line, kind: Kind::Code { lines, .. }, .. }) => {
                Some(line + spot.line + usize::from(lines.start == 0))
            }
            _ => None,
        };
        let first = coded(from).unwrap_or(rows.get(from.message)?.line);
        let next = coded(to).map(|line| line + 1).or_else(|| {
            let last = rows.get(to.message)?.line;
            rows[to.message..].iter().map(|row| row.line).find(|line| *line > last)
        });
        Some((first, next))
    }

    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selection.ordered()?;
        let point = |spot: Spot| (spot.message, spot.line, spot.cell, spot.offset);
        let hidden = |row: &Row| row.folds.iter().any(|fold| !self.is_open(&self.page, *fold));
        Some(self.page.copied(point(from), point(to), hidden)).filter(|text| !text.is_empty())
    }

    fn drawing(
        &mut self,
        key: u64,
        cx: &mut Context<Self>,
        start: impl FnOnce(&Self, &mut Context<Self>) -> Task<Result<Drawing, String>>,
    ) -> &Drawn {
        let known = self.drawn.get(&key).is_some_and(|drawn| !matches!(drawn.state, State::Resting));
        if !known {
            let drawing = start(self, cx);
            let loading = cx.spawn(async move |this, cx| {
                let drawing = drawing.await;
                let _ = this.update(cx, |reader, cx| reader.settle(key, drawing, cx));
            });
            let (width, height, depth) =
                self.drawn.get(&key).map_or((0.0, 0.0, 0.0), |drawn| (drawn.width, drawn.height, drawn.depth));
            let state = State::Loading(loading);
            self.drawn.insert(key, Drawn { state, width, height, depth, seen: self.frame });
        }
        let frame = self.frame;
        let drawn = self.drawn.get_mut(&key).expect("inserted above");
        drawn.seen = frame;
        drawn
    }

    fn settle(&mut self, key: u64, drawing: Result<Drawing, String>, cx: &mut Context<Self>) {
        let Some(drawn) = self.drawn.get_mut(&key) else { return };
        let loading = std::mem::replace(&mut drawn.state, State::Resting);
        if let State::Loading(task) = loading {
            task.detach();
        }
        let moved = match drawing {
            Ok(drawing) => {
                let moved = (drawn.width, drawn.height) != (drawing.width, drawing.height);
                (drawn.width, drawn.height, drawn.depth) = (drawing.width, drawing.height, drawing.depth);
                drawn.state = State::Ready(drawing.image);
                moved
            }
            Err(reason) => {
                drawn.state = State::Failed(reason);
                true
            }
        };
        if moved {
            self.list.remeasure();
        }
        self.trim(cx);
        cx.notify();
    }

    fn trim(&mut self, cx: &mut App) {
        let size = |image: &RenderImage| {
            let size = image.size(0);
            size.width.0 as usize * size.height.0 as usize * 4 * image.frame_count()
        };
        let mut held: Vec<(u64, u64, usize)> = Vec::new();
        for (key, drawn) in &self.drawn {
            if let State::Ready(image) = &drawn.state {
                held.push((drawn.seen, *key, size(image)));
            }
        }
        held.sort_unstable();
        let mut total: usize = held.iter().map(|(_, _, bytes)| bytes).sum();
        for (seen, key, bytes) in held {
            if total <= BUDGET || seen + 1 >= self.frame {
                break;
            }
            if let Some(drawn) = self.drawn.get_mut(&key)
                && let State::Ready(image) = std::mem::replace(&mut drawn.state, State::Resting)
            {
                cx.drop_image(image, None);
                total -= bytes;
            }
        }
    }

    fn follow(&mut self, url: &str, cx: &mut Context<Self>) {
        match place(url) {
            Place::Web(url) => cx.open_url(&url),
            Place::Here(name) if name.is_empty() => self.scroll_to_edge(false, cx),
            Place::Here(name) => self.show_anchor(&name, cx),
            Place::File { .. } => cx.emit(ReaderEvent::Open(url.to_string())),
            Place::Blocked => {}
        }
    }

    fn drag_bar(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let bounds = self.list.viewport_bounds();
        let part = ((y - bounds.top()) / bounds.size.height.max(px(1.0))).clamp(0.0, 1.0);
        let place = part * self.shown.len() as f32;
        self.list.scroll_to(ListOffset {
            item_ix: (place as usize).min(self.shown.len().saturating_sub(1)),
            offset_in_item: px(0.0),
        });
        cx.emit(ReaderEvent::Scrolled);
        cx.notify();
    }

    fn bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (count, top) = (self.shown.len(), self.list.logical_scroll_top());
        let view = self.list.viewport_bounds().size.height;
        if count == 0 || view <= px(0.0) || self.list.max_offset_for_scrollbar().y <= px(0.0) && count < 200 {
            return None;
        }
        let end = self.list.is_scrolled_to_end().unwrap_or(false);
        let inside = self
            .list
            .bounds_for_item(top.item_ix)
            .map_or(0.0, |bounds| top.offset_in_item / bounds.size.height.max(px(1.0)));
        let length = (view * (view / (view + self.list.max_offset_for_scrollbar().y))).max(px(28.0)).min(view);
        let part = if end { 1.0 } else { ((top.item_ix as f32 + inside) / count as f32).clamp(0.0, 1.0) };
        Some(
            div()
                .id("page-bar")
                .absolute()
                .right_0()
                .top((view - length) * part)
                .w(px(BAR))
                .h(length)
                .occlude()
                .bg(if self.grabbed { theme.faint } else { theme.border })
                .hover(|style| style.bg(theme.faint))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|reader, _, _, cx| {
                        reader.grabbed = true;
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
        )
    }
}

struct Draw<'a, 'b> {
    reader: &'a mut Reader,
    look: &'a Look,
    window: &'a Window,
    cx: &'a mut Context<'b, Reader>,
    row: usize,
    column: f32,
}

fn accent(alert: Alert, theme: &Theme) -> Hsla {
    match alert {
        Alert::Note => theme.blue,
        Alert::Tip => theme.green,
        Alert::Important => theme.ansi[5].into(),
        Alert::Warning => theme.yellow,
        Alert::Caution => theme.red,
    }
}

fn glyph(alert: Alert) -> &'static str {
    match alert {
        Alert::Note => icons::INFO,
        Alert::Tip => icons::TIP,
        Alert::Important => icons::IMPORTANT,
        Alert::Warning => icons::WARNING,
        Alert::Caution => icons::CAUTION,
    }
}

fn looks(style: Style, theme: &Theme) -> HighlightStyle {
    HighlightStyle {
        font_weight: style.bold.then_some(FontWeight::BOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        strikethrough: style.strike.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(theme.muted) }),
        underline: style.underline.then_some(UnderlineStyle { thickness: px(1.0), color: None, wavy: false }),
        color: style.code.then_some(theme.accent),
        background_color: match (style.mark, style.key, style.code) {
            (true, _, _) => Some(theme.yellow.opacity(0.3)),
            (_, true, _) => Some(theme.border),
            (_, _, true) => Some(theme.surface),
            _ => None,
        },
        ..Default::default()
    }
}

fn linked(theme: &Theme) -> HighlightStyle {
    HighlightStyle {
        color: Some(theme.accent),
        underline: Some(UnderlineStyle { thickness: px(1.0), color: Some(theme.accent.opacity(0.6)), wavy: false }),
        ..Default::default()
    }
}

fn layered(len: usize, layers: &[(Range<usize>, HighlightStyle)]) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut points: Vec<usize> =
        layers.iter().flat_map(|(range, _)| [range.start.min(len), range.end.min(len)]).collect();
    points.sort_unstable();
    points.dedup();
    points
        .windows(2)
        .filter_map(|pair| {
            let over = layers.iter().filter(|(range, _)| range.start <= pair[0] && pair[1] <= range.end);
            let style = over.map(|(_, style)| *style).reduce(|under, style| under.highlight(style))?;
            Some((pair[0]..pair[1], style))
        })
        .collect()
}

fn cut<T: Clone>(spans: &[(Range<usize>, T)], range: &Range<usize>) -> Vec<(Range<usize>, T)> {
    spans
        .iter()
        .filter(|(span, _)| span.start < range.end && range.start < span.end)
        .map(|(span, value)| {
            (span.start.max(range.start) - range.start..span.end.min(range.end) - range.start, value.clone())
        })
        .collect()
}

fn on_link(reader: &WeakEntity<Reader>, url: &str, position: Point<Pixels>, cx: &mut App) {
    let _ = reader.update(cx, |reader, cx| {
        if reader.selection.pressed.is_some() && !reader.selection.clicked(position) {
            return;
        }
        reader.selection.clear();
        reader.follow(url, cx);
    });
}

fn tip_of(url: &str) -> SharedString {
    match place(url) {
        Place::Blocked => format!("{url} (not opened)").into(),
        _ => url.to_string().into(),
    }
}

impl Draw<'_, '_> {
    fn hits(&self, text: &str) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(matcher) = &self.reader.matcher else { return Vec::new() };
        let strength = if self.reader.current == Some(self.row) { 0.6 } else { 0.3 };
        let color = self.look.theme.yellow.opacity(strength);
        let hit = HighlightStyle { background_color: Some(color), ..Default::default() };
        matcher(text).into_iter().map(|range| (range, hit)).collect()
    }

    fn run(
        &self,
        key: Key,
        text: &str,
        mut layers: Vec<(Range<usize>, HighlightStyle)>,
        links: Vec<(Range<usize>, String)>,
    ) -> AnyElement {
        let theme = &self.look.theme;
        layers.extend(links.iter().map(|(range, _)| (range.clone(), linked(theme))));
        if let Some(range) = selected(self.reader.selection.ordered(), key, text.len()) {
            let chosen = HighlightStyle { background_color: Some(theme.accent.opacity(0.3)), ..Default::default() };
            layers.push((range, chosen));
        }
        let styled =
            StyledText::new(SharedString::from(text.to_string())).with_highlights(layered(text.len(), &layers));
        let layout = styled.layout().clone();
        let element = if links.is_empty() {
            styled.into_any_element()
        } else {
            let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
            let urls = Rc::new(urls);
            let (reader, tips, spans) = (self.cx.weak_entity(), urls.clone(), ranges.clone());
            let id = SharedString::from(format!("page-run-{key:?}"));
            let text = InteractiveText::new(id.clone(), styled).on_click(ranges.clone(), |_, _, _| {});
            let text = match self.look.tip.clone() {
                Some(tip) => text
                    .tooltip(move |at, window, cx| {
                        let index = spans.iter().position(|range| range.contains(&at))?;
                        Some(tip(tip_of(&tips[index]), window, cx))
                    })
                    .into_any_element(),
                None => text.into_any_element(),
            };
            let open = move |index: usize, at, _: &mut Window, cx: &mut App| on_link(&reader, &urls[index], at, cx);
            crate::tap::links(SharedString::from(format!("{id}-links")), text, layout.clone(), ranges, open)
                .into_any_element()
        };
        let runs = self.reader.selection.runs.clone();
        div()
            .child(element)
            .on_children_prepainted(move |_, _, _| runs.borrow_mut().push((key, layout.clone())))
            .into_any_element()
    }

    fn words(&self, key: Key, text: &Text, range: Range<usize>) -> AnyElement {
        let theme = &self.look.theme;
        let styles = cut(&text.styles, &range).into_iter().map(|(range, style)| (range, looks(style, theme)));
        let styles = styles.chain(cut(&self.hits(&text.text), &range)).collect();
        self.run(key, &text.text[range.clone()], styles, cut(&text.links, &range))
    }

    fn is_selected(&self, key: Key) -> bool {
        selected(self.reader.selection.ordered(), key, 1).is_some()
    }

    fn rich(&mut self, rich: &Rich, line: usize, align: Align, size: f32) -> AnyElement {
        if let ([Piece::Text(text)], Align::Left) = (rich.as_slice(), align) {
            return self.words((self.row, line, 0), text, 0..text.text.len());
        }
        let height = px(size * 1.6);
        let system = self.window.text_system();
        let font = system.resolve_font(&self.look.font);
        let base = f32::from(height - system.baseline_offset(font, px(size), height));
        let mut row = div().flex().flex_wrap().items_end().map(|row| match align {
            Align::Left => row,
            Align::Center => row.justify_center(),
            Align::Right => row.justify_end(),
        });
        for (cell, segment) in segments(rich, align).into_iter().enumerate() {
            let key = (self.row, line, cell);
            let piece = match segment {
                Segment::Break => div().w_full().h_0().into_any_element(),
                Segment::Words(index, range) => {
                    let Piece::Text(text) = &rich[index] else { continue };
                    div().max_w_full().min_w_0().child(self.words(key, text, range)).into_any_element()
                }
                Segment::Whole(index) => match &rich[index] {
                    Piece::Small { text, up, link } => {
                        let small = size * 0.75;
                        let links = link.iter().map(|url| (0..text.len(), url.clone())).collect();
                        div()
                            .text_size(px(small))
                            .line_height(px(small * 1.2))
                            .mb(px(if *up { base + size * 0.35 } else { (base - size * 0.35).max(0.0) }))
                            .child(self.run(key, text, self.hits(text), links))
                            .into_any_element()
                    }
                    Piece::Math(tex) => self.formula(key, tex, base, size),
                    Piece::Media(picture) => self.media(key, picture),
                    Piece::Text(_) => continue,
                },
            };
            row = row.child(piece);
        }
        row.into_any_element()
    }

    fn waiting(&self, key: Key, height: f32) -> AnyElement {
        let ring = div()
            .id(SharedString::from(format!("page-wait-{key:?}")))
            .flex()
            .items_center()
            .justify_center()
            .min_h(px(height))
            .text_color(self.look.theme.accent)
            .child(spinner::loading("Loading"));
        match self.look.tip.clone() {
            Some(tip) => ring.tooltip(move |window, cx| tip("Loading".into(), window, cx)).into_any_element(),
            None => ring.into_any_element(),
        }
    }

    fn drawing_of(&mut self, source: &str, kind: u8, size: f32) -> u64 {
        let colors = Colors::of(&self.look.theme);
        let key = key_of((source, kind, colors, size.to_bits()));
        let source = source.to_string();
        self.reader.drawing(key, self.cx, move |_, cx| {
            cx.background_executor().spawn(async move {
                match kind {
                    2 => draw::diagram(source, colors),
                    _ => draw::math(source, kind == 1, size, colors),
                }
            })
        });
        key
    }

    fn formula(&mut self, key: Key, tex: &str, base: f32, size: f32) -> AnyElement {
        let theme = self.look.theme.clone();
        let id = self.drawing_of(tex, 0, size);
        let chosen = self.is_selected(key);
        let drawn = &self.reader.drawn[&id];
        match &drawn.state {
            State::Ready(image) => div()
                .flex_none()
                .mx(px(2.0))
                .mb(px((base - drawn.depth).max(0.0)))
                .when(chosen, |this| this.bg(theme.accent.opacity(0.3)))
                .child(img(image.clone()).w(px(drawn.width)).h(px(drawn.height)))
                .into_any_element(),
            State::Failed(_) => div().text_color(theme.red).child(format!("${tex}$")).into_any_element(),
            _ => self.waiting(key, 0.0),
        }
    }

    fn formula_block(&mut self, tex: &str) -> AnyElement {
        let theme = self.look.theme.clone();
        let id = self.drawing_of(tex, 1, self.look.size);
        let chosen = self.is_selected((self.row, 0, 0));
        let drawn = &self.reader.drawn[&id];
        match &drawn.state {
            State::Ready(image) => div()
                .id(("page-math", self.row))
                .overflow_x_scroll()
                .flex()
                .when(chosen, |this| this.bg(theme.accent.opacity(0.3)))
                .child(img(image.clone()).flex_none().mx_auto().w(px(drawn.width)).h(px(drawn.height)))
                .into_any_element(),
            State::Failed(reason) => {
                let reason = reason.clone();
                self.unread(tex, &format!("this formula cannot be shown: {reason}"))
            }
            _ => self.waiting((self.row, 0, 0), drawn.height.max(self.look.size * 3.0)),
        }
    }

    fn diagram(&mut self, source: &str) -> AnyElement {
        let theme = self.look.theme.clone();
        let id = self.drawing_of(source, 2, self.look.size);
        let chosen = self.is_selected((self.row, 0, 0));
        let drawn = &self.reader.drawn[&id];
        match &drawn.state {
            State::Ready(image) => {
                let width = drawn.width.min(self.column.max(drawn.width * 0.6));
                div()
                    .id(("page-diagram", self.row))
                    .overflow_x_scroll()
                    .flex()
                    .when(chosen, |this| this.bg(theme.accent.opacity(0.3)))
                    .child(
                        img(image.clone())
                            .flex_none()
                            .mx_auto()
                            .w(px(width))
                            .h(px(drawn.height * width / drawn.width.max(1.0))),
                    )
                    .into_any_element()
            }
            State::Failed(reason) => {
                let reason = reason.clone();
                self.unread(source, &format!("this diagram cannot be shown: {reason}"))
            }
            _ => self.waiting((self.row, 0, 0), drawn.height.max(self.look.size * 8.0)),
        }
    }

    fn unread(&self, source: &str, reason: &str) -> AnyElement {
        let theme = &self.look.theme;
        div()
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .px(px(CELL))
                    .py(px(2.0))
                    .text_color(theme.orange)
                    .child(reason.lines().next().unwrap_or("").to_string()),
            )
            .child(div().px(px(CELL)).pb(px(4.0)).text_color(theme.muted).child(self.run(
                (self.row, 0, 0),
                source.trim_end(),
                Vec::new(),
                Vec::new(),
            )))
            .into_any_element()
    }

    fn media(&mut self, key: Key, picture: &Picture) -> AnyElement {
        let theme = self.look.theme.clone();
        let id = SharedString::from(format!("page-media-{key:?}"));
        let target = picture.link.clone().unwrap_or_else(|| picture.src.clone());
        let name = match picture.alt.trim() {
            "" => super::decoded(picture.src.rsplit(['/', '\\']).next().unwrap_or(&picture.src)),
            alt => alt.to_string(),
        };
        let reader = self.cx.weak_entity();
        let framed = |element: Stateful<Div>, tip: SharedString| {
            let element = element.cursor_pointer().on_click(move |event, _, cx| {
                on_link(&reader, &target, event.position(), cx);
            });
            match self.look.tip.clone() {
                Some(show) => element.tooltip(move |window, cx| show(tip.clone(), window, cx)),
                None => element,
            }
        };
        let chip = |glyph: &str, note: Option<String>| {
            div()
                .id(id.clone())
                .flex()
                .max_w_full()
                .gap(px(6.0))
                .mr(px(6.0))
                .my(px(2.0))
                .px(px(6.0))
                .border_1()
                .border_color(theme.border)
                .text_color(theme.muted)
                .hover(|style| style.text_color(theme.accent))
                .child(glyph.to_string())
                .child(div().min_w_0().child(name.clone()))
                .children(note.map(|note| div().min_w_0().text_color(theme.faint).child(note)))
        };
        match place(&picture.src) {
            Place::File { .. } => {}
            Place::Web(url) => {
                let host = url.split('/').nth(2).unwrap_or_default().to_string();
                let tip = picture.link.clone().unwrap_or(url);
                return framed(chip(icons::CLOUD, Some(host)), tip.into()).into_any_element();
            }
            _ => return chip(icons::EYE_CLOSED, Some("not shown".into())).into_any_element(),
        }
        let state = key_of((&picture.src, picture.video));
        let wanted = picture.clone();
        self.reader.drawing(state, self.cx, move |reader, cx| reader.source.media(&wanted, cx));
        let drawn = &self.reader.drawn[&state];
        let natural = (drawn.width.max(1.0), drawn.height.max(1.0));
        let width = match (picture.width, picture.height) {
            (Some(Length::Pixels(width)), _) => width,
            (Some(Length::Share(share)), _) => self.column * share,
            (None, Some(height)) => natural.0 * height / natural.1,
            (None, None) => natural.0,
        };
        let width = width.min(self.column);
        let tip = SharedString::from(name.clone());
        match &drawn.state {
            State::Ready(image) => framed(
                div()
                    .id(id.clone())
                    .relative()
                    .flex_none()
                    .w(px(width))
                    .h(px(width * natural.1 / natural.0))
                    .child(img(image.clone()).size_full())
                    .when(picture.video, |this| {
                        this.child(
                            div().absolute().inset_0().flex().items_center().justify_center().child(
                                div()
                                    .px(px(16.0))
                                    .py(px(8.0))
                                    .bg(theme.background)
                                    .text_color(theme.accent)
                                    .child(icons::PLAY),
                            ),
                        )
                    }),
                tip,
            )
            .into_any_element(),
            State::Failed(_) if picture.video => framed(chip(icons::PLAY, None), tip).into_any_element(),
            State::Failed(reason) => framed(chip(icons::EYE_CLOSED, Some(reason.clone())), tip).into_any_element(),
            _ if drawn.width > 0.0 => div()
                .flex_none()
                .w(px(width))
                .child(self.waiting(key, width * natural.1 / natural.0))
                .into_any_element(),
            _ => self.waiting(key, 0.0),
        }
    }

    fn code(&self, code: &Arc<Code>, lines: &Range<usize>) -> AnyElement {
        let theme = &self.look.theme;
        let tokens = self.reader.tokens.get(&code_key(code)).cloned();
        let (first, last) = (lines.start == 0, lines.end == code.lines.len());
        let body = lines.clone().enumerate().map(|(line, at)| {
            let layers = tokens.as_ref().and_then(|tokens| tokens.get(at)).map_or_else(Vec::new, |tokens| {
                let colored = |(range, token): &(Range<usize>, Token)| {
                    let color = Some(theme.syntax.color(*token));
                    (range.clone(), HighlightStyle { color, ..Default::default() })
                };
                tokens.iter().map(colored).collect()
            });
            div().min_h(px(self.look.size * CODE_LINE)).child(self.run(
                (self.row, line, 0),
                &code.lines[at],
                layers,
                Vec::new(),
            ))
        });
        let copied = code.clone();
        div()
            .bg(theme.surface)
            .border_color(theme.border)
            .border_l_1()
            .border_r_1()
            .when(first, |this| this.border_t_1())
            .when(last, |this| this.border_b_1())
            .line_height(px(self.look.size * CODE_LINE))
            .when(first, |this| {
                this.child(
                    div()
                        .flex()
                        .px(px(CELL))
                        .py(px(1.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_color(theme.faint)
                        .child(if code.language.is_empty() { "code".to_string() } else { code.language.clone() })
                        .child(div().flex_1())
                        .child(
                            div()
                                .id(("page-copy", self.row))
                                .cursor_pointer()
                                .hover(|style| style.text_color(theme.accent))
                                .child(icons::COPY)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.text.clone()));
                                }),
                        ),
                )
            })
            .child(
                div()
                    .px(px(CELL))
                    .when(first, |this| this.pt(px(4.0)))
                    .when(last, |this| this.pb(px(4.0)))
                    .children(body),
            )
            .into_any_element()
    }

    fn cells(&mut self, table: &Arc<Table>, at: usize, header: bool, cells: &[Rich]) -> AnyElement {
        let theme = self.look.theme.clone();
        let advance = self.look.advance;
        let pixels = |chars: usize| (chars + 1) as f32 * advance + CELL * 2.0;
        let widths: Vec<(f32, f32)> = table
            .columns
            .iter()
            .map(|(_, natural, word)| (pixels((*natural).min(COLUMN * 3)), pixels((*word).min(WORD).min(*natural))))
            .collect();
        let least: f32 = widths.iter().map(|(_, least)| least).sum();
        let natural: f32 = widths.iter().map(|(natural, _)| natural).sum();
        let room = self.column - 2.0;
        let scale = if natural > least { ((room - least) / (natural - least)).clamp(0.0, 1.0) } else { 1.0 };
        let sideways =
            (least > room).then(|| self.reader.sideways.entry(Arc::as_ptr(table).addr()).or_default().clone());
        let mut row = div()
            .flex()
            .flex_none()
            .border_l_1()
            .border_b_1()
            .border_color(theme.border)
            .when(at == 0, |this| this.border_t_1())
            .when(header, |this| this.bg(theme.surface).font_weight(FontWeight::BOLD));
        for (column, cell) in cells.iter().enumerate() {
            let (align, ..) = table.columns[column];
            let (natural, least) = widths[column];
            row = row.child(
                div()
                    .flex_none()
                    .w(px((least + (natural - least) * scale).floor()))
                    .px(px(CELL))
                    .py(px(3.0))
                    .border_r_1()
                    .border_color(theme.border)
                    .child(self.rich(cell, column, align, self.look.size)),
            );
        }
        div()
            .id(("page-cells", self.row))
            .flex()
            .when_some(sideways, |this, handle| this.overflow_x_scroll().track_scroll(&handle))
            .child(row)
            .into_any_element()
    }

    fn content(&mut self, row: &Row) -> AnyElement {
        let theme = self.look.theme.clone();
        let size = self.look.size;
        match &row.kind {
            Kind::Text { heading: 0, rich } => self.rich(rich, 0, row.align, size),
            Kind::Text { heading, rich } => {
                let large = size * [2.0, 1.5, 1.25, 1.1, 1.0, 0.9][(*heading as usize - 1).min(5)];
                div()
                    .text_size(px(large))
                    .line_height(px(large * 1.4))
                    .font_weight(FontWeight::BOLD)
                    .when(*heading > 5, |this| this.text_color(theme.muted))
                    .when(*heading < 3, |this| this.pb(px(4.0)).border_b_1().border_color(theme.border))
                    .child(self.rich(rich, 0, row.align, large))
                    .into_any_element()
            }
            Kind::Title(alert, title) => div()
                .flex()
                .gap(px(8.0))
                .text_color(accent(*alert, &theme))
                .font_weight(FontWeight::BOLD)
                .child(glyph(*alert))
                .child(self.run((self.row, 0, 0), title, Vec::new(), Vec::new()))
                .into_any_element(),
            Kind::Code { code, lines } => self.code(code, lines),
            Kind::Cells { table, row, header, cells } => self.cells(table, *row, *header, cells),
            Kind::Rule => div().h(px(1.0)).bg(theme.border).into_any_element(),
            Kind::Math(tex) => self.formula_block(tex),
            Kind::Diagram(source) => self.diagram(source),
            Kind::Summary { fold, rich } => {
                let (fold, open) = (*fold, self.reader.is_open(&self.reader.page, *fold));
                div()
                    .id(("page-fold", self.row))
                    .flex()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.accent))
                    .child(div().flex_none().text_color(theme.muted).child(if open {
                        icons::CHEVRON_DOWN
                    } else {
                        icons::CHEVRON_RIGHT
                    }))
                    .child(div().flex_1().min_w_0().child(self.rich(rich, 0, Align::Left, size)))
                    .on_click(self.cx.listener(move |reader, event: &gpui::ClickEvent, _, cx| {
                        if reader.selection.pressed.is_none() || reader.selection.clicked(event.position()) {
                            reader.selection.clear();
                            reader.toggle(fold);
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    fn framed(&self, element: AnyElement, frame: &Frame, first: bool) -> AnyElement {
        let theme = &self.look.theme;
        let advance = self.look.advance;
        match frame {
            Frame::Quote => div()
                .border_l_2()
                .border_color(theme.accent.opacity(0.5))
                .pl(px(12.0))
                .text_color(theme.muted)
                .child(element),
            Frame::Alert(alert) => div().border_l_2().border_color(accent(*alert, theme)).pl(px(12.0)).child(element),
            Frame::Fold => div().ml(px(advance)).border_l_1().border_color(theme.border).pl(px(12.0)).child(element),
            Frame::Indent => div().pl(px(advance * 4.0)).child(element),
            Frame::Item(marker, width) => {
                let (mark, color) = match marker.as_ref().filter(|_| first) {
                    None => (String::new(), theme.faint),
                    Some(Marker::Bullet) => ("•".to_string(), theme.muted),
                    Some(Marker::Number(number)) => (number.clone(), theme.muted),
                    Some(Marker::Task(true)) => (icons::checkbox(true).to_string(), theme.green),
                    Some(Marker::Task(false)) => (icons::checkbox(false).to_string(), theme.muted),
                };
                div()
                    .flex()
                    .child(div().flex_none().w(px(advance * (*width as f32 + 1.0))).text_color(color).child(mark))
                    .child(div().flex_1().min_w_0().child(element))
            }
        }
        .into_any_element()
    }
}

fn indent(frames: &[Frame], advance: f32) -> f32 {
    frames
        .iter()
        .map(|frame| match frame {
            Frame::Quote | Frame::Alert(_) => 14.0,
            Frame::Fold => 13.0 + advance,
            Frame::Indent => advance * 4.0,
            Frame::Item(_, width) => advance * (*width as f32 + 1.0),
        })
        .sum()
}

impl Reader {
    fn item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(at) = self.shown.get(index).copied() else { return div().into_any_element() };
        let look = self.source.look(window, cx);
        let page = self.page.clone();
        let row = &page.rows[at];
        let last = index + 1 == self.shown.len();
        let whole = self.measured.1.min(WIDEST) - EDGE * 2.0;
        let column = (whole - indent(&row.frames, look.advance)).max(40.0);
        let mut draw = Draw { reader: self, look: &look, window, cx, row: at, column };
        let mut element = draw.content(row);
        let gap = px(row.gap);
        for (depth, frame) in row.frames.iter().enumerate().rev() {
            if depth + 1 == row.shared {
                element = div().pt(gap).child(element).into_any_element();
            }
            element = draw.framed(element, frame, depth >= row.shared);
        }
        div()
            .w_full()
            .flex()
            .when(look.centered, |this| this.justify_center())
            .when(index == 0, |this| this.pt(px(EDGE)))
            .when(last, |this| this.pb(px(EDGE * 2.0)))
            .child(
                div().w_full().max_w(px(WIDEST)).px(px(EDGE)).when(row.shared == 0, |this| this.pt(gap)).child(element),
            )
            .into_any_element()
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.source.look(window, cx);
        self.frame += 1;
        self.selection.runs.borrow_mut().clear();
        let width = f32::from(self.list.viewport_bounds().size.width);
        if self.measured != (look.size, width) {
            self.measured = (look.size, width);
            self.list.remeasure();
        }
        let rows = list(self.list.clone(), cx.processor(Self::item)).size_full();
        let entity = cx.entity().downgrade();
        let known = self.measured.1;
        div()
            .id("page")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(look.theme.background)
            .text_color(look.theme.text)
            .font(look.font.clone())
            .text_size(px(look.size))
            .line_height(px(look.size * 1.6))
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, window, _| {
                        if f32::from(bounds.size.width) != known {
                            window.on_next_frame(move |_, cx| {
                                let _ = entity.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(rows)
            .when(!self.ready, |this| {
                let ring = div().text_color(look.theme.accent).child(spinner::loading("Loading"));
                this.child(div().absolute().size_full().flex().items_center().justify_center().child(ring))
            })
            .children(self.bar(&look.theme, cx))
            .when(look.selectable, |this| {
                this.cursor(gpui::CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|reader, event: &MouseDownEvent, _, cx| {
                            reader.selection.press(event.position, event.click_count);
                            reader.selection.start_near(event.position);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|_, event: &MouseDownEvent, _, cx| cx.emit(ReaderEvent::Menu(event.position))),
                    )
            })
            .on_mouse_move(cx.listener(|reader, event: &MouseMoveEvent, _, cx| {
                let held = event.pressed_button == Some(MouseButton::Left);
                if reader.grabbed {
                    match held {
                        true => reader.drag_bar(event.position.y, cx),
                        false => reader.grabbed = false,
                    }
                    return;
                }
                if reader.selection.pressed.is_none() {
                    return;
                }
                if !held {
                    reader.selection.release(event.position);
                    return cx.notify();
                }
                let bounds = reader.list.viewport_bounds();
                if event.position.y < bounds.top() + px(8.0) {
                    reader.list.scroll_by(px(-24.0));
                } else if event.position.y > bounds.bottom() - px(8.0) {
                    reader.list.scroll_by(px(24.0));
                }
                reader.selection.drag(event.position);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::let_go))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::let_go))
    }
}

impl Reader {
    fn let_go(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.grabbed = false;
        if self.selection.pressed.is_some() {
            self.selection.release(event.position);
        }
        cx.notify();
    }
}
