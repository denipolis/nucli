use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px,
};
use serde_json::{Value, json};

use super::row::{Line, Sheet, act, icon};
use super::{Blank, edit_field, field, offer_undo};
use crate::commands;
use crate::icons;
use crate::settings;
use crate::window::WorkspaceView;

const COLUMNS: [(&str, &str, &str); 2] = [("Name", "name", "name"), ("Program", "path", "/bin/sh")];

fn list(cx: &gpui::App) -> Vec<Value> {
    settings::value(None, &["shells"], cx).as_array().cloned().unwrap_or_default()
}

fn text(item: &Value, key: &str) -> String {
    item[key].as_str().unwrap_or_default().into()
}

fn store(items: Vec<Value>, cx: &mut gpui::App) -> bool {
    settings::set(None, &["shells"], Value::Array(items), cx)
}

fn write(index: usize, field: &str, value: &str, cx: &mut gpui::App) {
    let mut items = list(cx);
    let value = value.trim();
    let taken = items.iter().enumerate().any(|(other, item)| other != index && item["name"] == value);
    if field == "name" && (value.is_empty() || taken) {
        return;
    }
    let Some(item) = items.get_mut(index).and_then(Value::as_object_mut) else { return };
    item.insert(field.into(), value.into());
    store(items, cx);
}

fn remove(view: &mut WorkspaceView, index: usize, cx: &mut Context<WorkspaceView>) {
    let mut items = list(cx);
    if index >= items.len() {
        return;
    }
    let item = items.remove(index);
    let name = text(&item, "name");
    if store(items, cx) {
        let undo = move |cx: &mut gpui::App| {
            let mut items = list(cx);
            items.insert(index.min(items.len()), item.clone());
            store(items, cx);
        };
        offer_undo(view, format!("Removed {name}"), undo, cx);
    }
}

fn add(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let mut items = list(cx);
    let name = crate::agent_list::free_name("shell", |name| items.iter().any(|item| item["name"] == name));
    items.push(json!({"name": name, "path": "/bin/sh"}));
    if let Some(page) = &mut view.settings {
        page.fresh = Some(format!("shells.{}.name", items.len() - 1).into());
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
    let side = px(sheet.grid.char * 2.0 + 8.0);
    let line = || div().flex().items_center().gap(px(6.0)).pl(px(12.0)).pr(px(4.0));
    sheet.body.push(
        line()
            .text_color(theme.faint)
            .child(div().flex_none().w(side))
            .children(COLUMNS.iter().map(|(label, ..)| div().flex_1().min_w_0().px(px(9.0)).child(*label)))
            .child(div().flex_none().w(side))
            .into_any_element(),
    );
    for (index, item) in items.iter().enumerate() {
        let row = SharedString::from(format!("shells.{index}"));
        let selected = sheet.selected.as_ref() == Some(&row);
        let mut cells = Vec::new();
        for (_, name, placeholder) in COLUMNS {
            let blank = Blank {
                row: &row,
                id: format!("{row}.{name}").into(),
                text: text(item, name),
                placeholder,
                multiline: false,
            };
            let save = move |text: String, cx: &mut gpui::App| write(index, name, &text, cx);
            cells.extend(field(view, sheet, blank, save, window, cx));
        }
        sheet.body.push(
            line()
                .id(row.clone())
                .h(px(sheet.grid.row() + 2.0))
                .when(selected, |this| this.bg(theme.selection))
                .child(div().flex_none().w(side).text_color(theme.muted).child(icons::TERMINAL))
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
                        .on_click(cx.listener(move |view, _, _, cx| remove(view, index, cx))),
                )
                .into_any_element(),
        );
        let first = format!("{row}.name");
        sheet.lines.push(Line {
            id: row,
            act: act(move |_, view, window, cx| edit_field(view, None, &first, window, cx)),
            reset: None,
        });
    }
}
