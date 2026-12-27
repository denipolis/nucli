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
        MarkUp,
        CopyChat,
        RestartNucleus,
        NewNucleusConversation,
        PreviousNucleusConversation,
        ChooseNucleusAgent,
        NucleusMemory,
        AskNucleus,
        NewNucleusNote,
        AttachNote,
        ShowIdea,
        AnswerIdeaQuestion,
        NucleusItemActions,
        NucleusAgentActions,
        MoveOutOfProject,
        OpenProject,
        OpenProjectElsewhere,
        CommandPalette,
        ShowCommands,
        Close,
        CloseProject,
        ProjectSettings,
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
        ToggleFormatted,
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
    command!("mark_up", "Mark Up Attached Picture or Video", MarkUp, "cmd-shift-m"),
    command!("copy_chat", "Copy Conversation as Markdown", CopyChat, ""),
    command!("restart_nucleus", "Nucleus: Restart", RestartNucleus, ""),
    command!("new_nucleus_conversation", "Nucleus: New Conversation", NewNucleusConversation, ""),
    command!("previous_nucleus_conversation", "Nucleus: Previous Conversation", PreviousNucleusConversation, ""),
    command!("choose_nucleus_agent", "Nucleus: Choose Agent…", ChooseNucleusAgent, ""),
    command!("nucleus_memory", "Nucleus: Memory", NucleusMemory, ""),
    command!("ask_nucleus", "Nucleus: Ask…", AskNucleus, "cmd-shift-j"),
    command!("new_nucleus_note", "Nucleus: New Note…", NewNucleusNote, ""),
    command!("attach_note", "Nucleus: Attach Note…", AttachNote, ""),
    command!("show_idea", "Nucleus: Show Idea…", ShowIdea, ""),
    command!("answer_idea_question", "Nucleus: Answer Question…", AnswerIdeaQuestion, "cmd-alt-j"),
    command!("nucleus_item_actions", "Nucleus: Item Actions…", NucleusItemActions, ""),
    command!("nucleus_agent_actions", "Nucleus: Agent Actions…", NucleusAgentActions, ""),
    command!("move_out_of_project", "Move Out of Project", MoveOutOfProject, ""),
    command!("open_project", "Open Project…", OpenProject, "cmd-o"),
    command!("open_project_elsewhere", "Open Project on Another Computer…", OpenProjectElsewhere, ""),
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
    command!("toggle_formatted", "Show Markdown Formatted or as Source", ToggleFormatted, "cmd-shift-v", "FileView"),
    command!("go_to_symbol", "Go to Symbol in File…", GoToSymbol, "cmd-shift-o"),
    command!("go_to_line", "Go to Line…", GoToLine, "ctrl-g", "FileView"),
    command!("browse_folder", "Browse Folder of File…", BrowseFolder, "cmd-shift-.", "FileView"),
    command!("go_back", "Go Back", GoBack, "ctrl--", "FileView"),
    command!("go_forward", "Go Forward", GoForward, "ctrl-shift--", "FileView"),
    command!("hide_file_view", "Hide File View", HideFileView, "escape", "FileView"),
    command!("open_settings", "Settings…", OpenSettings, "cmd-,"),
    command!("project_settings", "Project Settings…", ProjectSettings, ""),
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

pub const GROUPS: &[(&str, &[&str])] = &[
    (
        "Tabs",
        &[
            "new_shell",
            "new_agent",
            "new_shell_picker",
            "new_agent_picker",
            "new_tab_picker",
            "new_tab_in_folder",
            "new_tab_without_project",
            "close",
            "rename_tab",
            "next_tab",
            "previous_tab",
            "tab_switcher",
            "tab_switcher_back",
            "move_out_of_project",
        ],
    ),
    ("Splits", &["split_right", "split_down", "close_split", "focus_left", "focus_right", "focus_up", "focus_down"]),
    (
        "Projects and workspaces",
        &[
            "open_project",
            "open_project_elsewhere",
            "project_settings",
            "close_project",
            "new_workspace",
            "rename_workspace",
            "delete_workspace",
        ],
    ),
    (
        "Panels",
        &[
            "toggle_terminal",
            "new_terminal",
            "show_projects",
            "show_agents",
            "show_history",
            "show_files",
            "show_changes",
            "show_commits",
            "filter_list",
            "toggle_left_dock",
            "toggle_right_dock",
            "toggle_top_dock",
            "toggle_bottom_dock",
            "reset_layout",
        ],
    ),
    (
        "Chat and Nucleus",
        &[
            "toggle_chat",
            "add_to_chat",
            "mark_up",
            "copy_chat",
            "toggle_nucleus",
            "ask_nucleus",
            "answer_idea_question",
            "show_idea",
            "new_nucleus_note",
            "attach_note",
            "nucleus_item_actions",
            "nucleus_agent_actions",
            "new_nucleus_conversation",
            "previous_nucleus_conversation",
            "restart_nucleus",
            "choose_nucleus_agent",
            "nucleus_memory",
        ],
    ),
    (
        "Search",
        &[
            "command_palette",
            "show_commands",
            "find",
            "find_next",
            "find_previous",
            "find_in_files",
            "replace_in_files",
            "next_search_result",
            "previous_search_result",
        ],
    ),
    (
        "File view",
        &[
            "save",
            "undo",
            "redo",
            "cut",
            "replace",
            "go_to_line",
            "go_to_symbol",
            "go_to_definition",
            "find_references",
            "toggle_formatted",
            "go_back",
            "go_forward",
            "next_change",
            "previous_change",
            "browse_folder",
            "select_language",
            "hide_file_view",
        ],
    ),
    ("Terminal", &["copy", "paste", "select_all", "clear"]),
    (
        "Window and look",
        &[
            "font_bigger",
            "font_smaller",
            "font_reset",
            "select_theme",
            "import_theme",
            "open_themes_folder",
            "configure_status_chips",
            "toggle_full_screen",
            "minimize",
            "zoom",
            "hide",
            "hide_others",
            "show_all",
        ],
    ),
    (
        "Nucli",
        &[
            "open_settings",
            "open_settings_file",
            "open_keybindings",
            "open_keybindings_file",
            "detect_agents",
            "detect_shells",
            "toggle_notifications",
            "toggle_keep_awake",
            "toggle_uplink",
            "pair_device",
            "check_for_updates",
            "about",
            "quit",
        ],
    ),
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
    ("mark_up", "edit draw annotate image screenshot crop hide blur cut trim"),
    ("copy_chat", "export markdown"),
    ("toggle_formatted", "preview render md rendered view"),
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
    ("project_settings", "worktree setup copy files environment"),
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
    ("nucleus_memory", "memories remembers knows facts learned decisions"),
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
    ("toggle_formatted", "ctrl-alt-v"),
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

#[derive(Clone, Debug, PartialEq)]
pub struct Clash {
    pub key: String,
    pub names: [&'static str; 2],
    pub winner: Option<&'static str>,
}

impl Clash {
    pub fn other(&self, name: &str) -> Option<&'static Command> {
        let [first, second] = self.names;
        match name {
            _ if name == first => find(second),
            _ if name == second => find(first),
            _ => None,
        }
    }
}

type Bindings = HashMap<&'static str, Vec<String>>;

#[derive(Default)]
pub struct Keys {
    pub by_name: Bindings,
    pub clashes: Vec<Clash>,
    pub unknown: Vec<String>,
    pub error: Option<String>,
}

impl Global for Keys {}

impl Keys {
    pub fn of(&self, name: &str) -> &[String] {
        self.by_name.get(name).map(Vec::as_slice).unwrap_or_default()
    }
}

pub fn key_for(name: &str, cx: &App) -> String {
    cx.try_global::<Keys>().and_then(|keys| keys.of(name).last()).map(|key| display(key)).unwrap_or_default()
}

fn split_key(key: &str) -> (&str, &str) {
    match key.strip_suffix('-') {
        Some(head) => (head.strip_suffix('-').unwrap_or(head), "-"),
        None => key.rsplit_once('-').unwrap_or(("", key)),
    }
}

pub fn canonical(key: &str) -> String {
    key.split_whitespace().map(canonical_stroke).collect::<Vec<_>>().join(" ")
}

fn canonical_stroke(key: &str) -> String {
    let (head, last) = split_key(key);
    let command = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    let mut held: Vec<String> = head
        .split('-')
        .filter(|part| !part.is_empty())
        .map(|part| match part.to_lowercase().as_str() {
            "super" | "win" => "cmd".into(),
            "secondary" => command.into(),
            other => other.to_string(),
        })
        .collect();
    let plain = SHIFTED.iter().find(|(_, shifted)| *shifted == last && !held.is_empty()).map(|(plain, _)| *plain);
    if plain.is_some() || last.len() == 1 && last.as_bytes()[0].is_ascii_uppercase() {
        held.push("shift".into());
    }
    let last = plain.map_or_else(|| last.to_lowercase(), String::from);
    ["fn", "ctrl", "cmd", "alt", "shift"]
        .into_iter()
        .filter(|known| held.iter().any(|part| part == known))
        .chain([last.as_str()])
        .collect::<Vec<_>>()
        .join("-")
}

pub fn can_bind(key: &str) -> bool {
    let key = canonical(key);
    let (held, last) = split_key(&key);
    let function = last.strip_prefix('f').is_some_and(|number| number.parse::<u8>().is_ok());
    function || held.split('-').any(|part| matches!(part, "ctrl" | "cmd" | "alt"))
}

pub fn display(key: &str) -> String {
    key.split_whitespace().map(display_stroke).collect::<Vec<_>>().join(" ")
}

fn display_stroke(key: &str) -> String {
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

type Map = serde_json::Map<String, serde_json::Value>;

fn owner(value: &serde_json::Value) -> Option<&str> {
    value.as_str().map(|name| find(name).map_or(name, |command| command.name))
}

fn freed(bound: &str) -> Option<&str> {
    bound.strip_prefix('-').filter(|key| !key.is_empty())
}

fn drop_key(map: &mut Map, command: &Command, default: &str, key: &str) {
    let key = canonical(key);
    map.retain(|bound, value| canonical(bound) != key || owner(value) != Some(command.name));
    if key == canonical(default) {
        let taken = map.iter().find(|(bound, _)| canonical(bound) == key).map(|(_, value)| value.is_null());
        match taken {
            None => _ = map.insert(default.into(), serde_json::Value::Null),
            Some(true) => {}
            Some(false) => _ = map.insert(format!("-{default}"), command.name.into()),
        }
    }
}

fn give_key(map: &mut Map, command: &Command, default: fn(&Command) -> String, key: &str) -> Option<&'static Command> {
    let key = canonical(key);
    let held = map.iter().find(|(bound, _)| canonical(bound) == key).map(|(_, value)| value.clone());
    map.retain(|bound, value| {
        let marker = freed(bound).is_some_and(|bound| canonical(bound) == key) && owner(value) == Some(command.name);
        canonical(bound) != key && !marker
    });
    if held.as_ref().is_some_and(serde_json::Value::is_null) {
        for other in COMMANDS.iter().filter(|other| other.name != command.name && canonical(&default(other)) == key) {
            map.insert(format!("-{key}"), other.name.into());
        }
    }
    if key != canonical(&default(command)) {
        map.insert(key, command.name.into());
    }
    held.as_ref().and_then(owner).and_then(find).filter(|other| other.name != command.name)
}

fn reset_keys(map: &mut Map, command: &Command, default: &str) {
    let default = canonical(default);
    map.retain(|bound, value| {
        owner(value) != Some(command.name) && !(value.is_null() && !default.is_empty() && canonical(bound) == default)
    });
}

pub enum Change<'a> {
    Give(&'a str),
    Replace(&'a str, &'a str),
    Drop(&'a str),
    Only(&'a str),
    Reset,
}

fn change(map: &mut Map, command: &'static Command, change: Change, held: &Bindings) -> Option<&'static Command> {
    let default = default_key(command);
    match change {
        Change::Give(key) => return give_key(map, command, default_key, key),
        Change::Replace(old, new) if canonical(old) != canonical(new) => {
            drop_key(map, command, &default, old);
            return give_key(map, command, default_key, new);
        }
        Change::Replace(..) => {}
        Change::Drop(key) => drop_key(map, command, &default, key),
        Change::Only(key) => {
            for other in COMMANDS.iter().filter(|other| other.name != command.name) {
                let same = |own: &String| canonical(own) == canonical(key);
                if overlap(command.context, other.context)
                    && held.get(other.name).is_some_and(|keys| keys.iter().any(same))
                {
                    drop_key(map, other, &default_key(other), key);
                }
            }
        }
        Change::Reset => reset_keys(map, command, &default),
    }
    None
}

pub struct Rebound {
    before: String,
    after: String,
    pub displaced: Option<&'static Command>,
}

pub fn rebind(name: &str, wanted: Change, cx: &App) -> Option<Rebound> {
    let command = find(name)?;
    let before = std::fs::read_to_string(paths::keybindings_file()).unwrap_or_else(|_| "{}\n".into());
    let mut map: Map = serde_json::from_str(&before).ok()?;
    let displaced = change(&mut map, command, wanted, &cx.try_global::<Keys>()?.by_name);
    let after = format!("{}\n", serde_json::to_string_pretty(&map).ok()?);
    write_keys(&after).then_some(Rebound { before, after, displaced })
}

impl Rebound {
    pub fn undo(&self) {
        if std::fs::read_to_string(paths::keybindings_file()).is_ok_and(|text| text == self.after) {
            write_keys(&self.before);
        }
    }
}

fn write_keys(text: &str) -> bool {
    paths::write_atomic(&paths::keybindings_file(), text.as_bytes()).is_ok()
}

const SHIFTED: [(&str, &str); 21] = [
    ("1", "!"),
    ("2", "@"),
    ("3", "#"),
    ("4", "$"),
    ("5", "%"),
    ("6", "^"),
    ("7", "&"),
    ("8", "*"),
    ("9", "("),
    ("0", ")"),
    ("`", "~"),
    ("-", "_"),
    ("[", "{"),
    ("]", "}"),
    ("=", "+"),
    (";", ":"),
    ("'", "\""),
    (",", "<"),
    (".", ">"),
    ("/", "?"),
    ("\\", "|"),
];

pub fn shifted_alias(key: &str) -> Option<String> {
    let (head, last) = match key.strip_suffix("--") {
        Some(head) => (head, "-"),
        None => key.rsplit_once('-')?,
    };
    let (_, symbol) = SHIFTED.iter().find(|(plain, _)| *plain == last)?;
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

fn overlap(first: Option<&str>, second: Option<&str>) -> bool {
    match (first, second) {
        (Some(first), Some(second)) => first.split(" || ").any(|one| second.split(" || ").any(|other| one == other)),
        _ => true,
    }
}

fn layout(mac: bool, overrides: &[(String, Option<String>)], keys: &mut Bindings) -> Vec<Bound> {
    let mut bound = Vec::new();
    let named = |name: &Option<String>| name.as_deref().and_then(find);
    let given: Vec<(String, &Command)> = overrides
        .iter()
        .filter(|(key, _)| freed(key).is_none())
        .filter_map(|(key, name)| Some((canonical(key), named(name)?)))
        .collect();
    let dropped: Vec<(String, &str)> =
        overrides.iter().filter_map(|(key, name)| Some((canonical(freed(key)?), named(name)?.name))).collect();
    for command in COMMANDS {
        let key = platform_key(command, mac);
        let plain = canonical(&key);
        let moved = given.iter().any(|(_, other)| other.name == command.name)
            && given
                .iter()
                .any(|(own, other)| *own == plain && other.name != command.name && other.context == command.context);
        if !key.is_empty() && !moved && !dropped.contains(&(plain, command.name)) {
            keys.insert(command.name, vec![key.clone()]);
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
    for (key, name) in overrides.iter().filter(|(key, _)| freed(key).is_none()) {
        match name.as_deref().and_then(find) {
            Some(command) => {
                let own = keys.entry(command.name).or_default();
                own.retain(|known| canonical(known) != canonical(key));
                own.push(key.clone());
                bound.push(Bound { key: key.clone(), command: Some(command), context: command.context });
            }
            None => {
                keys.values_mut().for_each(|own| own.retain(|bound| canonical(bound) != canonical(key)));
                for context in [None, Some("Terminal"), Some("FileView")] {
                    bound.push(Bound { key: key.clone(), command: None, context });
                }
            }
        }
    }
    bound
}

fn clashes(bound: &[Bound], keys: &Bindings) -> Vec<Clash> {
    let live: Vec<(String, &'static Command)> = bound
        .iter()
        .filter_map(|bound| Some((canonical(&bound.key), bound.command?, bound.context)))
        .filter(|(key, command, context)| {
            *context == command.context
                && keys.get(command.name).is_some_and(|own| own.iter().any(|own| canonical(own) == *key))
        })
        .map(|(key, command, _)| (key, command))
        .collect();
    let mut found = Vec::new();
    for (index, (key, first)) in live.iter().enumerate() {
        for (_, second) in live[index + 1..].iter().filter(|(other, _)| other == key) {
            if first.name != second.name && overlap(first.context, second.context) {
                let winner = (first.context == second.context).then_some(second.name);
                found.push(Clash { key: key.clone(), names: [first.name, second.name], winner });
            }
        }
    }
    found
}

fn unknown(overrides: &[(String, Option<String>)], os: gpui::OperatingSystem) -> Vec<String> {
    overrides
        .iter()
        .filter_map(|(bound, name)| {
            let key = freed(bound).unwrap_or(bound);
            let named = name.as_deref().is_none_or(|name| find(name).is_some());
            let wrong = key.split_whitespace().any(|key| gpui::Keystroke::parse_with_os(key, os).is_err());
            match (named, wrong) {
                (_, true) => Some(format!("\"{key}\" is not a key")),
                (false, _) => Some(format!("{}: no command is called \"{}\"", display(key), name.as_deref()?)),
                _ => None,
            }
        })
        .collect()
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
    let bound = layout(cfg!(target_os = "macos"), &overrides, &mut keys.by_name);
    keys.clashes = clashes(&bound, &keys.by_name);
    keys.unknown = unknown(&overrides, cx.platform_info().os);
    for bound in bound {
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
    "open_project_elsewhere",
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
    "project_settings",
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
    "mark_up",
    "copy_chat",
    "new_nucleus_conversation",
    "previous_nucleus_conversation",
    "restart_nucleus",
    "choose_nucleus_agent",
    "nucleus_memory",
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
    "toggle_formatted",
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

    fn overrides(map: &Map) -> Vec<(String, Option<String>)> {
        map.iter().map(|(key, value)| (key.clone(), value.as_str().map(String::from))).collect()
    }

    fn state(map: &Map) -> (Bindings, Vec<Clash>) {
        let mut keys = Bindings::new();
        let bound = layout(cfg!(target_os = "macos"), &overrides(map), &mut keys);
        let clashes = clashes(&bound, &keys);
        (keys, clashes)
    }

    fn edit(map: &mut Map, name: &str, wanted: Change) -> Option<&'static str> {
        let held = state(map).0;
        change(map, find(name).unwrap(), wanted, &held).map(|command| command.name)
    }

    fn default(name: &str) -> String {
        default_key(find(name).unwrap())
    }

    #[test]
    fn a_command_can_change_add_and_drop_keys() {
        let mut map = Map::new();
        let first = default("new_shell");
        let keys = |map: &Map, name: &str| state(map).0.remove(name).unwrap_or_default();
        edit(&mut map, "new_shell", Change::Replace(&first, "ctrl-alt-y"));
        assert_eq!(keys(&map, "new_shell"), ["ctrl-alt-y"]);
        assert!(map.get(&first).is_some_and(|value| value.is_null()));
        edit(&mut map, "new_shell", Change::Give("alt-ctrl-u"));
        assert_eq!(keys(&map, "new_shell"), ["ctrl-alt-y", "ctrl-alt-u"]);
        edit(&mut map, "new_shell", Change::Drop("ctrl-alt-y"));
        edit(&mut map, "new_shell", Change::Drop("ctrl-alt-u"));
        assert!(keys(&map, "new_shell").is_empty());
        edit(&mut map, "new_shell", Change::Give(&first));
        assert!(map.is_empty());
        assert_eq!(keys(&map, "new_shell"), [first]);
        edit(&mut map, "zoom", Change::Give("f9"));
        edit(&mut map, "zoom", Change::Reset);
        assert!(map.is_empty());
    }

    #[test]
    fn a_key_moves_between_commands() {
        let mut map = Map::new();
        let (shell, palette) = (default("new_shell"), default("command_palette"));
        edit(&mut map, "new_shell", Change::Replace(&shell, "ctrl-alt-y"));
        assert_eq!(edit(&mut map, "zoom", Change::Give("ctrl-alt-y")), Some("new_shell"));
        let (keys, clashes) = state(&map);
        assert!(keys["new_shell"].is_empty() || !keys.contains_key("new_shell"));
        assert!(clashes.is_empty());
        edit(&mut map, "command_palette", Change::Give(&shell));
        let (keys, clashes) = state(&map);
        assert!(!keys.contains_key("new_shell") && clashes.is_empty());
        assert_eq!(keys["command_palette"], [palette, shell]);
        edit(&mut map, "command_palette", Change::Reset);
        assert!(!state(&map).0.contains_key("new_shell"));
        edit(&mut map, "new_shell", Change::Reset);
        assert_eq!(state(&map).0["new_shell"], [default("new_shell")]);
    }

    #[test]
    fn a_key_used_twice_is_a_clash_until_one_lets_go() {
        let mut map = Map::new();
        let key = default("toggle_nucleus");
        edit(&mut map, "zoom", Change::Give(&key));
        let clash = state(&map).1.remove(0);
        assert_eq!((clash.names, clash.winner), (["toggle_nucleus", "zoom"], Some("zoom")));
        assert_eq!(clash.other("zoom").unwrap().name, "toggle_nucleus");
        let mut kept = map.clone();
        edit(&mut kept, "zoom", Change::Only(&key));
        assert_eq!(kept.get(&format!("-{key}")).and_then(|value| value.as_str()), Some("toggle_nucleus"));
        assert!(state(&kept).1.is_empty() && !state(&kept).0.contains_key("toggle_nucleus"));
        edit(&mut map, "toggle_nucleus", Change::Only(&key));
        assert!(map.is_empty());
        let shared = default("save");
        edit(&mut map, "zoom", Change::Give(&shared));
        assert_eq!(state(&map).1[0].winner, None);
        edit(&mut map, "zoom", Change::Drop(&shared));
        edit(&mut map, "clear", Change::Give(&shared));
        assert!(state(&map).1.is_empty());
    }

    #[test]
    fn older_files_keep_their_keys() {
        let (shell, palette) = (default("new_shell"), default("command_palette"));
        let file = format!(
            r#"{{"ctrl-alt-y": "new_shell", "{shell}": "command_palette", "{palette}": null, "ctrl-alt-u": "later"}}"#
        );
        let map: Map = serde_json::from_str(&file).unwrap();
        let (keys, clashes) = state(&map);
        assert_eq!(keys["new_shell"], ["ctrl-alt-y"]);
        assert_eq!(keys["command_palette"], [shell]);
        assert!(clashes.is_empty());
        assert_eq!(unknown(&overrides(&map), gpui::OperatingSystem::Mac).len(), 1);
        assert_eq!(unknown(&[("ctrl-a-b".into(), None)], gpui::OperatingSystem::Mac).len(), 1);
    }

    #[test]
    fn reads_the_same_key_however_it_is_written() {
        for (written, plain) in [
            ("shift-CMD-t", "cmd-shift-t"),
            ("alt-cmd-ctrl-left", "ctrl-cmd-alt-left"),
            ("super-A", "cmd-shift-a"),
            ("cmd-}", "cmd-shift-]"),
            ("cmd--", "cmd--"),
            ("shift-ctrl--", "ctrl-shift--"),
            ("ctrl-_", "ctrl-shift--"),
            ("cmd-k  shift-cmd-s", "cmd-k cmd-shift-s"),
            ("f7", "f7"),
            ("-", "-"),
        ] {
            assert_eq!(canonical(written), plain);
        }
        assert!(COMMANDS.iter().all(|command| canonical(command.mac) == command.mac));
        assert!(can_bind("cmd-j") && can_bind("shift-f5") && can_bind("ctrl--") && can_bind("alt-space"));
        assert!(!can_bind("j") && !can_bind("shift-j") && !can_bind("f") && !can_bind("enter"));
    }

    #[test]
    fn groups_hold_every_command_once() {
        let mut grouped: Vec<&str> = GROUPS.iter().flat_map(|(_, names)| names.iter().copied()).collect();
        let mut names: Vec<&str> = COMMANDS.iter().map(|command| command.name).collect();
        grouped.sort();
        names.sort();
        assert_eq!(grouped, names);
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
        let mut map = Map::new();
        map.insert("ctrl-alt-o".into(), "quick_open".into());
        edit(&mut map, "command_palette", Change::Replace("ctrl-alt-o", "ctrl-alt-k"));
        assert!(!map.contains_key("ctrl-alt-o"));
        assert_eq!(map.get("ctrl-alt-k").and_then(|value| value.as_str()), Some("command_palette"));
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
