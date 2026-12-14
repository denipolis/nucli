use std::collections::HashSet;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::{Card, Column};
use crate::ideas::Idea;
use crate::nucleus_menu::NucleusMenu;
use crate::persist::Note;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, idea_view, note_text, note_ui, nucleus, nucleus_view, ui};

#[derive(Default)]
pub(super) struct Detail {
    scroll: ScrollHandle,
    folded: HashSet<&'static str>,
}

impl Card {
    pub(super) fn source<'a>(&self, state: &'a Workspace) -> Option<&'a Note> {
        state.nucleus.notes.iter().find(|note| Some(&note.name) == self.note.as_ref() && note.name != "plan")
    }

    pub(super) fn chat_note(&self, state: &Workspace) -> String {
        if let Some(note) = self.source(state).filter(|note| note.tab.is_none()) {
            return note.name.clone();
        }
        if self.plan.is_none()
            && let Some(tab) = &self.tab
        {
            for note in state.nucleus.notes.iter().filter(|note| note.tab.is_none()) {
                if note_text::tab_links(state, note).any(|(id, _)| id == *tab) {
                    return note.name.clone();
                }
            }
        }
        "plan".into()
    }

    pub(super) fn family<'a>(&self, state: &'a Workspace) -> Vec<&'a Idea> {
        state
            .nucleus
            .ideas
            .iter()
            .find(|idea| Some(&idea.id) == self.idea.as_ref())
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
    board.down[column as usize].scroll_to_item(row);
    window.focus(&board.focus, cx);
    cx.notify();
}

#[derive(Default)]
struct Content {
    needs: Vec<AnyElement>,
    steps: Vec<AnyElement>,
    agents: Vec<AnyElement>,
    results: Vec<AnyElement>,
    activity: Vec<AnyElement>,
}

impl Content {
    fn ideas(&mut self, state: &Workspace, family: &[&Idea], cx: &Context<WorkspaceView>) {
        let theme = ui::theme(cx);
        let Some(root) = family.first() else { return };
        for member in family {
            for entry in member.pending() {
                self.needs.push(idea_view::question(state, member, entry, cx));
            }
        }
        idea_view::item_rows(family, None, &mut self.needs, &mut self.steps, cx);
        for member in family {
            for (text, done) in member.steps() {
                if done {
                    let text = idea_view::prefixed(root, member, text);
                    self.steps.push(idea_view::checked_line(&text, theme.faint, &theme));
                }
            }
            for result in member.results() {
                let text = idea_view::prefixed(root, member, result);
                self.results.push(idea_view::checked_line(&text, theme.text, &theme));
            }
        }
        let mut entries = idea_view::activity(family);
        entries.reverse();
        idea_view::activity_rows(family, &entries, &mut self.activity, &theme);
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
            let task = state.nucleus.notes.iter().find(|note| note.tab.as_ref() == Some(tab));
            let member = family.iter().find(|idea| idea.tab == *tab);
            let session = view.store(cx).session(tab).map(|session| session.read(cx));
            let title = member.map(|idea| idea.id.clone()).or_else(|| session.map(|session| session.display_title()));
            self.needs.extend(idea_view::waiting_question(state, tab, title.clone(), cx));
            if member.is_none() {
                let latest = task
                    .and_then(|note| note.hosted.as_ref())
                    .and_then(|hosted| hosted.latest.clone())
                    .or_else(|| session.and_then(nucleus_view::latest));
                if let Some(text) = latest {
                    let who = title.unwrap_or_default();
                    self.activity
                        .push(div().text_color(theme.muted).child(format!("{who} · {text}")).into_any_element());
                }
            }
            let progress = member
                .map(|idea| idea.progress())
                .or_else(|| task.map(|note| nucleus_view::progress(&note.text)))
                .unwrap_or_default();
            let agent = idea_view::Agent {
                key: format!("board-{tab}"),
                tab,
                idea: member.map(|idea| idea.id.as_str()),
                progress,
                depth: 0,
            };
            self.agents.extend(idea_view::agent_rows(view, state, agent, cx));
        }
    }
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
        &self,
        view: &WorkspaceView,
        state: &Workspace,
        card: &Card,
        row: usize,
        window: &Window,
        cx: &mut Context<WorkspaceView>,
    ) -> AnyElement {
        let theme = ui::theme(cx);
        let column = card.column;
        let (status, color, _) = column.labels(&theme);
        let tint = card.color.map_or(theme.accent, |color| color.color(theme.dark));
        let chat = card.chat_note(state);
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
            .child(action("board-chat", icons::NUCLEUS, "Open in Chat").on_click(cx.listener(
                move |view, _, window, cx| {
                    nucleus::go_to_chat(view, window, cx);
                    nucleus_view::flash(view, chat.clone(), cx);
                },
            )));
        let mut content = Content::default();
        let family = card.family(state);
        content.ideas(state, &family, cx);
        content.agents(view, state, card, &family, cx);
        let mut notes = Vec::new();
        if let Some(item) = &card.plan {
            notes.extend(note_text::plan_item_rows(view, state, item, cx));
        }
        if let Some(note) = card.source(state) {
            notes.extend(note_text::rows(view, state, note, cx));
        }
        let has_work =
            !content.needs.is_empty() || !content.steps.is_empty() || !notes.is_empty() || !content.results.is_empty();
        let stack = || div().flex().flex_col().min_w_0().gap(px(12.0));
        let work = stack()
            .children(self.section("Needs you", theme.orange, content.needs, cx))
            .children(self.section("Steps", tint, content.steps, cx))
            .children(self.section("Task", tint, notes, cx))
            .children(self.section("Results", theme.green, content.results, cx));
        let side = !content.agents.is_empty() || !content.activity.is_empty();
        let people = stack().children(self.section("Agents", theme.blue, content.agents, cx)).children(self.section(
            "Activity",
            theme.muted,
            content.activity,
            cx,
        ));
        let wide = has_work && window.viewport_size().width >= px(820.0);
        let body = div()
            .flex()
            .flex_none()
            .w_full()
            .max_w(px(1280.0))
            .p(px(16.0))
            .gap(px(12.0))
            .when(!wide, |body| body.flex_col())
            .when(has_work, |body| body.child(work.when(wide, |work| work.flex_1())))
            .when(side, |body| body.child(people.when(wide, |people| people.w(gpui::relative(0.4)))));
        let key = card.key.clone();
        div()
            .id("board-detail")
            .nucleus_menu(move |view, cx| super::card_menu(view, &key, true, cx))
            .track_focus(&view.board.focus)
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("board-content")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(body),
            )
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers != gpui::Modifiers::default() || view.menu.is_some() {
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
