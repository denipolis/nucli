use gpui::prelude::FluentBuilder;
use gpui::{
    Context, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use serde_json::{Value, json};

use super::row::{Line, Sheet, act, icon};
use super::{Blank, edit_field, field, offer_undo};
use crate::agents::command_name;
use crate::commands;
use crate::icons;
use crate::settings;
use crate::window::WorkspaceView;

struct Table {
    key: &'static str,
    columns: &'static [(&'static str, &'static str, &'static str)],
    empty: &'static str,
}

const AGENTS: Table = Table {
    key: "agents",
    columns: &[
        ("Name", "name", "name"),
        ("Program", "executable", "program"),
        ("Arguments", "arguments", "none"),
        ("Account folder", "config_dir", "default"),
    ],
    empty: "No agents yet. Add one, or look for the ones on this computer.",
};

const SHELLS: Table = Table {
    key: "shells",
    columns: &[("Name", "name", "name"), ("Program", "path", "/bin/sh")],
    empty: "No shells yet. Add one, or look for the ones on this computer.",
};

fn list(key: &str, cx: &gpui::App) -> Vec<Value> {
    settings::value(None, &[key], cx).as_array().cloned().unwrap_or_default()
}

fn text(item: &Value, key: &str) -> String {
    item[key].as_str().unwrap_or_default().into()
}

fn store(key: &str, items: Vec<Value>, cx: &mut gpui::App) -> bool {
    settings::set(None, &[key], Value::Array(items), cx)
}

fn write(key: &str, index: usize, field: &str, value: &str, cx: &mut gpui::App) {
    let mut items = list(key, cx);
    let value = value.trim();
    let taken = items.iter().enumerate().any(|(other, item)| other != index && item["name"] == value);
    if field == "name" && (value.is_empty() || taken) {
        return;
    }
    let Some(item) = items.get_mut(index).and_then(Value::as_object_mut) else { return };
    item.insert(field.into(), value.into());
    store(key, items, cx);
}

fn remove(view: &mut WorkspaceView, key: &'static str, index: usize, cx: &mut Context<WorkspaceView>) {
    let mut items = list(key, cx);
    if index >= items.len() {
        return;
    }
    let item = items.remove(index);
    let name = text(&item, "name");
    if store(key, items, cx) {
        let undo = move |cx: &mut gpui::App| {
            let mut items = list(key, cx);
            items.insert(index.min(items.len()), item.clone());
            store(key, items, cx);
        };
        offer_undo(view, format!("Removed {name}"), undo, cx);
    }
}

fn add(view: &mut WorkspaceView, key: &'static str, cx: &mut Context<WorkspaceView>) {
    let mut items = list(key, cx);
    let (base, program, path) =
        if key == "agents" { ("agent", "executable", "claude") } else { ("shell", "path", "/bin/sh") };
    let taken = |name: &str| items.iter().any(|item| item["name"] == name);
    let name = std::iter::once(base.to_string())
        .chain((2..).map(|number| format!("{base}-{number}")))
        .find(|name| !taken(name))
        .unwrap_or_default();
    items.push(json!({"name": name, program: path}));
    if let Some(page) = &mut view.settings {
        page.fresh = Some(format!("{key}.{}.name", items.len() - 1).into());
    }
    store(key, items, cx);
}

pub fn agents(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let dark = sheet.theme.dark;
    let glyph = move |item: &Value| {
        let (glyph, color) = icons::agent(&command_name(&text(item, "executable")));
        (glyph, color.color(dark))
    };
    table(view, sheet, &AGENTS, glyph, window, cx);
}

pub fn shells(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let muted = sheet.theme.muted;
    table(view, sheet, &SHELLS, move |_| (icons::TERMINAL, muted), window, cx);
}

fn table(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    table: &Table,
    glyph: impl Fn(&Value) -> (&'static str, Hsla),
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let key = table.key;
    let detect = icon(format!("{key}-detect"), icons::SEARCH, "Look for the ones on this computer", &theme).on_click(
        move |_, window, cx| {
            if key == "agents" {
                window.dispatch_action(Box::new(commands::DetectAgents), cx);
            } else {
                window.dispatch_action(Box::new(commands::DetectShells), cx);
            }
        },
    );
    let plus = icon(format!("{key}-add"), icons::ADD, "Add", &theme)
        .on_click(cx.listener(move |view, _, _, cx| add(view, key, cx)));
    let title = if key == "agents" { "Agents" } else { "Shells" };
    sheet.heading(title, vec![detect.into_any_element(), plus.into_any_element()]);
    let items = list(key, cx);
    if items.is_empty() {
        sheet.text(table.empty, theme.muted);
        return;
    }
    let side = px(sheet.grid.char * 2.0 + 8.0);
    let line = || div().flex().items_center().gap(px(6.0)).pl(px(12.0)).pr(px(4.0));
    sheet.body.push(
        line()
            .text_color(theme.faint)
            .child(div().flex_none().w(side))
            .children(table.columns.iter().map(|(label, ..)| div().flex_1().min_w_0().px(px(9.0)).child(*label)))
            .child(div().flex_none().w(side))
            .into_any_element(),
    );
    for (index, item) in items.iter().enumerate() {
        let row = SharedString::from(format!("{key}.{index}"));
        let selected = sheet.selected.as_ref() == Some(&row);
        let (glyph, color) = glyph(item);
        let mut cells = Vec::new();
        for (_, name, placeholder) in table.columns {
            let blank = Blank {
                row: &row,
                id: format!("{row}.{name}").into(),
                text: text(item, name),
                placeholder,
                multiline: false,
            };
            let save = move |text: String, cx: &mut gpui::App| write(key, index, name, &text, cx);
            cells.extend(field(view, sheet, blank, save, window, cx));
        }
        sheet.body.push(
            line()
                .id(row.clone())
                .h(px(sheet.grid.row() + 2.0))
                .when(selected, |this| this.bg(theme.selection))
                .child(div().flex_none().w(side).text_color(color).child(glyph))
                .children(cells.into_iter().map(|input| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(8.0))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .child(input)
                }))
                .child(
                    icon("remove", icons::TRASH, "Remove", &theme)
                        .on_click(cx.listener(move |view, _, _, cx| remove(view, key, index, cx))),
                )
                .into_any_element(),
        );
        let first = format!("{row}.{}", table.columns[0].1);
        sheet.lines.push(Line {
            id: row,
            act: act(move |_, view, window, cx| edit_field(view, None, &first, window, cx)),
            reset: None,
        });
    }
}
