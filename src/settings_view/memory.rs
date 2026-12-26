use gpui::prelude::FluentBuilder;
use gpui::{AnyElement, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px};

use super::row::{Line, Press, Row, Sheet, act, button};
use super::{follows, search};
use crate::nucleus::memory::facts;
use crate::settings_list::{Page, found};
use crate::window::WorkspaceView;
use crate::{icons, memory_view};

const BUTTON: &str = "memory";
const WORDS: &str = "Nucleus Memory memories remembers knows facts learned preferences decisions";

pub fn is_meant(query: &str) -> bool {
    !query.is_empty() && found(WORDS, query)
}

pub fn wanted(view: &WorkspaceView, cx: &gpui::App) -> Vec<String> {
    let Some(page) = &view.settings else { return Vec::new() };
    let store = view.store(cx);
    let scope = page.scope.as_ref().filter(|scope| store.workspace(scope).is_some());
    let shown = store.ui.settings_page == Page::Nucleus || search::searching(page, cx);
    let local = store.workspaces.iter().filter(|state| shown && state.host.is_none());
    let ids = local.map(|state| state.id.clone());
    ids.filter(|id| scope.is_none_or(|scope| scope == id)).collect()
}

fn count(facts: usize) -> String {
    match facts {
        0 => "Empty".into(),
        1 => "1 memory".into(),
        facts => format!("{facts} memories"),
    }
}

pub fn places(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    memory_view::ensure(view, cx);
    let shown = wanted(view, cx);
    for (id, name) in sheet.names.clone().into_iter().filter(|(id, _)| shown.contains(id)) {
        let facts = view.memory.facts(&id);
        let newest = facts.as_ref().and_then(|facts| facts.first()).map(|fact| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(px(sheet.grid.char * 13.0))
                .text_color(sheet.theme.faint)
                .child(facts::day(fact.modified, chrono::Local::now()))
        });
        let name = if sheet.searching { format!("Memory of {name}") } else { name };
        let row = Row::new(format!("memory-of:{id}"), name, div())
            .glyph(icons::WINDOW, sheet.theme.muted)
            .opens(facts.map(|facts| count(facts.len())).unwrap_or_default(), icons::CHEVRON_RIGHT)
            .when_some(newest, Row::icon)
            .act(act(move |press, view, window, cx| {
                if matches!(press, Press::Open | Press::More) {
                    memory_view::show(view, id.clone(), window, cx);
                }
            }));
        sheet.push(row, cx);
    }
}

pub fn bar(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    margin: f32,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    memory_view::ensure(view, cx);
    let line = follows(sheet)?;
    let theme = sheet.theme.clone();
    let id = wanted(view, cx).pop();
    let open = id.map(|id| {
        let selected = sheet.selected.as_deref() == Some(BUTTON);
        let count = view.memory.facts(&id).map(|facts| facts.len().to_string());
        sheet.lines.push(Line {
            id: BUTTON.into(),
            act: act({
                let id = id.clone();
                move |press, view, window, cx| {
                    if press == Press::Open {
                        memory_view::show(view, id.clone(), window, cx);
                    }
                }
            }),
            reset: None,
        });
        button("memory-open", format!("{} Memory", icons::MEMORY), &theme)
            .flex()
            .gap(px(8.0))
            .when(selected, |this| this.bg(theme.selection).border_color(theme.accent))
            .children(count.map(|count| div().text_color(theme.muted).child(count)))
            .on_click(cx.listener(move |view, _, window, cx| memory_view::show(view, id.clone(), window, cx)))
    });
    let line = div()
        .flex()
        .items_center()
        .gap(px(16.0))
        .w(px(sheet.grid.width))
        .h(px(sheet.grid.row() + 13.0))
        .mx(px(margin))
        .pl(px(12.0))
        .child(div().flex_1().min_w_0().truncate().text_color(theme.faint).child(line))
        .children(open);
    Some(div().flex_none().border_b_1().border_color(theme.border).child(line).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_memory_by_its_words() {
        assert!(is_meant("memory") && is_meant("nucleus memories") && !is_meant("font") && !is_meant(""));
    }
}
