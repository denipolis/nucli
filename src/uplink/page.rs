use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, Context, IntoElement, ParentElement, PromptLevel, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};
use serde_json::Value;

use super::devices::{Access, Device};
use super::wire::{self, Key};
use super::{Uplink, invite};
use crate::icons;
use crate::menu;
use crate::settings;
use crate::settings_list::Setting;
use crate::settings_view::row::{self, Press, Row, Sheet, act, icon, segments, switch};
use crate::settings_view::{Blank, field};
use crate::theme::Theme;
use crate::window::WorkspaceView;

type Toggle = Rc<dyn Fn(bool, &mut App)>;

fn with_uplink(cx: &mut App, change: impl FnOnce(&mut Uplink, &mut Context<Uplink>)) {
    if let Some(uplink) = super::uplink(cx) {
        uplink.update(cx, change);
    }
}

pub(super) fn qr(text: &str, module: f32, theme: &Theme) -> Option<AnyElement> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let quiet = 4;
    let side = (width + quiet * 2) as f32 * module;
    let (dark, light) = if theme.dark { (theme.background, theme.text) } else { (theme.text, theme.background) };
    let element = canvas(
        |_, _, _| {},
        move |bounds: Bounds<gpui::Pixels>, _, window, _| {
            window.paint_quad(fill(bounds, light));
            for (index, color) in colors.iter().enumerate() {
                if *color == qrcode::Color::Dark {
                    let (x, y) = ((index % width + quiet) as f32, (index / width + quiet) as f32);
                    let origin = point(bounds.origin.x + px(x * module), bounds.origin.y + px(y * module));
                    window.paint_quad(fill(Bounds::new(origin, size(px(module), px(module))), dark));
                }
            }
        },
    )
    .w(px(side))
    .h(px(side))
    .flex_none();
    Some(element.into_any_element())
}

fn forget(key: Key, name: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Forget {name}?"),
        Some("It loses access to this device right away and must be paired again to reconnect."),
        &["Forget", "Cancel"],
        cx,
    );
    cx.spawn(async move |_, cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| with_uplink(cx, |uplink, cx| uplink.forget(&key, cx)));
        }
    })
    .detach();
}

fn state(device: &Device, key: &Key, uplink: &Uplink, theme: &Theme) -> (String, gpui::Hsla) {
    let link = uplink.links.get(key);
    match (device.blocked, link) {
        (true, _) => ("Blocked".into(), theme.red),
        (false, Some(link)) => {
            let mut text = format!("Online, {}", link.address);
            let watching = uplink.watched_count(key);
            if watching > 0 {
                text.push_str(&format!(", watches {watching} of your tabs"));
            }
            match link.hello.mismatch() {
                Some(mismatch) => (format!("{text}. {mismatch}"), theme.orange),
                None => (text, theme.green),
            }
        }
        (false, None) => {
            let mut text = format!("Offline, {}", super::sidebar::seen(device));
            if let Some(error) = uplink.dial_error(key) {
                text.push_str(&format!(". {error}"));
            }
            (text, theme.faint)
        }
    }
}

fn unfold(view: &mut WorkspaceView, id: &str, cx: &mut Context<WorkspaceView>) {
    if let Some(page) = &mut view.settings {
        page.device = page.device.take().is_none_or(|open| open != id).then(|| id.to_string());
    }
    cx.notify();
}

fn device_menu(device: &Device, key: Key, linked: bool) -> impl Fn(&App) -> Vec<menu::Item> + 'static {
    let (name, blocked) = (device.name.clone(), device.blocked);
    move |_| {
        let mut items = Vec::new();
        if linked {
            items.push(menu::action(format!("{} Disconnect", icons::CLOSE), move |_, _, cx| {
                with_uplink(cx, |uplink, cx| uplink.disconnect(&key, cx))
            }));
        }
        let block = if blocked { "Unblock" } else { "Block" };
        items.push(menu::action(format!("{} {block}", icons::LOCK), move |_, _, cx| {
            with_uplink(cx, |uplink, cx| uplink.set_blocked(&key, !blocked, cx))
        }));
        items.push(menu::copy(format!("{} Copy fingerprint", icons::COPY), wire::fingerprint(&key)));
        items.push(menu::Item::Separator);
        let name = name.clone();
        items.push(menu::action(format!("{} Forget…", icons::TRASH), move |_, window, cx| {
            forget(key, &name, window, cx)
        }));
        items
    }
}

fn details(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    row_id: &SharedString,
    device: &Device,
    key: Key,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = sheet.theme.clone();
    let blank = Blank {
        row: row_id,
        id: format!("{row_id}.addresses").into(),
        text: device.manual.join(", "),
        placeholder: "Names or addresses with commas between",
        multiline: false,
    };
    let save = move |text: String, cx: &mut App| {
        let addresses: Vec<String> =
            text.split([',', ' ']).map(str::trim).filter(|item| !item.is_empty()).map(String::from).collect();
        with_uplink(cx, |uplink, cx| uplink.set_manual(&key, addresses, cx));
    };
    let input = field(view, sheet, blank, save, window, cx);
    let line = |label: &'static str| {
        div()
            .flex()
            .items_center()
            .child(div().flex_none().w(px(sheet.grid.name - 12.0)).text_color(theme.faint).child(label))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            line("Also reach it at").children(input.map(|input| row::field(&input, sheet.grid.field, false, &theme))),
        )
        .child(line("Fingerprint").child(div().text_color(theme.muted).child(wire::fingerprint(&key))))
        .into_any_element()
}

fn device_row(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    device: &Device,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let (Some(key), Some(entity)) = (device.public(), super::uplink(cx)) else { return };
    let theme = sheet.theme.clone();
    let uplink = entity.read(cx);
    let (note, color) = state(device, &key, uplink, &theme);
    let linked = uplink.links.contains_key(&key);
    let open = view.settings.as_ref().is_some_and(|page| page.device.as_deref() == Some(device.key.as_str()));
    let id = SharedString::from(format!("device-{}", device.key));
    let set = move |access: Access, cx: &mut App| with_uplink(cx, |uplink, cx| uplink.set_access(&key, access, cx));
    let control = segments(
        &id,
        [("Control", Access::Control), ("Watch", Access::View)]
            .map(|(label, access)| (SharedString::from(label), device.access == access)),
        false,
        move |index, _, cx| set(if index == 0 { Access::Control } else { Access::View }, cx),
        &theme,
    );
    let (glyph, tip) = if open { (icons::CHEVRON_DOWN, "Less") } else { (icons::CHEVRON_RIGHT, "Details") };
    let toggle = device.key.clone();
    let chevron = icon("details", glyph, tip, &theme).on_click(cx.listener({
        let toggle = toggle.clone();
        move |view, _, _, cx| unfold(view, &toggle, cx)
    }));
    let mut row = Row::new(id.clone(), device.name.clone(), control)
        .glyph(icons::os(&device.os), if linked { theme.accent } else { theme.faint })
        .warn(note, color)
        .icon(chevron)
        .menu(device_menu(device, key, linked))
        .act(act(move |press, view, _, cx| match press {
            Press::Less => set(Access::Control, cx),
            Press::More => set(Access::View, cx),
            _ => unfold(view, &toggle, cx),
        }));
    if open {
        row = row.block(details(view, sheet, &id, device, key, window, cx));
    }
    sheet.push(row, cx);
}

fn shared_tabs(cx: &App) -> (usize, usize) {
    let store = crate::store::store(cx).read(cx);
    let (mut total, mut shared) = (0, 0);
    for workspace in store.workspaces.iter().filter(|workspace| !workspace.closed) {
        for project in workspace.all_projects() {
            for id in project.tabs.iter().chain(&project.terminals) {
                if store.session(id).is_some() {
                    total += 1;
                    shared += usize::from(super::shared(id, cx));
                }
            }
        }
    }
    (shared, total)
}

pub fn render(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let Some(entity) = super::uplink(cx) else { return };
    let uplink = entity.read(cx);
    let config = settings::get(cx).uplink.clone();
    if !config.enabled {
        sheet.text(
            "Work on this computer from your phone or another computer. Pair two devices once, then they connect directly to each other over your local or private network. Nothing goes through a server, every connection is encrypted, and you choose which tabs are shared and whether a device may type into them.",
            theme.muted,
        );
        return;
    }
    match (&uplink.error, uplink.port()) {
        (Some(error), _) => sheet.text(error.clone(), theme.red),
        (None, Some(_)) => {
            let (shared, total) = shared_tabs(cx);
            let online = format!("{} of {} devices online", uplink.links.len(), uplink.devices.len());
            sheet.text(format!("{online}, {shared} of {total} open tabs shared"), theme.muted);
        }
        (None, None) => {
            let mark = crate::ui::loading("uplink-starting", "Starting", &theme);
            sheet.place("uplink-starting", div().pl(px(12.0)).py(px(4.0)).child(mark));
        }
    }
    if let Some(note) = &uplink.note {
        sheet.text(note.clone(), theme.orange);
    }
    let devices = uplink.devices.clone();
    let connect = icon("uplink-add", icons::ADD, "Connect a device", &theme)
        .on_click(cx.listener(|view, _, window, cx| super::pairing::show(view, window, cx)));
    sheet.heading("Devices", vec![connect.into_any_element()]);
    if devices.is_empty() {
        sheet.text("None yet. Add a phone or another computer with the plus.", theme.muted);
    }
    for device in &devices {
        device_row(view, sheet, device, window, cx);
    }
}

pub fn networks(sheet: &mut Sheet, setting: &'static Setting, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let Some(entity) = super::uplink(cx) else { return };
    let uplink = entity.read(cx);
    let excluded = settings::get(cx).uplink.excluded_networks.clone();
    let mut networks: Vec<(String, Option<String>)> = uplink
        .port()
        .map(invite::networks)
        .unwrap_or_default()
        .into_iter()
        .map(|(name, address)| (name, Some(address)))
        .collect();
    let missing: Vec<String> =
        excluded.iter().filter(|name| !networks.iter().any(|(known, _)| known == *name)).cloned().collect();
    networks.extend(missing.into_iter().map(|name| (name, None)));
    let fingerprint = wire::fingerprint(uplink.identity());
    let control = div()
        .flex()
        .gap(px(8.0))
        .child(div().text_color(theme.green).child(icons::LOCK))
        .child(div().text_color(theme.muted).child(fingerprint));
    if !sheet.searching {
        let row = Row::new("fingerprint", "Fingerprint", control).help("Your other devices show it for this computer");
        sheet.push(row, cx);
    }
    sheet.heading("Networks it can be reached on", Vec::new());
    if networks.is_empty() {
        sheet.text("No network address found", theme.muted);
    }
    for (index, (name, address)) in networks.into_iter().enumerate() {
        let on = !excluded.contains(&name);
        let toggle: Toggle = Rc::new({
            let name = name.clone();
            move |on, cx| {
                settings::refresh(cx);
                let mut excluded = settings::get(cx).uplink.excluded_networks.clone();
                excluded.retain(|item| *item != name);
                if !on {
                    excluded.push(name.clone());
                }
                settings::set(None, &setting.path(), Value::from(excluded), cx);
            }
        });
        let (click, keys, back) = (toggle.clone(), toggle.clone(), toggle);
        let id = format!("network-{index}");
        let control =
            switch(format!("{id}-switch"), on, !on, sheet.grid, &theme).on_click(move |_, _, cx| click(!on, cx));
        let row = Row::new(id, address.unwrap_or_else(|| "Not connected".into()), control)
            .note(name)
            .help("Off: connections from this network are refused and this computer is not announced there")
            .act(act(move |press, _, _, cx| {
                keys(
                    match press {
                        Press::Less => false,
                        Press::More => true,
                        _ => !on,
                    },
                    cx,
                )
            }))
            .when(!on, |row| row.changed("Default: On", move |_, _, cx| back(true, cx)));
        sheet.push(row, cx);
    }
}
