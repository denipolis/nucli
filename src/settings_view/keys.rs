use gpui::prelude::FluentBuilder;
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};

use super::row::{Press, Row, Sheet, act, icon};
use crate::commands::{self, COMMANDS, Command, Keys};
use crate::icons;
use crate::window::WorkspaceView;

fn matches(command: &Command, key: &str, query: &str) -> bool {
    let text = format!("{} {} {key}", command.title, command.name).to_lowercase();
    crate::settings_list::found(&text, query)
}

pub fn differs(command: &Command, cx: &App) -> bool {
    let Some(keys) = cx.try_global::<Keys>() else { return false };
    keys.by_name.get(command.name).cloned().unwrap_or_default() != commands::default_key(command)
}

pub fn found(query: &str) -> bool {
    COMMANDS.iter().any(|command| matches(command, "", query))
}

pub fn changes(cx: &App) -> usize {
    COMMANDS.iter().filter(|command| differs(command, cx)).count()
}

fn record(view: &mut WorkspaceView, name: &'static str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let this = cx.entity().downgrade();
    let subscription = cx.intercept_keystrokes(move |event, _, cx| {
        let key = event.keystroke.unparse(cx.platform_info().os);
        let escape = event.keystroke.key == "escape";
        let _ = this.update(cx, |view, cx| finish(view, (!escape).then_some(key.as_str()), cx));
        cx.stop_propagation();
    });
    if let Some(page) = &mut view.settings {
        page.recording = Some((name, subscription));
    }
    view.focus_current(window, cx);
    cx.notify();
}

fn finish(view: &mut WorkspaceView, key: Option<&str>, cx: &mut Context<WorkspaceView>) {
    let Some((name, _)) = view.settings.as_mut().and_then(|page| page.recording.take()) else { return };
    if key.is_some() {
        commands::rebind(name, key);
        crate::apply_keys(cx);
    }
    cx.notify();
}

pub fn keys(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let file = icon("keybindings-file", icons::CODE, "Open keybindings.json", &theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenKeybindingsFile), cx));
    sheet.heading("Click a key, then press the new one", vec![file.into_any_element()]);
    rows(view, sheet, cx);
}

pub fn rows(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let recording = view.settings.as_ref().and_then(|page| page.recording.as_ref()).map(|(name, _)| *name);
    let bound = cx.try_global::<Keys>().map(|keys| keys.by_name.clone()).unwrap_or_default();
    for command in COMMANDS {
        let key = bound.get(command.name).cloned().unwrap_or_default();
        let shown = commands::display(&key);
        if !matches(command, &shown, &sheet.query) || sheet.changed_only && !differs(command, cx) {
            continue;
        }
        let name = command.name;
        let active = recording == Some(name);
        let default = commands::default_key(command);
        let changed = key != default;
        let conflict = COMMANDS.iter().find(|other| {
            !key.is_empty()
                && other.name != name
                && other.context == command.context
                && bound.get(other.name) == Some(&key)
        });
        let control = div()
            .id(SharedString::from(format!("key-{name}")))
            .min_w(px(sheet.grid.char * 14.0))
            .flex()
            .justify_center()
            .px(px(8.0))
            .border_1()
            .border_color(if active { theme.accent } else { theme.border })
            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(!active, |this| {
                let color = match (conflict, changed) {
                    (Some(_), _) => theme.red,
                    (_, true) => theme.accent,
                    _ if key.is_empty() => theme.faint,
                    _ => theme.text,
                };
                this.bg(theme.surface).text_color(color).hover(|style| style.border_color(theme.muted))
            })
            .child(match (active, key.is_empty()) {
                (true, _) => "press keys".to_string(),
                (false, true) => "not set".to_string(),
                _ => shown,
            })
            .on_click(cx.listener(move |view, _, window, cx| {
                if view.settings.as_ref().is_some_and(|page| page.recording.is_none()) {
                    record(view, name, window, cx);
                }
            }));
        let mut row = Row::new(name, command.title, control).act(act(move |press, view, window, cx| {
            if press == Press::Open {
                record(view, name, window, cx);
            }
        }));
        if let Some(other) = conflict {
            row = row.warn(format!("Also {}", other.title), theme.red);
        }
        if changed {
            let default = commands::display(&default);
            let default = if default.is_empty() { "not set".to_string() } else { default };
            row = row.changed(format!("Default: {default}"), move |_, _, cx| {
                commands::rebind(name, None);
                crate::apply_keys(cx);
            });
        }
        sheet.push(row, cx);
    }
}
