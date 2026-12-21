use std::path::Path;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window,
    div, px,
};

use crate::idea_view::Reply;
use crate::ideas::{Event, Idea};
use crate::messages::{Message, Role};
use crate::nucleus_menu::NucleusMenu;
use crate::session::Activity;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{answer, icons, idea_view, note_ui, nucleus, nucleus_actions, ui};

const LINES: usize = 4;

#[derive(Debug, PartialEq, Eq)]
enum Preview {
    Question(Vec<String>),
    Activity(Vec<String>),
    Screen(Vec<String>),
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn action(message: &Message, root: &Path) -> Option<String> {
    if let Some(call) = &message.call {
        let detail = call.detail.trim();
        let (verb, path) = match call.name.to_ascii_lowercase().as_str() {
            "apply_patch" | "edit" | "multiedit" | "edit_file" | "replace" => ("Edited", true),
            "write" | "write_file" => ("Wrote", true),
            "read" | "read_file" => ("Read", true),
            "bash" | "exec_command" | "shell" | "run_shell_command" => ("Ran", false),
            _ => (call.name.as_str(), false),
        };
        let detail = if path {
            Path::new(detail).strip_prefix(root).ok().and_then(Path::to_str).unwrap_or(detail)
        } else {
            detail
        };
        return Some(format!("{verb} {detail}").trim_end().to_owned());
    }
    match message.role {
        Role::User if crate::messages::command(&message.text) == Some(crate::messages::Command::Shell) => {
            first_line(crate::messages::bare(&message.text)).map(|line| format!("Ran {line}"))
        }
        Role::User => None,
        Role::Assistant | Role::Tool => first_line(&message.text).map(str::to_owned),
    }
}

fn preview(question: Option<(&str, &[String])>, messages: &[Message], screen: &[String], root: &Path) -> Preview {
    if let Some((text, choices)) = question {
        let mut lines = vec![text.split_whitespace().collect::<Vec<_>>().join(" ")];
        let available = LINES - 1;
        let shown = if choices.len() > available { available - 1 } else { choices.len() };
        lines.extend(
            choices[..shown]
                .iter()
                .map(|choice| format!("  {}", choice.split_whitespace().collect::<Vec<_>>().join(" "))),
        );
        if choices.len() > shown {
            lines.push(format!("  +{} more", choices.len() - shown));
        }
        return Preview::Question(lines);
    }
    let mut lines = if messages.is_empty() {
        screen
            .iter()
            .rev()
            .filter(|line| !line.trim().is_empty() && !crate::strip::is_rule(line))
            .take(LINES)
            .cloned()
            .collect::<Vec<_>>()
    } else {
        messages.iter().rev().filter_map(|message| action(message, root)).take(LINES).collect()
    };
    lines.reverse();
    if messages.is_empty() { Preview::Screen(lines) } else { Preview::Activity(lines) }
}

pub(super) fn render(
    view: &WorkspaceView,
    state: &Workspace,
    tab: &str,
    member: Option<&Idea>,
    owner: &str,
    (done, total): (usize, usize),
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    if state.host.is_some()
        && let Some(uplink) = crate::uplink::uplink(cx)
    {
        uplink.update(cx, |uplink, cx| uplink.watch_unseen(tab, cx));
    }
    let theme = ui::theme(cx);
    let shown = idea_view::described(view, state, tab, member.map(|idea| idea.id.as_str()), cx)?;
    let mut tools = div().flex_none().flex().gap(px(note_ui::ACTION_GAP));
    let mut body = None;
    if let Some(session) = view.store(cx).session(tab) {
        let session = session.read(cx);
        let screen = session.terminal.screen_lines();
        let pending = member.and_then(|idea| {
            idea.pending().into_iter().find_map(|entry| match &entry.event {
                Event::Question { id, text, options, .. } => {
                    Some((idea.id.as_str(), id.as_str(), text.as_str(), options))
                }
                _ => None,
            })
        });
        let question = answer::question_on_screen(state, session, &screen);
        let live = question.as_ref().map(|question| (question.text.as_str(), question.options.as_slice()));
        let use_terminal = live.is_some() && (pending.is_none() || session.asked(&screen).is_some());
        let live = live.filter(|_| use_terminal);
        let asked = live.or_else(|| pending.map(|(_, _, text, options)| (text, options.as_slice())));
        body = Some(preview(asked, &session.chat.messages, &screen, session.working_dir()));
        let icon = |id, glyph, tip| note_ui::icon_action(id, glyph, tip, &theme).cursor_pointer();
        let target = tab.to_owned();
        tools =
            tools.child(icon("watch", icons::EYE, "Watch agent").on_click(cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                nucleus::watch(view, Some(target.clone()), window, cx);
            })));
        if session.chat.capable {
            let target = tab.to_owned();
            tools = tools.child(icon("chat", icons::OPEN, "Open agent in Chat").on_click(cx.listener(
                move |view, _, window, cx| {
                    cx.stop_propagation();
                    open_chat(view, &target, window, cx);
                },
            )));
        }
        if !nucleus::watch_only(view, cx) {
            let can_type = answer::can_answer(session);
            if let Some((idea, id, _, _)) = pending.filter(|_| !use_terminal) {
                let (idea, id) = (idea.to_owned(), id.to_owned());
                tools = tools.child(icon("answer", icons::REPLY, "Answer agent").on_click(cx.listener(
                    move |view, _, window, cx| {
                        cx.stop_propagation();
                        idea_view::answer_dialog(view, &idea, &id, 0, window, cx);
                    },
                )));
            }

            if can_type && use_terminal {
                let target = tab.to_owned();
                tools = tools.child(icon("answer", icons::REPLY, "Answer agent").on_click(cx.listener(
                    move |view, _, window, cx| {
                        cx.stop_propagation();
                        answer::agent(view, &target, 0, window, cx);
                    },
                )));
            }
            if can_type && !use_terminal && session.activity != Activity::Waiting {
                let target = tab.to_owned();
                tools = tools.child(icon("message", icons::SEND, "Message agent").on_click(cx.listener(
                    move |view, _, window, cx| {
                        cx.stop_propagation();
                        nucleus_actions::message_agent(view, &target, window, cx);
                    },
                )));
            }
        }
    }
    let size = crate::settings::get(cx).ui_font_size();
    let (status, color) = shown.status;
    let trail = note_ui::trail(
        div()
            .flex()
            .items_center()
            .gap(px(note_ui::ACTION_GAP))
            .when(total > 0, |row| row.child(note_ui::count(done, total, &theme)))
            .child(div().text_color(color).child(status))
            .child(tools),
    );
    let said = body.as_ref().and_then(|body| {
        let (Preview::Question(lines) | Preview::Activity(lines) | Preview::Screen(lines)) = body;
        (!lines.is_empty()).then(|| format!("agent output: {}", lines.join("\n").trim()))
    });
    let reply = said.and_then(|said| Reply::new(state, owner, said, cx)).map(|reply| reply.on_tab(tab));
    let button = reply.as_ref().map(|reply| reply.button(format!("reply-preview-{tab}"), cx));
    let target = tab.to_owned();
    let title = member.map_or_else(|| shown.title.as_str(), Idea::title);
    let heading = note_ui::agent(shown.glyph, shown.color, title.to_owned(), trail, shown.second, size, &theme)
        .id("agent-heading")
        .when(body.is_some(), |heading| {
            let target = target.clone();
            heading.cursor_pointer().on_click(cx.listener(move |view, _, window, cx| {
                nucleus::watch(view, Some(target.clone()), window, cx);
            }))
        });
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
            .gap(px(4.0))
            .p(px(note_ui::PAD))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .tooltip(ui::tooltip(shown.tooltip))
            .child(heading)
            .when_some(body, |card, body| {
                let (lines, color) = match body {
                    Preview::Question(lines) => (lines, theme.orange),
                    Preview::Activity(lines) => (lines, theme.muted),
                    Preview::Screen(lines) => (lines, theme.faint),
                };
                let empty = lines.is_empty();
                let text = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .min_h(px((size * 1.5).round() * 2.0))
                    .pl(note_ui::text_start(0))
                    .text_color(color)
                    .children(lines.into_iter().map(|line| div().truncate().child(line)))
                    .when(empty, |body| body.child(div().text_color(theme.faint).child("No activity yet")));
                card.child(div().flex().gap(px(note_ui::GAP)).pr(px(note_ui::END)).child(text).children(button))
            })
            .into_any_element(),
    )
}

fn open_chat(view: &mut WorkspaceView, tab: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    nucleus::watch(view, Some(tab.to_owned()), window, cx);
    if let Some(session) = view.store(cx).session(tab).cloned() {
        session.update(cx, |session, cx| session.show_chat(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Call;

    #[test]
    fn puts_the_question_and_options_ahead_of_other_activity() {
        let choices = ["First", "Second", "Third", "Fourth"].map(str::to_owned);
        let messages = [Message::new(Role::Assistant, "Running checks")];
        let screen = ["Terminal output".to_owned()];
        assert_eq!(
            preview(Some(("Which check?\nPick one.", &choices)), &messages, &screen, Path::new("")),
            Preview::Question(["Which check? Pick one.", "  First", "  Second", "  +2 more"].map(str::to_owned).into())
        );
    }

    #[test]
    fn summarizes_the_last_transcript_actions_in_order() {
        let tool = |name: &str, detail: &str| Message {
            call: Some(Call { name: name.into(), detail: detail.into(), ..Default::default() }),
            ..Message::new(Role::Tool, "")
        };
        let messages = [
            tool("Read", "README.md"),
            tool("read_file", "/project/src/old.rs"),
            tool("apply_patch", "/project/src/x.rs"),
            Message::new(Role::User, "Check the change"),
            tool("exec_command", "cargo test"),
            Message::new(Role::Assistant, "\nTests passed.\nAll good."),
        ];
        assert_eq!(
            preview(None, &messages, &["Shell output".into()], Path::new("/project")),
            Preview::Activity(
                ["Read src/old.rs", "Edited src/x.rs", "Ran cargo test", "Tests passed."].map(str::to_owned).into()
            )
        );
    }

    #[test]
    fn falls_back_to_the_tail_of_the_screen_without_a_transcript() {
        let screen = ["old", "first", "", "────────────", "second", "third", "fourth", ""].map(str::to_owned);
        assert_eq!(
            preview(None, &[], &screen, Path::new("")),
            Preview::Screen(["first", "second", "third", "fourth"].map(str::to_owned).into())
        );
        assert_eq!(preview(None, &[], &[], Path::new("")), Preview::Screen(Vec::new()));
    }
}
