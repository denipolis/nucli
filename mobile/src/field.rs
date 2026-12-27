use std::ops::Range;

use gpui::prelude::FluentBuilder;
use gpui::{
    Anchor, AnyElement, App, Autocapitalize, AvailableSpace, Bounds, ClickEvent, ClipboardItem, Context, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, Point, Render, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    TextInputAction, TextInputConfiguration, TouchPhase, UTF16Selection, Window, anchored, deferred, div, point, px,
};
use nucli_core::text_lines::{TextLines, from_utf16, scrolled, to_utf16, word_at, word_end, word_start};
use nucli_core::theme::Theme;

use crate::field_text::FieldText;
use crate::{haptic, ui};

pub const ROWS: usize = 6;
const REACH: f32 = 22.0;

pub enum FieldEvent {
    Submit,
}

enum Grab {
    Caret,
    From(Range<usize>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Told {
    Nothing,
    Selection,
    Text,
}

pub struct Field {
    pub text: String,
    pub placeholder: &'static str,
    capitalize: Autocapitalize,
    action: TextInputAction,
    pub focus: FocusHandle,
    pub selected: Range<usize>,
    reversed: bool,
    pub marked: Option<Range<usize>>,
    pub wrap: bool,
    pub fixed: bool,
    pub lines: Option<TextLines>,
    pub bounds: Option<Bounds<Pixels>>,
    pub scroll: Point<Pixels>,
    pub reveal: bool,
    pub tell: Told,
    grab: Option<(Grab, Point<Pixels>)>,
    menu: bool,
    ready: bool,
}

impl EventEmitter<FieldEvent> for Field {}

impl Field {
    pub fn new(
        placeholder: &'static str,
        capitalize: Autocapitalize,
        action: TextInputAction,
        cx: &mut Context<Self>,
    ) -> Field {
        Field {
            text: String::new(),
            placeholder,
            capitalize,
            action,
            focus: cx.focus_handle().tab_stop(true),
            selected: 0..0,
            reversed: false,
            marked: None,
            wrap: false,
            fixed: false,
            lines: None,
            bounds: None,
            scroll: Point::default(),
            reveal: true,
            tell: Told::Nothing,
            grab: None,
            menu: false,
            ready: false,
        }
    }

    pub fn set(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        self.selected = self.text.len()..self.text.len();
        self.reversed = false;
        self.marked = None;
        self.menu = false;
        self.reveal = true;
        self.tell = Told::Text;
        cx.notify();
    }

    pub fn value(&self) -> String {
        self.text.clone()
    }

    pub fn cursor(&self) -> usize {
        if self.reversed { self.selected.start } else { self.selected.end }
    }

    fn select(&mut self, range: Range<usize>, reversed: bool, cx: &mut Context<Self>) {
        self.selected = range;
        self.reversed = reversed;
        self.marked = None;
        self.reveal = true;
        self.tell = self.tell.max(Told::Selection);
        cx.notify();
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.select(offset..offset, false, cx);
    }

    fn extend(&mut self, offset: usize, cx: &mut Context<Self>) {
        let anchor = if self.reversed { self.selected.end } else { self.selected.start };
        self.select(anchor.min(offset)..anchor.max(offset), offset < anchor, cx);
    }

    fn insert(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.fixed {
            return;
        }
        let text = if self.wrap { text.to_string() } else { text.replace('\n', " ") };
        self.text.replace_range(range.clone(), &text);
        let end = range.start + text.len();
        self.selected = end..end;
        self.reversed = false;
        self.marked = None;
        self.menu = false;
        self.reveal = true;
        cx.notify();
    }

    fn change(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.insert(range, text, cx);
        self.tell = Told::Text;
    }

    fn copy(&self, cx: &mut App) {
        if !self.selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
        }
    }

    fn paste_text(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.change(self.selected.clone(), &text, cx);
        }
    }

    fn index_at(&self, position: Point<Pixels>) -> Option<usize> {
        let (lines, bounds) = (self.lines.as_ref()?, self.bounds?);
        Some(if self.text.is_empty() { 0 } else { lines.index_at(position - bounds.origin + self.scroll) })
    }

    pub fn point_of(&self, offset: usize) -> Option<Point<Pixels>> {
        let (lines, bounds) = (self.lines.as_ref()?, self.bounds?);
        let at = if self.text.is_empty() { Point::default() } else { lines.position(offset) };
        Some(bounds.origin + at - self.scroll)
    }

    fn type_here(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.fixed {
            true => window.focus(&self.focus, cx),
            false => ui::type_into(&self.focus, window, cx),
        }
    }

    fn tapped(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.type_here(window, cx);
        let ClickEvent::Mouse(click) = event else { return };
        let Some(index) = self.index_at(click.up.position) else { return };
        match event.click_count() {
            0 | 1 => {
                let on_text = !self.selected.is_empty() && self.selected.contains(&index);
                let on_caret = self.selected.is_empty() && self.selected.start == index;
                self.menu = self.ready && !self.menu && (on_text || on_caret);
                if !on_text {
                    self.move_to(index, cx);
                }
            }
            2 => {
                self.select(word_at(&self.text, index), false, cx);
                self.menu = true;
            }
            _ => {
                self.select(0..self.text.len(), false, cx);
                self.menu = true;
            }
        }
        cx.notify();
    }

    pub fn held(&mut self, phase: TouchPhase, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        match phase {
            TouchPhase::Started => {
                self.type_here(window, cx);
                let Some(index) = self.index_at(position) else { return };
                let word = word_at(&self.text, index);
                haptic::select();
                self.menu = false;
                self.select(word.clone(), false, cx);
                self.grab = Some((Grab::From(word), Point::default()));
            }
            TouchPhase::Moved => self.dragged(position, cx),
            _ => self.released(cx),
        }
    }

    pub fn reaches(&self, position: Point<Pixels>, window: &Window) -> bool {
        self.focus.is_focused(window) && self.grip(position).is_some()
    }

    fn grip(&self, position: Point<Pixels>) -> Option<(Grab, Point<Pixels>)> {
        let half = point(px(0.0), self.lines.as_ref()?.line_height / 2.0);
        let near = |offset: usize| {
            let away = position - self.point_of(offset)? - half;
            (f32::from(away.x).abs() < REACH && f32::from(away.y).abs() < REACH + f32::from(half.y)).then_some(away)
        };
        let Range { start, end } = self.selected;
        if start == end {
            return near(start).map(|away| (Grab::Caret, away));
        }
        let (first, last) = (near(start), near(end));
        let closer = |a: Point<Pixels>, b: Point<Pixels>| a.magnitude() < b.magnitude();
        match (first, last) {
            (Some(first), last) if last.is_none_or(|last| closer(first, last)) => Some((Grab::From(end..end), first)),
            (_, Some(last)) => Some((Grab::From(start..start), last)),
            _ => None,
        }
    }

    pub fn slid(&mut self, phase: TouchPhase, position: Point<Pixels>, cx: &mut Context<Self>) {
        match phase {
            TouchPhase::Started => {
                self.grab = self.grip(position);
                self.menu = false;
                cx.notify();
            }
            TouchPhase::Moved => self.dragged(position, cx),
            _ => self.released(cx),
        }
    }

    pub fn grabbed(&self) -> bool {
        self.grab.is_some()
    }

    fn dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((grab, away)) = &self.grab else { return };
        let Some(index) = self.index_at(position - *away) else { return };
        let (range, reversed) = match grab {
            Grab::Caret => (index..index, false),
            Grab::From(anchor) => (anchor.start.min(index)..anchor.end.max(index), index < anchor.start),
        };
        let caret = matches!(grab, Grab::Caret);
        if range != self.selected && (caret || !range.is_empty()) {
            haptic::select();
            self.select(range, reversed, cx);
        }
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if self.grab.take().is_some() {
            self.menu = true;
            cx.notify();
        }
    }

    fn scrolling(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(lines), Some(bounds)) = (&self.lines, self.bounds) else { return };
        let (height, content) = (bounds.size.height, lines.height());
        if !self.wrap || content <= height {
            return;
        }
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(lines.line_height).y;
        self.scroll.y = scrolled(self.scroll.y - delta, height, content, None);
        self.menu = false;
        cx.notify();
    }

    fn vertical(&self, down: bool) -> Option<usize> {
        let lines = self.lines.as_ref().filter(|_| self.wrap && !self.text.is_empty())?;
        let at = lines.position(self.cursor());
        let y = if down { at.y + lines.line_height } else { at.y - lines.line_height };
        (y >= px(0.0) && y < lines.height()).then(|| lines.index_at(point(at.x, y + lines.line_height / 2.0)))
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let command = modifiers.platform || modifiers.secondary(cx);
        let cursor = self.cursor();
        let before = self.text[..cursor].chars().next_back().map_or(0, |c| cursor - c.len_utf8());
        let after = self.text[cursor..].chars().next().map_or(cursor, |c| cursor + c.len_utf8());
        let line_start = self.text[..cursor].rfind('\n').map_or(0, |at| at + 1);
        let line_end = self.text[cursor..].find('\n').map_or(self.text.len(), |at| cursor + at);
        let target = match key {
            "left" if modifiers.platform => Some(line_start),
            "right" if modifiers.platform => Some(line_end),
            "left" if modifiers.alt => Some(word_start(&self.text, cursor)),
            "right" if modifiers.alt => Some(word_end(&self.text, cursor)),
            "left" if !self.selected.is_empty() && !modifiers.shift => Some(self.selected.start),
            "right" if !self.selected.is_empty() && !modifiers.shift => Some(self.selected.end),
            "left" => Some(before),
            "right" => Some(after),
            "home" => Some(line_start),
            "end" => Some(line_end),
            "up" | "down" => match self.vertical(key == "down") {
                Some(target) => Some(target),
                None => return,
            },
            _ => None,
        };
        if let Some(target) = target {
            if modifiers.shift {
                self.extend(target, cx)
            } else {
                self.move_to(target, cx)
            }
            self.menu = false;
            return cx.stop_propagation();
        }
        match key {
            "backspace" | "delete" => {
                let range = match () {
                    _ if !self.selected.is_empty() => self.selected.clone(),
                    _ if key == "delete" => cursor..after,
                    _ if modifiers.platform => line_start..cursor,
                    _ if modifiers.alt => word_start(&self.text, cursor)..cursor,
                    _ => before..cursor,
                };
                self.change(range, "", cx);
            }
            "enter" if modifiers.shift && self.wrap => self.change(self.selected.clone(), "\n", cx),
            "enter" => self.submit(window, cx),
            "escape" => window.blur(cx),
            "a" if command => self.select(0..self.text.len(), false, cx),
            "c" if command => self.copy(cx),
            "x" if command => {
                self.copy(cx);
                self.change(self.selected.clone(), "", cx);
            }
            "v" if command => self.paste_text(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wrap {
            window.blur(cx);
        }
        cx.emit(FieldEvent::Submit);
    }

    fn edit_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.point_of(self.selected.start)?;
        let bounds = self.bounds?;
        let at = point(at.x.clamp(bounds.left(), bounds.right()), at.y.max(bounds.top()));
        let some = !self.selected.is_empty();
        let all = self.selected == (0..self.text.len());
        let items: [(&'static str, bool, Edit); 4] = [
            ("Cut", some && !self.fixed, |field, cx| {
                field.copy(cx);
                field.change(field.selected.clone(), "", cx);
            }),
            ("Copy", some, |field, cx| field.copy(cx)),
            ("Paste", !self.fixed, |field, cx| field.paste_text(cx)),
            ("Select all", !self.text.is_empty() && !all, |field, cx| field.select(0..field.text.len(), false, cx)),
        ];
        let bar = div()
            .flex()
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .text_size(ui::small())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .children(items.into_iter().filter(|(_, shown, _)| *shown).enumerate().map(|(index, (label, _, act))| {
                div()
                    .id(label)
                    .h(px(42.0))
                    .px(px(13.0))
                    .flex()
                    .items_center()
                    .when(index > 0, |this| this.border_l_1().border_color(theme.border))
                    .active(|style| style.bg(theme.hover))
                    .child(label)
                    .on_click(cx.listener(move |field, _, _, cx| {
                        field.menu = label == "Select all";
                        act(field, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
            }));
        let place = anchored()
            .anchor(Anchor::BottomLeft)
            .position(point(at.x - px(20.0), at.y - px(12.0)))
            .snap_to_window_with_margin(px(8.0));
        Some(deferred(place.child(bar)).with_priority(1).into_any_element())
    }
}

impl Told {
    fn max(self, other: Told) -> Told {
        if self == Told::Text { self } else { other }
    }
}

impl gpui::Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(window, cx);
        let focused = self.focus.is_focused(window);
        self.menu &= focused;
        let bar = self.menu.then(|| self.edit_bar(&theme, cx)).flatten();
        div()
            .id("field")
            .relative()
            .flex()
            .items_center()
            .when(!self.fixed, |this| {
                this.when(!self.wrap, |this| this.h(px(ui::ROW - 4.0)))
                    .when(self.wrap, |this| this.min_h(px(40.0)).py(px(8.0)))
                    .px(px(12.0))
                    .border_1()
                    .border_color(if focused { theme.accent } else { theme.border })
                    .bg(theme.surface)
            })
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|field, _, window, _| {
                field.ready = field.focus.is_focused(window) && (field.fixed || ui::keyboard_open(window));
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_click(cx.listener(Self::tapped))
            .on_scroll(cx.listener(Self::scrolling))
            .child(div().flex_1().min_w_0().child(FieldText { field: cx.entity() }))
            .children(bar)
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.native_range(&range);
        *adjusted = Some(self.to_native(&range));
        Some(self.text[range].to_string())
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(to_utf16(&self.text, self.text.len()))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.to_native(&self.selected), reversed: self.reversed })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.native_range(&range);
        self.reversed = false;
        self.menu = false;
        self.reveal = true;
        cx.notify();
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.to_native(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text == "\n" && !self.wrap {
            self.marked = None;
            return self.submit(window, cx);
        }
        let range = self.replaced(range);
        self.insert(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.replaced(range);
        let start = range.start;
        self.insert(range, text, cx);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        if let Some(selected) = selected {
            self.selected = start + from_utf16(text, selected.start)..start + from_utf16(text, selected.end);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.native_range(&range);
        let (start, end) = (self.point_of(range.start)?, self.point_of(range.end)?);
        let right = if start.y == end.y { end.x.max(start.x) } else { self.bounds?.right() };
        Some(Bounds::from_corners(start, point(right, start.y + self.lines.as_ref()?.line_height)))
    }

    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let range = self.native_range(&range);
        let (Some(lines), Some(bounds)) = (&self.lines, self.bounds) else { return Vec::new() };
        let quads = lines.quads(&range, bounds.size.width).into_iter();
        quads.map(|quad| Bounds::new(bounds.origin + quad.origin - self.scroll, quad.size)).collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.index_at(point).map(|index| to_utf16(&self.text, index))
    }

    fn text_input_configuration(&mut self, _: &mut Window, _: &mut Context<Self>) -> TextInputConfiguration {
        let prose = self.capitalize == Autocapitalize::Sentences;
        TextInputConfiguration {
            autocorrect: prose,
            autocapitalize: self.capitalize,
            suggestions: prose,
            input_action: self.action,
        }
    }
}

type Edit = fn(&mut Field, &mut Context<Field>);

impl Field {
    fn native_range(&self, range: &Range<usize>) -> Range<usize> {
        let start = from_utf16(&self.text, range.start);
        start..from_utf16(&self.text, range.end).max(start)
    }

    fn to_native(&self, range: &Range<usize>) -> Range<usize> {
        to_utf16(&self.text, range.start)..to_utf16(&self.text, range.end)
    }

    fn replaced(&self, range: Option<Range<usize>>) -> Range<usize> {
        range.map(|range| self.native_range(&range)).or(self.marked.clone()).unwrap_or(self.selected.clone())
    }
}

pub fn available(known: Option<Pixels>, space: AvailableSpace) -> Option<Pixels> {
    known.or(match space {
        AvailableSpace::Definite(width) => Some(width),
        _ => None,
    })
}

pub fn shown(field: &Entity<Field>, cx: &App) -> SharedString {
    let field = field.read(cx);
    if field.text.is_empty() { field.placeholder.into() } else { field.text.clone().into() }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext, size};

    use super::*;

    fn field(text: &str, wrap: bool, cx: &mut gpui::VisualTestContext) -> Entity<Field> {
        cx.update(|_, cx| {
            cx.new(|cx| {
                let mut field = Field::new("", Autocapitalize::None, TextInputAction::Done, cx);
                field.wrap = wrap;
                field.set(text, cx);
                field
            })
        })
    }

    #[gpui::test]
    fn edits_at_the_caret(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let field = field("run tests", false, cx);
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.move_to(4, cx);
                field.replace_text_in_range(None, "the ", window, cx);
                assert_eq!((field.text.as_str(), field.cursor()), ("run the tests", 8));
                field.extend(4, cx);
                field.change(field.selected.clone(), "", cx);
                assert_eq!((field.text.as_str(), field.cursor()), ("run tests", 4));
                field.replace_text_in_range(None, "a\nb", window, cx);
                assert_eq!(field.text, "run a btests");
            })
        });
    }

    #[gpui::test]
    fn composes_text_in_place(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let field = field("😀 end", true, cx);
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.move_to("😀 ".len(), cx);
                field.replace_and_mark_text_in_range(None, "ni", Some(2..2), window, cx);
                assert_eq!(field.marked_text_range(window, cx), Some(3..5));
                field.replace_and_mark_text_in_range(None, "你", Some(1..1), window, cx);
                assert_eq!((field.text.as_str(), field.marked_text_range(window, cx)), ("😀 你end", Some(3..4)));
                field.replace_text_in_range(None, "你好", window, cx);
                assert_eq!((field.text.as_str(), field.marked.clone()), ("😀 你好end", None));
                field.replace_text_in_range(None, "\n", window, cx);
                assert_eq!(field.text, "😀 你好\nend");
                field.set_selected_text_range(0..2, window, cx);
                assert_eq!(field.selected, 0.."😀".len());
            })
        });
    }

    #[gpui::test]
    fn a_handle_moves_its_end_of_the_selection(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let field = field("one two three", false, cx);
        cx.update(|_, cx| cx.set_global(crate::prefs::Prefs::default()));
        cx.draw(Point::default(), size(px(400.0), px(50.0)), |_, _| div().child(field.clone()));
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                window.focus(&field.focus, cx);
                field.select(4..7, false, cx);
                let half = point(px(0.0), field.lines.as_ref().unwrap().line_height / 2.0);
                let at = |field: &Field, offset| field.point_of(offset).unwrap() + half;
                let (end, far, near) = (at(field, 7), at(field, 13), at(field, 0));
                field.slid(TouchPhase::Started, end, cx);
                field.slid(TouchPhase::Moved, far, cx);
                assert_eq!(field.selected, 4..13);
                field.slid(TouchPhase::Moved, near, cx);
                assert_eq!((field.selected.clone(), field.cursor()), (0..4, 0));
                field.slid(TouchPhase::Ended, near, cx);
                assert!(field.menu && !field.grabbed());
            })
        });
    }
}
