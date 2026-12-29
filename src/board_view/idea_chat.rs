use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};

use super::{Card, composer};
use crate::chat_text::Code;
use crate::ideas::{Entry, Event};
use crate::messages::{Message, Role};
use crate::session::Activity;
use crate::store::Workspace;
use crate::text_input::{InputEvent, TextInput};
use crate::window::WorkspaceView;
use crate::{chat, icons, note_ui, nucleus, spinner, ui};

#[derive(Default)]
pub(super) struct Chat {
    inputs: HashMap<String, (Entity<TextInput>, Subscription)>,
    code: Rc<Code>,
    seen: (String, usize),
}

fn input(view: &mut WorkspaceView, idea: &str, cx: &mut Context<WorkspaceView>) -> Entity<TextInput> {
    if let Some((input, _)) = view.board.chat.inputs.get(idea) {
        return input.clone();
    }
    let input = cx.new(|cx| TextInput::new("message this idea's chat", cx).multiline());
    let target = idea.to_owned();
    let subscription = cx.subscribe(&input, move |view, _, event, cx| {
        if matches!(event, InputEvent::Submit) {
            send(view, &target, cx);
        }
        cx.notify();
    });
    view.board.chat.inputs.insert(idea.to_owned(), (input.clone(), subscription));
    input
}

fn send(view: &mut WorkspaceView, idea: &str, cx: &mut Context<WorkspaceView>) {
    let Some((input, _)) = view.board.chat.inputs.get(idea) else { return };
    let input = input.clone();
    let text = input.read(cx).text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    let store = crate::store::store(cx);
    match store.update(cx, |store, cx| store.send_to_fork(&view.workspace, idea, text, cx)) {
        Ok(()) => input.update(cx, |input, cx| input.clear(cx)),
        Err(error) => crate::actions::alert(&view.workspace, "Message not sent", error, cx),
    }
}

#[derive(Clone)]
struct Asked {
    idea: String,
    question: String,
    title: String,
    options: Vec<String>,
    files: Vec<crate::kept::Attached>,
}

fn answer(
    view: &mut WorkspaceView,
    asked: Asked,
    initial: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let (title, options, asked) = (asked.title.clone(), asked.options.clone(), asked);
    crate::answer::dialog(view, &title, (&options, &asked.files), initial, window, cx, move |view, reply, cx| {
        let Some(root) = view.board.detail_idea() else { return };
        let workspace = &view.workspace;
        let sent = crate::store::store(cx)
            .update(cx, |store, cx| store.answer_fork(workspace, &root, &asked.idea, &asked.question, reply.text, cx));
        if let Err(error) = sent {
            crate::actions::alert(workspace, "Not answered", error, cx);
        }
    });
}

fn question(view: &WorkspaceView, idea: &crate::ideas::Idea, entry: &Entry, cx: &Context<WorkspaceView>) -> AnyElement {
    let Event::Question { id, options, about, files, .. } = &entry.event else { unreachable!() };
    let member = idea.id.as_str();
    let subject = about.as_deref().unwrap_or(member);
    let theme = ui::theme(cx);
    let choices = options.iter().enumerate().map(|(index, option)| (index, "○", option.clone())).chain([(
        0,
        icons::EDIT,
        "Other…".to_owned(),
    )]);
    let rows = choices.enumerate().map(|(at, (initial, glyph, label))| {
        let asked = Asked {
            idea: member.to_owned(),
            question: id.clone(),
            title: format!("{subject} · {}", entry.event.summary()),
            options: options.clone(),
            files: files.clone(),
        };
        let key = SharedString::from(format!("idea-chat-option-{member}-{id}-{at}"));
        let row = note_ui::option(key, glyph, label, None, &theme).on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            answer(view, asked.clone(), initial, window, cx);
        }));
        row.into_any_element()
    });
    let owner = crate::uplink::remote_actions::host(&view.workspace, cx);
    let name = format!("idea-chat-{member}-{id}");
    let rows = crate::kept::view::choices(&name, files, owner, rows.collect(), cx);
    let shown = crate::kept::view::attached(&name, files, owner, cx);
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .border_l_2()
        .border_color(theme.orange)
        .bg(theme.orange.opacity(0.06))
        .pl(px(note_ui::PAD))
        .pr(px(note_ui::PAD - note_ui::END))
        .py(px(note_ui::END))
        .child(
            div()
                .flex()
                .gap(px(note_ui::GAP))
                .child(note_ui::mark(icons::QUESTION, theme.orange))
                .child(div().flex_1().min_w_0().child(crate::idea_view::content::entry(
                    view,
                    idea,
                    entry,
                    entry.event.summary(),
                    cx,
                )))
                .children(about.as_ref().map(|about| note_ui::chip("", about.clone(), theme.faint))),
        )
        .children(shown)
        .children(rows)
        .into_any_element()
}

fn transcript(
    view: &mut WorkspaceView,
    state: &Workspace,
    card: &Card,
    scroll: &ScrollHandle,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let theme = ui::theme(cx);
    let root = state.nucleus.ideas.iter().find(|idea| idea.id == card.idea)?;
    let fork = root.fork.as_ref()?;
    let session = fork.tab.as_ref().and_then(|id| view.store(cx).session(id)).cloned();
    let running = session.as_ref().filter(|session| session.read(cx).is_running());
    let mut messages: Vec<Message> = fork.messages().collect();
    messages.extend(fork.queued.iter().map(|text| Message::new(Role::User, text.clone())));
    if let Some(session) = running {
        messages.extend(session.read(cx).inbox.iter().map(|text| Message::new(Role::User, text.clone())));
    }
    let count = messages.len();
    let seen = std::mem::replace(&mut view.board.chat.seen, (card.idea.clone(), count));
    if seen.0 == card.idea && count > seen.1 {
        scroll.scroll_to_bottom();
    }
    let weak = running.map(|session| session.downgrade()).unwrap_or_else(gpui::WeakEntity::new_invalid);
    let bubbles = chat::transcript(&messages, weak, &view.board.chat.code, cx);
    let asked: Vec<AnyElement> = card
        .family(state)
        .into_iter()
        .flat_map(|member| member.open_questions().map(move |entry| (member, entry)))
        .filter(|(_, entry)| matches!(entry.by, crate::ideas::Actor::Fork(_)))
        .map(|(member, entry)| question(view, member, entry, cx))
        .collect();
    let handoffs = fork.handoffs.iter().map(|handoff| {
        let state = if handoff.sent { "Sent to Nucleus" } else { "Queued for Nucleus" };
        div().px(px(14.0)).text_color(theme.muted).child(format!("{} {state}: {}", icons::NUCLEUS, handoff.text))
    });
    let proposal = fork.proposal.as_ref().map(|proposal| {
        div().px(px(14.0)).text_color(theme.orange).child(format!(
            "{} Proposed for the Nucleus: {}",
            icons::NUCLEUS,
            proposal.text
        ))
    });
    let status = if fork.starting {
        Some((format!("{} starting", spinner::MARK), theme.faint))
    } else if let Some(error) = &fork.error {
        Some((error.clone(), theme.red))
    } else {
        match running.map(|session| session.read(cx)) {
            Some(session) if !session.inbox.is_empty() => Some(("message queued".into(), theme.faint)),
            Some(session) if let Some(retry) = session.retrying() => {
                Some((format!("{} {retry}", spinner::MARK), theme.red))
            }
            Some(session) if session.activity == Activity::Working => {
                Some((format!("{} working", spinner::MARK), theme.accent))
            }
            Some(_) => None,
            None => match session.as_ref().and_then(|session| session.read(cx).exit) {
                Some(Some(code)) if code != 0 => Some((format!("Idea chat exited with code {code}"), theme.red)),
                _ => Some(("stopped, the next message resumes it".into(), theme.faint)),
            },
        }
    };
    let waiting = running.filter(|session| session.read(cx).activity == Activity::Waiting).map(|session| {
        let tab = session.read(cx).id.clone();
        note_ui::option("idea-chat-waiting", icons::REPLY, "Answer the agent's prompt", None, &theme)
            .on_click(cx.listener(move |view, _, window, cx| crate::answer::agent(view, &tab, 0, window, cx)))
    });
    let stop = running.map(|session| {
        let session = session.downgrade();
        note_ui::icon_action("idea-chat-stop", icons::STOP, "Stop the idea chat", &theme).cursor_pointer().on_click(
            move |_, _, cx| {
                let _ = session.update(cx, |session, _| session.kill());
            },
        )
    });
    Some(
        div()
            .flex_none()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(1280.0))
            .px(px(16.0))
            .pt(px(12.0))
            .pb(px(16.0))
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_color(theme.muted)
                    .child("Chat")
                    .children(stop),
            )
            .children(bubbles)
            .children(asked)
            .children(handoffs)
            .children(proposal)
            .children(waiting)
            .when_some(status, |this, (text, color)| {
                this.child(div().px(px(14.0)).text_color(color).child(spinner::text(text)))
            })
            .into_any_element(),
    )
}

fn hand_off(view: &mut WorkspaceView, idea: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let Some(known) = state.nucleus.ideas.iter().find(|known| known.id == idea) else { return };
    let proposal = known.fork.as_ref().and_then(|fork| fork.proposal.clone());
    let title = format!("Send to Nucleus · {}", known.title());
    let idea = idea.to_owned();
    let Some(proposal) = proposal else {
        let id = uuid::Uuid::new_v4().to_string();
        crate::actions::prompt(view, &title, "", window, cx, move |text, view, _, cx| {
            if !text.is_empty() {
                deliver(view, &idea, &id, &text, cx);
            }
        });
        return;
    };
    crate::answer::dialog(view, &title, (&[proposal.text], &[]), 0, window, cx, move |view, reply, cx| {
        deliver(view, &idea, &proposal.id, &reply.text, cx);
    });
}

fn deliver(view: &WorkspaceView, idea: &str, id: &str, text: &str, cx: &mut Context<WorkspaceView>) {
    let workspace = &view.workspace;
    let sent = crate::store::store(cx).update(cx, |store, cx| store.hand_off(workspace, idea, id, text, cx));
    if let Err(error) = sent {
        crate::actions::alert(workspace, "Not sent", error, cx);
    }
}

fn footer(view: &mut WorkspaceView, card: &Card, window: &Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let input = input(view, &card.idea, cx);
    view.board.composer = composer::Composer::holding(input.clone());
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    let idea = card.idea.clone();
    let button = note_ui::icon_action("idea-chat-send", icons::SEND, "Send (Enter)", &theme)
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, _, cx| send(view, &idea, cx)));
    let idea = card.idea.clone();
    let nucleus = note_ui::icon_action("idea-chat-hand-off", icons::NUCLEUS, "Send to Nucleus", &theme)
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, window, cx| hand_off(view, &idea, window, cx)));
    div()
        .flex_none()
        .flex()
        .justify_center()
        .px(px(16.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .child(
            div()
                .key_context("BoardComposer")
                .flex()
                .items_end()
                .gap(px(8.0))
                .w_full()
                .max_w(px(1248.0))
                .on_action(
                    cx.listener(|view, _: &composer::LeaveInput, window, cx| window.focus(&view.board.focus, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(8.0))
                        .py(px(4.0))
                        .border_1()
                        .border_color(if focused { theme.accent } else { theme.border })
                        .bg(theme.background)
                        .child(input),
                )
                .child(button)
                .child(nucleus),
        )
        .into_any_element()
}

pub(super) fn render(
    view: &mut WorkspaceView,
    state: &Workspace,
    card: &Card,
    mention: Option<String>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> (Option<AnyElement>, Option<AnyElement>) {
    if state.host.is_some() || nucleus::watch_only(view, cx) {
        return (None, composer::render(view, mention, window, cx));
    }
    let log = transcript(view, state, card, scroll, cx);
    (log, Some(footer(view, card, window, cx)))
}
