use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, Context};
use serde::{Deserialize, Serialize};

use crate::handover;
use crate::pack::Manifest;
use crate::session::{Activity, Kind};
use crate::settings;
use crate::uplink::protocol::{NETWORK_PROTOCOL, RemoteTab, Request, Response, Step};
use crate::uplink::wire::{self, Key};
use crate::uplink::{Uplink, plain_id};

const LIMIT: u64 = 100000000;
const EVERY: Duration = Duration::from_secs(5 * 60);
const MOST: usize = 30;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Kept {
    pub computer: String,
    pub tab: String,
    pub at: u64,
    pub manifest: Manifest,
}

fn folder() -> PathBuf {
    handover::shelf().join("standby")
}

fn fine(tab: &str) -> bool {
    (4..=64).contains(&tab.len()) && tab.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

impl Kept {
    pub fn file(&self) -> PathBuf {
        folder().join(format!("{}.tar", self.tab))
    }

    fn card(&self) -> PathBuf {
        folder().join(format!("{}.json", self.tab))
    }

    pub fn age(&self) -> String {
        crate::history::relative_age(UNIX_EPOCH + Duration::from_secs(self.at))
    }
}

pub fn all() -> Vec<Kept> {
    let entries = std::fs::read_dir(folder()).into_iter().flatten().flatten().map(|entry| entry.path());
    let cards = entries.filter(|path| path.extension().is_some_and(|kind| kind == "json"));
    let mut all: Vec<Kept> = cards
        .filter_map(|path| serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok())
        .filter(|kept: &Kept| fine(&kept.tab) && kept.file().is_file())
        .collect();
    all.sort_by_key(|kept| std::cmp::Reverse(kept.at));
    all
}

pub fn find(tab: &str) -> Option<Kept> {
    let tab = plain_id(tab);
    let mut found = all().into_iter().filter(|kept| tab.len() >= 4 && kept.tab.starts_with(tab));
    found.next().filter(|_| found.next().is_none())
}

pub fn forget(kept: &Kept) {
    let _ = std::fs::remove_file(kept.card());
    let _ = std::fs::remove_file(kept.file());
}

fn keep(computer: String, tab: &str, manifest: Manifest, file: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder())?;
    if all().iter().any(|known| known.tab == tab && known.computer != computer) {
        handover::done_with(file);
        return Err(std::io::Error::other("this copy is of another computer"));
    }
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or(0);
    let kept = Kept { computer, tab: tab.into(), at, manifest };
    std::fs::rename(file, kept.file())?;
    handover::done_with(file);
    std::fs::write(kept.card(), serde_json::to_string(&kept)?)?;
    all().iter().skip(MOST).for_each(forget);
    Ok(())
}

pub fn worth(tab: &RemoteTab, before: Option<Activity>, last: Option<Duration>) -> bool {
    let own = tab.kind == Kind::Agent && tab.running && tab.computer.is_none() && !tab.nucleus;
    let rested = before == Some(Activity::Working) && tab.activity != Activity::Working;
    let due = last.is_none_or(|since| since >= EVERY);
    own && !tab.project.is_empty() && fine(&tab.id) && (rested || tab.activity == Activity::Working && due)
}

impl Uplink {
    pub(crate) fn keep_copies(&mut self, key: Key, before: Option<&[RemoteTab]>, cx: &mut Context<Self>) {
        let Some(link) = self.links.get(&key).filter(|link| link.hello.protocol >= NETWORK_PROTOCOL) else { return };
        let Some(catalog) = link.catalog.clone().filter(|catalog| catalog.control) else { return };
        if !settings::get(cx).uplink.standby {
            return;
        }
        for tab in &catalog.tabs {
            let known = before.and_then(|tabs| tabs.iter().find(|known| known.id == tab.id));
            let last = self.copied.get(&tab.id).map(|at| at.elapsed());
            if self.copying.contains(&tab.id) || !worth(tab, known.map(|known| known.activity), last) {
                continue;
            }
            self.copy_work(key, tab.id.clone(), cx);
        }
        if let Some(before) = before {
            let gone =
                before.iter().filter(|known| fine(&known.id) && !catalog.tabs.iter().any(|tab| tab.id == known.id));
            let gone: Vec<String> = gone.map(|tab| tab.id.clone()).collect();
            if !gone.is_empty() {
                let computer = wire::encode_key(&key);
                let own = move |kept: &&Kept| kept.computer == computer && gone.contains(&kept.tab);
                let forgotten = move || all().iter().filter(own).for_each(forget);
                cx.background_executor().spawn(async move { forgotten() }).detach();
            }
        }
    }

    fn copy_work(&mut self, key: Key, tab: String, cx: &mut Context<Self>) {
        self.copying.insert(tab.clone());
        self.copied.insert(tab.clone(), std::time::Instant::now());
        let computer = wire::encode_key(&key);
        cx.spawn(async move |this, cx| {
            let id = tab.clone();
            let known = cx.background_executor().spawn(async move { find(&id).map(|kept| kept.manifest.mark) }).await;
            let step =
                Step::Pack { tab: tab.clone(), known: Vec::new(), unlike: known, limit: Some(LIMIT), halts: false };
            let answered = this.update(cx, |uplink, _| uplink.ask(key, Request::Step { step }));
            let packed = match answered {
                Ok(answered) => answered.await,
                Err(_) => return,
            };
            if let Ok(Response::Answer { value }) = packed
                && let Some(path) = value["path"].as_str()
                && let Ok(manifest) = serde_json::from_value::<Manifest>(value["manifest"].clone())
                && let Ok(fetched) = this.update(cx, |uplink, cx| {
                    let request = Request::Fetch { path: path.into() };
                    uplink.fetch(key, request, (handover::passing("file"), LIMIT * 2), cx)
                })
                && let Ok(Ok(file)) = fetched.await
            {
                let id = tab.clone();
                let stored = cx.background_executor().spawn(async move { keep(computer, &id, manifest, &file) }).await;
                if let Err(error) = stored {
                    eprintln!("standby: {error}");
                }
            }
            let _ = this.update(cx, |uplink, _| uplink.copying.remove(&tab));
        })
        .detach();
    }
}

pub fn drop_computer(computer: String, cx: &App) {
    let gone = move || all().iter().filter(|kept| kept.computer == computer).for_each(forget);
    cx.background_executor().spawn(async move { gone() }).detach();
}

pub fn lines(computer: &str, cx: &App) -> Vec<String> {
    if !settings::get(cx).uplink.standby {
        return Vec::new();
    }
    let kept = all().into_iter().filter(|kept| kept.computer == computer);
    kept.map(|kept| {
        let id = crate::control::short(&kept.tab).to_string();
        format!(
            "    copy of tab {id} ({}), {}: `nucli move {id} <computer>` goes on from it",
            kept.manifest.title,
            kept.age()
        )
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_follow_the_work_and_not_every_change() {
        let tab = |activity| RemoteTab {
            id: "ab12cd34".into(),
            kind: Kind::Agent,
            running: true,
            project: "/work/beds".into(),
            activity,
            ..Default::default()
        };
        let (soon, late) = (Some(Duration::from_secs(20)), Some(EVERY));
        assert!(worth(&tab(Activity::Idle), Some(Activity::Working), soon));
        assert!(!worth(&tab(Activity::Idle), Some(Activity::Idle), late));
        assert!(!worth(&tab(Activity::Working), Some(Activity::Working), soon));
        assert!(worth(&tab(Activity::Working), Some(Activity::Working), late));
        assert!(worth(&tab(Activity::Working), None, None));
        for other in [
            RemoteTab { computer: Some("shed".into()), ..tab(Activity::Working) },
            RemoteTab { project: String::new(), ..tab(Activity::Working) },
            RemoteTab { id: "../../x".into(), ..tab(Activity::Working) },
            RemoteTab { nucleus: true, ..tab(Activity::Working) },
        ] {
            assert!(!worth(&other, None, None));
        }
    }

    #[test]
    fn a_kept_copy_is_found_by_its_tab() {
        let tab = uuid::Uuid::new_v4().to_string();
        let file = handover::passing("file");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "work").unwrap();
        let manifest = Manifest { title: "Rake".into(), mark: "a".into(), ..Default::default() };
        keep("SHED".into(), &tab, manifest.clone(), &file).unwrap();
        let kept = find(&tab[..8]).unwrap();
        assert_eq!((kept.computer.as_str(), &kept.manifest), ("SHED", &manifest));
        assert_eq!(std::fs::read_to_string(kept.file()).unwrap(), "work");
        assert!(!file.parent().unwrap().exists());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "other").unwrap();
        assert!(keep("BARN".into(), &tab, manifest.clone(), &file).is_err());
        assert_eq!(std::fs::read_to_string(kept.file()).unwrap(), "work");
        forget(&kept);
        assert_eq!(find(&tab), None);
    }
}
