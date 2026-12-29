mod preview;

use std::collections::HashSet;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    ScrollHandle, StatefulInteractiveElement, Styled, Window, div, px,
};

use super::headline::{self, Tone, Worker};
use super::{Card, Column, composer, idea_chat};
use crate::ideas::Idea;
use crate::nucleus_menu::NucleusMenu;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, idea_view, note_ui, spinner, ui};

#[derive(Default)]
pub(super) struct Detail {
    scroll: ScrollHandle,
    folded: HashSet<&'static str>,
    activity: bool,
}

fn show_needs(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    if let Some(detail) = &mut view.board.detail {
        detail.folded.remove("Needs you");
        detail.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        cx.notify();
    }
}

impl Card {
    pub(super) fn chat_note(&self) -> String {
        self.note.clone().unwrap_or_else(|| crate::ideas::PLAN.into())
    }

    pub(super) fn family<'a>(&self, state: &'a Workspace) -> Vec<&'a Idea> {
        state
            .nucleus
            .ideas
            .iter()
            .find(|idea| idea.id == self.idea)
            .map(|idea| idea_view::family(state, idea))
            .unwrap_or_default()
    }
}

pub(super) fn back(
    view: &mut WorkspaceView,
    column: Column,
    row: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let board = &mut view.board;
    board.detail = None;
    board.expanded |= column == Column::Done;
    board.across.scroll_to_item(column as usize);
    board.reveal(column as usize, row);
    window.focus(&board.focus, cx);
    cx.notify();
}

#[derive(Default)]
struct Content {
    needs: Vec<AnyElement>,
    now: Vec<AnyElement>,
    steps: Vec<AnyElement>,
    results: Vec<AnyElement>,
    activity: Vec<AnyElement>,
    latest: Option<String>,
}

impl Content {
    fn ideas(&mut self, view: &WorkspaceView, state: &Workspace, family: &[&Idea], cx: &Context<WorkspaceView>) {
        let Some(root) = family.first() else { return };
        self.needs = idea_view::needs_rows(view, state, family, cx);
        idea_view::step_rows(view, state, family, None, &mut self.steps, cx);
        for member in family {
            idea_view::checked_rows(view, state, root, member, &mut self.steps, true, cx);
            idea_view::checked_rows(view, state, root, member, &mut self.results, false, cx);
        }
        let mut entries = idea_view::activity(family);
        self.latest = entries.last().map(|(member, entry)| idea_view::describe(family, member, entry).1);
        entries.reverse();
        idea_view::activity_rows(view, state, family, &entries, &mut self.activity, cx);
    }

    fn agents(
        &mut self,
        view: &WorkspaceView,
        state: &Workspace,
        card: &Card,
        family: &[&Idea],
        cx: &mut Context<WorkspaceView>,
    ) {
        let theme = ui::theme(cx);
        for tab in &card.tabs {
            let member = family.iter().copied().find(|idea| idea.tab.as_ref() == Some(tab));
            let owner = member.map_or(card.idea.as_str(), |idea| idea.id.as_str());
            let step = member.and_then(|idea| idea.steps().into_iter().find(|(_, done)| !done)).map(|(text, _)| text);
            let Some(preview) = preview::render(view, state, tab, member, owner, cx) else { continue };
            self.now.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .when_some(step, |this, step| {
                        this.child(div().text_color(theme.muted).child(format!("{} step: {step}", icons::ARROW_RIGHT)))
                    })
                    .child(preview)
                    .into_any_element(),
            );
        }
    }
}

fn workers(view: &WorkspaceView, card: &Card, cx: &App) -> Vec<Worker> {
    card.tabs
        .iter()
        .filter_map(|tab| {
            let session = view.store(cx).session(tab)?.read(cx);
            Some(Worker {
                name: headline::agent_name(session),
                state: headline::state_of(session),
                action: headline::doing(session),
                ago: session.output_age(),
            })
        })
        .collect()
}

impl Detail {
    fn section(
        &self,
        label: &'static str,
        color: Hsla,
        rows: Vec<AnyElement>,
        cx: &Context<WorkspaceView>,
    ) -> Option<AnyElement> {
        if rows.is_empty() {
            return None;
        }
        let theme = ui::theme(cx);
        let folded = self.folded.contains(label);
        let heading = note_ui::section(format!("board-{label}"), label, None, Vec::new(), folded, Some(color), &theme)
            .cursor_pointer()
            .pl(px(note_ui::PAD))
            .pr(note_ui::inset())
            .py(px(6.0))
            .bg(theme.surface)
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(detail) = &mut view.board.detail {
                    if !detail.folded.remove(label) {
                        detail.folded.insert(label);
                    }
                    cx.notify();
                }
            }));
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .child(heading)
                .when(!folded, |panel| {
                    panel.child(div().flex().flex_col().p(px(note_ui::PAD)).gap(px(4.0)).children(rows))
                })
                .into_any_element(),
        )
    }

    pub(super) fn render(
        view: &mut WorkspaceView,
        state: &Workspace,
        card: &Card,
        row: usize,
        window: &mut Window,
        cx: &mut Context<WorkspaceView>,
    ) -> AnyElement {
        let family = card.family(state);
        let context = family.first().map(|idea| idea_view::mention(idea));
        let scroll = view.board.detail.as_ref().expect("board detail").scroll.clone();
        let (log, input) = idea_chat::render(view, state, card, context, &scroll, window, cx);
        let detail = view.board.detail.as_ref().expect("board detail");
        let theme = ui::theme(cx);
        let column = card.column;
        let (status, color, _) = column.labels(&theme);
        let tint = card.color.map_or(theme.accent, |color| color.color(theme.dark));
        let (chat, idea) = (card.chat_note(), card.idea.clone());
        let action = |id: &'static str, glyph: &'static str, tip: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px(px(8.0))
                .py(px(4.0))
                .cursor_pointer()
                .text_color(theme.muted)
                .hover(|style| style.bg(theme.hover).text_color(theme.accent))
                .tooltip(ui::tooltip(tip))
                .child(glyph)
        };
        let reply = card.task_reply(state, cx);
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .p(px(6.0))
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border)
            .child(
                action("board-back", icons::ARROW_LEFT, "Back to board (Esc)")
                    .on_click(cx.listener(move |view, _, window, cx| back(view, column, row, window, cx))),
            )
            .child(note_ui::chip("", status, color))
            .child(
                div()
                    .id("board-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .tooltip(ui::tooltip(card.title.clone()))
                    .child(card.title.clone()),
            )
            .when(!card.project.is_empty(), |bar| {
                bar.child(
                    div().max_w(gpui::relative(0.25)).truncate().text_color(theme.muted).child(card.project.clone()),
                )
            })
            .child(note_ui::meter(card.progress.0, card.progress.1, tint, &theme))
            .children(reply.as_ref().map(|reply| reply.button("board-task-reply", cx).self_center()))
            .child(action("board-chat", icons::NUCLEUS, "Open in Chat").on_click(cx.listener(
                move |view, _, window, cx| crate::nucleus_actions::open_card(view, &idea, &chat, window, cx),
            )));
        let mut content = Content::default();
        content.ideas(view, state, &family, cx);
        content.agents(view, state, card, &family, cx);
        let notes = idea_view::detail_rows(view, state, &card.idea, cx);
        let needs = crate::ideas::needs(&state.nucleus.ideas, &family, |tab| idea_view::is_waiting(tab, cx));
        let (tone, line) = headline::headline(&needs, &workers(view, card, cx), column == Column::Done);
        let retrying = card.tabs.iter().filter_map(|tab| view.store(cx).session(tab));
        let retrying = retrying.into_iter().any(|session| session.read(cx).retrying().is_some());
        let (tone_color, tone_glyph) = match tone {
            Tone::Attention => (theme.orange, icons::QUESTION),
            Tone::Working if retrying => (theme.red, spinner::MARK),
            Tone::Working => (theme.blue, spinner::MARK),
            Tone::Idle => (theme.muted, icons::DOT),
            Tone::Done => (theme.green, icons::CHECK),
        };
        let status_line = div()
            .id("board-status")
            .flex_none()
            .flex()
            .items_start()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(6.0))
            .bg(tone_color.opacity(0.08))
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_none().text_color(tone_color).child(spinner::text(tone_glyph)))
            .child(div().flex_1().min_w_0().text_color(theme.text).child(line));
        let replied = reply
            .and_then(|reply| reply.sent(state, cx))
            .map(|line| div().flex_none().px(px(16.0)).pt(px(6.0)).child(line));
        let stack = || div().flex().flex_col().min_w_0().gap(px(12.0));
        let main_empty = content.needs.is_empty() && content.now.is_empty() && content.steps.is_empty();
        let side_empty = notes.is_empty() && content.results.is_empty();
        let main = stack()
            .children(detail.section("Needs you", theme.orange, content.needs, cx))
            .children(detail.section("Now", theme.blue, content.now, cx))
            .children(detail.section("Steps", tint, content.steps, cx));
        let side = stack().children(detail.section("Task", tint, notes, cx)).children(detail.section(
            "Results",
            theme.green,
            content.results,
            cx,
        ));
        let wide = !main_empty && !side_empty && window.viewport_size().width >= px(820.0);
        let body = div()
            .flex()
            .flex_none()
            .w_full()
            .max_w(px(1280.0))
            .px(px(16.0))
            .pt(px(16.0))
            .gap(px(12.0))
            .when(!wide, |body| body.flex_col())
            .when(!main_empty, |body| body.child(main.when(wide, |main| main.flex_1())))
            .when(!side_empty, |body| body.child(side.when(wide, |side| side.w(gpui::relative(0.4)))));
        let open = detail.activity;
        let entries = content.activity.len();
        let activity = (entries > 0).then(|| {
            let chevron = if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
            let heading = div()
                .id("board-activity")
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(note_ui::PAD))
                .py(px(6.0))
                .bg(theme.surface)
                .cursor_pointer()
                .on_click(cx.listener(|view, _, _, cx| {
                    if let Some(detail) = &mut view.board.detail {
                        detail.activity = !detail.activity;
                        cx.notify();
                    }
                }))
                .child(div().flex_none().text_color(theme.faint).child(chevron))
                .child(div().flex_none().text_color(theme.muted).child(format!("Activity {entries}")))
                .when(!open, |this| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.faint)
                            .child(content.latest.clone().unwrap_or_default().replace(['\n', '\r'], " ")),
                    )
                });
            div().flex_none().w_full().max_w(px(1280.0)).px(px(16.0)).pt(px(12.0)).child(
                div().flex().flex_col().border_1().border_color(theme.border).child(heading).when(open, |this| {
                    this.child(div().flex().flex_col().p(px(note_ui::PAD)).gap(px(4.0)).children(content.activity))
                }),
            )
        });
        let key = card.key.clone();
        div()
            .id("board-detail")
            .nucleus_menu(move |view, cx| super::card_menu(view, &key, true, cx))
            .track_focus(&view.board.focus)
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(status_line)
            .children(replied)
            .child(
                div()
                    .id("board-content")
                    .track_scroll(&detail.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(body)
                    .children(activity)
                    .children(log),
            )
            .children(input)
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                if !view.board.focus.is_focused(window) || view.menu.is_some() {
                    return;
                }
                if composer::focus_input(view, event, window, cx)
                    || event.keystroke.modifiers != gpui::Modifiers::default()
                {
                    return;
                }
                let Some(detail) = &view.board.detail else { return };
                match event.keystroke.key.as_str() {
                    "escape" | "left" => back(view, column, row, window, cx),
                    direction @ ("up" | "down") => {
                        let mut offset = detail.scroll.offset();
                        offset.y += px(if direction == "up" { 60.0 } else { -60.0 });
                        detail.scroll.set_offset(offset);
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{self, Actor, Event};

    #[test]
    fn detail_shares_questions_and_options_with_their_owners() {
        let mut state = Workspace::new("Sample");
        let all = &mut state.nucleus.ideas;
        for (id, parent) in [("plan", None), ("panel", Some("plan")), ("label", Some("panel"))] {
            all.push(Idea { id: id.into(), parent: parent.map(String::from), ..Default::default() });
        }
        let options = vec!["Amber".into(), "Blue".into()];
        for (owner, id, about) in [
            ("plan", "contrast", Some("panel")),
            ("plan", "spacing", None),
            ("panel", "finish", None),
            ("label", "color", None),
        ] {
            let event = Event::Question {
                files: Vec::new(),
                summary: String::new(),
                id: id.into(),
                text: format!("Choose {id}"),
                options: options.clone(),
                about: about.map(String::from),
            };
            ideas::record(all, owner, Actor::Nucleus, event).unwrap();
        }
        let visible = |all: &[Idea], root| {
            let family = ideas::family(all, &all[root]);
            ideas::pending_questions(all, &family)
                .into_iter()
                .map(|(owner, entry)| match &entry.event {
                    Event::Question { id, options, .. } => (owner.id.clone(), id.clone(), options.clone()),
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>()
        };
        let row = |owner: &str, id: &str| (owner.to_owned(), id.to_owned(), options.clone());
        assert_eq!(visible(all, 1), [row("panel", "finish"), row("label", "color"), row("plan", "contrast")]);
        assert_eq!(visible(all, 2), [row("label", "color")]);
        let (owner, question, choices) = visible(all, 1).pop().unwrap();
        ideas::record(all, &owner, Actor::User, Event::Answer { question, text: choices[1].clone() }).unwrap();
        assert_eq!(visible(all, 1), [row("panel", "finish"), row("label", "color")]);
        assert_eq!(visible(all, 0), [row("plan", "spacing"), row("panel", "finish"), row("label", "color")]);
    }
}
