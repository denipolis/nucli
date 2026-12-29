use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Entity, Image, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px,
};
use nucli_core::icons;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::wire::Key;

use crate::link::Link;
use crate::open::reach;
use crate::transfers::LOST;
use crate::{native, ui};

pub enum MediaState {
    Loading(u64),
    Image(Arc<Image>, PathBuf),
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
    fn place(&self, link: &Link, path: &str) -> Result<(String, String), String> {
        let online = link.online.get(&self.key).ok_or(LOST)?;
        let same = online.catalog.tab(&self.tab).is_some_and(|tab| tab.project == self.project);
        if !same {
            return Err("This chat has moved to another project since.".into());
        }
        reach(link, &self.key, &self.tab, path)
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

fn open(link: &Entity<Link>, origin: &Origin, path: &str, video: bool, cx: &mut App) {
    link.update(cx, |link, cx| {
        let place = origin.place(link, path);
        let request = link.next_ask + 1;
        let Some(chat) = link.chats.get_mut(&(origin.key, origin.tab.clone())) else { return };
        let cache_key = origin.cache_key(path, video);
        match chat.media.get(&cache_key) {
            Some(MediaState::Loading(_)) => return,
            Some(MediaState::Image(_, saved)) if saved.is_file() => {
                native::show(saved);
                return;
            }
            _ => {}
        }
        let state = match &place {
            Ok(_) => MediaState::Loading(request),
            Err(reason) => MediaState::Failed(reason.clone()),
        };
        chat.media.insert(cache_key.clone(), state);
        chat.remeasure_media();
        cx.notify();
        let Ok((project, path)) = place else { return };
        let opened = match video {
            true => {
                let played = link.play(origin.key, project, path, cx);
                cx.background_executor().spawn(async move { played.await.map(|_| None) })
            }
            false => {
                let shown = link.show(origin.key, &project, &path, cx);
                cx.background_executor().spawn(async move {
                    let saved = shown.await?;
                    Ok(nucli_core::viz_media::picture(&saved).map(|image| MediaState::Image(image, saved)))
                })
            }
        };
        let origin = origin.clone();
        cx.spawn(async move |this, cx| {
            let result = opened.await;
            let _ = this.update(cx, |link, cx| {
                if !origin.pending(link, &cache_key, request) {
                    return;
                }
                let Some(chat) = link.chats.get_mut(&(origin.key, origin.tab)) else { return };
                match result {
                    Ok(Some(image)) => chat.media.insert(cache_key, image),
                    Ok(None) => chat.media.remove(&cache_key),
                    Err(reason) => chat.media.insert(cache_key, MediaState::Failed(reason)),
                };
                chat.remeasure_media();
                cx.notify();
            });
        })
        .detach();
    });
}

pub struct Preview<'a> {
    pub origin: Option<Origin>,
    pub media: &'a HashMap<String, MediaState>,
    pub theme: &'a Theme,
    pub link: &'a Entity<Link>,
}

impl Preview<'_> {
    pub fn render(&self, video: bool, path: String, caption: String, id: String) -> AnyElement {
        let Self { ref origin, media, theme, link } = *self;
        let state = origin.as_ref().and_then(|origin| media.get(&origin.cache_key(&path, video)));
        let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
        let glyph = match state {
            Some(MediaState::Loading(_)) => div().child(spinner::spinner()),
            _ if video => div().child(icons::PLAY),
            _ => div().child(icons::file(&name).0),
        };
        let (title, detail) = if caption.is_empty() { (name, String::new()) } else { (caption, name) };
        let (detail, color) = match state {
            Some(MediaState::Failed(reason)) => (reason.clone(), theme.red),
            _ => (detail, theme.faint),
        };
        let picture = match state {
            Some(MediaState::Image(image, _)) => Some(image.clone()),
            _ => None,
        };
        let row = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .min_h(px(48.0))
            .px(px(12.0))
            .py(px(7.0))
            .child(glyph.flex_none().w(px(18.0)).flex().justify_center().text_color(theme.accent))
            .child(div().flex_1().min_w_0().child(title).when(!detail.is_empty(), |this| {
                this.child(div().text_size(ui::small()).text_color(color).child(detail))
            }));
        div()
            .id(SharedString::from(id))
            .my(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .active(|style| style.bg(theme.hover))
            .children(picture.map(|image| {
                img(nucli_core::thumbs::picture(image, 660.0, 220.0))
                    .w_full()
                    .h(px(220.0))
                    .object_fit(ObjectFit::Contain)
            }))
            .child(row)
            .when_some(origin.clone(), |this, origin| {
                let link = link.clone();
                this.on_click(move |_, _, cx| open(&link, &origin, &path, video, cx))
            })
            .into_any_element()
    }
}
