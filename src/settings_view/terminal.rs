use std::collections::BTreeMap;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, Bounds, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, canvas, div, px, size,
};
use nucli_core::terminal::render::{self, Look};
use serde_json::{Map, Value, json};

use super::row::{Line, Row, Sheet, act, icon};
use super::{Blank, edit_field, field, frame_row, offer_undo};
use crate::agents::{self, SHELL_ARGUMENTS, ShellProfile};
use crate::commands;
use crate::icons;
use crate::settings;
use crate::settings_list::Setting;
use crate::terminal::GridSize;
use crate::theme::Theme;
use crate::window::WorkspaceView;

const SAMPLE_ROWS: usize = 7;

fn sample_text(theme: &Theme, at_bottom: bool) -> String {
    let near = |from: u8, to: f32| (from as f32 + (to * 255.0 - from as f32) * 0.3) as u8;
    let background = theme.background_rgb;
    let byte = |value: f32| (value * 255.0) as u8;
    let faint = [
        near(byte(background.r), theme.foreground_rgb.r),
        near(byte(background.g), theme.foreground_rgb.g),
        near(byte(background.b), theme.foreground_rgb.b),
    ];
    let colors: String = (0..16).map(|index| format!("\x1b[48;5;{index}m   ")).collect();
    let lines = [
        "\x1b[34m~/projects/app\x1b[0m main".to_string(),
        "\x1b[32m❯\x1b[0m cargo test".to_string(),
        "  test result: \x1b[32mok\x1b[0m. 14 passed  a != b -> c >= d".to_string(),
        format!("  \x1b[38;2;{};{};{}m// faint text a program might print\x1b[0m", faint[0], faint[1], faint[2]),
        format!("  {colors}\x1b[0m"),
        "\x1b[32m❯\x1b[0m ".to_string(),
    ];
    let above = if at_bottom { SAMPLE_ROWS - lines.len() } else { 0 };
    "\r\n".repeat(above) + &lines.join("\r\n")
}

pub fn sample(sheet: &mut Sheet, window: &Window, cx: &App) {
    let workspace = sheet.workspace.clone();
    let theme = crate::ui::theme_of(sheet.scope(), cx);
    let background = theme.background;
    let element = canvas(
        move |bounds, window, cx| {
            let current = workspace.as_deref().map_or_else(|| settings::get(cx), |id| settings::of(cx, id));
            let (font_size, cell) = crate::terminal::view::cell_of(current, window);
            let (across, down) = current.terminal.padding.points();
            let inner = Bounds::new(
                bounds.origin + gpui::point(px(across), px(down)),
                size(bounds.size.width - px(across * 2.0), bounds.size.height - px(down * 2.0)),
            );
            let cols = (f32::from(inner.size.width) / f32::from(cell.width)).floor().max(2.0) as usize;
            let grid = GridSize {
                cols,
                rows: SAMPLE_ROWS,
                cell_width: f32::from(cell.width),
                cell_height: f32::from(cell.height),
            };
            let cursor = crate::terminal::cursor_style(current.cursor, false);
            let config = Config { default_cursor_style: cursor, ..Config::default() };
            let mut term = Term::new(config, &grid, VoidListener);
            let at_bottom = current.terminal.prompt_at_bottom && !cfg!(windows);
            Processor::<StdSyncHandler>::new().advance(&mut term, sample_text(&theme, at_bottom).as_bytes());
            let look = Look {
                theme: &theme,
                family: &current.font,
                ligatures: current.ligatures,
                font_size,
                cell,
                focused: true,
                cursor_hidden: false,
                marked: None,
                hover: None,
                found: &[],
                current: 0,
                contrast: current.terminal.minimum_contrast.ratio(),
            };
            let shown = Bounds::new(inner.origin, size(cell.width * cols as f32, cell.height * SAMPLE_ROWS as f32));
            let frame = render::layout(&std::sync::Arc::new(FairMutex::new(term)), SAMPLE_ROWS, shown, look, window);
            (frame, shown)
        },
        |_, (mut frame, shown), window, cx| render::paint(&mut frame, shown, window, cx),
    );
    let current = sheet.scope().map_or_else(|| settings::get(cx), |id| settings::of(cx, id));
    let (_, cell) = crate::terminal::view::cell_of(current, window);
    let height = cell.height * SAMPLE_ROWS as f32 + px(current.terminal.padding.points().1 * 2.0);
    sheet.place(
        "sample",
        div()
            .my(px(8.0))
            .border_1()
            .border_color(sheet.theme.border)
            .bg(background)
            .overflow_hidden()
            .child(element.w_full().h(height))
            .into_any_element(),
    );
}

fn env_text(env: Option<&Value>) -> String {
    let entries = env.and_then(Value::as_object).into_iter().flatten();
    entries.filter_map(|(name, value)| Some(format!("{name}={}", value.as_str()?))).collect::<Vec<_>>().join("\n")
}

fn env_values(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.trim().to_string(), value.to_string()))
        .filter(|(name, _)| !name.is_empty() && !name.contains(char::is_whitespace))
        .collect()
}

fn env_box(input: gpui::Entity<crate::text_input::TextInput>, rows: f32, sheet: &Sheet) -> gpui::Div {
    div()
        .max_w(px(sheet.grid.char * 72.0))
        .min_h(px(sheet.grid.line * rows + 8.0))
        .px(px(8.0))
        .py(px(4.0))
        .bg(sheet.theme.surface)
        .border_1()
        .border_color(sheet.theme.border)
        .child(input)
}

pub fn environment(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    setting: &'static Setting,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let workspace = sheet.workspace.clone();
    let own = workspace
        .as_deref()
        .map_or_else(|| Some(setting.value(None, cx)), |scope| settings::own_value(scope, &["env"], cx));
    let text = env_text(own.as_ref());
    let count = env_values(&text).len();
    let row = super::row_id(setting, sheet.scope());
    let blank =
        Blank { row: &row, id: setting.key.into(), text, placeholder: "NAME=value, one per line", multiline: true };
    let save = {
        let workspace = workspace.clone();
        move |text: String, cx: &mut gpui::App| {
            let values = env_values(&text);
            if values.is_empty() {
                settings::reset(workspace.as_deref(), &["env"], cx);
            } else {
                settings::set(workspace.as_deref(), &["env"], json!(values), cx);
            }
        }
    };
    let Some(input) = field(view, sheet, blank, save, window, cx) else { return };
    let summary = match count {
        0 => "None".to_string(),
        1 => "1 variable".to_string(),
        count => format!("{count} variables"),
    };
    let control = div().text_color(sheet.theme.muted).child(summary);
    let note = match workspace.as_deref() {
        Some(scope) if settings::is_project(Some(scope)) => "Added to those of its workspace",
        Some(_) => "Added to the shared ones",
        None => "For new shells and agents",
    };
    let line = Row::new(row, setting.name, control).note(note);
    let line = frame_row(setting, line, sheet, cx);
    let block = env_box(input, 2.0, sheet);
    sheet.push(line.block(block), cx);
}

fn list(cx: &gpui::App) -> Vec<Value> {
    settings::value(None, &["shells"], cx).as_array().cloned().unwrap_or_default()
}

fn store(items: Vec<Value>, cx: &mut gpui::App) -> bool {
    settings::set(None, &["shells"], Value::Array(items), cx)
}

fn latest(index: usize, cx: &mut gpui::App) -> Option<(Vec<Value>, usize)> {
    let name = list(cx).get(index)?["name"].clone();
    settings::refresh(cx);
    let items = list(cx);
    let named = |index: &usize| items.get(*index).is_some_and(|item| item["name"] == name);
    let index = std::iter::once(index).chain(0..items.len()).find(named)?;
    Some((items, index))
}

fn change(index: usize, cx: &mut gpui::App, edit: impl FnOnce(&mut Map<String, Value>)) {
    let Some((mut items, index)) = latest(index, cx) else { return };
    let Some(item) = items[index].as_object_mut() else { return };
    edit(item);
    store(items, cx);
}

fn write(index: usize, field: &'static str, value: &str, cx: &mut gpui::App) {
    let value = value.trim();
    let taken = list(cx).iter().enumerate().any(|(other, item)| other != index && item["name"] == value);
    if field == "name" && (value.is_empty() || taken) {
        return;
    }
    if field == "name" {
        let from = list(cx).get(index).and_then(|item| item["name"].as_str().map(String::from)).unwrap_or_default();
        if from != value && settings::rename_shell(&from, value, cx) {
            crate::store::store(cx).update(cx, |store, cx| store.rename_shell(&from, value, cx));
        }
        return;
    }
    change(index, cx, |item| match field {
        "arguments" if value == SHELL_ARGUMENTS => _ = item.shift_remove(field),
        "env" => {
            let values = env_values(value);
            if values.is_empty() {
                item.shift_remove(field);
            } else {
                item.insert(field.into(), json!(values));
            }
        }
        _ => _ = item.insert(field.into(), value.into()),
    });
}

fn remove(view: &mut WorkspaceView, index: usize, cx: &mut Context<WorkspaceView>) {
    let Some((mut items, index)) = latest(index, cx) else { return };
    let item = items.remove(index);
    let name = item["name"].as_str().unwrap_or_default().to_string();
    if store(items, cx) {
        let undo = move |cx: &mut gpui::App| {
            settings::refresh(cx);
            let mut items = list(cx);
            items.insert(index.min(items.len()), item.clone());
            store(items, cx);
        };
        offer_undo(view, format!("Removed {name}"), undo, cx);
    }
}

fn add(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    settings::refresh(cx);
    let mut items = list(cx);
    let taken = |name: &str| items.iter().any(|item| item["name"] == name);
    let name = std::iter::once("shell".to_string())
        .chain((2..).map(|number| format!("shell-{number}")))
        .find(|name| !taken(name))
        .unwrap_or_default();
    items.push(json!({"name": name, "path": agents::login_shell()}));
    if let Some(page) = &mut view.settings {
        page.fresh = Some(format!("shells.{}.name", items.len() - 1).into());
    }
    store(items, cx);
}

fn duplicate(view: &mut WorkspaceView, index: usize, cx: &mut Context<WorkspaceView>) {
    let Some((mut items, index)) = latest(index, cx) else { return };
    let mut copy = items[index].clone();
    let base = copy["name"].as_str().unwrap_or_default().to_string();
    let taken = |name: &str| items.iter().any(|item| item["name"] == name);
    let name = (2..).map(|number| format!("{base}-{number}")).find(|name| !taken(name)).unwrap_or_default();
    copy["name"] = name.into();
    items.insert(index + 1, copy);
    if let Some(page) = &mut view.settings {
        page.fresh = Some(format!("shells.{}.name", index + 1).into());
    }
    store(items, cx);
}

pub fn shells(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let detect = icon("shells-detect", icons::SEARCH, "Look for the ones on this computer", &theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::DetectShells), cx));
    let plus = icon("shells-add", icons::ADD, "Add", &theme).on_click(cx.listener(|view, _, _, cx| add(view, cx)));
    sheet.heading("Shells", vec![detect.into_any_element(), plus.into_any_element()]);
    let items = list(cx);
    if items.is_empty() {
        sheet.text("No shells yet. Add one, or look for the ones on this computer.", theme.muted);
        return;
    }
    for (index, item) in items.iter().enumerate() {
        let Ok(shell) = serde_json::from_value::<ShellProfile>(item.clone()) else { continue };
        shell_row(view, sheet, index, item, &shell, window, cx);
    }
}

fn shell_row(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    index: usize,
    item: &Value,
    shell: &ShellProfile,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let row = SharedString::from(format!("shells.{index}"));
    let selected = sheet.selected.as_ref() == Some(&row);
    if !shell.env.is_empty()
        && let Some(page) = &mut view.settings
    {
        page.opened.insert(row.clone());
    }
    let opened = !shell.env.is_empty() || sheet.opened.contains(&row);
    let arguments = shell.arguments.clone().unwrap_or_else(|| SHELL_ARGUMENTS.into());
    let cells = [
        ("name", shell.name.clone(), "name", 14.0),
        ("path", shell.path.clone(), "/bin/sh", 24.0),
        ("arguments", arguments, "no arguments", 16.0),
    ];
    let mut inputs = Vec::new();
    for (key, text, placeholder, columns) in cells {
        let blank = Blank { row: &row, id: format!("{row}.{key}").into(), text, placeholder, multiline: false };
        let save = move |text: String, cx: &mut gpui::App| write(index, key, &text, cx);
        if let Some(input) = field(view, sheet, blank, save, window, cx) {
            inputs.push((input, columns));
        }
    }
    let env = opened.then(|| {
        let blank = Blank {
            row: &row,
            id: format!("{row}.env").into(),
            text: env_text(item.get("env")),
            placeholder: "NAME=value, one per line",
            multiline: true,
        };
        let save = move |text: String, cx: &mut gpui::App| write(index, "env", &text, cx);
        field(view, sheet, blank, save, window, cx)
    });
    let missing = !shell.is_launchable();
    let glyph = div()
        .id("glyph")
        .flex_none()
        .w(px(sheet.grid.char * 2.0 + 8.0))
        .text_color(if missing { theme.orange } else { theme.muted })
        .child(if missing { icons::QUESTION } else { icons::TERMINAL })
        .when(missing, |this| this.tooltip(crate::ui::tooltip("This program was not found")));
    let toggle = row.clone();
    let chevron = if opened { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
    let line = div()
        .id(row.clone())
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(sheet.grid.row() + 4.0))
        .pl(px(12.0))
        .pr(px(4.0))
        .when(selected, |this| this.bg(theme.selection))
        .child(glyph)
        .children(inputs.into_iter().map(|(input, columns)| {
            div()
                .flex_basis(px(sheet.grid.char * columns))
                .flex_grow(1.0)
                .min_w_0()
                .px(px(8.0))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(input)
        }))
        .child(icon("env", chevron, "Variables of this shell", &theme).on_click(cx.listener(move |view, _, _, cx| {
            if let Some(page) = &mut view.settings
                && !page.opened.remove(&toggle)
            {
                page.opened.insert(toggle.clone());
            }
            cx.notify();
        })))
        .child(
            icon("duplicate", icons::COPY, "Duplicate", &theme)
                .on_click(cx.listener(move |view, _, _, cx| duplicate(view, index, cx))),
        )
        .child(
            icon("remove", icons::TRASH, "Remove", &theme)
                .on_click(cx.listener(move |view, _, _, cx| remove(view, index, cx))),
        );
    let block = env.flatten().map(|input| {
        div()
            .flex()
            .gap(px(6.0))
            .pl(px(12.0 + sheet.grid.char * 2.0 + 14.0))
            .pb(px(6.0))
            .child(div().flex_1().min_w_0().child(env_box(input, 2.0, sheet)))
    });
    sheet
        .place(format!("shell-{}", shell.name), div().flex().flex_col().child(line).children(block).into_any_element());
    let first = format!("{row}.name");
    sheet.lines.push(Line {
        id: row,
        act: act(move |_, view, window, cx| edit_field(view, None, &first, window, cx)),
        reset: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_variables_one_per_line() {
        let values = env_values("A=1\n B =x=y \nbroken\n=empty\nbad name=1\nC=");
        assert_eq!(env_text(Some(&json!(values))), "A=1\nB=x=y \nC=");
        let bottom = sample_text(&crate::theme::resolve("nucli", true, &[]), true);
        assert!(bottom.starts_with("\r\n"));
    }
}
