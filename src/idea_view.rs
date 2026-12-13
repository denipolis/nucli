use gpui::{AnyElement, Context, Hsla, IntoElement, ParentElement, Styled, div, px};

use crate::ideas::{Event, Idea};
use crate::persist::Note;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub fn of_note<'a>(state: &'a Workspace, note: &Note) -> Option<&'a Idea> {
    state.nucleus.ideas.iter().find(|idea| idea.parent.is_none() && idea.note.as_deref() == Some(note.name.as_str()))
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
