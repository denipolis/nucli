use std::time::Instant;

use gpui::Context;
use nucli_core::icons;
use nucli_core::session::Kind;
use nucli_core::uplink::protocol::{
    Action, RemoteChange, RemoteCommit, RemoteConversation, RemoteTab, Request, Reset, Response, TabAction,
};
use nucli_core::uplink::wire::Key;

use crate::home::{Home, Panel, Screen};
use crate::sheet::{Item, Run, Sheet, action, ask, ask_first, confirm, copy};

pub struct Clip {
    pub key: Key,
    pub project: String,
    pub path: String,
    pub cut: bool,
}

fn name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn parent(path: &str) -> String {
    path.rsplit_once('/').map(|(parent, _)| parent.to_string()).unwrap_or_default()
}

fn join(folder: &str, name: &str) -> String {
    let name = name.trim_matches('/');
    if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }
}

pub fn full(project: &str, path: &str) -> String {
    if path.is_empty() { project.to_string() } else { format!("{project}/{path}") }
}

fn notifications(muted: bool) -> String {
    format!("{} notifications", icons::checkbox(!muted))
}

fn short(hash: &str) -> String {
    hash.chars().take(7).collect()
}

pub fn close_tab(key: Key, tab: &RemoteTab) -> Run {
    let id = tab.id.clone();
    let close = move |home: &mut Home, _: &mut gpui::Window, cx: &mut Context<Home>| {
        home.tab_act(key, &id, TabAction::Close, cx)
    };
    if tab.kind == Kind::Agent && tab.running {
        ask_first(format!("close {}?", tab.title), "The agent is still running and will be stopped.", "close", close)
    } else {
        std::rc::Rc::new(close)
    }
}

pub fn delete_entry(key: Key, project: &str, path: &str) -> Run {
    let (root, target) = (project.to_string(), path.to_string());
    ask_first(format!("delete {}?", name(path)), "It is moved to the trash.", "delete", move |home, _, cx| {
        home.act(key, &root, Action::Delete { path: target.clone() }, cx)
    })
}

pub fn close_project(key: Key, project: &str, title: &str) -> Run {
    let root = project.to_string();
    ask_first(
        format!("close {title}?"),
        "Its tabs close and its running agents are stopped.",
        "close",
        move |home, window, cx| {
            home.act(key, &root, Action::CloseProject, cx);
            if matches!(&home.screen, Screen::Project { project, .. } if *project == root) {
                home.back(window, cx);
            }
        },
    )
}

impl Home {
    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    pub fn act(&mut self, key: Key, project: &str, action: Action, cx: &mut Context<Self>) {
        self.send(key, Request::Act { project: project.to_string(), action }, cx);
    }

    pub fn tab_act(&mut self, key: Key, tab: &str, action: TabAction, cx: &mut Context<Self>) {
        self.send(key, Request::Tab { tab: tab.to_string(), action }, cx);
    }

    fn send(&mut self, key: Key, request: Request, cx: &mut Context<Self>) {
        self.send_then(key, request, |_, _| {}, cx);
    }

    pub fn send_then(
        &mut self,
        key: Key,
        request: Request,
        done: impl FnOnce(&mut Home, &mut Context<Home>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let receiver = self.link.update(cx, |link, cx| link.ask(key, request, cx));
        cx.spawn(async move |this, cx| {
            let response = receiver.await.unwrap_or(Response::Failed { reason: "No answer.".into() });
            let _ = this.update(cx, |home, cx| {
                match response {
                    Response::Failed { reason } => home.say(reason),
                    _ => done(home, cx),
                }
                home.refresh_drawer(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn place(&self) -> Option<(Key, String)> {
        match &self.screen {
            Screen::Project { key, project }
            | Screen::File { key, project, .. }
            | Screen::Diff { key, project, .. }
            | Screen::Commit { key, project, .. } => Some((*key, project.clone())),
            _ => None,
        }
    }

    pub fn refresh_drawer(&mut self, cx: &mut Context<Self>) {
        let (Some((key, project)), Some(drawer)) = (self.place(), &self.drawer) else { return };
        let (panel, folder) = (drawer.panel, drawer.folder.clone());
        let request = match panel {
            Panel::Files => Request::Files { project, folder: folder.clone() },
            Panel::Changes => Request::Changes { project },
            Panel::Log => Request::Log { project },
        };
        self.fetch(
            key,
            request,
            move |home, response| {
                if let Some(drawer) = &mut home.drawer
                    && drawer.panel == panel
                    && drawer.folder == folder
                {
                    drawer.data = Some(response);
                }
            },
            cx,
        );
    }

    fn paste_item(&self, key: Key, project: &str, folder: &str) -> Option<Item> {
        let clip = self.clip.as_ref().filter(|clip| clip.key == key)?;
        let (source, from, cut, project, folder) =
            (clip.project.clone(), clip.path.clone(), clip.cut, project.to_string(), folder.to_string());
        Some(action(format!("paste {}", name(&from)), move |home, _, cx| {
            if cut {
                home.clip = None;
            }
            let action = Action::Paste { source: source.clone(), from: from.clone(), folder: folder.clone(), cut };
            home.act(key, &project, action, cx);
        }))
    }

    fn create_items(&self, key: Key, project: &str, folder: &str) -> Vec<Item> {
        let place = if folder.is_empty() { String::new() } else { format!(" in {folder}") };
        [("new file", false), ("new folder", true)]
            .into_iter()
            .map(|(label, is_folder)| {
                let (project, folder) = (project.to_string(), folder.to_string());
                ask(label, format!("{label}{place}"), "", move |text, home, _, cx| {
                    home.act(key, &project, Action::Create { path: join(&folder, &text), folder: is_folder }, cx)
                })
            })
            .collect()
    }

    fn location_items(&self, key: Key, project: &str, path: &str, open: bool) -> Vec<Item> {
        let mut items = Vec::new();
        if open {
            let (project, path) = (project.to_string(), path.to_string());
            items.push(action("open on computer", move |home, _, cx| {
                home.act(key, &project, Action::Open { path: path.clone() }, cx)
            }));
        }
        let (root, target) = (project.to_string(), path.to_string());
        items.push(action("reveal on computer", move |home, _, cx| {
            home.act(key, &root, Action::Reveal { path: target.clone() }, cx)
        }));
        items.push(copy("copy path", full(project, path)));
        if !path.is_empty() {
            items.push(copy("copy relative path", path));
        }
        items
    }

    fn upload_item(&self, key: Key, project: &str, folder: &str) -> Item {
        let (root, folder) = (project.to_string(), folder.to_string());
        action("upload files", move |home, _, cx| home.upload(key, &root, &folder, cx))
    }

    pub fn download(&mut self, key: Key, project: &str, path: &str, cx: &mut Context<Self>) {
        let done = self.link.update(cx, |link, cx| link.download(key, project, path, cx));
        cx.spawn(async move |this, cx| {
            let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
            let _ = this.update(cx, |home, cx| {
                match outcome {
                    Ok(saved) => {
                        let name =
                            saved.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                        home.say(format!("saved {name} to {}", crate::picker::PLACE));
                    }
                    Err(reason) => home.say(reason),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn upload(&mut self, key: Key, project: &str, folder: &str, cx: &mut Context<Self>) {
        let picked = crate::picker::pick(cx);
        let (project, folder) = (project.to_string(), folder.to_string());
        cx.spawn(async move |this, cx| {
            let files = picked.await.unwrap_or_default();
            let _ = this.update(cx, |home, cx| {
                for file in files {
                    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    let done = home.link.update(cx, |link, cx| link.upload(key, &project, &folder, file, cx));
                    cx.spawn(async move |this, cx| {
                        let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
                        let _ = this.update(cx, |home, cx| {
                            match outcome {
                                Ok(_) => home.say(format!("uploaded {name}")),
                                Err(reason) => home.say(reason),
                            }
                            home.refresh_drawer(cx);
                            cx.notify();
                        });
                    })
                    .detach();
                }
            });
        })
        .detach();
    }

    pub fn folder_menu(&self, key: Key, project: &str, folder: &str) -> Sheet {
        let mut items = self.create_items(key, project, folder);
        items.extend(self.paste_item(key, project, folder));
        items.push(self.upload_item(key, project, folder));
        items.extend(self.location_items(key, project, folder, false));
        Sheet::Menu { title: if folder.is_empty() { "project".into() } else { folder.to_string() }, items }
    }

    pub fn entry_menu(&self, key: Key, project: &str, path: &str, is_folder: bool) -> Sheet {
        let folder = if is_folder { path.to_string() } else { parent(path) };
        let mut items = self.create_items(key, project, &folder);
        if is_folder {
            let absolute = full(project, path);
            items.push(action("open as project", move |home, _, cx| {
                home.send(key, Request::AddProject { path: absolute.clone(), workspace: None }, cx)
            }));
        }
        if is_folder {
            items.push(self.upload_item(key, project, path));
        } else {
            let (root, file) = (project.to_string(), path.to_string());
            items.push(action("download", move |home, _, cx| home.download(key, &root, &file, cx)));
        }
        items.extend(self.location_items(key, project, path, true));
        for (label, cut) in [("cut", true), ("copy", false)] {
            let (project, path) = (project.to_string(), path.to_string());
            items.push(action(label, move |home, _, _| {
                home.clip = Some(Clip { key, project: project.clone(), path: path.clone(), cut });
                home.say(format!("{} {}", if cut { "cut" } else { "copied" }, name(&path)));
            }));
        }
        items.extend(self.paste_item(key, project, &folder));
        {
            let (project, path) = (project.to_string(), path.to_string());
            items.push(action("duplicate", move |home, _, cx| {
                home.act(key, &project, Action::Duplicate { path: path.clone() }, cx)
            }));
        }
        {
            let (project, from) = (project.to_string(), path.to_string());
            items.push(ask("rename", format!("rename {}", name(path)), name(path), move |to, home, _, cx| {
                home.act(key, &project, Action::Rename { from: from.clone(), to: join(&parent(&from), &to) }, cx)
            }));
        }
        {
            let (project, from) = (project.to_string(), path.to_string());
            items.push(ask("move", format!("move {}", name(path)), path, move |to, home, _, cx| {
                home.act(key, &project, Action::Rename { from: from.clone(), to }, cx)
            }));
        }
        items.push(Item::Action { label: "delete…".into(), danger: true, run: delete_entry(key, project, path) });
        Sheet::Menu { title: path.to_string(), items }
    }

    pub fn change_menu(&self, key: Key, project: &str, change: &RemoteChange) -> Sheet {
        let deleted = change.status == "D";
        let mut items = Vec::new();
        if !(deleted && !change.staged) {
            let (root, path) = (project.to_string(), change.path.clone());
            items.push(action("open changes", move |home, window, cx| {
                let screen = Screen::Diff { key, project: root.clone(), path: path.clone(), commit: None };
                home.go(screen, window, cx)
            }));
        }
        let paths = vec![change.path.clone()];
        let root = project.to_string();
        if change.staged {
            items.push(action("unstage", move |home, _, cx| {
                home.act(key, &root, Action::Unstage { paths: paths.clone() }, cx)
            }));
        } else {
            let (stage_root, stage_paths) = (root.clone(), paths.clone());
            items.push(action("stage", move |home, _, cx| {
                home.act(key, &stage_root, Action::Stage { paths: stage_paths.clone() }, cx)
            }));
            items.push(confirm(
                "discard changes",
                "discard changes?",
                format!("Discard changes to {}? This cannot be undone. New files go to the trash.", change.path),
                "discard",
                move |home, _, cx| home.act(key, &root, Action::Discard { paths: paths.clone() }, cx),
            ));
        }
        items.extend(self.location_items(key, project, &change.path, !deleted));
        Sheet::Menu { title: change.path.clone(), items }
    }

    pub fn commit_file_menu(&self, key: Key, project: &str, hash: &str, change: &RemoteChange) -> Sheet {
        let mut items = Vec::new();
        {
            let (root, path, hash) = (project.to_string(), change.path.clone(), hash.to_string());
            items.push(action("open changes", move |home, window, cx| {
                let screen =
                    Screen::Diff { key, project: root.clone(), path: path.clone(), commit: Some(hash.clone()) };
                home.go(screen, window, cx)
            }));
        }
        {
            let (root, path) = (project.to_string(), change.path.clone());
            items.push(action("open current version", move |home, window, cx| {
                home.go(Screen::File { key, project: root.clone(), path: path.clone() }, window, cx)
            }));
        }
        if change.status != "D" {
            let (root, path, hash) = (project.to_string(), change.path.clone(), hash.to_string());
            items.push(confirm(
                "restore this version",
                format!("restore {} from this commit?", change.path),
                "The file in the working tree is overwritten.",
                "restore",
                move |home, _, cx| home.act(key, &root, Action::Restore { hash: hash.clone(), path: path.clone() }, cx),
            ));
        }
        items.extend(self.location_items(key, project, &change.path, false));
        Sheet::Menu { title: format!("{} · {}", change.path, short(hash)), items }
    }

    pub fn commit_menu(&self, key: Key, project: &str, commit: &RemoteCommit) -> Sheet {
        let hash = commit.hash.clone();
        let git = |label: String, action: Action| {
            let root = project.to_string();
            self::action(label, move |home, _, cx| home.act(key, &root, action.clone(), cx))
        };
        let mut items = Vec::new();
        for reference in &commit.refs {
            if let Some(remote) = reference.strip_prefix("remote: ") {
                if !remote.ends_with("/HEAD") {
                    items.push(git(format!("check out {remote}"), Action::Track { remote: remote.to_string() }));
                }
            } else if !reference.starts_with("tag: ") && !reference.starts_with("HEAD") {
                let branch = reference.to_string();
                items.push(git(format!("switch to {branch}"), Action::Switch { branch }));
            }
        }
        items.push(git("check out detached".into(), Action::Detach { hash: hash.clone() }));
        for (label, title, tag) in
            [("create branch", "new branch from this commit", false), ("create tag", "new tag on this commit", true)]
        {
            let (root, at) = (project.to_string(), hash.clone());
            items.push(ask(label, title, "", move |name, home, _, cx| {
                let action = if tag {
                    Action::Tag { name, at: at.clone() }
                } else {
                    Action::Branch { name, at: Some(at.clone()) }
                };
                home.act(key, &root, action, cx)
            }));
        }
        items.push(git("cherry-pick".into(), Action::CherryPick { hash: hash.clone() }));
        items.push(git("revert".into(), Action::Revert { hash: hash.clone() }));
        items.push(Item::Header("reset current branch to here".into()));
        items.push(git("soft (keep changes staged)".into(), Action::Reset { hash: hash.clone(), mode: Reset::Soft }));
        items.push(git("mixed (keep changes)".into(), Action::Reset { hash: hash.clone(), mode: Reset::Mixed }));
        {
            let (root, hash) = (project.to_string(), hash.clone());
            items.push(confirm(
                "hard (discard changes)",
                "reset hard?",
                "Uncommitted changes are discarded and later commits leave the branch.",
                "reset",
                move |home, _, cx| home.act(key, &root, Action::Reset { hash: hash.clone(), mode: Reset::Hard }, cx),
            ));
        }
        for reference in &commit.refs {
            let (label, title, detail, action) = if let Some(tag) = reference.strip_prefix("tag: ") {
                (
                    format!("delete tag {tag}"),
                    format!("delete tag {tag}?"),
                    "The tag is removed locally.",
                    Action::DeleteTag { name: tag.to_string() },
                )
            } else if reference.starts_with("remote: ") || reference.starts_with("HEAD") {
                continue;
            } else {
                let branch = reference.as_str();
                (
                    format!("delete branch {branch}"),
                    format!("delete branch {branch}?"),
                    "Commits only on this branch become unreachable.",
                    Action::DeleteBranch { name: branch.to_string() },
                )
            };
            let root = project.to_string();
            items.push(confirm(&label, title, detail, "delete", move |home, _, cx| {
                home.act(key, &root, action.clone(), cx)
            }));
        }
        items.push(copy("copy hash", hash.clone()));
        items.push(copy("copy short hash", short(&hash)));
        items.push(copy("copy message", commit.subject.clone()));
        Sheet::Menu { title: format!("{} {}", short(&hash), commit.subject), items }
    }

    pub fn branch_menu(&self, key: Key, project: &str, current: &str, branches: &[String]) -> Sheet {
        let mut items: Vec<Item> = branches
            .iter()
            .filter(|branch| *branch != current)
            .map(|branch| {
                let (root, branch) = (project.to_string(), branch.clone());
                action(format!("switch to {branch}"), move |home, _, cx| {
                    home.act(key, &root, Action::Switch { branch: branch.clone() }, cx)
                })
            })
            .collect();
        let root = project.to_string();
        items.push(ask("new branch", "new branch", "", move |name, home, _, cx| {
            home.act(key, &root, Action::Branch { name, at: None }, cx)
        }));
        Sheet::Menu { title: format!("on {current}"), items }
    }

    pub fn tab_menu(&self, key: Key, tab: &RemoteTab, scratch: bool) -> Sheet {
        let id = tab.id.clone();
        let mut items = Vec::new();
        {
            let id = id.clone();
            items.push(ask("rename", "rename tab", tab.title.clone(), move |title, home, _, cx| {
                home.tab_act(key, &id, TabAction::Rename { title }, cx)
            }));
        }
        {
            let id = id.clone();
            items.push(Item::Colors {
                current: tab.color,
                run: std::rc::Rc::new(move |color, home, _, cx| home.tab_act(key, &id, TabAction::Color { color }, cx)),
            });
        }
        if !scratch {
            let id = id.clone();
            items
                .push(action("move out of project", move |home, _, cx| home.tab_act(key, &id, TabAction::MoveOut, cx)));
        }
        {
            let (id, muted) = (id.clone(), tab.muted);
            items.push(action(notifications(muted), move |home, _, cx| {
                home.tab_act(key, &id, TabAction::Mute { muted: !muted }, cx)
            }));
        }
        let asks = tab.kind == Kind::Agent && tab.running;
        let label = if asks { "close tab…" } else { "close tab" };
        items.push(Item::Action { label: label.into(), danger: asks, run: close_tab(key, tab) });
        Sheet::Menu { title: tab.title.clone(), items }
    }

    pub fn project_menu(&self, key: Key, project: &str, cx: &Context<Self>) -> Sheet {
        let catalog = self.link.read(cx).online.get(&key).map(|online| online.catalog.clone()).unwrap_or_default();
        let Some(remote) = catalog.projects.iter().find(|item| item.path == project).cloned() else {
            return Sheet::Menu { title: project.to_string(), items: Vec::new() };
        };
        let mut items = Vec::new();
        for launcher in catalog.launchers(&remote.workspace) {
            let (root, name, agent) = (project.to_string(), launcher.name.clone(), launcher.agent);
            items.push(action(format!("new {name}"), move |home, _, cx| home.launch(key, &root, "", &name, agent, cx)));
        }
        {
            let root = project.to_string();
            items.push(ask("rename", "rename project", remote.name.clone(), move |name, home, _, cx| {
                home.act(key, &root, Action::RenameProject { name }, cx)
            }));
        }
        {
            let root = project.to_string();
            items.push(Item::Colors {
                current: remote.color,
                run: std::rc::Rc::new(move |color, home, _, cx| {
                    home.act(key, &root, Action::ColorProject { color }, cx)
                }),
            });
        }
        items.push(Item::Header("move to workspace".into()));
        let mut workspaces: Vec<String> = catalog.projects.iter().map(|item| item.workspace.clone()).collect();
        workspaces.sort();
        workspaces.dedup();
        for workspace in workspaces.into_iter().filter(|workspace| *workspace != remote.workspace) {
            let root = project.to_string();
            items.push(action(workspace.clone(), move |home, _, cx| {
                home.act(key, &root, Action::MoveProject { workspace: workspace.clone() }, cx)
            }));
        }
        {
            let root = project.to_string();
            items.push(ask("new workspace", "new workspace", "", move |workspace, home, _, cx| {
                home.act(key, &root, Action::MoveProject { workspace }, cx)
            }));
        }
        items.extend(self.location_items(key, project, "", false));
        {
            let (root, muted) = (project.to_string(), remote.muted);
            items.push(action(notifications(muted), move |home, _, cx| {
                home.act(key, &root, Action::MuteProject { muted: !muted }, cx)
            }));
        }
        items.push(Item::Action {
            label: "close project…".into(),
            danger: true,
            run: close_project(key, project, &remote.name),
        });
        Sheet::Menu { title: remote.name, items }
    }

    pub fn launcher_menu(&self, key: Key, project: &str, workspace: &str, agent: bool, cx: &Context<Self>) -> Sheet {
        let items = self
            .launchers(key, workspace, agent, cx)
            .into_iter()
            .map(|name| {
                let (root, space) = (project.to_string(), workspace.to_string());
                action(name.clone(), move |home, _, cx| home.launch(key, &root, &space, &name, agent, cx))
            })
            .collect();
        Sheet::Menu { title: if agent { "new agent" } else { "new shell" }.into(), items }
    }

    pub fn workspace_menu(&self, key: Key, workspace: &str, cx: &Context<Self>) -> Sheet {
        let link = self.link.read(cx);
        let catalog = link.online.get(&key).map(|online| &online.catalog);
        let muted = catalog
            .and_then(|catalog| catalog.workspaces.iter().find(|item| item.name == workspace))
            .is_some_and(|item| item.muted);
        let current = workspace.to_string();
        let rename = ask("rename", "rename workspace", workspace, move |name, home, _, cx| {
            home.send(key, Request::RenameWorkspace { workspace: current.clone(), name }, cx)
        });
        let current = workspace.to_string();
        let mute = action(notifications(muted), move |home, _, cx| {
            home.send(key, Request::MuteWorkspace { workspace: current.clone(), muted: !muted }, cx)
        });
        Sheet::Menu { title: workspace.to_string(), items: vec![rename, mute] }
    }

    pub fn conversation_menu(&self, key: Key, item: &RemoteConversation, control: bool) -> Sheet {
        let mut items = Vec::new();
        if control {
            let (id, path) = (item.id.clone(), item.project.clone());
            items
                .push(action("resume", move |home, window, cx| home.resume(key, id.clone(), path.clone(), window, cx)));
        }
        items.push(copy("copy title", item.title.clone()));
        items.push(copy("copy conversation id", item.id.clone()));
        items.push(copy("copy path", item.cwd.clone()));
        Sheet::Menu { title: item.title.clone(), items }
    }

    pub fn show(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.review_sheet = None;
        self.sheet = Some(sheet);
        cx.notify();
    }

    pub fn branches(&mut self, key: Key, project: &str, cx: &mut Context<Self>) {
        let root = project.to_string();
        self.fetch(
            key,
            Request::Branches { project: root.clone() },
            move |home, response| match response {
                Response::Branches { current, branches } => {
                    home.sheet = Some(home.branch_menu(key, &root, &current, &branches))
                }
                Response::Failed { reason } => home.say(reason),
                _ => {}
            },
            cx,
        );
    }
}
