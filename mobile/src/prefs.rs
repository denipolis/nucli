use std::path::PathBuf;

use gpui::{App, Global};
use serde::{Deserialize, Serialize};

use crate::home::Section;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Prefs {
    pub name: String,
    pub appearance: Appearance,
    pub theme: String,
    pub font_size: f32,
    #[serde(rename = "text_size")]
    pub ui_font_size: f32,
    pub onboarded: bool,
    pub agent: String,
    pub shell: String,
    pub notifications: bool,
    pub formatted: bool,
    pub computer: String,
    pub workspace: String,
    pub section: Section,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            name: if cfg!(target_os = "ios") { "iPhone" } else { "Nucli Uplink" }.into(),
            appearance: Appearance::System,
            theme: "nucli".into(),
            font_size: 13.0,
            ui_font_size: 15.0,
            onboarded: false,
            agent: String::new(),
            shell: String::new(),
            notifications: true,
            formatted: true,
            computer: String::new(),
            workspace: String::new(),
            section: Section::default(),
        }
    }
}

impl Global for Prefs {}

pub const FONT_SIZES: [f32; 7] = [10.0, 11.0, 12.0, 13.0, 14.0, 16.0, 18.0];
pub const UI_FONT_SIZES: [f32; 7] = [12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 19.0];

pub fn stepped(sizes: &[f32], size: f32, delta: isize) -> f32 {
    let index = sizes.iter().position(|value| *value >= size).unwrap_or(sizes.len() / 2) as isize;
    sizes[(index + delta).clamp(0, sizes.len() as isize - 1) as usize]
}

pub fn dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("nucli-uplink-test-{}", std::process::id()));
    }
    let folder = if cfg!(debug_assertions) { "Nucli Uplink Dev" } else { "Nucli Uplink" };
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join(folder)
}

fn file() -> PathBuf {
    dir().join("settings.json")
}

pub fn load() -> Prefs {
    std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

pub fn get(cx: &App) -> &Prefs {
    cx.global::<Prefs>()
}

pub fn update(cx: &mut App, change: impl FnOnce(&mut Prefs)) {
    let mut prefs = get(cx).clone();
    change(&mut prefs);
    if let Ok(text) = serde_json::to_string_pretty(&prefs) {
        let _ = std::fs::create_dir_all(dir());
        let _ = std::fs::write(file(), format!("{text}\n"));
    }
    cx.set_global(prefs);
    crate::ui::dress(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_within_the_sizes() {
        assert_eq!(stepped(&UI_FONT_SIZES, 13.0, -1), 12.0);
        assert_eq!(stepped(&UI_FONT_SIZES, 17.0, 1), 19.0);
        assert_eq!(stepped(&UI_FONT_SIZES, 12.0, -1), 12.0);
        assert_eq!(stepped(&UI_FONT_SIZES, 19.0, 1), 19.0);
    }
}
