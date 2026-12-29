use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::{mpsc, oneshot};
use gpui::{App, Context};

use super::Uplink;
use super::host::resolved;
use super::net::Outbox;
use super::protocol::{Message, Request, Response};
use super::transfer::{self, Piece};
use super::wire::Key;

const TREE_LIMIT: usize = 20000;
pub const OFFLINE: &str = "The computer is offline.";
pub const LOST: &str = "The computer went offline before it answered.";

pub struct Transfers {
    uploads: HashMap<(Key, u64), Upload>,
    own: HashMap<u64, Own>,
    next: u64,
}

impl Default for Transfers {
    fn default() -> Self {
        let next = (uuid::Uuid::new_v4().as_u128() as u64) >> 16;
        Transfers { uploads: HashMap::new(), own: HashMap::new(), next }
    }
}

struct Upload {
    sink: mpsc::UnboundedSender<Piece>,
    left: u64,
}

struct Own {
    key: Key,
    sink: Option<mpsc::UnboundedSender<Piece>>,
    remaining: u64,
    stop: Arc<AtomicBool>,
    answer: oneshot::Sender<Response>,
}

impl Transfers {
    #[cfg(test)]
    pub(super) fn last(&self) -> u64 {
        self.next
    }

    fn drop_peer(&mut self, key: Key) {
        self.uploads.retain(|(owner, _), _| *owner != key);
        let ids: Vec<u64> = self.own.iter().filter(|(_, own)| own.key == key).map(|(id, _)| *id).collect();
        for id in ids {
            if let Some(own) = self.own.remove(&id) {
                own.stop.store(true, Ordering::Release);
                let _ = own.answer.send(failed(LOST));
            }
        }
    }
}

fn failed(reason: impl Into<String>) -> Response {
    Response::Failed { reason: reason.into() }
}

fn reply(outbox: &Outbox, id: u64, response: Response) {
    outbox.send(&Message::Response { id, response });
}

fn walk(root: &Path, folder: &Path, files: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        if files.len() >= TREE_LIMIT {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            walk(root, &path, files);
        } else if let Some(relative) = crate::file_ops::relative(root, &path) {
            files.push(relative);
        }
    }
}

pub fn tree(root: &Path) -> Vec<String> {
    let mut files = crate::git::files(root).unwrap_or_else(|| {
        let mut files = Vec::new();
        walk(root, root, &mut files);
        files.sort();
        files
    });
    files.truncate(TREE_LIMIT);
    files
}

pub fn serve(
    outbox: Outbox,
    id: u64,
    find: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    part: Option<(u64, u64)>,
    cx: &mut App,
) {
    let executor = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            let Some(file) = find().filter(|file| file.is_file()) else {
                reply(&outbox, id, failed("This file was not found."));
                return;
            };
            let part = part.unwrap_or(transfer::WHOLE);
            let size = file.metadata().map_or(0, |metadata| metadata.len()).saturating_sub(part.0).min(part.1);
            outbox.send(&Message::Sending { id, size });
            let response = match transfer::send(&outbox, id, &file, part, &AtomicBool::new(false), &executor).await {
                Ok(()) => Response::Done,
                Err(reason) => failed(reason),
            };
            crate::handover::done_with(&file);
            outbox.after_chunks(&Message::Response { id, response });
        })
        .detach();
}

impl Uplink {
    pub(super) fn accept_upload(
        &mut self,
        key: Key,
        outbox: Outbox,
        id: u64,
        root: PathBuf,
        request: Request,
        cx: &mut Context<Self>,
    ) {
        let Request::Upload { folder, name, size, .. } = request else { return };
        let Some(folder) = resolved(&root, &folder).filter(|folder| folder.is_dir()) else {
            reply(&outbox, id, failed("This folder was not found in the project."));
            return;
        };
        if !transfer::valid_name(&name) {
            reply(&outbox, id, failed(format!("\"{name}\" is not a valid file name.")));
            return;
        }
        let (sink, finished) = transfer::receive(folder.join(&name), false, size, cx.background_executor());
        self.transfers.uploads.insert((key, id), Upload { sink, left: size });
        cx.background_executor()
            .spawn(async move {
                let response = match finished.await {
                    Ok(Ok(_)) => Response::Done,
                    Ok(Err(reason)) => failed(reason),
                    Err(_) => failed("The transfer stopped."),
                };
                reply(&outbox, id, response);
            })
            .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn accept_attach(
        &mut self,
        key: Key,
        outbox: Outbox,
        id: u64,
        tab: &str,
        name: String,
        size: u64,
        cx: &mut Context<Self>,
    ) {
        if !super::shared(tab, cx) {
            reply(&outbox, id, failed("This tab is not shared."));
            return;
        }
        if let Some(owner) = self.tab_owner(tab) {
            self.relay_attach(key, outbox, id, owner, name, size, cx);
            return;
        }
        let received = self.accept_file(key, id, name, size, cx);
        cx.background_executor()
            .spawn(async move {
                let response = match received.await {
                    Ok(path) => Response::Attached { text: crate::agents::quote(&path.to_string_lossy()) },
                    Err(reason) => failed(reason),
                };
                reply(&outbox, id, response);
            })
            .detach();
    }

    pub(super) fn accept_file(
        &mut self,
        key: Key,
        id: u64,
        name: String,
        size: u64,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<PathBuf, String>> {
        self.accept_at(key, id, crate::kept::fresh(&name), name, size, cx)
    }

    pub(super) fn accept_at(
        &mut self,
        key: Key,
        id: u64,
        target: PathBuf,
        name: String,
        size: u64,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<PathBuf, String>> {
        if !transfer::valid_name(&name) {
            return gpui::Task::ready(Err(format!("\"{name}\" is not a valid file name.")));
        }
        let (sink, finished) = transfer::receive(target, true, size, cx.background_executor());
        self.transfers.uploads.insert((key, id), Upload { sink, left: size });
        cx.background_executor()
            .spawn(async move { finished.await.unwrap_or_else(|_| Err("The transfer stopped.".into())) })
    }

    pub(super) fn chunk(&mut self, key: Key, id: u64, data: Vec<u8>) {
        if let Some(own) = self.transfers.own.get_mut(&id).filter(|own| own.key == key)
            && let Some(sink) = &own.sink
        {
            if let Some(remaining) = own.remaining.checked_sub(data.len() as u64) {
                own.remaining = remaining;
                if sink.unbounded_send(Piece::Data(data)).is_ok() {
                    return;
                }
            }
            return self.answered(key, id, failed("The download exceeded its limit or stopped."));
        }
        if let Some(upload) = self.transfers.uploads.get_mut(&(key, id)) {
            upload.left = upload.left.saturating_sub(data.len() as u64);
            if upload.sink.unbounded_send(Piece::Data(data)).is_err() {
                self.transfers.uploads.remove(&(key, id));
            }
        }
    }

    pub(super) fn sent(&mut self, key: Key, id: u64) {
        if let Some(upload) = self.transfers.uploads.remove(&(key, id)).filter(|upload| upload.left == 0) {
            let _ = upload.sink.unbounded_send(Piece::End);
        }
    }

    pub(super) fn answered(&mut self, key: Key, id: u64, response: Response) {
        if self.transfers.own.get(&id).is_none_or(|own| own.key != key) {
            return;
        }
        let Some(own) = self.transfers.own.remove(&id) else { return };
        if let Some(sink) = &own.sink
            && response == Response::Done
        {
            let _ = sink.unbounded_send(Piece::End);
        }
        if response != Response::Done {
            own.stop.store(true, Ordering::Release);
        }
        let _ = own.answer.send(response);
    }

    #[cfg(all(test, unix))]
    pub(super) fn is_waiting(&self) -> bool {
        !self.transfers.own.is_empty()
    }

    pub(super) fn drop_transfers(&mut self, key: Key) {
        self.transfers.drop_peer(key);
    }

    fn request(
        &mut self,
        key: Key,
        request: Request,
        sink: Option<mpsc::UnboundedSender<Piece>>,
    ) -> Result<(u64, Outbox, Arc<AtomicBool>, oneshot::Receiver<Response>), String> {
        let outbox = self.links.get(&key).map(|link| link.outbox.clone()).ok_or(OFFLINE)?;
        self.transfers.next += 1;
        let id = self.transfers.next;
        let (answer, answered) = oneshot::channel();
        let stop = transfer::stopper();
        self.transfers.own.insert(id, Own { key, sink, remaining: u64::MAX, stop: stop.clone(), answer });
        outbox.send(&Message::Request { id, request });
        Ok((id, outbox, stop, answered))
    }

    pub fn ask(&mut self, key: Key, request: Request) -> oneshot::Receiver<Response> {
        match self.request(key, request, None) {
            Ok((_, _, _, answered)) => answered,
            Err(reason) => {
                let (answer, answered) = oneshot::channel();
                let _ = answer.send(failed(reason));
                answered
            }
        }
    }

    pub fn download(
        &mut self,
        key: Key,
        project: &str,
        path: &str,
        target: PathBuf,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<PathBuf, String>> {
        self.download_bounded(key, project, path, (target, u64::MAX), cx)
    }

    pub fn download_bounded(
        &mut self,
        key: Key,
        project: &str,
        path: &str,
        target: (PathBuf, u64),
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<PathBuf, String>> {
        self.fetch(
            key,
            Request::Download { project: project.to_string(), path: path.to_string(), part: None },
            target,
            cx,
        )
    }

    pub fn fetch(
        &mut self,
        key: Key,
        request: Request,
        target: (PathBuf, u64),
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<PathBuf, String>> {
        let (result, received) = oneshot::channel();
        let (sink, finished) = transfer::receive(target.0, true, target.1, cx.background_executor());
        match self.request(key, request, Some(sink)) {
            Ok((id, _, _, answered)) => {
                if let Some(own) = self.transfers.own.get_mut(&id) {
                    own.remaining = target.1;
                }
                cx.background_executor()
                    .spawn(async move {
                        let outcome = match answered.await {
                            Ok(Response::Done) => {
                                finished.await.unwrap_or_else(|_| Err("The transfer stopped.".into()))
                            }
                            Ok(Response::Failed { reason }) => Err(reason),
                            _ => Err("The transfer stopped.".into()),
                        };
                        if let Err(Ok(path)) = result.send(outcome)
                            && target.1 != u64::MAX
                        {
                            let _ = std::fs::remove_file(path);
                        }
                    })
                    .detach();
            }
            Err(reason) => {
                let _ = result.send(Err(reason));
            }
        }
        received
    }

    pub fn upload(
        &mut self,
        key: Key,
        project: &str,
        folder: &str,
        file: PathBuf,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, String>> {
        let (project, folder) = (project.to_string(), folder.to_string());
        self.send_file(key, file, move |name, size| Request::Upload { project, folder, name, size }, cx)
    }

    pub fn attach(
        &mut self,
        key: Key,
        tab: &str,
        file: PathBuf,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, String>> {
        let tab = tab.to_string();
        self.send_file(key, file, move |name, size| Request::Attach { tab, name, size }, cx)
    }

    pub fn put(
        &mut self,
        key: Key,
        file: PathBuf,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, String>> {
        self.send_file(key, file, |name, size| Request::Put { name, size }, cx)
    }

    fn send_file(
        &mut self,
        key: Key,
        file: PathBuf,
        request: impl FnOnce(String, u64) -> Request,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, String>> {
        let (result, received) = oneshot::channel();
        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let size = match file.metadata() {
            Ok(metadata) if metadata.is_file() => metadata.len(),
            Ok(metadata) if metadata.is_dir() => {
                let _ = result.send(Err(format!("{name} is a folder; only files are sent.")));
                return received;
            }
            _ => {
                let _ = result.send(Err(format!("{name} cannot be read.")));
                return received;
            }
        };
        match self.request(key, request(name, size), None) {
            Ok((id, outbox, stop, answered)) => {
                let executor = cx.background_executor().clone();
                cx.background_executor()
                    .spawn(async move {
                        if transfer::send(&outbox, id, &file, transfer::WHOLE, &stop, &executor).await.is_ok() {
                            outbox.after_chunks(&Message::Sent { id });
                        }
                        let outcome = match answered.await {
                            Ok(Response::Failed { reason }) => Err(reason),
                            Ok(response) => Ok(response),
                            Err(_) => Err("The transfer stopped.".into()),
                        };
                        let _ = result.send(outcome);
                    })
                    .detach();
            }
            Err(reason) => {
                let _ = result.send(Err(reason));
            }
        }
        received
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnect_discards_only_the_originating_peer_download() {
        let mut transfers = Transfers::default();
        let (sink, mut pieces) = mpsc::unbounded();
        let (answer, mut response) = oneshot::channel();
        let stop = transfer::stopper();
        transfers.own.insert(1, Own { key: [1; 32], sink: Some(sink), remaining: 16, stop: stop.clone(), answer });
        let (answer, mut other) = oneshot::channel();
        transfers.own.insert(2, Own { key: [2; 32], sink: None, remaining: 16, stop: transfer::stopper(), answer });
        transfers.drop_peer([1; 32]);
        assert!(stop.load(Ordering::Acquire));
        assert!(matches!(response.try_recv(), Ok(Some(Response::Failed { .. }))));
        assert!(pieces.try_recv().is_err());
        assert!(other.try_recv().unwrap().is_none());
        assert!(!transfers.own.contains_key(&1));
        assert!(transfers.own.contains_key(&2));
    }
}
