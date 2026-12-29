use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{App, Context};

use super::net::Outbox;
use super::protocol::{Action, Message, PART_PROTOCOL, RemoteConversation, Request, Response};
use super::wire::Key;
use super::{Uplink, place, transfers};
use crate::store;

pub(super) const OPENS: Duration = Duration::from_secs(30);

fn failed(reason: impl Into<String>) -> Response {
    Response::Failed { reason: reason.into() }
}

fn project_mut(request: &mut Request) -> Option<&mut String> {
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

fn single(request: &mut Request) -> Option<&mut String> {
    match request {
        Request::File { project, path } | Request::Download { project, path, .. } if project.is_empty() => Some(path),
        _ => None,
    }
}

fn unwrap(text: &mut String) -> Option<Key> {
    let (key, raw) = place::split(Path::new(text.as_str())).map(|(key, raw)| (key, raw.to_string()))?;
    *text = raw;
    Some(key)
}

pub(super) enum Aim {
    Here(Request),
    There(Key, Request),
    Refused(&'static str),
}

pub(super) fn aim(mut request: Request) -> Aim {
    if matches!(&request, Request::Act { action, .. } if action.of_workspace()) {
        return Aim::Here(request);
    }
    if let Request::Query { project, query } = &mut request
        && project.is_empty()
        && let Some(serde_json::Value::String(path)) = query.get_mut("path")
        && let Some(key) = unwrap(path)
    {
        return Aim::There(key, request);
    }
    if let Some(key) = single(&mut request).and_then(unwrap) {
        return Aim::There(key, request);
    }
    if let Request::Resume { conversation } = &mut request
        && let Some(key) = unwrap(conversation)
    {
        return Aim::There(key, request);
    }
    let owner = project_mut(&mut request).and_then(unwrap);
    if let Request::Act { action: Action::Paste { source, .. }, .. } = &mut request
        && unwrap(source) != owner
    {
        return Aim::Refused("Files are copied between projects of one computer only.");
    }
    match owner {
        Some(key) => Aim::There(key, request),
        None => Aim::Here(request),
    }
}

fn holds(owner: &Key, request: &Request, control: bool, cx: &App) -> bool {
    let mut request = request.clone();
    let raw = project_mut(&mut request).map(|project| project.clone()).unwrap_or_default();
    let store = store::store(cx).read(cx);
    let mut shown = store
        .workspaces
        .iter()
        .filter(|state| !state.closed)
        .flat_map(|state| &state.projects)
        .filter(|project| project.away() == Some(*owner) && super::project_shared(&project.path, cx));
    let kept = Path::new(&raw).file_name().is_some_and(|name| name == crate::kept::FOLDER);
    match raw.is_empty() || kept {
        true => (control || kept) && shown.next().is_some(),
        false => shown.any(|project| place::raw(&project.path) == raw),
    }
}

impl Uplink {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn relay(
        &mut self,
        from: Key,
        outbox: Outbox,
        id: u64,
        owner: Key,
        request: Request,
        control: bool,
        cx: &mut Context<Self>,
    ) {
        let reply = move |outbox: &Outbox, response: Response| {
            outbox.send(&Message::Response { id, response });
        };
        let changes = matches!(request, Request::Act { .. } | Request::Upload { .. } | Request::Resume { .. });
        if changes && !control {
            return reply(&outbox, failed("This computer lets this device view only."));
        }
        if !holds(&owner, &request, control, cx) {
            return reply(&outbox, failed(super::sharing::GONE));
        }
        match request {
            Request::Download { part: Some(_), .. }
                if self.links.get(&owner).is_some_and(|link| link.hello.protocol < PART_PROTOCOL) =>
            {
                reply(&outbox, failed("Update Nucli on the computer that has this file."));
            }
            Request::Download { project, path, part } => {
                let name = Path::new(&path.replace('\\', "/")).file_name().map(PathBuf::from).unwrap_or_default();
                let target = crate::handover::passing(&name.to_string_lossy());
                let request = Request::Download { project, path, part };
                let fetched = self.fetch(owner, request, (target, u64::MAX), cx);
                cx.spawn(async move |_, cx| {
                    let file = fetched.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
                    cx.update(|cx| match file {
                        Ok(file) => transfers::serve(outbox, id, move || Some(file), None, cx),
                        Err(reason) => reply(&outbox, failed(reason)),
                    });
                })
                .detach();
            }
            Request::Upload { project, folder, name, size } => {
                let received = self.accept_at(from, id, crate::handover::passing(&name), name, size, cx);
                cx.spawn(async move |this, cx| {
                    let file = match received.await {
                        Ok(file) => file,
                        Err(reason) => return reply(&outbox, failed(reason)),
                    };
                    let copy = file.clone();
                    let sent = this.update(cx, |uplink, cx| uplink.upload(owner, &project, &folder, copy, cx)).ok();
                    reply(&outbox, passed(sent).await);
                    crate::handover::done_with(&file);
                })
                .detach();
            }
            request => {
                if matches!(request, Request::Resume { .. }) {
                    self.expect_opened(owner, from);
                }
                let answered = self.ask(owner, request);
                cx.background_executor()
                    .spawn(async move {
                        reply(&outbox, answered.await.unwrap_or_else(|_| failed("The other computer did not answer.")))
                    })
                    .detach();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn relay_attach(
        &mut self,
        from: Key,
        outbox: Outbox,
        id: u64,
        owner: (Key, String),
        name: String,
        size: u64,
        cx: &mut Context<Self>,
    ) {
        let received = self.accept_at(from, id, crate::handover::passing(&name), name, size, cx);
        cx.spawn(async move |this, cx| {
            let response = match received.await {
                Ok(file) => {
                    let copy = file.clone();
                    let sent = this.update(cx, |uplink, cx| uplink.attach(owner.0, &owner.1, copy, cx)).ok();
                    let response = passed(sent).await;
                    crate::handover::done_with(&file);
                    response
                }
                Err(reason) => failed(reason),
            };
            outbox.send(&Message::Response { id, response });
        })
        .detach();
    }

    pub(super) fn expect_opened(&mut self, owner: Key, asker: Key) {
        self.passing.retain(|(.., at)| at.elapsed() < OPENS);
        self.passing.push((owner, asker, Instant::now()));
    }

    fn asker_of(&mut self, owner: Key) -> Option<Key> {
        self.passing.retain(|(.., at)| at.elapsed() < OPENS);
        let at = self.passing.iter().position(|(from, ..)| *from == owner)?;
        Some(self.passing.remove(at).1)
    }

    pub(super) fn pass_not_opened(&mut self, owner: Key, reason: String) {
        if let Some(link) = self.asker_of(owner).and_then(|asker| self.links.get(&asker)) {
            link.outbox.send(&Message::NotOpened { reason });
        }
    }

    pub(super) fn pass_opened(&mut self, owner: Key, tab: String, cx: &mut Context<Self>) {
        let Some(asker) = self.asker_of(owner) else { return };
        self.push_catalogs(true, cx);
        if let Some(link) = self.links.get(&asker) {
            link.outbox.send(&Message::Opened { tab });
        }
    }

    pub(super) fn relay_open(
        &mut self,
        asker: Key,
        owner: Key,
        project: &str,
        launcher: &str,
        panel: bool,
    ) -> Result<(), String> {
        let device = self.device_name(&owner);
        let Some(link) = self.links.get(&owner) else { return Err(format!("{device} is offline.")) };
        let workspace = link
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.projects.iter().find(|item| item.path == project))
            .map(|item| item.workspace.clone())
            .unwrap_or_default();
        link.outbox.send(&Message::Open { project: project.into(), launcher: launcher.into(), workspace, panel });
        self.expect_opened(owner, asker);
        Ok(())
    }

    pub(super) fn tab_owner(&self, tab: &str) -> Option<(Key, String)> {
        self.mirrors.get(tab).map(|target| (target.key, target.tab.clone()))
    }

    pub(super) fn relayed_history(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Vec<(Key, Vec<String>, futures::channel::oneshot::Receiver<Response>)> {
        let store = store::store(cx).read(cx);
        let mut owners: Vec<(Key, Vec<String>)> = Vec::new();
        for project in store.workspaces.iter().filter(|state| !state.closed).flat_map(|state| &state.projects) {
            let Some(key) = project.away().filter(|_| super::project_shared(&project.path, cx)) else { continue };
            match owners.iter_mut().find(|(owner, _)| *owner == key) {
                Some((_, projects)) => projects.push(place::raw(&project.path)),
                None => owners.push((key, vec![place::raw(&project.path)])),
            }
        }
        owners.into_iter().map(|(key, projects)| (key, projects, self.ask(key, Request::OwnHistory))).collect()
    }
}

pub(super) fn conversations(owner: &Key, projects: &[String], response: Response) -> Vec<RemoteConversation> {
    let Response::History { conversations } = response else { return Vec::new() };
    let there = |text: &str| place::path(owner, text).to_string_lossy().into_owned();
    conversations
        .into_iter()
        .filter(|item| projects.contains(&item.project))
        .map(|item| RemoteConversation { id: there(&item.id), project: there(&item.project), ..item })
        .collect()
}

async fn passed(sent: Option<futures::channel::oneshot::Receiver<Result<Response, String>>>) -> Response {
    match sent {
        Some(sent) => match sent.await {
            Ok(Ok(response)) => response,
            Ok(Err(reason)) => failed(reason),
            Err(_) => failed("The transfer stopped."),
        },
        None => failed("The transfer stopped."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_for_a_folder_elsewhere_goes_to_its_computer() {
        let key = [7; 32];
        let there = |raw: &str| place::path(&key, raw).to_string_lossy().into_owned();
        let aimed = |request: Request| match aim(request) {
            Aim::There(owner, request) => Some((owner, request)),
            _ => None,
        };
        let rename = |project: String| Request::Act {
            project,
            action: Action::Rename { from: "a.md".into(), to: "b.md".into() },
        };
        assert_eq!(aimed(rename(there("/work/web"))), Some((key, rename("/work/web".into()))));
        assert_eq!(aimed(rename("/work/web".into())), None);
        for action in [Action::CloseProject, Action::RenameProject { name: "Shop".into() }] {
            assert_eq!(aimed(Request::Act { project: there("/work/web"), action }), None);
        }
        let file = |path: String| Request::File { project: String::new(), path };
        assert_eq!(aimed(file(there("/work/notes.md"))), Some((key, file("/work/notes.md".into()))));
        let load = |path: String| Request::Query {
            project: String::new(),
            query: serde_json::json!({ "query": "load", "path": path, "commit": null }),
        };
        assert_eq!(aimed(load(there("/a/b"))), Some((key, load("/a/b".into()))));
        let paste = |project: String, source: String| Request::Act {
            project,
            action: Action::Paste { source, from: "a".into(), folder: String::new(), cut: false },
        };
        assert!(aimed(paste(there("/work/web"), there("/work/web"))).is_some());
        assert!(matches!(aim(paste(there("/work/web"), "/work/web".into())), Aim::Refused(_)));
        assert!(matches!(aim(paste("/work/web".into(), there("/work/web"))), Aim::Refused(_)));
    }

    #[test]
    fn conversations_elsewhere_can_be_resumed_from_here() {
        let key = [7; 32];
        let item =
            |project: &str| RemoteConversation { id: "c1".into(), project: project.into(), ..Default::default() };
        let history = Response::History { conversations: vec![item("/work/web"), item("/private")] };
        let found = conversations(&key, &["/work/web".into()], history);
        assert_eq!(found.len(), 1);
        let resume = Request::Resume { conversation: found[0].id.clone() };
        assert!(
            matches!(aim(resume), Aim::There(owner, Request::Resume { conversation }) if owner == key && conversation == "c1")
        );
    }
}
