use gpui::prelude::FluentBuilder;
use gpui::{App, Context, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px};
use serde_json::Value;

use super::row::{self, Press, Row, Sheet, act, switch};
use super::{Blank, edit_field, field, frame_row};
use crate::icons;
use crate::settings;
use crate::settings_list::Setting;
use crate::window::WorkspaceView;

const AGENTS: [&str; 2] = ["nucleus", "agents"];

pub fn prompt(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    setting: &'static Setting,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let key = SharedString::from(setting.key);
    let workspace = sheet.workspace.clone();
    let blank = Blank {
        row: &key,
        id: key.clone(),
        text: setting.value(sheet.scope(), cx).as_str().unwrap_or_default().into(),
        placeholder: "Anything the Nucleus should know or always do",
        multiline: true,
    };
    let save = move |text: String, cx: &mut App| {
        settings::set(workspace.as_deref(), &setting.path(), Value::from(text), cx);
    };
    let Some(input) = field(view, sheet, blank, save, window, cx) else { return };
    let row = Row::new(key, setting.name, div().text_color(theme.faint).child("Read at its next start")).help(
        "Added after what Nucli tells the Nucleus. \"Nucleus: Restart\" applies them now and keeps the conversation.",
    );
    let row = frame_row(setting, row, sheet, cx).block(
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

fn names(value: &Value, all: &[String]) -> Vec<String> {
    match value.as_array() {
        Some(names) => names.iter().filter_map(Value::as_str).map(String::from).collect(),
        None => all.to_vec(),
    }
}

fn inherited(workspace: Option<&str>, path: &[&str], cx: &App) -> Value {
    if workspace.is_some() { settings::value(None, path, cx) } else { settings::default_value(path) }
}

fn all_names(cx: &App) -> Vec<String> {
    let agents = &settings::get(cx).agents;
    agents.iter().filter(|profile| profile.is_launchable()).map(|profile| profile.name.clone()).collect()
}

fn allow(workspace: Option<&str>, name: &str, on: bool, cx: &mut App) {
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

fn parse(text: &str) -> Vec<String> {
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
    for profile in profiles {
        let name = profile.name.clone();
        let on = allowed.contains(&name);
        let differs = on != shared.contains(&name);
        let models = ["nucleus", "models", name.as_str()];
        let limited = settings::is_set(sheet.scope(), &models, cx);
        let changed = differs || limited;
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
        let control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(toggle)
            .when_some(input, |this, input| this.child(row::field(&input, sheet.grid.field, limited, &theme)));
        let (glyph, color) = icons::agent(&crate::agents::command_name(&profile.executable));
        let mut line = Row::new(row.clone(), name.clone(), control)
            .glyph(glyph, color.color(theme.dark))
            .help(if takes_model {
                "Model names with commas between them. The first one is used by default."
            } else {
                ""
            })
            .dim(workspace.is_some() && !changed)
            .act(act({
                let (workspace, name, row) = (workspace.clone(), name.clone(), row.clone());
                move |press, view, window, cx| match press {
                    Press::Open => edit_field(view, workspace.as_deref(), &row, window, cx),
                    Press::Toggle => allow(workspace.as_deref(), &name, !on, cx),
                    Press::Less => allow(workspace.as_deref(), &name, false, cx),
                    Press::More => allow(workspace.as_deref(), &name, true, cx),
                }
            }));
        if changed {
            let tip = if workspace.is_some() { "Same as all workspaces" } else { "Default: On, any model" };
            line = line.changed(tip, move |_, _, cx| {
                let workspace = workspace.as_deref();
                settings::reset(workspace, &["nucleus", "models", name.as_str()], cx);
                let all = all_names(cx);
                let shared = names(&inherited(workspace, &AGENTS, cx), &all);
                allow(workspace, &name, shared.contains(&name), cx);
            });
        }
        sheet.push(line, cx);
    }
}
