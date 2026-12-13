use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::ideas::{Event, Idea};
use crate::palette::{self, Palette};
use crate::persist::Note;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub fn of_note<'a>(state: &'a Workspace, note: &Note) -> Option<&'a Idea> {
    state.nucleus.ideas.iter().find(|idea| idea.parent.is_none() && idea.note.as_deref() == Some(note.name.as_str()))
}

pub fn family<'a>(state: &'a Workspace, idea: &'a Idea) -> Vec<&'a Idea> {
    let mut found = vec![idea];
    let mut index = 0;
    while let Some(parent) = found.get(index).map(|parent| parent.id.clone()) {
        found.extend(state.nucleus.ideas.iter().filter(|child| child.parent.as_deref() == Some(parent.as_str())));
        index += 1;
    }
    found
}

pub fn progress(state: &Workspace, note: &Note) -> (usize, usize) {
    of_note(state, note).map_or((0, 0), Idea::progress)
}

fn line(glyph: &'static str, color: Hsla, text: String, muted: Hsla) -> AnyElement {
    div()
        .flex()
        .gap(px(6.0))
        .child(div().flex_none().min_w(px(10.0)).text_color(color).child(glyph))
        .child(div().flex_1().min_w_0().text_color(muted).child(text))
        .into_any_element()
}

fn group(
    note: &Note,
    title: &str,
    color: Hsla,
    lines: Vec<AnyElement>,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) {
    if lines.is_empty() {
        return;
    }
    let folded = crate::note_text::folded(note, title);
    rows.push(crate::note_text::heading(note, title, lines.len(), folded, Some(color), cx));
    if !folded {
        rows.extend(lines);
    }
}

pub fn rows(state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let Some(idea) = of_note(state, note) else { return Vec::new() };
    let theme = ui::theme(cx);
    let mut rows = Vec::new();
    let questions = idea
        .pending()
        .into_iter()
        .filter_map(|entry| match &entry.event {
            Event::Question { text, options, .. } => {
                let options = match options.is_empty() {
                    true => String::new(),
                    false => format!(" · {}", options.join(" · ")),
                };
                Some(line(icons::QUESTION, theme.orange, format!("{text}{options}"), theme.text))
            }
            _ => None,
        })
        .collect();
    group(note, "Questions", theme.orange, questions, &mut rows, cx);
    let blockers =
        idea.blockers().into_iter().map(|text| line(icons::CROSS, theme.orange, text.into(), theme.text)).collect();
    group(note, "Blockers", theme.orange, blockers, &mut rows, cx);
    let steps = idea
        .steps()
        .into_iter()
        .filter(|(_, done)| !done)
        .map(|(text, _)| line("○", theme.muted, text.into(), theme.text))
        .collect();
    group(note, "Steps", theme.blue, steps, &mut rows, cx);
    let results =
        idea.results().into_iter().map(|text| line(icons::CHECK, theme.green, text.into(), theme.text)).collect();
    group(note, "Results", theme.green, results, &mut rows, cx);
    rows
}

pub fn plan_rows(state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    if note.name != "plan" {
        return Vec::new();
    }
    let theme = ui::theme(cx);
    let lines = state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.parent.is_none())
        .map(|idea| {
            let family = family(state, idea);
            let asks = family.iter().map(|member| member.pending().len()).sum::<usize>();
            let blocked = family.iter().any(|member| !member.blockers().is_empty());
            let (done, total) = idea.progress();
            let finished = total > 0 && done == total && asks == 0 && !blocked;
            let linked =
                idea.note.as_ref().and_then(|name| state.nucleus.notes.iter().find(|known| known.name == *name));
            let title = linked
                .map(|linked| if linked.title.is_empty() { linked.name.clone() } else { linked.title.clone() })
                .unwrap_or_else(|| idea.id.clone());
            let badge = match (asks, blocked) {
                (0, false) => None,
                (0, true) => Some((icons::CROSS.to_string(), theme.orange)),
                (asks, _) => Some((format!("{} {asks}", icons::QUESTION), theme.orange)),
            };
            let row = div()
                .id(SharedString::from(format!("plan-idea-{}", idea.id)))
                .flex()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(10.0))
                        .text_color(if finished { theme.green } else { theme.muted })
                        .child(if finished { "✓" } else { "○" }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(finished, |this| this.text_color(theme.faint))
                        .child(title),
                )
                .children(badge.map(|(text, color)| div().flex_none().text_color(color).child(text)))
                .when(total > 0, |this| {
                    let color = if done == total { theme.green } else { theme.faint };
                    this.child(div().flex_none().text_color(color).child(format!("{done}/{total}")))
                });
            match linked.map(|linked| linked.name.clone()) {
                Some(name) => row
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.hover))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        crate::nucleus_view::flash(view, name.clone(), cx);
                    }))
                    .into_any_element(),
                None => row.into_any_element(),
            }
        })
        .collect();
    let mut rows = Vec::new();
    group(note, "Ideas", theme.accent, lines, &mut rows, cx);
    rows
}

pub fn show(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let theme = ui::theme(cx);
    let items: Vec<_> = state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.parent.is_none())
        .filter_map(|idea| {
            let name = idea.note.clone().filter(|name| state.nucleus.notes.iter().any(|known| known.name == *name))?;
            let (done, total) = idea.progress();
            let asks = family(state, idea).iter().map(|member| member.pending().len()).sum::<usize>();
            let detail = match asks {
                0 => format!("{done}/{total}"),
                asks => format!("{} {asks} · {done}/{total}", icons::QUESTION),
            };
            let item = palette::Item::new(idea.id.clone(), move |view, window, cx| {
                crate::nucleus::set_shown(view, true, window, cx);
                crate::nucleus_view::flash(view, name.clone(), cx);
            })
            .glyph(icons::NOTE, Some(theme.yellow))
            .detail(detail);
            Some(item)
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("show idea", "flashes its note beside the Nucleus chat", items, 0, cx));
    view.show_palette(palette, window, cx);
}
