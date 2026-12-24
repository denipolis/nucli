use crate::viz::{Edge, Part, Row, Shape};

pub const ADVANCE: f32 = 7.8;
pub const LINE: f32 = 20.;
pub const FONT: f32 = 13.;

pub type Spot = (f32, f32);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ink {
    Text,
    Muted,
    Faint,
    Border,
    Accent,
    OnAccent,
    Background,
    Surface,
    Elevated,
    Red,
    Series(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Label {
    pub at: Spot,
    pub align: Align,
    pub text: String,
    pub ink: Ink,
    pub bold: bool,
}

impl Label {
    pub fn left(&self) -> f32 {
        match self.align {
            Align::Left => self.at.0,
            Align::Center => self.at.0 - width(&self.text) / 2.,
            Align::Right => self.at.0 - width(&self.text),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Mark {
    Fill { at: Spot, size: Spot, ink: Ink },
    Frame { at: Spot, size: Spot, ink: Ink },
    Path { points: Vec<Spot>, width: f32, ink: Ink },
    Head { from: Spot, tip: Spot, ink: Ink },
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct Drawing {
    pub width: f32,
    pub height: f32,
    pub labels: Vec<Label>,
    pub marks: Vec<Mark>,
}

impl Drawing {
    fn grow(&mut self, x: f32, y: f32) {
        self.width = self.width.max(x);
        self.height = self.height.max(y);
    }

    pub fn label(&mut self, x: f32, y: f32, align: Align, text: impl Into<String>, ink: Ink) {
        let label = Label { at: (x, y), align, text: text.into(), ink, bold: false };
        self.grow(label.left() + width(&label.text), y + LINE);
        self.labels.push(label);
    }

    pub fn lines(&mut self, x: f32, y: f32, align: Align, lines: &[String], ink: Ink) {
        for (row, line) in lines.iter().enumerate() {
            self.label(x, y + row as f32 * LINE, align, line, ink);
        }
    }

    pub fn centered(&mut self, x: f32, middle: f32, lines: &[String]) {
        self.lines(x, middle - lines.len() as f32 * LINE / 2., Align::Center, lines, Ink::Text);
    }

    pub fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, ink: Ink) {
        self.grow(x + w, y + h);
        self.marks.push(Mark::Fill { at: (x, y), size: (w, h), ink });
    }

    pub fn frame(&mut self, x: f32, y: f32, w: f32, h: f32, ink: Ink) {
        self.grow(x + w, y + h);
        self.marks.push(Mark::Frame { at: (x, y), size: (w, h), ink });
    }

    pub fn boxed(&mut self, x: f32, y: f32, w: f32, h: f32, lines: &[String]) {
        self.fill(x, y, w, h, Ink::Elevated);
        self.frame(x, y, w, h, Ink::Faint);
        self.centered(x + w / 2., y + h / 2., lines);
    }

    pub fn path(&mut self, points: Vec<Spot>, width: f32, ink: Ink) {
        for &(x, y) in &points {
            self.grow(x + 1., y + 1.);
        }
        self.marks.push(Mark::Path { points, width, ink });
    }

    pub fn head(&mut self, from: Spot, tip: Spot, ink: Ink) {
        self.marks.push(Mark::Head { from, tip, ink });
    }

    pub fn trim(mut self) -> Self {
        let mut low = (f32::MAX, f32::MAX);
        let spots = self.labels.iter().map(|label| (label.left(), label.at.1));
        let marks = self.marks.iter().flat_map(|mark| match mark {
            Mark::Fill { at, .. } | Mark::Frame { at, .. } => vec![*at],
            Mark::Path { points, .. } => points.clone(),
            Mark::Head { from, tip, .. } => vec![*from, *tip],
        });
        for (x, y) in spots.chain(marks) {
            low = (low.0.min(x), low.1.min(y));
        }
        if low.0 == f32::MAX {
            return self;
        }
        let shift = |spot: &mut Spot| *spot = (spot.0 - low.0, spot.1 - low.1);
        self.labels.iter_mut().for_each(|label| shift(&mut label.at));
        for mark in &mut self.marks {
            match mark {
                Mark::Fill { at, .. } | Mark::Frame { at, .. } => shift(at),
                Mark::Path { points, .. } => points.iter_mut().for_each(shift),
                Mark::Head { from, tip, .. } => {
                    shift(from);
                    shift(tip);
                }
            }
        }
        self.width -= low.0;
        self.height -= low.1;
        self
    }
}

fn cells(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

fn length(text: &str) -> usize {
    text.chars().map(cells).sum()
}

pub fn width(text: &str) -> f32 {
    length(text) as f32 * ADVANCE
}

pub fn widest<S: AsRef<str>>(texts: impl IntoIterator<Item = S>) -> f32 {
    texts.into_iter().map(|text| width(text.as_ref())).fold(0., f32::max)
}

fn columns(room: f32) -> usize {
    (room / ADVANCE).max(0.) as usize
}

pub fn wrap(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(2);
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if length(line) + 1 + length(word) <= limit => {
                line.push(' ');
                line.push_str(word);
            }
            _ => {
                let mut line = String::new();
                for c in word.chars() {
                    if length(&line) + cells(c) > limit {
                        lines.push(std::mem::take(&mut line));
                    }
                    line.push(c);
                }
                lines.push(line);
            }
        }
    }
    lines
}

fn clip(text: &str, limit: usize) -> String {
    if length(text) <= limit {
        return text.to_string();
    }
    let mut used = 0;
    let kept = text.chars().take_while(|&c| {
        used += cells(c);
        used < limit
    });
    kept.chain(['…']).collect()
}

pub fn spread(want: &[f32], steps: &[f32], low: f32, high: f32) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(want.len());
    let mut offset = 0.;
    for (index, _) in want.iter().enumerate() {
        offset += if index == 0 { 0. } else { steps[index - 1] };
        offsets.push(offset);
    }
    let mut groups: Vec<(f32, usize)> = Vec::new();
    for (want, offset) in want.iter().zip(&offsets) {
        groups.push((want - offset, 1));
        while let [.., (before, count), (last, more)] = groups[..]
            && before > last
        {
            groups.truncate(groups.len() - 2);
            let total = count + more;
            groups.push(((before * count as f32 + last * more as f32) / total as f32, total));
        }
    }
    let ceiling = (high - offset).max(low);
    groups
        .into_iter()
        .flat_map(|(at, count)| std::iter::repeat_n(at.clamp(low, ceiling), count))
        .zip(offsets)
        .map(|(at, offset)| at + offset)
        .collect()
}

fn empty() -> Drawing {
    let mut drawing = Drawing::default();
    drawing.label(0., 0., Align::Left, "No values", Ink::Muted);
    drawing
}

pub fn bars(rows: &[(String, String, f64)], room: f32) -> Drawing {
    if rows.is_empty() {
        return empty();
    }
    let mut drawing = Drawing::default();
    let limit = columns(room * 0.4).clamp(8, 32);
    let names: Vec<_> = rows.iter().map(|(label, ..)| wrap(label, limit)).collect();
    let numbers: Vec<_> = rows.iter().map(|(_, raw, _)| clip(raw, 16)).collect();
    let number = widest(names.iter().flatten()) + 2. * ADVANCE + widest(&numbers);
    let start = number + ADVANCE;
    let span = (room - start).clamp(80., 300.);
    let scale = rows.iter().map(|row| row.2.abs()).fold(0., f64::max).max(f64::MIN_POSITIVE);
    let low = rows.iter().map(|row| row.2 / scale).fold(0., f64::min);
    let high = rows.iter().map(|row| row.2 / scale).fold(0., f64::max);
    let unit = if high > low { span as f64 / (high - low) } else { 0. };
    let zero = start + (-low * unit) as f32;
    let mut y = 0.;
    for ((name, number_text), (.., value)) in names.iter().zip(numbers).zip(rows) {
        drawing.lines(0., y, Align::Left, name, Ink::Text);
        drawing.label(number, y, Align::Right, number_text, Ink::Text);
        let reach = (value / scale * unit) as f32;
        if reach != 0. {
            let ink = if reach < 0. { Ink::Red } else { Ink::Accent };
            drawing.fill(zero + reach.min(0.), y + 4., reach.abs().max(1.), 12., ink);
        }
        y += name.len().max(1) as f32 * LINE + 4.;
    }
    if low < 0. {
        drawing.path(vec![(zero, 0.), (zero, y - 4.)], 1., Ink::Faint);
    }
    drawing.grow(start + span, 0.);
    drawing
}

fn percent(share: f64) -> String {
    if share > 0. && share < 0.005 { "<1%".into() } else { format!("{:.0}%", share * 100.) }
}

pub fn shares(rows: &[(String, String, f64)], room: f32) -> Drawing {
    if rows.is_empty() {
        return empty();
    }
    let mut drawing = Drawing::default();
    let scale = rows.iter().map(|row| row.2).fold(0., f64::max).max(f64::MIN_POSITIVE);
    let total: f64 = rows.iter().map(|row| row.2 / scale).sum();
    let share = |value: f64| if total > 0. { value / scale / total } else { 0. };
    let span = room.clamp(120., 400.);
    let filled = rows.iter().filter(|row| row.2 > 0.).count();
    if filled == 0 {
        drawing.fill(0., 4., span, 16., Ink::Elevated);
    }
    let gap = if filled > 20 { 1. } else { 2. };
    let inner = span - gap * filled.saturating_sub(1) as f32;
    let mut x = 0.;
    for (index, (.., value)) in rows.iter().enumerate().filter(|(_, row)| row.2 > 0.) {
        let wide = inner * share(*value) as f32;
        drawing.fill(x, 4., wide, 16., Ink::Series(index));
        x += wide + gap;
    }
    let numbers: Vec<_> = rows.iter().map(|(_, raw, _)| clip(raw, 16)).collect();
    let number = widest(&numbers);
    let limit = columns(room - 18. - number - 7. * ADVANCE).clamp(8, 40);
    let names: Vec<_> = rows.iter().map(|(label, ..)| wrap(label, limit)).collect();
    let number = 18. + widest(names.iter().flatten()) + 2. * ADVANCE + number;
    let mut y = 28.;
    for (index, ((name, text), (.., value))) in names.iter().zip(numbers).zip(rows).enumerate() {
        drawing.fill(0., y + 5., 10., 10., Ink::Series(index));
        drawing.lines(18., y, Align::Left, name, Ink::Text);
        drawing.label(number, y, Align::Right, text, Ink::Text);
        if filled > 0 {
            drawing.label(number + 5. * ADVANCE, y, Align::Right, percent(share(*value)), Ink::Muted);
        }
        y += name.len().max(1) as f32 * LINE;
    }
    drawing
}

fn ticks(values: &[f64]) -> (f64, Vec<(f64, String)>) {
    let top = values.iter().map(|value| value.abs()).fold(0., f64::max);
    let power = if top > 0. { top.log10().floor() as i32 } else { 0 };
    let power = if (-4..9).contains(&power) { 0 } else { power };
    let scale = 10f64.powi(power.max(-300));
    let low = values.iter().map(|value| value / scale).fold(0., f64::min);
    let high = values.iter().map(|value| value / scale).fold(0., f64::max);
    let raw = if high > low { (high - low) / 5. } else { 1. };
    let unit = 10f64.powi(raw.log10().floor() as i32);
    let step = [1., 2., 5., 10.].map(|m| m * unit).into_iter().find(|step| *step >= raw * 0.999).unwrap_or(raw);
    let first = (low / step + 0.001).floor() as i64;
    let last = ((high / step - 0.001).ceil() as i64).max(first + 1);
    let digits = (-step.log10().floor()).max(0.) as usize;
    let marks = (first..=last)
        .map(|index| {
            let value = index as f64 * step;
            let text = format!("{value:.digits$}");
            (value, if power == 0 || index == 0 { text } else { format!("{text}e{power}") })
        })
        .collect();
    (scale, marks)
}

pub fn lines(rows: &[Vec<String>], room: f32) -> Drawing {
    if rows.len() < 2 {
        return empty();
    }
    let mut drawing = Drawing::default();
    let values: Vec<Vec<f64>> =
        rows[1..].iter().map(|row| row[1..].iter().map(|cell| cell.trim().parse().unwrap_or(0.)).collect()).collect();
    let (scale, ticks) = ticks(&values.concat());
    let names: Vec<&str> = rows[0][1..].iter().map(|name| name.trim()).collect();
    let last: Vec<String> = rows[rows.len() - 1][1..].iter().map(|cell| clip(cell.trim(), 12)).collect();
    let left = widest(ticks.iter().map(|tick| &tick.1)) + 12.;
    let named = 28. + widest(&names) + ADVANCE + widest(&last);
    let beside = room - left - named >= 180. && names.len() <= 7;
    let span = (room - left - if beside { named } else { 0. }).clamp(120., 400.);
    let plot = 140.;
    let (low, high) = (ticks[0].0, ticks[ticks.len() - 1].0);
    let y = |value: f64| 10. + plot * ((high - value) / (high - low)) as f32;
    for (value, text) in &ticks {
        let ink = if *value == 0. { Ink::Faint } else { Ink::Border };
        drawing.path(vec![(left, y(*value)), (left + span, y(*value))], 1., ink);
        drawing.label(left - 12., y(*value) - LINE / 2., Align::Right, text, Ink::Muted);
    }
    let below: Vec<String> = rows[1..].iter().map(|row| clip(row[0].trim(), 14)).collect();
    let label = widest(&below);
    let pad = (label / 2.).max(10.).min(span / 3.);
    let gap = (span - 2. * pad) / (rows.len() - 2).max(1) as f32;
    let x = |index: usize| if rows.len() == 2 { left + span / 2. } else { left + pad + gap * index as f32 };
    let every = ((label + ADVANCE) / gap).ceil().max(1.) as usize;
    for (index, text) in below.iter().enumerate().step_by(every) {
        drawing.label(x(index), y(low) + 6., Align::Center, text, Ink::Muted);
    }
    for series in 0..names.len() {
        let points: Vec<_> = values.iter().enumerate().map(|(i, row)| (x(i), y(row[series] / scale))).collect();
        if points.len() > 1 {
            drawing.path(points.clone(), 2., Ink::Series(series));
        }
        if gap >= 9. || points.len() == 1 {
            for (x, y) in points {
                drawing.fill(x - 3., y - 3., 6., 6., Ink::Series(series));
            }
        }
    }
    if beside {
        let mut order: Vec<_> = (0..names.len()).map(|i| (y(values[values.len() - 1][i] / scale), i)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let want: Vec<_> = order.iter().map(|(at, _)| *at).collect();
        let at = spread(&want, &vec![LINE; want.len()], 10., 10. + plot);
        let x = left + span + 10.;
        for (at, (_, series)) in at.into_iter().zip(order) {
            drawing.fill(x, at - 5., 10., 10., Ink::Series(series));
            drawing.label(x + 18., at - LINE / 2., Align::Left, names[series], Ink::Text);
            drawing.label(left + span + named, at - LINE / 2., Align::Right, &last[series], Ink::Muted);
        }
    } else {
        let limit = columns(room - 26. - widest(&last)).clamp(8, 48);
        let names: Vec<_> = names.iter().map(|name| wrap(name, limit)).collect();
        let wide = 18. + widest(names.iter().flatten()) + ADVANCE + widest(&last);
        let across = (((left + span + 24.) / (wide + 24.)) as usize).max(1);
        let mut at = y(low) + 6. + LINE + 6.;
        for (row, names) in names.chunks(across).enumerate() {
            for (column, name) in names.iter().enumerate() {
                let (series, x) = (row * across + column, column as f32 * (wide + 24.));
                drawing.fill(x, at + 5., 10., 10., Ink::Series(series));
                drawing.lines(x + 18., at, Align::Left, name, Ink::Text);
                drawing.label(x + wide, at, Align::Right, &last[series], Ink::Muted);
            }
            at += names.iter().map(Vec::len).max().unwrap_or(1).max(1) as f32 * LINE;
        }
    }
    drawing
}

pub fn title<'a>(id: &'a str, label: &'a str) -> &'a str {
    if label.trim().is_empty() { id } else { label }
}

pub fn sequence(nodes: &[(String, String)], edges: &[Edge], room: f32) -> Drawing {
    let mut drawing = Drawing::default();
    for limit in [26, 16, 10] {
        drawing = messages(nodes, edges, limit);
        if drawing.width <= room {
            break;
        }
    }
    drawing
}

fn messages(nodes: &[(String, String)], edges: &[Edge], limit: usize) -> Drawing {
    let mut drawing = Drawing::default();
    if nodes.is_empty() {
        return empty();
    }
    let names: Vec<_> = nodes.iter().map(|(id, label)| wrap(title(id, label), limit.min(18))).collect();
    let half: Vec<_> = names.iter().map(|name| widest(name) / 2. + 10.).collect();
    let column = |id: &str| nodes.iter().position(|(key, _)| key == id).unwrap_or(0);
    let steps: Vec<_> =
        edges.iter().map(|edge| (column(&edge.from), column(&edge.to), wrap(&edge.label, limit))).collect();
    let mut x = vec![half[0]];
    for index in 1..nodes.len() {
        let mut at = x[index - 1] + half[index - 1] + half[index] + 24.;
        for (from, to, label) in &steps {
            let (first, last) = (*from.min(to), *from.max(to));
            if first != last && last == index {
                at = at.max(x[first] + widest(label) + 28.);
            }
            if first == last && last == index - 1 {
                at = at.max(x[first] + widest(label) + 46.);
            }
        }
        x.push(at);
    }
    let top = names.iter().map(Vec::len).max().unwrap_or(1) as f32 * LINE + 8.;
    let mut y = top + 8.;
    let mut arrows = Vec::new();
    let mut covered: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut words = Vec::new();
    for (from, to, label) in steps {
        let tall = label.len() as f32 * LINE;
        let wide = widest(&label);
        if from == to {
            let tall = tall.max(LINE);
            let (left, right) = (x[from], x[from] + 22.);
            arrows.push(vec![(left, y + 4.), (right, y + 4.), (right, y + tall - 2.), (left + 1., y + tall - 2.)]);
            covered.push((right + 6., right + 14. + wide, y, y + tall));
            words.push((right + 10., y, Align::Left, label));
            y += tall + 8.;
        } else {
            let middle = (x[from] + x[to]) / 2.;
            let side = if to > from { -1. } else { 1. };
            arrows.push(vec![(x[from], y + tall + 2.), (x[to] + side, y + tall + 2.)]);
            covered.push((middle - wide / 2. - 4., middle + wide / 2. + 4., y, y + tall));
            words.push((middle, y, Align::Center, label));
            y += tall + 12.;
        }
    }
    let end = y + 4.;
    for (index, name) in names.iter().enumerate() {
        let mut start = top;
        for &(_, _, from, to) in covered.iter().filter(|(left, right, ..)| *left < x[index] && x[index] < *right) {
            if from > start {
                drawing.path(vec![(x[index], start), (x[index], from)], 1., Ink::Faint);
            }
            start = to;
        }
        drawing.path(vec![(x[index], start), (x[index], end)], 1., Ink::Faint);
        drawing.boxed(x[index] - half[index], 0., half[index] * 2., top, name);
    }
    for arrow in arrows {
        drawing.head(arrow[arrow.len() - 2], arrow[arrow.len() - 1], Ink::Accent);
        drawing.path(arrow, 1., Ink::Accent);
    }
    for (x, y, align, label) in words {
        drawing.lines(x, y, align, &label, Ink::Text);
    }
    drawing
}

pub fn pixels(w: f32, shapes: &[Shape], room: f32) -> Drawing {
    let mut drawing = Drawing::default();
    let scale = (room / w).clamp(0.8, 1.);
    let boxes: Vec<Boxed> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Rect(x, y, w, h, style) => {
                Some((x * scale, y * scale, w * scale, h * scale, style.as_str() == "accent"))
            }
            _ => None,
        })
        .collect();
    let texts: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Text(x, y, text) => Some((x * scale, y * scale, text.as_str())),
            _ => None,
        })
        .collect();
    let edges: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Rect(x, y, w, ..) => Some((x * scale, (x + w) * scale, y * scale)),
            Shape::Line(x, y, x2, y2, _) if y == y2 => Some((x.min(*x2) * scale, x.max(*x2) * scale, y * scale)),
            _ => None,
        })
        .collect();
    for shape in shapes {
        match shape {
            Shape::Rect(x, y, w, h, style) => {
                let (x, y, w, h) = (x * scale, y * scale, w * scale, h * scale);
                match style.as_str() {
                    "accent" => drawing.fill(x, y, w, h, Ink::Accent),
                    "surface" => drawing.fill(x, y, w, h, Ink::Surface),
                    "muted" => drawing.fill(x, y, w, h, Ink::Elevated),
                    _ => {}
                }
                if style != "accent" {
                    drawing.frame(x, y, w, h, Ink::Faint);
                }
            }
            Shape::Line(x, y, x2, y2, head) => {
                let (from, to) = ((x * scale, y * scale), (x2 * scale, y2 * scale));
                drawing.path(vec![from, to], 1., Ink::Text);
                if *head {
                    drawing.head(from, to, Ink::Text);
                }
            }
            Shape::Circle(x, y, r) => {
                let turn = |step: usize| (step as f32 * std::f32::consts::TAU / 64.).sin_cos();
                let points = (0..=64).map(turn).map(|(sin, cos)| ((x + r * cos) * scale, (y + r * sin) * scale));
                drawing.path(points.collect(), 1., Ink::Text);
            }
            Shape::Text(..) => {}
        }
    }
    for &(x, y, text) in &texts {
        let long = width(text);
        let holder = boxes
            .iter()
            .filter(|(.., h, _)| *h <= 48.)
            .filter(|found| holds(found, x, y))
            .min_by(|a, b| (a.2 * a.3).total_cmp(&(b.2 * b.3)));
        let (mut at, mut align) = ((x, y), Align::Left);
        if let Some(found @ &(left, top, w, h, accent)) = holder {
            let others: Vec<_> = texts.iter().filter(|other| holds(found, other.0, other.1)).collect();
            if others.iter().all(|other| (other.1 - y).abs() <= 4.) {
                at.1 = top + h / 2. - LINE / 2.;
                if others.len() == 1 && (accent || w <= long + 64.) {
                    (at.0, align) = (left + w / 2., Align::Center);
                }
            }
        } else if let Some(&(_, top, _, h, _)) = boxes.iter().find(|&&(left, top, w, h, _)| {
            w <= 24. && h <= 24. && (0. ..=24.).contains(&(x - left - w)) && y >= top - 10. && y < top + h + 10.
        }) {
            at.1 = top + h / 2. - LINE / 2.;
        } else if let Some(edge) =
            edges.iter().find(|edge| (edge.0..edge.1).contains(&x) && (y + 8.0..y + LINE).contains(&edge.2))
        {
            at.1 = edge.2 - LINE;
        }
        let accent = boxes.iter().rev().find(|found| holds(found, x, y)).is_some_and(|found| found.4);
        drawing.label(at.0, at.1, align, text, if accent { Ink::OnAccent } else { Ink::Text });
    }
    drawing.trim()
}

type Boxed = (f32, f32, f32, f32, bool);

fn holds(&(left, top, w, h, _): &Boxed, x: f32, y: f32) -> bool {
    x >= left && x < left + w && y >= top && y < top + h
}

fn part_width(part: &Part) -> f32 {
    match part {
        Part::Text(text) => width(text),
        Part::Button(text, _) => width(text) + 24.,
        Part::Field(text) => (width(text) + 20.).max(120.),
        Part::Check(text, _) => width(text) + 20.,
    }
}

fn part_gap(before: &Part, after: &Part) -> f32 {
    if matches!((before, after), (Part::Button(..), Part::Button(..))) { 8. } else { 16. }
}

fn cell_width(cell: &[Part]) -> f32 {
    cell.iter().map(part_width).sum::<f32>() + cell.windows(2).map(|pair| part_gap(&pair[0], &pair[1])).sum::<f32>()
}

pub fn sketch(rows: &[Row], room: f32) -> Drawing {
    const PAD: f32 = 16.;
    let mut drawing = Drawing::default();
    let mut starts: Vec<f32> = vec![0.];
    for cells in rows.iter().filter_map(|row| if let Row::Cells(cells) = row { Some(cells) } else { None }) {
        for (index, cell) in cells.iter().enumerate().take(cells.len() - 1) {
            let wide = cell_width(cell) + 24.;
            match starts.get(index + 1) {
                Some(start) => {
                    let more = starts[index] + wide - start;
                    if more > 0. {
                        starts[index + 1..].iter_mut().for_each(|start| *start += more);
                    }
                }
                None => starts.push(starts[index] + wide),
            }
        }
    }
    let least = |index: usize, cell: &[Part]| {
        starts[index]
            + match cell {
                [Part::Text(text)] => width(text).min(if index == 0 { 0. } else { 160. }),
                cell => cell_width(cell),
            }
    };
    let full = |index: usize, cell: &[Part]| starts[index] + cell_width(cell);
    let measure = |by: &dyn Fn(usize, &[Part]) -> f32| {
        rows.iter()
            .map(|row| match row {
                Row::Title(text) => width(text),
                Row::Rule => 0.,
                Row::Cells(cells) => cells.last().map_or(0., |cell| by(cells.len() - 1, cell)),
            })
            .fold(0., f32::max)
    };
    let inner = measure(&full).clamp(308., 448.).min(room - 2. * PAD).max(measure(&least));
    let mut y = PAD - 4.;
    for row in rows {
        match row {
            Row::Title(text) => {
                drawing.label(PAD, y + 4., Align::Left, text, Ink::Text);
                drawing.labels.last_mut().unwrap().bold = true;
                y += 36.;
            }
            Row::Rule => {
                drawing.path(vec![(PAD, y + 4.), (PAD + inner, y + 4.)], 1., Ink::Border);
                y += 16.;
            }
            Row::Cells(cells) => {
                let mut tall: f32 = 0.;
                for (index, cell) in cells.iter().enumerate() {
                    let mut x = PAD + starts[index];
                    for (at, part) in cell.iter().enumerate() {
                        let mut wide = part_width(part);
                        if at > 0 {
                            x += part_gap(&cell[at - 1], part);
                        }
                        match part {
                            Part::Text(text) => {
                                let ink = if index == 0 && cells.len() > 1 { Ink::Muted } else { Ink::Text };
                                let alone = index + 1 == cells.len() && cell.len() == 1;
                                let limit = if alone { columns(PAD + inner - x + 0.5) } else { usize::MAX };
                                let text = wrap(text, limit);
                                drawing.lines(x, y + 4., Align::Left, &text, ink);
                                tall = tall.max(text.len() as f32 * LINE + 8.);
                            }
                            Part::Button(text, primary) => {
                                if *primary {
                                    drawing.fill(x, y, wide, 28., Ink::Accent);
                                } else {
                                    drawing.frame(x, y, wide, 28., Ink::Faint);
                                }
                                let ink = if *primary { Ink::OnAccent } else { Ink::Text };
                                drawing.label(x + wide / 2., y + 4., Align::Center, text, ink);
                            }
                            Part::Field(text) => {
                                if index + 1 == cells.len() && at + 1 == cell.len() {
                                    wide = wide.max(PAD + inner - x);
                                }
                                drawing.fill(x, y, wide, 28., Ink::Background);
                                drawing.frame(x, y, wide, 28., Ink::Faint);
                                drawing.label(x + 10., y + 4., Align::Left, text, Ink::Text);
                            }
                            Part::Check(text, on) => {
                                drawing.frame(x, y + 8., 12., 12., Ink::Faint);
                                if *on {
                                    drawing.fill(x + 3., y + 11., 6., 6., Ink::Accent);
                                }
                                drawing.label(x + 20., y + 4., Align::Left, text, Ink::Text);
                            }
                        }
                        x += wide;
                    }
                }
                y += tall.max(28.) + 8.;
            }
        }
    }
    let size = (inner + 2. * PAD, y + PAD - 12.);
    drawing.marks.insert(0, Mark::Fill { at: (0., 0.), size, ink: Ink::Elevated });
    drawing.grow(size.0, size.1);
    drawing
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::viz::{Viz, parse};

    pub fn draw(body: &str, room: f32) -> Drawing {
        match parse(body).unwrap() {
            Viz::Bar(rows) => bars(&rows, room),
            Viz::Pie(rows) => shares(&rows, room),
            Viz::Line(rows) => lines(&rows, room),
            Viz::Graph(nodes, edges) => crate::viz_graph::graph(&nodes, &edges, room),
            Viz::Sequence(nodes, edges) => sequence(&nodes, &edges, room),
            Viz::Ui(width, _, shapes) => pixels(width, &shapes, room),
            Viz::Sketch(rows) => sketch(&rows, room),
            _ => panic!("not a drawing"),
        }
    }

    fn overlap(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
        a.0 + 1. < b.2 && b.0 + 1. < a.2 && a.1 + 1. < b.3 && b.1 + 1. < a.3
    }

    fn area(label: &Label) -> (f32, f32, f32, f32) {
        (label.left(), label.at.1 + 2., label.left() + width(&label.text), label.at.1 + LINE - 2.)
    }

    pub fn clashes(drawing: &Drawing) -> Vec<String> {
        let mut found = Vec::new();
        for (index, label) in drawing.labels.iter().enumerate() {
            let own = area(label);
            if own.0 < -1. || own.1 < 0. || own.2 > drawing.width + 1. || own.3 > drawing.height + 1. {
                found.push(format!("{} outside", label.text));
            }
            for other in &drawing.labels[index + 1..] {
                if overlap(own, area(other)) {
                    found.push(format!("{} on {}", label.text, other.text));
                }
            }
            for mark in &drawing.marks {
                if let Mark::Path { points, .. } = mark {
                    for pair in points.windows(2) {
                        let (a, b) = (pair[0], pair[1]);
                        let line = (a.0.min(b.0) - 1., a.1.min(b.1) - 1., a.0.max(b.0) + 1., a.1.max(b.1) + 1.);
                        if overlap(own, line) {
                            found.push(format!("line through {}", label.text));
                        }
                    }
                }
            }
        }
        found
    }

    #[test]
    fn labels_stay_clear_of_lines_and_each_other() {
        for body in [
            "bar\n4 Beans\n7 Carrots",
            "bar\n42 North region\n-12 Returns of everything that nobody wanted to keep after the long winter\n0 Flat",
            "pie\n5 North bed\n3 South bed\n2 Porch",
            "pie\n0 Empty",
            "sequence\nb: Browser\ns: Server\nd: Database\nb -> s: sign in\ns -> d: find the user\nd -> s: user and hash\ns -> s: compare the hash\ns -> b: session cookie\nb -> d: straight through the server",
            "ui\n# Garden panel\nSoil | 12%, dry\nBed | [_North bed]\n[x] Water every morning\n---\n[*Water now] [Skip today]",
            "ui\nMenu | Name | [_Garden_] [Save]\nHome | A long line of plain text that has to wrap somewhere inside of the sketch",
        ] {
            for room in [300., 560., 900., f32::MAX] {
                assert_eq!(clashes(&draw(body, room)), Vec::<String>::new(), "{body} at {room}");
            }
        }
    }

    #[test]
    fn numbers_share_a_column_and_bars_a_start() {
        let drawing = draw("bar\n4 Beans\n70 Carrots", 600.);
        let ends: Vec<_> = drawing.labels.iter().filter(|l| l.align == Align::Right).map(|l| l.at.0).collect();
        assert_eq!(ends[0], ends[1]);
        let starts: Vec<_> = drawing
            .marks
            .iter()
            .filter_map(|m| if let Mark::Fill { at, .. } = m { Some(at.0) } else { None })
            .collect();
        assert_eq!(starts[0], starts[1]);
    }

    #[test]
    fn axis_uses_round_steps() {
        let texts = |values: &[f64]| ticks(values).1.into_iter().map(|tick| tick.1).collect::<Vec<_>>();
        assert_eq!(texts(&[1., 7.]), ["0", "2", "4", "6", "8"]);
        assert_eq!(texts(&[-12., 9.]), ["-15", "-10", "-5", "0", "5", "10"]);
        assert_eq!(texts(&[0.12, 0.3]), ["0.0", "0.1", "0.2", "0.3"]);
        assert_eq!(texts(&[0.]), ["0", "1"]);
        assert_eq!(
            texts(&[2e12]),
            ["0", "0.5e12", "1.0e12", "1.5e12", "2.0e12"].map(|t| if t == "0" { "0.0" } else { t })
        );
        for extreme in [&[f64::MAX, -f64::MAX][..], &[f64::MIN_POSITIVE]] {
            assert!(ticks(extreme).1.len() < 12);
        }
        let wide = draw("line\n|Day|A|B|\n|Mon|1|2|\n|Tue|3|4|", 600.);
        let narrow = draw("line\n|Day|A|B|\n|Mon|1|2|\n|Tue|3|4|", 240.);
        assert!(narrow.height > wide.height && narrow.width <= 241.);
    }

    #[test]
    fn pixel_sketches_center_labels_in_their_boxes() {
        let drawing = draw(
            "ui\nsize 256 96\nrect 8 8 240 80 border\ntext 18 20 Garden\nrect 18 48 80 24 accent\ntext 36 58 Water",
            600.,
        );
        let water = &drawing.labels[1];
        assert_eq!((water.at, water.align, water.ink), ((50., 42.), Align::Center, Ink::OnAccent));
        assert_eq!((drawing.labels[0].at, drawing.labels[0].align), ((10., 12.), Align::Left));
        let above = draw("ui\nsize 300 120\ntext 20 65 Email\nrect 20 75 200 34 border\ntext 32 97 Value", 600.);
        assert_eq!(above.labels.iter().map(|label| label.at).collect::<Vec<_>>(), [(0., 0.), (12., 27.)]);
    }

    #[test]
    fn wraps_long_words_and_spreads_close_values() {
        assert_eq!(wrap("one two abcdefghij", 6), ["one", "two", "abcdef", "ghij"]);
        assert_eq!(spread(&[5., 5.], &[10.], 0., 100.), [0., 10.]);
        assert_eq!(spread(&[50., 50., 90.], &[10., 10.], 0., 100.), [45., 55., 90.]);
        assert_eq!(spread(&[99., 99.], &[10.], 0., 100.), [90., 100.]);
    }
}
