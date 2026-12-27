use std::collections::{BTreeMap, HashSet};

use ring::hkdf;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

use super::devices::{Access, Device};
use super::protocol::Hello;
use super::wire::{self, Identity};

const RECORDS: usize = 512;
const BODY: usize = 8192;
const KEEPS: usize = 48;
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

    fn closed(self) -> Role {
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
}

#[derive(Serialize, Deserialize)]
struct Body {
    network: String,
    at: u64,
    by: String,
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

    fn record(&self, network: &str, at: u64, change: Change) -> Record {
        let body = Body { network: network.into(), at, by: self.key.clone(), change };
        let body = serde_json::to_string(&body).expect("a record serializes");
        let sign = self.pair.sign(body.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        Record { body, sign }
    }
}

fn signed(record: &Record, by: &str) -> bool {
    let bytes: Option<Vec<u8>> = (record.sign.len() == 128 && record.sign.is_ascii())
        .then(|| (0..64).map(|at| u8::from_str_radix(&record.sign[at * 2..at * 2 + 2], 16)).collect::<Result<_, _>>())
        .and_then(Result::ok);
    let (Some(bytes), Some(key)) = (bytes, wire::decode_key(by)) else { return false };
    UnparsedPublicKey::new(&ED25519, key).verify(record.body.as_bytes(), &bytes).is_ok()
}

type Version = (u64, String);

#[derive(Clone, Default, Debug)]
struct Entry {
    member: Member,
    live: bool,
    life: Version,
    role: Version,
    keeps: HashSet<String>,
}

#[derive(Clone, Default, Debug)]
pub struct Network {
    id: String,
    records: Vec<Record>,
    seen: HashSet<String>,
    entries: BTreeMap<String, Entry>,
    clock: u64,
}

impl Network {
    pub fn found(signer: &Signer, name: &str, os: &str) -> Network {
        let once = wire::encode_key(&Identity::generate().public);
        let mut network = Network { id: format!("{}.{once}", signer.sign), ..Default::default() };
        let role = if phone(os) { Role::Controller } else { Role::Both };
        let member =
            Member { key: signer.key.clone(), sign: signer.sign.clone(), name: name.into(), os: os.into(), role };
        network.take(signer.record(&network.id, 0, Change::Add { member }));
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

    fn founder(&self) -> &str {
        self.id.split('.').next().unwrap_or_default()
    }

    pub fn gossip(&self) -> Gossip {
        Gossip { id: self.id.clone(), records: self.records.clone(), reach: Vec::new() }
    }

    pub fn members(&self) -> impl Iterator<Item = &Member> {
        self.entries.values().filter(|entry| entry.live).map(|entry| &entry.member)
    }

    pub fn member(&self, key: &str) -> Option<&Member> {
        self.entries.get(key).filter(|entry| entry.live).map(|entry| &entry.member)
    }

    pub fn removed(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter(|(_, entry)| !entry.live).map(|(key, _)| key.as_str())
    }

    pub fn farewell(&self, key: &str) -> Gossip {
        let parting = |record: &&Record| {
            serde_json::from_str::<Body>(&record.body)
                .is_ok_and(|body| matches!(&body.change, Change::Remove { key: gone, .. } if gone == key))
        };
        let records = self.records.iter().filter(parting).cloned().collect();
        Gossip { id: self.id.clone(), records, reach: Vec::new() }
    }

    pub fn last_controller(&self, key: &str) -> bool {
        self.member(key).is_some_and(|member| member.role.controls())
            && self.members().filter(|member| member.role.controls()).count() == 1
            && self.members().count() > 1
    }

    pub fn allows(&self, by: &str, key: &str, role: Role) -> bool {
        let (Some(author), Some(target)) = (self.entries.get(by), self.member(key)) else { return false };
        let change = Change::Role { key: key.into(), role, keeps: Vec::new() };
        let body = Body { network: self.id.clone(), at: self.clock + 1, by: by.into(), change };
        allowed(author, Some(target.role), &body, "") && (role.controls() || !self.last_controller(key))
    }

    pub fn merge(&mut self, records: Vec<Record>) -> bool {
        let before = self.records.len();
        let mut waiting: Vec<Record> = records.into_iter().filter(|record| !self.seen.contains(&record.sign)).collect();
        let mut changed = false;
        loop {
            let count = waiting.len();
            waiting.retain(|record| {
                let taken = self.take(record.clone());
                changed |= taken;
                !taken
            });
            if waiting.len() == count {
                return changed || self.records.len() != before;
            }
        }
    }

    pub fn add(&mut self, signer: &Signer, member: Member) -> bool {
        self.change(signer, Change::Add { member })
    }

    pub fn set_role(&mut self, signer: &Signer, key: &str, role: Role) -> bool {
        let keeps = if role.controls() { Vec::new() } else { self.by(key) };
        self.change(signer, Change::Role { key: key.into(), role, keeps })
    }

    pub fn remove(&mut self, signer: &Signer, key: &str) -> bool {
        let keeps = self.by(key);
        self.change(signer, Change::Remove { key: key.into(), keeps })
    }

    fn change(&mut self, signer: &Signer, change: Change) -> bool {
        let record = signer.record(&self.id, self.clock + 1, change);
        self.take(record)
    }

    fn by(&self, key: &str) -> Vec<String> {
        let authored = |record: &&Record| serde_json::from_str::<Body>(&record.body).is_ok_and(|body| body.by == key);
        self.records.iter().filter(authored).take(KEEPS).map(|record| record.sign.clone()).collect()
    }

    fn take(&mut self, record: Record) -> bool {
        if self.seen.contains(&record.sign) || record.body.len() > BODY {
            return false;
        }
        let Ok(body) = serde_json::from_str::<Body>(&record.body) else { return false };
        if body.network != self.id || body.at > self.clock + RECORDS as u64 {
            return false;
        }
        let throws_out = matches!(&body.change, Change::Remove { key, .. } if self.member(key).is_some());
        if self.records.len() >= RECORDS && !throws_out {
            return false;
        }
        let founding = body.at == 0
            && matches!(&body.change, Change::Add { member } if member.key == body.by && member.sign == self.founder());
        let author = self.entries.get(&body.by);
        let before = self.entries.get(body.change.target()).map(|entry| entry.member.role);
        let sign = if founding { self.founder() } else { author.map_or("", |author| author.member.sign.as_str()) };
        if !signed(&record, sign)
            || !founding && !author.is_some_and(|author| allowed(author, before, &body, &record.sign))
        {
            return false;
        }
        let version = (body.at, record.sign.clone());
        let target = body.change.target().to_string();
        let known = self.entries.contains_key(&target);
        let entry = self.entries.entry(target.clone()).or_default();
        let mut revoked = None;
        match body.change {
            Change::Add { member } => {
                if !known || version > entry.life {
                    let role = if version > entry.role { member.role } else { entry.member.role };
                    let role = if known && !entry.member.role.open() { role.closed() } else { role };
                    entry.role = entry.role.clone().max(version.clone());
                    entry.member = Member { role, ..member };
                    entry.life = version;
                    entry.live = true;
                    if role.controls() {
                        entry.keeps.clear();
                    }
                }
            }
            Change::Role { .. } if !known => {
                self.entries.remove(&target);
                return false;
            }
            Change::Role { role, keeps, .. } => {
                if version > entry.role {
                    if entry.member.role.controls() && !role.controls() {
                        entry.keeps = keeps.into_iter().collect();
                        revoked = Some(entry.keeps.clone());
                    }
                    entry.member.role = role;
                    entry.role = version;
                }
            }
            Change::Remove { keeps, .. } => {
                if version > entry.life {
                    entry.live = false;
                    entry.life = version;
                    entry.member.key = target.clone();
                    entry.keeps = keeps.into_iter().collect();
                    revoked = Some(entry.keeps.clone());
                }
            }
        }
        self.clock = self.clock.max(body.at);
        self.seen.insert(record.sign.clone());
        let last = record.sign.clone();
        self.records.push(record);
        if let Some(keeps) = revoked {
            self.revoke(&target, &keeps, &last);
        }
        true
    }

    fn revoke(&mut self, key: &str, keeps: &HashSet<String>, last: &str) {
        let stays = |record: &Record| {
            record.sign == last
                || keeps.contains(&record.sign)
                || serde_json::from_str::<Body>(&record.body).is_ok_and(|body| body.by != key)
        };
        if self.records.iter().all(stays) {
            return;
        }
        let kept: Vec<Record> = self.records.iter().filter(|record| stays(record)).cloned().collect();
        *self = Network { id: self.id.clone(), ..Default::default() };
        for record in kept {
            self.take(record);
        }
    }
}

fn allowed(author: &Entry, target: Option<Role>, body: &Body, id: &str) -> bool {
    if author.keeps.contains(id) {
        return true;
    }
    if !author.live {
        return false;
    }
    let role = author.member.role;
    let own = body.change.target() == body.by;
    match &body.change {
        Change::Add { .. } => role.controls(),
        Change::Remove { .. } => role.controls() || own,
        Change::Role { role: wanted, .. } if own => wanted.closed().within(role) || role.controls(),
        Change::Role { role: wanted, .. } => role.controls() && (!wanted.open() || target.is_some_and(Role::open)),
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

pub fn hear(network: &mut Option<Network>, me: &str, gossip: Gossip, welcome: bool) -> Heard {
    if let Some(own) = network.as_mut().filter(|own| own.id == gossip.id) {
        if !own.merge(gossip.records) {
            return Heard::Same;
        }
        if own.member(me).is_some() {
            return Heard::Changed;
        }
        *network = None;
        return Heard::Left;
    }
    if welcome && alone(network.as_ref()) {
        let joined = Network::restore(gossip);
        if joined.member(me).is_some() {
            *network = Some(joined);
            return Heard::Joined;
        }
    }
    Heard::Other
}

pub fn first_role(device: &Device) -> Role {
    match (device.access, phone(&device.os)) {
        (Access::Control, _) => Role::choices(&device.os)[0],
        (_, true) => Role::Watcher,
        (_, false) => Role::Controlled,
    }
}

pub fn settle(network: Option<&Network>, me: &str, devices: &mut Vec<Device>) -> Vec<Device> {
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
    let open = network.member(me).is_some_and(|member| member.role.open());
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
        let mut record = evil.record(network.id(), 1, change.clone());
        record.body = record.body.replace(&format!("\"by\":\"{}\"", evil.key), &format!("\"by\":\"{}\"", macbook.key));
        assert!(!copy(&network).merge(vec![record]));
        assert!(!copy(&network).merge(vec![evil.record(network.id(), 0, change)]));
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
        assert_eq!(hear(&mut again, &studio.key, thief.gossip(), true), Heard::Same);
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
        while thief.add(&lost, member(&signer(), &"x".repeat(4000), Role::Both)) {}
        home.merge(thief.gossip().records);
        assert_eq!(home.records.len(), RECORDS);
        assert!(!home.set_role(&macbook, &studio.key, Role::Watcher));
        assert!(serde_json::to_string(&home.gossip()).unwrap().len() < 2 * RECORDS * BODY);
        assert!(home.remove(&macbook, &lost.key));
        assert!(home.member(&lost.key).is_none() && home.member(&studio.key).is_some());
        assert!(home.records.len() <= KEEPS + 3);
        assert!(!home.merge(thief.gossip().records));
        assert!(thief.merge(home.gossip().records));
        assert!(thief.member(&lost.key).is_none());
    }

    #[test]
    fn a_computer_joins_only_when_it_is_welcome_and_alone() {
        let (macbook, studio, tower) = (signer(), signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Both));
        let mut own = None;
        assert_eq!(hear(&mut own, &studio.key, network.gossip(), false), Heard::Other);
        assert_eq!(hear(&mut own, &studio.key, network.gossip(), true), Heard::Joined);
        assert_eq!(hear(&mut own, &studio.key, network.gossip(), true), Heard::Same);
        let mut other = Network::found(&tower, "tower", "linux");
        other.add(&tower, member(&studio, "studio", Role::Both));
        assert_eq!(hear(&mut own, &studio.key, other.gossip(), true), Heard::Other);
        network.remove(&macbook, &studio.key);
        assert_eq!(hear(&mut own, &studio.key, network.gossip(), false), Heard::Left);
        assert!(own.is_none());
    }

    #[test]
    fn who_left_a_network_starts_a_new_one_with_the_same_devices() {
        let (macbook, studio) = (signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Both));
        let mut there = Some(copy(&network));
        network.remove(&macbook, &macbook.key);
        assert_eq!(hear(&mut there, &studio.key, network.gossip(), false), Heard::Changed);
        assert!(alone(there.as_ref()));
        let mut again = Network::found(&macbook, "macbook", "macos");
        again.add(&macbook, member(&studio, "studio", Role::Both));
        assert_eq!(hear(&mut there, &studio.key, again.gossip(), true), Heard::Joined);
        assert_eq!(names(&there.unwrap()), ["macbook", "studio"]);
    }

    #[test]
    fn devices_follow_the_members_and_their_roles() {
        let (macbook, studio, old) = (signer(), signer(), signer());
        let mut network = Network::found(&macbook, "macbook", "macos");
        network.add(&macbook, member(&studio, "studio", Role::Controlled));
        let paired = Device { key: old.key.clone(), access: Access::View, ..Default::default() };
        let mut devices = vec![paired.clone()];
        assert!(settle(Some(&network), &macbook.key, &mut devices).is_empty());
        assert_eq!(devices.iter().map(|device| device.access).collect::<Vec<_>>(), [Access::View, Access::None]);
        network.set_role(&macbook, &studio.key, Role::Both);
        settle(Some(&network), &macbook.key, &mut devices);
        assert_eq!(devices[1].access, Access::Control);
        let reach = Reach { key: studio.key.clone(), addresses: vec!["10.0.0.2:47100".into()] };
        assert!(
            learn(&mut devices, &macbook.key, vec![reach.clone()]) && !learn(&mut devices, &macbook.key, vec![reach])
        );
        network.set_role(&macbook, &macbook.key, Role::Controller);
        settle(Some(&network), &macbook.key, &mut devices);
        assert_eq!(devices[1].access, Access::None);
        network.remove(&macbook, &studio.key);
        assert_eq!(settle(Some(&network), &macbook.key, &mut devices).len(), 1);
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
