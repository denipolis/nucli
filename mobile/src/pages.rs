use std::time::{Duration, Instant};

use gpui::{Context, Pixels, ScrollHandle, Window, point, px};
use nucli_core::uplink::protocol::{RemoteChange, Response};
use nucli_core::uplink::wire::Key;

use crate::code::Code;
use crate::home::{Home, Pane, Panel, Screen, Section};
use crate::ui;

const TRAVEL: Duration = Duration::from_millis(340);

pub struct Page {
    pub id: usize,
    pub screen: Screen,
    scroll: ScrollHandle,
    view: Option<Response>,
    page: Option<crate::page_view::Page>,
    heading: Option<String>,
    pane: Pane,
    folders: Option<Response>,
    conversations: Option<Response>,
    notice: Option<String>,
    busy: Option<&'static str>,
    review_diff: Option<crate::review::Target>,
    code: Option<Code>,
    target: Option<usize>,
    walk: Vec<RemoteChange>,
    way: f32,
    colors: Option<crate::code::Colors>,
}

impl Page {
    pub fn new(id: usize, screen: Screen) -> Page {
        Page {
            id,
            screen,
            scroll: ScrollHandle::new(),
            view: None,
            page: None,
            heading: None,
            pane: Pane::default(),
            folders: None,
            conversations: None,
            notice: None,
            busy: None,
            review_diff: None,
            code: None,
            target: None,
            walk: Vec::new(),
            way: 0.0,
            colors: None,
        }
    }
}

pub struct Travel {
    from: f32,
    to: f32,
    start: Instant,
}

impl Travel {
    fn at(&self) -> Option<f32> {
        let time = self.start.elapsed().as_secs_f32() / TRAVEL.as_secs_f32();
        (time < 1.0).then(|| self.from + (self.to - self.from) * gpui::ease_out_quint()(time))
    }
}

impl Home {
    pub fn swap(&mut self, page: &mut Page) {
        std::mem::swap(&mut self.page_id, &mut page.id);
        std::mem::swap(&mut self.screen, &mut page.screen);
        std::mem::swap(&mut self.scroll, &mut page.scroll);
        std::mem::swap(&mut self.view, &mut page.view);
        std::mem::swap(&mut self.page, &mut page.page);
        std::mem::swap(&mut self.heading, &mut page.heading);
        std::mem::swap(&mut self.pane, &mut page.pane);
        std::mem::swap(&mut self.folders, &mut page.folders);
        std::mem::swap(&mut self.conversations, &mut page.conversations);
        std::mem::swap(&mut self.notice, &mut page.notice);
        std::mem::swap(&mut self.busy, &mut page.busy);
        std::mem::swap(&mut self.review_diff, &mut page.review_diff);
        std::mem::swap(&mut self.code, &mut page.code);
        std::mem::swap(&mut self.target, &mut page.target);
        std::mem::swap(&mut self.walk, &mut page.walk);
        std::mem::swap(&mut self.way, &mut page.way);
        std::mem::swap(&mut self.colors, &mut page.colors);
    }

    pub fn on_page(&mut self, id: usize, run: impl FnOnce(&mut Home)) {
        if self.page_id == id {
            return run(self);
        }
        let Some(at) = self.history.iter().position(|page| page.id == id) else { return };
        let mut page = self.history.remove(at);
        self.swap(&mut page);
        run(self);
        self.swap(&mut page);
        self.history.insert(at, page);
    }

    fn travel(&mut self, from: f32, to: f32) {
        self.swipe = 0.0;
        self.moves += 1;
        self.travel = (!ui::reduced_motion()).then(|| Travel { from, to, start: Instant::now() });
        if self.travel.is_none() {
            self.leaving = None;
        }
    }

    pub fn position(&mut self, cx: &mut Context<Self>) -> Option<f32> {
        if self.swipe > 0.0 {
            return Some(self.swipe);
        }
        let position = self.travel.as_ref().and_then(Travel::at);
        if position.is_none() && self.travel.take().is_some() {
            self.leaving = None;
            self.follow(cx);
        }
        position
    }

    fn enter(&mut self, screen: Screen) {
        self.page_ids += 1;
        let mut page = Page::new(self.page_ids, screen);
        self.swap(&mut page);
        self.leaving = None;
        self.history.push(page);
        self.travel(1.0, 0.0);
    }

    pub fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        if let Screen::File { key, project, path } = &screen
            && self.opens_beside(*key, project, path, cx)
        {
            return;
        }
        window.blur(cx);
        if let Screen::Device(key) = &screen {
            let manual = self.link.read(cx).device(key).map(|device| device.manual.join(", ")).unwrap_or_default();
            self.reach.update(cx, |field, cx| field.set(manual, cx));
        }
        if screen == Screen::Pair {
            self.link.update(cx, |link, _| link.note = None);
            self.scanning = None;
        }
        let heading = self.heading.take();
        self.forgetting = None;
        self.slide = None;
        self.enter(screen);
        self.heading = heading;
        self.load(cx);
        self.follow(cx);
        cx.notify();
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        if self.sheet.is_some() {
            self.dismiss();
            cx.notify();
            return;
        }
        if let Some((key, tab)) = self.subagent_shown(cx) {
            self.swipe = 0.0;
            self.link.update(cx, |link, cx| {
                link.show_agent(key, &tab, None);
                cx.notify();
            });
            return;
        }
        let Some(mut page) = self.history.pop() else { return };
        if self.screen == Screen::Pair {
            self.link.update(cx, |link, cx| link.cancel(cx));
        }
        self.forgetting = None;
        self.slide = None;
        self.swap(&mut page);
        self.leaving = Some(page);
        self.travel(self.swipe, 1.0);
        self.follow(cx);
        self.refresh_pane(cx);
        cx.notify();
    }

    pub fn stay(&mut self) {
        self.travel(self.swipe, 0.0);
    }

    pub fn home(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        self.dismiss();
        while let Some(mut page) = self.history.pop() {
            self.swap(&mut page);
        }
        self.screen = Screen::Main;
        self.slide = None;
        self.leaving = None;
        self.travel = None;
        self.swipe = 0.0;
        if self.section == section {
            self.scroll.set_offset(point(px(0.0), px(0.0)));
        } else {
            self.section_scrolls[self.section as usize] = self.scroll.clone();
            self.scroll = self.section_scrolls[section as usize].clone();
            self.section = section;
        }
        self.remember(cx);
        self.follow(cx);
        cx.notify();
    }

    pub fn open_pane(&mut self, key: Key, project: String, panel: Panel, folder: String, cx: &mut Context<Self>) {
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        self.pane = Pane { panel, folder, data: None };
        self.load_pane(key, project, cx);
        cx.notify();
    }

    pub fn open_folder(
        &mut self,
        key: Key,
        project: String,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(Screen::Project { key, project: project.clone() }, window, cx);
        self.open_pane(key, project, Panel::Files, folder, cx);
    }

    pub fn width(window: &Window) -> Pixels {
        window.viewport_size().width
    }
}
