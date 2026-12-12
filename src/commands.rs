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
        AttachNote,
        ShowIdea,
        AnswerIdeaQuestion,
        NucleusItemActions,
        NucleusAgentActions,
        MoveOutOfProject,
        OpenProject,
        CommandPalette,
        ShowCommands,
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
        CheckForUpdates,
        About,
        Quit,
    ]
);

pub struct Command {
    pub name: &'static str,
    pub title: &'static str,
    pub mac: &'static str,
    pub context: Option<&'static str>,
    pub action: fn() -> Box<dyn Action>,
}

macro_rules! command {
    ($name:literal, $title:literal, $action:ident, $mac:literal) => {
        Command { name: $name, title: $title, mac: $mac, context: None, action: || Box::new($action) }
    };
    ($name:literal, $title:literal, $action:ident, $mac:literal, $context:literal) => {
        Command { name: $name, title: $title, mac: $mac, context: Some($context), action: || Box::new($action) }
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
    command!("new_workspace", "New Workspace", NewWorkspace, "cmd-n"),
    command!("rename_workspace", "Rename Workspace", RenameWorkspace, ""),
    command!("delete_workspace", "Delete Workspace", DeleteWorkspace, ""),
    command!("new_shell", "New Shell", NewShell, "cmd-t"),
    command!("new_agent", "New Agent", NewAgent, "cmd-shift-t"),
    command!("new_shell_picker", "New Shell…", NewShellPicker, ""),
    command!("new_agent_picker", "New Agent…", NewAgentPicker, ""),
    command!("new_tab_picker", "New Tab…", NewTabPicker, ""),
    command!("new_tab_in_folder", "New Tab in Folder…", NewTabInFolder, "cmd-alt-shift-t"),
    command!("new_tab_without_project", "New Tab Without Project…", NewTabWithoutProject, ""),
    command!("toggle_nucleus", "Go to Nucleus Chat", ToggleNucleus, "cmd-j"),
    command!("toggle_chat", "Chat or Terminal", ToggleChat, "cmd-e"),
    command!("add_to_chat", "Add File or Selection to Chat", AddToChat, "cmd-l"),
    command!("copy_chat", "Copy Conversation as Markdown", CopyChat, ""),
    command!("restart_nucleus", "Nucleus: Restart", RestartNucleus, ""),
    command!("new_nucleus_conversation", "Nucleus: New Conversation", NewNucleusConversation, ""),
    command!("choose_nucleus_agent", "Nucleus: Choose Agent…", ChooseNucleusAgent, ""),
    command!("ask_nucleus", "Nucleus: Ask…", AskNucleus, "cmd-shift-j"),
    command!("new_nucleus_note", "Nucleus: New Note…", NewNucleusNote, ""),
    command!("attach_note", "Nucleus: Attach Note…", AttachNote, ""),
    command!("show_idea", "Nucleus: Show Idea…", ShowIdea, ""),
    command!("answer_idea_question", "Nucleus: Answer Question…", AnswerIdeaQuestion, "cmd-alt-j"),
    command!("nucleus_item_actions", "Nucleus: Item Actions…", NucleusItemActions, ""),
    command!("nucleus_agent_actions", "Nucleus: Agent Actions…", NucleusAgentActions, ""),
    command!("move_out_of_project", "Move Out of Project", MoveOutOfProject, ""),
    command!("open_project", "Open Project…", OpenProject, "cmd-o"),
    command!("command_palette", "Command Palette", CommandPalette, "cmd-p"),
    command!("show_commands", "Show All Commands", ShowCommands, "cmd-shift-p"),
    command!("close", "Close", Close, "cmd-w"),
    command!("close_project", "Close Project", CloseProject, "cmd-shift-w"),
    command!("rename_tab", "Rename Tab", RenameTab, ""),
    command!("split_right", "Split Right", SplitRight, "cmd-d"),
    command!("split_down", "Split Down", SplitDown, "cmd-shift-d"),
    command!("close_split", "Close Split", CloseSplit, "cmd-alt-w"),
    command!("focus_left", "Focus Left Split", FocusLeft, "cmd-alt-left"),
    command!("focus_right", "Focus Right Split", FocusRight, "cmd-alt-right"),
    command!("focus_up", "Focus Upper Split", FocusUp, "cmd-alt-up"),
    command!("focus_down", "Focus Lower Split", FocusDown, "cmd-alt-down"),
    command!("toggle_terminal", "Toggle Terminal Panel", ToggleTerminal, "ctrl-`"),
    command!("new_terminal", "New Terminal", NewTerminal, "ctrl-shift-`"),
    command!("tab_switcher", "Tab Switcher", TabSwitcher, "ctrl-tab"),
    command!("tab_switcher_back", "Tab Switcher Back", TabSwitcherBack, "ctrl-shift-tab"),
    command!("next_tab", "Next Tab", NextTab, "cmd-shift-]"),
    command!("previous_tab", "Previous Tab", PreviousTab, "cmd-shift-["),
    command!("toggle_left_dock", "Collapse or Expand Left Dock", ToggleLeftDock, ""),
    command!("toggle_right_dock", "Collapse or Expand Right Dock", ToggleRightDock, ""),
    command!("toggle_top_dock", "Collapse or Expand Top Dock", ToggleTopDock, ""),
    command!("toggle_bottom_dock", "Collapse or Expand Bottom Dock", ToggleBottomDock, ""),
    command!("reset_layout", "Reset Panel Layout", ResetLayout, ""),
    command!("filter_list", "Filter List", FilterList, "cmd-alt-f"),
    command!("show_projects", "Show Projects", ShowProjects, ""),
    command!("show_agents", "Show Agents", ShowAgents, ""),
    command!("show_history", "Show Conversation History", ShowHistory, ""),
    command!("toggle_uplink", "Turn Uplink On or Off", ToggleUplink, ""),
    command!("pair_device", "Uplink: Connect a Device…", PairDevice, ""),
    command!("show_files", "Show Files", ShowFiles, ""),
    command!("show_changes", "Show Changes", ShowChanges, ""),
    command!("show_commits", "Show Commit History", ShowCommits, ""),
    command!("find_in_files", "Find in Files", FindInFiles, "cmd-shift-f"),
    command!("replace_in_files", "Replace in Files", ReplaceInFiles, "cmd-shift-h"),
    command!("next_search_result", "Next Search Result", NextSearchResult, "f4", "FileView || SearchView"),
    command!(
        "previous_search_result",
        "Previous Search Result",
        PreviousSearchResult,
        "shift-f4",
        "FileView || SearchView"
    ),
    command!("toggle_full_screen", "Toggle Full Screen", ToggleFullScreen, "ctrl-cmd-f"),
    command!("font_bigger", "Bigger Font", FontBigger, "cmd-="),
    command!("font_smaller", "Smaller Font", FontSmaller, "cmd--"),
    command!("font_reset", "Reset Font Size", FontReset, "cmd-0"),
    command!("clear", "Clear Terminal", Clear, "cmd-k", "Terminal"),
    command!("find", "Find", Find, "cmd-f"),
    command!("find_next", "Find Next", FindNext, "cmd-g"),
    command!("find_previous", "Find Previous", FindPrevious, "cmd-shift-g"),
    command!("replace", "Replace", Replace, "cmd-r", "FileView"),
    command!("undo", "Undo", Undo, "cmd-z", "FileView"),
    command!("redo", "Redo", Redo, "cmd-shift-z", "FileView"),
    command!("cut", "Cut", Cut, "cmd-x", "FileView"),
    command!("copy", "Copy", Copy, "cmd-c", "Terminal"),
    command!("paste", "Paste", Paste, "cmd-v", "Terminal"),
    command!("select_all", "Select All", SelectAll, "cmd-a", "Terminal"),
    command!("save", "Save File", Save, "cmd-s", "FileView"),
    command!("next_change", "Next Change", NextChange, "f7", "FileView"),
    command!("previous_change", "Previous Change", PreviousChange, "shift-f7", "FileView"),
    command!("go_to_definition", "Go to Definition", GoToDefinition, "f12", "FileView"),
    command!("find_references", "Find References", FindReferences, "shift-f12", "FileView"),
    command!("go_to_symbol", "Go to Symbol in File…", GoToSymbol, "cmd-shift-o"),
    command!("go_to_line", "Go to Line…", GoToLine, "ctrl-g", "FileView"),
    command!("browse_folder", "Browse Folder of File…", BrowseFolder, "cmd-shift-.", "FileView"),
    command!("go_back", "Go Back", GoBack, "ctrl--", "FileView"),
    command!("go_forward", "Go Forward", GoForward, "ctrl-shift--", "FileView"),
    command!("hide_file_view", "Hide File View", HideFileView, "escape", "FileView"),
    command!("open_settings", "Settings…", OpenSettings, "cmd-,"),
    command!("open_settings_file", "Open Settings File", OpenSettingsFile, ""),
    command!("open_keybindings", "Open Keybindings", OpenKeybindings, ""),
    command!("open_keybindings_file", "Open Keybindings File", OpenKeybindingsFile, ""),
    command!("select_theme", "Select Theme", SelectTheme, ""),
    command!("import_theme", "Import Theme…", ImportTheme, ""),
    command!("open_themes_folder", "Open Themes Folder", OpenThemesFolder, ""),
    command!("select_language", "Select Language", SelectLanguage, ""),
    command!("detect_agents", "Detect Agents", DetectAgents, ""),
    command!("detect_shells", "Detect Shells", DetectShells, ""),
    command!("toggle_notifications", "Toggle Notifications", ToggleNotifications, ""),
    command!("toggle_keep_awake", "Turn Keep Awake On or Off", ToggleKeepAwake, ""),
    command!("configure_status_chips", "Status Chips…", ConfigureStatusChips, ""),
    command!("minimize", "Minimize", Minimize, "cmd-m"),
    command!("zoom", "Zoom", Zoom, ""),
    command!("hide", "Hide Nucli", Hide, "cmd-h"),
    command!("hide_others", "Hide Others", HideOthers, "cmd-alt-h"),
    command!("show_all", "Show All", ShowAll, ""),
    command!("check_for_updates", "Check for Updates…", CheckForUpdates, ""),
    command!("about", "About Nucli", About, ""),
    command!("quit", "Quit", Quit, "cmd-q"),
];

const ALIASES: &[(&str, &str)] = &[("quick_open", "command_palette")];

pub fn find(name: &str) -> Option<&'static Command> {
    let name = ALIASES.iter().find(|(alias, _)| *alias == name).map_or(name, |(_, command)| *command);
    COMMANDS.iter().find(|command| command.name == name)
}

const KEYWORDS: &[(&str, &str)] = &[
    ("toggle_chat", "view transcript tty"),
    ("toggle_nucleus", "mode orchestrator"),
    ("add_to_chat", "mention attach reference context send"),
    ("copy_chat", "export markdown"),
    ("ask_nucleus", "prompt message"),
    ("new_nucleus_note", "sticky"),
    ("attach_note", "quote note reference"),
    ("nucleus_item_actions", "plan step move remove start agent"),
    ("nucleus_agent_actions", "task message close land branch idea"),
    ("move_out_of_project", "detach"),
    ("toggle_terminal", "panel console bottom"),
    ("new_terminal", "panel"),
    ("tab_switcher", "recent mru"),
    ("filter_list", "search"),
    ("toggle_full_screen", "fullscreen maximize"),
    ("clear", "scrollback"),
    ("go_to_symbol", "outline"),
    ("go_to_line", "jump"),
    ("browse_folder", "breadcrumb"),
    ("next_change", "hunk diff"),
    ("previous_change", "hunk diff"),
    ("open_settings", "preferences"),
    ("toggle_keep_awake", "caffeinate sleep coffee"),
    ("pair_device", "qr pair"),
    ("configure_status_chips", "statusbar status bar"),
    ("about", "version info"),
    ("check_for_updates", "upgrade release version new install"),
    ("select_language", "syntax highlighting grammar mode"),
    ("import_theme", "load"),
    ("reset_layout", "default panels"),
    ("show_commits", "log"),
    ("new_tab_in_folder", "directory cwd"),
    ("new_tab_without_project", "home scratch"),
    ("restart_nucleus", "resume"),
    ("choose_nucleus_agent", "profile"),
    ("show_projects", "sidebar"),
    ("show_agents", "sidebar running"),
];

const SYNONYMS: &[(&str, &str)] = &[
    ("close", "kill exit quit end dismiss remove"),
    ("new", "create add open spawn start launch"),
    ("delete", "remove trash erase"),
    ("rename", "name retitle label"),
    ("terminal", "shell console tty cli"),
    ("shell", "terminal console tty"),
    ("agent", "ai assistant bot claude codex llm"),
    ("tab", "session"),
    ("workspace", "window"),
    ("project", "folder repo repository directory"),
    ("folder", "directory dir"),
    ("settings", "preferences prefs options config configuration"),
    ("keybindings", "shortcuts hotkeys keys keymap bindings"),
    ("find", "search grep look"),
    ("replace", "substitute"),
    ("toggle", "switch flip"),
    ("show", "open view reveal display"),
    ("split", "pane divide"),
    ("font", "text size"),
    ("bigger", "zoom increase larger"),
    ("smaller", "zoom decrease shrink"),
    ("theme", "color colour scheme appearance"),
    ("chat", "conversation transcript messages"),
    ("conversation", "chat transcript session"),
    ("history", "log past"),
    ("changes", "diff modified git status"),
    ("commit", "git log"),
    ("copy", "clipboard"),
    ("paste", "clipboard insert"),
    ("undo", "revert"),
    ("go", "jump navigate"),
    ("definition", "declaration implementation"),
    ("references", "usages callers"),
    ("symbol", "outline function"),
    ("notifications", "alerts notify"),
    ("quit", "exit"),
    ("minimize", "hide"),
    ("dock", "sidebar panel"),
    ("restart", "reload reset"),
    ("clear", "cls wipe"),
    ("detect", "scan discover"),
    ("save", "write"),
    ("nucleus", "orchestrator lead"),
    ("uplink", "remote phone mobile"),
    ("device", "phone mobile"),
];

pub fn keywords(command: &Command) -> Vec<&'static str> {
    let mut words: Vec<&'static str> =
        KEYWORDS.iter().filter(|(name, _)| *name == command.name).flat_map(|(_, words)| words.split(' ')).collect();
    for word in command.title.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase) {
        words.extend(SYNONYMS.iter().filter(|(known, _)| *known == word).flat_map(|(_, synonyms)| synonyms.split(' ')));
    }
    words.sort_unstable();
    words.dedup();
    words
}

const OTHER_KEYS: &[(&str, &str)] = &[
    ("toggle_full_screen", "f11"),
    ("find_next", "f3"),
    ("find_previous", "shift-f3"),
    ("go_back", "alt-left"),
    ("go_forward", "alt-right"),
    ("copy", "ctrl-shift-c"),
    ("paste", "ctrl-shift-v"),
    ("select_all", "ctrl-shift-a"),
    ("clear", "ctrl-shift-k"),
    ("minimize", ""),
    ("hide", ""),
    ("hide_others", ""),
];

const TERMINAL_KEYS: &[&str] = &["ctrl-d", "ctrl-e", "ctrl-l", "ctrl-o", "ctrl-w"];

const SHOWN_TERMINAL: &str = "Terminal && !Chat";

const TERMINAL_FALLBACKS: &[(&str, &str)] =
    &[("toggle_chat", "ctrl-shift-e"), ("add_to_chat", "ctrl-shift-l"), ("close", "ctrl-f4")];

fn platform_key(command: &Command, mac: bool) -> String {
    if mac {
        return command.mac.to_string();
    }
    match OTHER_KEYS.iter().find(|(name, _)| *name == command.name) {
        Some((_, key)) => key.to_string(),
        None => command.mac.replace("cmd", "ctrl"),
    }
}

pub fn default_key(command: &Command) -> String {
    platform_key(command, cfg!(target_os = "macos"))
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
    map.retain(|bound, value| {
        value.as_str().map(|value| find(value).map_or(value, |command| command.name)) != Some(name)
            && !(bound == default && value.is_null())
    });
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
    rebound(&mut map, name, &default_key(command), key);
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

struct Bound {
    key: String,
    command: Option<&'static Command>,
    context: Option<&'static str>,
}

fn layout(mac: bool, overrides: &[(String, Option<String>)], keys: &mut HashMap<&'static str, String>) -> Vec<Bound> {
    let mut bound = Vec::new();
    for command in COMMANDS {
        let key = platform_key(command, mac);
        if !key.is_empty() {
            keys.insert(command.name, key.clone());
            bound.push(Bound { key, command: Some(command), context: command.context });
        }
    }
    if !mac {
        for key in TERMINAL_KEYS {
            bound.push(Bound { key: key.to_string(), command: None, context: Some(SHOWN_TERMINAL) });
        }
        for (name, key) in TERMINAL_FALLBACKS {
            bound.push(Bound { key: key.to_string(), command: find(name), context: Some(SHOWN_TERMINAL) });
        }
    }
    for (key, name) in overrides {
        match name.as_deref().and_then(find) {
            Some(command) => {
                keys.insert(command.name, key.clone());
                bound.push(Bound { key: key.clone(), command: Some(command), context: command.context });
            }
            None => {
                keys.retain(|_, bound| bound != key);
                for context in [None, Some("Terminal"), Some("FileView")] {
                    bound.push(Bound { key: key.clone(), command: None, context });
                }
            }
        }
    }
    bound
}

pub fn apply(cx: &mut App, extra: Vec<KeyBinding>) {
    cx.clear_key_bindings();
    cx.bind_keys(extra);
    let mut keys = Keys::default();
    let overrides = read_overrides().unwrap_or_else(|error| {
        keys.error = Some(error);
        Vec::new()
    });
    let mut bindings = Vec::new();
    for bound in layout(cfg!(target_os = "macos"), &overrides, &mut keys.by_name) {
        let action: fn() -> Box<dyn Action> = match bound.command {
            Some(command) => command.action,
            None => || Box::new(NoAction),
        };
        bindings.extend(bindings_for(&bound.key, action, bound.context, cx));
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
    "show_commands",
    "-",
    "toggle_nucleus",
    "ask_nucleus",
    "new_nucleus_note",
    "attach_note",
    "nucleus_item_actions",
    "nucleus_agent_actions",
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
    "command_palette",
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

const WINDOW_MENU: &[&str] = &["minimize", "zoom", "-", "next_tab", "previous_tab"];

pub const WINDOW_MENUS: [&str; 5] = ["File", "Edit", "View", "Go", "Window"];

pub fn window_menu(index: usize) -> Vec<&'static str> {
    match index {
        0 => FILE_MENU
            .iter()
            .chain(&["-", "open_settings", "about", "check_for_updates", "-", "quit"])
            .copied()
            .collect(),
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
            items: items(&["about", "check_for_updates", "-", "open_settings", "-"])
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
        for mac in [true, false] {
            let keyed: Vec<(String, &Command)> = COMMANDS
                .iter()
                .map(|command| (platform_key(command, mac), command))
                .filter(|(key, _)| !key.is_empty())
                .collect();
            let mut seen = std::collections::HashSet::new();
            for (key, command) in &keyed {
                assert!(seen.insert((key.clone(), command.context)), "{} {key}", command.name);
                if command.context.is_some() {
                    assert!(!keyed.iter().any(|(other, global)| other == key && global.context.is_none()), "{key}");
                }
            }
        }
    }

    #[test]
    fn other_keys_follow_mac_keys() {
        for command in COMMANDS {
            let translated = command.mac.replace("cmd", "ctrl");
            match OTHER_KEYS.iter().find(|(name, _)| *name == command.name) {
                Some((_, key)) => assert_ne!(*key, translated, "{}", command.name),
                None => assert_eq!(platform_key(command, false), translated, "{}", command.name),
            }
        }
        for (name, _) in OTHER_KEYS.iter().chain(TERMINAL_FALLBACKS) {
            assert!(find(name).is_some(), "{name}");
        }
        assert_eq!(platform_key(find("new_shell").unwrap(), false), "ctrl-t");
        assert_eq!(platform_key(find("command_palette").unwrap(), false), "ctrl-p");
        assert_eq!(platform_key(find("show_commands").unwrap(), false), "ctrl-shift-p");
        assert_eq!(platform_key(find("new_tab_in_folder").unwrap(), false), "ctrl-alt-shift-t");
        assert_eq!(platform_key(find("toggle_terminal").unwrap(), false), "ctrl-`");
    }

    #[derive(Clone, PartialEq, gpui::Action)]
    #[action(namespace = test, no_json, no_register)]
    struct Marker(&'static str);

    fn resolve(overrides: &[(String, Option<String>)], contexts: &[&str], key: &str) -> Option<&'static str> {
        let bindings = layout(false, overrides, &mut HashMap::new())
            .into_iter()
            .map(|bound| {
                let key: &'static str = bound.key.leak();
                match bound.command {
                    Some(command) => KeyBinding::new(key, Marker(command.name), bound.context),
                    None => KeyBinding::new(key, NoAction, bound.context),
                }
            })
            .collect();
        let keymap = gpui::Keymap::new(bindings);
        let stack: Vec<gpui::KeyContext> =
            contexts.iter().map(|context| gpui::KeyContext::parse(context).unwrap()).collect();
        let keystroke = gpui::Keystroke::parse(key.to_string().leak()).unwrap();
        let (found, _) = keymap.bindings_for_input(&[keystroke], &stack);
        found.first().map(|binding| binding.action().as_any().downcast_ref::<Marker>().unwrap().0)
    }

    #[test]
    fn terminal_panel_shortcut_reaches_the_workspace_from_its_views() {
        for contexts in [
            &["Workspace"][..],
            &["Workspace", "Terminal"],
            &["Workspace", "FileView"],
            &["Workspace", "Chat", "TextInput"],
        ] {
            assert_eq!(resolve(&[], contexts, "ctrl-`"), Some("toggle_terminal"));
        }
    }

    #[test]
    fn terminal_keeps_shell_keys() {
        let terminal = ["Workspace", "Terminal"];
        for key in TERMINAL_KEYS.iter().chain(&["ctrl-a", "ctrl-b", "ctrl-c", "ctrl-g", "ctrl-k", "ctrl-r", "ctrl-u"]) {
            assert_eq!(resolve(&[], &terminal, key), None, "{key}");
        }
        for key in TERMINAL_KEYS {
            assert!(resolve(&[], &["Workspace"], key).is_some(), "{key}");
        }
        for (name, key) in TERMINAL_FALLBACKS {
            assert_eq!(resolve(&[], &terminal, key), Some(*name));
        }
        assert_eq!(resolve(&[], &terminal, "ctrl-t"), Some("new_shell"));
        assert_eq!(resolve(&[], &terminal, "ctrl-p"), Some("command_palette"));
        assert_eq!(resolve(&[], &terminal, "ctrl-shift-p"), Some("show_commands"));
        assert_eq!(resolve(&[], &terminal, "ctrl-shift-c"), Some("copy"));
        assert_eq!(resolve(&[], &terminal, "ctrl-shift-a"), Some("select_all"));
        assert_eq!(resolve(&[], &terminal, "f3"), Some("find_next"));
        let file = ["Workspace", "FileView"];
        assert_eq!(resolve(&[], &file, "ctrl-w"), Some("close"));
        assert_eq!(resolve(&[], &file, "ctrl-d"), Some("split_right"));
        assert_eq!(resolve(&[], &file, "ctrl-g"), Some("go_to_line"));
        assert_eq!(resolve(&[], &file, "ctrl-e"), Some("toggle_chat"));
        assert_eq!(resolve(&[], &["Workspace", "Terminal", "TextInput"], "ctrl-e"), Some("toggle_chat"));
        for key in TERMINAL_KEYS {
            assert!(resolve(&[], &["Workspace", "Chat", "Terminal"], key).is_some(), "{key}");
            assert!(resolve(&[], &["Workspace", "Chat", "TextInput"], key).is_some(), "{key}");
        }
        let taken = [("ctrl-e".to_string(), Some("new_shell".to_string()))];
        assert_eq!(resolve(&taken, &terminal, "ctrl-e"), Some("new_shell"));
    }

    #[test]
    fn quick_open_opens_the_palette() {
        assert_eq!(find("quick_open").map(|command| command.name), Some("command_palette"));
        let old = [("ctrl-o".to_string(), Some("quick_open".to_string()))];
        assert_eq!(resolve(&old, &["Workspace"], "ctrl-o"), Some("command_palette"));
        let mut map = serde_json::Map::new();
        map.insert("cmd-o".into(), serde_json::Value::String("quick_open".into()));
        rebound(&mut map, "command_palette", "cmd-p", Some("cmd-k"));
        assert!(!map.contains_key("cmd-o"));
        assert_eq!(map.get("cmd-k").and_then(|value| value.as_str()), Some("command_palette"));
    }

    #[test]
    fn keywords_name_real_commands() {
        for (name, _) in KEYWORDS {
            assert!(find(name).is_some(), "{name}");
        }
        assert!(keywords(find("close").unwrap()).contains(&"kill"));
        assert!(keywords(find("close_project").unwrap()).contains(&"repo"));
        assert!(keywords(find("toggle_chat").unwrap()).contains(&"transcript"));
        assert!(keywords(find("open_settings").unwrap()).contains(&"preferences"));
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
