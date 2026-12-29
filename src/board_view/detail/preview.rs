use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window,
    div, px,
};

use crate::idea_view::{PREVIEW, Reply};
use crate::ideas::Idea;
use crate::nucleus_menu::NucleusMenu;
use crate::session::Activity;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{answer, icons, idea_view, note_ui, nucleus, nucleus_actions, spinner, ui};

pub(super) fn render(
    view: &WorkspaceView,
    state: &Workspace,
    tab: &str,
    member: Option<&Idea>,
    owner: &str,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    crate::uplink::watch(tab, cx);
    let theme = ui::theme(cx);
    let shown = idea_view::described(view, state, tab, member.map(|idea| idea.id.as_str()), cx)?;
    let session = view.store(cx).session(tab)?.read(cx);
    let pending = member.is_some_and(|idea| !crate::ideas::pending_questions(&state.nucleus.ideas, &[idea]).is_empty());
    let waiting = session.activity == Activity::Waiting && session.is_running();
    let asked = pending || waiting;
    let latest = super::super::headline::latest(session);
    let reply = latest
        .as_ref()
        .and_then(|action| Reply::new(state, owner, format!("{PREVIEW}{action}"), cx))
        .map(|reply| reply.on_tab(tab));
    let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
    let icon = |id, glyph, tip| {
        note_ui::icon_action(id, glyph, tip, &theme).w(px(note_ui::MARK)).text_center().cursor_pointer()
    };
    let (status, color) =
        if asked { (icons::QUESTION.into(), theme.orange) } else { (shown.status.0.clone(), shown.status.1) };
    let target = tab.to_owned();
    let mut tools = div().flex_none().flex().gap(px(note_ui::ACTION_GAP));
    tools = tools.child(note_ui::mark(spinner::text(status), color).text_center()).child(
        icon("watch", icons::EYE, "Watch agent").on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            nucleus::watch(view, Some(target.clone()), window, cx);
        })),
    );
    if session.chat.capable {
        let target = tab.to_owned();
        tools = tools.child(icon("chat", icons::OPEN, "Open agent in Chat").on_click(cx.listener(
            move |view, _, window, cx| {
                cx.stop_propagation();
                open_chat(view, &target, window, cx);
            },
        )));
    }
    if asked {
        tools = tools.child(icon("question", icons::REPLY, "Show question in Needs you").on_click(cx.listener(
            |view, _, _, cx| {
                cx.stop_propagation();
                super::show_needs(view, cx);
            },
        )));
    } else if let Some(reply) = &reply {
        tools = tools.child(reply.button(format!("reply-preview-{tab}"), cx).self_center());
    }
    if !nucleus::watch_only(view, cx)
        && answer::can_answer(session)
        && !waiting
        && session.asked(&session.terminal.screen_lines()).is_none()
    {
        let target = tab.to_owned();
        tools = tools.child(icon("message", icons::SEND, "Message agent").on_click(cx.listener(
            move |view, _, window, cx| {
                cx.stop_propagation();
                nucleus_actions::message_agent(view, &target, window, cx);
            },
        )));
    }
    let title = member.map_or(shown.title.as_str(), Idea::title);
    let heading = note_ui::agent_head(shown.glyph, shown.color, title.to_owned(), tools);
    let activity = match asked {
        true => Some("Question in Needs you".to_owned()),
        false => super::super::headline::doing(session),
    };
    let small = crate::settings::here(cx).ui_line(0.85);
    let summary = if shown.place.is_some() { format!("· {}", shown.summary) } else { shown.summary };
    let second = div()
        .flex()
        .items_center()
        .pl(note_ui::text_start(0))
        .gap(px(note_ui::GAP))
        .text_size(px(small))
        .line_height(px((small * 1.4).round()))
        .text_color(theme.muted)
        .children(shown.place.map(|place| place.label(None, &theme).flex_none()))
        .child(div().min_w_0().truncate().child(summary))
        .when_some(activity, |row, text| {
            row.child(
                div()
                    .flex_none()
                    .max_w(gpui::relative(0.5))
                    .truncate()
                    .text_color(if asked { theme.orange } else { theme.muted })
                    .child(format!("· {text}")),
            )
        });
    let (target, watched) = (tab.to_owned(), tab.to_owned());
    Some(
        div()
            .id(format!("agent-preview-{tab}"))
            .nucleus_menu(move |view, cx| {
                let mut items = nucleus_actions::session_menu(view, &target, true, cx);
                if let Some(reply) = &reply {
                    items.insert(0, reply.menu());
                }
                items
            })
            .flex()
            .flex_col()
            .min_w_0()
            .p(px(note_ui::PAD))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .on_click(cx.listener(move |view, _, window, cx| nucleus::watch(view, Some(watched.clone()), window, cx)))
            .tooltip(ui::tooltip(shown.tooltip))
            .child(heading)
            .child(second)
            .children(sent)
            .into_any_element(),
    )
}

fn open_chat(view: &mut WorkspaceView, tab: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    nucleus::watch(view, Some(tab.to_owned()), window, cx);
    if let Some(session) = view.store(cx).session(tab).cloned() {
        session.update(cx, |session, cx| session.show_chat(window, cx));
    }
}
