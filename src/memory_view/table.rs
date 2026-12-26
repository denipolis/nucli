use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Focusable, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    point, px,
};
use nucli_core::page::BAR;

use super::{Dialog, close, folder, items, open};
use crate::nucleus::memory::facts::{self, Fact};
use crate::settings_list::{found, spot, terms};
use crate::settings_view::row::{frame, icon, marked};
use crate::theme::Theme;
use crate::window::WorkspaceView;
use crate::{icons, motion, motion::Appear, settings, settings_view, ui};

pub const LEFT: f32 = 24.0;
const RIGHT: f32 = 12.0;
const END: f32 = 24.0;
const GAP: f32 = 20.0;
const TITLE: (usize, usize) = (16, 40);
const CHANGED: usize = 14;
const SEARCH: f32 = 42.0;
const LEAST: (usize, usize) = (90, 6);
const BEFORE: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Column {
    Title,
    Line,
    Changed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sort {
    column: Column,
    reversed: bool,
}

impl Default for Sort {
    fn default() -> Sort {
        Sort { column: Column::Changed, reversed: false }
    }
}

impl Sort {
    fn toward(self, column: Column) -> Sort {
        Sort { column, reversed: self.column == column && !self.reversed }
    }

    fn glyph(self) -> &'static str {
        if (self.column == Column::Changed) == self.reversed { icons::ARROW_UP } else { icons::ARROW_DOWN }
    }
}

pub fn rows(facts: &[Fact], query: &str, sort: Sort) -> Vec<(Fact, String)> {
    let mut rows: Vec<_> = facts.iter().filter_map(|fact| Some((fact.clone(), hit(fact, query)?))).collect();
    match sort.column {
        Column::Title => rows.sort_by_cached_key(|(fact, _)| fact.title.to_lowercase()),
        Column::Line => rows.sort_by_cached_key(|(fact, _)| fact.line.to_lowercase()),
        Column::Changed => {}
    }
    if sort.reversed {
        rows.reverse();
    }
    rows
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
        terms.iter().any(|term| spot(&line, term).is_some()).then_some(line)
    })
}

fn within(line: String, query: &str, room: usize) -> String {
    let length = |text: &str| text.chars().count();
    let first = terms(query).iter().filter_map(|term| spot(&line, term)).min_by_key(|range| range.start);
    let Some(first) = first.filter(|range| length(&line) > room && length(&line[..range.end]) >= room) else {
        return line;
    };
    let cut = line[..first.start].char_indices().rev().nth(BEFORE).map_or(0, |(cut, _)| cut);
    let start = line[cut..first.start].find(' ').map_or(first.start, |space| cut + space + 1);
    format!("\u{2026}{}", &line[start..])
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Fit {
    title: usize,
    line: usize,
    rows: usize,
}

impl Fit {
    fn grown(self, name: &str, facts: &[Fact]) -> Fit {
        let longest = |text: fn(&Fact) -> &str| facts.iter().map(|fact| text(fact).chars().count()).max().unwrap_or(0);
        Fit {
            title: self.title.max(name.chars().count()).max(longest(|fact| &fact.title)),
            line: self.line.max(longest(|fact| &fact.line)),
            rows: self.rows.max(facts.len()),
        }
    }

    fn sized(self, char: f32, most: f32) -> (f32, f32) {
        let half = (most * 0.4 / char) as usize;
        let title = self.title.clamp(TITLE.0, TITLE.1).min(half.max(TITLE.0)) as f32 * char + GAP;
        let line = self.line as f32 * char + GAP;
        let needed = LEFT + title + line + CHANGED as f32 * char + END + RIGHT + 2.0;
        (title, needed.max(LEAST.0 as f32 * char).min(most).ceil())
    }
}

pub struct Sheet {
    pub theme: Rc<Theme>,
    pub width: f32,
    pub title: f32,
    pub row: f32,
    char: f32,
    name: String,
}

pub fn sheet(view: &WorkspaceView, window: &Window, cx: &App) -> Option<(Sheet, f32)> {
    let dialog = view.memory.dialog.as_ref()?;
    let name = view.store(cx).workspace(&dialog.workspace).map(|state| state.name.clone()).unwrap_or_default();
    let name = format!("Memory of {name}");
    let facts = view.memory.facts(&dialog.workspace).unwrap_or_default();
    let fit = dialog.fit.get().grown(&name, &facts);
    dialog.fit.set(fit);
    let settings = settings::here(cx);
    let (char, row) = (settings.ui_font_size() * 0.6, settings.ui_line(1.5) + 8.0);
    let (title, width) = fit.sized(char, settings_view::dialog_width(false, window, cx).0);
    let height = row * (fit.rows.max(LEAST.1) + 2) as f32 + 24.0;
    Some((Sheet { theme: ui::theme(cx), width, title, row, char, name }, height.ceil()))
}

pub fn quiet(id: &'static str, glyph: &'static str, label: &'static str, theme: &Theme) -> Stateful<Div> {
    let accent = theme.accent;
    div()
        .id(id)
        .flex()
        .flex_none()
        .gap(px(8.0))
        .text_color(theme.muted)
        .hover(move |style| style.text_color(accent))
        .child(glyph)
        .child(label)
}

impl Sheet {
    pub fn bar(&self) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(self.row + 13.0))
            .pl(px(LEFT))
            .pr(px(RIGHT))
            .bg(self.theme.surface)
            .border_b_1()
            .border_color(self.theme.border)
    }

    pub fn name(&self) -> Div {
        div().flex_none().w(px(self.title)).pr(px(GAP)).truncate().child(self.name.clone())
    }

    pub fn close(&self, cx: &Context<WorkspaceView>) -> impl IntoElement + use<> {
        let button = icon("memory-close", icons::CLOSE, "Close", &self.theme);
        let button = button.on_click(cx.listener(|view, _, window, cx| close(view, window, cx)));
        self.end().child(button)
    }

    fn end(&self) -> Div {
        div().flex().flex_none().justify_center().w(px(END))
    }

    fn changed(&self) -> Div {
        div().flex_none().w(px(self.char * CHANGED as f32))
    }

    fn room(&self) -> usize {
        let others = LEFT + self.title + self.char * CHANGED as f32 + END + RIGHT + 2.0 + GAP;
        ((self.width - others) / self.char).max(0.0) as usize
    }

    fn line(&self) -> Div {
        div().flex_1().min_w_0().pr(px(GAP))
    }
}

pub fn page(view: &WorkspaceView, sheet: &Sheet, cx: &Context<WorkspaceView>) -> Option<AnyElement> {
    let dialog = view.memory.dialog.as_ref()?;
    let known = view.memory.known.get(&dialog.workspace).cloned().flatten();
    let theme = &sheet.theme;
    let all = known.as_ref().map(|facts| facts.len()).unwrap_or_default();
    let query = dialog.query(cx);
    let rows = view.memory.rows(cx);
    let folder = known.is_some().then(|| folder(&dialog.workspace));
    let bar = sheet
        .bar()
        .child(sheet.name())
        .child(sheet.line().children((all > 0).then(|| search(dialog, sheet, rows.len(), all, cx))))
        .child(sheet.changed().children(folder.map(|folder| {
            quiet("memory-folder", icons::FOLDER_OPEN, "Open folder", theme)
                .on_click(move |_, _, cx| cx.open_with_system(&folder))
        })))
        .child(sheet.close(cx));
    let note = match (all, rows.len()) {
        (0, _) => Some("Empty. The Nucleus saves your preferences and decisions here".to_string()),
        (_, 0) => Some(format!("No memory matches \"{query}\"")),
        _ => None,
    };
    let list = div()
        .id("memory-rows")
        .size_full()
        .py(px(4.0))
        .overflow_y_scroll()
        .track_scroll(&dialog.scroll)
        .children(rows.into_iter().map(|(fact, line)| row(dialog, sheet, fact, line, &query, cx)))
        .children(note.map(|note| div().px(px(LEFT)).py(px(4.0)).text_color(theme.muted).child(note)));
    let body = div().flex().flex_col().flex_1().min_h_0().children((all > 0).then(|| heads(dialog, sheet, cx))).child(
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .children(thumb(dialog, theme, cx))
            .on_mouse_move(cx.listener(drag)),
    );
    let body = body.appear("memory-table", motion::SLOW, px(0.0));
    Some(div().flex().flex_col().flex_1().min_h_0().child(bar).child(body).into_any_element())
}

fn search(dialog: &Dialog, sheet: &Sheet, shown: usize, all: usize, cx: &Context<WorkspaceView>) -> Div {
    let theme = &sheet.theme;
    let input = dialog.search.clone();
    let filled = !input.read(cx).text.is_empty();
    let (focus, clear) = (input.focus_handle(cx), input.clone());
    frame(sheet.char * SEARCH, theme)
        .max_w_full()
        .flex()
        .items_center()
        .gap(px(8.0))
        .bg(theme.background)
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
        .child(div().flex_none().text_color(theme.faint).child(icons::SEARCH))
        .child(div().flex_1().min_w_0().child(input))
        .when(filled, |this| {
            this.child(div().flex_none().text_color(theme.faint).child(format!("{shown} of {all}"))).child(
                icon("memory-clear", icons::CLOSE, "Clear", theme)
                    .on_click(move |_, _, cx| clear.update(cx, |input, cx| input.clear(cx))),
            )
        })
}

fn heads(dialog: &Dialog, sheet: &Sheet, cx: &Context<WorkspaceView>) -> Div {
    let theme = &sheet.theme;
    let head = |cell: Div, column: Column, label: &'static str| {
        let active = dialog.sort.column == column;
        let next = dialog.sort.toward(column);
        cell.child(
            div()
                .id(label)
                .flex()
                .gap(px(8.0))
                .text_color(if active { theme.text } else { theme.muted })
                .hover(|style| style.text_color(theme.accent))
                .child(label)
                .when(active, |this| this.child(div().text_color(theme.accent).child(dialog.sort.glyph())))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(dialog) = &mut view.memory.dialog {
                        dialog.sort = next;
                        dialog.scroll.set_offset(point(px(0.0), px(0.0)));
                    }
                    cx.notify();
                })),
        )
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(sheet.row + 1.0))
        .pl(px(LEFT))
        .pr(px(RIGHT))
        .border_b_1()
        .border_color(theme.border)
        .child(head(div().flex().flex_none().w(px(sheet.title)), Column::Title, "Title"))
        .child(head(sheet.line().flex(), Column::Line, "Summary"))
        .child(head(sheet.changed().flex(), Column::Changed, "Changed"))
        .child(sheet.end())
}

fn row(
    dialog: &Dialog,
    sheet: &Sheet,
    fact: Fact,
    line: String,
    query: &str,
    cx: &Context<WorkspaceView>,
) -> Stateful<Div> {
    let theme = &sheet.theme;
    let id = SharedString::from(format!("memory:{}", fact.file.display()));
    let selected = dialog.selected.as_ref() == Some(&fact.file);
    let cut = fact.title.chars().count() as f32 * sheet.char > sheet.title - GAP + 0.5;
    let title = SharedString::from(fact.title.clone());
    let line = within(line, query, sheet.room());
    let day = facts::day(fact.modified, chrono::Local::now());
    let lit = theme.text.opacity(0.13);
    let entries = {
        let (workspace, fact) = (dialog.workspace.clone(), fact.clone());
        Rc::new(move || items(&workspace, &fact))
    };
    let more = icon("menu", icons::ELLIPSIS, "More", theme).on_click({
        let entries = entries.clone();
        cx.listener(move |view, event: &ClickEvent, _, cx| {
            cx.stop_propagation();
            view.open_menu(event.position(), entries(), cx);
        })
    });
    let workspace = dialog.workspace.clone();
    div()
        .id(id.clone())
        .group(id.clone())
        .flex()
        .flex_none()
        .items_center()
        .h(px(sheet.row))
        .pl(px(LEFT))
        .pr(px(RIGHT))
        .map(|this| if selected { this.bg(theme.selection) } else { this.hover(|style| style.bg(lit)) })
        .child(
            div()
                .id("title")
                .flex_none()
                .w(px(sheet.title))
                .pr(px(GAP))
                .child(div().truncate().child(marked(title.clone(), query, theme)))
                .when(cut, |this| this.tooltip(ui::tooltip(title))),
        )
        .child(sheet.line().text_color(theme.muted).child(div().truncate().child(marked(line.into(), query, theme))))
        .child(
            sheet
                .changed()
                .id("day")
                .text_color(if selected { theme.muted } else { theme.faint })
                .group_hover(id.clone(), |style| style.text_color(theme.muted))
                .child(day),
        )
        .child(
            sheet.end().when(!selected, |this| this.invisible().group_hover(id, |style| style.visible())).child(more),
        )
        .on_click(cx.listener(move |view, _, window, cx| open::show(view, workspace.clone(), fact.clone(), window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                view.open_menu(event.position, entries(), cx);
            }),
        )
}

struct Track {
    length: Pixels,
    room: Pixels,
    hidden: Pixels,
}

fn track(dialog: &Dialog) -> Option<Track> {
    let (view, hidden) = (dialog.scroll.bounds().size.height, dialog.scroll.max_offset().y);
    let length = (view * (view / (view + hidden).max(px(1.0)))).max(px(28.0)).min(view);
    (view > px(0.0) && hidden > px(0.0)).then_some(Track { length, room: view - length, hidden })
}

fn thumb(dialog: &Dialog, theme: &Theme, cx: &Context<WorkspaceView>) -> Option<Stateful<Div>> {
    let Track { length, room, hidden } = track(dialog)?;
    let top = room * (-dialog.scroll.offset().y / hidden);
    let (held, lit) = (dialog.grabbed.is_some(), theme.faint);
    let line = div().size_full().bg(if held { lit } else { theme.border });
    let bar = div().id("memory-bar").group("memory-bar").absolute().right_0().top(top).w(px(BAR)).h(length).px(px(2.0));
    let grab =
        move |view: &mut WorkspaceView, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<WorkspaceView>| {
            if let Some(dialog) = &mut view.memory.dialog {
                dialog.grabbed = Some(event.position.y - top);
            }
            cx.stop_propagation();
            cx.notify();
        };
    let line = line.group_hover("memory-bar", |style| style.bg(lit));
    Some(bar.occlude().child(line).on_mouse_down(MouseButton::Left, cx.listener(grab)))
}

fn drag(view: &mut WorkspaceView, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(dialog) = &mut view.memory.dialog else { return };
    let Some(from) = dialog.grabbed else { return };
    if event.pressed_button != Some(MouseButton::Left) {
        dialog.grabbed = None;
    } else if let Some(Track { room, hidden, .. }) = track(dialog) {
        let part = ((event.position.y - from) / room.max(px(1.0))).clamp(0.0, 1.0);
        dialog.scroll.set_offset(point(px(0.0), -hidden * part));
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(files: &[(&str, &str, &str, &str)]) -> Vec<Fact> {
        let dir = std::env::temp_dir().join(format!("nucleus-table-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let index: String =
            files.iter().map(|(file, title, line, _)| format!("- [{title}]({file}) - {line}\n")).collect();
        std::fs::write(dir.join("MEMORY.md"), index).unwrap();
        for (age, (file, _, _, text)) in files.iter().enumerate() {
            let path = dir.join(file);
            std::fs::write(&path, text).unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * age as u64);
            std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
        }
        let facts = facts::read(&dir).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        facts
    }

    #[test]
    fn shows_the_sentence_that_matches() {
        let text = "Colors.\n\n- Only **north** `bed` names.\n- They stay on the map until the spring rain.\n";
        let fact = sample(&[("labels.md", "Labels", "green for sown", text)]).remove(0);
        assert_eq!(hit(&fact, "").as_deref(), Some("green for sown"));
        assert_eq!(hit(&fact, "label sown").as_deref(), Some("green for sown"));
        assert_eq!(hit(&fact, "tomato"), None);
        assert_eq!(hit(&fact, "label bed").as_deref(), Some("Only north bed names."));
        let line = hit(&fact, "spring").unwrap();
        assert_eq!(within(line.clone(), "spring", 42), line);
        assert_eq!(within(line.clone(), "spring", 39), line);
        assert_eq!(within(line.clone(), "spring", 30), "\u{2026}map until the spring rain.");
        assert_eq!(within(line.clone(), "", 30), line);
    }

    #[test]
    fn sorts_by_the_clicked_column() {
        let facts = sample(&[("a.md", "pond", "b", "x"), ("b.md", "Bees", "C", "x"), ("c.md", "gate", "a", "x")]);
        let titles = |sort| rows(&facts, "", sort).into_iter().map(|(fact, _)| fact.title).collect::<Vec<_>>();
        let newest = Sort::default();
        assert_eq!(
            (titles(newest), newest.glyph()),
            (vec!["pond".into(), "Bees".into(), "gate".into()], icons::ARROW_DOWN)
        );
        let oldest = newest.toward(Column::Changed);
        assert_eq!(
            (titles(oldest), oldest.glyph()),
            (vec!["gate".into(), "Bees".into(), "pond".into()], icons::ARROW_UP)
        );
        assert_eq!(oldest.toward(Column::Changed), newest);
        let named = oldest.toward(Column::Title);
        assert_eq!(
            (titles(named), named.glyph()),
            (vec!["Bees".into(), "gate".into(), "pond".into()], icons::ARROW_UP)
        );
        assert_eq!(titles(named.toward(Column::Line)), ["gate", "pond", "Bees"]);
    }

    #[test]
    fn the_dialog_is_as_wide_as_its_table_and_never_shrinks() {
        let few = Fit::default().grown("Memory of Pond", &sample(&[("a.md", "Gate", "closed at night", "x")]));
        let (title, width) = few.sized(8.0, 1000.0);
        assert_eq!((title, width), (16.0 * 8.0 + GAP, 720.0));
        let long = "closed at night, and also by day when the wind comes from the sea and the birds are inside";
        let more = few.grown("Memory of Pond", &sample(&[("a.md", "The gate behind the pump house", long, "x")]));
        let (title, width) = more.sized(8.0, 1200.0);
        assert_eq!(title, 30.0 * 8.0 + GAP);
        assert!(width > 720.0 && width < 1200.0);
        assert_eq!(more.sized(8.0, 1000.0).1, 1000.0);
        assert_eq!(more.grown("", &[]), more);
        assert!(more.sized(8.0, 480.0).0 < 480.0 * 0.45);
    }
}
