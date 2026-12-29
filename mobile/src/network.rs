use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::devices::Device;
use nucli_core::uplink::net::{Connection, Outbox};
use nucli_core::uplink::network::{self, Gossip, Role};
use nucli_core::uplink::protocol::{Hello, Message};
use nucli_core::uplink::roster::{DOUBT, Turn};
use nucli_core::uplink::wire::{self, Key};

use crate::home::{Home, Screen};
use crate::link::Link;
use crate::sheet::{Item, Sheet, action, ask_first};
use crate::ui;

pub const OS: &str = if cfg!(target_os = "android") { "android" } else { "ios" };

const VISIT: Duration = Duration::from_secs(10);
pub(crate) const FLUSH: Duration = Duration::from_millis(500);

fn default_role(os: &str) -> Role {
    Role::choices(os)[0]
}

impl Link {
    pub fn role(&self) -> Option<Role> {
        self.roster.role()
    }

    pub fn role_of(&self, device: &Device) -> Option<Role> {
        self.roster.role_of(device)
    }

    fn listed(&self, key: &str) -> Option<Role> {
        let device = self.roster.devices.iter().find(|device| device.key == key);
        if key == self.roster.me() { self.role() } else { self.role_of(device?) }
    }

    pub fn is_open(&self, device: &Device) -> bool {
        self.role_of(device).map_or(!network::phone(&device.os), Role::open)
    }

    pub fn computers(&self) -> impl Iterator<Item = &Device> {
        self.roster.devices.iter().filter(|device| self.is_open(device))
    }

    pub fn role_choices(&self, key: &str, os: &str) -> Vec<Role> {
        self.roster.role_choices(key, os)
    }

    pub(crate) fn enter(&mut self, key: Key, hello: &Hello, offered: bool) -> Result<bool, String> {
        if hello.sign.is_empty() {
            return Ok(false);
        }
        let own = self.roster.invites(hello, offered)?;
        let key = wire::encode_key(&key);
        self.roster.met.entry(key.clone()).or_insert_with(|| hello.sign.clone());
        self.roster.joining = (!own).then_some(key);
        Ok(own)
    }

    pub(crate) fn welcome(&mut self, key: Key, cx: &gpui::App) {
        let Some(role) = self.device(&key).map(|device| default_role(&device.os)) else { return };
        let name = self.shared.hello.lock().map(|hello| hello.name.clone()).unwrap_or_default();
        let turn = self.roster.invite(&wire::encode_key(&key), role, &name);
        self.follow(turn, None, cx);
    }

    pub fn set_role(&mut self, key: &str, role: Role, cx: &mut Context<Self>) -> Result<(), String> {
        let turn = self.roster.set_role(key, role)?;
        self.follow(turn, None, cx);
        cx.notify();
        Ok(())
    }

    pub fn throw_out(&mut self, key: &Key, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.device(key).is_some_and(|device| device.member) {
            self.forget(key, cx);
            return Ok(());
        }
        let turn = self.roster.remove(&wire::encode_key(key))?;
        self.follow(turn, None, cx);
        cx.notify();
        Ok(())
    }

    pub fn remove_for_good(&mut self, cx: &mut Context<Self>) {
        let turn = self.roster.remove_for_good();
        self.follow(turn, None, cx);
        self.save();
        cx.notify();
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        let turn = self.roster.leave();
        self.follow(turn, None, cx);
        cx.notify();
    }

    pub fn dismiss_lost(&mut self, cx: &mut Context<Self>) {
        self.roster.dismiss_lost();
        self.added = None;
        self.save();
        cx.notify();
    }

    pub(crate) fn visited(&mut self, connection: Connection, greeting: Vec<Gossip>, cx: &gpui::App) {
        let Connection { id, key, outbox, .. } = connection;
        for words in greeting {
            outbox.send(&Message::Network(words));
        }
        let (visit, since, timers) = (outbox.clone(), Instant::now(), cx.background_executor().clone());
        cx.background_executor()
            .spawn(async move {
                while !visit.lapsed(since, VISIT) {
                    timers.timer(VISIT).await;
                }
                visit.close();
            })
            .detach();
        self.visitors.insert(id, (key, outbox));
    }

    pub(crate) fn tell(&self, except: Option<u64>) {
        let Some(gossip) = self.roster.gossip() else { return };
        for (key, online) in self.online.iter().filter(|(_, online)| Some(online.conn) != except) {
            if self.device(key).is_some_and(|device| device.member) {
                online.outbox.send(&Message::Network(gossip.clone()));
            }
        }
    }

    pub(crate) fn hear(&mut self, conn: u64, key: Key, gossip: Gossip, cx: &gpui::App) {
        let turn = self.roster.hear(&wire::encode_key(&key), gossip);
        self.follow(turn, Some(conn), cx);
    }

    pub(crate) fn follow(&mut self, turn: Turn, from: Option<u64>, cx: &gpui::App) {
        let visitor = from.and_then(|conn| self.visitors.get(&conn)).map(|(_, outbox)| outbox.clone());
        let online = self.online.values().find(|online| Some(online.conn) == from).map(|online| online.outbox.clone());
        let sender = visitor.or(online);
        if let (Some(answer), Some(sender)) = (turn.answer, &sender) {
            sender.send(&Message::Network(answer));
        }
        if turn.changed || turn.learned {
            self.tell(from);
            if let Ok(mut hello) = self.shared.hello.lock() {
                self.roster.describe(&mut hello);
            }
        }
        for device in &turn.gone {
            let Some(key) = device.public() else { continue };
            if let Some(online) = self.online.get(&key)
                && let Some(words) = self.roster.parting(&device.key)
            {
                online.outbox.send(&Message::Network(words));
            }
            self.drop_computer(&key, cx);
        }
        if let Some(sender) = sender.filter(|_| turn.close) {
            from.and_then(|conn| self.visitors.remove(&conn));
            close_after(sender, FLUSH, cx);
        }
        if turn.note.is_some() {
            self.note = turn.note;
        }
        if let Some(added) = turn.added {
            self.added = Some(format!("{added} If that was not you, remove it in the settings."));
        }
        if turn.changed || turn.learned {
            self.save();
            self.dial();
        }
    }
}

pub(crate) fn close_after(outbox: Outbox, wait: Duration, cx: &gpui::App) {
    let waiting = cx.background_executor().timer(wait);
    cx.background_executor()
        .spawn(async move {
            waiting.await;
            outbox.close();
        })
        .detach();
}

impl Home {
    pub fn role_menu(&self, key: String, os: String, name: &str, cx: &Context<Self>) -> Sheet {
        let link = self.link.read(cx);
        let (current, choices) = (link.listed(&key), link.role_choices(&key, &os));
        let steps = if choices.len() < Role::choices(&os).len() { link.roster.steps(&key) } else { Vec::new() };
        let items = choices
            .into_iter()
            .map(|role| {
                let key = key.clone();
                let label = format!("{} {}", icons::checkbox(current == Some(role)), role.label());
                let along = link.roster.takes_along(&key, Some(role));
                let change = move |home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
                    if let Err(reason) = home.link.update(cx, |link, cx| link.set_role(&key, role, cx)) {
                        home.say(reason);
                    }
                };
                match along {
                    Some(along) => {
                        let ask = ask_first(format!("Change the role to {}?", role.label()), along, "Change", change);
                        action(label, move |home, window, cx| ask(home, window, cx))
                    }
                    None => action(label, change),
                }
            })
            .chain(steps.into_iter().map(Item::Note))
            .chain([Item::Header("It counts for the whole network".into())])
            .collect();
        Sheet::Menu { title: format!("What does {name} do?"), items }
    }

    pub fn role_row(&self, key: String, os: String, name: String, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let link = self.link.read(cx);
        let role = link.listed(&key);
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
        let link = self.link.read(cx);
        let (roster, lost) = (&link.roster, link.roster.lost.as_ref());
        let text = roster.line().or_else(|| link.added.clone())?;
        let doubts = roster.doubt().is_some();
        let offers = lost.is_some_and(|lost| roster.network.is_none() || !lost.devices.is_empty());
        let buttons = div()
            .flex()
            .gap(px(8.0))
            .children(doubts.then(|| {
                ui::secondary("lost-remove", icons::UPLINK, "Remove", theme)
                    .flex_1()
                    .on_click(cx.listener(|home, _, _, cx| home.link.update(cx, |link, cx| link.remove_for_good(cx))))
            }))
            .children(offers.then(|| {
                ui::secondary("lost-again", icons::UPLINK, "Add again", theme).flex_1().on_click(cx.listener(
                    |home, _, window, cx| {
                        home.dismiss();
                        home.go(Screen::Pair, window, cx)
                    },
                ))
            }))
            .child(
                ui::secondary("lost-dismiss", icons::CLOSE, "Dismiss", theme)
                    .flex_1()
                    .on_click(cx.listener(|home, _, _, cx| home.link.update(cx, |link, cx| link.dismiss_lost(cx)))),
            );
        let note = div().flex().flex_col().gap(px(10.0)).px(px(16.0)).py(px(12.0));
        let note = note.border_b_1().border_color(theme.border).bg(theme.surface);
        Some(note.child(div().text_color(theme.orange).child(text)).child(buttons).into_any_element())
    }

    pub fn doubt_note(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let doubt = self.link.read(cx).roster.doubt()?;
        let note = div().flex().flex_col().gap(px(10.0)).px(px(16.0)).py(px(12.0));
        let remove = ui::secondary("doubt-remove", icons::UPLINK, "Remove", theme)
            .on_click(cx.listener(|home, _, _, cx| home.link.update(cx, |link, cx| link.remove_for_good(cx))));
        let text = div().text_color(theme.orange).child(format!("{doubt} {DOUBT}"));
        Some(note.child(text).child(remove).into_any_element())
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
            .roster
            .devices
            .iter()
            .filter_map(|device| {
                let key = device.public()?;
                let about = link.role_of(device).map_or("Paired only with this phone", Role::label);
                Some((key, device.name.clone(), device.os.clone(), about, link.online.contains_key(&key)))
            })
            .collect();
        let joined = link.roster.network.is_some();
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
