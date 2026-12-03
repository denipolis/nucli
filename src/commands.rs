use std::collections::HashMap;

use std::rc::Rc;

use gpui::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Menu, MenuItem, NoAction, SystemMenuType, actions,
};

use crate::paths;

actions!(
    nucli,
    [
        NewWorkspace,
        RenameWorkspace,
        DeleteWorkspace,
        NewShell,
        NewAgent,
        NewShellPicker,
        NewAgentPicker,
        NewTabPicker,
        NewTabInFolder,
        NewTabWithoutProject,
        ToggleNucleus,
        ToggleChat,
        AddToChat,
        CopyChat,
        RestartNucleus,
        NewNucleusConversation,
        ChooseNucleusAgent,
        AskNucleus,
        NewNucleusNote,
        MoveOutOfProject,
        OpenProject,
        QuickOpen,
        CommandPalette,
        Close,
        CloseProject,
        RenameTab,
        SplitRight,
        SplitDown,
        CloseSplit,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        ToggleTerminal,
        NewTerminal,
        TabSwitcher,
        TabSwitcherBack,
        NextTab,
        PreviousTab,
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
        ToggleLeftDock,
        ToggleRightDock,
        ToggleTopDock,
        ToggleBottomDock,
        ResetLayout,
        FilterList,
        ShowProjects,
        ShowAgents,
        ShowHistory,
        ToggleUplink,
        PairDevice,
        ShowFiles,
        ShowChanges,
        ShowCommits,
        FindInFiles,
        ReplaceInFiles,
        NextSearchResult,
        PreviousSearchResult,
        ToggleFullScreen,
        FontBigger,
        FontSmaller,
        FontReset,
        Clear,
        Find,
        FindNext,
        FindPrevious,
        Replace,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        SelectAll,
        Save,
        NextChange,
        PreviousChange,
        GoToDefinition,
        FindReferences,
        GoToSymbol,
        GoToLine,
        BrowseFolder,
        GoBack,
        GoForward,
        HideFileView,
        OpenSettings,
        OpenSettingsFile,
        OpenKeybindings,
        OpenKeybindingsFile,
        SelectTheme,
        ImportTheme,
        OpenThemesFolder,
        SelectLanguage,
        DetectAgents,
        DetectShells,
        ToggleNotifications,
        ToggleKeepAwake,
        ConfigureStatusChips,
        Minimize,
        Zoom,
        Hide,
        HideOthers,
        ShowAll,
        About,
        Quit,
    ]
);

pub struct Command {
    pub name: &'static str,
    pub title: &'static str,
    pub mac: &'static str,
    pub other: &'static str,
    pub context: Option<&'static str>,
    pub action: fn() -> Box<dyn Action>,
}

macro_rules! command {
    ($name:literal, $title:literal, $action:ident, $mac:literal, $other:literal) => {
        Command { name: $name, title: $title, mac: $mac, other: $other, context: None, action: || Box::new($action) }
    };
    ($name:literal, $title:literal, $action:ident, $mac:literal, $other:literal, $context:literal) => {
        Command {
            name: $name,
            title: $title,
            mac: $mac,
            other: $other,
            context: Some($context),
            action: || Box::new($action),
        }
    };
}

macro_rules! primary {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }
    };
}

macro_rules! word {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("alt-", $key) } else { concat!("ctrl-", $key) }
    };
}

pub(crate) use {primary, word};

pub const COMMANDS: &[Command] = &[
    command!("new_workspace", "New Workspace", NewWorkspace, "cmd-n", "ctrl-shift-n"),
    command!("rename_workspace", "Rename Workspace", RenameWorkspace, "", ""),
    command!("delete_workspace", "Delete Workspace", DeleteWorkspace, "", ""),
    command!("new_shell", "New Shell", NewShell, "cmd-t", "ctrl-shift-t"),
    command!("new_agent", "New Agent", NewAgent, "cmd-shift-t", "ctrl-alt-shift-t"),
    command!("new_shell_picker", "New Shell…", NewShellPicker, "", ""),
    command!("new_agent_picker", "New Agent…", NewAgentPicker, "", ""),
    command!("new_tab_picker", "New Tab…", NewTabPicker, "", ""),
    command!("new_tab_in_folder", "New Tab in Folder…", NewTabInFolder, "cmd-alt-shift-t", "ctrl-alt-t"),
    command!("new_tab_without_project", "New Tab Without Project…", NewTabWithoutProject, "", ""),
    command!("toggle_nucleus", "Nucleus", ToggleNucleus, "cmd-j", "ctrl-shift-j"),
    command!("toggle_chat", "Chat or Terminal", ToggleChat, "cmd-e", "ctrl-shift-e"),
    command!("add_to_chat", "Add File or Selection to Chat", AddToChat, "cmd-l", "ctrl-shift-l"),
    command!("copy_chat", "Copy Conversation as Markdown", CopyChat, "", ""),
    command!("restart_nucleus", "Nucleus: Restart", RestartNucleus, "", ""),
    command!("new_nucleus_conversation", "Nucleus: New Conversation", NewNucleusConversation, "", ""),
    command!("choose_nucleus_agent", "Nucleus: Choose Agent…", ChooseNucleusAgent, "", ""),
    command!("ask_nucleus", "Nucleus: Ask…", AskNucleus, "cmd-shift-j", "ctrl-alt-shift-j"),
    command!("new_nucleus_note", "Nucleus: New Note…", NewNucleusNote, "", ""),
    command!("move_out_of_project", "Move Out of Project", MoveOutOfProject, "", ""),
    command!("open_project", "Open Project…", OpenProject, "cmd-o", "ctrl-shift-o"),
    command!("quick_open", "Quick Open", QuickOpen, "cmd-p", "ctrl-shift-p"),
    command!("command_palette", "Command Palette", CommandPalette, "cmd-shift-p", "ctrl-alt-shift-p"),
    command!("close", "Close", Close, "cmd-w", "ctrl-shift-w"),
    command!("close_project", "Close Project", CloseProject, "cmd-shift-w", "ctrl-alt-shift-w"),
    command!("rename_tab", "Rename Tab", RenameTab, "", ""),
    command!("split_right", "Split Right", SplitRight, "cmd-d", "ctrl-shift-d"),
    command!("split_down", "Split Down", SplitDown, "cmd-shift-d", "ctrl-alt-shift-d"),
    command!("close_split", "Close Split", CloseSplit, "cmd-alt-w", "ctrl-alt-w"),
    command!("focus_left", "Focus Left Split", FocusLeft, "cmd-alt-left", "ctrl-alt-left"),
    command!("focus_right", "Focus Right Split", FocusRight, "cmd-alt-right", "ctrl-alt-right"),
    command!("focus_up", "Focus Upper Split", FocusUp, "cmd-alt-up", "ctrl-alt-up"),
    command!("focus_down", "Focus Lower Split", FocusDown, "cmd-alt-down", "ctrl-alt-down"),
    command!("toggle_terminal", "Toggle Terminal Panel", ToggleTerminal, "ctrl-`", "ctrl-`"),
    command!("new_terminal", "New Terminal", NewTerminal, "ctrl-shift-`", "ctrl-shift-`"),
    command!("tab_switcher", "Tab Switcher", TabSwitcher, "ctrl-tab", "ctrl-tab"),
    command!("tab_switcher_back", "Tab Switcher Back", TabSwitcherBack, "ctrl-shift-tab", "ctrl-shift-tab"),
    command!("next_tab", "Next Tab", NextTab, "cmd-shift-]", "ctrl-alt-shift-]"),
    command!("previous_tab", "Previous Tab", PreviousTab, "cmd-shift-[", "ctrl-alt-shift-["),
    command!("select_tab_1", "Tab 1", SelectTab1, "cmd-1", "ctrl-shift-1"),
    command!("select_tab_2", "Tab 2", SelectTab2, "cmd-2", "ctrl-shift-2"),
    command!("select_tab_3", "Tab 3", SelectTab3, "cmd-3", "ctrl-shift-3"),
    command!("select_tab_4", "Tab 4", SelectTab4, "cmd-4", "ctrl-shift-4"),
    command!("select_tab_5", "Tab 5", SelectTab5, "cmd-5", "ctrl-shift-5"),
    command!("select_tab_6", "Tab 6", SelectTab6, "cmd-6", "ctrl-shift-6"),
    command!("select_tab_7", "Tab 7", SelectTab7, "cmd-7", "ctrl-shift-7"),
    command!("select_tab_8", "Tab 8", SelectTab8, "cmd-8", "ctrl-shift-8"),
    command!("select_tab_9", "Tab 9", SelectTab9, "cmd-9", "ctrl-shift-9"),
    command!("toggle_left_dock", "Collapse or Expand Left Dock", ToggleLeftDock, "", ""),
    command!("toggle_right_dock", "Collapse or Expand Right Dock", ToggleRightDock, "", ""),
    command!("toggle_top_dock", "Collapse or Expand Top Dock", ToggleTopDock, "", ""),
    command!("toggle_bottom_dock", "Collapse or Expand Bottom Dock", ToggleBottomDock, "", ""),
    command!("reset_layout", "Reset Panel Layout", ResetLayout, "", ""),
    command!("filter_list", "Filter List", FilterList, "cmd-alt-f", "ctrl-alt-f"),
    command!("show_projects", "Show Projects", ShowProjects, "", ""),
    command!("show_agents", "Show Agents", ShowAgents, "", ""),
    command!("show_history", "Show Conversation History", ShowHistory, "", ""),
    command!("toggle_uplink", "Turn Uplink On or Off", ToggleUplink, "", ""),
    command!("pair_device", "Uplink: Connect a Device…", PairDevice, "", ""),
    command!("show_files", "Show Files", ShowFiles, "", ""),
    command!("show_changes", "Show Changes", ShowChanges, "", ""),
    command!("show_commits", "Show Commit History", ShowCommits, "", ""),
    command!("find_in_files", "Find in Files", FindInFiles, "cmd-shift-f", "ctrl-alt-shift-f"),
    command!("replace_in_files", "Replace in Files", ReplaceInFiles, "cmd-shift-h", "ctrl-alt-shift-h"),
    command!("next_search_result", "Next Search Result", NextSearchResult, "f4", "f4", "FileView || SearchView"),
    command!(
        "previous_search_result",
        "Previous Search Result",
        PreviousSearchResult,
        "shift-f4",
        "shift-f4",
        "FileView || SearchView"
    ),
    command!("toggle_full_screen", "Toggle Full Screen", ToggleFullScreen, "ctrl-cmd-f", "f11"),
    command!("font_bigger", "Bigger Font", FontBigger, "cmd-=", "ctrl-="),
    command!("font_smaller", "Smaller Font", FontSmaller, "cmd--", "ctrl--"),
    command!("font_reset", "Reset Font Size", FontReset, "cmd-0", "ctrl-0"),
    command!("clear", "Clear Terminal", Clear, "cmd-k", "ctrl-shift-k", "Terminal"),
    command!("find", "Find", Find, "cmd-f", "ctrl-shift-f"),
    command!("find_next", "Find Next", FindNext, "cmd-g", "ctrl-shift-g"),
    command!("find_previous", "Find Previous", FindPrevious, "cmd-shift-g", "ctrl-alt-shift-g"),
    command!("replace", "Replace", Replace, "cmd-r", "ctrl-shift-r", "FileView"),
    command!("undo", "Undo", Undo, "cmd-z", "ctrl-z", "FileView"),
    command!("redo", "Redo", Redo, "cmd-shift-z", "ctrl-shift-z", "FileView"),
    command!("cut", "Cut", Cut, "cmd-x", "ctrl-x", "FileView"),
    command!("copy", "Copy", Copy, "cmd-c", "ctrl-shift-c", "Terminal"),
    command!("paste", "Paste", Paste, "cmd-v", "ctrl-shift-v", "Terminal"),
    command!("select_all", "Select All", SelectAll, "cmd-a", "ctrl-shift-a", "Terminal"),
    command!("save", "Save File", Save, "cmd-s", "ctrl-s", "FileView"),
    command!("next_change", "Next Change", NextChange, "f7", "f7", "FileView"),
    command!("previous_change", "Previous Change", PreviousChange, "shift-f7", "shift-f7", "FileView"),
    command!("go_to_definition", "Go to Definition", GoToDefinition, "f12", "f12", "FileView"),
    command!("find_references", "Find References", FindReferences, "shift-f12", "shift-f12", "FileView"),
    command!("go_to_symbol", "Go to Symbol in File…", GoToSymbol, "cmd-shift-o", "ctrl-alt-shift-o"),
    command!("go_to_line", "Go to Line…", GoToLine, "ctrl-g", "ctrl-g", "FileView"),
    command!("browse_folder", "Browse Folder of File…", BrowseFolder, "cmd-shift-.", "ctrl-alt-shift-.", "FileView"),
    command!("go_back", "Go Back", GoBack, "ctrl--", "alt-left", "FileView"),
    command!("go_forward", "Go Forward", GoForward, "ctrl-shift--", "alt-right", "FileView"),
    command!("hide_file_view", "Hide File View", HideFileView, "escape", "escape", "FileView"),
    command!("open_settings", "Settings…", OpenSettings, "cmd-,", "ctrl-,"),
    command!("open_settings_file", "Open Settings File", OpenSettingsFile, "", ""),
    command!("open_keybindings", "Open Keybindings", OpenKeybindings, "", ""),
    command!("open_keybindings_file", "Open Keybindings File", OpenKeybindingsFile, "", ""),
    command!("select_theme", "Select Theme", SelectTheme, "", ""),
    command!("import_theme", "Import Theme…", ImportTheme, "", ""),
    command!("open_themes_folder", "Open Themes Folder", OpenThemesFolder, "", ""),
    command!("select_language", "Select Language", SelectLanguage, "", ""),
    command!("detect_agents", "Detect Agents", DetectAgents, "", ""),
    command!("detect_shells", "Detect Shells", DetectShells, "", ""),
    command!("toggle_notifications", "Toggle Notifications", ToggleNotifications, "", ""),
    command!("toggle_keep_awake", "Turn Keep Awake On or Off", ToggleKeepAwake, "", ""),
    command!("configure_status_chips", "Status Chips…", ConfigureStatusChips, "", ""),
    command!("minimize", "Minimize", Minimize, "cmd-m", ""),
    command!("zoom", "Zoom", Zoom, "", ""),
    command!("hide", "Hide Nucli", Hide, "cmd-h", ""),
    command!("hide_others", "Hide Others", HideOthers, "cmd-alt-h", ""),
    command!("show_all", "Show All", ShowAll, "", ""),
    command!("about", "About Nucli", About, "", ""),
    command!("quit", "Quit", Quit, "cmd-q", "ctrl-shift-q"),
];

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.name == name)
}

pub fn default_key(command: &Command) -> &'static str {
    if cfg!(target_os = "macos") { command.mac } else { command.other }
}

#[derive(Default)]
pub struct Keys {
    pub by_name: HashMap<&'static str, String>,
    pub error: Option<String>,
}

impl Global for Keys {}

pub fn key_for(name: &str, cx: &App) -> String {
    cx.try_global::<Keys>().and_then(|keys| keys.by_name.get(name)).map(|key| display(key)).unwrap_or_default()
}

pub fn display(key: &str) -> String {
    let mac = cfg!(target_os = "macos");
    let parts: Vec<&str> = if key.ends_with("--") {
        let mut parts: Vec<&str> = key.trim_end_matches("--").split('-').filter(|part| !part.is_empty()).collect();
        parts.push("-");
        parts
    } else {
        key.split('-').collect()
    };
    let (last, modifiers) = parts.split_last().unwrap_or((&"", &[]));
    let mut ordered: Vec<&str> = Vec::new();
    for wanted in ["ctrl", "alt", "shift", "cmd"] {
        if modifiers.contains(&wanted) {
            ordered.push(wanted);
        }
    }
    let name = match *last {
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "enter" => {
            if mac {
                "↩".into()
            } else {
                "Enter".into()
            }
        }
        "escape" => "Esc".into(),
        "tab" => "Tab".into(),
        "space" => "Space".into(),
        "backspace" => "⌫".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        other => other.to_uppercase(),
    };
    if mac {
        let symbols: String = ordered
            .iter()
            .map(|modifier| match *modifier {
                "ctrl" => "⌃",
                "alt" => "⌥",
                "shift" => "⇧",
                _ => "⌘",
            })
            .collect();
        format!("{symbols}{name}")
    } else {
        let mut words: Vec<String> = ordered
            .iter()
            .map(|modifier| match *modifier {
                "ctrl" => "Ctrl".to_string(),
                "alt" => "Alt".to_string(),
                "shift" => "Shift".to_string(),
                _ => "Super".to_string(),
            })
            .collect();
        words.push(name);
        words.join("+")
    }
}

pub fn read_overrides() -> Result<Vec<(String, Option<String>)>, String> {
    let text = match std::fs::read_to_string(paths::keybindings_file()) {
        Ok(text) => text,
        Err(_) => return Ok(Vec::new()),
    };
    let map: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&text).map_err(|error| format!("keybindings.json: {error}"))?;
    Ok(map.into_iter().map(|(key, value)| (key, value.as_str().map(String::from))).collect())
}

fn rebound(map: &mut serde_json::Map<String, serde_json::Value>, name: &str, default: &str, key: Option<&str>) {
    map.retain(|bound, value| value.as_str() != Some(name) && !(bound == default && value.is_null()));
    if let Some(key) = key.filter(|key| *key != default) {
        map.insert(key.to_string(), serde_json::Value::String(name.to_string()));
        if !default.is_empty() {
            map.entry(default.to_string()).or_insert(serde_json::Value::Null);
        }
    }
}

pub fn rebind(name: &str, key: Option<&str>) {
    let Some(command) = find(name) else { return };
    let mut map = match std::fs::read_to_string(paths::keybindings_file()) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(map) => map,
            Err(_) => return,
        },
        Err(_) => serde_json::Map::new(),
    };
    rebound(&mut map, name, default_key(command), key);
    if let Ok(json) = serde_json::to_string_pretty(&map) {
        let _ = paths::write_atomic(&paths::keybindings_file(), format!("{json}\n").as_bytes());
    }
}

pub fn shifted_alias(key: &str) -> Option<String> {
    let (head, last) = match key.strip_suffix("--") {
        Some(head) => (head, "-"),
        None => key.rsplit_once('-')?,
    };
    let symbol = match last {
        "1" => "!",
        "2" => "@",
        "3" => "#",
        "4" => "$",
        "5" => "%",
        "6" => "^",
        "7" => "&",
        "8" => "*",
        "9" => "(",
        "0" => ")",
        "`" => "~",
        "-" => "_",
        "[" => "{",
        "]" => "}",
        "=" => "+",
        ";" => ":",
        "'" => "\"",
        "," => "<",
        "." => ">",
        "/" => "?",
        "\\" => "|",
        _ => return None,
    };
    let mut modifiers: Vec<&str> = head.split('-').collect();
    let before = modifiers.len();
    modifiers.retain(|modifier| *modifier != "shift");
    if modifiers.len() == before {
        return None;
    }
    modifiers.push(symbol);
    Some(modifiers.join("-"))
}

fn bindings_for(key: &str, action: fn() -> Box<dyn Action>, context: Option<&str>, cx: &App) -> Vec<KeyBinding> {
    let alias = shifted_alias(key);
    std::iter::once(key).chain(alias.as_deref()).filter_map(|key| binding(key, action(), context, cx)).collect()
}

pub fn binding(key: &str, action: Box<dyn Action>, context: Option<&str>, cx: &App) -> Option<KeyBinding> {
    let predicate = match context {
        Some(context) => Some(Rc::new(KeyBindingContextPredicate::parse(context).ok()?)),
        None => None,
    };
    KeyBinding::load(key, action, predicate, false, None, cx).ok()
}

pub fn apply(cx: &mut App, extra: Vec<KeyBinding>) {
    cx.clear_key_bindings();
    cx.bind_keys(extra);
    let mut keys = Keys::default();
    let mut bindings = Vec::new();
    for command in COMMANDS {
        let key = default_key(command);
        if !key.is_empty() {
            keys.by_name.insert(command.name, key.to_string());
            bindings.extend(bindings_for(key, command.action, command.context, cx));
        }
    }
    match read_overrides() {
        Ok(overrides) => {
            for (key, name) in overrides {
                match name.as_deref().and_then(find) {
                    Some(command) => {
                        keys.by_name.insert(command.name, key.clone());
                        bindings.extend(bindings_for(&key, command.action, command.context, cx));
                    }
                    None => {
                        keys.by_name.retain(|_, bound| *bound != key);
                        for context in [None, Some("Terminal"), Some("FileView")] {
                            bindings.extend(bindings_for(&key, || Box::new(NoAction), context, cx));
                        }
                    }
                }
            }
        }
        Err(error) => keys.error = Some(error),
    }
    cx.bind_keys(bindings);
    cx.set_global(keys);
}

const FILE_MENU: &[&str] = &[
    "new_workspace",
    "rename_workspace",
    "delete_workspace",
    "-",
    "new_shell",
    "new_agent",
    "new_tab_picker",
    "new_tab_in_folder",
    "new_tab_without_project",
    "move_out_of_project",
    "open_project",
    "quick_open",
    "-",
    "split_right",
    "split_down",
    "close_split",
    "toggle_terminal",
    "new_terminal",
    "-",
    "rename_tab",
    "save",
    "close",
    "close_project",
];

const EDIT_MENU: &[&str] = &[
    "undo",
    "redo",
    "-",
    "cut",
    "copy",
    "paste",
    "select_all",
    "-",
    "find",
    "find_next",
    "find_previous",
    "replace",
    "-",
    "find_in_files",
    "replace_in_files",
    "next_search_result",
    "previous_search_result",
    "-",
    "clear",
];

const VIEW_MENU: &[&str] = &[
    "command_palette",
    "-",
    "toggle_nucleus",
    "ask_nucleus",
    "new_nucleus_note",
    "toggle_chat",
    "add_to_chat",
    "copy_chat",
    "new_nucleus_conversation",
    "restart_nucleus",
    "choose_nucleus_agent",
    "-",
    "toggle_left_dock",
    "toggle_right_dock",
    "toggle_top_dock",
    "toggle_bottom_dock",
    "reset_layout",
    "filter_list",
    "configure_status_chips",
    "-",
    "show_projects",
    "show_agents",
    "show_history",
    "show_files",
    "find_in_files",
    "show_changes",
    "show_commits",
    "-",
    "focus_left",
    "focus_right",
    "focus_up",
    "focus_down",
    "-",
    "font_bigger",
    "font_smaller",
    "font_reset",
    "-",
    "toggle_full_screen",
];

const GO_MENU: &[&str] = &[
    "go_back",
    "go_forward",
    "-",
    "quick_open",
    "go_to_symbol",
    "go_to_line",
    "browse_folder",
    "-",
    "go_to_definition",
    "find_references",
    "-",
    "next_change",
    "previous_change",
];

const WINDOW_MENU: &[&str] = &[
    "minimize",
    "zoom",
    "-",
    "next_tab",
    "previous_tab",
    "-",
    "select_tab_1",
    "select_tab_2",
    "select_tab_3",
    "select_tab_4",
    "select_tab_5",
    "select_tab_6",
    "select_tab_7",
    "select_tab_8",
    "select_tab_9",
];

pub const WINDOW_MENUS: [&str; 5] = ["File", "Edit", "View", "Go", "Window"];

pub fn window_menu(index: usize) -> Vec<&'static str> {
    match index {
        0 => FILE_MENU.iter().chain(&["-", "open_settings", "about", "-", "quit"]).copied().collect(),
        1 => EDIT_MENU.to_vec(),
        2 => VIEW_MENU.to_vec(),
        3 => GO_MENU.to_vec(),
        _ => WINDOW_MENU.to_vec(),
    }
}

pub fn menus() -> Vec<Menu> {
    let items = |names: &[&str]| -> Vec<MenuItem> {
        names
            .iter()
            .map(|name| match find(name) {
                Some(command) => MenuItem::Action {
                    name: command.title.into(),
                    action: (command.action)(),
                    os_action: None,
                    checked: false,
                    disabled: false,
                },
                None => MenuItem::separator(),
            })
            .collect()
    };
    vec![
        Menu {
            name: "Nucli".into(),
            items: items(&["about", "-", "open_settings", "-"])
                .into_iter()
                .chain([MenuItem::os_submenu("Services", SystemMenuType::Services), MenuItem::separator()])
                .chain(items(&["hide", "hide_others", "show_all", "-", "quit"]))
                .collect(),
            disabled: false,
        },
        Menu { name: "File".into(), items: items(FILE_MENU), disabled: false },
        Menu { name: "Edit".into(), items: items(EDIT_MENU), disabled: false },
        Menu { name: "View".into(), items: items(VIEW_MENU), disabled: false },
        Menu { name: "Go".into(), items: items(GO_MENU), disabled: false },
        Menu { name: "Window".into(), items: items(WINDOW_MENU), disabled: false },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_menus_name_real_commands() {
        for index in 0..WINDOW_MENUS.len() {
            for name in window_menu(index) {
                assert!(name == "-" || find(name).is_some(), "{name}");
            }
        }
    }

    #[test]
    fn rebinds_keys() {
        let mut map = serde_json::Map::new();
        rebound(&mut map, "new_shell", "cmd-t", Some("cmd-j"));
        assert_eq!(map.get("cmd-j").and_then(|value| value.as_str()), Some("new_shell"));
        assert!(map.get("cmd-t").is_some_and(|value| value.is_null()));
        rebound(&mut map, "new_shell", "cmd-t", Some("cmd-y"));
        assert!(!map.contains_key("cmd-j"));
        map.insert("cmd-t".into(), serde_json::Value::String("other".into()));
        rebound(&mut map, "new_shell", "cmd-t", None);
        assert!(!map.contains_key("cmd-y"));
        assert_eq!(map.get("cmd-t").and_then(|value| value.as_str()), Some("other"));
        rebound(&mut map, "other", "", None);
        assert!(map.is_empty());
    }

    #[test]
    fn default_keys_do_not_conflict() {
        for key in [|command: &Command| command.mac, |command: &Command| command.other] {
            let mut seen = std::collections::HashSet::new();
            for command in COMMANDS.iter().filter(|command| !key(command).is_empty()) {
                assert!(seen.insert((key(command), command.context)), "{} {}", command.name, key(command));
            }
        }
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = COMMANDS.iter().map(|command| command.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), COMMANDS.len());
    }

    #[test]
    fn aliases_shifted_symbols() {
        assert_eq!(shifted_alias("ctrl-shift-2").as_deref(), Some("ctrl-@"));
        assert_eq!(shifted_alias("cmd-shift-]").as_deref(), Some("cmd-}"));
        assert_eq!(shifted_alias("ctrl-shift-`").as_deref(), Some("ctrl-~"));
        assert_eq!(shifted_alias("ctrl-shift--").as_deref(), Some("ctrl-_"));
        assert_eq!(shifted_alias("ctrl--"), None);
        assert_eq!(shifted_alias("ctrl-shift-t"), None);
        assert_eq!(shifted_alias("cmd-1"), None);
    }

    #[test]
    fn display_keys() {
        if cfg!(target_os = "macos") {
            assert_eq!(display("cmd-shift-t"), "⇧⌘T");
            assert_eq!(display("cmd--"), "⌘-");
        } else {
            assert_eq!(display("ctrl-shift-t"), "Ctrl+Shift+T");
            assert_eq!(display("ctrl--"), "Ctrl+-");
        }
    }
}
