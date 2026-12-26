use gpui::{
    App, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, IntoElement, LayoutId, LongPressEvent, PaintQuad, Pixels, Point, Size, Style, TextRun,
    TouchDragEvent, TouchPhase, UnderlineStyle, Window, fill, point, px, relative, size,
};
use nucli_core::text_lines::{TextLines, scrolled};
use nucli_core::theme::Theme;

use crate::field::{Field, ROWS, Told, available, shown};
use crate::ui;

const CARET: f32 = 2.0;
const GRIP: f32 = 9.0;

pub struct FieldText {
    pub field: Entity<Field>,
}

pub struct Prepaint {
    lines: TextLines,
    scroll: Point<Pixels>,
    selection: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    grips: Vec<PaintQuad>,
    hitbox: Hitbox,
}

fn runs(field: &Field, theme: &Theme, window: &Window) -> Vec<TextRun> {
    let run = |len: usize, marked: bool| TextRun {
        len,
        font: window.text_style().font(),
        color: if field.text.is_empty() { theme.faint } else { theme.text },
        background_color: None,
        underline: marked.then_some(UnderlineStyle { color: Some(theme.text), thickness: px(1.0), wavy: false }),
        strikethrough: None,
    };
    if field.text.is_empty() {
        return vec![run(field.placeholder.len(), false)];
    }
    let marked = field.marked.clone().unwrap_or(0..0);
    let parts = [(marked.start, false), (marked.len(), true), (field.text.len() - marked.end, false)];
    parts.into_iter().filter(|(len, _)| *len > 0).map(|(len, marked)| run(len, marked)).collect()
}

fn font_size(window: &Window) -> Pixels {
    window.text_style().font_size.to_pixels(window.rem_size())
}

impl IntoElement for FieldText {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for FieldText {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let line_height = window.line_height();
        if !self.field.read(cx).wrap {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        }
        let theme = ui::theme(window, cx);
        let (text, size) = (shown(&self.field, cx), font_size(window));
        let runs = runs(self.field.read(cx), &theme, window);
        let most = if self.field.read(cx).fixed { usize::MAX } else { ROWS };
        let layout = window.request_measured_layout(style, move |known, space, window, _| {
            let width = available(known.width, space.width);
            let rows = TextLines::shape(text.clone(), &runs, size, width, line_height, window).rows();
            Size { width: width.unwrap_or_default(), height: line_height * rows.clamp(1, most) }
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let theme = ui::theme(window, cx);
        let text = shown(&self.field, cx);
        let field = self.field.read(cx);
        let (width, height) = (bounds.size.width, bounds.size.height);
        let line_height = window.line_height();
        let runs = runs(field, &theme, window);
        let lines = TextLines::shape(text, &runs, font_size(window), field.wrap.then_some(width), line_height, window);
        let at = if field.text.is_empty() { Point::default() } else { lines.position(field.cursor()) };
        let reveal = field.reveal || field.bounds.is_none_or(|old| old.size != bounds.size);
        let mut scroll = Point::default();
        if field.wrap {
            let caret = reveal.then(|| at.y..at.y + line_height);
            scroll.y = scrolled(field.scroll.y, height, lines.height(), caret);
        } else if !field.text.is_empty() {
            let caret = reveal.then(|| at.x..at.x + px(CARET));
            scroll.x = scrolled(field.scroll.x, width, lines.width() + px(CARET), caret);
        }
        let origin = bounds.origin - scroll;
        let hitbox = window.insert_hitbox(bounds.dilate(px(GRIP + 4.0)), HitboxBehavior::Normal);
        if field.selected.is_empty() {
            let caret = fill(Bounds::new(origin + at, size(px(CARET), line_height)), theme.accent);
            return Prepaint { lines, scroll, selection: Vec::new(), caret: Some(caret), grips: Vec::new(), hitbox };
        }
        let quads = lines.quads(&field.selected, width).into_iter();
        let selection = quads.map(|quad| fill(Bounds::new(origin + quad.origin, quad.size), theme.selection)).collect();
        let grips =
            [(field.selected.start, true), (field.selected.end, false)].into_iter().flat_map(|(offset, first)| {
                let at = origin + lines.position(offset);
                let inside = at.y >= bounds.top() - px(1.0) && at.y + line_height <= bounds.bottom() + px(1.0);
                let inside = inside && at.x >= bounds.left() - px(1.0) && at.x <= bounds.right() + px(1.0);
                let square = point(at.x - px(GRIP / 2.0), if first { at.y - px(GRIP) } else { at.y + line_height });
                let bar = Bounds::new(at - point(px(CARET / 2.0), px(0.0)), size(px(CARET), line_height));
                let quads = [bar, Bounds::new(square, size(px(GRIP), px(GRIP)))];
                inside.then(|| quads.map(|quad| fill(quad, theme.accent))).into_iter().flatten()
            });
        let grips = grips.collect();
        Prepaint { lines, scroll, selection, caret: None, grips, hitbox }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        let focused = focus.is_focused(window);
        let fixed = self.field.read(cx).fixed;
        if !fixed {
            window.handle_input(&focus, ElementInputHandler::new(bounds, self.field.clone()), cx);
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if focused {
                prepaint.selection.drain(..).for_each(|quad| window.paint_quad(quad));
            }
            prepaint.lines.paint(bounds.origin - prepaint.scroll, window, cx);
            if let Some(caret) = prepaint.caret.take().filter(|_| focused && !fixed) {
                window.paint_quad(caret);
            }
        });
        if focused {
            prepaint.grips.drain(..).for_each(|quad| window.paint_quad(quad));
        }
        self.touches(&prepaint.hitbox, window);
        let lines =
            std::mem::replace(&mut prepaint.lines, TextLines::shape("".into(), &[], px(1.0), None, px(1.0), window));
        let tell = self.field.update(cx, |field, _| {
            field.scroll = prepaint.scroll;
            field.reveal = false;
            field.lines = Some(lines);
            field.bounds = Some(bounds);
            std::mem::replace(&mut field.tell, Told::Nothing)
        });
        match tell {
            Told::Nothing => {}
            Told::Selection => window.notify_text_selection_changed(&focus),
            Told::Text => window.notify_text_input_changed(&focus),
        }
    }
}

impl FieldText {
    fn touches(&self, hitbox: &Hitbox, window: &mut Window) {
        let (field, over) = (self.field.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
            let started = event.phase == TouchPhase::Started;
            let over = started && over.is_hovered_at(event.start_position, window) && !window.default_prevented();
            if phase.bubble() && (over || !started && field.read(cx).grabbed()) {
                window.prevent_default();
                cx.stop_propagation();
                let at = if started { event.start_position } else { event.position };
                field.update(cx, |field, cx| field.held(event.phase, at, window, cx));
            }
        });
        let (field, over) = (self.field.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
            let started = event.phase == TouchPhase::Started;
            let over = started
                && over.is_hovered_at(event.start_position, window)
                && !window.default_prevented()
                && field.read(cx).reaches(event.start_position, window);
            if phase.bubble() && (over || !started && field.read(cx).grabbed()) {
                window.prevent_default();
                cx.stop_propagation();
                let at = if started { event.start_position } else { event.position };
                field.update(cx, |field, cx| field.slid(event.phase, at, cx));
            }
        });
    }
}
