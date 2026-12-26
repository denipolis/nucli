use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, Image, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px,
};
use nucli_core::spinner;
use nucli_core::uplink::{protocol::RemoteTab, wire::Key};

use crate::link::Link;

fn scoped(tab: &RemoteTab, path: &str) -> Option<(String, String)> {
    if tab.project.is_empty() || path.contains("://") || path.starts_with("//") || path.starts_with('\u{5c}') {
        return None;
    }
    let path = path.replace('\\', "/");
    let project = tab.project.replace('\\', "/");
    let relative = if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
        path.strip_prefix(project.trim_end_matches('/'))?.strip_prefix('/')?
    } else {
        path.trim_start_matches("./")
    };
    if relative.is_empty()
        || relative.split('/').any(|part| matches!(part, "" | ".." | ".") || part.contains([':', '\0']))
    {
        return None;
    }
    Some((tab.project.clone(), relative.to_string()))
}

pub enum MediaState {
    Loading(u64),
    Image(Arc<Image>),
    Failed(String),
}

#[derive(Clone)]
pub struct Origin {
    pub key: Key,
    pub tab: String,
    pub project: String,
    pub workspace: String,
}

impl Origin {
    fn remote<'a>(&self, link: &'a Link) -> Option<&'a RemoteTab> {
        if !link.is_watched(self.key, &self.tab) {
            return None;
        }
        link.online
            .get(&self.key)?
            .catalog
            .tab(&self.tab)
            .filter(|tab| tab.project == self.project && tab.workspace == self.workspace)
    }

    fn pending(&self, link: &Link, cache_key: &str, request: u64) -> bool {
        link.chats
            .get(&(self.key, self.tab.clone()))
            .and_then(|chat| chat.media.get(cache_key))
            .is_some_and(|state| matches!(state, MediaState::Loading(id) if *id == request))
    }

    fn cache_key(&self, path: &str, video: bool) -> String {
        format!("{:?}", (&self.workspace, &self.project, video, path))
    }
}

fn load(link: &Entity<Link>, origin: &Origin, path: &str, video: bool, cx: &mut App) {
    let key = origin.key;
    link.update(cx, |link, cx| {
        let target = origin.remote(link).and_then(|tab| scoped(tab, path));
        let Some(chat) = link.chats.get_mut(&(key, origin.tab.clone())) else { return };
        let cache_key = origin.cache_key(path, video);
        if matches!(chat.media.get(&cache_key), Some(MediaState::Loading(_) | MediaState::Image(_))) {
            return;
        }
        let Some((project, relative)) = target else {
            chat.media.insert(
                cache_key,
                MediaState::Failed("File is outside the originating project or computer is offline.".into()),
            );
            chat.remeasure_media();
            cx.notify();
            return;
        };
        let name = if video {
            let Some(extension) = std::path::Path::new(&relative)
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|s| matches!(s.as_str(), "mp4" | "mov" | "m4v"))
            else {
                chat.media.insert(cache_key, MediaState::Failed("Unsupported video format.".into()));
                chat.remeasure_media();
                cx.notify();
                return;
            };
            format!("video.{extension}")
        } else {
            "image".into()
        };
        let request = link.next_ask + 1;
        chat.media.insert(cache_key.clone(), MediaState::Loading(request));
        chat.remeasure_media();
        let target = std::env::temp_dir().join(format!("nucli-viz-{}-{request}", std::process::id())).join(name);
        let done = link.download_to(
            key,
            &project,
            &relative,
            (target, if video { 512 * 1024 * 1024 } else { 16 * 1024 * 1024 }),
            cx,
        );
        let origin = origin.clone();
        cx.spawn(async move |this, cx| {
            let result = match done.await {
                #[cfg(target_os = "ios")]
                Ok(Ok(saved)) if video => {
                    use objc2_foundation::NSString;
                    unsafe extern "C" {
                        fn nucli_play_video(path: &NSString) -> bool;
                    }
                    let active = this
                        .update(cx, |link, _| {
                            if origin.remote(link).is_none() || !origin.pending(link, &cache_key, request) {
                                return false;
                            }
                            unsafe { nucli_play_video(&NSString::from_str(&saved.to_string_lossy())) }
                        })
                        .unwrap_or(false);
                    if active {
                        Ok(None)
                    } else {
                        cx.background_executor()
                            .spawn(async move {
                                let _ = std::fs::remove_file(saved);
                            })
                            .await;
                        Err("Video player unavailable or originating chat changed.".into())
                    }
                }
                Ok(Ok(saved)) => {
                    cx.background_executor()
                        .spawn(async move {
                            let picture = nucli_core::viz_media::picture(&saved);
                            let _ = std::fs::remove_file(&saved);
                            picture.map(Some).ok_or_else(|| "Image cannot be decoded.".to_string())
                        })
                        .await
                }
                Ok(Err(reason)) => Err(reason),
                Err(_) => Err("Media transfer stopped.".into()),
            };
            let _ = this.update(cx, |link, cx| {
                if !origin.pending(link, &cache_key, request) {
                    return;
                }
                let active = origin.remote(link).is_some();
                if let Some(chat) = link.chats.get_mut(&(key, origin.tab)) {
                    match result {
                        Ok(Some(image)) if active => {
                            chat.media.insert(cache_key, MediaState::Image(image));
                        }
                        Ok(None) if active => {
                            chat.media.remove(&cache_key);
                        }
                        Err(reason) => {
                            chat.media.insert(cache_key, MediaState::Failed(reason));
                        }
                        _ => {
                            chat.media.insert(
                                cache_key,
                                MediaState::Failed("Originating chat changed during download.".into()),
                            );
                        }
                    }
                    chat.remeasure_media();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    });
}

pub struct Preview<'a> {
    pub origin: Option<Origin>,
    pub media: &'a HashMap<String, MediaState>,
    pub accent: gpui::Hsla,
    pub link: &'a Entity<Link>,
}

impl Preview<'_> {
    pub fn render(&self, video: bool, path: String, caption: String, id: String) -> AnyElement {
        let Self { ref origin, media, accent, link } = *self;
        let mut body = div().flex().flex_col().gap(px(4.)).child(caption);
        #[cfg(not(target_os = "ios"))]
        if video {
            return body.child("Video playback unavailable").child(path).into_any_element();
        }
        let Some(origin) = origin else {
            return body.child("Originating project unavailable").child(path).into_any_element();
        };
        match media.get(&origin.cache_key(&path, video)) {
            Some(MediaState::Image(image)) => {
                body = body.child(img(image.clone()).w_full().h(px(220.)).object_fit(ObjectFit::Contain))
            }
            Some(MediaState::Loading(_)) => {
                let mark = div().flex().text_color(accent);
                body = body.child(match video {
                    true => mark.child(spinner::loading("Loading video")),
                    false => mark.h(px(220.)).items_center().justify_center().child(spinner::loading("Loading image")),
                })
            }
            unavailable => {
                if let Some(MediaState::Failed(reason)) = unavailable {
                    body = body.child(reason.clone()).child(path.clone());
                }
                let (link, origin) = (link.clone(), origin.clone());
                body = body.child(
                    div()
                        .id(SharedString::from(id))
                        .text_color(accent)
                        .child(if video { "Play video" } else { "Load image" })
                        .on_click(move |_, _, cx| load(&link, &origin, &path, video, cx)),
                );
            }
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_maps_files_inside_the_originating_project() {
        let tab = RemoteTab { project: "/work/project".into(), ..Default::default() };
        assert_eq!(scoped(&tab, "report/chart.png"), Some(("/work/project".into(), "report/chart.png".into())));
        assert_eq!(scoped(&tab, "/work/project/clip.mp4"), Some(("/work/project".into(), "clip.mp4".into())));
        for path in [
            "/work/project-other/chart.png",
            "../chart.png",
            "https://example.com/clip.mp4",
            "/tmp/clip.mp4",
            "a/../b",
            "//host/file",
        ] {
            assert!(scoped(&tab, path).is_none());
        }
        let tab = RemoteTab { project: "C:\\work\\project".into(), ..Default::default() };
        assert_eq!(scoped(&tab, "C:\\work\\project\\clip.mov"), Some(("C:\\work\\project".into(), "clip.mov".into())));
    }
}
