use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{AsyncApp, Context, Task, WeakEntity, Window};
use nucli_core::kept::split as upload;
use nucli_core::uplink::place;
use nucli_core::uplink::protocol::{Catalog, ChatLink, PART_PROTOCOL, RemoteProject, Request, Response};
use nucli_core::uplink::wire::Key;

use crate::chat_view::place as inside;
use crate::home::Home;
use crate::link::Link;
use crate::native::{self, Told};
use crate::transfers::LOST;

const ANY_FILE_PROTOCOL: u32 = 8;
const SHOWN_LIMIT: u64 = 128 * 1024 * 1024;
const PATIENCE: usize = 30;
const FILMS: [&str; 3] = ["mp4", "mov", "m4v"];
const OTHER_FILMS: [&str; 3] = ["webm", "mkv", "avi"];
const FILES: [&str; 23] = [
    "png", "jpg", "jpeg", "gif", "webp", "heic", "bmp", "tiff", "ico", "pdf", "mp3", "m4a", "wav", "aac", "doc",
    "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "pages", "numbers",
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Film,
    File,
    Text,
}

pub fn kind(path: &str) -> Kind {
    let ending = path.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).unwrap_or_default();
    match ending.as_str() {
        ending if FILMS.contains(&ending) || OTHER_FILMS.contains(&ending) => Kind::Film,
        ending if FILES.contains(&ending) => Kind::File,
        _ => Kind::Text,
    }
}

fn absolute(path: &str) -> bool {
    path.starts_with(['/', '\\'])
        || path.starts_with("~/")
        || path.starts_with(place::MIRROR)
        || path.as_bytes().get(1) == Some(&b':')
}

fn found(catalog: &Catalog, protocol: u32, root: &str, path: &str) -> Result<(String, String), String> {
    let own = [RemoteProject { path: root.to_string(), ..Default::default() }];
    if !absolute(path) {
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./");
        let odd = |part: &str| matches!(part, "" | "." | "..") || part.contains([':', '\0']);
        return match root.is_empty() || path.split('/').any(odd) {
            true => Err("This file was not found.".into()),
            false => Ok((root.to_string(), path.to_string())),
        };
    }
    let owner = place::split(Path::new(root)).map(|(owner, _)| owner);
    let path = match owner.filter(|_| !place::is_away(Path::new(path))) {
        Some(owner) => place::path(&owner, path).to_string_lossy().into_owned(),
        None => path.to_string(),
    };
    if let Some(found) = inside(&catalog.projects, &path).or_else(|| inside(&own, &path)).or_else(|| upload(&path)) {
        return Ok(found);
    }
    if !catalog.control {
        return Err("This file is outside the projects that the computer shares.".into());
    }
    if protocol < ANY_FILE_PROTOCOL {
        return Err("Update Nucli on the computer to open files outside its projects.".into());
    }
    Ok((String::new(), path))
}

pub fn reach(link: &Link, key: &Key, tab: &str, path: &str) -> Result<(String, String), String> {
    let online = link.online.get(key).ok_or("The computer is offline.")?;
    let root = online.catalog.tab(tab).map(|tab| tab.project.as_str()).unwrap_or_default();
    let search = |path: &str| found(&online.catalog, online.hello.protocol, root, path);
    search(path).or_else(|reason| {
        let known = link.chats.get(&(*key, tab.to_string())).and_then(|chat| chat.links.get(path)?.path.clone());
        known.filter(|_| !absolute(path)).map_or(Err(reason), |known| search(&known))
    })
}

async fn part(
    link: &WeakEntity<Link>,
    key: Key,
    file: &(String, String),
    part: (u64, u64),
    cx: &mut AsyncApp,
) -> Result<Vec<u8>, String> {
    for _ in 0..PATIENCE {
        let asked = link.update(cx, |link, cx| link.part(key, &file.0, &file.1, part, cx));
        match asked.map_err(|_| LOST)?.await {
            Err(reason) if reason == LOST => cx.background_executor().timer(Duration::from_secs(1)).await,
            answer => return answer,
        }
    }
    Err("The connection to the computer was lost.".into())
}

impl Link {
    pub fn play(
        &mut self,
        key: Key,
        project: String,
        path: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        static FILM: AtomicU64 = AtomicU64::new(1);
        let ending = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        if OTHER_FILMS.contains(&ending.as_str()) {
            return Task::ready(Err(format!("iOS cannot play {ending} videos, only mp4, mov and m4v.")));
        }
        if self.online.get(&key).is_some_and(|online| online.hello.protocol < PART_PROTOCOL) {
            return Task::ready(Err("Update Nucli on the computer to play its videos here.".into()));
        }
        let query = serde_json::json!({ "query": "load", "path": path, "commit": null });
        let size = self.ask(key, Request::Query { project: project.clone(), query }, cx);
        cx.spawn(async move |this, cx| {
            let size = match size.await {
                Ok(Response::Answer { value }) => value["content"]["Binary"].as_u64(),
                Ok(Response::Failed { reason }) => return Err(reason),
                _ => return Err(LOST.into()),
            };
            let Some(size) = size.filter(|size| *size > 0) else {
                return Err("This video is gone from the computer.".into());
            };
            let film = FILM.fetch_add(1, Ordering::Relaxed);
            let (tell, mut told) = mpsc::unbounded();
            if !native::play(film, &path, size, tell) {
                return Err("The video could not be opened.".into());
            }
            let file = (project, path);
            while let Some(word) = told.next().await {
                let (from, count) = match word {
                    Told::Ended(reason) => return reason.map_or(Ok(()), Err),
                    Told::Part(from, count) => (from, count),
                };
                let (this, file) = (this.clone(), file.clone());
                cx.spawn(async move |cx| match part(&this, key, &file, (from, count), cx).await {
                    Ok(bytes) => native::part(film, from, &bytes),
                    Err(reason) => native::stop(film, &reason),
                })
                .detach();
            }
            Ok(())
        })
    }

    pub fn show(
        &mut self,
        key: Key,
        project: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<PathBuf, String>> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let folder = format!("nucli-open-{}-{}", std::process::id(), self.next_ask + 1);
        let target = std::env::temp_dir().join(folder).join(name);
        let saved = self.download_to(key, project, path, (target, SHOWN_LIMIT), cx);
        cx.spawn(async move |_, _| {
            let saved = saved.await.map_err(|_| LOST)??;
            native::show(&saved);
            Ok(saved)
        })
    }
}

impl Home {
    pub fn open_link(&mut self, key: Key, tab: &str, target: ChatLink, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = target.url {
            return cx.open_url(&url);
        }
        let Some(path) = target.path else {
            let link = self.link.read(cx);
            let tabs = link.online.get(&key).into_iter().flat_map(|online| &online.catalog.tabs);
            let found = tabs.filter(|_| !target.token.is_empty()).find(|item| item.id.starts_with(&target.token));
            return match found.map(|item| item.id.clone()) {
                Some(found) => self.open(key, found, window, cx),
                None => self.inform("This tab is closed.", cx),
            };
        };
        match reach(self.link.read(cx), &key, tab, &path) {
            Ok((project, path)) => self.go_line(key, project, path, target.line, window, cx),
            Err(reason) => self.inform(reason, cx),
        }
    }

    pub fn inform(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.say(text);
        cx.notify();
    }

    pub fn opens_beside(&mut self, key: Key, project: &str, path: &str, cx: &mut Context<Self>) -> bool {
        let (project, path) = (project.to_string(), path.to_string());
        let opened = self.link.update(cx, |link, cx| match kind(&path) {
            Kind::Text => None,
            Kind::Film => Some(link.play(key, project, path, cx)),
            Kind::File => {
                let shown = link.show(key, &project, &path, cx);
                Some(cx.background_executor().spawn(async move { shown.await.map(|_| ()) }))
            }
        });
        let Some(opened) = opened else { return false };
        cx.spawn(async move |this, cx| {
            if let Err(reason) = opened.await {
                let _ = this.update(cx, |home, cx| home.inform(reason, cx));
            }
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_files_in_projects_and_beside_them() {
        let project = |path: &str| RemoteProject { path: path.into(), ..Default::default() };
        let projects = vec![project("/work/map"), project("/work/map/tiles")];
        let mut catalog = Catalog { projects, control: true, ..Default::default() };
        let place = |project: &str, path: &str| Ok((project.to_string(), path.to_string()));
        assert_eq!(found(&catalog, 8, "/work/map", "./film/tour.mp4"), place("/work/map", "film/tour.mp4"));
        assert_eq!(found(&catalog, 8, "", "/work/map/tiles/a.png"), place("/work/map/tiles", "a.png"));
        assert_eq!(found(&catalog, 8, "/work/own", "/work/own/a.png"), place("/work/own", "a.png"));
        assert_eq!(found(&catalog, 8, "", "/tmp/a b/tour.mp4"), place("", "/tmp/a b/tour.mp4"));
        let sent = "/var/T/nucli-uplink/4f/beds.png";
        assert_eq!(found(&catalog, 5, "", sent), place("/var/T/nucli-uplink", "4f/beds.png"));
        for (root, path) in [("", "film/tour.mp4"), ("/work/map", "../a.png"), ("/work/map", "https://a.com/a.mp4")] {
            assert!(found(&catalog, 8, root, path).is_err());
        }
        assert!(found(&catalog, 7, "", "/tmp/tour.mp4").unwrap_err().starts_with("Update Nucli"));
        catalog.control = false;
        assert!(found(&catalog, 8, "", "/tmp/tour.mp4").unwrap_err().contains("outside the projects"));
        assert_eq!(found(&catalog, 8, "", "/work/map/a.png"), place("/work/map", "a.png"));
    }

    #[test]
    fn a_tab_of_a_third_computer_reaches_its_own_files() {
        let owner = [7; 32];
        let root = place::path(&owner, "/home/sam/map").to_string_lossy().into_owned();
        let catalog = Catalog { control: true, ..Default::default() };
        let film = place::path(&owner, "/tmp/tour.mp4").to_string_lossy().into_owned();
        assert_eq!(found(&catalog, 10, &root, "/tmp/tour.mp4"), Ok((String::new(), film)));
        assert_eq!(found(&catalog, 10, &root, "/home/sam/map/a.png"), Ok((root.clone(), "a.png".into())));
    }

    #[test]
    fn knows_what_opens_beside_the_app() {
        assert_eq!([kind("a/Tour.MP4"), kind("a.webm"), kind("a.pdf")], [Kind::Film, Kind::Film, Kind::File]);
        assert_eq!([kind("a.rs"), kind("Makefile"), kind("mp4")], [Kind::Text; 3]);
    }
}
