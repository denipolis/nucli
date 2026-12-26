mod open;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, px,
};

use super::row::{Line, Press, Row, Sheet, act, frame, icon};
use super::{offer_undo, open_page, open_scope, search, step};
use crate::nucleus::memory::facts::{self, Fact};
use crate::settings_list::{Page, found, spot, terms};
use crate::text_input::{InputEvent, TextInput};
use crate::window::WorkspaceView;
use crate::{actions, icons, menu, nucleus, store};

pub use open::{focus, is_shown, keep, page, resume};

const EVERY: Duration = Duration::from_secs(2);
const TITLE: (usize, usize) = (16, 40);
const BEFORE: usize = 16;
const TOOLS: &str = "memory";
const WORDS: &str = "Nucleus Memory memories remembers knows facts learned preferences decisions";

type Known = Option<Rc<Vec<Fact>>>;

#[derive(Default)]
pub struct State {
    known: HashMap<String, Known>,
    asked: Vec<String>,
    reading: Option<Task<()>>,
    search: Option<(Entity<TextInput>, Subscription)>,
    jump: Rc<Cell<bool>>,
    open: Option<open::Open>,
}

impl State {
    pub fn leave(&mut self) {
        self.search = None;
        self.open.take_if(|open| !open.is_edited());
    }

    fn query(&self, cx: &App) -> String {
        self.search.as_ref().map(|(input, _)| input.read(cx).text.trim().to_lowercase()).unwrap_or_default()
    }

    fn beside(&self, workspace: &str, file: &Path, cx: &App) -> SharedString {
        let (query, facts) = (self.query(cx), self.known.get(workspace).cloned().flatten().unwrap_or_default());
        let rows: Vec<&Path> =
            facts.iter().filter(|fact| hit(fact, &query).is_some()).map(|fact| fact.file.as_path()).collect();
        let at = rows.iter().position(|row| *row == file).unwrap_or_default();
        let next = rows.get(at + 1).or_else(|| rows.get(at.checked_sub(1)?));
        next.map_or_else(|| TOOLS.into(), |file| row_id(file))
    }
}

fn folder(workspace: &str) -> PathBuf {
    nucleus::memory::folder(&nucleus::folder(workspace))
}

fn row_id(file: &Path) -> SharedString {
    format!("memory:{}", file.display()).into()
}

fn count(facts: usize) -> String {
    match facts {
        0 => "Empty".into(),
        1 => "1 memory".into(),
        facts => format!("{facts} memories"),
    }
}

fn date(fact: &Fact, sheet: &Sheet) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_end()
        .w(px(sheet.grid.char * 13.0))
        .text_color(sheet.theme.faint)
        .child(facts::day(fact.modified, chrono::Local::now()))
}

fn polled(view: &WorkspaceView, cx: &App) -> Vec<String> {
    let Some(page) = &view.settings else { return Vec::new() };
    let store = view.store(cx);
    if store.ui.settings_page != Page::Nucleus && !search::searching(page, cx) {
        return Vec::new();
    }
    match &page.scope {
        Some(id) => vec![id.clone()],
        None => store.workspaces.iter().map(|workspace| workspace.id.clone()).collect(),
    }
}

fn refresh(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let task = cx.spawn(async move |view, cx| {
        loop {
            let Ok(ids) = view.update(cx, |view, cx| polled(view, cx)) else { return };
            let read = cx.background_executor().spawn(async move {
                let known = |id: String| (facts::read(&folder(&id)), id);
                ids.into_iter().map(known).collect::<Vec<_>>()
            });
            let read = read.await;
            if view.update(cx, |view, cx| apply(view, read, cx)).is_err() {
                return;
            }
            cx.background_executor().timer(EVERY).await;
        }
    });
    if let Some(page) = &mut view.settings {
        page.memory.reading = Some(task);
    }
}

fn apply(view: &mut WorkspaceView, read: Vec<(Option<Vec<Fact>>, String)>, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &mut view.settings else { return };
    for (facts, id) in read {
        if open::follow(&mut page.memory.open, &id, facts.as_deref().unwrap_or_default(), cx) {
            actions::in_window(&view.workspace, cx, |view, window, cx| view.focus_current(window, cx));
            cx.notify();
        }
        let facts = facts.map(Rc::new);
        if page.memory.known.get(&id) != Some(&facts) {
            page.memory.known.insert(id, facts);
            cx.notify();
        }
    }
}

fn ensure(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let wanted = polled(view, cx);
    let Some(page) = &mut view.settings else { return };
    let memory = &mut page.memory;
    let missing = wanted.iter().any(|id| !memory.known.contains_key(id));
    if memory.reading.is_none() || missing && memory.asked != wanted {
        memory.asked = wanted;
        refresh(view, cx);
    }
}

fn delete(workspace: String, fact: Fact, cx: &mut Context<WorkspaceView>) {
    let dir = folder(&workspace);
    let (from, file) = (dir.clone(), fact.file.clone());
    let removed = cx.background_executor().spawn(async move { facts::remove(&from, &file) });
    cx.spawn(async move |this, cx| {
        let removed = removed.await;
        let _ = this.update(cx, |view, cx| {
            let own = view.workspace.clone();
            let removed = match removed {
                Ok(removed) => removed,
                Err(error) => {
                    let title = format!("Could not delete {}", fact.title);
                    return actions::alert(&own, &title, error.to_string(), cx);
                }
            };
            if let Some(page) = &mut view.settings {
                page.selected = Some(page.memory.beside(&workspace, &fact.file, cx));
                page.memory.open.take_if(|open| open.shows(&workspace, &fact.file));
            }
            actions::in_window(&own, cx, |view, window, cx| view.focus_current(window, cx));
            let title = fact.title.clone();
            let this = cx.weak_entity();
            let undo = move |cx: &mut App| {
                let (dir, removed) = (dir.clone(), removed.clone());
                let (this, own, title) = (this.clone(), own.clone(), title.clone());
                let restored = cx.background_executor().spawn(async move { facts::restore(&dir, &removed) });
                cx.spawn(async move |cx| {
                    let restored = restored.await;
                    let _ = this.update(cx, |view, cx| {
                        if let Err(error) = restored {
                            let title = format!("Could not bring back {title}");
                            actions::alert(&own, &title, error.to_string(), cx);
                        }
                        refresh(view, cx);
                    });
                })
                .detach();
            };
            offer_undo(view, format!("Deleted {}", fact.title), undo, cx);
            refresh(view, cx);
        });
    })
    .detach();
}

fn items(workspace: &str, fact: &Fact) -> Vec<menu::Item> {
    let item = |glyph: &str, label: &str, run: open::Run| {
        let (workspace, fact) = (workspace.to_string(), fact.clone());
        menu::action(format!("{glyph} {label}"), move |view, window, cx| {
            run(view, workspace.clone(), fact.clone(), window, cx)
        })
    };
    vec![
        item(icons::CHEVRON_RIGHT, "Open", open::show),
        item(icons::EDIT, "Edit", open::edit),
        menu::Item::Separator,
        item(icons::TRASH, "Delete", |_, workspace, fact, _, cx| delete(workspace, fact, cx)),
    ]
}

fn go(view: &mut WorkspaceView, workspace: String, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    search::leave(view, cx);
    open_page(view, Page::Nucleus, cx);
    open_scope(view, Some(workspace), cx);
    if let Some(page) = &mut view.settings {
        page.selected = Some(TOOLS.into());
        page.memory.jump.set(true);
    }
    view.focus_current(window, cx);
}

pub fn is_meant(query: &str) -> bool {
    !query.is_empty() && found(WORDS, query)
}

pub fn places(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    ensure(view, cx);
    let Some(page) = &view.settings else { return };
    let known = page.memory.known.clone();
    for (id, name) in sheet.names.clone() {
        if sheet.workspace.as_ref().is_some_and(|scope| *scope != id) {
            continue;
        }
        let Some(facts) = known.get(&id) else { continue };
        let facts = facts.as_deref().map(Vec::as_slice).unwrap_or_default();
        let name = if sheet.searching { format!("Memory of {name}") } else { name };
        let row = Row::new(format!("memory-of:{id}"), name, div())
            .glyph(icons::WINDOW, sheet.theme.muted)
            .opens(count(facts.len()), icons::CHEVRON_RIGHT)
            .when_some(facts.first(), |row, newest| row.icon(date(newest, sheet)))
            .act(act(move |press, view, window, cx| {
                if matches!(press, Press::Open | Press::More) {
                    go(view, id.clone(), window, cx);
                }
            }));
        sheet.push(row, cx);
    }
}

pub fn section(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    sheet.heading("Memory", Vec::new());
    let Some(workspace) = sheet.workspace.clone() else { return places(view, sheet, cx) };
    ensure(view, cx);
    let known = view.settings.as_ref().and_then(|page| page.memory.known.get(&workspace).cloned());
    let Some(known) = known else { return };
    let exists = known.is_some();
    let facts = known.unwrap_or_default();
    let grid = sheet.grid;
    let longest = facts.iter().map(|fact| fact.title.chars().count()).max().unwrap_or_default();
    let most = (grid.width * 0.5 / grid.char) as usize;
    let title = longest.clamp(TITLE.0, TITLE.1).min(most.max(TITLE.0));
    sheet.grid.name = 12.0 + grid.char * (title + 2) as f32;
    let input = (!facts.is_empty()).then(|| search_field(view, window, cx)).flatten();
    let query = view.settings.as_ref().map(|page| page.memory.query(cx)).unwrap_or_default();
    let hits: Vec<(&Fact, String)> = facts.iter().filter_map(|fact| Some((fact, hit(fact, &query)?))).collect();
    let shown =
        if hits.len() == facts.len() { count(facts.len()) } else { format!("{} of {}", hits.len(), facts.len()) };
    tools(view, sheet, shown, input, exists.then(|| folder(&workspace)), cx);
    if hits.is_empty() && !facts.is_empty() {
        sheet.text(format!("No memory matches \"{query}\""), sheet.theme.muted);
    }
    let before = std::mem::replace(&mut sheet.query, query);
    for (fact, line) in hits {
        let cut = fact.title.chars().count() > title;
        let open = {
            let (workspace, fact) = (workspace.clone(), fact.clone());
            act(move |press, view, window, cx| {
                if matches!(press, Press::Open | Press::More) {
                    open::show(view, workspace.clone(), fact.clone(), window, cx);
                }
            })
        };
        let menu = {
            let (workspace, fact) = (workspace.clone(), fact.clone());
            move |_: &App| items(&workspace, &fact)
        };
        let row = Row::new(row_id(&fact.file), fact.title.clone(), div())
            .opens(line, "")
            .icon(date(fact, sheet).mr(px(sheet.grid.char)))
            .when(cut, |row| row.help(fact.title.clone()))
            .act(open)
            .menu(menu);
        sheet.push(row, cx);
    }
    sheet.query = before;
    sheet.grid = grid;
}

fn hit(fact: &Fact, query: &str) -> Option<String> {
    if query.is_empty() || found(&format!("{} {}", fact.title, fact.line), query) {
        return Some(fact.line.clone());
    }
    if !found(&format!("{} {} {}", fact.title, fact.line, fact.text), query) {
        return None;
    }
    let terms = terms(query);
    fact.text.lines().find_map(|line| {
        let line = facts::bare(line).replace(['*', '`'], "");
        let at = terms.iter().filter_map(|term| spot(&line, term)).map(|range| range.start).min()?;
        let cut = line[..at].char_indices().rev().nth(BEFORE).map(|(cut, _)| cut);
        let start = cut.map_or(0, |cut| line[cut..at].find(' ').map_or(at, |space| cut + space + 1));
        Some(if start == 0 { line } else { format!("\u{2026}{}", &line[start..]) })
    })
}

fn search_field(
    view: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<Entity<TextInput>> {
    let memory = &mut view.settings.as_mut()?.memory;
    if let Some((input, _)) = &memory.search {
        return Some(input.clone());
    }
    let input = cx.new(|cx| TextInput::new("Search", cx));
    let events = cx.subscribe_in(&input, window, |view, input, event, window, cx| {
        let delta = match event {
            InputEvent::Changed => return cx.notify(),
            InputEvent::Cancel if !input.read(cx).text.is_empty() => {
                return input.update(cx, |input, cx| input.clear(cx));
            }
            InputEvent::Cancel => 0,
            InputEvent::Up => -1,
            InputEvent::Down | InputEvent::Submit | InputEvent::NextField => 1,
        };
        if let Some(page) = &mut view.settings {
            page.selected = Some(TOOLS.into());
        }
        step(view, delta, window, cx);
    });
    memory.search = Some((input.clone(), events));
    Some(input)
}

fn tools(
    view: &WorkspaceView,
    sheet: &mut Sheet,
    shown: String,
    input: Option<Entity<TextInput>>,
    folder: Option<PathBuf>,
    cx: &Context<WorkspaceView>,
) {
    let (theme, grid) = (sheet.theme.clone(), sheet.grid);
    let selected = sheet.selected.as_deref() == Some(TOOLS);
    let empty = input.is_none();
    let words = "Empty. The Nucleus saves your preferences and decisions here";
    let search = input.clone().map(|input| {
        let filled = !input.read(cx).text.is_empty();
        let clear = input.clone();
        frame(grid.field, &theme)
            .flex()
            .flex_shrink(1.0)
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().text_color(theme.faint).child(icons::SEARCH))
            .child(div().flex_1().min_w_0().child(input))
            .when(filled, |this| {
                let close = icon("memory-clear", icons::CLOSE, "Clear", &theme);
                this.child(close.on_click(move |_, _, cx| clear.update(cx, |input, cx| input.clear(cx))))
            })
    });
    let accent = theme.accent;
    let open = folder.map(|folder| {
        div()
            .id("memory-folder")
            .flex()
            .flex_none()
            .gap(px(8.0))
            .text_color(theme.muted)
            .hover(move |style| style.text_color(accent))
            .child(icons::FOLDER_OPEN)
            .child("Open folder")
            .on_click(move |_, _, cx| cx.open_with_system(&folder))
    });
    let label = div().min_w_0().truncate().pl(px(12.0)).pr(px(8.0)).text_color(theme.muted);
    let line = div()
        .relative()
        .flex()
        .items_center()
        .h(px(grid.row() + 6.0))
        .pr(px(4.0))
        .when(selected, |this| this.bg(theme.selection))
        .child(match empty {
            true => label.flex_1().child(words),
            false => label.flex_none().w(px(grid.name)).child(shown),
        })
        .children(search)
        .when(!empty, |this| this.child(div().flex_1().min_w(px(16.0))))
        .children(open)
        .child(div().flex_none().w(px(grid.char * 2.0 + 8.0)))
        .children(view.settings.as_ref().map(|page| to_top(sheet, page.memory.jump.clone())))
        .when(selected, |this| this.child(super::row::revealer(sheet)));
    let press = input.map(|input| {
        act(move |press, _, window, cx| {
            if press == Press::Open {
                window.focus(&input.focus_handle(cx), cx);
            }
        })
    });
    sheet.lines.push(Line { id: TOOLS.into(), act: press.flatten(), reset: None });
    sheet.place("memory-tools", line);
}

fn to_top(sheet: &Sheet, jump: Rc<Cell<bool>>) -> impl IntoElement + use<> {
    let (scroll, above) = (sheet.scroll.clone(), px(sheet.grid.row() * 1.5));
    canvas(
        move |bounds, window, _| {
            if !jump.take() {
                return;
            }
            let mut offset = scroll.offset();
            offset.y += scroll.bounds().top() + above - bounds.top();
            offset.y = offset.y.max(-scroll.max_offset().y).min(px(0.0));
            scroll.set_offset(offset);
            window.request_animation_frame();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn here(view: &mut WorkspaceView, workspace: &str, cx: &mut Context<WorkspaceView>) {
    let known = view.settings.as_ref().and_then(|page| page.scope.as_deref()) == Some(workspace);
    if !known {
        open_scope(view, Some(workspace.into()), cx);
    }
    if store::store(cx).read(cx).ui.settings_page != Page::Nucleus {
        open_page(view, Page::Nucleus, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_sentence_that_matches() {
        let dir = std::env::temp_dir().join(format!("nucleus-search-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("labels.md"),
            "Colors.\n\n- Only **north** `bed` names.\n- They stay on the map until the spring rain.\n",
        )
        .unwrap();
        std::fs::write(dir.join("MEMORY.md"), "- [Labels](labels.md) - green for sown\n").unwrap();
        let fact = facts::read(&dir).unwrap().remove(0);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(hit(&fact, "").as_deref(), Some("green for sown"));
        assert_eq!(hit(&fact, "label sown").as_deref(), Some("green for sown"));
        assert_eq!(hit(&fact, "tomato"), None);
        assert_eq!(hit(&fact, "label bed").as_deref(), Some("Only north bed names."));
        assert_eq!(hit(&fact, "spring").as_deref(), Some("\u{2026}map until the spring rain."));
        assert!(is_meant("memory") && is_meant("nucleus memories") && !is_meant("font") && !is_meant(""));
    }
}
