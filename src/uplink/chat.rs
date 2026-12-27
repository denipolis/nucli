use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use gpui::Context;

use super::protocol::{
    AgentChat, ChatCall, ChatLink, ChatMessage, ChatPicture, ChatRole, ChatTask, ChatTaskKind, Message as Wire,
    RemoteChat, RemoteSubagent,
};
use super::wire::Key;
use super::{Uplink, mirror_id};
use crate::messages::{Call, Message, Picture, Role, Task, TaskKind};
use crate::session::Session;
use crate::store;
use crate::terminal::links::Target;

pub const CHAT_PROTOCOL: u32 = 5;
const BATCH: usize = 1048576;
const PICTURES: usize = 8388608;
const YEAR: Duration = Duration::from_secs(366 * 86400);

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis().min(u64::MAX as u128) as u64)
}

fn time(millis: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_millis(millis)).filter(|time| *time < SystemTime::now() + YEAR)
}

fn lossy(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn task_out(task: &Task) -> ChatTask {
    ChatTask {
        id: task.id.clone(),
        kind: match task.kind {
            TaskKind::Shell => ChatTaskKind::Shell,
            TaskKind::Agent => ChatTaskKind::Agent,
            TaskKind::Monitor => ChatTaskKind::Monitor,
        },
        label: task.label.clone(),
        detail: task.detail.clone(),
        output: lossy(&task.output),
        status: task.status.clone(),
        at: task.at.map(millis),
        owner: task.owner.clone(),
    }
}

fn task_in(task: ChatTask) -> Task {
    Task {
        id: task.id,
        kind: match task.kind {
            ChatTaskKind::Agent => TaskKind::Agent,
            ChatTaskKind::Monitor => TaskKind::Monitor,
            ChatTaskKind::Shell => TaskKind::Shell,
        },
        label: task.label,
        detail: task.detail,
        output: PathBuf::from(task.output),
        status: task.status,
        at: task.at.and_then(time),
        owner: task.owner,
    }
}

fn weight(message: &Message) -> usize {
    let call = message.call.as_ref().map_or(0, |call| {
        call.detail.len()
            + call.input.len()
            + call.output.len()
            + call.result.as_ref().map_or(0, String::len)
            + call.diff.iter().map(String::len).sum::<usize>()
    });
    let pictures: usize = message.images.iter().map(|picture| picture.image.bytes.len() * 4 / 3).sum();
    256 + message.text.len() + message.output.len() + call + pictures
}

pub fn outgoing(message: &Message) -> ChatMessage {
    let pictures = message.images.iter().map(|picture| picture.image.bytes.len() * 4 / 3).sum::<usize>() <= PICTURES;
    ChatMessage {
        role: match message.role {
            Role::User => ChatRole::User,
            Role::Assistant => ChatRole::Assistant,
            Role::Tool => ChatRole::Tool,
        },
        text: message.written(),
        call: message.call.as_ref().map(|call| ChatCall {
            name: call.name.clone(),
            detail: call.detail.clone(),
            server: call.server.clone(),
            count: call.count,
            done: call.done,
            result: call.result.clone(),
            failed: call.failed,
            added: call.added,
            removed: call.removed,
            diff: call.diff.clone(),
            input: call.input.to_string(),
            output: call.output.to_string(),
        }),
        at: message.at.map(millis),
        took: message.took,
        images: message
            .images
            .iter()
            .filter(|_| pictures)
            .map(|picture| ChatPicture {
                format: picture.image.format.mime_type().to_string(),
                data: base64::engine::general_purpose::STANDARD.encode(&picture.image.bytes),
                width: picture.width,
                height: picture.height,
            })
            .collect(),
        error: message.error,
        task: message.task.as_ref().map(task_out),
        resets: message.resets.map(millis),
        output: crate::messages::plain(&message.output),
        thought: message.thought.as_deref().map(String::from),
    }
}

pub fn incoming(message: ChatMessage) -> Message {
    Message {
        role: match message.role {
            ChatRole::User => Role::User,
            ChatRole::Tool => Role::Tool,
            ChatRole::Assistant => Role::Assistant,
        },
        text: message.text,
        call: message.call.map(|call| {
            let mut call = Call {
                name: call.name,
                detail: call.detail,
                server: call.server,
                count: call.count,
                done: call.done,
                result: call.result,
                failed: call.failed,
                added: call.added,
                removed: call.removed,
                diff: call.diff,
                input: Arc::from(call.input),
                output: Arc::from(call.output),
                ..Default::default()
            };
            call.read_acts();
            call
        }),
        at: message.at.and_then(time),
        took: message.took,
        images: message
            .images
            .into_iter()
            .filter_map(|picture| {
                let format = gpui::ImageFormat::from_mime_type(&picture.format)?;
                let bytes = base64::engine::general_purpose::STANDARD.decode(picture.data).ok()?;
                let image = Arc::new(gpui::Image::from_bytes(format, bytes));
                Some(Picture { image, width: picture.width, height: picture.height })
            })
            .collect(),
        error: message.error,
        passes: false,
        task: message.task.map(task_in),
        resets: message.resets.and_then(time),
        output: Arc::from(message.output),
        thought: message.thought.map(Arc::from),
        reactions: Vec::new(),
    }
}

#[derive(Default)]
struct Shown {
    messages: Rc<Vec<Message>>,
    count: usize,
}

impl Shown {
    fn next(&mut self, current: &Rc<Vec<Message>>) -> Option<(usize, Vec<ChatMessage>)> {
        if Rc::ptr_eq(&self.messages, current) && self.count == current.len() {
            return None;
        }
        let known = &self.messages[..self.count.min(self.messages.len())];
        let first = known.iter().zip(current.iter()).position(|(old, new)| old != new);
        let first = first.unwrap_or(known.len().min(current.len()));
        let mut end = first;
        let mut total = 0;
        while end < current.len() && (end == first || total + weight(&current[end]) <= BATCH) {
            total += weight(&current[end]);
            end += 1;
        }
        self.messages = current.clone();
        self.count = end;
        Some((first, current[first..end].iter().map(outgoing).collect()))
    }

    fn done(&self) -> bool {
        self.count == self.messages.len()
    }
}

#[derive(Default)]
pub struct Synced {
    shown: Shown,
    links: Option<Rc<HashMap<String, Target>>>,
    changed: Option<Vec<String>>,
    subagents: Option<Vec<RemoteSubagent>>,
    nested: Option<Vec<Task>>,
    agent: Option<String>,
    agent_shown: Shown,
    agent_read: Rc<Vec<Message>>,
    reading: bool,
    waiting: Option<Vec<String>>,
}

fn links_out(links: &HashMap<String, Target>, sent: Option<&HashMap<String, Target>>) -> Vec<ChatLink> {
    links
        .iter()
        .filter(|(token, target)| sent.and_then(|sent| sent.get(*token)) != Some(*target))
        .map(|(token, target)| match target {
            Target::Url(url) => ChatLink { token: token.clone(), url: Some(url.clone()), ..Default::default() },
            Target::File(path, line) => {
                ChatLink { token: token.clone(), path: Some(lossy(path)), line: *line, ..Default::default() }
            }
            Target::Folder(path) => ChatLink { token: token.clone(), folder: Some(lossy(path)), ..Default::default() },
        })
        .collect()
}

fn links_in(links: Vec<ChatLink>) -> HashMap<String, Target> {
    links
        .into_iter()
        .filter_map(|link| {
            let target = match (link.url, link.path, link.folder) {
                (Some(url), ..) if url.starts_with("http://") || url.starts_with("https://") => Target::Url(url),
                (_, Some(path), _) => Target::File(PathBuf::from(path), link.line),
                (.., Some(folder)) => Target::Folder(PathBuf::from(folder)),
                _ => return None,
            };
            Some((link.token, target))
        })
        .collect()
}

fn agent_path(session: &Session, id: &str) -> Option<PathBuf> {
    session.subagents.iter().find(|subagent| subagent.id == id).map(|subagent| subagent.path.clone()).or_else(|| {
        session
            .chat
            .messages
            .iter()
            .filter_map(|message| message.task.as_ref())
            .find(|task| task.id == id && task.kind == TaskKind::Agent)
            .map(|task| task.output.clone())
    })
}

impl Uplink {
    pub(super) fn push_chats(&mut self, cx: &mut Context<Self>) {
        let mut reads = Vec::new();
        let mut later = false;
        let store = store::store(cx).read(cx);
        for ((conn, tab), synced) in &mut self.chats {
            let alive = self.watchers.iter().find(|watcher| {
                watcher.conn == *conn && watcher.tab == *tab && watcher.alive.load(std::sync::atomic::Ordering::Acquire)
            });
            let Some(watcher) = alive else { continue };
            let Some(link) = self.links.get(&watcher.key).filter(|link| link.conn == *conn) else { continue };
            let Some(session) = store.session(tab).map(|session| session.read(cx)) else { continue };
            if !session.chat.capable {
                continue;
            }
            if !link.outbox.roomy() {
                later = true;
                continue;
            }
            let mut chat = RemoteChat::default();
            if synced.links.as_ref().is_none_or(|links| !Rc::ptr_eq(links, &session.chat.links)) {
                chat.links = Some(links_out(&session.chat.links, synced.links.as_deref()));
                synced.links = Some(session.chat.links.clone());
            }
            let changed = crate::chat::kept_edits(session, cx);
            if synced.changed.as_ref() != Some(&changed) {
                chat.changed = Some(changed.clone());
                synced.changed = Some(changed);
            }
            let subagents: Vec<RemoteSubagent> = session
                .subagents
                .iter()
                .map(|subagent| RemoteSubagent {
                    id: subagent.id.clone(),
                    description: subagent.description.clone(),
                    kind: subagent.kind.clone(),
                    latest: subagent.latest.clone(),
                })
                .collect();
            if synced.subagents.as_ref() != Some(&subagents) {
                chat.subagents = Some(subagents.clone());
                synced.subagents = Some(subagents);
            }
            if synced.nested.as_ref() != Some(&session.chat.tasks.nested) {
                chat.nested = Some(session.chat.tasks.nested.iter().map(task_out).collect());
                synced.nested = Some(session.chat.tasks.nested.clone());
            }
            let waiting = session.chat.held_texts();
            if synced.waiting.as_ref() != Some(&waiting) {
                chat.waiting = Some(waiting.clone());
                synced.waiting = Some(waiting);
            }
            if let Some(agent) = synced.agent.clone() {
                if !synced.reading
                    && let Some(path) = agent_path(session, &agent)
                {
                    synced.reading = true;
                    let format = session
                        .agent()
                        .map_or(crate::transcript::Format::Claude, |agent| crate::subagents::format(agent.kind));
                    reads.push((*conn, tab.clone(), agent.clone(), path, format));
                }
                if let Some((start, messages)) = synced.agent_shown.next(&synced.agent_read) {
                    chat.agent = Some(AgentChat { id: agent, start, messages });
                }
            }
            loop {
                if let Some((start, messages)) = synced.shown.next(&session.chat.messages) {
                    chat.start = start;
                    chat.messages = Some(messages);
                } else if chat == RemoteChat::default() {
                    break;
                }
                let id = super::plain_id(tab).to_string();
                link.outbox.send(&Wire::Chat { tab: id, chat: std::mem::take(&mut chat) });
                if synced.shown.done() {
                    break;
                }
                if !link.outbox.roomy() {
                    later = true;
                    break;
                }
            }
            later |= !synced.agent_shown.done();
        }
        if later {
            self.schedule_push(cx);
        }
        for (conn, tab, agent, path, format) in reads {
            cx.spawn(async move |uplink, cx| {
                let messages =
                    cx.background_executor().spawn(async move { crate::messages::read(&path, format) }).await;
                let _ = uplink.update(cx, |uplink, cx| {
                    let synced =
                        uplink.chats.get_mut(&(conn, tab)).filter(|synced| synced.agent.as_ref() == Some(&agent));
                    if let Some(synced) = synced {
                        synced.reading = false;
                        if *synced.agent_read != messages {
                            synced.agent_read = Rc::new(messages);
                            uplink.schedule_push(cx);
                        }
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn chat_watch(&mut self, conn: u64, tab: &str, agent: Option<String>, cx: &mut Context<Self>) {
        if !self.watchers.iter().any(|watcher| watcher.conn == conn && watcher.tab == tab) {
            return;
        }
        let synced = self.chats.entry((conn, tab.to_string())).or_default();
        if synced.agent != agent {
            synced.agent = agent;
            synced.agent_shown = Shown::default();
            synced.agent_read = Rc::default();
            synced.reading = false;
        }
        self.schedule_push(cx);
    }

    pub(super) fn send_chat_watch(&self, key: &Key, tab: &str, agent: Option<String>) {
        if self.protocol(key) < CHAT_PROTOCOL {
            return;
        }
        if let Some(link) = self.links.get(key) {
            link.outbox.send(&Wire::ChatWatch { tab: tab.to_string(), agent });
        }
    }

    pub(super) fn receive_chat(&mut self, key: Key, tab: &str, mut chat: RemoteChat, cx: &mut Context<Self>) {
        let id = mirror_id(&key, tab);
        let Some(session) = store::store(cx).read(cx).session(&id).cloned() else { return };
        let origin = self.links.get(&key).and_then(|link| crate::chat::media::Origin::from_link(key, link, tab));
        let mut links = chat.links.take().map(links_in).unwrap_or_default();
        let catalog = self.links.get(&key).and_then(|link| link.catalog.as_ref());
        let projects = store::store(cx).read(cx).shower_of(&id).map(|state| state.projects.as_slice());
        let remote = session.read(cx).remote.clone();
        let scoped = |path: &PathBuf| match &remote {
            Some(remote) => PathBuf::from(remote.scoped(&path.to_string_lossy())),
            None => path.clone(),
        };
        links.retain(|_, target| {
            let target = match target {
                Target::File(path, line) => Target::File(scoped(path), *line),
                Target::Folder(path) => Target::Folder(scoped(path)),
                Target::Url(_) => return true,
            };
            catalog.is_some_and(|catalog| {
                super::files::opens(catalog, self.protocol(&key), projects.unwrap_or_default(), &key, &target)
            })
        });
        session.update(cx, |session, cx| {
            if !links.is_empty() {
                let mut known = (*session.chat.links).clone();
                known.extend(links);
                session.chat.links = Rc::new(known);
            }
            apply(session, chat, origin);
            cx.notify();
        });
    }
}

fn apply(session: &mut Session, chat: RemoteChat, origin: Option<crate::chat::media::Origin>) {
    if let Some(changed) = chat.changed {
        session.chat.changed = Some(Rc::new(changed.into_iter().collect()));
    }
    if let Some(subagents) = chat.subagents {
        session.subagents = subagents
            .into_iter()
            .map(|subagent| crate::claude::Subagent {
                id: subagent.id,
                description: subagent.description,
                kind: subagent.kind,
                latest: subagent.latest,
                path: PathBuf::new(),
                waiting: false,
            })
            .collect();
        session.chat.tasks.live = session.subagents.iter().map(|subagent| subagent.id.clone()).collect();
    }
    if let Some(nested) = chat.nested {
        session.chat.tasks.nested = nested.into_iter().map(task_in).collect();
    }
    if let Some(agent) = chat.agent
        && let Some(known) = session.chat.agent.as_ref().filter(|view| view.id == agent.id).map(|view| view.messages())
    {
        let mut messages: Vec<Message> = known[..agent.start.min(known.len())].to_vec();
        messages.extend(agent.messages.into_iter().map(incoming));
        crate::chat::media::record_origins(
            session.chat.remote_media_origins.entry(Some(agent.id)).or_default(),
            &messages,
            origin.clone(),
        );
        session.chat.show_agent(messages);
    }
    if let Some(added) = chat.messages {
        let known = &session.chat.messages;
        let mut messages: Vec<Message> = known[..chat.start.min(known.len())].to_vec();
        messages.extend(added.into_iter().map(incoming));
        crate::chat::media::record_origins(
            session.chat.remote_media_origins.entry(None).or_default(),
            &messages,
            origin,
        );
        session.chat.update(0, messages);
    }
    if let Some(waiting) = chat.waiting {
        session.chat.show_held(waiting);
    }
}

pub fn watch_agent(session: &Session, agent: Option<String>, cx: &mut gpui::App) {
    let Some(remote) = session.remote.clone() else { return };
    let Some(uplink) = super::uplink(cx) else { return };
    uplink.update(cx, |uplink, _| uplink.send_chat_watch(&remote.key, &remote.tab, agent));
}

pub fn tick(cx: &mut gpui::App) {
    let sessions: Vec<gpui::Entity<Session>> = store::store(cx)
        .read(cx)
        .sessions
        .values()
        .filter(|session| {
            let session = session.read(cx);
            session.remote.is_some() && session.chat.capable && (session.chat.awaits() || !session.chat.told.is_empty())
        })
        .cloned()
        .collect();
    for session in sessions {
        session.update(cx, |session, cx| {
            session.return_unsent(cx);
            session.take_rewound(cx);
            tell_waiting(session, cx);
        });
    }
}

pub fn tell_waiting(session: &mut Session, cx: &mut gpui::App) {
    let Some(remote) = session.remote.clone().filter(|remote| remote.online && remote.control) else { return };
    let texts = session.chat.own_texts();
    if session.chat.told == texts {
        return;
    }
    session.chat.told.clone_from(&texts);
    cx.defer(move |cx| {
        let Some(uplink) = super::uplink(cx) else { return };
        uplink.update(cx, |uplink, _| {
            if let Some(link) = uplink.links.get(&remote.key) {
                link.outbox.send(&Wire::Waiting { tab: remote.tab, texts });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Message {
        Message::new(Role::User, text)
    }

    #[test]
    fn only_new_and_changed_links_go_out() {
        let link = |token: &str, path: &str| (token.to_string(), Target::File(PathBuf::from(path), None));
        let before = HashMap::from([link("a.rs", "/p/a.rs"), link("b.rs", "/p/b.rs")]);
        let after = HashMap::from([link("a.rs", "/p/a.rs"), link("b.rs", "/q/b.rs"), link("c.rs", "/p/c.rs")]);
        assert_eq!(links_out(&after, None).len(), 3);
        let mut known = before.clone();
        let changed = links_in(links_out(&after, Some(&before)));
        assert_eq!(changed.len(), 2);
        known.extend(changed);
        assert_eq!(known, after);
    }

    #[test]
    fn messages_cross_the_wire_unchanged() {
        let mut message = said("look");
        message.at = Some(UNIX_EPOCH + Duration::from_millis(1700000000123));
        message.thought = Some(Arc::from("hm"));
        message.call =
            Some(Call { name: "Edit".into(), input: Arc::from("in"), diff: vec!["+a".into()], ..Default::default() });
        message.task = Some(Task {
            id: "t".into(),
            kind: TaskKind::Monitor,
            label: "l".into(),
            detail: "d".into(),
            output: PathBuf::from("/tmp/o"),
            status: None,
            at: None,
            owner: None,
        });
        message.images = vec![Picture {
            image: Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![1, 2, 3])),
            width: 4,
            height: 5,
        }];
        assert_eq!(incoming(outgoing(&message)), message);
        let command = Message { output: Arc::from("a.rs\nb.rs"), ..said("!ls") };
        assert_eq!(incoming(outgoing(&command)), command);
        let mut chat = crate::chat::Chat::default();
        chat.update(1, vec![said("[react 👍]\nGo on.")]);
        assert_eq!(chat.messages[0].text, "Go on.");
        assert_eq!(outgoing(&chat.messages[0]).text, "[react 👍]\nGo on.");
        let far = ChatMessage { at: Some(u64::MAX), resets: Some(u64::MAX), ..Default::default() };
        let far = incoming(far);
        assert_eq!((far.at, far.resets), (None, None));
    }

    #[test]
    fn sends_only_what_changed() {
        let mut shown = Shown::default();
        let first = Rc::new(vec![said("a"), said("b")]);
        let (start, messages) = shown.next(&first).unwrap();
        assert_eq!((start, messages.len()), (0, 2));
        assert!(shown.next(&first).is_none());
        let grown = Rc::new(vec![said("a"), said("B"), said("c")]);
        let (start, messages) = shown.next(&grown).unwrap();
        assert_eq!((start, messages.len()), (1, 2));
        let shrunk = Rc::new(vec![said("a")]);
        let (start, messages) = shown.next(&shrunk).unwrap();
        assert_eq!((start, messages.len()), (1, 0));
    }

    #[test]
    fn splits_a_long_history_into_batches() {
        let big = "x".repeat(BATCH / 3);
        let history = Rc::new((0..10).map(|_| said(&big)).collect::<Vec<_>>());
        let mut shown = Shown::default();
        let mut starts = Vec::new();
        while let Some((start, messages)) = shown.next(&history) {
            assert!(!messages.is_empty());
            starts.push(start);
        }
        assert!(starts.len() > 2 && starts.windows(2).all(|pair| pair[0] < pair[1]), "{starts:?}");
        assert!(shown.done());
    }
}
