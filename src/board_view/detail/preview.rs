use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window,
    div, px,
};

use crate::idea_view::Reply;
use crate::ideas::Idea;
use crate::nucleus_menu::NucleusMenu;
use crate::session::Activity;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{answer, icons, idea_view, note_ui, nucleus, nucleus_actions, ui};

pub(super) fn render(
    view: &WorkspaceView,
    state: &Workspace,
    tab: &str,
    member: Option<&Idea>,
    owner: &str,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    if state.host.is_some()
        && let Some(uplink) = crate::uplink::uplink(cx)
    {
        uplink.update(cx, |uplink, cx| uplink.watch_unseen(tab, cx));
    }
    let theme = ui::theme(cx);
    let shown = idea_view::described(view, state, tab, member.map(|idea| idea.id.as_str()), cx)?;
    let session = view.store(cx).session(tab)?.read(cx);
    let pending = member.is_some_and(|idea| !crate::ideas::pending_questions(&state.nucleus.ideas, &[idea]).is_empty());
    let waiting = session.activity == Activity::Waiting && session.is_running();
    let asked = pending || waiting;
    let latest = super::super::headline::latest(session);
    let reply = latest
        .as_ref()
        .and_then(|action| Reply::new(state, owner, format!("agent activity: {action}"), cx))
        .map(|reply| reply.on_tab(tab));
    let icon = |id, glyph, tip| note_ui::icon_action(id, glyph, tip, &theme).cursor_pointer();
    let target = tab.to_owned();
    let mut tools = div().flex_none().flex().gap(px(note_ui::ACTION_GAP)).child(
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
    let title = member.map_or_else(|| shown.title.as_str(), Idea::title);
    let color = if asked { theme.orange } else { shown.status.1 };
    let target = tab.to_owned();
    let heading = note_ui::agent_head(icons::DOT, color, title.to_owned(), tools)
        .id("agent-heading")
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, window, cx| nucleus::watch(view, Some(target.clone()), window, cx)));
    let activity = if asked { Some("Question in Needs you".to_owned()) } else { latest };
    let small = (crate::settings::get(cx).ui_font_size() * 0.85).round();
    let second = div()
        .flex()
        .items_center()
        .pl(note_ui::text_start(0))
        .gap(px(note_ui::GAP))
        .text_size(px(small))
        .line_height(px((small * 1.4).round()))
        .text_color(theme.muted)
        .child(div().min_w_0().truncate().child(shown.summary))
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
    let target = tab.to_owned();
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
            .tooltip(ui::tooltip(shown.tooltip))
            .child(heading)
            .child(second)
            .into_any_element(),
    )
}

fn open_chat(view: &mut WorkspaceView, tab: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    nucleus::watch(view, Some(tab.to_owned()), window, cx);
    if let Some(session) = view.store(cx).session(tab).cloned() {
        session.update(cx, |session, cx| session.show_chat(window, cx));
    }
}
