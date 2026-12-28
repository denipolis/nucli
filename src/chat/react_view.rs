use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, Context, Div, InteractiveElement, MouseButton, ParentElement, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, point, px,
};
use nucli_core::react::{self, Kept, Placed, Reaction};

use super::{Chat, Look, enter};
use crate::messages::{Message, Role, command, turns};
use crate::session::{Activity, Session};
use crate::{motion, ui};

const CORNER: f32 = 1.1;
const INSIDE: f32 = 6.0;
const HANG: f32 = 0.38;
const REACH: f32 = 4.0;
const BADGE: f32 = 0.55;
const OVER: f32 = 0.6;
const DROP: f32 = 0.38;
const ABOVE: Point<Pixels> = point(px(150.0), px(62.0));

#[derive(Clone, Copy)]
pub struct Mark {
    emoji: &'static str,
    waits: bool,
}

pub type Marks = HashMap<usize, Mark>;

pub fn marks(placed: &Placed) -> Marks {
    placed.shown.iter().map(|(at, emoji)| (*at, Mark { emoji, waits: false })).collect()
}

fn reactable(message: &Message) -> bool {
    message.role == Role::Assistant && !message.error && !message.text.is_empty()
}

impl Chat {
    pub(crate) fn marks(&self) -> Marks {
        let mut marks = marks(&self.placed);
        let seats = self.reactions.seats().iter();
        marks.extend(seats.map(|seat| (seat.row, Mark { emoji: seat.emoji, waits: !seat.sent })));
        marks
    }

    pub(super) fn place(&mut self, loaded: bool) -> Vec<usize> {
        let reacted = self.messages.iter().any(|message| !message.reactions.is_empty());
        let placed = if reacted { react::place(&turns(&self.messages)) } else { Placed::default() };
        let old = std::mem::replace(&mut self.placed, std::rc::Rc::new(placed));
        let mut changed: Vec<usize> = self
            .placed
            .shown
            .iter()
            .filter(|(at, emoji)| old.shown.get(at) != Some(emoji))
            .map(|(at, _)| *at)
            .collect();
        for at in changed.iter().filter(|at| loaded && self.messages[**at].role == Role::User) {
            self.entering.start(enter::Part::Reaction(*at));
        }
        changed.extend(self.reactions.follow(&turns(&self.messages), &self.placed));
        changed
    }

    pub(super) fn remeasure(&self, messages: &[usize]) {
        let Some(list) = &self.list else { return };
        for (row, _) in self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row, super::Row::Message(at) if messages.contains(at)))
        {
            list.remeasure_items(row..row + 1);
        }
    }

    pub fn keep_reactions(&mut self, kept: Vec<Kept>) {
        let changed = self.reactions.set(kept.into_iter().filter_map(Kept::checked).collect(), &turns(&self.messages));
        self.remeasure(&changed);
    }

    fn change_reaction(&mut self, kept: Kept, on: bool) {
        let changed = self.reactions.change(kept, on, &turns(&self.messages));
        self.remeasure(&changed);
    }
}

impl Session {
    pub(crate) fn can_react(&self) -> bool {
        (self.is_running() || self.nucleus)
            && self.chat.capable
            && self.subagent.is_none()
            && self.remote.as_ref().is_none_or(|remote| remote.online && remote.control)
    }

    pub fn can_react_to(&self, index: usize) -> bool {
        self.can_react() && self.chat.messages.get(index).is_some_and(reactable)
    }

    pub fn react(&mut self, index: usize, emoji: &'static str, cx: &mut Context<Self>) {
        if !self.can_react_to(index) {
            return;
        }
        let chosen = self.chat.reactions.choose(index, emoji, &turns(&self.chat.messages), &self.chat.placed);
        let Some((kept, on)) = chosen else { return };
        if on {
            self.chat.entering.start(enter::Part::Reaction(index));
        }
        self.change_reaction(kept, on, cx);
    }

    pub(crate) fn change_reaction(&mut self, kept: Kept, on: bool, cx: &mut Context<Self>) {
        let before = self.chat.reactions.about(&kept);
        self.chat.change_reaction(kept.clone(), on);
        cx.notify();
        if self.remote.is_some() {
            crate::uplink::chat::tell_reaction(self, kept, on, before, cx);
        } else {
            cx.defer(|cx| crate::store::store(cx).update(cx, |store, cx| store.changed(cx)));
        }
    }

    pub(crate) fn undo_reaction(&mut self, kept: Kept, before: Option<Kept>, cx: &mut Context<Self>) {
        let on = before.is_some();
        self.chat.change_reaction(before.unwrap_or(kept), on);
        cx.notify();
    }

    pub(super) fn keep_again(&mut self, reactions: &[Reaction], cx: &mut Context<Self>) {
        for reaction in reactions {
            if let Some(kept) = self.chat.reactions.unsent(reaction, &turns(&self.chat.messages)) {
                self.change_reaction(kept, true, cx);
            }
        }
    }

    pub(super) fn take_reactions(&mut self, fresh: bool, cx: &mut Context<Self>) -> Vec<Reaction> {
        if self.chat.reactions.kept().is_empty() {
            return Vec::new();
        }
        let turns = turns(&self.chat.messages);
        self.chat.reactions.follow(&turns, &self.chat.placed);
        if self.remote.is_none() && self.chat.length.is_some() {
            self.chat.reactions.drop_gone(&turns);
        }
        let running = fresh || self.activity == Activity::Working || self.chat.holds();
        let lost = self.activity == Activity::Idle
            && self.chat.outgoing.is_empty()
            && self.chat.noted.is_empty()
            && !self.typing.busy();
        let leaving = self.chat.reactions.leaving(&turns, running, lost);
        drop(turns);
        leaving
            .into_iter()
            .map(|(kept, reaction)| {
                self.change_reaction(kept, true, cx);
                reaction
            })
            .collect()
    }

    pub(crate) fn with_reactions(&mut self, text: &str, cx: &mut Context<Self>) -> String {
        if command(text).is_some() || self.asked(&self.terminal.screen_lines()).is_some() {
            return text.to_string();
        }
        react::write(&self.take_reactions(false, cx), text)
    }
}

fn size(look: &Look) -> f32 {
    look.paint.size * CORNER
}

fn width(size: f32) -> Pixels {
    px((size * 1.25).round())
}

fn outside(look: &Look) -> Pixels {
    width(size(look)) - px(INSIDE)
}

pub fn beside(actions: Div, own: bool, index: usize, look: &Look) -> Div {
    let marked = look.marks.contains_key(&index);
    if marked == own { actions.mr(outside(look)) } else { actions.ml(outside(look)) }
}

fn mark(index: usize, size: f32, look: &Look) -> Option<Stateful<Div>> {
    let &Mark { emoji, waits } = look.marks.get(&index)?;
    let session = look.paint.session.clone();
    let glyph = react::centered(emoji, px(size.round()));
    let mark = pop(div(), index, look).id(SharedString::from(format!("chat-reaction-{index}"))).child(glyph).when(
        waits,
        |this| {
            this.p(px(REACH))
                .m(px(-REACH))
                .cursor_pointer()
                .tooltip(ui::tooltip("Goes with your next message, click to take it back"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    let _ = session.update(cx, |session, cx| session.react(index, emoji, cx));
                })
        },
    );
    Some(mark)
}

pub fn corner(bubble: Div, own: bool, index: usize, look: &Look) -> Div {
    let Some(mark) = mark(index, size(look), look) else { return bubble };
    let outside = outside(look);
    let place = div().absolute().bottom_0();
    let place = if own { place.left(-outside).flex().justify_end() } else { place.right(-outside) };
    div()
        .relative()
        .min_w_0()
        .pb(px((size(look) * HANG).round()))
        .child(bubble)
        .child(place.w(width(size(look))).child(mark))
}

pub fn badge(row: Stateful<Div>, index: usize, look: &Look) -> Div {
    let text = look.paint.size;
    let mark = mark(index, text * BADGE, look);
    let over = super::TOOL_PAD + px(text * BADGE * OVER);
    let place = div().absolute().right_full().mr(-over).top(px(text * DROP)).h_full().flex().items_center();
    div().relative().max_w_full().min_w_0().child(row).children(mark.map(|mark| place.child(mark)))
}

fn pop(element: Div, index: usize, look: &Look) -> Div {
    motion::born(element, look.entering.born(enter::Part::Reaction(index)), motion::BASE, motion::FAR)
}

pub fn open(session: &WeakEntity<Session>, index: usize, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(root) = window.root::<crate::window::WorkspaceView>().flatten() else { return };
    let item = crate::menu::Item::React { session: session.clone(), index };
    root.update(cx, |view, cx| view.open_menu(at - ABOVE, vec![item], cx));
}
