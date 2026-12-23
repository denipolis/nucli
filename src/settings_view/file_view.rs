use gpui::prelude::FluentBuilder;
use gpui::{IntoElement, ParentElement, SharedString, Styled, StyledText, TextRun, Window, div, px};

use super::row::Sheet;
use crate::editor::{self, Row};
use crate::git::LineKind;
use crate::settings;
use crate::terminal::view::font;

const SAMPLE: [&str; 5] = [
    "fn total(items: &[Item]) -> u32 {",
    "\tlet sum = items.iter().map(|item| item.price).sum();",
    "\t// a note a little past the edge, to show where a ruler falls",
    "\tsum  ",
    "}",
];
const CURRENT: usize = 1;

pub fn sample(sheet: &mut Sheet, window: &Window, cx: &gpui::App) {
    let settings = settings::get(cx);
    let options = &settings.editor;
    let theme = sheet.theme.clone();
    let (font_size, cell) = editor::cell(settings, window);
    let rows: Vec<Row> = SAMPLE
        .iter()
        .map(|text| Row { kind: LineKind::Context, text: text.to_string(), old: None, new: None })
        .collect();
    let tokens = editor::highlights(Some("Rust"), &rows);
    let lines = rows.into_iter().zip(tokens).enumerate().map(|(index, (row, tokens))| {
        let base = TextRun {
            len: 0,
            font: font(settings.editor_font(), false, false, settings.ligatures),
            color: theme.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = Vec::new();
        let mut position = 0;
        for (range, token) in tokens {
            if range.start < position {
                continue;
            }
            if range.start > position {
                runs.push(TextRun { len: range.start - position, ..base.clone() });
            }
            position = range.end;
            runs.push(TextRun { len: range.len(), color: editor::token_color(token, &theme), ..base.clone() });
        }
        if position < row.text.len() {
            runs.push(TextRun { len: row.text.len() - position, ..base });
        }
        let marks = if options.whitespace { editor::edge_marks(&row.text) } else { Vec::new() };
        let (text, runs) = editor::expand_tabs(&row.text, runs);
        let current = options.current_line && index == CURRENT;
        div()
            .flex()
            .h(cell.height)
            .when(current, |this| this.bg(theme.hover))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(cell.width * if options.line_numbers { 4.0 } else { 1.0 })
                    .mr(cell.width * 2.0)
                    .text_color(if current { theme.muted } else { theme.faint })
                    .when(options.line_numbers, |this| this.child((index + 1).to_string())),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .when(options.ruler > 0, |this| {
                        this.child(editor::ruler(cell.width * options.ruler as f32, theme.border))
                    })
                    .children(marks.into_iter().map(|(from, marks)| {
                        div()
                            .absolute()
                            .top_0()
                            .left(cell.width * from)
                            .whitespace_nowrap()
                            .text_color(theme.faint)
                            .child(marks)
                    }))
                    .child(div().whitespace_nowrap().child(StyledText::new(SharedString::from(text)).with_runs(runs))),
            )
    });
    sheet.place(
        "sample",
        div()
            .my(px(8.0))
            .py(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .overflow_hidden()
            .font_family(settings.editor_font().to_string())
            .text_size(font_size)
            .line_height(cell.height)
            .children(lines)
            .into_any_element(),
    );
}
