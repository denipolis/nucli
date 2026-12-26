use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Bounds, ContentMask, Context, CursorStyle, Entity, EventEmitter, FocusHandle,
    Focusable, ImgResourceLoader, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, RenderImage, Resource,
    StatefulInteractiveElement, Styled, Subscription, Window, black, canvas, div, fill, point, px, rgb, size,
};

use super::export::{Job, Source, clock};
use super::paint::Place;
use super::{COLORS, Form, History, Mark, Page, Spot, Tool, area, export, labels, paint, same_moment, shapes};
use crate::session::Session;
use crate::settings::ChatSend;
use crate::text_input::{InputEvent, TextInput};
use crate::video::{self, Details, Player};
use crate::{icons, ui};

const CLICK: f32 = 4.0;
const CELLS: usize = 12;
const STRIP: f32 = 40.0;
const FLAG: f32 = 8.0;
const HANDLE: f32 = 6.0;
const REACH: f32 = 9.0;
const SHORTEST_CUT: f64 = 0.2;
const STEP: f64 = 1.0;
const SMALL_STEP: f64 = 0.1;
const MOST_ZOOM: f32 = 2.0;
const LABEL_WIDTH: f32 = 260.0;
const COLOR_NAMES: [&str; 3] = ["Red", "Yellow", "Blue"];

mod look;

pub use look::address;

#[derive(Clone, Default)]
pub struct Draft {
    pub source: PathBuf,
    pub files: Vec<PathBuf>,
    pub page: Page,
    pub message: String,
    pub sent: bool,
}

impl Draft {
    pub fn of(&self, path: &Path) -> bool {
        !self.sent && self.source == path || self.files.iter().any(|file| file == path)
    }
}

pub struct Outcome {
    pub draft: Draft,
    pub send: bool,
}

pub enum MarkupEvent {
    Close,
    Choose(Point<Pixels>),
    Done(Outcome),
}

#[derive(Clone, Copy, PartialEq)]
enum Held {
    Draw,
    Seek,
    From,
    To,
}

struct Film {
    player: Player,
    start: Option<f64>,
    polling: bool,
    resume: bool,
    bar: Rc<Cell<Bounds<Pixels>>>,
    cells: Vec<Option<Arc<RenderImage>>>,
    asked: bool,
}

struct Editing {
    mark: usize,
    fresh: bool,
    before: String,
    input: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

pub struct MarkupView {
    pub draft: Draft,
    pub target: Option<Entity<Session>>,
    pub chip: bool,
    focus: FocusHandle,
    history: History,
    tool: Tool,
    color: u32,
    picture: Option<Arc<RenderImage>>,
    film: Option<Film>,
    held: Option<Held>,
    spots: Vec<Spot>,
    pressed: Point<Pixels>,
    editing: Option<Editing>,
    message: Entity<TextInput>,
    place: Rc<Cell<Place>>,
    saving: bool,
    error: Option<String>,
    _subscription: Subscription,
}

impl EventEmitter<MarkupEvent> for MarkupView {}

impl MarkupView {
    pub fn plays(&self) -> bool {
        self.film.is_some()
    }

    pub fn new(draft: Draft, start: Option<f64>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view, cx| {
            let Some(film) = &mut view.film else { return };
            film.player.release(cx);
            for cell in film.cells.drain(..).flatten() {
                cx.drop_image(cell, None);
            }
        })
        .detach();
        let text = draft.message.clone();
        let message = cx.new(|cx| {
            let mut input = TextInput::new("say what to do, for example: fix 1", cx).multiline().with_text(&text);
            input.max_lines = 5.0;
            input
        });
        let subscription = cx.subscribe_in(&message, window, |view, message, event, window, cx| match event {
            InputEvent::Submit if view.send_key(cx) == ChatSend::ModifierEnter => {
                message.update(cx, |message, cx| message.insert("\n", cx))
            }
            InputEvent::Submit => view.finish(true, cx),
            InputEvent::Cancel | InputEvent::NextField => window.focus(&view.focus, cx),
            _ => cx.notify(),
        });
        let film = video::is_video(&draft.source).then(|| Film {
            player: Player::open(&draft.source),
            start,
            polling: false,
            resume: false,
            bar: Default::default(),
            cells: Vec::new(),
            asked: false,
        });
        MarkupView {
            history: History::new(draft.page.clone()),
            draft,
            target: None,
            chip: false,
            focus: cx.focus_handle(),
            tool: Tool::Box,
            color: COLORS[0],
            picture: None,
            film,
            held: None,
            spots: Vec::new(),
            pressed: Default::default(),
            editing: None,
            message,
            place: Default::default(),
            saving: false,
            error: None,
            _subscription: subscription,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn put_away(&mut self, cx: &mut Context<Self>) -> Draft {
        self.commit(cx);
        if let Some(film) = &mut self.film {
            film.player.pause();
        }
        self.draft.page = self.history.page.clone();
        self.draft.message = self.message.read(cx).text.clone();
        self.draft.clone()
    }

    fn send_key(&self, cx: &App) -> ChatSend {
        self.target.as_ref().map(|target| target.read(cx).chat_settings(cx).send).unwrap_or_default()
    }

    fn details(&self) -> Option<Details> {
        self.film.as_ref()?.player.details()
    }

    fn natural(&self) -> Option<Spot> {
        match &self.film {
            Some(_) => self.details().map(|details| point(details.width as f32, details.height as f32)),
            None => self.picture.as_ref().map(|picture| {
                let size = picture.size(0);
                point(size.width.0 as f32, size.height.0 as f32)
            }),
        }
    }

    fn moment(&self) -> Option<f64> {
        self.film.as_ref().map(|film| film.player.time())
    }

    fn cut(&self) -> (f64, f64) {
        let duration = self.details().map_or(0.0, |details| details.duration);
        self.history.page.cut.unwrap_or((0.0, duration))
    }

    fn shown_page(&self) -> Page {
        let mut page = self.history.page.clone();
        if self.tool == Tool::Crop {
            page.crop = None;
        }
        page.marks.extend(self.drawn());
        page
    }

    fn drawn(&self) -> Option<Mark> {
        if self.held != Some(Held::Draw) {
            return None;
        }
        let (from, to) = (*self.spots.first()?, *self.spots.last()?);
        let form = match self.tool {
            Tool::Box => Form::Box(area(from, to)),
            Tool::Arrow => Form::Arrow(from, to),
            Tool::Pen => Form::Pen(self.spots.clone()),
            Tool::Hide => Form::Hide(area(from, to)),
            Tool::Text | Tool::Crop => return None,
        };
        let at = if self.tool == Tool::Hide { None } else { self.moment() };
        Some(Mark { form, color: self.color, label: String::new(), at })
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        window.prevent_default();
        window.focus(&self.focus, cx);
        let Some(natural) = self.natural().filter(|_| !self.saving) else { return };
        if let Some(film) = &mut self.film {
            film.player.pause();
        }
        self.error = None;
        let spot = self.place.get().spot(event.position);
        let page = self.shown_page();
        let labels = labels(&page, natural, self.moment());
        if let Some(label) = labels.iter().rev().find(|label| label.area.contains(&spot)) {
            self.edit(label.mark, false, window, cx);
            return;
        }
        let frame = page.frame(natural);
        if self.tool == Tool::Text {
            if frame.contains(&spot) {
                self.history.remember();
                let mark = Mark { form: Form::Text(spot), color: self.color, label: String::new(), at: self.moment() };
                self.history.page.marks.push(mark);
                self.edit(self.history.page.marks.len() - 1, true, window, cx);
            }
            return;
        }
        self.pressed = event.position;
        self.spots = vec![spot.clamp(&frame.origin, &frame.bottom_right())];
        self.held = Some(Held::Draw);
        cx.notify();
    }

    fn drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.held {
            Some(Held::Draw) => {
                let Some(natural) = self.natural() else { return };
                let frame = self.shown_page().frame(natural);
                let spot = self.place.get().spot(position).clamp(&frame.origin, &frame.bottom_right());
                match self.tool {
                    Tool::Pen => self.spots.push(spot),
                    _ => {
                        self.spots.truncate(1);
                        self.spots.push(spot);
                    }
                }
            }
            Some(held) => self.scrub(held, position.x),
            None => return,
        }
        cx.notify();
    }

    fn release(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let held = self.held;
        cx.notify();
        if held != Some(Held::Draw) {
            self.held = None;
            if let Some(film) = &mut self.film
                && std::mem::take(&mut film.resume)
            {
                film.player.play();
            }
            if matches!(held, Some(Held::From | Held::To)) {
                self.settle_cut();
            }
            return;
        }
        let moved = position - self.pressed;
        let click = f32::from(moved.x).hypot(f32::from(moved.y)) < CLICK;
        let mark = self.drawn().filter(|_| !click);
        self.held = None;
        let spots = std::mem::take(&mut self.spots);
        if self.tool == Tool::Crop {
            let crop = match (spots.first(), spots.last()) {
                (Some(from), Some(to)) if !click => Some(area(*from, *to)),
                _ => None,
            };
            if crop.is_some_and(|crop| crop.size.width < 8.0 || crop.size.height < 8.0) {
                return;
            }
            if crop != self.history.page.crop {
                self.history.remember();
                self.history.page.crop = crop;
            }
            self.tool = Tool::Box;
            return;
        }
        if let Some(mark) = mark {
            let labelled = mark.labelled();
            self.history.remember();
            self.history.page.marks.push(mark);
            if labelled {
                self.edit(self.history.page.marks.len() - 1, true, window, cx);
            }
        }
    }

    fn edit(&mut self, mark: usize, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(known) = self.history.page.marks.get(mark) else { return };
        let before = known.label.clone();
        let text = before.clone();
        let hint = if known.numbered() { "what is wrong here" } else { "text" };
        let input = cx.new(|cx| TextInput::new(hint, cx).with_text(&text));
        let events = cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
            InputEvent::Submit | InputEvent::Cancel | InputEvent::NextField => {
                view.commit(cx);
                window.focus(&view.focus, cx);
            }
            _ => cx.notify(),
        });
        input.update(cx, |input, cx| input.move_to_end(cx));
        let focus = input.read(cx).focus_handle(cx);
        let left = cx.on_blur(&focus, window, |view, _, cx| view.commit(cx));
        window.focus(&focus, cx);
        self.editing = Some(Editing { mark, fresh, before, input, _subscriptions: [events, left] });
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        cx.notify();
        let text = editing.input.read(cx).text.trim().to_string();
        let Some(mark) = self.history.page.marks.get(editing.mark) else { return };
        if text.is_empty() && !mark.numbered() {
            match editing.fresh {
                true => self.history.forget(),
                false => self.remove(editing.mark),
            }
        } else if text != editing.before {
            if !editing.fresh {
                self.history.remember();
            }
            self.history.page.marks[editing.mark].label = text;
        }
    }

    fn remove(&mut self, mark: usize) {
        self.history.remember();
        self.history.page.marks.remove(mark);
    }

    fn step_history(&mut self, back: bool, cx: &mut Context<Self>) {
        self.commit(cx);
        self.history.step(back);
        cx.notify();
    }

    fn pick(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.commit(cx);
        self.tool = tool;
        cx.notify();
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let (from, to) = self.cut();
        let Some(film) = &mut self.film else { return };
        if film.player.playing() {
            film.player.pause();
        } else {
            let time = film.player.time();
            if time < from || time >= to - video::LAST_FRAME {
                film.player.seek(from);
            }
            film.player.play();
        }
        cx.notify();
    }

    fn jump(&mut self, by: f64, cx: &mut Context<Self>) {
        self.commit(cx);
        if let Some(film) = &mut self.film {
            let time = film.player.time() + by;
            film.player.seek(time);
        }
        cx.notify();
    }

    fn grab(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        window.focus(&self.focus, cx);
        let (Some(details), (from, to)) = (self.details(), self.cut()) else { return };
        let Some(film) = &mut self.film else { return };
        let near = |time: f64| f32::from(x - at(film.bar.get(), time, details.duration)).abs();
        let held = match (near(from), near(to)) {
            (left, right) if left.min(right) > REACH => Held::Seek,
            (left, right) if left < right || left == right && from > 0.0 => Held::From,
            _ => Held::To,
        };
        film.resume = held == Held::Seek && film.player.playing();
        film.player.pause();
        if held != Held::Seek {
            self.history.remember();
        }
        self.held = Some(held);
        self.scrub(held, x);
        cx.notify();
    }

    fn scrub(&mut self, held: Held, x: Pixels) {
        let Some(details) = self.details() else { return };
        let (from, to) = self.cut();
        let moments = self.history.page.moments();
        let Some(film) = &mut self.film else { return };
        let bar = film.bar.get();
        let part = f32::from(x - bar.left()) / f32::from(bar.size.width).max(1.0);
        let time = part.clamp(0.0, 1.0) as f64 * details.duration;
        let shortest = SHORTEST_CUT.min(details.duration);
        let time = match held {
            Held::From => time.min(to - shortest).max(0.0),
            Held::To => time.max(from + shortest).min(details.duration),
            _ => {
                let close = |moment: &&f64| f32::from(x - at(bar, **moment, details.duration)).abs() <= FLAG;
                moments.iter().find(close).copied().unwrap_or(time)
            }
        };
        film.player.seek(time);
        match held {
            Held::From => self.history.page.cut = Some((time, to)),
            Held::To => self.history.page.cut = Some((from, time)),
            _ => {}
        }
    }

    fn settle_cut(&mut self) {
        let Some(details) = self.details() else { return };
        let (from, to) = self.cut();
        if from <= 0.0 && to >= details.duration {
            self.history.page.cut = None;
        }
        self.history.settle();
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (_, to) = self.cut();
        let Some(film) = &mut self.film else { return };
        if film.player.poll(window) {
            cx.notify();
        }
        if film.player.details().is_some()
            && let Some(start) = film.start.take()
        {
            film.player.seek(start);
        }
        if film.player.playing() && self.history.page.cut.is_some() && film.player.time() >= to {
            film.player.pause();
            film.player.seek(to);
        }
        film.polling = film.player.busy();
        match film.polling {
            true => cx.on_next_frame(window, Self::poll),
            false => cx.notify(),
        }
        self.read_cells(cx);
    }

    fn read_cells(&mut self, cx: &mut Context<Self>) {
        let (Some(details), Some(film)) = (self.details(), &mut self.film) else { return };
        if std::mem::replace(&mut film.asked, true) {
            return;
        }
        let path = self.draft.source.clone();
        let time = move |cell: usize| (cell as f64 + 0.5) * details.duration / CELLS as f64;
        cx.spawn(async move |view, cx| {
            let cells = cx.background_executor().spawn(async move {
                let times: Vec<f64> = (0..CELLS).map(time).collect();
                let stills = video::stills(&path, &times, 240);
                stills.into_iter().map(|still| still.map(export::render)).collect::<Vec<_>>()
            });
            let cells = cells.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(film) = &mut view.film {
                    film.cells = cells;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(&mut self, send: bool, cx: &mut Context<Self>) {
        if self.saving || self.target.is_none() {
            return;
        }
        self.put_away(cx);
        let source = match (self.details(), &self.picture) {
            (Some(details), _) => Source::Video(details),
            (None, Some(picture)) => Source::Picture(picture.clone()),
            _ => return,
        };
        self.saving = true;
        self.error = None;
        let job = Job { path: self.draft.source.clone(), page: self.draft.page.clone(), source };
        cx.spawn(async move |view, cx| {
            let files = cx.background_executor().spawn(async move { export::run(job) }).await;
            let _ = view.update(cx, |view, cx| {
                view.saving = false;
                match files {
                    Ok(files) => {
                        let draft = Draft { files, sent: send, ..view.draft.clone() };
                        cx.emit(MarkupEvent::Done(Outcome { draft, send }));
                    }
                    Err(reason) => view.error = Some(reason),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let held = keys.modifiers;
        if held.secondary(cx) && keys.key == "enter" {
            self.finish(true, cx);
        } else if !self.focus.is_focused(window) {
            return;
        } else if held.secondary(cx) && keys.key == "z" {
            self.step_history(!held.shift, cx);
        } else if held.control || held.platform || held.alt {
            return;
        } else {
            let step = if held.shift { SMALL_STEP } else { STEP };
            let number = keys.key.parse::<usize>().ok().and_then(|number| number.checked_sub(1));
            match keys.key.as_str() {
                "escape" => cx.emit(MarkupEvent::Close),
                "tab" | "enter" => self.write("", window, cx),
                "space" if self.film.is_some() => self.toggle_play(cx),
                "left" if self.film.is_some() => self.jump(-step, cx),
                "right" if self.film.is_some() => self.jump(step, cx),
                _ => match (number, &keys.key_char) {
                    (Some(tool), _) if tool < Tool::ALL.len() => self.pick(Tool::ALL[tool], cx),
                    (Some(color), _) if color < Tool::ALL.len() + COLORS.len() => {
                        self.color = COLORS[color - Tool::ALL.len()];
                        cx.notify();
                    }
                    (None, Some(text)) if !text.trim().is_empty() && !text.contains(char::is_control) => {
                        let text = text.clone();
                        self.write(&text, window, cx)
                    }
                    _ => return,
                },
            }
        }
        cx.stop_propagation();
    }

    fn write(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        let focus = self.message.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if !text.is_empty() {
            self.message.update(cx, |message, cx| message.insert(text, cx));
        }
    }
}

fn at(bar: Bounds<Pixels>, time: f64, duration: f64) -> Pixels {
    bar.left() + bar.size.width * (time / duration).clamp(0.0, 1.0) as f32
}
