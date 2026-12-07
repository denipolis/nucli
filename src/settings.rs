use gpui::{App, Global};
use serde::{Deserialize, Serialize};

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
}

pub fn get(cx: &App) -> &Settings {
    cx.global::<Settings>()
}

pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let mut settings = cx.global::<Settings>().clone();
    change(&mut settings);
    if !cx.has_global::<crate::onboarding::Active>() {
        settings.write();
    }
    cx.set_global(settings);
}

pub fn reload(cx: &mut App) {
    match Settings::read() {
        Ok(Some(settings)) => {
            if &settings != cx.global::<Settings>() {
                cx.set_global(settings);
            }
            cx.set_global(SettingsError(None));
        }
        Ok(None) => cx.set_global(SettingsError(None)),
        Err(error) => cx.set_global(SettingsError(Some(error))),
    }
}
