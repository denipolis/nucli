use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use futures::future::{Either, select};
use gpui::{App, AppContext, Context, Entity, Task};
use nucli_core::notice::Event;
use nucli_core::terminal::Feed;
use nucli_core::uplink::devices::{self, Access, Device, Lost};
use nucli_core::uplink::invite;
use nucli_core::uplink::net::{self, Connection, Nearby, NetEvent, Outbox, Routes, Shared};
use nucli_core::uplink::protocol::{Catalog, Hello, Message, Request, Response, Stop};
use nucli_core::uplink::roster::Roster;
use nucli_core::uplink::transfer::Piece;
use nucli_core::uplink::wire::{self, Key};

use crate::chat::Chat;
use crate::kept::{self, Kept};
use crate::replies::Post;

const PORT: u16 = 47100;
const CHAT_PROTOCOL: u32 = 5;
const RESTING: usize = 8;
const SAVING: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(4);
const DIALING: usize = 80;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Online,
    Connecting,
    Offline,
}

pub struct Online {
    pub(crate) conn: u64,
    address: String,
    pub(crate) outbox: Outbox,
    routes: Routes,
    pub catalog: Arc<Catalog>,
    pub hello: Hello,
    pub since: Instant,
    fresh: bool,
}

struct Dialing {
    next: Instant,
    backoff: Duration,
    error: Option<String>,
}

pub struct Check {
    pub name: String,
    pub sas: String,
    pub same: Option<Sender<bool>>,
}

pub struct Link {
    pub posts: Vec<Post>,
    pub(crate) shared: Arc<Shared>,
    pub roster: Roster,
    pub(crate) visitors: HashMap<u64, (Key, Outbox)>,
    path: PathBuf,
    pub online: HashMap<Key, Online>,
    pub kept: HashMap<Key, Kept>,
    unsaved: HashSet<(Key, Option<String>)>,
    saved: Instant,
    dialing: HashMap<Key, Dialing>,
    watched: HashMap<(Key, String), Sender<Feed>>,
    pub chats: HashMap<(Key, String), Chat>,
    pub arrivals: HashMap<(Key, String), crate::question_files::Arrival>,
    chatting: HashSet<(Key, String)>,
    resting: Vec<(Key, String)>,
    recalling: HashSet<(Key, String)>,
    reading: HashSet<(Key, String)>,
    pub joining: bool,
    pub note: Option<String>,
    pub added: Option<String>,
    pub check: Option<Check>,
    pub paired: Option<Key>,
    pub opened: Option<(Key, String)>,
    pub not_opened: Option<String>,
    opening: Option<Key>,
    pub nearby: Vec<Nearby>,
    _browser: Option<crate::nearby::Browser>,
    pub(crate) asks: HashMap<u64, (Key, futures::channel::oneshot::Sender<Response>)>,
    pub(crate) next_ask: u64,
    pub transfers: HashMap<u64, crate::transfers::Transfer>,
    pub(crate) sinks: HashMap<u64, futures::channel::mpsc::UnboundedSender<Piece>>,
    pub(crate) stops: HashMap<u64, Arc<std::sync::atomic::AtomicBool>>,
}

pub fn start(name: String, cx: &mut App) -> Entity<Link> {
    let path = crate::prefs::dir().join("uplink.json");
    let (identity, roster) = devices::load(&path, crate::network::OS);
    let (events, mut received) = futures::channel::mpsc::unbounded();
    let hello = Hello {
        name,
        os: crate::network::OS.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        port: 0,
        protocol: nucli_core::uplink::protocol::PROTOCOL,
        fast_heartbeat: true,
        ..Default::default()
    };
    let shared = Shared::new(identity, hello, events);
    let kept =
        roster.devices.iter().filter_map(|device| device.public()).filter_map(|key| Some((key, Kept::load(&key)?)));
    let kept = kept.collect();
    let browser = crate::nearby::start(&shared);
    let link = cx.new(|_| Link {
        shared,
        roster,
        visitors: HashMap::new(),
        path,
        online: HashMap::new(),
        kept,
        unsaved: HashSet::new(),
        saved: Instant::now(),
        dialing: HashMap::new(),
        watched: HashMap::new(),
        chats: HashMap::new(),
        arrivals: HashMap::new(),
        chatting: HashSet::new(),
        resting: Vec::new(),
        recalling: HashSet::new(),
        reading: HashSet::new(),
        joining: false,
        added: None,
        note: None,
        check: None,
        paired: None,
        opened: None,
        not_opened: None,
        opening: None,
        nearby: Vec::new(),
        _browser: browser,
        asks: HashMap::new(),
        next_ask: 0,
        transfers: HashMap::new(),
        sinks: HashMap::new(),
        stops: HashMap::new(),
        posts: Vec::new(),
    });
    link.update(cx, |link, _| {
        if let Ok(mut hello) = link.shared.hello.lock() {
            link.roster.describe(&mut hello);
        }
    });
    let handling = link.clone();
    cx.spawn(async move |cx| {
        while let Some(event) = received.next().await {
            handling.update(cx, |link, cx| link.handle(event, cx));
        }
    })
    .detach();
    let ticking = link.clone();
    cx.spawn(async move |cx| {
        loop {
            ticking.update(cx, |link, cx| {
                link.dial();
                if link.saved.elapsed() >= SAVING {
                    link.keep(cx);
                }
                crate::alerts::keep(crate::prefs::get(cx).notifications && !link.roster.devices.is_empty());
            });
            cx.background_executor().timer(Duration::from_secs(1)).await;
        }
    })
    .detach();
    if let Ok(text) = std::env::var("NUCLI_PAIR") {
        link.update(cx, |link, cx| link.pair(&text, cx));
    }
    link
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Link {
    pub fn device(&self, key: &Key) -> Option<&Device> {
        self.roster.devices.iter().find(|device| device.public().as_ref() == Some(key))
    }

    fn device_mut(&mut self, key: &Key) -> Option<&mut Device> {
        self.roster.devices.iter_mut().find(|device| device.public().as_ref() == Some(key))
    }

    pub fn device_error(&self, key: &Key) -> Option<&str> {
        self.dialing.get(key).and_then(|dialing| dialing.error.as_deref())
    }

    pub fn fingerprint(&self) -> String {
        wire::fingerprint(&self.shared.identity.public)
    }

    pub fn address(&self, key: &Key) -> Option<String> {
        self.online.get(key).map(|online| online.address.clone())
    }

    pub fn rename(&mut self, name: &str) {
        let hello = match self.shared.hello.lock() {
            Ok(mut hello) => {
                hello.name = name.to_string();
                hello.clone()
            }
            Err(_) => return,
        };
        for online in self.online.values() {
            online.outbox.send(&Message::Hello(hello.clone()));
        }
    }

    fn join(&mut self, addresses: Vec<String>, code: Option<String>, key: Option<Key>, cx: &mut Context<Self>) {
        if self.joining {
            return;
        }
        self.joining = true;
        self.note = None;
        self.check = None;
        net::join(addresses, code, key, Access::View, PORT, &self.shared);
        cx.notify();
    }

    pub fn connect_address(&mut self, address: &str, cx: &mut Context<Self>) {
        let address = address.trim();
        if address.is_empty() {
            self.note = Some("Type the computer's name or address.".into());
            cx.notify();
            return;
        }
        let found = self
            .nearby
            .iter()
            .find(|nearby| nearby.name == address || nearby.addresses.iter().any(|known| known.to_string() == address));
        match found.map(|nearby| nearby.key) {
            Some(key) => self.connect(key, cx),
            None => self.join(vec![address.to_string()], None, None, cx),
        }
    }

    pub fn confirm_same(&mut self, cx: &mut Context<Self>) {
        if let Some(same) = self.check.as_mut().and_then(|check| check.same.take()) {
            let _ = same.send(true);
            cx.notify();
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.joining {
            self.shared.cancel_join();
            self.joining = false;
            self.check = None;
            cx.notify();
        }
    }

    pub fn catalog(&self, key: &Key) -> Option<&Arc<Catalog>> {
        self.online.get(key).map(|online| &online.catalog).or_else(|| self.kept.get(key).map(|kept| &kept.catalog))
    }

    pub fn catalogs(&self) -> impl Iterator<Item = (Key, &Arc<Catalog>)> {
        let keys = self.computers().filter_map(|device| device.public());
        keys.filter_map(|key| Some((key, self.catalog(&key)?)))
    }

    pub fn state(&self, key: &Key) -> State {
        match self.online.get(key) {
            Some(online) if online.fresh => State::Online,
            Some(_) => State::Connecting,
            None if self.dialing.get(key).is_some_and(|dialing| dialing.error.is_none()) => State::Connecting,
            None => State::Offline,
        }
    }

    pub fn writes(&self, key: &Key) -> bool {
        match self.online.get(key) {
            Some(online) if online.fresh => online.catalog.control,
            _ => self.kept.get(key).is_some_and(|kept| kept.control),
        }
    }

    pub fn check(&mut self, key: Key, cx: &mut Context<Self>) -> Task<()> {
        let answer = self.online.contains_key(&key).then(|| {
            let query = serde_json::json!({ "query": "ping" });
            self.ask(key, Request::Query { project: String::new(), query }, cx)
        });
        if answer.is_none() {
            self.retry(&key, cx);
        }
        cx.spawn(async move |this, cx| {
            if let Some(answer) = answer {
                if let Either::Left(_) = select(answer, cx.background_executor().timer(ANSWER)).await {
                    return;
                }
                let _ = this.update(cx, |link, cx| {
                    link.disconnect(&key, cx);
                    link.retry(&key, cx);
                });
            }
            for _ in 0..DIALING {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let trying = |link: &Link| link.is_dialing(&key) || link.state(&key) == State::Connecting;
                if !this.read_with(cx, |link, _| trying(link)).unwrap_or(false) {
                    return;
                }
            }
        })
    }

    pub fn check_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<Key> = self.roster.devices.iter().filter_map(|device| device.public()).collect();
        for key in keys {
            self.check(key, cx).detach();
        }
    }

    fn lose(&mut self, key: &Key, cx: &App) -> Option<Online> {
        let online = self.online.remove(key)?;
        if online.fresh {
            let kept = Kept::new(Arc::unwrap_or_clone(online.catalog.clone()), now());
            self.kept.insert(*key, kept.clone());
            self.unsaved.remove(&(*key, None));
            let key = *key;
            cx.background_executor().spawn(async move { kept.save(&key) }).detach();
        }
        self.drop_asks(*key);
        self.chatting.retain(|(watched, _)| watched != key);
        self.chats.iter_mut().filter(|((watched, _), _)| watched == key).for_each(|(_, chat)| chat.unsynced());
        Some(online)
    }

    pub fn keep(&mut self, cx: &App) {
        self.saved = Instant::now();
        for (key, tab) in std::mem::take(&mut self.unsaved) {
            match tab {
                Some(tab) => self.keep_chat(key, &tab, cx),
                None => {
                    let Some(online) = self.online.get(&key) else { continue };
                    let (catalog, at) = (online.catalog.clone(), now());
                    let save = async move { Kept::new(Arc::unwrap_or_clone(catalog), at).save(&key) };
                    cx.background_executor().spawn(save).detach();
                }
            }
        }
    }

    fn keep_chat(&self, key: Key, tab: &str, cx: &App) {
        let Some(chat) = self.chats.get(&(key, tab.to_string())).map(Chat::keep) else { return };
        let tab = tab.to_string();
        cx.background_executor().spawn(async move { kept::save_chat(&key, &tab, &chat) }).detach();
    }

    fn drop_kept(&mut self, key: &Key) {
        self.kept.remove(key);
        self.unsaved.retain(|(unsaved, _)| unsaved != key);
        kept::forget(key);
    }

    pub fn control(&self, key: &Key) -> bool {
        self.online.get(key).is_some_and(|online| online.catalog.control)
    }

    pub fn ask(
        &mut self,
        key: Key,
        request: Request,
        cx: &mut Context<Self>,
    ) -> futures::channel::oneshot::Receiver<Response> {
        let (sender, receiver) = futures::channel::oneshot::channel();
        let Some(online) = self.online.get(&key) else {
            let _ = sender.send(Response::Failed { reason: "The computer is offline.".into() });
            return receiver;
        };
        self.next_ask += 1;
        let id = self.next_ask;
        online.outbox.send(&Message::Request { id, request });
        self.asks.insert(id, (key, sender));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(15)).await;
            let _ = this.update(cx, |link, _| {
                if let Some((_, sender)) = link.asks.remove(&id) {
                    let reason = "No answer. Nucli on this computer may need an update.".to_string();
                    let _ = sender.send(Response::Failed { reason });
                }
            });
        })
        .detach();
        receiver
    }

    fn asked(&self, key: Key, id: u64) -> bool {
        self.asks.get(&id).is_some_and(|(asked, _)| *asked == key)
    }

    fn drop_asks(&mut self, key: Key) {
        let ids: Vec<u64> = self.asks.iter().filter(|(_, (asked, _))| *asked == key).map(|(id, _)| *id).collect();
        for id in ids {
            self.sinks.remove(&id);
            if let Some(stop) = self.stops.remove(&id) {
                stop.store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some((_, sender)) = self.asks.remove(&id) {
                let _ = sender.send(Response::Failed { reason: crate::transfers::LOST.into() });
            }
        }
    }

    pub fn pairable(&self) -> Vec<&Nearby> {
        let lost = self.lost_computers();
        let unknown = |key| self.device(key).is_none() && lost.iter().all(|(known, _)| known != key);
        self.nearby.iter().filter(|nearby| unknown(&nearby.key)).collect()
    }

    pub fn connect(&mut self, key: Key, cx: &mut Context<Self>) {
        let addresses: Vec<String> = self
            .nearby
            .iter()
            .filter(|nearby| nearby.key == key)
            .flat_map(|nearby| nearby.addresses.iter().map(|address| address.to_string()))
            .collect();
        self.join(addresses, None, Some(key), cx);
    }

    pub fn lost_computers(&self) -> Vec<(Key, String)> {
        let lost = self.roster.lost.iter().flat_map(Lost::computers);
        lost.map(|(key, device)| (key, device.name.clone())).collect()
    }

    pub fn add_again(&mut self, key: Key, cx: &mut Context<Self>) {
        let found = self.roster.lost.iter().flat_map(Lost::computers).find(|(lost, _)| *lost == key);
        let Some((_, device)) = found else { return };
        let nearby = self.nearby.iter().filter(|nearby| nearby.key == key).flat_map(|nearby| &nearby.addresses);
        let known = device.manual.iter().chain(&device.addresses).cloned();
        let addresses = nearby.map(|address| address.to_string()).chain(known).collect();
        self.join(addresses, None, Some(key), cx);
    }

    pub fn open_tab(&mut self, key: Key, project: &str, workspace: &str, launcher: &str) {
        if let Some(online) = self.online.get(&key) {
            self.opening = Some(key);
            online.outbox.send(&Message::Open {
                project: project.to_string(),
                launcher: launcher.to_string(),
                workspace: workspace.to_string(),
                panel: false,
            });
        }
    }

    pub fn retry(&mut self, key: &Key, cx: &mut Context<Self>) {
        if let Some(dialing) = self.dialing.get_mut(key) {
            dialing.next = Instant::now();
            dialing.backoff = Duration::from_secs(2);
        }
        self.dial();
        cx.notify();
    }

    pub fn is_dialing(&self, key: &Key) -> bool {
        self.shared.is_dialing(key)
    }

    pub fn disconnect(&mut self, key: &Key, cx: &mut Context<Self>) {
        if let Some(online) = self.lose(key, cx) {
            online.outbox.close();
        }
        if let Some(dialing) = self.dialing.get_mut(key) {
            dialing.next = Instant::now() + Duration::from_secs(30);
        }
        cx.notify();
    }

    pub fn forget(&mut self, key: &Key, cx: &mut Context<Self>) {
        if let Some(online) = self.online.remove(key) {
            online.outbox.send(&Message::Unpair);
            online.outbox.close();
            self.drop_asks(*key);
        }
        self.roster.devices.retain(|device| device.public().as_ref() != Some(key));
        self.drop_state(key);
        self.save();
        cx.notify();
    }

    pub(crate) fn drop_computer(&mut self, key: &Key, cx: &App) {
        if let Some(online) = self.online.remove(key) {
            self.drop_asks(*key);
            crate::network::close_after(online.outbox, crate::network::FLUSH, cx);
        }
        self.drop_state(key);
    }

    fn drop_state(&mut self, key: &Key) {
        self.dialing.remove(key);
        self.watched.retain(|(watched, _), _| watched != key);
        self.chats.retain(|(watched, _), _| watched != key);
        self.chatting.retain(|(watched, _)| watched != key);
        self.drop_kept(key);
    }

    pub fn set_manual(&mut self, key: &Key, text: &str, cx: &mut Context<Self>) {
        let addresses: Vec<String> =
            text.split(',').map(str::trim).filter(|address| !address.is_empty()).map(String::from).collect();
        if let Some(device) = self.device_mut(key) {
            device.manual = addresses;
        }
        if let Some(dialing) = self.dialing.get_mut(key) {
            dialing.next = Instant::now();
            dialing.backoff = Duration::from_secs(2);
        }
        self.save();
        cx.notify();
    }

    pub fn pair(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(invite) = invite::parse(text) else {
            self.note = Some("Copy the pairing link on your computer first.".into());
            cx.notify();
            return;
        };
        self.join(invite.addresses, Some(invite.code), invite.key, cx);
    }

    pub fn watch(&mut self, key: Key, tab: &str, feeds: Sender<Feed>) {
        self.watched.insert((key, tab.to_string()), feeds.clone());
        if let Some(online) = self.online.get(&key) {
            send_watch(online, tab, feeds);
        }
    }

    pub fn seen(&self, key: Key, tab: &str) {
        if let Some(online) = self.online.get(&key) {
            online.outbox.send(&Message::Seen { tab: tab.to_string() });
        }
    }

    pub fn read_tabs(&mut self, tabs: Vec<(Key, String)>, cx: &mut Context<Self>) {
        let tabs: HashSet<_> = tabs.into_iter().collect();
        for (key, tab) in tabs.difference(&self.reading) {
            self.seen(*key, tab);
        }
        let keys: HashSet<Key> = tabs.iter().map(|(key, _)| *key).collect();
        for (key, tab) in &tabs {
            self.recall(*key, tab, cx);
        }
        self.reading = tabs;
        for key in keys {
            self.chat_watch(key);
        }
    }

    fn recall(&mut self, key: Key, tab: &str, cx: &mut Context<Self>) {
        let place = (key, tab.to_string());
        if self.reading.contains(&place) || !self.chat_capable(&key, tab) {
            return;
        }
        if self.chats.get(&place).is_some_and(|chat| !chat.messages.is_empty()) {
            return;
        }
        if !self.recalling.insert(place.clone()) {
            return;
        }
        let read = cx.background_executor().spawn({
            let tab = place.1.clone();
            async move { kept::chat(&key, &tab) }
        });
        cx.spawn(async move |this, cx| {
            let chat = read.await;
            let _ = this.update(cx, |link, cx| {
                link.recalling.remove(&place);
                let origin = link.origin(key, &place.1);
                let shown = link.chats.entry(place.clone()).or_default();
                if let Some(chat) = chat.filter(|_| shown.messages.is_empty()) {
                    shown.apply(chat, origin);
                    cx.notify();
                }
                if link.reading.contains(&place) {
                    link.read_chat(place.0, place.1);
                }
            });
        })
        .detach();
    }

    fn origin(&self, key: Key, tab: &str) -> Option<crate::viz_media::Origin> {
        let remote = self.catalog(&key)?.tab(tab)?;
        Some(crate::viz_media::Origin {
            key,
            tab: tab.to_string(),
            project: remote.project.clone(),
            workspace: remote.workspace.clone(),
        })
    }

    pub fn chat_capable(&self, key: &Key, tab: &str) -> bool {
        self.online.get(key).is_none_or(|online| online.hello.protocol >= CHAT_PROTOCOL)
            && self.catalog(key).and_then(|catalog| catalog.tab(tab)).is_some_and(|tab| tab.chat)
    }

    fn chat_watch(&mut self, key: Key) {
        let tabs = self.reading.iter().filter(|(watched, _)| *watched == key);
        let tabs: Vec<String> = tabs.map(|(_, tab)| tab.clone()).collect();
        for tab in tabs {
            self.read_chat(key, tab);
        }
    }

    pub fn read_chat(&mut self, key: Key, tab: String) {
        let place = (key, tab);
        let Some(online) = self.online.get(&key) else { return };
        if self.chatting.contains(&place) || self.recalling.contains(&place) || !self.chat_capable(&key, &place.1) {
            return;
        }
        let chat = self.chats.get(&place);
        let agent = chat.and_then(|chat| chat.agent.clone());
        let have = Some(chat.map(Chat::held).unwrap_or_default());
        online.outbox.send(&Message::ChatWatch { tab: place.1.clone(), agent, from: None, have });
        self.chatting.insert(place);
    }

    pub fn read_older(&mut self, key: Key, tab: &str) {
        let place = (key, tab.to_string());
        let Some(online) = self.online.get(&key).filter(|_| self.chatting.contains(&place)) else { return };
        if let Some(from) = self.chats.get_mut(&place).and_then(Chat::older) {
            online.outbox.send(&Message::ChatWatch { tab: place.1, agent: None, from: Some(from), have: None });
        }
    }

    pub fn tell_waiting(&mut self, key: Key, tab: &str) {
        let Some(online) = self.online.get(&key).filter(|online| online.catalog.control) else { return };
        if let Some(texts) = self.chats.get_mut(&(key, tab.to_string())).and_then(|chat| chat.untold()) {
            online.outbox.send(&Message::Waiting { tab: tab.to_string(), texts });
        }
    }

    pub fn show_agent(&mut self, key: Key, tab: &str, agent: Option<String>) {
        self.chats.entry((key, tab.to_string())).or_default().show_agent(agent.clone());
        if self.chatting.contains(&(key, tab.to_string()))
            && let Some(online) = self.online.get(&key)
        {
            online.outbox.send(&Message::ChatWatch { tab: tab.to_string(), agent, from: None, have: None });
        }
    }

    pub fn unwatch(&mut self, key: Key, tab: &str, cx: &App) {
        if self.unsaved.remove(&(key, Some(tab.to_string()))) {
            self.keep_chat(key, tab, cx);
        }
        let place = (key, tab.to_string());
        self.watched.remove(&place);
        self.chatting.remove(&place);
        if let Some(chat) = self.chats.get_mut(&place) {
            chat.rest();
            self.resting.retain(|resting| *resting != place);
            self.resting.push(place);
        }
        while self.resting.len() > RESTING {
            let place = self.resting.remove(0);
            if !self.watched.contains_key(&place) {
                self.chats.remove(&place);
            }
        }
        if let Some(online) = self.online.get(&key) {
            if let Ok(mut routes) = online.routes.lock() {
                routes.remove(tab);
            }
            online.outbox.send(&Message::Unwatch { tab: tab.to_string() });
        }
    }

    pub fn is_read(&self, key: Key, tab: &str) -> bool {
        self.reading.contains(&(key, tab.to_string()))
    }

    pub fn is_watched(&self, key: Key, tab: &str) -> bool {
        self.watched.contains_key(&(key, tab.to_string()))
    }

    pub fn input(&self, key: Key, tab: &str, data: &[u8]) {
        if let Some(online) = self.online.get(&key) {
            online.outbox.input(tab, data);
        }
    }

    pub fn conn(&self, key: &Key) -> Option<u64> {
        self.online.get(key).map(|online| online.conn)
    }

    pub fn hide(&self, key: Key, tab: &str) {
        if let Some(online) = self.online.get(&key) {
            online.outbox.send(&Message::Hide { tab: tab.to_string() });
        }
    }

    pub fn resize(&self, key: Key, tab: &str, cols: usize, rows: usize) {
        if let Some(online) = self.online.get(&key) {
            let (cols, rows) = (cols.min(u16::MAX as usize) as u16, rows.min(u16::MAX as usize) as u16);
            online.outbox.send(&Message::Resize { tab: tab.to_string(), cols, rows, used: true });
        }
    }

    pub(crate) fn dial(&mut self) {
        let now = Instant::now();
        for device in self.roster.dials() {
            let Some(key) = device.public() else { continue };
            if self.online.contains_key(&key) || self.visitors.values().any(|(visited, _)| *visited == key) {
                continue;
            }
            let dialing =
                self.dialing.entry(key).or_insert(Dialing { next: now, backoff: Duration::from_secs(2), error: None });
            let mut addresses = device.manual.clone();
            for nearby in self.nearby.iter().filter(|nearby| nearby.key == key) {
                addresses.extend(nearby.addresses.iter().map(|address| address.to_string()));
            }
            addresses.extend(device.addresses.iter().cloned());
            let mut seen = std::collections::HashSet::new();
            addresses.retain(|address| seen.insert(address.clone()));
            if addresses.is_empty() && !nucli_core::uplink::network::phone(&device.os) {
                dialing.error.get_or_insert_with(|| "No address of this computer is known.".into());
            }
            if self.shared.is_dialing(&key) || dialing.next > now || addresses.is_empty() {
                continue;
            }
            net::dial(key, addresses, PORT, &self.shared);
        }
    }

    fn handle(&mut self, event: NetEvent, cx: &mut Context<Self>) {
        match event {
            NetEvent::Connected(connection) => self.connected(connection, cx),
            NetEvent::Message(conn, message) => self.message(conn, message, cx),
            NetEvent::Closed(conn) => {
                self.visitors.remove(&conn);
                let closed: Vec<Key> =
                    self.online.iter().filter(|(_, online)| online.conn == conn).map(|(key, _)| *key).collect();
                for key in closed {
                    self.roster.parted(&wire::encode_key(&key));
                    self.lose(&key, cx);
                }
            }
            NetEvent::DialFailed(key, error) => {
                if !self.online.contains_key(&key)
                    && !self.shared.is_dialing(&key)
                    && let Some(dialing) = self.dialing.get_mut(&key)
                {
                    dialing.next = Instant::now() + dialing.backoff;
                    dialing.backoff = (dialing.backoff * 2).min(Duration::from_secs(30));
                    dialing.error = Some(error);
                }
            }
            NetEvent::Paired { key, hello, address, access, invites } => {
                self.paired(key, hello, address, access, invites, cx)
            }
            NetEvent::JoinFailed(reason) => {
                if !self.joining {
                    return;
                }
                self.joining = false;
                self.check = None;
                self.note = Some(reason);
            }
            NetEvent::Nearby(found) => {
                if let Some(dialing) = self.dialing.get_mut(&found.key)
                    && !self.shared.is_dialing(&found.key)
                {
                    dialing.next = Instant::now();
                    dialing.backoff = Duration::from_secs(2);
                }
                self.nearby.retain(|nearby| nearby.fullname != found.fullname && nearby.key != found.key);
                if self.nearby.len() < 64 {
                    self.nearby.push(found);
                }
                self.dial();
            }
            NetEvent::Gone(fullname) => self.nearby.retain(|nearby| nearby.fullname != fullname),
            NetEvent::Chunk(conn, id, data) => {
                let from = self.online.iter().find(|(_, online)| online.conn == conn).map(|(key, _)| *key);
                if from.is_some_and(|key| self.asked(key, id)) {
                    self.chunk(id, data);
                }
            }
            NetEvent::Confirm { name, sas, same } => {
                if self.joining {
                    self.check = Some(Check { name: devices::one_line(&name), sas, same });
                }
            }
            NetEvent::Input(..)
            | NetEvent::Older
            | NetEvent::PairingFailed { .. }
            | NetEvent::CaughtUp(..)
            | NetEvent::Approve { .. }
            | NetEvent::Declined { .. } => {
                return;
            }
        }
        cx.notify();
    }

    fn connected(&mut self, connection: Connection, cx: &App) {
        if connection.outbox.is_closed() {
            return;
        }
        let key = connection.key;
        if let Some(dialing) = self.dialing.get_mut(&key) {
            dialing.next = Instant::now();
            dialing.backoff = Duration::from_secs(2);
            dialing.error = None;
        }
        let encoded = wire::encode_key(&key);
        if self.roster.is_blocked(&encoded) {
            connection.outbox.close();
            return;
        }
        let greeting = self.roster.arrive(&encoded, &connection.hello, Some(connection.address.to_string()));
        let Some(device) = self.device_mut(&key) else {
            self.visited(connection, greeting, cx);
            return;
        };
        for words in greeting.into_iter().filter(|_| !device.member) {
            connection.outbox.send(&Message::Network(words));
        }
        device.seen = now();
        let invited = device.invited.filter(|_| !device.member);
        let online = Online {
            conn: connection.id,
            address: connection.address.to_string(),
            outbox: connection.outbox,
            routes: connection.routes,
            catalog: self.catalog(&key).cloned().unwrap_or_default(),
            hello: connection.hello,
            since: Instant::now(),
            fresh: false,
        };
        self.chatting.retain(|(watched, _)| *watched != key);
        for ((watched_key, tab), feeds) in &self.watched {
            if *watched_key == key {
                send_watch(&online, tab, feeds.clone());
                if self.reading.contains(&(key, tab.clone())) {
                    online.outbox.send(&Message::Seen { tab: tab.clone() });
                }
            }
        }
        if let Some(previous) = self.online.insert(key, online) {
            previous.outbox.close();
            self.drop_asks(key);
        }
        self.save();
        if let Some(role) = invited {
            let name = self.shared.hello.lock().map(|hello| hello.name.clone()).unwrap_or_default();
            let turn = self.roster.admit(&encoded, role, &name);
            self.follow(turn, None, cx);
        }
        self.tell(None);
    }

    fn message(&mut self, conn: u64, message: Message, cx: &App) {
        let Some(key) = self.online.iter().find(|(_, online)| online.conn == conn).map(|(key, _)| *key) else {
            if let (Message::Network(gossip), Some((key, _))) = (message, self.visitors.get(&conn)) {
                self.hear(conn, *key, gossip, cx);
            }
            return;
        };
        match message {
            Message::Catalog(catalog) => {
                if let Some(online) = self.online.get_mut(&key) {
                    online.since = Instant::now();
                    let previous = std::mem::replace(&mut online.catalog, Arc::new(catalog));
                    let fresh = std::mem::replace(&mut online.fresh, true);
                    self.unsaved.insert((key, None));
                    if crate::prefs::get(cx).notifications && (fresh || !crate::alerts::active()) {
                        self.alert(key, &previous);
                    }
                }
                self.chat_watch(key);
            }
            Message::Stop { tab, reason: Stop::Behind } => {
                if let (Some(online), Some(feeds)) = (self.online.get(&key), self.watched.get(&(key, tab.clone()))) {
                    send_watch(online, &tab, feeds.clone());
                }
                self.chatting.remove(&(key, tab));
                self.chat_watch(key);
            }
            Message::Stop { tab, .. } => {
                self.chatting.remove(&(key, tab.clone()));
                self.watched.remove(&(key, tab));
            }
            Message::Chat { tab, chat } => {
                if self.chatting.contains(&(key, tab.clone())) {
                    let origin = self.origin(key, &tab);
                    self.unsaved.insert((key, Some(tab.clone())));
                    let shown = self.chats.entry((key, tab)).or_default();
                    shown.apply(*chat, origin);
                    shown.sync();
                }
            }
            Message::Response { id, response } => {
                if !self.asked(key, id) {
                    return;
                }
                self.finish_transfer(id, &response);
                if let Some((_, sender)) = self.asks.remove(&id) {
                    let _ = sender.send(response);
                }
            }
            Message::Opened { tab } => {
                if self.opening.take() == Some(key) {
                    self.opened = Some((key, tab));
                }
            }
            Message::NotOpened { reason } => {
                if self.opening.take_if(|opener| *opener == key).is_some() {
                    self.not_opened = Some(reason);
                }
            }
            Message::Network(gossip) => self.hear(conn, key, gossip, cx),
            Message::Hello(hello) => {
                if let Some(device) =
                    self.roster.devices.iter_mut().find(|device| device.public().as_ref() == Some(&key))
                {
                    device.name = devices::one_line(&hello.name);
                    device.os = hello.os;
                }
                self.save();
            }
            Message::Sending { id, size } if self.asked(key, id) => self.sending(id, size),
            Message::Unpair => {
                self.roster.devices.retain(|device| device.public().as_ref() != Some(&key));
                if let Some(online) = self.online.remove(&key) {
                    online.outbox.close();
                }
                self.drop_kept(&key);
                self.save();
            }
            _ => {}
        }
    }

    fn alert(&mut self, key: Key, previous: &Catalog) {
        let Some(catalog) = self.online.get(&key).map(|online| online.catalog.clone()) else { return };
        let device = self.device(&key).map(|device| device.name.clone()).unwrap_or_default();
        let tells = |tab: &str| self.online.values().any(|online| online.catalog.runs(tab));
        for alert in nucli_core::uplink::protocol::alerts(previous, &catalog, tells) {
            if self.is_read(key, &alert.tab) && crate::alerts::active() {
                continue;
            }
            let project = catalog
                .tab(&alert.tab)
                .and_then(|tab| catalog.projects.iter().find(|project| project.path == tab.project));
            let place = match project.filter(|project| !project.name.is_empty()) {
                Some(project) => format!("{device} · {}", project.name),
                None => device.clone(),
            };
            let finished = alert.event == Event::Finished;
            self.posts.push(Post { key, tab: alert.tab, title: alert.title, place, text: alert.text, finished });
        }
    }

    fn paired(&mut self, key: Key, hello: Hello, address: Option<String>, access: Access, invites: bool, cx: &App) {
        let name = devices::one_line(&hello.name);
        let old = hello.sign.is_empty();
        let own = match self.enter(key, &hello, invites) {
            Ok(own) => own,
            Err(reason) => {
                self.joining = false;
                self.check = None;
                self.note = Some(reason);
                return;
            }
        };
        self.roster.devices.retain(|device| device.public().as_ref() != Some(&key));
        let mut device = Device {
            key: wire::encode_key(&key),
            sign: hello.sign,
            name: name.clone(),
            os: hello.os,
            access: if old { access } else { Access::None },
            paired: now(),
            seen: now(),
            ..Default::default()
        };
        if let Some(address) = address {
            device.learn(address);
        }
        self.roster.devices.push(device);
        self.joining = false;
        self.check = None;
        self.note = Some(format!("Paired with {name}."));
        self.paired = Some(key);
        self.dialing.remove(&key);
        self.save();
        if own {
            self.welcome(key, cx);
        }
        self.dial();
    }

    pub(crate) fn save(&self) {
        devices::save(&self.path, &self.shared.identity, &self.roster);
        if let Ok(mut trusted) = self.shared.trusted.lock() {
            *trusted = self.roster.trusted().into_iter().collect();
        }
    }
}

fn send_watch(online: &Online, tab: &str, feeds: Sender<Feed>) {
    if let Ok(mut routes) = online.routes.lock() {
        routes.insert(tab.to_string(), feeds);
    }
    online.outbox.send(&Message::Watch { tab: tab.to_string() });
}
