#[derive(Debug, PartialEq)]
pub enum Viz {
    Media { video: bool, path: String, caption: String },
    Bar(Vec<(String, String, f64)>),
    Pie(Vec<(String, String, f64)>),
    Table(Vec<Vec<String>>),
    Line(Vec<Vec<String>>),
    Graph(Vec<(String, String)>, Vec<Edge>),
    Sequence(Vec<(String, String)>, Vec<Edge>),
    Ui(f32, f32, Vec<Shape>),
    Sketch(Vec<Row>),
}

#[derive(Debug, PartialEq)]
pub enum Row {
    Title(String),
    Rule,
    Cells(Vec<Vec<Part>>),
}

#[derive(Debug, PartialEq)]
pub enum Part {
    Text(String),
    Button(String, bool),
    Field(String),
    Check(String, bool),
}

#[derive(Debug, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub label: String,
}

#[derive(Debug, PartialEq)]
pub enum Shape {
    Rect(f32, f32, f32, f32, String),
    Text(f32, f32, String),
    Line(f32, f32, f32, f32, bool),
    Circle(f32, f32, f32),
}

fn cells(line: &str) -> Option<Vec<String>> {
    let mut result = vec![String::new()];
    let mut chars = line.strip_prefix('|')?.strip_suffix('|')?.chars();
    while let Some(c) = chars.next() {
        match c {
            '|' => result.push(String::new()),
            '\\' => {
                let escaped = chars.next()?;
                if !matches!(escaped, '|' | '\\') {
                    return None;
                }
                result.last_mut()?.push(escaped);
            }
            _ => result.last_mut()?.push(c),
        }
    }
    Some(result)
}

fn sketch_cells(line: &str) -> Vec<Vec<Part>> {
    fn flush(text: &mut String, check: &mut Option<bool>, cell: &mut Vec<Part>) {
        let word = std::mem::take(text).trim().to_string();
        match check.take() {
            Some(on) => cell.push(Part::Check(word, on)),
            None if word.is_empty() => {}
            None => cell.push(Part::Text(word)),
        }
    }
    let mut row = vec![Vec::new()];
    let mut text = String::new();
    let mut check = None;
    let mut chars = line.char_indices();
    while let Some((at, c)) = chars.next() {
        let opens = c == '[' && line[..at].chars().next_back().is_none_or(|before| matches!(before, ' ' | '|' | ']'));
        let close = opens.then(|| line[at..].find(']')).flatten();
        match (c, close) {
            ('\\', _) => text.extend(chars.next().map(|(_, c)| c)),
            ('|', _) => {
                flush(&mut text, &mut check, row.last_mut().unwrap());
                row.push(Vec::new());
            }
            (_, Some(close)) => {
                let cell = row.last_mut().unwrap();
                flush(&mut text, &mut check, cell);
                let inner = &line[at + 1..at + close];
                match inner.trim() {
                    "" => check = Some(false),
                    "x" | "X" => check = Some(true),
                    inner => cell.push(match (inner.strip_prefix('*'), inner.strip_prefix('_')) {
                        (Some(label), _) => Part::Button(label.trim().into(), true),
                        (_, Some(value)) => Part::Field(value.trim_end_matches('_').trim().into()),
                        _ => Part::Button(inner.into(), false),
                    }),
                }
                chars = line[..].char_indices();
                chars.by_ref().take_while(|(index, _)| *index < at + close).for_each(drop);
            }
            _ => text.push(c),
        }
    }
    flush(&mut text, &mut check, row.last_mut().unwrap());
    row
}

fn sketch(body: &str) -> Option<Viz> {
    let rows: Vec<_> = body
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.strip_prefix("# ") {
            Some(title) => Row::Title(title.trim().into()),
            None if line.len() >= 3 && line.chars().all(|c| c == '-') => Row::Rule,
            None => Row::Cells(sketch_cells(line)),
        })
        .collect();
    let fits = rows.iter().all(|row| !matches!(row, Row::Cells(cells) if cells.len() > 12));
    (!rows.is_empty() && fits).then_some(Viz::Sketch(rows))
}

pub fn parse(body: &str) -> Option<Viz> {
    if body.len() > 8192 || body.lines().count() > 64 {
        return None;
    }
    let mut lines = body.lines();
    let kind = lines.next()?;
    match kind {
        "image" | "video" => {
            let path = lines.next()?.trim();
            let caption = lines.next().unwrap_or_default();
            if path.is_empty() || lines.next().is_some() {
                return None;
            }
            Some(Viz::Media { video: kind == "video", path: path.into(), caption: caption.into() })
        }
        "bar" | "pie" => {
            let rows = lines
                .map(|line| {
                    let (raw, label) = line.split_once(' ')?;
                    let value: f64 = raw.parse().ok()?;
                    (value.is_finite() && (kind == "bar" || value >= 0.0) && !label.is_empty())
                        .then(|| (label.to_string(), raw.to_string(), value))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(if kind == "bar" { Viz::Bar(rows) } else { Viz::Pie(rows) })
        }
        "table" | "line" => {
            let rows = lines.map(cells).collect::<Option<Vec<_>>>()?;
            let width = rows.first()?.len();
            if width > 12 || rows.iter().any(|row| row.len() != width) {
                return None;
            }
            if kind == "line" {
                if width < 2
                    || rows
                        .iter()
                        .skip(1)
                        .any(|row| row[1..].iter().any(|v| !v.trim().parse::<f64>().is_ok_and(f64::is_finite)))
                {
                    return None;
                }
                Some(Viz::Line(rows))
            } else {
                Some(Viz::Table(rows))
            }
        }
        "graph" | "sequence" => {
            let mut nodes: Vec<(String, String)> = Vec::new();
            let mut edges = Vec::new();
            for line in lines {
                if let Some((from, rest)) = line.split_once(" -> ") {
                    let (to, label) = rest.split_once(':').unwrap_or((rest, ""));
                    for id in [from, to] {
                        if id.is_empty() || id.contains(char::is_whitespace) || id.contains(':') {
                            return None;
                        }
                        if !nodes.iter().any(|(key, _)| key == id) {
                            nodes.push((id.into(), id.into()));
                        }
                    }
                    edges.push(Edge { from: from.into(), to: to.into(), label: label.trim_start().into() });
                } else {
                    let (id, label) = line.split_once(':')?;
                    if id.is_empty() || id.contains(char::is_whitespace) || id.contains(':') {
                        return None;
                    }
                    if let Some(node) = nodes.iter_mut().find(|(key, _)| key == id) {
                        node.1 = label.trim_start().into();
                    } else {
                        nodes.push((id.into(), label.trim_start().into()));
                    }
                }
            }
            if nodes.len() > 24 {
                return None;
            }
            Some(if kind == "graph" { Viz::Graph(nodes, edges) } else { Viz::Sequence(nodes, edges) })
        }
        "ui" if !lines.clone().next()?.starts_with("size ") => sketch(body),
        "ui" => {
            let mut size = lines.next()?.split_whitespace();
            if size.next()? != "size" {
                return None;
            }
            let w = number(size.next()?)?;
            let h = number(size.next()?)?;
            if w <= 0.0 || h <= 0.0 || size.next().is_some() {
                return None;
            }
            let mut shapes = Vec::new();
            for line in lines {
                let mut parts = line.splitn(2, ' ');
                let kind = parts.next()?;
                let mut rest = parts.next()?.splitn(2, ' ');
                let x = number(rest.next()?)?;
                let mut rest = rest.next()?.splitn(2, ' ');
                let y = number(rest.next()?)?;
                let tail = rest.next()?;
                let mut args = tail.split_whitespace();
                let shape = match kind {
                    "text" => Shape::Text(x, y, tail.into()),
                    "circle" => Shape::Circle(x, y, number(tail)?),
                    "rect" => Shape::Rect(
                        x,
                        y,
                        number(args.next()?)?,
                        number(args.next()?)?,
                        args.next().unwrap_or("border").into(),
                    ),
                    "line" | "arrow" => {
                        Shape::Line(x, y, number(args.next()?)?, number(args.next()?)?, kind == "arrow")
                    }
                    _ => return None,
                };
                if !matches!(shape, Shape::Text(..) | Shape::Circle(..)) && args.next().is_some() {
                    return None;
                }
                let fits = match &shape {
                    Shape::Rect(x, y, width, height, style) => {
                        x + width <= w
                            && y + height <= h
                            && matches!(style.as_str(), "border" | "accent" | "surface" | "muted")
                    }
                    Shape::Text(x, y, _) => *x < w && *y < h,
                    Shape::Line(x, y, x2, y2, _) => *x <= w && *y <= h && *x2 <= w && *y2 <= h,
                    Shape::Circle(x, y, r) => x - r >= 0. && y - r >= 0. && x + r <= w && y + r <= h,
                };
                if !fits {
                    return None;
                }
                shapes.push(shape);
            }
            Some(Viz::Ui(w, h, shapes))
        }
        _ => None,
    }
}

fn number(raw: &str) -> Option<f32> {
    let n: f32 = raw.parse().ok()?;
    (n.is_finite() && (0.0..=1000.0).contains(&n)).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numeric_charts_and_exact_table_cells() {
        assert_eq!(
            parse("bar\n-2 Loss\n0 Flat\n3.50 Gain"),
            Some(Viz::Bar(vec![
                ("Loss".into(), "-2".into(), -2.),
                ("Flat".into(), "0".into(), 0.),
                ("Gain".into(), "3.50".into(), 3.5),
            ]))
        );
        assert!(matches!(parse("pie\n0 Empty\n2 A"), Some(Viz::Pie(_))));
        assert!(matches!(parse("line\n|X|A|B|\n|Mon|-2|0|\n|Tue|3|5|"), Some(Viz::Line(_))));
        assert_eq!(
            parse(
                r"table
|A|B|C|
| x |a\|b|\\"
            ),
            None
        );
        assert_eq!(
            parse(
                r"table
|A|B|C|
| x |a\|b|\\|"
            ),
            Some(Viz::Table(vec![
                vec!["A".into(), "B".into(), "C".into()],
                vec![" x ".into(), "a|b".into(), "\\".into()]
            ]))
        );
        assert_eq!(
            parse("table\n|A|B|\n||x|"),
            Some(Viz::Table(vec![vec!["A".into(), "B".into()], vec!["".into(), "x".into()]]))
        );
    }

    #[test]
    fn keeps_edges_in_order_and_resolves_implicit_nodes() {
        for kind in ["graph", "sequence"] {
            let parsed = parse(&format!("{kind}\na -> b: request\nb -> a: reply\na -> a: repeat\nb: Backend")).unwrap();
            let (nodes, edges) = match parsed {
                Viz::Graph(nodes, edges) | Viz::Sequence(nodes, edges) => (nodes, edges),
                _ => panic!("Expected directed diagram"),
            };
            assert_eq!(nodes, vec![("a".into(), "a".into()), ("b".into(), "Backend".into())]);
            assert_eq!(edges[1], Edge { from: "b".into(), to: "a".into(), label: "reply".into() });
            assert_eq!(edges[2].from, edges[2].to);
        }
    }

    #[test]
    fn reads_sketch_rows() {
        let part = |text: &str| Part::Text(text.into());
        assert_eq!(
            parse(
                "ui\n# Garden\nBed | [_North bed]\n\n[x] Every day [ ] Never\n---\n[*Water now] [Skip]\nlist[0] \\| all"
            ),
            Some(Viz::Sketch(vec![
                Row::Title("Garden".into()),
                Row::Cells(vec![vec![part("Bed")], vec![Part::Field("North bed".into())]]),
                Row::Cells(vec![vec![Part::Check("Every day".into(), true), Part::Check("Never".into(), false)]]),
                Row::Rule,
                Row::Cells(vec![vec![Part::Button("Water now".into(), true), Part::Button("Skip".into(), false)]]),
                Row::Cells(vec![vec![part("list[0] | all")]]),
            ]))
        );
        assert_eq!(parse("ui"), None);
        assert!(matches!(parse("ui\n[open | ü [é]"), Some(Viz::Sketch(_))));
    }

    #[test]
    fn validates_ui_and_rejects_bad_or_large_input() {
        assert!(
            matches!(parse("ui\nsize 320 180\nrect 1 2 50 30 accent\ntext 5 5 Submit\nline 0 0 10 10\ncircle 50 50 5\narrow 0 0 20 20"), Some(Viz::Ui(_,_,shapes)) if shapes.len()==5)
        );
        for body in [
            "pie\n-1 Bad",
            "bar\nNaN Bad",
            "bar\ninf Bad",
            "line\n|X|Y|\n|A|oops|",
            "table\n|A|B|\n|x|",
            "ui\nsize 0 10",
            "ui\nsize 20 20\nrect 1 1 50 10",
            "ui\nsize 20 20\nrect 1 1 5 5 unknown",
            "svg",
        ] {
            assert_eq!(parse(body), None, "{body}");
        }
        assert!(parse(&format!("bar\n{}", "1 A\n".repeat(65))).is_none());
        assert!(parse(&format!("bar\n1 {}", "x".repeat(8192))).is_none());
    }
}

#[cfg(test)]
mod media_tests {
    use super::*;

    #[test]
    fn media_paths_and_captions() {
        assert_eq!(
            parse("image\nassets/my image.png\nCaption"),
            Some(Viz::Media { video: false, path: "assets/my image.png".into(), caption: "Caption".into() })
        );
        assert_eq!(
            parse("video\n/tmp/clip.mp4"),
            Some(Viz::Media { video: true, path: "/tmp/clip.mp4".into(), caption: String::new() })
        );
        assert!(parse("image\n").is_none());
        assert!(parse("video\nclip.mp4\ncaption\nextra").is_none());
    }

    #[test]
    fn the_kind_may_stand_beside_the_fence() {
        let clip = || Viz::Media { video: true, path: "/tmp/a b.mp4".into(), caption: "Tour".into() };
        let drawn = |line: &str, body: &str| assistant_visual(line, body, Some("```"), 0);
        assert_eq!(drawn("```viz", "video\n/tmp/a b.mp4\nTour"), Some(clip()));
        assert_eq!(drawn("```viz video", "/tmp/a b.mp4\nTour"), Some(clip()));
        assert_eq!(drawn("```viz video ", "video\n/tmp/a b.mp4\nTour"), Some(clip()));
        assert_eq!(drawn("```viz video /tmp/a b.mp4", "Tour"), Some(clip()));
        assert!(matches!(drawn("```viz pie", "9 Pass\n1 Fail"), Some(Viz::Pie(_))));
        assert_eq!(drawn("```viz script", "9 Pass"), None);
        assert_eq!(drawn("```vizier", "pie\n9 Pass"), None);
    }
}

pub const VISUAL_LIMIT: usize = 16;

pub fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let marker = line.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let length = line.bytes().take_while(|byte| *byte == marker as u8).count();
    (length >= 3).then(|| (marker, length, &line[length..]))
}

pub fn closing_fence(line: &str, marker: char, length: usize) -> bool {
    fence(line).is_some_and(|(m, n, rest)| m == marker && n >= length && rest.trim().is_empty())
}

fn named(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("```viz")?;
    (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim())
}

pub fn is_visual(line: &str) -> bool {
    named(line).is_some()
}

pub fn assistant_visual(line: &str, body: &str, closing: Option<&str>, count: usize) -> Option<Viz> {
    let kind = named(line).filter(|_| count < VISUAL_LIMIT && closing == Some("```"))?;
    if kind.is_empty() || body.lines().next().is_some_and(|first| first.trim() == kind) {
        return parse(body);
    }
    parse(&format!("{}\n{body}", kind.replacen(' ', "\n", 1)))
}
