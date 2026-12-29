use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use ring::{digest, hkdf};
use serde::{Deserialize, Serialize};

use super::devices::{Access, Device, one_line};
use super::wire::{self, Identity};

const FULL: usize = 256;
const DEPTH: usize = 16;
const KEEPS: usize = 32;
const KNOWS: usize = 64;
const OTHERS: usize = 16;
const BODY: usize = 6144;
const NAME: usize = 64;
const SHOWN: usize = 4096;
const SMALL: usize = 128;
const TEXT: usize = 8388608;
const RULES: u8 = 1;
const KNOWN_ADDRESSES: usize = 8;

pub type Met = BTreeMap<String, String>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Both,
    Controller,
    Controlled,
    Watcher,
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

    fn best(self, other: Role) -> Role {
        match (self.controls() || other.controls(), self.open() || other.open()) {
            (true, true) => Role::Both,
            (true, false) => Role::Controller,
            (false, true) => Role::Controlled,
            _ if self == Role::Watcher || other == Role::Watcher => Role::Watcher,
            _ => Role::Nothing,
        }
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
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        knows: Vec<String>,
    },
    Limit {
        key: String,
        role: Option<Role>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keeps: Vec<String>,
    },
}

#[derive(Clone, Serialize, Deserialize, Debug)]
struct Body {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<u8>,
    #[serde(default)]
    by: String,
    once: String,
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
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub took: String,
}

impl Gossip {
    pub fn ids(&self) -> Vec<String> {
        self.records.iter().map(|record| hash(&record.body)).collect()
    }

    pub fn stamp(&self) -> String {
        stamp(self.ids())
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

    fn record(&self, by: &str, change: Change) -> Record {
        let once = wire::encode_key(&Identity::generate().public);
        let rules = by.is_empty().then_some(RULES);
        let body = serde_json::to_string(&Body { rules, by: by.into(), once, change }).expect("a record serializes");
        let sign = self.pair.sign(body.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        Record { body, sign }
    }
}

fn signed(record: &Record, by: &str) -> bool {
    let digits = record.sign.as_bytes();
    if digits.len() != 128 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return false;
    }
    let bytes = (0..64).map(|at| u8::from_str_radix(&record.sign[at * 2..at * 2 + 2], 16));
    let (Ok(bytes), Some(key)) = (bytes.collect::<Result<Vec<u8>, _>>(), wire::decode_key(by)) else { return false };
    UnparsedPublicKey::new(&ED25519, key).verify(record.body.as_bytes(), &bytes).is_ok()
}

fn hash(text: &str) -> String {
    let hash = digest::digest(&digest::SHA256, text.as_bytes());
    wire::encode_key(hash.as_ref().try_into().expect("32 bytes"))
}

fn stamp(mut ids: Vec<String>) -> String {
    ids.sort();
    hash(&ids.concat())
}

#[derive(Clone, Debug)]
struct Held {
    id: String,
    record: Record,
    by: String,
    change: Change,
    up: Option<usize>,
    depth: usize,
}

impl Held {
    fn read(record: Record) -> Option<Held> {
        if record.body.len() > BODY {
            return None;
        }
        let Body { rules, by, change, .. } = serde_json::from_str(&record.body).ok()?;
        if rules != by.is_empty().then_some(RULES) {
            return None;
        }
        let fits = match &change {
            Change::Add { member, knows } => {
                let keys = [&member.key, &member.sign].into_iter().all(|key| wire::decode_key(key).is_some());
                keys && member.name.len() <= NAME * 4 && knows.len() <= KNOWS
            }
            Change::Limit { keeps, .. } => keeps.len() <= KEEPS,
        };
        fits.then_some(Held { id: hash(&record.body), record, by, change, up: None, depth: 0 })
    }

    fn added(&self) -> Option<&Member> {
        match &self.change {
            Change::Add { member, .. } => Some(member),
            Change::Limit { .. } => None,
        }
    }

    fn limits(&self) -> bool {
        self.added().is_none()
    }
}

struct Limit<'a> {
    at: usize,
    role: Option<Role>,
    keeps: &'a [String],
}

type Waiting<'a> = VecDeque<(&'a str, &'a Limit<'a>)>;

impl Limit<'_> {
    fn cuts(&self) -> bool {
        !self.role.is_some_and(Role::controls)
    }
}

#[derive(Clone, Default, Debug)]
pub struct Network {
    id: String,
    me: String,
    held: Vec<Held>,
    places: HashMap<String, usize>,
    holds: Vec<bool>,
    members: BTreeMap<String, Member>,
}

impl Network {
    pub fn found(signer: &Signer, name: &str, os: &str) -> Network {
        let role = if phone(os) { Role::Controller } else { Role::Both };
        let name = name.chars().take(NAME).collect();
        let member = Member { key: signer.key.clone(), sign: signer.sign.clone(), name, os: os.into(), role };
        let first = signer.record("", Change::Add { member, knows: Vec::new() });
        let id = Held::read(first.clone()).map(|held| held.id).unwrap_or_default();
        Network::restore(Gossip { id, records: vec![first], ..Default::default() }, &signer.key)
    }

    pub fn restore(gossip: Gossip, me: &str) -> Network {
        let mut network = Network { id: gossip.id, me: me.into(), ..Default::default() };
        network.merge(gossip.records);
        network
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn gossip(&self) -> Gossip {
        self.told(|_| true)
    }

    pub fn farewell(&self) -> Gossip {
        self.told(|held| held.added().is_none_or(|member| member.key == self.me))
    }

    pub fn proof(&self) -> Gossip {
        let proof = self.told(|held| held.added().is_some_and(|member| member.key == self.me));
        Gossip { more: true, ..proof }
    }

    fn told(&self, tells: impl Fn(&Held) -> bool) -> Gossip {
        let mut told = vec![false; self.held.len()];
        (0..self.held.len()).filter(|&at| tells(&self.held[at])).for_each(|at| self.mark(&mut told, at));
        let told = self.held.iter().zip(told).filter(|(_, told)| *told);
        let mut told: Vec<&Held> = told.map(|(held, _)| held).collect();
        told.sort_by_key(|held| (held.depth, &held.id));
        let records = told.into_iter().map(|held| held.record.clone()).collect();
        Gossip { id: self.id.clone(), records, ..Default::default() }
    }

    pub fn stamp(&self) -> String {
        stamp(self.held.iter().map(|held| held.id.clone()).collect())
    }

    pub fn members(&self) -> impl Iterator<Item = &Member> {
        self.members.values()
    }

    pub fn has_sign(&self, sign: &str) -> bool {
        self.members().any(|member| member.sign == sign)
    }

    pub fn member(&self, key: &str) -> Option<&Member> {
        self.members.get(key)
    }

    pub fn known_as(&self, key: &str) -> Option<&str> {
        self.held
            .iter()
            .rev()
            .filter_map(Held::added)
            .find(|member| member.key == key)
            .map(|member| member.name.as_str())
    }

    fn removed(&self) -> impl Iterator<Item = &str> {
        let added = self.held.iter().filter_map(Held::added).map(|member| member.key.as_str());
        let limited = self.held.iter().filter_map(|held| match &held.change {
            Change::Limit { key, .. } => Some(key.as_str()),
            Change::Add { .. } => None,
        });
        added.chain(limited).filter(|key| !self.members.contains_key(*key))
    }

    pub fn last_controller(&self, key: &str) -> bool {
        self.member(key).is_some_and(|member| member.role.controls())
            && self.members().filter(|member| member.role.controls()).count() == 1
            && self.members().count() > 1
    }

    pub fn allows(&self, signer: &Signer, key: &str, role: Role, met: &Met) -> bool {
        let Some(now) = self.member(key).map(|member| member.role) else { return false };
        let own = key == signer.key;
        let may = self.author(signer, true).is_some() && (own || !role.open() || now.open());
        let lower = role.within(now);
        (may && (lower || seen(signer, key, met).is_some()) || own && lower)
            && (role.controls() || !self.last_controller(key))
    }

    pub fn merge(&mut self, records: Vec<Record>) -> bool {
        self.take(records.into_iter().filter_map(Held::read).collect())
    }

    pub fn visit(&mut self, key: &str, records: Vec<Record>) -> Visit {
        let turn = |changed| if changed { Visit::Changed } else { Visit::Same };
        if self.members.contains_key(key) {
            return turn(self.merge(records));
        }
        let Some((read, shown)) = self.proven(key, records) else { return Visit::Stranger };
        let came = self.take(shown);
        let rest = match self.members.contains_key(key) {
            true => chains(&read, |_| true),
            false => chains(&read, Held::limits),
        };
        turn(self.take(rest) || came)
    }

    fn proven(&self, key: &str, records: Vec<Record>) -> Option<(HashMap<String, Held>, Vec<Held>)> {
        let read = records.into_iter().take(SHOWN).filter_map(Held::read);
        let read: HashMap<String, Held> = read.map(|held| (held.id.clone(), held)).collect();
        let own = |held: &Held| held.added().is_some_and(|member| member.key == key);
        let mut shown = chains(&read, own);
        shown.truncate(FULL);
        self.gather(&shown).held.iter().any(own).then_some((read, shown))
    }

    pub fn proves(&self, key: &str, records: Vec<Record>) -> bool {
        self.proven(key, records).is_some()
    }

    pub fn bring(&mut self, left: &Network) -> Option<Gossip> {
        let on_me = |held: &Held| matches!(&held.change, Change::Limit { key, .. } if *key == left.me);
        let (mine, rest): (Vec<Held>, Vec<Held>) = left.held.iter().cloned().partition(on_me);
        self.take(rest);
        mine.iter().any(|held| !self.places.contains_key(&held.id)).then(|| left.farewell())
    }

    pub fn add(&mut self, signer: &Signer, member: Member) -> bool {
        self.enter(signer, member, Vec::new())
    }

    pub fn add_again(&mut self, signer: &Signer, member: Member, shown: &[Record]) -> bool {
        let shown = shown.iter().cloned().filter_map(Held::read);
        let on = shown.filter(|held| matches!(&held.change, Change::Limit { key, .. } if *key == member.key));
        let known = on.map(|held| held.id).collect();
        self.enter(signer, member, known)
    }

    fn knows(&self, key: &str) -> Vec<String> {
        let on = |held: &&Held| matches!(&held.change, Change::Limit { key: limited, .. } if limited == key);
        self.held.iter().filter(on).map(|held| held.id.clone()).collect()
    }

    fn enter(&mut self, signer: &Signer, member: Member, before: Vec<String>) -> bool {
        let Some(by) = self.author(signer, true) else { return false };
        let mut knows = self.knows(&member.key);
        let before: Vec<String> = before.into_iter().filter(|id| !knows.contains(id)).collect();
        knows.extend(before);
        knows.truncate(KNOWS);
        let (key, role) = (member.key.clone(), member.role);
        let member = Member { name: one_line(&member.name), ..member };
        self.sign(signer, by, Change::Add { member, knows });
        self.member(&key).is_some_and(|member| role.within(member.role))
    }

    pub fn set_role(&mut self, signer: &Signer, key: &str, role: Role, met: &Met) -> bool {
        let Some(member) = self.member(key).cloned() else { return false };
        if key == signer.key && !member.role.within(role) && !role.within(member.role) {
            let both = Member { role: role.best(member.role), ..member };
            return self.enter(signer, both, Vec::new()) && self.set_role(signer, key, role, met);
        }
        let knows = self.knows(key);
        if !member.role.within(role) {
            self.limit(signer, key, Some(role.least(member.role)), met);
        }
        if !role.within(member.role)
            && let Some(sign) = seen(signer, key, met)
        {
            self.enter(signer, Member { role, sign: sign.clone(), ..member }, knows);
        }
        self.member(key).is_some_and(|member| member.role == role)
    }

    pub fn remove(&mut self, signer: &Signer, key: &str, met: &Met) -> bool {
        self.limit(signer, key, None, met);
        !self.members.contains_key(key)
    }

    fn limit(&mut self, signer: &Signer, key: &str, role: Option<Role>, met: &Met) {
        let Some(by) = self.remover(signer, key, met) else { return };
        let way: HashSet<usize> = self.way(by).map(|(at, _)| at).collect();
        let mut waiting = vec![(key.to_string(), role)];
        let mut limits: Vec<(String, Option<Role>, Vec<String>)> = Vec::new();
        while let Some((key, role)) = waiting.pop() {
            if limits.iter().any(|(limited, ..)| *limited == key) {
                continue;
            }
            let mut keeps = Vec::new();
            let mut below: Vec<usize> = (0..self.held.len()).filter(|&at| self.holds[at]).collect();
            below.sort_by_key(|at| !way.contains(at));
            for at in below {
                let held = &self.held[at];
                let (Some(up), Some(member)) = (held.up.and_then(|up| self.held[up].added()), held.added()) else {
                    continue;
                };
                let now = self.known_role(signer, member, met);
                if up.key != key || now.is_none() && !way.contains(&at) || keeps.len() == KEEPS {
                    continue;
                }
                keeps.push(held.id.clone());
                if member.role.controls() && !now.is_some_and(Role::controls) && member.key != signer.key {
                    waiting.push((member.key.clone(), now));
                }
            }
            limits.push((key, role, keeps));
        }
        let by = self.held[by].id.clone();
        let change = |(key, role, keeps)| signer.record(&by, Change::Limit { key, role, keeps });
        self.merge(limits.into_iter().map(change).collect());
    }

    fn known_role(&self, signer: &Signer, member: &Member, met: &Met) -> Option<Role> {
        let shown = seen(signer, &member.key, met) == Some(&member.sign);
        self.member(&member.key).map(|member| member.role).filter(|_| shown)
    }

    fn sign(&mut self, signer: &Signer, by: usize, change: Change) {
        let record = signer.record(&self.held[by].id, change);
        self.merge(vec![record]);
    }

    fn author(&self, signer: &Signer, controls: bool) -> Option<usize> {
        self.authors(signer, controls).into_iter().min_by_key(|&at| (self.held[at].depth, &self.held[at].id))
    }

    fn remover(&self, signer: &Signer, key: &str, met: &Met) -> Option<usize> {
        let shown = |member: &Member| seen(signer, &member.key, met) == Some(&member.sign);
        let clean = |at: &usize| self.way(*at).all(|(_, up)| up.key != signer.key || shown(up));
        let authors = self.authors(signer, key != signer.key).into_iter();
        authors.filter(|at| key == signer.key || clean(at)).min_by_key(|&at| {
            let through = self.way(at).any(|(_, up)| up.key == key);
            let unseen = self.way(at).filter(|(_, up)| !shown(up)).count();
            (through, unseen, self.held[at].depth, &self.held[at].id)
        })
    }

    fn authors(&self, signer: &Signer, controls: bool) -> Vec<usize> {
        let limits = self.limits();
        let own = |at: &usize| {
            let member = self.held[*at].added();
            self.holds[*at]
                && member.is_some_and(|member| member.key == signer.key && member.sign == signer.sign)
                && self.role(&limits, *at).is_some_and(|role| role.controls() || !controls)
        };
        (0..self.held.len()).filter(own).collect()
    }

    fn gather(&self, waiting: &[Held]) -> Network {
        let mut waiting: Vec<&Held> = waiting.iter().filter(|held| !self.places.contains_key(&held.id)).collect();
        let mut next = self.clone();
        loop {
            let count = waiting.len();
            waiting.retain(|held| next.waits(held));
            if waiting.len() == count {
                return next;
            }
        }
    }

    fn with(&self, waiting: &[Held]) -> Network {
        let mut next = self.gather(waiting);
        if next.held.len() > self.held.len() {
            next.follow();
            next.shrink();
        }
        next
    }

    fn take(&mut self, waiting: Vec<Held>) -> bool {
        let next = self.with(&waiting);
        if next.held.len() == self.held.len() && next.held.iter().all(|held| self.places.contains_key(&held.id)) {
            return false;
        }
        let count = |network: &Network| network.holds.iter().filter(|holds| **holds).count();
        let text = |network: &Network| network.held.iter().map(|held| held.record.body.len() + 128).sum::<usize>();
        if count(&next) <= FULL.max(count(self)) && text(&next) <= TEXT.max(text(self)) {
            *self = next;
            return true;
        }
        let read: HashMap<String, Held> = waiting.iter().map(|held| (held.id.clone(), held.clone())).collect();
        let mut taken = false;
        for held in &waiting {
            let Change::Limit { key, role, .. } = &held.change else { continue };
            let lowers = |member: &Member| role.is_none_or(|role| !member.role.within(role));
            if !self.member(key).is_some_and(lowers) {
                continue;
            }
            let next = self.with(&chains(&read, |limit| limit.id == held.id));
            let lost = |member: &Member| next.member(&member.key).is_none_or(|now| !member.role.within(now.role));
            if self.members.values().any(lost) {
                (*self, taken) = (next, true);
            }
        }
        if taken {
            self.take(waiting);
        }
        taken
    }

    fn waits(&mut self, held: &Held) -> bool {
        if self.places.contains_key(&held.id) {
            return false;
        }
        let up = self.places.get(&held.by).copied();
        let author = match up {
            None if held.id == self.id => held.added(),
            None => return true,
            Some(up) => self.held[up].added(),
        };
        let depth = up.map_or(0, |up| self.held[up].depth + 1);
        let may = author.is_some_and(|author| match &held.change {
            Change::Add { .. } => (up.is_none() || author.role.controls()) && depth <= DEPTH,
            Change::Limit { key, .. } => author.role.controls() || *key == author.key,
        });
        if may && author.is_some_and(|author| signed(&held.record, &author.sign)) {
            self.put(Held { up, depth, ..held.clone() });
        }
        false
    }

    fn put(&mut self, held: Held) {
        self.places.insert(held.id.clone(), self.held.len());
        self.held.push(held);
    }

    fn limits(&self) -> HashMap<&str, Vec<Limit<'_>>> {
        let mut limits: HashMap<&str, Vec<Limit>> = HashMap::new();
        for (at, held) in self.held.iter().enumerate() {
            if let Change::Limit { key, role, keeps } = &held.change {
                limits.entry(key).or_default().push(Limit { at, role: *role, keeps });
            }
        }
        for limits in limits.values_mut() {
            limits.sort_by_key(|limit| self.order(limit));
        }
        limits
    }

    fn order(&self, limit: &Limit) -> (usize, usize, &str) {
        (self.held[limit.at].depth, limit.keeps.len(), &self.held[limit.at].id)
    }

    fn hits<'a>(
        &'a self,
        limits: &'a HashMap<&str, Vec<Limit<'a>>>,
        at: usize,
    ) -> impl Iterator<Item = &'a Limit<'a>> + 'a {
        let (key, knows): (&str, &[String]) = match &self.held[at].change {
            Change::Add { member, knows } => (&member.key, knows),
            Change::Limit { .. } => ("", &[]),
        };
        limits.get(key).into_iter().flatten().filter(|limit| !knows.contains(&self.held[limit.at].id))
    }

    fn role(&self, limits: &HashMap<&str, Vec<Limit>>, at: usize) -> Option<Role> {
        let role = self.held[at].added().map(|member| member.role);
        self.hits(limits, at).fold(role, |role, limit| Some(role?.least(limit.role?)))
    }

    fn follow(&mut self) {
        let limits = self.limits();
        let mut stops: HashMap<usize, Option<HashSet<&str>>> = HashMap::new();
        let mut holds = Vec::with_capacity(self.held.len());
        for held in &self.held {
            let passes = |up: usize| {
                let keeps = stops.entry(up).or_insert_with(|| {
                    let cuts = self.hits(&limits, up).filter(|limit| limit.cuts());
                    cuts.map(|limit| limit.keeps.iter().map(String::as_str).collect::<HashSet<&str>>())
                        .reduce(|left, more| left.intersection(&more).copied().collect())
                });
                holds[up] && keeps.as_ref().is_none_or(|keeps| keeps.contains(held.id.as_str()))
            };
            let stands = !held.limits() && held.up.is_none_or(passes);
            holds.push(stands);
        }
        let mut members: BTreeMap<String, Member> = BTreeMap::new();
        let mut order: Vec<usize> = (0..self.held.len()).filter(|&at| holds[at]).collect();
        order.sort_by_key(|&at| (self.held[at].depth, &self.held[at].id));
        for at in order {
            let (Some(member), Some(role)) = (self.held[at].added(), self.role(&limits, at)) else { continue };
            let best = members.get(&member.key).map_or(role, |known| known.role.best(role));
            members.entry(member.key.clone()).or_insert_with(|| member.clone()).role = best;
        }
        (self.holds, self.members) = (holds, members);
    }

    fn mark(&self, stays: &mut [bool], at: usize) {
        let mut next = Some(at);
        while let Some(at) = next.filter(|&at| !stays[at]) {
            stays[at] = true;
            next = self.held[at].up;
        }
    }

    fn shrink(&mut self) {
        if self.held.len() <= small() {
            return;
        }
        let limits = self.limits();
        let mut stays = vec![false; self.held.len()];
        let mut lowest: HashMap<&str, Option<Role>> = HashMap::new();
        let mut lowers = |key, role: Option<Role>| {
            let known = lowest.get(key).copied();
            let least = known.map_or(role, |known| Some(known?.least(role?)));
            lowest.insert(key, least);
            known != Some(least)
        };
        let own = |at: &usize| self.held[*at].added().is_some_and(|member| member.key == self.me);
        let own = (0..self.held.len()).filter(own).min_by_key(|&at| (self.held[at].depth, &self.held[at].id));
        own.into_iter().for_each(|at| self.mark(&mut stays, at));
        for at in (0..self.held.len()).filter(|&at| self.holds[at]) {
            self.mark(&mut stays, at);
            let mut role = self.held[at].added().map(|member| member.role);
            let mut left: Option<HashSet<&str>> = None;
            for limit in self.hits(&limits, at) {
                let least = role.and_then(|role| Some(role.least(limit.role?)));
                let keeps = limit.keeps.iter().map(String::as_str);
                let now = match (&left, limit.cuts()) {
                    (_, false) => None,
                    (None, true) => Some(keeps.collect()),
                    (Some(left), true) => Some(keeps.filter(|id| left.contains(id)).collect::<HashSet<&str>>())
                        .filter(|now| now.len() < left.len()),
                };
                if least != role || now.is_some() {
                    self.mark(&mut stays, limit.at);
                    (role, left) = (least, now.or(left));
                }
            }
        }
        for (key, limits) in &limits {
            limits.iter().filter(|limit| stays[limit.at]).for_each(|limit| _ = lowers(*key, limit.role));
        }
        let mut others: BTreeMap<&str, BTreeMap<&str, Waiting>> = BTreeMap::new();
        for (key, limits) in &limits {
            for limit in limits {
                let mut under = "";
                let mut near = self.held[limit.at].up;
                while let Some(at) = near.filter(|&at| !self.holds[at]) {
                    (under, near) = (&self.held[at].id, self.held[at].up);
                }
                let near = near.map_or("", |at| &self.held[at].id);
                others.entry(near).or_default().entry(under).or_default().push_back((key, limit));
            }
        }
        for mut groups in others.into_values() {
            groups.values_mut().for_each(|limits| limits.make_contiguous().sort_by_key(|(_, limit)| self.order(limit)));
            let mut places = OTHERS;
            while places > 0 && !groups.is_empty() {
                groups.retain(|_, limits| {
                    while let Some((key, limit)) = limits.pop_front().filter(|_| places > 0) {
                        if lowers(key, limit.role) {
                            self.mark(&mut stays, limit.at);
                            places -= 1;
                            return true;
                        }
                    }
                    false
                });
            }
        }
        if stays.iter().all(|stays| *stays) {
            return;
        }
        let held = std::mem::take(&mut self.held);
        self.places = HashMap::new();
        for (held, _) in held.into_iter().zip(stays).filter(|(_, stays)| *stays) {
            let up = self.places.get(&held.by).copied();
            self.put(Held { up, ..held });
        }
        self.follow();
    }
}

#[cfg(not(test))]
fn small() -> usize {
    SMALL
}

#[cfg(test)]
fn small() -> usize {
    std::env::var("NUCLI_SMALL").ok().and_then(|small| small.parse().ok()).unwrap_or(SMALL)
}

fn seen<'a>(signer: &'a Signer, key: &str, met: &'a Met) -> Option<&'a String> {
    if key == signer.key { Some(&signer.sign) } else { met.get(key) }
}

fn chains(read: &HashMap<String, Held>, from: impl Fn(&Held) -> bool) -> Vec<Held> {
    let mut depths: HashMap<&str, usize> = HashMap::new();
    for held in read.values().filter(|held| from(held)) {
        let mut way = Vec::new();
        let mut next = Some(held);
        while let Some(held) = next.filter(|held| !depths.contains_key(held.id.as_str())) {
            way.push(held);
            next = read.get(&held.by);
        }
        let start = next.map_or(0, |held| depths[held.id.as_str()] + 1);
        for (step, held) in way.into_iter().rev().enumerate() {
            depths.insert(&held.id, start + step);
        }
    }
    let mut chains: Vec<(usize, &str)> = depths.into_iter().map(|(id, depth)| (depth, id)).collect();
    chains.sort();
    chains.into_iter().map(|(_, id)| read[id].clone()).collect()
}

pub fn alone(network: Option<&Network>) -> bool {
    network.is_none_or(|network| network.members().count() <= 1)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Visit {
    Stranger,
    Same,
    Changed,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct News {
    pub own: Option<String>,
    pub lines: Vec<String>,
    pub again: Vec<String>,
    pub added: Vec<String>,
}

impl Network {
    fn way(&self, from: usize) -> impl Iterator<Item = (usize, &Member)> {
        std::iter::successors(Some(from), |&at| self.held[at].up).filter_map(|at| Some((at, self.held[at].added()?)))
    }

    fn signer(&self, limit: usize, own: &Signer, met: &Met) -> Option<usize> {
        let up = self.held[limit].up?;
        let shown = |at: usize, member: &Member| {
            self.held[at].up.is_none() || seen(own, &member.key, met).is_none_or(|sign| *sign == member.sign)
        };
        self.way(up).find(|(at, member)| shown(*at, member)).map(|(at, _)| at)
    }

    fn signers(&self, own: &Signer, met: &Met, signs: impl Fn(&str, Option<Role>) -> bool) -> Vec<usize> {
        let limits = self.held.iter().enumerate().filter(|(_, held)| match &held.change {
            Change::Limit { key, role, .. } => signs(key, *role),
            Change::Add { .. } => false,
        });
        limits.filter_map(|(at, _)| self.signer(at, own, met)).collect()
    }

    fn key_at(&self, at: usize) -> &str {
        self.held[at].added().map_or("", |member| member.key.as_str())
    }

    fn title(&self, at: usize, old: &Network, own: &Signer, met: &Met) -> String {
        let shown = |up: &Member| match seen(own, &up.key, met) {
            Some(sign) => *sign == up.sign,
            None => old.member(&up.key).is_some_and(|member| member.sign == up.sign),
        };
        let mut way = self.way(at).map(|(_, up)| shown(up).then(|| old.member(&up.key).unwrap_or(up)));
        let named = |member: &&Member| !member.name.trim().is_empty();
        match way.next().flatten().filter(named) {
            Some(member) => member.name.clone(),
            None => way.flatten().find(named).map_or_else(
                || "A device that is not known here".into(),
                |member| format!("A device that {} had added", member.name),
            ),
        }
    }

    pub fn removed_by(&self, key: &str, own: &Signer, met: &Met) -> bool {
        let signers = self.signers(own, met, |limited, role| limited == key && role.is_none());
        signers.into_iter().any(|at| self.key_at(at) == own.key)
    }

    fn loose(&self, signer: &Signer, met: &Met) -> Vec<usize> {
        let own = self.authors(signer, true);
        if own.is_empty() {
            return Vec::new();
        }
        let limits = self.limits();
        let own_way: HashSet<usize> = own.into_iter().flat_map(|at| self.way(at).map(|(at, _)| at)).collect();
        let gives = |at: usize| self.role(&limits, at).is_some_and(Role::controls);
        let counts = |at: usize| self.role(&limits, at).is_some() && !own_way.contains(&at);
        let open = |lets: &[bool], at: usize, id: &String| match self.places.get(id) {
            None => true,
            Some(&kept) if self.held[kept].up == Some(at) => self.held[kept].added().is_some_and(|member| {
                let false_key = seen(signer, &member.key, met).is_some_and(|sign| *sign != member.sign);
                let lets_in = gives(kept) || false_key && counts(kept) || member.role.controls() && lets[kept];
                lets_in && self.known_role(signer, member, met).is_none()
            }),
            Some(_) => false,
        };
        let mut lets = vec![false; self.held.len()];
        for at in (0..self.held.len()).rev() {
            let mut cuts: Vec<&Limit> = self.hits(&limits, at).filter(|limit| limit.cuts()).collect();
            let Some(least) = cuts.pop() else { continue };
            let mut kept = least.keeps.iter().filter(|id| cuts.iter().all(|limit| limit.keeps.contains(id)));
            lets[at] = kept.any(|id| open(&lets, at, id));
        }
        let controlled = |at: &usize| {
            let member = self.held[*at].added().filter(|member| self.holds[*at] && member.role.controls());
            member.is_some_and(|member| !self.member(&member.key).is_some_and(|now| now.role.controls()))
        };
        let mut loose: Vec<usize> = (0..self.held.len()).filter(controlled).filter(|at| lets[*at]).collect();
        loose.sort_by_key(|&at| (self.held[at].depth, &self.held[at].id));
        loose
    }

    pub fn doubts(&self, signer: &Signer, met: &Met) -> BTreeMap<String, String> {
        let loose = self.loose(signer, met).into_iter().rev();
        loose.map(|at| (self.key_at(at).to_string(), self.title(at, self, signer, met))).collect()
    }

    pub fn close_off(&mut self, signer: &Signer, met: &Met) -> bool {
        for _ in 0..FULL {
            let loose = self.loose(signer, met);
            let closed = loose.iter().rev().find_map(|&at| {
                let (mut next, key) = (self.clone(), self.key_at(at));
                next.limit(signer, key, self.member(key).map(|member| member.role), met);
                (next.author(signer, true).is_some() && next.stamp() != self.stamp()).then_some(next)
            });
            let Some(closed) = closed else { return loose.is_empty() };
            *self = closed;
        }
        false
    }

    pub fn news(&self, old: &Network, own: &Signer, target: Option<&str>, met: &Met) -> News {
        let me = own.key.as_str();
        let mut news = News::default();
        let mut never: HashSet<&str> = HashSet::new();
        for Member { key, name, .. } in old.members().filter(|member| self.member(&member.key).is_none()) {
            let mut way: Vec<&Member> = Vec::new();
            for (at, held) in old.held.iter().enumerate().filter(|(at, _)| old.holds[*at]) {
                if held.added().is_some_and(|member| member.key == *key) {
                    way.extend(old.way(at).skip(1).map(|(_, member)| member));
                }
            }
            let shown = if key == me { "This computer" } else { name.as_str() };
            let mut signers = self.signers(own, met, |limited, role| limited == key && role.is_none());
            if target.is_some_and(|target| target != key) {
                signers.retain(|at| self.key_at(*at) != me);
            }
            let line = match signers.first().map(|at| (self.key_at(*at), self.title(*at, old, own, met))) {
                Some((by, _)) if by == me => String::new(),
                Some((by, _)) if by == key => format!("{shown} left the network."),
                Some((_, by)) if key == me => format!("{by} removed this computer from the network."),
                Some((_, by)) => format!("{by} removed {shown} from the network."),
                None => match way.iter().find(|up| self.member(&up.key).is_none()).or(way.first()) {
                    Some(up) if self.member(&up.key).is_some() => {
                        format!("{shown} is out: {} had added it and does not control the network any more.", up.name)
                    }
                    Some(up) => format!("{shown} is out with {}, which had added it.", up.name),
                    None => format!("{shown} is out of the network."),
                },
            };
            match key == me {
                true => news.own = Some(line),
                false => news.lines.extend((!line.is_empty()).then_some(line)),
            }
            if !signers.is_empty() {
                never.insert(key);
            }
            if key == me {
                let on_way = |key: &str| way.iter().any(|up| up.key == key);
                let takes = |role: Option<Role>| !role.is_some_and(Role::controls);
                for at in self.signers(own, met, |key, role| key == me && role.is_none() || on_way(key) && takes(role))
                {
                    never.extend(self.way(at).map(|(_, member)| member.key.as_str()));
                }
            }
        }
        let out = self.member(me).is_none();
        let gone = old.members().filter(|member| member.key != me && (out || self.member(&member.key).is_none()));
        news.again = gone.filter(|member| !never.contains(member.key.as_str())).map(|gone| gone.key.clone()).collect();
        for member in self.members().filter(|member| !out && old.member(&member.key).is_none()) {
            let entry = |at: &usize| self.holds[*at] && self.key_at(*at) == member.key;
            let near = (0..self.held.len()).filter(entry).min_by_key(|&at| (self.held[at].depth, &self.held[at].id));
            let mine = |up: &usize| self.held[*up].added().is_some_and(|up| up.key == me && up.sign == own.sign);
            if let Some(up) = near.and_then(|at| self.held[at].up).filter(|up| !mine(up)) {
                news.added.push(format!("{} added {} to the network.", self.title(up, old, own, met), member.name));
            }
        }
        news
    }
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
                name: one_line(&member.name),
                os: member.os.clone(),
                ..Device::default()
            };
            devices.push(device);
            devices.len() - 1
        });
        let device = &mut devices[at];
        (device.member, device.access) = (true, access);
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
    use super::super::protocol::{Hello, Message};
    use super::super::roster::Roster;
    use super::*;

    thread_local! {
        static SEEDS: std::cell::RefCell<HashMap<String, wire::Key>> = std::cell::RefCell::default();
    }

    fn signer() -> Signer {
        let identity = Identity::generate();
        let signer = Signer::new(&identity);
        SEEDS.with(|seeds| seeds.borrow_mut().insert(signer.key.clone(), identity.secret));
        signer
    }

    fn member(signer: &Signer, name: &str, role: Role) -> Member {
        Member { key: signer.key.clone(), sign: signer.sign.clone(), name: name.into(), os: "macos".into(), role }
    }

    fn card(signer: &Signer) -> (String, String) {
        (signer.key.clone(), signer.sign.clone())
    }

    fn names(network: &Network) -> Vec<String> {
        let mut names: Vec<String> = network.members().map(|member| member.name.clone()).collect();
        names.sort();
        names
    }

    fn role(network: &Network, signer: &Signer) -> Option<Role> {
        network.member(&signer.key).map(|member| member.role)
    }

    fn copy(network: &Network) -> Network {
        Network::restore(network.gossip(), &network.me)
    }

    fn home() -> ([Signer; 4], Met, Network) {
        let all = [signer(), signer(), signer(), signer()];
        let mut home = Network::found(&all[0], "macbook", "macos");
        for (signer, name) in all.iter().zip(["macbook", "studio", "laptop", "server"]).skip(1) {
            assert!(home.add(&all[0], member(signer, name, Role::Both)));
        }
        let met = all.iter().map(card).collect();
        (all, met, home)
    }

    #[test]
    fn a_change_that_puts_others_out_names_them_first() {
        let ([macbook, _, laptop, server], met, mut home) = home();
        for name in ["tablet", "phone"] {
            assert!(home.add(&laptop, member(&signer(), name, Role::Watcher)));
        }
        let mut roster = Roster::new(macbook, "macos");
        (roster.network, roster.met) = (Some(home), met);
        let text = "phone and tablet go out of the network too, because laptop had added them. You can add them again.";
        for role in [None, Some(Role::Watcher)] {
            assert_eq!(roster.takes_along(&laptop.key, role).as_deref(), Some(text));
        }
        assert_eq!(roster.takes_along(&laptop.key, Some(Role::Controller)), None);
        assert_eq!(roster.takes_along(&server.key, Some(Role::Watcher)), None);
        assert_eq!(roster.takes_along(&server.key, None), None);
        let before = names(roster.network.as_ref().unwrap()).len();
        roster.set_role(&laptop.key, Role::Watcher).unwrap();
        assert_eq!(names(roster.network.as_ref().unwrap()).len(), before - 2);
    }

    #[test]
    fn everyone_learns_of_a_member_from_anyone() {
        let ([macbook, studio, ..], _, mut first) = home();
        let phone = signer();
        let mut second = copy(&first);
        assert!(first.add(&studio, member(&phone, "phone", Role::Controller)));
        assert!(second.member(&phone.key).is_none() && second.merge(first.gossip().records));
        assert_eq!(names(&second), ["laptop", "macbook", "phone", "server", "studio"]);
        assert!(!second.merge(first.gossip().records));
        let mut turned = first.gossip();
        turned.records.reverse();
        assert_eq!(Network::restore(turned, "").members, first.members);
        assert_eq!(role(&second, &macbook), Some(Role::Both));
    }

    #[test]
    fn only_a_member_that_controls_changes_others() {
        let ([macbook, studio, laptop, server], met, mut home) = home();
        let stranger = signer();
        assert!(home.set_role(&macbook, &server.key, Role::Controlled, &met));
        assert!(!home.add(&server, member(&stranger, "stranger", Role::Both)));
        assert!(!home.add(&stranger, member(&stranger, "stranger", Role::Both)));
        assert!(!home.remove(&server, &macbook.key, &met) && !home.remove(&stranger, &macbook.key, &met));
        assert!(!home.set_role(&server, &server.key, Role::Both, &met));
        assert!(home.set_role(&server, &server.key, Role::Nothing, &met));
        assert!(home.set_role(&studio, &server.key, Role::Watcher, &met));
        assert!(home.set_role(&laptop, &server.key, Role::Both, &met));
        assert!(home.add(&server, member(&stranger, "stranger", Role::Watcher)));
        assert!(home.remove(&stranger, &stranger.key, &met));
        assert_eq!(names(&home), ["laptop", "macbook", "server", "studio"]);
    }

    #[test]
    fn nobody_takes_what_a_member_without_control_signs() {
        let ([macbook, studio, laptop, _], met, mut home) = home();
        assert!(home.set_role(&macbook, &laptop.key, Role::Watcher, &met));
        assert!(home.add(&studio, member(&signer(), "phone", Role::Watcher)));
        let watcher = signer();
        assert!(home.add(&macbook, member(&watcher, "watcher", Role::Watcher)));
        let by = home.held[home.author(&watcher, false).unwrap()].id.clone();
        let add = Change::Add { member: member(&signer(), "new", Role::Both), knows: Vec::new() };
        let limit = |key: &str| Change::Limit { key: key.into(), role: None, keeps: Vec::new() };
        for change in [add, limit(&studio.key)] {
            assert!(!home.merge(vec![watcher.record(&by, change)]));
        }
        assert!(home.merge(vec![watcher.record(&by, limit(&watcher.key))]) && home.member(&watcher.key).is_none());
    }

    #[test]
    fn a_role_goes_up_and_down_and_lowering_counts_over_what_it_did_not_know() {
        let ([macbook, studio, laptop, _], met, mut home) = home();
        for role in [Role::Watcher, Role::Both, Role::Controlled, Role::Controller, Role::Nothing, Role::Both] {
            assert!(home.set_role(&macbook, &laptop.key, role, &met), "{role:?}");
        }
        assert!(home.set_role(&macbook, &laptop.key, Role::Controlled, &met));
        let mut away = copy(&home);
        assert!(home.set_role(&macbook, &laptop.key, Role::Watcher, &met));
        assert!(away.set_role(&studio, &laptop.key, Role::Both, &met));
        away.merge(home.gossip().records);
        home.merge(away.gossip().records);
        assert_eq!((role(&home, &laptop), role(&away, &laptop)), (Some(Role::Watcher), Some(Role::Watcher)));
        assert!(home.set_role(&studio, &laptop.key, Role::Both, &met));
    }

    #[test]
    fn what_a_removed_device_added_goes_too_unless_the_remover_has_met_it() {
        let ([macbook, studio, laptop, server], met, mut home) = home();
        let (phone, tablet, late) = (signer(), signer(), signer());
        assert!(home.add(&laptop, member(&phone, "phone", Role::Controller)));
        assert!(home.add(&laptop, member(&tablet, "tablet", Role::Watcher)));
        assert!(home.add(&phone, member(&late, "late", Role::Watcher)));
        let before = home.clone();
        let mut away = copy(&home);
        let met: Met = met.into_iter().chain([card(&phone)]).collect();
        assert!(home.remove(&macbook, &laptop.key, &met));
        assert_eq!(names(&home), ["late", "macbook", "phone", "server", "studio"]);
        let news = home.news(&before, &macbook, None, &met);
        assert_eq!(news.lines, ["tablet is out with laptop, which had added it."]);
        assert!(news.again.len() == 1 && news.again[0] == tablet.key);

        let secret = signer();
        assert!(away.add(&laptop, member(&secret, "secret", Role::Both)));
        assert!(away.remove(&secret, &studio.key, &met));
        away.merge(home.gossip().records);
        home.merge(away.gossip().records);
        assert_eq!(
            (names(&home), names(&away)),
            (names(&away), ["late", "macbook", "phone", "server"].map(String::from).into())
        );
        assert!(role(&home, &server).is_some() && home.add(&macbook, member(&studio, "studio", Role::Both)));
        assert!(home.add(&macbook, member(&laptop, "laptop", Role::Watcher)));
        assert!(home.member(&secret.key).is_none() && role(&home, &laptop) == Some(Role::Watcher));
        assert!(home.remove(&studio, &laptop.key, &met) && home.member(&laptop.key).is_none());
    }

    #[test]
    fn a_removal_counts_also_when_its_author_is_out() {
        let ([macbook, studio, laptop, _], met, mut home) = home();
        let mut away = copy(&home);
        assert!(home.remove(&macbook, &laptop.key, &met));
        assert!(away.remove(&laptop, &macbook.key, &met) && away.remove(&studio, &studio.key, &met));
        for _ in 0..2 {
            away.merge(home.gossip().records);
            home.merge(away.gossip().records);
        }
        assert!(home.members == away.members && home.member(&laptop.key).is_none());
    }

    #[test]
    fn a_network_has_one_first_record() {
        let (macbook, other) = (signer(), signer());
        let home = Network::found(&macbook, "macbook", "macos");
        let entry = |role| Change::Add { member: member(&macbook, "macbook", role), knows: Vec::new() };
        for record in [macbook.record("", entry(Role::Both)), other.record("", entry(Role::Both))] {
            let mut new = Network { id: home.id.clone(), ..Default::default() };
            assert!(!new.merge(vec![record]) && new.members.is_empty());
        }
        let mut turned = home.gossip();
        turned.records[0].sign = other.record("", entry(Role::Both)).sign;
        assert!(Network::restore(turned, "").members.is_empty() && names(&copy(&home)) == ["macbook"]);
    }

    #[test]
    fn a_visitor_that_is_out_hands_over_what_takes_rights_away() {
        let ([macbook, studio, laptop, server], met, mut home) = home();
        let (phone, friend) = (signer(), signer());
        let mut there = copy(&home);
        assert!(home.add(&laptop, member(&phone, "phone", Role::Both)));
        assert!(home.remove(&phone, &laptop.key, &met));
        assert!(home.add(&macbook, member(&friend, "friend", Role::Watcher)));
        assert_eq!(there.visit(&friend.key, Vec::new()), Visit::Stranger);
        assert_eq!(there.visit(&signer().key, home.gossip().records), Visit::Stranger);
        assert_eq!(there.visit(&friend.key, home.gossip().records), Visit::Changed);
        assert!(there.members == home.members && there.member(&laptop.key).is_none());

        let mut mine = copy(&home);
        assert!(there.remove(&server, &macbook.key, &met) && mine.remove(&macbook, &studio.key, &met));
        assert!(mine.add(&macbook, member(&signer(), "new", Role::Both)));
        assert_eq!(there.visit(&macbook.key, mine.gossip().records), Visit::Changed);
        assert!(there.member(&studio.key).is_none() && !names(&there).contains(&"new".into()));
        assert_eq!(there.visit(&macbook.key, mine.gossip().records), Visit::Same);
        assert!(mine.remove(&macbook, &friend.key, &met));
        assert_eq!(there.visit(&macbook.key, mine.gossip().records), Visit::Changed);
        assert!(there.member(&friend.key).is_none() && there.member(&macbook.key).is_none());
    }

    #[test]
    fn a_name_goes_with_the_key_a_device_showed_itself() {
        let ([macbook, studio, laptop, server], met, mut home) = home();
        let old = home.clone();
        let by = home.held[home.author(&laptop, true).unwrap()].id.clone();
        let entry = Member { sign: laptop.sign.clone(), ..member(&studio, "studio", Role::Both) };
        let record = laptop.record(&by, Change::Add { member: entry, knows: Vec::new() });
        let id = Held::read(record.clone()).unwrap().id;
        assert!(home.merge(vec![record]));
        let change = Change::Limit { key: server.key.clone(), role: None, keeps: Vec::new() };
        assert!(home.merge(vec![laptop.record(&id, change)]));
        assert_eq!(home.news(&old, &macbook, None, &met).lines, ["laptop removed server from the network."]);
        assert!(home.member(&server.key).is_none() && home.known_as(&server.key) == Some("server"));
        assert!(home.remove(&macbook, &laptop.key, &met));
        assert!(!home.holds[home.places[&id]] && role(&home, &studio) == Some(Role::Both));
    }

    #[test]
    fn a_removal_keeps_nothing_behind_a_device_that_others_limited() {
        for role in [None, Some(Role::Watcher)] {
            let ([macbook, studio, laptop, _], mut met, mut home) = home();
            let (tablet, server) = (signer(), signer());
            assert!(home.add(&laptop, member(&tablet, "tablet", Role::Both)));
            met.extend([card(&tablet)]);
            let mut away = copy(&home);
            assert!(away.add(&tablet, member(&server, "server", Role::Both)));
            let knows = met.clone().into_iter().chain([card(&server)]).collect();
            away.limit(&laptop, &tablet.key, role, &knows);
            let limits = away.gossip().records.into_iter().filter(|record| !record.body.contains("server"));
            home.merge(limits.collect());
            assert_eq!(home.member(&tablet.key).map(|member| member.role), role);
            assert!(away.member(&server.key).is_some() && home.member(&server.key).is_none());
            assert!(home.remove(&macbook, &laptop.key, &met));
            home.merge(away.gossip().records);
            assert!(home.member(&server.key).is_none() && home.member(&studio.key).is_some());
            assert_eq!(home.member(&tablet.key).map(|member| member.role), role);
        }
    }

    #[test]
    fn a_role_goes_up_only_with_the_key_a_device_showed_itself() {
        let ([macbook, _, laptop, _], mut met, mut home) = home();
        let phone = signer();
        assert!(home.add(&laptop, Member { sign: laptop.sign.clone(), ..member(&phone, "phone", Role::Watcher) }));
        assert!(!home.allows(&macbook, &phone.key, Role::Controller, &met));
        assert!(!home.set_role(&macbook, &phone.key, Role::Controller, &met));
        met.extend([card(&phone)]);
        assert!(home.allows(&macbook, &phone.key, Role::Controller, &met));
        assert!(home.set_role(&macbook, &phone.key, Role::Controller, &met));
        assert!(home.author(&phone, true).is_some() && home.remove(&macbook, &laptop.key, &met));
        assert!(home.member(&phone.key).is_some_and(|member| member.sign == phone.sign));
    }

    #[test]
    fn a_long_list_shrinks_when_its_author_is_out() {
        let ([macbook, _, laptop, server], met, mut home) = home();
        let mut away = copy(&home);
        let by = away.held[away.author(&laptop, true).unwrap()].id.clone();
        let limit = |key: String| laptop.record(&by, Change::Limit { key, role: None, keeps: vec![by.clone()] });
        away.merge((0..600).map(|_| limit(signer().key)).collect());
        assert!(away.held.len() <= 4 + OTHERS);
        assert!(away.merge((0..600).map(|_| limit(server.key.clone())).collect()) && away.held.len() <= 6 + OTHERS);
        while away.holds.iter().filter(|holds| **holds).count() < FULL {
            assert!(away.add(&laptop, member(&signer(), "more", Role::Both)));
        }
        assert!(!away.add(&laptop, member(&signer(), "more", Role::Both)));
        assert!(home.remove(&macbook, &laptop.key, &met) && away.merge(home.gossip().records));
        assert!(names(&away) == ["macbook", "studio"] && away.held.len() < 30);
        assert!(away.add(&macbook, member(&server, "server", Role::Both)));
    }

    #[test]
    fn a_full_list_still_takes_a_removal() {
        let ([macbook, studio, _, server], met, home) = home();
        let (mut full, mut other) = (copy(&home), home);
        while full.holds.iter().filter(|holds| **holds).count() < FULL {
            assert!(full.add(&studio, member(&signer(), "more", Role::Watcher)));
        }
        assert!(other.remove(&macbook, &server.key, &met));
        for _ in 0..20 {
            assert!(other.add(&macbook, member(&signer(), "new", Role::Watcher)));
        }
        assert!(full.merge(other.gossip().records) && full.member(&server.key).is_none());
        assert_eq!(full.members().count(), FULL - 1);
    }

    #[test]
    fn every_author_has_its_own_places_in_a_long_list() {
        let ([studio, macbook, server, laptop], met, _) = home();
        let phone = signer();
        let mut home = Network::found(&studio, "studio", "macos");
        assert!(home.add(&studio, member(&macbook, "macbook", Role::Both)));
        assert!(home.add(&studio, member(&server, "server", Role::Both)));
        assert!(home.add(&macbook, member(&laptop, "laptop", Role::Both)));
        assert!(home.add(&macbook, member(&phone, "phone", Role::Both)));
        let mut away = copy(&home);
        assert!(away.add(&server, member(&laptop, "laptop", Role::Both)));
        let by = home.held[home.author(&laptop, true).unwrap()].id.clone();
        let limit = |key: &str| laptop.record(&by, Change::Limit { key: key.into(), role: None, keeps: Vec::new() });
        assert!(home.remove(&phone, &laptop.key, &met));
        let made_up = (0..300).map(|_| limit(&signer().key));
        home.merge(made_up.chain([limit(&macbook.key)]).collect());
        assert!(home.held.len() < 60 && names(&home) == ["server", "studio"]);
        home.merge(away.gossip().records);
        assert_eq!(names(&home), ["server", "studio"]);
    }

    #[test]
    fn a_list_fits_into_one_message_whatever_its_members_sign() {
        let ([macbook, studio, laptop, _], met, home) = home();
        let mut away = copy(&home);
        let own = |list: &Network, signer: &Signer| list.held[list.author(signer, true).unwrap()].id.clone();
        let others: Vec<Signer> = (0..240).map(|_| signer()).collect();
        let by = own(&away, &laptop);
        let add = |other: &Signer| Change::Add { member: member(other, "other", Role::Both), knows: Vec::new() };
        assert!(away.merge(others.iter().map(|other| laptop.record(&by, add(other))).collect()));
        let mut last = signer();
        assert!(away.add(&laptop, member(&last, "last", Role::Both)));
        for _ in 0..10 {
            let next = signer();
            assert!(away.add(&last, member(&next, "last", Role::Both)));
            last = next;
        }
        let by = own(&away, &last);
        let ids: Vec<String> = (0..KEEPS).map(|_| signer().key).collect();
        let limits = |other: &Signer| {
            let keeps = (0..KEEPS).map(|out| ids.iter().filter(|id| **id != ids[out]).cloned().collect());
            let change = |keeps| Change::Limit { key: other.key.clone(), role: Some(Role::Watcher), keeps };
            keeps.map(|keeps| last.record(&by, change(keeps))).collect::<Vec<Record>>()
        };
        away.merge(others.iter().flat_map(limits).collect());
        let message = |list: &Network| super::super::protocol::message(&Message::Network(list.gossip())).len();
        assert!(message(&away) < wire::MAX_MESSAGE * 3 / 4, "{}", message(&away));
        let mut home = home;
        assert!(home.remove(&macbook, &laptop.key, &met) && away.merge(home.gossip().records));
        assert!(away.member(&laptop.key).is_none() && away.member(&studio.key).is_some());
        assert!(message(&away) < 65536);
    }

    #[test]
    fn a_new_member_stands_near_the_first_one() {
        let (macbook, met) = (signer(), Met::new());
        let mut home = Network::found(&macbook, "macbook", "macos");
        let mut last = macbook;
        for at in 0..DEPTH {
            let next = signer();
            assert!(home.add(&last, member(&next, "next", Role::Both)), "{at}");
            last = next;
        }
        assert!(!home.add(&last, member(&signer(), "next", Role::Both)));
        assert!(home.remove(&last, &last.key, &met));
    }

    #[test]
    fn devices_follow_the_members_and_their_roles() {
        let ([macbook, studio, laptop, server], met, mut home) = home();
        assert!(home.set_role(&macbook, &studio.key, Role::Watcher, &met));
        assert!(home.set_role(&macbook, &server.key, Role::Controlled, &met));
        let mut list = vec![Device { key: laptop.key.clone(), name: "mine".into(), ..Default::default() }];
        assert!(settle(Some(&home), &macbook.key, true, &mut list).is_empty());
        let access =
            |list: &[Device], signer: &Signer| list.iter().find(|one| one.key == signer.key).map(|one| one.access);
        assert_eq!(access(&list, &studio), Some(Access::View));
        assert_eq!((access(&list, &laptop), access(&list, &server)), (Some(Access::Control), Some(Access::None)));
        assert!(
            settle(Some(&home), &macbook.key, false, &mut list).is_empty()
                && access(&list, &laptop) == Some(Access::None)
        );
        assert!(home.remove(&macbook, &laptop.key, &met));
        let gone = settle(Some(&home), &macbook.key, true, &mut list);
        assert!(gone.len() == 1 && gone[0].name == "mine" && list.len() == 2);
        assert_eq!(settle(None, &macbook.key, true, &mut list).len(), 2);
    }

    #[test]
    fn the_last_that_controls_stays_and_only_a_computer_itself_opens_it() {
        let ([macbook, studio, laptop, server], met, mut home) = home();
        assert!(home.set_role(&macbook, &server.key, Role::Controller, &met));
        assert!(
            !home.allows(&studio, &server.key, Role::Both, &met) && home.allows(&server, &server.key, Role::Both, &met)
        );
        assert!(
            home.allows(&studio, &server.key, Role::Watcher, &met)
                && home.allows(&studio, &laptop.key, Role::Controlled, &met)
        );
        for other in [&studio, &laptop, &server] {
            assert!(home.set_role(&macbook, &other.key, Role::Watcher, &met));
        }
        assert!(home.last_controller(&macbook.key) && !home.allows(&macbook, &macbook.key, Role::Watcher, &met));
        assert!(
            !home.allows(&studio, &laptop.key, Role::Nothing, &met)
                && home.allows(&studio, &studio.key, Role::Nothing, &met)
        );
    }

    #[test]
    fn members_tell_each_other_where_they_are() {
        let ([macbook, studio, ..], _, home) = home();
        let mut list = Vec::new();
        settle(Some(&home), &macbook.key, true, &mut list);
        let reach = |signer: &Signer, address: &str| Reach { key: signer.key.clone(), addresses: vec![address.into()] };
        assert!(learn(
            &mut list,
            &macbook.key,
            vec![reach(&studio, "10.0.0.2:48000"), reach(&macbook, "10.0.0.1:48000")]
        ));
        assert!(!learn(
            &mut list,
            &macbook.key,
            vec![reach(&studio, "10.0.0.2:48000"), reach(&signer(), "10.0.0.9:1")]
        ));
        let studio = list.iter().find(|device| device.key == studio.key).unwrap();
        assert_eq!(studio.addresses, ["10.0.0.2:48000"]);
    }

    struct Dice(u64);

    impl Dice {
        fn below(&mut self, of: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % of.max(1) as u64) as usize
        }

        fn chance(&mut self, percent: usize) -> bool {
            self.below(100) < percent
        }

        fn shuffle<T>(&mut self, list: &mut [T]) {
            (1..list.len()).for_each(|at| list.swap(at, self.below(at + 1)));
        }
    }

    fn list(roster: &Roster) -> &Network {
        roster.network.as_ref().or(roster.left.as_ref()).unwrap()
    }

    fn hello(roster: &Roster) -> Hello {
        let mut hello = Hello { os: roster.os.clone(), ..Default::default() };
        roster.describe(&mut hello);
        hello
    }

    fn meet(all: &mut [Roster], one: usize, other: usize) -> bool {
        meet_until(all, one, other, usize::MAX)
    }

    fn meet_until(all: &mut [Roster], one: usize, other: usize, heard: usize) -> bool {
        let dials = |from: &Roster, to: &Roster| from.dials().any(|device| device.key == to.signer.key);
        let hears = |here: &Roster, from: &Roster| {
            let known = here.trusted().iter().any(|key| wire::encode_key(key) == from.signer.key);
            known || hello(here).shares_network(&hello(from))
        };
        let (left, right) = (&all[one], &all[other]);
        if !(dials(left, right) && hears(right, left) || dials(right, left) && hears(left, right)) {
            return false;
        }
        let mut words = VecDeque::new();
        for (here, there) in [(one, other), (other, one)] {
            let (key, words_of) = (all[there].signer.key.clone(), hello(&all[there]));
            words.extend(all[here].arrive(&key, &words_of, None).into_iter().map(|gossip| (here, there, gossip)));
        }
        tell(all, words, heard);
        for (here, there) in [(one, other), (other, one)] {
            let key = all[there].signer.key.clone();
            all[here].parted(&key);
        }
        true
    }

    fn tell(all: &mut [Roster], mut words: VecDeque<(usize, usize, Gossip)>, heard: usize) {
        for _ in 0..heard {
            let Some((from, to, gossip)) = words.pop_front() else { return };
            let key = all[from].signer.key.clone();
            words.extend(all[to].hear(&key, gossip).answer.map(|gossip| (to, from, gossip)));
        }
    }

    fn join(all: &mut [Roster], host: usize, guest: usize, role: Role) {
        let note = invite(all, host, guest, role);
        assert!(note.is_none(), "{note:?}");
    }

    fn invite(all: &mut [Roster], host: usize, guest: usize, role: Role) -> Option<String> {
        for (here, there) in [(host, guest), (guest, host)] {
            let (key, sign) = card(&all[there].signer);
            all[here].met.insert(key.clone(), sign.clone());
            all[here].devices.retain(|device| device.key != key);
            let device = Device { key, sign, name: there.to_string(), access: Access::None, ..Default::default() };
            all[here].devices.push(device);
        }
        let (key, by) = (all[guest].signer.key.clone(), all[host].signer.key.clone());
        all[host].invite(&key, role, &host.to_string());
        all[guest].joining = Some(by.clone());
        let words = all[host].gossip().unwrap();
        let turn = all[guest].hear(&by, words);
        let note = (!turn.joined).then(|| turn.note.unwrap_or_default());
        tell(all, turn.answer.map(|gossip| (guest, host, gossip)).into_iter().collect(), usize::MAX);
        note
    }

    fn forge(dice: &mut Dice, plan: &mut Network, own: &[Signer], cards: &[(String, String)]) -> Record {
        let signs = |held: &Held| own.iter().find(|own| held.added().is_some_and(|member| member.sign == own.sign));
        let adds: Vec<(&Signer, &Held)> = plan.held.iter().filter_map(|held| Some((signs(held)?, held))).collect();
        let (signer, by) = adds[dice.below(adds.len())];
        let part = [10, 50, 100][dice.below(3)];
        let ids = plan.held.iter().map(|held| held.id.clone());
        let names: Vec<String> = ids.filter(|_| dice.chance(part)).take(KEEPS).collect();
        let role = [Role::Both, Role::Both, Role::Controller, Role::Watcher][dice.below(4)];
        let key = cards[dice.below(cards.len())].0.clone();
        let sign = cards[dice.below(cards.len())].1.clone();
        let entry = Member { key: key.clone(), sign, name: "x".into(), os: "macos".into(), role };
        let record = signer.record(
            &by.id,
            match dice.chance(50) {
                true => Change::Add { member: entry, knows: names },
                false => Change::Limit { key, role: dice.chance(33).then_some(Role::Watcher), keeps: names },
            },
        );
        *plan = plan.gather(&Held::read(record.clone()).into_iter().collect::<Vec<_>>());
        record
    }

    fn departs(dice: &mut Dice, plan: &mut Network, all: &mut [Roster], own: &[Signer], other: &str) {
        for here in all.iter().filter(|here| here.network.is_some()) {
            if own.iter().any(|own| list(here).member(&own.key).is_some()) {
                *plan = plan.gather(&list(here).held);
            }
        }
        let (thief, first) = (&own[0], own_add(plan, &own[0].key));
        let mut hidden = first.clone();
        for (key, sign) in [(other, &thief.sign), (&own[1].key, &own[1].sign)] {
            let (name, os) = ("x".into(), "macos".into());
            let member = Member { key: key.into(), sign: sign.clone(), name, os, role: Role::Both };
            let held = Held::read(thief.record(&hidden, Change::Add { member, knows: Vec::new() })).unwrap();
            hidden = held.id.clone();
            *plan = plan.gather(&[held]);
        }
        let mut records = Vec::new();
        for key in [other, &thief.key] {
            let of_key = |up: usize| plan.held[up].added().is_some_and(|member| member.key == key);
            let below = plan.held.iter().filter(|held| held.up.is_some_and(of_key) && !held.limits());
            let keeps = below.map(|held| held.id.clone()).filter(|_| dice.chance(95)).take(KEEPS).collect();
            records.push(thief.record(&first, Change::Limit { key: key.into(), role: None, keeps }));
        }
        *plan = plan.gather(&records.iter().cloned().filter_map(Held::read).collect::<Vec<_>>());
        let shown = plan.held.iter().filter(|held| held.id != hidden && dice.chance(95));
        records.extend(shown.map(|held| held.record.clone()));
        all[dice.below(4)].hear(&thief.key, Gossip { id: plan.id.clone(), records, ..Default::default() });
    }

    fn visited(dice: &mut Dice, plan: &mut Network, here: &mut Roster, own: &[Signer], cards: &[(String, String)]) {
        for signer in own.iter().filter(|_| here.network.is_some()) {
            if here.network.as_ref().unwrap().member(&signer.key).is_some() {
                *plan = plan.gather(&list(here).held);
            }
        }
        let mut records: Vec<Record> = (0..1 + dice.below(4)).map(|_| forge(dice, plan, own, cards)).collect();
        let part = dice.below(100);
        records.extend(plan.held.iter().filter(|_| dice.chance(part)).map(|held| held.record.clone()));
        dice.shuffle(&mut records);
        let inside: Vec<&Signer> = own.iter().filter(|own| list(here).member(&own.key).is_some()).collect();
        let from = if inside.is_empty() { &own[dice.below(own.len())] } else { inside[dice.below(inside.len())] };
        if dice.chance(60) {
            here.arrive(&from.key, &Hello { sign: from.sign.clone(), ..Default::default() }, None);
        }
        here.hear(&from.key, Gossip { id: plan.id.clone(), records, ..Default::default() });
    }

    fn check(all: &[Roster], cards: &[(String, String)], what: &str) {
        let inside: Vec<&Roster> = all.iter().filter(|roster| roster.network.is_some()).collect();
        for roster in &inside {
            let network = list(roster);
            assert!(cards[4..].iter().all(|(key, _)| network.member(key).is_none()), "{what}: a removed device is in");
            let limits = network.limits();
            let gives = |at: &usize| network.holds[*at] && network.role(&limits, *at).is_some_and(Role::controls);
            let mut held = (0..network.held.len()).filter(gives).map(|at| &network.held[at]);
            let own = |member: &Member| cards.iter().any(|(key, sign)| (key, sign) == (&member.key, &member.sign));
            assert!(held.all(|held| held.added().is_some_and(own)), "{what}: a wrong signing key");
            assert_eq!(network.members, list(inside[0]).members, "{what}: two lists");
            assert_eq!(copy(network).members, network.members, "{what}: another list after a restart");
            assert!(roster.devices.iter().all(|device| network.member(&device.key).is_some()), "{what}: devices");
        }
        for roster in all.iter().filter(|roster| roster.network.is_none()) {
            assert!(
                !roster.open && roster.devices.iter().all(|device| !device.sees()),
                "{what}: rights on a computer that is out"
            );
        }
    }

    fn controls(roster: &Roster) -> bool {
        roster.network.as_ref().is_some_and(|network| network.author(&roster.signer, true).is_some())
    }

    fn mix(all: &mut [Roster], dice: &mut Dice) -> Vec<(usize, usize)> {
        let mut met = Vec::new();
        for _ in 0..4 {
            let mut pairs: Vec<(usize, usize)> =
                (0..all.len()).flat_map(|one| (0..one).map(move |other| (one, other))).collect();
            dice.shuffle(&mut pairs);
            met.extend(pairs.into_iter().filter(|(one, other)| meet(all, *one, *other)));
        }
        met
    }

    fn gather_all(all: &mut Vec<Roster>, dice: &mut Dice, from: usize) -> usize {
        let met = mix(all, dice);
        let mut reached = vec![from];
        for _ in 0..all.len() {
            let next = |(one, other): &(usize, usize)| reached.contains(one) != reached.contains(other);
            if let Some((one, other)) = met.iter().find(|pair| next(pair)) {
                reached.push(if reached.contains(one) { *other } else { *one });
            }
        }
        (0..all.len()).rev().filter(|at| !reached.contains(at)).for_each(|at| _ = all.remove(at));
        reached.iter().filter(|at| **at < from).count()
    }

    fn round(dice: &mut Dice, done: &mut [usize; 6]) {
        let ids: Vec<Identity> = (0..8).map(|_| Identity::generate()).collect();
        let own: Vec<Signer> = [4, 5, 6, 7].iter().map(|&at| Signer::new(&ids[at])).collect();
        let mut all: Vec<Roster> = (0..5).map(|at| Roster::new(Signer::new(&ids[at]), "macos")).collect();
        let cards: Vec<(String, String)> =
            ids.iter().map(Signer::new).map(|signer| (signer.key, signer.sign)).collect();
        let mut order: Vec<usize> = (0..5).collect();
        dice.shuffle(&mut order);
        for at in 1..5 {
            let hosts: Vec<usize> = order[..at]
                .iter()
                .copied()
                .filter(|&host| at == 1 || all[host].role().is_some_and(Role::controls))
                .collect();
            let role = [Role::Both, Role::Both, Role::Controller, Role::Watcher][dice.below(4)];
            let (host, guest) = (hosts[dice.below(hosts.len())], order[at]);
            join(&mut all, host, guest, if guest == 4 { Role::Both } else { role });
            for inviter in (0..4).filter(|&at| guest == 4 && at != host) {
                if all[inviter].role().is_some_and(Role::controls) && dice.chance(20) {
                    let (key, sign) = cards[4].clone();
                    all[inviter].devices.retain(|device| device.key != key);
                    all[inviter].devices.push(Device { key: key.clone(), sign, ..Default::default() });
                    all[inviter].invite(&key, Role::Both, "x");
                    all[inviter].parted(&key);
                }
            }
            for &other in &order[..at] {
                if dice.chance(80) {
                    _ = meet(&mut all, guest, other);
                }
            }
        }
        let mut plan = list(&all[4]).clone();
        all.truncate(4);
        let quiet = dice.chance(25);
        for _ in 0..3 + dice.below(17) {
            let (here, there, what) = (dice.below(4), dice.below(4), dice.below(100));
            let key = cards[there].0.clone();
            match what {
                0..40 if !quiet => visited(dice, &mut plan, &mut all[here], &own, &cards),
                40..65 if here != there => _ = meet(&mut all, here, there),
                65..75 if here != there => {
                    let heard = dice.below(5);
                    _ = meet_until(&mut all, here, there, heard)
                }
                75..85 => _ = all[here].set_role(&key, [Role::Watcher, Role::Both][dice.below(2)]),
                85..90 if here != there => _ = all[here].remove(&key),
                _ => {}
            }
        }
        if quiet || dice.chance(20) {
            let other = dice.below(4);
            for _ in 0..1 + dice.below(2) {
                departs(dice, &mut plan, &mut all, &own, &cards[other].0);
                mix(&mut all, dice);
            }
        }
        for guest in 0..4 {
            let hosts: Vec<usize> = (0..4).filter(|&at| controls(&all[at])).collect();
            if all[guest].network.is_none() && !hosts.is_empty() && dice.chance(60) {
                _ = invite(&mut all, hosts[dice.below(hosts.len())], guest, Role::Both);
            }
        }
        let inside = |roster: &Roster| own.iter().any(|own| list(roster).member(&own.key).is_some());
        let sees = |roster: &Roster| controls(roster) && (inside(roster) || roster.doubt().is_some());
        let out = |roster: &Roster| {
            let network = list(roster);
            let own_limit = |held: &Held| match &held.change {
                Change::Limit { key, role: None, .. } => {
                    *key == own[0].key && held.up.is_some_and(|up| network.key_at(up) == roster.me())
                }
                _ => false,
            };
            network.held.iter().any(own_limit)
        };
        let mut remover = 0;
        for _ in 0..6 {
            let mut sights: Vec<usize> = (0..all.len()).filter(|&at| sees(&all[at])).collect();
            if sights.is_empty() {
                let Some(from) = (0..all.len()).find(|&at| controls(&all[at])) else {
                    done[4] += 1;
                    return;
                };
                let kept = gather_all(&mut all, dice, from);
                sights = (0..all.len()).filter(|&at| sees(&all[at])).collect();
                if sights.is_empty() && controls(&all[kept]) {
                    for _ in 0..dice.below(14) {
                        let here = dice.below(all.len());
                        visited(dice, &mut plan, &mut all[here], &own, &cards);
                        mix(&mut all, dice);
                    }
                    gather_all(&mut all, dice, kept);
                    check(&all, &cards, "nobody doubted");
                    done[5] += 1;
                    return;
                }
                if sights.is_empty() {
                    done[4] += 1;
                    return;
                }
            }
            remover = sights[dice.below(sights.len())];
            for _ in 0..4 {
                for own in own.iter().filter(|own| list(&all[remover]).member(&own.key).is_some()).collect::<Vec<_>>() {
                    let was = list(&all[remover]).stamp();
                    if all[remover].remove(&own.key).is_err() {
                        assert!(list(&all[remover]).stamp() == was && all[remover].network.is_some());
                        let (network, signer) = (list(&all[remover]), &all[remover].signer);
                        assert!(network.author(signer, true).is_some_and(|at| {
                            network.way(at).any(|(_, up)| up.key == signer.key && up.sign != signer.sign)
                        }));
                        done[4] += 1;
                        return;
                    }
                }
            }
            all[remover].remove_for_good();
            if out(&all[remover]) {
                break;
            }
            remover = gather_all(&mut all, dice, remover);
        }
        if !out(&all[remover]) {
            done[4] += 1;
            return;
        }
        let network = all[remover].network.as_ref().unwrap();
        assert!(network.doubts(&all[remover].signer, &all[remover].met).is_empty(), "nothing is left open");
        assert!(!inside(&all[remover]), "the remover takes them all out");
        for _ in 0..dice.below(14) {
            let (here, there) = (dice.below(all.len()), dice.below(all.len()));
            match dice.chance(60) {
                true => visited(dice, &mut plan, &mut all[here], &own, &cards),
                false if here != there && dice.chance(30) => {
                    let heard = dice.below(5);
                    _ = meet_until(&mut all, here, there, heard)
                }
                false if here != there => _ = meet(&mut all, here, there),
                false => {}
            }
        }
        if dice.chance(50) {
            let first = (remover + 1 + dice.below(3)) % all.len();
            if first == remover || !meet(&mut all, remover, first) {
                done[4] += 1;
                return;
            }
            assert!(!inside(&all[first]), "one connection hands a removal over");
            all.remove(remover);
            done[1] += 1;
            gather_all(&mut all, dice, if first > remover { first - 1 } else { first });
            done[2] += 3 - all.len().min(3);
            check(&all, &cards, "without the remover");
        } else {
            gather_all(&mut all, dice, remover);
            check(&all, &cards, "after everybody met");
        }
        done[0] += 1;
        let Some(host) = (0..all.len()).find(|&at| all[at].role().is_some_and(Role::controls)) else {
            return;
        };
        for _ in 0..3 {
            for guest in 0..all.len() {
                if all[guest].network.is_none() {
                    join(&mut all, host, guest, Role::Both);
                    done[3] += 1;
                }
            }
            mix(&mut all, dice);
            check(&all, &cards, "added again");
        }
        assert!(all.iter().all(|roster| roster.network.is_some()));
    }

    fn four() -> Vec<Roster> {
        let mut all: Vec<Roster> = (0..4).map(|_| Roster::new(signer(), "macos")).collect();
        (1..4).for_each(|guest| join(&mut all, 0, guest, Role::Both));
        (0..4).for_each(|one| (0..one).for_each(|other| assert!(meet(&mut all, one, other))));
        all
    }

    fn has(all: &[Roster], here: usize, there: usize) -> bool {
        list(&all[here]).member(&all[there].signer.key).is_some()
    }

    #[test]
    fn a_device_that_is_out_carries_what_it_hears_later() {
        let mut all = four();
        let (studio, macbook, laptop, phone) = (0, 1, 2, 3);
        let key = |all: &[Roster], at: usize| all[at].signer.key.clone();
        let (gone, other) = (key(&all, macbook), key(&all, phone));
        assert!(all[laptop].remove(&gone).is_ok() && all[laptop].remove(&other).is_ok());
        assert!(meet(&mut all, laptop, studio) && !has(&all, studio, macbook));
        assert!(meet(&mut all, macbook, studio) && all[macbook].network.is_none() && !all[macbook].open);
        let text = &all[macbook].lost.as_ref().unwrap().text;
        assert!(text.ends_with("removed this computer from the network."), "{text}");
        let gone = key(&all, laptop);
        assert!(all[phone].remove(&gone).is_ok() && has(&all, studio, laptop));
        assert!(meet(&mut all, phone, macbook) && meet(&mut all, macbook, studio));
        assert!(!has(&all, studio, laptop) && !meet(&mut all, macbook, studio));
    }

    #[test]
    fn the_way_back_from_only_watching_names_both_steps() {
        for (goal, label) in [(Role::Both, "Controls and is controlled"), (Role::Controlled, "Only is controlled")] {
            let mut all = four();
            let (desk, shed) = (0, 1);
            let key = |all: &[Roster], at: usize| all[at].signer.key.clone();
            let (host, own) = (key(&all, desk), key(&all, shed));
            assert!(all[shed].set_role(&own, Role::Watcher).is_ok() && !all[shed].open);
            assert!(meet(&mut all, desk, shed) && meet(&mut all, desk, 2) && meet(&mut all, desk, 3));
            let first = ["First here: set 1 to Only controls", "Then on 1 itself: choose Controls and is controlled"];
            assert_eq!(all[desk].steps(&own), first);
            let reason = all[desk].set_role(&own, goal).err().unwrap();
            assert_eq!(reason, format!("Only 1 itself decides that others work on it. {}. {}.", first[0], first[1]));
            let there = "First on 0 or another device that controls: set 1 to Only controls";
            assert_eq!(all[shed].steps(&own), [there, "Then here: choose Controls and is controlled"]);
            let reason = all[shed].set_role(&own, goal).err().unwrap();
            assert!(reason.starts_with("Only a device that controls the network gives more rights. First on 0"));
            assert_eq!(all[shed].steps(&host), ["On 2 or 3: change the role of 0"]);
            assert_eq!(all[shed].role(), Some(Role::Watcher));

            assert!(all[desk].set_role(&own, Role::Controller).is_ok() && meet(&mut all, desk, shed));
            assert_eq!(all[desk].steps(&own), ["On 1 itself: choose Controls and is controlled"]);
            assert!(all[shed].steps(&own).is_empty());
            assert!(all[shed].set_role(&own, goal).is_ok(), "{label}");
            assert!(meet(&mut all, desk, shed) && all[shed].role() == Some(goal), "{label}");
            assert_eq!(all[desk].role_of(&all[desk].devices[0]), Some(goal));

            assert!(all[desk].remove(&own).is_ok() && meet(&mut all, desk, shed) && meet(&mut all, desk, 2));
            assert!(all[shed].network.is_none() && !all[shed].open && !has(&all, 2, shed), "{label}");
            assert!(all[desk].doubt().is_none() && all[2].doubt().is_none(), "{label}");
        }
    }

    #[test]
    fn a_device_that_is_out_calls_visitors_again_when_there_is_news() {
        let mut all = four();
        let (macbook, laptop, phone, server) = (1, 2, 3, 4);
        all.push(Roster::new(signer(), "macos"));
        join(&mut all, laptop, server, Role::Both);
        let [gone, lost, thief] = [macbook, server, laptop].map(|at| all[at].signer.key.clone());
        assert!(all[laptop].remove(&gone).is_ok() && all[laptop].remove(&lost).is_ok());
        assert!(meet(&mut all, laptop, macbook) && meet(&mut all, laptop, server) && !has(&all, macbook, server));
        assert!(meet(&mut all, server, macbook) && !meet(&mut all, server, macbook));
        assert!(all[phone].remove(&thief).is_ok() && meet(&mut all, phone, macbook));
        assert!(meet(&mut all, macbook, server) && !has(&all, server, laptop));
    }

    #[test]
    fn a_device_that_is_out_calls_members_it_hears_of() {
        let mut all = four();
        let (macbook, laptop, phone, server) = (1, 2, 3, 4);
        all.push(Roster::new(signer(), "macos"));
        let [gone, thief, new] = [macbook, laptop, server].map(|at| all[at].signer.key.clone());
        join(&mut all, laptop, server, Role::Both);
        assert!(meet(&mut all, laptop, phone) && meet(&mut all, phone, server));
        assert!(all[laptop].remove(&gone).is_ok());
        assert!(meet(&mut all, laptop, macbook) && all[macbook].network.is_none() && !has(&all, macbook, server));
        assert!(all[phone].remove(&thief).is_ok() && meet(&mut all, phone, macbook) && has(&all, server, laptop));
        assert!(all[macbook].dials().any(|device| device.key == new));
        assert!(meet(&mut all, macbook, server) && !has(&all, server, laptop));
    }

    #[test]
    fn a_device_that_comes_back_brings_what_it_knows() {
        for told in [false, true] {
            let mut all = four();
            let (studio, macbook, laptop, phone) = (0, 1, 2, 3);
            let [gone, thief] = [macbook, laptop].map(|at| all[at].signer.key.clone());
            assert!(all[laptop].remove(&gone).is_ok() && meet(&mut all, laptop, macbook));
            assert!(!told || meet(&mut all, laptop, studio));
            assert!(all[phone].remove(&thief).is_ok() && meet(&mut all, phone, macbook));
            assert!(has(&all, studio, macbook) != told && has(&all, studio, laptop));
            join(&mut all, studio, macbook, Role::Both);
            assert!(has(&all, studio, macbook) && !has(&all, studio, laptop) && !has(&all, macbook, laptop));
            assert!(meet(&mut all, phone, studio) && has(&all, phone, macbook) && has(&all, studio, macbook));
        }
    }

    #[test]
    fn the_network_that_is_there_takes_the_device_in() {
        let mut all = four();
        let (studio, macbook, laptop) = (0, 1, 2);
        let gone = all[macbook].signer.key.clone();
        let asks = |all: &[Roster], here: usize, there: usize, offered| all[here].invites(&hello(&all[there]), offered);
        assert!(asks(&all, studio, macbook, true).unwrap_err().contains("in this network already"));
        assert!(all[laptop].remove(&gone).is_ok());
        assert!(asks(&all, laptop, macbook, true).unwrap_err().contains("Try again in a moment"));
        assert!(meet(&mut all, laptop, macbook) && meet(&mut all, laptop, studio));
        for offered in [false, true] {
            assert!(
                asks(&all, studio, macbook, offered) == Ok(true) && asks(&all, macbook, studio, offered) == Ok(false)
            );
        }
        let keys: Vec<String> = all.iter().map(|roster| roster.signer.key.clone()).collect();
        for key in &keys[1..] {
            all[studio].remove(key).ok();
        }
        assert!(all[studio].network.as_ref().unwrap().members().count() == 1);
        assert!(asks(&all, studio, macbook, false) == Ok(true) && asks(&all, macbook, studio, true) == Ok(false));

        let new = [Roster::new(signer(), "macos"), Roster::new(signer(), "ios")];
        assert!(asks(&new, 0, 1, false) == Ok(true) && asks(&new, 1, 0, true) == Ok(false));
        assert!(new[0].invites(&hello(&all[laptop]), true) == Ok(false));
        assert!(all[laptop].invites(&hello(&new[0]), false) == Ok(true));
        all.push(Roster::new(signer(), "macos"));
        all.push(Roster::new(signer(), "macos"));
        join(&mut all, 4, 5, Role::Watcher);
        assert!(asks(&all, 4, laptop, true).unwrap_err().contains("another network"));
        assert!(all[5].invites(&hello(&new[0]), true).unwrap_err().contains("may not add others"));
    }

    #[test]
    fn a_removal_never_takes_its_author_out() {
        let mut all: Vec<Roster> = (0..5).map(|_| Roster::new(signer(), "macos")).collect();
        (1..5).for_each(|guest| join(&mut all, guest - 1, guest, Role::Both));
        let keys: Vec<String> = all.iter().map(|roster| roster.signer.key.clone()).collect();
        let (macbook, last) = (3, 4);
        assert!(meet(&mut all, macbook, 1));
        assert!(all[macbook].remove(&keys[2]).is_ok() && all[macbook].remove(&keys[1]).is_ok());
        assert!(all[macbook].network.is_some() && all[macbook].role() == Some(Role::Both));
        all.iter_mut().for_each(|roster| roster.network = None);
        (1..5).for_each(|guest| join(&mut all, guest - 1, guest, Role::Both));
        assert!(all[last].remove(&keys[1]).is_ok() && all[last].network.is_some());
        assert!(!has(&all, last, 1) && !has(&all, last, 2) && has(&all, last, macbook));
        assert_eq!(all[last].lost.as_ref().unwrap().devices[0].key, keys[2]);
        assert!(meet(&mut all, last, macbook) && all[macbook].network.is_some());
    }

    #[test]
    fn the_way_to_the_author_is_kept_before_all_others() {
        let ([macbook, ..], mut met, mut home) = home();
        let more: Vec<Signer> = (0..KEEPS + 1).map(|_| signer()).collect();
        for device in &more {
            met.extend([card(device)]);
            assert!(home.add(&macbook, member(device, "device", Role::Both)));
        }
        let last = more.last().unwrap();
        assert!(home.remove(last, &macbook.key, &met) && home.member(&last.key).is_some());
        assert_eq!(home.members().count(), KEEPS);
    }

    #[test]
    fn only_the_user_adds_a_removed_device_again() {
        let mut all = four();
        let (macbook, phone, guest) = (1, 3, 4);
        all.push(Roster::new(signer(), "macos"));
        let (key, sign) = card(&all[guest].signer);
        for host in [macbook, phone] {
            all[host].devices.push(Device { key: key.clone(), sign: sign.clone(), ..Default::default() });
            all[host].met.insert(key.clone(), sign.clone());
        }
        all[macbook].invite(&key, Role::Both, "macbook");
        assert!(all[macbook].devices.iter().all(|device| device.invited.is_none()));
        let words = all[macbook].gossip().unwrap();
        all[guest].network = Some(Network::restore(words, &key));
        assert!(meet(&mut all, macbook, phone) && all[phone].remove(&key).is_ok());
        let words = list(&all[phone]).farewell();
        all[macbook].parted(&key);
        all[macbook].hear(&key, words);
        assert!(!has(&all, macbook, guest) && meet(&mut all, macbook, phone) && !has(&all, phone, guest));

        all[macbook].invite(&key, Role::Both, "macbook");
        assert!(meet(&mut all, macbook, phone) && all[phone].remove(&key).is_ok());
        assert!(meet(&mut all, macbook, phone) && !has(&all, macbook, guest));
        let words = list(&all[guest]).gossip();
        all[macbook].hear(&key, words);
        assert!(!has(&all, macbook, guest) && all[macbook].chosen.is_empty());
    }

    #[test]
    fn a_device_that_left_can_be_removed_for_good() {
        for helped in [false, true] {
            let mut all = four();
            let (macbook, laptop) = (1, 2);
            let (tablet, helper, studio) = (signer(), signer(), all[0].signer.key.clone());
            let thief = Signer { key: all[laptop].signer.key.clone(), ..copied(&all[laptop].signer) };
            let mut hidden = list(&all[laptop]).clone();
            hidden.add(&thief, member(&tablet, "tablet", Role::Both));
            if helped {
                hidden.add(&thief, member(&helper, "macbook", Role::Both));
            }
            let by = if helped { &helper } else { &thief };
            let ids = |network: &Network| -> Vec<String> {
                let below = |held: &&Held| held.added().is_some_and(|_| held.by == own_add(network, &thief.key));
                network.held.iter().filter(below).map(|held| held.id.clone()).collect()
            };
            let change = Change::Limit { key: thief.key.clone(), role: None, keeps: ids(&hidden) };
            let ends = by.record(&own_add(&hidden, &by.key), change);
            let tells = hidden.gather(&Held::read(ends).into_iter().collect::<Vec<_>>());
            let (ends, _): (Vec<Held>, _) = tells
                .held
                .iter()
                .cloned()
                .partition(|held| held.limits() || !held.added().is_some_and(|member| member.key == tablet.key));
            let records: Vec<Record> = ends.into_iter().map(|held| held.record).collect();
            all[macbook].hear(&thief.key, Gossip { id: hidden.id.clone(), records, ..Default::default() });
            assert!(!has(&all, macbook, laptop) && all[macbook].doubt().is_some());
            let text = all[macbook].line().unwrap();
            assert!(text.ends_with(super::super::roster::DOUBT), "{text}");
            assert_eq!(text.starts_with("A device that 2 had added removed 2"), helped, "{text}");
            let mut late = copy(list(&all[macbook]));
            late.take(hidden.held.clone());
            assert!(late.member(&tablet.key).is_some());
            all[macbook].remove_for_good();
            assert!(all[macbook].doubt().is_none() && all[macbook].lost.is_none(), "{:?}", all[macbook].lost);
            all[macbook].hear(&tablet.key, hidden.gossip());
            let inside = list(&all[macbook]);
            assert!([&tablet, &helper].iter().all(|gone| inside.member(&gone.key).is_none()));
            assert!(inside.member(&studio).is_some() && inside.members().count() == 3);
        }
    }

    fn leaves(network: &Network, signer: &Signer, keeps: Vec<String>) -> Network {
        let change = Change::Limit { key: signer.key.clone(), role: None, keeps };
        let ends = signer.record(&own_add(network, &signer.key), change);
        network.gather(&Held::read(ends).into_iter().collect::<Vec<_>>())
    }

    #[test]
    fn a_device_that_left_keeps_only_what_this_one_would_keep() {
        for (here, removes) in [(0, false), (1, false), (0, true), (1, true)] {
            let mut all = four();
            let (macbook, laptop) = (1, 2);
            let thief = copied(&all[laptop].signer);
            let (key, tablet) = (all[macbook].signer.key.clone(), signer());
            let entry = Member { key: key.clone(), sign: thief.sign.clone(), ..member(&thief, "macbook", Role::Both) };
            let mut plan = list(&all[laptop]).clone();
            assert!(plan.add(&thief, entry));
            all[here].hear(&thief.key, plan.gossip());
            assert!(has(&all, here, laptop) && all[here].doubt().is_none());
            let second = plan.held.last().unwrap().id.clone();
            let plan = leaves(&plan, &thief, vec![second.clone()]);
            all[here].hear(&thief.key, plan.gossip());
            assert!(!has(&all, here, laptop) && all[here].line().is_some());
            let change = Change::Add { member: member(&tablet, "tablet", Role::Both), knows: Vec::new() };
            let late = plan.gather(&Held::read(thief.record(&second, change)).into_iter().collect::<Vec<_>>());
            if removes {
                all[here].remove_for_good();
                assert!(all[here].doubt().is_none() && all[here].line().is_none());
            }
            let turn = all[here].hear(&tablet.key, late.gossip());
            assert_eq!(list(&all[here]).member(&tablet.key).is_none(), removes);
            let added = "A device that 2 had added added tablet to the network.".to_string();
            assert_eq!(turn.added, (!removes).then_some(added));
        }
    }

    #[test]
    fn an_entry_counts_only_with_the_signing_key_of_its_device() {
        for (role, known) in [(Role::Both, true), (Role::Both, false), (Role::Watcher, true), (Role::Watcher, false)] {
            let mut all = four();
            let (macbook, laptop, phone) = (1, 2, 3);
            let thief = copied(&all[laptop].signer);
            let key = all[phone].signer.key.clone();
            if !known {
                all[macbook].met.remove(&key);
            }
            let mut plan = list(&all[laptop]).clone();
            assert!(plan.add(&thief, Member { key, ..member(&thief, "phone", role) }));
            let entry = plan.held.last().unwrap().id.clone();
            all[macbook].hear(&thief.key, leaves(&plan, &thief, vec![entry]).gossip());
            assert_eq!(all[macbook].doubt().is_some(), known || role.controls());
        }
    }

    #[test]
    fn what_another_signing_key_does_is_told_as_the_work_of_its_author() {
        let mut all = four();
        let (macbook, laptop, phone) = (1, 2, 3);
        let thief = copied(&all[laptop].signer);
        let entry = Member { key: all[macbook].signer.key.clone(), ..member(&thief, "macbook", Role::Both) };
        let mut plan = list(&all[laptop]).clone();
        assert!(plan.add(&thief, entry));
        let entry = plan.held.last().unwrap().id.clone();
        let change = Change::Limit { key: all[phone].signer.key.clone(), role: None, keeps: Vec::new() };
        let plan = plan.gather(&Held::read(thief.record(&entry, change)).into_iter().collect::<Vec<_>>());
        let turn = all[macbook].hear(&thief.key, plan.gossip());
        assert_eq!(turn.note.as_deref(), Some("2 removed 3 from the network."));
    }

    #[test]
    fn a_doubt_about_one_device_stays_when_another_is_added_again() {
        for removes in [false, true] {
            let mut all = four();
            let (studio, macbook, laptop) = (0, 1, 2);
            let thief = copied(&all[laptop].signer);
            let (key, tablet) = (all[macbook].signer.key.clone(), signer());
            let mut plan = list(&all[laptop]).clone();
            let own = own_add(&plan, &thief.key);
            assert!(plan.add(&thief, Member { key: key.clone(), ..member(&thief, "macbook", Role::Both) }));
            let second = plan.held.last().unwrap().id.clone();
            let change = Change::Add { member: member(&tablet, "tablet", Role::Both), knows: Vec::new() };
            let late = Held::read(thief.record(&second, change)).unwrap();
            let limit = |key: &str, keeps| Change::Limit { key: key.into(), role: None, keeps };
            let ends = [limit(&key, vec![late.id.clone()]), limit(&thief.key, vec![second])];
            let ends = ends.into_iter().filter_map(|change| Held::read(thief.record(&own, change)));
            let plan = plan.gather(&ends.collect::<Vec<_>>());
            [studio, macbook].iter().for_each(|&at| _ = all[at].hear(&thief.key, plan.gossip()));
            assert!(!has(&all, studio, laptop) && all[macbook].network.is_none() && all[studio].doubt().is_some());

            join(&mut all, studio, macbook, Role::Both);
            assert!(has(&all, studio, macbook) && all[studio].doubt().unwrap().starts_with("2 may still let"));
            if removes {
                all[studio].remove_for_good();
                assert!(has(&all, studio, macbook) && all[studio].doubt().is_none());
            }
            all[studio].hear(&tablet.key, plan.gather(&[late]).gossip());
            assert_eq!(list(&all[studio]).member(&tablet.key).is_none(), removes);
        }
    }

    #[test]
    fn the_way_this_device_came_in_is_no_doubt() {
        let [macbook, laptop, phone, other, shed] = [(); 5].map(|_| signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        assert!(home.add(&macbook, member(&laptop, "laptop", Role::Both)));
        assert!(home.add(&laptop, member(&phone, "phone", Role::Both)));
        assert!(home.add(&laptop, Member { key: phone.key.clone(), ..member(&other, "phone", Role::Both) }));
        let way = home.held.last().unwrap().id.clone();
        let own = Change::Add { member: member(&shed, "shed", Role::Both), knows: Vec::new() };
        let mut home = copy(&home.gather(&Held::read(other.record(&way, own)).into_iter().collect::<Vec<_>>()));
        let met = [&macbook, &laptop, &phone, &shed].into_iter().map(card).collect();
        assert!(home.set_role(&shed, &phone.key, Role::Watcher, &met) && home.remove(&shed, &laptop.key, &met));
        assert!(role(&home, &phone) == Some(Role::Watcher) && role(&home, &shed) == Some(Role::Both));
        assert!(home.doubts(&shed, &met).is_empty());
    }

    #[test]
    fn a_device_without_a_name_is_told_by_the_one_that_had_added_it() {
        let (macbook, laptop, server) = (signer(), signer(), signer());
        let mut home = Network::found(&macbook, "macbook", "macos");
        assert!(home.add(&macbook, member(&laptop, " ", Role::Both)));
        let mut plan = copy(&home);
        assert!(plan.add(&laptop, member(&server, "server", Role::Both)));
        let entry = plan.held.last().unwrap().id.clone();
        let home = copy(&leaves(&home, &laptop, vec![entry]));
        let doubts = home.doubts(&macbook, &[&macbook, &laptop].into_iter().map(card).collect());
        assert_eq!(doubts.into_values().collect::<Vec<_>>(), ["A device that macbook had added"]);
    }

    #[test]
    fn a_doubt_stays_until_the_device_is_removed_for_good() {
        let mut all = four();
        let (macbook, laptop, server) = (1, 2, 4);
        let thief = copied(&all[laptop].signer);
        all.push(Roster::new(signer(), "macos"));
        join(&mut all, laptop, server, Role::Both);
        assert!(meet(&mut all, laptop, macbook) && has(&all, macbook, server));
        let plan = list(&all[laptop]).clone();
        let mut hidden = plan.clone();
        assert!(hidden.add(&thief, member(&signer(), "tablet", Role::Both)));
        let plan = leaves(&plan, &thief, vec![hidden.held.last().unwrap().id.clone()]);
        all[macbook].hear(&thief.key, plan.gossip());
        assert!(!has(&all, macbook, server) && all[macbook].lost.as_ref().unwrap().devices.len() == 1);
        all[server].hear(&thief.key, plan.gossip());
        join(&mut all, macbook, server, Role::Both);
        let line = all[macbook].line().unwrap();
        assert!(line.starts_with("2 may still let devices in"), "{line}");
        all[macbook].dismiss_lost();
        let phone = all[3].signer.key.clone();
        assert!(meet(&mut all, macbook, 0) && all[macbook].set_role(&phone, Role::Watcher).unwrap().changed);
        assert!(all[macbook].line().is_none() && all[macbook].doubt().is_some());
        all[macbook].remove_for_good();
        assert!(all[macbook].doubt().is_none() && has(&all, macbook, server));
        assert!(meet(&mut all, macbook, 0) && all[0].doubt().is_none() && has(&all, 0, server));
    }

    #[test]
    fn a_device_without_control_leaves_nothing_open_either() {
        let mut all = four();
        let (macbook, laptop) = (1, 2);
        let (thief, helper, tablet) = (copied(&all[laptop].signer), signer(), signer());
        let mut plan = list(&all[laptop]).clone();
        assert!(plan.add(&thief, member(&helper, "helper", Role::Both)));
        let kept = own_add(&plan, &helper.key);
        let mut hidden = plan.clone();
        assert!(hidden.add(&helper, member(&tablet, "tablet", Role::Both)));
        let keeps = vec![own_add(&hidden, &tablet.key)];
        let lower = Change::Limit { key: helper.key.clone(), role: Some(Role::Watcher), keeps };
        assert!(plan.merge(vec![helper.record(&kept, lower)]));
        all[macbook].hear(&thief.key, leaves(&plan, &thief, vec![kept]).gossip());
        assert!(!has(&all, macbook, laptop) && all[macbook].doubt().is_some());
        all[macbook].remove_for_good();
        assert!(all[macbook].doubt().is_none() && list(&all[macbook]).member(&helper.key).is_some());
        all[macbook].hear(&tablet.key, hidden.gossip());
        assert!(list(&all[macbook]).member(&tablet.key).is_none());
    }

    #[test]
    fn add_again_leaves_out_the_one_that_took_control_away() {
        let mut all = four();
        let (studio, macbook, laptop, phone, server) = (0, 1, 2, 3, 4);
        all.push(Roster::new(signer(), "macos"));
        join(&mut all, phone, server, Role::Both);
        assert!(meet(&mut all, phone, laptop) && has(&all, laptop, server));
        let thief = copied(&all[laptop].signer);
        let mut plan = list(&all[laptop]).clone();
        assert!(plan.set_role(&thief, &all[phone].signer.key.clone(), Role::Watcher, &Met::new()));
        all[server].hear(&thief.key, plan.gossip());
        let lost = all[server].lost.clone().unwrap();
        let offers = |at: usize| lost.devices.iter().any(|device| device.key == all[at].signer.key);
        assert!(offers(macbook) && !offers(studio) && !offers(laptop), "{}", lost.text);
    }

    #[test]
    fn who_proves_nothing_is_not_heard() {
        let mut all = four();
        let id = list(&all[0]).id().to_string();
        let empty = Gossip { id, took: "anything".into(), ..Default::default() };
        assert!(all[0].hear(&signer().key, empty.clone()).close);
        let known = all[1].signer.key.clone();
        assert!(!all[0].hear(&known, empty).close);
    }

    #[test]
    fn a_removal_closes_what_the_removed_one_had_put_out() {
        let mut all = four();
        let (studio, laptop, phone) = (0, 2, 3);
        let [gone, thief] = [phone, laptop].map(|at| all[at].signer.key.clone());
        assert!(all[laptop].remove(&gone).is_ok() && meet(&mut all, laptop, studio) && all[studio].doubt().is_none());
        assert!(all[studio].remove(&thief).is_ok());
        let network = list(&all[studio]);
        assert!(network.doubts(&all[studio].signer, &all[studio].met).is_empty() && network.members().count() == 2);
    }

    #[test]
    fn a_device_hears_who_added_another_one() {
        let mut all = four();
        let (studio, laptop, server) = (0, 2, 4);
        all.push(Roster::new(signer(), "macos"));
        join(&mut all, laptop, server, Role::Both);
        let old = list(&all[studio]).clone();
        assert!(meet(&mut all, laptop, studio));
        let news = list(&all[studio]).news(&old, &all[studio].signer, None, &all[studio].met);
        assert_eq!(news.added, ["2 added 4 to the network."]);
    }

    #[test]
    fn add_again_leaves_out_everybody_above_the_one_that_removed() {
        let mut all = four();
        let (studio, macbook, laptop, phone) = (0, 1, 2, 3);
        let thief = copied(&all[laptop].signer);
        let helper = signer();
        let mut plan = list(&all[laptop]).clone();
        plan.add(&thief, member(&helper, "phone", Role::Both));
        plan.remove(&helper, &all[macbook].signer.key.clone(), &Met::new());
        all[macbook].hear(&thief.key, plan.gossip());
        let lost = all[macbook].lost.clone().unwrap();
        assert!(lost.text.starts_with("A device that 2 had added removed this computer"), "{}", lost.text);
        let offered: Vec<&String> = lost.devices.iter().map(|device| &device.key).collect();
        assert_eq!(offered, [&all[phone].signer.key]);
        assert!(all[studio].network.is_some());
    }

    #[test]
    fn a_removal_is_told_again_until_it_arrived() {
        let mut all = four();
        let (studio, macbook, laptop, phone) = (0, 1, 2, 3);
        let [gone, thief] = [macbook, laptop].map(|at| all[at].signer.key.clone());
        assert!(all[laptop].remove(&gone).is_ok() && meet(&mut all, laptop, macbook));
        assert!(all[phone].remove(&thief).is_ok() && meet(&mut all, phone, macbook));
        for heard in 0..3 {
            let calls = all[macbook].dials().any(|device| device.key == all[studio].signer.key);
            assert!(calls && meet_until(&mut all, studio, macbook, heard), "{heard}");
        }
        assert!(meet(&mut all, macbook, studio) && !has(&all, studio, laptop));
        assert!(!all[macbook].dials().any(|device| device.key == all[studio].signer.key));
    }

    #[test]
    fn the_first_words_only_prove_who_calls() {
        let mut all = four();
        let (studio, macbook, laptop) = (0, 1, 2);
        let guest = signer();
        let mut wider = list(&all[laptop]).clone();
        wider.add(&all[laptop].signer, member(&guest, "guest", Role::Both));
        let proof = Network::restore(wider.gossip(), &guest.key).proof();
        let before = list(&all[studio]).stamp();
        assert!(proof.more && !all[studio].hear(&guest.key, proof.clone()).close);
        let empty = Gossip { id: proof.id.clone(), took: "anything".into(), ..Default::default() };
        assert!(!all[studio].hear(&guest.key, empty).close);
        assert!(all[studio].hear(&signer().key, proof).close);
        assert_eq!(list(&all[studio]).stamp(), before);

        let [gone, first] = [macbook, studio].map(|at| all[at].signer.key.clone());
        assert!(all[laptop].remove(&gone).is_ok() && meet(&mut all, laptop, macbook));
        let words = all[macbook].arrive(&first, &Hello::default(), None);
        assert_eq!(words.iter().map(|words| words.more).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn a_device_that_could_not_be_added_again_still_hands_removals_on() {
        let mut all = four();
        let (studio, macbook, laptop, phone) = (0, 1, 2, 3);
        let [first, gone, thief] = [studio, macbook, laptop].map(|at| all[at].signer.key.clone());
        assert!(all[laptop].remove(&gone).is_ok() && meet(&mut all, laptop, macbook) && meet(&mut all, laptop, studio));
        all[studio].former.clear();
        let device = Device { key: first.clone(), access: Access::None, ..Default::default() };
        all[macbook].devices.push(device);
        all[macbook].former.retain(|former| former.device.key != first);
        assert!(all[phone].remove(&thief).is_ok() && meet(&mut all, phone, macbook));
        assert!(all[macbook].arrive(&first, &Hello::default(), None).is_empty());
        assert!(has(&all, studio, laptop) && meet(&mut all, macbook, studio) && !has(&all, studio, laptop));
    }

    #[test]
    fn a_list_starts_with_the_records_near_the_first_one() {
        let all = four();
        let depths = |records: &[Record]| -> Vec<usize> {
            let ids = records.iter().map(|record| hash(&record.body));
            ids.map(|id| list(&all[0]).held[list(&all[0]).places[&id]].depth).collect()
        };
        assert!(depths(&list(&all[0]).gossip().records).is_sorted());
        let read = list(&all[0]).held.iter().map(|held| (held.id.clone(), held.clone())).collect();
        let sorted: Vec<Record> = chains(&read, |_| true).into_iter().map(|held| held.record).collect();
        assert!(sorted.len() == 4 && depths(&sorted).is_sorted());
    }

    fn copied(signer: &Signer) -> Signer {
        let seed = SEEDS.with(|seeds| seeds.borrow()[&signer.key]);
        Signer::new(&Identity { secret: seed, public: wire::decode_key(&signer.key).unwrap() })
    }

    fn own_add(network: &Network, key: &str) -> String {
        let own = network.held.iter().find(|held| held.added().is_some_and(|member| member.key == key));
        own.map(|held| held.id.clone()).unwrap()
    }

    fn join_without_asking(all: &mut [Roster], host: usize, guest: usize) {
        let entry = member(&all[guest].signer, "again", Role::Both);
        let host = &mut all[host];
        assert!(host.network.as_mut().unwrap().add(&host.signer, entry));
        let (key, words) = (host.signer.key.clone(), host.gossip().unwrap());
        all[guest].devices.push(Device { key: key.clone(), access: Access::Control, ..Default::default() });
        assert!(!all[guest].hear(&key, words).joined && all[guest].network.is_none() && !all[guest].open);
    }

    #[test]
    fn a_device_that_is_put_out_again_hears_how_to_end_it() {
        let mut all = four();
        let (studio, macbook, laptop) = (0, 1, 2);
        let gone = all[macbook].signer.key.clone();
        for turn in 0..3 {
            all[laptop].remove(&gone).ok();
            meet(&mut all, laptop, studio);
            meet(&mut all, macbook, studio);
            join_without_asking(&mut all, laptop, macbook);
            assert!(all[macbook].network.is_none(), "{turn}");
            let text = all[macbook].lost.as_ref().unwrap().text.clone();
            assert_eq!(text.contains("start a new one"), turn > 0, "{text}");
            join(&mut all, studio, macbook, Role::Both);
            assert!(all[macbook].network.is_some() && has(&all, studio, macbook));
            meet(&mut all, laptop, studio);
        }
    }

    #[test]
    fn nobody_gets_an_answer_without_having_been_a_member() {
        let mut all = four();
        let (stranger, id) = (signer(), list(&all[0]).id.clone());
        let hello = Hello { network: id.clone(), sign: stranger.sign.clone(), ..Default::default() };
        assert!(all[0].arrive(&stranger.key, &hello, None).is_empty());
        let by = list(&all[1]).gossip().records;
        for records in [
            Vec::new(),
            by,
            vec![stranger.record(&id, Change::Limit { key: String::new(), role: None, keeps: Vec::new() })],
        ] {
            let turn = all[0].hear(&stranger.key, Gossip { id: id.clone(), records, ..Default::default() });
            assert!(turn.close && turn.answer.is_none() && !turn.changed);
        }
        assert!(all[0].former.is_empty());
    }

    #[test]
    fn who_is_out_stays_out_and_all_agree_in_whatever_order_they_meet() {
        let read = |name: &str, or: u64| std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(or);
        let mut done = [0; 6];
        let mut dice = Dice(read("NUCLI_SEED", 1) * 7919 + 1);
        let rounds = read("NUCLI_ROUNDS", 150);
        (0..rounds).for_each(|_| round(&mut dice, &mut done));
        println!("rounds {done:?}, {} of {rounds} without an end", done[4]);
        assert!(done[0] > 0 && done[4] * 3 <= rounds as usize);
    }
}
