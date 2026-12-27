use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use super::devices::Device;
use super::protocol::{Catalog, RemoteTab};
use super::sidebar::{open_workspace, seen, status_glyph};
use super::wire::Key;
use super::{Uplink, place, remote_actions};
use crate::menu::{self, Item};
use crate::palette::{self, Palette};
use crate::persist::Selected;
use crate::session::{Activity, Kind};
use crate::sidebar::matches;
use crate::theme::Theme;
use crate::window::WorkspaceView;
use crate::{icons, spinner, store, ui};

fn known(cx: &App) -> Vec<(Key, Device, Option<std::sync::Arc<Catalog>>)> {
    let Some(entity) = super::uplink(cx).filter(|_| Uplink::enabled(cx)) else { return Vec::new() };
    let uplink = entity.read(cx);
    let catalog = |key: &Key| uplink.links.get(key).and_then(|link| link.catalog.clone());
    uplink
        .computers()
        .into_iter()
        .filter_map(|device| Some((device.public()?, device.clone())))
        .map(|(key, device)| (key, device, catalog(&key)))
        .collect()
}

fn listed(state: &store::Workspace, cx: &App) -> Vec<(Key, Device, Option<std::sync::Arc<Catalog>>)> {
    let mut computers = known(cx);
    let Some(host) = &state.host else { return computers };
    computers.retain(|(_, device, _)| device.key != host.key);
    let Some(uplink) = super::uplink(cx).map(|uplink| uplink.read(cx)) else { return computers };
    let link = super::wire::decode_key(&host.key).and_then(|key| uplink.links.get(&key));
    let Some(link) = link.filter(|link| link.hello.protocol >= super::protocol::NETWORK_PROTOCOL) else {
        return Vec::new();
    };
    if uplink.role().open() {
        let own = Device {
            key: uplink.me().to_string(),
            name: crate::settings::get(cx).uplink.device_name(),
            os: std::env::consts::OS.into(),
            ..Default::default()
        };
        computers.push((*uplink.identity(), own, link.sent.clone()));
        computers.sort_by_key(|(_, device, _)| device.name.to_lowercase());
    }
    computers
}

fn loudest<'a>(tabs: impl Iterator<Item = &'a RemoteTab>) -> Option<&'a RemoteTab> {
    tabs.filter(|tab| tab.running || tab.stopped().is_some()).min_by_key(|tab| group(tab)).filter(|tab| group(tab) < 4)
}

fn group(tab: &RemoteTab) -> usize {
    match (tab.activity, tab.attention) {
        _ if tab.stopped().is_some() => 0,
        (Activity::Waiting, _) => 1,
        (_, true) => 2,
        (Activity::Working, _) => 3,
        _ => 4,
    }
}

pub fn agents(query: &str, cx: &App) -> Vec<(usize, Key, RemoteTab, String)> {
    let mut agents = Vec::new();
    for (key, device, catalog) in known(cx) {
        let Some(catalog) = catalog else { continue };
        for tab in catalog.tabs.iter().filter(|tab| tab.computer.is_none()) {
            let shown = tab.running || tab.stopped().is_some();
            if !shown || (tab.kind != Kind::Agent && tab.agent.is_none()) {
                continue;
            }
            let project = catalog.projects.iter().find(|project| project.path == tab.project);
            let place = match project.filter(|project| !project.name.is_empty()) {
                Some(project) => format!("{} · {}", device.name, project.name),
                None => device.name.clone(),
            };
            if matches(query, &[&tab.title, &place]) {
                agents.push((group(tab), key, tab.clone(), place));
            }
        }
    }
    agents
}

fn unfold(key: &str, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| {
        let open = &mut store.ui.computers;
        match open.iter().position(|item| item == key) {
            Some(index) => drop(open.remove(index)),
            None => open.push(key.to_string()),
        }
        store.changed(cx);
    });
}

fn row(id: String, indent: f32, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap(px(6.0))
        .pl(px(indent))
        .pr(px(8.0))
        .hover(move |style| style.bg(hover))
}

fn status(tab: Option<&RemoteTab>, theme: &Theme) -> Option<gpui::Div> {
    let (glyph, color) = status_glyph(tab?, theme)?;
    Some(div().flex_none().text_color(color).child(spinner::text(glyph)))
}

fn count(tabs: usize, theme: &Theme) -> Option<gpui::Div> {
    (tabs > 0).then(|| div().flex_none().text_color(theme.faint).child(tabs.to_string()))
}

fn computer_menu(key: Key, catalog: Option<&Catalog>, cx: &App) -> Vec<Item> {
    let mut items = Vec::new();
    let Some(catalog) = catalog else { return items };
    let own = super::uplink(cx).is_some_and(|uplink| *uplink.read(cx).identity() == key);
    if catalog.control && !own {
        items.push(menu::action("Open Folder Here…", move |view, window, cx| {
            remote_actions::browse_on(view, key, String::new(), window, cx)
        }));
        items.push(Item::Separator);
    }
    items.push(Item::Header("open workspace".into()));
    for workspace in &catalog.workspaces {
        let name = workspace.name.clone();
        let label = if workspace.open { format!("  {name}") } else { format!("  {name} (closed)") };
        items.push(menu::action(label, move |_, _, cx| open_workspace(key, name.clone(), cx)));
    }
    items
}

pub fn rows(view: &WorkspaceView, query: &str, cx: &mut Context<WorkspaceView>) -> Vec<(SharedString, AnyElement)> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let host = state.host.as_ref().and_then(|host| super::wire::decode_key(&host.key));
    let theme = ui::theme(cx);
    let here: Vec<_> = state.projects.iter().map(|project| project.path.clone()).collect();
    let unfolded = store::store(cx).read(cx).ui.computers.clone();
    let searching = !query.trim().is_empty();
    let mut rows: Vec<(SharedString, AnyElement)> = Vec::new();
    for (key, device, catalog) in listed(state, cx) {
        let hit = matches(query, &[&device.name]);
        let projects: Vec<_> = catalog
            .iter()
            .flat_map(|catalog| &catalog.projects)
            .filter(|project| !project.name.is_empty() && project.computer.is_none())
            .filter(|project| hit || matches(query, &[&project.name, &project.path]))
            .cloned()
            .collect();
        if searching && !hit && projects.is_empty() {
            continue;
        }
        let open = catalog.is_some() && (searching || unfolded.contains(&device.key));
        let own = catalog.iter().flat_map(|catalog| &catalog.tabs).filter(|tab| tab.computer.is_none());
        let chevron = match (&catalog, open) {
            (None, _) => " ",
            (_, true) => icons::CHEVRON_DOWN,
            _ => icons::CHEVRON_RIGHT,
        };
        let (toggle, listed) = (device.key.clone(), catalog.clone());
        let online = catalog.is_some();
        rows.push((
            SharedString::from(format!("computer-{}", device.key)),
            row(format!("computer-{}", device.key), 6.0, &theme)
                .child(div().w(px(12.0)).text_color(theme.faint).child(chevron))
                .child(div().text_color(if online { theme.accent } else { theme.faint }).child(icons::os(&device.os)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if online { theme.text } else { theme.faint })
                        .child(device.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.faint)
                        .when(!online, |this| this.child(format!("offline, {}", seen(&device)))),
                )
                .children((!open).then(|| status(loudest(own), &theme)).flatten())
                .on_click(cx.listener(move |_, _, _, cx| unfold(&toggle, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                        let items = computer_menu(key, listed.as_deref(), cx);
                        if !items.is_empty() {
                            view.open_menu(event.position, items, cx);
                        }
                    }),
                )
                .into_any_element(),
        ));
        let Some(catalog) = catalog.filter(|_| open) else { continue };
        for workspace in &catalog.workspaces {
            let inside: Vec<_> = projects.iter().filter(|project| project.workspace == workspace.name).collect();
            if searching && !hit && inside.is_empty() {
                continue;
            }
            let id = format!("computer-{}-{}", device.key, workspace.name);
            let name = workspace.name.clone();
            rows.push((
                SharedString::from(id.clone()),
                row(id.clone(), 26.0, &theme)
                    .text_color(theme.muted)
                    .child(icons::WINDOW)
                    .child(div().flex_1().min_w_0().truncate().child(workspace.name.clone()))
                    .tooltip(ui::tooltip(format!("Open {} of {} in its own window", workspace.name, device.name)))
                    .on_click(move |_, _, cx| open_workspace(key, name.clone(), cx))
                    .into_any_element(),
            ));
            for project in inside {
                let mut path = place::path(&key, &project.path);
                if let Some(host) = &host {
                    path = place::path(host, &path.to_string_lossy());
                }
                let added = here.contains(&path);
                let tabs = || catalog.tabs.iter().filter(|tab| tab.project == project.path && !tab.panel);
                let tint = project.color.map(|color| color.color(theme.dark)).unwrap_or(theme.muted);
                let (raw, id) = (project.path.clone(), format!("{id}-{}", project.path));
                rows.push((
                    SharedString::from(id.clone()),
                    row(id, 44.0, &theme)
                        .child(div().text_color(tint).child(icons::FOLDER))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(if added { theme.faint } else { theme.text })
                                .child(project.name.clone()),
                        )
                        .children(status(loudest(tabs()), &theme))
                        .children(count(tabs().count(), &theme))
                        .tooltip(ui::tooltip(match added {
                            true => "Already in this workspace".to_string(),
                            false => format!("Open here, everything in it runs on {}", device.name),
                        }))
                        .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| match added {
                            true => view.select(Some(Selected::Project(path.clone())), window, cx),
                            false => remote_actions::add_here(view, key, raw.clone(), cx),
                        }))
                        .into_any_element(),
                ));
            }
        }
    }
    if !rows.is_empty() {
        let title = div().px(px(8.0)).pt(px(8.0)).text_color(theme.faint).child("Computers").into_any_element();
        rows.insert(0, ("computers".into(), title));
    }
    rows
}

pub fn label(view: &WorkspaceView, project: &store::Project, cx: &App) -> Option<String> {
    let name = match view.state(cx)?.host {
        Some(_) => project.computer.clone()?,
        None => super::uplink(cx)?.read(cx).device_name(&project.away()?),
    };
    Some(if project.offline { format!("{name}, offline") } else { name })
}

pub fn runs_on(state: &store::Workspace, session: &crate::session::Session) -> Option<String> {
    let remote = session.remote.as_ref()?;
    match state.host {
        Some(_) => state.project_of(&session.id)?.computer.clone(),
        None => Some(remote.device.clone()),
    }
}

pub fn reachable(cx: &App) -> bool {
    known(cx).iter().any(|(_, _, catalog)| catalog.as_ref().is_some_and(|catalog| catalog.control))
}

pub fn hands_over(view: &WorkspaceView, tab: &str, cx: &App) -> bool {
    let session = view.store(cx).session(tab).map(|session| session.read(cx));
    let project = view.state(cx).and_then(|state| state.project_of(tab));
    session.is_some_and(|session| session.kind == Kind::Agent && session.subagent.is_none())
        && project.is_some_and(|project| !project.is_scratch())
        && reachable(cx)
}

pub fn hand_over(view: &mut WorkspaceView, tab: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = ui::theme(cx);
    let owner = view.store(cx).session(tab).and_then(|session| Some(session.read(cx).remote.as_ref()?.key));
    let own = crate::settings::get(cx).uplink.device_name();
    let here = owner.map(|_| (own, std::env::consts::OS.to_string(), "this computer".to_string(), true));
    let there = known(cx).into_iter().filter(|(key, ..)| Some(*key) != owner).map(|(_, device, catalog)| {
        let ready = catalog.is_some_and(|catalog| catalog.control);
        let about = if ready { "online".to_string() } else { format!("offline, {}", seen(&device)) };
        (device.name, device.os, about, ready)
    });
    let items = here
        .into_iter()
        .chain(there)
        .map(|(name, os, about, ready)| {
            let (tab, computer) = (tab.to_string(), crate::control::slug(&name));
            palette::Item::new(name, move |view, _, cx| {
                if ready {
                    send_over(view, &tab, computer.clone(), cx);
                }
            })
            .subtitle(about)
            .glyph(icons::os(&os), ready.then_some(theme.accent))
        })
        .collect();
    let palette = cx.new(|cx| Palette::new("hand over", "the task goes on at", items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn send_over(view: &WorkspaceView, tab: &str, computer: String, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    let title = view.store(cx).session(tab).map(|session| session.read(cx).display_title()).unwrap_or_default();
    let progress = store::begin_progress(format!("handing {title} over to {computer}"), cx);
    let moved = match view.state(cx).is_some_and(|state| state.host.is_some()) {
        true => remote_actions::hand_over(&workspace, tab, computer, cx),
        false => crate::handover::by_user(tab, &computer, cx),
    };
    cx.spawn(async move |_, cx| {
        let moved = moved.await;
        cx.update(|cx| {
            store::finish_progress(progress, cx);
            if let Err(reason) = moved {
                crate::actions::alert(&workspace, "The task did not move", reason, cx);
            }
        });
    })
    .detach();
}

pub fn choose(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = ui::theme(cx);
    let computers: Vec<(Key, Device, bool)> = known(cx)
        .into_iter()
        .map(|(key, device, catalog)| (key, device, catalog.is_some_and(|catalog| catalog.control)))
        .collect();
    let online: Vec<&(Key, Device, bool)> = computers.iter().filter(|(_, _, ready)| *ready).collect();
    if let [(key, ..)] = online[..] {
        return remote_actions::browse_on(view, *key, String::new(), window, cx);
    }
    let items = computers
        .iter()
        .map(|(key, device, ready)| {
            let (key, ready) = (*key, *ready);
            palette::Item::new(device.name.clone(), move |view, window, cx| {
                if ready {
                    remote_actions::browse_on(view, key, String::new(), window, cx);
                }
            })
            .subtitle(if ready { "online".to_string() } else { format!("offline, {}", seen(device)) })
            .glyph(icons::os(&device.os), ready.then_some(theme.accent))
        })
        .collect();
    let palette = cx.new(|cx| Palette::new("computers", "open a folder of", items, 0, cx));
    view.show_palette(palette, window, cx);
}
