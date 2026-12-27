use gpui::{App, Context};

use super::devices::{Device, Lost};
use super::network::{self, Heard, Member, Network, Reach, Role};
use super::protocol::{Hello, Message};
use super::wire::{self, Key};
use super::{Uplink, invite};
use crate::settings;

impl Uplink {
    pub fn me(&self) -> &str {
        &self.signer.key
    }

    pub fn role(&self) -> Role {
        match self.network.as_ref().and_then(|network| network.member(self.me())) {
            Some(member) if self.open => member.role,
            Some(member) => member.role.closed(),
            None if self.devices.is_empty() => Role::Both,
            None => Role::Controller,
        }
    }

    pub fn role_choices(&self, key: &str, os: &str) -> Vec<Role> {
        let Some(network) = &self.network else { return Vec::new() };
        let own = network.member(key).map(|member| member.role);
        let fits = |role: &Role| own == Some(*role) || network.allows(self.me(), key, *role);
        Role::choices(os).iter().copied().filter(fits).collect()
    }

    pub fn role_of(&self, device: &Device) -> Option<Role> {
        self.network.as_ref()?.member(&device.key).map(|member| member.role)
    }

    pub fn computers(&self) -> Vec<&Device> {
        let mut computers: Vec<&Device> = self
            .devices
            .iter()
            .filter(|device| !device.blocked && !network::phone(&device.os))
            .filter(|device| self.role_of(device).is_none_or(Role::open))
            .collect();
        computers.sort_by_key(|device| device.name.to_lowercase());
        computers
    }

    pub(super) fn describe(&self, hello: &mut Hello) {
        hello.sign = self.signer.sign.clone();
        hello.network = self.network.as_ref().map(|network| network.id().to_string()).unwrap_or_default();
        hello.members = self.network.as_ref().map_or(0, |network| network.members().count());
    }

    fn found(&mut self) -> &mut Network {
        let name = self.shared.hello.lock().map(|hello| hello.name.clone()).unwrap_or_default();
        let (signer, open) = (&self.signer, &mut self.open);
        self.network.get_or_insert_with(|| {
            *open = true;
            Network::found(signer, &name, std::env::consts::OS)
        })
    }

    pub fn invite(&mut self, key: &Key, role: Role, cx: &mut Context<Self>) {
        let Some(device) = self.device_mut(key) else { return };
        if device.sign.is_empty() {
            device.invited = true;
            self.save(cx);
            return;
        }
        let sign = device.sign.clone();
        let member = Member { key: device.key.clone(), sign, name: device.name.clone(), os: device.os.clone(), role };
        self.found();
        if let Some(network) = &mut self.network
            && let Err(reason) = network.welcome(&self.signer, member)
        {
            self.note = Some(reason);
        }
        self.changed_network(None, cx);
    }

    pub fn invite_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<(Key, Role)> = self
            .devices
            .iter()
            .filter(|device| !device.member && !device.blocked)
            .filter_map(|device| Some((device.public()?, network::first_role(device))))
            .collect();
        for (key, role) in keys {
            self.invite(&key, role, cx);
        }
    }

    pub fn set_role(&mut self, key: &str, role: Role, cx: &mut Context<Self>) -> Result<(), String> {
        let own = key == self.signer.key;
        let name = self.devices.iter().find(|device| device.key == key).map(|device| device.name.clone());
        let name = name.unwrap_or_else(|| "This computer".into());
        let Some(network) = &mut self.network else { return Err("There is no network yet.".into()) };
        if !role.controls() && network.last_controller(key) {
            return Err("At least one computer or phone has to control the network.".into());
        }
        let listed = network.member(key).is_some_and(|member| member.role == role);
        if !(own && listed) && !network.set_role(&self.signer, key, role) {
            return Err(match own {
                true => "Only a computer that controls the network can allow this.".into(),
                false => format!("{name} does not let others work on it. Change this on {name} itself."),
            });
        }
        if own {
            self.open = role.open();
        }
        self.changed_network(None, cx);
        Ok(())
    }

    pub fn remove_member(&mut self, key: &Key, cx: &mut Context<Self>) -> Result<(), String> {
        let encoded = wire::encode_key(key);
        let Some(network) = self.network.as_mut().filter(|network| network.member(&encoded).is_some()) else {
            self.forget(key, cx);
            return Ok(());
        };
        if !network.remove(&self.signer, &encoded) {
            return Err(network::kept(&self.device_name(key)));
        }
        self.changed_network(None, cx);
        Ok(())
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if let Some(network) = &mut self.network {
            network.remove(&self.signer, &self.signer.key);
        }
        self.tell_network(None, cx);
        self.network = None;
        self.changed_network(None, cx);
    }

    pub(super) fn tell_network(&self, except: Option<Key>, cx: &App) {
        let Some(network) = &self.network else { return };
        let mut gossip = network.gossip();
        let config = &settings::get(cx).uplink;
        let own =
            Reach { key: self.me().into(), addresses: invite::local_addresses(config.port, &config.excluded_networks) };
        let known = self.devices.iter().filter(|device| device.member && !device.addresses.is_empty());
        gossip.reach = std::iter::once(own)
            .chain(known.map(|device| Reach { key: device.key.clone(), addresses: device.addresses.clone() }))
            .collect();
        let parts = gossip.parts();
        for (key, link) in self.links.iter().filter(|(key, _)| Some(**key) != except) {
            if self.device(key).is_some_and(|device| device.member || device.invited) {
                for part in &parts {
                    link.outbox.send(&Message::Network(part.clone()));
                }
            }
        }
    }

    pub(super) fn changed_network(&mut self, from: Option<Key>, cx: &mut Context<Self>) -> Vec<Device> {
        let me = self.signer.key.clone();
        self.open &= self.network.as_ref().and_then(|network| network.member(&me)).is_none_or(|own| own.role.open());
        let gone = network::settle(self.network.as_ref(), &me, self.open, &mut self.devices);
        self.tell_network(from, cx);
        for device in &gone {
            let link = device.public().and_then(|key| self.links.get(&key));
            if let (Some(link), Some(network)) = (link, &self.network) {
                for part in network.farewell(&device.key).parts() {
                    link.outbox.send(&Message::Network(part));
                }
            }
        }
        if let Ok(mut hello) = self.shared.hello.lock() {
            self.describe(&mut hello);
        }
        for key in gone.iter().filter_map(Device::public) {
            self.drop_device(&key, None, cx);
        }
        self.lost = self.lost.take().and_then(|lost| lost.without(&self.devices));
        self.save(cx);
        self.enforce(cx);
        self.dial(cx);
        gone
    }

    fn lose(&mut self, text: String, devices: Vec<Device>, cx: &mut Context<Self>) {
        self.lost = Some(Lost::after(self.lost.take(), text, devices));
        self.save(cx);
    }

    pub fn dismiss_lost(&mut self, cx: &mut Context<Self>) {
        self.lost = None;
        self.save(cx);
    }

    pub(super) fn hear_network(&mut self, key: Key, gossip: network::Gossip, cx: &mut Context<Self>) {
        let Some(device) = self.device(&key) else { return };
        let welcome = self.joining == Some(key) || !device.member && device.controls();
        let (me, name) = (self.signer.key.clone(), device.name.clone());
        let reach = gossip.reach.clone();
        match network::hear(&mut self.network, &self.signer, &self.devices, gossip, welcome) {
            Heard::Other => return,
            Heard::Same => {}
            Heard::Changed(news) => {
                let gone = self.changed_network(Some(key), cx);
                if !news.lines.is_empty() {
                    self.note = Some(news.lines.join(" "));
                }
                let lost: Vec<Device> = gone.into_iter().filter(|device| news.lost.contains(&device.key)).collect();
                if !lost.is_empty() {
                    self.lose(news.lines.join(" "), lost, cx);
                }
            }
            Heard::Joined => {
                let role = self.network.as_ref().and_then(|network| network.member(&me)).map(|member| member.role);
                self.lost = None;
                self.open = role.is_some_and(Role::open);
                if self.joining.take().is_none() {
                    self.note = Some(format!("{name} added this computer to its network."));
                }
                self.changed_network(Some(key), cx);
                self.dialog_joined(cx);
            }
            Heard::Left(by) => {
                let gone = self.changed_network(None, cx);
                self.lose(format!("{by} removed this computer from the network."), gone, cx);
                self.note = None;
                return;
            }
        }
        if network::learn(&mut self.devices, &me, reach) {
            self.save(cx);
            self.dial(cx);
        }
    }

    pub(super) fn greet_member(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(device) = self.device(&key) else { return };
        if device.invited && !device.member {
            let role = network::first_role(device);
            if self.links.get(&key).is_some_and(|link| !link.hello.sign.is_empty()) {
                self.invite(&key, role, cx);
            }
        } else if device.member {
            self.tell_network(None, cx);
        }
    }

    pub(super) fn is_removed(&self, key: &Key) -> bool {
        let encoded = wire::encode_key(key);
        self.network.as_ref().is_some_and(|network| network.removed().any(|gone| gone == encoded))
    }
}
