use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Image, InteractiveElement, IntoElement, ObjectFit, ParentElement, StatefulInteractiveElement,
    Styled, StyledImage, div, img, px,
};
use nucli_core::icons;
use nucli_core::kept::split as upload;
use nucli_core::quoted::{end, unquote};
use nucli_core::react;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::Response;
use nucli_core::uplink::wire::Key;
use serde::{Deserialize, Serialize};

use crate::chat_view::joined;
use crate::home::Home;
use crate::ui;

const TILE: f32 = 52.0;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Attached {
    pub id: u64,
    pub name: String,
    pub path: String,
    #[serde(skip)]
    pub preview: Option<Arc<Image>>,
}

fn fresh() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(1);
    LAST.fetch_add(1, Ordering::Relaxed)
}

fn name(path: &Path) -> String {
    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let random = stem.len() == 36 && stem.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    match path.file_name() {
        Some(name) if !random => name.to_string_lossy().into_owned(),
        _ => "Photo".into(),
    }
}

pub fn apart(text: &str) -> (String, Vec<Attached>) {
    let (mut rest, mut files, mut at) = (String::new(), Vec::new(), 0);
    while at < text.len() {
        let here = &text[at..];
        let space = here.len() - here.trim_start().len();
        let word = &here[space..];
        let length = end(word).or_else(|| word.find(char::is_whitespace)).unwrap_or(word.len());
        let path = unquote(&word[..length]);
        match upload(&path) {
            Some(_) => {
                let name = name(Path::new(&path));
                files.push(Attached { id: fresh(), name, path: word[..length].to_string(), preview: None });
            }
            None => rest.push_str(&here[..space + length]),
        }
        at += space + length;
    }
    (rest.trim().to_string(), files)
}

impl Home {
    pub fn give_back(&mut self, key: Key, tab: &str, text: &str, cx: &mut Context<Self>) {
        let (reactions, text) = react::take(text).unwrap_or_else(|| (Vec::new(), text.to_string()));
        self.keep_again(key, tab, &reactions, cx);
        let (words, files) = apart(&text);
        let place = (key, tab.to_string());
        let shown = self.talking.as_ref() == Some(&place);
        let draft = self.drafts.entry(place).or_default();
        draft.files.extend(files);
        match shown {
            true => self.talk.update(cx, |field, cx| {
                let typed = field.value();
                field.set(joined(&words, &typed), cx)
            }),
            false => draft.text = joined(&words, &draft.text),
        }
        self.keep_draft(cx);
        cx.notify();
    }

    pub fn attach(&mut self, key: Key, tab: &str, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        for file in files {
            let (id, place) = (fresh(), (key, tab.to_string()));
            let attached = Attached { id, name: name(&file), ..Default::default() };
            self.drafts.entry(place.clone()).or_default().files.push(attached);
            let copy = file.clone();
            let drawn = cx.background_executor().spawn(async move { nucli_core::viz_media::picture(&copy) });
            let sent = self.link.update(cx, |link, cx| link.attach(key, tab, file, cx));
            cx.spawn(async move |this, cx| {
                let drawn = drawn.await;
                let change = |home: &mut Home, cx: &mut Context<Home>, path: Result<String, String>| {
                    let Some(draft) = home.drafts.get_mut(&place) else { return };
                    match path {
                        Ok(path) => draft.files.iter_mut().filter(|file| file.id == id).for_each(|file| {
                            (file.path, file.preview) = (path.clone(), drawn.clone());
                        }),
                        Err(reason) => {
                            draft.files.retain(|file| file.id != id);
                            draft.leaving = false;
                            home.say(reason);
                        }
                    }
                    cx.notify();
                };
                let _ = this.update(cx, |home, cx| change(home, cx, Ok(String::new())));
                let path = match sent.await.unwrap_or_else(|_| Err("The transfer stopped.".into())) {
                    Ok(Response::Attached { text }) => Ok(text),
                    Ok(_) => Err("The file did not arrive.".into()),
                    Err(reason) => Err(reason),
                };
                let _ = this.update(cx, |home, cx| {
                    change(home, cx, path);
                    let due = home.draft().is_some_and(|draft| draft.leaving && !draft.loading());
                    if due && home.talking.as_ref() == Some(&place) {
                        home.send_draft(cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn attached_files(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let files = self.draft().map(|draft| &draft.files).filter(|files| !files.is_empty())?;
        let tiles = files.iter().map(|file| {
            let (id, loading) = (file.id, file.path.is_empty());
            let picture = file.preview.clone();
            let glyph = icons::file(&file.name).0;
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(TILE))
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(TILE - 2.0))
                        .text_color(theme.accent)
                        .map(|this| match picture.clone() {
                            Some(picture) => this.child(
                                img(nucli_core::thumbs::picture(picture, TILE * 3.0, TILE * 3.0))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .when(loading, |this| this.opacity(0.35)),
                            ),
                            None if loading => this,
                            None => this.child(glyph),
                        })
                        .when(loading, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(spinner::spinner()),
                            )
                        }),
                )
                .when(picture.is_none(), |this| {
                    this.child(div().max_w(px(150.0)).truncate().text_size(ui::small()).child(file.name.clone()))
                })
                .child(
                    ui::button(("unattach", id as usize), icons::CROSS, theme)
                        .w(px(36.0))
                        .text_size(ui::small())
                        .text_color(theme.faint)
                        .on_click(cx.listener(move |home, _, _, cx| {
                            home.change_draft(|draft| draft.files.retain(|file| file.id != id), cx)
                        })),
                )
        });
        let row = div().id("attached").flex().gap(px(8.0)).pb(px(6.0)).overflow_x_scroll().children(tiles);
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_words_and_sent_files_apart() {
        let photo = "'/var/T/nucli-uplink/4f/2BA51DDC-616A-4447-A6DC-8997785A3C6A.jpeg'";
        let plan = "'/var/T/nucli-uplink/5a/garden plan.pdf'";
        let (words, files) = apart(&format!("Compare 'the beds'\nwith /work/beds.png {photo} {plan} "));
        assert_eq!(words, "Compare 'the beds'\nwith /work/beds.png");
        assert_eq!(files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["Photo", "garden plan.pdf"]);
        assert_eq!(files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), [photo, plan]);
        assert_eq!(apart("  it's fine  "), ("it's fine".to_string(), Vec::new()));
        assert_eq!(apart(photo).0, "");
    }
}
