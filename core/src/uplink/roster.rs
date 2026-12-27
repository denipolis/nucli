use serde::{Deserialize, Serialize};

use super::devices::{Device, Lost};
use super::network::{self, Gossip, Member, Met, Network, News, Reach, Role, Signer, Visit, phone};
use super::protocol::Hello;
use super::wire::Key;

const FORMER: usize = 256;
const GUESTS: usize = 64;

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Former {
    pub device: Device,
    pub told: String,
}

#[derive(Default, Debug)]
pub struct Turn {
    pub gone: Vec<Device>,
    pub answer: Option<Gossip>,
    pub close: bool,
    pub changed: bool,
    pub learned: bool,
    pub joined: bool,
    pub note: Option<String>,
}

pub struct Roster {
    pub signer: Signer,
    pub os: String,
    pub addresses: Vec<String>,
    pub devices: Vec<Device>,
    pub network: Option<Network>,
    pub open: bool,
    pub lost: Option<Lost>,
    pub left: Option<Network>,
    pub former: Vec<Former>,
    pub outs: Vec<String>,
    pub met: Met,
    pub guests: Vec<Device>,
    pub joining: Option<String>,
}

impl Roster {
    pub fn new(signer: Signer, os: &str) -> Roster {
        Roster {
            signer,
            os: os.into(),
            addresses: Vec::new(),
            devices: Vec::new(),
            network: None,
            open: false,
            lost: None,
            left: None,
            former: Vec::new(),
            outs: Vec::new(),
            met: Met::new(),
            guests: Vec::new(),
            joining: None,
        }
    }

    pub fn me(&self) -> &str {
        &self.signer.key
    }

    fn this(&self) -> &'static str {
        if phone(&self.os) { "this phone" } else { "this computer" }
    }

    fn listed(&self, key: &str) -> Option<Role> {
        self.network.as_ref()?.member(key).map(|member| member.role)
    }

    fn device(&self, key: &str) -> Option<&Device> {
        self.devices.iter().find(|device| device.key == key)
    }

    pub fn role(&self) -> Option<Role> {
        self.listed(self.me()).map(|role| if self.open { role } else { role.closed() })
    }

    pub fn role_of(&self, device: &Device) -> Option<Role> {
        self.listed(&device.key).map(|role| if device.closed { role.closed() } else { role })
    }

    pub fn role_choices(&self, key: &str, os: &str) -> Vec<Role> {
        let Some(network) = &self.network else { return Vec::new() };
        let device = self.device(key);
        let now = if key == self.me() { self.role() } else { device.and_then(|device| self.role_of(device)) };
        let closed = device.is_some_and(|device| device.closed);
        let fits = |role: &Role| {
            let allowed = network.allows(&self.signer, key, self.asked(key, *role), &self.met);
            now == Some(*role) || allowed && !(closed && role.open())
        };
        Role::choices(os).iter().copied().filter(fits).collect()
    }

    pub fn describe(&self, hello: &mut Hello) {
        hello.sign = self.signer.sign.clone();
        hello.network = self.network.as_ref().map(|network| network.id().to_string()).unwrap_or_default();
        hello.members = self.network.as_ref().map_or(0, |network| network.members().count());
        hello.left = self.left.as_ref().map(|left| left.id().to_string()).unwrap_or_default();
    }

    pub fn trusted(&self) -> Vec<Key> {
        self.devices.iter().filter(|device| !device.blocked).filter_map(Device::public).collect()
    }

    pub fn is_blocked(&self, key: &str) -> bool {
        self.device(key).is_some_and(|device| device.blocked)
    }

    pub fn dials(&self) -> impl Iterator<Item = &Device> {
        let stamp = self.list().map(Network::stamp).unwrap_or_default();
        let former = self.former.iter().filter(move |former| former.told != stamp).map(|former| &former.device);
        let former = former.filter(|device| self.device(&device.key).is_none());
        self.devices.iter().filter(|device| !device.blocked).chain(former)
    }

    fn list(&self) -> Option<&Network> {
        self.network.as_ref().or(self.left.as_ref())
    }

    pub fn gossip(&self) -> Option<Gossip> {
        let mut gossip = self.network.as_ref()?.gossip();
        gossip.closed = !self.open;
        let known = self.devices.iter().filter(|device| device.member && !device.addresses.is_empty());
        let own = Reach { key: self.me().into(), addresses: self.addresses.clone() };
        let known = known.map(|device| Reach { key: device.key.clone(), addresses: device.addresses.clone() });
        gossip.reach = Some(own).filter(|own| !own.addresses.is_empty()).into_iter().chain(known).collect();
        Some(gossip)
    }

    pub fn arrive(&mut self, key: &str, hello: &Hello, address: Option<String>) -> Option<Gossip> {
        let (name, os): (String, String) = (hello.name.chars().take(64).collect(), hello.os.clone());
        let known = self.devices.iter_mut().find(|device| device.key == key);
        let device = match known {
            Some(device) => {
                if !hello.sign.is_empty() {
                    self.met.entry(key.into()).or_insert_with(|| hello.sign.clone());
                }
                device
            }
            None => {
                self.guests.retain(|guest| guest.key != key);
                self.guests.truncate(GUESTS - 1);
                self.guests.insert(0, Device { key: key.into(), ..Default::default() });
                &mut self.guests[0]
            }
        };
        if !name.is_empty() {
            device.name = name;
        }
        if device.sign.is_empty() {
            device.sign = hello.sign.clone();
        }
        device.os = os;
        address.into_iter().for_each(|address| device.learn(address));
        self.greeting(key)
    }

    pub fn greeting(&self, key: &str) -> Option<Gossip> {
        if self.device(key).is_some_and(|device| device.member) {
            return self.gossip();
        }
        self.former.iter().find(|former| former.device.key == key).and_then(|_| self.words(key))
    }

    fn words(&self, key: &str) -> Option<Gossip> {
        let list = self.list()?;
        match list.member(key).is_some() {
            true => self.gossip().or_else(|| Some(list.gossip())),
            false => Some(list.farewell()),
        }
    }

    fn tell(&mut self, key: &str) {
        let stamp = self.list().map(Network::stamp).unwrap_or_default();
        if let Some(former) = self.former.iter_mut().find(|former| former.device.key == key) {
            former.told = stamp;
        }
    }

    pub fn parting(&mut self, key: &str) -> Option<Gossip> {
        self.tell(key);
        self.words(key)
    }

    pub fn hear(&mut self, from: &str, gossip: Gossip) -> Turn {
        if self.is_blocked(from) {
            return Turn { close: true, ..Default::default() };
        }
        let greeted = self.greeting(from).is_some();
        let turn = self.join(from, &gossip).or_else(|| self.take(from, gossip));
        let Some(mut turn) = turn else {
            return Turn { close: self.device(from).is_none(), ..Default::default() };
        };
        if let Some(at) = self.guests.iter().position(|guest| guest.key == from) {
            let guest = self.guests.remove(at);
            self.met.entry(from.into()).or_insert_with(|| guest.sign.clone());
            match self.devices.iter_mut().find(|device| device.key == from) {
                Some(device) => guest.addresses.into_iter().rev().for_each(|address| device.learn(address)),
                None => self.remember(&[guest]),
            }
        }
        self.tell(from);
        if !greeted {
            turn.answer = turn.answer.or_else(|| self.words(from));
        }
        turn
    }

    fn take(&mut self, from: &str, mut gossip: Gossip) -> Option<Turn> {
        let Some(own) = self.network.as_mut() else {
            let left = self.left.as_mut().filter(|left| left.id() == gossip.id)?;
            if left.visit(from, gossip.records) == Visit::Stranger {
                return None;
            }
            let others = left.members().filter(|member| member.key != self.signer.key).map(|member| {
                let Member { key, name, os, .. } = member.clone();
                Device { key, name, os, ..Default::default() }
            });
            let others: Vec<Device> = others.collect();
            self.remember(&others);
            return Some(Turn { learned: true, ..Default::default() });
        };
        if own.id() != gossip.id {
            return None;
        }
        let device = self.devices.iter_mut().find(|device| device.key == from);
        let known = device.is_some();
        let asked = device.and_then(|device| Some((device.invited.take()?, device.clone())));
        let shown = if asked.is_some() { gossip.records.clone() } else { Vec::new() };
        let old = own.clone();
        let mut visit = own.visit(from, std::mem::take(&mut gossip.records));
        if visit == Visit::Stranger {
            return None;
        }
        let mut again = false;
        if let Some((role, device)) = asked.filter(|_| own.member(from).is_none()) {
            let Device { key, sign, name, os, .. } = device;
            again = own.add_again(&self.signer, Member { key, sign, name, os, role }, &shown);
            visit = Visit::Changed;
        }
        let news = own.news(&old, &self.signer.key, &self.met);
        let (stays, member) = (own.member(&self.signer.key).is_some(), own.member(from).is_some());
        if !stays {
            return Some(self.fall(news));
        }
        let mut turn = if visit == Visit::Changed { self.follow(news) } else { Turn::default() };
        turn.close = !known;
        turn.answer = self.gossip().filter(|_| again);
        if member {
            if let Some(device) = self.devices.iter_mut().find(|device| device.key == from) {
                device.closed = gossip.closed;
            }
            turn.learned = network::learn(&mut self.devices, &self.signer.key, gossip.reach);
        }
        Some(turn)
    }

    fn join(&mut self, from: &str, gossip: &Gossip) -> Option<Turn> {
        let device = self.device(from)?;
        let paired = !device.member && if phone(&self.os) { device.sees() } else { device.controls() };
        let asked = self.joining.as_deref() == Some(from);
        let same = self.network.as_ref().is_some_and(|network| network.id() == gossip.id);
        if same || !(asked || paired && self.left.is_none()) || !network::alone(self.network.as_ref()) {
            return None;
        }
        let mut joined = Network::restore(gossip.clone(), self.me());
        joined.member(self.me())?;
        let name = device.name.clone();
        let left = self.left.as_ref().filter(|left| left.id() == joined.id());
        let answer = left.and_then(|left| joined.bring(left));
        let Some(role) = joined.member(self.me()).map(|member| member.role) else {
            let note =
                Some(format!("{name} was removed from this network itself. Add {} from another device.", self.this()));
            let answer = self.left.as_ref().map(|left| left.farewell());
            self.joining = None;
            return Some(Turn { answer, note, learned: true, ..Default::default() });
        };
        (self.network, self.open) = (Some(joined), role.open());
        (self.joining, self.lost, self.left, self.former) = (None, None, None, Vec::new());
        let mut turn = self.follow(News::default());
        turn.learned = network::learn(&mut self.devices, &self.signer.key, gossip.reach.clone());
        if let Some(device) = self.devices.iter_mut().find(|device| device.key == from) {
            device.closed = gossip.closed;
        }
        (turn.joined, turn.answer) = (true, answer.or_else(|| self.gossip()));
        turn.note = (!asked).then(|| format!("{name} added {} to its network.", self.this()));
        Some(turn)
    }

    fn follow(&mut self, news: News) -> Turn {
        let gone = self.settle();
        let known = |device: &&Device| news.again.contains(&device.key);
        let again: Vec<Device> = gone.iter().filter(known).cloned().collect();
        let text = news.lines.join(" ");
        if !again.is_empty() {
            self.lost = Some(Lost::after(self.lost.take(), text.clone(), again));
        }
        self.remember(&gone);
        Turn { gone, changed: true, note: (!text.is_empty()).then_some(text), ..Default::default() }
    }

    fn remember(&mut self, gone: &[Device]) {
        for device in gone {
            let known = self.former.iter().any(|former| former.device.key == device.key)
                || self.device(&device.key).is_some()
                || self.list().is_some_and(|list| list.removed_by(&device.key, self.me(), &self.met));
            if !known {
                let device = Device { member: false, invited: None, ..device.clone() };
                self.former.push(Former { device, told: String::new() });
            }
        }
        let devices = &self.devices;
        self.former.retain(|former| devices.iter().all(|device| device.key != former.device.key));
        self.former.sort_by_key(|former| !self.met.contains_key(&former.device.key));
        self.former.truncate(FORMER);
    }

    fn settle(&mut self) -> Vec<Device> {
        if let Some(network) = &self.network {
            let back = self.former.iter().map(|former| &former.device).filter(|device| {
                network.member(&device.key).is_some() && self.devices.iter().all(|known| known.key != device.key)
            });
            let back: Vec<Device> = back.cloned().collect();
            self.devices.extend(back);
        }
        let gone = network::settle(self.network.as_ref(), &self.signer.key, self.open, &mut self.devices);
        self.lost = self.lost.take().and_then(|lost| lost.without(&self.devices));
        gone
    }

    fn fall(&mut self, news: News) -> Turn {
        let Some(network) = self.network.take() else { return Turn::default() };
        let mut text = news.own.unwrap_or_default().replacen("This computer", &capital(self.this()), 1);
        text = text.replacen("this computer", self.this(), 1);
        if self.outs.iter().any(|id| id == network.id()) {
            text.push_str(
                " That was not the first time. To end it, leave the network on all your devices and start a new one.",
            );
        } else {
            self.outs.push(network.id().into());
        }
        let turn = self.part(network);
        let again = turn.gone.iter().filter(|device| news.again.contains(&device.key)).cloned().collect();
        self.lost = Some(Lost::after(None, text, again));
        turn
    }

    fn part(&mut self, network: Network) -> Turn {
        (self.open, self.joining) = (false, None);
        let gone = self.settle();
        self.left = Some(network);
        self.remember(&gone);
        Turn { gone, learned: true, ..Default::default() }
    }

    pub fn invites(&self, hello: &Hello, offered: bool) -> Result<bool, String> {
        let (name, this) = (&hello.name, self.this());
        let (id, left) = [&self.network, &self.left].map(|list| list.as_ref().map(Network::id)).into();
        if let Some(network) = self.network.as_ref().filter(|network| network.id() == hello.network) {
            return Err(match network.has_sign(&hello.sign) {
                true => format!("{name} is in this network already."),
                false => {
                    format!("{name} is about to hear that it was removed from this network. Try again in a moment.")
                }
            });
        }
        let own = match (!network::alone(self.network.as_ref()), hello.members > 1) {
            (true, true) => {
                return Err(format!(
                    "{name} belongs to another network. One of the two has to leave its network first."
                ));
            }
            _ if id == Some(&hello.left) => true,
            _ if id.is_none() && left == Some(&hello.network) => false,
            (true, false) => true,
            (false, true) => false,
            _ if phone(&self.os) => false,
            _ => offered || phone(&hello.os),
        };
        if own && self.listed(self.me()).is_some_and(|role| !role.controls()) {
            return Err(format!(
                "{} may not add others. Add {name} from a device that controls the network.",
                capital(this)
            ));
        }
        Ok(own)
    }

    pub fn invite(&mut self, key: &str, role: Role, name: &str) -> Turn {
        let Some(device) = self.devices.iter_mut().find(|device| device.key == key) else { return Turn::default() };
        device.invited = Some(role);
        if device.sign.is_empty() {
            return Turn { learned: true, ..Default::default() };
        }
        let Device { sign, name: other, os, .. } = device.clone();
        let member = Member { key: key.into(), sign, name: other.clone(), os, role };
        if self.network.is_none() {
            self.network = Some(Network::found(&self.signer, name, &self.os));
            (self.open, self.left, self.former) = (!phone(&self.os), None, Vec::new());
        }
        let Some(network) = &mut self.network else { return Turn::default() };
        let added = network.add(&self.signer, member) && network.set_role(&self.signer, key, role, &self.met);
        let mut turn = self.follow(News::default());
        turn.note =
            (!added).then(|| format!("{other} could not be added. Add it from a device that controls the network."));
        turn
    }

    fn asked(&self, key: &str, role: Role) -> Role {
        match (role, self.listed(key).is_some_and(Role::open)) {
            (Role::Controller, true) if key == self.me() => Role::Both,
            (Role::Nothing, true) if key == self.me() => Role::Controlled,
            _ => role,
        }
    }

    pub fn set_role(&mut self, key: &str, role: Role) -> Result<Turn, String> {
        let (own, asked) = (key == self.me(), self.asked(key, role));
        let name = self.device(key).map_or("This device", |device| &device.name).to_string();
        let closed = self.device(key).is_some_and(|device| device.closed);
        let Some(network) = &mut self.network else { return Err("There is no network yet.".into()) };
        let old = network.clone();
        if !role.controls() && network.last_controller(key) {
            return Err("At least one computer or phone has to control the network.".into());
        }
        if !own && role.open() && closed {
            return Err(format!("{name} does not let others work on it. Change this on {name} itself."));
        }
        if !network.set_role(&self.signer, key, asked, &self.met) {
            return Err(match network.member(key).is_some() && !own && !self.met.contains_key(key) {
                true => format!("{name} was not online with {} yet. Try again when it is.", self.this()),
                false => "Only a device that controls the network can change this.".into(),
            });
        }
        let turn = self.done(old, &name)?;
        if own {
            self.open = role.open();
            self.settle();
        }
        Ok(turn)
    }

    fn done(&mut self, old: Network, name: &str) -> Result<Turn, String> {
        let Some(network) = &self.network else { return Ok(Turn::default()) };
        if network.member(self.me()).is_none() {
            let this = self.this();
            self.network = Some(old);
            return Err(format!(
                "This would take {this} out too, because it came in through {name}. Do it on another computer or phone."
            ));
        }
        let mut news = network.news(&old, &self.signer.key, &self.met);
        if !news.lines.is_empty() {
            news.lines.push("Add them again if they are yours.".into());
        }
        Ok(self.follow(news))
    }

    pub fn remove(&mut self, key: &str) -> Result<Turn, String> {
        let name = self.device(key).map(|device| device.name.clone()).unwrap_or_default();
        let Some(network) = &mut self.network else { return Ok(Turn::default()) };
        let old = network.clone();
        if !network.remove(&self.signer, key, &self.met) {
            return Err(network::kept(&name));
        }
        self.done(old, &name)
    }

    pub fn leave(&mut self) -> Turn {
        if let Some(network) = &mut self.network {
            network.remove(&self.signer, &self.signer.key, &self.met);
        }
        let Some(network) = self.network.take() else { return Turn::default() };
        self.lost = None;
        self.part(network)
    }

    pub fn dismiss_lost(&mut self) {
        self.lost = None;
    }
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}
