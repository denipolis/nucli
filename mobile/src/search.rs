use std::ops::Range;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Focusable, HighlightStyle, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Task, UniformListScrollHandle, Window, div, px, uniform_list,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Request, Response};
use nucli_core::uplink::wire::Key;
use serde::{Deserialize, Serialize};

use crate::home::{Home, Screen};
use crate::{haptic, ui};

const PAUSE: Duration = Duration::from_millis(250);
const LIMIT: usize = 500;
const NAMES: usize = 8;
const ROW: f32 = 44.0;

#[derive(Serialize, Clone, Copy, Default, PartialEq)]
struct Options {
    case: bool,
    word: bool,
    regex: bool,
}

#[derive(Deserialize)]
struct Pos {
    row: usize,
}

#[derive(Deserialize)]
struct Hit {
    start: Pos,
}

#[derive(Deserialize)]
struct Found {
    hit: Hit,
    preview: String,
    range: Range<usize>,
}

#[derive(Deserialize)]
struct FileHits {
    path: String,
    found: Vec<Found>,
}

#[derive(Deserialize)]
struct Outcome {
    files: Vec<FileHits>,
    capped: bool,
}

enum Row {
    Title(&'static str, usize),
    File(String, usize),
    Line { path: String, number: usize, text: SharedString, range: Range<usize> },
}

#[derive(Default)]
pub struct Search {
    options: Options,
    asked: (String, Options),
    names: Vec<String>,
    found: std::rc::Rc<Vec<Row>>,
    capped: bool,
    problem: Option<String>,
    busy: bool,
    scroll: UniformListScrollHandle,
    task: Option<Task<()>>,
}

fn named(names: &[String], text: &str) -> Vec<String> {
    let words: Vec<String> = text.to_lowercase().split_whitespace().map(String::from).collect();
    let mut found: Vec<(bool, usize, &String)> = names
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            let inside = !words.is_empty() && words.iter().all(|word| lower.contains(word));
            inside.then(|| (!words.iter().any(|word| name.contains(word)), path.len(), path))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, _, path)| path.clone()).collect()
}

fn listed(names: Vec<String>, outcome: Option<Outcome>) -> Vec<Row> {
    let mut rows = Vec::new();
    if !names.is_empty() {
        rows.push(Row::Title("Files", names.len()));
        rows.extend(names.into_iter().take(NAMES).map(|path| Row::File(path, 0)));
    }
    let files = outcome.map(|outcome| outcome.files).unwrap_or_default();
    if !files.is_empty() {
        rows.push(Row::Title("In the files", files.iter().map(|file| file.found.len()).sum()));
    }
    for mut file in files {
        rows.push(Row::File(file.path.clone(), file.found.len()));
        file.found.dedup_by_key(|found| found.hit.start.row);
        rows.extend(file.found.into_iter().map(|found| {
            let cut = found.preview.len() - found.preview.trim_start().len();
            let cut = cut.min(found.range.start);
            Row::Line {
                path: file.path.clone(),
                number: found.hit.start.row + 1,
                range: found.range.start - cut..found.range.end - cut,
                text: found.preview[cut..].replace('\t', " ").into(),
            }
        }));
    }
    rows
}

impl Home {
    pub fn open_search(&mut self, key: Key, project: String, window: &mut Window, cx: &mut Context<Self>) {
        self.search = Search::default();
        self.seek.update(cx, |field, cx| field.set("", cx));
        self.go(Screen::Search { key, project }, window, cx);
        window.focus(&self.seek.focus_handle(cx), cx);
    }

    pub fn start_search(&mut self, key: Key, project: String, cx: &mut Context<Self>) {
        let receive = |home: &mut Home, response| {
            if let Response::Tree { files } = response {
                home.search.names = files;
            }
        };
        self.fetch(key, Request::Tree { project }, receive, cx);
    }

    pub fn seek(&mut self, cx: &mut Context<Self>) {
        let Screen::Search { key, project } = self.screen.clone() else { return };
        let asked = (self.seek.read(cx).value().trim().to_string(), self.search.options);
        if self.search.asked == asked {
            return;
        }
        self.search.asked = asked.clone();
        self.search.problem = None;
        let (text, options) = asked;
        if text.chars().count() < 2 {
            let search = &mut self.search;
            (search.found, search.capped, search.busy, search.task) = (Default::default(), false, false, None);
            return cx.notify();
        }
        self.search.busy = true;
        let request = serde_json::json!({
            "text": text, "options": options, "include": "", "exclude": "", "template": null, "max_file_mb": 0,
            "limit": LIMIT,
        });
        let query = serde_json::json!({ "query": "search", "request": request });
        self.search.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let request = Request::Query { project, query };
            let asked = this.update(cx, |home, cx| home.link.update(cx, |link, cx| link.ask(key, request, cx)));
            let Ok(asked) = asked else { return };
            let response = asked.await;
            let _ = this.update(cx, |home, cx| {
                let outcome: Result<Outcome, String> = match response {
                    Ok(Response::Answer { value }) => serde_json::from_value::<Result<Outcome, String>>(value)
                        .unwrap_or_else(|_| Err("The answer could not be read.".into())),
                    Ok(Response::Failed { reason }) => Err(reason),
                    _ => Err("No answer.".into()),
                };
                let search = &mut home.search;
                search.busy = false;
                search.capped = outcome.as_ref().is_ok_and(|outcome| outcome.capped);
                let (outcome, problem) = match outcome {
                    Ok(outcome) => (Some(outcome), None),
                    Err(problem) => (None, Some(problem)),
                };
                search.problem = problem;
                search.found = listed(named(&search.names, &text), outcome).into();
                search.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn go_line(
        &mut self,
        key: Key,
        project: String,
        path: String,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(Screen::File { key, project, path }, window, cx);
        self.target = line;
    }

    pub fn search_screen(&mut self, key: Key, project: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = ui::bar(theme)
            .h(px(ui::HEADER + 6.0))
            .pr(px(12.0))
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(div().flex_1().min_w_0().child(self.seek.clone()));
        let options = self.search.options;
        let chip = |label: &'static str, on: bool, turn: fn(&mut Options)| {
            ui::segment(label, label, 0, on, theme).on_click(cx.listener(move |home, _, _, cx| {
                haptic::select();
                turn(&mut home.search.options);
                home.seek(cx);
            }))
        };
        let chips = ui::segments(theme)
            .child(chip("Match case", options.case, |options| options.case = !options.case))
            .child(chip("Whole word", options.word, |options| options.word = !options.word))
            .child(chip("Regex", options.regex, |options| options.regex = !options.regex));
        let search = &self.search;
        let typed = search.asked.0.chars().count() > 1;
        let body = if let Some(problem) = &search.problem {
            div().flex_1().child(ui::hint(problem.clone(), theme).py(px(24.0))).into_any_element()
        } else if !search.found.is_empty() {
            self.found_list(key, project, cx)
        } else if search.busy {
            self.loading(theme).flex_1().into_any_element()
        } else if typed {
            div()
                .flex_1()
                .child(ui::empty(icons::SEARCH, "Nothing found", "Try another word.", theme))
                .into_any_element()
        } else {
            let hint = "File names and the text inside the files.";
            div().flex_1().child(ui::empty(icons::SEARCH, "Search this project", hint, theme)).into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(chips)
            .child(body)
            .when(search.capped, |this| {
                let hint = format!("Only the first {LIMIT} matches are shown.");
                this.child(ui::hint(hint, theme).border_t_1().border_color(theme.border))
            })
            .into_any_element()
    }

    fn found_list(&self, key: Key, project: &str, cx: &mut Context<Self>) -> AnyElement {
        let (rows, project, home) = (self.search.found.clone(), project.to_string(), cx.entity().downgrade());
        let row = move |index: usize, theme: &Theme| {
            let (path, line) = match rows.get(index)? {
                Row::Title(title, count) => {
                    let title = ui::group("", *title, Some(*count), theme.muted, theme);
                    return Some(
                        div().h(px(ROW)).w_full().flex().flex_col().justify_end().child(title).into_any_element(),
                    );
                }
                Row::File(path, _) => (path.clone(), None),
                Row::Line { path, number, .. } => (path.clone(), Some(*number)),
            };
            let (home, project, target) = (home.clone(), project.clone(), path.clone());
            let row = ui::focusable(("found", index), theme)
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(ROW))
                .w_full()
                .px(px(16.0))
                .border_b_1()
                .border_color(theme.border)
                .active(|style| style.bg(theme.hover))
                .on_click(move |_, window, cx| {
                    let (project, target) = (project.clone(), target.clone());
                    let _ = home.update(cx, |home, cx| home.go_line(key, project, target, line, window, cx));
                });
            Some(match &rows[index] {
                Row::Line { number, text, range, .. } => {
                    let bold = HighlightStyle {
                        background_color: Some(theme.selection),
                        ..HighlightStyle::color(theme.accent)
                    };
                    let fits = text.is_char_boundary(range.start) && text.is_char_boundary(range.end);
                    let marks = fits.then(|| (range.clone(), bold));
                    row.text_size(ui::small())
                        .child(
                            div()
                                .flex_none()
                                .w(px(36.0))
                                .flex()
                                .justify_end()
                                .text_color(theme.faint)
                                .child(number.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(StyledText::new(text.clone()).with_highlights(marks)),
                        )
                        .into_any_element()
                }
                Row::File(_, count) => {
                    let (glyph, color) = icons::file(&path);
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    let folder = path.strip_suffix(&name).unwrap_or_default().trim_end_matches('/').to_string();
                    row.when(*count > 0, |this| this.bg(theme.surface))
                        .child(ui::mark(glyph, color.color(theme.dark)))
                        .child(div().flex_none().max_w(gpui::relative(0.7)).truncate().child(name))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(ui::small())
                                .text_color(theme.faint)
                                .child(folder),
                        )
                        .when(*count > 0, |this| {
                            this.child(div().flex_none().text_color(theme.muted).child(count.to_string()))
                        })
                        .into_any_element()
                }
                Row::Title(..) => row.into_any_element(),
            })
        };
        uniform_list("found", self.search.found.len(), move |range, window, cx| {
            let theme = ui::theme(window, cx);
            range.filter_map(|index| row(index, &theme)).collect()
        })
        .track_scroll(&self.search.scroll)
        .flex_1()
        .min_h_0()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_names_before_matches() {
        let names = ["src/tiles/cache.ts", "src/cache/old.ts", "README.md"].map(String::from);
        assert_eq!(named(&names, "Cache"), ["src/tiles/cache.ts", "src/cache/old.ts"]);
        assert_eq!(named(&names, "cache old"), ["src/cache/old.ts"]);
        assert!(named(&names, " ").is_empty());
        let answer = serde_json::json!({ "capped": false, "files": [{ "path": "a.rs", "found": [{
            "hit": { "start": { "row": 6, "col": 4 }, "end": { "row": 6, "col": 7 } },
            "preview": "    let day = 1;", "range": { "start": 8, "end": 11 }, "replacement": null
        }, {
            "hit": { "start": { "row": 6, "col": 9 }, "end": { "row": 6, "col": 12 } },
            "preview": "    let day = 1;", "range": { "start": 9, "end": 12 }, "replacement": null
        }] }] });
        let rows = listed(vec!["a.rs".into()], serde_json::from_value(answer).ok());
        assert_eq!(rows.len(), 5);
        let Row::Line { number, text, range, .. } = &rows[4] else { panic!() };
        assert_eq!((*number, text.as_ref(), &text[range.clone()]), (7, "let day = 1;", "day"));
    }
}
