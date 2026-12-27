use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, HighlightStyle, InteractiveElement, IntoElement, ListAlignment, ListState,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText, WeakEntity, Window, div, list, px,
};
use nucli_core::icons;
use nucli_core::theme::{Theme, Token};
use nucli_core::uplink::protocol::{LineKind, RemoteLine, Response};

use crate::home::Home;
use crate::notes::{Lines, Note};
use crate::{haptic, ui};

const AROUND: usize = 3;
const TEXT: f32 = 13.0;
const LINE: f32 = 21.0;
const COLUMN: f32 = TEXT * 0.6;
const INDENT: usize = 16;

pub type Colors = Vec<Vec<(usize, usize, usize)>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Line(usize),
    Fold(Range<usize>),
}

pub struct Code {
    pub lines: Rc<Vec<RemoteLine>>,
    rows: Rc<Vec<Row>>,
    colors: Rc<Colors>,
    list: ListState,
    picked: Option<(usize, usize)>,
}

fn rows(lines: &[RemoteLine]) -> Vec<Row> {
    let mut near = vec![false; lines.len()];
    for (index, _) in lines.iter().enumerate().filter(|(_, line)| line.kind != LineKind::Context) {
        near[index.saturating_sub(AROUND)..(index + AROUND + 1).min(lines.len())].fill(true);
    }
    if !near.contains(&true) {
        return (0..lines.len()).map(Row::Line).collect();
    }
    let mut rows = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let end = near[at..].iter().position(|near| *near).map_or(lines.len(), |next| at + next);
        if end > at + 1 {
            rows.push(Row::Fold(at..end));
            at = end;
        } else {
            rows.push(Row::Line(at));
            at += 1;
        }
    }
    rows
}

type Spans = Vec<(Range<usize>, HighlightStyle)>;

fn spans(text: &str, colors: &[(usize, usize, usize)], theme: &Theme) -> (usize, String, Spans) {
    let shown = text.replace('\t', "    ");
    let indent = (shown.len() - shown.trim_start_matches(' ').len()).min(INDENT);
    let shift = |at: usize| (at + 3 * text[..at].matches('\t').count()).saturating_sub(indent);
    let mut last = 0;
    let highlights = colors
        .iter()
        .filter_map(|(start, end, token)| {
            let fits = *start >= last && start < end && text.is_char_boundary(*start) && text.is_char_boundary(*end);
            let token = Token::ALL.get(*token).filter(|_| fits && *end <= text.len())?;
            last = *end;
            Some((shift(*start)..shift(*end), HighlightStyle::color(theme.syntax.color(*token))))
        })
        .collect();
    (indent, shown[indent..].to_string(), highlights)
}

impl Code {
    pub fn of(response: &Response) -> Option<Code> {
        let lines = match response {
            Response::Diff { lines } => lines.clone(),
            Response::File { text, binary: false, .. } => {
                let line = |(index, text): (usize, &str)| RemoteLine {
                    text: text.to_string(),
                    old: Some(index + 1),
                    new: Some(index + 1),
                    ..Default::default()
                };
                text.lines().enumerate().map(line).collect()
            }
            _ => return None,
        };
        let rows = rows(&lines);
        let list = ListState::new(rows.len(), ListAlignment::Top, px(400.0));
        let (lines, rows) = (Rc::new(lines), Rc::new(rows));
        Some(Code { lines, rows, colors: Default::default(), list, picked: None })
    }

    pub fn paint(&mut self, colors: Colors) {
        if colors.len() == self.lines.len() {
            self.colors = Rc::new(colors);
        }
    }

    pub fn show(&self, number: usize) {
        let found = self.rows.iter().position(|row| match row {
            Row::Line(index) => self.lines[*index].new == Some(number),
            Row::Fold(range) => range.clone().any(|index| self.lines[index].new == Some(number)),
        });
        if let Some(at) = found {
            self.list.scroll_to(gpui::ListOffset { item_ix: at.saturating_sub(4), offset_in_item: px(0.0) });
        }
    }

    pub fn unfold(&mut self, at: usize) {
        let Some(Row::Fold(range)) = self.rows.get(at).cloned() else { return };
        let count = range.len();
        Rc::make_mut(&mut self.rows).splice(at..at + 1, range.map(Row::Line));
        self.list.splice(at..at + 1, count);
    }

    pub fn pick(&mut self, index: usize) {
        self.picked = match self.picked {
            Some((from, to)) if from == to && from == index => None,
            Some((from, to)) if from == to => Some((from.min(index), from.max(index))),
            _ => Some((index, index)),
        };
    }

    pub fn drop_pick(&mut self) {
        self.picked = None;
    }

    pub fn picked(&self) -> Option<Lines> {
        let (from, to) = self.picked?;
        Lines::of(self.lines.get(from..=to)?)
    }

    pub fn picked_text(&self) -> String {
        let lines = self.picked.and_then(|(from, to)| self.lines.get(from..=to)).unwrap_or_default();
        lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    pub fn remeasure(&self) {
        self.list.remeasure();
    }

    pub fn view(&self, notes: Vec<Note>, target: Option<usize>, cx: &Context<Home>) -> AnyElement {
        let last = self.lines.iter().filter_map(|line| line.new.max(line.old)).max().unwrap_or(1);
        let drawn = Drawn {
            lines: self.lines.clone(),
            rows: self.rows.clone(),
            colors: self.colors.clone(),
            picked: self.picked,
            gutter: last.to_string().len(),
            notes,
            target,
            home: cx.entity().downgrade(),
        };
        list(self.list.clone(), move |at, window, cx| drawn.row(at, window, cx))
            .flex_1()
            .min_h_0()
            .w_full()
            .text_size(px(TEXT))
            .line_height(px(LINE))
            .into_any_element()
    }
}

struct Drawn {
    lines: Rc<Vec<RemoteLine>>,
    rows: Rc<Vec<Row>>,
    colors: Rc<Colors>,
    picked: Option<(usize, usize)>,
    gutter: usize,
    notes: Vec<Note>,
    target: Option<usize>,
    home: WeakEntity<Home>,
}

impl Drawn {
    fn row(&self, at: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = ui::theme(window, cx);
        match self.rows.get(at) {
            Some(Row::Line(index)) => self.line(*index, &theme).into_any_element(),
            Some(Row::Fold(range)) => self.fold(at, range.len(), &theme).into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn fold(&self, at: usize, count: usize, theme: &Theme) -> impl IntoElement {
        let home = self.home.clone();
        div()
            .id(("fold", at))
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(36.0))
            .px(px(12.0))
            .bg(theme.surface)
            .text_color(theme.muted)
            .active(|style| style.bg(theme.hover))
            .child(icons::EXPAND_ALL)
            .child(format!("{count} unchanged lines"))
            .on_click(move |_, _, cx| {
                let _ = home.update(cx, |home, cx| {
                    if let Some(code) = &mut home.code {
                        code.unfold(at);
                    }
                    cx.notify();
                });
            })
    }

    fn line(&self, index: usize, theme: &Theme) -> Div {
        let line = &self.lines[index];
        let picked = self.picked.is_some_and(|(from, to)| (from..=to).contains(&index));
        let aimed = self.target.is_some() && self.target == line.new;
        let (sign, tone) = match line.kind {
            LineKind::Added => ("+", Some(theme.green)),
            LineKind::Removed => ("-", Some(theme.red)),
            LineKind::Context => ("", None),
        };
        let background = match tone {
            _ if picked || aimed => Some(theme.selection),
            Some(tone) => Some(tone.opacity(0.12)),
            None => None,
        };
        let colors = self.colors.get(index).map(Vec::as_slice).unwrap_or_default();
        let (indent, text, highlights) = spans(&line.text, colors, theme);
        let number = line.new.or(line.old).map(|number| number.to_string()).unwrap_or_default();
        let home = self.home.clone();
        let row = div()
            .id(("line", index))
            .w_full()
            .flex()
            .items_start()
            .min_h(px(LINE))
            .when_some(background, |this, background| this.bg(background))
            .child(
                div()
                    .flex_none()
                    .w(px(self.gutter as f32 * COLUMN + 14.0))
                    .pr(px(6.0))
                    .flex()
                    .justify_end()
                    .text_color(if picked { theme.accent } else { theme.faint })
                    .child(number),
            )
            .child(div().flex_none().w(px(16.0)).text_color(tone.unwrap_or(theme.faint)).child(sign))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(indent as f32 * COLUMN))
                    .pr(px(8.0))
                    .text_color(theme.text)
                    .child(StyledText::new(text).with_highlights(highlights)),
            )
            .on_click(move |_, _, cx| {
                haptic::select();
                let _ = home.update(cx, |home, cx| {
                    if let Some(code) = &mut home.code {
                        code.pick(index);
                    }
                    cx.notify();
                });
            });
        let notes = self.notes.iter().enumerate().filter(|(_, note)| note.lines.ends(line));
        div().w_full().flex().flex_col().child(row).children(notes.map(|(at, note)| {
            let (home, held) = (self.home.clone(), note.clone());
            div()
                .id(SharedString::from(format!("note:{index}:{at}")))
                .flex()
                .gap(px(8.0))
                .my(px(4.0))
                .mx(px(12.0))
                .px(px(10.0))
                .py(px(8.0))
                .border_1()
                .border_color(theme.accent)
                .bg(theme.surface)
                .text_size(ui::small())
                .active(|style| style.bg(theme.hover))
                .child(div().flex_none().text_color(theme.accent).child(icons::NOTE))
                .child(div().flex_1().min_w_0().text_color(theme.text).child(note.text.clone()))
                .on_click(move |_, _, cx| {
                    let _ = home.update(cx, |home, cx| home.mark_menu(&held, cx));
                })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: LineKind, old: Option<usize>, new: Option<usize>) -> RemoteLine {
        RemoteLine { kind, text: String::new(), old, new }
    }

    #[test]
    fn folds_what_did_not_change() {
        let same = |number| line(LineKind::Context, Some(number), Some(number));
        let mut lines: Vec<RemoteLine> = (1..=20).map(same).collect();
        assert_eq!(rows(&lines), (0..20).map(Row::Line).collect::<Vec<_>>());
        lines.insert(10, line(LineKind::Added, None, Some(11)));
        let shown = rows(&lines);
        assert_eq!((&shown[0], &shown[1], &shown[7]), (&Row::Fold(0..7), &Row::Line(7), &Row::Line(13)));
        assert_eq!(shown.last(), Some(&Row::Fold(14..21)));
        let mut code = Code::of(&Response::Diff { lines }).unwrap();
        code.unfold(0);
        assert_eq!((code.rows.len(), &code.rows[6], &code.rows[7]), (15, &Row::Line(6), &Row::Line(7)));
        code.pick(9);
        code.pick(7);
        assert_eq!(code.picked, Some((7, 9)));
        code.pick(8);
        code.pick(8);
        assert_eq!(code.picked, None);
    }

    #[test]
    fn colors_move_with_the_tabs() {
        let theme = nucli_core::theme::resolve("nucli-dark", true, &[]);
        let (indent, text, highlights) = spans("\tlet\ta", &[(1, 4, 0), (3, 5, 1), (5, 6, 1), (6, 90, 1)], &theme);
        assert_eq!((indent, text.as_str()), (4, "let    a"));
        assert_eq!(highlights.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), vec![0..3, 7..8]);
    }
}
