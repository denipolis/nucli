use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use gpui::{
    Anchor, AnyElement, App, Bounds, ClipboardEntry, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, ExternalPaths, GlobalElementId, InspectorElementId,
    InteractiveElement, IntoElement, KeyDownEvent, LayoutId, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, PromptButton, PromptLevel, Render, ScrollDelta, ScrollEvent,
    SharedString, Size, Style, Styled, UTF16Selection, Window, anchored, deferred, div, img, point, px, relative, size,
};

use super::viewport::{self, Viewport};
use crate::commands;
use crate::motion::{self, Appear};
use crate::session::{Kind, Session, SessionEvent};
use crate::settings::{self, RightClick};
use crate::terminal::find::Find;
use crate::terminal::keys;
use crate::terminal::links::{self, Link, Target};
use nucli_core::terminal::render::{self, Frame, Look};

use crate::theme::Theme;
use crate::ui;
pub use nucli_core::terminal::render::{color_table, font};

#[derive(Default)]
pub struct ViewState {
    pub gliding: Rc<Cell<[f32; 2]>>,
    pub layout: Option<(Point<Pixels>, Size<Pixels>)>,
    pub(super) viewport: Viewport,
    pub marked: Option<String>,
    pub selecting: bool,
    pub scroll: f32,
    pub theme: Option<Rc<Theme>>,
    pub mouse_button: Option<u8>,
    pub find: Option<Find>,
    pub(super) find_left: Option<(Find, usize)>,
    pub(super) find_fade: motion::Fade,
    pub hover: Option<Link>,
    pub preview: Option<Size<Pixels>>,
    pub cursor_hidden: bool,
    pub blinks: bool,
    pub focused: bool,
    pub observing_focus: bool,
    pub link_clicked: bool,
}

pub fn cell_size(window: &Window, cx: &App) -> (Pixels, Size<Pixels>) {
    cell_of(settings::within(window, cx), window)
}

pub fn cell_of(settings: &settings::Settings, window: &Window) -> (Pixels, Size<Pixels>) {
    cell_for(&settings.font, settings.font_size(), settings.line_height(), window)
}

pub fn cell_for(family: &str, size_points: f32, line_height: f32, window: &Window) -> (Pixels, Size<Pixels>) {
    let font_size = px(size_points);
    let font_id = window.text_system().resolve_font(&font(family, false, false, true));
    let width = window.text_system().advance(font_id, font_size, 'm').map(|size| size.width).unwrap_or(font_size * 0.6);
    let height = (font_size * line_height).round();
    (font_size, size(width, height))
}

pub struct TerminalElement {
    session: Entity<Session>,
    focused: bool,
}

impl IntoElement for TerminalElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let (font_size, cell) = cell_size(window, cx);
        let gliding: f32 = self.session.read(cx).view.gliding.take().iter().sum();
        let cols = ((f32::from(bounds.size.width) + gliding) / f32::from(cell.width)).floor().max(2.0) as usize;
        let rows = (f32::from(bounds.size.height) / f32::from(cell.height)).floor().max(1.0) as usize;
        let grid =
            super::GridSize { cols, rows, cell_width: f32::from(cell.width), cell_height: f32::from(cell.height) };
        let (family, ligatures) = (settings::here(cx).font.clone(), settings::here(cx).ligatures);
        let global_theme = ui::theme(cx);
        let options = self.session.read(cx).options(cx);
        let (contrast, at_bottom) = (options.minimum_contrast.ratio(), options.prompt_at_bottom);
        let active = window.is_window_active();
        let (lift, scale, rows, pan) = self.session.update(cx, |session, _| {
            let shell_in_front =
                session.kind != Kind::Agent && session.running_agent.is_none() && session.remote.is_none();
            session.terminal.set_prompt_at_bottom(at_bottom, shell_in_front);
            session.terminal.resize(grid, active);
            let own = session.terminal.size();
            if session.remote.is_some() || (own.cols, own.rows) != (cols, rows) {
                let term = session.terminal.term.lock();
                let remote = (term.columns(), term.screen_lines());
                let scale = viewport::scale(f32::from(font_size), (cols, rows), remote);
                let visible = (
                    ((bounds.size.width + px(gliding)) / (cell.width * scale)).floor().max(1.0) as usize,
                    (bounds.size.height / (cell.height * scale)).floor().max(1.0) as usize,
                );
                let viewport = &mut session.view.viewport;
                viewport.update(remote, visible, term.grid().cursor.point, term.grid().display_offset());
                let pan = point(cell.width * scale * viewport.left as f32, cell.height * scale * viewport.top as f32);
                (px(0.0), scale, visible.1.max(remote.1), pan)
            } else {
                session.view.viewport = Viewport::default();
                let lift = cell.height * session.terminal.prompt_lift() as f32;
                (lift, 1.0, rows, point(px(0.0), px(0.0)))
            }
        });
        let cell = size(cell.width * scale, cell.height * scale);
        let font_size = font_size * scale;
        let bounds = Bounds::new(
            point(bounds.origin.x - pan.x, bounds.origin.y + lift - pan.y),
            size(bounds.size.width + pan.x, bounds.size.height + pan.y),
        );
        let (theme, marked, term, hover, cursor_hidden, found, current) = self.session.update(cx, |session, _| {
            session.view.layout = Some((bounds.origin, cell));
            let (found, current) = match &session.view.find {
                Some(find) => (find.matches.clone(), find.current),
                None => (Vec::new(), 0),
            };
            (
                session.view.theme.clone().unwrap_or(global_theme),
                session.view.marked.clone(),
                session.terminal.term.clone(),
                session.view.hover.clone(),
                session.view.cursor_hidden,
                found,
                current,
            )
        });
        render::layout(
            &term,
            rows,
            bounds,
            Look {
                theme: &theme,
                family: &family,
                ligatures,
                font_size,
                cell,
                focused: self.focused,
                cursor_hidden,
                marked,
                hover: hover.map(|link| (link.start, link.end)),
                found: &found,
                current,
                contrast,
            },
            window,
        )
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.session.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.session.clone()), cx);
        render::paint(frame, bounds, window, cx);
    }
}

const PASTE_LINES: usize = 6;
const PASTE_COLUMNS: usize = 60;

fn runs_on_paste(text: &str) -> bool {
    text.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
}

fn paste_preview(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let shown = lines.iter().take(PASTE_LINES).map(|line| match line.char_indices().nth(PASTE_COLUMNS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    });
    let more = lines.len().saturating_sub(PASTE_LINES);
    let rest = (more > 0).then(|| format!("and {more} more"));
    shown.chain(rest).collect::<Vec<_>>().join("\n")
}

const PREVIEW_MARGIN: f32 = 8.0;
const PREVIEW_FRAME: f32 = 10.0;

fn image_size(link: &Link) -> Option<Size<Pixels>> {
    let Target::File(path, _) = &link.target else { return None };
    if !crate::editor::is_image(path) {
        return None;
    }
    let (width, height) = image::image_dimensions(path).ok()?;
    Some(size(px(width as f32), px(height as f32)))
}

fn fit(image: Size<Pixels>, room: Size<Pixels>) -> Size<Pixels> {
    let scale = (room.width / image.width).min(room.height / image.height).clamp(0.0, 1.0);
    size(image.width * scale, image.height * scale)
}

fn grid_point(session: &Session, position: Point<Pixels>) -> Option<(GridPoint, Side)> {
    let (origin, cell) = session.view.layout?;
    let size = session.terminal.size();
    let x = f32::from(position.x - origin.x) / f32::from(cell.width);
    let y = f32::from(position.y - origin.y) / f32::from(cell.height);
    let column = (x.max(0.0) as usize).min(size.cols - 1);
    let row = (y.max(0.0) as usize).min(size.rows - 1);
    let offset = session.terminal.term.lock().grid().display_offset() as i32;
    let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
    Some((GridPoint::new(Line(row as i32 - offset), Column(column)), side))
}

fn mouse_report(
    session: &Session,
    button: u8,
    position: Point<Pixels>,
    pressed: bool,
    mods: &gpui::Modifiers,
) -> Option<Vec<u8>> {
    let (column, row) = session.cell_at(position)?;
    let size = session.terminal.size();
    let column = column.min(size.cols - 1) + 1;
    let row = row.min(size.rows - 1) + 1;
    let code =
        button + if mods.shift { 4 } else { 0 } + if mods.alt { 8 } else { 0 } + if mods.control { 16 } else { 0 };
    let mode = session.terminal.mode();
    if mode.contains(TermMode::SGR_MOUSE) {
        Some(format!("\x1b[<{code};{column};{row}{}", if pressed { 'M' } else { 'm' }).into_bytes())
    } else {
        let code = if pressed { code } else { 3 + (code & !3) };
        if column > 223 || row > 223 {
            return None;
        }
        Some(vec![0x1b, b'[', b'M', 32 + code, 32 + column as u8, 32 + row as u8])
    }
}

fn reports_mouse(session: &Session, mods: &gpui::Modifiers) -> bool {
    !mods.shift && session.terminal.mode().intersects(TermMode::MOUSE_MODE)
}

fn button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

impl Session {
    pub fn input(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if self.exit.is_some()
            || self.remote.as_ref().is_some_and(|remote| !remote.control)
            || self.reset_nucleus_from_terminal(bytes, cx)
        {
            return;
        }
        {
            let mut term = self.terminal.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.view.cursor_hidden = false;
        self.view.viewport.follow_cursor();
        self.typed = Some(std::time::Instant::now());
        self.wrote |= bytes.contains(&b'\r');
        self.terminal.claim();
        self.terminal.write(bytes);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let image_paste =
            keys::plain_control(keystroke, "v") || (keystroke.key == "v" && keystroke.modifiers == Modifiers::alt());
        if image_paste && self.remote.is_some() && self.attach_clipboard(cx) {
            cx.stop_propagation();
            return;
        }
        if keys::CLIPBOARD_KEYS {
            if keys::plain_control(&event.keystroke, "c")
                && let Some(text) = self.terminal.selection_text()
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.terminal.term.lock().selection = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if keys::plain_control(&event.keystroke, "v") {
                cx.stop_propagation();
                self.paste_clipboard(window, cx);
                return;
            }
        }
        let mode = self.terminal.mode();
        if let Some(bytes) = keys::encode(&event.keystroke, mode, self.options(cx).option_as_meta) {
            cx.stop_propagation();
            if self.composing() {
                let modifiers = event.keystroke.modifiers;
                let text =
                    event.keystroke.key_char.clone().filter(|text| {
                        !modifiers.control && !modifiers.platform && !text.chars().any(char::is_control)
                    });
                self.compose(text.as_deref(), window, cx);
                return;
            }
            self.input(&bytes, cx);
        }
    }

    fn copy(&mut self, _: &commands::Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.terminal.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &commands::Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(window, cx);
    }

    fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(paths) = cx.read_from_clipboard().as_ref().and_then(crate::text_input::copied_files) {
            return self.type_paths(&paths, cx);
        }
        if self.remote.is_some() && self.attach_clipboard(cx) {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else { return };
        let bracketed = self.terminal.mode().contains(TermMode::BRACKETED_PASTE);
        if bracketed || self.exit.is_some() || !runs_on_paste(&text) || !self.options(cx).paste_warning {
            self.paste_text(&text, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Paste {} lines?", text.trim_end().lines().count()),
            Some(&paste_preview(&text)),
            &[PromptButton::ok("Paste"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn(async move |session, cx| {
            if answer.await == Ok(0) {
                let _ = session.update(cx, |session, cx| session.paste_text(&text, cx));
            }
        })
        .detach();
    }

    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = keys::paste(text, self.terminal.mode());
        self.input(&bytes, cx);
    }

    fn attach_clipboard(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else { return false };
        let entries = item.entries();
        if entries.iter().any(|entry| matches!(entry, ClipboardEntry::String(_))) {
            return false;
        }
        let session = cx.entity();
        let image = entries.iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.clone()),
            _ => None,
        });
        if let Some(image) = image {
            cx.defer(move |cx| crate::uplink::files::attach_image(session, image, cx));
            return true;
        }
        false
    }

    fn select_all(&mut self, _: &commands::SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        let mut term = self.terminal.term.lock();
        let top = -(term.grid().history_size() as i32);
        let bottom = term.grid().screen_lines() as i32 - 1;
        let last = term.grid().columns() - 1;
        let mut selection = Selection::new(SelectionType::Simple, GridPoint::new(Line(top), Column(0)), Side::Left);
        selection.update(GridPoint::new(Line(bottom), Column(last)), Side::Right);
        term.selection = Some(selection);
        drop(term);
        cx.notify();
    }

    fn clear(&mut self, _: &commands::Clear, _window: &mut Window, cx: &mut Context<Self>) {
        self.terminal.clear();
        cx.notify();
    }

    fn remote_files(&self, cx: &mut App) -> Option<crate::uplink::FileList> {
        let remote = self.remote.as_ref().filter(|remote| !remote.root.is_empty())?;
        crate::uplink::remote_actions::project_files(remote.key, std::path::Path::new(&remote.root), cx)
    }

    pub fn file_target(&self, token: &str, files: Option<&std::collections::HashSet<String>>) -> Option<Target> {
        let Some(remote) = &self.remote else { return links::classify(token, self.working_dir(), &self.project) };
        let root = crate::uplink::place::plain(std::path::Path::new(&remote.root));
        let root = std::path::Path::new(&root);
        let cwd = remote.cwd.as_deref().map(std::path::Path::new).unwrap_or(root);
        links::find(token, cwd, root, &|path| links::listed(root, files?, path))
    }

    fn link_at(&self, position: Point<Pixels>, files: Option<&std::collections::HashSet<String>>) -> Option<Link> {
        let (point, _) = grid_point(self, position)?;
        let term = self.terminal.term.lock();
        let grid = term.grid();
        let columns = grid.columns();
        let wraps = |line: i32| grid[Line(line)][Column(columns - 1)].flags.contains(Flags::WRAPLINE);
        let top = -(grid.history_size() as i32);
        let bottom = grid.screen_lines() as i32 - 1;
        let mut first = point.line.0;
        while first > top && wraps(first - 1) {
            first -= 1;
        }
        let mut last = point.line.0;
        while last < bottom && wraps(last) {
            last += 1;
        }
        let cells: Vec<GridPoint> = (first..=last)
            .flat_map(|line| (0..columns).map(move |column| GridPoint::new(Line(line), Column(column))))
            .collect();
        let index = (point.line.0 - first) as usize * columns + point.column.0;
        if let Some(link) = grid[point].hyperlink() {
            let same = |index: usize| grid[cells[index]].hyperlink().is_some_and(|other| other.id() == link.id());
            let mut start = index;
            while start > 0 && same(start - 1) {
                start -= 1;
            }
            let mut end = index;
            while end + 1 < cells.len() && same(end + 1) {
                end += 1;
            }
            let uri = link.uri().to_string();
            drop(term);
            let target = match uri.strip_prefix("file://") {
                Some(path) => self.file_target(path, files),
                None => Some(Target::Url(uri)),
            }?;
            return Some(Link { start: cells[start], end: cells[end], target });
        }
        let text: String = cells.iter().map(|&cell| grid[cell].c).collect();
        drop(term);
        let at = text.char_indices().nth(index)?.0;
        let found = links::located(&text, Some(at), &|token| self.file_target(token, files));
        let (range, _, target) = found.into_iter().find(|(range, ..)| range.contains(&at))?;
        let cell = |offset: usize| cells[text[..offset].chars().count()];
        let last = text[range.clone()].char_indices().next_back()?.0;
        Some(Link { start: cell(range.start), end: cell(range.start + last), target })
    }

    fn update_hover(&mut self, position: Point<Pixels>, modifiers: &gpui::Modifiers, cx: &mut Context<Self>) {
        let hover = if modifiers.secondary(cx) {
            let files = self.remote_files(cx);
            self.link_at(position, files.as_deref())
        } else {
            None
        };
        if hover != self.view.hover {
            self.view.preview = hover.as_ref().and_then(image_size);
            self.view.hover = hover;
            cx.notify();
        }
    }

    fn image_preview(&self, window: &Window, theme: &Theme) -> Option<AnyElement> {
        let link = self.view.hover.as_ref()?;
        let Target::File(path, _) = &link.target else { return None };
        let image = self.view.preview?;
        let (origin, cell) = self.view.layout?;
        let offset = self.terminal.term.lock().grid().display_offset() as i32;
        let x = origin.x + cell.width * link.start.column.0 as f32;
        let below = origin.y + cell.height * (link.end.line.0 + offset + 1) as f32;
        let above = origin.y + cell.height * (link.start.line.0 + offset) as f32;
        let viewport = window.viewport_size();
        let chrome = px(PREVIEW_MARGIN + PREVIEW_FRAME);
        let width = viewport.width - px(2.0 * PREVIEW_MARGIN + PREVIEW_FRAME);
        let down = fit(image, size(width, viewport.height - below - chrome));
        let up = fit(image, size(width, above - chrome));
        let (corner, y, shown) =
            if down.height >= up.height { (Anchor::TopLeft, below, down) } else { (Anchor::BottomLeft, above, up) };
        if shown.height < px(1.0) {
            return None;
        }
        let frame = div().p(px(4.0)).bg(theme.elevated).border_1().border_color(theme.border).child(
            img(nucli_core::thumbs::file(path, shown.width.into(), shown.height.into())).w(shown.width).h(shown.height),
        );
        let anchor = anchored()
            .anchor(corner)
            .position(point(x, y))
            .snap_to_window_with_margin(px(PREVIEW_MARGIN))
            .child(div().child(frame.appear("preview-appear", motion::FAST, px(0.0))));
        Some(deferred(anchor).with_priority(2).into_any_element())
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.terminal.claim() {
            cx.notify();
            return;
        }
        let wants_link = event.button == MouseButton::Right || event.modifiers.secondary(cx);
        let files = if wants_link { self.remote_files(cx) } else { None };
        if event.button == MouseButton::Left
            && event.modifiers.secondary(cx)
            && let Some(link) = self.link_at(event.position, files.as_deref())
        {
            self.view.link_clicked = true;
            match link.target {
                Target::Url(url) => cx.open_url(&url),
                Target::File(path, line) => cx.emit(SessionEvent::OpenPath(path, line)),
                Target::Folder(path) => cx.emit(SessionEvent::OpenFolder(path)),
            }
            return;
        }
        if reports_mouse(self, &event.modifiers) {
            if let Some(code) = button_code(event.button)
                && let Some(bytes) = mouse_report(self, code, event.position, true, &event.modifiers)
            {
                self.view.mouse_button = Some(code);
                self.terminal.write(&bytes);
            }
            return;
        }
        if event.button == MouseButton::Right
            && !event.modifiers.shift
            && self.options(cx).right_click == RightClick::Paste
        {
            self.paste_clipboard(window, cx);
            return;
        }
        if event.button == MouseButton::Right {
            let target = self.link_at(event.position, files.as_deref()).map(|link| link.target);
            cx.emit(SessionEvent::Menu(event.position, target));
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let Some((point, side)) = grid_point(self, event.position) else { return };
        let kind = match event.click_count {
            2 => SelectionType::Semantic,
            3.. => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let mut term = self.terminal.term.lock();
        if event.modifiers.shift
            && let Some(selection) = term.selection.as_mut()
        {
            selection.update(point, side);
        } else {
            term.selection = (kind != SelectionType::Simple).then(|| Selection::new(kind, point, side));
            if kind == SelectionType::Simple {
                term.selection = Some(Selection::new(kind, point, side));
            }
        }
        drop(term);
        self.view.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.update_hover(event.position, &event.modifiers, cx);
        if let Some(code) = self.view.mouse_button {
            if self.terminal.mode().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                && let Some(bytes) = mouse_report(self, code + 32, event.position, true, &event.modifiers)
            {
                self.terminal.write(&bytes);
            }
            return;
        }
        if !self.view.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((point, side)) = grid_point(self, event.position) else { return };
        if let Some(selection) = self.terminal.term.lock().selection.as_mut() {
            selection.update(point, side);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.view.link_clicked) {
            return;
        }
        if let Some(code) = self.view.mouse_button.take() {
            if let Some(bytes) = mouse_report(self, code, event.position, false, &event.modifiers) {
                self.terminal.write(&bytes);
            }
            return;
        }
        if std::mem::take(&mut self.view.selecting)
            && self.options(cx).copy_on_select
            && let Some(text) = self.terminal.selection_text()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        let empty = self.terminal.term.lock().selection.as_ref().is_some_and(|selection| selection.is_empty());
        if empty {
            self.terminal.term.lock().selection = None;
        }
        cx.notify();
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.view.focused = focused;
        self.view.cursor_hidden = false;
        if self.terminal.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.terminal.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
        cx.notify();
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(cell) = self.cell_size() else { return };
        let (mut columns, mut lines) = match event.delta {
            ScrollDelta::Pixels(delta) => (delta.x / cell.width, delta.y / cell.height),
            ScrollDelta::Lines(delta) => (delta.x, delta.y),
        };
        if self.remote.is_some() || self.view.viewport.overflows() {
            let viewport = &mut self.view.viewport;
            if event.modifiers.shift {
                if viewport.horizontal_overflow() {
                    columns += lines;
                    lines = 0.0;
                } else {
                    lines += columns;
                    columns = 0.0;
                }
            }
            if viewport.horizontal_overflow() && viewport.scroll_horizontal(columns) {
                cx.notify();
            }
        }
        self.view.scroll += lines * self.options(cx).scroll_speed();
        let whole = self.view.scroll.trunc() as i32;
        if whole == 0 {
            return;
        }
        self.view.scroll -= whole as f32;
        let mode = self.terminal.mode();
        let local_scroll = self.remote.as_ref().is_some_and(|remote| !remote.control)
            || (self.view.viewport.vertical_overflow() && (event.modifiers.alt || event.modifiers.shift));
        if !local_scroll && reports_mouse(self, &event.modifiers) {
            let code = if whole > 0 { 64 } else { 65 };
            for _ in 0..whole.unsigned_abs().min(10) {
                if let Some(bytes) = mouse_report(self, code, event.position, true, &event.modifiers) {
                    self.terminal.write(&bytes);
                }
            }
        } else if !local_scroll && mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let key: &[u8] = match (whole > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.terminal.write(&key.repeat(whole.unsigned_abs() as usize));
        } else {
            if self.remote.is_some() || self.view.viewport.overflows() {
                let mut term = self.terminal.term.lock();
                let history = term.grid().display_offset();
                let remaining = self.view.viewport.scroll_vertical(whole, history);
                term.scroll_display(Scroll::Delta(remaining));
            } else {
                self.terminal.scroll(Scroll::Delta(whole));
            }
            cx.notify();
        }
    }

    fn drop_paths(&mut self, paths: &ExternalPaths, _window: &mut Window, cx: &mut Context<Self>) {
        self.type_paths(paths.paths(), cx);
    }

    pub(crate) fn type_project_file(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if !crate::uplink::files::together(self, path, cx) {
            return crate::uplink::files::bring(path.to_path_buf(), cx, |session, file, cx| {
                session.type_paths(&[file], cx)
            });
        }
        self.paste_text(&format!("{} ", self.typed(&crate::paths::text(path))), cx);
    }

    pub(crate) fn typed(&self, path: &str) -> String {
        let known = |name: &String| {
            let name = crate::agents::command_name(name);
            crate::agents::KNOWN_SHELLS.contains(&name.as_str()).then_some(name)
        };
        let own = (self.kind != Kind::Agent && self.remote.is_none())
            .then(|| self.shell.clone().unwrap_or_else(crate::session::default_shell));
        let shell = self.foreground.iter().chain(&own).find_map(known);
        nucli_core::quoted::typed(path, shell.as_deref())
    }

    fn type_paths(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        if self.remote.is_some() {
            let (session, paths) = (cx.entity(), paths.to_vec());
            cx.defer(move |cx| crate::uplink::files::attach(session, paths, cx));
            return;
        }
        let text: Vec<String> =
            paths.iter().map(|path| self.typed(&crate::kept::lasting(path.clone()).to_string_lossy())).collect();
        if !text.is_empty() {
            self.paste_text(&format!("{} ", text.join(" ")), cx);
        }
    }
}

impl Render for Session {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.view.observing_focus {
            self.view.observing_focus = true;
            cx.on_focus(&self.focus, window, |session, window, cx| {
                session.focus_changed(true, cx);
                if session.composing() {
                    session.chat.focus(window, cx);
                }
            })
            .detach();
            cx.on_blur(&self.focus, window, |session, _, cx| session.focus_changed(false, cx)).detach();
        }
        self.follow_panel(window, cx);
        if self.chat.shown {
            return crate::chat::render(self, window, cx);
        }
        let theme = self.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
        let bar = self.find_bar(window, cx);
        let preview = self.image_preview(window, &theme);
        div()
            .relative()
            .size_full()
            .on_action(cx.listener(|session, _: &commands::Find, window, cx| session.open_find(window, cx)))
            .on_action(cx.listener(|session, _: &commands::FindNext, _, cx| session.find_step(1, cx)))
            .on_action(cx.listener(|session, _: &commands::FindPrevious, _, cx| session.find_step(-1, cx)))
            .child(self.terminal_area(window, cx))
            .children(bar)
            .children(preview)
            .into_any_element()
    }
}

impl Session {
    pub fn terminal_area(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = self.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
        let (across, down) = self.options(cx).padding.points();
        let focused = self.focus.is_focused(window);
        let pointer = if self.view.hover.is_some() { CursorStyle::PointingHand } else { CursorStyle::IBeam };
        div()
            .id(ElementId::Name(SharedString::from(format!("terminal-{}", self.id))))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.background)
            .px(px(across))
            .py(px(down))
            .cursor(pointer)
            .on_key_down(cx.listener(Self::key_down))
            .on_modifiers_changed(cx.listener(|session, event: &gpui::ModifiersChangedEvent, window, cx| {
                session.update_hover(window.mouse_position(), &event.modifiers, cx);
            }))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::clear))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll_wheel))
            .on_drop(cx.listener(Self::drop_paths))
            .on_drop(cx.listener(|session, drag: &crate::file_ops::DraggedPath, _, cx| {
                session.type_project_file(&drag.path, cx)
            }))
            .on_drop(cx.listener(|session, drag: &crate::file_view::DraggedFile, _, cx| {
                session.type_project_file(&drag.path(), cx)
            }))
            .child(TerminalElement { session: cx.entity(), focused })
    }
}

impl EntityInputHandler for Session {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _actual: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.view.marked.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.view.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view.marked = None;
        if self.composing() {
            self.compose(Some(text), window, cx);
            return;
        }
        if !text.is_empty() {
            self.input(text.as_bytes(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view.marked = Some(text.to_string()).filter(|text| !text.is_empty());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (origin, cell) = self.view.layout?;
        let cursor = self.terminal.cursor_line();
        let offset = self.terminal.term.lock().grid().display_offset() as i32;
        let position = point(
            origin.x + cell.width * cursor.column.0 as f32,
            origin.y + cell.height * (cursor.line.0 + offset) as f32,
        );
        Some(Bounds::new(position, cell))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_only_for_a_paste_that_runs_more_than_one_line() {
        assert!(!runs_on_paste("ls -l") && !runs_on_paste("ls -l\n") && !runs_on_paste("ls\r\n\r\n"));
        assert!(runs_on_paste("cd /tmp\nls") && runs_on_paste("a\rb"));
        assert_eq!(paste_preview("1\n2\n3\n4\n5\n6\n7\n8"), "1\n2\n3\n4\n5\n6\nand 2 more");
    }
}
