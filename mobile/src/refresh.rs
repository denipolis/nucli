use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, ScrollEvent, ScrollSource,
    StatefulInteractiveElement, Styled, TouchPhase, Window, div, point, px,
};
use nucli_core::theme::Theme;
use nucli_core::uplink::wire::Key;
use nucli_core::{icons, spinner};

use crate::device::age;
use crate::home::{Home, Screen, Section};
use crate::link::State;
use crate::{haptic, ui};

const FULL: f32 = 60.0;
const REST: f32 = 44.0;
const GIVE: f32 = 0.5;
const SETTLE: Duration = Duration::from_millis(220);
const SHOWN: Duration = Duration::from_millis(600);

pub struct Tug {
    held: bool,
    pulled: f32,
    from: f32,
    moved: Instant,
    pub busy: bool,
}

impl Default for Tug {
    fn default() -> Tug {
        Tug { held: false, pulled: 0.0, from: 0.0, moved: Instant::now(), busy: false }
    }
}

impl Tug {
    fn target(&self) -> f32 {
        if self.busy { REST } else { 0.0 }
    }

    fn offset(&self) -> f32 {
        if self.held {
            return self.pulled * GIVE;
        }
        let time = (self.moved.elapsed().as_secs_f32() / SETTLE.as_secs_f32()).min(1.0);
        self.from + (self.target() - self.from) * gpui::ease_out_quint()(time)
    }

    fn moving(&self) -> bool {
        !self.held && self.moved.elapsed() < SETTLE && self.from != self.target()
    }

    fn settle(&mut self, busy: bool) {
        self.from = self.offset();
        (self.held, self.busy, self.moved) = (false, busy, Instant::now());
    }

    fn drag(&mut self, phase: TouchPhase, by: f32, top: f32) -> bool {
        match phase {
            TouchPhase::Started => {
                self.held = !self.busy && top - by >= -1.0;
                self.pulled = by.max(0.0);
            }
            TouchPhase::Moved if self.held => self.pulled = (self.pulled + by).max(0.0),
            _ if self.held => self.settle(false),
            _ => {}
        }
        let full = self.held && self.pulled * GIVE >= FULL;
        if full {
            self.settle(true);
        }
        full
    }
}

impl Home {
    fn tugged(&mut self, key: Key, event: &ScrollEvent, cx: &mut Context<Self>) {
        if event.source != ScrollSource::Touch {
            return;
        }
        let by = f32::from(event.delta.pixel_delta(px(1.0)).y);
        let full = self.tug.drag(event.touch_phase, by, f32::from(self.scroll.offset().y));
        if self.tug.held && self.tug.pulled > 0.0 {
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        }
        if full {
            haptic::select();
            self.refresh(key, cx);
        }
        cx.notify();
    }

    pub fn refresh(&mut self, key: Key, cx: &mut Context<Self>) {
        if !self.tug.busy {
            self.tug.settle(true);
        }
        let checked = self.link.update(cx, |link, cx| link.check(key, cx));
        cx.spawn(async move |this, cx| {
            futures::join!(checked, cx.background_executor().timer(SHOWN));
            let _ = this.update(cx, |home, cx| {
                home.tug.settle(false);
                if home.link.read(cx).state(&key) == State::Online {
                    home.load(cx);
                    home.refresh_pane(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn pullable(
        &self,
        key: Key,
        body: AnyElement,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let offset = self.tug.offset();
        if self.tug.moving() {
            window.request_animation_frame();
        }
        let ring = (offset > 1.0).then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(offset))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.accent)
                .map(|this| match self.tug.busy {
                    true => this.child(spinner::spinner()),
                    false => this.opacity((offset / FULL).min(1.0)).child(icons::REFRESH),
                })
        });
        let body = div().flex_1().min_h_0().flex().flex_col().relative().top(px(offset)).child(body);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .relative()
            .overflow_hidden()
            .on_scroll(cx.listener(move |home, event, _, cx| home.tugged(key, event, cx)))
            .child(body)
            .children(ring)
    }

    pub fn away_strip(&self, key: Key, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let link = self.link.read(cx);
        let at = link.kept.get(&key).filter(|_| link.state(&key) == State::Offline)?.at;
        let trying = link.is_dialing(&key);
        Some(
            div()
                .id("away")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.0))
                .min_h(px(44.0))
                .pl(px(16.0))
                .pr(px(16.0))
                .bg(theme.surface)
                .border_b_1()
                .border_color(theme.border)
                .text_size(ui::small())
                .active(|style| style.bg(theme.hover))
                .child(div().flex_none().text_color(theme.orange).child(icons::DISCONNECT))
                .child(div().flex_1().min_w_0().truncate().child(format!("Offline, last update {}", age(at))))
                .child(match trying {
                    true => div().text_color(theme.accent).child(spinner::spinner()),
                    false => div().text_color(theme.accent).child("Try again"),
                })
                .on_click(cx.listener(move |home, _, _, cx| home.link.update(cx, |link, cx| link.retry(&key, cx))))
                .into_any_element(),
        )
    }

    fn page_key(&self, cx: &Context<Self>) -> Option<Key> {
        match &self.screen {
            Screen::Main => self.here(cx).map(|(key, _)| key),
            Screen::Tab { key, .. }
            | Screen::Project { key, .. }
            | Screen::History { key, .. }
            | Screen::Folders { key, .. }
            | Screen::File { key, .. }
            | Screen::Diff { key, .. } => Some(*key),
            _ => None,
        }
    }

    pub fn came_back(&mut self, cx: &mut Context<Self>) {
        let away = self.page_key(cx).is_some_and(|key| self.link.read(cx).state(&key) != State::Online);
        if std::mem::replace(&mut self.away, away) && !away {
            self.load(cx);
            self.refresh_pane(cx);
        }
    }

    pub fn pulls(&self, section: Section) -> bool {
        section != Section::Nucleus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_pull_from_the_top_refreshes_once() {
        let mut tug = Tug::default();
        assert!(!tug.drag(TouchPhase::Started, 4.0, 4.0));
        assert!(!tug.drag(TouchPhase::Moved, 60.0, 60.0));
        assert!(tug.drag(TouchPhase::Moved, 70.0, 70.0));
        assert!(tug.busy && !tug.drag(TouchPhase::Moved, 200.0, 200.0));
        assert!(!tug.drag(TouchPhase::Ended, 0.0, 0.0) && tug.busy);
    }

    #[test]
    fn a_short_pull_or_one_from_below_does_nothing() {
        let mut tug = Tug::default();
        tug.drag(TouchPhase::Started, 4.0, 4.0);
        tug.drag(TouchPhase::Moved, 30.0, 30.0);
        assert!(!tug.drag(TouchPhase::Ended, 0.0, 0.0) && !tug.busy);
        assert!(!tug.drag(TouchPhase::Started, 5.0, -300.0));
        assert!(!tug.drag(TouchPhase::Moved, 900.0, 600.0) && !tug.busy);
    }
}
