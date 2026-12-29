use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, Bounds, ContentMask, Context, CursorStyle, FocusHandle, ImgResourceLoader, InteractiveElement, IntoElement,
    MouseButton, ParentElement, PinchEvent, Pixels, Point, Render, RenderImage, Resource, ScrollDelta, ScrollEvent,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};

use crate::commands::{FontBigger, FontReset, FontSmaller};
use crate::{icons, ui};

const STEP: f32 = 1.25;
const MOST: f32 = 8.0;
const PER_LINE: f32 = 0.06;
const PER_PIXEL: f32 = 0.005;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Zoom {
    scale: Option<f32>,
    offset: Point<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    origin: Point<f32>,
    view: Point<f32>,
    image: Point<f32>,
    density: f32,
}

impl Frame {
    fn fit(&self) -> f32 {
        (self.view.x / self.image.x).min(self.view.y / self.image.y).min(1.0) * self.density
    }

    fn scale(&self, zoom: Zoom) -> f32 {
        zoom.scale.unwrap_or_else(|| self.fit())
    }

    fn shown(&self, scale: f32) -> Point<f32> {
        point(self.image.x * scale / self.density, self.image.y * scale / self.density)
    }

    fn clamp(&self, offset: Point<f32>, scale: f32) -> Point<f32> {
        let shown = self.shown(scale);
        let hidden = point((shown.x - self.view.x).max(0.0) / 2.0, (shown.y - self.view.y).max(0.0) / 2.0);
        point(offset.x.clamp(-hidden.x, hidden.x), offset.y.clamp(-hidden.y, hidden.y))
    }

    fn zoomed(&self, zoom: Zoom, to: f32, at: Option<Point<f32>>) -> Zoom {
        let fit = self.fit();
        let from = self.scale(zoom);
        let to = to.clamp(fit.min(1.0), fit.max(MOST));
        if (to - fit).abs() < 0.001 {
            return Zoom::default();
        }
        let at = at.map_or(point(0.0, 0.0), |at| {
            point(at.x - self.origin.x - self.view.x / 2.0, at.y - self.origin.y - self.view.y / 2.0)
        });
        let ratio = to / from;
        let offset = point(at.x + (zoom.offset.x - at.x) * ratio, at.y + (zoom.offset.y - at.y) * ratio);
        Zoom { scale: Some(to), offset: self.clamp(offset, to) }
    }

    fn toggled(&self, zoom: Zoom, at: Point<f32>) -> Zoom {
        let fit = self.fit();
        match zoom.scale {
            Some(_) => Zoom::default(),
            None => self.zoomed(zoom, if fit < 1.0 { 1.0 } else { fit * 2.0 }, Some(at)),
        }
    }

    fn panned(&self, zoom: Zoom, by: Point<f32>) -> Zoom {
        let offset = point(zoom.offset.x + by.x, zoom.offset.y + by.y);
        Zoom { offset: self.clamp(offset, self.scale(zoom)), ..zoom }
    }
}

pub struct ImageView {
    path: PathBuf,
    bytes: u64,
    focus: FocusHandle,
    zoom: Zoom,
    frame: Rc<Cell<Frame>>,
    drag: Option<Point<f32>>,
    loaded: Option<Arc<RenderImage>>,
}

fn resource(path: &Path) -> Resource {
    Resource::Path(Arc::from(path))
}

pub fn load(path: &Path, window: &mut Window, cx: &mut App) -> Result<Option<Arc<RenderImage>>, ()> {
    match window.use_asset::<ImgResourceLoader>(&resource(path), cx) {
        Some(Ok(data)) if data.frame_count() > 0 => Ok(Some(data)),
        Some(_) => Err(()),
        None => Ok(None),
    }
}

pub fn release(path: &Path, loaded: Option<Arc<RenderImage>>, cx: &mut App) {
    cx.remove_asset::<ImgResourceLoader>(&resource(path));
    if let Some(image) = loaded {
        cx.defer(move |cx| {
            cx.drop_image(image, None);
            cx.refresh_windows();
        });
    }
}

impl ImageView {
    pub fn new(focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view, cx| release(&view.path, view.loaded.take(), cx)).detach();
        ImageView {
            path: PathBuf::new(),
            bytes: 0,
            focus,
            zoom: Zoom::default(),
            frame: Default::default(),
            drag: None,
            loaded: None,
        }
    }

    pub fn show(&mut self, path: &Path, cx: &mut App) {
        if self.path == path {
            return;
        }
        release(&self.path, self.loaded.take(), cx);
        self.path = path.to_path_buf();
        self.bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        self.zoom = Zoom::default();
        self.frame = Default::default();
    }

    fn change(&mut self, next: impl FnOnce(&Frame, Zoom) -> Zoom, cx: &mut Context<Self>) {
        let frame = self.frame.get();
        if frame.density == 0.0 {
            return;
        }
        let zoom = next(&frame, self.zoom);
        if zoom != self.zoom {
            self.zoom = zoom;
            cx.notify();
        }
    }

    fn zoom_by(&mut self, factor: f32, at: Option<Point<f32>>, cx: &mut Context<Self>) {
        self.change(|frame, zoom| frame.zoomed(zoom, frame.scale(zoom) * factor, at), cx);
    }

    fn scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let at = local(event.position);
        let held = event.modifiers.control || event.modifiers.platform;
        match event.delta {
            ScrollDelta::Lines(lines) if event.modifiers.shift => {
                let step = f32::from(window.line_height());
                self.change(|frame, zoom| frame.panned(zoom, point(lines.x * step, lines.y * step)), cx);
            }
            ScrollDelta::Lines(lines) => self.zoom_by((lines.y * PER_LINE).exp(), Some(at), cx),
            ScrollDelta::Pixels(delta) if held => self.zoom_by((f32::from(delta.y) * PER_PIXEL).exp(), Some(at), cx),
            ScrollDelta::Pixels(delta) => self.change(|frame, zoom| frame.panned(zoom, local(delta)), cx),
        }
        cx.stop_propagation();
    }
}

fn local(position: Point<Pixels>) -> Point<f32> {
    point(f32::from(position.x), f32::from(position.y))
}

impl Render for ImageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let loaded = load(&self.path, window, cx);
        let data = loaded.clone().ok().flatten();
        self.loaded.clone_from(&data);
        let natural = data.as_ref().map(|data| data.size(0));
        let pixels = natural.map(|size| format!("{}×{}  ", size.width.0, size.height.0)).unwrap_or_default();
        let details = format!("{pixels}{}", crate::file_view::human_size(self.bytes));
        let frame = self.frame.get();
        let percent = (frame.density > 0.0).then(|| format!("{:.0}%", frame.scale(self.zoom) * 100.0));
        let cursor = if self.drag.is_some() {
            CursorStyle::ClosedHand
        } else if self.zoom.scale.is_some() {
            CursorStyle::OpenHand
        } else {
            CursorStyle::Arrow
        };
        let (dark, light) = if theme.dark {
            (gpui::rgb(0x1A1A1A), gpui::rgb(0x262626))
        } else {
            (gpui::rgb(0xE8E8E8), gpui::rgb(0xFFFFFF))
        };
        let (zoom, shared, view) = (self.zoom, self.frame.clone(), cx.entity());
        let paint = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    window.paint_quad(fill(bounds, dark));
                    let square = 12.0;
                    let columns = (f32::from(bounds.size.width) / square) as usize + 1;
                    let rows = (f32::from(bounds.size.height) / square) as usize + 1;
                    for row in 0..rows {
                        for column in (row % 2..columns).step_by(2) {
                            let origin = bounds.origin + point(px(column as f32 * square), px(row as f32 * square));
                            window.paint_quad(fill(Bounds::new(origin, size(px(square), px(square))), light));
                        }
                    }
                    let Some(data) = data else { return };
                    let natural = data.size(0);
                    let next = Frame {
                        origin: local(bounds.origin),
                        view: point(f32::from(bounds.size.width), f32::from(bounds.size.height)),
                        image: point(natural.width.0 as f32, natural.height.0 as f32),
                        density: window.scale_factor(),
                    };
                    if shared.replace(next) != next {
                        let view = view.clone();
                        cx.defer(move |cx| view.update(cx, |_, cx| cx.notify()));
                    }
                    let scale = next.scale(zoom);
                    let shown = next.shown(scale);
                    let offset = next.clamp(zoom.offset, scale);
                    let middle = bounds.center() + point(px(offset.x), px(offset.y));
                    let image = Bounds::new(
                        middle - point(px(shown.x / 2.0), px(shown.y / 2.0)),
                        size(px(shown.x), px(shown.y)),
                    );
                    let _ = window.paint_image(bounds, image, Default::default(), data, 0, false);
                });
            },
        )
        .size_full();
        let button = |id: &'static str, glyph: String, tip: &'static str| {
            div()
                .id(id)
                .px(px(5.0))
                .hover(|style| style.text_color(theme.accent))
                .tooltip(ui::tooltip(tip))
                .child(glyph)
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &FontBigger, _, cx| view.zoom_by(STEP, None, cx)))
            .on_action(cx.listener(|view, _: &FontSmaller, _, cx| view.zoom_by(1.0 / STEP, None, cx)))
            .on_action(cx.listener(|view, _: &FontReset, _, cx| view.change(|_, _| Zoom::default(), cx)))
            .child(
                div()
                    .id("image-canvas")
                    .flex_1()
                    .min_h_0()
                    .cursor(cursor)
                    .on_scroll(cx.listener(Self::scroll))
                    .on_pinch(cx.listener(|view, event: &PinchEvent, _, cx| {
                        view.zoom_by((1.0 + event.delta).max(0.1), Some(local(event.position)), cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
                            let at = local(event.position);
                            if event.click_count == 2 {
                                view.change(|frame, zoom| frame.toggled(zoom, at), cx);
                            }
                            view.drag = view.zoom.scale.is_some().then_some(at);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                        let Some(from) = view.drag else { return };
                        if event.pressed_button != Some(MouseButton::Left) {
                            view.drag = None;
                            cx.notify();
                            return;
                        }
                        let at = local(event.position);
                        view.drag = Some(at);
                        view.change(|frame, zoom| frame.panned(zoom, point(at.x - from.x, at.y - from.y)), cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.drag = None;
                            cx.notify();
                        }),
                    )
                    .map(|this| match loaded {
                        Err(()) => this.p(px(12.0)).text_color(theme.faint).child("could not display image"),
                        Ok(None) => this.flex().items_center().justify_center().child(ui::loading(
                            "image-loading",
                            "Loading",
                            &theme,
                        )),
                        Ok(Some(_)) => this.child(paint),
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .text_color(theme.muted)
                    .child(div().flex_1().min_w_0().truncate().child(details))
                    .when_some(percent, |this, percent| {
                        this.child(
                            button("image-smaller", icons::REMOVE.into(), "Zoom out")
                                .on_click(cx.listener(|view, _, _, cx| view.zoom_by(1.0 / STEP, None, cx))),
                        )
                        .child(button("image-actual", percent, "Actual size").on_click(
                            cx.listener(|view, _, _, cx| view.change(|frame, zoom| frame.zoomed(zoom, 1.0, None), cx)),
                        ))
                        .child(
                            button("image-bigger", icons::ADD.into(), "Zoom in")
                                .on_click(cx.listener(|view, _, _, cx| view.zoom_by(STEP, None, cx))),
                        )
                        .child(
                            button("image-fit", icons::MAXIMIZE.into(), "Fit")
                                .on_click(cx.listener(|view, _, _, cx| view.change(|_, _| Zoom::default(), cx))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frame {
        Frame { origin: point(100.0, 50.0), view: point(806.0, 495.0), image: point(3224.0, 1980.0), density: 2.0 }
    }

    #[test]
    fn zoom_keeps_the_pointed_pixel_and_stops_at_the_edges() {
        let frame = frame();
        assert_eq!(frame.fit(), 0.5);
        let corner = frame.zoomed(Zoom::default(), 1.0, Some(frame.origin));
        assert_eq!(corner, Zoom { scale: Some(1.0), offset: point(403.0, 247.5) });
        assert_eq!(frame.panned(corner, point(50.0, -1000.0)).offset, point(403.0, -247.5));
        assert_eq!(frame.zoomed(corner, 0.1, None), Zoom::default());
        assert_eq!(frame.zoomed(corner, 100.0, None).scale, Some(MOST));
        assert_eq!(frame.toggled(corner, frame.origin), Zoom::default());
    }
}
