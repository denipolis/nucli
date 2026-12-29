use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use gpui::{App, Context};

use super::act;
use super::net::Outbox;
use super::protocol::{
    Action, LineKind, Message, NucleusAction, RemoteChange, RemoteCommit, RemoteConversation, RemoteEntry, RemoteLine,
    Request, Response, Step, TabAction,
};
use super::wire::Key;
use super::{Uplink, mirror_id, project_key, sharing};
use crate::backend::Query;
use crate::git::{self, GitRef};
use crate::store::Launcher;
use crate::{actions, history, settings, store};

const FILE_LIMIT: usize = 1048576;
const HISTORY_LIMIT: usize = 150;
const LOG_LIMIT: usize = 300;
const BRANCH_LIMIT: usize = 100;

fn failed(reason: impl Into<String>) -> Response {
    Response::Failed { reason: reason.into() }
}

pub(super) const VIEW_ONLY: &str = "This computer lets this device view only.";

fn view_only() -> Response {
    failed(VIEW_ONLY)
}

fn set_keep_awake(control: bool, enabled: bool, set: impl FnOnce(bool) -> bool) -> Response {
    if !control {
        view_only()
    } else if set(enabled) {
        Response::Done
    } else {
        failed("This computer could not change Keep awake.")
    }
}

fn shared_projects(cx: &App) -> Vec<(PathBuf, String)> {
    let store = store::store(cx).read(cx);
    let open = store.workspaces.iter().filter(|workspace| !workspace.closed);
    open.flat_map(|workspace| workspace.projects.iter().map(move |project| (workspace, project)))
        .filter(|(workspace, project)| project.away().is_none() && super::project_on(workspace, project, cx))
        .map(|(_, project)| project)
        .map(|project| (project.path.clone(), workspace_of(&project.path, cx)))
        .collect()
}

pub(super) fn workspace_of(path: &Path, cx: &App) -> String {
    let store = store::store(cx).read(cx);
    store
        .workspaces
        .iter()
        .filter(|workspace| !workspace.closed)
        .find(|workspace| workspace.project(path).is_some())
        .or_else(|| {
            store.workspaces.iter().find(|workspace| !workspace.closed && store.windows.contains_key(&workspace.id))
        })
        .map(|workspace| workspace.id.clone())
        .unwrap_or_default()
}

pub(crate) fn landing(cx: &App) -> Option<String> {
    let store = store::store(cx).read(cx);
    let shown = |state: &&store::Workspace| !state.closed && super::workspace_shared(state, cx);
    let shown: Vec<&store::Workspace> = store.workspaces.iter().filter(shown).collect();
    let last = shown.iter().find(|state| Some(&state.id) == store.last_workspace.as_ref());
    last.or(shown.first()).map(|state| state.id.clone())
}

pub(crate) fn inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let relative = Path::new(relative);
    if relative.components().any(|part| !matches!(part, Component::Normal(_))) {
        return None;
    }
    let path = root.join(relative);
    let resolved = path.canonicalize().ok()?;
    resolved.starts_with(root.canonicalize().ok()?).then_some(path)
}

pub(super) fn resolved(root: &Path, relative: &str) -> Option<PathBuf> {
    inside(root, relative)?
        .canonicalize()
        .ok()
        .filter(|path| root.canonicalize().is_ok_and(|root| path.starts_with(root)))
}

fn confined(root: &Path, relative: &str) -> bool {
    if relative.is_empty() {
        false
    } else if root.join(relative).symlink_metadata().is_ok() {
        inside(root, relative).is_some()
    } else {
        act::target(root, relative).is_ok()
    }
}

fn holder<'a>(cwd: &Path, shared: &'a [(PathBuf, String)], withheld: &[PathBuf]) -> Option<&'a PathBuf> {
    let depth = |root: &Path| root.as_os_str().len();
    let around = shared.iter().map(|(root, _)| root).filter(|root| cwd.starts_with(root));
    let root = around.max_by_key(|root| depth(root))?;
    let nearer = withheld.iter().any(|other| cwd.starts_with(other) && depth(other) > depth(root));
    (!nearer).then_some(root)
}

fn conversation(
    item: history::Conversation,
    shared: &[(PathBuf, String)],
    withheld: &[PathBuf],
    settings: &crate::settings::Settings,
) -> Option<RemoteConversation> {
    let root = holder(&item.cwd, shared, withheld)?;
    Some(RemoteConversation {
        id: item.id,
        title: item.title,
        modified: item.modified.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs()),
        agent: item.kind.command().to_string(),
        profile: settings.agent_name(&item.profile).to_string(),
        cwd: item.cwd.to_string_lossy().into_owned(),
        project: project_key(root),
    })
}

fn change(change: git::Change) -> RemoteChange {
    RemoteChange {
        path: change.path,
        status: change.status.to_string(),
        staged: change.staged,
        added: change.added,
        removed: change.removed,
    }
}

fn reference(reference: GitRef) -> String {
    match reference {
        GitRef::Head => "HEAD".into(),
        GitRef::Current(name) => format!("HEAD -> {name}"),
        GitRef::Branch(name) => name,
        GitRef::Remote(name) => format!("remote: {name}"),
        GitRef::Tag(name) => format!("tag: {name}"),
    }
}

fn read_file(path: &Path) -> Response {
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path)
        .and_then(|file| std::io::Read::read_to_end(&mut std::io::Read::take(file, FILE_LIMIT as u64 + 1), &mut bytes));
    if read.is_err() {
        return failed("The file cannot be read.");
    }
    let binary = bytes.iter().take(8192).any(|byte| *byte == 0);
    let truncated = bytes.len() > FILE_LIMIT;
    let text = if binary {
        String::new()
    } else {
        String::from_utf8_lossy(&bytes[..bytes.len().min(FILE_LIMIT)]).into_owned()
    };
    Response::File { text, truncated, binary }
}

fn list_folder(path: &Path, folders_only: bool) -> Vec<RemoteEntry> {
    let Ok(read) = std::fs::read_dir(path) else { return Vec::new() };
    let mut entries: Vec<RemoteEntry> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let folder = entry.path().is_dir();
            let hidden = name == ".git" || name == ".DS_Store" || (folders_only && name.starts_with('.'));
            (!hidden && (folder || !folders_only)).then_some(RemoteEntry { name, folder })
        })
        .collect();
    entries.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    entries
}

fn answer(request: Request, root: PathBuf) -> Response {
    match request {
        Request::Files { folder, .. } => match resolved(&root, &folder) {
            Some(path) => Response::Files { entries: list_folder(&path, false) },
            None => failed("This folder is outside the project."),
        },
        Request::File { path, .. } => match resolved(&root, &path) {
            Some(path) => read_file(&path),
            None => failed("This file was not found in the project."),
        },
        Request::Changes { .. } => match git::status(&root) {
            Some(status) => {
                Response::Changes { branch: status.branch, changes: status.changes.into_iter().map(change).collect() }
            }
            None if !git::installed() => failed(git::ABSENT_THERE),
            None => failed("This project is not a git repository."),
        },
        Request::Diff { path, .. } if !confined(&root, &path) => failed("This file is outside the project."),
        Request::Diff { commit: Some(hash), .. } if act::hash(&hash).is_err() => failed("This is not a commit."),
        Request::Commit { hash, .. } if act::hash(&hash).is_err() => failed("This is not a commit."),
        Request::Diff { path, commit, .. } => match git::file_diff(&root, &path, commit.as_deref()) {
            Some(lines) => Response::Diff {
                lines: lines
                    .into_iter()
                    .map(|line| RemoteLine {
                        kind: match line.kind {
                            git::LineKind::Context => LineKind::Context,
                            git::LineKind::Added => LineKind::Added,
                            git::LineKind::Removed => LineKind::Removed,
                        },
                        text: line.text,
                        old: line.old,
                        new: line.new,
                    })
                    .collect(),
            },
            None => failed("No changes to show."),
        },
        Request::Log { .. } => match git::log(&root, LOG_LIMIT) {
            Some(commits) => Response::Log {
                commits: commits
                    .into_iter()
                    .map(|commit| RemoteCommit {
                        hash: commit.hash,
                        parents: commit.parents,
                        refs: commit.refs.into_iter().map(reference).collect(),
                        author: commit.author,
                        time: commit.time,
                        subject: commit.subject,
                    })
                    .collect(),
            },
            None => failed("This project has no git history."),
        },
        Request::Commit { hash, .. } => match git::commit_details(&root, &hash) {
            Some(details) => Response::Commit {
                date: details.date,
                message: details.message,
                stats: details.stats,
                changes: git::commit_changes(&root, &hash).unwrap_or_default().into_iter().map(change).collect(),
            },
            None => failed("The commit was not found."),
        },
        Request::Tree { .. } => Response::Tree { files: super::transfers::tree(&root) },
        Request::Query { query, .. } => match crate::backend::answer(&root, query) {
            Ok(value) => Response::Answer { value },
            Err(reason) => failed(reason),
        },
        Request::Branches { .. } => Response::Branches {
            current: git::status(&root).map(|status| status.branch).unwrap_or_default(),
            branches: git::branches(&root, BRANCH_LIMIT),
        },
        _ => failed("Unsupported request."),
    }
}

fn any_file(path: &str) -> Option<PathBuf> {
    let path = crate::paths::expand(path);
    (path.is_absolute() && path.is_file()).then_some(path)
}

fn answer_any_file(request: Request) -> Response {
    let missing = || failed("This file was not found.");
    match request {
        Request::File { path, .. } => any_file(&path).map_or_else(missing, |path| read_file(&path)),
        Request::Query { query, .. } => match serde_json::from_value(query) {
            Ok(Query::Load { path, commit: None }) => any_file(&path).map_or_else(missing, |path| {
                match serde_json::to_value(crate::editor::load(Path::new(""), &path.to_string_lossy(), None)) {
                    Ok(value) => Response::Answer { value },
                    Err(error) => failed(error.to_string()),
                }
            }),
            Ok(query @ Query::Paths { .. }) => match crate::backend::compute(Path::new(""), query) {
                Ok(value) => Response::Answer { value },
                Err(reason) => failed(reason),
            },
            _ => failed(sharing::GONE),
        },
        _ => failed(sharing::GONE),
    }
}

fn kept_root(project: &str) -> Option<PathBuf> {
    let project = Path::new(project);
    if !project.file_name().is_some_and(|name| name == crate::kept::FOLDER) {
        return None;
    }
    let kept = crate::kept::root();
    let received = std::env::temp_dir().join(crate::kept::FOLDER);
    Some(if project.is_relative() || project == kept { kept } else { received })
}

fn reads_kept(request: &Request) -> bool {
    match request {
        Request::Download { .. } | Request::File { .. } => true,
        Request::Query { query, .. } => query["query"] == "load",
        _ => false,
    }
}

fn shares_something(cx: &App) -> bool {
    !shared_projects(cx).is_empty() || store::store(cx).read(cx).sessions.keys().any(|tab| super::shared(tab, cx))
}

fn project_of(request: &Request) -> Option<&str> {
    match request {
        Request::Files { project, .. }
        | Request::File { project, .. }
        | Request::Changes { project }
        | Request::Diff { project, .. }
        | Request::Log { project }
        | Request::Commit { project, .. }
        | Request::Branches { project }
        | Request::Tree { project }
        | Request::Query { project, .. }
        | Request::Download { project, .. }
        | Request::Upload { project, .. }
        | Request::Act { project, .. } => Some(project),
        _ => None,
    }
}

const OPEN_ELSEWHERE: &str = "This conversation is already open there, in a workspace that is not shared.";

fn resumed(conversation: &str, cx: &App) -> Option<String> {
    let store = store::store(cx).read(cx);
    let found = store.sessions.iter().find(|(_, session)| {
        let session = session.read(cx);
        session.is_running() && session.conversation.as_deref() == Some(conversation)
    });
    found.map(|(id, _)| id.clone())
}

pub(super) fn resume(found: history::Conversation, root: &Path, cx: &mut App) -> Response {
    let (store, workspace) = (store::store(cx), workspace_of(root, cx));
    if !store.read(cx).windows.contains_key(&workspace) {
        return failed(super::act::CLOSED);
    }
    if let Some(tab) = resumed(&found.id, cx) {
        return match super::shared(&tab, cx) {
            true => Response::Done,
            false => failed(OPEN_ELSEWHERE),
        };
    }
    let launcher = Launcher::Resume(found);
    match store.update(cx, |store, cx| store.open_tab(&workspace, root, launcher, None, cx)) {
        Some(_) => Response::Done,
        None => failed(super::NOT_STARTED),
    }
}

fn announce_resumed(outbox: &Outbox, conversation: &str, cx: &mut App) {
    let Some(tab) = resumed(conversation, cx) else { return };
    if let Some(uplink) = super::uplink(cx) {
        uplink.update(cx, |uplink, cx| uplink.push_catalogs(true, cx));
    }
    outbox.send(&Message::Opened { tab });
}

impl Uplink {
    fn add_from(&mut self, path: &str, workspace: Option<String>, cx: &mut Context<Self>) -> Response {
        let path = Path::new(path);
        let owner = super::place::split(path).map(|(key, _)| key);
        let Some(key) = owner.filter(|key| self.computers().iter().any(|device| device.public() == Some(*key))) else {
            return failed("This computer is not in the network.");
        };
        let catalog = self.links.get(&key).and_then(|link| link.catalog.as_ref());
        if !catalog.is_some_and(|catalog| catalog.offers(&super::place::raw(path))) {
            return failed(sharing::GONE);
        }
        let store = store::store(cx);
        let found = workspace.as_ref().and_then(|name| super::named(store.read(cx), name));
        let found = found.filter(|state| !state.closed && super::visible(state, cx));
        let Some(workspace) = found.map(|state| state.id.clone()) else {
            return failed("This workspace does not exist.");
        };
        store.update(cx, |store, cx| store.add_away(&workspace, path.to_path_buf(), cx));
        self.sync_remotes(&key, cx);
        self.push_catalogs(true, cx);
        Response::Answer { value: project_key(path).into() }
    }

    fn answer_later(
        &mut self,
        outbox: Outbox,
        id: u64,
        run: impl FnOnce(&mut App) -> crate::control::Answer + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let answer = cx.update(run);
            let (tell, told) = futures::channel::oneshot::channel();
            std::thread::spawn(move || tell.send(answer()));
            let answer = told.await.unwrap_or_else(|_| Err("Nucli did not answer.".into()));
            let _ = this.update(cx, |uplink, cx| uplink.push_catalogs(true, cx));
            let response = match answer {
                Ok(text) => Response::Answer { value: text.into() },
                Err(reason) => failed(reason),
            };
            outbox.send(&Message::Response { id, response });
        })
        .detach();
    }

    pub(super) fn host_request(&mut self, key: Key, id: u64, request: Request, cx: &mut Context<Self>) {
        let Some(outbox) = self.links.get(&key).map(|link| link.outbox.clone()) else { return };
        let reply = move |outbox: &Outbox, response: Response| {
            outbox.send(&Message::Response { id, response });
        };
        let request = match request {
            Request::Post { id, post } => {
                reply(&outbox, self.hear_post(key, id, post, cx));
                return;
            }
            Request::Idea { tab, args, files } => {
                let args = crate::kept::joined(args, files, Some(&key));
                self.answer_later(
                    outbox,
                    id,
                    move |cx| crate::control::from_guest(&mirror_id(&key, &tab), &args, cx),
                    cx,
                );
                return;
            }
            request => request,
        };
        let Some(device) = self.device(&key).filter(|device| device.sees()) else {
            reply(&outbox, failed("This computer is not open to yours: its role in the network says so."));
            return;
        };
        let control = device.controls();
        if let Request::SetKeepAwake { enabled } = request {
            reply(&outbox, set_keep_awake(control, enabled, |enabled| crate::awake::set(enabled, cx)));
            return;
        }
        let request = match super::relay::aim(request) {
            super::relay::Aim::Here(request) => request,
            super::relay::Aim::There(owner, request) => {
                self.relay(key, outbox, id, owner, request, control, cx);
                return;
            }
            super::relay::Aim::Refused(reason) => {
                reply(&outbox, failed(reason));
                return;
            }
        };
        let (shared, withheld) = (shared_projects(cx), sharing::withheld_projects(cx));
        let reads_kept = reads_kept(&request);
        let root_of = |project: &str| {
            if super::place::is_away(Path::new(project)) {
                let path = PathBuf::from(project);
                let held = store::store(cx).read(cx).workspace_of_project(&path).is_some();
                return (held && super::project_shared(&path, cx)).then_some(path);
            }
            shared
                .iter()
                .find(|(root, _)| project_key(root) == project)
                .map(|(root, _)| root.clone())
                .or_else(|| kept_root(project).filter(|_| reads_kept))
        };
        if project_of(&request) == Some("") {
            if !control || !shares_something(cx) {
                reply(&outbox, failed(super::files::OUTSIDE));
            } else if let Request::Download { path, part, .. } = request {
                super::transfers::serve(outbox, id, move || any_file(&path), part, cx);
            } else {
                cx.background_executor().spawn(async move { reply(&outbox, answer_any_file(request)) }).detach();
            }
            return;
        }
        if let Some(project) = project_of(&request) {
            let Some(root) = root_of(project) else {
                reply(&outbox, failed(sharing::GONE));
                return;
            };
            if let Request::Act { action, .. } = request {
                if !control {
                    reply(&outbox, view_only());
                    return;
                }
                let source = match &action {
                    Action::Paste { source, .. } => root_of(source),
                    _ => None,
                };
                cx.defer(move |cx| act::act(outbox, id, root, source, action, cx));
                return;
            }
            if let Request::Download { path, part, .. } = request {
                let coming = (root == crate::kept::root()).then(|| crate::kept::elsewhere(&path, cx)).flatten();
                let Some(file) = coming else {
                    super::transfers::serve(outbox, id, move || resolved(&root, &path), part, cx);
                    return;
                };
                cx.spawn(async move |_, cx| {
                    let brought = crate::kept::bring(file, None, cx).await;
                    cx.update(|cx| match brought {
                        Ok(path) => super::transfers::serve(outbox, id, move || Some(path), part, cx),
                        Err(reason) => reply(&outbox, failed(reason)),
                    });
                })
                .detach();
                return;
            }
            if let Request::Upload { .. } = request {
                if control {
                    self.accept_upload(key, outbox, id, root, request, cx);
                } else {
                    reply(&outbox, view_only());
                }
                return;
            }
            cx.background_executor().spawn(async move { reply(&outbox, answer(request, root)) }).detach();
            return;
        }
        match request {
            Request::History | Request::OwnHistory => {
                let everywhere = request == Request::History;
                let sources = history::sources(&settings::get(cx).agents);
                let settings = settings::get(cx).clone();
                let elsewhere = if everywhere { self.relayed_history(cx) } else { Vec::new() };
                cx.background_executor()
                    .spawn(async move {
                        let mut conversations: Vec<RemoteConversation> = history::all(&sources, HISTORY_LIMIT)
                            .into_iter()
                            .filter_map(|item| conversation(item, &shared, &withheld, &settings))
                            .collect();
                        for (owner, projects, answered) in elsewhere {
                            if let Ok(response) = answered.await {
                                conversations.extend(super::relay::conversations(&owner, &projects, response));
                            }
                        }
                        conversations.sort_by_key(|item| std::cmp::Reverse(item.modified));
                        reply(&outbox, Response::History { conversations });
                    })
                    .detach();
            }
            Request::Command { from, led, args } => {
                if !control && !crate::control::guest_reads(&args) {
                    reply(&outbox, view_only());
                    return;
                }
                let home = crate::posts::End { computer: device.key.clone(), id: from };
                let guest = crate::control::Guest { home, led };
                self.answer_later(outbox, id, move |cx| crate::control::guest(guest, &args, cx), cx);
            }
            _ if !control => reply(&outbox, view_only()),
            Request::Tab { tab, action } => {
                let tab = self.own_tab(tab, cx);
                let own = matches!(action, TabAction::HandOver { .. } | TabAction::Mute { .. });
                let elsewhere = !own && super::shared(&tab, cx);
                match self.tab_owner(&tab).filter(|_| elsewhere) {
                    Some((owner, tab)) => {
                        let answered = self.ask(owner, Request::Tab { tab, action });
                        cx.background_executor()
                            .spawn(async move {
                                let silent = |_| failed("The other computer did not answer.");
                                reply(&outbox, answered.await.unwrap_or_else(silent))
                            })
                            .detach();
                    }
                    None => cx.defer(move |cx| act::tab(&outbox, id, tab, action, cx)),
                }
            }
            Request::Nucleus { workspace, action: NucleusAction::Board { deed } } => {
                let deed = deed.map_tab(|tab| self.own_tab(tab, cx));
                let uplink = cx.weak_entity();
                cx.defer(move |cx| {
                    let done = super::nucleus::deed(&workspace, deed, cx);
                    cx.spawn(async move |cx| {
                        let done = done.await;
                        let _ = uplink.update(cx, |uplink, cx| uplink.push_catalogs(true, cx));
                        reply(&outbox, done.map_or_else(failed, |()| Response::Done));
                    })
                    .detach();
                });
            }
            Request::Nucleus { workspace, action } => cx.defer(move |cx| {
                let done = super::nucleus::act(&workspace, action, cx);
                reply(&outbox, done.map_or_else(failed, |()| Response::Done));
            }),
            Request::Step { .. } | Request::Fetch { .. } | Request::Put { .. } if !settings::get(cx).uplink.agents => {
                reply(&outbox, failed(crate::control::OFF));
            }
            Request::Step { step } => {
                let step = match step {
                    Step::Task { tab } | Step::Pack { tab, .. } if !super::shared(&tab, cx) => {
                        return reply(&outbox, failed("This tab is not shared."));
                    }
                    step => step,
                };
                let by = Some(device.name.clone());
                cx.spawn(async move |_, cx| {
                    let answer = cx.update(|cx| crate::handover::step(step, by, cx)).await;
                    reply(&outbox, answer.map_or_else(failed, |value| Response::Answer { value }));
                })
                .detach();
            }
            Request::Fetch { path } => super::transfers::serve(outbox, id, move || Some(PathBuf::from(path)), None, cx),
            Request::Put { name, size } => {
                let received = self.accept_at(key, id, crate::handover::passing(&name), name, size, cx);
                cx.background_executor()
                    .spawn(async move {
                        let value =
                            |path: PathBuf| Response::Answer { value: path.to_string_lossy().into_owned().into() };
                        reply(&outbox, received.await.map_or_else(failed, value));
                    })
                    .detach();
            }
            Request::Run { project, command } => {
                self.answer_later(outbox, id, move |cx| crate::control::run_here(&project, &command, cx), cx);
            }
            Request::Attach { tab, name, size } => {
                let tab = self.own_tab(tab, cx);
                self.accept_attach(key, outbox, id, &tab, name, size, cx)
            }
            Request::Folders { .. } => reply(&outbox, failed(sharing::CLOSED)),
            Request::AddProject { path, workspace } if super::place::is_away(Path::new(&path)) => {
                reply(&outbox, self.add_from(&path, workspace, cx));
            }
            Request::AddProject { path, .. } => {
                let open = shared.iter().any(|(root, _)| project_key(root) == path);
                reply(&outbox, if open { Response::Answer { value: path.into() } } else { failed(sharing::CLOSED) });
            }
            Request::OpenWorkspace { workspace } => {
                let store = store::store(cx).read(cx);
                let found = super::named(store, &workspace).filter(|item| super::visible(item, cx));
                let Some(id) = found.map(|item| item.id.clone()) else {
                    reply(&outbox, failed("This workspace does not exist."));
                    return;
                };
                cx.defer(move |cx| {
                    crate::window::open(&id, cx);
                    reply(&outbox, Response::Done);
                });
            }
            Request::RenameWorkspace { workspace, name } => {
                let name = name.trim().to_string();
                let store = store::store(cx).read(cx);
                let found = super::named(store, &workspace).filter(|item| super::visible(item, cx));
                let Some(id) = found.map(|item| item.id.clone()) else {
                    reply(&outbox, failed("This workspace does not exist."));
                    return;
                };
                if name.is_empty() {
                    reply(&outbox, failed("The workspace needs a name."));
                    return;
                }
                let taken = |item: &store::Workspace| item.name == name && item.id != id && super::visible(item, cx);
                if store.workspaces.iter().any(taken) {
                    reply(&outbox, failed("Another workspace has this name."));
                    return;
                }
                cx.defer(move |cx| {
                    actions::set_workspace_name(&id, name, cx);
                    reply(&outbox, Response::Done);
                });
            }
            Request::MuteWorkspace { workspace, muted } => {
                let found = super::named(store::store(cx).read(cx), &workspace);
                match found.filter(|item| super::visible(item, cx)).map(|item| item.id.clone()) {
                    Some(id) => {
                        actions::set_workspace_notifications(&id, !muted, cx);
                        reply(&outbox, Response::Done);
                    }
                    None => reply(&outbox, failed("This workspace does not exist.")),
                }
            }
            Request::Resume { conversation } => {
                let sources = history::sources(&settings::get(cx).agents);
                cx.spawn(async move |_, cx| {
                    let found = cx
                        .background_executor()
                        .spawn(async move {
                            history::all(&sources, HISTORY_LIMIT).into_iter().find(|item| item.id == conversation)
                        })
                        .await;
                    let root = found.as_ref().and_then(|item| holder(&item.cwd, &shared, &withheld)).cloned();
                    cx.update(|cx| {
                        let Some((found, root)) = found.zip(root).filter(|(_, root)| super::project_shared(root, cx))
                        else {
                            reply(&outbox, failed("This conversation is not in a shared project."));
                            return;
                        };
                        let conversation = found.id.clone();
                        let response = resume(found, &root, cx);
                        let done = response == Response::Done;
                        reply(&outbox, response);
                        if done {
                            announce_resumed(&outbox, &conversation, cx);
                        }
                    });
                })
                .detach();
            }
            _ => reply(&outbox, failed("Unsupported request.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_awake_requires_control_and_reports_host_failure() {
        assert_eq!(set_keep_awake(false, true, |_| panic!("view only")), view_only());
        let mut enabled = false;
        for desired in [true, true, false] {
            assert_eq!(
                set_keep_awake(true, desired, |value| {
                    enabled = value;
                    true
                }),
                Response::Done
            );
            assert_eq!(enabled, desired);
        }
        assert!(matches!(set_keep_awake(true, true, |_| false), Response::Failed { .. }));
    }

    #[test]
    fn reads_one_file_anywhere_and_nothing_else() {
        let base = std::env::temp_dir().join(format!("nucli-any-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("notes.md"), "one").unwrap();
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let query = |query: serde_json::Value| Request::Query { project: String::new(), query };
        let file = |path: String| Request::File { project: String::new(), path };
        let failed = |request: Request| matches!(answer_any_file(request), Response::Failed { .. });
        let notes = text(&base.join("notes.md"));
        assert!(matches!(answer_any_file(file(notes.clone())), Response::File { text, .. } if text == "one"));
        let load = serde_json::json!({ "query": "load", "path": notes, "commit": null });
        assert!(matches!(answer_any_file(query(load)), Response::Answer { value } if value["text"] == "one"));
        assert!(failed(file(text(&base))));
        assert!(failed(file("notes.md".into())));
        assert!(failed(file(text(&base.join("gone.md")))));
        assert!(failed(query(serde_json::json!({ "query": "load", "path": notes, "commit": "abc" }))));
        assert!(failed(query(serde_json::json!({ "query": "files" }))));
        let paths = serde_json::json!({ "query": "paths", "texts": [format!("see {notes} there")], "cwd": "" });
        assert!(matches!(answer_any_file(query(paths)), Response::Answer { value } if value[0][0][0]["start"] == 4));
        assert!(failed(Request::Files { project: String::new(), folder: text(&base) }));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn keeps_requests_inside_the_project() {
        let base = std::env::temp_dir().join(format!("nucli-host-{}", uuid::Uuid::new_v4()));
        let root = base.join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(base.join("secret"), "x").unwrap();
        assert!(inside(&root, "src/main.rs").is_some());
        assert!(inside(&root, "").is_some());
        assert!(inside(&root, "../secret").is_none());
        assert!(inside(&root, "src/../../secret").is_none());
        assert!(inside(&root, base.join("secret").to_str().unwrap()).is_none());
        assert!(confined(&root, "src/main.rs") && confined(&root, "src/deleted.rs"));
        assert!(!confined(&root, "../secret") && !confined(&root, "") && !confined(&root, "/etc/hosts"));
        let output = base.join("written").to_string_lossy().into_owned();
        let project = project_key(&root);
        for request in [
            Request::Diff {
                project: project.clone(),
                path: "src/main.rs".into(),
                commit: Some(format!("--output={output}")),
            },
            Request::Commit { project: project.clone(), hash: format!("--output={output}") },
            Request::Diff { project, path: "../secret".into(), commit: None },
        ] {
            assert!(matches!(answer(request, root.clone()), Response::Failed { .. }));
        }
        assert!(!base.join("written").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret"), root.join("link")).unwrap();
            assert!(inside(&root, "link").is_none());
            assert!(!confined(&root, "link"));
        }
        let _ = std::fs::remove_dir_all(base);
    }
}
