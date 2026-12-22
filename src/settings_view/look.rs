use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;

use super::row::{Grid, Parts, Press, Row, Sheet, act, control, icon, link};
use super::{frame_row, open_page};
use crate::commands;
use crate::font_picker::FontPicker;
use crate::icons;
use crate::settings;
use crate::settings_list::{Page, Setting, find};
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;

pub fn theme_cards(workspace: Option<&str>, theme: &Theme, cx: &App) -> Div {
    let current = settings::value(workspace, &["theme"], cx);
    let (custom, dark) = (crate::theme::custom(cx), ui::system_dark(cx));
    let size = settings::get(cx).ui_font_size();
    div().flex().flex_wrap().gap(px(8.0)).children(crate::theme::all(custom).into_iter().map(|(id, name)| {
        let selected = current == *id.as_ref();
        let preview = crate::theme::resolve(&id, dark, custom);
        let swatches = [preview.accent, preview.red, preview.green, preview.yellow, preview.blue, preview.muted];
        let workspace = workspace.map(String::from);
        div()
            .id(SharedString::from(format!("theme-{id}")))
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
            .on_click(move |_, _, cx| {
                settings::set(workspace.as_deref(), &["theme"], Value::from(id.as_ref()), cx);
            })
    }))
}

pub fn theme_row(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let workspace = sheet.workspace.clone();
    let current = setting.value(sheet.scope(), cx);
    let name = crate::theme::all(crate::theme::custom(cx))
        .into_iter()
        .find(|(id, _)| current == *id.as_ref())
        .map(|(_, name)| name)
        .unwrap_or_else(|| current.as_str().unwrap_or_default().to_string().into());
    let import = icon("import-theme", icons::ADD, "Import theme files", &theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::ImportTheme), cx));
    let folder = icon("themes-folder", icons::FOLDER_OPEN, "Open the themes folder", &theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenThemesFolder), cx));
    let changed = setting.changed(sheet.scope(), cx);
    let control = div().when(changed, |this| this.text_color(theme.accent)).child(name);
    let row = Row::new(setting.key, setting.name, control);
    let row = frame_row(setting, row, sheet, cx).icon(import).icon(folder);
    let row = row.block(theme_cards(sheet.scope(), &theme, cx)).act(act(move |press, _, _, cx| {
        let themes = crate::theme::all(crate::theme::custom(cx));
        let current = settings::value(workspace.as_deref(), &["theme"], cx);
        let index = themes.iter().position(|(id, _)| current == *id.as_ref()).unwrap_or(0);
        let next = if press == Press::Less { index + themes.len() - 1 } else { index + 1 } % themes.len();
        settings::set(workspace.as_deref(), &["theme"], Value::from(themes[next].0.as_ref()), cx);
    }));
    sheet.push(row, cx);
}

pub fn terminal_rows(fonts: &Entity<FontPicker>, theme: &Theme, cx: &App) -> AnyElement {
    let grid = Grid::new(settings::get(cx).ui_font_size(), 0.0);
    let rows = ["font", "font_size", "line_height", "ligatures", "cursor", "cursor_blink"].into_iter().filter_map(find);
    div()
        .flex()
        .flex_col()
        .children(rows.map(|setting| {
            let parts = Parts { input: None, fonts: Some(fonts) };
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
    let settings = settings::get(cx);
    let label = format!("{} {}", settings.font, settings.font_size());
    let control = link("terminal-font", label, &sheet.theme)
        .on_click(cx.listener(|view, _, _, cx| open_page(view, Page::Terminal, cx)));
    let row = Row::new("terminal-font-link", "Terminal font", control)
        .note("In Terminal")
        .act(act(|_, view, _, cx| open_page(view, Page::Terminal, cx)));
    sheet.push(row, cx);
}

pub fn sample(sheet: &mut Sheet, cx: &App) {
    let current = sheet.scope().map_or_else(|| settings::get(cx), |id| settings::of(cx, id));
    let preview = crate::onboarding::terminal_preview(current, 0, &sheet.theme).border_0();
    let preview = div()
        .max_h(px(sheet.grid.line * 9.0))
        .overflow_hidden()
        .border_1()
        .border_color(sheet.theme.border)
        .child(preview);
    sheet.body.push(div().py(px(8.0)).child(preview).into_any_element());
}
