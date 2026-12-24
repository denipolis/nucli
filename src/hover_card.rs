use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, deferred, div, relative,
};

const SWITCH: Duration = Duration::from_millis(150);
const LEAVE: Duration = Duration::from_millis(300);

pub struct HoverCard {
    window: AnyWindowHandle,
    shown: Option<SharedString>,
    row: Option<SharedString>,
    card: bool,
    wait: Option<Task<()>>,
    escape: Option<Subscription>,
}

impl HoverCard {
    pub fn new(window: &Window) -> Self {
        HoverCard { window: window.window_handle(), shown: None, row: None, card: false, wait: None, escape: None }
    }

    pub fn shown(&self) -> Option<&SharedString> {
        self.shown.as_ref()
    }

    pub fn over_row(&mut self, key: SharedString, inside: bool, cx: &mut Context<Self>) {
        if inside {
            self.row = Some(key);
        } else if self.row.as_ref() == Some(&key) {
            self.row = None;
        }
        self.settle(cx);
    }

    fn over_card(&mut self, inside: bool, cx: &mut Context<Self>) {
        self.card = inside;
        self.settle(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.row = None;
        self.show(None, cx);
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let wanted = if self.card { self.shown.clone() } else { self.row.clone() };
        if wanted == self.shown {
            self.wait = None;
        } else if self.shown.is_none() {
            self.show(wanted, cx);
        } else {
            let delay = if wanted.is_some() { SWITCH } else { LEAVE };
            self.wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |this, cx| this.show(wanted, cx));
            }));
        }
    }

    fn show(&mut self, key: Option<SharedString>, cx: &mut Context<Self>) {
        self.wait = None;
        self.card = false;
        self.escape = key.is_some().then(|| {
            let (this, window) = (cx.weak_entity(), self.window);
            cx.intercept_keystrokes(move |event, current, cx| {
                let plain = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
                if plain && current.window_handle() == window {
                    cx.stop_propagation();
                    let _ = this.update(cx, |this, cx| this.close(cx));
                }
            })
        });
        self.shown = key;
        cx.notify();
    }
}

pub fn card(peek: &Entity<HoverCard>, content: impl IntoElement) -> AnyElement {
    let (hover, out) = (peek.clone(), peek.clone());
    let card = div()
        .id("peek")
        .occlude()
        .on_hover(move |inside, _, cx| hover.update(cx, |peek, cx| peek.over_card(*inside, cx)))
        .on_mouse_down_out(move |_, _, cx| {
            out.update(cx, |peek, cx| {
                if peek.row.is_none() {
                    peek.close(cx)
                }
            })
        })
        .child(content);
    div().absolute().left_0().right_0().bottom(relative(1.0)).child(deferred(card).with_priority(1)).into_any_element()
}

#[cfg(test)]
mod tests;
