use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::devices::{Access, Device, Lost};
use nucli_core::uplink::network::{self, Gossip, Heard, Member, Reach, Role};
use nucli_core::uplink::protocol::{Hello, Message};
use nucli_core::uplink::wire::Key;

use crate::home::{Home, Screen};
use crate::link::Link;
use crate::sheet::{Item, Sheet, action, ask_first};
use crate::ui;

pub const OS: &str = if cfg!(target_os = "android") { "android" } else { "ios" };

fn default_role(os: &str) -> Role {
    Role::choices(os)[0]
}

impl Link {
    pub fn role(&self) -> Option<Role> {
        self.network.as_ref()?.member(&self.signer.key).map(|member| member.role)
    }

    pub fn role_of(&self, device: &Device) -> Option<Role> {
        self.network.as_ref()?.member(&device.key).map(|member| member.role)
    }

    pub fn is_open(&self, device: &Device) -> bool {
        self.role_of(device).map_or(!network::phone(&device.os), Role::open)
    }

    pub fn computers(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|device| self.is_open(device))
    }

    pub fn role_choices(&self, key: &str, os: &str) -> Vec<Role> {
        let Some(network) = &self.network else { return Vec::new() };
        let own = network.member(key).map(|member| member.role);
        let fits = |role: &Role| own == Some(*role) || network.allows(&self.signer.key, key, *role);
        Role::choices(os).iter().copied().filter(fits).collect()
    }

    pub(crate) fn describe(&self, hello: &mut Hello) {
        hello.sign = self.signer.sign.clone();
        hello.network = self.network.as_ref().map(|network| network.id().to_string()).unwrap_or_default();
        hello.members = self.network.as_ref().map_or(0, |network| network.members().count());
    }

    pub(crate) fn enter(&mut self, key: Key, hello: &Hello, offered: bool) -> Result<Access, String> {
        if hello.sign.is_empty() {
            return Ok(Access::View);
        }
        let own = network::invites(self.network.as_ref(), &self.signer.key, OS, hello, offered)?;
        self.invited = own.then(|| (key, hello.sign.clone()));
        self.joins = (!own).then_some(key);
        Ok(Access::None)
    }

    pub(crate) fn welcome(&mut self, key: Key, cx: &gpui::App) {
        let Some((_, sign)) = self.invited.take_if(|(invited, _)| *invited == key) else { return };
        let Some(device) = self.device(&key) else { return };
        let (name, os) = (device.name.clone(), device.os.clone());
        let member = Member { key: device.key.clone(), sign, name, role: default_role(&os), os };
        if let Some(network) = &mut self.network
            && let Err(reason) = network.welcome(&self.signer, member)
        {
            self.note = Some(reason);
        }
        self.changed(None, cx);
    }

    pub fn set_role(&mut self, key: &str, role: Role, cx: &mut Context<Self>) -> Result<(), String> {
        let set = self.network.as_mut().is_some_and(|network| network.set_role(&self.signer, key, role));
        if set {
            self.changed(None, cx);
        }
        cx.notify();
        set.then_some(()).ok_or("The role stays: the network does not take this change.".into())
    }

    pub fn throw_out(&mut self, key: &Key, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(device) = self.device(key).filter(|device| device.member) else {
            self.forget(key, cx);
            return Ok(());
        };
        let (key, name) = (device.key.clone(), device.name.clone());
        if !self.network.as_mut().is_some_and(|network| network.remove(&self.signer, &key)) {
            return Err(network::kept(&name));
        }
        self.changed(None, cx);
        cx.notify();
        Ok(())
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if let Some(network) = &mut self.network {
            network.remove(&self.signer, &self.signer.key);
        }
        self.tell(None);
        self.network = None;
        self.changed(None, cx);
        cx.notify();
    }

    pub(crate) fn tell(&self, except: Option<Key>) {
        let Some(network) = &self.network else { return };
        let mut gossip = network.gossip();
        let known = self.devices.iter().filter(|device| device.member && !device.addresses.is_empty());
        gossip.reach =
            known.map(|device| Reach { key: device.key.clone(), addresses: device.addresses.clone() }).collect();
        let parts = gossip.parts();
        for (key, online) in self.online.iter().filter(|(key, _)| Some(**key) != except) {
            if self.device(key).is_some_and(|device| device.member) {
                for part in &parts {
                    online.outbox.send(&Message::Network(part.clone()));
                }
            }
        }
    }

    pub(crate) fn changed(&mut self, from: Option<Key>, cx: &gpui::App) -> Vec<Device> {
        let me = self.signer.key.clone();
        let gone = network::settle(self.network.as_ref(), &me, false, &mut self.devices);
        self.tell(from);
        for device in &gone {
            let online = device.public().and_then(|key| self.online.get(&key));
            if let (Some(online), Some(network)) = (online, &self.network) {
                for part in network.farewell(&device.key).parts() {
                    online.outbox.send(&Message::Network(part));
                }
            }
        }
        for key in gone.iter().filter_map(Device::public) {
            self.drop_computer(&key, cx);
        }
        if let Ok(mut hello) = self.shared.hello.lock() {
            self.describe(&mut hello);
        }
        self.lost = self.lost.take().and_then(|lost| lost.without(&self.devices));
        self.save();
        self.dial();
        gone
    }

    fn note_lost(&mut self, text: String, devices: Vec<Device>) {
        self.lost = Some(Lost::after(self.lost.take(), text, devices));
        self.save();
    }

    pub fn dismiss_lost(&mut self, cx: &mut Context<Self>) {
        self.lost = None;
        self.save();
        cx.notify();
    }

    pub(crate) fn hear(&mut self, key: Key, gossip: Gossip, cx: &gpui::App) {
        let Some(device) = self.device(&key) else { return };
        let welcome = self.joins == Some(key) || !device.member && device.access != Access::None;
        let (me, name) = (self.signer.key.clone(), device.name.clone());
        let reach = gossip.reach.clone();
        match network::hear(&mut self.network, &self.signer, &self.devices, gossip, welcome) {
            Heard::Other => return,
            Heard::Same => {}
            Heard::Changed(news) => {
                let gone = self.changed(Some(key), cx);
                let lost: Vec<Device> = gone.into_iter().filter(|device| news.lost.contains(&device.key)).collect();
                if !lost.is_empty() {
                    self.note_lost(news.lines.join(" "), lost);
                }
            }
            Heard::Joined => {
                self.joins = None;
                self.lost = None;
                self.note = Some(format!("Joined the network of {name}."));
                self.changed(Some(key), cx);
            }
            Heard::Left(by) => {
                let gone = self.changed(None, cx);
                self.note_lost(format!("{by} removed this phone from the network."), gone);
                return;
            }
        }
        if network::learn(&mut self.devices, &me, reach) {
            self.save();
            self.dial();
        }
    }
}

impl Home {
    pub fn role_menu(&self, key: String, os: String, name: &str, cx: &Context<Self>) -> Sheet {
        let link = self.link.read(cx);
        let current = link.network.as_ref().and_then(|network| network.member(&key)).map(|member| member.role);
        let items = link
            .role_choices(&key, &os)
            .into_iter()
            .map(|role| {
                let key = key.clone();
                action(format!("{} {}", icons::checkbox(current == Some(role)), role.label()), move |home, _, cx| {
                    if let Err(reason) = home.link.update(cx, |link, cx| link.set_role(&key, role, cx)) {
                        home.say(reason);
                    }
                })
            })
            .chain([Item::Header("It counts for the whole network".into())])
            .collect();
        Sheet::Menu { title: format!("What does {name} do?"), items }
    }

    pub fn role_row(&self, key: String, os: String, name: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let link = self.link.read(cx);
        let role = link.network.as_ref().and_then(|network| network.member(&key)).map(|member| member.role);
        let Some(role) = role else { return div().into_any_element() };
        let several = link.role_choices(&key, &os).len() > 1;
        ui::row("role", theme)
            .child(ui::mark(icons::UPLINK, theme.accent))
            .child(div().flex_1().min_w_0().truncate().child(role.label()))
            .when(several, |this| {
                this.child(div().text_color(theme.faint).child(icons::CHEVRON_DOWN)).on_click(cx.listener(
                    move |home, _, _, cx| {
                        let menu = home.role_menu(key.clone(), os.clone(), &name, cx);
                        home.show(menu, cx);
                    },
                ))
            })
            .into_any_element()
    }

    pub fn lost_note(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.link.read(cx).lost.as_ref()?.text.clone();
        let buttons = div()
            .flex()
            .gap(px(8.0))
            .child(ui::secondary("lost-again", icons::UPLINK, "Add again", theme).flex_1().on_click(cx.listener(
                |home, _, window, cx| {
                    home.dismiss();
                    home.go(Screen::Pair, window, cx)
                },
            )))
            .child(
                ui::secondary("lost-dismiss", icons::CLOSE, "Dismiss", theme)
                    .flex_1()
                    .on_click(cx.listener(|home, _, _, cx| home.link.update(cx, |link, cx| link.dismiss_lost(cx)))),
            );
        let note = div().flex().flex_col().gap(px(10.0)).px(px(16.0)).py(px(12.0));
        let note = note.border_b_1().border_color(theme.border).bg(theme.surface);
        Some(note.child(div().text_color(theme.orange).child(text)).child(buttons).into_any_element())
    }

    pub fn lost_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let lost = self.link.read(cx).lost_computers().into_iter().enumerate();
        lost.map(|(index, (key, name))| {
            ui::row(SharedString::from(format!("lost:{index}")), theme)
                .child(ui::mark(icons::DEVICE, theme.orange))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().text_size(ui::small()).text_color(theme.accent).child("Add again"))
                .on_click(cx.listener(move |home, _, window, cx| {
                    window.blur(cx);
                    home.link.update(cx, |link, cx| link.add_again(key, cx));
                }))
                .into_any_element()
        })
        .collect()
    }

    pub fn network_rows(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let link = self.link.read(cx);
        let devices: Vec<_> = link
            .devices
            .iter()
            .filter_map(|device| {
                let key = device.public()?;
                let about = link.role_of(device).map_or("Paired only with this phone", Role::label);
                Some((key, device.name.clone(), device.os.clone(), about, link.online.contains_key(&key)))
            })
            .collect();
        let joined = link.network.is_some();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (key, name, os, about, online) in devices {
            rows.push(
                ui::row(SharedString::from(format!("settings-device:{name}:{}", key[0])), theme)
                    .min_h(px(58.0))
                    .child(ui::mark(icons::os(&os), theme.accent))
                    .child(ui::lines(name, about, theme))
                    .child(
                        div()
                            .text_size(ui::small())
                            .text_color(if online { theme.green } else { theme.faint })
                            .child(if online { "online" } else { "offline" }),
                    )
                    .child(div().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
                    .on_click(cx.listener(move |home, _, window, cx| home.go(Screen::Device(key), window, cx)))
                    .into_any_element(),
            );
        }
        if joined {
            let leave = ask_first(
                "Leave the network?",
                "This phone loses all computers until one of them adds it again.",
                "Leave",
                |home, _, cx| home.link.update(cx, |link, cx| link.leave(cx)),
            );
            rows.push(
                ui::row("leave-network", theme)
                    .text_color(theme.red)
                    .child(ui::mark(icons::CLOSE, theme.red))
                    .child("Leave the network")
                    .on_click(cx.listener(move |home, _, window, cx| leave(home, window, cx)))
                    .into_any_element(),
            );
        }
        rows
    }
}
