use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::paths;
use crate::session::Kind;
use crate::settings_list::Page;
use crate::theme::ItemColor;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Projects,
    Agents,
    History,
    Uplink,
    Files,
    Search,
    Changes,
    Commits,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Dock {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Panel {
    pub views: Vec<View>,
    pub active: View,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default = "one")]
    pub weight: f32,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Stack {
    pub size: f32,
    pub panels: Vec<Panel>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Docks {
    pub left: Vec<Stack>,
    pub right: Vec<Stack>,
    pub top: Vec<Stack>,
    pub bottom: Vec<Stack>,
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Ui {
    pub docks: Docks,
    pub settings_page: Page,
    pub find: crate::find::Options,
    pub search: crate::search::Options,
    pub formatted: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Ui {
            docks: Docks::default(),
            settings_page: Page::General,
            find: crate::find::Options::default(),
            search: crate::search::Options::default(),
            formatted: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct WindowState {
    pub bounds: Option<[f32; 4]>,
    pub terminal_height: f32,
}

impl Default for WindowState {
    fn default() -> Self {
        WindowState { bounds: None, terminal_height: 240.0 }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct SavedTab {
    pub id: String,
    pub kind: Option<Kind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<ItemColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uplink: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub supervised: bool,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::posts::readable")]
    pub guest: Option<crate::posts::End>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launched_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Worktree>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<nucli_core::react::Kept>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle: Option<SystemTime>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Waiting {
    pub text: String,
    pub at: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ProjectFile {
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<ItemColor>,
    pub collapsed: bool,
    pub tabs: Vec<SavedTab>,
    pub terminals: Vec<SavedTab>,
    pub active_tab: Option<String>,
    pub terminal_shown: bool,
    #[serde(skip_serializing)]
    pub open_files: Vec<String>,
    #[serde(skip_serializing)]
    pub active_file: Option<String>,
    pub file_groups: Vec<FileGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_layout: Option<Layout>,
    pub focused_group: Option<String>,
    pub file_shown: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub languages: std::collections::BTreeMap<String, String>,
    pub recent_files: Vec<String>,
    pub last_launcher: Option<String>,
    pub last_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_shell: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uplink: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct FileGroup {
    pub id: String,
    pub files: Vec<String>,
    pub active: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum Selected {
    Project(PathBuf),
    Tab(String),
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "axis", rename_all = "lowercase")]
pub enum Layout {
    Pane { tab: String },
    Row { children: Vec<Layout> },
    Column { children: Vec<Layout> },
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct WorkspaceFile {
    pub id: String,
    pub name: String,
    pub closed: bool,
    pub window: WindowState,
    pub selected: Option<Selected>,
    pub projects: Vec<ProjectFile>,
    pub scratch: ProjectFile,
    pub layouts: Vec<Layout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uplink: Option<bool>,
    #[serde(skip_serializing_if = "NucleusFile::is_empty")]
    pub nucleus: NucleusFile,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct NucleusFile {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab: Option<SavedTab>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub terminal_collapsed: bool,
    #[serde(skip_serializing_if = "crate::nucleus::Continuity::is_empty")]
    pub continuity: crate::nucleus::Continuity,
    #[serde(skip_serializing_if = "crate::nucleus::Continuity::is_empty")]
    pub earlier: crate::nucleus::Continuity,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ideas: Vec<crate::ideas::Idea>,
    #[serde(skip_serializing_if = "is_zero")]
    pub version: u32,
}

impl WorkspaceFile {
    pub fn forget_cuts(&mut self) {
        let projects = self.projects.iter_mut().chain([&mut self.scratch]);
        let tabs = projects.flat_map(|project| project.tabs.iter_mut()).chain(&mut self.nucleus.tab);
        tabs.for_each(|tab| tab.cut = None);
    }
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    #[default]
    Right,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Note {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<PathBuf>,
    pub side: Side,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<ItemColor>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub groups: std::collections::BTreeMap<String, bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 2]>,
    #[serde(skip)]
    pub checks: BTreeMap<String, Check>,
    #[serde(skip)]
    pub hosted: Option<Hosted>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Hosted {
    pub latest: Option<String>,
    pub decides: Option<std::time::Duration>,
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    Pending,
    Rejected(String, std::time::Instant),
}

impl NucleusFile {
    fn is_empty(&self) -> bool {
        *self == NucleusFile::default()
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteFile {
    pub id: String,
    pub name: String,
    pub key: String,
    pub device: String,
    pub workspace: String,
    pub closed: bool,
    pub nucleus: bool,
    pub window: WindowState,
    pub selected: Option<Selected>,
    pub projects: Vec<ProjectFile>,
    pub scratch: ProjectFile,
    pub layouts: Vec<Layout>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct StateFile {
    pub workspaces: Vec<WorkspaceFile>,
    pub remotes: Vec<RemoteFile>,
    pub last_launcher: Option<String>,
    pub last_agent: Option<String>,
    pub last_shell: Option<String>,
    pub last_folder: Option<PathBuf>,
    pub last_workspace: Option<String>,
    pub ui: Ui,
    pub open_with: BTreeMap<String, Vec<String>>,
    pub skip_close_confirm_until: u64,
    pub picks: crate::picks::Picks,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_awake: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<crate::posts::Waiting>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub led: Vec<crate::posts::Led>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub marks: BTreeMap<PathBuf, bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remote_notifications: Vec<(String, bool)>,
}

impl SavedTab {
    pub fn led(&self) -> bool {
        self.supervised || self.guest.is_some()
    }
}

impl StateFile {
    pub fn read() -> Option<StateFile> {
        let text = std::fs::read_to_string(paths::state_file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn write(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = paths::write_atomic(&paths::state_file(), json.as_bytes());
        }
    }
}

pub fn scrollback_file(id: &str) -> PathBuf {
    paths::scrollback_dir().join(format!("{id}.txt"))
}

pub fn read_scrollback(id: &str) -> Option<String> {
    std::fs::read_to_string(scrollback_file(id)).ok()
}

pub fn prune_scrollback(state: &StateFile) {
    let keep: std::collections::HashSet<String> = state
        .workspaces
        .iter()
        .flat_map(|workspace| workspace.projects.iter().chain(std::iter::once(&workspace.scratch)))
        .flat_map(|project| project.tabs.iter().chain(&project.terminals))
        .map(|tab| format!("{}.txt", tab.id))
        .collect();
    let Ok(entries) = std::fs::read_dir(paths::scrollback_dir()) else { return };
    for entry in entries.flatten() {
        if !keep.contains(&entry.file_name().to_string_lossy().into_owned()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips() {
        let state = StateFile {
            workspaces: vec![WorkspaceFile {
                id: "a".into(),
                name: "Personal".into(),
                selected: Some(Selected::Tab("t".into())),
                layouts: vec![Layout::Row {
                    children: vec![Layout::Pane { tab: "t".into() }, Layout::Pane { tab: "u".into() }],
                }],
                projects: vec![ProjectFile {
                    path: "/tmp/x".into(),
                    tabs: vec![SavedTab {
                        id: "t".into(),
                        kind: Some(Kind::Agent),
                        launched_by: Some("parent".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(serde_json::from_str::<StateFile>(&json).unwrap(), state);
        assert_eq!(serde_json::from_str::<StateFile>("{}").unwrap(), StateFile::default());
    }
}
