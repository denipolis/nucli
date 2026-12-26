use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontFeatures, GlobalElementId, InspectorElementId,
    InteractiveElement, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, ScrollEvent, SharedString, Size, Style, Styled, TextRun, UTF16Selection, UnderlineStyle, WeakEntity,
    Window, WrappedLine, actions, div, fill, point, px, relative, size,
};

use gpui::prelude::FluentBuilder;

use crate::hover_card::{self, Build, HoverCard, Spot};
use crate::settings::{self, FONT};
use crate::ui;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel,
        Up,
        Down,
        DeleteWord,
        DeleteWordForward,
        DeleteToStart,
        DeleteToEnd,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectUp,
        SelectDown,
        DocumentStart,
        DocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        NextField,
        Newline
    ]
);

pub fn bindings() -> Vec<KeyBinding> {
    use crate::commands::{self, primary, word};
    let context = Some("TextInput");
    let mut keys = vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new(primary!("a"), SelectAll, context),
        KeyBinding::new(primary!("v"), Paste, context),
        KeyBinding::new(primary!("c"), Copy, context),
        KeyBinding::new(primary!("x"), Cut, context),
        KeyBinding::new(primary!("z"), commands::Undo, context),
        KeyBinding::new(primary!("shift-z"), commands::Redo, context),
        KeyBinding::new(word!("backspace"), DeleteWord, context),
        KeyBinding::new(word!("delete"), DeleteWordForward, context),
        KeyBinding::new(word!("left"), WordLeft, context),
        KeyBinding::new(word!("right"), WordRight, context),
        KeyBinding::new(word!("shift-left"), SelectWordLeft, context),
        KeyBinding::new(word!("shift-right"), SelectWordRight, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectHome, context),
        KeyBinding::new("shift-end", SelectEnd, context),
        KeyBinding::new("enter", Submit, context),
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new("escape", crate::board_view::LeaveInput, Some("BoardComposer > TextInput")),
        KeyBinding::new("shift-enter", Up, context),
        KeyBinding::new("tab", NextField, context),
        KeyBinding::new("shift-tab", NextField, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("shift-enter", Newline, Some("TextInput && multiline")),
        KeyBinding::new("alt-enter", Newline, Some("TextInput && multiline")),
    ];
    if cfg!(target_os = "macos") {
        keys.extend([
            KeyBinding::new("cmd-left", Home, context),
            KeyBinding::new("cmd-right", End, context),
            KeyBinding::new("cmd-shift-left", SelectHome, context),
            KeyBinding::new("cmd-shift-right", SelectEnd, context),
            KeyBinding::new("cmd-up", DocumentStart, context),
            KeyBinding::new("cmd-down", DocumentEnd, context),
            KeyBinding::new("cmd-shift-up", SelectDocumentStart, context),
            KeyBinding::new("cmd-shift-down", SelectDocumentEnd, context),
            KeyBinding::new("cmd-backspace", DeleteToStart, context),
            KeyBinding::new("cmd-delete", DeleteToEnd, context),
            KeyBinding::new("ctrl-a", Home, context),
            KeyBinding::new("ctrl-e", End, context),
            KeyBinding::new("ctrl-b", Left, context),
            KeyBinding::new("ctrl-f", Right, context),
            KeyBinding::new("ctrl-h", Backspace, context),
            KeyBinding::new("ctrl-d", Delete, context),
            KeyBinding::new("ctrl-k", DeleteToEnd, context),
            KeyBinding::new("ctrl-p", Up, context),
            KeyBinding::new("ctrl-n", Down, context),
        ]);
    } else {
        keys.extend([
            KeyBinding::new("ctrl-home", DocumentStart, context),
            KeyBinding::new("ctrl-end", DocumentEnd, context),
            KeyBinding::new("ctrl-shift-home", SelectDocumentStart, context),
            KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, context),
            KeyBinding::new("ctrl-y", commands::Redo, context),
        ]);
    }
    keys
}

pub enum InputEvent {
    Changed,
    Submit,
    Cancel,
    Up,
    Down,
    NextField,
}

#[derive(Clone)]
pub struct Atom {
    pub range: Range<usize>,
    pub label: SharedString,
    pub build: Build,
}

type Swaps = Vec<(Range<usize>, Range<usize>)>;

fn to_shown(at: usize, swaps: &Swaps) -> usize {
    let mut shift = 0isize;
    for (real, shown) in swaps {
        if at >= real.end {
            shift = shown.end as isize - real.end as isize;
        } else if at > real.start {
            return shown.start;
        } else {
            break;
        }
    }
    (at as isize + shift) as usize
}

fn to_real(at: usize, swaps: &Swaps) -> usize {
    let mut shift = 0isize;
    for (real, shown) in swaps {
        if at >= shown.end {
            shift = real.end as isize - shown.end as isize;
        } else if at > shown.start {
            return if at - shown.start <= shown.len() / 2 { real.start } else { real.end };
        } else {
            break;
        }
    }
    (at as isize + shift) as usize
}

pub struct TextInput {
    focus: FocusHandle,
    pub text: String,
    pub placeholder: SharedString,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    pub multiline: bool,
    pub max_lines: f32,
    pub scale: f32,
    pub menu: bool,
    pub masked: bool,
    layout: Option<Layout>,
    bounds: Option<Bounds<Pixels>>,
    scroll: Pixels,
    reveal: bool,
    undo: Vec<(String, Range<usize>)>,
    redo: Vec<(String, Range<usize>)>,
    typing: bool,
    pub hover: Option<WeakEntity<HoverCard>>,
    atoms: Vec<Atom>,
    atoms_for: String,
}

const BULLET: &str = "•";

fn scrolled(scroll: Pixels, height: Pixels, content: Pixels, caret: Option<Range<Pixels>>) -> Pixels {
    let scroll = caret.map_or(scroll, |caret| scroll.min(caret.start).max(caret.end - height));
    scroll.min(content - height).max(px(0.0))
}

struct Layout {
    lines: Vec<(usize, WrappedLine)>,
    line_height: Pixels,
    scroll: Pixels,
    swaps: Swaps,
}

impl Layout {
    fn height(&self) -> Pixels {
        self.lines.iter().map(|(_, line)| line.size(self.line_height).height).sum()
    }

    fn position(&self, offset: usize) -> Point<Pixels> {
        let offset = to_shown(offset, &self.swaps);
        let mut top = px(0.0);
        for (start, line) in &self.lines {
            if offset <= start + line.len() {
                let index = offset.saturating_sub(*start);
                if let Some(row) = line
                    .wrap_boundaries()
                    .iter()
                    .position(|boundary| line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index == index)
                {
                    return point(px(0.0), top + self.line_height * (row + 1));
                }
                let at = line.position_for_index(index, self.line_height);
                return at.map_or(point(px(0.0), top), |at| point(at.x, top + at.y));
            }
            top += line.size(self.line_height).height;
        }
        point(px(0.0), top)
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        to_real(self.shown_index_at(position), &self.swaps)
    }

    fn shown_index_at(&self, position: Point<Pixels>) -> usize {
        let mut top = px(0.0);
        for (index, (start, line)) in self.lines.iter().enumerate() {
            let height = line.size(self.line_height).height;
            if position.y < top + height || index + 1 == self.lines.len() {
                let y = (position.y - top).max(px(0.0)).min(height - px(1.0));
                return start
                    + match line.closest_index_for_position(point(position.x, y), self.line_height) {
                        Ok(index) | Err(index) => index,
                    };
            }
            top += height;
        }
        0
    }

    fn quads(&self, range: &Range<usize>, width: Pixels) -> Vec<Bounds<Pixels>> {
        let (start, end) = (self.position(range.start), self.position(range.end));
        let height = self.line_height;
        let row = |left: Pixels, right: Pixels, top: Pixels| {
            Bounds::from_corners(point(left, top), point(right.max(left + px(4.0)), top + height))
        };
        if start.y == end.y {
            return vec![row(start.x, end.x, start.y)];
        }
        let mut quads = vec![row(start.x, width, start.y)];
        if end.y - start.y > height {
            quads.push(Bounds::from_corners(point(px(0.0), start.y + height), point(width, end.y)));
        }
        quads.push(row(px(0.0), end.x, end.y));
        quads
    }
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: &str, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        TextInput {
            focus,
            text: String::new(),
            placeholder: placeholder.to_string().into(),
            selected: 0..0,
            reversed: false,
            marked: None,
            multiline: false,
            max_lines: 10.0,
            scale: 1.0,
            menu: false,
            masked: false,
            layout: None,
            bounds: None,
            scroll: px(0.0),
            reveal: true,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            hover: None,
            atoms: Vec::new(),
            atoms_for: String::new(),
        }
    }

    pub fn set_atoms(&mut self, atoms: Vec<Atom>, cx: &mut Context<Self>) {
        self.atoms = atoms;
        self.atoms_for = self.text.clone();
        cx.notify();
    }

    fn atoms(&self) -> &[Atom] {
        if self.atoms_for == self.text { &self.atoms } else { &[] }
    }

    fn snap(&self, offset: usize, back: bool) -> usize {
        self.atoms()
            .iter()
            .find(|atom| atom.range.start < offset && offset < atom.range.end)
            .map_or(offset, |atom| if back { atom.range.start } else { atom.range.end })
    }

    fn apart(&self, range: &Range<usize>, text: &str) -> (bool, bool) {
        let typed = |edge: Option<char>| edge.is_some_and(|edge| !edge.is_whitespace());
        let before = typed(text.chars().next()) && self.atoms().iter().any(|atom| atom.range.end == range.start);
        let after = typed(text.chars().last()) && self.atoms().iter().any(|atom| atom.range.start == range.end);
        (before, after)
    }

    pub fn cursor_offset(&self) -> usize {
        self.cursor()
    }

    pub fn splice(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.replace(range, text, cx);
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    pub fn with_text(mut self, text: &str) -> Self {
        self.text = self.clean(text);
        self
    }

    fn clean(&self, text: &str) -> String {
        if self.multiline { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.replace(['\n', '\r'], " ") }
    }

    fn vertical(&mut self, down: bool, select: bool, cx: &mut Context<Self>) -> bool {
        let Some(layout) = self.layout.as_ref().filter(|_| self.multiline) else { return false };
        let at = layout.position(self.cursor());
        let y = if down { at.y + layout.line_height } else { at.y - layout.line_height };
        if y < px(0.0) || y >= layout.height() {
            return false;
        }
        let index = layout.index_at(point(at.x, y + layout.line_height / 2.0));
        self.go(index, select, cx);
        true
    }

    fn go(&mut self, offset: usize, select: bool, cx: &mut Context<Self>) {
        if select { self.select_to(offset, cx) } else { self.move_to(offset, cx) }
    }

    fn line_start(&self, offset: usize) -> usize {
        self.text[..offset].rfind('\n').map_or(0, |index| index + 1)
    }

    fn line_end(&self, offset: usize) -> usize {
        self.text[offset..].find('\n').map_or(self.text.len(), |index| offset + index)
    }

    fn remember(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push((self.text.clone(), self.selected.clone()));
        }
        self.redo.clear();
        self.typing = typing;
    }

    fn history(&mut self, undo: bool, cx: &mut Context<Self>) {
        let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        let Some((text, selected)) = from.pop() else { return cx.propagate() };
        to.push((std::mem::replace(&mut self.text, text), self.selected.clone()));
        self.selected = selected;
        self.reversed = false;
        self.marked = None;
        self.typing = false;
        self.reveal = true;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.remember(false);
        self.text = self.clean(text);
        self.selected = 0..self.text.len();
        self.reversed = false;
        self.marked = None;
        self.reveal = true;
        cx.notify();
    }

    pub fn move_to_end(&mut self, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        self.selected = 0..0;
        self.marked = None;
        self.reveal = true;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.replace(self.selected.clone(), text, cx);
    }

    fn cursor(&self) -> usize {
        if self.reversed { self.selected.start } else { self.selected.end }
    }

    fn boundary(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.snap(self.boundary(offset), offset < self.cursor());
        self.selected = offset..offset;
        self.reversed = false;
        self.typing = false;
        self.reveal = true;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = self.snap(self.boundary(offset), offset < self.cursor());
        self.typing = false;
        self.reveal = true;
        if self.reversed {
            self.selected.start = offset
        } else {
            self.selected.end = offset
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        cx.notify();
    }

    fn previous(&self, offset: usize) -> usize {
        if let Some(atom) = self.atoms().iter().find(|atom| atom.range.end == offset) {
            return atom.range.start;
        }
        self.text[..offset].char_indices().next_back().map(|(index, _)| index).unwrap_or(0)
    }

    fn next(&self, offset: usize) -> usize {
        if let Some(atom) = self.atoms().iter().find(|atom| atom.range.start == offset) {
            return atom.range.end;
        }
        self.text[offset..].chars().next().map(|c| offset + c.len_utf8()).unwrap_or(self.text.len())
    }

    fn word_start(&self, offset: usize) -> usize {
        word_start(&self.text, offset)
    }

    fn word_end(&self, offset: usize) -> usize {
        let after = &self.text[offset..];
        let skipped = after.len() - after.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
        let rest = &after[skipped..];
        offset + skipped + rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len())
    }

    fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if range.is_empty() && text.is_empty() {
            return;
        }
        self.remember(false);
        self.apply(range, text, cx);
    }

    fn spaced(&mut self, range: Range<usize>, text: &str) -> Range<usize> {
        let (before, after) = self.apart(&range, text);
        if after {
            self.text.insert(range.end, ' ');
        }
        if before {
            self.text.insert(range.start, ' ');
        }
        let moved = usize::from(before);
        range.start + moved..range.end + moved
    }

    fn apply(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let text = &self.clean(text);
        let range = self.spaced(range, text);
        self.text.replace_range(range.clone(), text);
        let end = range.start + text.len();
        self.selected = end..end;
        self.reversed = false;
        self.marked = None;
        self.reveal = true;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            let start = self.previous(self.cursor());
            self.selected = start..self.selected.end;
        }
        self.replace(self.selected.clone(), "", cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            let end = self.next(self.cursor());
            self.selected = self.selected.start..end;
        }
        self.replace(self.selected.clone(), "", cx);
    }

    fn erase(&mut self, target: usize, cx: &mut Context<Self>) {
        let target = self.snap(target, target < self.cursor());
        let range = match self.selected.is_empty() {
            true => target.min(self.cursor())..target.max(self.cursor()),
            false => self.selected.clone(),
        };
        self.replace(range, "", cx);
    }

    fn delete_word(&mut self, _: &DeleteWord, _: &mut Window, cx: &mut Context<Self>) {
        self.erase(self.word_start(self.cursor()), cx);
    }

    fn delete_word_forward(&mut self, _: &DeleteWordForward, _: &mut Window, cx: &mut Context<Self>) {
        self.erase(self.word_end(self.cursor()), cx);
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, _: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor();
        let start = self.line_start(cursor);
        self.erase(if start == cursor { self.previous(cursor) } else { start }, cx);
    }

    fn delete_to_end(&mut self, _: &DeleteToEnd, _: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor();
        let end = self.line_end(cursor);
        self.erase(if end == cursor { self.next(cursor) } else { end }, cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let target = if self.selected.is_empty() { self.previous(self.cursor()) } else { self.selected.start };
        self.move_to(target, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let target = if self.selected.is_empty() { self.next(self.cursor()) } else { self.selected.end };
        self.move_to(target, cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_start(self.cursor()), cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_end(self.cursor()), cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_start(self.cursor()), cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_end(self.cursor()), cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_start(self.cursor()), cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_end(self.cursor()), cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.vertical(false, true, cx) {
            self.select_to(0, cx);
        }
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.vertical(true, true, cx) {
            self.select_to(self.text.len(), cx);
        }
    }

    fn document_start(&mut self, _: &DocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected == (0..0) {
            return cx.propagate();
        }
        self.move_to(0, cx);
    }

    fn document_end(&mut self, _: &DocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.text.len();
        if self.selected == (end..end) {
            return cx.propagate();
        }
        self.move_to(end, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous(self.cursor()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next(self.cursor()), cx);
    }

    pub fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = 0..self.text.len();
        self.reversed = false;
        self.reveal = true;
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(self.cursor()), cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_end(self.cursor()), cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|item| item.text()) {
            Some(text) => self.replace(self.selected.clone(), &text, cx),
            None => cx.propagate(),
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            cx.propagate();
        } else if !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selected.clone()].to_string()));
            self.replace(self.selected.clone(), "", cx);
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(layout), Some(bounds)) = (&self.layout, self.bounds) else { return };
        let (height, content) = (bounds.size.height, layout.height());
        if content <= height {
            return;
        }
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(layout.line_height).y;
        let scroll = scrolled(self.scroll - delta, height, content, None);
        if scroll != self.scroll {
            self.scroll = scroll;
            cx.notify();
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let index = match (&self.layout, &self.bounds) {
            (Some(layout), Some(bounds)) if !self.text.is_empty() => {
                layout.index_at(event.position - bounds.origin + point(px(0.0), layout.scroll))
            }
            _ => 0,
        };
        if event.modifiers.shift { self.select_to(index, cx) } else { self.move_to(index, cx) }
    }

    fn utf16_to_utf8(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        for (index, c) in self.text.char_indices() {
            if utf16 >= offset {
                return index;
            }
            utf16 += c.len_utf16();
        }
        self.text.len()
    }

    fn utf8_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())].encode_utf16().count()
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf16_to_utf8(range.start)..self.utf16_to_utf8(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.utf8_to_utf16(range.start)..self.utf8_to_utf16(range.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        actual.replace(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range =
            range.map(|range| self.range_from_utf16(&range)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        self.remember(true);
        self.apply(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range =
            range.map(|range| self.range_from_utf16(&range)).or(self.marked.clone()).unwrap_or(self.selected.clone());
        self.remember(true);
        let range = self.spaced(range, text);
        self.text.replace_range(range.clone(), text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        self.selected = selected
            .map(|selected| self.range_from_utf16(&selected))
            .map(|selected| range.start + selected.start..range.start + selected.end)
            .unwrap_or(range.start + text.len()..range.start + text.len());
        self.reveal = true;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range);
        let start = layout.position(range.start);
        let end = layout.position(range.end);
        let top = bounds.top() + start.y - layout.scroll;
        Some(Bounds::from_corners(
            point(bounds.left() + start.x, top),
            point(bounds.left() + end.x.max(start.x), top + layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.bounds?;
        let layout = self.layout.as_ref()?;
        let index = layout.index_at(position - bounds.origin + point(px(0.0), layout.scroll));
        Some(self.utf8_to_utf16(index))
    }
}

fn word_start(text: &str, offset: usize) -> usize {
    let trimmed = text[..offset].trim_end_matches(|c: char| !c.is_alphanumeric());
    trimmed.char_indices().rev().find(|(_, c)| !c.is_alphanumeric()).map(|(index, c)| index + c.len_utf8()).unwrap_or(0)
}

struct InputElement {
    input: Entity<TextInput>,
}

struct Prepaint {
    layout: Option<Layout>,
    cursor: Option<gpui::PaintQuad>,
    selection: Vec<gpui::PaintQuad>,
}

impl IntoElement for InputElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

fn styled(input: &TextInput, window: &Window, cx: &App) -> (SharedString, Vec<TextRun>, Pixels, Swaps) {
    let theme = ui::theme(cx);
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let base = TextRun {
        len: 0,
        font: style.font(),
        color: theme.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if input.text.is_empty() {
        let text = input.placeholder.clone();
        return (text.clone(), vec![TextRun { len: text.len(), color: theme.faint, ..base }], size, Vec::new());
    }
    let mut shown = String::new();
    let mut swaps = Swaps::new();
    let mut chips = Vec::new();
    let mut at = 0;
    for atom in input.atoms() {
        shown.push_str(&input.text[at..atom.range.start]);
        let start = shown.len();
        let label = match input.text[atom.range.clone()].starts_with('@') {
            true => atom.label.to_string(),
            false => crate::chat_text::padded(&shown, &atom.label, &input.text[atom.range.end..]),
        };
        let chip = start + label.len() - label.trim_start().len();
        chips.push(chip..chip + atom.label.len());
        shown.push_str(&label);
        swaps.push((atom.range.clone(), start..shown.len()));
        at = atom.range.end;
    }
    if input.masked {
        for (start, character) in input.text.char_indices() {
            swaps.push((start..start + character.len_utf8(), shown.len()..shown.len() + BULLET.len()));
            shown.push_str(BULLET);
        }
    } else {
        shown.push_str(&input.text[at..]);
    }
    let marked = input.marked.as_ref().map(|marked| to_shown(marked.start, &swaps)..to_shown(marked.end, &swaps));
    let mut points = vec![0, shown.len()];
    points.extend(chips.iter().flat_map(|chip| [chip.start, chip.end]));
    points.extend(marked.iter().flat_map(|marked| [marked.start, marked.end]));
    let urls = crate::chat_text::urls(&shown);
    points.extend(urls.iter().flat_map(|url| [url.start, url.end]));
    points.sort();
    points.dedup();
    let runs = points
        .windows(2)
        .map(|pair| {
            let within = |range: &Range<usize>| range.start <= pair[0] && pair[1] <= range.end;
            let atom = chips.iter().any(within);
            let underline = match (atom, marked.as_ref().is_some_and(within)) {
                (true, _) => Some(theme.accent.opacity(0.6)),
                (false, true) => Some(theme.text),
                _ => None,
            };
            let mut font = base.font.clone();
            if urls.iter().any(within) {
                font.features = FontFeatures::disable_ligatures();
            }
            TextRun {
                len: pair[1] - pair[0],
                font,
                color: if atom { theme.accent } else { theme.text },
                underline: underline.map(|color| UnderlineStyle {
                    color: Some(color),
                    thickness: px(1.0),
                    wavy: false,
                }),
                ..base.clone()
            }
        })
        .collect();
    (shown.into(), runs, size, swaps)
}

fn shape(
    text: SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    width: Option<Pixels>,
    window: &Window,
) -> Vec<(usize, WrappedLine)> {
    let lines = window.text_system().shape_text(text, font_size, runs, width, None).unwrap_or_default();
    let mut start = 0;
    lines
        .into_iter()
        .map(|line| {
            let entry = (start, line);
            start += entry.1.len() + 1;
            entry
        })
        .collect()
}

impl Element for InputElement {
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
        let input = self.input.read(cx);
        if !input.multiline {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        }
        let max_lines = input.max_lines;
        let (text, runs, font_size, _) = styled(input, window, cx);
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let rows: usize = shape(text.clone(), &runs, font_size, width, window)
                .iter()
                .map(|(_, line)| line.wrap_boundaries().len() + 1)
                .sum();
            Size { width: width.unwrap_or_default(), height: line_height * (rows as f32).clamp(1.0, max_lines) }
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
        let theme = ui::theme(cx);
        let input = self.input.read(cx);
        let (text, runs, font_size, swaps) = styled(input, window, cx);
        let width = input.multiline.then_some(bounds.size.width);
        let line_height = window.line_height();
        let lines = shape(text, &runs, font_size, width, window);
        let mut layout = Layout { lines, line_height, scroll: px(0.0), swaps };
        let cursor_index = if input.text.is_empty() { 0 } else { input.cursor() };
        let at = layout.position(cursor_index);
        let reveal = input.reveal || input.bounds.is_none_or(|old| old.size != bounds.size);
        let caret = reveal.then(|| at.y..at.y + line_height);
        layout.scroll = scrolled(input.scroll, bounds.size.height, layout.height(), caret);
        let origin = bounds.origin - point(px(0.0), layout.scroll);
        let (selection, cursor) = if input.selected.is_empty() || input.text.is_empty() {
            (Vec::new(), Some(fill(Bounds::new(origin + at, size(px(2.0), line_height)), theme.accent)))
        } else {
            let quads = layout.quads(&input.selected, bounds.size.width);
            let quads = quads
                .into_iter()
                .map(|quad| fill(Bounds::new(origin + quad.origin, quad.size), theme.selection))
                .collect();
            (quads, None)
        };
        Prepaint { layout: Some(layout), cursor, selection }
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
        let focus = self.input.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let Some(layout) = prepaint.layout.take() else { return };
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if focus.is_focused(window) {
                for quad in prepaint.selection.drain(..) {
                    window.paint_quad(quad);
                }
            }
            let mut top = bounds.top() - layout.scroll;
            for (_, line) in &layout.lines {
                let _ =
                    line.paint(point(bounds.left(), top), layout.line_height, gpui::TextAlign::Left, None, window, cx);
                top += line.size(layout.line_height).height;
            }
            if focus.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        self.input.update(cx, |input, cx| {
            let moved = |old: &Layout| old.swaps != layout.swaps || old.scroll != layout.scroll;
            if !input.atoms().is_empty() && (input.layout.as_ref().is_none_or(moved) || input.bounds != Some(bounds)) {
                cx.notify();
            }
            input.scroll = layout.scroll;
            input.reveal = false;
            input.layout = Some(layout);
            input.bounds = Some(bounds);
        });
    }
}

impl TextInput {
    fn tips(&self) -> Vec<AnyElement> {
        let (Some(layout), Some(bounds), Some(card)) = (&self.layout, self.bounds, &self.hover) else {
            return Vec::new();
        };
        self.atoms()
            .iter()
            .enumerate()
            .flat_map(|(index, atom)| {
                let quads = layout.quads(&atom.range, bounds.size.width);
                quads.into_iter().enumerate().map(move |(part, quad)| {
                    let key = SharedString::from(format!("input-atom-{index}-{part}"));
                    div()
                        .absolute()
                        .left(quad.origin.x)
                        .top(quad.origin.y - layout.scroll)
                        .w(quad.size.width)
                        .h(quad.size.height)
                        .child(hover_card::area(card, Spot { key, build: atom.build.clone() }))
                        .into_any_element()
                })
            })
            .collect()
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = settings::here(cx).ui_font_size() * self.scale;
        div()
            .relative()
            .key_context(if self.multiline { "TextInput multiline" } else { "TextInput" })
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .font_family(FONT)
            .text_size(px(size))
            .line_height(px((settings::here(cx).ui_line(1.6) * self.scale).round()))
            .w_full()
            .overflow_hidden()
            .when(!self.multiline, |this| {
                this.on_drop(cx.listener(|input, drag: &crate::file_ops::DraggedPath, _, cx| {
                    input.insert(&drag.path.to_string_lossy(), cx)
                }))
                .on_drop(cx.listener(|input, paths: &gpui::ExternalPaths, _, cx| {
                    let text: Vec<String> =
                        paths.paths().iter().map(|path| path.to_string_lossy().into_owned()).collect();
                    input.insert(&text.join(" "), cx)
                }))
            })
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word))
            .on_action(cx.listener(Self::delete_word_forward))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::delete_to_end))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::document_start))
            .on_action(cx.listener(Self::document_end))
            .on_action(cx.listener(|input, _: &SelectDocumentStart, _, cx| input.select_to(0, cx)))
            .on_action(cx.listener(|input, _: &SelectDocumentEnd, _, cx| input.select_to(input.text.len(), cx)))
            .on_action(cx.listener(|input, _: &crate::commands::Undo, _, cx| input.history(true, cx)))
            .on_action(cx.listener(|input, _: &crate::commands::Redo, _, cx| input.history(false, cx)))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(|input, _: &crate::commands::Copy, window, cx| input.copy(&Copy, window, cx)))
            .on_action(cx.listener(|input, _: &crate::commands::Cut, window, cx| input.cut(&Cut, window, cx)))
            .on_action(cx.listener(|input, _: &crate::commands::Paste, window, cx| input.paste(&Paste, window, cx)))
            .on_action(
                cx.listener(|input, _: &crate::commands::SelectAll, window, cx| {
                    input.select_all(&SelectAll, window, cx)
                }),
            )
            .on_action(cx.listener(|_, _: &Submit, _, cx| cx.emit(InputEvent::Submit)))
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(InputEvent::Cancel)))
            .on_action(cx.listener(|input, _: &Up, _, cx| {
                if input.menu || !input.vertical(false, false, cx) {
                    cx.emit(InputEvent::Up)
                }
            }))
            .on_action(cx.listener(|input, _: &Down, _, cx| {
                if input.menu || !input.vertical(true, false, cx) {
                    cx.emit(InputEvent::Down)
                }
            }))
            .on_action(cx.listener(|input, _: &Newline, _, cx| {
                if input.multiline {
                    input.insert("\n", cx)
                }
            }))
            .on_action(cx.listener(|_, _: &NextField, _, cx| cx.emit(InputEvent::NextField)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::scroll_wheel))
            .child(InputElement { input: cx.entity() })
            .children(self.tips())
    }
}

#[cfg(test)]
mod tests {
    use gpui::AppContext;

    use super::*;

    #[test]
    fn finds_word_starts_after_wide_characters() {
        assert_eq!(word_start("a ×b", 5), 4);
        assert_eq!(word_start("a×b", 4), 3);
        assert_eq!(word_start("привіт світ", "привіт світ".len()), "привіт ".len());
        assert_eq!(word_start("word", 4), 0);
    }

    #[test]
    fn scrolls_within_content_and_follows_the_caret() {
        let at = |scroll: f32, caret: Option<Range<f32>>| {
            scrolled(px(scroll), px(100.0), px(300.0), caret.map(|caret| px(caret.start)..px(caret.end)))
        };
        assert_eq!(at(50.0, None), px(50.0));
        assert_eq!(at(-30.0, None), px(0.0));
        assert_eq!(at(500.0, None), px(200.0));
        assert_eq!(at(150.0, Some(40.0..60.0)), px(40.0));
        assert_eq!(at(0.0, Some(280.0..300.0)), px(200.0));
        assert_eq!(at(30.0, Some(60.0..80.0)), px(30.0));
        assert_eq!(scrolled(px(40.0), px(100.0), px(60.0), None), px(0.0));
    }

    #[test]
    fn maps_offsets_around_atoms() {
        let swaps: Swaps = vec![(4..14, 4..10), (20..30, 16..18)];
        assert_eq!([0, 4, 9, 14, 17, 20, 30, 32].map(|at| to_shown(at, &swaps)), [0, 4, 4, 10, 13, 16, 18, 20]);
        assert_eq!([0, 4, 6, 8, 10, 13, 17, 18, 20].map(|at| to_real(at, &swaps)), [0, 4, 4, 14, 14, 17, 20, 30, 32]);
    }

    #[gpui::test]
    fn keeps_a_space_between_an_atom_and_text_however_it_arrives(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let path = "/tmp/garden-marked.png";
        let written = |cx: &mut gpui::VisualTestContext,
                       start: usize,
                       add: fn(&mut TextInput, &mut Window, &mut Context<TextInput>)| {
            let atom = |range| Atom { range, label: "Image #1".into(), build: std::rc::Rc::new(|_, _| unreachable!()) };
            cx.update(|window, cx| {
                let input = cx.new(|cx| TextInput::new("", cx).multiline().with_text(path));
                input.update(cx, |input, cx| {
                    input.set_atoms(vec![atom(0..path.len())], cx);
                    input.selected = start..start;
                    add(input, window, cx);
                    (input.text.clone(), input.text[..input.cursor()].to_string())
                })
            })
        };
        let pasted = |input: &mut TextInput, _: &mut Window, cx: &mut Context<TextInput>| input.insert("fix it", cx);
        let typed = |input: &mut TextInput, window: &mut Window, cx: &mut Context<TextInput>| {
            input.replace_text_in_range(None, "fix it", window, cx)
        };
        let composed = |input: &mut TextInput, window: &mut Window, cx: &mut Context<TextInput>| {
            input.replace_and_mark_text_in_range(None, "fix", None, window, cx);
            input.replace_text_in_range(None, "fix it", window, cx);
        };
        for add in [pasted as fn(&mut TextInput, &mut Window, &mut Context<TextInput>), typed, composed] {
            let after = format!("{path} fix it");
            assert_eq!(written(cx, path.len(), add), (after.clone(), after));
            assert_eq!(written(cx, 0, add), (format!("fix it {path}"), "fix it".to_string()));
        }
    }
}
