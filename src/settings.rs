use std::collections::{BTreeMap, HashMap};

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agents::{AgentProfile, ShellProfile};
use crate::paths;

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

#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq)]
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

    pub fn key(self) -> &'static str {
        match self {
            Feature::OpenProjects => "open_projects",
            Feature::Worktrees => "worktrees",
            Feature::Land => "land",
            Feature::AnswerQuestions => "answer_questions",
            Feature::DecideUnanswered => "decide_unanswered",
            Feature::Reviews => "reviews",
            Feature::CloseFinished => "close_finished",
            Feature::Plan => "plan",
            Feature::TaskNotes => "task_notes",
            Feature::VerifyChecks => "verify_checks",
        }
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
    pub agent_chat: bool,
    pub status_chips: StatusChips,
    pub hidden_chips: Vec<String>,
    pub chip_order: Vec<String>,
    pub usage_limits: bool,
    pub auto_ping: bool,
    pub auto_update: AutoUpdate,
    pub agents: Vec<AgentProfile>,
    pub shells: Vec<ShellProfile>,
    pub uplink: UplinkSettings,
    pub nucleus: NucleusSettings,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, Map<String, Value>>,
}

pub const OVERRIDABLE: [&str; 3] = ["restore_tabs", "auto_ping", "nucleus"];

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
            agent_chat: true,
            status_chips: StatusChips::Focused,
            hidden_chips: Vec::new(),
            chip_order: Vec::new(),
            usage_limits: false,
            auto_ping: true,
            auto_update: AutoUpdate::Notify,
            agents: Vec::new(),
            shells: Vec::new(),
            uplink: UplinkSettings::default(),
            nucleus: NucleusSettings::default(),
            workspaces: BTreeMap::new(),
        }
    }
}

impl Global for Settings {}

#[derive(Default)]
pub struct SettingsError(pub Option<String>);

impl Global for SettingsError {}

pub const FONT: &str = nucli_core::fonts::FAMILY;
pub const NATURAL_LINE_HEIGHT: f32 = 1.3;

impl Settings {
    pub fn read() -> Result<Option<Settings>, String> {
        match std::fs::read_to_string(paths::settings_file()) {
            Ok(text) => serde_json::from_str(&text).map(Some).map_err(|error| format!("settings.json: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("settings.json: {error}")),
        }
    }

    pub fn write(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = paths::write_atomic(&paths::settings_file(), format!("{json}\n").as_bytes());
        }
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

    pub fn resolve(&self, workspace: &str) -> Result<Settings, String> {
        let mut value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        if let Some(base) = value.as_object_mut() {
            base.remove("workspaces");
            for (key, over) in self.workspaces.get(workspace).into_iter().flatten() {
                if OVERRIDABLE.contains(&key.as_str()) {
                    merge(base, key, over);
                }
            }
        }
        serde_json::from_value(value).map_err(|error| format!("settings.json: workspaces.{workspace}: {error}"))
    }

    pub fn overrides(&self, workspace: &str, path: &[&str]) -> bool {
        let mut map = self.workspaces.get(workspace);
        for (index, key) in path.iter().enumerate() {
            match map.and_then(|map| map.get(*key)) {
                Some(_) if index + 1 == path.len() => return true,
                Some(Value::Object(inner)) => map = Some(inner),
                _ => return false,
            }
        }
        false
    }

    pub fn overridden_in(&self, path: &[&str]) -> Vec<String> {
        self.workspaces.keys().filter(|id| self.overrides(id, path)).cloned().collect()
    }
}

fn merge(base: &mut Map<String, Value>, key: &str, over: &Value) {
    match (base.get_mut(key), over) {
        (_, Value::Null) => {
            base.remove(key);
        }
        (Some(Value::Object(inner)), Value::Object(over)) => {
            for (key, value) in over {
                merge(inner, key, value);
            }
        }
        _ => {
            base.insert(key.into(), over.clone());
        }
    }
}

fn record(layer: &mut Map<String, Value>, key: &str, before: &Value, after: &Value) {
    if before == after {
        return;
    }
    let (Value::Object(old), Value::Object(new)) = (before, after) else {
        layer.insert(key.into(), after.clone());
        return;
    };
    let inner = layer.entry(key).or_insert_with(|| Value::Object(Map::new()));
    if !inner.is_object() {
        *inner = Value::Object(Map::new());
    }
    let Value::Object(inner) = inner else { return };
    for key in old.keys().chain(new.keys()) {
        record(inner, key, old.get(key).unwrap_or(&Value::Null), new.get(key).unwrap_or(&Value::Null));
    }
}

fn remove_path(map: &mut Map<String, Value>, path: &[&str]) {
    match path {
        [key] => {
            map.remove(*key);
        }
        [key, rest @ ..] => {
            if let Some(Value::Object(inner)) = map.get_mut(*key) {
                remove_path(inner, rest);
                if inner.is_empty() {
                    map.remove(*key);
                }
            }
        }
        [] => {}
    }
}

fn prune(settings: &mut Settings, workspace: &str) {
    if settings.workspaces.get(workspace).is_some_and(|layer| layer.keys().all(|key| key == "name")) {
        settings.workspaces.remove(workspace);
    }
}

#[derive(Default)]
struct Resolved(HashMap<String, Settings>);

impl Global for Resolved {}

pub fn get(cx: &App) -> &Settings {
    cx.global::<Settings>()
}

pub fn of<'a>(cx: &'a App, workspace: &str) -> &'a Settings {
    cx.try_global::<Resolved>().and_then(|resolved| resolved.0.get(workspace)).unwrap_or_else(|| get(cx))
}

pub fn install(settings: Settings, cx: &mut App) {
    let resolved = settings
        .workspaces
        .keys()
        .filter_map(|workspace| Some((workspace.clone(), settings.resolve(workspace).ok()?)))
        .collect();
    cx.set_global(Resolved(resolved));
    cx.set_global(settings);
}

pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let mut settings = cx.global::<Settings>().clone();
    change(&mut settings);
    if !cx.has_global::<crate::onboarding::Active>() {
        settings.write();
    }
    install(settings, cx);
}

pub fn update_in(workspace: Option<&str>, cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let Some(workspace) = workspace else { return update(cx, change) };
    let mut changed = of(cx, workspace).clone();
    let before = serde_json::to_value(&changed).unwrap_or_default();
    change(&mut changed);
    let after = serde_json::to_value(&changed).unwrap_or_default();
    let name = crate::store::store(cx).read(cx).workspace(workspace).map(|state| state.name.clone());
    update(cx, |settings| {
        let layer = settings.workspaces.entry(workspace.to_string()).or_default();
        for key in OVERRIDABLE {
            record(layer, key, &before[key], &after[key]);
        }
        if let Some(name) = name {
            layer.insert("name".into(), Value::String(name));
        }
        prune(settings, workspace);
    });
}

pub fn inherit(workspace: &str, path: &[&str], cx: &mut App) {
    update(cx, |settings| {
        if let Some(layer) = settings.workspaces.get_mut(workspace) {
            remove_path(layer, path);
        }
        prune(settings, workspace);
    });
}

pub fn rename(workspace: &str, name: &str, cx: &mut App) {
    if get(cx).workspaces.contains_key(workspace) {
        update(cx, |settings| {
            if let Some(layer) = settings.workspaces.get_mut(workspace) {
                layer.insert("name".into(), Value::String(name.into()));
            }
        });
    }
}

pub fn forget(workspace: &str, cx: &mut App) {
    if get(cx).workspaces.contains_key(workspace) {
        update(cx, |settings| {
            settings.workspaces.remove(workspace);
        });
    }
}

pub fn reload(cx: &mut App) {
    match Settings::read() {
        Ok(Some(settings)) => {
            let error = settings.workspaces.keys().find_map(|workspace| settings.resolve(workspace).err());
            if &settings != cx.global::<Settings>() {
                install(settings, cx);
            }
            cx.set_global(SettingsError(error));
        }
        Ok(None) => cx.set_global(SettingsError(None)),
        Err(error) => cx.set_global(SettingsError(Some(error))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(json: Value) -> Map<String, Value> {
        json.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn workspaces_override_only_what_they_may() {
        let old: Settings = serde_json::from_str(r#"{"theme":"x","auto_ping":false}"#).unwrap();
        assert!(old.workspaces.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("workspaces"));
        let mut settings = Settings { auto_ping: true, ..Settings::default() };
        settings.workspaces.insert(
            "w".into(),
            layer(serde_json::json!({"name": "Work", "auto_ping": false, "theme": "other", "restore_tabs": null})),
        );
        settings.restore_tabs = false;
        let work = settings.resolve("w").unwrap();
        assert!(!work.auto_ping && work.restore_tabs);
        assert_eq!(work.theme, settings.theme);
        assert!(work.workspaces.is_empty());
        assert!(settings.resolve("other").unwrap().auto_ping);
        assert!(settings.overrides("w", &["auto_ping"]) && !settings.overrides("w", &["notifications"]));
        assert_eq!(settings.overridden_in(&["auto_ping"]), ["w"]);
        settings.workspaces.insert("bad".into(), layer(serde_json::json!({"auto_ping": "yes"})));
        assert!(settings.resolve("bad").unwrap_err().contains("workspaces.bad"));
        settings.nucleus.prompt = "global".into();
        settings.workspaces.insert("n".into(), layer(serde_json::json!({"nucleus": {"prompt": "Work only"}})));
        assert_eq!(settings.resolve("n").unwrap().nucleus.prompt, "Work only");
        assert_eq!(settings.resolve("w").unwrap().nucleus.prompt, "global");
        settings.workspaces.insert("f".into(), layer(serde_json::json!({"nucleus": {"features": {"land": false}}})));
        let features = settings.resolve("f").unwrap().nucleus;
        assert!(!features.on(Feature::Land) && features.on(Feature::Worktrees));
        for feature in Feature::ALL {
            assert_eq!(serde_json::to_value(feature).unwrap(), feature.key());
        }
    }

    #[test]
    fn records_a_change_as_an_override_and_inherits_again() {
        let before = serde_json::json!({"auto_ping": true, "nested": {"a": 1, "b": 2}});
        let after = serde_json::json!({"auto_ping": false, "nested": {"a": 1, "b": 3}});
        let mut own = Map::new();
        for key in ["auto_ping", "nested"] {
            record(&mut own, key, &before[key], &after[key]);
        }
        assert_eq!(Value::Object(own.clone()), serde_json::json!({"auto_ping": false, "nested": {"b": 3}}));
        remove_path(&mut own, &["nested", "b"]);
        assert_eq!(Value::Object(own.clone()), serde_json::json!({"auto_ping": false}));
        let mut settings = Settings::default();
        own.insert("name".into(), "Work".into());
        remove_path(&mut own, &["auto_ping"]);
        settings.workspaces.insert("w".into(), own);
        prune(&mut settings, "w");
        assert!(settings.workspaces.is_empty());
    }
}
