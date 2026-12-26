use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement, Styled, WeakEntity, Window, div, point, px,
};
use nucli_core::react::{self, Placed, Reaction};

use super::{Chat, Look, enter};
use crate::messages::{Message, Role, turns};
use crate::session::{Activity, Session};
use crate::theme::Theme;
use crate::{icons, motion, ui};

const CORNER: f32 = 1.1;
const INSIDE: f32 = 6.0;
const HANG: f32 = 0.38;
const REACH: f32 = 4.0;
const BADGE: f32 = 0.55;
const OVER: f32 = 0.6;
const DROP: f32 = 0.38;
const WAITING: f32 = 0.85;
const ABOVE: Point<Pixels> = point(px(150.0), px(62.0));

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Kept,
    Sent,
    Placed,
}

#[derive(Clone, Copy)]
pub struct Mark {
    emoji: &'static str,
    state: State,
}

pub type Marks = HashMap<usize, Mark>;

pub fn marks(placed: &Placed) -> Marks {
    placed.shown.iter().map(|(at, emoji)| (*at, Mark { emoji, state: State::Placed })).collect()
}

fn reactable(message: &Message) -> bool {
    message.role == Role::Assistant && !message.error && !message.text.is_empty()
}

impl Chat {
    pub(crate) fn marks(&self) -> Marks {
        let mut marks = marks(&self.placed);
        let sent: Vec<Reaction> = self.outgoing.iter().flat_map(|sent| super::lifted(&sent.text).0).collect();
        for (at, emoji) in self.aimed(&sent) {
            marks.insert(at, Mark { emoji, state: State::Sent });
        }
        for &(at, emoji) in &self.reacting {
            marks.insert(at, Mark { emoji, state: State::Kept });
        }
        marks
    }

    fn aimed(&self, reactions: &[Reaction]) -> Vec<(usize, &'static str)> {
        if reactions.is_empty() {
            return Vec::new();
        }
        let turns = turns(&self.messages);
        let aim = |reaction: &Reaction| react::target(&turns, react::Speaker::User, reaction.quote.as_deref());
        reactions.iter().filter_map(|reaction| Some((aim(reaction)?, reaction.emoji))).collect()
    }

    pub(super) fn place(&mut self, loaded: bool) -> Vec<usize> {
        let reacted = self.messages.iter().any(|message| !message.reactions.is_empty());
        let placed = if reacted { react::place(&turns(&self.messages)) } else { Placed::default() };
        let messages = self.messages.clone();
        self.reacting.retain(|(at, _)| messages.get(*at).is_some_and(reactable));
        let old = std::mem::replace(&mut self.placed, std::rc::Rc::new(placed));
        let changed: Vec<usize> = self
            .placed
            .shown
            .iter()
            .filter(|(at, emoji)| old.shown.get(at) != Some(emoji))
            .map(|(at, _)| *at)
            .collect();
        for at in changed.iter().filter(|at| loaded && self.messages[**at].role == Role::User) {
            self.entering.start(enter::Part::Reaction(*at));
        }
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

    pub(super) fn keep(&mut self, reactions: &[Reaction]) {
        for (at, emoji) in self.aimed(reactions) {
            if !self.reacting.iter().any(|(kept, _)| *kept == at) {
                self.reacting.push((at, emoji));
            }
        }
    }

    fn unkeep(&mut self, index: Option<usize>) {
        let gone: Vec<usize> =
            self.reacting.iter().map(|(at, _)| *at).filter(|at| index.is_none_or(|index| index == *at)).collect();
        self.reacting.retain(|(at, _)| !gone.contains(at));
        self.remeasure(&gone);
    }
}

impl Session {
    pub(crate) fn can_react(&self) -> bool {
        (self.is_running() || self.nucleus)
            && self.chat.capable
            && self.subagent.is_none()
            && self.remote.as_ref().is_none_or(|remote| remote.control)
    }

    pub fn can_react_to(&self, index: usize) -> bool {
        self.can_react() && self.chat.messages.get(index).is_some_and(reactable)
    }

    pub fn react(&mut self, index: usize, emoji: &'static str, cx: &mut Context<Self>) {
        if !self.can_react_to(index) {
            return;
        }
        let same = self.chat.reacting.contains(&(index, emoji));
        self.chat.unkeep(Some(index));
        if !same && self.chat.placed.shown.get(&index) != Some(&emoji) {
            self.chat.reacting.push((index, emoji));
            self.chat.entering.start(enter::Part::Reaction(index));
        }
        self.chat.remeasure(&[index]);
        cx.notify();
    }

    pub(super) fn take_reacting(&mut self, fresh: bool) -> Vec<Reaction> {
        let mut kept = std::mem::take(&mut self.chat.reacting);
        kept.sort_unstable();
        let turns = turns(&self.chat.messages);
        let running = fresh || self.activity == Activity::Working;
        kept.into_iter().map(|(at, emoji)| react::aim(&turns, at, emoji, running)).collect()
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
    let &Mark { emoji, state } = look.marks.get(&index)?;
    let kept = state == State::Kept;
    let session = look.paint.session.clone();
    let glyph = react::centered(emoji, px(size.round())).when(state != State::Placed, |this| this.opacity(0.5));
    let mark = pop(div(), index, look).id(SharedString::from(format!("chat-reaction-{index}"))).child(glyph).when(
        kept,
        |this| {
            this.p(px(REACH))
                .m(px(-REACH))
                .cursor_pointer()
                .tooltip(ui::tooltip("Goes with your next message, click to take it back"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    let _ = session.update(cx, |session, cx| {
                        session.chat.unkeep(Some(index));
                        cx.notify();
                    });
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

pub fn waiting(session: &Session, theme: &Theme, cx: &mut Context<Session>) -> Option<AnyElement> {
    let kept = &session.chat.reacting;
    let first = kept.first()?;
    let born = session.chat.entering.born(enter::Part::Reacting);
    let line = session.chat.messages.get(first.0).map(|message| react::gist(&message.text)).unwrap_or_default();
    let about = if kept.len() > 1 { format!("{} reactions", kept.len()) } else { format!("to \"{line}\"") };
    let hint = match session.chat.composer.as_ref().is_none_or(|input| input.read(cx).text.trim().is_empty()) {
        true => format!("with your next message, {} now", icons::KEY_ENTER),
        false => "with this message".into(),
    };
    let size = px(crate::settings::here(cx).chat_text().0 * WAITING).round();
    let row = motion::born(div(), born, motion::FAST, px(0.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .mx(px(10.0))
        .mt(px(8.0))
        .pl(px(8.0))
        .border_l_2()
        .border_color(theme.accent)
        .children(kept.iter().take(12).map(|(_, emoji)| react::centered(emoji, size)))
        .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(about))
        .child(div().flex_none().text_color(theme.faint).child(hint))
        .child(
            div()
                .id(SharedString::from(format!("chat-unreact-{}", session.id)))
                .flex_none()
                .px(px(4.0))
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.red))
                .child(icons::CROSS)
                .tooltip(ui::tooltip("Take it back"))
                .on_click(cx.listener(|session, _, _, cx| {
                    session.chat.unkeep(None);
                    cx.notify();
                })),
        );
    Some(row.into_any_element())
}
