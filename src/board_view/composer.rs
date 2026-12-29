use gpui::{
    AnyElement, App, Context, Entity, EntityId, Focusable, InteractiveElement, IntoElement, KeyDownEvent, Modifiers,
    ParentElement, Styled, Subscription, Window, div, px,
};

use crate::session::Session;
use crate::text_input::TextInput;
use crate::window::WorkspaceView;
use crate::{chat, nucleus};

gpui::actions!(board, [LeaveInput]);

#[derive(Default)]
pub(super) struct Composer {
    input: Option<Entity<TextInput>>,
    observed: Option<(EntityId, Subscription)>,
}

impl Composer {
    pub(super) fn holding(input: Entity<TextInput>) -> Self {
        Self { input: Some(input), ..Self::default() }
    }
}

pub(super) fn render(
    view: &mut WorkspaceView,
    mention: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let types = |session: &Entity<Session>, cx: &App| session.read(cx).is_offline() || !nucleus::watch_only(view, cx);
    let Some(session) = nucleus::session(view, cx).filter(|session| types(session, cx)) else {
        view.board.composer = Composer::default();
        return None;
    };
    let composer = &mut view.board.composer;
    let id = session.entity_id();
    if composer.observed.as_ref().is_none_or(|(observed, _)| *observed != id) {
        composer.observed = Some((id, cx.observe(&session, |_, _, cx| cx.notify())));
    }
    let (input, body) = session.update(cx, |session, cx| chat::board_composer(session, mention, window, cx));
    composer.input = Some(input);
    Some(
        div()
            .key_context("BoardComposer")
            .flex_none()
            .w_full()
            .flex()
            .justify_center()
            .pt(px(8.0))
            .on_action(cx.listener(|view, _: &LeaveInput, window, cx| window.focus(&view.board.focus, cx)))
            .child(chat::column(false, crate::settings::here(cx).chat.width).child(body))
            .into_any_element(),
    )
}

pub(super) fn focus_input(
    view: &WorkspaceView,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> bool {
    let Some(input) = &view.board.composer.input else { return false };
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    let text = stroke.key_char.as_deref().filter(|text| {
        !modifiers.control && !modifiers.platform && !text.is_empty() && !text.chars().any(char::is_control)
    });
    let shortcut = stroke.key == "tab" && modifiers == Modifiers::default();
    if text.is_none() && !shortcut {
        return false;
    }
    window.focus(&input.read(cx).focus_handle(cx), cx);
    if let Some(text) = text {
        input.update(cx, |input, cx| input.insert(text, cx));
    }
    cx.stop_propagation();
    true
}
