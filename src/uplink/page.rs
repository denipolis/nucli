use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, Context, InteractiveElement, IntoElement, ParentElement, PromptLevel, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};
use serde_json::Value;

use super::devices::{Access, Device};
use super::network::Role;
use super::roster::DOUBT;
use super::wire::{self, Key};
use super::{Uplink, invite, sharing};
use crate::icons;
use crate::menu;
use crate::settings;
use crate::settings_list::Setting;
use crate::settings_view::row::{self, Press, Row, Sheet, act, button, icon, segments, switch};
use crate::settings_view::{Blank, field};
use crate::theme::Theme;
use crate::window::WorkspaceView;

const PICK: f32 = 248.0;

type Toggle = Rc<dyn Fn(bool, &mut App)>;

pub(super) fn with_uplink(cx: &mut App, change: impl FnOnce(&mut Uplink, &mut Context<Uplink>)) {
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

fn remove(key: Key, name: &str, member: bool, workspace: String, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let along = super::uplink(cx).and_then(|uplink| uplink.read(cx).roster.takes_along(&wire::encode_key(&key), None));
    let (title, detail, button) = match member {
        true => (
            format!("Remove {name} from the network?"),
            "Every computer of the network drops it at once, those that are off now as soon as they are back. It needs to be added again to come back.",
            "Remove",
        ),
        false => (
            format!("Forget {name}?"),
            "It loses access to this device right away and must be added again to reconnect.",
            "Forget",
        ),
    };
    let detail = along.map_or_else(|| detail.to_string(), |along| format!("{detail} {along}"));
    let answer = window.prompt(PromptLevel::Warning, &title, Some(&detail), &[button, "Cancel"], cx);
    cx.spawn(async move |_, cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| {
                let Some(uplink) = super::uplink(cx) else { return };
                if let Err(reason) = uplink.update(cx, |uplink, cx| uplink.remove_member(&key, cx)) {
                    crate::actions::alert(&workspace, "It stays in the network", reason, cx);
                }
            });
        }
    })
    .detach();
}

fn leave(window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let last = super::uplink(cx).is_some_and(|uplink| {
        let uplink = uplink.read(cx);
        uplink.roster.network.as_ref().is_some_and(|network| network.last_controller(uplink.me()))
    });
    if last {
        let detail = "Nothing else controls the network. Let another device control it first, or remove the others.";
        let answer = window.prompt(PromptLevel::Info, "This computer cannot leave", Some(detail), &["OK"], cx);
        cx.spawn(async move |_, _| answer.await).detach();
        return;
    }
    let detail = "It loses the other computers and they lose it, until it is added again.";
    let answer = window.prompt(PromptLevel::Warning, "Leave the network?", Some(detail), &["Leave", "Cancel"], cx);
    cx.spawn(async move |_, cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| with_uplink(cx, |uplink, cx| uplink.leave(cx)));
        }
    })
    .detach();
}

fn set_role(workspace: &str, key: &str, role: Role, cx: &mut App) {
    let Some(uplink) = super::uplink(cx) else { return };
    if let Err(reason) = uplink.update(cx, |uplink, cx| uplink.set_role(key, role, cx)) {
        crate::actions::alert(workspace, "The role stays", reason, cx);
    }
}

fn choose_role(view: &WorkspaceView, key: String, role: Role, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    let along = super::uplink(cx).and_then(|uplink| uplink.read(cx).roster.takes_along(&key, Some(role)));
    let Some(along) = along else { return cx.defer(move |cx| set_role(&workspace, &key, role, cx)) };
    let title = format!("Change the role to {}?", role.label());
    let answer = window.prompt(PromptLevel::Warning, &title, Some(&along), &["Change", "Cancel"], cx);
    cx.spawn(async move |_, cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| set_role(&workspace, &key, role, cx));
        }
    })
    .detach();
}

fn role_menu(key: String, os: String, current: Role) -> impl Fn(&App) -> Vec<menu::Item> + 'static {
    move |cx| {
        let Some(uplink) = super::uplink(cx) else { return Vec::new() };
        let choices = uplink.read(cx).role_choices(&key, &os);
        let item = |&role: &Role| {
            let (key, label) = (key.clone(), format!("{} {}", icons::checkbox(role == current), role.label()));
            menu::action(label, move |view: &mut WorkspaceView, window, cx| {
                choose_role(view, key.clone(), role, window, cx)
            })
        };
        let mut items: Vec<menu::Item> = choices.iter().map(item).collect();
        if choices.len() < Role::choices(&os).len() {
            items.extend(uplink.read(cx).roster.steps(&key).into_iter().map(|step| menu::Item::Header(step.into())));
        }
        items
    }
}

pub(super) fn pick(
    id: &SharedString,
    label: &'static str,
    items: impl Fn(&App) -> Vec<menu::Item> + 'static,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    row::frame(PICK, theme)
        .id(SharedString::from(format!("{id}-role")))
        .flex()
        .gap(px(8.0))
        .hover(|style| style.border_color(theme.muted))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(div().flex_none().text_color(theme.muted).child(icons::CHEVRON_DOWN))
        .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
            let items = items(cx);
            view.open_menu(event.position(), items, cx);
        }))
        .into_any_element()
}

fn state(device: &Device, key: &Key, uplink: &Uplink, theme: &Theme) -> (String, gpui::Hsla) {
    let link = uplink.links.get(key);
    match (device.blocked, link) {
        (true, _) => ("Blocked".into(), theme.red),
        (false, Some(link)) => {
            let mut text = format!("Online, {}", link.address);
            let watching = uplink.watched_count(key);
            if watching > 0 {
                text.push_str(&format!(", shows {watching} of your tabs"));
            }
            match link.hello.mismatch() {
                Some(mismatch) => (format!("Online, {mismatch}. {}", link.address), theme.orange),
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

fn device_menu(
    device: &Device,
    key: Key,
    linked: bool,
    role: Option<Role>,
) -> impl Fn(&App) -> Vec<menu::Item> + 'static {
    let (name, blocked, member) = (device.name.clone(), device.blocked, device.member);
    let roles = role.map(|role| role_menu(device.key.clone(), device.os.clone(), role));
    move |cx| {
        let mut items = roles.as_ref().map(|roles| roles(cx)).unwrap_or_default();
        if !items.is_empty() {
            items.push(menu::Item::Separator);
        }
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
        let label = if member { "Remove from the network…" } else { "Forget…" };
        items.push(menu::action(format!("{} {label}", icons::TRASH), move |view, window, cx| {
            remove(key, &name, member, view.workspace.clone(), window, cx)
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
    let role = uplink.role_of(device);
    let set = move |access: Access, cx: &mut App| {
        if role.is_none() {
            with_uplink(cx, |uplink, cx| uplink.set_access(&key, access, cx))
        }
    };
    let control = match role {
        Some(role) => pick(&id, role.label(), role_menu(device.key.clone(), device.os.clone(), role), &theme, cx),
        None => segments(
            &id,
            [("Control", Access::Control), ("Watch", Access::View)]
                .map(|(label, access)| (SharedString::from(label), device.access == access)),
            false,
            move |index, _, cx| set(if index == 0 { Access::Control } else { Access::View }, cx),
            &theme,
        )
        .into_any_element(),
    };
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
        .menu(device_menu(device, key, linked, role))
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
            "Uplink joins your computers and phones into one network. Add a device once, and every computer knows it: open projects of any computer in this window, start agents there, and work on all of it from your phone. The devices talk directly to each other over your local or private network, encrypted and without a server.",
            theme.muted,
        );
        return;
    }
    match (&uplink.error, uplink.port()) {
        (Some(error), _) => sheet.text(error.clone(), theme.red),
        (None, Some(_)) => {
            let (shared, total) = shared_tabs(cx);
            let online = format!("{} of {} other devices online", uplink.links.len(), uplink.roster.devices.len());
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
    let (members, outside): (Vec<Device>, Vec<Device>) =
        uplink.roster.devices.clone().into_iter().partition(|device| device.member);
    let (own, joined) = (uplink.role(), uplink.roster.network.is_some() && !members.is_empty());
    let plan = uplink.plan.clone();
    let (me, doubt) = (uplink.me().to_string(), uplink.roster.doubt());
    let connect = icon("uplink-add", icons::ADD, "Add a device to the network", &theme)
        .on_click(cx.listener(|view, _, window, cx| super::pairing::show(view, window, cx)));
    sheet.heading("Network", vec![connect.into_any_element()]);
    if joined {
        let id = SharedString::from("network-here");
        let control = pick(&id, own.label(), role_menu(me, std::env::consts::OS.into(), own), &theme, cx);
        let row = Row::new(id, config.device_name(), control)
            .glyph(icons::os(std::env::consts::OS), theme.accent)
            .warn("This computer", theme.green)
            .menu(|_| {
                vec![menu::action(format!("{} Leave the network…", icons::CLOSE), |_, window, cx| leave(window, cx))]
            });
        sheet.push(row, cx);
    } else {
        sheet.text("This computer is alone. Add a phone or another computer with the plus.", theme.muted);
    }
    for device in &members {
        device_row(view, sheet, device, window, cx);
    }
    if let Some(doubt) = doubt {
        sheet.text(format!("{doubt} {DOUBT}"), theme.orange);
        let button = button("network-doubt-remove", "Remove", &theme)
            .on_click(|_, _, cx| with_uplink(cx, |uplink, cx| uplink.remove_for_good(cx)));
        let row = Row::new("network-doubt", "Left open", button).act(act(|press, _, _, cx| {
            if press == Press::Open {
                with_uplink(cx, |uplink, cx| uplink.remove_for_good(cx));
            }
        }));
        sheet.push(row, cx);
    }
    if outside.is_empty() {
        return;
    }
    if let Some(plan) = plan {
        sheet.heading("Join them into one network", Vec::new());
        return super::outside::question(sheet, plan, cx);
    }
    let all = icon("uplink-invite", icons::CHECK, "Join them into one network", &theme)
        .on_click(cx.listener(|_, _, _, cx| with_uplink(cx, |uplink, cx| uplink.plan_join(cx))));
    sheet.heading("Paired before the network", vec![all.into_any_element()]);
    sheet.text(
        match outside.iter().any(|device| device.invited.is_some()) {
            true => "They join as soon as they are online with this version of Nucli.",
            false => "They work as before, each only with this computer. The check shows what each of them would do in the network, before anything changes.",
        },
        theme.muted,
    );
    let devices = outside;
    for device in &devices {
        device_row(view, sheet, device, window, cx);
    }
}

fn fingerprint(sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    let Some(uplink) = super::uplink(cx) else { return };
    let control = div()
        .flex()
        .gap(px(8.0))
        .child(div().text_color(sheet.theme.green).child(icons::LOCK))
        .child(div().text_color(sheet.theme.muted).child(wire::fingerprint(uplink.read(cx).identity())));
    let row = Row::new("fingerprint", "Fingerprint", control).help("Your other devices show it for this computer");
    sheet.push(row, cx);
}

fn share_row(
    sheet: &mut Sheet,
    id: String,
    name: String,
    (glyph, color): (&'static str, gpui::Hsla),
    on: bool,
    set: Toggle,
    cx: &mut Context<WorkspaceView>,
) {
    let (click, keys) = (set.clone(), set);
    let control = switch(format!("{id}-switch"), on, !on, sheet.grid, &sheet.theme.clone())
        .on_click(move |_, _, cx| click(!on, cx));
    let row = Row::new(SharedString::from(id), name, control).glyph(glyph, color).inset(glyph == icons::FOLDER).act(
        act(move |press, _, _, cx| {
            keys(
                match press {
                    Press::Less => false,
                    Press::More => true,
                    _ => !on,
                },
                cx,
            )
        }),
    );
    sheet.push(row, cx);
}

type Shown = (String, String, Option<bool>, Vec<(PathBuf, String, Option<gpui::Hsla>, bool)>);

fn shown(sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let default = settings::get(cx).uplink.share;
    let workspaces: Vec<Shown> = {
        let store = crate::store::store(cx).read(cx);
        let project = |state: &crate::store::Workspace, project: &crate::store::Project| {
            let color = project.color.map(|color| color.color(theme.dark));
            let on = sharing::shares([state.uplink, project.uplink], default);
            (project.path.clone(), project.display_name(), color, on)
        };
        let own = store.workspaces.iter();
        own.map(|state| {
            let projects = state.projects.iter().map(|item| project(state, item)).collect();
            (state.id.clone(), state.name.clone(), state.uplink, projects)
        })
        .collect()
    };
    sheet.heading("What your other devices see", Vec::new());
    sheet.text(
        "They open only what is open here: a workspace with its projects, or one project of it. What is off does not show up there, but this hides it and does not protect it: a device that controls this computer still reads the files, for example in a terminal.",
        theme.muted,
    );
    for (id, name, mark, projects) in workspaces {
        let (workspace, on) = (id.clone(), sharing::shares([mark], default));
        let set: Toggle = Rc::new(move |on, cx| crate::actions::set_workspace_shared(&workspace, on, cx));
        share_row(sheet, format!("shown-{id}"), name, (icons::WINDOW, theme.muted), on, set, cx);
        for (path, name, color, on) in projects.into_iter().filter(|_| mark != Some(false)) {
            let (row, workspace) = (format!("shown-{id}-{}", path.display()), id.clone());
            let set: Toggle = Rc::new(move |on, cx| crate::actions::set_project_shared(&workspace, &path, on, cx));
            share_row(sheet, row, name, (icons::FOLDER, color.unwrap_or(theme.accent)), on, set, cx);
        }
    }
}

pub fn networks(sheet: &mut Sheet, setting: &'static Setting, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    let Some(entity) = super::uplink(cx) else { return };
    if !sheet.searching {
        fingerprint(sheet, cx);
    }
    shown(sheet, cx);
    let uplink = entity.read(cx);
    let excluded = settings::get(cx).uplink.excluded_networks.clone();
    let networks = uplink.port().map(invite::networks).unwrap_or_default();
    sheet.heading("Networks it can be reached on", Vec::new());
    if networks.is_empty() {
        sheet.text("Not connected to a network", theme.muted);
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
        let row = Row::new(id, address, control)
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
