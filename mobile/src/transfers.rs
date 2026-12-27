use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{Context, Task};
use nucli_core::uplink::protocol::{Message, Request, Response};
use nucli_core::uplink::transfer::{self, Piece};
use nucli_core::uplink::wire::Key;

use crate::link::Link;

pub const LOST: &str = "The computer is offline.";

pub struct Transfer {
    pub name: String,
    pub upload: bool,
    pub quiet: bool,
    pub size: u64,
    pub done: u64,
    limit: u64,
}

impl Link {
    fn raw(
        &mut self,
        key: Key,
        request: Request,
    ) -> Result<(u64, nucli_core::uplink::net::Outbox, oneshot::Receiver<Response>), String> {
        let outbox = self.online.get(&key).map(|online| online.outbox.clone()).ok_or(LOST)?;
        self.next_ask += 1;
        let id = self.next_ask;
        let (sender, receiver) = oneshot::channel();
        outbox.send(&Message::Request { id, request });
        self.asks.insert(id, (key, sender));
        Ok((id, outbox, receiver))
    }

    pub(crate) fn finish_transfer(&mut self, id: u64, response: &Response) {
        if let Some(sink) = self.sinks.remove(&id)
            && *response == Response::Done
        {
            let _ = sink.unbounded_send(Piece::End);
        }
        if let Some(stop) = self.stops.remove(&id)
            && *response != Response::Done
        {
            stop.store(true, Ordering::Release);
        }
    }

    pub(crate) fn chunk(&mut self, id: u64, data: Vec<u8>) {
        if let Some(transfer) = self.transfers.get_mut(&id) {
            transfer.done = transfer.done.saturating_add(data.len() as u64);
            if transfer.done > transfer.limit {
                self.fail_download(id, "File exceeds the preview size limit.");
                return;
            }
        }
        if let Some(sink) = self.sinks.get(&id) {
            let _ = sink.unbounded_send(Piece::Data(data));
        }
    }

    pub(crate) fn sending(&mut self, id: u64, size: u64) {
        if let Some(transfer) = self.transfers.get_mut(&id) {
            transfer.size = size;
            if size > transfer.limit {
                self.fail_download(id, "File exceeds the preview size limit.");
            }
        }
    }

    fn fail_download(&mut self, id: u64, reason: &str) {
        self.sinks.remove(&id);
        if let Some((_, sender)) = self.asks.remove(&id) {
            let _ = sender.send(Response::Failed { reason: reason.into() });
        }
    }

    pub fn download(
        &mut self,
        key: Key,
        project: &str,
        path: &str,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<PathBuf, String>> {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        self.download_to(key, project, path, (crate::picker::downloads().join(name), u64::MAX), cx)
    }

    pub fn download_to(
        &mut self,
        key: Key,
        project: &str,
        path: &str,
        target: (PathBuf, u64),
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<PathBuf, String>> {
        let (result, received) = oneshot::channel();
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let (target, limit) = target;
        let (sink, finished) = transfer::receive(target, false, limit, cx.background_executor());
        let request = Request::Download { project: project.to_string(), path: path.to_string(), part: None };
        match self.raw(key, request) {
            Ok((id, _, answered)) => {
                self.sinks.insert(id, sink);
                self.transfers.insert(id, Transfer { name, upload: false, quiet: false, size: 0, done: 0, limit });
                if limit != u64::MAX {
                    cx.spawn(async move |this, cx| {
                        let mut previous = 0;
                        loop {
                            cx.background_executor().timer(Duration::from_secs(30)).await;
                            let Ok(Some(progress)) = this.update(cx, |link, _| {
                                if !link.asks.contains_key(&id) {
                                    return None;
                                }
                                let progress = link.transfers.get(&id)?.done;
                                if progress == previous {
                                    link.fail_download(id, "Media transfer timed out.");
                                    return None;
                                }
                                Some(progress)
                            }) else {
                                break;
                            };
                            previous = progress;
                        }
                    })
                    .detach();
                }
                cx.spawn(async move |this, cx| {
                    let outcome = match answered.await {
                        Ok(Response::Done) => finished.await.unwrap_or_else(|_| Err("The transfer stopped.".into())),
                        Ok(Response::Failed { reason }) => Err(reason),
                        _ => Err("The transfer stopped.".into()),
                    };
                    let _ = this.update(cx, |link, cx| {
                        link.transfers.remove(&id);
                        cx.notify();
                    });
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

    pub fn part(
        &mut self,
        key: Key,
        project: &str,
        path: &str,
        part: (u64, u64),
        cx: &Context<Self>,
    ) -> Task<Result<Vec<u8>, String>> {
        let request = Request::Download { project: project.to_string(), path: path.to_string(), part: Some(part) };
        let (id, _, answered) = match self.raw(key, request) {
            Ok(asked) => asked,
            Err(reason) => return Task::ready(Err(reason)),
        };
        let (sink, mut pieces) = mpsc::unbounded();
        self.sinks.insert(id, sink);
        cx.background_executor().spawn(async move {
            let mut bytes = Vec::new();
            while let Some(Piece::Data(data)) = pieces.next().await {
                bytes.extend(data);
                if bytes.len() as u64 > part.1 {
                    return Err("The computer sent more than was asked for.".into());
                }
            }
            match answered.await {
                Ok(Response::Done) if bytes.len() as u64 == part.1 => Ok(bytes),
                Ok(Response::Done) => Err("The file changed on the computer.".into()),
                Ok(Response::Failed { reason }) => Err(reason),
                _ => Err(LOST.into()),
            }
        })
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
        self.send_file(key, file, false, move |name, size| Request::Upload { project, folder, name, size }, cx)
    }

    pub fn attach(
        &mut self,
        key: Key,
        tab: &str,
        file: PathBuf,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, String>> {
        let tab = tab.to_string();
        self.send_file(key, file, true, move |name, size| Request::Attach { tab, name, size }, cx)
    }

    fn send_file(
        &mut self,
        key: Key,
        file: PathBuf,
        quiet: bool,
        request: impl FnOnce(String, u64) -> Request,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<Response, String>> {
        let (result, received) = oneshot::channel();
        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(size) = file.metadata().ok().filter(|metadata| metadata.is_file()).map(|metadata| metadata.len())
        else {
            let _ = result.send(Err(format!("{name} cannot be read.")));
            return received;
        };
        match self.raw(key, request(name.clone(), size)) {
            Ok((id, outbox, answered)) => {
                let stop = transfer::stopper();
                self.stops.insert(id, stop.clone());
                self.transfers.insert(id, Transfer { name, upload: true, quiet, size, done: 0, limit: u64::MAX });
                let executor = cx.background_executor().clone();
                let sending = cx.background_executor().spawn(async move {
                    if transfer::send(&outbox, id, &file, transfer::WHOLE, &stop, &executor).await.is_ok() {
                        outbox.after_chunks(&Message::Sent { id });
                    }
                });
                cx.spawn(async move |this, cx| {
                    sending.await;
                    let outcome = match answered.await {
                        Ok(Response::Failed { reason }) => Err(reason),
                        Ok(response) => Ok(response),
                        Err(_) => Err("The transfer stopped.".into()),
                    };
                    let _ = this.update(cx, |link, cx| {
                        link.transfers.remove(&id);
                        cx.notify();
                    });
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
