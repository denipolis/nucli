use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use gpui::{App, Global};
use nucli_core::notice::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agents::{AgentProfile, ShellProfile};
use crate::paths;
use crate::settings_list::{self, Reach};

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
            events: Event::ALL.into_iter().map(|event| (event, Alert::Sound)).collect(),
        }
    }
}

impl NotifySettings {
    pub fn alert(&self, event: Event) -> Alert {
        self.events.get(&event).copied().unwrap_or_default()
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

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TabSettings {
    pub default_agent: Option<String>,
}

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

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct UplinkSettings {
    pub enabled: bool,
    pub name: String,
    pub port: u16,
    pub share: bool,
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
            excluded_networks: Vec::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct NucleusSettings {
    pub prompt: String,
    pub features: BTreeMap<Feature, bool>,
    pub agents: Option<Vec<String>>,
    pub default_agent: Option<String>,
    pub models: BTreeMap<String, Vec<String>>,
    pub model: String,
    pub fork_profile: Option<String>,
    pub fork_model: Option<String>,
}

impl Default for NucleusSettings {
    fn default() -> Self {
        NucleusSettings {
            prompt: String::new(),
            features: Feature::ALL.into_iter().map(|feature| (feature, true)).collect(),
            agents: None,
            default_agent: None,
            models: BTreeMap::new(),
            model: String::new(),
            fork_profile: None,
            fork_model: None,
        }
    }
}

impl NucleusSettings {
    pub fn on(&self, feature: Feature) -> bool {
        self.features.get(&feature).copied().unwrap_or(true)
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
        sysinfo::System::host_name()
            .ok()
            .map(|host| host.trim_end_matches(".local").to_string())
            .filter(|host| !host.is_empty())
            .unwrap_or_else(|| "Nucli".into())
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub appearance: Appearance,
    pub font: String,
    pub font_size: f32,
    pub ui_font_size: f32,
    pub line_height: f32,
    pub cursor: CursorShape,
    pub cursor_blink: bool,
    pub ligatures: bool,
    pub breadcrumb_icons: bool,
    pub breadcrumb_symbols: bool,
    pub restore_tabs: bool,
    pub notifications: bool,
    pub notify: NotifySettings,
    pub agent_chat: bool,
    pub status_chips: StatusChips,
    pub hidden_chips: Vec<String>,
    pub chip_order: Vec<String>,
    pub usage_limits: bool,
    pub auto_ping: bool,
    pub auto_update: AutoUpdate,
    pub agents: Vec<AgentProfile>,
    pub hidden_agents: Vec<String>,
    pub tabs: TabSettings,
    pub shells: Vec<ShellProfile>,
    pub terminal: TerminalSettings,
    pub env: BTreeMap<String, String>,
    pub uplink: UplinkSettings,
    pub nucleus: NucleusSettings,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, Map<String, Value>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "nucli".into(),
            appearance: Appearance::System,
            font: FONT.into(),
            font_size: 13.0,
            ui_font_size: 13.0,
            line_height: NATURAL_LINE_HEIGHT,
            cursor: CursorShape::Block,
            cursor_blink: true,
            ligatures: true,
            breadcrumb_icons: true,
            breadcrumb_symbols: true,
            restore_tabs: true,
            notifications: true,
            notify: NotifySettings::default(),
            agent_chat: true,
            status_chips: StatusChips::Focused,
            hidden_chips: Vec::new(),
            chip_order: Vec::new(),
            usage_limits: false,
            auto_ping: true,
            auto_update: AutoUpdate::Notify,
            agents: Vec::new(),
            hidden_agents: Vec::new(),
            tabs: TabSettings::default(),
            shells: Vec::new(),
            terminal: TerminalSettings::default(),
            env: BTreeMap::new(),
            uplink: UplinkSettings::default(),
            nucleus: NucleusSettings::default(),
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
    pub fn text(&self) -> Option<String> {
        self.unreadable.clone().or_else(|| {
            let fault = self.faults.first()?;
            Some(format!("settings.json: {}: {}", fault.path.join("."), fault.message))
        })
    }
}

pub const FONT: &str = nucli_core::fonts::FAMILY;
pub const NATURAL_LINE_HEIGHT: f32 = 1.3;

type Document = Map<String, Value>;

static DEFAULTS: LazyLock<Value> = LazyLock::new(|| plain(&Settings::default()));

fn plain(settings: &Settings) -> Value {
    serde_json::to_string(settings).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn read_document() -> Result<Option<Document>, String> {
    match std::fs::read_to_string(paths::settings_file()) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|error| format!("settings.json: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("settings.json: {error}")),
    }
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

    pub fn ui_font_size(&self) -> f32 {
        self.ui_font_size.clamp(8.0, 24.0)
    }

    pub fn line_height(&self) -> f32 {
        self.line_height.clamp(1.0, 2.0)
    }

    pub fn hides(&self, agent: &str) -> bool {
        self.hidden_agents.iter().any(|name| name == agent)
    }

    pub fn offered(&self) -> impl Iterator<Item = &AgentProfile> + Clone {
        self.agents.iter().filter(|profile| profile.is_launchable() && !self.hides(&profile.name))
    }

    fn resolve(&self, workspace: &str) -> (Settings, Vec<Fault>) {
        let mut base = plain(self);
        if let Some(base) = base.as_object_mut() {
            base.shift_remove("workspaces");
        }
        let own = self.workspaces.get(workspace).map(|layer| allowed(layer, "")).unwrap_or_default();
        let (settings, mut faults) = lenient(base, &own);
        for fault in &mut faults {
            fault.path.splice(0..0, ["workspaces".to_string(), workspace.to_string()]);
        }
        (settings, faults)
    }

    fn overrides(&self, workspace: &str, path: &[&str]) -> bool {
        self.workspaces.get(workspace).is_some_and(|layer| find_in(layer, path).is_some())
    }
}

fn allowed(layer: &Document, parent: &str) -> Document {
    let mut kept = Document::new();
    for (key, value) in layer {
        let path = if parent.is_empty() { key.clone() } else { format!("{parent}.{key}") };
        match (settings_list::reach(&path), value) {
            (Reach::Whole, _) => _ = kept.insert(key.clone(), value.clone()),
            (Reach::Part, Value::Object(inner)) => {
                let inner = allowed(inner, &path);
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

fn change_workspace(
    document: &mut Document,
    workspace: &str,
    name: Option<String>,
    change: impl FnOnce(&mut Document),
) {
    let Some(layer) = descend(document, &["workspaces", workspace]) else { return };
    change(layer);
    if layer.keys().all(|key| key == "name") {
        remove_path(document, &["workspaces", workspace]);
    } else if let Some(name) = name {
        layer.insert("name".into(), Value::String(name));
    }
}

fn overwrites(fault: &Fault, before: &Document, after: &Document) -> bool {
    let path: Vec<&str> = fault.path.iter().map(String::as_str).collect();
    let broken = find_in(before, &path);
    broken.is_some_and(Value::is_array) && find_in(after, &path).is_some_and(|value| Some(value) != broken)
}

#[derive(Default)]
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

pub fn install(settings: Settings, cx: &mut App) {
    adopt(settings, SettingsError::default(), cx);
}

fn adopt(settings: Settings, mut error: SettingsError, cx: &mut App) {
    let mut resolved = Resolved { general: plain(&settings), workspaces: HashMap::new() };
    for workspace in settings.workspaces.keys() {
        let (own, faults) = settings.resolve(workspace);
        error.faults.extend(faults);
        let values = plain(&own);
        resolved.workspaces.insert(workspace.clone(), (own, values));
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
        Err(error) => adopt(Settings::default(), SettingsError { unreadable: Some(error), faults: Vec::new() }, cx),
    }
    first
}

pub fn reload(cx: &mut App) {
    match read_document() {
        Ok(Some(document)) => {
            let (settings, faults) = parse(&document);
            adopt(settings, SettingsError { unreadable: None, faults }, cx);
        }
        Ok(None) => cx.set_global(SettingsError::default()),
        Err(error) => cx.set_global(SettingsError { unreadable: Some(error), faults: Vec::new() }),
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

fn beside<'a>(workspace: &str, path: &[&str], cx: &'a App) -> Option<(&'a crate::store::Workspace, Option<bool>)> {
    let state = crate::store::store(cx).read(cx).workspace(workspace)?;
    match path {
        ["notifications"] => Some((state, state.notifications)),
        ["uplink", "share"] => Some((state, state.uplink)),
        _ => None,
    }
}

fn set_beside(workspace: &str, path: &[&str], on: Option<bool>, cx: &mut App) -> bool {
    if beside(workspace, path, cx).is_none() {
        return false;
    }
    crate::store::store(cx).update(cx, |store, cx| {
        if let Some(state) = store.workspace_mut(workspace) {
            if path == ["notifications"] { state.notifications = on } else { state.uplink = on }
        }
        store.changed(cx);
    });
    true
}

pub fn default_value(path: &[&str]) -> Value {
    find(&DEFAULTS, path).cloned().unwrap_or_default()
}

pub fn value(workspace: Option<&str>, path: &[&str], cx: &App) -> Value {
    let Some(resolved) = cx.try_global::<Resolved>() else { return Value::Null };
    let general = || find(&resolved.general, path).cloned().unwrap_or_else(|| default_value(path));
    let Some(workspace) = workspace else { return general() };
    if let Some((_, own)) = beside(workspace, path, cx) {
        return own.map_or_else(general, Value::Bool);
    }
    match resolved.workspaces.get(workspace) {
        Some((_, values)) => find(values, path).cloned().unwrap_or_else(|| default_value(path)),
        None => general(),
    }
}

pub fn is_set(workspace: Option<&str>, path: &[&str], cx: &App) -> bool {
    match workspace {
        None => value(None, path, cx) != default_value(path),
        Some(id) => beside(id, path, cx).map_or_else(|| get(cx).overrides(id, path), |(_, own)| own.is_some()),
    }
}

pub fn fault(workspace: Option<&str>, path: &[&str], cx: &App) -> Option<String> {
    let prefix: Vec<&str> = workspace.map(|id| vec!["workspaces", id]).unwrap_or_default();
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
    if set_beside(workspace, path, value.as_bool(), cx) {
        return true;
    }
    let name = name_of(workspace, cx);
    edit(cx, |document| change_workspace(document, workspace, name, |layer| put(layer, path, value)))
}

pub fn reset(workspace: Option<&str>, path: &[&str], cx: &mut App) -> bool {
    let Some(workspace) = workspace else { return edit(cx, |document| remove_path(document, path)) };
    if set_beside(workspace, path, None, cx) {
        return true;
    }
    edit(cx, |document| change_workspace(document, workspace, None, |layer| remove_path(layer, path)))
}

fn rename_in(list: &mut Value, from: &str, to: &str) {
    let Some(names) = list.as_array_mut() else { return };
    names.retain(|name| name != to);
    names.iter_mut().filter(|name| **name == from).for_each(|name| *name = to.into());
}

fn rename_references(layer: &mut Document, from: &str, to: &str) {
    for path in [&["hidden_agents"][..], &["nucleus", "agents"]] {
        if let Some(list) = find_mut(layer, path) {
            rename_in(list, from, to);
        }
    }
    for path in [["tabs", "default_agent"], ["nucleus", "default_agent"], ["nucleus", "fork_profile"]] {
        if let Some(name) = find_mut(layer, &path).filter(|name| **name == from) {
            *name = to.into();
        }
    }
    if let Some(models) = find_mut(layer, &["nucleus", "models"]).and_then(Value::as_object_mut) {
        models.shift_remove(to);
        if let Some(own) = models.shift_remove(from) {
            models.insert(to.into(), own);
        }
    }
}

fn rename_everywhere(document: &mut Document, from: &str, to: &str) {
    for agent in document.get_mut("agents").and_then(Value::as_array_mut).into_iter().flatten() {
        if agent["name"] == from {
            agent["name"] = to.into();
        }
    }
    rename_references(document, from, to);
    for layer in document.get_mut("workspaces").and_then(Value::as_object_mut).into_iter().flat_map(Map::values_mut) {
        if let Some(layer) = layer.as_object_mut() {
            rename_references(layer, from, to);
        }
    }
}

pub fn rename_agent(from: &str, to: &str, cx: &mut App) -> bool {
    edit(cx, |document| rename_everywhere(document, from, to))
}

pub fn rename(workspace: &str, name: &str, cx: &mut App) {
    if get(cx).workspaces.contains_key(workspace) {
        edit(cx, |document| put(document, &["workspaces", workspace, "name"], Value::String(name.into())));
    }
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

    fn document(json: Value) -> Document {
        json.as_object().cloned().unwrap_or_default()
    }

    fn read(json: Value) -> Settings {
        parse(&document(json)).0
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
        let before = document(json!({"agents": [{"name": "a"}]}));
        let overwritten = document(json!({"agents": [{"name": "b", "executable": "b"}]}));
        assert!(overwrites(&faults[1], &before, &overwritten));
        assert!(!overwrites(&faults[1], &before, &Document::new()));
        assert!(!overwrites(&faults[1], &before, &before));
    }

    #[test]
    fn a_rename_reaches_every_reference() {
        let mut file = document(json!({
            "agents": [
                {"name": "work", "executable": "claude", "later": 1},
                {"name": "spare", "executable": "codex"},
            ],
            "hidden_agents": ["gone", "spare"],
            "tabs": {"default_agent": "work"},
            "nucleus": {
                "agents": ["work", "spare", "gone"],
                "default_agent": "work",
                "fork_profile": "spare",
                "models": {"gone": ["old"], "work": ["opus"]},
            },
            "workspaces": {"w": {
                "hidden_agents": ["work"],
                "tabs": {"default_agent": "spare"},
                "nucleus": {"agents": ["work"], "models": {"work": ["sonnet"]}, "fork_profile": "work"},
            }},
        }));
        rename_everywhere(&mut file, "work", "gone");
        assert_eq!(
            Value::Object(file),
            json!({
                "agents": [
                    {"name": "gone", "executable": "claude", "later": 1},
                    {"name": "spare", "executable": "codex"},
                ],
                "hidden_agents": ["spare"],
                "tabs": {"default_agent": "gone"},
                "nucleus": {
                    "agents": ["gone", "spare"],
                    "default_agent": "gone",
                    "fork_profile": "spare",
                    "models": {"gone": ["opus"]},
                },
                "workspaces": {"w": {
                    "hidden_agents": ["gone"],
                    "tabs": {"default_agent": "spare"},
                    "nucleus": {"agents": ["gone"], "models": {"gone": ["sonnet"]}, "fork_profile": "gone"},
                }},
            })
        );
    }

    #[test]
    fn a_workspace_hides_its_own_agents() {
        let settings = read(json!({
            "agents": [{"name": "a", "executable": "claude"}, {"name": "b", "executable": "codex"}],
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
        change_workspace(&mut file, "w", Some("Work".into()), |layer| {
            put(layer, &["nucleus", "features", "land"], json!(false));
            put(layer, &["auto_ping"], json!(false));
        });
        assert_eq!(
            Value::Object(file.clone()),
            json!({"workspaces": {"w": {
                "nucleus": {"features": {"land": false}}, "auto_ping": false, "name": "Work"
            }}})
        );
        change_workspace(&mut file, "w", None, |layer| remove_path(layer, &["nucleus", "features", "land"]));
        assert_eq!(Value::Object(file.clone()), json!({"workspaces": {"w": {"auto_ping": false, "name": "Work"}}}));
        change_workspace(&mut file, "w", None, |layer| remove_path(layer, &["auto_ping"]));
        assert!(file.is_empty());
    }
}
