use std::collections::HashSet;

use gpui::Context;

use super::protocol::{Catalog, RemoteWorkspace};
use super::wire::{self, Key};
use super::{Uplink, mirror_id, place, valid_tab};
use crate::persist::Selected;
use crate::store::{self, Host, Project, Workspace};

fn host_of(workspace: &Workspace, key: &str) -> bool {
    workspace.host.as_ref().is_some_and(|host| host.key == key)
}

fn arrange(target: &mut Project, catalog: &Catalog, key: &Key, workspace: Option<&str>, path: &str) {
    let ids = |panel: bool| -> Vec<String> {
        catalog
            .tabs
            .iter()
            .filter(|tab| workspace.is_none_or(|workspace| tab.workspace == workspace))
            .filter(|tab| tab.project == path && tab.panel == panel)
            .map(|tab| mirror_id(key, &tab.id))
            .collect()
    };
    target.tabs = ids(false);
    target.terminals = ids(true);
    if target.active_tab.as_ref().is_some_and(|tab| !target.tabs.contains(tab)) {
        target.active_tab = target.tabs.first().cloned();
    }
    if target.active_terminal.as_ref().is_none_or(|tab| !target.terminals.contains(tab)) {
        target.active_terminal = target.terminals.first().cloned();
    }
    if target.terminals.is_empty() {
        target.terminal_shown = false;
    }
}

fn keeping(state: &mut Workspace, key: &Key, change: impl FnOnce(&mut Workspace)) {
    let place = match &state.selected {
        Some(Selected::Tab(tab)) => state.project_of(tab).map(|project| {
            let index = project.tabs.iter().position(|item| item == tab).unwrap_or(0);
            (project.path.clone(), index)
        }),
        _ => None,
    };
    change(state);
    let tabs: HashSet<String> =
        state.all_projects().flat_map(|project| project.tabs.iter().chain(&project.terminals)).cloned().collect();
    let gone = match &state.selected {
        Some(Selected::Tab(tab)) => {
            place.is_some() && !tabs.contains(tab) || state.host.is_some() && !tabs.contains(tab)
        }
        Some(Selected::Project(path)) => !path.as_os_str().is_empty() && state.project(path).is_none(),
        None => false,
    };
    if gone {
        state.selected = place.and_then(|(path, index)| {
            let project = state.project(&path)?;
            let next =
                project.tabs.get(index).or_else(|| project.tabs.get(index.wrapping_sub(1))).or(project.tabs.last());
            match next {
                Some(tab) => Some(Selected::Tab(tab.clone())),
                None => (!project.is_scratch()).then(|| Selected::Project(path.clone())),
            }
        });
    }
    let theirs = mirror_id(key, "");
    let closed = |tab: &String| tab.starts_with(&theirs) && !tabs.contains(tab);
    state.mru.retain(|entry| !matches!(entry, crate::store::Recent::Tab(tab) if closed(tab)));
    let gone: Vec<String> = state.layouts.iter().flat_map(crate::splits::tabs).filter(closed).collect();
    for tab in gone {
        crate::splits::remove(&mut state.layouts, &tab);
    }
}

fn rename(remote: &mut Workspace, catalog: &Catalog) -> bool {
    let Some(host) = &mut remote.host else { return false };
    let ours = |workspace: &&RemoteWorkspace| match host.workspace.is_empty() {
        true => workspace.name == remote.name,
        false => workspace.id == host.workspace,
    };
    let Some(found) = catalog.workspaces.iter().find(ours) else { return false };
    if host.workspace == found.id && remote.name == found.name {
        return false;
    }
    host.workspace.clone_from(&found.id);
    remote.name.clone_from(&found.name);
    true
}

fn mirror(remote: &mut Workspace, catalog: &Catalog, key: &Key) {
    let name = remote.name.clone();
    let shared = catalog.workspaces.iter().find(|workspace| workspace.name == name).and_then(|w| w.nucleus.as_ref());
    super::nucleus::apply(remote, shared, key);
    keeping(remote, key, |remote| {
        let mut previous = std::mem::take(&mut remote.projects);
        for item in catalog.projects.iter().filter(|project| project.workspace == name) {
            if item.name.is_empty() {
                remote.scratch.color = item.color;
                arrange(&mut remote.scratch, catalog, key, Some(&name), &item.path);
                continue;
            }
            let path = place::path(key, &item.path);
            let mut project = match previous.iter().position(|project| project.path == path) {
                Some(index) => previous.swap_remove(index),
                None => Project::new(path),
            };
            project.name = Some(item.name.clone());
            project.color = item.color;
            (project.offline, project.shut, project.closed) = (item.offline, item.shut, item.closed);
            project.computer = item.computer.clone();
            arrange(&mut project, catalog, key, Some(&name), &item.path);
            remote.projects.push(project);
        }
        if !catalog.projects.iter().any(|project| project.workspace == name && project.name.is_empty()) {
            remote.scratch = Project::default();
        }
    });
}

fn mirror_own(state: &mut Workspace, catalog: &Catalog, key: &Key) -> Vec<Project> {
    let mut gone = Vec::new();
    keeping(state, key, |state| {
        let theirs = |project: &Project| project.away() == Some(*key);
        gone = state
            .projects
            .extract_if(.., |project| {
                let raw = place::raw(&project.path);
                theirs(project) && catalog.whole && !catalog.offers(&raw) && catalog.shelf_of(&raw).is_none()
            })
            .collect();
        for project in state.projects.iter_mut().filter(|project| theirs(project)) {
            let raw = place::raw(&project.path);
            (project.offline, project.shut) = (false, catalog.shut());
            project.closed = catalog.shelf_of(&raw).is_some();
            arrange(project, catalog, key, None, &raw);
        }
    });
    gone
}

fn guided(catalog: &Catalog, mut tabs: HashSet<String>) -> HashSet<String> {
    let children = |tabs: &HashSet<String>| -> Vec<String> {
        let below = catalog.tabs.iter().filter(|tab| tab.parent.as_ref().is_some_and(|parent| tabs.contains(parent)));
        below.map(|tab| tab.id.clone()).filter(|tab| !tabs.contains(tab)).collect()
    };
    loop {
        let more = children(&tabs);
        if more.is_empty() {
            return tabs;
        }
        tabs.extend(more);
    }
}

pub(super) fn settle_led(state: &mut Workspace, led: &[String], key: &Key) {
    let theirs = mirror_id(key, "");
    if led.is_empty() && !state.scratch.tabs.iter().any(|tab| tab.starts_with(&theirs)) {
        return;
    }
    keeping(state, key, |state| {
        let held: HashSet<&String> =
            state.projects.iter().flat_map(|project| project.tabs.iter().chain(&project.terminals)).collect();
        let loose: Vec<&String> = led.iter().filter(|tab| !held.contains(tab)).collect();
        state.scratch.tabs.retain(|tab| !tab.starts_with(&theirs) || loose.contains(&tab));
        for tab in loose {
            if !state.scratch.tabs.contains(tab) {
                state.scratch.tabs.push(tab.clone());
            }
        }
    });
}

impl Uplink {
    pub fn open_remote(&mut self, key: Key, name: &str, cx: &mut Context<Self>) -> String {
        let encoded = wire::encode_key(&key);
        let device = self.device_name(&key);
        let id = store::store(cx).update(cx, |store, cx| {
            let existing = store.remotes.iter_mut().find(|remote| host_of(remote, &encoded) && remote.name == name);
            let id = match existing {
                Some(remote) => {
                    remote.closed = false;
                    remote.id.clone()
                }
                None => {
                    let host = Host { key: encoded, device, workspace: String::new() };
                    let remote = Workspace { host: Some(host), ..Workspace::new(name) };
                    let id = remote.id.clone();
                    store.remotes.push(remote);
                    id
                }
            };
            store.changed(cx);
            id
        });
        self.sync_remotes(&key, cx);
        id
    }

    pub fn sync_remotes(&mut self, key: &Key, cx: &mut Context<Self>) {
        let encoded = wire::encode_key(key);
        let Some((conn, catalog)) = self.links.get(key).and_then(|link| Some((link.conn, link.catalog.clone()?)))
        else {
            return;
        };
        store::store(cx).update(cx, |store, cx| {
            let theirs = store.remotes.iter_mut().filter(|remote| host_of(remote, &encoded));
            let renamed: Vec<_> = theirs
                .filter_map(|remote| rename(remote, &catalog).then(|| (remote.id.clone(), remote.title())))
                .collect();
            for (id, title) in &renamed {
                let (Some(handle), title) = (store.windows.get(id).copied(), title.clone()) else { continue };
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.set_window_title(&title));
                });
            }
            if !renamed.is_empty() {
                store.changed(cx);
            }
        });
        let names: HashSet<String> = store::store(cx)
            .read(cx)
            .remotes
            .iter()
            .filter(|remote| !remote.closed && host_of(remote, &encoded))
            .map(|remote| remote.name.clone())
            .collect();
        let own: HashSet<String> = store::store(cx)
            .read(cx)
            .workspaces
            .iter()
            .filter(|state| !state.closed)
            .flat_map(|state| &state.projects)
            .filter(|project| project.away() == Some(*key))
            .map(|project| place::raw(&project.path))
            .collect();
        let theirs = mirror_id(key, "");
        let raw = |led: &crate::posts::Led| led.tab.strip_prefix(&theirs).map(String::from);
        let led = guided(&catalog, store::store(cx).read(cx).led.iter().filter_map(raw).collect());
        let nuclei = catalog
            .workspaces
            .iter()
            .filter(|workspace| names.contains(&workspace.name))
            .filter_map(|workspace| workspace.nucleus.as_ref()?.tab.as_ref());
        let wanted: Vec<String> = catalog
            .tabs
            .iter()
            .filter(|tab| names.contains(&tab.workspace) || own.contains(&tab.project) || led.contains(&tab.id))
            .chain(nuclei)
            .filter(|tab| valid_tab(&tab.id))
            .map(|tab| tab.id.clone())
            .collect();
        for tab in &wanted {
            self.ensure_mirror(*key, tab, cx);
        }
        let keep: HashSet<String> = wanted.iter().map(|tab| mirror_id(key, tab)).collect();
        let stale: Vec<String> = self
            .mirrors
            .iter()
            .filter(|(id, target)| target.key == *key && !keep.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.close_mirror(&id, cx);
        }
        let device = self.device_name(key);
        let mut gone: Vec<(String, Project)> = Vec::new();
        store::store(cx).update(cx, |store, cx| {
            let mut renamed = false;
            for host in store.remotes.iter_mut().filter_map(|remote| remote.host.as_mut()) {
                if host.key == encoded && host.device != device {
                    host.device = device.clone();
                    renamed = true;
                }
            }
            if renamed {
                store.changed(cx);
            }
            for remote in store.remotes.iter_mut().filter(|remote| !remote.closed && host_of(remote, &encoded)) {
                mirror(remote, &catalog, key);
            }
            store.recall_nucleus_drafts(cx);
            for state in store.workspaces.iter_mut().filter(|state| !state.closed) {
                if state.projects.iter().any(|project| project.away() == Some(*key)) {
                    let left = mirror_own(state, &catalog, key);
                    gone.extend(left.into_iter().map(|project| (state.id.clone(), project)));
                }
                let here = store.led.iter().filter(|led| led.belongs(state)).filter_map(raw).collect();
                let here = guided(&catalog, here);
                let here = catalog.tabs.iter().filter(|tab| here.contains(&tab.id) && !tab.panel);
                let here: Vec<String> =
                    here.map(|tab| mirror_id(key, &tab.id)).filter(|id| keep.contains(id)).collect();
                settle_led(state, &here, key);
            }
            for led in store.led.iter_mut().filter(|led| led.tab.starts_with(&theirs) && !keep.contains(&led.tab)) {
                led.seen = None;
            }
            if !gone.is_empty() {
                store.remember(gone.iter().map(|(_, project)| project));
                store.changed(cx);
            }
            let shown = |project: &&super::protocol::RemoteProject| {
                names.contains(&project.workspace) || own.contains(&project.path)
            };
            for project in catalog.projects.iter().filter(shown) {
                let path = place::path(key, &project.path);
                match project.changes {
                    Some(stat) => store.diffstats.insert(path.clone(), stat),
                    None => store.diffstats.remove(&path),
                };
                store.keep_branch(&path, project.branch.clone());
                let since = |revision: u64| revision.wrapping_add((conn + 1) << 40);
                let revision = since(project.revision);
                store.commit_revisions.insert(path.clone(), project.commits.map_or(revision, since));
                if store.revision(&path) != revision {
                    store.revisions.insert(path.clone(), revision);
                    store.git_revisions.insert(path, revision);
                }
            }
            cx.notify();
        });
        let left = |project: &Project| {
            format!("{} is no longer available on {device}, so it left this workspace.", project.display_name())
        };
        let open = store::store(cx).read(cx);
        self.news.retain(|(workspace, _, path)| {
            let state = open.workspace(workspace).zip(path.as_ref());
            state.is_none_or(|(state, path)| state.project(path).is_none())
        });
        for (workspace, project) in gone {
            self.news.push((workspace, left(&project), Some(project.path)));
        }
        cx.notify();
    }

    pub(crate) fn tell(&mut self, workspace: String, text: String, cx: &mut Context<Self>) {
        self.news.push((workspace, text, None));
        cx.notify();
    }

    pub(super) fn mark_offline(&mut self, key: &Key, cx: &mut Context<Self>) {
        store::store(cx).update(cx, |store, cx| {
            let projects = store.workspaces.iter_mut().flat_map(|state| &mut state.projects);
            projects.filter(|project| project.away() == Some(*key)).for_each(|project| project.offline = true);
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::Layout;
    use crate::uplink::protocol::{RemoteProject, RemoteTab};

    #[test]
    fn a_window_follows_the_new_name_of_its_workspace() {
        let host = Host { key: "key".into(), device: "shed".into(), workspace: String::new() };
        let mut remote = Workspace { host: Some(host), ..Workspace::new("Garden") };
        let named = |names: &[(&str, &str)]| Catalog {
            workspaces: names
                .iter()
                .map(|(id, name)| RemoteWorkspace { id: (*id).into(), name: (*name).into(), ..Default::default() })
                .collect(),
            ..Default::default()
        };
        assert!(rename(&mut remote, &named(&[("a", "Garden"), ("b", "Kitchen")])) && remote.name == "Garden");
        assert!(!rename(&mut remote, &named(&[("a", "Garden")])));
        assert!(rename(&mut remote, &named(&[("a", "Orchard"), ("b", "Garden")])) && remote.name == "Orchard");
        assert!(!rename(&mut remote, &named(&[("b", "Garden")])) && remote.name == "Orchard");
        assert!(!rename(&mut remote, &named(&[("c", "Orchard")])));
        assert!(rename(&mut remote, &named(&[("a", "Meadow"), ("c", "Orchard")])) && remote.name == "Meadow");
        assert!(!rename(&mut remote, &named(&[])));
    }

    #[test]
    fn mirroring_drops_splits_of_closed_tabs() {
        let key = [7; 32];
        let (kept, closed) = (mirror_id(&key, "kept"), mirror_id(&key, "closed"));
        let mut remote = Workspace::new("Personal");
        remote.layouts = vec![Layout::Row {
            children: vec![Layout::Pane { tab: kept.clone() }, Layout::Pane { tab: closed.clone() }],
        }];
        let catalog = Catalog {
            projects: vec![RemoteProject {
                path: "/work".into(),
                name: "work".into(),
                workspace: "Personal".into(),
                ..Default::default()
            }],
            tabs: vec![RemoteTab {
                id: "kept".into(),
                project: "/work".into(),
                workspace: "Personal".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        mirror(&mut remote, &catalog, &key);
        assert_eq!(remote.project(&place::path(&key, "/work")).map(|project| project.tabs.clone()), Some(vec![kept]));
        assert!(remote.layouts.iter().flat_map(crate::splits::tabs).all(|tab| tab != closed));
    }

    #[test]
    fn tabs_of_another_computer_are_never_started_here() {
        let key = [7; 32];
        let project = |path: &str| {
            format!(r#"{{"path":"{path}","tabs":[{{"id":"a","kind":"agent"}}],"terminals":[{{"id":"b"}}]}}"#)
        };
        let away = place::path(&key, "/work").to_string_lossy().into_owned();
        let file = format!(r#"{{"name":"Personal","projects":[{},{}]}}"#, project("/work"), project(&away));
        let own = Workspace::from_file(serde_json::from_str(&file).unwrap());
        let saved: Vec<usize> =
            own.projects.iter().map(|project| project.saved.len() + project.saved_terminals.len()).collect();
        assert_eq!(saved, [2, 0]);
    }

    #[test]
    fn a_workspace_holds_projects_of_this_and_of_another_computer() {
        let key = [7; 32];
        let mut own = Workspace::new("Personal");
        let mut here = Project::new("/work".into());
        here.tabs = vec!["local".into()];
        own.projects = vec![here, Project::new(place::path(&key, "/work"))];
        own.selected = Some(Selected::Tab("local".into()));
        own.mru = vec![crate::store::Recent::Tab("local".into())];
        let tab = |id: &str, project: &str| RemoteTab {
            id: id.into(),
            project: project.into(),
            workspace: "Theirs".into(),
            ..Default::default()
        };
        let catalog = Catalog { tabs: vec![tab("one", "/work"), tab("two", "/other")], ..Default::default() };
        mirror_own(&mut own, &catalog, &key);
        assert_eq!(own.projects[0].tabs, ["local"]);
        assert_eq!(own.projects[1].tabs, [mirror_id(&key, "one")]);
        assert_eq!((own.selected.clone(), own.mru.len()), (Some(Selected::Tab("local".into())), 1));
        own.selected = Some(Selected::Tab(mirror_id(&key, "one")));
        mirror_own(&mut own, &Catalog::default(), &key);
        assert_eq!(own.selected, Some(Selected::Project(place::path(&key, "/work"))));
    }

    #[test]
    fn a_project_leaves_when_it_is_gone_there_and_waits_while_its_workspace_is_closed() {
        let key = [7; 32];
        let mut own = Workspace::new("Personal");
        own.projects = vec![Project::new("/work".into()), Project::new(place::path(&key, "/work"))];
        own.selected = Some(Selected::Project(place::path(&key, "/work")));
        let open = RemoteProject { path: "/work".into(), name: "work".into(), ..Default::default() };
        let shelf = RemoteWorkspace { name: "Shop".into(), shelved: vec!["/work".into()], ..Default::default() };
        let mut heard = |catalog: Catalog| {
            let gone: Vec<_> = mirror_own(&mut own, &catalog, &key).into_iter().map(|project| project.path).collect();
            (gone, own.projects.iter().map(|project| project.closed).collect::<Vec<_>>(), own.selected.is_some())
        };
        let unsure = Catalog::default();
        assert_eq!(heard(unsure), (vec![], vec![false, false], true));
        let closed = Catalog { whole: true, workspaces: vec![shelf], ..Default::default() };
        assert_eq!(heard(closed), (vec![], vec![false, true], true));
        let back = Catalog { whole: true, projects: vec![open], ..Default::default() };
        assert_eq!(heard(back), (vec![], vec![false, false], true));
        let gone = Catalog { whole: true, ..Default::default() };
        assert_eq!(heard(gone), (vec![place::path(&key, "/work")], vec![false], false));
    }
}
