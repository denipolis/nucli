use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};

use crate::agents::{self, AgentProfile, ShellProfile};
use crate::commands::{self, COMMANDS, Keys};
use crate::icons;
use crate::persist::SettingsSection;
use crate::settings::{self, Appearance, AutoUpdate, CursorShape, Settings, StatusChips};
use crate::store;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{CustomTheme, Theme};
use crate::ui;
use crate::window::WorkspaceView;

type Rows = Vec<Vec<Entity<TextInput>>>;

const SECTIONS: [(SettingsSection, &str, &str, &str); 10] = [
    (
        SettingsSection::General,
        icons::SETTINGS,
        "General",
        "Startup, notifications and the files behind these settings.",
    ),
    (SettingsSection::Appearance, icons::THEME, "Appearance", "Theme, light or dark, and the size of the interface."),
    (SettingsSection::Terminal, icons::TERMINAL, "Terminal", "Font and cursor of terminals and the file view."),
    (SettingsSection::FileView, icons::FILE, "File View", "Breadcrumbs above files and code navigation."),
    (SettingsSection::Agents, icons::AGENT, "Agents", "The agent CLIs you can start in a tab."),
    (
        SettingsSection::Nucleus,
        icons::NUCLEUS,
        "Nucleus",
        "What the Nucleus of a workspace may do, the agents and models it may use, and your own instructions.",
    ),
    (SettingsSection::Shells, icons::COMMAND, "Shells", "The shells you can start in a tab."),
    (
        SettingsSection::StatusChips,
        icons::GAUGE,
        "Status Chips",
        "The row of chips under a tab or file. Right-click a chip to hide it.",
    ),
    (
        SettingsSection::Uplink,
        icons::UPLINK,
        "Uplink",
        "Control the agents and terminals of your other computers, and let them control yours.",
    ),
    (SettingsSection::Keybindings, icons::KEYBOARD, "Keybindings", "Click a key, then press the new one."),
];

const WORKSPACE_SECTIONS: [SettingsSection; 2] = [SettingsSection::General, SettingsSection::Nucleus];

const RADIUS: gpui::Pixels = px(8.0);

fn keywords(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::General => {
            "reopen restore tabs agents as chat notifications auto-ping usage limit updates settings file json"
        }
        SettingsSection::Appearance => "theme custom themes import folder mode system light dark interface size font",
        SettingsSection::Terminal => "font size line height ligatures cursor block bar underline blinks",
        SettingsSection::FileView => "breadcrumb icons symbols path",
        SettingsSection::Agents => "profiles name executable arguments config folder add detect claude codex",
        SettingsSection::Nucleus => {
            "prompt instructions features worktrees land reviews plan notes agents default models"
        }
        SettingsSection::Shells => "name path add detect",
        SettingsSection::StatusChips => "placement focused every pane chips hide usage limits model context branch",
        SettingsSection::Uplink => "pair devices phone share port network name remote",
        SettingsSection::Keybindings => "keys shortcuts keybindings json",
    }
}

fn matches(section: SettingsSection, title: &str, description: &str, query: &str) -> bool {
    let hit = |text: &str| text.to_lowercase().contains(query);
    query.is_empty()
        || hit(title)
        || hit(description)
        || keywords(section).contains(query)
        || section == SettingsSection::Keybindings
            && COMMANDS.iter().any(|command| hit(command.title) || command.name.contains(query))
}

const AGENT_FIELDS: [(&str, &str); 4] =
    [("Name", "name"), ("Executable", "executable"), ("Arguments", "--arguments"), ("Config folder", "default")];
const SHELL_FIELDS: [(&str, &str); 2] = [("Name", "name"), ("Path", "/bin/sh")];
const THEME_COLUMNS: usize = 3;

pub struct SettingsPage {
    pub focus: FocusHandle,
    pub scope: Option<String>,
    maximized: bool,
    filter: Entity<TextInput>,
    recording: Option<(&'static str, Subscription)>,
    font_picker: Entity<crate::font_picker::FontPicker>,
    agents: Rows,
    shells: Rows,
    subscriptions: Vec<Subscription>,
    pub uplink: Option<crate::uplink::page::Inputs>,
    pub nucleus: Option<crate::settings_nucleus::Inputs>,
    _filter_subscription: Subscription,
}

fn agent_values(profile: &AgentProfile) -> Vec<String> {
    vec![profile.name.clone(), profile.executable.clone(), profile.arguments.clone(), profile.config_dir.clone()]
}

fn shell_values(shell: &ShellProfile) -> Vec<String> {
    vec![shell.name.clone(), shell.path.clone()]
}

fn texts(rows: &Rows, cx: &Context<WorkspaceView>) -> Vec<Vec<String>> {
    rows.iter().map(|row| row.iter().map(|input| input.read(cx).text.clone()).collect()).collect()
}

fn set_section(section: SettingsSection, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| {
        store.ui.settings_section = section;
        store.changed(cx);
    });
}

pub fn show(
    view: &mut WorkspaceView,
    section: Option<SettingsSection>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if let Some(section) = section {
        set_section(section, cx);
    }
    if view.settings.is_none() {
        let focus = cx.focus_handle();
        let filter = cx.new(|cx| TextInput::new("search settings", cx));
        let filter_subscription = cx.subscribe_in(&filter, window, |view, _, event, window, cx| match event {
            InputEvent::Cancel => close(view, window, cx),
            InputEvent::Submit => {}
            _ => cx.notify(),
        });
        let remembered = cx.try_global::<Remembered>().cloned().unwrap_or_default();
        view.settings = Some(SettingsPage {
            focus,
            scope: remembered.scope,
            maximized: remembered.maximized,
            filter,
            recording: None,
            font_picker: cx.new(|cx| crate::font_picker::FontPicker::new(window, cx)),
            agents: Vec::new(),
            shells: Vec::new(),
            subscriptions: Vec::new(),
            uplink: None,
            nucleus: None,
            _filter_subscription: filter_subscription,
        });
    }
    view.focus_current(window, cx);
    cx.notify();
}

pub fn toggle(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.settings.is_some() {
        close(view, window, cx);
    } else {
        show(view, None, window, cx);
    }
}

#[derive(Clone, Default)]
struct Remembered {
    scope: Option<String>,
    maximized: bool,
}

impl gpui::Global for Remembered {}

fn remember(page: &SettingsPage, cx: &mut App) {
    cx.set_global(Remembered { scope: page.scope.clone(), maximized: page.maximized });
}

pub fn focus(page: &SettingsPage, window: &mut Window, cx: &mut App) {
    window.focus(&page.filter.focus_handle(cx), cx);
}

pub fn close(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    view.settings = None;
    view.focus_current(window, cx);
    cx.notify();
}

fn store_fields(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &view.settings else { return };
    let (agents, shells) = (texts(&page.agents, cx), texts(&page.shells, cx));
    settings::update(cx, |settings| {
        for (profile, row) in settings.agents.iter_mut().zip(agents) {
            if let [name, executable, arguments, config_dir] = row.as_slice() {
                profile.name.clone_from(name);
                profile.executable.clone_from(executable);
                profile.arguments.clone_from(arguments);
                profile.config_dir.clone_from(config_dir);
            }
        }
        for (shell, row) in settings.shells.iter_mut().zip(shells) {
            if let [name, path] = row.as_slice() {
                shell.name.clone_from(name);
                shell.path.clone_from(path);
            }
        }
    });
}

fn build_rows(
    values: Vec<Vec<String>>,
    fields: &[(&str, &str)],
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Rows {
    values
        .into_iter()
        .map(|row| {
            row.iter()
                .zip(fields)
                .map(|(text, (_, placeholder))| {
                    let input = cx.new(|cx| {
                        let mut input = TextInput::new(placeholder, cx);
                        input.set_text(text, cx);
                        input
                    });
                    subscriptions.push(cx.subscribe_in(&input, window, |view, input, event, window, cx| match event {
                        InputEvent::Changed => store_fields(view, cx),
                        InputEvent::Submit | InputEvent::Cancel => view.focus_current(window, cx),
                        InputEvent::NextField => focus_next_field(view, input, window, cx),
                        _ => {}
                    }));
                    input
                })
                .collect()
        })
        .collect()
}

fn focus_next_field(view: &WorkspaceView, input: &Entity<TextInput>, window: &mut Window, cx: &mut App) {
    let Some(page) = &view.settings else { return };
    let rows = if page.agents.iter().flatten().any(|field| field == input) { &page.agents } else { &page.shells };
    let fields: Vec<&Entity<TextInput>> = rows.iter().flatten().collect();
    let Some(position) = fields.iter().position(|field| *field == input) else { return };
    window.focus(&fields[(position + 1) % fields.len()].focus_handle(cx), cx);
}

fn sync_fields(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let current = settings::get(cx);
    let agents: Vec<_> = current.agents.iter().map(agent_values).collect();
    let shells: Vec<_> = current.shells.iter().map(shell_values).collect();
    let Some(page) = &view.settings else { return };
    if texts(&page.agents, cx) == agents && texts(&page.shells, cx) == shells {
        return;
    }
    let mut subscriptions = Vec::new();
    let agents = build_rows(agents, &AGENT_FIELDS, &mut subscriptions, window, cx);
    let shells = build_rows(shells, &SHELL_FIELDS, &mut subscriptions, window, cx);
    if let Some(page) = &mut view.settings {
        (page.agents, page.shells, page.subscriptions) = (agents, shells, subscriptions);
    }
}

fn start_recording(view: &mut WorkspaceView, name: &'static str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let this = cx.entity().downgrade();
    let subscription = cx.intercept_keystrokes(move |event, _, cx| {
        let key = event.keystroke.unparse(cx.platform_info().os);
        let escape = event.keystroke.key == "escape";
        let _ = this.update(cx, |view, cx| finish_recording(view, (!escape).then_some(key.as_str()), cx));
        cx.stop_propagation();
    });
    if let Some(page) = &mut view.settings {
        page.recording = Some((name, subscription));
    }
    view.focus_current(window, cx);
    cx.notify();
}

fn finish_recording(view: &mut WorkspaceView, key: Option<&str>, cx: &mut Context<WorkspaceView>) {
    let Some((name, _)) = view.settings.as_mut().and_then(|page| page.recording.take()) else { return };
    if key.is_some() {
        commands::rebind(name, key);
        crate::apply_keys(cx);
    }
    cx.notify();
}

pub fn group(theme: &Theme) -> Div {
    div().flex().flex_col().border_1().border_color(theme.border).bg(theme.surface)
}

pub fn row(label: &'static str, hint: impl Into<SharedString>, control: impl IntoElement, theme: &Theme) -> Div {
    scoped_row(label, hint, None, control, theme)
}

pub fn scoped_row(
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    origin: Option<AnyElement>,
    control: impl IntoElement,
    theme: &Theme,
) -> Div {
    let hint = hint.into();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .px(px(12.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(label.into())
                .when(!hint.is_empty(), |this| this.child(div().text_color(theme.faint).child(hint)))
                .children(origin),
        )
        .child(div().flex_none().child(control))
}

#[derive(Clone)]
pub struct Scope {
    pub workspace: Option<String>,
    pub global: Settings,
    pub current: Settings,
    pub names: Vec<(String, String)>,
}

impl Scope {
    fn name(&self, id: &str) -> Option<&str> {
        self.names.iter().find(|(known, _)| known == id).map(|(_, name)| name.as_str())
    }
}

pub fn origin(scope: &Scope, path: &[&str], global: String, theme: &Theme) -> Option<AnyElement> {
    let Some(workspace) = scope.workspace.clone() else {
        let names: Vec<&str> = scope.global.overridden_in(path).iter().filter_map(|id| scope.name(id)).collect();
        let text = match names.as_slice() {
            [] => return None,
            [one] => format!("{one} sets its own"),
            many => format!("{} set their own", many.join(", ")),
        };
        return Some(div().text_color(theme.faint).child(text).into_any_element());
    };
    if !scope.global.overrides(&workspace, path) {
        return Some(div().text_color(theme.faint).child(format!("from all workspaces: {global}")).into_any_element());
    }
    Some(
        div()
            .flex()
            .gap(px(6.0))
            .text_color(theme.faint)
            .child(div().text_color(theme.accent).child("set here"))
            .child(format!("· all workspaces: {global}"))
            .child(
                div()
                    .id(SharedString::from(format!("inherit-{}", path.join("."))))
                    .hover(|style| style.text_color(theme.accent))
                    .child(icons::DISCARD)
                    .tooltip(ui::tooltip("Use the value of All Workspaces"))
                    .on_click({
                        let path: Vec<String> = path.iter().map(|key| key.to_string()).collect();
                        move |_, _, cx| {
                            settings::inherit(&workspace, &path.iter().map(String::as_str).collect::<Vec<_>>(), cx)
                        }
                    }),
            )
            .into_any_element(),
    )
}

pub fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

fn scoped_checkbox(
    id: &'static str,
    on: bool,
    scope: &Scope,
    set: fn(&mut Settings, bool),
    theme: &Theme,
) -> Stateful<Div> {
    let workspace = scope.workspace.clone();
    div()
        .id(id)
        .text_color(if on { theme.accent } else { theme.muted })
        .hover(|style| style.text_color(theme.text))
        .child(icons::checkbox(on))
        .on_click(move |_, _, cx| settings::update_in(workspace.as_deref(), cx, |settings| set(settings, !on)))
}

fn switch_row(
    (label, hint): (&'static str, &'static str),
    key: &'static [&'static str],
    scope: &Scope,
    get: fn(&Settings) -> bool,
    set: fn(&mut Settings, bool),
    theme: &Theme,
) -> Div {
    let id = key.last().copied().unwrap_or_default();
    let (on, global) = (get(&scope.current), get(&scope.global));
    scoped_row(
        label,
        hint,
        origin(scope, key, on_off(global), theme),
        scoped_checkbox(id, on, scope, set, theme),
        theme,
    )
}

pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(8.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.elevated)
        .text_color(theme.text)
        .hover(|style| style.bg(theme.hover).border_color(theme.muted))
        .child(label.into())
}

fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(&'static str, T)],
    current: T,
    set: fn(&mut Settings, T),
    theme: &Theme,
) -> Div {
    div().flex().gap(px(4.0)).children(options.iter().map(|(label, value)| {
        let value = *value;
        let active = value == current;
        div()
            .id(SharedString::from(format!("{id}-{label}")))
            .px(px(8.0))
            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(!active, |this| this.text_color(theme.muted).hover(|style| style.text_color(theme.text)))
            .child(*label)
            .on_click(move |_, _, cx| settings::update(cx, |settings| set(settings, value)))
    }))
}

fn stepper(id: &'static str, value: String, step: f32, change: fn(&mut Settings, f32), theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            button(format!("{id}-less"), icons::REMOVE, theme)
                .on_click(move |_, _, cx| settings::update(cx, |settings| change(settings, -step))),
        )
        .child(div().min_w(px(32.0)).flex().justify_center().child(value))
        .child(
            button(format!("{id}-more"), icons::ADD, theme)
                .on_click(move |_, _, cx| settings::update(cx, |settings| change(settings, step))),
        )
}

pub fn checkbox(id: &'static str, on: bool, set: fn(&mut Settings, bool), theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .text_color(if on { theme.accent } else { theme.muted })
        .hover(|style| style.text_color(theme.text))
        .child(icons::checkbox(on))
        .on_click(move |_, _, cx| settings::update(cx, |settings| set(settings, !on)))
}

fn theme_card(
    id: SharedString,
    name: SharedString,
    current: &Settings,
    custom: &[CustomTheme],
    system_dark: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let selected = id == current.theme;
    let preview = crate::theme::resolve(&id, system_dark, custom);
    let swatches = [preview.accent, preview.red, preview.green, preview.yellow, preview.blue, preview.muted];
    div()
        .id(SharedString::from(format!("theme-{id}")))
        .flex_1()
        .min_w_0()
        .p(px(8.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .bg(preview.background)
        .text_color(preview.text)
        .border_1()
        .border_color(if selected { theme.accent } else { theme.border })
        .hover(|style| style.border_color(theme.muted))
        .child(
            div()
                .flex()
                .justify_between()
                .child(div().min_w_0().truncate().child(name))
                .when(selected, |this| this.child(div().flex_none().child(icons::CHECK))),
        )
        .child(div().flex().gap(px(2.0)).children(swatches.map(|color| div().size(px(10.0)).bg(color))))
        .on_click(move |_, _, cx| settings::update(cx, |settings| settings.theme = id.to_string()))
}

fn table(
    id: &'static str,
    fields: &[(&'static str, &str)],
    rows: &Rows,
    glyphs: Vec<Option<(&'static str, gpui::Hsla)>>,
    remove: fn(&mut Settings, usize),
    theme: &Theme,
) -> Div {
    let cell = || div().flex_1().min_w_0();
    let heading = div()
        .flex()
        .gap(px(6.0))
        .pl(px(32.0))
        .pr(px(34.0))
        .py(px(4.0))
        .border_b_1()
        .border_color(theme.border)
        .text_color(theme.faint)
        .children(fields.iter().map(|(label, _)| cell().child(*label)));
    group(theme).child(heading).children(rows.iter().enumerate().map(|(index, inputs)| {
        let glyph = glyphs.get(index).copied().flatten();
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(10.0))
            .pr(px(6.0))
            .py(px(4.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_none()
                    .w(px(16.0))
                    .when_some(glyph, |this, (glyph, color)| this.text_color(color).child(glyph)),
            )
            .children(inputs.iter().map(|input| {
                cell().px(px(4.0)).bg(theme.background).border_1().border_color(theme.border).child(input.clone())
            }))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-remove-{index}")))
                    .flex_none()
                    .w(px(22.0))
                    .flex()
                    .justify_center()
                    .text_color(theme.faint)
                    .hover(|style| style.text_color(theme.red))
                    .child(icons::CLOSE)
                    .on_click(move |_, _, cx| settings::update(cx, |settings| remove(settings, index))),
            )
    }))
}

fn reopen_row(scope: &Scope, theme: &Theme) -> Div {
    switch_row(
        ("Reopen tabs", "Reopen tabs and agent conversations from the last session"),
        &["restore_tabs"],
        scope,
        |settings| settings.restore_tabs,
        |settings, on| settings.restore_tabs = on,
        theme,
    )
}

pub fn auto_ping_row(scope: &Scope, theme: &Theme) -> Div {
    switch_row(
        ("Auto-ping", "Tell an agent to continue once its usage limit resets"),
        &["auto_ping"],
        scope,
        |settings| settings.auto_ping,
        |settings, on| settings.auto_ping = on,
        theme,
    )
}

fn workspace_general(scope: &Scope, theme: &Theme, cx: &App) -> Vec<AnyElement> {
    let Some(id) = scope.workspace.clone() else { return Vec::new() };
    let Some(state) = store::store(cx).read(cx).workspace(&id) else { return Vec::new() };
    let only = |text: &'static str| Some(div().text_color(theme.faint).child(text).into_any_element());
    let notify = state.notifications.unwrap_or(true);
    let mut own = group(theme).child(scoped_row(
        "Notifications",
        "Notify for this workspace's agents; a project's or tab's own menu overrides it",
        only("this workspace only"),
        div()
            .id("workspace-notifications")
            .text_color(if notify { theme.accent } else { theme.muted })
            .hover(|style| style.text_color(theme.text))
            .child(icons::checkbox(notify))
            .on_click({
                let id = id.clone();
                move |_, _, cx| crate::actions::set_workspace_notifications(&id, !notify, cx)
            }),
        theme,
    ));
    if crate::uplink::Uplink::enabled(cx) {
        let shared = crate::uplink::workspace_shared(state, cx);
        let global = on_off(scope.global.uplink.share);
        let origin = match state.uplink {
            Some(_) => div()
                .flex()
                .gap(px(6.0))
                .text_color(theme.faint)
                .child(div().text_color(theme.accent).child("set here"))
                .child(format!("· all workspaces: {global}"))
                .child(
                    div()
                        .id("inherit-uplink-share")
                        .hover(|style| style.text_color(theme.accent))
                        .child(icons::DISCARD)
                        .tooltip(ui::tooltip("Use the value of All Workspaces"))
                        .on_click({
                            let id = id.clone();
                            move |_, _, cx| {
                                store::store(cx).update(cx, |store, cx| {
                                    if let Some(workspace) = store.workspace_mut(&id) {
                                        workspace.uplink = None;
                                    }
                                    store.changed(cx);
                                })
                            }
                        }),
                ),
            None => div().text_color(theme.faint).child(format!("from all workspaces: {global}")),
        };
        own = own.child(scoped_row(
            "Share over Uplink",
            "Paired devices see this workspace; a project's or tab's own menu overrides it",
            Some(origin.into_any_element()),
            div()
                .id("workspace-uplink-share")
                .text_color(if shared { theme.accent } else { theme.muted })
                .hover(|style| style.text_color(theme.text))
                .child(icons::checkbox(shared))
                .on_click(move |_, _, cx| crate::actions::set_workspace_shared(&id, !shared, cx)),
            theme,
        ));
    }
    vec![
        group(theme).child(reopen_row(scope, theme)).child(auto_ping_row(scope, theme)).into_any_element(),
        own.into_any_element(),
    ]
}

fn general(current: &Settings, scope: &Scope, theme: &Theme) -> Vec<AnyElement> {
    vec![
        group(theme)
            .child(reopen_row(scope, theme))
            .child(row(
                "Agents as chat",
                "Show agent tabs as a chat with an input box, Chat or Terminal shows the whole terminal",
                checkbox("agent-chat", current.agent_chat, |settings, on| settings.agent_chat = on, theme),
                theme,
            ))
            .child(row(
                "Notifications",
                "Notify when an agent finishes or waits in the background",
                checkbox("notifications", current.notifications, |settings, on| settings.notifications = on, theme),
                theme,
            ))
            .child(auto_ping_row(scope, theme))
            .child(row(
                "Updates",
                "Check GitHub for a new version. Install on restart downloads it in the background",
                segments(
                    "auto-update",
                    &[
                        ("Off", AutoUpdate::Off),
                        ("Notify", AutoUpdate::Notify),
                        ("Install on restart", AutoUpdate::Install),
                    ],
                    current.auto_update,
                    |settings, value| settings.auto_update = value,
                    theme,
                ),
                theme,
            ))
            .child(row(
                "Settings file",
                "Everything on these pages is stored here",
                button("edit-settings", "settings.json", theme)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenSettingsFile), cx)),
                theme,
            ))
            .into_any_element(),
    ]
}

fn cards<T>(items: &[T], card: impl Fn(&T) -> Stateful<Div>) -> Div {
    div().flex().flex_col().gap(px(8.0)).children(items.chunks(THEME_COLUMNS).map(|chunk| {
        let spacers = THEME_COLUMNS - chunk.len();
        div().flex().gap(px(8.0)).children(chunk.iter().map(&card)).children(
            (0..spacers).map(|_| div().flex_1().p(px(8.0)).border_1().border_color(gpui::transparent_black())),
        )
    }))
}

pub fn theme_cards(current: &Settings, custom: &[CustomTheme], system_dark: bool, theme: &Theme) -> Div {
    cards(&crate::theme::all(custom), |(id, name)| {
        theme_card(id.clone(), name.clone(), current, custom, system_dark, theme)
    })
}

pub fn appearance(current: &Settings, custom: &[CustomTheme], system_dark: bool, theme: &Theme) -> Vec<AnyElement> {
    let modes = [("System", Appearance::System), ("Light", Appearance::Light), ("Dark", Appearance::Dark)];
    vec![
        theme_cards(current, custom, system_dark, theme).into_any_element(),
        group(theme)
            .child(row(
                "Custom themes",
                "JSON files in the themes folder",
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        button("import-theme", "Import…", theme)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::ImportTheme), cx)),
                    )
                    .child(
                        button("themes-folder", "Open folder", theme)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenThemesFolder), cx)),
                    ),
                theme,
            ))
            .child(row(
                "Mode",
                "Light or dark side of a theme",
                segments(
                    "appearance",
                    &modes,
                    current.appearance,
                    |settings, value| settings.appearance = value,
                    theme,
                ),
                theme,
            ))
            .child(row(
                "Interface size",
                "Text in the sidebar, panel and menus",
                stepper(
                    "ui-font-size",
                    format!("{}", current.ui_font_size()),
                    1.0,
                    |settings, delta| settings.ui_font_size = (settings.ui_font_size + delta).clamp(8.0, 24.0),
                    theme,
                ),
                theme,
            ))
            .into_any_element(),
    ]
}

pub fn terminal(current: &Settings, font: AnyElement, theme: &Theme) -> Vec<AnyElement> {
    let cursors = [("Block", CursorShape::Block), ("Bar", CursorShape::Bar), ("Underline", CursorShape::Underline)];
    vec![
        group(theme)
            .child(row("Font", "", div().w(px(300.0)).child(font), theme))
            .child(row(
                "Font size",
                "",
                stepper(
                    "font-size",
                    format!("{}", current.font_size()),
                    1.0,
                    |settings, delta| settings.font_size = (settings.font_size + delta).clamp(6.0, 48.0),
                    theme,
                ),
                theme,
            ))
            .child(row(
                "Line height",
                "",
                stepper(
                    "line-height",
                    format!("{:.2}", current.line_height()),
                    0.05,
                    |settings, delta| {
                        settings.line_height =
                            (((settings.line_height + delta) * 100.0).round() / 100.0).clamp(1.0, 2.0)
                    },
                    theme,
                ),
                theme,
            ))
            .child(row(
                "Ligatures",
                "",
                checkbox("ligatures", current.ligatures, |settings, on| settings.ligatures = on, theme),
                theme,
            ))
            .into_any_element(),
        group(theme)
            .child(row(
                "Cursor",
                "",
                segments("cursor", &cursors, current.cursor, |settings, value| settings.cursor = value, theme),
                theme,
            ))
            .child(row(
                "Cursor blinks",
                "",
                checkbox("cursor-blink", current.cursor_blink, |settings, on| settings.cursor_blink = on, theme),
                theme,
            ))
            .into_any_element(),
    ]
}

fn file_view(current: &Settings, theme: &Theme) -> Vec<AnyElement> {
    vec![
        group(theme)
            .child(row(
                "Breadcrumb icons",
                "Folder, file and symbol glyphs in the path bar",
                checkbox(
                    "breadcrumb-icons",
                    current.breadcrumb_icons,
                    |settings, on| settings.breadcrumb_icons = on,
                    theme,
                ),
                theme,
            ))
            .child(row(
                "Breadcrumb symbols",
                "The class, function or other symbol around the cursor after the file name",
                checkbox(
                    "breadcrumb-symbols",
                    current.breadcrumb_symbols,
                    |settings, on| settings.breadcrumb_symbols = on,
                    theme,
                ),
                theme,
            ))
            .into_any_element(),
    ]
}

fn agents_page(page: &SettingsPage, current: &Settings, theme: &Theme) -> Vec<AnyElement> {
    let glyphs = current
        .agents
        .iter()
        .map(|profile| {
            let (glyph, color) = icons::agent(&agents::command_name(&profile.executable));
            Some((glyph, color.color(theme.dark)))
        })
        .collect();
    vec![
        table(
            "agent",
            &AGENT_FIELDS,
            &page.agents,
            glyphs,
            |settings, index| {
                settings.agents.remove(index);
            },
            theme,
        )
        .into_any_element(),
        div()
            .flex()
            .gap(px(6.0))
            .child(button("agent-add", "Add", theme).on_click(|_, _, cx| {
                settings::update(cx, |settings| {
                    settings.agents.push(AgentProfile {
                        name: "agent".into(),
                        executable: "claude".into(),
                        ..Default::default()
                    })
                })
            }))
            .child(
                button("agent-detect", "Detect", theme)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::DetectAgents), cx)),
            )
            .into_any_element(),
    ]
}

fn shells_page(page: &SettingsPage, current: &Settings, theme: &Theme) -> Vec<AnyElement> {
    let glyphs = current.shells.iter().map(|_| Some((icons::TERMINAL, theme.muted))).collect();
    vec![
        table(
            "shell",
            &SHELL_FIELDS,
            &page.shells,
            glyphs,
            |settings, index| {
                settings.shells.remove(index);
            },
            theme,
        )
        .into_any_element(),
        div()
            .flex()
            .gap(px(6.0))
            .child(button("shell-add", "Add", theme).on_click(|_, _, cx| {
                settings::update(cx, |settings| {
                    settings.shells.push(ShellProfile { name: "shell".into(), path: "/bin/sh".into() })
                })
            }))
            .child(
                button("shell-detect", "Detect", theme)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::DetectShells), cx)),
            )
            .into_any_element(),
    ]
}

fn keybindings(view: &WorkspaceView, theme: &Theme, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let Some(page) = &view.settings else { return Vec::new() };
    let filter = page.filter.clone();
    let recording = page.recording.as_ref().map(|(name, _)| *name);
    let query = filter.read(cx).text.trim().to_lowercase();
    let query = if keywords(SettingsSection::Keybindings).contains(&query) { String::new() } else { query };
    let bound = cx.try_global::<Keys>().map(|keys| keys.by_name.clone()).unwrap_or_default();
    let mut rows = Vec::new();
    for command in COMMANDS {
        let key = bound.get(command.name).cloned().unwrap_or_default();
        let shown = commands::display(&key);
        let hit = [command.title, command.name, shown.as_str()].iter().any(|text| text.to_lowercase().contains(&query));
        if !query.is_empty() && !hit {
            continue;
        }
        let name = command.name;
        let active = recording == Some(name);
        let conflict = !key.is_empty()
            && COMMANDS.iter().any(|other| {
                other.name != name && other.context == command.context && bound.get(other.name) == Some(&key)
            });
        let changed = key != commands::default_key(command);
        let color = if conflict { theme.red } else { theme.text };
        rows.push(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .px(px(12.0))
                .py(px(3.0))
                .border_b_1()
                .border_color(theme.border)
                .child(div().min_w_0().truncate().child(command.title))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("key-reset-{name}")))
                                .w(px(16.0))
                                .text_color(theme.faint)
                                .hover(|style| style.text_color(theme.accent))
                                .when(changed && !active, |this| {
                                    this.child(icons::DISCARD).on_click(cx.listener(move |_, _, _, cx| {
                                        commands::rebind(name, None);
                                        crate::apply_keys(cx);
                                        cx.notify();
                                    }))
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("key-{name}")))
                                .min_w(px(90.0))
                                .flex()
                                .justify_center()
                                .px(px(6.0))
                                .border_1()
                                .border_color(if active { theme.accent } else { theme.border })
                                .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
                                .when(!active, |this| {
                                    this.bg(theme.elevated)
                                        .text_color(if key.is_empty() { theme.faint } else { color })
                                        .hover(|style| style.border_color(theme.muted))
                                })
                                .child(if active {
                                    "press keys".to_string()
                                } else if key.is_empty() {
                                    "none".to_string()
                                } else {
                                    shown.clone()
                                })
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    if view.settings.as_ref().is_some_and(|page| page.recording.is_none()) {
                                        start_recording(view, name, window, cx);
                                    }
                                })),
                        ),
                )
                .into_any_element(),
        );
    }
    vec![
        div()
            .flex()
            .child(
                button("edit-keybindings", "keybindings.json", theme)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenKeybindingsFile), cx)),
            )
            .into_any_element(),
        group(theme).children(rows).into_any_element(),
    ]
}

fn chips_page(current: &Settings, theme: &Theme, cx: &App) -> Vec<AnyElement> {
    use crate::statusbar::Chip;
    let mut pages = vec![
        group(theme)
            .child(row(
                "Placement",
                "Under the focused pane only, or under every pane of a split",
                segments(
                    "status-chips",
                    &[("Focused", StatusChips::Focused), ("Every pane", StatusChips::EveryPane)],
                    current.status_chips,
                    |settings, value| settings.status_chips = value,
                    theme,
                ),
                theme,
            ))
            .into_any_element(),
    ];
    for name in ["Agent", "Terminal", "File view"] {
        let mut chips = group(theme).child(
            div().px(px(12.0)).py(px(4.0)).border_b_1().border_color(theme.border).text_color(theme.faint).child(name),
        );
        for chip in Chip::ALL.into_iter().filter(|chip| chip.group() == name) {
            let on = chip.shown(cx);
            chips = chips.child(row(
                chip.title(),
                chip.hint(),
                div()
                    .id(SharedString::from(format!("chip-{}", chip.id())))
                    .text_color(if on { theme.accent } else { theme.muted })
                    .hover(|style| style.text_color(theme.text))
                    .child(icons::checkbox(on))
                    .on_click(move |_, window, cx| chip.toggle(window, cx)),
                theme,
            ));
        }
        pages.push(chips.into_any_element());
    }
    pages
}

pub fn render(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    sync_fields(view, window, cx);
    if view.store(cx).ui.settings_section == SettingsSection::Uplink {
        crate::uplink::page::ensure(view, window, cx);
    }
    let theme = ui::theme(cx);
    let names: Vec<(String, String)> =
        view.store(cx).workspaces.iter().map(|workspace| (workspace.id.clone(), workspace.name.clone())).collect();
    let workspace = view
        .settings
        .as_ref()
        .and_then(|page| page.scope.clone())
        .filter(|scope| names.iter().any(|(id, _)| id == scope));
    let current = match &workspace {
        Some(id) => settings::of(cx, id).clone(),
        None => settings::get(cx).clone(),
    };
    let scope = Scope {
        workspace: workspace.clone(),
        global: settings::get(cx).clone(),
        current: current.clone(),
        names: names.clone(),
    };
    crate::settings_nucleus::sync(view, workspace.clone(), window, cx);
    let system_dark = ui::system_dark(cx);
    let custom = crate::theme::custom(cx).to_vec();
    let query = view.settings.as_ref().map(|page| page.filter.read(cx).text.trim().to_lowercase()).unwrap_or_default();
    let shown: Vec<&(SettingsSection, &str, &str, &str)> = SECTIONS
        .iter()
        .filter(|(id, ..)| workspace.is_none() || WORKSPACE_SECTIONS.contains(id))
        .filter(|(id, _, title, description)| matches(*id, title, description, &query))
        .collect();
    let stored = view.store(cx).ui.settings_section;
    let section = match shown.iter().find(|(id, ..)| *id == stored).or(shown.first()) {
        Some((id, ..)) => *id,
        None => stored,
    };
    let (title, description) = shown
        .iter()
        .find(|(id, ..)| *id == section)
        .map(|(_, _, title, description)| (*title, *description))
        .unwrap_or(("Nothing matches", "No setting matches the search."));
    let maximized = view.settings.as_ref().is_some_and(|page| page.maximized);
    let nav = div()
        .id("settings-nav")
        .when(!maximized, |this| this.rounded_bl(RADIUS))
        .flex()
        .flex_col()
        .flex_none()
        .w(px(170.0))
        .h_full()
        .py(px(8.0))
        .overflow_y_scroll()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border)
        .children(shown.iter().map(|(id, glyph, label, _)| {
            let id = *id;
            let active = id == section;
            div()
                .id(SharedString::from(format!("settings-{label}")))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(3.0))
                .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
                .when(!active, |this| {
                    this.text_color(theme.muted).hover(|style| style.bg(theme.hover).text_color(theme.text))
                })
                .child(div().flex_none().w(px(16.0)).child(*glyph))
                .child(*label)
                .on_click(move |_, _, cx| set_section(id, cx))
        }));
    let switcher = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(4.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .children(
            std::iter::once((None, "All Workspaces".to_string()))
                .chain(names.iter().map(|(id, name)| (Some(id.clone()), name.clone())))
                .map(|(id, name)| {
                    let active = id == workspace;
                    let glyph = if id.is_some() { icons::WINDOW } else { icons::SETTINGS };
                    div()
                        .id(SharedString::from(format!("settings-scope-{}", id.as_deref().unwrap_or("all"))))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(8.0))
                        .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
                        .when(!active, |this| {
                            this.text_color(theme.muted).hover(|style| style.bg(theme.hover).text_color(theme.text))
                        })
                        .child(glyph)
                        .child(name)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(page) = &mut view.settings {
                                page.scope = id.clone();
                                remember(page, cx);
                            }
                            cx.notify();
                        }))
                }),
        );
    let scope_line = workspace.as_ref().and_then(|id| scope.name(id)).map(|name| {
        format!(
            "Only what a workspace can set for itself. {name} follows All Workspaces until you change a setting here."
        )
    });
    let body = match (section, &view.settings) {
        _ if shown.is_empty() => Vec::new(),
        (SettingsSection::General, _) if workspace.is_some() => workspace_general(&scope, &theme, cx),
        (SettingsSection::General, _) => general(&current, &scope, &theme),
        (SettingsSection::Appearance, _) => appearance(&current, &custom, system_dark, &theme),
        (SettingsSection::Terminal, Some(page)) => {
            terminal(&current, page.font_picker.clone().into_any_element(), &theme)
        }
        (SettingsSection::FileView, _) => file_view(&current, &theme),
        (SettingsSection::Nucleus, _) => crate::settings_nucleus::render(view, &scope, &theme),
        (SettingsSection::Agents, Some(page)) => agents_page(page, &current, &theme),
        (SettingsSection::Shells, Some(page)) => shells_page(page, &current, &theme),
        (SettingsSection::StatusChips, _) => chips_page(&current, &theme, cx),
        (SettingsSection::Uplink, _) => crate::uplink::page::render(view, cx),
        (SettingsSection::Keybindings, _) => keybindings(view, &theme, cx),
        _ => Vec::new(),
    };
    let Some(page) = &view.settings else { return div().into_any_element() };
    let control = |id: &'static str, glyph: &'static str, tip: &'static str| {
        div()
            .id(id)
            .flex_none()
            .px(px(6.0))
            .text_color(theme.muted)
            .hover(|style| style.bg(theme.hover).text_color(theme.text))
            .child(glyph)
            .tooltip(ui::tooltip(tip))
    };
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .py(px(4.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .when(!maximized, |this| this.rounded_t(RADIUS))
        .child(icons::SETTINGS)
        .child(div().flex_1().child("Settings"))
        .child(
            button("settings-open-file", "settings.json", &theme)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(commands::OpenSettingsFile), cx)),
        )
        .child(
            control(
                "settings-maximize",
                if maximized { icons::CAPTION_RESTORE } else { icons::CAPTION_MAXIMIZE },
                if maximized { "Restore" } else { "Fill the window" },
            )
            .on_click(cx.listener(|view, _, _, cx| {
                if let Some(page) = &mut view.settings {
                    page.maximized = !page.maximized;
                    remember(page, cx);
                }
                cx.notify();
            })),
        )
        .child(
            control("settings-close", icons::CLOSE, "Close")
                .on_click(cx.listener(|view, _, window, cx| close(view, window, cx))),
        );
    let search = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(4.0))
        .border_b_1()
        .border_color(theme.border)
        .child(div().text_color(theme.faint).child(icons::SEARCH))
        .child(div().flex_1().min_w_0().child(page.filter.clone()));
    let panel = div()
        .id("settings-page")
        .key_context("Settings")
        .track_focus(&page.focus)
        .flex()
        .flex_col()
        .when(maximized, |this| this.size_full())
        .when(!maximized, |this| this.w(gpui::relative(0.8)).h(gpui::relative(0.8)).rounded(RADIUS).shadow_lg())
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                close(view, window, cx);
                cx.stop_propagation();
            }
        }))
        .child(header)
        .child(search)
        .child(switcher)
        .child(
            div().flex().flex_1().min_h_0().child(nav).child(
                div().id("settings-content").flex_1().min_w_0().h_full().overflow_y_scroll().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .w(px(820.0))
                        .max_w_full()
                        .p(px(20.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(20.0)).line_height(px(28.0)).child(title))
                                .child(div().text_color(theme.faint).child(description))
                                .children(scope_line.map(|line| div().text_color(theme.accent).child(line))),
                        )
                        .children(body),
                ),
            ),
        );
    div()
        .id("settings-backdrop")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(gpui::black().opacity(0.2))
        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|view, _, window, cx| close(view, window, cx)))
        .child(panel)
        .into_any_element()
}
