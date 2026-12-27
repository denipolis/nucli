use std::path::PathBuf;
use std::sync::Arc;

use nucli_core::session::Activity;
use nucli_core::uplink::devices::write_private;
use nucli_core::uplink::protocol::{Catalog, RemoteChat, RemoteTab};
use nucli_core::uplink::wire::{self, Key};
use serde::{Deserialize, Serialize};

use crate::prefs;

const CHATS: usize = 30;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Kept {
    pub at: u64,
    pub control: bool,
    pub catalog: Arc<Catalog>,
}

fn folder(key: &Key) -> PathBuf {
    prefs::dir().join("kept").join(wire::encode_key(key))
}

fn chat_file(key: &Key, tab: &str) -> Option<PathBuf> {
    let plain = !tab.is_empty() && tab.len() <= 80 && tab.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| folder(key).join("chats").join(format!("{tab}.json")))
}

fn rest(tab: &mut RemoteTab) {
    if tab.running && tab.activity == Activity::Working {
        tab.activity = Activity::Idle;
        tab.idle = None;
        tab.error = None;
        tab.notice = Some("was working".into());
    }
}

impl Kept {
    pub fn new(mut catalog: Catalog, at: u64) -> Kept {
        let control = std::mem::take(&mut catalog.control);
        catalog.keep_awake = None;
        catalog.tabs.iter_mut().for_each(rest);
        for nucleus in catalog.workspaces.iter_mut().filter_map(|workspace| workspace.nucleus.as_mut()) {
            nucleus.starting = false;
            nucleus.tab.iter_mut().for_each(rest);
        }
        Kept { at, control, catalog: Arc::new(catalog) }
    }

    pub fn load(key: &Key) -> Option<Kept> {
        serde_json::from_slice(&std::fs::read(folder(key).join("state.json")).ok()?).ok()
    }

    pub fn save(&self, key: &Key) {
        if let Ok(text) = serde_json::to_vec(self) {
            let _ = write_private(&folder(key).join("state.json"), &text);
        }
    }
}

pub fn forget(key: &Key) {
    let _ = std::fs::remove_dir_all(folder(key));
}

pub fn chat(key: &Key, tab: &str) -> Option<RemoteChat> {
    serde_json::from_slice(&std::fs::read(chat_file(key, tab)?).ok()?).ok()
}

pub fn save_chat(key: &Key, tab: &str, chat: &RemoteChat) {
    let Some(path) = chat_file(key, tab) else { return };
    let Ok(text) = serde_json::to_vec(chat) else { return };
    let _ = write_private(&path, &text);
    let Some(files) = path.parent().and_then(|folder| std::fs::read_dir(folder).ok()) else { return };
    let mut files: Vec<_> =
        files.flatten().filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file.path()))).collect();
    files.sort();
    for (_, old) in files.iter().rev().skip(CHATS) {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_seen_without_promising_more() {
        let tab = |activity| RemoteTab { running: true, activity, ..Default::default() };
        let tabs = vec![tab(Activity::Working), tab(Activity::Waiting)];
        let kept = Kept::new(Catalog { tabs, control: true, keep_awake: Some(true), ..Default::default() }, 5);
        assert!(kept.control && !kept.catalog.control && kept.catalog.keep_awake.is_none());
        assert_eq!(kept.catalog.tabs[0].activity, Activity::Idle);
        assert_eq!(kept.catalog.tabs[0].notice.as_deref(), Some("was working"));
        assert_eq!(kept.catalog.tabs[1].activity, Activity::Waiting);
        let read: Kept = serde_json::from_slice(&serde_json::to_vec(&kept).unwrap()).unwrap();
        assert_eq!((read.at, read.catalog), (5, kept.catalog));
    }

    #[test]
    fn a_tab_cannot_name_a_file_elsewhere() {
        assert!(chat_file(&[1; 32], "../../settings").is_none());
        assert!(chat_file(&[1; 32], "").is_none());
        assert!(chat_file(&[1; 32], "3f2a-11").is_some());
    }
}
