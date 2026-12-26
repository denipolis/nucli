use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, Subscription, Task, Window, px};
use nucli_core::fonts::FAMILY;
use nucli_core::page::{self, Drawing, Look, Picture, Place, Reader, ReaderEvent, Source, place};
use nucli_core::uplink::protocol::Response;
use nucli_core::uplink::wire::Key;

use crate::home::{Home, Screen};
use crate::link::Link;
use crate::{prefs, ui};

const PICTURE: u64 = 16 * 1024 * 1024;

pub struct Page {
    screen: Screen,
    pub reader: Entity<Reader>,
    _events: Subscription,
}

struct FromComputer {
    link: Entity<Link>,
    key: Key,
    project: String,
    path: String,
}

pub fn is_markdown(path: &str) -> bool {
    let name = path.to_ascii_lowercase();
    [".md", ".markdown", ".mdx"].iter().any(|end| name.ends_with(end))
}

impl Source for FromComputer {
    fn look(&self, window: &Window, cx: &App) -> Look {
        let size = prefs::get(cx).ui_font_size.max(13.0);
        let font = gpui::font(FAMILY);
        let system = window.text_system();
        let advance = system.advance(system.resolve_font(&font), px(size), 'm').map(|size| f32::from(size.width));
        Look {
            theme: Rc::new(ui::theme(window, cx)),
            font,
            size,
            advance: advance.unwrap_or(size * 0.6),
            selectable: false,
            centered: true,
            tip: None,
        }
    }

    fn media(&self, picture: &Picture, cx: &mut App) -> Task<Result<Drawing, String>> {
        let Place::File { path, .. } = place(&picture.src) else { return Task::ready(Err("not a file".into())) };
        let Some(path) = page::beside(&self.path, &path).filter(|_| !self.project.is_empty()) else {
            return Task::ready(Err("outside the project".into()));
        };
        if picture.video {
            return Task::ready(Err("a video".into()));
        }
        let folder = std::env::temp_dir().join(format!("nucli-page-{}", std::process::id()));
        let extension = path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        let extension = if extension == "svg" { "svg" } else { "image" };
        let done = self.link.update(cx, |link, cx| {
            let target = folder.join(format!("{}.{extension}", link.next_ask + 1));
            link.download_to(self.key, &self.project, &path, (target, PICTURE), cx)
        });
        cx.background_executor().spawn(async move {
            let saved = done.await.map_err(|_| "not found")??;
            let drawing = page::picture(&saved);
            let _ = std::fs::remove_file(&saved);
            drawing
        })
    }
}

impl Home {
    pub fn page(&mut self, cx: &mut Context<Self>) -> Option<Entity<Reader>> {
        if let Some(page) = self.page.as_ref().filter(|page| page.screen == self.screen) {
            return Some(page.reader.clone());
        }
        let Some(Response::File { text, binary: false, .. }) = &self.view else { return None };
        let text = text.clone();
        let screen = self.screen.clone();
        let (Screen::File { key, project, path } | Screen::Diff { key, project, path, .. }) = screen.clone() else {
            return None;
        };
        let source = FromComputer { link: self.link.clone(), key, project, path };
        let reader = cx.new(|cx| Reader::new(source, cx));
        let heading = self.heading.take();
        reader.update(cx, |reader, cx| {
            reader.set_text(text, cx);
            if let Some(heading) = heading {
                reader.show_anchor(&heading, cx);
            }
        });
        let events = cx.subscribe(&reader, |home, _, event, cx| {
            if let ReaderEvent::Open(url) = event {
                home.follow_page(url, cx);
            }
        });
        self.page = Some(Page { screen, reader: reader.clone(), _events: events });
        Some(reader)
    }

    fn follow_page(&mut self, url: &str, cx: &mut Context<Self>) {
        let (Screen::File { key, project, path } | Screen::Diff { key, project, path, .. }) = self.screen.clone()
        else {
            return;
        };
        let Place::File { path: target, anchor } = place(url) else { return };
        let Some(target) = page::beside(&path, &target).filter(|_| !project.is_empty()) else {
            self.say("This file is outside the project.");
            cx.notify();
            return;
        };
        let Some(window) = cx.active_window() else { return };
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |home, cx| {
                    home.heading = anchor;
                    home.go(Screen::File { key, project, path: target }, window, cx);
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_markdown_files() {
        assert!(is_markdown("docs/Plan.MD") && is_markdown("a.markdown"));
        assert!(!is_markdown("md") && !is_markdown("notes.txt"));
    }
}
