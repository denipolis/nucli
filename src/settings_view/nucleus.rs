use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use serde_json::Value;

use super::row::{self, Press, Row, Sheet, act, icon, switch};
use super::{Blank, edit_field, field, frame_row, own};
use crate::icons;
use crate::menu;
use crate::settings;
use crate::settings_list::Setting;
use crate::window::WorkspaceView;

const AGENTS: [&str; 2] = ["nucleus", "agents"];
const DEFAULT: [&str; 2] = ["nucleus", "default_agent"];

pub fn restart_icon(view: &WorkspaceView, sheet: &Sheet, cx: &Context<WorkspaceView>) -> Vec<AnyElement> {
    let runs = crate::nucleus::session(view, cx).is_some_and(|session| session.read(cx).is_running());
    if !runs || sheet.workspace.as_ref().is_some_and(|id| *id != view.workspace) {
        return Vec::new();
    }
    let tip = "Restart the Nucleus with these settings now. It keeps its conversation";
    let restart =
        icon("nucleus-restart", icons::RESTART, tip, &sheet.theme).on_click(cx.listener(|view, _, window, cx| {
            crate::nucleus::restart(view, false, window, cx);
        }));
    vec![restart.into_any_element()]
}

pub fn prompt(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    setting: &'static Setting,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let key = SharedString::from(setting.key);
    let text: String = setting.value(sheet.scope(), cx).as_str().unwrap_or_default().into();
    let open = sheet.opened.contains(&key);
    let lines = match text.trim().lines().count() {
        0 => "None yet".to_string(),
        1 => "1 line".to_string(),
        count => format!("{count} lines"),
    };
    let changed = setting.changed(sheet.scope(), cx);
    let toggle = {
        let key = key.clone();
        move |view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>| {
            let Some(page) = &mut view.settings else { return };
            page.selected = Some(key.clone());
            if !page.opened.remove(&key) {
                page.opened.insert(key.clone());
                page.fresh = Some(key.clone());
            }
            cx.notify();
        }
    };
    let control = div()
        .id("nucleus-prompt-toggle")
        .flex()
        .gap(px(8.0))
        .text_color(if changed { theme.accent } else { theme.text })
        .hover(|style| style.text_color(theme.accent))
        .child(lines)
        .child(div().text_color(theme.muted).child(if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT }))
        .on_click(cx.listener({
            let toggle = toggle.clone();
            move |view, _, _, cx| toggle(view, cx)
        }));
    let row = Row::new(key.clone(), setting.name, control)
        .note("Read at its next start")
        .help("What the Nucleus should know or always do. It is added after what Nucli tells it");
    let row = frame_row(setting, row, sheet, cx).act(act(move |press, view, _, cx| {
        let open = view.settings.as_ref().is_some_and(|page| page.opened.contains("nucleus.prompt"));
        if matches!((press, open), (Press::Open | Press::Toggle, _) | (Press::Less, true) | (Press::More, false)) {
            toggle(view, cx);
        }
    }));
    if !open {
        return sheet.push(row, cx);
    }
    let workspace = sheet.workspace.clone();
    let blank = Blank {
        row: &key,
        id: key.clone(),
        text,
        placeholder: "Anything the Nucleus should know or always do",
        multiline: true,
    };
    let save = move |text: String, cx: &mut App| {
        settings::set(workspace.as_deref(), &setting.path(), Value::from(text), cx);
    };
    let Some(input) = field(view, sheet, blank, save, window, cx) else { return };
    let row = row.block(
        div()
            .min_h(px(sheet.grid.line * 5.0))
            .px(px(8.0))
            .py(px(4.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .child(input),
    );
    sheet.push(row, cx);
}

fn star(workspace: Option<&str>, name: &str, cx: &mut App) {
    let current = settings::value(workspace, &DEFAULT, cx);
    let next = if current == name { Value::Null } else { Value::from(name) };
    if next == inherited(workspace, &DEFAULT, cx) {
        settings::reset(workspace, &DEFAULT, cx);
    } else {
        settings::set(workspace, &DEFAULT, next, cx);
    }
}

pub fn names(value: &Value, all: &[String]) -> Vec<String> {
    match value.as_array() {
        Some(names) => names.iter().filter_map(Value::as_str).map(String::from).collect(),
        None => all.to_vec(),
    }
}

fn inherited(workspace: Option<&str>, path: &[&str], cx: &App) -> Value {
    if workspace.is_some() { settings::value(None, path, cx) } else { settings::default_value(path) }
}

pub fn all_names(cx: &App) -> Vec<String> {
    let agents = &settings::get(cx).agents;
    agents.iter().filter(|profile| profile.is_launchable()).map(|profile| profile.name.clone()).collect()
}

pub fn allow(workspace: Option<&str>, name: &str, on: bool, cx: &mut App) {
    settings::refresh(cx);
    let all = all_names(cx);
    let allowed = names(&settings::value(workspace, &AGENTS, cx), &all);
    let next: Vec<String> =
        all.iter().filter(|known| if *known == name { on } else { allowed.contains(known) }).cloned().collect();
    let shared = names(&inherited(workspace, &AGENTS, cx), &all);
    if all.iter().all(|name| shared.contains(name) == next.contains(name)) {
        settings::reset(workspace, &AGENTS, cx);
    } else {
        let value = if next.len() == all.len() { Value::Null } else { Value::from(next) };
        settings::set(workspace, &AGENTS, value, cx);
    }
}

pub fn parse(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|model| !model.is_empty()).map(String::from).collect()
}

pub fn agents(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if !sheet.searching {
        sheet.heading("Agents it may start", Vec::new());
    }
    let theme = sheet.theme.clone();
    let all = all_names(cx);
    let allowed = names(&settings::value(sheet.scope(), &AGENTS, cx), &all);
    let shared = names(&inherited(sheet.scope(), &AGENTS, cx), &all);
    let profiles: Vec<_> = settings::get(cx).agents.iter().filter(|profile| profile.is_launchable()).cloned().collect();
    if profiles.is_empty() {
        sheet.text("Add an agent on the Agents page first", theme.muted);
    }
    let default = settings::value(sheet.scope(), &DEFAULT, cx);
    let shared_default = inherited(sheet.scope(), &DEFAULT, cx);
    for profile in profiles {
        let name = profile.name.clone();
        let on = allowed.contains(&name);
        let differs = on != shared.contains(&name);
        let models = ["nucleus", "models", name.as_str()];
        let limited = settings::is_set(sheet.scope(), &models, cx);
        let starred = default == name;
        let restarred = starred != (shared_default == name);
        let changed = differs || limited || restarred;
        if sheet.changed_only && !changed {
            continue;
        }
        let row = SharedString::from(format!("nucleus.agents.{name}"));
        let workspace = sheet.workspace.clone();
        let takes_model = profile.kind().and_then(|kind| kind.model_flag()).is_some();
        let input = if on && takes_model {
            let value = settings::value(sheet.scope(), &models, cx);
            let blank = Blank {
                row: &row,
                id: row.clone(),
                text: value.as_array().map(|_| names(&value, &[]).join(", ")).unwrap_or_default(),
                placeholder: "Any model",
                multiline: false,
            };
            let (workspace, name) = (workspace.clone(), name.clone());
            let save = move |text: String, cx: &mut App| {
                let path = ["nucleus", "models", name.as_str()];
                match parse(&text) {
                    models if models.is_empty() && workspace.is_none() => settings::reset(None, &path, cx),
                    models => settings::set(workspace.as_deref(), &path, Value::from(models), cx),
                };
            };
            field(view, sheet, blank, save, window, cx)
        } else {
            None
        };
        let toggle = switch(format!("{row}-switch"), on, differs, sheet.grid, &theme).on_click({
            let (workspace, name) = (workspace.clone(), name.clone());
            move |_, _, cx| allow(workspace.as_deref(), &name, !on, cx)
        });
        let (glyph, color) = profile.icon();
        let (mark, tip) = match starred {
            true => (icons::STAR, "The default. Click to let the Nucleus choose"),
            false => (icons::STAR_OUTLINE, "Make it the default, for work nobody named an agent for"),
        };
        let choose = icon(format!("{row}-star"), mark, tip, &theme)
            .when(starred, |this| this.text_color(theme.accent))
            .on_click({
                let (workspace, name) = (workspace.clone(), name.clone());
                move |_, _, cx| star(workspace.as_deref(), &name, cx)
            });
        let control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(toggle)
            .child(choose.when(!on, |this| this.invisible()))
            .when_some(input, |this, input| this.child(row::field(&input, sheet.grid.field, limited, &theme)));
        let entry = {
            let (workspace, name) = (workspace.clone(), name.clone());
            move |_: &App| {
                let (workspace, name) = (workspace.clone(), name.clone());
                let label = if starred { "Let the Nucleus Choose the Default" } else { "Make Default" };
                vec![menu::action(label, move |_, _, cx| star(workspace.as_deref(), &name, cx))]
            }
        };
        let mut line = Row::new(row.clone(), name.clone(), control)
            .glyph(glyph, color.color(theme.dark))
            .help(if takes_model {
                "Model names with commas between them. The first one is used by default."
            } else {
                ""
            })
            .act(act({
                let (workspace, name, row) = (workspace.clone(), name.clone(), row.clone());
                move |press, view, window, cx| match press {
                    Press::Open => edit_field(view, workspace.as_deref(), &row, window, cx),
                    Press::Toggle => allow(workspace.as_deref(), &name, !on, cx),
                    Press::Less => allow(workspace.as_deref(), &name, false, cx),
                    Press::More => allow(workspace.as_deref(), &name, true, cx),
                }
            }));
        if sheet.workspace.is_none() {
            for (id, title) in sheet.names.iter().filter(|(id, _)| apart(id, &profile.name, &all, cx)) {
                line = line.icon(own(id.clone(), title, format!("{title} has its own"), sheet));
            }
        }
        line = line.when(on, |line| line.menu(entry));
        if changed {
            let tip = if workspace.is_some() { "Same as all workspaces" } else { "Default: On, any model" };
            line = line.changed(tip, move |_, _, cx| {
                let workspace = workspace.as_deref();
                settings::reset(workspace, &["nucleus", "models", name.as_str()], cx);
                let all = all_names(cx);
                let shared = names(&inherited(workspace, &AGENTS, cx), &all);
                allow(workspace, &name, shared.contains(&name), cx);
                if restarred {
                    settings::reset(workspace, &DEFAULT, cx);
                }
            });
        }
        sheet.push(line, cx);
    }
}

fn apart(workspace: &str, name: &str, all: &[String], cx: &App) -> bool {
    let allowed = |scope| names(&settings::value(scope, &AGENTS, cx), all).iter().any(|allowed| allowed == name);
    let starred = |scope| settings::value(scope, &DEFAULT, cx) == name;
    let scope = Some(workspace);
    settings::is_set(scope, &["nucleus", "models", name], cx)
        || allowed(scope) != allowed(None)
        || starred(scope) != starred(None)
}
