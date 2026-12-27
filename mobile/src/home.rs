use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyElement, AppContext, Autocapitalize, BackGestureEvent, BackGesturePhase, Context, Entity,
    FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, Modifiers, ParentElement, Pixels, Render, ScrollHandle,
    Styled, Task, TextInputAction, Window, div, point, px, rems,
};
use nucli_core::fonts::FAMILY;
use nucli_core::session::Activity;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{LineKind, RemoteChange, Request, Response};
use nucli_core::uplink::wire::{self, Key};

use crate::agents::asking;
use crate::board::Lane;
use crate::code::Code;
use crate::draft::Drafts;
use crate::field::{Field, FieldEvent};
use crate::link::Link;
use crate::menus::Clip;
use crate::mirror::Mirror;
use crate::notes::Note;
use crate::nucleus::nucleus_of;
use crate::pages::{Page, Travel};
use crate::refresh::Tug;
use crate::search::Search;
use crate::sheet::{Gone, Sheet};
use crate::{prefs, ui};

const TOAST: Duration = Duration::from_secs(4);
const PARALLAX: f32 = 0.28;
const DIM: f32 = 0.35;

#[derive(Clone, PartialEq)]
pub enum Screen {
    Welcome,
    Main,
    Project { key: Key, project: String },
    Folders { key: Key, workspace: String },
    File { key: Key, project: String, path: String },
    Diff { key: Key, project: String, path: String, commit: Option<String> },
    Commit { key: Key, project: String, hash: String },
    History { key: Key, workspace: String },
    Idea { key: Key, workspace: String, idea: String },
    Tab { key: Key, tab: String },
    Pair,
    Device(Key),
    Settings,
    Find,
    Search { key: Key, project: String },
}

#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Nucleus,
    Board,
    #[default]
    Agents,
    Projects,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Panel {
    #[default]
    Tabs,
    Files,
    Changes,
    Log,
}

#[derive(Default)]
pub struct Pane {
    pub panel: Panel,
    pub folder: String,
    pub data: Option<Response>,
}

pub struct Home {
    pub link: Entity<Link>,
    pub page_id: usize,
    pub page_ids: usize,
    pub screen: Screen,
    pub history: Vec<Page>,
    pub leaving: Option<Page>,
    pub travel: Option<Travel>,
    pub swipe: f32,
    pub place: Option<(Key, String)>,
    pub section: Section,
    pub section_scrolls: [ScrollHandle; 4],
    pub lane: Lane,
    pub mirrors: HashMap<(Key, String), Entity<Mirror>>,
    pub answered: HashMap<(Key, String), Instant>,
    pub telling: std::collections::HashSet<(Key, String)>,
    pub raw: std::collections::HashSet<(Key, String)>,
    pub idea_details: std::collections::HashSet<String>,
    pub address: Entity<Field>,
    pub name: Entity<Field>,
    pub reach: Entity<Field>,
    pub forgetting: Option<Key>,
    pub shown: Instant,
    pub start_in: Option<String>,
    pub scanning: Option<String>,
    pub conversations: Option<Response>,
    pub folders: Option<Response>,
    pub first_folder: bool,
    pub view: Option<Response>,
    pub page: Option<crate::page_view::Page>,
    pub heading: Option<String>,
    pub pane: Pane,
    pub notice: Option<String>,
    pub busy: Option<&'static str>,
    pub scroll: ScrollHandle,
    pub sheet: Option<Sheet>,
    pub gone: Option<Gone>,
    pub pulled: f32,
    pub pull_speed: f32,
    pub let_go: Option<(f32, Instant)>,
    pub tug: Tug,
    pub away: bool,
    pub review_sheet: Option<crate::review::Target>,
    pub review_diff: Option<crate::review::Target>,
    pub code: Option<Code>,
    pub target: Option<usize>,
    pub walk: Vec<RemoteChange>,
    pub way: f32,
    pub colors: Option<crate::code::Colors>,
    pub notes: Vec<Note>,
    pub seek: Entity<Field>,
    pub search: Search,
    pub sheet_focus: FocusHandle,
    pub input: Entity<Field>,
    pub find: Entity<Field>,
    pub message: Entity<Field>,
    pub talk: Entity<Field>,
    pub reader: Entity<Field>,
    pub drafts: Drafts,
    pub talking: Option<(Key, String)>,
    pub clip: Option<Clip>,
    pub toast: Option<(String, Instant)>,
    focus: FocusHandle,
    ticker: Option<Task<()>>,
    pub moves: usize,
    pub slide: Option<crate::swipe::Slide>,
}

impl Home {
    pub fn new(link: Entity<Link>, window: &mut Window, cx: &mut Context<Self>) -> Home {
        cx.observe_in(&link, window, |home, link, window, cx| {
            let (paired, opened, posts) =
                link.update(cx, |link, _| (link.paired.take(), link.opened.take(), std::mem::take(&mut link.posts)));
            if let Some(key) = paired
                && home.screen == Screen::Pair
            {
                home.place = Some((key, String::new()));
                home.home(Section::Agents, window, cx);
            }
            if let Some((key, tab)) = opened {
                home.open(key, tab, window, cx);
            }
            home.sync_review(window, cx);
            home.follow(cx);
            home.came_back(cx);
            for post in posts {
                home.notify(post, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, _| window.refresh()).detach();
        let field = |placeholder, capitalize, action, cx: &mut Context<Self>| {
            cx.new(|cx| Field::new(placeholder, capitalize, action, cx))
        };
        let address = field("Computer name or address", Autocapitalize::None, TextInputAction::Go, cx);
        let name = field("This phone's name", Autocapitalize::Words, TextInputAction::Done, cx);
        let reach = field("Names or addresses, comma separated", Autocapitalize::None, TextInputAction::Done, cx);
        let input = field("", Autocapitalize::None, TextInputAction::Done, cx);
        let message = field("Commit message", Autocapitalize::Sentences, TextInputAction::Done, cx);
        let talk = field("Message", Autocapitalize::Sentences, TextInputAction::Enter, cx);
        let find = field("Find a tab, project or workspace", Autocapitalize::None, TextInputAction::Search, cx);
        talk.update(cx, |field, _| field.wrap = true);
        let seek = field("Search in the files", Autocapitalize::None, TextInputAction::Search, cx);
        cx.observe(&seek, |home, _, cx| home.seek(cx)).detach();
        let reader = field("", Autocapitalize::None, TextInputAction::Done, cx);
        reader.update(cx, |field, _| (field.wrap, field.fixed) = (true, true));
        cx.observe_window_activation(window, |home, window, cx| {
            if window.is_window_active() {
                home.link.update(cx, |link, cx| link.check_all(cx));
            } else {
                home.keep_draft(cx);
                home.link.update(cx, |link, cx| link.keep(cx));
            }
        })
        .detach();
        cx.observe(&find, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&talk, window, |home, _, _: &FieldEvent, _, cx| home.send_draft(cx)).detach();
        cx.subscribe_in(&input, window, |home, _, _: &FieldEvent, window, cx| home.answer(window, cx)).detach();
        cx.subscribe(&message, |home, _, _: &FieldEvent, cx| home.commit_staged(cx)).detach();
        cx.subscribe(&address, |home, _, _: &FieldEvent, cx| home.connect_address(cx)).detach();
        cx.subscribe(&name, |home, field, _: &FieldEvent, cx| {
            let text = field.read(cx).text.trim().to_string();
            if !text.is_empty() {
                prefs::update(cx, |prefs| prefs.name = text.clone());
                home.link.update(cx, |link, _| link.rename(&text));
            }
        })
        .detach();
        cx.subscribe(&reach, |home, field, _: &FieldEvent, cx| {
            if let Screen::Device(key) = home.screen {
                let text = field.read(cx).value();
                home.link.update(cx, |link, cx| link.set_manual(&key, &text, cx));
            }
        })
        .detach();
        let prefs = prefs::get(cx).clone();
        let screen = if prefs.onboarded { Screen::Main } else { Screen::Welcome };
        let place = wire::decode_key(&prefs.computer).map(|key| (key, prefs.workspace.clone()));
        name.update(cx, |field, cx| field.set(prefs.name.clone(), cx));
        Home {
            link,
            page_id: 0,
            page_ids: 0,
            screen,
            history: Vec::new(),
            leaving: None,
            travel: None,
            swipe: 0.0,
            place,
            section: prefs.section,
            section_scrolls: Default::default(),
            lane: Lane::default(),
            mirrors: HashMap::new(),
            answered: HashMap::new(),
            telling: Default::default(),
            raw: Default::default(),
            idea_details: Default::default(),
            address,
            name,
            reach,
            forgetting: None,
            shown: Instant::now(),
            start_in: None,
            scanning: None,
            conversations: None,
            folders: None,
            first_folder: true,
            view: None,
            page: None,
            heading: None,
            pane: Pane::default(),
            notice: None,
            busy: None,
            scroll: ScrollHandle::new(),
            sheet: None,
            gone: None,
            pulled: 0.0,
            pull_speed: 0.0,
            let_go: None,
            tug: Tug::default(),
            away: false,
            review_sheet: None,
            review_diff: None,
            code: None,
            target: None,
            walk: Vec::new(),
            way: 0.0,
            colors: None,
            notes: crate::notes::load(),
            seek,
            search: Search::default(),
            sheet_focus: cx.focus_handle(),
            input,
            find,
            message,
            talk,
            reader,
            drafts: crate::draft::load(),
            talking: None,
            clip: None,
            toast: None,
            focus: cx.focus_handle(),
            ticker: None,
            moves: 0,
            slide: None,
        }
    }

    pub fn fetch(
        &mut self,
        key: Key,
        request: Request,
        apply: impl FnOnce(&mut Home, Response) + 'static,
        cx: &mut Context<Self>,
    ) {
        let receiver = self.link.update(cx, |link, cx| link.ask(key, request, cx));
        let page = self.page_id;
        cx.spawn(async move |this, cx| {
            let response = receiver.await.unwrap_or(Response::Failed { reason: "No answer.".into() });
            let _ = this.update(cx, |home, cx| {
                home.on_page(page, |home| apply(home, response));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        match self.screen.clone() {
            Screen::History { key, .. } => {
                self.fetch(key, Request::History, |home, response| home.conversations = Some(response), cx)
            }
            Screen::Folders { key, .. } => self.browse(key, String::new(), cx),
            Screen::File { key, project, path } => {
                self.fetch(key, Request::File { project, path }, Home::read_code, cx);
                self.fetch_colors(cx);
            }
            Screen::Diff { key, project, path, commit } => {
                let (page, asked) = (self.page_id, self.screen.clone());
                let whole = commit.is_none().then(|| Request::File { project: project.clone(), path: path.clone() });
                let diff = self.link.update(cx, |link, cx| link.ask(key, Request::Diff { project, path, commit }, cx));
                cx.spawn(async move |this, cx| {
                    let failed = || Response::Failed { reason: "No answer.".into() };
                    let mut response = diff.await.unwrap_or_else(|_| failed());
                    if let (Response::Failed { .. }, Some(request)) = (&response, whole) {
                        let file =
                            this.update(cx, |home, cx| home.link.update(cx, |link, cx| link.ask(key, request, cx)));
                        if let Ok(file) = file {
                            response = file.await.unwrap_or(response);
                        }
                    }
                    let _ = this.update(cx, |home, cx| {
                        home.on_page(page, |home| {
                            if home.screen == asked {
                                home.read_code(response);
                            }
                        });
                        cx.notify();
                    });
                })
                .detach();
                self.fetch_colors(cx);
            }
            Screen::Search { key, project } => self.start_search(key, project, cx),
            Screen::Commit { key, project, hash } => {
                self.fetch(key, Request::Commit { project, hash }, |home, response| home.view = Some(response), cx)
            }
            _ => {}
        }
    }

    fn read_code(&mut self, mut response: Response) {
        let new = |path: &str| self.walk.iter().any(|change| change.path == path && change.status == "U");
        if let (Response::Diff { lines }, Screen::Diff { path, .. }) = (&mut response, &self.screen)
            && new(path)
        {
            for line in lines.iter_mut().filter(|line| line.kind == LineKind::Context) {
                (line.kind, line.old) = (LineKind::Added, None);
            }
        }
        self.code = Code::of(&response);
        if let (Some(code), Some(target)) = (&self.code, self.target) {
            code.show(target);
        }
        self.view = Some(response);
        self.color_code();
    }

    fn fetch_colors(&mut self, cx: &mut Context<Self>) {
        let (key, project, path, commit, diff) = match self.screen.clone() {
            Screen::File { key, project, path } => (key, project, path, None, false),
            Screen::Diff { key, project, path, commit } => (key, project, path, commit, true),
            _ => return,
        };
        self.colors = None;
        let asked = self.screen.clone();
        let query = serde_json::json!({ "query": "colors", "path": path, "commit": commit, "diff": diff });
        let receive = move |home: &mut Home, response| {
            if home.screen == asked
                && let Response::Answer { value } = response
            {
                home.colors = serde_json::from_value(value).ok();
                home.color_code();
            }
        };
        self.fetch(key, Request::Query { project, query }, receive, cx);
    }

    fn color_code(&mut self) {
        if let Some(code) = &mut self.code
            && let Some(colors) = self.colors.take()
        {
            code.paint(colors);
        }
    }

    pub fn browse(&mut self, key: Key, path: String, cx: &mut Context<Self>) {
        self.folders = None;
        self.first_folder = path.is_empty();
        self.fetch(key, Request::Folders { path }, |home, response| home.folders = Some(response), cx);
        cx.notify();
    }

    pub fn load_pane(&mut self, key: Key, project: String, cx: &mut Context<Self>) {
        let (panel, folder) = (self.pane.panel, self.pane.folder.clone());
        let request = match panel {
            Panel::Tabs => return,
            Panel::Files => Request::Files { project, folder: folder.clone() },
            Panel::Changes => Request::Changes { project },
            Panel::Log => Request::Log { project },
        };
        self.fetch(
            key,
            request,
            move |home, response| {
                if home.pane.panel == panel && home.pane.folder == folder {
                    home.pane.data = Some(response);
                }
            },
            cx,
        );
    }

    pub fn refresh_pane(&mut self, cx: &mut Context<Self>) {
        if let Screen::Project { key, project } = self.screen.clone() {
            self.load_pane(key, project, cx);
        }
    }

    pub fn subagent_shown(&self, cx: &Context<Self>) -> Option<(Key, String)> {
        let mirror = self.mirror(cx)?;
        let mirror = mirror.read(cx);
        let chat = self.link.read(cx).chats.get(&(mirror.key, mirror.tab.clone()))?;
        chat.agent.as_ref().map(|_| (mirror.key, mirror.tab.clone()))
    }

    fn chatting(&self, cx: &Context<Self>) -> bool {
        self.mirror(cx).is_some_and(|mirror| {
            let mirror = mirror.read(cx);
            !self.raw.contains(&(mirror.key, mirror.tab.clone()))
                && self.link.read(cx).chat_capable(&mirror.key, &mirror.tab)
        })
    }

    fn sending(&self, cx: &Context<Self>) -> bool {
        self.link.read(cx).chats.values().any(|chat| !chat.sent.is_empty())
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        prefs::update(cx, |prefs| prefs.onboarded = true);
        self.history.clear();
        self.screen = Screen::Main;
        self.go(Screen::Pair, window, cx);
    }

    fn target(&self, screen: &Screen, cx: &Context<Self>) -> Option<(Key, String)> {
        match screen {
            Screen::Tab { key, tab } => Some((*key, tab.clone())),
            Screen::Main if self.shown_section(cx) == Section::Nucleus => {
                let (key, workspace) = self.here(cx)?;
                let tab = nucleus_of(self.link.read(cx).catalog(&key)?, &workspace)?.tab.as_ref()?;
                Some((key, tab.id.clone()))
            }
            _ => None,
        }
    }

    pub fn mirror(&self, cx: &Context<Self>) -> Option<Entity<Mirror>> {
        self.mirrors.get(&self.target(&self.screen, cx)?).cloned()
    }

    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let screens = [Some(&self.screen), self.history.last().map(|page| &page.screen)];
        let leaving = self.leaving.as_ref().map(|page| &page.screen);
        let read: Vec<_> =
            screens.into_iter().chain([leaving]).flatten().filter_map(|screen| self.target(screen, cx)).collect();
        let mut needed = read.clone();
        needed.extend(self.telling.iter().cloned());
        for (key, online) in &self.link.read(cx).online {
            needed.extend(asking(&online.catalog).map(|tab| (*key, tab.id.clone())));
        }
        let gone: Vec<_> = self.mirrors.keys().filter(|target| !needed.contains(target)).cloned().collect();
        for (key, tab) in gone {
            self.mirrors.remove(&(key, tab.clone()));
            self.answered.remove(&(key, tab.clone()));
            self.link.update(cx, |link, cx| link.unwatch(key, &tab, cx));
        }
        for (key, tab) in needed {
            if self.mirrors.contains_key(&(key, tab.clone())) {
                continue;
            }
            let link = self.link.clone();
            let mirror = cx.new(|cx| Mirror::new(link, key, tab.clone(), cx));
            cx.observe(&mirror, |_, _, cx| cx.notify()).detach();
            self.mirrors.insert((key, tab), mirror);
        }
        self.link.update(cx, |link, cx| link.read_tabs(read, cx));
    }

    pub fn open(&mut self, key: Key, tab: String, window: &mut Window, cx: &mut Context<Self>) {
        let screen = Screen::Tab { key, tab };
        if self.screen == screen {
            return;
        }
        let keyboard = window.last_input_was_keyboard();
        self.go(screen, window, cx);
        if let Some(mirror) = self.mirror(cx).filter(|_| keyboard) {
            mirror.update(cx, |mirror, cx| mirror.focus(window, cx));
        }
    }

    pub fn new_tab(&mut self, key: Key, project: &str, workspace: &str, agent: bool, cx: &mut Context<Self>) {
        let prefs = prefs::get(cx);
        let last = if agent { &prefs.agent } else { &prefs.shell };
        let launchers = self.launchers(key, workspace, agent, cx);
        if let Some(launcher) = launchers.iter().find(|name| *name == last).or(launchers.first()).cloned() {
            self.launch(key, project, workspace, &launcher, agent, cx);
        }
    }

    pub fn launchers(&self, key: Key, workspace: &str, agent: bool, cx: &Context<Self>) -> Vec<String> {
        let online = self.link.read(cx).online.get(&key);
        let launchers = online.into_iter().flat_map(|online| online.catalog.launchers(workspace));
        launchers.filter(|launcher| launcher.agent == agent).map(|launcher| launcher.name.clone()).collect()
    }

    pub fn launch(
        &mut self,
        key: Key,
        project: &str,
        workspace: &str,
        launcher: &str,
        agent: bool,
        cx: &mut Context<Self>,
    ) {
        prefs::update(cx, |prefs| *if agent { &mut prefs.agent } else { &mut prefs.shell } = launcher.to_string());
        self.link.update(cx, |link, _| link.open_tab(key, project, workspace, launcher));
    }

    pub fn resume(
        &mut self,
        key: Key,
        conversation: String,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(Screen::Project { key, project }, window, cx);
        self.busy = Some("Resuming");
        self.fetch(
            key,
            Request::Resume { conversation },
            |home, response| {
                home.busy = None;
                home.notice = match response {
                    Response::Failed { reason } => Some(reason),
                    _ => None,
                };
            },
            cx,
        );
    }

    pub fn add_project(
        &mut self,
        key: Key,
        workspace: &str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = path.clone();
        self.fetch(
            key,
            Request::AddProject { path, workspace: Some(workspace.to_string()) },
            move |home, response| match response {
                Response::Failed { reason } => home.notice = Some(reason),
                _ => {
                    home.screen = Screen::Project { key, project };
                    home.pane = Pane::default();
                    home.scroll.set_offset(point(px(0.0), px(0.0)));
                }
            },
            cx,
        );
        window.blur(cx);
    }

    pub fn connect_address(&mut self, cx: &mut Context<Self>) {
        let address = self.address.read(cx).value();
        self.link.update(cx, |link, cx| link.connect_address(&address, cx));
    }

    pub fn open_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen == Screen::Welcome {
            self.screen = Screen::Main;
        }
        if self.screen != Screen::Pair {
            self.go(Screen::Pair, window, cx);
        }
        prefs::update(cx, |prefs| prefs.onboarded = true);
        self.pair_with_link(url, cx);
    }

    pub fn pair_with_link(&mut self, text: &str, cx: &mut Context<Self>) {
        self.link.update(cx, |link, cx| link.pair(text, cx));
    }

    pub fn commit_staged(&mut self, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().trim().to_string();
        let Screen::Project { key, project } = self.screen.clone() else { return };
        if message.is_empty() {
            self.say("Write a commit message first.");
            cx.notify();
            return;
        }
        self.send_then(
            key,
            Request::Act { project, action: nucli_core::uplink::protocol::Action::Commit { message } },
            |home, cx| home.message.update(cx, |field, cx| field.set("", cx)),
            cx,
        );
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let plain = !modifiers.modified();
        match key {
            "down" | "tab" if plain => self.step(true, window, cx),
            "up" if plain => self.step(false, window, cx),
            "tab" if modifiers == Modifiers::shift() => self.step(false, window, cx),
            "escape" if plain && (!self.history.is_empty() || self.sheet.is_some()) => self.back(window, cx),
            "[" if modifiers == Modifiers::command() && (!self.history.is_empty() || self.sheet.is_some()) => {
                self.back(window, cx)
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn swiped(&mut self, event: &BackGestureEvent, window: &mut Window, cx: &mut Context<Self>) {
        let moves = self.sheet.is_none() && !self.history.is_empty() && self.subagent_shown(cx).is_none();
        match event.phase {
            BackGesturePhase::Committed => self.back(window, cx),
            BackGesturePhase::Cancelled if self.swipe > 0.0 => self.stay(),
            BackGesturePhase::Progressed if moves => self.swipe = event.progress.clamp(0.0, 1.0),
            _ => {}
        }
        cx.notify();
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.sheet.is_some().then(|| self.sheet_focus.clone());
        for _ in 0..256 {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            if scope.as_ref().is_none_or(|scope| scope.contains_focused(window, cx)) {
                break;
            }
        }
        ui::reveal();
    }

    fn animate(&mut self, needed: bool, cx: &mut Context<Self>) {
        if !needed {
            self.ticker = None;
        } else if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    let Ok(wait) = this.update(cx, |home, _| match home.screen {
                        Screen::Welcome => ui::WELCOME_TICK,
                        _ => ui::TICK,
                    }) else {
                        break;
                    };
                    cx.background_executor().timer(wait).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn computer_named(&self, name: &str, cx: &Context<Self>) -> Option<Key> {
        self.link
            .read(cx)
            .roster
            .devices
            .iter()
            .find(|device| name.is_empty() || device.name == name)
            .and_then(|device| device.public())
    }

    pub fn control(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        let mirror = self.mirror(cx);
        match command {
            "open" => {
                let found = self.link.read(cx).catalogs().find_map(|(key, catalog)| {
                    let tab = catalog.tabs.iter().find(|tab| tab.title.contains(rest))?;
                    Some((key, tab.id.clone()))
                });
                if let Some((key, tab)) = found {
                    self.open(key, tab, window, cx);
                }
            }
            "back" => self.back(window, cx),
            "swipe" => {
                self.swipe = rest.parse().unwrap_or(0.0);
                cx.notify();
            }
            "start" => self.start(window, cx),
            "computer" => {
                if let Some(key) = self.computer_named(rest, cx) {
                    self.go(Screen::Device(key), window, cx);
                }
            }
            "places" => self.show(Sheet::Places, cx),
            "create" => self.show_create(None, cx),
            "find" => {
                self.go(Screen::Find, window, cx);
                self.find.update(cx, |field, cx| field.set(rest, cx));
            }
            "settings" => self.go(Screen::Settings, window, cx),
            "history" => {
                if let Some((key, workspace)) = self.here(cx) {
                    self.go(Screen::History { key, workspace }, window, cx);
                }
            }
            "section" => {
                let section = match rest {
                    "nucleus" => Section::Nucleus,
                    "board" => Section::Board,
                    "agents" => Section::Agents,
                    _ => Section::Projects,
                };
                self.home(section, window, cx);
            }
            "lane" => {
                self.lane = Lane::ALL.into_iter().find(|lane| lane.title() == rest).unwrap_or_default();
                cx.notify();
            }
            "workspace" => {
                if let Some((key, _)) = self.here(cx) {
                    self.visit(key, rest.to_string(), window, cx);
                }
            }
            "project" => {
                if let Some((key, _)) = self.here(cx) {
                    let path = self.link.read(cx).catalog(&key).and_then(|catalog| {
                        let found = catalog.projects.iter().find(|project| project.name == rest);
                        found.map(|project| project.path.clone())
                    });
                    if let Some(project) = path {
                        self.go(Screen::Project { key, project }, window, cx);
                    }
                }
            }
            "panel" => {
                if let Screen::Project { key, project } = self.screen.clone() {
                    let panel = match rest {
                        "changes" => Panel::Changes,
                        "history" => Panel::Log,
                        "tabs" => Panel::Tabs,
                        _ => Panel::Files,
                    };
                    self.open_pane(key, project, panel, String::new(), cx);
                }
            }
            "search" => {
                if let Screen::Project { key, project } = self.screen.clone() {
                    self.open_search(key, project, window, cx);
                    self.seek.update(cx, |field, cx| field.set(rest, cx));
                }
            }
            "file" | "diff" | "commit" => {
                if let Screen::Project { key, project } = self.screen.clone() {
                    let (project, path) = (project, rest.to_string());
                    let screen = match command {
                        "file" => Screen::File { key, project, path },
                        "diff" => Screen::Diff { key, project, path, commit: None },
                        _ => Screen::Commit { key, project, hash: path },
                    };
                    self.go(screen, window, cx);
                }
            }
            "browse" | "add" => {
                if let Screen::Folders { key, workspace } = self.screen.clone() {
                    if command == "browse" {
                        self.browse(key, rest.to_string(), cx);
                    } else {
                        self.add_project(key, &workspace, rest.to_string(), window, cx);
                    }
                }
            }
            "resume" => {
                if let Screen::History { key, .. } = self.screen.clone()
                    && let Some(Response::History { conversations }) = &self.conversations
                    && let Some(item) = conversations.iter().find(|item| item.title.contains(rest))
                {
                    let (id, project) = (item.id.clone(), item.project.clone());
                    self.resume(key, id, project, window, cx);
                }
            }
            "connect" => {
                let key = self.link.read(cx).nearby.iter().find(|nearby| nearby.name == rest).map(|nearby| nearby.key);
                if let Some(key) = key {
                    self.link.update(cx, |link, cx| link.connect(key, cx));
                }
            }
            "pairlink" => self.pair_with_link(rest, cx),
            "address" => {
                self.address.update(cx, |field, cx| field.set(rest, cx));
                self.connect_address(cx);
            }
            "download" => {
                if let Screen::Project { key, project } = self.screen.clone() {
                    self.download(key, &project, rest, cx);
                }
            }
            "upload" => {
                if let Screen::Project { key, project } = self.screen.clone() {
                    let done = self.link.update(cx, |link, cx| link.upload(key, &project, "", PathBuf::from(rest), cx));
                    cx.spawn(async move |this, cx| {
                        let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
                        let _ = this.update(cx, |home, cx| {
                            home.say(outcome.map_or_else(|reason| reason, |_| "uploaded".into()));
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            "new" => match (self.screen.clone(), self.here(cx)) {
                (Screen::Project { key, project }, _) => self.new_tab(key, &project, "", rest != "shell", cx),
                (_, Some((key, workspace))) => self.new_tab(key, "", &workspace, rest != "shell", cx),
                _ => {}
            },
            "message" => {
                if let (Some(mirror), Ok(index)) = (mirror, rest.parse()) {
                    let (key, tab) = (mirror.read(cx).key, mirror.read(cx).tab.clone());
                    self.message_menu(key, &tab, index, cx);
                }
            }
            "react" => {
                if let (Some((index, code)), true) = (rest.split_once(' '), self.talking.is_some()) {
                    let found = nucli_core::react::search(code).first().map(|emoji| emoji.as_str());
                    if let (Ok(index), Some(emoji)) = (index.parse(), found) {
                        self.change_draft(|draft| draft.react(index, emoji), cx);
                    }
                }
            }
            "say" if matches!(self.sheet, Some(Sheet::Ask { .. })) => {
                self.input.update(cx, |field, cx| field.set(rest, cx));
                self.answer(window, cx);
            }
            "lock" => {
                let mut words = rest.splitn(3, '|').map(|word| word.trim().to_string());
                let title = words.next().unwrap_or_default();
                let found = self.link.read(cx).online.iter().find_map(|(key, online)| {
                    let tab = online.catalog.tabs.iter().find(|tab| tab.title == title)?;
                    Some(format!("{} {}", wire::encode_key(key), tab.id))
                });
                if let Some(id) = found {
                    let (action, text) = (words.next(), words.next().unwrap_or_default());
                    crate::alerts::pressed(crate::alerts::Press { id, action, text });
                }
            }
            "answer" => {
                self.input.update(cx, |field, cx| field.set(rest, cx));
            }
            "say" => {
                self.talk.update(cx, |field, cx| field.set(rest, cx));
                self.send_draft(cx);
            }
            "focus" => {
                if let Some(mirror) = mirror {
                    mirror.update(cx, |mirror, cx| mirror.focus(window, cx));
                }
            }
            "type" => {
                if let Some(mirror) = mirror {
                    mirror.update(cx, |mirror, cx| mirror.type_text(rest, cx));
                }
            }
            "key" => {
                if let Some(mirror) = mirror {
                    mirror.update(cx, |mirror, cx| mirror.press(rest, cx));
                }
            }
            "pick" => {
                let picked = crate::picker::pick_gallery(cx);
                cx.spawn(async move |home, cx| {
                    let files = picked.await.unwrap_or_default();
                    let _ = home.update(cx, |home, _| home.say(format!("picked {} file(s)", files.len())));
                })
                .detach();
            }
            _ => {}
        }
    }

    pub fn any_working(&self, cx: &Context<Self>) -> bool {
        self.link
            .read(cx)
            .online
            .values()
            .flat_map(|online| &online.catalog.tabs)
            .any(|tab| tab.running && tab.activity == Activity::Working)
    }
}

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        spinner::begin_draw(window, cx);
        let still = ui::reduced_motion();
        if cx.reduce_motion() != still {
            cx.set_reduce_motion(still);
        }
        let theme = ui::theme(window, cx);
        window.set_rem_size(px(prefs::get(cx).ui_font_size));
        let animated = match &self.screen {
            Screen::Welcome => self.shown.elapsed() < Duration::from_secs(3),
            Screen::Pair => true,
            Screen::Tab { .. } => self.any_working(cx) || self.sending(cx),
            Screen::Main => self.any_working(cx) || self.sending(cx) || self.nucleus_live(cx),
            _ => self.any_working(cx),
        };
        let loud = self.link.read(cx).transfers.values().filter(|transfer| !transfer.quiet);
        let more = loud.clone().count().saturating_sub(1);
        let moving = loud.last().map(|transfer| {
            let verb = if transfer.upload { "Uploading" } else { "Downloading" };
            let share = if !transfer.upload && transfer.size > 0 {
                format!(" {}%", transfer.done * 100 / transfer.size)
            } else {
                String::new()
            };
            let others = if more > 0 { format!(" and {more} more") } else { String::new() };
            format!("{} {verb} {}{share}{others}", spinner::MARK, transfer.name)
        });
        let toast =
            moving.or_else(|| self.toast.clone().filter(|(_, shown)| shown.elapsed() < TOAST).map(|(text, _)| text));
        self.animate(animated || toast.is_some(), cx);
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let insets = window.insets();
        let edges = insets.effective();
        let bottom = insets.safe_area.bottom;
        let (body, bar) = self.stage(&theme, window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(FAMILY)
            .text_size(rems(1.0))
            .line_height(rems(1.36))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .relative()
            .capture_any_mouse_down(cx.listener(Self::tapped_outside))
            .child(ui::taps())
            .child(div().flex_1().min_h_0().relative().overflow_hidden().child(body))
            .when(bar, |this| this.child(self.bottom_bar(&theme, bottom, cx)))
            .children(toast.map(|text| {
                div()
                    .absolute()
                    .left(edges.left + px(12.0))
                    .right(edges.right + px(12.0))
                    .top(edges.top + px(68.0))
                    .px(px(14.0))
                    .py(px(12.0))
                    .bg(theme.elevated)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(ui::small())
                    .child(spinner::cover())
                    .child(spinner::text(text))
                    .with_animation(("toast", self.moves), ui::motion(), |this, delta| this.opacity(delta))
            }))
            .children(self.sheet_layer(&theme, window, cx))
            .when(!self.history.is_empty() || self.sheet.is_some() || self.subagent_shown(cx).is_some(), |this| {
                this.child(div().absolute().inset_0().on_back_gesture(cx.listener(Self::swiped)))
            })
    }
}

impl Home {
    fn barred(&self, cx: &Context<Self>) -> bool {
        matches!(self.screen, Screen::Main | Screen::Project { .. }) && !self.link.read(cx).roster.devices.is_empty()
    }

    fn stage(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, bool) {
        let Some(at) = self.position(cx) else {
            return (self.page_view(false, theme, window, cx), self.barred(cx));
        };
        window.request_animation_frame();
        let width = Home::width(window);
        let front = self.barred(cx);
        let (mut page, leaving) = match self.leaving.take() {
            Some(page) => (page, true),
            None => match self.history.pop() {
                Some(page) => (page, false),
                None => return (self.page_view(false, theme, window, cx), front),
            },
        };
        self.swap(&mut page);
        let shared = front && self.barred(cx);
        let other = self.page_view(!shared, theme, window, cx);
        self.swap(&mut page);
        let own = self.page_view(!shared, theme, window, cx);
        if leaving {
            self.leaving = Some(page);
        } else {
            self.history.push(page);
        }
        let (under, over) = if leaving { (own, other) } else { (other, own) };
        let place = |view: AnyElement, left: Pixels| {
            div().absolute().top_0().left(left).w(width).h_full().overflow_hidden().child(view)
        };
        let dim = gpui::black().opacity(DIM * (1.0 - at));
        let stage = div()
            .size_full()
            .child(place(under, width * (PARALLAX * (at - 1.0))))
            .child(div().absolute().inset_0().occlude().bg(dim))
            .child(place(over, width * at).border_l_1().border_color(theme.border));
        (stage.into_any_element(), shared)
    }

    fn page_view(&mut self, bar: bool, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let insets = window.insets();
        let (edges, bottom) = (insets.effective(), insets.safe_area.bottom);
        let barred = self.barred(cx);
        let below = if barred { (edges.bottom - px(ui::BAR) - bottom).max(px(0.0)) } else { edges.bottom };
        let body = self.screen_view(theme, window, cx);
        div()
            .id(("page", self.page_id))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .pt(edges.top)
                    .pb(below)
                    .pl(edges.left)
                    .pr(edges.right)
                    .child(body),
            )
            .when(barred && bar, |this| this.child(self.bottom_bar(theme, bottom, cx)))
            .into_any_element()
    }

    fn screen_view(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.screen.clone() {
            Screen::Welcome => self.welcome(theme, cx),
            Screen::Main => self.main(theme, window, cx),
            Screen::Project { key, project } => self.project(key, &project, theme, window, cx),
            Screen::Folders { key, workspace } => self.folders_screen(key, &workspace, theme, cx),
            Screen::File { path, .. } => self.file(&path, theme, cx),
            Screen::Diff { path, commit, .. } => self.diff(&path, commit, theme, cx),
            Screen::Commit { key, project, hash } => self.commit(key, &project, &hash, theme, cx),
            Screen::History { key, workspace } => self.conversations_screen(key, &workspace, theme, cx),
            Screen::Idea { key, workspace, idea } => self.idea_screen(key, &workspace, &idea, theme, cx),
            Screen::Pair => self.pair(theme, cx),
            Screen::Device(key) => self.device(key, theme, cx),
            Screen::Settings => self.settings(theme, cx),
            Screen::Find => self.find_screen(theme, cx),
            Screen::Search { key, project } => self.search_screen(key, &project, theme, cx),
            Screen::Tab { key, tab } => match self.mirror(cx) {
                Some(mirror) if self.chatting(cx) => self.chat_screen(mirror, theme, window, cx),
                Some(mirror) => self.terminal(mirror, theme, window, cx),
                None => {
                    let header = self.tab_header(key, &tab, theme, cx);
                    div().flex_1().flex().flex_col().child(header).into_any_element()
                }
            },
        }
    }
}
