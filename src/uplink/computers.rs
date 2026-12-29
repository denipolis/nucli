use std::sync::Arc;

use gpui::{App, AppContext, Context, PromptLevel, Task, Window};

use super::devices::Device;
use super::mark::Elsewhere;
use super::protocol::{ABSENT, Catalog, RemoteTab};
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

pub fn agents(query: &str, cx: &App) -> Vec<(usize, Key, RemoteTab, Elsewhere, String)> {
    let mut agents = Vec::new();
    for (key, device, catalog) in known(cx) {
        let Some(catalog) = catalog else { continue };
        for tab in catalog.tabs.iter().filter(|tab| tab.computer.is_none()) {
            let shown = tab.running || tab.stopped().is_some();
            if !shown || (tab.kind != Kind::Agent && tab.agent.is_none()) {
                continue;
            }
            let project = catalog.projects.iter().find(|project| project.path == tab.project);
            let project = project.map(|project| project.name.clone()).unwrap_or_default();
            if matches(query, &[&tab.title, &device.name, &project]) {
                agents.push((group(tab), key, tab.clone(), Elsewhere::online(&device.name), project));
            }
        }
    }
    agents
}

pub fn shut(name: &str) -> String {
    format!("{name} is not open to other computers. Only it can change that, in its Settings › Uplink.")
}

pub fn absent(workspace: &str, path: &std::path::Path, cx: &App) -> Option<String> {
    let state = store::store(cx).read(cx).workspace(workspace)?;
    let project = state.project(path);
    if let Some(name) = project.and_then(|project| project.computer.clone()) {
        let project = project?;
        return match project.offline {
            true => Some(format!("{name} is offline")),
            false => project.shut.then(|| shut(&name)),
        };
    }
    let (key, _) = remote_actions::owner(workspace, path, cx)?;
    let uplink = super::uplink(cx)?.read(cx);
    let name = uplink.device_name(&key);
    match uplink.links.get(&key) {
        None => Some(format!("{name} is offline")),
        Some(link) => link.catalog.as_ref().is_some_and(|catalog| catalog.shut()).then(|| shut(&name)),
    }
}

pub fn missing(workspace: &str, cx: &App) -> Option<(String, Option<(Key, String)>)> {
    let state = store::store(cx).read(cx).workspace(workspace)?;
    let key = super::wire::decode_key(&state.host.as_ref()?.key)?;
    let uplink = super::uplink(cx)?.read(cx);
    let device = uplink.device_name(&key);
    let Some(link) = uplink.links.get(&key) else { return Some((format!("{device} is offline"), None)) };
    let catalog = link.catalog.as_ref()?;
    if catalog.shut() {
        return Some((shut(&device), None));
    }
    let name = &state.name;
    match catalog.workspaces.iter().find(|known| known.name == *name) {
        None => Some((format!("{name} is gone from {device}, or not shared by it"), None)),
        Some(known) if known.open => None,
        Some(_) => Some((format!("{name} is closed on {device}"), catalog.control.then(|| (key, name.clone())))),
    }
}

pub fn project_name(state: &store::Workspace, tab: &str, session: &crate::session::Session) -> Option<String> {
    let open = state.project_of(tab).filter(|project| !project.is_scratch()).map(|project| project.display_name());
    open.or_else(|| Some(session.remote.as_ref()?.project.clone()).filter(|name| !name.is_empty()))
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

fn passed_on(workspace: &str, tab: &str, computer: &str, ask: bool, cx: &mut App) -> Task<Result<String, String>> {
    let hosted = store::store(cx).read(cx).workspace(workspace).is_some_and(|state| state.host.is_some());
    match (hosted, ask) {
        (true, _) => remote_actions::hand_over(workspace, tab, computer.into(), ask, cx),
        (false, true) => crate::handover::ask_agent(tab, computer, cx),
        (false, false) => crate::handover::by_user(tab, computer, cx),
    }
}

fn send_over(view: &WorkspaceView, tab: &str, computer: String, cx: &mut Context<WorkspaceView>) {
    let (workspace, tab) = (view.workspace.clone(), tab.to_string());
    let title = view.store(cx).session(&tab).map(|session| session.read(cx).display_title()).unwrap_or_default();
    let progress = store::begin_progress(format!("handing {title} over to {computer}"), cx);
    let moved = passed_on(&workspace, &tab, &computer, false, cx);
    cx.spawn(async move |_, cx| {
        let moved = moved.await;
        cx.update(|cx| {
            store::finish_progress(progress, cx);
            match moved {
                Err(reason) if reason.contains(ABSENT) => offer(workspace, tab, computer, reason, cx),
                Err(reason) => crate::actions::alert(&workspace, "The task did not move", reason, cx),
                Ok(_) => {}
            }
        });
    })
    .detach();
}

fn offer(workspace: String, tab: String, computer: String, reason: String, cx: &mut App) {
    let Some(handle) = store::store(cx).read(cx).windows.get(&workspace).copied() else { return };
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            let answers = ["Ask the Agent", "Cancel"];
            let answer = window.prompt(PromptLevel::Info, "The task did not move", Some(&reason), &answers, cx);
            cx.spawn(async move |_, cx| {
                if answer.await != Ok(0) {
                    return;
                }
                let asked = cx.update(|cx| passed_on(&workspace, &tab, &computer, true, cx)).await;
                if let Err(reason) = asked {
                    cx.update(|cx| crate::actions::alert(&workspace, "The agent did not get the message", reason, cx));
                }
            })
            .detach();
        });
    });
}

pub fn open_project(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx).cloned() else { return };
    let me = super::uplink(cx).map(|uplink| *uplink.read(cx).identity());
    let host = state.host.as_ref().and_then(|host| super::wire::decode_key(&host.key));
    let theme = ui::theme(cx);
    let (mut projects, mut others) = (Vec::new(), Vec::new());
    for (key, device, catalog) in listed(&state, cx) {
        let own = Some(key) == me;
        let ready = own || catalog.as_ref().is_some_and(|catalog| catalog.control);
        let there = catalog.iter().flat_map(|catalog| &catalog.projects);
        let there = there.filter(|project| ready && !project.name.is_empty() && project.computer.is_none());
        let before = projects.len();
        for project in there {
            let path = place::path(&key, &project.path);
            let path = host.map_or_else(|| path.clone(), |host| place::path(&host, &path.to_string_lossy()));
            if state.project(&path).is_some() {
                continue;
            }
            let raw = project.path.clone();
            projects.push(
                palette::Item::new(project.name.clone(), move |view, _, cx| {
                    remote_actions::add_here(view, key, raw.clone(), cx)
                })
                .subtitle(project.path.clone())
                .place(Some(Elsewhere::online(&device.name)).filter(|_| !own))
                .keywords(vec![device.name.clone()])
                .glyph(icons::FOLDER, project.color.map(|color| color.color(theme.dark))),
            );
        }
        if projects.len() == before {
            let about = match (ready, catalog) {
                (true, _) => "no other project is open there".into(),
                (_, Some(_)) => "this computer only watches there".into(),
                _ => format!("offline, {}", seen(&device)),
            };
            others.push(
                palette::Item::new(device.name.clone(), |_, _, _| {})
                    .subtitle(about)
                    .glyph(icons::os(&device.os), None),
            );
        }
    }
    if host.is_none() && projects.is_empty() {
        return open_here(view, window, cx);
    }
    let mut items = Vec::new();
    if host.is_none() {
        let name = crate::settings::get(cx).uplink.device_name();
        let glyph = icons::os(std::env::consts::OS);
        items.push(
            palette::Item::new(name, open_here).subtitle("a folder of this computer").glyph(glyph, Some(theme.accent)),
        );
    }
    items.extend(projects);
    items.extend(others);
    let hint = match &state.host {
        Some(host) => format!("a project open on another computer, folders of {} are opened there", host.device),
        None => "a folder of this computer, or a project open on another one".into(),
    };
    let palette = cx.new(|cx| Palette::new("open project", &hint, items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn open_here(_: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    crate::actions::pick_folder(window, cx, |path, view, window, cx| {
        crate::actions::open_folder(view, path, window, cx);
    });
}
