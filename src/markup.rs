use gpui::{Bounds, Point, bounds, point, size};

pub mod export;
pub mod open;
pub mod paint;
pub mod view;

pub const INK: u32 = 0x111111;
pub const COLORS: [u32; 3] = [0xFF5F5F, 0xFFD75F, 0x5FAFFF];
pub const ADVANCE: f32 = 0.6;
const LINE: f32 = 1.4;
const PER_FONT: f32 = 70.0;
const SMALLEST_FONT: f32 = 11.0;
const SAME_MOMENT: f64 = 0.05;
const BEFORE: f64 = 0.5;
const AFTER: f64 = 1.0;
const LEFT_OUT: u32 = 0x8A8F98;
const MOSAIC: [u32; 4] = [0xC9CCD4, 0xE8EAEE, 0xAEB3BF, 0xD9DCE2];

pub type Spot = Point<f32>;
pub type Area = Bounds<f32>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Box,
    Arrow,
    Pen,
    Text,
    Hide,
    Crop,
}

impl Tool {
    pub const ALL: [Tool; 6] = [Tool::Box, Tool::Arrow, Tool::Pen, Tool::Text, Tool::Hide, Tool::Crop];

    pub fn title(self) -> &'static str {
        match self {
            Tool::Box => "Box",
            Tool::Arrow => "Arrow",
            Tool::Pen => "Pen",
            Tool::Text => "Text",
            Tool::Hide => "Hide",
            Tool::Crop => "Crop",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    Box(Area),
    Arrow(Spot, Spot),
    Pen(Vec<Spot>),
    Text(Spot),
    Hide(Area),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub form: Form,
    pub color: u32,
    pub label: String,
    pub at: Option<f64>,
}

impl Mark {
    pub fn numbered(&self) -> bool {
        matches!(self.form, Form::Box(_) | Form::Arrow(..))
    }

    pub fn labelled(&self) -> bool {
        self.numbered() || matches!(self.form, Form::Text(_))
    }

    pub fn hides(&self) -> bool {
        matches!(self.form, Form::Hide(_))
    }

    fn shows(&self, moment: Option<f64>) -> bool {
        match (self.at, moment) {
            _ if self.hides() => true,
            (Some(at), Some(moment)) => (at - BEFORE..=at + AFTER).contains(&moment),
            (at, moment) => at.is_none() && moment.is_none(),
        }
    }
}

pub fn same_moment(one: f64, other: f64) -> bool {
    (one - other).abs() < SAME_MOMENT
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub marks: Vec<Mark>,
    pub crop: Option<Area>,
    pub cut: Option<(f64, f64)>,
}

impl Page {
    pub fn frame(&self, natural: Spot) -> Area {
        self.crop.unwrap_or(bounds(point(0.0, 0.0), size(natural.x, natural.y)))
    }

    pub fn sends(&self, mark: &Mark) -> bool {
        match (mark.at, self.cut) {
            (Some(at), Some((from, to))) => mark.hides() || at + AFTER > from && at - BEFORE < to,
            _ => true,
        }
    }

    pub fn number(&self, index: usize) -> Option<usize> {
        let counts = |mark: &&Mark| mark.numbered() && self.sends(mark);
        self.marks.get(index).filter(counts)?;
        Some(self.marks[..=index].iter().filter(counts).count())
    }

    fn color(&self, mark: &Mark) -> u32 {
        if self.sends(mark) { mark.color } else { LEFT_OUT }
    }

    pub fn moments(&self) -> Vec<f64> {
        let mut moments: Vec<f64> = Vec::new();
        for at in self.marks.iter().filter_map(|mark| mark.at) {
            if !moments.iter().any(|known| same_moment(*known, at)) {
                moments.push(at);
            }
        }
        moments.sort_by(f64::total_cmp);
        moments
    }

    pub fn only(&self, hides: bool) -> Page {
        let marks = self.marks.iter().filter(|mark| mark.hides() == hides).cloned().collect();
        Page { marks, ..self.clone() }
    }

    pub fn spans(&self, (from, to): (f64, f64)) -> Vec<(f64, f64)> {
        let shown = self.marks.iter().filter(|mark| !mark.hides()).filter_map(|mark| mark.at);
        let mut edges: Vec<f64> = shown.flat_map(|at| [at - BEFORE, at + AFTER]).chain([from, to]).collect();
        edges.retain(|edge| (from..=to).contains(edge));
        edges.sort_by(f64::total_cmp);
        edges.dedup();
        let drawn = |(start, end): &(f64, f64)| {
            let middle = Some((start + end) / 2.0);
            self.marks.iter().any(|mark| !mark.hides() && mark.shows(middle))
        };
        edges.windows(2).map(|pair| (pair[0], pair[1])).filter(drawn).collect()
    }
}

#[derive(Default)]
pub struct History {
    pub page: Page,
    undo: Vec<Page>,
    redo: Vec<Page>,
}

impl History {
    pub fn new(page: Page) -> Self {
        History { page, ..Default::default() }
    }

    pub fn remember(&mut self) {
        self.undo.push(self.page.clone());
        self.redo.clear();
    }

    pub fn forget(&mut self) {
        if let Some(page) = self.undo.pop() {
            self.page = page;
        }
    }

    pub fn settle(&mut self) {
        self.undo.pop_if(|page| *page == self.page);
    }

    pub fn step(&mut self, back: bool) -> bool {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some(page) = from.pop() else { return false };
        to.push(std::mem::replace(&mut self.page, page));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Fill(Area, u32),
    Line(Vec<Spot>, f32, u32),
    Triangle([Spot; 3], u32),
    Text { at: Spot, font: f32, text: String, color: u32 },
}

pub fn area(from: Spot, to: Spot) -> Area {
    Bounds::from_corners(point(from.x.min(to.x), from.y.min(to.y)), point(from.x.max(to.x), from.y.max(to.y)))
}

pub fn font(frame: Area) -> f32 {
    (frame.size.width.max(frame.size.height) / PER_FONT).max(SMALLEST_FONT)
}

fn wide(text: &str) -> f32 {
    text.chars().map(|letter| if (letter as u32) < 0x1100 { ADVANCE } else { ADVANCE * 2.0 }).sum()
}

fn wrap(text: &str, most: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if wide(line) + wide(word) + ADVANCE <= most => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

pub struct Label {
    pub mark: usize,
    pub area: Area,
    pub lines: Vec<String>,
}

pub fn labels(page: &Page, natural: Spot, moment: Option<f64>) -> Vec<Label> {
    let frame = page.frame(natural);
    let font = font(frame);
    let edge = stroke(font) / 2.0;
    let mut found = Vec::new();
    for (index, mark) in page.marks.iter().enumerate() {
        if !mark.labelled() || !mark.shows(moment) {
            continue;
        }
        let text = match page.number(index) {
            Some(number) => format!("{number} {}", mark.label),
            None if page.sends(mark) => mark.label.clone(),
            None => format!("{} (outside the cut)", mark.label),
        };
        let lines = wrap(&text, (frame.size.width * 0.5 / font).max(12.0 * ADVANCE));
        let widest = lines.iter().map(|line| wide(line)).fold(ADVANCE, f32::max);
        let (width, height) = ((widest + 0.8) * font, lines.len().max(1) as f32 * LINE * font);
        let (left, right) = (frame.left(), (frame.right() - width).max(frame.left()));
        let (top, bottom) = (frame.top(), (frame.bottom() - height).max(frame.top()));
        let at = match &mark.form {
            Form::Box(area) => {
                let above = area.top() - edge - height;
                let below = area.bottom() + edge;
                let y = if above >= top {
                    above
                } else if below <= bottom {
                    below
                } else {
                    area.top() + edge
                };
                point(area.left() - edge, y)
            }
            Form::Arrow(tail, head) => {
                point(tail.x - width / 2.0, if head.y <= tail.y { tail.y } else { tail.y - height })
            }
            Form::Text(at) => *at,
            _ => continue,
        };
        let at = point(at.x.clamp(left, right), at.y.clamp(top, bottom));
        found.push(Label { mark: index, area: bounds(at, size(width, height)), lines });
    }
    found
}

fn stroke(font: f32) -> f32 {
    (font / 7.0).max(2.0)
}

fn mosaic(area: Area, font: f32) -> Vec<Shape> {
    let (width, height) = (area.size.width, area.size.height);
    let cell = (width.min(height) / 3.0).max(font / 2.0).max(width.max(height) / 60.0);
    let (columns, rows) = ((width / cell).ceil() as usize, (height / cell).ceil() as usize);
    let mut shapes = vec![Shape::Fill(area, MOSAIC[0])];
    for row in 0..rows {
        for column in 0..columns {
            let pick = (row * 7 + column * 13 + row * column * 5 + column / 3) % MOSAIC.len();
            let from = area.origin + point(column as f32 * cell, row as f32 * cell);
            let to = point((from.x + cell).min(area.right()), (from.y + cell).min(area.bottom()));
            shapes.push(Shape::Fill(Bounds::from_corners(from, to), MOSAIC[pick]));
        }
    }
    shapes
}

fn outline(area: Area, stroke: f32, color: u32) -> [Shape; 4] {
    let half = stroke / 2.0;
    let (left, top, right, bottom) = (area.left() - half, area.top() - half, area.right() + half, area.bottom() + half);
    let side = |from: Spot, to: Spot| Shape::Fill(Bounds::from_corners(from, to), color);
    [
        side(point(left, top), point(right, top + stroke)),
        side(point(left, bottom - stroke), point(right, bottom)),
        side(point(left, top), point(left + stroke, bottom)),
        side(point(right - stroke, top), point(right, bottom)),
    ]
}

fn arrow(tail: Spot, head: Spot, stroke: f32, color: u32) -> [Shape; 2] {
    let (dx, dy) = (head.x - tail.x, head.y - tail.y);
    let length = dx.hypot(dy).max(0.001);
    let (ux, uy) = (dx / length, dy / length);
    let long = (stroke * 6.0).min(length);
    let base = point(head.x - ux * long, head.y - uy * long);
    let half = long * 0.45;
    [
        Shape::Line(vec![tail, base], stroke, color),
        Shape::Triangle(
            [head, point(base.x - uy * half, base.y + ux * half), point(base.x + uy * half, base.y - ux * half)],
            color,
        ),
    ]
}

pub fn shapes(page: &Page, natural: Spot, moment: Option<f64>, without: Option<usize>) -> Vec<Shape> {
    let font = font(page.frame(natural));
    let stroke = stroke(font);
    let shown = || page.marks.iter().filter(|mark| mark.shows(moment));
    let mut shapes = Vec::new();
    for mark in shown() {
        if let Form::Hide(area) = &mark.form {
            shapes.extend(mosaic(*area, font));
        }
    }
    for mark in shown() {
        match &mark.form {
            Form::Box(area) => shapes.extend(outline(*area, stroke, page.color(mark))),
            Form::Arrow(tail, head) => shapes.extend(arrow(*tail, *head, stroke, page.color(mark))),
            Form::Pen(spots) => shapes.push(Shape::Line(spots.clone(), stroke, page.color(mark))),
            Form::Text(_) | Form::Hide(_) => {}
        }
    }
    for label in labels(page, natural, moment).into_iter().filter(|label| Some(label.mark) != without) {
        shapes.extend(tag(label.area, &label.lines, font, page.color(&page.marks[label.mark])));
    }
    shapes
}

pub fn tag(area: Area, lines: &[String], font: f32, color: u32) -> Vec<Shape> {
    let mut shapes = vec![Shape::Fill(area, color)];
    shapes.extend(lines.iter().enumerate().map(|(row, line)| Shape::Text {
        at: area.origin + point(0.4 * font, row as f32 * LINE * font),
        font,
        text: line.clone(),
        color: INK,
    }));
    shapes
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATURAL: Spot = Point { x: 1440.0, y: 900.0 };

    fn mark(form: Form, label: &str, at: Option<f64>) -> Mark {
        Mark { form, color: COLORS[0], label: label.into(), at }
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Area {
        bounds(point(x, y), size(width, height))
    }

    #[test]
    fn numbers_boxes_and_arrows_and_keeps_labels_inside_the_picture() {
        let page = Page {
            marks: vec![
                mark(Form::Hide(rect(0.0, 0.0, 90.0, 30.0)), "", None),
                mark(Form::Box(rect(1300.0, 2.0, 138.0, 60.0)), "too wide for the card", None),
                mark(Form::Text(point(700.0, 890.0)), "free text", None),
                mark(Form::Arrow(point(20.0, 890.0), point(300.0, 200.0)), "", None),
            ],
            ..Default::default()
        };
        let labels = labels(&page, NATURAL, None);
        let words: Vec<String> = labels.iter().map(|label| label.lines.join(" ")).collect();
        assert_eq!(words, ["1 too wide for the card", "free text", "2"]);
        for label in &labels {
            assert!(label.area.left() >= 0.0 && label.area.right() <= NATURAL.x, "{:?}", label.area);
            assert!(label.area.top() >= 0.0 && label.area.bottom() <= NATURAL.y, "{:?}", label.area);
        }
        assert!(labels[0].area.top() > 62.0);
    }

    #[test]
    fn shows_marks_at_their_moment_and_hides_all_the_time() {
        let page = Page {
            marks: vec![
                mark(Form::Box(rect(10.0, 200.0, 50.0, 50.0)), "a", Some(2.0)),
                mark(Form::Box(rect(10.0, 200.0, 50.0, 50.0)), "b", Some(1.0)),
                mark(Form::Box(rect(90.0, 200.0, 50.0, 50.0)), "c", Some(2.0)),
                mark(Form::Hide(rect(0.0, 0.0, 90.0, 30.0)), "", Some(1.0)),
            ],
            ..Default::default()
        };
        let texts = |moment: f64| -> Vec<String> {
            labels(&page, NATURAL, Some(moment)).iter().map(|label| label.lines.join(" ")).collect()
        };
        assert_eq!(
            (texts(2.2), texts(1.0), texts(1.8), texts(5.0)),
            (
                vec!["1 a".into(), "3 c".into()],
                vec!["2 b".into()],
                vec!["1 a".into(), "2 b".into(), "3 c".into()],
                vec![]
            )
        );
        assert_eq!(page.spans((0.0, 9.0)), [(0.5, 1.5), (1.5, 2.0), (2.0, 3.0)]);
        assert_eq!(page.spans((2.5, 2.8)), [(2.5, 2.8)]);
        assert!(page.spans((4.0, 9.0)).is_empty() && page.only(true).spans((0.0, 9.0)).is_empty());
        assert!(!shapes(&page, NATURAL, Some(5.0), None).is_empty());
        assert_eq!(page.moments(), [1.0, 2.0]);
        let numbers = |cut| -> Vec<Option<usize>> {
            let page = Page { cut, ..page.clone() };
            (0..4).map(|index| page.number(index)).collect()
        };
        assert_eq!(numbers(None), [Some(1), Some(2), Some(3), None]);
        assert_eq!(numbers(Some((0.0, 1.2))), [None, Some(1), None, None]);
        assert_eq!(numbers(Some((2.5, 9.0))), [Some(1), None, Some(2), None]);
        let page = Page { cut: Some((2.5, 9.0)), ..page };
        assert_eq!(labels(&page, NATURAL, Some(1.0))[0].lines.join(" "), "b (outside the cut)");
        assert!(page.sends(&page.marks[3]));
        let drawn = shapes(&page, NATURAL, Some(1.0), None);
        assert!(!drawn.iter().any(|shape| matches!(shape, Shape::Fill(_, color) if *color == COLORS[0])));
    }

    #[test]
    fn a_mosaic_covers_the_whole_hidden_part() {
        for hidden in [rect(3.0, 4.0, 200.0, 21.0), rect(0.0, 0.0, 1440.0, 900.0), rect(5.0, 5.0, 4.0, 700.0)] {
            let shapes = mosaic(hidden, 20.0);
            assert_eq!(shapes[0], Shape::Fill(hidden, MOSAIC[0]));
            assert!(shapes.len() < 400);
            for shape in &shapes {
                let Shape::Fill(cell, _) = shape else { panic!() };
                assert!(cell.left() >= hidden.left() && cell.right() <= hidden.right() + 0.01);
                assert!(cell.top() >= hidden.top() && cell.bottom() <= hidden.bottom() + 0.01);
            }
        }
    }

    #[test]
    fn undo_and_redo_walk_through_the_pages() {
        let mut history = History::default();
        history.remember();
        history.page.crop = Some(rect(0.0, 0.0, 10.0, 10.0));
        history.remember();
        history.page.crop = None;
        assert!(history.step(true) && history.page.crop.is_some());
        assert!(history.step(true) && history.page == Page::default());
        assert!(!history.step(true) && history.step(false) && history.page.crop.is_some());
        history.remember();
        history.forget();
        assert!(history.page.crop.is_some() && !history.step(false));
    }
}
