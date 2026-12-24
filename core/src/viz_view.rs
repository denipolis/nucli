use crate::theme::Theme;
use crate::viz::Viz;
use crate::viz_draw::{self, Align, Drawing, FONT, Ink, LINE, Mark, Spot};
use crate::viz_graph;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AvailableSpace, BorderStyle, Bounds, Div, Element, ElementId, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, ParentElement, PathBuilder, Pixels, Point,
    StatefulInteractiveElement, Style, Styled, Window, canvas, div, fill, outline, point, px, size,
};
use std::rc::Rc;

const NARROW: f32 = 160.;
const TRACK: f32 = if cfg!(target_os = "ios") { 24. } else { 8. };

struct Inks {
    plain: [Hsla; 10],
    series: [Hsla; 8],
}

impl Inks {
    fn new(theme: &Theme) -> Self {
        Self {
            plain: [
                theme.text,
                theme.muted,
                theme.faint,
                theme.border,
                theme.accent,
                theme.on_accent,
                theme.background,
                theme.surface,
                theme.elevated,
                theme.red,
            ],
            series: [
                theme.blue,
                theme.green,
                theme.orange,
                theme.cyan,
                theme.red,
                theme.yellow,
                theme.blue.blend(theme.red.opacity(0.5)),
                theme.green.blend(theme.yellow.opacity(0.5)),
            ],
        }
    }

    fn color(&self, ink: Ink) -> Hsla {
        match ink {
            Ink::Text => self.plain[0],
            Ink::Muted => self.plain[1],
            Ink::Faint => self.plain[2],
            Ink::Border => self.plain[3],
            Ink::Accent => self.plain[4],
            Ink::OnAccent => self.plain[5],
            Ink::Background => self.plain[6],
            Ink::Surface => self.plain[7],
            Ink::Elevated => self.plain[8],
            Ink::Red => self.plain[9],
            Ink::Series(index) => self.series[index % self.series.len()],
        }
    }
}

struct Brush {
    origin: Point<Pixels>,
    unit: f32,
    pixel: f32,
}

impl Brush {
    fn at(&self, (x, y): Spot) -> Point<Pixels> {
        point(self.origin.x + px(x * self.unit), self.origin.y + px(y * self.unit))
    }

    fn snap(&self, spot: Spot) -> Point<Pixels> {
        let at = self.at(spot);
        let round = |value: Pixels| px((f32::from(value) * self.pixel).round() / self.pixel);
        point(round(at.x), round(at.y))
    }

    fn line(&self, width: f32) -> Pixels {
        px((width * self.unit * self.pixel).round().max(1.) / self.pixel)
    }

    fn quad(&self, window: &mut Window, from: Point<Pixels>, to: Point<Pixels>, color: Hsla) {
        window.paint_quad(fill(Bounds::from_corners(from, to), color));
    }

    fn shape(&self, window: &mut Window, mut path: PathBuilder, points: &[Point<Pixels>], color: Hsla) {
        path.move_to(points[0]);
        points[1..].iter().for_each(|&at| path.line_to(at));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    fn mark(&self, window: &mut Window, mark: &Mark, inks: &Inks) {
        match mark {
            Mark::Fill { at, size, ink } => {
                let end = (at.0 + size.0, at.1 + size.1);
                self.quad(window, self.snap(*at), self.snap(end), inks.color(*ink));
            }
            Mark::Frame { at, size, ink } => {
                let bounds = Bounds::from_corners(self.snap(*at), self.snap((at.0 + size.0, at.1 + size.1)));
                window.paint_quad(outline(bounds, inks.color(*ink), BorderStyle::Solid).border_widths(self.line(1.)));
            }
            Mark::Path { points, width, ink } => {
                let (color, line) = (inks.color(*ink), self.line(*width));
                if points.windows(2).all(|pair| pair[0].0 == pair[1].0 || pair[0].1 == pair[1].1) {
                    for pair in points.windows(2) {
                        let (a, b) = (self.snap(pair[0]), self.snap(pair[1]));
                        let end = point(a.x.max(b.x) + line, a.y.max(b.y) + line);
                        self.quad(window, point(a.x.min(b.x), a.y.min(b.y)), end, color);
                    }
                } else {
                    let points: Vec<_> = points.iter().map(|&spot| self.at(spot)).collect();
                    self.shape(window, PathBuilder::stroke(line), &points, color);
                }
            }
            Mark::Head { from, tip, ink } => {
                let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
                let long = dx.hypot(dy).max(0.01);
                let (dx, dy) = (dx / long, dy / long);
                let base = (tip.0 - dx * 7., tip.1 - dy * 7.);
                let half = self.line(1.) / 2.;
                let corners = [*tip, (base.0 - dy * 4., base.1 + dx * 4.), (base.0 + dy * 4., base.1 - dx * 4.)]
                    .map(|spot| self.at(spot) + point(half, half));
                self.shape(window, PathBuilder::fill(), &corners, inks.color(*ink));
            }
        }
    }
}

struct Preview {
    id: String,
    inks: Rc<Inks>,
    draw: Rc<dyn Fn(f32) -> Drawing>,
}

impl Preview {
    fn unit(window: &Window) -> f32 {
        f32::from(window.text_style().font_size.to_pixels(window.rem_size())) / FONT
    }

    fn content(&self, drawing: Drawing, unit: f32) -> Div {
        let Drawing { width, height, labels, marks } = drawing;
        let inks = self.inks.clone();
        div()
            .relative()
            .flex_none()
            .w(px(width * unit))
            .h(px(height * unit))
            .text_size(px(FONT * unit))
            .line_height(px(LINE * unit))
            .whitespace_nowrap()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let brush = Brush { origin: bounds.origin, unit, pixel: window.scale_factor() };
                        marks.iter().for_each(|mark| brush.mark(window, mark, &inks));
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(labels.into_iter().map(|label| {
                let left = label.left();
                div()
                    .absolute()
                    .left(px(left * unit))
                    .top(px(label.at.1 * unit))
                    .w(px(viz_draw::width(&label.text) * unit))
                    .flex()
                    .map(|this| match label.align {
                        Align::Left => this,
                        Align::Center => this.justify_center(),
                        Align::Right => this.justify_end(),
                    })
                    .text_color(self.inks.color(label.ink))
                    .when(label.bold, |this| this.font_weight(FontWeight::BOLD))
                    .child(div().flex_none().child(label.text))
            }))
    }
}

impl IntoElement for Preview {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Preview {
    type RequestLayoutState = f32;
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, f32) {
        let unit = Self::unit(window);
        let draw = self.draw.clone();
        let layout = window.request_measured_layout(Style::default(), move |known, available, _, _| {
            let room = known.width.map(f32::from).unwrap_or(match available.width {
                AvailableSpace::Definite(width) => width.into(),
                AvailableSpace::MinContent => NARROW * unit,
                AvailableSpace::MaxContent => f32::MAX,
            });
            let drawing = draw(room / unit);
            let track = if drawing.width * unit > room + 2. { TRACK } else { 0. };
            size(px((drawing.width * unit).min(room)), px(drawing.height * unit + track))
        });
        (layout, unit)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        unit: &mut f32,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let room = f32::from(bounds.size.width);
        let drawing = (self.draw)(room / *unit + 0.1);
        let wide = drawing.width * *unit > room + 2.;
        let content = self.content(drawing, *unit);
        let mut element = if wide {
            let (track, thumb) = (self.inks.color(Ink::Border), self.inks.color(Ink::Text));
            let preview = HorizontalPreview { id: self.id.clone(), content, track, thumb };
            div().w(bounds.size.width).flex().flex_col().child(preview).into_any_element()
        } else {
            content.into_any_element()
        };
        element.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), window, cx);
        element
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut f32,
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

#[derive(IntoElement)]
struct HorizontalPreview {
    id: String,
    content: gpui::Div,
    track: Hsla,
    thumb: Hsla,
}

impl gpui::RenderOnce for HorizontalPreview {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(gpui::SharedString::from(format!("{}-scroll", self.id)), cx, |_, _| {
                gpui::ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let scroll = handle.clone();
        let click = handle.clone();
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(gpui::SharedString::from(self.id.clone()))
                    .overflow_x_scroll()
                    .track_scroll(&handle)
                    .child(self.content),
            )
            .child(
                div()
                    .id(gpui::SharedString::from(format!("{}-scroll-track", self.id)))
                    .h(px(TRACK))
                    .on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
                        let max = click.max_offset().x;
                        if max > px(0.) {
                            let bounds = click.bounds();
                            let fraction = ((event.position.x - bounds.left()) / bounds.size.width).clamp(0., 1.);
                            click.set_offset(point(-max * fraction, px(0.)));
                            window.refresh();
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let max = scroll.max_offset().x;
                                if max > px(0.) {
                                    let width = bounds.size.width;
                                    let total = width + max;
                                    let thumb_width = (width * (width / total)).max(px(12.)).min(width);
                                    let offset = (width - thumb_width) * (-scroll.offset().x / max);
                                    let origin = point(bounds.left(), bounds.top() + px((TRACK - 4.) / 2.));
                                    window.paint_quad(gpui::fill(
                                        gpui::Bounds::new(origin, gpui::size(width, px(4.))),
                                        self.track,
                                    ));
                                    window.paint_quad(gpui::fill(
                                        gpui::Bounds::new(
                                            point(origin.x + offset, origin.y),
                                            gpui::size(thumb_width, px(4.)),
                                        ),
                                        self.thumb,
                                    ));
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

fn table_rows(mut rows: Vec<Vec<String>>) -> (Vec<Vec<String>>, bool) {
    let transposed = rows.first().is_some_and(|row| row.len() > 4 && row.len() > rows.len());
    if transposed {
        rows = (0..rows[0].len()).map(|column| rows.iter().map(|row| row[column].clone()).collect()).collect();
    }
    (rows, transposed)
}

fn table(rows: Vec<Vec<String>>, theme: &Theme, id: &str, font_scale: f32) -> gpui::Div {
    let (rows, transposed) = table_rows(rows);
    let widths: Vec<_> = (0..rows.first().map_or(0, Vec::len))
        .map(|column| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0) as f32 * 8. + 16.)
        .map(|width| width.clamp(48., 240.) * font_scale)
        .collect();
    let width: f32 = widths.iter().sum();
    let grid =
        div().flex_none().w(px(width)).flex().flex_col().children(rows.into_iter().enumerate().map(|(i, row)| {
            div()
                .flex()
                .border_b_1()
                .border_color(theme.border)
                .when(i == 0 && !transposed, |d| d.font_weight(FontWeight::BOLD).bg(theme.elevated))
                .children(row.into_iter().zip(&widths).enumerate().map(|(column, (cell, width))| {
                    div()
                        .flex_none()
                        .w(px(*width))
                        .px(px(4.))
                        .border_r_1()
                        .border_color(theme.border)
                        .when(transposed && column == 0, |d| d.font_weight(FontWeight::BOLD).bg(theme.elevated))
                        .child(cell)
                }))
        }));
    div().child(HorizontalPreview { id: id.into(), content: grid, track: theme.border, thumb: theme.text })
}

pub fn render(
    viz: Viz,
    theme: &Theme,
    id: String,
    font_scale: f32,
    media: impl FnOnce(bool, String, String, String) -> AnyElement,
) -> AnyElement {
    let draw: Rc<dyn Fn(f32) -> Drawing> = match viz {
        Viz::Media { video, path, caption } => return framed(media(video, path, caption, id)),
        Viz::Table(rows) => return framed(table(rows, theme, &id, font_scale)),
        Viz::Bar(rows) => Rc::new(move |room| viz_draw::bars(&rows, room)),
        Viz::Pie(rows) => Rc::new(move |room| viz_draw::shares(&rows, room)),
        Viz::Line(rows) => Rc::new(move |room| viz_draw::lines(&rows, room)),
        Viz::Graph(nodes, edges) => Rc::new(move |room| viz_graph::graph(&nodes, &edges, room)),
        Viz::Sequence(nodes, edges) => Rc::new(move |room| viz_draw::sequence(&nodes, &edges, room)),
        Viz::Ui(width, _, shapes) => Rc::new(move |room| viz_draw::pixels(width, &shapes, room)),
        Viz::Sketch(rows) => Rc::new(move |room| viz_draw::sketch(&rows, room)),
    };
    framed(Preview { id, inks: Rc::new(Inks::new(theme)), draw })
}

fn framed(body: impl IntoElement) -> AnyElement {
    div().py(px(4.)).min_w_0().w_full().child(body).into_any_element()
}

#[cfg(test)]
mod tests {
    #[test]
    fn wide_table_keeps_first_and_last_values_visible_in_rows() {
        let crate::viz::Viz::Table(rows) = crate::viz::parse(
            "table\n|X|A|B|C|D|E|F|G|H|\n|Jan|1|2|3|4|5|6|7|8|\n|Feb|4|1|5|3|6|2|8|7|\n|Mar|2|3|4|5|6|7|8|9|",
        )
        .unwrap() else {
            panic!("expected table")
        };
        let (compact, transposed) = super::table_rows(rows);
        assert!(transposed);
        assert_eq!(compact.len(), 9);
        assert_eq!(compact[0], ["X", "Jan", "Feb", "Mar"]);
        assert_eq!(compact[1], ["A", "1", "4", "2"]);
        assert_eq!(compact[8], ["H", "8", "7", "9"]);
    }
}
