use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use gpui::prelude::FluentBuilder;
use gpui::{
    Bounds, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ParentElement, Pixels, Render, StatefulInteractiveElement, Styled, Window, canvas, div,
    fill, px, size,
};

use crate::video::{Details, Player, Sound};
use crate::{icons, ui};

const STEP: f64 = 5.0;
const UNSEEN: u32 = 10;
const BAR: f32 = 4.0;

pub struct VideoView {
    path: PathBuf,
    modified: Option<SystemTime>,
    bytes: u64,
    focus: Option<FocusHandle>,
    player: Player,
    started: bool,
    polling: bool,
    unseen: Rc<Cell<u32>>,
    bar: Rc<Cell<Bounds<Pixels>>>,
    resume: Option<bool>,
}

impl VideoView {
    pub fn new(path: &Path, focus: Option<FocusHandle>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view, cx| view.player.release(cx)).detach();
        let meta = std::fs::metadata(path).ok();
        VideoView {
            path: path.to_path_buf(),
            modified: meta.as_ref().and_then(|meta| meta.modified().ok()),
            bytes: meta.map_or(0, |meta| meta.len()),
            focus,
            player: Player::open(path),
            started: false,
            polling: false,
            unseen: Default::default(),
            bar: Default::default(),
            resume: None,
        }
    }

    pub fn shows(&self, path: &Path, modified: Option<SystemTime>) -> bool {
        self.path == path && self.modified == modified
    }

    pub fn details(&self) -> Option<Details> {
        self.player.details()
    }

    pub fn error(&self) -> Option<&str> {
        self.player.error.as_deref()
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player.poll(window) {
            self.unseen.set(self.unseen.get() + 1);
            cx.notify();
        }
        if self.unseen.get() > UNSEEN {
            self.player.pause();
        }
        self.polling = self.player.busy();
        match self.polling {
            true => cx.on_next_frame(window, Self::poll),
            false => cx.notify(),
        }
    }

    pub fn time(&self) -> f64 {
        self.player.time()
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.player.pause();
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.player.playing() {
            self.player.pause();
        } else {
            self.unseen.set(0);
            self.player.play();
            self.started = true;
        }
        cx.notify();
    }

    fn seek(&mut self, time: f64, cx: &mut Context<Self>) {
        self.player.seek(time);
        self.started = true;
        cx.notify();
    }

    fn step(&mut self, by: f64, cx: &mut Context<Self>) {
        self.seek(self.player.time() + by, cx);
    }

    fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        self.player.toggle_sound();
        cx.notify();
    }

    fn seek_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let (bar, Some(details)) = (self.bar.get(), self.details()) else { return };
        let part = f32::from(x - bar.origin.x) / f32::from(bar.size.width).max(1.0);
        self.seek(part.clamp(0.0, 1.0) as f64 * details.duration, cx);
    }

    fn grab(&mut self, x: Pixels, cx: &mut Context<Self>) {
        self.resume = Some(self.player.playing());
        self.player.pause();
        self.seek_to(x, cx);
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.resume.take() == Some(true) {
            self.player.play();
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "space" => self.toggle(cx),
            "left" => self.step(-STEP, cx),
            "right" => self.step(STEP, cx),
            "m" => self.toggle_sound(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn picture(&self) -> impl IntoElement + use<> {
        let (picture, details, unseen) = (self.player.picture.clone(), self.details(), self.unseen.clone());
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                unseen.set(0);
                let (Some(picture), Some(details)) = (picture, details) else { return };
                let natural = size((details.width as i32).into(), (details.height as i32).into());
                picture.paint(ObjectFit::Contain.get_bounds(bounds, natural), window);
            },
        )
        .size_full()
    }

    fn seek_bar(&self, details: Details, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = ui::theme(cx);
        let done = (self.player.time() / details.duration) as f32;
        let (shared, view, held) = (self.bar.clone(), cx.entity(), self.resume.is_some());
        div()
            .id("video-seek")
            .h(px(BAR * 3.0))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| view.grab(event.position.x, cx)),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds: Bounds<Pixels>, _, window, _| {
                        shared.set(bounds);
                        let mut line = bounds;
                        line.origin.y += px(BAR);
                        line.size.height = px(BAR);
                        window.paint_quad(fill(line, theme.border));
                        line.size.width *= done;
                        window.paint_quad(fill(line, theme.accent));
                        if !held {
                            return;
                        }
                        let moved = view.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase.capture() {
                                moved.update(cx, |view, cx| match event.pressed_button {
                                    Some(MouseButton::Left) => view.seek_to(event.position.x, cx),
                                    _ => view.let_go(cx),
                                });
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase.capture() {
                                view.update(cx, |view, cx| view.let_go(cx));
                            }
                        });
                    },
                )
                .size_full(),
            )
    }

    fn footer(&self, details: Option<Details>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = ui::theme(cx);
        let button = |id: &'static str, glyph: &'static str, tip: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px(px(5.0))
                .hover(|style| style.text_color(theme.accent))
                .tooltip(ui::tooltip(tip))
                .child(glyph)
        };
        let (glyph, tip) = match self.player.playing() || self.resume == Some(true) {
            true => (icons::PAUSE, "Pause (space)"),
            false => (icons::PLAY, "Play (space)"),
        };
        let (sound, sound_tip) = match self.player.muted() {
            true => (icons::SOUND_OFF, "Turn sound on (m)"),
            false => (icons::SOUND, "Turn sound off (m)"),
        };
        div()
            .flex()
            .items_center()
            .px(px(10.0))
            .border_t_1()
            .border_color(theme.border)
            .text_color(theme.muted)
            .child(div().flex_1().min_w_0().truncate().child(summary(details, self.bytes)))
            .when_some(details, |this, details| {
                let time = format!("{} / {}", clock(self.player.time()), clock(details.duration));
                this.child(div().flex_none().px(px(5.0)).child(time))
                    .child(
                        button("video-back", icons::BACK_5, "Back 5 seconds (left)")
                            .on_click(cx.listener(|view, _, _, cx| view.step(-STEP, cx))),
                    )
                    .child(button("video-play", glyph, tip).on_click(cx.listener(|view, _, _, cx| view.toggle(cx))))
                    .child(
                        button("video-forward", icons::FORWARD_5, "Forward 5 seconds (right)")
                            .on_click(cx.listener(|view, _, _, cx| view.step(STEP, cx))),
                    )
                    .when(details.sound == Sound::Plays, |this| {
                        this.child(
                            button("video-sound", sound, sound_tip)
                                .on_click(cx.listener(|view, _, _, cx| view.toggle_sound(cx))),
                        )
                    })
            })
    }
}

pub fn clock(seconds: f64) -> String {
    let seconds = seconds as u64;
    match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

fn summary(details: Option<Details>, bytes: u64) -> String {
    let weight = crate::file_view::human_size(bytes);
    let Some(details) = details else { return weight };
    let sound = match details.sound {
        Sound::Plays => "",
        Sound::Silent => "  no sound",
        Sound::Unsupported => "  install FFplay for sound",
    };
    format!("{}×{}  {weight}{sound}", details.width, details.height)
}

impl Render for VideoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        if !self.polling && self.player.busy() {
            self.polling = true;
            cx.on_next_frame(window, Self::poll);
        }
        let error = self.player.error.clone();
        let Some(focus) = &self.focus else { return div().size_full().child(self.picture()) };
        let details = self.details().filter(|_| error.is_none());
        let ready = self.player.picture.is_some() && !self.started;
        div()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .id("video-picture")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(details.is_some(), |this| {
                        this.cursor_pointer().on_click(cx.listener(|view, _, _, cx| view.toggle(cx)))
                    })
                    .map(|this| match error {
                        Some(reason) => this.p(px(12.0)).text_color(theme.faint).child(reason),
                        None => this.child(self.picture()),
                    })
                    .when(ready, |this| {
                        this.child(
                            div().absolute().inset_0().flex().items_center().justify_center().child(
                                div()
                                    .px(px(20.0))
                                    .py(px(10.0))
                                    .bg(theme.accent)
                                    .text_color(theme.on_accent)
                                    .child(icons::PLAY),
                            ),
                        )
                    }),
            )
            .children(details.map(|details| self.seek_bar(details, cx)))
            .child(self.footer(details, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_times_and_details() {
        assert_eq!((clock(0.9), clock(128.4), clock(3725.0)), ("0:00".into(), "2:08".into(), "1:02:05".into()));
        let details = Details { width: 1920, height: 1080, duration: 8.0, sound: Sound::Silent };
        assert_eq!(summary(Some(details), 2048), "1920×1080  2.0 KB  no sound");
        assert_eq!(summary(None, 12), "12 B");
    }
}
