use gpui::{
    App, Bounds, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window, fill, font, point, px, rgb, size,
};

use super::{Area, LINE, Shape, Spot};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub origin: Point<Pixels>,
    pub scale: f32,
    pub from: Spot,
}

impl Place {
    pub fn fit(view: Bounds<Pixels>, frame: Area, most: f32) -> Place {
        let (width, height) = (f32::from(view.size.width), f32::from(view.size.height));
        let scale = (width / frame.size.width).min(height / frame.size.height).min(most).max(0.0001);
        let shown = size(px(frame.size.width * scale), px(frame.size.height * scale));
        Place { origin: view.center() - point(shown.width / 2.0, shown.height / 2.0), scale, from: frame.origin }
    }

    pub fn spot(&self, at: Point<Pixels>) -> Spot {
        let at = at - self.origin;
        point(f32::from(at.x) / self.scale + self.from.x, f32::from(at.y) / self.scale + self.from.y)
    }

    pub fn point(&self, spot: Spot) -> Point<Pixels> {
        self.origin + point(px((spot.x - self.from.x) * self.scale), px((spot.y - self.from.y) * self.scale))
    }

    pub fn area(&self, area: Area) -> Bounds<Pixels> {
        Bounds::from_corners(self.point(area.origin), self.point(area.bottom_right()))
    }
}

pub fn shapes(shapes: &[Shape], place: Place, window: &mut Window, cx: &mut App) {
    for shape in shapes {
        match shape {
            Shape::Fill(area, color) => window.paint_quad(fill(place.area(*area), rgb(*color))),
            Shape::Line(spots, width, color) => {
                let mut path = PathBuilder::stroke(px(width * place.scale));
                for (index, spot) in spots.iter().enumerate() {
                    match index {
                        0 => path.move_to(place.point(*spot)),
                        _ => path.line_to(place.point(*spot)),
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(*color));
                }
            }
            Shape::Triangle(corners, color) => {
                let mut path = PathBuilder::fill();
                path.add_polygon(&corners.map(|corner| place.point(corner)), true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(*color));
                }
            }
            Shape::Text { at, font: height, text, color } => {
                let run = TextRun {
                    len: text.len(),
                    font: font(crate::settings::FONT),
                    color: rgb(*color).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let height = px(height * place.scale);
                let line = window.text_system().shape_line(SharedString::from(text.clone()), height, &[run], None);
                let _ = line.paint(place.point(*at), height * LINE, TextAlign::Left, None, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::bounds;

    use super::*;

    #[test]
    fn a_place_maps_the_screen_to_the_cropped_picture_and_back() {
        let view = bounds(point(px(100.0), px(50.0)), size(px(400.0), px(400.0)));
        let frame = bounds(point(200.0, 100.0), size(800.0, 400.0));
        let place = Place::fit(view, frame, 2.0);
        assert_eq!((place.scale, place.origin), (0.5, point(px(100.0), px(150.0))));
        assert_eq!(place.spot(point(px(300.0), px(250.0))), point(600.0, 300.0));
        assert_eq!(place.point(point(600.0, 300.0)), point(px(300.0), px(250.0)));
        assert_eq!(Place::fit(view, bounds(point(0.0, 0.0), size(20.0, 20.0)), 2.0).scale, 2.0);
    }
}
