use std::collections::{BTreeMap, HashMap, HashSet};

use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use ring::{digest, hkdf};
use serde::{Deserialize, Serialize};

use super::devices::{Access, Device};
use super::protocol::Hello;
use super::wire::{self, Identity};

const RECORDS: usize = 512;
const BATCH: usize = 1024;
const PART: usize = 4194304;
const BODY: usize = 6144;
const KEEPS: usize = 48;
const AFTER: usize = 32;
const OWN: usize = 8;
const KNOWN_ADDRESSES: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Both,
    Controller,
    Controlled,
    Watcher,
    #[serde(other)]
    Nothing,
}

impl Role {
    pub const COMPUTER: [Role; 4] = [Role::Both, Role::Controller, Role::Controlled, Role::Watcher];
    pub const PHONE: [Role; 2] = [Role::Controller, Role::Watcher];

    pub fn choices(os: &str) -> &'static [Role] {
        if phone(os) { &Role::PHONE } else { &Role::COMPUTER }
    }

    pub fn controls(self) -> bool {
        matches!(self, Role::Both | Role::Controller)
    }

    pub fn open(self) -> bool {
        matches!(self, Role::Both | Role::Controlled)
    }

    pub fn access(self) -> Access {
        match self {
            Role::Both | Role::Controller => Access::Control,
            Role::Watcher => Access::View,
            Role::Controlled | Role::Nothing => Access::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::Both => "Controls and is controlled",
            Role::Controller => "Only controls",
            Role::Controlled => "Only is controlled",
            Role::Watcher => "Only watches",
            Role::Nothing => "Does nothing",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Role::Both => "works on every computer of the network, and they work on it",
            Role::Controller => "works on the others, but nobody works on it",
            Role::Controlled => "the others work on it, it sees nothing of them",
            Role::Watcher => "sees the others and changes nothing, nobody works on it",
            Role::Nothing => "sees nothing and shows nothing",
        }
    }

    pub fn closed(self) -> Role {
        match self {
            Role::Both => Role::Controller,
            Role::Controlled => Role::Nothing,
            other => other,
        }
    }

    fn within(self, other: Role) -> bool {
        (!self.controls() || other.controls())
            && (!self.open() || other.open())
            && (self.access() == Access::None || other.access() != Access::None)
    }

    fn least(self, other: Role) -> Role {
        let sees = self.access() != Access::None && other.access() != Access::None;
        match (self.controls() && other.controls(), self.open() && other.open()) {
            (true, true) => Role::Both,
            (true, false) => Role::Controller,
            (false, true) => Role::Controlled,
            (false, false) if sees => Role::Watcher,
            _ => Role::Nothing,
        }
    }
}

pub fn phone(os: &str) -> bool {
    matches!(os, "ios" | "android")
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Member {
    pub key: String,
    pub sign: String,
    pub name: String,
    pub os: String,
    pub role: Role,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Change {
    Add {
        member: Member,
    },
    Role {
        key: String,
        role: Role,
        #[serde(default)]
        keeps: Vec<String>,
    },
    Remove {
        key: String,
        #[serde(default)]
        keeps: Vec<String>,
    },
}

impl Change {
    fn target(&self) -> &str {
        match self {
            Change::Add { member } => &member.key,
            Change::Role { key, .. } | Change::Remove { key, .. } => key,
        }
    }

    fn adds(&self) -> bool {
        matches!(self, Change::Add { .. })
    }

    fn removes(&self) -> bool {
        matches!(self, Change::Remove { .. })
    }

    fn role(&self) -> Option<Role> {
        match self {
            Change::Add { member } => Some(member.role),
            Change::Role { role, .. } => Some(*role),
            Change::Remove { .. } => None,
        }
    }

    fn disarms(&self) -> bool {
        self.removes() || matches!(self, Change::Role { role, .. } if !role.controls())
    }

    fn keeps(&self) -> &[String] {
        match self {
            Change::Add { .. } => &[],
            Change::Role { keeps, .. } | Change::Remove { keeps, .. } => keeps,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
struct Body {
    network: String,
    by: String,
    #[serde(default)]
    after: Vec<String>,
    change: Change,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Record {
    body: String,
    sign: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Reach {
    pub key: String,
    pub addresses: Vec<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Gossip {
    pub id: String,
    pub records: Vec<Record>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reach: Vec<Reach>,
}

impl Gossip {
    pub fn parts(self) -> Vec<Gossip> {
        let Gossip { id, records, reach } = self;
        let mut parts = vec![Gossip { id: id.clone(), records: Vec::new(), reach }];
        let mut size = 0;
        for record in records {
            size += record.body.len();
            if size > PART {
                parts.push(Gossip { id: id.clone(), ..Default::default() });
                size = record.body.len();
            }
            parts.last_mut().expect("one part").records.push(record);
        }
        parts
    }
}

pub struct Signer {
    pair: Ed25519KeyPair,
    pub key: String,
    pub sign: String,
}

impl Signer {
    pub fn new(identity: &Identity) -> Signer {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"nucli-uplink-network");
        let mut seed = [0u8; 32];
        salt.extract(&identity.secret)
            .expand(&[b"signing"], hkdf::HKDF_SHA256)
            .and_then(|key| key.fill(&mut seed))
            .expect("32 bytes");
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed).expect("32 bytes");
        let sign = wire::encode_key(pair.public_key().as_ref().try_into().expect("32 bytes"));
        Signer { pair, key: wire::encode_key(&identity.public), sign }
    }

    fn record(&self, network: &str, after: Vec<String>, change: Change) -> Record {
        let body = Body { network: network.into(), by: self.key.clone(), after, change };
        let body = serde_json::to_string(&body).expect("a record serializes");
        let sign = self.pair.sign(body.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        Record { body, sign }
    }
}

fn signed(record: &Record, by: &str) -> bool {
    let bytes = (0..64).map(|at| u8::from_str_radix(&record.sign[at * 2..at * 2 + 2], 16));
    let (Ok(bytes), Some(key)) = (bytes.collect::<Result<Vec<u8>, _>>(), wire::decode_key(by)) else { return false };
    UnparsedPublicKey::new(&ED25519, key).verify(record.body.as_bytes(), &bytes).is_ok()
}

#[derive(Clone, Default, Debug)]
struct Marks(Vec<u64>);

impl Marks {
    fn set(&mut self, at: usize) {
        if self.0.len() <= at / 64 {
            self.0.resize(at / 64 + 1, 0);
        }
        self.0[at / 64] |= 1 << (at % 64);
    }

    fn has(&self, at: usize) -> bool {
        self.0.get(at / 64).is_some_and(|word| word & 1 << (at % 64) != 0)
    }

    fn count(&self) -> u32 {
        self.0.iter().map(|word| word.count_ones()).sum()
    }

    fn join(&mut self, other: &Marks) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }
}

#[derive(Clone, Debug)]
struct Held {
    id: String,
    record: Record,
    body: Body,
    past: Marks,
    takes: bool,
}

impl Held {
    fn read(record: Record, network: &str) -> Option<Held> {
        let hex = |byte: u8| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f');
        if record.body.len() > BODY || record.sign.len() != 128 || !record.sign.bytes().all(hex) {
            return None;
        }
        let body: Body = serde_json::from_str(&record.body).ok()?;
        if body.network != network || body.after.len() > AFTER || body.change.keeps().len() > KEEPS {
            return None;
        }
        let name = digest::digest(&digest::SHA256, format!("{}{}", record.sign, record.body).as_bytes());
        let id = wire::encode_key(name.as_ref().try_into().ok()?);
        Some(Held { id, record, body, past: Marks::default(), takes: false })
    }

    fn target(&self) -> &str {
        self.body.change.target()
    }

    fn added(&self) -> Option<&Member> {
        match &self.body.change {
            Change::Add { member } => Some(member),
            _ => None,
        }
    }
}

struct View<'a> {
    network: &'a Network,
    counts: Marks,
    roles: Vec<Role>,
}

impl View<'_> {
    fn heads(&self, among: &[usize]) -> Vec<usize> {
        let mut covered = Marks::default();
        among.iter().for_each(|&at| covered.join(&self.network.held[at].past));
        among.iter().copied().filter(|&at| !covered.has(at)).collect()
    }

    fn about(&self, key: &str, known: Option<&Marks>) -> Vec<usize> {
        let about = self.network.about(key).iter().copied();
        about.filter(|&at| self.counts.has(at) && known.is_none_or(|known| known.has(at))).collect()
    }

    fn entry(&self, about: &[usize]) -> Vec<usize> {
        let held = &self.network.held;
        let ends: Vec<usize> = about.iter().copied().filter(|&at| held[at].body.change.removes()).collect();
        let adds = about.iter().copied().filter(|&at| held[at].added().is_some());
        adds.filter(|&at| ends.iter().all(|&end| held[at].past.has(end))).collect()
    }

    fn role(&self, key: &str, known: Option<&Marks>) -> Option<Role> {
        let about = self.about(key, known);
        let mut among = self.entry(&about);
        if among.is_empty() {
            return None;
        }
        let changes =
            about.iter().copied().filter(|&at| matches!(self.network.held[at].body.change, Change::Role { .. }));
        let changes: Vec<usize> = changes.collect();
        among.extend(&changes);
        let role = self.heads(&among).into_iter().map(|at| self.roles[at]).reduce(Role::least)?;
        let own: Vec<usize> = changes.into_iter().filter(|&at| self.network.held[at].body.by == key).collect();
        let closed = self.heads(&own).into_iter().any(|at| !self.roles[at].open());
        Some(if closed { role.closed() } else { role })
    }
}

#[derive(Clone, Default, Debug)]
pub struct Network {
    id: String,
    held: Vec<Held>,
    places: HashMap<String, usize>,
    about: HashMap<String, Vec<usize>>,
    counts: Marks,
    members: BTreeMap<String, Member>,
    proven: HashMap<String, String>,
}

impl Network {
    pub fn found(signer: &Signer, name: &str, os: &str) -> Network {
        let once = wire::encode_key(&Identity::generate().public);
        let mut network = Network { id: format!("{}.{}.{once}", signer.sign, signer.key), ..Default::default() };
        let role = if phone(os) { Role::Controller } else { Role::Both };
        let member =
            Member { key: signer.key.clone(), sign: signer.sign.clone(), name: name.into(), os: os.into(), role };
        network.change(signer, Change::Add { member });
        network
    }

    pub fn restore(gossip: Gossip, proven: HashMap<String, String>) -> Network {
        let mut network = Network { id: gossip.id, proven, ..Default::default() };
        network.merge(gossip.records);
        network
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn proven(&self) -> &HashMap<String, String> {
        &self.proven
    }

    pub fn prove(&mut self, key: &str, sign: &str) -> bool {
        if sign.is_empty() || self.proven.contains_key(key) {
            return false;
        }
        self.proven.insert(key.into(), sign.into());
        let before = self.members.clone();
        self.follow();
        self.prune();
        self.members != before
    }

    pub fn gossip(&self) -> Gossip {
        let records = self.held.iter().map(|held| held.record.clone()).collect();
        Gossip { id: self.id.clone(), records, reach: Vec::new() }
    }

    pub fn members(&self) -> impl Iterator<Item = &Member> {
        self.members.values()
    }

    pub fn member(&self, key: &str) -> Option<&Member> {
        self.members.get(key)
    }

    pub fn removed(&self) -> impl Iterator<Item = &str> {
        self.about.keys().map(String::as_str).filter(|key| !self.members.contains_key(*key))
    }

    pub fn farewell(&self, key: &str) -> Gossip {
        let mut told = Marks::default();
        for &at in self.about(key).iter().filter(|&&at| self.held[at].body.change.removes()) {
            told.set(at);
            told.join(&self.held[at].past);
        }
        let told = self.held.iter().enumerate().filter(|(at, _)| told.has(*at));
        let records = told.map(|(_, held)| held.record.clone()).collect();
        Gossip { id: self.id.clone(), records, reach: Vec::new() }
    }

    pub fn last_controller(&self, key: &str) -> bool {
        self.member(key).is_some_and(|member| member.role.controls())
            && self.members().filter(|member| member.role.controls()).count() == 1
            && self.members().count() > 1
    }

    pub fn allows(&self, by: &str, key: &str, role: Role) -> bool {
        let change = Change::Role { key: key.into(), role, keeps: Vec::new() };
        let past = self.past(&self.after(key, by)).unwrap_or_default();
        self.judge(&change, by, &self.view(Some(&past), false), &past).is_some()
            && (role.controls() || !self.last_controller(key))
    }

    pub fn merge(&mut self, records: Vec<Record>) -> bool {
        let read = records.into_iter().take(BATCH).filter_map(|record| Held::read(record, &self.id));
        let mut waiting: Vec<Held> = read.filter(|held| !self.places.contains_key(&held.id)).collect();
        let mut next = self.clone();
        loop {
            let count = waiting.len();
            waiting.retain(|held| next.past(&held.body.after).is_none() || !next.hold(held.clone()));
            if waiting.len() == count {
                return next.held.len() > self.held.len() && self.take(next);
            }
        }
    }

    pub fn add(&mut self, signer: &Signer, member: Member) -> bool {
        self.change(signer, Change::Add { member })
    }

    pub fn welcome(&mut self, signer: &Signer, member: Member) -> Result<(), String> {
        let (key, name) = (member.key.clone(), member.name.clone());
        self.proven.insert(key.clone(), member.sign.clone());
        self.follow();
        let wrong = self.about(&key).iter().filter(|&&at| self.held[at].added().is_some_and(|it| !self.genuine(it)));
        let authors: Vec<String> = wrong.map(|&at| self.held[at].body.by.clone()).collect();
        for by in authors {
            if self.member(&by).is_some() {
                let by = self.name(&by);
                return Err(format!("{by} entered {name} with another key. Remove {by} first, then add {name} again."));
            }
            self.remove(signer, &by);
        }
        let added = match self.member(&key) {
            Some(known) => {
                if known.role != member.role {
                    self.set_role(signer, &key, member.role);
                }
                true
            }
            None => self.add(signer, member),
        };
        added.then_some(()).ok_or(format!("{name} could not be added: the network does not take it from this device."))
    }

    pub fn doubt(&self, key: &str) -> Option<String> {
        let added = |&at: &usize| self.held[at].added().filter(|member| !self.genuine(member));
        let member = self.about(key).iter().rev().find_map(added).filter(|_| !self.members.contains_key(key))?;
        let name = &member.name;
        Some(format!("{name} does not have the key the network has for it, so it is out here. Add {name} again."))
    }

    pub fn set_role(&mut self, signer: &Signer, key: &str, role: Role) -> bool {
        let keeps = if role.controls() { Vec::new() } else { self.keeps(key) };
        self.change(signer, Change::Role { key: key.into(), role, keeps })
            && self.member(key).is_some_and(|member| member.role == role)
    }

    pub fn remove(&mut self, signer: &Signer, key: &str) -> bool {
        let keeps = self.keeps(key);
        self.change(signer, Change::Remove { key: key.into(), keeps })
    }

    fn change(&mut self, signer: &Signer, change: Change) -> bool {
        let record = signer.record(&self.id, self.after(change.target(), &signer.key), change);
        let Some(held) = Held::read(record, &self.id) else { return false };
        let (id, mut next) = (held.id.clone(), self.clone());
        next.hold(held) && self.take(next) && self.places.contains_key(&id)
    }

    fn take(&mut self, mut next: Network) -> bool {
        next.follow();
        next.prune();
        let lost = |member: &Member| next.member(&member.key).is_none_or(|now| !member.role.within(now.role));
        let fits = next.held.len() <= RECORDS.max(self.held.len()) || self.members.values().any(lost);
        let same =
            next.held.len() == self.held.len() && next.held.iter().all(|held| self.places.contains_key(&held.id));
        if same || !fits {
            return false;
        }
        *self = next;
        true
    }

    fn about(&self, key: &str) -> &[usize] {
        self.about.get(key).map_or(&[], Vec::as_slice)
    }

    fn genuine(&self, member: &Member) -> bool {
        self.founder() == Some(&member.key) || self.proven.get(&member.key).is_none_or(|sign| *sign == member.sign)
    }

    fn founder(&self) -> Option<&str> {
        self.id.split('.').nth(1)
    }

    fn name(&self, key: &str) -> String {
        let named = self.about(key).iter().rev().find_map(|&at| self.held[at].added());
        named.map_or_else(|| "Another device".into(), |member| member.name.clone())
    }

    fn out(&self, key: &str) -> Option<String> {
        let last = self.about(key).iter().rev().find(|&&at| self.held[at].body.change.removes())?;
        Some(self.name(&self.held[*last].body.by))
    }

    fn news(&self, before: &BTreeMap<String, Member>) -> News {
        let gone = before.values().filter(|member| !self.members.contains_key(&member.key));
        let mut news = News::default();
        for Member { key, name, .. } in gone {
            let ended = self.about(key).iter().rev().map(|&at| &self.held[at]).find(|held| held.body.change.removes());
            let line = match ended.map(|held| held.body.by.as_str()) {
                Some(by) if by == key => {
                    news.lines.push(format!("{name} left the network."));
                    continue;
                }
                Some(by) => format!("{} removed {name} from the network.", self.name(by)),
                None => format!("{name} is out of the network with the device that added it."),
            };
            if !ended.is_some_and(|held| self.members.contains_key(&held.body.by)) {
                news.lost.push(key.clone());
            }
            news.lines.push(line);
        }
        news
    }

    fn after(&self, target: &str, by: &str) -> Vec<String> {
        let view = View { network: self, counts: self.counts.clone(), roles: Vec::new() };
        let own = view.heads(&view.about(by, None)).into_iter().take(OWN);
        let mut named = HashSet::new();
        let heads = own.chain(view.heads(&view.about(target, None))).filter(|at| named.insert(*at));
        heads.take(AFTER).map(|at| self.held[at].id.clone()).collect()
    }

    fn past(&self, after: &[String]) -> Option<Marks> {
        let mut past = Marks::default();
        for id in after {
            let at = *self.places.get(id)?;
            past.set(at);
            past.join(&self.held[at].past);
        }
        Some(past)
    }

    fn keeps(&self, key: &str) -> Vec<String> {
        let view = View { network: self, counts: self.counts.clone(), roles: Vec::new() };
        let authors: HashSet<&str> = self.held.iter().map(|held| held.body.by.as_str()).collect();
        let gave = (0..self.held.len()).filter(|&at| {
            let held = &self.held[at];
            let target = held.target();
            held.body.by == key
                && !held.takes
                && self.counts.has(at)
                && (authors.contains(target)
                    || held.added().is_some() && self.members.contains_key(target)
                    || view.heads(&view.about(target, None)).contains(&at))
        });
        let mut gave: Vec<usize> = gave.collect();
        gave.sort_by_key(|&at| self.held[at].added().is_none());
        gave.into_iter().take(KEEPS).map(|at| self.held[at].id.clone()).collect()
    }

    fn view(&self, within: Option<&Marks>, here: bool) -> View<'_> {
        let mut view = View { network: self, counts: Marks::default(), roles: vec![Role::Nothing; self.held.len()] };
        for (at, held) in self.held.iter().enumerate().filter(|(at, _)| within.is_none_or(|within| within.has(*at))) {
            if let Some(role) = held.body.change.role() {
                let before = if held.takes { view.role(held.target(), Some(&held.past)) } else { None };
                view.roles[at] = before.map_or(role, |before| role.least(before));
            }
            if at == 0 || held.takes || self.stands(held, within, &view, here) {
                view.counts.set(at);
            }
        }
        view
    }

    fn strips(&self, at: usize, held: &Held) -> bool {
        let end = &self.held[at];
        let change = &end.body.change;
        change.disarms() && !held.past.has(at) && end.id != held.id && !change.keeps().contains(&held.id)
    }

    fn stands(&self, held: &Held, within: Option<&Marks>, view: &View, here: bool) -> bool {
        let by = &held.body.by;
        let mut ends = self.about(by).iter().filter(|&&at| within.is_none_or(|within| within.has(at)));
        if ends.any(|&at| self.strips(at, held)) {
            return false;
        }
        if let Some(member) = held.added() {
            let first = view.about(&member.key, None).into_iter().find_map(|at| self.held[at].added());
            let fits = match self.proven.get(&member.key).filter(|_| here) {
                Some(_) => self.genuine(member),
                None => first.is_none_or(|first| first.sign == member.sign),
            };
            if !fits {
                return false;
            }
        }
        self.judge(&held.body.change, by, view, &held.past) == Some(false)
    }

    fn judge(&self, change: &Change, by: &str, view: &View, past: &Marks) -> Option<bool> {
        let target = change.target();
        let own = target == by;
        let role = view.role(by, Some(past))?;
        let before = view.role(target, Some(past));
        let known = |key: &str| wire::decode_key(key).is_some();
        match change {
            Change::Add { member } => {
                (!own && role.controls() && before.is_none() && known(&member.key) && known(&member.sign))
                    .then_some(false)
            }
            Change::Remove { .. } => {
                let listed = self.about(target).iter().any(|&at| past.has(at) && self.held[at].added().is_some());
                ((own || role.controls()) && listed).then_some(true)
            }
            Change::Role { role: wanted, .. } => {
                let before = before?;
                let takes = wanted.within(before);
                let may = match own {
                    true => takes || role.controls() || wanted.closed().within(role),
                    false => role.controls() && (takes || !wanted.open() || before.open()),
                };
                may.then_some(takes)
            }
        }
    }

    fn hold(&mut self, mut new: Held) -> bool {
        if self.places.contains_key(&new.id) {
            return false;
        }
        let Some(past) = self.past(&new.body.after) else { return false };
        let (by, change) = (new.body.by.as_str(), &new.body.change);
        if self.held.is_empty() {
            let mut id = self.id.split('.');
            let founder = (id.next(), id.next());
            let founds = change.adds() && past.0.is_empty();
            let member = new.added().filter(|member| founds && member.key == by);
            let fits = |member: &&Member| founder == (Some(member.sign.as_str()), Some(member.key.as_str()));
            if !member.filter(fits).is_some_and(|member| signed(&new.record, &member.sign)) {
                return false;
            }
        } else {
            let Some(takes) = self.judge(change, by, &self.view(Some(&past), false), &past) else { return false };
            let added = self.about(by).iter().filter(|&&at| past.has(at)).filter_map(|&at| self.held[at].added());
            let signs: HashSet<&str> = added.map(|member| member.sign.as_str()).collect();
            if !signs.into_iter().any(|sign| signed(&new.record, sign)) {
                return false;
            }
            new.takes = takes;
        }
        self.put(new);
        true
    }

    fn put(&mut self, mut new: Held) {
        let at = self.held.len();
        new.past = self.past(&new.body.after).unwrap_or_default();
        self.places.insert(new.id.clone(), at);
        self.about.entry(new.target().to_string()).or_default().push(at);
        self.held.push(new);
    }

    fn follow(&mut self) {
        let view = self.view(None, true);
        let members = self.about.keys().filter_map(|key| {
            let role = view.role(key, None)?;
            let added = view.entry(&view.about(key, None));
            let member = self.held[*added.first()?].added()?;
            Some((key.clone(), Member { role, ..member.clone() }))
        });
        let members = members.collect();
        self.counts = view.counts;
        self.members = members;
    }

    fn prune(&mut self) {
        let added =
            |key: &str| self.about(key).iter().any(|&at| self.counts.has(at) && self.held[at].added().is_some());
        let controls = |key: &str| self.member(key).is_some_and(|member| member.role.controls());
        let stay = |stays: &mut Marks, at: usize| {
            stays.set(at);
            stays.join(&self.held[at].past);
        };
        let mut stays = Marks::default();
        let mut maybe = Vec::new();
        for (at, held) in self.held.iter().enumerate() {
            let entered = held.added().is_some_and(|member| !self.genuine(member));
            if self.counts.has(at) && (!held.takes || controls(&held.body.by)) {
                stay(&mut stays, at);
            } else if entered || held.takes && added(held.target()) {
                maybe.push(at);
            }
        }
        if self.held.len() > RECORDS / 2 {
            let order = |at: &usize| (self.held[*at].past.count(), &self.held[*at].id);
            maybe.retain(|&at| !stays.has(at));
            maybe.sort_by_key(order);
            let roles = self.view(None, true).roles;
            let mut seen = HashSet::new();
            maybe.retain(|&at| {
                let Body { by, change, .. } = &self.held[at].body;
                seen.insert((change.target(), change.target() == by, change.removes(), change.adds(), roles[at]))
            });
            maybe.into_iter().for_each(|at| stay(&mut stays, at));
            loop {
                let counts = self.view(Some(&stays), true).counts;
                let odd = (0..self.held.len()).find(|&at| stays.has(at) && counts.has(at) && !self.counts.has(at));
                let Some(odd) = odd.map(|at| &self.held[at]) else { break };
                let ends = self.about(&odd.body.by).iter().filter(|&&at| !stays.has(at) && self.strips(at, odd));
                let Some(&end) = ends.min_by_key(|at| order(at)) else { break };
                stay(&mut stays, end);
            }
        } else {
            maybe.into_iter().for_each(|at| stay(&mut stays, at));
        }
        if (0..self.held.len()).all(|at| stays.has(at)) {
            return;
        }
        let held = std::mem::take(&mut self.held);
        (self.places, self.about) = Default::default();
        for (_, held) in held.into_iter().enumerate().filter(|(at, _)| stays.has(*at)) {
            self.put(held);
        }
        self.follow();
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct News {
    pub lines: Vec<String>,
    pub lost: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Heard {
    Same,
    Changed(News),
    Joined,
    Left(String),
    Other,
}

pub fn alone(network: Option<&Network>) -> bool {
    network.is_none_or(|network| network.members().count() <= 1)
}

pub fn invites(network: Option<&Network>, me: &str, os: &str, hello: &Hello, offered: bool) -> Result<bool, String> {
    let name = &hello.name;
    if network.is_some_and(|network| network.id == hello.network) {
        return Err(format!("{name} is in this network already."));
    }
    let (here, there) = (!alone(network), hello.members > 1);
    let own = match (here, there) {
        (true, true) => {
            return Err(format!("{name} belongs to another network. One of the two has to leave its network first."));
        }
        (true, false) => true,
        (false, true) => false,
        _ if phone(os) => false,
        _ => offered || phone(&hello.os),
    };
    if own && network.and_then(|network| network.member(me)).is_some_and(|member| !member.role.controls()) {
        return Err(format!("This computer may not add others. Add {name} from a computer that controls the network."));
    }
    Ok(own)
}

pub fn hear(network: &mut Option<Network>, me: &Signer, devices: &[Device], gossip: Gossip, welcome: bool) -> Heard {
    let known = devices.iter().filter(|device| !device.sign.is_empty());
    let proven = known.map(|device| (device.key.clone(), device.sign.clone()));
    let proven = proven.chain([(me.key.clone(), me.sign.clone())]);
    if let Some(own) = network.as_mut().filter(|own| own.id == gossip.id) {
        own.proven.extend(proven);
        let before = own.members.clone();
        if !own.merge(gossip.records) {
            return Heard::Same;
        }
        if own.member(&me.key).is_some() {
            return Heard::Changed(own.news(&before));
        }
        let by = own.out(&me.key).unwrap_or_else(|| "Another device".into());
        *network = None;
        return Heard::Left(by);
    }
    if welcome && alone(network.as_ref()) {
        let joined = Network::restore(gossip, proven.collect());
        if joined.member(&me.key).is_some() {
            *network = Some(joined);
            return Heard::Joined;
        }
    }
    Heard::Other
}

pub fn kept(name: &str) -> String {
    format!("Only a device that controls the network removes others. Remove {name} on another computer or phone.")
}

pub fn first_role(device: &Device) -> Role {
    match (device.access, phone(&device.os)) {
        (Access::Control, _) => Role::choices(&device.os)[0],
        (_, true) => Role::Watcher,
        (_, false) => Role::Controlled,
    }
}

pub fn settle(network: Option<&Network>, me: &str, open: bool, devices: &mut Vec<Device>) -> Vec<Device> {
    let gone: Vec<Device> = devices
        .iter()
        .filter(|device| {
            let removed = network.is_some_and(|network| network.removed().any(|key| key == device.key));
            removed || device.member && network.is_none_or(|network| network.member(&device.key).is_none())
        })
        .cloned()
        .collect();
    devices.retain(|device| gone.iter().all(|gone| gone.key != device.key));
    let Some(network) = network else { return gone };
    let open = open && network.member(me).is_some_and(|member| member.role.open());
    for member in network.members().filter(|member| member.key != me) {
        let access = if open { member.role.access() } else { Access::None };
        let at = devices.iter().position(|device| device.key == member.key).unwrap_or_else(|| {
            let device = Device {
                key: member.key.clone(),
                name: member.name.clone(),
                os: member.os.clone(),
                ..Device::default()
            };
            devices.push(device);
            devices.len() - 1
        });
        let device = &mut devices[at];
        (device.member, device.invited, device.access) = (true, false, access);
    }
    gone
}

pub fn learn(devices: &mut [Device], me: &str, reach: Vec<Reach>) -> bool {
    let mut learned = false;
    for reach in reach.into_iter().filter(|reach| reach.key != me) {
        let Some(device) = devices.iter_mut().find(|device| device.member && device.key == reach.key) else { continue };
        for address in reach.addresses.into_iter().filter(|address| address.len() <= 128) {
            if !device.addresses.contains(&address) {
                device.addresses.truncate(KNOWN_ADDRESSES - 1);
                device.addresses.push(address);
                learned = true;
            }
        }
    }
    learned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> Signer {
        Signer::new(&Identity::generate())
    }

    fn member(signer: &Signer, name: &str, role: Role) -> Member {
        Member { key: signer.key.clone(), sign: signer.sign.clone(), name: name.into(), os: "macos".into(), role }
    }

    fn names(network: &Network) -> Vec<String> {
        let mut names: Vec<String> = network.members().map(|member| member.name.clone()).collect();
        names.sort();
        names
    }

    fn copy(network: &Network) -> Network {
        restored(network.gossip())
    }

    fn restored(gossip: Gossip) -> Network {
        Network::restore(gossip, HashMap::new())
    }

    #[test]
    fn everyone_learns_of_a_member_from_anyone() {
        let (macbook, studio, phone) = (signer(), signer(), signer());
        let mut first = Network::found(&macbook, "macbook", "macos");
        assert!(first.add(&macbook, member(&studio, "studio", Role::Controlled)));
        let mut second = copy(&first);
        assert!(first.add(&macbook, member(&phone, "phone", Role::Controller)));
        assert_eq!(names(&second), ["macbook", "studio"]);
        assert!(second.merge(copy(&first).gossip().records));
        assert_eq!(names(&second), ["macbook", "phone", "studio"]);
        assert!(!second.merge(first.gossip().records));
        let mut shuffled = first.gossip();
        shuffled.records.reverse();
        assert_eq!(names(&restored(shuffled)), ["macbook", "phone", "studio"]);
    }

    #[test]
    fn only_a_controller_changes_the_network() {
        let (macbook, server, stranger) = (signer(), signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&server, "server", Role::Controlled));
        assert!(!network.add(&server, member(&stranger, "stranger", Role::Both)));
        assert!(!network.add(&stranger, member(&stranger, "stranger", Role::Both)));
        assert!(!network.remove(&server, &macbook.key));
        assert!(!network.set_role(&server, &server.key, Role::Both));
        assert!(network.set_role(&server, &server.key, Role::Nothing));
        assert!(!network.set_role(&macbook, &server.key, Role::Both));
        assert!(network.set_role(&server, &server.key, Role::Controlled));
        assert!(network.set_role(&macbook, &server.key, Role::Both));
        assert!(network.add(&server, member(&stranger, "stranger", Role::Watcher)));
        assert!(!network.last_controller(&macbook.key) && network.remove(&stranger, &stranger.key));
        assert_eq!(names(&network), ["macbook", "server"]);
    }

    #[test]
    fn a_closed_computer_opens_only_itself() {
        let (macbook, laptop) = (signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&laptop, "laptop", Role::Both));
        network.set_role(&laptop, &laptop.key, Role::Controller);
        assert!(!network.set_role(&macbook, &laptop.key, Role::Both));
        network.remove(&macbook, &laptop.key);
        network.add(&macbook, member(&laptop, "laptop", Role::Both));
        assert_eq!(network.member(&laptop.key).unwrap().role, Role::Controller);
        assert!(network.set_role(&laptop, &laptop.key, Role::Both));
        assert_eq!(network.member(&laptop.key).unwrap().role, Role::Both);
    }

    #[test]
    fn a_forged_record_is_refused() {
        let (macbook, evil) = (signer(), signer());
        let network = Network::found(&macbook, "macbook", "macos");
        let change = Change::Add { member: member(&evil, "evil", Role::Both) };
        let mut record = evil.record(network.id(), Vec::new(), change.clone());
        record.body = record.body.replace(&format!("\"by\":\"{}\"", evil.key), &format!("\"by\":\"{}\"", macbook.key));
        assert!(!copy(&network).merge(vec![record]));
        assert!(!copy(&network).merge(vec![evil.record(network.id(), Vec::new(), change)]));
        let mut tampered = network.gossip();
        tampered.records[0].body = tampered.records[0].body.replace("macbook", "macbooc");
        assert_eq!(restored(tampered).members().count(), 0);
    }

    #[test]
    fn a_lost_controller_is_out_for_good_with_what_it_let_in() {
        let (macbook, lost, studio, late) = (signer(), signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&lost, "lost", Role::Both));
        home.add(&lost, member(&studio, "studio", Role::Both));
        let mut away = copy(&home);
        let mut thief = copy(&home);
        assert!(thief.add(&lost, member(&late, "late", Role::Both)));
        away.merge(thief.gossip().records);
        assert_eq!(names(&away), ["late", "lost", "macbook", "studio"]);
        assert!(home.remove(&macbook, &lost.key));
        assert_eq!(names(&home), ["macbook", "studio"]);
        assert!(!home.merge(thief.gossip().records));
        assert!(thief.remove(&lost, &macbook.key));
        assert!(home.merge(thief.gossip().records));
        assert!(away.merge(home.gossip().records));
        assert_eq!((names(&home), names(&away)), (vec!["studio".to_string()], vec!["studio".to_string()]));
        let mut again = Some(away);
        assert_eq!(hear(&mut again, &studio, &[], thief.gossip(), true), Heard::Same);
        assert!(home.add(&studio, member(&macbook, "macbook", Role::Both)));
        assert!(home.add(&macbook, member(&lost, "lost", Role::Watcher)));
        assert_eq!(names(&home), ["lost", "macbook", "studio"]);
    }

    #[test]
    fn a_lost_controller_cannot_fill_the_list_to_stay_in() {
        let (macbook, lost, studio) = (signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&lost, "lost", Role::Both));
        home.add(&lost, member(&studio, "studio", Role::Both));
        let mut thief = copy(&home);
        for turn in 0..60 {
            assert!(thief.set_role(&lost, &studio.key, [Role::Watcher, Role::Nothing][turn % 2]));
        }
        while thief.add(&lost, member(&signer(), &"x".repeat(4000), Role::Both)) {}
        home.merge(thief.gossip().records);
        assert_eq!(home.held.len(), RECORDS);
        assert!(!home.set_role(&macbook, &studio.key, Role::Watcher));
        assert!(serde_json::to_string(&home.gossip()).unwrap().len() < 2 * RECORDS * BODY);
        assert!(home.remove(&macbook, &lost.key));
        assert!(home.member(&lost.key).is_none() && home.member(&studio.key).is_some());
        assert!(home.held.len() < RECORDS / 2);
        home.merge(thief.gossip().records);
        assert!(home.held.len() < RECORDS / 2 && home.set_role(&macbook, &studio.key, Role::Controller));
        for (turn, by) in [&lost, &studio].into_iter().enumerate() {
            let role = [Role::Watcher, Role::Nothing][turn];
            let change = |turn: usize| Change::Role { key: by.key.clone(), role, keeps: vec![turn.to_string()] };
            let after = home.after(&by.key, &by.key);
            home.merge((0..RECORDS).map(|turn| by.record(home.id(), after.clone(), change(turn))).collect());
        }
        assert!(home.held.len() <= RECORDS / 2 && home.add(&macbook, member(&signer(), "phone", Role::Watcher)));
        assert!(thief.merge(home.gossip().records));
        assert!(thief.member(&lost.key).is_none());
    }

    fn signs(network: &mut Network, by: &Signer, knows: bool, change: Change) -> bool {
        let after = if knows { network.after(change.target(), &by.key) } else { Vec::new() };
        network.merge(vec![by.record(network.id(), after, change)])
    }

    #[test]
    fn a_network_is_founded_by_one_device_only() {
        let (macbook, studio, other) = (signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&studio, "studio", Role::Both));
        let id = home.id.clone();
        let founds = |key: &Signer, sign: &str| {
            let member = Member { sign: sign.into(), ..member(key, "other", Role::Both) };
            let change = Change::Add { member };
            let body = Body { network: id.clone(), by: key.key.clone(), after: Vec::new(), change };
            let body = serde_json::to_string(&body).unwrap();
            let sign = macbook.pair.sign(body.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
            Record { body, sign }
        };
        for record in [founds(&other, &macbook.sign), founds(&other, &other.sign)] {
            assert!(!copy(&home).merge(vec![record.clone()]));
            assert_eq!(restored(Gossip { records: vec![record], ..home.gossip() }).members().count(), 0);
        }
        let mut away = copy(&home);
        assert!(home.remove(&studio, &macbook.key));
        assert!(!home.merge(vec![founds(&other, &macbook.sign)]));
        assert!(away.merge(home.gossip().records) && !away.merge(vec![founds(&other, &macbook.sign)]));
        assert_eq!((names(&home), names(&away)), (vec!["studio".to_string()], vec!["studio".to_string()]));
    }

    #[test]
    fn a_removal_counts_whatever_the_removed_device_signed_before() {
        let (macbook, lost, studio, helper) = (signer(), signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&lost, "lost", Role::Both));
        home.add(&macbook, member(&studio, "studio", Role::Both));
        let start = copy(&home);
        for role in [None, Some(Role::Watcher)] {
            let mut home = copy(&start);
            let mut away = copy(&start);
            let itself = || Change::Add { member: member(&lost, "lost", Role::Both) };
            let raised = || Change::Role { key: lost.key.clone(), role: Role::Both, keeps: Vec::new() };
            for _ in 0..40 {
                signs(&mut away, &lost, true, itself());
                signs(&mut away, &lost, true, raised());
            }
            assert!(away.add(&lost, member(&helper, "helper", Role::Both)));
            for by in [&helper, &studio] {
                for knows in [false, true] {
                    signs(&mut away, by, knows, itself());
                    signs(&mut away, by, knows, raised());
                }
            }
            match role {
                None => assert!(home.remove(&macbook, &lost.key)),
                Some(role) => assert!(home.set_role(&macbook, &lost.key, role)),
            }
            assert!(away.merge(home.gossip().records));
            home.merge(away.gossip().records);
            let mut late = copy(&away);
            late.merge(home.gossip().records);
            for network in [&home, &away, &late] {
                assert_eq!(network.member(&lost.key).map(|member| member.role), role);
                assert!(network.member(&helper.key).is_none() && network.member(&studio.key).is_some());
            }
        }
    }

    #[test]
    fn a_device_that_comes_back_brings_nothing_from_before() {
        let (macbook, lost, helper) = (signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&lost, "lost", Role::Both));
        let mut thief = copy(&home);
        thief.add(&lost, member(&helper, "helper", Role::Both));
        assert!(home.remove(&macbook, &lost.key));
        assert!(home.add(&macbook, member(&lost, "lost", Role::Both)));
        assert!(!home.merge(thief.gossip().records));
        assert_eq!(names(&home), ["lost", "macbook"]);
        assert!(home.add(&lost, member(&helper, "helper", Role::Both)));
    }

    #[test]
    fn the_signing_key_of_a_device_never_changes() {
        let (macbook, laptop, studio) = (signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&laptop, "laptop", Role::Both));
        home.add(&macbook, member(&studio, "studio", Role::Both));
        let swapped = |of: &Signer| Member { sign: laptop.sign.clone(), ..member(of, "same", Role::Both) };
        for of in [&macbook, &studio] {
            assert!(!home.add(&laptop, swapped(of)));
            for knows in [false, true] {
                assert!(!signs(&mut home, &laptop, knows, Change::Add { member: swapped(of) }));
            }
            assert_eq!(home.member(&of.key).unwrap().sign, of.sign);
        }
        assert!(home.remove(&laptop, &studio.key) && !home.add(&laptop, swapped(&studio)));
        assert!(home.add(&macbook, member(&studio, "studio", Role::Both)));
        assert!(home.remove(&studio, &laptop.key));
        let mut other = Network::found(&laptop, "laptop", "macos");
        other.add(&laptop, swapped(&studio));
        assert_eq!(hear(&mut None, &studio, &[], other.gossip(), true), Heard::Other);

        let known = |of: &Signer| Device { key: of.key.clone(), sign: of.sign.clone(), ..Default::default() };
        let mut home = Some(Network::found(&macbook, "macbook", "macos"));
        let network = home.as_mut().unwrap();
        network.add(&macbook, member(&laptop, "laptop", Role::Both));
        let mut away = copy(network);
        assert!(away.add(&laptop, swapped(&studio)));
        hear(&mut home, &macbook, &[known(&studio)], away.gossip(), false);
        assert!(home.as_ref().unwrap().member(&studio.key).is_none());
        assert!(home.unwrap().add(&macbook, member(&studio, "studio", Role::Both)));
    }

    #[test]
    fn a_closed_computer_stays_closed_whatever_others_sign() {
        let (macbook, laptop, vault) = (signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&laptop, "laptop", Role::Both));
        home.add(&macbook, member(&vault, "vault", Role::Both));
        let mut there = Some(copy(&home));
        assert!(there.as_mut().unwrap().set_role(&vault, &vault.key, Role::Controller));
        home.merge(there.as_ref().unwrap().gossip().records);
        let out = Change::Remove { key: vault.key.clone(), keeps: Vec::new() };
        assert!(signs(&mut home, &laptop, true, out));
        assert!(home.add(&laptop, member(&vault, "vault", Role::Both)));
        assert_eq!(hear(&mut there, &vault, &[], home.gossip(), false), Heard::Changed(News::default()));
        for network in [&home, there.as_ref().unwrap()] {
            assert_eq!(network.member(&vault.key).unwrap().role, Role::Controller);
        }
        let mut open = Network::found(&macbook, "macbook", "macos");
        open.add(&macbook, member(&vault, "vault", Role::Both));
        let access = |open_here: bool| {
            let mut devices = Vec::new();
            settle(Some(&open), &vault.key, open_here, &mut devices);
            devices[0].access
        };
        assert_eq!((access(false), access(true)), (Access::None, Access::Control));
    }

    #[test]
    fn what_takes_rights_away_stays_when_its_author_goes() {
        let (macbook, studio, laptop, old) = (signer(), signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        for (device, name) in [(&studio, "studio"), (&laptop, "laptop"), (&old, "old")] {
            home.add(&macbook, member(device, name, Role::Both));
        }
        assert!(home.remove(&studio, &old.key));
        for role in [None, Some(Role::Watcher)] {
            let mut home = copy(&home);
            let (key, keeps) = (studio.key.clone(), Vec::new());
            let change = match role {
                None => Change::Remove { key, keeps },
                Some(role) => Change::Role { key, role, keeps },
            };
            assert!(signs(&mut home, &laptop, true, change));
            assert!(home.member(&old.key).is_none() && copy(&home).member(&old.key).is_none());
        }
    }

    #[test]
    fn the_same_changes_make_the_same_list_in_any_order() {
        let (macbook, studio, laptop, phone) = (signer(), signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&studio, "studio", Role::Both));
        home.add(&studio, member(&laptop, "laptop", Role::Both));
        let mut there = copy(&home);
        home.set_role(&macbook, &laptop.key, Role::Controlled);
        there.set_role(&studio, &laptop.key, Role::Controller);
        home.add(&macbook, member(&phone, "phone", Role::Controller));
        there.add(&studio, member(&phone, "phone", Role::Watcher));
        home.set_role(&macbook, &phone.key, Role::Watcher);
        home.set_role(&macbook, &phone.key, Role::Controller);
        home.merge(there.gossip().records);
        there.merge(home.gossip().records);
        let roles = |network: &Network| {
            network.members().map(|member| (member.name.clone(), member.role)).collect::<BTreeMap<_, _>>()
        };
        let wanted = roles(&home);
        assert_eq!((wanted["laptop"], wanted["phone"]), (Role::Nothing, Role::Watcher));
        assert_eq!(roles(&there), wanted);
        let records = home.gossip().records;
        for turn in 0..records.len() {
            let mut turned = records.clone();
            turned.rotate_left(turn);
            let mut one = restored(Gossip { records: Vec::new(), ..home.gossip() });
            turned.iter().cycle().take(records.len() * 3).for_each(|record| {
                one.merge(vec![record.clone()]);
            });
            assert_eq!(roles(&one), wanted);
            turned.reverse();
            assert_eq!(roles(&restored(Gossip { records: turned, ..home.gossip() })), wanted);
        }
        assert!(home.set_role(&macbook, &laptop.key, Role::Controller));
    }

    fn one_list(copies: &mut [Network]) -> Vec<String> {
        for _ in 0..3 {
            for at in 0..copies.len() {
                for to in 0..copies.len() {
                    let records = copies[at].gossip().records;
                    copies[to].merge(records);
                }
            }
        }
        assert!(copies.iter().all(|one| one.members == copies[0].members));
        names(&copies[0])
    }

    #[test]
    fn a_removal_counts_also_when_its_author_was_put_out_meanwhile() {
        let (macbook, lost, studio, helper) = (signer(), signer(), signer(), signer());
        let mut start = Network::found(&macbook, "macbook", "macos");
        start.add(&macbook, member(&lost, "lost", Role::Both));
        start.add(&macbook, member(&studio, "studio", Role::Both));
        for by_helper in [false, true] {
            for lowers in [None, Some(Role::Watcher)] {
                let (mut home, mut away) = (copy(&start), copy(&start));
                assert!(away.add(&lost, member(&helper, "helper", Role::Both)));
                let by = if by_helper { &helper } else { &lost };
                for target in [&macbook, &studio] {
                    let put_out = match lowers {
                        None => away.remove(by, &target.key),
                        Some(role) => away.set_role(by, &target.key, role),
                    };
                    assert!(put_out);
                }
                assert!(home.remove(&macbook, &lost.key));
                assert!(away.merge(home.gossip().records));
                assert!(away.member(&lost.key).is_none() && away.member(&helper.key).is_none());
                let left = one_list(&mut [home, away]);
                assert!(!left.contains(&"lost".into()) && !left.contains(&"helper".into()));
                assert_eq!(left.is_empty(), lowers.is_none());
            }
        }
    }

    #[test]
    fn changes_that_cross_end_in_the_same_list_and_the_removed_stay_out() {
        let (macbook, lost, studio, server) = (signer(), signer(), signer(), signer());
        let mut start = Network::found(&macbook, "macbook", "macos");
        for (device, name) in [(&lost, "lost"), (&studio, "studio"), (&server, "server")] {
            start.add(&macbook, member(device, name, Role::Both));
        }
        for role in [None, Some(Role::Watcher), Some(Role::Controlled)] {
            for studio_first in [false, true] {
                let (mut here, mut there, mut away) = (copy(&start), copy(&start), copy(&start));
                assert!(here.remove(&macbook, &lost.key));
                match role {
                    None => assert!(there.remove(&studio, &macbook.key)),
                    Some(role) => assert!(there.set_role(&studio, &macbook.key, role)),
                }
                let mut told = [here.gossip().records, there.gossip().records];
                if studio_first {
                    told.reverse();
                }
                told.into_iter().for_each(|records| assert!(away.merge(records)));
                assert_eq!(away.member(&macbook.key).map(|member| member.role), role);
                let left = one_list(&mut [here, there, away]);
                assert!(!left.contains(&"lost".into()) && left.contains(&"server".into()), "{left:?}");
            }
        }
    }

    #[test]
    fn a_change_that_names_an_unknown_one_does_not_hold_it_up() {
        let (macbook, lost, studio, new, helper) = (signer(), signer(), signer(), signer(), signer());
        let mut start = Network::found(&macbook, "macbook", "macos");
        start.add(&macbook, member(&lost, "lost", Role::Both));
        start.add(&macbook, member(&studio, "studio", Role::Both));
        let mut home = copy(&start);
        assert!(home.add(&studio, member(&new, "new", Role::Both)) && home.remove(&new, &lost.key));
        let removal = home.held.last().unwrap().id.clone();
        for (by_helper, chain) in [(false, 1), (false, 3), (true, 1), (true, 3)] {
            let mut away = copy(&start);
            let by = if by_helper { &helper } else { &lost };
            if by_helper {
                assert!(away.add(&lost, member(&helper, "helper", Role::Both)));
            }
            let (mut names, mut early) = (removal.clone(), Vec::new());
            for _ in 0..chain {
                let mut after = away.after(&by.key, &by.key);
                after.insert(0, names);
                let change = Change::Role { key: by.key.clone(), role: Role::Both, keeps: Vec::new() };
                let record = by.record(away.id(), after, change);
                names = Held::read(record.clone(), away.id()).unwrap().id;
                early.push(record);
            }
            away.merge(early.clone());
            assert!(away.merge(home.gossip().records));
            away.merge(early);
            assert!(away.member(&lost.key).is_none() && away.member(&helper.key).is_none());
            assert!(away.member(&new.key).is_some());
        }
        let mut away = copy(&start);
        assert!(away.set_role(&macbook, &studio.key, Role::Controller));
        let mut later = copy(&away);
        assert!(later.set_role(&macbook, &studio.key, Role::Watcher));
        let mut only = copy(&start);
        let last = later.held.last().unwrap().record.clone();
        assert!(!only.merge(vec![last.clone()]) && only.merge(away.gossip().records) && only.merge(vec![last]));
        assert_eq!(only.member(&studio.key).unwrap().role, Role::Watcher);
    }

    #[test]
    fn a_member_entered_with_a_wrong_key_gives_nothing_and_is_added_again() {
        let (macbook, studio, new, same) = (signer(), signer(), signer(), Identity::generate());
        let laptop = Signer::new(&same);
        let mut home = Network::found(&macbook, "macbook", "macos");
        home.add(&macbook, member(&laptop, "laptop", Role::Both));
        let wrong = Member { sign: laptop.sign.clone(), ..member(&studio, "studio", Role::Both) };
        assert!(home.add(&laptop, wrong));
        let as_studio = Signer { key: studio.key.clone(), ..Signer::new(&same) };
        let mut away = copy(&home);
        assert!(away.add(&as_studio, member(&new, "new", Role::Both)));
        for met_before in [true, false] {
            let mut home = copy(&home);
            if met_before {
                assert!(home.prove(&studio.key, &studio.sign));
                assert!(home.doubt(&studio.key).unwrap().contains("Add studio again"));
                assert!(home.clone().welcome(&macbook, member(&studio, "studio", Role::Both)).is_err());
            }
            assert!(home.remove(&macbook, &laptop.key));
            assert_eq!(home.member(&studio.key).is_none(), met_before);
            if !met_before {
                assert!(home.prove(&studio.key, &studio.sign));
            }
            home.merge(away.gossip().records);
            assert!(home.member(&new.key).is_none());
            home.welcome(&macbook, member(&studio, "studio", Role::Both)).unwrap();
            let mut there = copy(&away);
            assert!(there.merge(home.gossip().records));
            for network in [&home, &there] {
                assert_eq!(network.member(&studio.key).unwrap().sign, studio.sign);
                assert!(network.member(&new.key).is_none() && network.member(&laptop.key).is_none());
            }
        }
    }

    #[test]
    fn a_computer_joins_only_when_it_is_welcome_and_alone() {
        let (macbook, studio, tower) = (signer(), signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Both));
        let mut own = None;
        assert_eq!(hear(&mut own, &studio, &[], network.gossip(), false), Heard::Other);
        assert_eq!(hear(&mut own, &studio, &[], network.gossip(), true), Heard::Joined);
        assert_eq!(hear(&mut own, &studio, &[], network.gossip(), true), Heard::Same);
        let mut other = Network::found(&tower, "tower", "linux");
        other.add(&tower, member(&studio, "studio", Role::Both));
        assert_eq!(hear(&mut own, &studio, &[], other.gossip(), true), Heard::Other);
        network.remove(&macbook, &studio.key);
        assert_eq!(hear(&mut own, &studio, &[], network.gossip(), false), Heard::Left("macbook".into()));
        assert!(own.is_none());
    }

    #[test]
    fn who_left_a_network_starts_a_new_one_with_the_same_devices() {
        let (macbook, studio) = (signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Both));
        let mut there = Some(copy(&network));
        network.remove(&macbook, &macbook.key);
        let left = Heard::Changed(News { lines: vec!["macbook left the network.".into()], lost: Vec::new() });
        assert_eq!(hear(&mut there, &studio, &[], network.gossip(), false), left);
        assert!(alone(there.as_ref()));
        let mut again = Network::found(&macbook, "macbook", "macos");
        again.add(&macbook, member(&studio, "studio", Role::Both));
        assert_eq!(hear(&mut there, &studio, &[], again.gossip(), true), Heard::Joined);
        assert_eq!(names(&there.unwrap()), ["macbook", "studio"]);
    }

    #[test]
    fn devices_follow_the_members_and_their_roles() {
        let (macbook, studio, old) = (signer(), signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Controlled));
        let paired = Device { key: old.key.clone(), access: Access::View, ..Default::default() };
        let mut devices = vec![paired.clone()];
        assert!(settle(Some(&network), &macbook.key, true, &mut devices).is_empty());
        assert_eq!(devices.iter().map(|device| device.access).collect::<Vec<_>>(), [Access::View, Access::None]);
        network.set_role(&macbook, &studio.key, Role::Both);
        settle(Some(&network), &macbook.key, true, &mut devices);
        assert_eq!(devices[1].access, Access::Control);
        let reach = Reach { key: studio.key.clone(), addresses: vec!["10.0.0.2:47100".into()] };
        assert!(
            learn(&mut devices, &macbook.key, vec![reach.clone()]) && !learn(&mut devices, &macbook.key, vec![reach])
        );
        network.set_role(&macbook, &macbook.key, Role::Controller);
        settle(Some(&network), &macbook.key, true, &mut devices);
        assert_eq!(devices[1].access, Access::None);
        network.remove(&macbook, &studio.key);
        assert_eq!(settle(Some(&network), &macbook.key, true, &mut devices).len(), 1);
        assert_eq!(devices, [paired]);
    }

    #[test]
    fn a_device_that_could_only_view_gets_no_control_from_joining() {
        let role = |os: &str, access| first_role(&Device { os: os.into(), access, ..Default::default() });
        assert_eq!((role("macos", Access::Control), role("ios", Access::Control)), (Role::Both, Role::Controller));
        assert_eq!((role("macos", Access::View), role("ios", Access::View)), (Role::Controlled, Role::Watcher));
    }

    #[test]
    fn only_roles_that_work_are_offered() {
        let (here, there) = (signer(), signer());
        let mut network = Network::found(&here, "studio", "macos");
        let member = |role| Member {
            key: there.key.clone(),
            sign: there.sign.clone(),
            name: "laptop".into(),
            os: "macos".into(),
            role,
        };
        assert!(network.add(&here, member(Role::Watcher)));
        let offered = |network: &Network, by: &Signer, key: &str| -> Vec<Role> {
            Role::COMPUTER.into_iter().filter(|role| network.allows(&by.key, key, *role)).collect()
        };
        assert_eq!(offered(&network, &here, &there.key), [Role::Controller, Role::Watcher]);
        assert_eq!(offered(&network, &there, &there.key), [Role::Controlled, Role::Watcher]);
        assert_eq!(offered(&network, &there, &here.key), []);
        assert_eq!(offered(&network, &here, &here.key), [Role::Both, Role::Controller]);
        for by in [&here, &there] {
            for key in [&here.key, &there.key] {
                for role in offered(&network, by, key) {
                    assert!(network.clone().set_role(by, key, role));
                }
            }
        }
    }
}
