use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px,
};

use super::row::{Press, Row, Sheet, act, link};
use super::{SettingsPage, agents, keys, memory, open_page, query, shared, shared_line};
use crate::commands::COMMANDS;
use crate::icons;
use crate::menu;
use crate::settings;
use crate::settings_list::{Page, Setting, found};
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;

pub fn searching(page: &SettingsPage, cx: &gpui::App) -> bool {
    page.changed_only || !query(page, cx).is_empty()
}

pub fn leave(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &mut view.settings else { return };
    page.changed_only = false;
    page.selected = None;
    page.filter.clone().update(cx, |filter, cx| filter.set_text("", cx));
    cx.notify();
}

fn entries(cx: &gpui::App, key: &str) -> Vec<String> {
    let settings = settings::get(cx);
    match key {
        "agents" => settings.agents.iter().map(|agent| agent.name.clone()).collect(),
        "shells" => settings.shells.iter().map(|shell| shell.name.clone()).collect(),
        _ => Vec::new(),
    }
}

fn hit(setting: &Setting, query: &str, changed_only: bool, workspace: Option<&str>, cx: &gpui::App) -> bool {
    let named = entries(cx, setting.key).iter().any(|name| found(name, query));
    let text = found(setting.page.title(), query) || setting.matches(query) || named;
    let changed = || setting.changed(workspace, cx) || settings::fault(workspace, &setting.path(), cx).is_some();
    text && (!changed_only || changed())
}

fn hits(page: Page, query: &str, changed_only: bool, workspace: Option<&str>, cx: &gpui::App) -> Vec<&'static Setting> {
    let mut hits: Vec<_> = page.settings().filter(|setting| hit(setting, query, changed_only, workspace, cx)).collect();
    let merged = |setting: &&Setting| matches!(setting.key, "nucleus.models" | "nucleus.default_agent");
    if hits.iter().any(merged) && !hits.iter().any(|setting| setting.key == "nucleus.agents") {
        hits.extend(crate::settings_list::find("nucleus.agents"));
    }
    hits.retain(|setting| !merged(setting));
    hits
}

fn has_keys(query: &str, changed_only: bool, cx: &gpui::App) -> bool {
    COMMANDS.iter().any(|command| !changed_only || keys::differs(command, cx))
        && (query.is_empty() || keys::found(query, cx))
}

pub fn pages(query: &str, changed_only: bool, workspace: Option<&str>, cx: &gpui::App) -> Vec<Page> {
    let projects = |page: &Page| *page == Page::Git && super::git::found(query, changed_only, workspace, cx);
    Page::all()
        .filter(|page| match page {
            _ if projects(page) => true,
            Page::Nucleus if !changed_only && memory::is_meant(query) => true,
            Page::Nucleus if !changed_only && workspace.is_none() && shared::is_meant(query) => true,
            Page::Keybindings => workspace.is_none() && has_keys(query, changed_only, cx),
            _ => hits(*page, query, changed_only, workspace, cx)
                .iter()
                .any(|setting| workspace.is_none() || setting.per_workspace()),
        })
        .collect()
}

fn head(sheet: &mut Sheet, page: Page, cx: &Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let first = sheet.body.is_empty();
    sheet.heads.push((sheet.lines.len(), page));
    sheet.place(
        page.title(),
        div()
            .id(SharedString::from(format!("group-{}", page.title())))
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(sheet.grid.row()))
            .when(!first, |this| this.mt(px(sheet.grid.line * 0.7)))
            .text_color(theme.muted)
            .hover(|style| style.text_color(theme.accent))
            .child(div().flex_none().child(page.glyph()))
            .child(div().flex_none().child(page.title()))
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
            .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
            .tooltip(ui::tooltip("Open the page"))
            .on_click(cx.listener(move |view, _, window, cx| go(view, page, None, window, cx)))
            .into_any_element(),
    );
}

pub fn results(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let query = sheet.query.clone();
    let workspace = sheet.workspace.clone();
    let mut shared = 0;
    for page in Page::all().filter(|page| *page != Page::Keybindings) {
        let mut hits = hits(page, &query, sheet.changed_only, workspace.as_deref(), cx);
        let all = hits.len();
        hits.retain(|setting| workspace.is_none() || setting.per_workspace());
        shared += all - hits.len();
        let projects = page == Page::Git && super::git::found(&query, sheet.changed_only, workspace.as_deref(), cx);
        let memory = page == Page::Nucleus && !sheet.changed_only && memory::is_meant(&query);
        let table =
            page == Page::Nucleus && !sheet.changed_only && workspace.is_none() && self::shared::is_meant(&query);
        if hits.is_empty() && !projects && !memory && !table {
            continue;
        }
        head(sheet, page, cx);
        for setting in hits {
            sheet.query = if found(page.title(), &query) { String::new() } else { query.clone() };
            if matches!(setting.control, crate::settings_list::Control::Custom) {
                super::custom(view, sheet, setting, window, cx)
            } else {
                super::setting_row(view, sheet, setting, window, cx)
            }
            sheet.query.clone_from(&query);
        }
        if projects {
            super::git::projects(view, sheet, window, cx);
        }
        if memory {
            memory::places(view, sheet, cx);
        }
        if table {
            self::shared::table(view, sheet, cx);
        }
    }
    if has_keys(&query, sheet.changed_only, cx) {
        if workspace.is_some() {
            shared += 1;
        } else {
            head(sheet, Page::Keybindings, cx);
            keys::rows(view, sheet, cx);
        }
    }
    if sheet.body.is_empty() && shared == 0 {
        nothing(sheet, cx);
    }
    shared_line(sheet, None, shared, cx);
}

fn nothing(sheet: &mut Sheet, cx: &Context<WorkspaceView>) {
    let text = match (sheet.changed_only, sheet.query.is_empty(), sheet.workspace.is_some()) {
        (true, true, true) => "This workspace uses the same settings as all workspaces".to_string(),
        (true, true, false) => "Everything is at its default".to_string(),
        (true, false, _) => format!("No changed setting matches \"{}\"", sheet.query),
        _ => format!("No setting matches \"{}\"", sheet.query),
    };
    sheet.text(text, sheet.theme.muted);
    let (id, label) =
        if sheet.changed_only { ("show-all", "Show all settings") } else { ("clear", "Clear the search") };
    let control = link(id, label, &sheet.theme).on_click(cx.listener(|view, _, window, cx| {
        leave(view, cx);
        view.focus_current(window, cx);
    }));
    sheet.place(id, div().flex().pl(px(12.0)).child(control));
}

pub fn named(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let names = entries(cx, setting.key);
    let matching: Vec<String> = names.iter().filter(|name| sheet.wants(name)).cloned().collect();
    let rows = if matching.is_empty() { vec![setting.name.to_string()] } else { matching };
    let agents = settings::get(cx).agents.clone();
    for (index, name) in rows.into_iter().enumerate() {
        let agent = agents.iter().find(|agent| setting.key == "agents" && agent.name == name);
        let id = agent.map_or_else(|| format!("{}-found-{index}", setting.key).into(), |agent| agents::row(&agent.id));
        let icon = agent.map(|agent| agent.icon());
        let agent = agent.map(|agent| agent.id.clone());
        let open = move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
            go(view, setting.page, None, window, cx);
            if let Some(agent) = &agent {
                agents::open(view, agent, window, cx);
            }
        };
        let control = link(SharedString::from(format!("{id}-open")), "Open", &sheet.theme).on_click(cx.listener({
            let open = open.clone();
            move |view, _, window, cx| open(view, window, cx)
        }));
        let row = Row::new(id, name, control).act(act(move |press, view, window, cx| {
            if press == Press::Open {
                open(view, window, cx);
            }
        }));
        let row = match icon {
            Some((glyph, color)) => row.glyph(glyph, color.color(sheet.theme.dark)),
            None => row,
        };
        sheet.push(row, cx);
    }
}

pub fn go(
    view: &mut WorkspaceView,
    page: Page,
    row: Option<SharedString>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    leave(view, cx);
    open_page(view, page, cx);
    if let Some(settings) = &mut view.settings {
        settings.reveal.set(row.is_some());
        settings.pointed.clone_from(&row);
        settings.selected = row;
    }
    view.focus_current(window, cx);
    cx.notify();
}

pub fn go_item(page: Page, key: &'static str) -> menu::Item {
    menu::action(format!("{} Show on its page", icons::CHEVRON_RIGHT), move |view, window, cx| {
        go(view, page, Some(key.into()), window, cx)
    })
}

pub fn go_to_selected(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(page) = view.settings.as_ref().filter(|page| searching(page, cx)) else { return };
    let Some(row) = page.selected.clone() else { return };
    let Some(at) = page.lines.iter().position(|line| line.id == row) else { return };
    let Some((_, target)) = page.heads.iter().rev().find(|(head, _)| *head <= at) else { return };
    go(view, *target, Some(row), window, cx);
}

pub fn jump(view: &mut WorkspaceView, forward: bool, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &mut view.settings else { return };
    let current = page.selected.as_ref().and_then(|id| page.lines.iter().position(|line| line.id == *id));
    let next = match (current, forward) {
        (None, true) => page.heads.first(),
        (None, false) => page.heads.last(),
        (Some(at), true) => page.heads.iter().find(|(head, _)| *head > at).or(page.heads.first()),
        (Some(at), false) => page.heads.iter().rev().find(|(head, _)| *head < at).or(page.heads.last()),
    };
    if let Some(line) = next.and_then(|(index, _)| page.lines.get(*index)) {
        page.selected = Some(line.id.clone());
        page.reveal.set(true);
        cx.notify();
    }
}

pub fn filter_button(on: bool, theme: &Theme, cx: &Context<WorkspaceView>) -> impl IntoElement {
    div()
        .id("changed-only")
        .flex_none()
        .px(px(4.0))
        .when(on, |this| this.bg(theme.accent).text_color(theme.on_accent))
        .when(!on, |this| this.text_color(theme.muted).hover(|style| style.text_color(theme.accent)))
        .child(icons::FILTER)
        .tooltip(ui::tooltip(if on { "Show all settings" } else { "Show only changed settings" }))
        .on_click(cx.listener(|view, _, window, cx| {
            if let Some(page) = &mut view.settings {
                page.changed_only = !page.changed_only;
                page.selected = None;
                page.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
                window.focus(&gpui::Focusable::focus_handle(page.filter.read(cx), cx), cx);
            }
            cx.notify();
        }))
}
