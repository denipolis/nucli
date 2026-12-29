use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext, Context, PromptLevel, Task, Window};

use super::protocol::{Action, BOARD_PROTOCOL, Catalog, Deed, NucleusAction, Request, Response, TabAction};
use super::wire::{self, Key};
use crate::menu::{self, Item};
use crate::palette::{self, Palette};
use crate::window::WorkspaceView;
use crate::{actions, icons, store};

pub fn host(workspace: &str, cx: &App) -> Option<Key> {
    host_in(store::store(cx).read(cx), workspace)
}

pub fn host_in(store: &store::Store, workspace: &str) -> Option<Key> {
    store.workspace(workspace)?.host.as_ref().and_then(|host| wire::decode_key(&host.key))
}

pub fn owner(workspace: &str, path: &Path, cx: &App) -> Option<(Key, String)> {
    match (host(workspace, cx), super::place::split(path)) {
        (Some(host), Some((key, raw))) if key == host => Some((host, raw.to_string())),
        (Some(host), _) => Some((host, path.to_string_lossy().into_owned())),
        (None, away) => away.map(|(key, raw)| (key, raw.to_string())),
    }
}

pub fn is_away(view: &WorkspaceView, path: &Path, cx: &App) -> bool {
    owner(&view.workspace, path, cx).is_some()
}

pub fn control_of(workspace: &str, path: &Path, cx: &App) -> bool {
    owner(workspace, path, cx).and_then(|(key, _)| catalog(&key, cx)).is_some_and(|catalog| catalog.control)
}

fn tab_key(workspace: &str, id: &str, cx: &App) -> Option<Key> {
    let session = store::store(cx).read(cx).session(id).cloned();
    session.and_then(|session| Some(session.read(cx).remote.as_ref()?.key)).or_else(|| host(workspace, cx))
}

fn there(workspace: &str, key: &Key, raw: &str, cx: &App) -> String {
    let named = store::store(cx).read(cx).workspace(workspace).filter(|state| state.host.is_some());
    named.map(|state| state.name.clone()).unwrap_or_else(|| {
        let catalog = catalog(key, cx);
        let project = catalog.as_ref().and_then(|catalog| catalog.projects.iter().find(|project| project.path == raw));
        project.map(|project| project.workspace.clone()).unwrap_or_default()
    })
}

pub fn catalog(key: &Key, cx: &App) -> Option<Arc<Catalog>> {
    super::uplink(cx)?.read(cx).links.get(key)?.catalog.clone()
}

pub fn keep_awake_catalog<'a>(workspace: &str, cx: &'a App) -> Option<&'a Catalog> {
    let key = host(workspace, cx)?;
    let link = super::uplink(cx)?.read(cx).links.get(&key)?;
    if link.outbox.is_closed() { None } else { link.catalog.as_deref() }
}

pub fn toggle_keep_awake(workspace: &str, cx: &mut App) {
    let Some(key) = host(workspace, cx) else { return };
    if let Some(request) = keep_awake_catalog(workspace, cx).and_then(Catalog::keep_awake_request) {
        send(workspace.to_string(), key, request, cx);
    }
}

fn tab_of(id: &str) -> String {
    id.rsplit(':').next().unwrap_or_default().to_string()
}

fn resume_there(workspace: String, key: Key, conversation: String, cx: &mut App) {
    if let Some(uplink) = super::uplink(cx) {
        uplink.update(cx, |uplink, _| uplink.opening = Some((key, workspace.clone(), None)));
    }
    send(workspace, key, Request::Resume { conversation }, cx);
}

fn send(workspace: String, key: Key, request: Request, cx: &mut App) {
    accepted(workspace, key, request, cx).detach();
}

fn acting(
    root: &Path,
    action: Action,
    view: &WorkspaceView,
    cx: &mut App,
    then: impl FnOnce(&mut WorkspaceView, &Path, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    let (workspace, root) = (view.workspace.clone(), root.to_path_buf());
    let Some((key, project)) = owner(&workspace, &root, cx) else { return };
    let done = accepted(workspace.clone(), key, Request::Act { project, action }, cx);
    cx.spawn(async move |cx| {
        if done.await {
            cx.update(|cx| {
                actions::in_window(&workspace, cx, move |view, window, cx| then(view, &root, window, cx));
            });
        }
    })
    .detach();
}

fn moving(root: &Path, from: String, to: Option<String>, action: Action, view: &WorkspaceView, cx: &mut App) {
    acting(root, action, view, cx, move |view, root, window, cx| {
        crate::file_view::path_moved(view, root, &from, to.as_deref(), window, cx)
    });
}

fn rename_file(view: &WorkspaceView, root: &Path, from: String, to: String, cx: &mut App) {
    let to = to.trim_matches('/').to_string();
    if !to.is_empty() && to != from {
        moving(root, from.clone(), Some(to.clone()), Action::Rename { from, to }, view, cx);
    }
}

pub fn paste(view: &WorkspaceView, source: (&Path, &str), root: &Path, folder: &str, cut: bool, cx: &mut App) {
    let ((base, from), folder) = (source, folder.to_string());
    let (there, here) = (super::place::split(base), super::place::split(root));
    let name = from.rsplit('/').next().unwrap_or(from).to_string();
    let workspace = view.workspace.clone();
    match (there, here) {
        (Some((owner, _)), Some((key, _))) if owner == key && cut && base == root => {
            rename_file(view, root, from.to_string(), join(&folder, &name), cx)
        }
        (Some((owner, source)), Some((key, _))) if owner == key => {
            let action = Action::Paste { source: source.to_string(), from: from.to_string(), folder, cut };
            project_action(&workspace, root, action, cx)
        }
        (None, Some((key, project))) => {
            super::files::upload(key, project, &folder, vec![base.join(from)], &workspace, cx)
        }
        (Some((owner, project)), None) => {
            let (target, project, from) = (root.join(&folder).join(&name), project.to_string(), from.to_string());
            let free = cx.background_executor().spawn(async move { crate::file_ops::free_name(&target) });
            cx.spawn(async move |cx| {
                let target = free.await;
                cx.update(|cx| super::files::download(owner, project, from, target, workspace, cx))
            })
            .detach();
        }
        (Some((owner, project)), Some((key, target))) => {
            let fetched = super::files::fetch(owner, Path::new(project), from, u64::MAX, cx);
            let target = target.to_string();
            cx.spawn(async move |cx| {
                let file = fetched.await;
                cx.update(|cx| match file {
                    Ok(file) => super::files::upload(key, &target, &folder, vec![file], &workspace, cx),
                    Err(reason) => actions::alert(&workspace, &format!("{name} was not copied"), reason, cx),
                });
            })
            .detach();
        }
        (None, None) => {}
    }
}

pub fn carry(view: &WorkspaceView, path: &Path, root: &Path, folder: &str, cut: bool, cx: &mut App) {
    let known = view.state(cx).and_then(|state| super::files::within(&state.projects, path));
    let Some((base, from)) = known.filter(|(_, from)| !from.is_empty()) else { return };
    let inside = folder == from || folder.strip_prefix(&from).is_some_and(|rest| rest.starts_with('/'));
    let stays = cut && from.rsplit_once('/').map_or("", |(parent, _)| parent) == folder;
    if base == root && (inside || stays) {
        return;
    }
    let cut = cut && super::place::owner(&base) == super::place::owner(root);
    paste(view, (&base, &from), root, folder, cut, cx);
}

fn accepted(workspace: String, key: Key, request: Request, cx: &mut App) -> Task<bool> {
    let Some(uplink) = super::uplink(cx) else { return Task::ready(false) };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
    cx.spawn(async move |cx| match answered.await {
        Ok(Response::Failed { reason }) => {
            cx.update(|cx| actions::alert(&workspace, "The other computer refused", reason, cx));
            false
        }
        answer => answer.is_ok(),
    })
}

pub fn open_there(window: String, key: Key, workspace: String, cx: &mut App) -> Task<bool> {
    accepted(window, key, Request::OpenWorkspace { workspace }, cx)
}

pub fn nucleus_action(workspace: &str, action: NucleusAction, cx: &mut App) {
    nucleus_accepted(workspace, action, cx).detach();
}

pub fn older_board(workspace: &str, cx: &App) -> bool {
    let protocol = |key: Key| super::uplink(cx).map_or(0, |uplink| uplink.read(cx).protocol(&key));
    host(workspace, cx).is_some_and(|key| protocol(key) < BOARD_PROTOCOL)
}

pub fn board(workspace: &str, deed: Deed, cx: &mut App) -> Task<Result<(), String>> {
    let Some((key, uplink)) = host(workspace, cx).zip(super::uplink(cx)) else {
        return Task::ready(Err("The computer is not connected.".into()));
    };
    let device = uplink.read(cx).device_name(&key);
    if !uplink.read(cx).links.contains_key(&key) {
        return Task::ready(Err(format!("{device} is offline.")));
    }
    if older_board(workspace, cx) {
        return Task::ready(Err(format!("Update Nucli on {device}, or do it there.")));
    }
    let mut deed = deed.map_tab(|tab| tab_of(&tab));
    if let Deed::Start { project, .. } = &mut deed
        && let Some((_, raw)) = owner(workspace, Path::new(project.as_str()), cx)
    {
        *project = raw;
    }
    let name = store::store(cx).read(cx).workspace(workspace).map(|state| state.name.clone()).unwrap_or_default();
    let request = Request::Nucleus { workspace: name, action: NucleusAction::Board { deed } };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
    cx.background_executor().spawn(async move {
        match answered.await {
            Ok(Response::Done) => Ok(()),
            Ok(Response::Failed { reason }) => Err(reason),
            _ => Err(format!("{device} did not answer.")),
        }
    })
}

pub fn turn_nucleus_on(workspace: &str, on: bool, cx: &mut App) {
    let old = host(workspace, cx).zip(super::uplink(cx)).is_some_and(|(key, uplink)| {
        let link = uplink.read(cx).protocol(&key);
        link > 0 && link < super::protocol::NUCLEUS_OFF_PROTOCOL
    });
    if old {
        let reason = "It runs an older Nucli. Update Nucli there first.".to_string();
        return actions::alert(workspace, "The other computer cannot do this", reason, cx);
    }
    nucleus_action(workspace, NucleusAction::TurnOn { on }, cx);
}

pub fn wake_nucleus(workspace: &str, text: String, cx: &mut App) -> Task<bool> {
    nucleus_accepted(workspace, NucleusAction::Restart { fresh: false, prompt: Some(text) }, cx)
}

pub(crate) fn nucleus_accepted(workspace: &str, action: NucleusAction, cx: &mut App) -> Task<bool> {
    let Some(key) = host(workspace, cx).filter(|_| control(workspace, cx)) else { return Task::ready(false) };
    let name = store::store(cx).read(cx).workspace(workspace).map(|state| state.name.clone()).unwrap_or_default();
    accepted(workspace.to_string(), key, Request::Nucleus { workspace: name, action }, cx)
}

pub fn nucleus_agents(workspace: &str, cx: &App) -> Vec<(String, String)> {
    let agents = launchers(workspace, Path::new(""), cx).into_iter().filter(|launcher| launcher.agent);
    agents.map(|launcher| (launcher.name, launcher.command)).collect()
}

pub fn tab_action(workspace: &str, id: &str, action: TabAction, cx: &mut App) {
    if let Some(key) = tab_key(workspace, id, cx) {
        send(workspace.to_string(), key, Request::Tab { tab: tab_of(id), action }, cx);
    }
}

pub fn hand_over(workspace: &str, id: &str, computer: String, ask: bool, cx: &mut App) -> Task<Result<String, String>> {
    let Some((key, uplink)) = tab_key(workspace, id, cx).zip(super::uplink(cx)) else {
        return Task::ready(Err("This tab is gone.".into()));
    };
    let request = Request::Tab { tab: tab_of(id), action: TabAction::HandOver { computer, ask } };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
    cx.background_executor().spawn(async move {
        match answered.await {
            Ok(Response::Done) => Ok(String::new()),
            Ok(Response::Failed { reason }) => Err(reason),
            _ => Err("The other computer did not answer.".into()),
        }
    })
}

pub fn project_action(workspace: &str, path: &Path, action: Action, cx: &mut App) {
    if let Some((key, project)) = owner(workspace, path, cx) {
        send(workspace.to_string(), key, Request::Act { project, action }, cx);
    }
}

pub fn control(workspace: &str, cx: &App) -> bool {
    host(workspace, cx).and_then(|key| catalog(&key, cx)).is_some_and(|catalog| catalog.control)
}

fn last_launcher(view: &WorkspaceView, project: &Path, agent: Option<bool>, cx: &App) -> Vec<String> {
    let (project, store) = (view.state(cx).and_then(|state| state.project(project)), view.store(cx));
    let (last, usual) = match agent {
        Some(true) => (project.and_then(|project| project.last_agent.clone()), store.last_agent.clone()),
        Some(false) => (project.and_then(|project| project.last_shell.clone()), store.last_launcher.clone()),
        None => (project.and_then(|project| project.last_launcher.clone()), store.last_launcher.clone()),
    };
    last.into_iter().chain(usual).collect()
}

pub fn launch_first(
    view: &mut WorkspaceView,
    project: &Path,
    agent: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if !control_of(&view.workspace, project, cx) {
        return;
    }
    let last = last_launcher(view, project, Some(agent), cx);
    let fitting: Vec<_> =
        launchers(&view.workspace, project, cx).into_iter().filter(|launcher| launcher.agent == agent).collect();
    let chosen =
        last.iter().find_map(|last| fitting.iter().find(|launcher| launcher.name == *last)).or(fitting.first());
    let Some(launcher) = chosen else {
        return launch(view, project, Some(agent), window, cx);
    };
    open(view, project, &launcher.name, false, cx);
}

pub fn launchers(workspace: &str, project: &Path, cx: &App) -> Vec<super::protocol::RemoteLauncher> {
    let Some((key, raw)) = owner(workspace, project, cx) else { return Vec::new() };
    let Some(catalog) = catalog(&key, cx).filter(|catalog| catalog.control) else { return Vec::new() };
    catalog.launchers(&there(workspace, &key, &raw, cx)).cloned().collect()
}

pub fn open_launcher(view: &mut WorkspaceView, project: &Path, launcher: &str, cx: &mut Context<WorkspaceView>) {
    open(view, project, launcher, false, cx);
}

pub fn resume(view: &WorkspaceView, project: &Path, conversation: &str, cx: &mut App) {
    if let Some((key, _)) = owner(&view.workspace, project, cx).filter(|_| control_of(&view.workspace, project, cx)) {
        resume_there(view.workspace.clone(), key, conversation.to_string(), cx);
    }
}

pub fn new_terminal(view: &mut WorkspaceView, project: &Path, cx: &mut Context<WorkspaceView>) {
    let Some((key, _)) = owner(&view.workspace, project, cx) else { return };
    let Some(catalog) = catalog(&key, cx).filter(|catalog| catalog.control) else { return };
    let shell = catalog.launchers.iter().find(|launcher| !launcher.agent).map(|launcher| launcher.name.clone());
    open(view, project, &shell.unwrap_or_default(), true, cx);
}

fn open(view: &WorkspaceView, project: &Path, launcher: &str, panel: bool, cx: &mut Context<WorkspaceView>) {
    let Some((key, raw)) = owner(&view.workspace, project, cx) else { return };
    let (workspace, launcher, place) = (view.workspace.clone(), launcher.to_string(), project.to_path_buf());
    let agent = launchers(&workspace, project, cx).iter().any(|item| item.agent && item.name == launcher);
    store::store(cx).update(cx, |store, cx| {
        let state = store.workspace_mut(&workspace);
        if let Some(project) = state.and_then(|state| state.project_mut(&place)).filter(|_| !panel) {
            project.last_launcher = Some(launcher.clone());
            match agent {
                true => project.last_agent = Some(launcher.clone()),
                false => project.last_shell = Some(launcher.clone()),
            }
            store.changed(cx);
        }
    });
    let shelf = catalog(&key, cx).and_then(|catalog| catalog.shelf_of(&raw).map(String::from));
    if let Some(shelf) = shelf {
        return reopen(&workspace, key, shelf, cx);
    }
    let name = there(&workspace, &key, &raw, cx);
    if let Some(uplink) = super::uplink(cx) {
        uplink.update(cx, |uplink, cx| uplink.request_open(key, &raw, &launcher, &name, panel, &workspace, cx));
    }
}

fn reopen(workspace: &str, key: Key, shelf: String, cx: &mut App) {
    let Some(handle) = store::store(cx).read(cx).windows.get(workspace).copied() else { return };
    let device = super::uplink(cx).map(|uplink| uplink.read(cx).device_name(&key)).unwrap_or_default();
    let workspace = workspace.to_string();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            let title = format!("This project is in the workspace {shelf}, which is closed on {device}");
            let detail = "Open the workspace there, with all of its projects? Here you keep only this one.";
            let answer = window.prompt(PromptLevel::Info, &title, Some(detail), &["Open Workspace", "Cancel"], cx);
            cx.spawn(async move |_, cx| {
                if answer.await == Ok(0) {
                    cx.update(|cx| open_there(workspace, key, shelf, cx)).await;
                }
            })
            .detach();
        });
    });
}

pub fn launch(
    view: &mut WorkspaceView,
    project: &Path,
    agent: Option<bool>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if !control_of(&view.workspace, project, cx) {
        return;
    }
    let theme = view.theme(cx);
    let offered: Vec<_> = launchers(&view.workspace, project, cx)
        .into_iter()
        .filter(|launcher| agent.is_none_or(|agent| launcher.agent == agent))
        .collect();
    let last = last_launcher(view, project, agent, cx);
    let initial = last.iter().find_map(|last| offered.iter().position(|launcher| launcher.name == *last));
    let items: Vec<palette::Item> = offered
        .into_iter()
        .enumerate()
        .map(|(index, launcher)| {
            let (path, launcher_name) = (project.to_path_buf(), launcher.name.clone());
            let (glyph, color) = if launcher.agent {
                let (glyph, color) = icons::agent(&launcher.command);
                (glyph, Some(color.color(theme.dark)))
            } else {
                (icons::TERMINAL, None)
            };
            let digit = index + 1;
            let mut item = palette::Item::new(launcher.name.clone(), move |view, _, cx| {
                open(view, &path, &launcher_name, false, cx)
            })
            .glyph(glyph, color)
            .subtitle(launcher.command.clone())
            .detail(if digit <= 9 { digit.to_string() } else { String::new() })
            .section(if launcher.agent { "agents" } else { "shells" });
            item.digit = Some(digit);
            item
        })
        .collect();
    let title = match agent {
        Some(true) => "new agent",
        Some(false) => "new shell",
        None => "new tab",
    };
    let name = view.state(cx).and_then(|state| state.project(project)).map(|project| project.display_name());
    let hint = format!("in {}", name.unwrap_or_default());
    let palette = cx.new(|cx| {
        let mut palette = Palette::new(title, &hint, items, initial.unwrap_or(0), cx);
        palette.digits = true;
        palette
    });
    view.show_palette(palette, window, cx);
}

pub fn close_project(view: &mut WorkspaceView, path: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    let project = view.state(cx).and_then(|state| state.project(path));
    if project.is_some_and(|project| project.computer.is_some()) {
        return project_action(&workspace, path, Action::CloseProject, cx);
    }
    let name = project.map(|project| project.display_name()).unwrap_or_default();
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Close {name}?"),
        Some("It closes on the other computer, with its tabs."),
        &["Close Project", "Cancel"],
        cx,
    );
    let path = path.to_path_buf();
    cx.spawn(async move |_, cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| project_action(&workspace, &path, Action::CloseProject, cx));
        }
    })
    .detach();
}

pub fn rename(workspace: &str, target: &crate::window::Rename, text: &str, cx: &mut App) {
    match target {
        crate::window::Rename::Tab(id) => {
            tab_action(workspace, id, TabAction::Rename { title: text.trim().to_string() }, cx)
        }
        crate::window::Rename::Project(path) => {
            project_action(workspace, path, Action::RenameProject { name: text.trim().to_string() }, cx)
        }
    }
}

pub fn changes_tab(workspace: &str, id: &str, cx: &App) -> bool {
    !super::is_mirror(id)
        || tab_key(workspace, id, cx).and_then(|key| catalog(&key, cx)).is_some_and(|catalog| catalog.control)
}

pub fn move_out(view: &WorkspaceView, id: &str, cx: &mut App) {
    if view.state(cx).and_then(|state| state.project_of(id)).is_some_and(|project| !project.is_scratch()) {
        tab_action(&view.workspace, id, TabAction::MoveOut, cx);
    }
}

fn let_go(id: &str, cx: &mut App) {
    store::store(cx).update(cx, |store, cx| store.unlead(id, cx));
    let Some(uplink) = super::uplink(cx) else { return };
    uplink.update(cx, |uplink, cx| match uplink.key_of(id) {
        Some(key) if uplink.links.contains_key(&key) => uplink.sync_remotes(&key, cx),
        _ => uplink.close_mirror(id, cx),
    });
}

pub fn tab_menu(view: &WorkspaceView, id: &str, cx: &App) -> Vec<Item> {
    let session = view.store(cx).session(id).map(|session| session.read(cx));
    let title = session.map(|session| session.display_title()).unwrap_or_default();
    let color = session.and_then(|session| session.color);
    let hosted = host(&view.workspace, cx);
    let mut items = Vec::new();
    if changes_tab(&view.workspace, id, cx) {
        let rename = id.to_string();
        items.push(menu::action("Rename…", move |view, window, cx| {
            actions::begin_rename(view, crate::window::Rename::Tab(rename.clone()), window, cx)
        }));
        let colored = id.to_string();
        items.push(Item::Colors {
            current: color,
            run: Rc::new(move |color, view, _, cx| {
                tab_action(&view.workspace.clone(), &colored, TabAction::Color { color }, cx)
            }),
        });
        items.push(Item::Separator);
        if view.state(cx).and_then(|state| state.project_of(id)).is_some_and(|project| !project.is_scratch()) {
            let moved = id.to_string();
            items.push(menu::action("Move Out of Project", move |view, _, cx| move_out(view, &moved, cx)));
        }
        if super::computers::hands_over(view, id, cx) {
            let moved = id.to_string();
            items.push(menu::action("Hand Over to Another Computer…", move |view, window, cx| {
                super::computers::hand_over(view, &moved, window, cx)
            }));
        }
        let own = view.state(cx).filter(|state| state.host.is_none() && state.scratch.tabs.iter().any(|tab| tab == id));
        if own.is_some_and(|state| !state.nucleus.ideas.iter().any(|idea| idea.tab.as_deref() == Some(id))) {
            let left = id.to_string();
            items.push(menu::action("Take Out of This Workspace", move |_, _, cx| let_go(&left, cx)));
        }
        if let Some(key) = hosted {
            let on = catalog(&key, cx).and_then(|catalog| Some(!catalog.tab(&tab_of(id))?.muted)).unwrap_or(true);
            let tab = id.to_string();
            items.push(menu::action(actions::notifications_label(on), move |view, _, cx| {
                tab_action(&view.workspace.clone(), &tab, TabAction::Mute { muted: on }, cx)
            }));
        }
        let closed = id.to_string();
        items.push(menu::action("Close Tab", move |view, window, cx| actions::close_tab(view, &closed, window, cx)));
        items.push(Item::Separator);
    }
    if hosted.is_none() {
        let (on, tab) = (view.store(cx).notifies(id, cx), id.to_string());
        items.push(menu::action(actions::notifications_label(on), move |_, _, cx| {
            actions::set_tab_notifications(&tab, !on, cx)
        }));
    }
    items.push(menu::copy("Copy Title", title));
    items
}

pub fn project_menu(view: &WorkspaceView, path: &Path, cx: &App) -> Vec<Item> {
    let workspace = view.workspace.clone();
    let Some((key, remote_path)) = owner(&workspace, path, cx) else { return Vec::new() };
    let own = view.state(cx).is_some_and(|state| state.host.is_none());
    let catalog = catalog(&key, cx).unwrap_or_default();
    if own && !catalog.control {
        return own_project_items(view, path, cx);
    }
    let project = view.state(cx).and_then(|state| state.project(path)).cloned();
    let scratch = project.as_ref().is_none_or(|project| project.is_scratch());
    let mut items = Vec::new();
    if catalog.control {
        let (agent, shell) = (path.to_path_buf(), path.to_path_buf());
        items.push(menu::action("New Agent…", move |view, window, cx| launch(view, &agent, Some(true), window, cx)));
        items.push(menu::action("New Shell…", move |view, window, cx| launch(view, &shell, Some(false), window, cx)));
        if !scratch {
            let panel = path.to_path_buf();
            items.push(menu::action("New Terminal", move |view, _, cx| new_terminal(view, &panel, cx)));
        }
        items.push(Item::Separator);
    }
    if !scratch {
        let download = remote_path.clone();
        items.push(menu::action("Download File…", move |view, window, cx| {
            super::files::pick_download(view, key, download.clone(), window, cx)
        }));
        if catalog.control {
            let upload = remote_path.clone();
            items.push(menu::action("Upload Files…", move |view, _, cx| {
                super::files::pick_upload(key, upload.clone(), String::new(), view.workspace.clone(), cx)
            }));
            items.push(Item::Separator);
            if own {
                items.extend(own_project_items(view, path, cx));
                return items;
            }
            let renamed = path.to_path_buf();
            items.push(menu::action("Rename…", move |view, window, cx| {
                actions::begin_rename(view, crate::window::Rename::Project(renamed.clone()), window, cx)
            }));
            let colored = path.to_path_buf();
            items.push(Item::Colors {
                current: project.as_ref().and_then(|project| project.color),
                run: Rc::new(move |color, view, _, cx| {
                    project_action(&view.workspace.clone(), &colored, Action::ColorProject { color }, cx)
                }),
            });
            items.extend(move_items(&catalog, &remote_path, view.state(cx).map_or("", |state| &state.name), path));
            items.push(Item::Separator);
            let shown = view.state(cx).map(|state| state.name.as_str());
            let mut listed = catalog.projects.iter();
            let listed = listed.find(|item| item.path == remote_path && Some(item.workspace.as_str()) == shown);
            let (on, muted) = (listed.is_none_or(|item| !item.muted), path.to_path_buf());
            items.push(menu::action(actions::notifications_label(on), move |view, _, cx| {
                project_action(&view.workspace.clone(), &muted, Action::MuteProject { muted: on }, cx)
            }));
            let closed = path.to_path_buf();
            let label = match project.as_ref().is_some_and(|project| project.computer.is_some()) {
                true => "Take Out of This Workspace",
                false => "Close Project",
            };
            items.push(menu::action(label, move |view, window, cx| close_project(view, &closed, window, cx)));
            items.push(Item::Separator);
        }
        items.push(menu::copy("Copy Path", super::place::plain(path)));
    }
    items
}

fn move_items(catalog: &Catalog, project: &str, workspace: &str, path: &Path) -> Vec<Item> {
    let holds = |name: &str| catalog.projects.iter().any(|item| item.path == project && item.workspace == name);
    let others = catalog.workspaces.iter().filter(|item| item.name != workspace && !holds(&item.name));
    let mut items = vec![Item::Header("Move to workspace".into())];
    items.extend(others.map(|item| {
        let (name, path) = (item.name.clone(), path.to_path_buf());
        menu::action(format!("  {name}"), move |view, _, cx| {
            project_action(&view.workspace, &path, Action::MoveProject { workspace: name.clone() }, cx)
        })
    }));
    let path = path.to_path_buf();
    items.push(menu::action("  New Workspace…", move |view, window, cx| {
        let path = path.clone();
        actions::prompt(view, "new workspace", "", window, cx, move |workspace, view, _, cx| {
            if !workspace.is_empty() {
                project_action(&view.workspace, &path, Action::MoveProject { workspace }, cx);
            }
        });
    }));
    items
}

fn own_project_items(view: &WorkspaceView, path: &Path, cx: &App) -> Vec<Item> {
    let project = view.state(cx).and_then(|state| state.project(path));
    let color = project.and_then(|project| project.color);
    let on = project.and_then(|project| project.notifications);
    let on = on.or(view.state(cx).and_then(|state| state.notifications)).unwrap_or(true);
    let [renamed, colored, muted, closed] = [(); 4].map(|_| path.to_path_buf());
    let mut items = vec![
        menu::action("Rename…", move |view, window, cx| {
            actions::begin_rename(view, crate::window::Rename::Project(renamed.clone()), window, cx)
        }),
        Item::Colors {
            current: color,
            run: Rc::new(move |color, view, _, cx| {
                actions::color_project(&view.workspace.clone(), &colored, color, cx)
            }),
        },
    ];
    items.extend(actions::move_items(view, path, cx));
    items.extend([
        Item::Separator,
        menu::action(actions::notifications_label(on), move |view, _, cx| {
            actions::set_project_notifications(&view.workspace.clone(), &muted, !on, cx)
        }),
        menu::action("Take Out of This Workspace", move |view, window, cx| {
            actions::remove_project(&view.workspace.clone(), &closed, cx);
            view.focus_current(window, cx);
        }),
        Item::Separator,
        menu::copy("Copy Path", super::place::plain(path)),
    ]);
    items
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }
}

fn ask_name(
    view: &mut WorkspaceView,
    title: &str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    done: impl Fn(String, &WorkspaceView, &mut App) + 'static,
) {
    actions::prompt(view, title, value, window, cx, move |text, view, _, cx| {
        if !text.is_empty() {
            done(text, view, cx);
        }
    });
}

pub fn file_menu(view: &WorkspaceView, root: &Path, path: &str, is_dir: bool, cx: &App) -> Vec<Item> {
    let Some((key, project)) = owner(&view.workspace, root, cx) else { return Vec::new() };
    let control = control_of(&view.workspace, root, cx);
    let folder = if is_dir {
        path.to_string()
    } else {
        path.rsplit_once('/').map(|(parent, _)| parent.to_string()).unwrap_or_default()
    };
    let mut items = Vec::new();
    if control {
        for (label, directory) in [("New File…", false), ("New Folder…", true)] {
            let (folder, root) = (folder.clone(), root.to_path_buf());
            items.push(menu::action(label, move |view, window, cx| {
                let (folder, root) = (folder.clone(), root.clone());
                ask_name(view, label.trim_end_matches('…'), "", window, cx, move |name, view, cx| {
                    let path = join(&folder, name.trim_matches('/'));
                    let action = Action::Create { path: path.clone(), folder: directory };
                    acting(&root, action, view, cx, move |view, root, window, cx| {
                        if !directory {
                            crate::file_view::open_file(view, root, &path, None, window, cx);
                        }
                    });
                });
            }));
        }
        let (upload, project) = (folder.clone(), project.clone());
        items.push(menu::action("Upload Files…", move |view, _, cx| {
            super::files::pick_upload(key, project.clone(), upload.clone(), view.workspace.clone(), cx)
        }));
        items.push(Item::Separator);
        items.extend(crate::file_ops::paste_item(root, &folder, cx));
    }
    if !path.is_empty() {
        items.extend(control.then(|| crate::file_ops::pick_item("Cut", root, path, true)));
        items.push(crate::file_ops::pick_item("Copy", root, path, false));
        items.push(Item::Separator);
        if !is_dir {
            let (download, project) = (path.to_string(), project.clone());
            items.push(menu::action("Download…", move |view, _, cx| {
                super::files::save(key, project.clone(), download.clone(), view.workspace.clone(), cx)
            }));
        }
        if control {
            let (from, base) = (path.to_string(), root.to_path_buf());
            let name = path.rsplit('/').next().unwrap_or(path).to_string();
            items.push(menu::action("Rename…", move |view, window, cx| {
                let (from, base) = (from.clone(), base.clone());
                let parent = from.rsplit_once('/').map(|(parent, _)| parent.to_string()).unwrap_or_default();
                ask_name(view, "Rename", &name, window, cx, move |name, view, cx| {
                    rename_file(view, &base, from.clone(), join(&parent, &name), cx)
                });
            }));
            let (moved, base) = (path.to_string(), root.to_path_buf());
            items.push(menu::action("Move…", move |view, window, cx| {
                let (from, base) = (moved.clone(), base.clone());
                ask_name(view, "Move", &moved, window, cx, move |to, view, cx| {
                    rename_file(view, &base, from.clone(), to, cx)
                });
            }));
            let (copied, copy_base) = (path.to_string(), root.to_path_buf());
            items.push(menu::action("Duplicate", move |view, _, cx| {
                project_action(&view.workspace.clone(), &copy_base, Action::Duplicate { path: copied.clone() }, cx)
            }));
            let (deleted, delete_base) = (path.to_string(), root.to_path_buf());
            items.push(menu::action("Delete", move |_, window, cx| {
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &format!("Delete {}?", deleted.rsplit('/').next().unwrap_or(&deleted)),
                    Some("It goes to the trash of the other computer."),
                    &["Delete", "Cancel"],
                    cx,
                );
                let (root, path) = (delete_base.clone(), deleted.clone());
                cx.spawn(async move |view, cx| {
                    if answer.await == Ok(0) {
                        let action = Action::Delete { path: path.clone() };
                        let _ = view.update(cx, |view, cx| moving(&root, path, None, action, view, cx));
                    }
                })
                .detach();
            }));
            items.push(Item::Separator);
            let (opened, revealed, open_base) = (path.to_string(), path.to_string(), root.to_path_buf());
            let reveal_root = open_base.clone();
            items.push(menu::action("Open on That Computer", move |view, _, cx| {
                project_action(&view.workspace.clone(), &open_base, Action::Open { path: opened.clone() }, cx)
            }));
            items.push(menu::action("Reveal on That Computer", move |view, _, cx| {
                project_action(&view.workspace.clone(), &reveal_root, Action::Reveal { path: revealed.clone() }, cx)
            }));
            items.push(Item::Separator);
        }
        items.push(menu::copy("Copy Path", super::place::plain(&root.join(path))));
        items.push(menu::copy("Copy Relative Path", path.to_string()));
    } else {
        items.push(menu::copy("Copy Path", super::place::plain(root)));
    }
    items
}

pub fn add_here(view: &mut WorkspaceView, key: Key, raw: String, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    let hosted = host(&workspace, cx).zip(view.state(cx).map(|state| state.name.clone()));
    cx.spawn(async move |view, cx| {
        let mut path = super::place::path(&key, &raw);
        if let Some((host, name)) = hosted {
            let request = Request::AddProject { path: path.to_string_lossy().into_owned(), workspace: Some(name) };
            if !cx.update(|cx| accepted(workspace.clone(), host, request, cx)).await {
                return;
            }
            path = super::place::path(&host, &path.to_string_lossy());
        }
        cx.update(|cx| {
            store::store(cx).update(cx, |store, cx| store.add_away(&workspace, path.clone(), cx));
            if let Some(uplink) = super::uplink(cx) {
                uplink.update(cx, |uplink, cx| uplink.sync_remotes(&key, cx));
            }
        });
        let _ = view.update(cx, |view, cx| {
            store::store(cx).update(cx, |store, cx| {
                store.select(&view.workspace, Some(crate::persist::Selected::Project(path)), cx)
            })
        });
    })
    .detach();
}

pub fn rename_workspace(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(key) = host(&view.workspace, cx).filter(|_| control(&view.workspace, cx)) else { return };
    let current = view.state(cx).map(|state| state.name.clone()).unwrap_or_default();
    actions::prompt(view, "rename workspace", &current.clone(), window, cx, move |name, view, _, cx| {
        if name.is_empty() || name == current {
            return;
        }
        let Some(uplink) = super::uplink(cx) else { return };
        let request = Request::RenameWorkspace { workspace: current.clone(), name: name.clone() };
        let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
        let id = view.workspace.clone();
        cx.spawn(async move |_, cx| match answered.await {
            Ok(Response::Failed { reason }) => cx.update(|cx| actions::alert(&id, "Not renamed", reason, cx)),
            Ok(_) => cx.update(|cx| {
                store::store(cx).update(cx, |store, cx| {
                    if let Some(remote) = store.remotes.iter_mut().find(|remote| remote.id == id) {
                        remote.name = name.clone();
                    }
                    store.changed(cx);
                });
                if let Some(uplink) = super::uplink(cx) {
                    uplink.update(cx, |uplink, cx| uplink.sync_remotes(&key, cx));
                }
            }),
            Err(_) => {}
        })
        .detach();
    });
}

pub fn workspace_menu(view: &WorkspaceView, cx: &App) -> Vec<Item> {
    let mut items = vec![menu::command("Open Project…", "open_project", cx)];
    if control(&view.workspace, cx) {
        items.push(menu::command("Rename Workspace…", "rename_workspace", cx));
    }
    let Some(key) = host(&view.workspace, cx) else { return items };
    let name = view.state(cx).map(|state| state.name.clone()).unwrap_or_default();
    let muted = catalog(&key, cx)
        .is_some_and(|catalog| catalog.workspaces.iter().any(|workspace| workspace.name == name && workspace.muted));
    if control(&view.workspace, cx) {
        items.push(Item::Separator);
        items.push(menu::action(actions::notifications_label(!muted), move |view, _, cx| {
            let request = Request::MuteWorkspace { workspace: name.clone(), muted: !muted };
            send(view.workspace.clone(), key, request, cx);
        }));
    }
    items
}

fn stale_history(key: &Key, cx: &App) -> bool {
    super::uplink(cx)
        .and_then(|uplink| uplink.read(cx).histories.get(key).map(|(at, _)| at.elapsed()))
        .is_none_or(|age| age > std::time::Duration::from_secs(15))
}

fn fetch_history(
    key: Key,
    cx: &mut Context<WorkspaceView>,
    then: impl FnOnce(&mut WorkspaceView, &mut Context<WorkspaceView>) + 'static,
) {
    let Some(uplink) = super::uplink(cx).filter(|uplink| uplink.read(cx).links.contains_key(&key)) else { return };
    let answered = uplink.update(cx, |uplink, _| {
        let list = uplink.histories.get(&key).and_then(|(_, list)| list.clone());
        uplink.histories.insert(key, (std::time::Instant::now(), list));
        uplink.ask(key, Request::History)
    });
    cx.spawn(async move |view, cx| {
        let Ok(Response::History { conversations }) = answered.await else {
            uplink.update(cx, |uplink, _| uplink.histories.retain(|other, (_, list)| *other != key || list.is_some()));
            return;
        };
        cx.update(|cx| {
            if let Some(uplink) = super::uplink(cx) {
                uplink.update(cx, |uplink, _| {
                    uplink.histories.insert(key, (std::time::Instant::now(), Some(conversations)));
                });
            }
            store::store(cx).update(cx, |_, cx| cx.notify());
        });
        let _ = view.update(cx, then);
    })
    .detach();
}

fn cached_conversations(view: &WorkspaceView, key: &Key, cx: &App) -> Option<Vec<super::protocol::RemoteConversation>> {
    let list = super::uplink(cx)?.read(cx).histories.get(key)?.1.clone()?;
    let projects: Vec<String> = view
        .state(cx)
        .map(|state| {
            let owned = |project: &store::Project| {
                owner(&state.id, &project.path, cx).filter(|(owner, _)| owner == key).map(|(_, raw)| raw)
            };
            state.all_projects().filter_map(owned).collect()
        })
        .unwrap_or_default();
    Some(list.into_iter().filter(|item| projects.contains(&item.project)).collect())
}

pub fn conversations(
    view: &WorkspaceView,
    key: Key,
    cx: &mut Context<WorkspaceView>,
) -> Option<Vec<super::protocol::RemoteConversation>> {
    if stale_history(&key, cx) {
        fetch_history(key, cx, |_, _| {});
    }
    cached_conversations(view, &key, cx)
}

pub fn history_elsewhere(
    view: &WorkspaceView,
    query: &str,
    cx: &mut Context<WorkspaceView>,
) -> Vec<(Key, super::protocol::RemoteConversation, String)> {
    let mut keys: Vec<Key> = Vec::new();
    for key in view.state(cx).into_iter().flat_map(|state| &state.projects).filter_map(|project| project.away()) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let mut found = Vec::new();
    for key in keys {
        let Some(list) = conversations(view, key, cx) else { continue };
        let device = super::uplink(cx).map(|uplink| uplink.read(cx).device_name(&key)).unwrap_or_default();
        let matching =
            list.into_iter().filter(|item| crate::sidebar::matches(query, &[&item.title, &item.cwd, &device]));
        found.extend(matching.map(|item| (key, item, device.clone())));
    }
    found
}

pub fn history_gaps(view: &WorkspaceView, cx: &App) -> Vec<String> {
    let mut gaps = Vec::new();
    for project in view.state(cx).into_iter().flat_map(|state| &state.projects) {
        let Some(key) = project.away().filter(|key| cached_conversations(view, key, cx).is_none()) else { continue };
        if let Some(reason) = super::computers::absent(&view.workspace, &project.path, cx)
            && !gaps.contains(&(key, reason.clone()))
        {
            gaps.push((key, reason));
        }
    }
    gaps.into_iter().map(|(_, reason)| reason).collect()
}

pub fn history_row(
    view: &WorkspaceView,
    key: Key,
    item: super::protocol::RemoteConversation,
    device: Option<String>,
    cx: &mut Context<WorkspaceView>,
) -> gpui::AnyElement {
    use gpui::{
        InteractiveElement, IntoElement, MouseButton, ParentElement, StatefulInteractiveElement, Styled, div, px,
    };
    let theme = crate::ui::theme(cx);
    let control = control_of(&view.workspace, &super::place::path(&key, &item.project), cx);
    let folder = device.map(|device| format!("{device} · {}", item.cwd)).unwrap_or_else(|| item.cwd.clone());
    let key = Some(key);
    let age = crate::history::relative_age(std::time::UNIX_EPOCH + std::time::Duration::from_secs(item.modified));
    let (glyph, color) = icons::agent(&item.agent);
    let (resume, menu_id, title) = (item.id.clone(), item.id.clone(), item.title.clone());
    div()
        .id(gpui::SharedString::from(format!(
            "remote-history-{}-{}",
            key.map(|key| wire::fingerprint(&key)).unwrap_or_default(),
            item.id
        )))
        .flex()
        .flex_col()
        .px(px(8.0))
        .py(px(3.0))
        .hover(|style| style.bg(theme.hover))
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(div().text_color(color.color(theme.dark)).child(glyph))
                .child(div().flex_1().truncate().child(item.title.clone())),
        )
        .child(
            div().pl(px(20.0)).truncate().text_color(theme.faint).child(format!("{} · {age} · {folder}", item.profile)),
        )
        .on_click(cx.listener(move |view, _, _, cx| {
            if let Some(key) = key.filter(|_| control) {
                resume_there(view.workspace.clone(), key, resume.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                let mut items = Vec::new();
                if let Some(key) = key.filter(|_| control) {
                    let id = menu_id.clone();
                    items.push(menu::action("Resume", move |view, _, cx| {
                        resume_there(view.workspace.clone(), key, id.clone(), cx)
                    }));
                    items.push(Item::Separator);
                }
                items.push(menu::copy("Copy Title", title.clone()));
                items.push(menu::copy("Copy Conversation ID", menu_id.clone()));
                view.open_menu(event.position, items, cx);
            }),
        )
        .into_any_element()
}

pub fn history_rows(view: &WorkspaceView, query: &str, cx: &mut Context<WorkspaceView>) -> Vec<gpui::AnyElement> {
    use gpui::{IntoElement, ParentElement, Styled, div, px};
    let theme = crate::ui::theme(cx);
    let Some(key) = host(&view.workspace, cx) else { return Vec::new() };
    let Some(list) = conversations(view, key, cx) else {
        let place = div().p(px(10.0)).text_color(theme.muted);
        let place = match super::computers::missing(&view.workspace, cx) {
            Some((reason, _)) => place.child(reason),
            None => place.child(crate::ui::loading("history-loading", "Loading", &theme)),
        };
        return vec![place.into_any_element()];
    };
    let matching = list.into_iter().filter(|item| crate::sidebar::matches(query, &[&item.title, &item.cwd]));
    let mut rows: Vec<_> = matching.map(|item| history_row(view, key, item, None, cx)).collect();
    if rows.is_empty() {
        rows.push(div().p(px(10.0)).text_color(theme.faint).child("no conversations").into_any_element());
    }
    rows
}

pub fn branches(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(root) = view.current_project_path(cx).filter(|path| !path.as_os_str().is_empty()) else { return };
    let backend = crate::backend::Backend::of(&view.workspace, &root, cx);
    let listed = backend.ask::<(Option<String>, Vec<String>)>(crate::backend::Query::Branches { limit: 30 }, cx);
    let control = control_of(&view.workspace, &root, cx);
    cx.spawn_in(window, async move |this, cx| {
        let Some((current, list)) = listed.await else { return };
        let _ = this.update_in(cx, |view, window, cx| {
            let mut items = Vec::new();
            for branch in list {
                let (target, name) = (root.clone(), branch.clone());
                items.push(
                    palette::Item::new(branch.clone(), move |view, _, cx| {
                        if control {
                            project_action(
                                &view.workspace.clone(),
                                &target,
                                Action::Switch { branch: name.clone() },
                                cx,
                            );
                        }
                    })
                    .glyph(icons::BRANCH, None)
                    .detail(if Some(&branch) == current.as_ref() { "current" } else { "" }),
                );
            }
            if control {
                let target = root.clone();
                items.push(
                    palette::Item::new("New Branch…", move |view, window, cx| {
                        let target = target.clone();
                        actions::prompt(view, "new branch", "", window, cx, move |name, view, _, cx| {
                            if !name.is_empty() {
                                project_action(&view.workspace.clone(), &target, Action::Branch { name, at: None }, cx);
                            }
                        });
                    })
                    .glyph(icons::ADD, None),
                );
            }
            let palette = cx.new(|cx| Palette::new("branch", "switch branch", items, 0, cx));
            view.show_palette(palette, window, cx);
        });
    })
    .detach();
}

fn with_folders(files: Vec<String>) -> std::collections::HashSet<String> {
    let mut all = std::collections::HashSet::new();
    for file in &files {
        for (at, _) in file.rmatch_indices('/') {
            if !all.insert(file[..=at].to_string()) {
                break;
            }
        }
    }
    all.extend(files);
    all
}

pub fn project_files(key: Key, root: &Path, cx: &mut App) -> Option<super::FileList> {
    let uplink = super::uplink(cx)?;
    let (raw, root) = (root.to_path_buf(), super::place::path(&key, &root.to_string_lossy()));
    let revision = store::store(cx).read(cx).revision(&root);
    let (stale, files) = match uplink.read(cx).files.get(&root) {
        Some((at, files)) => (*at != revision, files.clone()),
        None => (true, None),
    };
    if stale {
        let kept = files.clone();
        uplink.update(cx, |uplink, _| uplink.files.insert(root.clone(), (revision, kept)));
        let backend = crate::backend::Backend::Remote { key, root: raw };
        let asked = backend.ask::<Vec<String>>(crate::backend::Query::Files, cx);
        cx.spawn(async move |cx| {
            let Some(list) = asked.await else { return };
            cx.update(|cx| {
                if let Some(uplink) = super::uplink(cx) {
                    uplink.update(cx, |uplink, _| {
                        if let Some(entry) = uplink.files.get_mut(&root) {
                            entry.1 = Some(std::sync::Arc::new(with_folders(list)));
                        }
                    });
                }
            });
        })
        .detach();
    }
    files
}

pub fn refresh_palette(
    view: &WorkspaceView,
    palette: gpui::Entity<Palette>,
    project: std::path::PathBuf,
    cx: &mut Context<WorkspaceView>,
) {
    let owned = owner(&view.workspace, &project, cx).map(|(key, _)| key);
    let Some(key) = owned.filter(|key| control_of(&view.workspace, &project, cx) && stale_history(key, cx)) else {
        return;
    };
    fetch_history(key, cx, move |view, cx| {
        let rows = palette_items(view, &project, cx);
        palette.update(cx, |palette, cx| {
            let conversation = |item: &palette::Item| item.kind == Some(palette::Kind::Conversation);
            let mut items: Vec<palette::Item> =
                palette.items.iter().filter(|item| !conversation(item)).cloned().collect();
            items.extend(rows.into_iter().filter(conversation));
            palette.set_items(items, cx);
        });
    });
}

pub fn palette_items(view: &WorkspaceView, project: &Path, cx: &App) -> Vec<palette::Item> {
    let owned = owner(&view.workspace, project, cx).filter(|_| control_of(&view.workspace, project, cx));
    let Some((key, wanted)) = owned else { return Vec::new() };
    let theme = view.theme(cx);
    let mut items = Vec::new();
    for launcher in launchers(&view.workspace, project, cx) {
        let (path, name) = (project.to_path_buf(), launcher.name.clone());
        let pick = super::mirror_id(&key, &launcher.name);
        let item = palette::Item::new(
            format!("New {}: {}", if launcher.agent { "Tab" } else { "Shell" }, launcher.name),
            move |view, _, cx| open_launcher(view, &path, &name, cx),
        )
        .subtitle(launcher.command.clone());
        items.push(
            if launcher.agent {
                let (glyph, color) = icons::agent(&launcher.command);
                item.glyph(glyph, Some(color.color(theme.dark)))
                    .kind(palette::Kind::Agent, format!("agent:{pick}"))
                    .keywords([launcher.command.to_lowercase(), "agent".to_string()])
            } else {
                item.glyph(icons::TERMINAL, None)
                    .kind(palette::Kind::Shell, format!("shell:{pick}"))
                    .keywords(["terminal", "shell"])
            }
            .rank(4),
        );
    }
    let list = cached_conversations(view, &key, cx).unwrap_or_default();
    for conversation in list.into_iter().filter(|conversation| conversation.project == wanted) {
        let age =
            crate::history::relative_age(std::time::UNIX_EPOCH + std::time::Duration::from_secs(conversation.modified));
        let (glyph, color) = icons::agent(&conversation.agent);
        let (workspace, id) = (view.workspace.clone(), conversation.id.clone());
        items.push(
            palette::Item::new(conversation.title.clone(), move |_, _, cx| {
                resume_there(workspace.clone(), key, id.clone(), cx)
            })
            .subtitle(format!("{} · {age}", conversation.profile))
            .glyph(glyph, Some(color.color(theme.dark)))
            .kind(palette::Kind::Conversation, format!("conversation:{}", conversation.id))
            .keywords([conversation.profile.to_lowercase()])
            .rank(2),
        );
    }
    items
}
