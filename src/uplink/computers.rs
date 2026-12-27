use std::sync::Arc;

use gpui::{App, AppContext, Context, Window};

use super::devices::Device;
use super::protocol::{Catalog, RemoteProject, RemoteTab};
use super::sidebar::seen;
use super::wire::Key;
use super::{Uplink, place, remote_actions};
use crate::palette::{self, Palette};
use crate::session::{Activity, Kind};
use crate::sidebar::matches;
use crate::window::WorkspaceView;
use crate::{icons, store, ui};

fn known(cx: &App) -> Vec<(Key, Device, Option<Arc<Catalog>>)> {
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

fn listed(state: &store::Workspace, cx: &App) -> Vec<(Key, Device, Option<Arc<Catalog>>)> {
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

pub fn open_project(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx).cloned() else { return };
    let me = super::uplink(cx).map(|uplink| *uplink.read(cx).identity());
    let host = state.host.as_ref().and_then(|host| super::wire::decode_key(&host.key));
    let ready = |key: &Key, catalog: &Option<Arc<Catalog>>| {
        Some(*key) == me || catalog.as_ref().is_some_and(|catalog| catalog.control)
    };
    let others = listed(&state, cx);
    if !others.iter().any(|(key, _, catalog)| ready(key, catalog)) {
        return open_here(view, window, cx);
    }
    let theme = ui::theme(cx);
    let (name, os, about) = match &state.host {
        Some(host) => {
            let known = known(cx).into_iter().find(|(_, device, _)| device.key == host.key);
            (
                host.device.clone(),
                known.map(|(_, device, _)| device.os).unwrap_or_default(),
                "the computer of this window",
            )
        }
        None => (crate::settings::get(cx).uplink.device_name(), std::env::consts::OS.into(), "this computer"),
    };
    let here = palette::Item::new(name, open_here).subtitle(about).glyph(icons::os(&os), Some(theme.accent));
    let mut items = vec![here];
    for (key, device, catalog) in &others {
        let (key, own, ready) = (*key, Some(*key) == me, ready(key, catalog));
        let about = match (own, ready, catalog) {
            (true, ..) => "this computer".into(),
            (_, true, _) => "online".into(),
            (_, _, Some(_)) => "this computer only watches there".into(),
            _ => format!("offline, {}", seen(device)),
        };
        let open = move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| match own {
            true => crate::actions::pick_folder(window, cx, move |path, view, _, cx| {
                remote_actions::add_here(view, key, path.to_string_lossy().into_owned(), cx)
            }),
            false if ready => remote_actions::browse_on(view, key, String::new(), window, cx),
            false => {}
        };
        let glyph = icons::os(&device.os);
        items.push(
            palette::Item::new(device.name.clone(), open).subtitle(about).glyph(glyph, ready.then_some(theme.accent)),
        );
    }
    let open: Vec<_> = state.projects.iter().map(|project| project.path.clone()).collect();
    for (key, device, catalog) in others.iter().filter(|(key, _, catalog)| ready(key, catalog)) {
        let own = |project: &&RemoteProject| !project.name.is_empty() && project.computer.is_none();
        for project in catalog.iter().flat_map(|catalog| &catalog.projects).filter(own) {
            let there = place::path(key, &project.path);
            let path = host.map_or_else(|| there.clone(), |host| place::path(&host, &there.to_string_lossy()));
            if open.contains(&path) {
                continue;
            }
            let (key, raw) = (*key, project.path.clone());
            items.push(
                palette::Item::new(project.name.clone(), move |view, _, cx| {
                    remote_actions::add_here(view, key, raw.clone(), cx)
                })
                .subtitle(format!("{} · {}", device.name, project.path))
                .glyph(icons::FOLDER, project.color.map(|color| color.color(theme.dark))),
            );
        }
    }
    let palette =
        cx.new(|cx| Palette::new("open project", "a computer to browse, or one of its projects", items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn open_here(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    crate::actions::choose_folder(view, window, cx, |path, view, window, cx| {
        crate::actions::open_folder(view, path, window, cx);
    });
}
