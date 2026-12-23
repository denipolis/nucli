use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::Value;

use super::row::{self, Grid, Parts, Press, Row, Sheet, act, control, icon, link, switch};
use super::{Blank, field, frame_row, open_page};
use crate::commands;
use crate::font_picker::FontPicker;
use crate::icons;
use crate::settings;
use crate::settings_list::{Page, Setting, find};
use crate::theme::{Accent, ItemColor, Theme};
use crate::titlebar::PARTS;
use crate::ui;
use crate::window::WorkspaceView;

type Pick = Rc<dyn Fn(&str, &mut App)>;

fn cards(ids: Vec<SharedString>, chosen: &str, dark: bool, pick: Pick, theme: &Theme, cx: &App) -> Div {
    let custom = crate::theme::custom(cx);
    let size = settings::here(cx).ui_font_size();
    let side = if dark { "dark" } else { "light" };
    div().flex().flex_wrap().gap(px(8.0)).children(ids.into_iter().map(|id| {
        let selected = *chosen == *id;
        let preview = crate::theme::resolve(&id, dark, custom);
        let swatches = [preview.accent, preview.red, preview.green, preview.yellow, preview.blue, preview.muted];
        let (name, pick) = (crate::theme::name(&id, custom), pick.clone());
        div()
            .id(SharedString::from(format!("theme-{side}-{id}")))
            .w(px(size * 12.6))
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .bg(preview.background)
            .text_color(preview.text)
            .border_1()
            .border_color(if selected { theme.accent } else { theme.border })
            .hover(|style| style.border_color(if selected { theme.accent } else { theme.muted }))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(div().min_w_0().truncate().child(name))
                    .when(selected, |this| this.child(div().flex_none().child(icons::CHECK))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.0))
                    .children(swatches.map(|color| div().w(px(size * 0.9)).h(px(size * 0.6)).bg(color))),
            )
            .on_click(move |_, _, cx| pick(&id, cx))
    }))
}

pub fn starting_themes(theme: &Theme, cx: &App) -> Div {
    let current = settings::get(cx);
    let ids = crate::theme::all(crate::theme::custom(cx)).into_iter().map(|(id, _)| id).collect();
    let pick = |id: &str, cx: &mut App| {
        settings::update(cx, |settings| {
            settings.theme = id.to_string();
            settings.theme_dark = None;
            settings.theme_light = None;
        });
    };
    cards(ids, &current.theme, current.is_dark(cx), Rc::new(pick), theme, cx)
}

fn side_themes(dark: bool, chosen: &str, cx: &App) -> Vec<SharedString> {
    let custom = crate::theme::custom(cx);
    let fits = |id: &str| id == chosen || crate::theme::resolve(id, dark, custom).dark == dark;
    let single = crate::theme::all(custom).into_iter().map(|(id, _)| id).filter(|id| !crate::theme::is_automatic(id));
    single.filter(|id| fits(id)).collect()
}

pub fn theme_icons(theme: &Theme) -> Vec<AnyElement> {
    let folder = icon("themes-folder", icons::FOLDER_OPEN, "Open the themes folder", theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenThemesFolder), cx));
    let import = icon("import-theme", icons::ADD, "Import theme files", theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::ImportTheme), cx));
    vec![folder.into_any_element(), import.into_any_element()]
}

pub fn theme_row(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let dark = setting.key == "theme_dark";
    let workspace = sheet.workspace.clone();
    let unused = if dark { "light" } else { "dark" };
    if !sheet.searching && settings::value(sheet.scope(), &["appearance"], cx) == unused {
        return;
    }
    let theme = sheet.theme.clone();
    let value = setting.value(sheet.scope(), cx);
    let chosen = value.as_str().unwrap_or_default().to_string();
    let changed = setting.changed(sheet.scope(), cx);
    let control = div().when(changed, |this| this.text_color(theme.accent)).child(setting.show(&value, cx));
    let row = frame_row(setting, Row::new(setting.key, setting.name, control), sheet, cx);
    let ids = side_themes(dark, &chosen, cx);
    let scope = workspace.clone();
    let pick = move |id: &str, cx: &mut App| _ = settings::set(scope.as_deref(), &setting.path(), id.into(), cx);
    let pick: Pick = Rc::new(pick);
    let row = row.block(cards(ids.clone(), &chosen, dark, pick.clone(), &theme, cx));
    let row = row.act(act(move |press, _, _, cx| {
        let index = ids.iter().position(|id| *id == chosen).unwrap_or(0);
        let next = if press == Press::Less { index + ids.len() - 1 } else { index + 1 } % ids.len();
        pick(&ids[next], cx);
    }));
    sheet.push(row, cx);
}

pub fn accent_row(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    setting: &'static Setting,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let grid = sheet.grid;
    let workspace = sheet.workspace.clone();
    let value = setting.value(sheet.scope(), cx);
    let named = |value: &Value| ItemColor::ALL.into_iter().find(|color| *value == color.title().to_lowercase());
    let custom = value.as_str().filter(|_| named(&value).is_none()).unwrap_or_default().to_string();
    let set = Rc::new(move |value: Value, cx: &mut App| {
        settings::set(workspace.as_deref(), &setting.path(), value, cx);
    });
    let blank = Blank {
        row: &setting.key.into(),
        id: setting.key.into(),
        text: custom.clone(),
        placeholder: "#rrggbb",
        multiline: false,
    };
    let (saved, scope) = (set.clone(), sheet.workspace.clone());
    let save = move |text: String, cx: &mut App| {
        let text = text.trim().to_lowercase();
        let now = setting.value(scope.as_deref(), cx);
        if text.is_empty() && now.as_str().is_some_and(|now| now.starts_with('#')) {
            saved(Value::Null, cx);
        } else if text.starts_with('#') && Accent::try_from(text.clone()).is_ok() {
            saved(text.into(), cx);
        }
    };
    let input = field(view, sheet, blank, save, window, cx);
    let height = px(grid.line);
    let edge = |chosen: bool| if chosen { theme.text } else { gpui::transparent_black() };
    let pick = set.clone();
    let own = div()
        .id("accent-theme")
        .px(px(6.0))
        .border_1()
        .border_color(if value.is_null() { theme.text } else { theme.border })
        .when(!value.is_null(), |this| this.text_color(theme.muted).hover(|style| style.text_color(theme.text)))
        .child("Theme")
        .tooltip(ui::tooltip("The color of the theme"))
        .on_click(move |_, _, cx| pick(Value::Null, cx));
    let swatches = ItemColor::ALL.into_iter().map(|color| {
        let (chosen, pick) = (named(&value) == Some(color), set.clone());
        div()
            .id(SharedString::from(format!("accent-{}", color.title())))
            .p(px(2.0))
            .border_1()
            .border_color(edge(chosen))
            .hover(|style| style.border_color(theme.muted))
            .child(div().w(px(grid.char * 1.6)).h(height - px(6.0)).bg(color.color(theme.dark)))
            .tooltip(ui::tooltip(color.title()))
            .on_click(move |_, _, cx| pick(color.title().to_lowercase().into(), cx))
    });
    let colors = div().flex().gap(px(1.0)).children(swatches);
    let (beside, below) = if grid.notes { (Some(colors), None) } else { (None, Some(colors)) };
    let written = !custom.is_empty();
    let hex = input.map(|input| row::field(&input, grid.char * 9.0 + 18.0, written, &theme));
    let control = div().flex().items_center().gap(px(6.0)).child(own).children(beside).children(hex);
    let row = Row::new(setting.key, setting.name, control)
        .help(setting.help)
        .when_some(below, |row, colors| row.block(colors));
    let row = frame_row(setting, row, sheet, cx).act(act(move |press, view, window, cx| {
        if press == Press::Open {
            super::edit_field(view, None, setting.key, window, cx);
            return;
        }
        let at = named(&value).and_then(|color| ItemColor::ALL.iter().position(|known| *known == color));
        let count = ItemColor::ALL.len();
        let next = match (at, press) {
            (None, Press::Less) => Some(count - 1),
            (None, _) => Some(0),
            (Some(at), Press::Less) => at.checked_sub(1),
            (Some(at), _) => Some(at + 1).filter(|next| *next < count),
        };
        set(next.map_or(Value::Null, |next| ItemColor::ALL[next].title().to_lowercase().into()), cx);
    }));
    sheet.push(row, cx);
}

fn show_part(id: &str, on: bool, cx: &mut App) {
    let mut hidden = settings::get(cx).titlebar_hidden.clone();
    hidden.retain(|hidden| hidden != id);
    if !on {
        hidden.push(id.into());
    }
    if hidden.is_empty() {
        settings::reset(None, &["titlebar_hidden"], cx);
    } else {
        settings::set(None, &["titlebar_hidden"], hidden.into(), cx);
    }
}

pub fn titlebar_rows(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let hidden = settings::get(cx).titlebar_hidden.clone();
    for (id, label) in PARTS {
        let on = !hidden.iter().any(|hidden| hidden == id);
        if sheet.changed_only && on {
            continue;
        }
        let key = format!("{}.{id}", setting.key);
        let control = switch(format!("{key}-switch"), on, !on, sheet.grid, &sheet.theme)
            .on_click(move |_, _, cx| show_part(id, !on, cx));
        let row = Row::new(key, label, control)
            .help(setting.help)
            .act(act(move |press, _, _, cx| match press {
                Press::Less => show_part(id, false, cx),
                Press::More => show_part(id, true, cx),
                Press::Open | Press::Toggle => show_part(id, !on, cx),
            }))
            .when(sheet.searching, |row| row.note("In the title bar"))
            .when(!on, |row| row.changed("Default: On", move |_, _, cx| show_part(id, true, cx)));
        sheet.push(row, cx);
    }
}

pub fn terminal_rows(fonts: &Entity<FontPicker>, theme: &Theme, cx: &App) -> AnyElement {
    let grid = Grid::new(settings::here(cx), 0.0);
    let rows = ["font", "font_size", "line_height", "ligatures", "cursor", "cursor_blink"].into_iter().filter_map(find);
    div()
        .flex()
        .flex_col()
        .children(rows.map(|setting| {
            let parts = Parts { input: None, words: None, fonts: Some(fonts) };
            div()
                .flex()
                .items_center()
                .h(px(grid.row() + 4.0))
                .child(div().flex_none().w(px(grid.name)).text_color(theme.muted).child(setting.name))
                .child(control(setting, None, parts, grid, theme, cx))
        }))
        .into_any_element()
}

pub fn font_link(sheet: &mut Sheet, cx: &Context<WorkspaceView>) {
    let settings = sheet.scope().map_or_else(|| settings::get(cx), |id| settings::of(cx, id));
    let label = format!("{} {}", settings.font, settings.font_size());
    let control = link("terminal-font", label, &sheet.theme)
        .on_click(cx.listener(|view, _, _, cx| open_page(view, Page::Terminal, cx)));
    let row = Row::new("terminal-font-link", "Terminal font", control)
        .note("In Terminal")
        .act(act(|_, view, _, cx| open_page(view, Page::Terminal, cx)));
    sheet.push(row, cx);
}
