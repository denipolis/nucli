use crate::theme::Theme;
use crate::viz::{Edge, Shape, Viz};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, FontWeight, Hsla, IntoElement, ParentElement, PathBuilder, Styled, canvas, div, point, px, relative,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};

fn stroke(window: &mut gpui::Window, points: &[(f32, f32)], color: Hsla, origin: gpui::Point<gpui::Pixels>) {
    let mut path = PathBuilder::stroke(px(1.5));
    for (i, &(x, y)) in points.iter().enumerate() {
        let p = point(origin.x + px(x), origin.y + px(y));
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn arrow(window: &mut gpui::Window, a: (f32, f32), b: (f32, f32), color: Hsla, origin: gpui::Point<gpui::Pixels>) {
    stroke(window, &[a, b], color, origin);
    let angle = (b.1 - a.1).atan2(b.0 - a.0);
    stroke(
        window,
        &[
            (b.0 - 7.0 * (angle - 0.5).cos(), b.1 - 7.0 * (angle - 0.5).sin()),
            b,
            (b.0 - 7.0 * (angle + 0.5).cos(), b.1 - 7.0 * (angle + 0.5).sin()),
        ],
        color,
        origin,
    );
}

fn palette(theme: &Theme) -> [Hsla; 8] {
    [
        theme.blue,
        theme.green,
        theme.orange,
        theme.cyan,
        theme.red,
        theme.yellow,
        theme.blue.blend(theme.red.opacity(0.5)),
        theme.green.blend(theme.yellow.opacity(0.5)),
    ]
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
        let track_height = if cfg!(target_os = "ios") { 24. } else { 8. };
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
                    .h(px(track_height))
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
                                    let origin = point(bounds.left(), bounds.top() + px((track_height - 4.) / 2.));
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

fn graph(
    nodes: Vec<(String, String)>,
    edges: Vec<Edge>,
    sequence: bool,
    theme: &Theme,
    id: &str,
    font_scale: f32,
) -> gpui::Div {
    let complex = !sequence
        && (nodes.len() > 8
            || (nodes.len() > 5 && edges.len() > nodes.len() + 2)
            || edges.len() > 12
            || edges
                .iter()
                .any(|edge| edges.iter().filter(|other| other.from == edge.from && other.to == edge.to).count() > 3));
    if complex {
        let isolated: Vec<_> = nodes
            .iter()
            .filter(|(key, _)| !edges.iter().any(|edge| &edge.from == key || &edge.to == key))
            .map(|(key, label)| format!("{key}: {label}"))
            .collect();
        return div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(edges.into_iter().enumerate().map(|(i, edge)| {
                let from = nodes.iter().find(|(key, _)| key == &edge.from).map_or(&edge.from, |(_, label)| label);
                let to = nodes.iter().find(|(key, _)| key == &edge.to).map_or(&edge.to, |(_, label)| label);
                div()
                    .flex()
                    .flex_col()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(format!("{}.", i + 1))
                            .child(
                                div()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.elevated)
                                    .px(px(4.))
                                    .child(edge.from.clone()),
                            )
                            .child(div().text_color(theme.accent).child("→"))
                            .child(
                                div()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.elevated)
                                    .px(px(4.))
                                    .child(edge.to.clone()),
                            ),
                    )
                    .when(from != &edge.from || to != &edge.to, |d| d.child(format!("{from} → {to}")))
                    .when(!edge.label.is_empty(), |d| d.child(div().pl(px(16.)).child(edge.label)))
            }))
            .children(isolated.into_iter().map(|label| div().child(label)));
    }
    let count = nodes.len();
    let color = theme.accent;
    let border = theme.muted;
    let width = if sequence { (count as f32 * 84. + 36.).max(248.) } else { (count as f32 * 75.).max(290.) };
    let height = if sequence { 50. + edges.len() as f32 * 38. } else { (width - 60.).max(230.) };
    let position = |i: usize| {
        if sequence {
            (60. + i as f32 * 84., 18.)
        } else {
            let angle = i as f32 * std::f32::consts::TAU / count.max(1) as f32 - std::f32::consts::FRAC_PI_2;
            let radius = width / 2. - 68.;
            (width / 2. + radius * angle.cos(), height / 2. + (height / 2. - 55.) * angle.sin())
        }
    };
    let positions: Vec<_> = (0..count).map(position).collect();
    let links: Vec<_> = edges
        .iter()
        .map(|edge| {
            (
                nodes.iter().position(|(id, _)| id == &edge.from).unwrap_or(0),
                nodes.iter().position(|(id, _)| id == &edge.to).unwrap_or(0),
            )
        })
        .collect();
    let mut diagram = div()
        .relative()
        .flex_none()
        .w_full()
        .max_w(px(width * font_scale))
        .min_w(px(width * 0.82 * font_scale))
        .aspect_ratio(width / height)
        .text_size(px(11. * font_scale));
    let points = positions.clone();
    let captions: Vec<_> = nodes
        .iter()
        .enumerate()
        .map(|(i, (_, label))| {
            if label.chars().count() <= 9
                && (sequence || links.iter().filter(|&&(from, to)| from == i && to == i).count() < 2)
            {
                label.clone()
            } else {
                format!("#{}", i + 1)
            }
        })
        .collect();
    let half_widths: Vec<_> = captions
        .iter()
        .map(|label| {
            let count = label.chars().count() as f32;
            if sequence { (count * 3.8 + 5.).max(15.) } else { (count * 5. + 8.).max(15.) }
        })
        .collect();
    let mut routes = Vec::new();
    let mut markers = Vec::new();
    for (i, &(from, to)) in links.iter().enumerate() {
        let mut a = points[from];
        let mut b = points[to];
        if sequence {
            a.1 = 36. + i as f32 * 38.;
            b.1 = a.1;
            markers.push((4., a.1 - 9.));
            routes.push(if from == to {
                vec![a, (a.0 + 25., a.1), (a.0 + 25., a.1 + 17.), (a.0, a.1 + 17.)]
            } else {
                vec![a, b]
            });
        } else if from == to {
            let lane = links[..i].iter().filter(|&&link| link == (from, to)).count() as f32;
            let x = a.0;
            let y = a.1;
            let side = if x < width / 2. { -1. } else { 1. };
            let outer = x + side * (half_widths[from] + 12. + lane * 17.);
            let top = y - 22. - lane * 8.;
            let bottom = y + 22. + lane * 8.;
            let port = x + side * half_widths[from];
            routes.push(vec![(port, y - 6. - lane), (outer, top), (outer, bottom), (port, y + 6. + lane)]);
            markers.push((outer - 8., (top + bottom) / 2. - 10.));
        } else {
            let dx = b.0 - a.0;
            let dy = b.1 - a.1;
            let distance = dx.hypot(dy);
            let same = links[..i].iter().filter(|&&link| link == (from, to)).count();
            let multiple = links.iter().filter(|&&link| link == (from, to) || link == (to, from)).count() > 1;
            let shift = if multiple { 14. + same as f32 * 16. } else { 0. };
            let normal = (-dy / distance, dx / distance);
            let middle = ((a.0 + b.0) / 2. + normal.0 * shift, (a.1 + b.1) / 2. + normal.1 * shift);
            let clip = |p: (f32, f32), other: (f32, f32), half: f32| {
                let delta = (other.0 - p.0, other.1 - p.1);
                if delta.0.abs() / half > delta.1.abs() / 10. {
                    (p.0 + delta.0.signum() * half, p.1 + (normal.1 * shift * 0.5).clamp(-8., 8.))
                } else {
                    (p.0 + (normal.0 * shift * 0.85).clamp(-half + 3., half - 3.), p.1 + delta.1.signum() * 10.)
                }
            };
            let source = a;
            a = clip(source, b, half_widths[from]);
            b = clip(b, source, half_widths[to]);
            routes.push(vec![a, middle, b]);
            markers.push((middle.0 - 8., middle.1 - 9.));
        }
    }
    if !sequence {
        let mut occupied: Vec<(f32, f32)> = Vec::new();
        for (index, (marker, route)) in markers.iter_mut().zip(&routes).enumerate() {
            let clear = |(x, y): (f32, f32)| {
                x >= 0.
                    && y >= 0.
                    && x + 20. <= width
                    && y + 20. <= height
                    && occupied
                        .iter()
                        .all(|&(other_x, other_y)| (x - other_x).abs() >= 20. || (y - other_y).abs() >= 20.)
                    && routes.iter().enumerate().filter(|(other, _)| *other != index).all(|(_, other)| {
                        other.windows(2).all(|segment| {
                            let (ax, ay) = segment[0];
                            let (bx, by) = segment[1];
                            let dx = bx - ax;
                            let dy = by - ay;
                            let t = (((x + 8. - ax) * dx + (y + 9. - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                            (x + 8. - ax - t * dx).hypot(y + 9. - ay - t * dy) >= 10.
                        })
                    })
                    && positions.iter().zip(&half_widths).all(|(&(node_x, node_y), half)| {
                        (x + 8. - node_x).abs() >= half + 12. || (y + 9. - node_y).abs() >= 22.
                    })
            };
            if !clear(*marker) {
                for candidate in route.windows(2).flat_map(|segment| {
                    [0.5, 0.3, 0.7, 0.2, 0.8].map(|t| {
                        (
                            segment[0].0 + (segment[1].0 - segment[0].0) * t - 8.,
                            segment[0].1 + (segment[1].1 - segment[0].1) * t - 9.,
                        )
                    })
                }) {
                    if clear(candidate) {
                        *marker = candidate;
                        break;
                    }
                }
            }
            occupied.push(*marker);
        }
    }
    diagram = diagram.child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let scale: f32 = f32::from(bounds.size.width) / width;
                let scaled = |(x, y): (f32, f32)| (x * scale, y * scale);
                if sequence {
                    for &(x, y) in &points {
                        stroke(window, &[scaled((x, y)), scaled((x, height))], border, bounds.origin);
                    }
                }
                for route in &routes {
                    let end = route.len() - 1;
                    stroke(window, &route[..end].iter().copied().map(scaled).collect::<Vec<_>>(), color, bounds.origin);
                    arrow(window, scaled(route[end - 1]), scaled(route[end]), color, bounds.origin);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    );
    for (i, &(x, y)) in positions.iter().enumerate() {
        diagram = diagram.child(
            div()
                .absolute()
                .left(relative((x - half_widths[i]) / width))
                .top(relative((y - 10.) / height))
                .w(relative(half_widths[i] * 2. / width))
                .h(relative(20. / height))
                .flex()
                .justify_center()
                .items_center()
                .bg(theme.elevated)
                .border_1()
                .border_color(border)
                .child(captions[i].clone()),
        );
    }
    for (i, (x, y)) in markers.into_iter().enumerate() {
        diagram = diagram.child(
            div()
                .absolute()
                .left(relative(x / width))
                .top(relative(y / height))
                .bg(theme.background)
                .text_color(theme.text)
                .px(px(2.))
                .child((i + 1).to_string()),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(HorizontalPreview { id: id.into(), content: diagram, track: theme.border, thumb: theme.text })
        .children(
            nodes.into_iter().enumerate().map(|(i, (key, label))| div().child(format!("#{}  {key}: {label}", i + 1))),
        )
        .children(
            edges.into_iter().enumerate().map(|(i, edge)| {
                div().min_w_0().child(format!("{}  {} → {}  {}", i + 1, edge.from, edge.to, edge.label))
            }),
        )
}

pub fn render(
    viz: Viz,
    theme: &Theme,
    id: String,
    font_scale: f32,
    media: impl FnOnce(bool, String, String, String) -> AnyElement,
) -> AnyElement {
    let body = match viz {
        Viz::Media { video, path, caption } => div().child(media(video, path, caption, id.clone())),
        Viz::Table(rows) => table(rows, theme, &id, font_scale),
        Viz::Bar(rows) => {
            let min = rows.iter().map(|r| r.2).fold(0., f64::min);
            let max = rows.iter().map(|r| r.2).fold(0., f64::max);
            let scale = min.abs().max(max.abs()).max(f64::MIN_POSITIVE);
            let span = max / scale - min / scale;
            let zero = if span == 0. { 0. } else { -min / scale / span };
            div().flex().flex_col().gap(px(4.)).when(rows.is_empty(), |d| d.child("No values")).children(
                rows.into_iter().map(|(label, raw, value)| {
                    let fraction = if span == 0. { 0. } else { value / scale / span };
                    div().flex().flex_col().child(format!("{label}: {raw}")).child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(14.))
                            .bg(theme.elevated)
                            .child(
                                div()
                                    .absolute()
                                    .left(relative((zero + fraction.min(0.)) as f32))
                                    .w(relative(fraction.abs() as f32))
                                    .h_full()
                                    .bg(if value < 0. { theme.red } else { theme.accent }),
                            )
                            .child(div().absolute().left(relative(zero as f32)).w(px(1.)).h_full().bg(theme.text)),
                    )
                }),
            )
        }
        Viz::Pie(rows) => {
            let colors = palette(theme);
            let scale = rows.iter().map(|r| r.2).fold(0., f64::max);
            let sum: f64 = if scale > 0. { rows.iter().map(|r| r.2 / scale).sum() } else { 0. };
            let fractions: Vec<_> = rows.iter().map(|r| if sum > 0. { r.2 / scale / sum } else { 0. }).collect();
            let bg = theme.elevated;
            let separator = theme.background;
            let mut start = -std::f64::consts::FRAC_PI_2;
            let markers: Vec<_> = fractions
                .iter()
                .enumerate()
                .filter_map(|(i, f)| {
                    let sweep = f * std::f64::consts::TAU;
                    let angle = start + sweep / 2.;
                    start += sweep;
                    let radius = if *f < 0.065 { 93. } else { 55. };
                    (*f > 0. && (*f >= 0.025 || fractions.len() <= 8))
                        .then(|| (i + 1, 104. + radius * angle.cos() as f32, 104. + radius * angle.sin() as f32))
                })
                .collect();
            div()
                .flex()
                .flex_col()
                .child(
                    div().flex().justify_center().child(
                        div()
                            .relative()
                            .w(px(208.))
                            .h(px(208.))
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        let width: f32 = bounds.size.width.into();
                                        let radius = (width / 2. - 4.).clamp(0., 80.);
                                        let center = (width / 2., 104.);
                                        let mut start = -std::f64::consts::FRAC_PI_2;
                                        let values = if sum == 0. { vec![1.] } else { fractions.clone() };
                                        for (i, f) in values.into_iter().enumerate() {
                                            if f == 0. {
                                                continue;
                                            }
                                            let sweep = f * std::f64::consts::TAU;
                                            let steps = (sweep * 32.).ceil() as usize;
                                            let mut path = PathBuilder::fill();
                                            let p = |x, y| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                                            path.move_to(p(center.0, center.1));
                                            for step in 0..=steps {
                                                let angle = start + sweep * step as f64 / steps as f64;
                                                path.line_to(p(
                                                    center.0 + radius * angle.cos() as f32,
                                                    center.1 + radius * angle.sin() as f32,
                                                ));
                                            }
                                            path.close();
                                            if let Ok(path) = path.build() {
                                                window.paint_path(
                                                    path,
                                                    if sum == 0. { bg } else { colors[i % colors.len()] },
                                                );
                                            }
                                            if sum > 0. {
                                                stroke(
                                                    window,
                                                    &[
                                                        center,
                                                        (
                                                            center.0 + radius * start.cos() as f32,
                                                            center.1 + radius * start.sin() as f32,
                                                        ),
                                                    ],
                                                    separator,
                                                    bounds.origin,
                                                );
                                            }
                                            if sum > 0. && f < 0.065 {
                                                let angle = start + sweep / 2.;
                                                let (x, y) = (angle.cos() as f32, angle.sin() as f32);
                                                stroke(
                                                    window,
                                                    &[
                                                        (center.0 + x * 78., center.1 + y * 78.),
                                                        (center.0 + x * 90., center.1 + y * 90.),
                                                    ],
                                                    separator,
                                                    bounds.origin,
                                                );
                                            }
                                            start += sweep;
                                        }
                                    },
                                )
                                .size_full(),
                            )
                            .children(markers.into_iter().map(|(i, x, y)| {
                                div()
                                    .absolute()
                                    .left(px(x - 9.))
                                    .top(px(y - 9.))
                                    .bg(theme.background)
                                    .text_color(theme.text)
                                    .px(px(2.))
                                    .child(i.to_string())
                            })),
                    ),
                )
                .when(sum == 0., |d| d.child("Total is zero"))
                .when(sum > 0., |d| d.child("Clockwise from top"))
                .children(rows.into_iter().enumerate().map(|(i, (label, raw, _))| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().w(px(10.)).h(px(10.)).bg(colors[i % colors.len()]))
                        .child(format!("{}. {label}: {raw}", i + 1))
                }))
        }
        Viz::Line(rows) => {
            let colors = palette(theme);
            let values: Vec<Vec<f64>> =
                rows.iter().skip(1).map(|r| r[1..].iter().map(|v| v.trim().parse().unwrap_or(0.)).collect()).collect();
            let min = values.iter().flatten().copied().fold(0., f64::min);
            let max = values.iter().flatten().copied().fold(0., f64::max);
            let scale = min.abs().max(max.abs()).max(f64::MIN_POSITIVE);
            let span = max / scale - min / scale;
            let border = theme.border;
            let series = rows[0].len() - 1;
            let x_labels: Vec<_> = rows.iter().skip(1).map(|row| row[0].clone()).collect();
            let axis_label = |value: f64| {
                if value != 0. && !(0.0001..1000000000.).contains(&value.abs()) {
                    format!("{value:e}")
                } else {
                    value.to_string()
                }
            };
            div()
                .flex()
                .flex_col()
                .child(axis_label(max))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let w: f32 = bounds.size.width.into();
                            let y = |v: f64| {
                                if span == 0. {
                                    80.
                                } else {
                                    4. + 152. * (1. - (v / scale - min / scale) / span) as f32
                                }
                            };
                            stroke(window, &[(0., y(0.)), (w, y(0.))], border, bounds.origin);
                            for i in 0..series {
                                let points: Vec<_> = values
                                    .iter()
                                    .enumerate()
                                    .map(|(j, row)| {
                                        (
                                            4. + (w - 8.).max(0.) * j as f32
                                                / values.len().saturating_sub(1).max(1) as f32,
                                            y(row[i]),
                                        )
                                    })
                                    .collect();
                                if i == 0 {
                                    stroke(window, &points, colors[0], bounds.origin);
                                }
                                for segment in points.windows(2).filter(|_| i != 0) {
                                    let (a, b) = (segment[0], segment[1]);
                                    let length = (b.0 - a.0).hypot(b.1 - a.1);
                                    let dash = 3. + i as f32 * 2.;
                                    let gap = if i == 0 { 0. } else { 4. };
                                    let mut offset = 0.;
                                    while offset < length {
                                        let at = |distance: f32| {
                                            let t = distance.min(length) / length;
                                            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
                                        };
                                        stroke(
                                            window,
                                            &[at(offset), at(offset + dash)],
                                            colors[i % colors.len()],
                                            bounds.origin,
                                        );
                                        offset += dash + gap;
                                    }
                                }
                                for (x, y) in points {
                                    stroke(
                                        window,
                                        &[(x - 2., y), (x + 2., y)],
                                        colors[i % colors.len()],
                                        bounds.origin,
                                    );
                                }
                            }
                        },
                    )
                    .w_full()
                    .h(px(162.)),
                )
                .child(axis_label(min))
                .when(min < 0. && max > 0., |d| d.child("Horizontal baseline: 0"))
                .when(x_labels.is_empty(), |d| d.child("No values"))
                .when(x_labels.len() > 1, |d| {
                    d.child(div().flex().justify_between().children(if x_labels.len() <= 3 {
                        x_labels.clone()
                    } else {
                        vec![x_labels[0].clone(), x_labels[x_labels.len() - 1].clone()]
                    }))
                })
                .when(x_labels.len() == 1, |d| d.child(x_labels[0].clone()))
                .children(rows[0][1..].iter().enumerate().map(|(i, label)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().flex_none().w(px(64.)).h(px(12.)).child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        let dash = 3. + i as f32 * 2.;
                                        let gap = if i == 0 { 0. } else { 4. };
                                        let mut x = 0.;
                                        while x < 64. {
                                            stroke(
                                                window,
                                                &[(x, 6.), ((x + dash).min(64.), 6.)],
                                                colors[i % colors.len()],
                                                bounds.origin,
                                            );
                                            x += dash + gap;
                                        }
                                    },
                                )
                                .size_full(),
                            ),
                        )
                        .child(label.clone())
                }))
                .child(table(rows, theme, &id, font_scale))
        }
        Viz::Graph(nodes, links) => graph(nodes, links, false, theme, &id, font_scale),
        Viz::Sequence(nodes, links) => graph(nodes, links, true, theme, &id, font_scale),
        Viz::Ui(w, h, shapes) => {
            let color = theme.text;
            let mut view = div()
                .relative()
                .w_full()
                .max_w(px(w * font_scale))
                .min_w(px(w * 0.8 * font_scale))
                .aspect_ratio(w / h)
                .text_size(px(11. * font_scale))
                .bg(theme.background)
                .overflow_hidden();
            let mut rectangles = Vec::new();
            for shape in shapes {
                view = match shape {
                    Shape::Rect(x, y, rw, rh, style) => {
                        rectangles.push((x, y, rw, rh, style == "accent"));
                        view.child(
                            div()
                                .absolute()
                                .left(relative(x / w))
                                .top(relative(y / h))
                                .w(relative(rw / w))
                                .h(relative(rh / h))
                                .border_1()
                                .border_color(theme.muted)
                                .bg(match style.as_str() {
                                    "accent" => theme.accent,
                                    "surface" => theme.surface,
                                    "muted" => theme.elevated,
                                    _ => theme.background,
                                }),
                        )
                    }
                    Shape::Text(x, y, text) => {
                        let on_accent = rectangles
                            .iter()
                            .rev()
                            .find(|&&(rx, ry, rw, rh, _)| x >= rx && y >= ry && x < rx + rw && y < ry + rh)
                            .is_some_and(|rect| rect.4);
                        view.child(
                            div()
                                .absolute()
                                .left(relative(x / w))
                                .top(relative(y / h))
                                .text_color(if on_accent { theme.on_accent } else { theme.text })
                                .child(text),
                        )
                    }
                    Shape::Line(x, y, x2, y2, head) => view.child(
                        canvas(
                            |_, _, _| {},
                            move |b, _, window, _| {
                                let scale = f32::from(b.size.width) / w;
                                if head {
                                    arrow(window, (x * scale, y * scale), (x2 * scale, y2 * scale), color, b.origin)
                                } else {
                                    stroke(window, &[(x * scale, y * scale), (x2 * scale, y2 * scale)], color, b.origin)
                                }
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
                    Shape::Circle(x, y, r) => view.child(
                        canvas(
                            |_, _, _| {},
                            move |b, _, window, _| {
                                let scale = f32::from(b.size.width) / w;
                                let points: Vec<_> = (0..=64)
                                    .map(|i| {
                                        let a = i as f32 * std::f32::consts::TAU / 64.;
                                        ((x + r * a.cos()) * scale, (y + r * a.sin()) * scale)
                                    })
                                    .collect();
                                stroke(window, &points, color, b.origin);
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    ),
                };
            }
            div().child(HorizontalPreview { id, content: view.flex_none(), track: theme.border, thumb: theme.text })
        }
    };
    div().my(px(4.)).p(px(6.)).min_w_0().w_full().border_1().border_color(theme.border).child(body).into_any_element()
}

#[cfg(test)]
mod tests {
    #[test]
    fn wide_series_table_keeps_first_and_last_values_visible_in_rows() {
        let crate::viz::Viz::Line(rows) = crate::viz::parse(
            "line\n|X|A|B|C|D|E|F|G|H|\n|Jan|1|2|3|4|5|6|7|8|\n|Feb|4|1|5|3|6|2|8|7|\n|Mar|2|3|4|5|6|7|8|9|",
        )
        .unwrap() else {
            panic!("expected line chart")
        };
        let (compact, transposed) = super::table_rows(rows);
        assert!(transposed);
        assert_eq!(compact.len(), 9);
        assert_eq!(compact[0], ["X", "Jan", "Feb", "Mar"]);
        assert_eq!(compact[1], ["A", "1", "4", "2"]);
        assert_eq!(compact[8], ["H", "8", "7", "9"]);
    }
}
