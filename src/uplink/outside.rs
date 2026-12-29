use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};

use super::devices::{Access, Device};
use super::network::{self, Role};
use super::wire::Key;
use super::{Uplink, lost, page, pairing};
use crate::settings_list::Page;
use crate::settings_view::row::{Row, Sheet, button};
use crate::window::WorkspaceView;
use crate::{icons, menu, ui};

pub type Plan = Vec<(String, Option<Role>)>;

impl Uplink {
    pub fn outside(&self) -> impl Iterator<Item = &Device> {
        self.roster.devices.iter().filter(|device| !device.member && !device.blocked)
    }

    pub(super) fn lets_in(&self, key: &Key, os: &str) -> Option<bool> {
        if network::phone(os) {
            return Some(true);
        }
        Some(self.links.get(key)?.catalog.as_ref()?.control)
    }

    pub fn joins(&self, device: &Device) -> Result<(), String> {
        let name = &device.name;
        let key = device.public().ok_or("This device has no key.")?;
        match self.lets_in(&key, &device.os) {
            Some(true) => Ok(()),
            Some(false) => Err(format!("{name} lets this computer only watch. Add this computer from {name}.")),
            None => Err(format!("{name} has to be online to join.")),
        }
    }

    pub fn plan_join(&mut self, cx: &mut Context<Self>) {
        let waits = self.outside().filter(|device| device.invited.is_none());
        let first = |device: &Device| self.joins(device).is_ok().then(|| network::first_role(device));
        self.plan = Some(waits.map(|device| (device.key.clone(), first(device))).collect());
        cx.notify();
    }

    pub fn plan_role(&mut self, key: &str, role: Option<Role>, cx: &mut Context<Self>) {
        let planned = self.plan.iter_mut().flatten().find(|(known, _)| known == key);
        planned.into_iter().for_each(|(_, known)| *known = role);
        cx.notify();
    }

    pub fn drop_plan(&mut self, cx: &mut Context<Self>) {
        self.plan = None;
        cx.notify();
    }

    pub fn join_planned(&mut self, cx: &mut Context<Self>) {
        let mut refused = Vec::new();
        for (key, role) in self.plan.take().unwrap_or_default() {
            let Some(role) = role else { continue };
            let Some(device) = self.outside().find(|device| device.key == key).cloned() else { continue };
            match (self.joins(&device), device.public()) {
                (Ok(()), Some(key)) => self.invite(&key, role, cx),
                (reason, _) => refused.extend(reason.err()),
            }
        }
        if !refused.is_empty() {
            self.note = Some(refused.join(" "));
        }
        cx.notify();
    }

    fn apart(&self) -> Vec<String> {
        let waits = self.outside().filter(|device| device.invited.is_none() && !device.apart);
        let waits: Vec<&Device> = waits.collect();
        match waits.iter().any(|device| self.joins(device).is_ok()) {
            true => waits.into_iter().map(|device| device.name.clone()).collect(),
            false => Vec::new(),
        }
    }

    fn keep_apart(&mut self, cx: &mut Context<Self>) {
        let waits = self.roster.devices.iter_mut().filter(|device| !device.member && !device.blocked);
        waits.for_each(|device| device.apart = true);
        self.save(cx);
    }

    fn meaning(&self) -> Vec<String> {
        let plan = self.plan.iter().flatten();
        let planned =
            plan.filter_map(|(key, role)| Some((self.outside().find(|device| device.key == *key)?, (*role)?)));
        let planned: Vec<(&Device, Role)> = planned.collect();
        let members = self.roster.devices.iter().filter(|device| device.member);
        let members = members.filter_map(|device| Some((device, self.role_of(device)?, false)));
        let all: Vec<(&Device, Role, bool)> =
            planned.iter().map(|(device, role)| (*device, *role, true)).chain(members).collect();
        let mut lines = Vec::new();
        for (device, _, new) in all.iter().filter(|(_, role, _)| role.open()) {
            let others = all
                .iter()
                .filter(|(other, role, fresh)| other.key != device.key && role.controls() && (*new || *fresh));
            let others: Vec<&str> = others.map(|(other, ..)| other.name.as_str()).collect();
            if !others.is_empty() {
                lines.push(format!("{} will also work on {}.", names(&others), device.name));
            }
        }
        for (device, role) in &planned {
            match (device.access, role.controls(), role) {
                (Access::View, true, _) => {
                    lines.push(format!("{} will work on this computer, so far it only watches.", device.name))
                }
                (Access::Control, false, _) => {
                    lines.push(format!("{} will no longer work on this computer.", device.name))
                }
                (_, _, Role::Controlled) => lines.push(format!("{} will no longer see this computer.", device.name)),
                _ => {}
            }
        }
        lines
    }
}

fn names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [name] => name.to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

pub(super) fn strip(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let link = super::uplink(cx).filter(|_| Uplink::enabled(cx))?;
    let apart = link.read(cx).apart();
    let alone: Vec<&str> = apart.iter().map(String::as_str).collect();
    let theme = ui::theme_of(Some(&view.workspace), cx);
    let text = match alone.len() {
        0 => return None,
        1 => format!("{} knows only this computer. Join them into one network.", names(&alone)),
        _ => format!("{} know only this computer. Join them into one network.", names(&alone)),
    };
    let look = pairing::primary("uplink-outside-look", "Look", &theme).on_click(cx.listener(|view, _, window, cx| {
        page::with_uplink(cx, |uplink, cx| uplink.plan_join(cx));
        crate::settings_view::show(view, Some(Page::Uplink), window, cx);
    }));
    let close =
        div().id("uplink-outside-close").on_click(move |_, _, cx| link.update(cx, |uplink, cx| uplink.keep_apart(cx)));
    Some(lost::line("uplink-outside".into(), text, vec![look.into_any_element()], close, &theme))
}

fn choices(key: String, os: String, current: Option<Role>) -> impl Fn(&App) -> Vec<menu::Item> + 'static {
    move |_| {
        let item = |role: Option<Role>| {
            let (key, label) = (key.clone(), role.map_or("Leave out", Role::label));
            menu::action(format!("{} {label}", icons::checkbox(role == current)), move |_, _, cx| {
                page::with_uplink(cx, |uplink, cx| uplink.plan_role(&key, role, cx))
            })
        };
        Role::choices(&os).iter().copied().map(Some).chain([None]).map(item).collect()
    }
}

pub(super) fn question(sheet: &mut Sheet, plan: Plan, cx: &mut Context<WorkspaceView>) {
    let Some(entity) = super::uplink(cx) else { return };
    let theme = sheet.theme.clone();
    let ready = plan.iter().any(|(_, role)| role.is_some());
    for (key, role) in plan {
        let uplink = entity.read(cx);
        let Some(device) = uplink.outside().find(|device| device.key == key).cloned() else { continue };
        let reason = uplink.joins(&device).err();
        let id = SharedString::from(format!("join-{key}"));
        let control = match &reason {
            Some(_) => div().text_color(theme.faint).child("Stays as it is").into_any_element(),
            None => {
                let label = role.map_or("Leave out", Role::label);
                page::pick(&id, label, choices(key, device.os.clone(), role), &theme, cx)
            }
        };
        let row = Row::new(id, device.name.clone(), control)
            .glyph(icons::os(&device.os), if role.is_some() { theme.accent } else { theme.faint });
        sheet.push(row.warn(reason.unwrap_or_default(), theme.orange), cx);
    }
    for line in entity.read(cx).meaning() {
        sheet.text(line, theme.muted);
    }
    let join = pairing::primary("uplink-join", "Join", &theme)
        .on_click(|_, _, cx| page::with_uplink(cx, |uplink, cx| uplink.join_planned(cx)));
    let cancel = button("uplink-join-cancel", "Cancel", &theme)
        .on_click(|_, _, cx| page::with_uplink(cx, |uplink, cx| uplink.drop_plan(cx)));
    let buttons = div().flex().gap(px(8.0)).pl(px(12.0)).py(px(6.0));
    sheet.place("uplink-join-buttons", buttons.children(ready.then_some(join)).child(cancel));
}
