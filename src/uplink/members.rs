use std::time::Duration;

use gpui::{App, Context};

use super::devices::Device;
use super::net::Connection;
use super::network::{self, Gossip, Role};
use super::protocol::Message;
use super::roster::Turn;
use super::wire::{self, Key};
use super::{Outbox, Uplink, Visitor, invite, pairing};
use crate::settings;

const VISIT: Duration = Duration::from_secs(10);
const FLUSH: Duration = Duration::from_millis(500);

impl Uplink {
    pub fn me(&self) -> &str {
        self.roster.me()
    }

    pub fn role(&self) -> Role {
        match self.roster.role() {
            Some(role) => role,
            None if self.roster.devices.is_empty() => Role::Both,
            None => Role::Controller,
        }
    }

    pub fn role_choices(&self, key: &str, os: &str) -> Vec<Role> {
        self.roster.role_choices(key, os)
    }

    pub fn role_of(&self, device: &Device) -> Option<Role> {
        self.roster.role_of(device)
    }

    pub fn computers(&self) -> Vec<&Device> {
        let mut computers: Vec<&Device> = self
            .roster
            .devices
            .iter()
            .filter(|device| !device.blocked && !network::phone(&device.os))
            .filter(|device| self.role_of(device).is_none_or(Role::open))
            .collect();
        computers.sort_by_key(|device| device.name.to_lowercase());
        computers
    }

    pub fn invite(&mut self, key: &Key, role: Role, cx: &mut Context<Self>) {
        let name = self.shared.hello.lock().map(|hello| hello.name.clone()).unwrap_or_default();
        let turn = self.roster.invite(&wire::encode_key(key), role, &name);
        self.follow(turn, None, cx);
    }

    pub fn invite_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<(Key, Role)> = self
            .roster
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
        let turn = self.roster.set_role(key, role)?;
        self.follow(turn, None, cx);
        Ok(())
    }

    pub fn remove_member(&mut self, key: &Key, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.device(key).is_some_and(|device| device.member) {
            self.forget(key, cx);
            return Ok(());
        }
        let turn = self.roster.remove(&wire::encode_key(key))?;
        self.follow(turn, None, cx);
        Ok(())
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let turn = self.roster.leave();
        self.follow(turn, None, cx);
    }

    pub fn dismiss_lost(&mut self, cx: &mut Context<Self>) {
        self.roster.dismiss_lost();
        self.save(cx);
    }

    pub(super) fn locate(&mut self, cx: &App) {
        let config = &settings::get(cx).uplink;
        self.roster.addresses = invite::local_addresses(config.port, &config.excluded_networks);
    }

    pub(super) fn visited(&mut self, connection: Connection, greeting: Option<Gossip>, cx: &mut Context<Self>) {
        let Connection { id, key, outbox, .. } = connection;
        if let Some(greeting) = greeting {
            outbox.send(&Message::Network(greeting));
        }
        self.visitors.insert(id, Visitor { key, outbox, heard: false });
        cx.spawn(async move |uplink, cx| {
            cx.background_executor().timer(VISIT).await;
            let _ = uplink.update(cx, |uplink, _| {
                if uplink.visitors.get(&id).is_some_and(|visitor| !visitor.heard) {
                    uplink.end_visit(id);
                }
            });
        })
        .detach();
    }

    fn end_visit(&mut self, conn: u64) {
        if let Some(visitor) = self.visitors.remove(&conn) {
            visitor.outbox.close();
        }
    }

    pub(super) fn tell_network(&mut self, except: Option<u64>) {
        let Some(gossip) = self.roster.gossip() else {
            for (_, visitor) in self.visitors.iter().filter(|(id, visitor)| visitor.heard && Some(**id) != except) {
                if let Some(words) = self.roster.parting(&wire::encode_key(&visitor.key)) {
                    visitor.outbox.send(&Message::Network(words));
                }
            }
            return;
        };
        for (key, link) in self.links.iter().filter(|(_, link)| Some(link.conn) != except) {
            if self.device(key).is_some_and(|device| device.member) {
                link.outbox.send(&Message::Network(gossip.clone()));
            }
        }
    }

    pub(super) fn hear_network(&mut self, conn: u64, key: Key, gossip: Gossip, cx: &mut Context<Self>) {
        self.locate(cx);
        let turn = self.roster.hear(&wire::encode_key(&key), gossip);
        self.follow(turn, Some(conn), cx);
    }

    fn outbox_of(&self, conn: u64) -> Option<Outbox> {
        let visitor = self.visitors.get(&conn).map(|visitor| visitor.outbox.clone());
        visitor.or_else(|| self.link_of(conn).map(|(_, link)| link.outbox.clone()))
    }

    fn follow(&mut self, turn: Turn, from: Option<u64>, cx: &mut Context<Self>) {
        let sender = from.and_then(|conn| self.outbox_of(conn));
        if let (Some(answer), Some(sender)) = (turn.answer, &sender) {
            sender.send(&Message::Network(answer));
        }
        if turn.changed || turn.learned {
            self.tell_network(from);
            if let Ok(mut hello) = self.shared.hello.lock() {
                self.roster.describe(&mut hello);
            }
        }
        for device in &turn.gone {
            let Some(key) = device.public() else { continue };
            let words = if self.links.contains_key(&key) { self.roster.parting(&device.key) } else { None };
            self.drop_device(&key, words.map(Message::Network), cx);
        }
        if turn.close
            && let Some(sender) = sender
        {
            from.and_then(|conn| self.visitors.remove(&conn));
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(FLUSH).await;
                sender.close();
            })
            .detach();
        }
        let known = |visitor: &Visitor| self.device(&visitor.key).is_some();
        let known = self.visitors.iter().filter(|(id, visitor)| Some(**id) != from && known(visitor));
        for id in known.map(|(id, _)| *id).collect::<Vec<u64>>() {
            self.end_visit(id);
        }
        let refused = self.roster.joining.is_none() && self.is_joining();
        match turn.note {
            _ if turn.joined => {
                self.note = turn.note;
                self.dialog_joined(cx);
            }
            Some(note) if refused => self.dialog_refused(note, cx),
            Some(note) => self.note = Some(note),
            None => {}
        }
        if turn.changed || turn.learned {
            self.save(cx);
            self.enforce(cx);
            self.dial(cx);
        }
    }

    fn is_joining(&self) -> bool {
        matches!(self.dialog.as_ref().map(|dialog| &dialog.step), Some(pairing::Step::Joining { .. }))
    }

    pub(super) fn greet_member(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(device) = self.device(&key) else { return };
        match (device.member, device.invited) {
            (true, _) => self.tell_network(None),
            (_, Some(role)) if self.links.get(&key).is_some_and(|link| !link.hello.sign.is_empty()) => {
                self.invite(&key, role, cx);
            }
            _ => {}
        }
    }
}
