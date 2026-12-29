mod act;
pub mod blocked;
pub mod chat;
pub mod computers;
pub mod files;
pub(crate) mod host;
pub mod lost;
pub mod mark;
mod members;
pub mod nucleus;
mod outside;
pub mod page;
#[cfg(test)]
mod paired;
pub mod pairing;
mod relay;
mod remote;
pub mod remote_actions;
pub mod sharing;
pub mod sidebar;
mod transfers;
#[cfg(test)]
mod twins;

pub(crate) use host::landing;
pub use nucli_core::uplink::place::MIRROR;
pub use nucli_core::uplink::{devices, history, invite, net, network, pace, place, protocol, roster, transfer, wire};
pub use transfers::{LOST, OFFLINE};

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use gpui::{App, AppContext, Context, Entity, Global, Task};
use nucli_core::notice::Event;

use crate::notices::Banner;
use crate::session::{Activity, Remote, Session};
use crate::settings::{self, Alert};
use crate::store::{self, Launcher};
use crate::terminal::{Feed, Request};
use devices::{Access, Device};
use net::{Connection, Discovery, Nearby, NetEvent, Outbox, Pairing, Routes, Server, Shared};
use pace::{SCREEN, Stream};
use protocol::{Catalog, Hello, Message, RemoteLauncher, RemoteProject, RemoteTab, RemoteWorkspace, Stop};
use roster::Roster;
use wire::Key;

const NEARBY: usize = 64;
const CALM: Duration = Duration::from_secs(1);
const NOT_OPENED: &str = "The tab did not open";
const NOT_THERE: &str = "This project is not open on that computer any more.";
const NOT_STARTED: &str = "The program could not be started on that computer.";

pub struct UplinkHandle(pub Entity<Uplink>);

impl Global for UplinkHandle {}

pub fn uplink(cx: &App) -> Option<Entity<Uplink>> {
    cx.try_global::<UplinkHandle>().map(|handle| handle.0.clone())
}

pub fn is_linked(key: &Key, cx: &App) -> bool {
    uplink(cx).is_some_and(|uplink| uplink.read(cx).links.contains_key(key))
}

pub fn shows(key: &Key, tab: &str, cx: &App) -> bool {
    uplink(cx).is_some_and(|uplink| uplink.read(cx).watchers_of(tab).contains(key))
}

pub fn watch(tab: &str, cx: &mut App) {
    if let Some(uplink) = uplink(cx) {
        uplink.update(cx, |uplink, cx| uplink.watch_unseen(tab, cx));
    }
}

pub fn is_mirror(id: &str) -> bool {
    id.starts_with(MIRROR)
}

pub fn mirror_id(key: &Key, tab: &str) -> String {
    format!("{MIRROR}{}:{tab}", &wire::encode_key(key)[..12])
}

fn tap(outbox: &Outbox, stream: &Arc<Stream>) -> crate::terminal::Tap {
    let (outbox, stream, id) = (outbox.clone(), stream.clone(), plain_id(&stream.tab).to_string());
    let mut copied = false;
    Box::new(move |feed| {
        if !stream.is_live() || outbox.is_closed() {
            return false;
        }
        match feed {
            Feed::Start { .. } => {
                copied = false;
                outbox.copy(&id, feed, &stream)
            }
            Feed::Bytes { local: false, .. } if !std::mem::replace(&mut copied, true) => {
                outbox.copy(&id, feed, &stream)
            }
            _ => outbox.feed(&id, feed, &stream),
        }
    })
}

pub fn sibling_id(id: &str, tab: &str) -> String {
    match id.rsplit_once(':') {
        Some((head, _)) => format!("{head}:{tab}"),
        None => tab.to_string(),
    }
}

pub fn plain_id(id: &str) -> &str {
    match id.strip_prefix(MIRROR) {
        Some(rest) => rest.split_once(':').map_or(rest, |(_, tab)| tab),
        None => id,
    }
}

fn valid_tab(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|char| char.is_ascii_alphanumeric() || char == '-')
}

fn typing(data: &[u8]) -> bool {
    !matches!(data, b"\x1b[I" | b"\x1b[O") && !data.starts_with(b"\x1b[<") && !data.starts_with(b"\x1b[M")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or(0)
}

pub type FileList = std::sync::Arc<std::collections::HashSet<String>>;

pub struct Link {
    pub conn: u64,
    pub hello: Hello,
    pub address: std::net::SocketAddr,
    initiator: bool,
    outbox: Outbox,
    routes: Routes,
    pub catalog: Option<Arc<Catalog>>,
    sent: Option<Arc<Catalog>>,
}

struct Watcher {
    conn: u64,
    key: Key,
    tab: String,
    stream: Arc<Stream>,
    size: Option<(usize, usize)>,
}

struct Visitor {
    key: Key,
    outbox: Outbox,
    heard: bool,
}

pub struct Target {
    pub key: Key,
    pub tab: String,
    feeds: std::sync::mpsc::Sender<Feed>,
    watched: Arc<AtomicBool>,
}

struct Dialing {
    next: Instant,
    backoff: Duration,
    error: Option<String>,
}

type Opening = (Key, String, Option<(String, crate::splits::Direction)>);

pub struct Uplink {
    pub shared: Arc<Shared>,
    pub roster: Roster,
    visitors: HashMap<u64, Visitor>,
    path: PathBuf,
    server: Option<Server>,
    discovery: Option<Discovery>,
    announced: Option<(String, u16)>,
    pub error: Option<String>,
    pub links: HashMap<Key, Link>,
    pub nearby: Vec<Nearby>,
    pub dialog: Option<pairing::Dialog>,
    dialog_left: Option<pairing::Dialog>,
    pub note: Option<String>,
    pub news: Vec<(String, String, Option<PathBuf>)>,
    pub(crate) plan: Option<outside::Plan>,
    dialing: HashMap<Key, Dialing>,
    watchers: Vec<Watcher>,
    pub mirrors: HashMap<String, Target>,
    outboxes: Arc<Mutex<HashMap<Key, Outbox>>>,
    push: Option<Task<()>>,
    opening: Option<Opening>,
    opens: u64,
    pub split: Option<(String, crate::splits::Direction)>,
    pub files: HashMap<PathBuf, (u64, Option<FileList>)>,
    transfers: transfers::Transfers,
    pub histories: HashMap<Key, (Instant, Option<Vec<protocol::RemoteConversation>>)>,
    chats: HashMap<(u64, String), chat::Synced>,
    last: HashMap<Key, (u64, Arc<Catalog>)>,
    pub heard: VecDeque<String>,
    pub missed: HashSet<(String, Key)>,
    passing: Vec<(Key, Key, Instant)>,
    pub copied: HashMap<String, Instant>,
    pub copying: HashSet<String>,
}

pub fn init(cx: &mut App) {
    cx.background_executor().spawn(async { crate::handover::clean() }).detach();
    let path = crate::paths::data_dir().join("uplink.json");
    let (identity, roster) = devices::load(&path, std::env::consts::OS);
    start(identity, roster, path, cx);
}

fn start(identity: wire::Identity, roster: Roster, path: PathBuf, cx: &mut App) -> Entity<Uplink> {
    let (events, mut received) = futures::channel::mpsc::unbounded();
    let shared = Shared::new(identity, Hello::default(), events);
    let entity = cx.new(|_| Uplink::new(shared, roster, path));
    cx.set_global(UplinkHandle(entity.clone()));
    let events_entity = entity.clone();
    cx.spawn(async move |cx| {
        while let Some(event) = received.next().await {
            events_entity.update(cx, |uplink, cx| uplink.handle(event, cx));
        }
    })
    .detach();
    let ticking = entity.clone();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            ticking.update(cx, |uplink, cx| uplink.tick(cx));
        }
    })
    .detach();
    let settings_entity = entity.clone();
    cx.observe_global::<settings::Settings>(move |cx| settings_entity.update(cx, |uplink, cx| uplink.apply(cx)))
        .detach();
    let store_entity = entity.clone();
    cx.observe(&store::store(cx), move |_, cx| {
        store_entity.update(cx, |uplink, cx| {
            uplink.forget_closed_mirrors(cx);
            uplink.schedule_push(cx);
        })
    })
    .detach();
    entity.update(cx, |uplink, cx| uplink.apply(cx));
    entity
}

impl Uplink {
    fn new(shared: Arc<Shared>, roster: Roster, path: PathBuf) -> Uplink {
        let uplink = Uplink {
            roster,
            visitors: HashMap::new(),
            shared,
            path,
            server: None,
            discovery: None,
            announced: None,
            error: None,
            links: HashMap::new(),
            nearby: Vec::new(),
            dialog: None,
            dialog_left: None,
            note: None,
            news: Vec::new(),
            plan: None,
            dialing: HashMap::new(),
            watchers: Vec::new(),
            mirrors: HashMap::new(),
            outboxes: Default::default(),
            push: None,
            opening: None,
            opens: 0,
            split: None,
            files: HashMap::new(),
            transfers: Default::default(),
            histories: HashMap::new(),
            chats: HashMap::new(),
            last: HashMap::new(),
            heard: VecDeque::new(),
            missed: HashSet::new(),
            passing: Vec::new(),
            copied: HashMap::new(),
            copying: HashSet::new(),
        };
        uplink.trust();
        uplink
    }

    pub fn enabled(cx: &App) -> bool {
        settings::get(cx).uplink.enabled
    }

    pub fn port(&self) -> Option<u16> {
        self.server.as_ref().map(|server| server.port)
    }

    pub fn identity(&self) -> &Key {
        &self.shared.identity.public
    }

    fn trust(&self) {
        if let Ok(mut trusted) = self.shared.trusted.lock() {
            *trusted = self.roster.trusted().into_iter().collect();
        }
        if let Ok(mut blocked) = self.shared.blocked.lock() {
            let devices = self.roster.devices.iter().filter(|device| device.blocked);
            *blocked = devices.filter_map(Device::public).collect();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        devices::save(&self.path, &self.shared.identity, &self.roster);
        self.trust();
        cx.notify();
    }

    pub fn device(&self, key: &Key) -> Option<&Device> {
        self.roster.devices.iter().find(|device| device.public().as_ref() == Some(key))
    }

    fn device_mut(&mut self, key: &Key) -> Option<&mut Device> {
        self.roster.devices.iter_mut().find(|device| device.public().as_ref() == Some(key))
    }

    pub fn device_name(&self, key: &Key) -> String {
        let left = || Some(self.roster.network.as_ref()?.known_as(&wire::encode_key(key))?.to_string());
        self.device(key).map(|device| device.name.clone()).or_else(left).unwrap_or_else(|| wire::fingerprint(key))
    }

    pub fn pairing(&self) -> Option<(String, Duration, u32)> {
        let pairing = self.shared.pairing.lock().ok()?;
        let current = pairing.as_ref()?;
        let left = current.expires.saturating_duration_since(Instant::now());
        (!left.is_zero()).then(|| (current.code.clone(), left, current.attempts))
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let config = settings::get(cx).uplink.clone();
        if !config.enabled {
            if self.server.is_some() || self.discovery.is_some() || !self.links.is_empty() {
                self.stop(cx);
            }
            return;
        }
        let mut hello = Hello {
            name: config.device_name(),
            os: std::env::consts::OS.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            port: config.port,
            protocol: protocol::PROTOCOL,
            fast_heartbeat: true,
            ..Default::default()
        };
        self.roster.describe(&mut hello);
        let renamed = self.shared.hello.lock().map(|current| *current != hello).unwrap_or(true);
        if let Ok(mut current) = self.shared.hello.lock() {
            *current = hello.clone();
        }
        if self.server.as_ref().is_some_and(|server| server.port != config.port) {
            self.server = None;
        }
        if self.server.is_none() {
            match net::listen(config.port, &self.shared) {
                Ok(server) => {
                    self.server = Some(server);
                    self.error = None;
                }
                Err(error) => {
                    self.error = Some(format!("Port {} is not available: {error}", config.port));
                }
            }
        }
        let moved = self.shared.excluded.lock().map(|current| *current != config.excluded_networks).unwrap_or(false);
        if moved {
            if let Ok(mut current) = self.shared.excluded.lock() {
                *current = config.excluded_networks.clone();
            }
            self.discovery = None;
            self.announced = None;
            let incoming: Vec<Key> =
                self.links.iter().filter(|(_, link)| !link.initiator).map(|(key, _)| *key).collect();
            for key in incoming {
                self.disconnect(&key, cx);
            }
        }
        if self.discovery.is_none() && !cfg!(test) {
            self.discovery = Discovery::start(&self.shared);
        }
        self.announce();
        if renamed {
            for link in self.links.values() {
                link.outbox.send(&Message::Hello(hello.clone()));
            }
        }
        self.recall_led(cx);
        cx.notify();
    }

    fn recall_led(&mut self, cx: &mut Context<Self>) {
        let store = store::store(cx);
        let known = store.read(cx).led.iter().filter(|led| store.read(cx).session(&led.tab).is_none());
        let known = known.filter_map(|led| Some((led.clone(), led.seen.clone()?)));
        for (led, seen) in known.collect::<Vec<_>>() {
            let id = led.tab.clone();
            let Some(key) = self.key_of(&id).filter(|key| !self.links.contains_key(key)) else { continue };
            let path = place::path(&key, &seen.project);
            self.add_mirror(key, seen, place::name(&path), cx);
            store.update(cx, |store, cx| {
                let holds = |state: &&mut store::Workspace| !state.closed && led.belongs(state);
                let Some(state) = store.workspaces.iter_mut().find(holds) else { return };
                let project = state.projects.iter_mut().find(|project| project.path == path);
                let project = project.unwrap_or(&mut state.scratch);
                if !project.tabs.contains(&id) {
                    project.tabs.push(id);
                }
                cx.notify();
            });
        }
    }

    fn announce(&mut self) {
        let Some(discovery) = &self.discovery else { return };
        let Ok(hello) = self.shared.hello.lock().map(|hello| hello.clone()) else { return };
        let state = (hello.name.clone(), hello.port);
        if self.announced.as_ref() != Some(&state) && self.server.is_some() {
            discovery.announce(&self.shared.identity.public, &state.0, state.1);
            self.announced = Some(state);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.server = None;
        self.discovery = None;
        self.announced = None;
        self.error = None;
        if let Ok(mut pairing) = self.shared.pairing.lock() {
            *pairing = None;
        }
        for (key, link) in std::mem::take(&mut self.links) {
            link.outbox.close();
            self.drop_transfers(key);
        }
        self.visitors.drain().for_each(|(_, visitor)| visitor.outbox.close());
        if let Ok(mut outboxes) = self.outboxes.lock() {
            outboxes.clear();
        }
        self.nearby.clear();
        self.dialing.clear();
        self.close_dialog(cx);
        self.note = None;
        let watched: Vec<String> = self
            .watchers
            .drain(..)
            .map(|watcher| {
                watcher.stream.end();
                watcher.tab
            })
            .collect();
        for tab in watched {
            self.release(&tab, cx);
        }
        let mirrors: Vec<String> = self.mirrors.keys().cloned().collect();
        for id in mirrors {
            self.close_mirror(&id, cx);
        }
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if !Uplink::enabled(cx) {
            return;
        }
        if self.server.is_none() {
            self.apply(cx);
        }
        if let Ok(mut pairing) = self.shared.pairing.lock()
            && pairing.as_ref().is_some_and(|current| current.expires <= Instant::now())
        {
            *pairing = None;
        }
        self.keep_code(cx);
        self.announce();
        self.dial(cx);
        self.watchers.retain(|watcher| watcher.stream.is_live());
        self.tick_chats(cx);
    }

    fn tick_chats(&self, cx: &mut Context<Self>) {
        cx.defer(chat::tick);
    }

    fn dial(&mut self, cx: &mut Context<Self>) {
        let port = settings::get(cx).uplink.port;
        let now = Instant::now();
        let candidates: Vec<(Key, Vec<String>)> = self
            .roster
            .dials()
            .filter_map(|device| {
                let key = device.public()?;
                if self.links.contains_key(&key) || self.visitors.values().any(|visitor| visitor.key == key) {
                    return None;
                }
                if self.shared.is_dialing(&key) || self.dialing.get(&key).is_some_and(|dialing| dialing.next > now) {
                    return None;
                }
                let mut addresses: Vec<String> = device.manual.clone();
                for nearby in self.nearby.iter().filter(|nearby| nearby.key == key) {
                    addresses.extend(nearby.addresses.iter().map(|address| address.to_string()));
                }
                addresses.extend(device.addresses.iter().cloned());
                let mut seen = std::collections::HashSet::new();
                addresses.retain(|address| seen.insert(address.clone()));
                (!addresses.is_empty()).then_some((key, addresses))
            })
            .collect();
        for (key, addresses) in candidates {
            self.dialing.entry(key).or_insert(Dialing { next: now, backoff: Duration::from_secs(2), error: None });
            net::dial(key, addresses, port, &self.shared);
        }
    }

    pub fn dial_error(&self, key: &Key) -> Option<&str> {
        self.dialing.get(key).and_then(|dialing| dialing.error.as_deref())
    }

    fn handle(&mut self, event: NetEvent, cx: &mut Context<Self>) {
        if !Uplink::enabled(cx) {
            if let NetEvent::Connected(connection) = event {
                connection.outbox.close();
            }
            return;
        }
        match event {
            NetEvent::Connected(connection) => self.connected(connection, cx),
            NetEvent::Message(conn, message) => self.message(conn, message, cx),
            NetEvent::Input(conn, tab, data) => self.host_input(conn, &tab, &data, cx),
            NetEvent::Chunk(conn, id, data) => {
                if let Some((key, _)) = self.link_of(conn) {
                    self.chunk(key, id, data);
                }
            }
            NetEvent::CaughtUp(conn, stream) => self.copy_again(conn, &stream, SCREEN, cx),
            NetEvent::Closed(conn) => self.closed(conn, cx),
            NetEvent::DialFailed(key, error) => {
                if !self.links.contains_key(&key)
                    && !self.shared.is_dialing(&key)
                    && let Some(dialing) = self.dialing.get_mut(&key)
                {
                    dialing.next = Instant::now() + dialing.backoff;
                    dialing.backoff = (dialing.backoff * 2).min(Duration::from_secs(10));
                    dialing.error = Some(error);
                }
                cx.notify();
            }
            NetEvent::Paired { key, hello, address, access, invites } => {
                self.paired(key, hello, address, access, invites, cx)
            }
            NetEvent::Approve { key, hello, sas, invites, answer } => self.asked(key, hello, sas, invites, answer, cx),
            NetEvent::Declined { key, name } => self.declined(key, name, cx),
            NetEvent::Confirm { name, sas, same } => self.confirmed(name, sas, same, cx),
            NetEvent::Older => self.older_asked(cx),
            NetEvent::PairingFailed { attempts, ended } => self.pairing_failed(attempts, ended, cx),
            NetEvent::JoinFailed(reason) => self.join_failed(reason, cx),
            NetEvent::Nearby(found) => {
                if let Some(dialing) = self.dialing.get_mut(&found.key)
                    && !self.shared.is_dialing(&found.key)
                {
                    dialing.next = Instant::now();
                    dialing.backoff = Duration::from_secs(2);
                }
                self.nearby.retain(|nearby| nearby.fullname != found.fullname && nearby.key != found.key);
                if self.nearby.len() < NEARBY {
                    self.nearby.push(found);
                }
                cx.notify();
            }
            NetEvent::Gone(fullname) => {
                self.nearby.retain(|nearby| nearby.fullname != fullname);
                cx.notify();
            }
        }
    }

    fn connected(&mut self, connection: Connection, cx: &mut Context<Self>) {
        let key = connection.key;
        let encoded = wire::encode_key(&key);
        if connection.outbox.is_closed() || self.roster.is_blocked(&encoded) {
            connection.outbox.close();
            return;
        }
        if let Some(dialing) = self.dialing.get_mut(&key) {
            dialing.next = Instant::now();
            dialing.backoff = Duration::from_secs(2);
            dialing.error = None;
        }
        let address = if connection.initiator {
            connection.address
        } else {
            std::net::SocketAddr::new(connection.address.ip(), connection.hello.port.max(1))
        };
        let listens = connection.initiator || connection.hello.port > 0;
        self.locate(cx);
        let greeting = self.roster.arrive(&encoded, &connection.hello, listens.then(|| address.to_string()));
        let Some(device) = self.device_mut(&key) else {
            self.visited(connection, greeting, cx);
            return;
        };
        for words in greeting.into_iter().filter(|_| !device.member) {
            connection.outbox.send(&Message::Network(words));
        }
        device.seen = now();
        self.keep_last(key);
        if let Some(existing) = self.links.get(&key) {
            existing.outbox.close();
            let conn = existing.conn;
            self.drop_watchers(conn, cx);
            self.drop_transfers(key);
        }
        if let Ok(mut outboxes) = self.outboxes.lock() {
            outboxes.insert(key, connection.outbox.clone());
        }
        self.links.insert(
            key,
            Link {
                conn: connection.id,
                hello: connection.hello,
                address,
                initiator: connection.initiator,
                outbox: connection.outbox,
                routes: connection.routes,
                catalog: None,
                sent: None,
            },
        );
        self.save(cx);
        self.greet_member(key, cx);
        self.push_catalogs(true, cx);
        let mirrors: Vec<String> = self
            .mirrors
            .iter()
            .filter(|(_, target)| target.key == key && target.watched.load(Ordering::Acquire))
            .map(|(id, _)| id.clone())
            .collect();
        for id in mirrors {
            self.watch(&id, cx);
        }
        cx.notify();
    }

    fn keep_last(&mut self, key: Key) {
        if let Some(catalog) = self.links.get(&key).and_then(|link| link.catalog.clone()) {
            self.last.insert(key, (now(), catalog));
        }
    }

    pub fn known(&self, key: &Key) -> Option<(&Catalog, Option<u64>)> {
        match self.links.get(key).and_then(|link| link.catalog.as_deref()) {
            Some(catalog) => Some((catalog, None)),
            None => self.last.get(key).map(|(at, catalog)| (&**catalog, Some(*at))),
        }
    }

    fn link_of(&self, conn: u64) -> Option<(Key, &Link)> {
        self.links.iter().find(|(_, link)| link.conn == conn).map(|(key, link)| (*key, link))
    }

    fn closed(&mut self, conn: u64, cx: &mut Context<Self>) {
        self.drop_watchers(conn, cx);
        self.visitors.remove(&conn);
        let Some((key, _)) = self.link_of(conn) else { return };
        self.roster.parted(&wire::encode_key(&key));
        self.drop_transfers(key);
        self.keep_last(key);
        self.links.remove(&key);
        if let Ok(mut outboxes) = self.outboxes.lock() {
            outboxes.remove(&key);
        }
        if let Some(device) = self.device_mut(&key) {
            device.seen = now();
        }
        self.update_mirrors(&key, cx);
        self.mark_offline(&key, cx);
        cx.notify();
    }

    fn drop_watchers(&mut self, conn: u64, cx: &mut Context<Self>) {
        self.chats.retain(|(owner, _), _| *owner != conn);
        let mut released = Vec::new();
        self.watchers.retain(|watcher| {
            if watcher.conn != conn {
                return true;
            }
            watcher.stream.end();
            released.push(watcher.tab.clone());
            false
        });
        for tab in released {
            self.release(&tab, cx);
        }
    }

    fn release(&mut self, tab: &str, cx: &mut Context<Self>) {
        let votes: Vec<(Key, (usize, usize))> = self
            .watchers
            .iter()
            .filter(|watcher| watcher.tab == tab && watcher.stream.is_live())
            .filter(|watcher| self.device(&watcher.key).is_some_and(Device::controls))
            .filter_map(|watcher| Some((watcher.key, watcher.size?)))
            .collect();
        if let Some(session) = store::store(cx).read(cx).session(tab).cloned() {
            session.update(cx, |session, cx| {
                session.terminal.set_votes(votes);
                cx.notify();
            });
        }
    }

    fn size_watcher(&mut self, conn: u64, tab: &str, size: Option<(usize, usize)>, cx: &mut Context<Self>) {
        let watcher = self.watchers.iter_mut().find(|watcher| watcher.conn == conn && watcher.tab == tab);
        if let Some(watcher) = watcher {
            watcher.size = size;
            self.release(tab, cx);
        }
    }

    fn hide_unseen(&mut self, cx: &mut Context<Self>) {
        let store = store::store(cx).read(cx);
        let shown: HashSet<String> = store
            .every_workspace()
            .filter(|workspace| !workspace.closed && store.windows.contains_key(&workspace.id))
            .flat_map(|workspace| workspace.visible_tabs())
            .collect();
        let tabs = self.watchers.iter().map(|watcher| &watcher.tab).chain(self.mirrors.keys());
        let hidden: Vec<Entity<Session>> =
            tabs.filter(|tab| !shown.contains(*tab)).filter_map(|tab| store.session(tab).cloned()).collect();
        let unwatched: Vec<String> = self
            .mirrors
            .iter()
            .filter(|(id, target)| !target.watched.load(Ordering::Acquire) && shown.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for session in hidden {
            session.update(cx, |session, _| session.terminal.hide());
        }
        for id in unwatched {
            self.watch(&id, cx);
        }
    }

    fn paired(
        &mut self,
        key: Key,
        hello: Hello,
        address: Option<String>,
        access: Access,
        invites: bool,
        cx: &mut Context<Self>,
    ) {
        let name = devices::one_line(&hello.name);
        let old = hello.sign.is_empty();
        let invites = match self.roster.invites(&hello, invites) {
            Ok(invites) => invites,
            Err(_) if old => false,
            Err(reason) => return self.dialog_refused(reason, cx),
        };
        let access = if old { access } else { Access::None };
        let encoded = wire::encode_key(&key);
        if !old {
            self.roster.met.entry(encoded.clone()).or_insert_with(|| hello.sign.clone());
        }
        self.roster.joining = (!old && !invites).then(|| encoded.clone());
        match self.device_mut(&key) {
            Some(device) => {
                device.blocked = false;
                device.access = access;
                device.paired = now();
                device.name = name.clone();
                device.os = hello.os.clone();
                device.sign = hello.sign.clone();
                if let Some(address) = address {
                    device.learn(address);
                }
            }
            None => {
                let mut device = Device {
                    key: encoded,
                    sign: hello.sign.clone(),
                    name: name.clone(),
                    os: hello.os.clone(),
                    access,
                    paired: now(),
                    seen: now(),
                    ..Default::default()
                };
                if let Some(address) = address {
                    device.learn(address);
                }
                self.roster.devices.push(device);
            }
        }
        if let Ok(mut pairing) = self.shared.pairing.lock() {
            *pairing = None;
        }
        self.dialing.remove(&key);
        self.save(cx);
        match (old, invites) {
            (true, _) => self.dialog_paired(key, name, cx),
            (_, true) => self.dialog_role(key, name, &hello.os, cx),
            (_, false) => self.dialog_joining(name, cx),
        }
        self.dial(cx);
    }

    fn start_pairing(&mut self, cx: &mut Context<Self>) {
        if let Ok(mut pairing) = self.shared.pairing.lock() {
            *pairing = Some(Pairing::default());
        }
        self.note = None;
        cx.notify();
    }

    fn cancel_pairing(&mut self, cx: &mut Context<Self>) {
        if let Ok(mut pairing) = self.shared.pairing.lock() {
            *pairing = None;
        }
        cx.notify();
    }

    pub fn set_access(&mut self, key: &Key, access: Access, cx: &mut Context<Self>) {
        if let Some(device) = self.device_mut(key) {
            device.access = access;
        }
        self.save(cx);
        self.enforce(cx);
    }

    pub fn set_blocked(&mut self, key: &Key, blocked: bool, cx: &mut Context<Self>) {
        if let Some(device) = self.device_mut(key) {
            device.blocked = blocked;
        }
        self.save(cx);
        if blocked {
            self.disconnect(key, cx);
        } else if let Some(dialing) = self.dialing.get_mut(key) {
            dialing.next = Instant::now();
        }
    }

    pub fn set_manual(&mut self, key: &Key, addresses: Vec<String>, cx: &mut Context<Self>) {
        if let Some(device) = self.device_mut(key) {
            device.manual = addresses;
        }
        if let Some(dialing) = self.dialing.get_mut(key) {
            dialing.next = Instant::now();
            dialing.backoff = Duration::from_secs(2);
        }
        self.save(cx);
    }

    pub fn disconnect(&mut self, key: &Key, cx: &mut Context<Self>) {
        if let Some(link) = self.links.get(key) {
            link.outbox.close();
            let conn = link.conn;
            self.closed(conn, cx);
        }
    }

    pub fn forget(&mut self, key: &Key, cx: &mut Context<Self>) {
        self.roster.devices.retain(|device| device.public().as_ref() != Some(key));
        self.save(cx);
        self.drop_device(key, Some(Message::Unpair), cx);
    }

    fn drop_device(&mut self, key: &Key, last: Option<Message>, cx: &mut Context<Self>) {
        self.dialing.remove(key);
        self.last.remove(key);
        let computer = wire::encode_key(key);
        store::store(cx).update(cx, |store, cx| store.forget_computer(&computer, cx));
        if let Some(link) = self.links.remove(key) {
            if let Some(last) = last {
                link.outbox.send(&last);
            }
            self.drop_transfers(*key);
            if let Ok(mut outboxes) = self.outboxes.lock() {
                outboxes.remove(key);
            }
            self.drop_watchers(link.conn, cx);
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                link.outbox.close();
            })
            .detach();
        }
        let mirrors: Vec<String> =
            self.mirrors.iter().filter(|(_, target)| target.key == *key).map(|(id, _)| id.clone()).collect();
        for id in mirrors {
            self.close_mirror(&id, cx);
        }
        cx.notify();
    }

    pub fn open_by_id(&mut self, id: &str, workspace: &str, cx: &mut Context<Self>) {
        if let Some(key) = self.key_of(id) {
            self.open_mirror(key, plain_id(id), workspace, cx);
        }
    }

    pub fn key_of(&self, mirror: &str) -> Option<Key> {
        let (prefix, _) = mirror.strip_prefix(MIRROR)?.split_once(':')?;
        self.roster.devices.iter().filter(|device| device.key.starts_with(prefix)).find_map(Device::public)
    }

    pub fn protocol(&self, key: &Key) -> u32 {
        self.links.get(key).map_or(0, |link| link.hello.protocol)
    }

    pub fn watchers_of(&self, tab: &str) -> Vec<Key> {
        let mut keys: Vec<Key> = self
            .watchers
            .iter()
            .filter(|watcher| watcher.tab == tab && watcher.stream.is_live())
            .map(|watcher| watcher.key)
            .collect();
        keys.dedup();
        keys
    }

    pub fn watched_count(&self, key: &Key) -> usize {
        self.watchers.iter().filter(|watcher| watcher.key == *key && watcher.stream.is_live()).count()
    }

    fn schedule_push(&mut self, cx: &mut Context<Self>) {
        if self.links.is_empty() || self.push.is_some() {
            return;
        }
        self.push = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let _ = this.update(cx, |uplink, cx| {
                uplink.push = None;
                uplink.enforce(cx);
            });
        }));
    }

    fn enforce(&mut self, cx: &mut Context<Self>) {
        let store = store::store(cx).read(cx);
        let mut stopped = Vec::new();
        for watcher in &self.watchers {
            if !watcher.stream.is_live() {
                continue;
            }
            let reason = match store.session(&watcher.tab) {
                None => Some(Stop::Closed),
                Some(_) if !self.device(&watcher.key).is_some_and(Device::sees) => Some(Stop::NotShared),
                Some(_) if !shared(&watcher.tab, cx) => Some(Stop::NotShared),
                Some(_) => None,
            };
            if let Some(reason) = reason {
                self.chats.remove(&(watcher.conn, watcher.tab.clone()));
                watcher.stream.end();
                if let Some(link) = self.links.get(&watcher.key) {
                    link.outbox.send(&Message::Stop { tab: plain_id(&watcher.tab).to_string(), reason });
                }
                stopped.push(watcher.tab.clone());
            }
        }
        let watched: HashSet<String> = self.watchers.iter().map(|watcher| watcher.tab.clone()).collect();
        for tab in stopped.into_iter().chain(watched) {
            self.release(&tab, cx);
        }
        self.hide_unseen(cx);
        self.push_chats(cx);
        self.push_catalogs(false, cx);
    }

    pub(crate) fn push_catalogs(&mut self, now: bool, cx: &mut Context<Self>) {
        let keys: Vec<Key> = self.links.keys().copied().collect();
        for key in keys {
            let Some(device) = self.device(&key).cloned() else { continue };
            if !now && self.links.get(&key).is_some_and(|link| !link.outbox.quiet()) {
                self.schedule_push(cx);
                continue;
            }
            let catalog = catalog(&device, &self.roster.devices, cx);
            if let Some(link) = self.links.get_mut(&key)
                && link.sent.as_deref() != Some(&catalog)
            {
                let sent = link.sent.as_deref().filter(|_| link.hello.protocol >= protocol::SAME_PROTOCOL);
                let short = sent.map_or_else(|| catalog.clone(), |sent| catalog.since(sent));
                link.outbox.send(&Message::Catalog(short));
                link.sent = Some(Arc::new(catalog));
            }
        }
    }

    fn own_tab(&self, tab: String, cx: &App) -> String {
        let store = store::store(cx).read(cx);
        if store.session(&tab).is_some() {
            return tab;
        }
        let mut relayed = self.mirrors.iter().filter(|(id, target)| {
            target.tab == tab && store.workspaces.iter().any(|state| !state.closed && state.project_of(id).is_some())
        });
        match (relayed.next(), relayed.next()) {
            (Some((id, _)), None) => id.clone(),
            _ => tab,
        }
    }

    fn message(&mut self, conn: u64, mut message: Message, cx: &mut Context<Self>) {
        let Some((key, _)) = self.link_of(conn) else {
            if let (Message::Network(gossip), Some(visitor)) = (message, self.visitors.get_mut(&conn)) {
                visitor.heard |= !gossip.more && !gossip.records.is_empty();
                let key = visitor.key;
                self.hear_network(conn, key, gossip, cx);
            }
            return;
        };
        if let Message::Watch { tab }
        | Message::Unwatch { tab }
        | Message::Resize { tab, .. }
        | Message::Hide { tab }
        | Message::Clear { tab }
        | Message::Seen { tab }
        | Message::ChatWatch { tab, .. }
        | Message::Waiting { tab, .. } = &mut message
        {
            *tab = self.own_tab(std::mem::take(tab), cx);
        }
        match message {
            Message::Hello(hello) => {
                let name = devices::one_line(&hello.name);
                let changed = self
                    .device_mut(&key)
                    .filter(|device| device.name != name || device.os != hello.os)
                    .map(|device| {
                        device.name = name;
                        device.os = hello.os.clone();
                    })
                    .is_some();
                if let Some(link) = self.links.get_mut(&key) {
                    link.hello = hello;
                }
                if changed {
                    self.save(cx);
                    self.update_mirrors(&key, cx);
                    self.sync_remotes(&key, cx);
                }
            }
            Message::Catalog(catalog) => self.receive_catalog(key, catalog, cx),
            Message::Watch { tab } => self.host_watch(conn, key, tab, cx),
            Message::Unwatch { tab } => {
                self.chats.remove(&(conn, tab.clone()));
                self.watchers.retain(|watcher| {
                    let gone = watcher.conn == conn && watcher.tab == tab;
                    if gone {
                        watcher.stream.end();
                    }
                    !gone
                });
                self.release(&tab, cx);
                cx.notify();
            }
            Message::Resize { tab, cols, rows, used } => {
                self.size_watcher(conn, &tab, Some((cols as usize, rows as usize)), cx);
                if used && let Some(session) = self.controlled(conn, key, &tab, cx) {
                    session.update(cx, |session, cx| {
                        session.terminal.claim_for(key);
                        cx.notify();
                    });
                }
            }
            Message::Hide { tab } => self.size_watcher(conn, &tab, None, cx),
            Message::Clear { tab } => {
                if let Some(session) = self.controlled(conn, key, &tab, cx) {
                    session.update(cx, |session, cx| {
                        session.terminal.clear();
                        cx.notify();
                    });
                }
            }
            Message::Open { project, launcher, workspace, panel } => {
                if let Err(reason) = self.host_open(key, &project, &launcher, &workspace, panel, cx)
                    && let Some(link) = self.links.get(&key)
                {
                    link.outbox.send(&Message::NotOpened { reason });
                }
            }
            Message::NotOpened { reason } => match self.opening.take_if(|(opener, ..)| *opener == key) {
                Some((_, into, _)) => crate::actions::alert(&into, NOT_OPENED, reason, cx),
                None => self.pass_not_opened(key, reason),
            },
            Message::Opened { tab } => {
                let own = self.opening.take_if(|(opener, ..)| *opener == key);
                if own.is_none() {
                    self.pass_opened(key, tab.clone(), cx);
                }
                if let Some((_, into, split)) = own {
                    self.open_mirror(key, &tab, &into, cx);
                    if let Some((target, direction)) = split {
                        let id = mirror_id(&key, &tab);
                        cx.defer(move |cx| {
                            let store = store::store(cx).read(cx);
                            let Some(workspace) = store.workspace_of(&target).map(|state| state.id.clone()) else {
                                return;
                            };
                            crate::actions::in_window(&workspace, cx, move |view, window, cx| {
                                let zone = crate::splits::Zone::Edge(direction);
                                crate::splits_view::arrange(view, &target, &id, zone, window, cx)
                            });
                        });
                    }
                }
            }
            Message::Stop { tab, reason } => {
                let id = mirror_id(&key, &tab);
                match reason {
                    Stop::Behind => self.watch(&id, cx),
                    Stop::NotShared | Stop::Closed => self.close_mirror(&id, cx),
                }
            }
            Message::Unpair if self.device(&key).is_some_and(|device| device.member) => {}
            Message::Unpair => {
                self.note = Some(format!("{} removed this device.", self.device_name(&key)));
                self.forget(&key, cx);
            }
            Message::Network(gossip) => self.hear_network(conn, key, gossip, cx),
            Message::Seen { tab } => {
                if self.watchers.iter().any(|watcher| watcher.conn == conn && watcher.tab == tab)
                    && let Some(session) = store::store(cx).read(cx).session(&tab).cloned()
                {
                    session.update(cx, |session, cx| {
                        session.attention = false;
                        cx.notify();
                    });
                    store::store(cx).update(cx, |store, cx| store.update_badge(cx));
                }
            }
            Message::Request { id, request } => self.host_request(key, id, request, cx),
            Message::ChatWatch { tab, agent, from, have } => self.chat_watch(conn, &tab, agent, from, have, cx),
            Message::Chat { tab, chat } => self.receive_chat(key, &tab, *chat, cx),
            Message::Waiting { tab, texts } => {
                if let Some(session) = self.controlled(conn, key, &tab, cx) {
                    session.update(cx, |session, _| session.chat.note_all(key, texts));
                }
            }
            Message::Response { id, response } => self.answered(key, id, response),
            Message::Sent { id } => self.sent(key, id),
            Message::Sending { .. } | Message::Read { .. } | Message::Approved | Message::Ping | Message::Unknown => {}
        }
    }

    fn controlled(&self, conn: u64, key: Key, tab: &str, cx: &App) -> Option<Entity<Session>> {
        let device = self.device(&key)?;
        if !device.controls() {
            return None;
        }
        let watching =
            self.watchers.iter().any(|watcher| watcher.conn == conn && watcher.tab == tab && watcher.stream.is_live());
        if !watching || !shared(tab, cx) {
            return None;
        }
        store::store(cx).read(cx).session(tab).cloned()
    }

    fn host_watch(&mut self, conn: u64, key: Key, tab: String, cx: &mut Context<Self>) {
        let Some(link) = self.links.get(&key) else { return };
        if self.watchers.iter().any(|watcher| watcher.conn == conn && watcher.tab == tab && watcher.stream.is_live()) {
            return;
        }
        let session = store::store(cx).read(cx).session(&tab).cloned();
        let allowed = self.device(&key).is_some_and(Device::sees) && shared(&tab, cx);
        let Some(session) = session.filter(|_| allowed) else {
            link.outbox.send(&Message::Stop { tab: plain_id(&tab).to_string(), reason: Stop::NotShared });
            return;
        };
        self.watchers.retain(|watcher| {
            let same = watcher.conn == conn && watcher.tab == tab;
            if same {
                watcher.stream.end();
            }
            !same
        });
        let stream = Arc::new(Stream::new(&tab));
        session.read(cx).terminal.watch(tap(&link.outbox, &stream), link.outbox.copy_size());
        self.watchers.push(Watcher { conn, key, tab: tab.clone(), stream, size: None });
        self.watch_again(&tab, cx);
        cx.notify();
        store::store(cx).update(cx, |_, cx| cx.notify());
    }

    fn copy_again(&mut self, conn: u64, old: &Arc<Stream>, budget: usize, cx: &mut Context<Self>) {
        let Some((_, link)) = self.link_of(conn) else { return };
        let outbox = link.outbox.clone();
        let Some(watcher) = self.watchers.iter_mut().find(|watcher| Arc::ptr_eq(&watcher.stream, old)) else { return };
        let Some(session) = store::store(cx).read(cx).session(&old.tab).cloned().filter(|_| old.is_live()) else {
            return;
        };
        old.end();
        let stream = Arc::new(Stream::new(&old.tab));
        watcher.stream = stream.clone();
        session.read(cx).terminal.copy(tap(&outbox, &stream), budget);
        if let Some(target) = self.mirrors.get(&old.tab) {
            let _ = target.feeds.send(Feed::Flush);
        }
        if budget > SCREEN {
            return;
        }
        cx.spawn(async move |uplink, cx| {
            loop {
                cx.background_executor().timer(CALM).await;
                if !stream.is_live() || stream.is_behind() {
                    return;
                }
                if stream.calms_down() {
                    let _ = uplink.update(cx, |uplink, cx| uplink.copy_again(conn, &stream, outbox.copy_size(), cx));
                    return;
                }
            }
        })
        .detach();
    }

    fn host_input(&mut self, conn: u64, tab: &str, data: &[u8], cx: &mut Context<Self>) {
        let Some((key, _)) = self.link_of(conn) else { return };
        let tab = self.own_tab(tab.to_string(), cx);
        let Some(session) = self.controlled(conn, key, &tab, cx) else { return };
        session.update(cx, |session, cx| {
            if session.exit.is_some() || session.reset_nucleus_from_terminal(data, cx) {
                return;
            }
            let typing = typing(data);
            if typing {
                session.typed = Some(Instant::now());
                session.wrote |= data.contains(&b'\r');
                session.terminal.claim_for(key);
            }
            session.terminal.write_remote(data, typing);
            cx.notify();
        });
    }

    fn host_open(
        &mut self,
        key: Key,
        project: &str,
        launcher: &str,
        workspace: &str,
        panel: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.device(&key).is_some_and(|device| device.controls()) {
            return Err(host::VIEW_ONLY.into());
        }
        let path = PathBuf::from(project);
        let store_entity = store::store(cx);
        let store = store_entity.read(cx);
        let settings = settings::get(cx);
        if let Some((owner, raw)) = place::split(&path) {
            if !project_shared(&path, cx) {
                return Err(NOT_THERE.into());
            }
            return self.relay_open(key, owner, raw, launcher, panel);
        }
        let Some(workspace) = store
            .workspaces
            .iter()
            .filter(|item| !item.closed && store.windows.contains_key(&item.id))
            .filter(|item| workspace.is_empty() || named(store, workspace).is_some_and(|named| named.id == item.id))
            .find(|item| item.project(&path).is_some_and(|project| project_on(item, project, cx)))
            .map(|item| item.id.clone())
        else {
            return Err(NOT_THERE.into());
        };
        let name = launcher;
        let launcher = match crate::agents::find(settings.agents.iter(), launcher) {
            _ if panel => Launcher::Terminal,
            Some(profile) => Launcher::Agent(profile.clone()),
            None => match settings.shells.iter().find(|shell| shell.name == launcher) {
                Some(shell) => Launcher::Shell(shell.clone()),
                None => return Err(format!("{name} is not set up on that computer any more.")),
            },
        };
        let opened = store_entity.update(cx, |store, cx| store.open_tab(&workspace, &path, launcher, None, cx));
        let Some(tab) = opened else { return Err(NOT_STARTED.into()) };
        self.push_catalogs(true, cx);
        if let Some(link) = self.links.get(&key) {
            link.outbox.send(&Message::Opened { tab });
        }
        Ok(())
    }

    fn receive_catalog(&mut self, key: Key, mut catalog: Catalog, cx: &mut Context<Self>) {
        catalog.tabs.retain(|tab| valid_tab(&tab.id));
        for nucleus in catalog.workspaces.iter_mut().filter_map(|workspace| workspace.nucleus.as_mut()) {
            nucleus.tab = nucleus.tab.take().filter(|tab| valid_tab(&tab.id));
        }
        let catalog = Arc::new(catalog);
        let previous = self.links.get_mut(&key).and_then(|link| link.catalog.replace(catalog.clone()));
        self.keep_copies(key, previous.as_ref().map(|previous| previous.tabs.as_slice()), cx);
        if let Some(previous) = previous {
            self.notify_changes(key, &previous, &catalog, cx);
        }
        if self.device(&key).is_some_and(|device| !device.member) {
            self.greet_member(key, cx);
        }
        self.sync_remotes(&key, cx);
        self.back_online(&key, cx);
        self.update_mirrors(&key, cx);
        cx.notify();
    }

    fn notify_changes(&self, key: Key, previous: &Catalog, catalog: &Catalog, cx: &mut Context<Self>) {
        if !settings::get(cx).notifications {
            return;
        }
        let device = self.device_name(&key);
        let own = store::store(cx);
        let linked = |tab: &str| self.links.values().any(|link| link.catalog.as_ref().is_some_and(|it| it.runs(tab)));
        let tells = |tab: &str| own.read(cx).session(tab).is_some() || linked(tab);
        for alert in nucli_core::uplink::protocol::alerts(previous, catalog, tells) {
            let id = mirror_id(&key, &alert.tab);
            if own.update(cx, |store, cx| store.watched(&id, cx) || !store.notifies(&id, cx)) {
                continue;
            }
            let tab = catalog.tab(&alert.tab);
            let project = tab
                .and_then(|tab| catalog.projects.iter().find(|project| project.path == tab.project))
                .map(|project| format!("{device} · {}", project.name))
                .unwrap_or(device.clone());
            let banner = Banner { title: &alert.title, place: &project, text: &alert.text, id: &id };
            store::store(cx).update(cx, |store, cx| store.announce(None, alert.event, banner, cx));
        }
    }

    fn update_mirrors(&mut self, key: &Key, cx: &mut Context<Self>) {
        let link = self.links.get(key);
        let online = link.is_some();
        let catalog = link.and_then(|link| link.catalog.clone());
        let device = self.device_name(key);
        let targets: Vec<(String, String)> = self
            .mirrors
            .iter()
            .filter(|(_, target)| target.key == *key)
            .map(|(id, target)| (id.clone(), target.tab.clone()))
            .collect();
        for (id, tab) in targets {
            let Some(session) = store::store(cx).read(cx).session(&id).cloned() else { continue };
            let meta = catalog.as_ref().and_then(|catalog| catalog.tab(&tab).cloned());
            let project = meta.as_ref().and_then(|meta| {
                catalog
                    .as_ref()?
                    .projects
                    .iter()
                    .find(|project| project.path == meta.project)
                    .map(|project| project.name.clone())
            });
            let control = catalog.as_ref().is_some_and(|catalog| catalog.control);
            if meta.as_ref().is_some_and(|meta| meta.attention)
                && store::store(cx).update(cx, |store, cx| store.watched(&id, cx))
                && let Some(link) = self.links.get(key)
            {
                link.outbox.send(&Message::Seen { tab: tab.clone() });
            }
            session.update(cx, |session, cx| {
                let chat = session.settings(cx).agent_chat;
                let mut changed = meta.as_ref().is_some_and(|meta| session.apply_remote(meta, chat));
                let busy = session.activity != Activity::Idle;
                if !online && session.activity == Activity::Working {
                    session.activity = Activity::Idle;
                    session.idle_since = SystemTime::now();
                    changed = true;
                }
                if !online {
                    session.chat.cut = crate::terminal::now_ms();
                }
                if let Some(remote) = &mut session.remote {
                    let next = Remote {
                        device: device.clone(),
                        cut: remote.cut || !online && busy,
                        online,
                        control: control && online && !remote.beyond,
                        project: project.clone().unwrap_or_else(|| remote.project.clone()),
                        ..remote.clone()
                    };
                    if *remote != next {
                        *remote = next;
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        }
        store::store(cx).update(cx, |_, cx| cx.notify());
    }

    pub fn open_mirror(&mut self, key: Key, tab: &str, from: &str, cx: &mut Context<Self>) {
        let Some(catalog) = self.links.get(&key).and_then(|link| link.catalog.clone()) else { return };
        let Some(meta) = catalog.tabs.iter().find(|item| item.id == tab) else { return };
        let id = mirror_id(&key, tab);
        let path = place::path(&key, &meta.project);
        let store = store::store(cx).read(cx);
        let holds = |state: &&store::Workspace| !state.closed && state.project(&path).is_some();
        let own = store.workspace(from).filter(holds).or_else(|| store.workspaces.iter().find(holds));
        let workspace = match own.map(|state| state.id.clone()) {
            Some(workspace) => {
                self.sync_remotes(&key, cx);
                workspace
            }
            None => self.open_remote(key, &meta.workspace, cx),
        };
        self.watch(&id, cx);
        if let Some(link) = self.links.get(&key) {
            link.outbox.send(&Message::Seen { tab: tab.to_string() });
        }
        cx.defer(move |cx| {
            crate::window::open(&workspace, cx);
            crate::actions::in_window(&workspace, cx, move |view, window, cx| view.reveal_tab(&id, window, cx));
        });
    }

    fn ensure_mirror(&mut self, key: Key, tab: &str, cx: &mut Context<Self>) {
        if !valid_tab(tab) {
            return;
        }
        let id = mirror_id(&key, tab);
        let store_entity = store::store(cx);
        if store_entity.read(cx).session(&id).is_none() {
            let catalog = self.links.get(&key).and_then(|link| link.catalog.clone()).unwrap_or_default();
            let meta =
                catalog.tab(tab).cloned().unwrap_or_else(|| RemoteTab { id: tab.to_string(), ..Default::default() });
            let project = catalog
                .projects
                .iter()
                .find(|project| project.path == meta.project)
                .map(|project| project.name.clone())
                .unwrap_or_default();
            self.add_mirror(key, meta, project, cx);
        }
    }

    fn add_mirror(&mut self, key: Key, meta: RemoteTab, project: String, cx: &mut Context<Self>) {
        let (tab, id) = (meta.id.as_str(), mirror_id(&key, &meta.id));
        let store_entity = store::store(cx);
        {
            let link = self.links.get(&key);
            let control = link.and_then(|link| link.catalog.as_ref()).is_some_and(|catalog| catalog.control);
            let remote = Remote {
                key,
                device: self.device_name(&key),
                tab: tab.to_string(),
                project,
                root: meta.project.clone(),
                cwd: meta.cwd.clone(),
                branch: meta.branch.clone(),
                worktree: meta.worktree.clone(),
                changes: meta.changes,
                led: meta.supervised,
                computer: meta.computer.clone(),
                beyond: meta.offline,
                cut: meta.cut || link.is_none() && meta.activity != Activity::Idle,
                online: link.is_some(),
                control,
            };
            let outboxes = self.outboxes.clone();
            let remote_tab = tab.to_string();
            let watched = Arc::new(AtomicBool::new(false));
            let reaches = watched.clone();
            let requests: crate::terminal::Requests = Box::new(move |request| {
                let Some(outbox) = outboxes.lock().ok().and_then(|outboxes| outboxes.get(&key).cloned()) else {
                    return false;
                };
                match request {
                    Request::Input(data) => return outbox.input(&remote_tab, &data),
                    Request::Resize { cols, rows, used } => {
                        outbox.send(&Message::Resize {
                            tab: remote_tab.clone(),
                            cols: cols.min(u16::MAX as usize) as u16,
                            rows: rows.min(u16::MAX as usize) as u16,
                            used,
                        });
                    }
                    Request::Hide => {
                        outbox.send(&Message::Hide { tab: remote_tab.clone() });
                    }
                    Request::Clear => {
                        outbox.send(&Message::Clear { tab: remote_tab.clone() });
                    }
                }
                reaches.load(Ordering::Acquire)
            });
            let (session, feeds) = Session::mirror(id.clone(), remote, &meta, requests, cx);
            store_entity.update(cx, |store, cx| store.add_mirror(session, cx));
            self.mirrors.insert(id.clone(), Target { key, tab: tab.to_string(), feeds, watched });
        }
    }

    pub fn watch_unseen(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.mirrors.get(id).is_some_and(|target| !target.watched.load(Ordering::Acquire)) {
            self.watch(id, cx);
        }
    }

    fn watch_again(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(target) = self.mirrors.get(id) else { return };
        if let Some(link) = self.links.get(&target.key) {
            link.outbox.send(&Message::Unwatch { tab: target.tab.clone() });
        }
        self.watch(id, cx);
    }

    fn watch(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(target) = self.mirrors.get(id) else { return };
        target.watched.store(true, Ordering::Release);
        let Some(link) = self.links.get(&target.key) else { return };
        if let Ok(mut routes) = link.routes.lock() {
            routes.insert(target.tab.clone(), target.feeds.clone());
        }
        link.outbox.send(&Message::Watch { tab: target.tab.clone() });
        let (key, tab) = (target.key, target.tab.clone());
        if let Some(session) = store::store(cx).read(cx).session(id).cloned() {
            let agent = session.read(cx).chat.agent.as_ref().map(|agent| agent.id.clone());
            let have = history::held(&session.read(cx).chat.marks);
            self.send_chat_watch(&key, &tab, agent, Some(have));
            session.update(cx, |session, cx| {
                session.terminal.revote();
                cx.notify();
            });
        }
        self.update_mirrors(&key, cx);
    }

    pub fn close_mirror(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(target) = self.mirrors.remove(id)
            && let Some(link) = self.links.get(&target.key)
        {
            if let Ok(mut routes) = link.routes.lock() {
                routes.remove(&target.tab);
            }
            link.outbox.send(&Message::Unwatch { tab: target.tab.clone() });
        }
        let id = id.to_string();
        store::store(cx).update(cx, |store, cx| store.remove_mirror(&id, cx));
    }

    pub fn forget_closed_mirrors(&mut self, cx: &mut Context<Self>) {
        let store = store::store(cx).read(cx);
        let gone: Vec<String> = self.mirrors.keys().filter(|id| store.session(id).is_none()).cloned().collect();
        for id in gone {
            self.close_mirror(&id, cx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request_open(
        &mut self,
        key: Key,
        project: &str,
        launcher: &str,
        workspace: &str,
        panel: bool,
        into: &str,
        cx: &mut Context<Self>,
    ) {
        let split = self.split.take();
        let device = self.device_name(&key);
        let Some(link) = self.links.get(&key) else {
            return crate::actions::alert(into, NOT_OPENED, format!("{device} is offline."), cx);
        };
        link.outbox.send(&Message::Open {
            project: project.to_string(),
            launcher: launcher.to_string(),
            workspace: workspace.to_string(),
            panel,
        });
        self.opening = Some((key, into.to_string(), split));
        self.opens += 1;
        let asked = self.opens;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(relay::OPENS).await;
            let _ = this.update(cx, |uplink, cx| {
                if uplink.opens == asked
                    && let Some((_, into, _)) = uplink.opening.take()
                {
                    crate::actions::alert(&into, NOT_OPENED, format!("{device} did not answer."), cx);
                }
            });
        })
        .detach();
    }

    pub fn toggle(cx: &mut App) {
        settings::update(cx, |settings| settings.uplink.enabled = !settings.uplink.enabled);
    }
}

pub fn shared(tab: &str, cx: &App) -> bool {
    shares_tab(store::store(cx).read(cx), tab, cx)
}

pub fn shares_tab(store: &store::Store, tab: &str, cx: &App) -> bool {
    let Some(session) = store.session(tab) else { return false };
    if let Some(workspace) = store.nucleus_of(tab) {
        return !workspace.closed && workspace.host.is_none() && workspace_shared(workspace, cx);
    }
    let found = store
        .workspaces
        .iter()
        .filter(|workspace| !workspace.closed)
        .find_map(|workspace| Some((workspace, workspace.project_of(tab)?)));
    let Some((workspace, project)) = found else { return false };
    let session = session.read(cx);
    let marks = [workspace.uplink, project.uplink, session.uplink];
    let home = session.remote.as_ref().filter(|_| project.is_scratch()).map(|remote| remote.home());
    !sharing::unread(cx)
        && sharing::shares(marks, settings::get(cx).uplink.share)
        && home.is_none_or(|home| !sharing::withheld_in(store, &home, cx))
}

fn project_on(workspace: &store::Workspace, project: &store::Project, cx: &App) -> bool {
    !sharing::unread(cx) && sharing::shares([workspace.uplink, project.uplink], settings::get(cx).uplink.share)
}

pub fn project_shared(path: &Path, cx: &App) -> bool {
    let store = store::store(cx).read(cx);
    let mut open = store.workspaces.iter().filter(|workspace| !workspace.closed);
    let found = open.find_map(|workspace| Some((workspace, workspace.project(path)?)));
    found.is_some_and(|(workspace, project)| project_on(workspace, project, cx))
}

pub fn workspace_shared(workspace: &store::Workspace, cx: &App) -> bool {
    !sharing::unread(cx) && sharing::shares([workspace.uplink], settings::get(cx).uplink.share)
}

fn shared_names(workspaces: &[store::Workspace]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for workspace in workspaces {
        let own = |name: &String| workspaces.iter().any(|other| other.name == *name);
        let numbered = (2..).map(|count| format!("{} ({count})", workspace.name)).filter(|name| !own(name));
        let free = std::iter::once(workspace.name.clone()).chain(numbered).find(|name| !names.contains(name));
        names.extend(free);
    }
    names
}

pub fn shared_name(store: &store::Store, id: &str) -> String {
    let index = store.workspaces.iter().position(|workspace| workspace.id == id);
    index.and_then(|index| shared_names(&store.workspaces).into_iter().nth(index)).unwrap_or_default()
}

pub fn named<'a>(store: &'a store::Store, name: &str) -> Option<&'a store::Workspace> {
    let index = shared_names(&store.workspaces).iter().position(|known| known == name)?;
    store.workspaces.get(index)
}

pub fn visible(workspace: &store::Workspace, cx: &App) -> bool {
    workspace_shared(workspace, cx)
        || workspace.all_projects().any(|project| {
            let mut tabs = project.tabs.iter().chain(&project.terminals);
            !project.is_scratch() && project_on(workspace, project, cx) || tabs.any(|tab| shared(tab, cx))
        })
}

fn project_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn remote_tab(store: &store::Store, session: &Session, workspace: &str, cx: &App) -> RemoteTab {
    RemoteTab {
        id: plain_id(&session.id).to_string(),
        title: session.display_title(),
        kind: session.kind,
        agent: session.running_agent.clone().or_else(|| session.agent.map(|kind| kind.command().to_string())),
        program: session.program().map(String::from),
        activity: session.activity,
        attention: session.attention,
        running: session.is_running(),
        failed: matches!(session.exit, Some(code) if code != Some(0)),
        color: session.color,
        workspace: workspace.to_string(),
        cwd: match &session.remote {
            Some(remote) => remote.cwd.clone(),
            None => session.cwd.as_deref().map(crate::paths::display),
        },
        branch: session.remote.as_ref().map_or(&session.branch, |remote| &remote.branch).clone(),
        notice: session.notice.as_ref().map(|(text, _)| text.clone()),
        event: session.event,
        muted: !store.notifies(&session.id, cx),
        info: session.agent_info.clone(),
        limited: session.limited_until(),
        retrying: session.retrying().map(String::from),
        error: session.trouble().map(|failure| failure.text.clone()),
        chat: session.chat.capable,
        profile: session.agent_label().map(String::from),
        nucleus: session.nucleus,
        supervised: session.led(),
        parent: session.subagent.as_ref().map(|link| plain_id(&link.parent).to_string()),
        idle: session.rested(),
        worktree: session.own_branch().map(String::from),
        ..Default::default()
    }
}

fn computer_named(key: &Key, devices: &[Device]) -> String {
    let key = wire::encode_key(key);
    devices.iter().find(|device| device.key == key).map(|device| device.name.clone()).unwrap_or_default()
}

fn computer_of(project: &store::Project, devices: &[Device]) -> Option<String> {
    project.away().map(|key| computer_named(&key, devices))
}

fn agent_launchers(settings: &settings::Settings) -> Vec<RemoteLauncher> {
    let launcher = |profile: &crate::agents::AgentProfile| RemoteLauncher {
        name: profile.name.clone(),
        agent: true,
        command: crate::agents::command_name(&profile.executable),
    };
    settings.offered().map(launcher).collect()
}

fn reaches(device: &Device, event: Option<Event>, reply: Alert) -> bool {
    event != Some(Event::Reply) || device.os != "ios" || reply != Alert::Off
}

fn catalog(device: &Device, devices: &[Device], cx: &App) -> Catalog {
    if !device.sees() {
        return Catalog::default();
    }
    let store = store::store(cx).read(cx);
    let mut catalog = Catalog {
        control: device.access == Access::Control,
        keep_awake: Some(crate::awake::is_on(cx)),
        whole: !sharing::unread(cx),
        ..Default::default()
    };
    catalog.workspaces = store
        .workspaces
        .iter()
        .filter(|workspace| visible(workspace, cx))
        .map(|workspace| RemoteWorkspace {
            id: workspace.id.clone(),
            name: shared_name(store, &workspace.id),
            open: !workspace.closed,
            muted: !workspace.notifications.unwrap_or(true),
            nucleus: (!workspace.closed && workspace_shared(workspace, cx))
                .then(|| nucleus::share(workspace, store, cx)),
            agents: Some(agent_launchers(settings::of(cx, &workspace.id)))
                .filter(|agents| catalog.control && *agents != agent_launchers(settings::get(cx))),
            shelved: match workspace.closed {
                true => {
                    let own = workspace.projects.iter().filter(|project| project.away().is_none());
                    let shared = own.filter(|project| project_on(workspace, project, cx));
                    shared.map(|project| project_key(&project.path)).collect()
                }
                false => Vec::new(),
            },
        })
        .collect();
    catalog.notices = Some(
        store
            .notices
            .recent
            .iter()
            .filter(|(_, id, notice)| {
                store.workspaces.iter().any(|workspace| {
                    let reply = settings::of(cx, &workspace.id).notify.alert(Event::Reply);
                    let open = |idea: &String| !nucleus::withheld_task(workspace, idea, cx);
                    &workspace.id == id
                        && visible(workspace, cx)
                        && reaches(device, notice.event, reply)
                        && notice.idea.as_ref().is_none_or(open)
                }) && match store.session(&notice.tab) {
                    Some(_) => notice.idea.is_some() || shared(&notice.tab, cx),
                    None => {
                        let closed = store.notices.closed.get(&notice.tab);
                        closed.is_none_or(|(_, project)| !sharing::withheld(project, cx))
                    }
                }
            })
            .map(|(_, _, notice)| notice.clone())
            .collect(),
    );
    for workspace in store.workspaces.iter().filter(|workspace| !workspace.closed) {
        let name = shared_name(store, &workspace.id);
        for project in workspace.all_projects() {
            let on = project_on(workspace, project, cx);
            let mut any = false;
            for id in project.tabs.iter().chain(&project.terminals) {
                let Some(entity) = store.session(id) else { continue };
                let session = entity.read(cx);
                let elsewhere = session.remote.as_ref().map(|remote| remote.key);
                if elsewhere != project.away() && !(project.is_scratch() && elsewhere.is_some()) || !shared(id, cx) {
                    continue;
                }
                any = true;
                catalog.tabs.push(RemoteTab {
                    project: project_key(&project.path),
                    changes: store.diffstats.get(&project.path).copied().filter(|stat| stat.files > 0),
                    panel: project.terminals.contains(id),
                    computer: elsewhere.map(|key| computer_named(&key, devices)),
                    offline: session.is_offline(),
                    cut: session.remote.as_ref().is_some_and(|remote| remote.cut),
                    ..remote_tab(store, session, &name, cx)
                });
            }
            if on || any {
                catalog.projects.push(RemoteProject {
                    path: project_key(&project.path),
                    name: if project.is_scratch() { String::new() } else { project.display_name() },
                    color: project.color,
                    workspace: name.clone(),
                    muted: !project.notifications.or(workspace.notifications).unwrap_or(true),
                    revision: store.revision(&project.path).wrapping_add(store.git_revision(&project.path)),
                    commits: Some(store.commit_revision(&project.path)),
                    changes: store.diffstats.get(&project.path).copied().filter(|stat| stat.files > 0),
                    branch: store.branches.get(&project.path).cloned(),
                    computer: computer_of(project, devices),
                    offline: project.offline,
                    shut: project.shut,
                    closed: project.closed,
                });
            }
        }
    }
    if !catalog.projects.is_empty() || catalog.workspaces.iter().any(|workspace| workspace.nucleus.is_some()) {
        catalog.usage = crate::usage_board::rows(cx);
    }
    if catalog.control {
        let settings = settings::get(cx);
        catalog.launchers = agent_launchers(settings);
        catalog.launchers.extend(settings.shells.iter().filter(|shell| shell.is_launchable()).map(|shell| {
            RemoteLauncher { name: shell.name.clone(), agent: false, command: crate::agents::command_name(&shell.path) }
        }));
    }
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_and_mouse_reports_are_not_typing() {
        assert!(typing(b"y"));
        assert!(typing(b"\x1b[A"));
        assert!(!typing(b"\x1b[I"));
        assert!(!typing(b"\x1b[O"));
        assert!(!typing(b"\x1b[<0;3;4M"));
        assert!(!typing(&[0x1b, b'[', b'M', 32, 35, 36]));
    }

    #[test]
    fn a_mirrored_parent_shares_the_key_of_its_subagent() {
        assert_eq!(sibling_id("uplink:0123456789ab:child", "parent"), "uplink:0123456789ab:parent");
        assert_eq!(sibling_id("child", "parent"), "parent");
        assert_eq!(plain_id(&sibling_id("uplink:0123456789ab:child", "parent")), "parent");
    }

    #[test]
    fn a_reply_reaches_a_phone_only_when_it_notifies_here() {
        let [phone, computer] = ["ios", "macos"].map(|os| Device { os: os.into(), ..Default::default() });
        let reply = Some(Event::Reply);
        assert!(!reaches(&phone, reply, Alert::Off) && reaches(&phone, reply, Alert::Silent));
        assert!(reaches(&phone, Some(Event::Review), Alert::Off) && reaches(&computer, reply, Alert::Off));
    }

    #[test]
    fn remote_tab_ids_are_plain() {
        assert!(valid_tab(&uuid::Uuid::new_v4().to_string()));
        assert!(!valid_tab(""));
        assert!(!valid_tab("../../etc/passwd"));
        assert!(!valid_tab("a:b"));
        assert!(!valid_tab(&"a".repeat(65)));
    }
}
