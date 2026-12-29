use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;

use super::devices::Access;
use super::pace::{Line, PART, Pace, Stream, WAY};
use super::protocol::{self, Catalog, Frame, Hello, Message, PACE_PROTOCOL};
use super::wire::{self, Channel, Identity, Key, Mode};
use crate::terminal::Feed;

pub const SERVICE: &str = "_nucli-uplink._tcp.local.";
const LONGEST_VISIT: Duration = Duration::from_secs(120);
const HANDSHAKE: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(15);
const FAST_PING: Duration = Duration::from_secs(1);
const APPROVAL: Duration = Duration::from_secs(120);
const PAUSE: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(2) };
const SILENCE: Duration = Duration::from_secs(45);
const FAST_SILENCE: Duration = Duration::from_secs(4);
const DIAL: Duration = Duration::from_secs(4);
const BACKLOG: usize = 8388608;
const CROWD: usize = 4 * BACKLOG;
const PIECE: usize = 1048576;
const HANDSHAKES: usize = 16;
pub const PAIRING_TIME: Duration = Duration::from_secs(300);
pub const PAIRING_ATTEMPTS: u32 = 3;
const SILENT: &str =
    "The other device did not answer. It may be busy, or run an older Nucli: then update it, or use the code it shows.";

pub enum NetEvent {
    Connected(Connection),
    Message(u64, Message),
    Input(u64, String, Vec<u8>),
    Chunk(u64, u64, Vec<u8>),
    CaughtUp(u64, Arc<Stream>),
    Closed(u64),
    DialFailed(Key, String),
    Paired { key: Key, hello: Hello, address: Option<String>, access: Access, invites: bool },
    PairingFailed { attempts: u32, ended: bool },
    Approve { key: Key, hello: Hello, sas: String, invites: bool, answer: std::sync::mpsc::Sender<Option<Access>> },
    Declined { key: Key, name: String },
    Confirm { name: String, sas: String, same: Option<Sender<bool>> },
    Older,
    JoinFailed(String),
    Nearby(Nearby),
    Gone(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Nearby {
    pub fullname: String,
    pub key: Key,
    pub name: String,
    pub addresses: Vec<SocketAddr>,
}

pub struct Pairing {
    pub code: String,
    pub expires: Instant,
    pub attempts: u32,
    busy: bool,
}

impl Default for Pairing {
    fn default() -> Pairing {
        Pairing { code: wire::new_code(), expires: Instant::now() + PAIRING_TIME, attempts: 0, busy: false }
    }
}

pub struct Shared {
    pub identity: Identity,
    pub trusted: Mutex<HashSet<Key>>,
    pub blocked: Mutex<HashSet<Key>>,
    pub pairing: Mutex<Option<Pairing>>,
    pub hello: Mutex<Hello>,
    pub excluded: Mutex<Vec<String>>,
    pub events: UnboundedSender<NetEvent>,
    handshakes: AtomicUsize,
    asking: AtomicBool,
    outgoing: Mutex<Option<TcpStream>>,
    peers: Mutex<HashMap<Key, Peer>>,
}

#[derive(Default)]
struct Peer {
    dialing: bool,
    session: Weak<SessionState>,
}

impl Peer {
    fn live(&self) -> Option<Arc<SessionState>> {
        self.session.upgrade().filter(|session| !session.is_closed())
    }
}

struct SessionState {
    stream: TcpStream,
    initiator: bool,
    fast: bool,
    closed: AtomicBool,
    heard: Mutex<Instant>,
    changed: Condvar,
}

impl SessionState {
    fn silence(&self) -> Duration {
        if self.fast { FAST_SILENCE } else { SILENCE }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close(&self) {
        let _heard = self.heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.close_socket();
    }

    fn close_socket(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
            self.changed.notify_all();
        }
    }

    fn received(&self) {
        if let Ok(mut heard) = self.heard.lock() {
            *heard = Instant::now();
            self.changed.notify_all();
        }
    }

    fn expire_if_silent(&self) -> bool {
        let heard = self.heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if heard.elapsed() >= self.silence() {
            self.close_socket();
        }
        self.is_closed()
    }

    fn responsive(&self) -> bool {
        if !self.fast {
            return !self.expire_if_silent();
        }
        let heard = self.heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = *heard;
        let remaining = self.silence().saturating_sub(before.elapsed());
        let (heard, _) = self
            .changed
            .wait_timeout_while(heard, remaining, |heard| *heard == before && !self.is_closed())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if heard.elapsed() >= self.silence() {
            self.close_socket();
        }
        !self.is_closed()
    }
}

impl Shared {
    pub fn new(identity: Identity, hello: Hello, events: UnboundedSender<NetEvent>) -> Arc<Shared> {
        Arc::new(Shared {
            identity,
            trusted: Mutex::new(HashSet::new()),
            blocked: Mutex::new(HashSet::new()),
            pairing: Mutex::new(None),
            hello: Mutex::new(hello),
            excluded: Mutex::new(Vec::new()),
            events,
            handshakes: AtomicUsize::new(0),
            asking: AtomicBool::new(false),
            outgoing: Mutex::new(None),
            peers: Mutex::new(HashMap::new()),
        })
    }

    pub fn cancel_join(&self) {
        if let Some(stream) = self.outgoing.lock().ok().and_then(|mut outgoing| outgoing.take()) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    fn post(&self, event: NetEvent) {
        let _ = self.events.unbounded_send(event);
    }

    fn trusts(&self, key: &Key) -> bool {
        self.trusted.lock().is_ok_and(|trusted| trusted.contains(key))
    }

    fn receives(&self, key: &Key) -> bool {
        let hello = self.hello();
        let blocked = self.blocked.lock().is_ok_and(|blocked| blocked.contains(key));
        self.trusts(key) || !blocked && !(hello.network.is_empty() && hello.left.is_empty())
    }

    fn hello(&self) -> Hello {
        self.hello.lock().map(|hello| hello.clone()).unwrap_or_default()
    }

    fn begin_dial(&self, key: Key) -> bool {
        let Ok(mut peers) = self.peers.lock() else { return false };
        peers.retain(|_, peer| peer.dialing || peer.live().is_some());
        let peer = peers.entry(key).or_default();
        if peer.dialing || peer.live().is_some() {
            return false;
        }
        peer.dialing = true;
        true
    }

    pub fn is_dialing(&self, key: &Key) -> bool {
        self.peers.lock().is_ok_and(|peers| peers.get(key).is_some_and(|peer| peer.dialing))
    }

    fn has_session(&self, key: &Key) -> bool {
        self.peers.lock().is_ok_and(|peers| peers.get(key).is_some_and(|peer| peer.live().is_some()))
    }

    fn finish_dial(&self, key: &Key) {
        if let Ok(mut peers) = self.peers.lock()
            && let Some(peer) = peers.get_mut(key)
        {
            peer.dialing = false;
        }
    }

    fn admit(&self, key: Key, session: &Arc<SessionState>) -> io::Result<()> {
        loop {
            let existing = {
                let mut peers = self.peers.lock().map_err(|_| io::Error::other("connection state unavailable"))?;
                peers.retain(|_, peer| peer.dialing || peer.live().is_some());
                let peer = peers.entry(key).or_default();
                let Some(existing) = peer.live() else {
                    peer.session = Arc::downgrade(session);
                    return Ok(());
                };
                if peer.dialing
                    && existing.initiator != session.initiator
                    && session.initiator == (self.identity.public < key)
                {
                    existing.close();
                    peer.session = Arc::downgrade(session);
                    return Ok(());
                }
                existing
            };
            if existing.responsive() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "device already connected"));
            }
        }
    }
}

struct Text {
    frame: Vec<u8>,
    counts: usize,
    stream: Arc<Stream>,
    feeds: Arc<AtomicUsize>,
}

impl Drop for Text {
    fn drop(&mut self) {
        self.stream.waiting.fetch_sub(self.counts, Ordering::AcqRel);
        self.feeds.fetch_sub(self.frame.len(), Ordering::AcqRel);
    }
}

impl Text {
    fn is_turn(&self) -> bool {
        self.frame.is_empty()
    }

    fn is_dropped(&self) -> bool {
        !self.stream.is_live() || self.stream.is_behind() && !self.is_turn()
    }
}

enum Parcel {
    Talk(Vec<u8>),
    Feed(Text),
    Read(usize),
    File(Vec<u8>),
}

#[derive(Clone)]
pub struct Outbox {
    sender: Sender<Parcel>,
    queued: Arc<AtomicUsize>,
    line: Arc<Line>,
    feeds: Arc<AtomicUsize>,
    files: Arc<AtomicUsize>,
    session: Arc<SessionState>,
}

impl Outbox {
    pub fn send(&self, message: &Message) -> bool {
        self.push(protocol::message(message))
    }

    pub fn chunk(&self, id: u64, data: &[u8]) -> bool {
        self.push_file(protocol::chunk(id, data))
    }

    pub fn after_chunks(&self, message: &Message) -> bool {
        self.push_file(protocol::message(message))
    }

    pub fn backed_up(&self) -> bool {
        self.files.load(Ordering::Acquire) >= BACKLOG
    }

    pub fn roomy(&self) -> bool {
        self.queued.load(Ordering::Acquire) < BACKLOG / 4
    }

    pub fn quiet(&self) -> bool {
        self.queued.load(Ordering::Acquire) < BACKLOG / 128
    }

    pub fn input(&self, tab: &str, data: &[u8]) -> bool {
        data.chunks(PIECE).all(|piece| self.push(protocol::input(tab, piece)))
    }

    pub fn copy_size(&self) -> usize {
        self.line.copy()
    }

    pub fn copy(&self, tab: &str, feed: &Feed, stream: &Arc<Stream>) -> bool {
        !self.crowded(stream, 0) && self.push_feed(tab, feed, stream, false)
    }

    fn crowded(&self, stream: &Arc<Stream>, waiting: usize) -> bool {
        let crowded = waiting >= self.line.patience() || self.feeds.load(Ordering::Acquire) >= CROWD;
        if crowded {
            stream.fall_behind();
            let _ = self.sender.send(Parcel::Feed(self.text(Vec::new(), 0, stream)));
        }
        crowded
    }

    fn text(&self, frame: Vec<u8>, counts: usize, stream: &Arc<Stream>) -> Text {
        stream.count(counts);
        self.feeds.fetch_add(frame.len(), Ordering::AcqRel);
        Text { frame, counts, stream: stream.clone(), feeds: self.feeds.clone() }
    }

    pub fn feed(&self, tab: &str, feed: &Feed, stream: &Arc<Stream>) -> bool {
        !self.crowded(stream, stream.waiting.load(Ordering::Acquire)) && self.push_feed(tab, feed, stream, true)
    }

    fn push_feed(&self, tab: &str, feed: &Feed, stream: &Arc<Stream>, counted: bool) -> bool {
        let push = |frame: Vec<u8>| {
            let counts = if counted { frame.len() } else { 0 };
            self.sender.send(Parcel::Feed(self.text(frame, counts, stream))).is_ok()
        };
        match feed {
            _ if self.is_closed() => false,
            Feed::Bytes { local, data } if data.len() > PART => data
                .chunks(PART)
                .all(|part| push(protocol::feed(tab, &Feed::Bytes { local: *local, data: part.to_vec() }))),
            _ => push(protocol::feed(tab, feed)),
        }
    }

    fn push(&self, frame: Vec<u8>) -> bool {
        if self.is_closed() {
            return false;
        }
        self.queued.fetch_add(frame.len(), Ordering::AcqRel);
        self.sender.send(Parcel::Talk(frame)).is_ok()
    }

    fn push_file(&self, frame: Vec<u8>) -> bool {
        if self.is_closed() {
            return false;
        }
        self.files.fetch_add(frame.len(), Ordering::AcqRel);
        self.sender.send(Parcel::File(frame)).is_ok()
    }

    pub fn is_closed(&self) -> bool {
        self.session.is_closed()
    }

    pub fn close(&self) {
        self.session.close();
    }

    pub fn lapsed(&self, since: Instant, silence: Duration) -> bool {
        let heard = *self.session.heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.is_closed() || heard.elapsed() >= silence || since.elapsed() >= LONGEST_VISIT
    }
}

struct Receipt {
    outbox: Outbox,
    bytes: usize,
}

impl Drop for Receipt {
    fn drop(&mut self) {
        self.outbox.send(&Message::Read { bytes: self.bytes });
    }
}

pub type Routes = Arc<Mutex<HashMap<String, Sender<Feed>>>>;

pub struct Connection {
    pub id: u64,
    pub key: Key,
    pub hello: Hello,
    pub address: SocketAddr,
    pub initiator: bool,
    pub outbox: Outbox,
    pub routes: Routes,
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn start(link: Channel, address: SocketAddr, initiator: bool, shared: &Arc<Shared>) -> io::Result<()> {
    let key = link.remote;
    let stream = link.stream.try_clone()?;
    let (mut reader, mut writer) = link.split()?;
    let ours = shared.hello();
    let greeting = protocol::message(&Message::Hello(ours.clone()));
    if initiator {
        writer.write(&greeting)?;
    }
    let Some(Frame::Message(Message::Hello(hello))) = protocol::decode(&reader.read()?) else {
        return Err(io::Error::other("unexpected greeting"));
    };
    if !initiator && !shared.trusts(&key) && !ours.shares_network(&hello) {
        return Err(io::Error::other("unknown device"));
    }
    let fast = ours.fast_heartbeat && hello.fast_heartbeat;
    let session = Arc::new(SessionState {
        stream,
        initiator,
        fast,
        closed: AtomicBool::new(false),
        heard: Mutex::new(Instant::now()),
        changed: Condvar::new(),
    });
    let silence = session.silence();
    reader.stream.set_read_timeout(Some(silence))?;
    writer.stream.set_write_timeout(Some(silence))?;
    shared.admit(key, &session)?;
    if !initiator && let Err(error) = writer.write(&greeting) {
        session.close();
        return Err(error);
    }
    session.received();
    let (sender, parcels) = channel::<Parcel>();
    let outbox = Outbox {
        sender,
        queued: Arc::default(),
        line: Arc::default(),
        feeds: Arc::default(),
        files: Arc::default(),
        session,
    };
    let paced = hello.protocol >= PACE_PROTOCOL;
    let routes: Routes = Arc::new(Mutex::new(HashMap::new()));
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    shared.post(NetEvent::Connected(Connection {
        id,
        key,
        hello,
        address,
        initiator,
        outbox: outbox.clone(),
        routes: routes.clone(),
    }));
    let (writing, post) = (outbox.clone(), shared.clone());
    std::thread::spawn(move || {
        let ping = protocol::message(&Message::Ping);
        let interval = if fast { FAST_PING } else { PING };
        let (mut talk, mut feeds, mut files) = (VecDeque::new(), VecDeque::<Text>::new(), VecDeque::new());
        let mut pace = Pace::default();
        while !writing.is_closed() {
            while feeds.pop_front_if(|text| text.is_dropped()).is_some() {}
            let rests = talk.is_empty() && files.is_empty() && (feeds.is_empty() || pace.is_full());
            let parcel = match rests {
                true => parcels.recv_timeout(interval),
                false => parcels.try_recv().map_err(|_| RecvTimeoutError::Timeout),
            };
            match parcel {
                Ok(Parcel::Talk(frame)) => {
                    talk.push_back(frame);
                    continue;
                }
                Ok(Parcel::Feed(text)) => {
                    feeds.push_back(text);
                    continue;
                }
                Ok(Parcel::Read(bytes)) => {
                    pace.read(bytes, Instant::now(), &writing.line);
                    continue;
                }
                Ok(Parcel::File(frame)) => {
                    files.push_back(frame);
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if writing.session.expire_if_silent() {
                break;
            }
            if talk.is_empty()
                && let Some(text) = feeds.pop_front_if(|_| !pace.is_full())
            {
                if text.is_turn() {
                    post.post(NetEvent::CaughtUp(id, text.stream.clone()));
                    continue;
                }
                if paced {
                    pace.sent(text.frame.len(), Instant::now());
                }
                if writer.write(&text.frame).is_err() {
                    break;
                }
                continue;
            }
            let next = match talk.pop_front() {
                Some(frame) => Some((frame, &writing.queued)),
                None => files.pop_front().map(|frame| (frame, &writing.files)),
            };
            let (frame, level) = next.map_or_else(|| (ping.clone(), None), |(frame, level)| (frame, Some(level)));
            if writer.write(&frame).is_err() {
                break;
            }
            if let Some(level) = level {
                level.fetch_sub(frame.len(), Ordering::AcqRel);
            }
        }
        writing.close();
    });
    let shared = shared.clone();
    let reading = outbox;
    std::thread::spawn(move || {
        let (mut known, mut read) = (Catalog::default(), 0);
        while let Ok(bytes) = reader.read_with_progress(|| reading.session.received()) {
            match protocol::decode(&bytes) {
                Some(Frame::Feed(tab, feed)) => {
                    read += bytes.len();
                    let receipt = (paced && read >= WAY / 4)
                        .then(|| Receipt { outbox: reading.clone(), bytes: std::mem::take(&mut read) });
                    let route = routes.lock().ok().and_then(|routes| routes.get(&tab).cloned());
                    let receipt = receipt.map(|receipt| Feed::Receipt(Arc::new(receipt)));
                    if let Some(route) = route
                        && std::iter::once(feed).chain(receipt).any(|feed| route.send(feed).is_err())
                        && let Ok(mut routes) = routes.lock()
                    {
                        routes.remove(&tab);
                    }
                }
                Some(Frame::Input(tab, data)) => shared.post(NetEvent::Input(id, tab, data)),
                Some(Frame::Chunk(transfer, data)) => shared.post(NetEvent::Chunk(id, transfer, data)),
                Some(Frame::Message(Message::Ping | Message::Unknown)) => {}
                Some(Frame::Message(Message::Read { bytes })) => {
                    let _ = reading.sender.send(Parcel::Read(bytes));
                }
                Some(Frame::Message(Message::Catalog(mut catalog))) => {
                    catalog.complete(&known);
                    known = catalog.clone();
                    shared.post(NetEvent::Message(id, Message::Catalog(catalog)));
                }
                Some(Frame::Message(message)) => shared.post(NetEvent::Message(id, message)),
                None => break,
            }
        }
        reading.close();
        if let Ok(mut routes) = routes.lock() {
            routes.clear();
        }
        shared.post(NetEvent::Closed(id));
    });
    Ok(())
}

pub struct Server {
    stop: Arc<AtomicBool>,
    pub port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub fn listen(port: u16, shared: &Arc<Shared>) -> io::Result<Server> {
    let stop = Arc::new(AtomicBool::new(false));
    let mut listeners = vec![TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port))?];
    if let Ok(listener) = TcpListener::bind((std::net::Ipv6Addr::UNSPECIFIED, port)) {
        listeners.push(listener);
    }
    for listener in listeners {
        listener.set_nonblocking(true)?;
        let (stop, shared) = (stop.clone(), shared.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, address)) => incoming(stream, address, &shared),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(150))
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(500)),
                }
            }
        });
    }
    Ok(Server { stop, port })
}

struct Slot(Arc<Shared>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.handshakes.fetch_sub(1, Ordering::AcqRel);
    }
}

fn watchdog(stream: &TcpStream, limit: Duration) -> io::Result<Sender<()>> {
    let stream = stream.try_clone()?;
    let (done, wait) = channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });
    Ok(done)
}

fn prepare(stream: &TcpStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(HANDSHAKE))
}

fn incoming(mut stream: TcpStream, address: SocketAddr, shared: &Arc<Shared>) {
    if shared.handshakes.fetch_add(1, Ordering::AcqRel) >= HANDSHAKES {
        shared.handshakes.fetch_sub(1, Ordering::AcqRel);
        return;
    }
    let slot = Slot(shared.clone());
    std::thread::spawn(move || {
        let shared = slot.0.clone();
        if arrived_excluded(&stream, &shared) {
            return;
        }
        let Ok(watchdog) = prepare(&stream).and_then(|_| watchdog(&stream, HANDSHAKE)) else { return };
        match wire::read_preamble(&mut stream) {
            Ok(Mode::Session) => {
                if let Ok(link) = wire::accept(stream, &shared.identity, Mode::Session, |key| shared.receives(key)) {
                    let _ = start(link, address, false, &shared);
                }
            }
            Ok(Mode::Pair) => host_pairing(stream, address, watchdog, &shared),
            Ok(Mode::Request) => host_request(stream, address, watchdog, &shared),
            Ok(Mode::Older) => shared.post(NetEvent::Older),
            Err(_) => {}
        }
    });
}

fn arrived_excluded(stream: &TcpStream, shared: &Shared) -> bool {
    let excluded = shared.excluded.lock().map(|names| names.clone()).unwrap_or_default();
    if excluded.is_empty() {
        return false;
    }
    let Ok(local) = stream.local_addr() else { return true };
    let ip = match local.ip() {
        IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or(IpAddr::V6(ip), IpAddr::V4),
        ip => ip,
    };
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .iter()
        .any(|interface| interface.ip() == ip && excluded.contains(&interface.name))
}

struct Met {
    key: Key,
    hello: Hello,
    hash: Vec<u8>,
    reader: wire::Reader,
    writer: wire::Writer,
}

fn exchange_hello(channel: Channel, ours: &Hello) -> io::Result<Met> {
    let (key, hash) = (channel.remote, channel.hash.clone());
    channel.stream.set_read_timeout(Some(APPROVAL))?;
    let (mut reader, mut writer) = channel.split()?;
    writer.write(&protocol::message(&Message::Hello(ours.clone())))?;
    match protocol::decode(&reader.read()?) {
        Some(Frame::Message(Message::Hello(hello))) => Ok(Met { key, hello, hash, reader, writer }),
        _ => Err(io::Error::other("unexpected pairing reply")),
    }
}

struct Asking(Arc<Shared>);

impl Asking {
    fn start(shared: &Arc<Shared>) -> Option<Asking> {
        (!shared.asking.swap(true, Ordering::AcqRel)).then(|| Asking(shared.clone()))
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.0.asking.store(false, Ordering::Release);
    }
}

fn host_pairing(stream: TcpStream, address: SocketAddr, watchdog: Sender<()>, shared: &Arc<Shared>) {
    let code = {
        let Ok(mut pairing) = shared.pairing.lock() else { return };
        match pairing.as_mut() {
            Some(current) if !current.busy && current.expires > Instant::now() => {
                current.busy = true;
                current.code.clone()
            }
            _ => return,
        }
    };
    let current = |shared: &Shared| {
        shared.pairing.lock().is_ok_and(|pairing| pairing.as_ref().is_some_and(|current| current.code == code))
    };
    let result = wire::host_pairing(stream, &shared.identity, &code).and_then(|channel| {
        if !current(shared) {
            return Err(io::Error::other("pairing ended"));
        }
        exchange_hello(channel, &shared.hello())
    });
    let Met { key, hello, hash, reader, writer } = match result {
        Ok(paired) => paired,
        Err(error) => {
            let Ok(mut pairing) = shared.pairing.lock() else { return };
            let Some(current) = pairing.as_mut().filter(|current| current.code == code) else { return };
            current.busy = false;
            if error.kind() != io::ErrorKind::PermissionDenied {
                return;
            }
            current.attempts += 1;
            let attempts = current.attempts;
            let ended = attempts >= PAIRING_ATTEMPTS;
            if ended {
                *pairing = None;
            }
            shared.post(NetEvent::PairingFailed { attempts, ended });
            return;
        }
    };
    drop(watchdog);
    let sas = wire::comparison(&hash);
    let Some(verdict) = Asking::start(shared).map(|_asking| ask(key, &hello, sas, reader, true, shared)) else {
        if let Ok(mut pairing) = shared.pairing.lock()
            && let Some(current) = pairing.as_mut().filter(|current| current.code == code)
        {
            current.busy = false;
        }
        return;
    };
    let Ok(mut pairing) = shared.pairing.lock() else { return };
    if pairing.as_ref().is_none_or(|current| current.code != code) {
        return;
    }
    *pairing = None;
    drop(pairing);
    settle(verdict, key, hello, writer, address, true, shared);
}

fn host_request(stream: TcpStream, address: SocketAddr, watchdog: Sender<()>, shared: &Arc<Shared>) {
    if shared.asking.load(Ordering::Acquire) {
        return;
    }
    let Ok(channel) = wire::accept(stream, &shared.identity, Mode::Request, |_| true) else { return };
    let Ok(Met { key, hello, hash, mut reader, mut writer }) = exchange_hello(channel, &shared.hello()) else { return };
    let Some(_asking) = Asking::start(shared) else { return };
    let Ok(sas) = wire::draw(&mut reader, &mut writer, &hash, false) else { return std::thread::sleep(PAUSE) };
    drop(watchdog);
    let verdict = ask(key, &hello, sas, reader, false, shared);
    settle(verdict, key, hello, writer, address, false, shared);
    if verdict.is_none() {
        std::thread::sleep(PAUSE);
    }
}

fn ask(
    key: Key,
    hello: &Hello,
    sas: String,
    mut reader: wire::Reader,
    invites: bool,
    shared: &Shared,
) -> Option<Access> {
    let (answer, answered) = channel();
    let withdrawn = answer.clone();
    let (agree, agreed) = channel();
    std::thread::spawn(move || {
        if approved(&mut reader) {
            let _ = agree.send(());
            let _ = reader.read();
        }
        let _ = withdrawn.send(None);
    });
    shared.post(NetEvent::Approve { key, hello: hello.clone(), sas, invites, answer });
    let access = answered.recv_timeout(APPROVAL).ok().flatten()?;
    let start = Instant::now();
    loop {
        if invites {
            break;
        }
        match agreed.recv_timeout(Duration::from_millis(100)) {
            Ok(()) => break,
            Err(RecvTimeoutError::Timeout) if start.elapsed() < APPROVAL && answered.try_recv().is_err() => {}
            Err(_) => return None,
        }
    }
    Some(access)
}

fn approved(reader: &mut wire::Reader) -> bool {
    let frame = reader.read().ok().and_then(|frame| protocol::decode(&frame));
    matches!(frame, Some(Frame::Message(Message::Approved)))
}

fn settle(
    verdict: Option<Access>,
    key: Key,
    hello: Hello,
    mut writer: wire::Writer,
    address: SocketAddr,
    invites: bool,
    shared: &Shared,
) {
    match verdict {
        Some(access) if writer.write(&protocol::message(&Message::Approved)).is_ok() => {
            let address = (hello.port > 0).then(|| SocketAddr::new(address.ip(), hello.port).to_string());
            shared.post(NetEvent::Paired { key, hello, address, access, invites });
        }
        _ => shared.post(NetEvent::Declined { key, name: hello.name }),
    }
    let _ = writer.stream.shutdown(std::net::Shutdown::Both);
}

pub fn resolve(address: &str, default_port: u16) -> Vec<SocketAddr> {
    let address = address.trim();
    if let Ok(socket) = address.parse::<SocketAddr>() {
        return vec![socket];
    }
    if let Ok(ip) = address.trim_matches(['[', ']']).parse::<IpAddr>() {
        return vec![SocketAddr::new(ip, default_port)];
    }
    let with_port = match address.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => address.to_string(),
        _ => format!("{address}:{default_port}"),
    };
    with_port.to_socket_addrs().map(|found| found.collect()).unwrap_or_default()
}

fn sockets(addresses: &[String], default_port: u16) -> Vec<SocketAddr> {
    let mut tried = HashSet::new();
    addresses.iter().flat_map(|address| resolve(address, default_port)).filter(|socket| tried.insert(*socket)).collect()
}

fn reach(socket: &SocketAddr) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(socket, DIAL)?;
    prepare(&stream)?;
    Ok(stream)
}

fn reach_all(addresses: &[String], default_port: u16) -> Receiver<(SocketAddr, io::Result<TcpStream>)> {
    let (sender, reached) = channel();
    for socket in sockets(addresses, default_port) {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send((socket, reach(&socket)));
        });
    }
    reached
}

fn dial_any(addresses: &[String], default_port: u16) -> io::Result<(TcpStream, SocketAddr)> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    for (socket, reached) in reach_all(addresses, default_port) {
        match reached {
            Ok(stream) => return Ok((stream, socket)),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => error.to_string(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => {
            "it refused this device".into()
        }
        _ => "not reachable".into(),
    }
}

pub fn dial(key: Key, addresses: Vec<String>, default_port: u16, shared: &Arc<Shared>) -> bool {
    if !shared.begin_dial(key) {
        return false;
    }
    let shared = shared.clone();
    std::thread::spawn(move || {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
        for (socket, reached) in reach_all(&addresses, default_port) {
            if shared.has_session(&key) {
                break;
            }
            let result = reached.and_then(|stream| {
                let _watchdog = watchdog(&stream, HANDSHAKE)?;
                let link = wire::connect(stream, &shared.identity, Mode::Session, Some(&key))?;
                start(link, socket, true, &shared)
            });
            match result {
                Ok(()) => {
                    shared.finish_dial(&key);
                    return;
                }
                Err(error) => last = error,
            }
        }
        shared.finish_dial(&key);
        if !shared.has_session(&key) {
            shared.post(NetEvent::DialFailed(key, reason(&last)));
        }
    });
    true
}

pub fn join(
    addresses: Vec<String>,
    code: Option<String>,
    expected: Option<Key>,
    access: Access,
    default_port: u16,
    shared: &Arc<Shared>,
) {
    let shared = shared.clone();
    std::thread::spawn(move || {
        let result = dial_any(&addresses, default_port).and_then(|(stream, socket)| {
            if let Ok(mut outgoing) = shared.outgoing.lock() {
                *outgoing = stream.try_clone().ok();
            }
            let watchdog = watchdog(&stream, HANDSHAKE)?;
            let channel = match &code {
                Some(code) => wire::join(stream, &shared.identity, code)?,
                None => wire::connect(stream, &shared.identity, Mode::Request, expected.as_ref())
                    .map_err(|_| io::Error::other(SILENT))?,
            };
            let refused = |_| {
                io::Error::other(match code {
                    Some(_) => "The code did not match, or pairing ended on the other device.",
                    None => SILENT,
                })
            };
            let Met { key, hello, hash, mut reader, mut writer } =
                exchange_hello(channel, &shared.hello()).map_err(refused)?;
            if expected.is_some_and(|expected| expected != key) {
                return Err(io::Error::other("A different device answered at this address."));
            }
            let sas = match code {
                Some(_) => wire::comparison(&hash),
                None => wire::draw(&mut reader, &mut writer, &hash, true).map_err(refused)?,
            };
            drop(watchdog);
            let (same, confirmed) = std::sync::mpsc::channel();
            shared.post(NetEvent::Confirm { name: hello.name.clone(), sas, same: code.is_none().then_some(same) });
            let agreed = Arc::new(AtomicBool::new(code.is_some()));
            let agrees = agreed.clone();
            std::thread::spawn(move || {
                if confirmed.recv_timeout(APPROVAL) == Ok(true) {
                    agrees.store(true, Ordering::Release);
                    let _ = writer.write(&protocol::message(&Message::Approved));
                }
            });
            let allowed = approved(&mut reader);
            let _ = reader.stream.shutdown(std::net::Shutdown::Both);
            match agreed.load(Ordering::Acquire) {
                true if allowed => Ok((key, hello, socket)),
                false if allowed => {
                    Err(io::Error::other("Nobody confirmed the number on this device, so nothing was connected."))
                }
                _ => Err(io::Error::other(format!("{} did not allow this device.", hello.name))),
            }
        });
        match result {
            Ok((key, hello, socket)) => {
                let address = Some(SocketAddr::new(socket.ip(), hello.port.max(1)).to_string());
                shared.post(NetEvent::Paired { key, hello, address, access, invites: code.is_none() });
            }
            Err(error) => shared.post(NetEvent::JoinFailed(error.to_string())),
        }
        if let Ok(mut outgoing) = shared.outgoing.lock() {
            *outgoing = None;
        }
    });
}

pub struct Discovery {
    daemon: mdns_sd::ServiceDaemon,
    instance: String,
}

impl Discovery {
    pub fn start(shared: &Arc<Shared>) -> Option<Discovery> {
        let daemon = mdns_sd::ServiceDaemon::new().ok()?;
        let excluded: Vec<mdns_sd::IfKind> = shared
            .excluded
            .lock()
            .map(|names| names.iter().cloned().map(mdns_sd::IfKind::Name).collect())
            .unwrap_or_default();
        if !excluded.is_empty() {
            daemon.disable_interface(excluded).ok()?;
        }
        let own = shared.identity.public;
        let instance = wire::encode_key(&own)[..20].to_string();
        let browse = daemon.browse(SERVICE).ok()?;
        let shared = shared.clone();
        std::thread::spawn(move || {
            while let Ok(event) = browse.recv() {
                match event {
                    mdns_sd::ServiceEvent::ServiceResolved(info) => {
                        let Some(key) = info.get_property_val_str("id").and_then(wire::decode_key) else { continue };
                        if key == own {
                            continue;
                        }
                        let port = info.get_port();
                        let mut addresses: Vec<SocketAddr> = info
                            .get_addresses()
                            .iter()
                            .map(|ip| ip.to_ip_addr())
                            .filter(|ip| !matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80))
                            .map(|ip| SocketAddr::new(ip, port))
                            .collect();
                        addresses.sort_by_key(|address| (address.is_ipv6(), address.ip().is_loopback()));
                        addresses.truncate(4);
                        shared.post(NetEvent::Nearby(Nearby {
                            fullname: info.get_fullname().to_string(),
                            key,
                            name: info.get_property_val_str("name").unwrap_or_default().chars().take(64).collect(),
                            addresses,
                        }));
                    }
                    mdns_sd::ServiceEvent::ServiceRemoved(_, fullname) => shared.post(NetEvent::Gone(fullname)),
                    _ => {}
                }
            }
        });
        Some(Discovery { daemon, instance })
    }

    pub fn announce(&self, key: &Key, name: &str, port: u16) {
        let id = wire::encode_key(key);
        let properties = [("id", id.as_str()), ("name", name)];
        let host = format!("{}.local.", self.instance.to_lowercase());
        if let Ok(info) = mdns_sd::ServiceInfo::new(SERVICE, &self.instance, &host, "", port, &properties[..]) {
            let _ = self.daemon.register(info.enable_addr_auto());
        }
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uplink::protocol::Request;
    use crate::uplink::transfer::PIECE;

    fn next(events: &mut futures::channel::mpsc::UnboundedReceiver<NetEvent>) -> NetEvent {
        futures::executor::block_on(async {
            let timeout = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(event) = events.try_recv() {
                    return event;
                }
                assert!(std::time::Instant::now() < timeout, "no event");
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    }

    fn node(name: &str) -> (Arc<Shared>, futures::channel::mpsc::UnboundedReceiver<NetEvent>) {
        let (events, received) = futures::channel::mpsc::unbounded();
        let hello = Hello {
            name: name.into(),
            os: "test".into(),
            version: "1".into(),
            fast_heartbeat: true,
            ..Default::default()
        };
        (Shared::new(Identity::generate(), hello, events), received)
    }

    #[test]
    fn heartbeat_closes_a_silent_socket_without_a_socket_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        assert_eq!(server.read_timeout().unwrap(), None);
        let session = SessionState {
            stream: server,
            initiator: false,
            fast: true,
            closed: AtomicBool::new(false),
            heard: Mutex::new(Instant::now() - FAST_SILENCE),
            changed: Condvar::new(),
        };
        assert!(!session.responsive());
        assert!(session.is_closed());
        drop(client);
    }

    #[test]
    fn dialing_is_single_flight_even_before_the_application_receives_the_connection() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let connect = || dial(host.identity.public, vec![address.to_string()], address.port(), &guest);
        assert!(connect());
        assert!(!connect());
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(host_link) = next(&mut host_events) else { panic!("host not connected") };
        let deadline = Instant::now() + HANDSHAKE;
        while guest.is_dialing(&host.identity.public) {
            assert!(Instant::now() < deadline, "dial did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!connect());
        let NetEvent::Connected(guest_link) = next(&mut guest_events) else { panic!("guest not connected") };
        assert!(!connect());
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        guest_link.outbox.close();
        assert!(matches!(next(&mut host_events), NetEvent::Closed(id) if id == host_link.id));
        assert!(matches!(next(&mut guest_events), NetEvent::Closed(id) if id == guest_link.id));
        listener.set_nonblocking(false).unwrap();
        assert!(connect());
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(reconnected) = next(&mut guest_events) else { panic!("guest not reconnected") };
        let NetEvent::Connected(accepted) = next(&mut host_events) else { panic!("host not reconnected") };
        assert_ne!(reconnected.id, guest_link.id);
        assert_ne!(accepted.id, host_link.id);
        reconnected.outbox.close();
    }

    #[test]
    fn an_address_that_never_answers_does_not_hold_up_the_others() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let addresses = ["192.0.2.1:9".to_string(), "192.0.2.2:9".into(), address.to_string()];
        let started = Instant::now();
        assert_eq!(dial_any(&addresses, 9).unwrap().1, address);
        assert!(started.elapsed() < DIAL);
    }

    #[test]
    fn simultaneous_dials_converge_on_one_connection() {
        let (first, mut first_events) = node("first");
        let (second, mut second_events) = node("second");
        first.trusted.lock().unwrap().insert(second.identity.public);
        second.trusted.lock().unwrap().insert(first.identity.public);
        let first_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let second_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let first_address = first_listener.local_addr().unwrap();
        let second_address = second_listener.local_addr().unwrap();
        assert!(dial(second.identity.public, vec![second_address.to_string()], second_address.port(), &first));
        assert!(dial(first.identity.public, vec![first_address.to_string()], first_address.port(), &second));
        let (from_first, address) = second_listener.accept().unwrap();
        incoming(from_first, address, &second);
        let (from_second, address) = first_listener.accept().unwrap();
        incoming(from_second, address, &first);

        let deadline = Instant::now() + HANDSHAKE;
        while first.is_dialing(&second.identity.public) || second.is_dialing(&first.identity.public) {
            assert!(Instant::now() < deadline, "dials did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let first_session = first.peers.lock().unwrap()[&second.identity.public].live().unwrap();
        let second_session = second.peers.lock().unwrap()[&first.identity.public].live().unwrap();
        assert_ne!(first_session.initiator, second_session.initiator);
        let connected = |events: &mut _, session: &Arc<SessionState>| loop {
            if let NetEvent::Connected(connection) = next(events)
                && Arc::ptr_eq(&connection.outbox.session, session)
            {
                break connection;
            }
        };
        let first_link = connected(&mut first_events, &first_session);
        let second_link = connected(&mut second_events, &second_session);
        assert!(first_link.outbox.send(&Message::Watch { tab: "tab".into() }));
        loop {
            if let NetEvent::Message(id, Message::Watch { tab }) = next(&mut second_events) {
                assert_eq!(id, second_link.id);
                assert_eq!(tab, "tab");
                break;
            }
        }
        first_link.outbox.close();
    }

    #[test]
    fn a_silent_connection_is_replaced_within_the_heartbeat_deadline() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let socket = TcpStream::connect(address).unwrap();
        let (accepted, remote) = listener.accept().unwrap();
        incoming(accepted, remote, &host);
        let channel = wire::connect(socket, &guest.identity, Mode::Session, Some(&host.identity.public)).unwrap();
        let (mut reader, mut writer) = channel.split().unwrap();
        writer.write(&protocol::message(&Message::Hello(guest.hello()))).unwrap();
        assert!(
            matches!(protocol::decode(&reader.read().unwrap()), Some(Frame::Message(Message::Hello(hello))) if hello.fast_heartbeat)
        );
        let NetEvent::Connected(silent) = next(&mut host_events) else { panic!("host not connected") };
        assert!(!silent.outbox.is_closed());

        let started = Instant::now();
        assert!(dial(host.identity.public, vec![address.to_string()], address.port(), &guest));
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(reconnected) = next(&mut guest_events) else { panic!("guest not reconnected") };
        let mut closed = false;
        let mut connected = false;
        for _ in 0..2 {
            match next(&mut host_events) {
                NetEvent::Closed(id) => closed = id == silent.id,
                NetEvent::Connected(accepted) => connected = accepted.id != silent.id,
                _ => panic!("unexpected event"),
            }
        }
        assert!(closed && connected);
        assert!(started.elapsed() < FAST_SILENCE + Duration::from_secs(2));
        assert!(silent.outbox.is_closed());
        assert!(!reconnected.outbox.is_closed());
        reconnected.outbox.close();
        drop((reader, writer));
    }

    #[test]
    fn a_peer_without_fast_heartbeats_keeps_the_legacy_timeout() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        guest.hello.lock().unwrap().fast_heartbeat = false;
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        assert!(dial(host.identity.public, vec![address.to_string()], address.port(), &guest));
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(guest_link) = next(&mut guest_events) else { panic!("guest not connected") };
        let NetEvent::Connected(host_link) = next(&mut host_events) else { panic!("host not connected") };
        assert!(!guest_link.outbox.session.fast);
        assert!(!host_link.outbox.session.fast);
        assert_eq!(host_link.outbox.session.silence(), SILENCE);
        guest_link.outbox.close();
    }

    #[test]
    fn messages_go_ahead_of_files_and_the_end_of_a_file_stays_behind_it() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        dial(host.identity.public, vec![address.to_string()], address.port(), &guest);
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(link) = next(&mut guest_events) else { panic!("guest not connected") };
        let NetEvent::Connected(_) = next(&mut host_events) else { panic!("host not connected") };
        let piece = vec![7; PIECE];
        let count = 2 * BACKLOG / PIECE;
        assert!((0..count).all(|_| link.outbox.chunk(1, &piece)));
        assert!(link.outbox.after_chunks(&Message::Sent { id: 1 }));
        assert!(link.outbox.quiet() && link.outbox.backed_up());
        assert!(link.outbox.send(&Message::Watch { tab: "x".into() }));
        let (mut chunks, mut ahead) = (0, None);
        loop {
            match next(&mut host_events) {
                NetEvent::Chunk(_, 1, data) if data == piece => chunks += 1,
                NetEvent::Message(_, Message::Watch { .. }) => ahead = Some(chunks),
                NetEvent::Message(_, Message::Sent { id: 1 }) => break,
                _ => panic!("something else"),
            }
        }
        assert!(chunks == count && ahead.is_some_and(|ahead| ahead < count), "{ahead:?} of {chunks}");
        link.outbox.close();
    }

    #[test]
    fn a_flood_of_terminal_text_holds_up_no_message_and_ends_with_the_watching() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        dial(host.identity.public, vec![address.to_string()], address.port(), &guest);
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(link) = next(&mut guest_events) else { panic!("guest not connected") };
        let NetEvent::Connected(there) = next(&mut host_events) else { panic!("host not connected") };
        let (sender, received) = channel();
        there.routes.lock().unwrap().insert("shell".into(), sender);
        let stream = Arc::new(Stream::new("shell"));
        let output = Feed::Bytes { local: false, data: vec![b'x'; PIECE] };
        assert!(link.outbox.feed("shell", &output, &stream));
        assert!(received.recv_timeout(Duration::from_secs(60)).is_ok());
        let mut count = 0;
        while link.outbox.feed("shell", &output, &stream) {
            count += 1;
        }
        assert!(count > 0 && link.outbox.quiet() && stream.is_live() && stream.is_behind());
        assert!(link.outbox.send(&Message::Watch { tab: "x".into() }));
        assert!(matches!(next(&mut host_events), NetEvent::Message(_, Message::Watch { .. })));
        let NetEvent::CaughtUp(_, turn) = next(&mut guest_events) else { panic!("no turn") };
        assert!(Arc::ptr_eq(&turn, &stream) && stream.waiting.load(Ordering::Acquire) == 0);
        let stream = Arc::new(Stream::new("shell"));
        while link.outbox.feed("shell", &output, &stream) {}
        stream.end();
        assert!(link.outbox.send(&Message::Watch { tab: "y".into() }));
        assert!(matches!(next(&mut host_events), NetEvent::Message(_, Message::Watch { .. })));
        let start = Instant::now();
        while stream.waiting.load(Ordering::Acquire) > 0 && start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(stream.waiting.load(Ordering::Acquire), 0);
        link.outbox.close();
    }

    #[test]
    fn watching_again_and_again_keeps_little_text_in_memory() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        for side in [&host, &guest] {
            side.hello.lock().unwrap().protocol = PACE_PROTOCOL;
        }
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        dial(host.identity.public, vec![address.to_string()], address.port(), &guest);
        let (socket, address) = listener.accept().unwrap();
        incoming(socket, address, &host);
        let NetEvent::Connected(link) = next(&mut guest_events) else { panic!("guest not connected") };
        let NetEvent::Connected(there) = next(&mut host_events) else { panic!("host not connected") };
        let (sender, unread) = channel();
        there.routes.lock().unwrap().insert("shell".into(), sender);
        let first = Arc::new(Stream::new("shell"));
        let output = Feed::Bytes { local: false, data: vec![b'x'; PIECE] };
        assert!(link.outbox.copy("shell", &output, &first));
        let mut most = 0;
        for _ in 0..3 * CROWD / PIECE {
            let stream = Arc::new(Stream::new("shell"));
            link.outbox.copy("shell", &output, &stream);
            stream.end();
            most = most.max(link.outbox.feeds.load(Ordering::Acquire));
        }
        assert!(most > CROWD / 2 && most <= CROWD + 2 * PIECE, "{most}");
        let last = Arc::new(Stream::new("shell"));
        assert!(!link.outbox.copy("shell", &output, &last) && last.is_behind());
        std::thread::spawn(move || unread.into_iter().for_each(drop));
        let NetEvent::CaughtUp(_, turn) = next(&mut guest_events) else { panic!("no turn") };
        assert!(Arc::ptr_eq(&turn, &last) && link.outbox.feeds.load(Ordering::Acquire) == 0);
        link.outbox.close();
    }

    #[test]
    fn duplicate_connection_keeps_the_original_file_transfer_alive() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        let (events, mut duplicate_events) = futures::channel::mpsc::unbounded();
        let identity = Identity { secret: guest.identity.secret, public: guest.identity.public };
        let duplicate = Shared::new(identity, guest.hello(), events);
        host.trusted.lock().unwrap().insert(guest.identity.public);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let connect = |guest: &Arc<Shared>| {
            dial(host.identity.public, vec![address.to_string()], address.port(), guest);
            let (socket, address) = listener.accept().unwrap();
            incoming(socket, address, &host);
        };

        connect(&guest);
        let NetEvent::Connected(guest_link) = next(&mut guest_events) else { panic!("guest not connected") };
        let NetEvent::Connected(host_link) = next(&mut host_events) else { panic!("host not connected") };
        let data = [vec![42; PIECE], vec![7; PIECE]];
        let request = Request::Attach { tab: "tab".into(), name: "file.bin".into(), size: (2 * PIECE) as u64 };
        assert!(guest_link.outbox.send(&Message::Request { id: 1, request: request.clone() }));
        assert!(
            matches!(next(&mut host_events), NetEvent::Message(id, Message::Request { id: 1, request: received }) if id == host_link.id && received == request)
        );
        assert!(guest_link.outbox.chunk(1, &data[0]));
        assert!(
            matches!(next(&mut host_events), NetEvent::Chunk(id, 1, bytes) if id == host_link.id && bytes == data[0])
        );

        for _ in 0..3 {
            connect(&duplicate);
            assert!(matches!(next(&mut duplicate_events), NetEvent::DialFailed(key, _) if key == host.identity.public));
        }
        assert!(!host_link.outbox.is_closed());
        assert!(!guest_link.outbox.is_closed());
        assert!(host_events.try_recv().is_err());
        assert!(guest_events.try_recv().is_err());

        assert!(guest_link.outbox.chunk(1, &data[1]));
        assert!(guest_link.outbox.after_chunks(&Message::Sent { id: 1 }));
        assert!(
            matches!(next(&mut host_events), NetEvent::Chunk(id, 1, bytes) if id == host_link.id && bytes == data[1])
        );
        assert!(matches!(next(&mut host_events), NetEvent::Message(id, Message::Sent { id: 1 }) if id == host_link.id));
        let response = protocol::Response::Attached { text: "file.bin".into() };
        assert!(host_link.outbox.send(&Message::Response { id: 1, response: response.clone() }));
        assert!(
            matches!(next(&mut guest_events), NetEvent::Message(id, Message::Response { id: 1, response: received }) if id == guest_link.id && received == response)
        );

        guest_link.outbox.close();
        assert!(matches!(next(&mut host_events), NetEvent::Closed(id) if id == host_link.id));
        assert!(matches!(next(&mut guest_events), NetEvent::Closed(id) if id == guest_link.id));
        connect(&duplicate);
        let NetEvent::Connected(reconnected) = next(&mut duplicate_events) else { panic!("guest not reconnected") };
        let NetEvent::Connected(accepted) = next(&mut host_events) else { panic!("host not reconnected") };
        assert_ne!(accepted.id, host_link.id);
        assert_ne!(reconnected.id, guest_link.id);
        reconnected.outbox.close();
    }

    #[test]
    fn keep_awake_catalogs_and_requests_stay_with_their_peer_across_reconnect() {
        let (guest, mut guest_events) = node("guest");
        let (host, mut host_events) = node("host");
        let (other, mut other_events) = node("other");
        let connect = |host: &Arc<Shared>, events: &mut _, guest_events: &mut _| {
            host.trusted.lock().unwrap().insert(guest.identity.public);
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            let address = listener.local_addr().unwrap();
            dial(host.identity.public, vec![address.to_string()], address.port(), &guest);
            let (socket, address) = listener.accept().unwrap();
            incoming(socket, address, host);
            let NetEvent::Connected(outgoing) = next(guest_events) else { panic!("guest not connected") };
            let NetEvent::Connected(incoming) = next(events) else { panic!("host not connected") };
            assert_eq!(outgoing.key, host.identity.public);
            assert_eq!(incoming.key, guest.identity.public);
            (outgoing, incoming)
        };
        let (selected, host_link) = connect(&host, &mut host_events, &mut guest_events);
        let (other_client, other_link) = connect(&other, &mut other_events, &mut guest_events);
        let mut catalogs = HashMap::new();
        let mut receive = |connection: &Connection, remote: &Connection, enabled| {
            let catalog = Catalog { control: true, keep_awake: Some(enabled), ..Default::default() };
            assert!(remote.outbox.send(&Message::Catalog(catalog.clone())));
            let NetEvent::Message(id, Message::Catalog(received)) = next(&mut guest_events) else {
                panic!("catalog missing")
            };
            assert_eq!(id, connection.id);
            assert_eq!(received, catalog);
            catalogs.insert(connection.key, received);
        };
        receive(&selected, &host_link, false);
        receive(&other_client, &other_link, true);
        let request = catalogs[&selected.key].keep_awake_request().unwrap();
        assert!(selected.outbox.send(&Message::Request { id: 1, request }));
        let NetEvent::Message(id, Message::Request { id: 1, request: Request::SetKeepAwake { enabled } }) =
            next(&mut host_events)
        else {
            panic!("request missing")
        };
        assert_eq!(id, host_link.id);
        assert!(enabled);
        assert!(other_events.try_recv().is_err());
        let catalog = Catalog { control: true, keep_awake: Some(enabled), ..Default::default() };
        assert!(host_link.outbox.send(&Message::Catalog(catalog.clone())));
        assert!(
            matches!(next(&mut guest_events), NetEvent::Message(id, Message::Catalog(state)) if id == selected.id && state == catalog)
        );

        selected.outbox.close();
        assert!(matches!(next(&mut host_events), NetEvent::Closed(id) if id == host_link.id));
        assert!(matches!(next(&mut guest_events), NetEvent::Closed(id) if id == selected.id));
        assert!(!selected.outbox.send(&Message::Request { id: 2, request: Request::SetKeepAwake { enabled: false } }));
        let (reconnected, host_link) = connect(&host, &mut host_events, &mut guest_events);
        assert_ne!(selected.id, reconnected.id);
        let catalog = Catalog { keep_awake: Some(false), ..catalog };
        assert!(host_link.outbox.send(&Message::Catalog(catalog.clone())));
        assert!(
            matches!(next(&mut guest_events), NetEvent::Message(id, Message::Catalog(state)) if id == reconnected.id && state == catalog)
        );
        assert_eq!(catalogs[&other_client.key].keep_awake, Some(true));
        reconnected.outbox.close();
        other_client.outbox.close();
    }

    #[test]
    fn connections_on_an_excluded_network_are_refused() {
        let loopback = IpAddr::from([127, 0, 0, 1]);
        let Some(name) = if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .find(|interface| interface.ip() == loopback)
            .map(|interface| interface.name)
        else {
            return;
        };
        let (shared, _events) = node("host");
        let listener = TcpListener::bind((loopback, 0)).unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        assert!(!arrived_excluded(&stream, &shared));
        *shared.excluded.lock().unwrap() = vec!["unrelated0".into()];
        assert!(!arrived_excluded(&stream, &shared));
        *shared.excluded.lock().unwrap() = vec![name];
        assert!(arrived_excluded(&stream, &shared));
    }

    #[test]
    fn a_handshake_has_one_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let started = Instant::now();
        let _watchdog = watchdog(&client, Duration::from_millis(200)).unwrap();
        let writer = std::thread::spawn(move || {
            for _ in 0..400 {
                if io::Write::write_all(&mut &server, b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let mut bytes = [0u8; 1024];
        assert!(io::Read::read_exact(&mut client, &mut bytes).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
        let _ = writer.join();
    }

    #[test]
    fn a_finished_handshake_keeps_its_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        drop(watchdog(&client, Duration::from_millis(50)).unwrap());
        std::thread::sleep(Duration::from_millis(150));
        io::Write::write_all(&mut &server, b"ok").unwrap();
        let mut bytes = [0u8; 2];
        io::Read::read_exact(&mut client, &mut bytes).unwrap();
        assert_eq!(&bytes, b"ok");
    }

    fn serve(shared: &Arc<Shared>) -> Server {
        let free = || TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        (0..20).find_map(|_| listen(free(), shared).ok()).unwrap()
    }

    #[test]
    fn pairs_then_connects_and_streams() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        let server = serve(&host);
        let port = server.port;
        let address = format!("127.0.0.1:{port}");

        *host.pairing.lock().unwrap() = Some(Pairing::default());
        join(vec![address.clone()], Some("WRONGCDE".into()), None, Access::Control, port, &guest);
        assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
        assert!(matches!(next(&mut host_events), NetEvent::PairingFailed { attempts: 1, ended: false }));

        let code = host.pairing.lock().unwrap().as_ref().unwrap().code.clone();
        join(vec![address.clone()], Some(code), Some(host.identity.public), Access::Control, port, &guest);
        let NetEvent::Approve { sas, answer, .. } = next(&mut host_events) else { panic!("host not asked") };
        let NetEvent::Confirm { sas: shown, same, .. } = next(&mut guest_events) else { panic!("guest not told") };
        assert!(sas == shown && same.is_none());
        answer.send(Some(Access::View)).unwrap();
        let NetEvent::Paired { key, hello, access, .. } = next(&mut host_events) else { panic!("host not paired") };
        assert_eq!((key, hello.name.as_str(), access), (guest.identity.public, "guest", Access::View));
        let NetEvent::Paired { key, .. } = next(&mut guest_events) else { panic!("guest not paired") };
        assert_eq!(key, host.identity.public);
        assert!(host.pairing.lock().unwrap().is_none());

        dial(host.identity.public, vec![address.clone()], port, &guest);
        assert!(matches!(next(&mut guest_events), NetEvent::DialFailed(..)));

        host.trusted.lock().unwrap().insert(guest.identity.public);
        dial(host.identity.public, vec![address.clone()], port, &guest);
        let NetEvent::Connected(outgoing) = next(&mut guest_events) else { panic!("guest not connected") };
        let NetEvent::Connected(incoming) = next(&mut host_events) else { panic!("host not connected") };
        assert!(outgoing.initiator && !incoming.initiator);

        let watched = Arc::new(Stream::new("tab"));
        let (feeds, received) = channel();
        incoming.routes.lock().unwrap().insert("tab".into(), feeds);
        outgoing.outbox.feed("tab", &Feed::Bytes { local: false, data: b"output".to_vec() }, &watched);
        assert!(
            matches!(received.recv_timeout(Duration::from_secs(60)), Ok(Feed::Bytes { data, .. }) if data == b"output")
        );
        outgoing.outbox.send(&Message::Watch { tab: "x".into() });
        assert!(matches!(next(&mut host_events), NetEvent::Message(_, Message::Watch { .. })));
        incoming.outbox.input("tab", b"ls\r");
        assert!(matches!(next(&mut guest_events), NetEvent::Input(_, tab, data) if tab == "tab" && data == b"ls\r"));

        outgoing.outbox.close();
        assert!(matches!(next(&mut host_events), NetEvent::Closed(id) if id == incoming.id));
        assert!(matches!(next(&mut guest_events), NetEvent::Closed(id) if id == outgoing.id));
    }

    #[test]
    fn requests_pair_without_a_code_once_allowed() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        let (other, mut other_events) = node("other");
        let server = serve(&host);
        let port = server.port;
        let address = format!("127.0.0.1:{port}");

        join(vec![address.clone()], None, Some(host.identity.public), Access::View, port, &guest);
        let NetEvent::Approve { key, sas, answer, .. } = next(&mut host_events) else { panic!("host not asked") };
        let NetEvent::Confirm { sas: shown, .. } = next(&mut guest_events) else { panic!("guest not told") };
        assert_eq!((key, &sas), (guest.identity.public, &shown));

        join(vec![address.clone()], None, None, Access::View, port, &other);
        assert!(matches!(next(&mut other_events), NetEvent::JoinFailed(_)));

        guest.cancel_join();
        assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
        assert!(matches!(next(&mut host_events), NetEvent::Declined { name, .. } if name == "guest"));
        drop(answer);

        join(vec![address.clone()], None, Some(guest.identity.public), Access::View, port, &other);
        assert!(matches!(next(&mut other_events), NetEvent::JoinFailed(_)));

        join(vec![address], None, Some(host.identity.public), Access::View, port, &guest);
        let NetEvent::Approve { answer, .. } = next(&mut host_events) else { panic!("host not asked again") };
        let NetEvent::Confirm { same: Some(same), .. } = next(&mut guest_events) else { panic!("guest not asked") };
        answer.send(Some(Access::View)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(host_events.try_recv().is_err() && guest_events.try_recv().is_err());
        same.send(true).unwrap();
        assert!(matches!(next(&mut host_events), NetEvent::Paired { key, .. } if key == guest.identity.public));
        assert!(matches!(next(&mut guest_events), NetEvent::Paired { key, .. } if key == host.identity.public));
    }

    #[test]
    fn both_sides_have_to_confirm_the_number() {
        for (allows, agrees) in [(true, false), (false, true)] {
            let (host, mut host_events) = node("host");
            let (guest, mut guest_events) = node("guest");
            let server = serve(&host);
            let address = format!("127.0.0.1:{}", server.port);
            join(vec![address], None, Some(host.identity.public), Access::View, server.port, &guest);
            let NetEvent::Approve { answer, .. } = next(&mut host_events) else { panic!("host not asked") };
            let NetEvent::Confirm { same: Some(same), .. } = next(&mut guest_events) else { panic!("guest not asked") };
            answer.send(allows.then_some(Access::Control)).unwrap();
            if agrees {
                let _ = same.send(true);
            } else {
                std::thread::sleep(Duration::from_millis(150));
                guest.cancel_join();
            }
            assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
            assert!(matches!(next(&mut host_events), NetEvent::Declined { .. }));
        }
    }

    #[test]
    fn a_host_that_goes_ahead_alone_connects_nothing() {
        let (guest, mut guest_events) = node("guest");
        let host = Identity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let key = host.public;
        let hosting = std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            wire::read_preamble(&mut stream).unwrap();
            let channel = wire::accept(stream, &host, Mode::Request, |_| true).unwrap();
            let Met { hash, mut reader, mut writer, .. } = exchange_hello(channel, &Hello::default()).unwrap();
            wire::draw(&mut reader, &mut writer, &hash, false).unwrap();
            writer.write(&protocol::message(&Message::Approved)).unwrap();
            let _ = reader.read();
        });
        join(vec![address.to_string()], None, Some(key), Access::View, address.port(), &guest);
        let NetEvent::Confirm { same: Some(_same), .. } = next(&mut guest_events) else { panic!("guest not asked") };
        assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
        hosting.join().unwrap();
    }

    #[test]
    fn an_older_device_without_a_code_is_told_about() {
        let (host, mut host_events) = node("host");
        let server = serve(&host);
        let mut older = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        io::Write::write_all(&mut older, &wire::preamble(Mode::Older)).unwrap();
        assert!(matches!(next(&mut host_events), NetEvent::Older));
    }

    #[test]
    fn three_wrong_codes_end_pairing() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        let server = serve(&host);
        let port = server.port;
        *host.pairing.lock().unwrap() = Some(Pairing::default());
        for attempt in 1..=PAIRING_ATTEMPTS {
            join(vec![format!("127.0.0.1:{port}")], Some("00000000".into()), None, Access::Control, port, &guest);
            assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
            let NetEvent::PairingFailed { attempts, ended } = next(&mut host_events) else { panic!() };
            assert_eq!((attempts, ended), (attempt, attempt == PAIRING_ATTEMPTS));
        }
        assert!(host.pairing.lock().unwrap().is_none());
        let code = wire::new_code();
        join(vec![format!("127.0.0.1:{port}")], Some(code), None, Access::Control, port, &guest);
        assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
    }

    #[test]
    fn denied_pairing_pairs_nobody() {
        let (host, mut host_events) = node("host");
        let (guest, mut guest_events) = node("guest");
        let server = serve(&host);
        let port = server.port;
        *host.pairing.lock().unwrap() = Some(Pairing::default());
        for _ in 0..PAIRING_ATTEMPTS {
            let mut junk = TcpStream::connect(("127.0.0.1", port)).unwrap();
            io::Write::write_all(&mut junk, &wire::preamble(Mode::Pair)).unwrap();
            drop(junk);
        }
        std::thread::sleep(Duration::from_millis(200));
        assert!(host.pairing.lock().unwrap().is_some());
        let code = host.pairing.lock().unwrap().as_ref().unwrap().code.clone();
        join(vec![format!("127.0.0.1:{port}")], Some(code), None, Access::View, port, &guest);
        let NetEvent::Approve { answer, .. } = next(&mut host_events) else { panic!("host not asked") };
        assert!(matches!(next(&mut guest_events), NetEvent::Confirm { .. }));
        answer.send(None).unwrap();
        assert!(matches!(next(&mut host_events), NetEvent::Declined { name, .. } if name == "guest"));
        assert!(matches!(next(&mut guest_events), NetEvent::JoinFailed(_)));
        assert!(host.pairing.lock().unwrap().is_none());
    }

    #[test]
    fn resolves_addresses_with_default_ports() {
        assert_eq!(resolve("10.0.0.2", 47100), vec!["10.0.0.2:47100".parse().unwrap()]);
        assert_eq!(resolve("10.0.0.2:9", 47100), vec!["10.0.0.2:9".parse().unwrap()]);
        assert_eq!(resolve("::1", 47100), vec!["[::1]:47100".parse().unwrap()]);
        assert_eq!(resolve("[::1]:5", 47100), vec!["[::1]:5".parse().unwrap()]);
        assert!(resolve("localhost", 47100).iter().all(|address| address.port() == 47100));
    }
}
