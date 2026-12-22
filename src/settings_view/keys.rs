use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, px,
};

use super::row::{self, Press, Row, Sheet, act, icon};
use super::{line_of, offer_undo};
use crate::commands::{self, COMMANDS, Change, Command, GROUPS, Keys};
use crate::icons;
use crate::menu;
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    All,
    Changed,
    Conflicts,
    Unset,
}

const FILTERS: [Filter; 4] = [Filter::All, Filter::Changed, Filter::Conflicts, Filter::Unset];

#[derive(Clone, PartialEq)]
enum Target {
    Search,
    Key { name: &'static str, old: Option<String> },
}

struct Recording {
    target: Target,
    refused: bool,
    _keys: Subscription,
}

#[derive(Default)]
pub struct State {
    filter: Filter,
    key: Option<String>,
    recording: Option<Recording>,
}

impl State {
    pub fn stop(&mut self) -> bool {
        self.recording.take().is_some()
    }

    fn target(&self) -> Option<&Target> {
        self.recording.as_ref().map(|recording| &recording.target)
    }
}

fn own<'a>(command: &Command, cx: &'a App) -> &'a [String] {
    cx.try_global::<Keys>().map(|keys| keys.of(command.name)).unwrap_or_default()
}

fn matches(command: &Command, keys: &[String], query: &str) -> bool {
    let shown: Vec<String> = keys.iter().map(|key| commands::display(key)).collect();
    let text = format!("{} {} {} {}", command.title, command.name, shown.join(" "), keys.join(" ")).to_lowercase();
    crate::settings_list::found(&text, query)
}

pub fn differs(command: &Command, cx: &App) -> bool {
    let default = commands::default_key(command);
    let keys = own(command, cx).iter().map(|key| commands::canonical(key));
    !keys.eq(std::iter::once(commands::canonical(&default)).filter(|key| !key.is_empty()))
}

pub fn found(query: &str, cx: &App) -> bool {
    COMMANDS.iter().any(|command| matches(command, own(command, cx), query))
}

pub fn changes(cx: &App) -> usize {
    COMMANDS.iter().filter(|command| differs(command, cx)).count()
}

fn clashes(command: &Command, cx: &App) -> Vec<(String, &'static Command)> {
    let keys = cx.try_global::<Keys>().map(|keys| keys.clashes.as_slice()).unwrap_or_default();
    keys.iter().filter_map(|clash| Some((clash.key.clone(), clash.other(command.name)?))).collect()
}

fn passes(filter: Filter, command: &Command, cx: &App) -> bool {
    match filter {
        Filter::All => true,
        Filter::Changed => differs(command, cx),
        Filter::Conflicts => !clashes(command, cx).is_empty(),
        Filter::Unset => own(command, cx).is_empty(),
    }
}

fn record(view: &mut WorkspaceView, target: Target, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let this = cx.entity().downgrade();
    let keys = cx.intercept_keystrokes(move |event, _, cx| {
        let key = event.keystroke.unparse(cx.platform_info().os);
        let _ = this.update(cx, |view, cx| pressed(view, &key, cx));
        cx.stop_propagation();
    });
    if let Some(page) = &mut view.settings {
        if let Target::Key { name, .. } = &target {
            page.selected = Some((*name).into());
        }
        page.keys.recording = Some(Recording { target, refused: false, _keys: keys });
    }
    view.focus_current(window, cx);
    cx.notify();
}

fn pressed(view: &mut WorkspaceView, key: &str, cx: &mut Context<WorkspaceView>) {
    cx.notify();
    let Some(state) = view.settings.as_mut().map(|page| &mut page.keys) else { return };
    let Some(target) = state.target().cloned() else { return };
    match (target, key) {
        (Target::Search, "escape") => {
            state.recording = None;
            state.key = None;
        }
        (Target::Search, key) => {
            state.recording = None;
            state.key = Some(key.to_string());
        }
        (_, "escape") => state.recording = None,
        (Target::Key { name, old }, "backspace" | "delete") => {
            state.recording = None;
            if let Some(old) = old {
                edit(view, name, Change::Drop(&old), cx);
            }
        }
        (Target::Key { name, old }, key) if commands::can_bind(key) => {
            state.recording = None;
            let change = old.as_deref().map_or(Change::Give(key), |old| Change::Replace(old, key));
            edit(view, name, change, cx);
        }
        _ => {
            if let Some(recording) = &mut state.recording {
                recording.refused = true;
            }
        }
    }
}

fn edit(view: &mut WorkspaceView, name: &'static str, change: Change, cx: &mut Context<WorkspaceView>) {
    let Some(command) = commands::find(name) else { return };
    let title = command.title;
    let text = match &change {
        Change::Give(key) | Change::Replace(_, key) => format!("{title} is {}", commands::display(key)),
        Change::Drop(key) => format!("{title} lost {}", commands::display(key)),
        Change::Only(key) => format!("{} is only {title}", commands::display(key)),
        Change::Reset => format!("{title} is back to the default"),
    };
    let Some(done) = commands::rebind(name, change, cx) else { return };
    crate::apply_keys(cx);
    let text = match done.displaced {
        Some(other) => format!("{text}, taken from {}", other.title),
        None => text,
    };
    let undo = move |cx: &mut App| {
        done.undo();
        crate::apply_keys(cx);
    };
    offer_undo(view, text, undo, cx);
}

fn show_in_file(view: &mut WorkspaceView, key: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let file = crate::paths::keybindings_file();
    let line = line_of(&std::fs::read_to_string(&file).unwrap_or_default(), &[key]);
    crate::file_view::open_config(view, file, line, window, cx);
}

pub fn keys(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let Some(state) = view.settings.as_ref().map(|page| &page.keys) else { return };
    let (filter, searched) = (state.filter, state.key.clone());
    let recording = state.target() == Some(&Target::Search);
    let labels = FILTERS.map(|known| {
        let count = COMMANDS.iter().filter(|command| passes(known, command, cx)).count();
        let label = match known {
            Filter::All => "All".into(),
            Filter::Changed => format!("Changed {count}"),
            Filter::Conflicts => format!("Conflicts {count}"),
            Filter::Unset => "Not set".into(),
        };
        (SharedString::from(label), known == filter)
    });
    let this = cx.entity().downgrade();
    let pick = move |index: usize, _: &mut Window, cx: &mut App| {
        let _ = this.update(cx, |view, cx| {
            if let Some(page) = &mut view.settings {
                page.keys.filter = FILTERS[index];
            }
            cx.notify();
        });
    };
    let search = match (&searched, recording) {
        (_, true) => row::frame(sheet.grid.char * 24.0, &theme)
            .bg(theme.accent)
            .text_color(theme.on_accent)
            .child("Press the key to find")
            .into_any_element(),
        (Some(key), false) => row::frame(sheet.grid.char * 14.0, &theme)
            .flex()
            .gap(px(6.0))
            .child(div().flex_1().text_color(theme.accent).child(commands::display(key)))
            .child(icon("clear-key", icons::CLOSE, "Show every key", &theme).on_click(cx.listener(|view, _, _, cx| {
                if let Some(page) = &mut view.settings {
                    page.keys.key = None;
                }
                cx.notify();
            })))
            .into_any_element(),
        _ => icon("find-key", icons::KEYBOARD, "Find a command by pressing its key", &theme)
            .on_click(cx.listener(|view, _, window, cx| record(view, Target::Search, window, cx)))
            .into_any_element(),
    };
    let file = icon("keybindings-file", icons::CODE, "Open keybindings.json", &theme)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenKeybindingsFile), cx));
    sheet.body.push(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .pt(px(6.0))
            .pl(px(12.0))
            .child(row::segments("key-filter", labels, false, pick, &theme))
            .child(search)
            .child(div().flex_1())
            .child(file)
            .into_any_element(),
    );
    let unknown = cx.try_global::<Keys>().map(|keys| keys.unknown.clone()).unwrap_or_default();
    for text in unknown {
        sheet.text(format!("{} keybindings.json: {text}", icons::WARNING), theme.orange);
    }
    let before = sheet.lines.len();
    rows(view, sheet, cx);
    if sheet.lines.len() == before {
        let text = match (&searched, filter) {
            (Some(key), _) => format!("Nothing uses {}", commands::display(key)),
            (None, Filter::Changed) => "Every key is at its default".into(),
            (None, Filter::Conflicts) => "No key is used twice".into(),
            _ => "Every command has a key".into(),
        };
        sheet.text(text, theme.muted);
    }
}

pub fn rows(view: &mut WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.settings.as_ref().map(|page| &page.keys) else { return };
    let searched = state.key.as_deref().map(commands::canonical);
    for (group, names) in GROUPS {
        let shown: Vec<&'static Command> = names
            .iter()
            .filter_map(|name| commands::find(name))
            .filter(|command| {
                let keys = own(command, cx);
                if sheet.searching {
                    return matches(command, keys, &sheet.query) && (!sheet.changed_only || differs(command, cx));
                }
                let hit = |wanted: &String| keys.iter().any(|key| commands::canonical(key) == *wanted);
                passes(state.filter, command, cx) && searched.as_ref().is_none_or(hit)
            })
            .collect();
        if !shown.is_empty() && !sheet.searching {
            sheet.heading(*group, Vec::new());
        }
        for command in shown {
            command_row(state, sheet, command, cx);
        }
    }
}

fn key_box(id: String, active: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .border_1()
        .border_color(if active { theme.accent } else { theme.border })
        .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent).child("Press the new key"))
        .when(!active, |this| this.bg(theme.surface).hover(|style| style.border_color(theme.muted)))
}

fn command_row(state: &State, sheet: &mut Sheet, command: &'static Command, cx: &Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let name = command.name;
    let keys = own(command, cx).to_vec();
    let default = commands::default_key(command);
    let changed = differs(command, cx);
    let clashes = clashes(command, cx);
    let target = |old: Option<&String>| Target::Key { name, old: old.cloned() };
    let active = |old: Option<&String>| state.target() == Some(&target(old));
    let start = |old: Option<&String>| {
        let target = target(old);
        cx.listener(move |view: &mut WorkspaceView, _: &gpui::ClickEvent, window, cx| {
            record(view, target.clone(), window, cx)
        })
    };
    let quiet = |icon: gpui::Stateful<gpui::Div>| {
        let shown = sheet.selected.as_ref().is_some_and(|id| id == name);
        icon.when(!shown, |this| this.invisible().group_hover(format!("row-{name}"), |style| style.visible()))
    };
    let mut boxes: Vec<AnyElement> = Vec::new();
    for key in &keys {
        let recording = active(Some(key));
        let twice = clashes.iter().any(|(clash, _)| *clash == commands::canonical(key));
        let color = match (twice, changed) {
            (true, _) => theme.red,
            (_, true) => theme.accent,
            _ => theme.text,
        };
        let drop = key.clone();
        boxes.push(
            key_box(format!("key-{name}-{key}"), recording, &theme)
                .when(!recording, |this| {
                    this.child(div().text_color(color).child(commands::display(key))).child(quiet(
                        div()
                            .id("clear")
                            .text_color(theme.faint)
                            .hover(|style| style.text_color(theme.red))
                            .child(icons::CLOSE)
                            .tooltip(ui::tooltip("Clear this key"))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.stop_propagation();
                                edit(view, name, Change::Drop(&drop), cx);
                            })),
                    ))
                })
                .on_click(start(Some(key)))
                .into_any_element(),
        );
    }
    if active(None) || keys.is_empty() {
        let recording = active(None);
        boxes.push(
            key_box(format!("key-{name}"), recording, &theme)
                .when(!recording, |this| this.text_color(theme.faint).child("Not set"))
                .on_click(start(None))
                .into_any_element(),
        );
    } else if !matches!(state.target(), Some(Target::Key { name: target, .. }) if *target == name) {
        boxes.push(
            quiet(icon(format!("add-{name}"), icons::ADD, "Add another key", &theme))
                .on_click(start(None))
                .into_any_element(),
        );
    }
    let first = keys.last().cloned();
    let mut row = Row::new(name, command.title, div().flex().flex_wrap().gap(px(6.0)).children(boxes))
        .act(act({
            let first = first.clone();
            move |press, view, window, cx| {
                if press == Press::Open {
                    record(view, Target::Key { name, old: first.clone() }, window, cx);
                }
            }
        }))
        .menu({
            let clashes = clashes.clone();
            move |_| items(name, first.as_deref(), changed, &clashes)
        });
    let recording = matches!(state.target(), Some(Target::Key { name: target, .. }) if *target == name);
    if recording {
        let refused = state.recording.as_ref().is_some_and(|recording| recording.refused);
        let plain = if cfg!(target_os = "macos") { "Hold ⌘, ⌃ or ⌥ with it" } else { "Hold Ctrl or Alt with it" };
        row = if refused { row.warn(plain, theme.orange) } else { row.note("esc cancels, backspace clears") };
    } else if let Some((key, other)) = clashes.first() {
        let shown = commands::display(key);
        let key = key.clone();
        row = row.warn(format!("Also: {}", other.title), theme.red).icon(
            row::button(format!("only-{name}"), format!("{} Keep here", icons::CHECK), &theme)
                .tooltip(ui::tooltip(format!("Use {shown} only for {}", command.title)))
                .on_click(cx.listener(move |view, _, _, cx| edit(view, name, Change::Only(&key), cx))),
        );
    }
    if changed {
        let default = commands::display(&default);
        let default = if default.is_empty() { "not set".to_string() } else { default };
        row = row.changed(format!("Default: {default}"), move |view, _, cx| edit(view, name, Change::Reset, cx));
    }
    sheet.push(row, cx);
}

fn items(
    name: &'static str,
    key: Option<&str>,
    changed: bool,
    clashes: &[(String, &'static Command)],
) -> Vec<menu::Item> {
    let mut items = Vec::new();
    let recorder = |label: String, old: Option<String>| {
        menu::action(label, move |view, window, cx| {
            record(view, Target::Key { name, old: old.clone() }, window, cx);
        })
    };
    if let Some(key) = key.map(String::from) {
        items.push(recorder(format!("{} Change the key", icons::EDIT), Some(key.clone())));
        items.push(recorder(format!("{} Add another key", icons::ADD), None));
        items.push(menu::action(format!("{} Clear the key", icons::CLOSE), move |view, _, cx| {
            edit(view, name, Change::Drop(&key), cx)
        }));
    } else {
        items.push(recorder(format!("{} Set a key", icons::ADD), None));
    }
    for (key, _) in clashes {
        let label = format!("{} Keep {} only here", icons::CHECK, commands::display(key));
        let key = key.clone();
        items.push(menu::action(label, move |view, _, cx| edit(view, name, Change::Only(&key), cx)));
    }
    if changed {
        items.push(menu::action(format!("{} Reset to the default", icons::DISCARD), move |view, _, cx| {
            edit(view, name, Change::Reset, cx)
        }));
    }
    items.push(menu::Item::Separator);
    items.push(menu::copy(format!("{} Copy {name}", icons::COPY), name));
    let key = key.unwrap_or_default().to_string();
    items.push(menu::action(format!("{} Show in keybindings.json", icons::CODE), move |view, window, cx| {
        show_in_file(view, &key, window, cx)
    }));
    items
}
