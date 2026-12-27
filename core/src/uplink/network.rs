use std::collections::{BTreeMap, HashMap, HashSet};

use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use ring::{digest, hkdf};
use serde::{Deserialize, Serialize};

use super::devices::{Access, Device};
use super::protocol::Hello;
use super::wire::{self, Identity};

const RECORDS: usize = 512;
const BODY: usize = 8192;
const KEEPS: usize = 48;
const AFTER: usize = 64;
const OWN: usize = 16;
const KNOWN_ADDRESSES: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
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
        Some(Held { id, record, body, past: Marks::default() })
    }

    fn target(&self) -> &str {
        self.body.change.target()
    }
}

#[derive(Clone, Default, Debug)]
pub struct Network {
    id: String,
    held: Vec<Held>,
    places: HashMap<String, usize>,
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

    pub fn restore(gossip: Gossip) -> Network {
        let mut network = Network { id: gossip.id, ..Default::default() };
        network.merge(gossip.records);
        network
    }

    pub fn id(&self) -> &str {
        &self.id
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
        let known: HashSet<&str> = self.held.iter().map(Held::target).collect();
        known.into_iter().filter(|key| !self.members.contains_key(*key))
    }

    pub fn farewell(&self, key: &str) -> Gossip {
        let parting = self.held.iter().filter(|held| held.body.change.removes() && held.target() == key);
        let records = parting.map(|held| held.record.clone()).collect();
        Gossip { id: self.id.clone(), records, reach: Vec::new() }
    }

    pub fn last_controller(&self, key: &str) -> bool {
        self.member(key).is_some_and(|member| member.role.controls())
            && self.members().filter(|member| member.role.controls()).count() == 1
            && self.members().count() > 1
    }

    pub fn allows(&self, by: &str, key: &str, role: Role) -> bool {
        let change = Change::Role { key: key.into(), role, keeps: Vec::new() };
        let body = Body { network: self.id.clone(), by: by.into(), after: self.after(key, by), change };
        self.allowed(&body, "", &self.past(&body.after)) && (role.controls() || !self.last_controller(key))
    }

    pub fn merge(&mut self, records: Vec<Record>) -> bool {
        let read = records.into_iter().take(RECORDS * 4).filter_map(|record| Held::read(record, &self.id));
        let mut waiting: Vec<Held> = read.filter(|held| !self.places.contains_key(&held.id)).collect();
        let (mut changed, mut orderly) = (false, true);
        loop {
            let count = waiting.len();
            let mut open: HashSet<String> = match orderly {
                true => waiting.iter().map(|held| held.id.clone()).collect(),
                false => HashSet::new(),
            };
            waiting.retain(|held| {
                let early = held.body.after.iter().any(|id| open.contains(id));
                let taken = !early && self.hold(held.clone(), false);
                if taken {
                    open.remove(&held.id);
                }
                !taken
            });
            let taken = waiting.len() < count;
            if !taken && !orderly {
                return changed;
            }
            changed |= taken;
            orderly = taken;
        }
    }

    pub fn add(&mut self, signer: &Signer, member: Member) -> bool {
        self.change(signer, Change::Add { member })
    }

    pub fn welcome(&mut self, signer: &Signer, member: Member) -> bool {
        match self.member(&member.key) {
            Some(known) if known.sign == member.sign => {
                let (key, role, known) = (member.key.clone(), member.role, known.role);
                if known != role {
                    self.set_role(signer, &key, role);
                }
                true
            }
            _ => self.add(signer, member),
        }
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
        Held::read(record, &self.id).is_some_and(|held| self.hold(held, false))
    }

    fn about(&self, key: &str) -> Vec<usize> {
        (0..self.held.len()).filter(|&at| self.held[at].target() == key).collect()
    }

    fn heads(&self, among: &[usize]) -> Vec<usize> {
        let mut covered = Marks::default();
        among.iter().for_each(|&at| covered.join(&self.held[at].past));
        among.iter().copied().filter(|&at| !covered.has(at)).collect()
    }

    fn after(&self, target: &str, by: &str) -> Vec<String> {
        let (own, about) = (self.about(by), self.about(target));
        let own_heads = self.heads(&own).into_iter().take(OWN);
        let order = own_heads.chain(self.heads(&about)).chain(about.iter().rev().copied()).chain(own.into_iter().rev());
        let mut named = HashSet::new();
        let fresh = order.filter(|at| named.insert(*at));
        fresh.take(AFTER).map(|at| self.held[at].id.clone()).collect()
    }

    fn past(&self, after: &[String]) -> Marks {
        let mut past = Marks::default();
        for &at in after.iter().filter_map(|id| self.places.get(id)) {
            past.set(at);
            past.join(&self.held[at].past);
        }
        past
    }

    fn keeps(&self, key: &str) -> Vec<String> {
        let counts = |held: &&Held| {
            let target = held.target();
            let stands = held.body.change.adds() && self.members.contains_key(target);
            stands
                || self.held.iter().any(|other| other.body.by == target)
                || self.heads(&self.about(target)).iter().any(|&at| self.held[at].id == held.id)
        };
        let mut own: Vec<&Held> = self.held.iter().filter(|held| held.body.by == key).filter(counts).collect();
        own.sort_by_key(|held| !held.body.change.adds());
        own.into_iter().take(KEEPS).map(|held| held.id.clone()).collect()
    }

    fn role(&self, key: &str, known: Option<&Marks>) -> Option<Role> {
        let mut about = self.about(key);
        about.retain(|&at| known.is_none_or(|known| known.has(at)));
        about.iter().find(|&&at| self.held[at].body.change.adds())?;
        let roles = self.heads(&about).into_iter().map(|at| self.held[at].body.change.role());
        let role = roles.collect::<Option<Vec<Role>>>()?.into_iter().reduce(Role::least)?;
        about.retain(|&at| self.held[at].body.by == key && !self.held[at].body.change.adds());
        let own = self.heads(&about).into_iter().filter_map(|at| self.held[at].body.change.role());
        Some(own.filter(|own| !own.open()).fold(role, |role, _| role.closed()))
    }

    fn sign(&self, key: &str) -> Option<&str> {
        self.held.iter().find_map(|held| match &held.body.change {
            Change::Add { member } if member.key == key => Some(member.sign.as_str()),
            _ => None,
        })
    }

    fn founds(&self, body: &Body) -> bool {
        let mut id = self.id.split('.');
        let founder = (id.next(), id.next());
        matches!(&body.change, Change::Add { member }
            if member.key == body.by && founder == (Some(member.sign.as_str()), Some(member.key.as_str())))
    }

    fn allowed(&self, body: &Body, id: &str, past: &Marks) -> bool {
        if self.held.is_empty() {
            return self.founds(body);
        }
        let target = body.change.target();
        let own = target == body.by;
        let Some(role) = self.role(&body.by, Some(past)) else { return false };
        let less = match &body.change {
            Change::Role { role: wanted, .. } => own && self.members.contains_key(target) && wanted.within(role),
            change => own && self.members.contains_key(target) && change.removes(),
        };
        let mut missed = self.about(&body.by);
        missed.retain(|&at| !past.has(at) && self.held[at].body.change.disarms());
        if !less && !missed.iter().all(|&at| self.held[at].body.change.keeps().iter().any(|kept| kept == id)) {
            return false;
        }
        let proven = self.proven.get(target).map(String::as_str);
        let now = self.member(&body.by).is_some_and(|member| member.role.controls());
        let controls = role.controls() && (now || !missed.is_empty());
        match &body.change {
            Change::Add { member } => {
                !own && controls
                    && self.role(target, Some(past)).is_none()
                    && self.sign(target).or(proven).is_none_or(|sign| sign == member.sign)
                    && [&member.key, &member.sign].into_iter().all(|key| wire::decode_key(key).is_some())
            }
            Change::Remove { .. } => (own || controls) && self.sign(target).is_some(),
            Change::Role { role: wanted, .. } if own => less || controls || wanted.closed().within(role),
            Change::Role { role: wanted, .. } => {
                controls && self.role(target, Some(past)).is_some_and(|now| !wanted.open() || now.open())
            }
        }
    }

    fn gives(&self, held: &Held) -> bool {
        match &held.body.change {
            Change::Add { .. } => true,
            Change::Role { role, .. } => {
                !self.role(held.target(), Some(&held.past)).is_some_and(|before| role.within(before))
            }
            Change::Remove { .. } => false,
        }
    }

    fn falls(&self, new: &Held) -> HashSet<usize> {
        let mut falls = HashSet::new();
        if !new.body.change.disarms() || new.body.by == new.target() {
            return falls;
        }
        let mut taken: HashSet<&str> = HashSet::new();
        for (at, held) in self.held.iter().enumerate().skip(1).rev() {
            let named = |held: &Held| held.body.after.contains(&new.id);
            let knew = named(held) || (0..at).any(|before| held.past.has(before) && named(&self.held[before]));
            if held.body.by == new.target()
                && !knew
                && !new.body.change.keeps().contains(&held.id)
                && (self.gives(held) || !taken.insert(held.target()))
            {
                falls.insert(at);
            }
        }
        falls
    }

    fn hold(&mut self, mut new: Held, known: bool) -> bool {
        let throws_out = new.body.change.removes() && self.members.contains_key(new.target());
        if self.places.contains_key(&new.id) || !known && self.held.len() >= RECORDS && !throws_out {
            return false;
        }
        new.past = self.past(&new.body.after);
        if !self.allowed(&new.body, &new.id, &new.past) {
            return false;
        }
        let sign = self.sign(&new.body.by).or_else(|| self.id.split('.').next()).unwrap_or_default();
        if !known && !signed(&new.record, sign) {
            return false;
        }
        let falls = self.falls(&new);
        let place = self.held.iter().position(|held| held.body.after.contains(&new.id));
        if falls.is_empty() && place.is_none() {
            let target = new.target().to_string();
            self.places.insert(new.id.clone(), self.held.len());
            self.held.push(new);
            self.follow(&target);
            return true;
        }
        let mut next = Network { id: self.id.clone(), proven: self.proven.clone(), ..Default::default() };
        for (at, held) in self.held.iter().enumerate() {
            if place == Some(at) {
                next.hold(new.clone(), true);
            }
            if !falls.contains(&at) {
                next.hold(held.clone(), true);
            }
        }
        if place.is_none() {
            next.hold(new.clone(), true);
        }
        let taken = next.places.contains_key(&new.id);
        if taken {
            *self = next;
        }
        taken
    }

    fn follow(&mut self, key: &str) {
        let Some(role) = self.role(key, None) else {
            self.members.remove(key);
            return;
        };
        let about = self.about(key);
        let ended =
            |at: usize| about.iter().any(|&end| self.held[end].body.change.removes() && self.held[end].past.has(at));
        let added = about.iter().find_map(|&at| match &self.held[at].body.change {
            Change::Add { member } if !ended(at) => Some(member.clone()),
            _ => None,
        });
        if let Some(member) = added {
            self.members.insert(key.into(), Member { role, ..member });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Heard {
    Same,
    Changed,
    Joined,
    Left,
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
        if !own.merge(gossip.records) {
            return Heard::Same;
        }
        if own.member(&me.key).is_some() {
            return Heard::Changed;
        }
        *network = None;
        return Heard::Left;
    }
    if welcome && alone(network.as_ref()) {
        let mut joined = Network { id: gossip.id, proven: proven.collect(), ..Default::default() };
        joined.merge(gossip.records);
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
        Network::restore(network.gossip())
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
        assert_eq!(names(&Network::restore(shuffled)), ["macbook", "phone", "studio"]);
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
        assert_eq!(Network::restore(tampered).members().count(), 0);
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
        assert!(!home.merge(thief.gossip().records));
        assert!(away.merge(home.gossip().records));
        assert_eq!(names(&away), ["macbook", "studio"]);
        let mut again = Some(away);
        assert_eq!(hear(&mut again, &studio, &[], thief.gossip(), true), Heard::Same);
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
        assert!(home.held.len() <= KEEPS + 4);
        assert!(!home.merge(thief.gossip().records));
        for after in [home.after(&lost.key, &lost.key), thief.after(&lost.key, &lost.key)] {
            let change = Change::Role { key: lost.key.clone(), role: Role::Nothing, keeps: Vec::new() };
            assert!(!home.merge(vec![lost.record(home.id(), after, change)]));
        }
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
            assert_eq!(Network::restore(Gossip { records: vec![record], ..home.gossip() }).members().count(), 0);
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
        assert_eq!(hear(&mut home, &macbook, &[known(&studio)], away.gossip(), false), Heard::Same);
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
        assert_eq!(hear(&mut there, &vault, &[], home.gossip(), false), Heard::Changed);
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
            let mut one = Network::restore(Gossip { records: Vec::new(), ..home.gossip() });
            turned.iter().cycle().take(records.len() * 3).for_each(|record| {
                one.merge(vec![record.clone()]);
            });
            assert_eq!(roles(&one), wanted);
            turned.reverse();
            assert_eq!(roles(&Network::restore(Gossip { records: turned, ..home.gossip() })), wanted);
        }
        assert!(home.set_role(&macbook, &laptop.key, Role::Controller));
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
        assert_eq!(hear(&mut own, &studio, &[], network.gossip(), false), Heard::Left);
        assert!(own.is_none());
    }

    #[test]
    fn who_left_a_network_starts_a_new_one_with_the_same_devices() {
        let (macbook, studio) = (signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Both));
        let mut there = Some(copy(&network));
        network.remove(&macbook, &macbook.key);
        assert_eq!(hear(&mut there, &studio, &[], network.gossip(), false), Heard::Changed);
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
