use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use gpui::{App, Global, Window, WindowId};
use nucli_core::notice::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agents::{AgentProfile, ShellProfile};
use crate::paths;
use crate::settings_list::{self, Reach};
use crate::theme::{self, Accent};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Roomy,
}

impl Density {
    fn spread(self) -> f32 {
        match self {
            Density::Compact => -0.2,
            Density::Normal => 0.0,
            Density::Roomy => 0.35,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum StartMode {
    #[default]
    Last,
    Direct,
    Nucleus,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmQuit {
    #[default]
    Never,
    Working,
    Always,
}

impl ConfirmQuit {
    pub fn asks(self, working: usize, restart: bool) -> bool {
        match self {
            ConfirmQuit::Never => false,
            ConfirmQuit::Working => working > 0,
            ConfirmQuit::Always => working > 0 || !restart,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum TabPosition {
    #[default]
    End,
    Next,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum CloseOnExit {
    #[default]
    Success,
    Always,
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ConfirmClose {
    #[default]
    Agents,
    Programs,
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProjectClick {
    #[default]
    Overview,
    LastTab,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    #[default]
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum StatusChips {
    #[default]
    Focused,
    EveryPane,
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotifyWhen {
    #[default]
    TabHidden,
    AppHidden,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Alert {
    Off,
    Silent,
    #[default]
    Sound,
}

impl Alert {
    fn usual(event: Event) -> Alert {
        if event == Event::Reply { Alert::Off } else { Alert::Sound }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct NotifySettings {
    pub when: NotifyWhen,
    pub text: bool,
    pub badge: bool,
    pub min_work_seconds: u32,
    pub events: BTreeMap<Event, Alert>,
}

impl Default for NotifySettings {
    fn default() -> Self {
        NotifySettings {
            when: NotifyWhen::TabHidden,
            text: true,
            badge: true,
            min_work_seconds: 0,
            events: Event::ALL.into_iter().map(|event| (event, Alert::usual(event))).collect(),
        }
    }
}

impl NotifySettings {
    pub fn alert(&self, event: Event) -> Alert {
        self.events.get(&event).copied().unwrap_or(Alert::usual(event))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum AutoUpdate {
    Off,
    #[default]
    Notify,
    Install,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct TabSettings {
    pub default_agent: Option<String>,
    pub default_shell: Option<String>,
    pub position: TabPosition,
    pub close_on_exit: CloseOnExit,
    pub confirm_close: ConfirmClose,
    pub hold_ms: u32,
    pub project_click: ProjectClick,
}

impl Default for TabSettings {
    fn default() -> Self {
        TabSettings {
            default_agent: None,
            default_shell: None,
            position: TabPosition::End,
            close_on_exit: CloseOnExit::Success,
            confirm_close: ConfirmClose::Agents,
            hold_ms: 100,
            project_click: ProjectClick::Overview,
        }
    }
}

impl TabSettings {
    pub fn hold(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.hold_ms.clamp(50, 1000).into())
    }

    pub fn closes(&self, code: Option<u32>, ran: std::time::Duration) -> bool {
        match self.close_on_exit {
            CloseOnExit::Success => code == Some(0),
            CloseOnExit::Always => code == Some(0) || ran >= FAILED_START,
            CloseOnExit::Never => false,
        }
    }
}

const FAILED_START: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum RightClick {
    #[default]
    Menu,
    Paste,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Padding {
    Tight,
    #[default]
    Normal,
    Roomy,
}

impl Padding {
    pub fn points(self) -> (f32, f32) {
        match self {
            Padding::Tight => (2.0, 2.0),
            Padding::Normal => (10.0, 6.0),
            Padding::Roomy => (20.0, 14.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Contrast {
    #[default]
    Off,
    Low,
    High,
    Max,
}

impl Contrast {
    pub fn ratio(self) -> f32 {
        match self {
            Contrast::Off => 1.0,
            Contrast::Low => 3.0,
            Contrast::High => 4.5,
            Contrast::Max => 7.0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct TerminalSettings {
    pub scrollback: u32,
    pub restored_lines: u32,
    pub copy_on_select: bool,
    pub paste_warning: bool,
    pub clipboard_write: bool,
    pub right_click: RightClick,
    pub option_as_meta: bool,
    pub scroll_speed: f32,
    pub padding: Padding,
    pub minimum_contrast: Contrast,
    pub prompt_at_bottom: bool,
}

pub const MAX_SCROLLBACK: u32 = 100000;

impl Default for TerminalSettings {
    fn default() -> Self {
        TerminalSettings {
            scrollback: 10000,
            restored_lines: 5000,
            copy_on_select: false,
            paste_warning: true,
            clipboard_write: true,
            right_click: RightClick::Menu,
            option_as_meta: true,
            scroll_speed: 1.0,
            padding: Padding::Normal,
            minimum_contrast: Contrast::Off,
            prompt_at_bottom: true,
        }
    }
}

impl TerminalSettings {
    pub fn scrollback(&self) -> usize {
        self.scrollback.min(MAX_SCROLLBACK) as usize
    }

    pub fn scroll_speed(&self) -> f32 {
        self.scroll_speed.clamp(0.25, 5.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatSend {
    #[default]
    Enter,
    ModifierEnter,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChatWidth {
    Narrow,
    #[default]
    Normal,
    Wide,
    Full,
}

impl ChatWidth {
    pub fn points(self) -> Option<f32> {
        match self {
            ChatWidth::Narrow => Some(760.0),
            ChatWidth::Normal => Some(1040.0),
            ChatWidth::Wide => Some(1400.0),
            ChatWidth::Full => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ToolRuns {
    #[default]
    Folded,
    Open,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct ChatSettings {
    pub send: ChatSend,
    pub input_lines: u32,
    pub cache_warning: bool,
    pub width: ChatWidth,
    pub text_size: u32,
    pub times: bool,
    pub pinned_prompt: bool,
    pub edited_files: bool,
    pub tool_runs: ToolRuns,
    pub fold_lines: u32,
    pub diff_lines: u32,
    pub visuals: bool,
}

impl Default for ChatSettings {
    fn default() -> Self {
        ChatSettings {
            send: ChatSend::Enter,
            input_lines: 10,
            cache_warning: true,
            width: ChatWidth::Normal,
            text_size: 100,
            times: false,
            pinned_prompt: true,
            edited_files: true,
            tool_runs: ToolRuns::Folded,
            fold_lines: 14,
            diff_lines: 12,
            visuals: true,
        }
    }
}

impl ChatSettings {
    pub fn fold(&self, total: usize) -> Option<usize> {
        let limit = self.fold_lines as usize;
        (limit > 0 && total > limit).then(|| (limit * 4 / 7).max(1))
    }

    pub fn run_open(&self, turned: bool) -> bool {
        turned != (self.tool_runs == ToolRuns::Open)
    }

    pub fn scale(&self) -> f32 {
        self.text_size.clamp(50, 250) as f32 / 100.0
    }

    pub fn input_lines(&self) -> f32 {
        self.input_lines.clamp(1, 40) as f32
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct LimitSettings {
    pub message: String,
    pub grace_minutes: u32,
    pub refresh_minutes: f32,
    pub warn_percent: u32,
}

pub const LIMIT_MESSAGE: &str = "Your usage limit has reset. Continue where you stopped.";

impl Default for LimitSettings {
    fn default() -> Self {
        LimitSettings { message: LIMIT_MESSAGE.into(), grace_minutes: 1, refresh_minutes: 5.0, warn_percent: 80 }
    }
}

impl LimitSettings {
    pub fn message(&self) -> &str {
        Some(self.message.trim()).filter(|text| !text.is_empty()).unwrap_or(LIMIT_MESSAGE)
    }

    pub fn high(&self) -> u64 {
        u64::from(self.warn_percent.clamp(1, 100))
    }

    pub fn grace(&self) -> std::time::Duration {
        std::time::Duration::from_secs(60 * u64::from(self.grace_minutes.min(720)))
    }

    pub fn refresh(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f32(self.refresh_minutes.clamp(1.0, 1440.0) * 60.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Isolate {
    #[default]
    Needed,
    Every,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum LandWith {
    #[default]
    Rebase,
    Merge,
    Squash,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct WorktreeSettings {
    pub branch_prefix: String,
    pub isolate: Isolate,
    pub land: LandWith,
    pub keep_branch: bool,
    pub copy: Vec<String>,
    pub setup: String,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct UplinkSettings {
    pub enabled: bool,
    pub name: String,
    pub port: u16,
    pub share: bool,
    pub agents: bool,
    pub standby: bool,
    pub excluded_networks: Vec<String>,
}

pub const UPLINK_PORT: u16 = if paths::DEV { 47101 } else { 47100 };

impl Default for UplinkSettings {
    fn default() -> Self {
        UplinkSettings {
            enabled: false,
            name: String::new(),
            port: UPLINK_PORT,
            share: true,
            agents: true,
            standby: true,
            excluded_networks: Vec::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct NucleusSettings {
    pub enabled: bool,
    pub profile: Option<String>,
    pub max_agents: u32,
    pub decide_minutes: f32,
    pub prompt: String,
    pub features: BTreeMap<Feature, bool>,
    pub agents: Option<Vec<String>>,
    pub default_agent: Option<String>,
    pub models: BTreeMap<String, Vec<String>>,
    pub model: String,
    pub fork_profile: Option<String>,
    pub fork_model: Option<String>,
    pub heartbeat: bool,
}

impl Default for NucleusSettings {
    fn default() -> Self {
        NucleusSettings {
            enabled: true,
            profile: None,
            max_agents: 0,
            decide_minutes: 2.0,
            prompt: String::new(),
            features: Feature::ALL.into_iter().map(|feature| (feature, true)).collect(),
            agents: None,
            default_agent: None,
            models: BTreeMap::new(),
            model: String::new(),
            fork_profile: None,
            fork_model: None,
            heartbeat: true,
        }
    }
}

impl NucleusSettings {
    pub fn on(&self, feature: Feature) -> bool {
        self.features.get(&feature).copied().unwrap_or(true)
    }

    pub fn decide_after(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f32(self.decide_minutes.clamp(0.5, 120.0) * 60.0)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    OpenProjects,
    Worktrees,
    Land,
    AnswerQuestions,
    DecideUnanswered,
    Reviews,
    CloseFinished,
    Plan,
    TaskNotes,
    VerifyChecks,
    ShortCache,
}

impl Feature {
    pub const ALL: [Feature; 10] = [
        Feature::AnswerQuestions,
        Feature::DecideUnanswered,
        Feature::OpenProjects,
        Feature::Worktrees,
        Feature::Land,
        Feature::Reviews,
        Feature::CloseFinished,
        Feature::Plan,
        Feature::TaskNotes,
        Feature::VerifyChecks,
    ];

    pub const fn path(self) -> &'static str {
        match self {
            Feature::OpenProjects => "nucleus.features.open_projects",
            Feature::Worktrees => "nucleus.features.worktrees",
            Feature::Land => "nucleus.features.land",
            Feature::AnswerQuestions => "nucleus.features.answer_questions",
            Feature::DecideUnanswered => "nucleus.features.decide_unanswered",
            Feature::Reviews => "nucleus.features.reviews",
            Feature::CloseFinished => "nucleus.features.close_finished",
            Feature::Plan => "nucleus.features.plan",
            Feature::TaskNotes => "nucleus.features.task_notes",
            Feature::VerifyChecks => "nucleus.features.verify_checks",
            Feature::ShortCache => "nucleus.features.short_cache",
        }
    }

    pub fn key(self) -> &'static str {
        self.path().trim_start_matches("nucleus.features.")
    }
}

impl UplinkSettings {
    pub fn device_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.chars().take(64).collect();
        }
        static COMPUTER: LazyLock<String> =
            LazyLock::new(|| readable_name(pretty_name(), sysinfo::System::host_name().ok()));
        COMPUTER.chars().take(64).collect()
    }
}

#[cfg(target_os = "macos")]
fn pretty_name() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(target_os = "linux")]
fn pretty_name() -> Option<String> {
    pretty_hostname(&std::fs::read_to_string("/etc/machine-info").ok()?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn pretty_name() -> Option<String> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn pretty_hostname(machine_info: &str) -> Option<String> {
    let value = machine_info.lines().find_map(|line| line.trim().strip_prefix("PRETTY_HOSTNAME="))?;
    Some(value.trim_matches(['"', '\'']).to_string())
}

fn readable_name(pretty: Option<String>, host: Option<String>) -> String {
    let short = host.and_then(|host| host.split('.').next().map(str::to_string));
    [pretty, short]
        .into_iter()
        .flatten()
        .map(|name| name.trim().to_string())
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "Nucli".into())
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum IndentWith {
    #[default]
    Spaces,
    Tab,
    File,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct EditorSettings {
    pub font: Option<String>,
    pub font_size: Option<f32>,
    pub tab_size: u32,
    pub indent: IndentWith,
    pub line_numbers: bool,
    pub current_line: bool,
    pub highlight_same: bool,
    pub whitespace: bool,
    pub ruler: u32,
    pub wrap: bool,
    pub autosave: bool,
    pub trim_on_save: bool,
    pub final_newline: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        EditorSettings {
            font: None,
            font_size: None,
            tab_size: 4,
            indent: IndentWith::Spaces,
            line_numbers: true,
            current_line: true,
            highlight_same: true,
            whitespace: false,
            ruler: 0,
            wrap: false,
            autosave: false,
            trim_on_save: false,
            final_newline: false,
        }
    }
}

impl EditorSettings {
    pub fn tab_size(&self) -> u32 {
        self.tab_size.clamp(1, 16)
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct FileSettings {
    pub hidden: Vec<String>,
    pub show_ignored: bool,
    pub folders_first: bool,
}

impl Default for FileSettings {
    fn default() -> Self {
        FileSettings { hidden: vec![".git".into(), ".DS_Store".into()], show_ignored: true, folders_first: true }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct SearchSettings {
    pub exclude: Vec<String>,
    pub max_file_mb: u32,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings { exclude: Vec::new(), max_file_mb: 4 }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct HistorySettings {
    pub limit: u32,
}

impl Default for HistorySettings {
    fn default() -> Self {
        HistorySettings { limit: 150 }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct CommitSettings {
    pub limit: u32,
}

impl Default for CommitSettings {
    fn default() -> Self {
        CommitSettings { limit: 500 }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct DiffSettings {
    pub ignore_whitespace: bool,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub start_mode: StartMode,
    pub confirm_quit: ConfirmQuit,
    pub awake_while_working: bool,
    pub theme: String,
    pub theme_dark: Option<String>,
    pub theme_light: Option<String>,
    pub appearance: Appearance,
    pub accent: Option<Accent>,
    pub high_contrast: bool,
    pub titlebar_color: bool,
    pub titlebar_hidden: Vec<String>,
    pub density: Density,
    pub pane_dim: u32,
    pub reduce_motion: bool,
    pub focus_follows_mouse: bool,
    pub font: String,
    pub font_size: f32,
    pub ui_font_size: f32,
    pub line_height: f32,
    pub cursor: CursorShape,
    pub cursor_blink: bool,
    pub ligatures: bool,
    pub editor: EditorSettings,
    pub files: FileSettings,
    pub search: SearchSettings,
    pub history: HistorySettings,
    pub commits: CommitSettings,
    pub diff: DiffSettings,
    pub breadcrumb_icons: bool,
    pub breadcrumb_symbols: bool,
    pub restore_tabs: bool,
    pub continue_after_restart: bool,
    pub notifications: bool,
    pub notify: NotifySettings,
    pub agent_chat: bool,
    pub chat: ChatSettings,
    pub status_chips: StatusChips,
    pub hidden_chips: Vec<String>,
    pub chip_order: Vec<String>,
    pub usage_limits: bool,
    pub auto_ping: bool,
    pub limits: LimitSettings,
    pub auto_update: AutoUpdate,
    pub agents: Vec<AgentProfile>,
    pub hidden_agents: Vec<String>,
    pub tabs: TabSettings,
    pub shells: Vec<ShellProfile>,
    pub terminal: TerminalSettings,
    pub env: BTreeMap<String, String>,
    pub uplink: UplinkSettings,
    pub nucleus: NucleusSettings,
    pub worktrees: WorktreeSettings,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, Map<String, Value>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, Map<String, Value>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            start_mode: StartMode::Last,
            confirm_quit: ConfirmQuit::Never,
            awake_while_working: false,
            theme: "nucli".into(),
            theme_dark: None,
            theme_light: None,
            appearance: Appearance::System,
            accent: None,
            high_contrast: false,
            titlebar_color: false,
            titlebar_hidden: Vec::new(),
            density: Density::Normal,
            pane_dim: 45,
            reduce_motion: false,
            focus_follows_mouse: false,
            font: FONT.into(),
            font_size: 13.0,
            ui_font_size: 13.0,
            line_height: NATURAL_LINE_HEIGHT,
            cursor: CursorShape::Block,
            cursor_blink: true,
            ligatures: true,
            editor: EditorSettings::default(),
            files: FileSettings::default(),
            search: SearchSettings::default(),
            history: HistorySettings::default(),
            commits: CommitSettings::default(),
            diff: DiffSettings::default(),
            breadcrumb_icons: true,
            breadcrumb_symbols: true,
            restore_tabs: true,
            continue_after_restart: true,
            notifications: true,
            notify: NotifySettings::default(),
            agent_chat: true,
            chat: ChatSettings::default(),
            status_chips: StatusChips::Focused,
            hidden_chips: Vec::new(),
            chip_order: Vec::new(),
            usage_limits: false,
            auto_ping: true,
            limits: LimitSettings::default(),
            auto_update: AutoUpdate::Notify,
            agents: Vec::new(),
            hidden_agents: Vec::new(),
            tabs: TabSettings::default(),
            shells: Vec::new(),
            terminal: TerminalSettings::default(),
            env: BTreeMap::new(),
            uplink: UplinkSettings::default(),
            nucleus: NucleusSettings::default(),
            worktrees: WorktreeSettings::default(),
            projects: BTreeMap::new(),
            workspaces: BTreeMap::new(),
        }
    }
}

impl Global for Settings {}

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub path: Vec<String>,
    pub message: String,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct SettingsError {
    pub unreadable: Option<String>,
    pub faults: Vec<Fault>,
}

impl Global for SettingsError {}

impl SettingsError {
    pub fn hides_agents(&self) -> bool {
        self.unreadable.is_some() || self.faults.iter().any(|fault| fault.path == ["agents"])
    }

    pub fn text(&self) -> Option<String> {
        self.unreadable.clone().or_else(|| {
            let fault = self.faults.first()?;
            Some(format!("settings.json: {}: {}", fault.path.join("."), fault.message))
        })
    }
}

pub const FONT: &str = nucli_core::fonts::FAMILY;
pub const MAX_DIM: u32 = 80;
pub const NATURAL_LINE_HEIGHT: f32 = 1.3;

pub type Document = Map<String, Value>;

static DEFAULTS: LazyLock<Value> = LazyLock::new(|| plain(&Settings::default()));

fn plain(settings: &Settings) -> Value {
    serde_json::to_string(settings).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn read_document() -> Result<Option<Document>, String> {
    match std::fs::read_to_string(paths::settings_file()) {
        Ok(text) => {
            let mut document = serde_json::from_str(&text).map_err(|error| format!("settings.json: {error}"))?;
            if identify(&mut document)
                && let Err(error) = write_document(&document)
            {
                eprintln!("{error}");
            }
            Ok(Some(document))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("settings.json: {error}")),
    }
}

const NUMBERED: &str = "agent_ids";

fn identify(document: &mut Document) -> bool {
    let marked = document.contains_key(NUMBERED);
    if !marked {
        document.insert(NUMBERED.into(), true.into());
    }
    let mut changed = !marked;
    let Some(agents) = document.get_mut("agents").and_then(Value::as_array_mut) else { return changed };
    let unnumbered = !marked && agents.iter().all(|agent| agent.get("id").is_none());
    let mut taken = HashSet::new();
    for agent in agents.iter_mut().filter_map(Value::as_object_mut) {
        let free = |value: Option<&Value>| {
            value.and_then(Value::as_str).filter(|id| !id.is_empty() && !taken.contains(*id)).map(String::from)
        };
        let id = free(agent.get("id")).unwrap_or_else(|| {
            changed = true;
            free(agent.get("name").filter(|_| unnumbered)).unwrap_or_else(crate::agents::new_id)
        });
        agent.insert("id".into(), id.clone().into());
        taken.insert(id);
    }
    changed
}

fn write_document(document: &Document) -> Result<(), String> {
    let text = serde_json::to_string_pretty(document).map_err(|error| error.to_string())?;
    paths::write_atomic(&paths::settings_file(), format!("{text}\n").as_bytes())
        .map_err(|error| format!("settings.json was not saved: {error}"))
}

pub fn parse(document: &Document) -> (Settings, Vec<Fault>) {
    lenient(DEFAULTS.clone(), document)
}

fn lenient(base: Value, over: &Document) -> (Settings, Vec<Fault>) {
    let mut whole = base.clone();
    if let Value::Object(whole) = &mut whole {
        for (key, value) in over {
            merge(whole, key, value);
        }
    }
    if let Ok(settings) = serde_json::from_value(whole) {
        return (settings, Vec::new());
    }
    let (mut good, mut faults) = (base, Vec::new());
    for (key, value) in over {
        accept(&mut good, vec![key.clone()], value, &mut faults);
    }
    (serde_json::from_value(good).unwrap_or_default(), faults)
}

fn accept(good: &mut Value, path: Vec<String>, value: &Value, faults: &mut Vec<Fault>) {
    let mut tried = good.clone();
    let (parents, key) = path.split_at(path.len() - 1);
    if let Some(map) = tried.as_object_mut().and_then(|map| descend(map, parents)) {
        merge(map, &key[0], value);
    }
    match (Settings::deserialize(&tried), value) {
        (Ok(_), _) => *good = tried,
        (Err(_), Value::Object(inner)) if !inner.is_empty() => {
            for (key, value) in inner {
                accept(good, path.iter().chain([key]).cloned().collect(), value, faults);
            }
        }
        (Err(error), _) => faults.push(Fault { path, message: error.to_string() }),
    }
}

impl Settings {
    pub fn read() -> Result<Option<Settings>, String> {
        Ok(read_document()?.map(|document| parse(&document).0))
    }

    pub fn font_size(&self) -> f32 {
        self.font_size.clamp(6.0, 48.0)
    }

    pub fn editor_font(&self) -> &str {
        self.editor.font.as_deref().unwrap_or(&self.font)
    }

    pub fn editor_font_size(&self) -> f32 {
        self.editor.font_size.map_or_else(|| self.font_size(), |size| size.clamp(6.0, 48.0))
    }

    pub fn ui_font_size(&self) -> f32 {
        self.ui_font_size.clamp(8.0, 24.0)
    }

    pub fn line_height(&self) -> f32 {
        self.line_height.clamp(1.0, 2.0)
    }

    pub fn ui_line(&self, height: f32) -> f32 {
        (self.ui_font_size() * (height + self.density.spread())).round()
    }

    pub fn chat_text(&self) -> (f32, f32) {
        let size = self.ui_font_size() * self.chat.scale();
        (size, (size * (1.5 + self.density.spread())).round())
    }

    pub fn blinks(&self) -> bool {
        self.cursor_blink && !self.reduce_motion
    }

    pub fn pane_veil(&self) -> f32 {
        self.pane_dim.min(MAX_DIM) as f32 / 100.0
    }

    pub fn is_dark(&self, cx: &App) -> bool {
        match self.appearance {
            Appearance::Dark => true,
            Appearance::Light => false,
            Appearance::System => {
                matches!(cx.window_appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
            }
        }
    }

    pub fn theme_id(&self, dark: bool) -> &str {
        let own = if dark { &self.theme_dark } else { &self.theme_light };
        own.as_deref().unwrap_or_else(|| theme::side(&self.theme, dark))
    }

    pub fn resolve_theme(&self, dark: bool, custom: &[theme::CustomTheme]) -> theme::Theme {
        let look = theme::Look { accent: self.accent, high_contrast: self.high_contrast };
        theme::resolve_look(self.theme_id(dark), dark, custom, look)
    }

    pub fn default_shell(&self) -> Option<&ShellProfile> {
        let name = self.tabs.default_shell.as_ref()?;
        self.shells.iter().find(|shell| shell.name == *name && shell.is_launchable())
    }

    pub fn agent(&self, id: &str) -> Option<&AgentProfile> {
        self.agents.iter().find(|profile| profile.id == id)
    }

    pub fn agent_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.agent(id).map_or(id, |profile| &profile.name)
    }

    pub fn hides(&self, agent: &str) -> bool {
        self.hidden_agents.iter().any(|name| name == agent)
    }

    pub fn offered(&self) -> impl Iterator<Item = &AgentProfile> + Clone {
        self.agents.iter().filter(|profile| profile.is_launchable() && !self.hides(&profile.name))
    }

    fn resolve(&self, workspace: &str) -> (Settings, Vec<Fault>) {
        self.layered(self.workspaces.get(workspace), Layer::Workspace, workspace)
    }

    fn layered(&self, layer: Option<&Document>, kind: Layer, id: &str) -> (Settings, Vec<Fault>) {
        let mut base = plain(self);
        if let Some(base) = base.as_object_mut() {
            base.shift_remove("workspaces");
            base.shift_remove("projects");
        }
        let own = layer.map(|layer| allowed(layer, "", kind)).unwrap_or_default();
        let (settings, mut faults) = lenient(base, &own);
        for fault in &mut faults {
            fault.path.splice(0..0, [kind.key().to_string(), id.to_string()]);
        }
        (settings, faults)
    }

    fn layer(&self, scope: &str) -> Option<&Document> {
        match place(scope) {
            (Layer::Workspace, id) => self.workspaces.get(id),
            (Layer::Project, path) => self.projects.get(path),
        }
    }

    fn overrides(&self, scope: &str, path: &[&str]) -> bool {
        self.layer(scope).is_some_and(|layer| find_in(layer, path).is_some())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    Workspace,
    Project,
}

impl Layer {
    fn key(self) -> &'static str {
        match self {
            Layer::Workspace => "workspaces",
            Layer::Project => "projects",
        }
    }
}

const PROJECT: &str = "project:";

pub fn project_scope(path: &Path) -> String {
    format!("{PROJECT}{}", path.to_string_lossy())
}

pub fn place(scope: &str) -> (Layer, &str) {
    scope.strip_prefix(PROJECT).map_or((Layer::Workspace, scope), |path| (Layer::Project, path))
}

pub fn keys_of(scope: &str) -> [&str; 2] {
    let (layer, id) = place(scope);
    [layer.key(), id]
}

pub fn is_project(scope: Option<&str>) -> bool {
    scope.is_some_and(|scope| place(scope).0 == Layer::Project)
}

fn allowed(layer: &Document, parent: &str, kind: Layer) -> Document {
    let mut kept = Document::new();
    for (key, value) in layer {
        let path = if parent.is_empty() { key.clone() } else { format!("{parent}.{key}") };
        match (settings_list::reach(&path, kind), value) {
            (Reach::Whole, _) => _ = kept.insert(key.clone(), value.clone()),
            (Reach::Part, Value::Object(inner)) => {
                let inner = allowed(inner, &path, kind);
                if !inner.is_empty() {
                    kept.insert(key.clone(), Value::Object(inner));
                }
            }
            _ => {}
        }
    }
    kept
}

fn find_in<'a>(map: &'a Document, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(map.get(*first)?, |value, key| value.get(key))
}

fn find<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    find_in(value.as_object()?, path)
}

fn find_mut<'a>(map: &'a mut Document, path: &[&str]) -> Option<&'a mut Value> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(map.get_mut(*first)?, |value, key| value.get_mut(key))
}

fn descend<'a, Key: AsRef<str>>(map: &'a mut Document, path: &[Key]) -> Option<&'a mut Document> {
    path.iter().try_fold(map, |map, key| {
        let inner = map.entry(key.as_ref()).or_insert_with(|| Value::Object(Document::new()));
        if !inner.is_object() {
            *inner = Value::Object(Document::new());
        }
        inner.as_object_mut()
    })
}

fn put(map: &mut Document, path: &[&str], value: Value) {
    let Some((key, parents)) = path.split_last() else { return };
    if let Some(map) = descend(map, parents) {
        map.insert(key.to_string(), value);
    }
}

fn merge(base: &mut Document, key: &str, over: &Value) {
    match (base.get_mut(key), over) {
        (_, Value::Null) => _ = base.shift_remove(key),
        (Some(Value::Object(inner)), Value::Object(over)) => {
            for (key, value) in over {
                merge(inner, key, value);
            }
        }
        _ => _ = base.insert(key.into(), over.clone()),
    }
}

fn record(document: &mut Document, path: &mut Vec<String>, before: &Value, after: &Value) {
    if before == after {
        return;
    }
    if let (Value::Object(old), Value::Object(new)) = (before, after) {
        for key in old.keys().chain(new.keys().filter(|key| !old.contains_key(*key))) {
            path.push(key.clone());
            let (old, new) = (old.get(key), new.get(key));
            record(document, path, old.unwrap_or(&Value::Null), new.unwrap_or(&Value::Null));
            path.pop();
        }
        return;
    }
    let keys: Vec<&str> = path.iter().map(String::as_str).collect();
    if after.is_null() { remove_path(document, &keys) } else { put(document, &keys, after.clone()) }
}

fn remove_path(map: &mut Document, path: &[&str]) {
    match path {
        [key] => _ = map.shift_remove(*key),
        [key, rest @ ..] => {
            if let Some(Value::Object(inner)) = map.get_mut(*key) {
                remove_path(inner, rest);
                if inner.is_empty() {
                    map.shift_remove(*key);
                }
            }
        }
        [] => {}
    }
}

fn change_layer(document: &mut Document, scope: &str, name: Option<String>, change: impl FnOnce(&mut Document)) {
    let keys = keys_of(scope);
    let Some(layer) = descend(document, &keys) else { return };
    change(layer);
    if layer.keys().all(|key| key == "name") {
        remove_path(document, &keys);
    } else if let Some(name) = name {
        layer.insert("name".into(), Value::String(name));
    }
}

fn overwrites(fault: &Fault, before: &Document, after: &Document) -> bool {
    let path: Vec<&str> = fault.path.iter().map(String::as_str).collect();
    let broken = find_in(before, &path);
    broken.is_some_and(Value::is_array) && find_in(after, &path).is_some_and(|value| Some(value) != broken)
}

const SWITCH: [&str; 2] = ["nucleus", "enabled"];

pub type Switches = Vec<(Option<String>, Option<Value>)>;

struct Unread;

impl Global for Unread {}

fn switch(document: &mut Document, scope: Option<&str>, value: Option<Value>) {
    let change = |layer: &mut Document| match value {
        Some(value) => put(layer, &SWITCH, value),
        None => remove_path(layer, &SWITCH),
    };
    match scope {
        Some(workspace) => change_layer(document, workspace, None, change),
        None => change(document),
    }
}

fn keep_switches(document: &mut Document, known: &Settings) -> Switches {
    let wanted = parse(document).0;
    let scopes: BTreeSet<&String> = known.workspaces.keys().chain(wanted.workspaces.keys()).collect();
    let on = |settings: &Settings, scope: &str| settings.resolve(scope).0.nucleus.enabled;
    let general = known.nucleus.enabled != wanted.nucleus.enabled;
    if !general && scopes.iter().all(|scope| on(known, scope) == on(&wanted, scope)) {
        return Switches::new();
    }
    let own = |settings: &Settings, scope: &str| find_in(settings.workspaces.get(scope)?, &SWITCH).cloned();
    let mut changed = Switches::new();
    if general {
        switch(document, None, Some(known.nucleus.enabled.into()));
        changed.push((None, Some(wanted.nucleus.enabled.into())));
    }
    for scope in scopes {
        let (before, after) = (own(known, scope), own(&wanted, scope));
        if before != after {
            switch(document, Some(scope), before);
            changed.push((Some(scope.clone()), after));
        }
    }
    changed
}

pub(crate) fn hold(document: &mut Document, cx: &mut App) -> bool {
    if cx.has_global::<Unread>() {
        return false;
    }
    let changed = keep_switches(document, get(cx));
    let held = !changed.is_empty();
    if held {
        cx.defer(move |cx| crate::nucleus::ask_switch(changed, cx));
    }
    held
}

pub fn switched(changed: &Switches, workspaces: &[String], cx: &App) -> Vec<Option<bool>> {
    let mut document = plain(get(cx)).as_object().cloned().unwrap_or_default();
    changed.iter().for_each(|(scope, value)| switch(&mut document, scope.as_deref(), value.clone()));
    let wanted = parse(&document).0;
    let on = |settings: &Settings, id: &str| settings.resolve(id).0.nucleus.enabled;
    workspaces.iter().map(|id| Some(on(&wanted, id)).filter(|wanted| *wanted != on(get(cx), id))).collect()
}

pub fn apply_switches(changed: Switches, cx: &mut App) -> bool {
    edit(cx, |document| {
        changed.into_iter().for_each(|(scope, value)| switch(document, scope.as_deref(), value));
    })
}

#[derive(Default, Clone)]
struct Preview(Settings, SettingsError);

impl Global for Preview {}

struct Resolved {
    general: Value,
    workspaces: HashMap<String, (Settings, Value)>,
}

impl Global for Resolved {}

pub fn get(cx: &App) -> &Settings {
    cx.global::<Settings>()
}

pub fn of<'a>(cx: &'a App, workspace: &str) -> &'a Settings {
    cx.try_global::<Resolved>()
        .and_then(|resolved| resolved.workspaces.get(workspace))
        .map_or_else(|| get(cx), |(settings, _)| settings)
}

pub fn of_project<'a>(cx: &'a App, workspace: &str, project: &Path) -> Cow<'a, Settings> {
    let own = of(cx, workspace);
    let path = project.to_string_lossy();
    match get(cx).projects.get(path.as_ref()) {
        Some(layer) => Cow::Owned(own.layered(Some(layer), Layer::Project, &path).0),
        None => Cow::Borrowed(own),
    }
}

pub fn own_value(scope: &str, path: &[&str], cx: &App) -> Option<Value> {
    find_in(get(cx).layer(scope)?, path).cloned()
}

pub fn parent(scope: &str, cx: &App) -> Option<String> {
    let (Layer::Project, path) = place(scope) else { return None };
    let store = crate::store::store(cx).read(cx);
    store.workspace_of_project(Path::new(path)).map(|workspace| workspace.id.clone())
}

thread_local! {
    static WINDOWS: RefCell<HashMap<WindowId, String>> = RefCell::default();
    static DRAWN: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn assign_window(window: &Window, workspace: &str) {
    WINDOWS.with_borrow_mut(|windows| windows.insert(window.window_handle().window_id(), workspace.to_string()));
}

pub fn begin_draw(workspace: &str, cx: &mut App) {
    DRAWN.set(Some(workspace.to_string()));
    cx.defer(|_| DRAWN.set(None));
}

pub fn drawn() -> Option<String> {
    DRAWN.with_borrow(Clone::clone)
}

pub fn here(cx: &App) -> &Settings {
    DRAWN.with_borrow(|drawn| drawn.as_deref().map_or_else(|| get(cx), |workspace| of(cx, workspace)))
}

pub fn within<'a>(window: &Window, cx: &'a App) -> &'a Settings {
    WINDOWS.with_borrow(|windows| {
        windows.get(&window.window_handle().window_id()).map_or_else(|| get(cx), |workspace| of(cx, workspace))
    })
}

pub fn home<'a>(workspace: &'a str, path: &[&str], cx: &App) -> Option<&'a str> {
    Some(workspace).filter(|workspace| is_set(Some(workspace), path, cx))
}

pub fn install(settings: Settings, cx: &mut App) {
    adopt(settings, SettingsError::default(), cx);
}

fn adopt(settings: Settings, mut error: SettingsError, cx: &mut App) {
    if cx.has_global::<Preview>() {
        cx.remove_global::<Preview>();
    }
    let mut resolved = Resolved { general: plain(&settings), workspaces: HashMap::new() };
    for workspace in settings.workspaces.keys() {
        let (own, faults) = settings.resolve(workspace);
        error.faults.extend(faults);
        let values = plain(&own);
        resolved.workspaces.insert(workspace.clone(), (own, values));
    }
    for (path, layer) in &settings.projects {
        error.faults.extend(settings.layered(Some(layer), Layer::Project, path).1);
    }
    if cx.try_global::<SettingsError>() != Some(&error) {
        cx.set_global(error);
    }
    if cx.try_global::<Settings>() != Some(&settings) {
        cx.set_global(resolved);
        cx.set_global(settings);
    }
}

pub fn load(cx: &mut App) -> bool {
    let document = read_document();
    let first = matches!(document, Ok(None));
    match document {
        Ok(document) => {
            let (settings, faults) = parse(&document.unwrap_or_default());
            adopt(settings, SettingsError { unreadable: None, faults }, cx);
        }
        Err(error) => {
            cx.set_global(Unread);
            adopt(Settings::default(), SettingsError { unreadable: Some(error), faults: Vec::new() }, cx)
        }
    }
    first
}

pub fn reload(cx: &mut App) {
    match read_document() {
        Ok(Some(mut document)) => {
            let unreadable = hold(&mut document, cx).then(|| write_document(&document).err()).flatten();
            if cx.has_global::<Unread>() {
                cx.remove_global::<Unread>();
            }
            let (settings, faults) = parse(&document);
            adopt(settings, SettingsError { unreadable, faults }, cx);
        }
        Ok(None) => cx.set_global(SettingsError::default()),
        Err(error) => cx.set_global(SettingsError { unreadable: Some(error), faults: Vec::new() }),
    }
}

pub fn agents_unknown(cx: &App) -> bool {
    get(cx).agents.is_empty() && cx.try_global::<SettingsError>().is_some_and(SettingsError::hides_agents)
}

pub fn refresh(cx: &mut App) {
    if !cx.has_global::<crate::onboarding::Active>() {
        reload(cx);
    }
}

fn difference(document: &mut Document, before: &Settings, after: &Settings) {
    record(document, &mut Vec::new(), &plain(before), &plain(after));
}

pub fn create(mut document: Document, settings: Settings, cx: &mut App) {
    let before = parse(&document).0;
    difference(&mut document, &before, &settings);
    if let Err(error) = write_document(&document) {
        eprintln!("{error}");
    }
    install(settings, cx);
}

fn edit(cx: &mut App, change: impl FnOnce(&mut Document)) -> bool {
    if cx.has_global::<crate::onboarding::Active>() {
        let mut document = plain(get(cx)).as_object().cloned().unwrap_or_default();
        change(&mut document);
        install(parse(&document).0, cx);
        return true;
    }
    let before = match read_document() {
        Ok(Some(document)) => document,
        Ok(None) => {
            let mut document = Document::new();
            difference(&mut document, &Settings::default(), get(cx));
            document
        }
        Err(error) => {
            cx.set_global(SettingsError { unreadable: Some(error), faults: Vec::new() });
            return false;
        }
    };
    let mut document = before.clone();
    hold(&mut document, cx);
    change(&mut document);
    let (_, mut faults) = parse(&before);
    faults.extend(cx.try_global::<SettingsError>().map(|error| error.faults.clone()).unwrap_or_default());
    if faults.iter().any(|fault| overwrites(fault, &before, &document)) {
        return false;
    }
    let mut unreadable = None;
    if document != before {
        unreadable = write_document(&document).err();
    }
    let (settings, faults) = parse(&document);
    adopt(settings, SettingsError { unreadable, faults }, cx);
    true
}

pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    edit(cx, |document| {
        let before = parse(document).0;
        let mut after = before.clone();
        change(&mut after);
        difference(document, &before, &after);
    });
}

fn beside(workspace: &str, path: &[&str], cx: &App) -> Option<Option<Value>> {
    let state = crate::store::store(cx).read(cx).workspace(workspace)?;
    match path {
        ["notifications"] => Some(state.notifications.map(Value::Bool)),
        ["uplink", "share"] => Some(state.uplink.map(Value::Bool)),
        ["nucleus", "profile"] => Some(state.nucleus.profile.clone().map(Value::String)),
        _ => None,
    }
}

fn set_beside(workspace: &str, path: &[&str], value: &Value, cx: &mut App) -> bool {
    if beside(workspace, path, cx).is_none() {
        return false;
    }
    crate::store::store(cx).update(cx, |store, cx| {
        if let Some(state) = store.workspace_mut(workspace) {
            match path {
                ["notifications"] => state.notifications = value.as_bool(),
                ["uplink", ..] => state.uplink = value.as_bool(),
                _ => state.nucleus.profile = value.as_str().map(String::from),
            }
        }
        store.changed(cx);
    });
    true
}

fn theme_side(path: &[&str]) -> Option<bool> {
    match path {
        ["theme_dark"] => Some(true),
        ["theme_light"] => Some(false),
        _ => None,
    }
}

fn sided(path: &[&str], own: Value, theme: impl FnOnce() -> Value) -> Value {
    match (theme_side(path), &own) {
        (Some(dark), Value::Null) => theme::side(theme().as_str().unwrap_or_default(), dark).into(),
        _ => own,
    }
}

pub fn default_value(path: &[&str]) -> Value {
    let own = find(&DEFAULTS, path).cloned().unwrap_or_default();
    sided(path, own, || default_value(&["theme"]))
}

fn forget_value(layer: &mut Document, path: &[&str], shared: bool) {
    if theme_side(path).is_some()
        && let Some(theme) = layer.shift_remove("theme")
    {
        for (key, dark) in [("theme_dark", true), ("theme_light", false)] {
            let side = Value::from(theme::side(theme.as_str().unwrap_or_default(), dark));
            if !layer.contains_key(key) && (shared || side != default_value(&[key])) {
                layer.insert(key.into(), side);
            }
        }
    }
    remove_path(layer, path);
}

fn place_theme(document: &mut Document, workspace: Option<(&str, Option<String>)>, id: &str, dark: bool) {
    let slots = ["theme_dark", "theme_light"];
    let place = |layer: &mut Document, shared: bool| {
        if !theme::is_automatic(id) {
            layer.insert(slots[usize::from(!dark)].into(), id.into());
        } else if shared {
            layer.shift_remove("theme");
            for (key, dark) in slots.into_iter().zip([true, false]) {
                layer.insert(key.into(), theme::side(id, dark).into());
            }
        } else {
            layer.insert("theme".into(), id.into());
            for key in slots {
                layer.shift_remove(key);
            }
        }
    };
    match workspace {
        Some((workspace, name)) => change_layer(document, workspace, name, |layer| place(layer, true)),
        None => place(document, false),
    }
}

fn theme_home<'a>(workspace: &'a str, cx: &App) -> Option<&'a str> {
    let slot = if of(cx, workspace).is_dark(cx) { "theme_dark" } else { "theme_light" };
    home(workspace, &[slot], cx)
}

pub fn pick_theme(workspace: &str, id: &str, cx: &mut App) {
    let (home, dark) = (theme_home(workspace, cx), of(cx, workspace).is_dark(cx));
    let target = home.map(|workspace| (workspace, name_of(workspace, cx)));
    edit(cx, |document| place_theme(document, target, id, dark));
}

pub fn preview_theme(workspace: &str, id: &str, cx: &mut App) {
    let (home, dark) = (theme_home(workspace, cx), of(cx, workspace).is_dark(cx));
    let before = cx
        .try_global::<Preview>()
        .cloned()
        .unwrap_or_else(|| Preview(get(cx).clone(), cx.try_global::<SettingsError>().cloned().unwrap_or_default()));
    let mut document = plain(&before.0).as_object().cloned().unwrap_or_default();
    place_theme(&mut document, home.map(|workspace| (workspace, None)), id, dark);
    install(parse(&document).0, cx);
    cx.set_global(before.1.clone());
    cx.set_global(before);
}

pub fn end_preview(cx: &mut App) {
    if cx.has_global::<Preview>() {
        let Preview(settings, error) = cx.remove_global::<Preview>();
        install(settings, cx);
        cx.set_global(error);
    }
}

pub fn value(workspace: Option<&str>, path: &[&str], cx: &App) -> Value {
    let Some(resolved) = cx.try_global::<Resolved>() else { return Value::Null };
    let general = || {
        let own = find(&resolved.general, path).cloned().unwrap_or_else(|| default_value(path));
        sided(path, own, || value(None, &["theme"], cx))
    };
    let Some(workspace) = workspace else { return general() };
    if is_project(Some(workspace)) {
        let base = value(parent(workspace, cx).as_deref(), path, cx);
        let own = own_value(workspace, path, cx).filter(|_| fault(Some(workspace), path, cx).is_none());
        return match (own, base) {
            (Some(Value::Object(own)), Value::Object(mut base)) => {
                own.iter().for_each(|(key, value)| merge(&mut base, key, value));
                Value::Object(base)
            }
            (Some(Value::Null), _) => default_value(path),
            (Some(own), _) => own,
            (None, base) => base,
        };
    }
    if let Some(own) = beside(workspace, path, cx) {
        return own.unwrap_or_else(general);
    }
    match resolved.workspaces.get(workspace) {
        Some((_, values)) => {
            let own = find(values, path).cloned().unwrap_or_else(|| default_value(path));
            sided(path, own, || value(Some(workspace), &["theme"], cx))
        }
        None => general(),
    }
}

pub fn is_set(workspace: Option<&str>, path: &[&str], cx: &App) -> bool {
    match workspace {
        None => value(None, path, cx) != default_value(path),
        Some(id) => beside(id, path, cx).map_or_else(
            || {
                let settings = get(cx);
                settings.overrides(id, path) || theme_side(path).is_some() && settings.overrides(id, &["theme"])
            },
            |own| own.is_some(),
        ),
    }
}

pub fn fault(workspace: Option<&str>, path: &[&str], cx: &App) -> Option<String> {
    let prefix: Vec<&str> = workspace.map(|scope| keys_of(scope).to_vec()).unwrap_or_default();
    let faults = &cx.try_global::<SettingsError>()?.faults;
    let found = faults.iter().find(|fault| fault.path.iter().eq(prefix.iter().chain(path)))?;
    Some(found.message.clone())
}

fn name_of(workspace: &str, cx: &App) -> Option<String> {
    crate::store::store(cx).read(cx).workspace(workspace).map(|state| state.name.clone())
}

pub fn set(workspace: Option<&str>, path: &[&str], value: Value, cx: &mut App) -> bool {
    let Some(workspace) = workspace else {
        return edit(
            cx,
            |document| {
                if value.is_null() { remove_path(document, path) } else { put(document, path, value) }
            },
        );
    };
    if set_beside(workspace, path, &value, cx) {
        return true;
    }
    let name = name_of(workspace, cx);
    edit(cx, |document| change_layer(document, workspace, name, |layer| put(layer, path, value)))
}

pub fn reset(workspace: Option<&str>, path: &[&str], cx: &mut App) -> bool {
    let Some(workspace) = workspace else { return edit(cx, |document| forget_value(document, path, false)) };
    if set_beside(workspace, path, &Value::Null, cx) {
        return true;
    }
    edit(cx, |document| change_layer(document, workspace, None, |layer| forget_value(layer, path, true)))
}

pub fn rename_shell(from: &str, to: &str, cx: &mut App) -> bool {
    edit(cx, |document| rename_shell_in(document, from, to))
}

fn rename_shell_in(document: &mut Document, from: &str, to: &str) {
    for shell in document.get_mut("shells").and_then(Value::as_array_mut).into_iter().flatten() {
        if shell["name"] == from {
            shell["name"] = to.into();
        }
    }
    let own = document.get_mut("workspaces").and_then(Value::as_object_mut);
    for layer in own.into_iter().flat_map(Map::values_mut).filter_map(Value::as_object_mut) {
        rename_default_shell(layer, from, to);
    }
    rename_default_shell(document, from, to);
}

fn rename_default_shell(layer: &mut Document, from: &str, to: &str) {
    if let Some(name) = find_mut(layer, &["tabs", "default_shell"]).filter(|name| **name == from) {
        *name = to.into();
    }
}

pub fn rename(workspace: &str, name: &str, cx: &mut App) {
    if get(cx).workspaces.contains_key(workspace) {
        edit(cx, |document| put(document, &["workspaces", workspace, "name"], Value::String(name.into())));
    }
}

pub fn forget_project(path: &str, cx: &mut App) -> Option<Document> {
    let layer = get(cx).projects.get(path).cloned()?;
    edit(cx, |document| remove_path(document, &[Layer::Project.key(), path])).then_some(layer)
}

pub fn restore_project(path: &str, layer: Document, cx: &mut App) {
    edit(cx, |document| put(document, &[Layer::Project.key(), path], Value::Object(layer)));
}

pub fn forget(workspace: &str, cx: &mut App) {
    if get(cx).workspaces.contains_key(workspace) {
        edit(cx, |document| remove_path(document, &["workspaces", workspace]));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn names_the_computer_readably() {
        let host = || Some("studio.home.arpa".to_string());
        assert_eq!(readable_name(Some("Robin's Studio\n".into()), host()), "Robin's Studio");
        assert_eq!(readable_name(Some(" ".into()), host()), "studio");
        assert_eq!(readable_name(None, None), "Nucli");
        let info = "ICON_NAME=computer\nPRETTY_HOSTNAME=\"Robin's Studio\"\n";
        assert_eq!(pretty_hostname(info).as_deref(), Some("Robin's Studio"));
    }

    fn document(json: Value) -> Document {
        json.as_object().cloned().unwrap_or_default()
    }

    fn read(json: Value) -> Settings {
        parse(&document(json)).0
    }

    #[test]
    fn the_switch_of_the_nucleus_stays_when_the_file_changes_it() {
        let known = read(json!({ "workspaces": { "garden": { "nucleus": { "enabled": false } } } }));
        let mut same = document(json!({ "font_size": 15, "workspaces": { "shed": { "nucleus": { "enabled": true } },
            "garden": { "nucleus": { "enabled": false } } } }));
        assert!(keep_switches(&mut same, &known).is_empty());
        for changed in [
            json!({ "font_size": 15 }),
            json!({ "font_size": 15, "nucleus": { "enabled": false }, "workspaces": { "garden": {} } }),
            json!({ "font_size": 15, "workspaces": { "garden": { "nucleus": { "enabled": "x" } } } }),
            json!({ "font_size": 15, "workspaces": { "garden": { "nucleus": { "enabled": false } },
                "shed": { "nucleus": { "enabled": false } } } }),
        ] {
            let mut kept = document(changed.clone());
            let switches = keep_switches(&mut kept, &known);
            assert!(!switches.is_empty(), "{changed}");
            let settings = parse(&kept).0;
            let on = |id: &str| settings.resolve(id).0.nucleus.enabled;
            assert_eq!((on("garden"), on("shed"), settings.font_size), (false, true, 15.0), "{changed}");
            switches.into_iter().for_each(|(scope, value)| switch(&mut kept, scope.as_deref(), value));
            let (after, wanted) = (parse(&kept).0, read(changed.clone()));
            for id in ["garden", "shed", "new"] {
                assert_eq!(after.resolve(id).0.nucleus.enabled, wanted.resolve(id).0.nucleus.enabled, "{changed} {id}");
            }
        }
    }

    #[test]
    fn chat_options_keep_the_chat_as_it_is_by_default() {
        let mut chat = ChatSettings::default();
        assert_eq!((chat.fold(14), chat.fold(15)), (None, Some(8)));
        assert_eq!((chat.run_open(false), chat.run_open(true)), (false, true));
        chat.tool_runs = ToolRuns::Open;
        assert_eq!((chat.run_open(false), chat.run_open(true)), (true, false));
        for (limit, total, kept) in [(0, 9000, None), (1, 2, Some(1)), (4, 5, Some(2))] {
            chat.fold_lines = limit;
            assert_eq!(chat.fold(total), kept);
        }
    }

    #[test]
    fn limit_and_nucleus_options_fall_back_to_sane_values() {
        let (settings, faults) = parse(&document(json!({
            "limits": { "message": "  ", "grace_minutes": 5, "refresh_minutes": 0.2, "warn_percent": 400 },
            "nucleus": { "decide_minutes": 0, "profile": "old" },
            "workspaces": { "w": { "nucleus": { "decide_minutes": 5 } } }
        })));
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(settings.limits.message(), LIMIT_MESSAGE);
        assert_eq!(settings.limits.grace().as_secs(), 300);
        assert_eq!(settings.limits.high(), 100);
        assert_eq!(settings.limits.refresh().as_secs(), 60);
        assert_eq!(LimitSettings::default().refresh().as_secs(), 300);
        assert_eq!(settings.nucleus.decide_after().as_secs(), 30);
        assert_eq!(NucleusSettings::default().decide_after().as_secs(), 120);
    }

    #[test]
    fn only_replies_are_off_until_the_file_turns_them_on() {
        let alerts = |json: Value| Event::ALL.map(|event| read(json.clone()).notify.alert(event));
        let usual = Event::ALL.map(|event| if event == Event::Reply { Alert::Off } else { Alert::Sound });
        assert_eq!(alerts(json!({})), usual);
        assert_eq!(alerts(json!({"notify": {"events": {"reply": null}}})), usual);
        assert_eq!(alerts(json!({"notify": {"events": {"reply": "sound"}}})), [Alert::Sound; 8]);
        let quiet = read(json!({"notify": {"events": {"bell": "off"}}})).notify;
        assert_eq!([Event::Bell, Event::Reply].map(|event| quiet.alert(event)), [Alert::Off; 2]);
    }

    #[test]
    fn an_event_that_is_not_in_the_file_has_banner_and_sound() {
        let notify: NotifySettings = serde_json::from_str(r#"{"events": {"bell": "off", "reply": "silent"}}"#).unwrap();
        let heard = [Event::Bell, Event::Reply, Event::Review].map(|event| notify.alert(event));
        assert_eq!(heard, [Alert::Off, Alert::Silent, Alert::Sound]);
        assert_eq!((notify.when, notify.text, notify.badge), (NotifyWhen::TabHidden, true, true));
    }

    #[test]
    fn workspaces_override_only_what_they_may() {
        let settings = read(json!({
            "restore_tabs": false,
            "nucleus": {"prompt": "global", "agents": ["claude"]},
            "workspaces": {
                "w": {"name": "Work", "auto_ping": false, "shells": [], "restore_tabs": null},
                "bad": {"auto_ping": "yes", "restore_tabs": true},
                "n": {"nucleus": {"prompt": "Work only", "agents": null}},
                "f": {"nucleus": {"features": {"land": false}}},
            },
        }));
        let (work, faults) = settings.resolve("w");
        assert!(faults.is_empty() && !work.auto_ping && work.restore_tabs && work.workspaces.is_empty());
        assert!(settings.resolve("other").0.auto_ping);
        assert!(settings.overrides("w", &["auto_ping"]) && !settings.overrides("w", &["notifications"]));
        let (bad, faults) = settings.resolve("bad");
        assert!(bad.auto_ping && bad.restore_tabs);
        assert_eq!(faults[0].path, ["workspaces", "bad", "auto_ping"]);
        let nucleus = settings.resolve("n").0.nucleus;
        assert_eq!((nucleus.prompt.as_str(), nucleus.agents), ("Work only", None));
        assert_eq!(settings.resolve("w").0.nucleus.agents, Some(vec!["claude".into()]));
        let features = settings.resolve("f").0.nucleus;
        assert!(!features.on(Feature::Land) && features.on(Feature::Worktrees));
        for feature in Feature::ALL {
            assert_eq!(serde_json::to_value(feature).unwrap(), feature.key());
        }
    }

    #[test]
    fn a_theme_for_each_mode_falls_back_to_the_pair() {
        let sides = |json: Value| {
            let settings = read(json);
            [settings.theme_id(true).to_string(), settings.theme_id(false).to_string()]
        };
        assert_eq!(sides(json!({})), ["nucli-dark", "nucli-light"]);
        assert_eq!(sides(json!({"theme": "nucli-amber"})), ["nucli-amber", "nucli-amber"]);
        assert_eq!(sides(json!({"theme": "vitesse", "theme_dark": "nucli-amber"})), ["nucli-amber", "vitesse-light"]);
        let mut file = document(json!({"theme": "vitesse", "font_size": 14}));
        forget_value(&mut file, &["theme_dark"], false);
        assert_eq!(Value::Object(file), json!({"font_size": 14, "theme_light": "vitesse-light"}));
        let mut layer = document(json!({"theme": "nucli"}));
        forget_value(&mut layer, &["theme_light"], true);
        assert_eq!(Value::Object(layer), json!({"theme_dark": "nucli-dark"}));
        assert_eq!(default_value(&["theme_dark"]), "nucli-dark");
    }

    #[test]
    fn a_project_adds_its_own_layer() {
        let settings = read(json!({
            "env": {"PORT": "3000", "MODE": "dev"},
            "worktrees": {"copy": [".env"], "land": "merge"},
            "projects": {
                "/work/shop": {
                    "env": {"PORT": "4000"},
                    "tabs": {"default_agent": "codex", "position": "next"},
                    "worktrees": {"copy": [".env", "certs"], "setup": "npm ci"},
                    "font_size": 20,
                },
                "/work/api": {"worktrees": {"land": "sideways", "keep_branch": true}},
            },
        }));
        let project = |path: &str| settings.layered(settings.projects.get(path), Layer::Project, path);
        let (shop, faults) = project("/work/shop");
        assert!(faults.is_empty() && shop.projects.is_empty());
        assert_eq!((shop.env["PORT"].as_str(), shop.env["MODE"].as_str()), ("4000", "dev"));
        assert_eq!((shop.worktrees.copy.len(), shop.worktrees.setup.as_str()), (2, "npm ci"));
        assert_eq!((shop.worktrees.land, shop.tabs.default_agent.as_deref()), (LandWith::Merge, Some("codex")));
        assert_eq!((shop.tabs.position, shop.font_size), (TabPosition::End, 13.0));
        let (api, faults) = project("/work/api");
        assert_eq!(faults[0].path, ["projects", "/work/api", "worktrees", "land"]);
        assert!(api.worktrees.land == LandWith::Merge && api.worktrees.keep_branch);
        assert_eq!(project("/work/other").0.worktrees.copy, [".env"]);
        assert_eq!(settings.resolve("w").0.worktrees.setup, "");
        let mut file = Document::new();
        let scope = project_scope(Path::new("/work/shop"));
        change_layer(&mut file, &scope, None, |layer| put(layer, &["worktrees", "setup"], json!("make")));
        assert_eq!(Value::Object(file.clone()), json!({"projects": {"/work/shop": {"worktrees": {"setup": "make"}}}}));
        change_layer(&mut file, &scope, None, |layer| remove_path(layer, &["worktrees", "setup"]));
        assert!(file.is_empty());
    }

    #[test]
    fn a_renamed_shell_stays_the_default() {
        let own = json!({"name": "Work", "tabs": {"default_shell": "zsh"}});
        let mut file = document(json!({
            "shells": [{"name": "zsh", "path": "/bin/sh"}, {"name": "fish", "path": "/bin/fish"}],
            "tabs": {"default_shell": "fish"},
            "workspaces": {"w": own}
        }));
        rename_shell_in(&mut file, "zsh", "main");
        assert_eq!(file["shells"][0]["name"], "main");
        assert_eq!(file["tabs"]["default_shell"], "fish");
        assert_eq!(file["workspaces"]["w"]["tabs"]["default_shell"], "main");
    }

    #[test]
    fn asks_before_quitting_as_chosen() {
        let asks =
            |mode: ConfirmQuit| [mode.asks(0, false), mode.asks(2, false), mode.asks(0, true), mode.asks(2, true)];
        assert_eq!(asks(ConfirmQuit::Never), [false; 4]);
        assert_eq!(asks(ConfirmQuit::Working), [false, true, false, true]);
        assert_eq!(asks(ConfirmQuit::Always), [true, true, false, true]);
    }

    #[test]
    fn a_picked_theme_fills_the_mode_in_use() {
        let mut file = document(json!({"theme_light": "vitesse-light"}));
        place_theme(&mut file, None, "nucli-amber", true);
        assert_eq!(Value::Object(file.clone()), json!({"theme_light": "vitesse-light", "theme_dark": "nucli-amber"}));
        place_theme(&mut file, Some(("w", Some("Work".into()))), "vitesse", true);
        let own = json!({"theme_dark": "vitesse-dark", "theme_light": "vitesse-light", "name": "Work"});
        assert_eq!(file["workspaces"]["w"], own);
        place_theme(&mut file, None, "nucli", true);
        assert_eq!(Value::Object(file), json!({"theme": "nucli", "workspaces": {"w": own}}));
    }

    #[test]
    fn a_program_that_fails_at_once_keeps_its_tab() {
        let tabs = |mode| TabSettings { close_on_exit: mode, ..Default::default() };
        let (short, long) = (std::time::Duration::from_secs(1), std::time::Duration::from_secs(60));
        let closes = |mode, code, ran| tabs(mode).closes(code, ran);
        assert!(closes(CloseOnExit::Success, Some(0), short) && !closes(CloseOnExit::Success, Some(1), long));
        assert!(closes(CloseOnExit::Always, Some(1), long) && closes(CloseOnExit::Always, None, long));
        assert!(!closes(CloseOnExit::Always, Some(127), short) && !closes(CloseOnExit::Never, Some(0), long));
    }

    #[test]
    fn a_change_keeps_the_rest_of_the_file() {
        let mut file = document(json!({
            "future": {"on": true},
            "line_height": 1.3,
            "font_size": 14,
            "uplink": {"port": 47100, "later": 1},
            "agents": [{"name": "a", "executable": "claude", "later": [1]}],
        }));
        let before = parse(&file).0;
        let mut after = before.clone();
        after.font_size = 15.0;
        after.uplink.share = false;
        after.agents[0].name = "b".into();
        difference(&mut file, &before, &after);
        let expected = json!({
            "future": {"on": true},
            "line_height": 1.3,
            "font_size": 15.0,
            "uplink": {"port": 47100, "later": 1, "share": false},
            "agents": [{"name": "b", "executable": "claude", "later": [1]}],
        });
        assert_eq!(serde_json::to_string(&file).unwrap(), serde_json::to_string(&expected).unwrap());
    }

    #[test]
    fn a_wrong_value_falls_back_alone() {
        let (settings, faults) = parse(&document(json!({
            "font_size": "big",
            "ligatures": false,
            "agents": [{"name": "a"}],
            "uplink": {"port": -1, "name": "studio"},
        })));
        assert!(settings.font_size == 13.0 && !settings.ligatures && settings.agents.is_empty());
        assert_eq!((settings.uplink.port, settings.uplink.name.as_str()), (UPLINK_PORT, "studio"));
        let paths: Vec<String> = faults.iter().map(|fault| fault.path.join(".")).collect();
        assert_eq!(paths, ["font_size", "agents", "uplink.port"]);
        assert!(SettingsError { unreadable: None, faults: faults.clone() }.hides_agents());
        assert!(!SettingsError { unreadable: None, faults: faults[..1].to_vec() }.hides_agents());
        let before = document(json!({"agents": [{"name": "a"}]}));
        let overwritten = document(json!({"agents": [{"name": "b", "executable": "b"}]}));
        assert!(overwrites(&faults[1], &before, &overwritten));
        assert!(!overwrites(&faults[1], &before, &Document::new()));
        assert!(!overwrites(&faults[1], &before, &before));
    }

    #[test]
    fn a_removed_name_grants_nothing_to_a_later_profile() {
        let allowed = json!(["claude-personal"]);
        for removed in [json!({ "agents": [] }), json!({}), json!({ "agents": [{"name": "spare"}] })] {
            let mut file = document(removed);
            file.insert("nucleus".into(), json!({ "agents": allowed }));
            identify(&mut file);
            file.insert("agents".into(), json!([{"name": "claude-personal"}]));
            assert!(identify(&mut file));
            assert_ne!(file["agents"][0]["id"], json!("claude-personal"));
        }
    }

    #[test]
    fn numbers_old_agents_by_their_names_once() {
        let mut old = document(json!({ "agents": [{"name": "work"}, {"name": "work"}, {"name": "spare"}] }));
        assert!(identify(&mut old));
        assert_eq!((&old["agents"][0]["id"], &old["agents"][2]["id"]), (&json!("work"), &json!("spare")));
        assert_ne!(old["agents"][1]["id"], json!("work"));
        assert!(!identify(&mut old));

        let mut later = document(json!({ "agents": [{"id": "x", "name": "a"}, {"name": "gone"}, {"id": "x"}] }));
        assert!(identify(&mut later));
        assert_ne!(later["agents"][1]["id"], json!("gone"));
        assert_ne!(later["agents"][2]["id"], json!("x"));
    }

    #[test]
    fn a_workspace_hides_its_own_agents() {
        let settings = read(json!({
            "agents": [{"id": "a", "name": "a", "executable": "claude"}, {"id": "b", "name": "b", "executable": "codex"}],
            "hidden_agents": ["a"],
            "workspaces": {"w": {"hidden_agents": ["b"]}},
        }));
        let names = |settings: &Settings| settings.offered().map(|agent| agent.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&settings), ["b"]);
        assert_eq!(names(&settings.resolve("w").0), ["a"]);
    }

    #[test]
    fn sets_and_inherits_by_path() {
        let mut file = Document::new();
        change_layer(&mut file, "w", Some("Work".into()), |layer| {
            put(layer, &["nucleus", "features", "land"], json!(false));
            put(layer, &["auto_ping"], json!(false));
        });
        assert_eq!(
            Value::Object(file.clone()),
            json!({"workspaces": {"w": {
                "nucleus": {"features": {"land": false}}, "auto_ping": false, "name": "Work"
            }}})
        );
        change_layer(&mut file, "w", None, |layer| remove_path(layer, &["nucleus", "features", "land"]));
        assert_eq!(Value::Object(file.clone()), json!({"workspaces": {"w": {"auto_ping": false, "name": "Work"}}}));
        change_layer(&mut file, "w", None, |layer| remove_path(layer, &["auto_ping"]));
        assert!(file.is_empty());
    }
}
