use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use gpui::Context;
use nucli_core::react::Kept;

use super::history;
use super::protocol::{
    AgentChat, ChatCall, ChatLink, ChatMessage, ChatPicture, ChatRole, ChatTask, ChatTaskKind, Held,
    LATEST_FIRST_PROTOCOL, Message as Wire, REACT_PROTOCOL, RemoteChat, RemoteSubagent, Request, Response, TabAction,
};
use super::wire::Key;
use super::{Uplink, mirror_id};
use crate::messages::{Call, Message, Picture, Role, Task, TaskKind};
use crate::session::Session;
use crate::store;
use crate::terminal::links::Target;

pub const CHAT_PROTOCOL: u32 = 5;
const FIRST: usize = 65536;
const BATCH: usize = 524288;
const PICTURES: usize = 8388608;
const LATER: usize = 32768;
const FEW: usize = 64;
const NEAR: usize = 64;
const SETTLED: u64 = 4000;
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
    256 + message.text.len() + message.output.len() + call
}

fn pictures(message: &Message) -> usize {
    message.images.iter().map(|picture| picture.image.bytes.len() * 4 / 3).sum()
}

pub fn outgoing(message: &Message) -> ChatMessage {
    let mut sent = bare(message);
    if pictures(message) > PICTURES {
        sent.images.clear();
    }
    for (sent, picture) in sent.images.iter_mut().zip(&message.images) {
        sent.data = base64::engine::general_purpose::STANDARD.encode(&picture.image.bytes);
    }
    sent
}

fn mark(message: &Message) -> u64 {
    let ids: Vec<u64> = message.images.iter().map(|picture| picture.image.id).collect();
    history::mark(&serde_json::to_vec(&(bare(message), ids)).unwrap_or_default())
}

fn bare(message: &Message) -> ChatMessage {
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
            .map(|picture| ChatPicture {
                format: picture.image.format.mime_type().to_string(),
                data: String::new(),
                width: picture.width,
                height: picture.height,
            })
            .collect(),
        error: message.error,
        task: message.task.as_ref().map(task_out),
        resets: message.resets.map(millis),
        output: crate::messages::plain(&message.output),
        thought: message.thought.as_deref().map(String::from),
        ..Default::default()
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Unsent,
    Bare,
    Whole,
}

#[derive(Default)]
struct Shown {
    messages: Rc<Vec<Message>>,
    states: Vec<State>,
    told: Option<usize>,
    want: Option<usize>,
}

impl Shown {
    fn from(want: usize) -> Shown {
        Shown { want: Some(want), ..Default::default() }
    }

    fn follow(&mut self, current: &Rc<Vec<Message>>) {
        if Rc::ptr_eq(&self.messages, current) && self.states.len() == current.len() {
            return;
        }
        let known = |(index, message): (usize, &Message)| match self.messages.get(index) == Some(message) {
            true => self.states[index],
            false => State::Unsent,
        };
        self.states = current.iter().enumerate().map(known).collect();
        self.messages = current.clone();
        self.bound();
    }

    fn bound(&mut self) {
        self.want = self.want.filter(|want| *want == 0 || *want < self.states.len());
    }

    fn resume(&mut self, current: &Rc<Vec<Message>>, have: &[Held]) -> usize {
        self.messages = current.clone();
        self.states = vec![State::Unsent; current.len()];
        self.bound();
        let mut left = current.len();
        for (start, count, fold) in have {
            let Some(end) = start.checked_add(*count).filter(|end| *end <= current.len() && *count <= left) else {
                continue;
            };
            left -= count;
            let block = &current[*start..end];
            if !block.iter().any(Message::is_missing) && history::fold(block.iter().map(mark)) == *fold {
                self.states[*start..end].fill(State::Whole);
            }
        }
        let want = self.want();
        let kept = (want..current.len()).find(|index| self.states[*index] == State::Whole).unwrap_or(current.len());
        self.states[..want].fill(State::Unsent);
        kept
    }

    fn want(&mut self) -> usize {
        if let Some(want) = self.want {
            return want.min(self.states.len());
        }
        let floor = self.states.iter().position(|state| *state == State::Whole).unwrap_or(0);
        let (mut low, mut total) = (self.states.len(), 0);
        while low > floor && (total < FIRST || self.states[low - 1] == State::Whole) {
            low -= 1;
            if self.states[low] == State::Unsent {
                total += weight(&self.messages[low]);
            }
        }
        self.want = (!self.states.is_empty()).then_some(low);
        low
    }

    fn unsent(&self, index: usize, state: State) -> bool {
        self.states[index] == state && !self.messages[index].is_missing()
    }

    fn next(&mut self, roomy: bool, quiet: bool) -> Option<(usize, Vec<ChatMessage>)> {
        let want = self.want();
        let last = |state| (want..self.states.len()).rev().find(|index| self.unsent(*index, state));
        let now = |last: &usize| if last + NEAR >= self.states.len() { roomy } else { quiet };
        if let Some(last) = last(State::Unsent).filter(now) {
            let first = self.states.iter().all(|state| *state == State::Unsent);
            let (mut start, mut total) = (last, weight(&self.messages[last]));
            let most = if first { FIRST } else { BATCH };
            while start > want && total < most && self.unsent(start - 1, State::Unsent) {
                start -= 1;
                total += weight(&self.messages[start]);
            }
            let messages = (start..=last).map(|index| self.send(index, pictures(&self.messages[index]) <= LATER));
            let messages = messages.collect();
            self.told = Some(self.states.len());
            return Some((start, messages));
        }
        if let Some(bare) = last(State::Bare).filter(|_| quiet) {
            return Some((bare, vec![self.send(bare, true)]));
        }
        (self.told != Some(self.states.len()) && last(State::Unsent).is_none()).then(|| {
            self.told = Some(self.states.len());
            (self.states.len(), Vec::new())
        })
    }

    fn send(&mut self, index: usize, whole: bool) -> ChatMessage {
        let message = &self.messages[index];
        self.states[index] = if whole { State::Whole } else { State::Bare };
        match whole {
            true => ChatMessage { mark: mark(message), ..outgoing(message) },
            false => bare(message),
        }
    }

    fn oldest_first(&mut self) -> Option<(usize, Vec<ChatMessage>)> {
        let len = self.states.len();
        let start = self.states.iter().position(|state| *state != State::Whole).unwrap_or(len);
        if start == len && self.told == Some(len) {
            return None;
        }
        let (mut end, mut total) = (start, 0);
        while end < len && (end == start || total < BATCH) {
            total += weight(&self.messages[end]) + pictures(&self.messages[end]);
            end += 1;
        }
        self.states[start..end].fill(State::Whole);
        self.states[end..].fill(State::Unsent);
        self.told = Some(end);
        Some((start, self.messages[start..end].iter().map(outgoing).collect()))
    }

    fn done(&self) -> bool {
        let want = self.want.unwrap_or(0).min(self.states.len());
        (want..self.states.len()).all(|index| self.states[index] == State::Whole || self.messages[index].is_missing())
    }
}

#[derive(Default)]
pub struct Synced {
    shown: Shown,
    have: Option<Vec<Held>>,
    links: Option<Rc<HashMap<String, Target>>>,
    linked: HashSet<String>,
    changed: Option<Vec<String>>,
    subagents: Option<Vec<RemoteSubagent>>,
    nested: Option<Vec<Task>>,
    agent: Option<String>,
    agent_shown: Shown,
    agent_read: Rc<Vec<Message>>,
    reading: bool,
    waiting: Option<Vec<String>>,
    reactions: Option<Vec<Kept>>,
}

fn named(links: &HashMap<String, Target>, told: &mut HashSet<String>, messages: &[Message]) -> Vec<ChatLink> {
    let mut starts: HashMap<[u8; 2], Vec<&str>> = HashMap::new();
    for token in links.keys().filter(|token| !told.contains(*token)) {
        if let [first, second, ..] = token.as_bytes() {
            starts.entry([*first, *second]).or_default().push(token);
        }
    }
    let mut found: HashSet<&str> = HashSet::new();
    for message in messages {
        let call = message.call.iter().flat_map(|call| {
            let said = call.acts.iter().filter_map(|act| act.text.as_deref());
            [&*call.detail, &*call.input, &*call.output].into_iter().chain(said)
        });
        for text in [message.text.as_str()].into_iter().chain(call) {
            for (at, pair) in text.as_bytes().windows(2).enumerate() {
                if let Some(tokens) = starts.get(&[pair[0], pair[1]]) {
                    let here = &text.as_bytes()[at..];
                    found.extend(tokens.iter().filter(|token| here.starts_with(token.as_bytes())));
                }
            }
        }
    }
    told.extend(found.iter().map(|token| token.to_string()));
    links_out(found.into_iter().filter_map(|token| links.get_key_value(token)))
}

fn links_out<'a>(links: impl IntoIterator<Item = (&'a String, &'a Target)>) -> Vec<ChatLink> {
    links
        .into_iter()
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
                (Some(url), ..) => crate::terminal::links::url(&url)?,
                (_, Some(path), _) => Target::File(PathBuf::from(path), link.line),
                (.., Some(folder)) => Target::Folder(PathBuf::from(folder)),
                _ => return None,
            };
            Some((link.token, target))
        })
        .collect()
}

fn changed_links<'a>(
    links: &'a HashMap<String, Target>,
    sent: &'a HashMap<String, Target>,
) -> impl Iterator<Item = (&'a String, &'a Target)> {
    links.iter().filter(|(token, target)| sent.get(*token) != Some(*target))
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
            let alive = self
                .watchers
                .iter()
                .find(|watcher| watcher.conn == *conn && watcher.tab == *tab && watcher.stream.is_live());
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
            let latest_first = link.hello.protocol >= LATEST_FIRST_PROTOCOL;
            let holds = synced.have.as_ref().is_some_and(|have| !have.is_empty());
            if holds && session.chat.messages.is_empty() && !session.knows_transcript() {
                later = true;
                continue;
            }
            let mut chat = RemoteChat::default();
            if let Some(have) = synced.have.take() {
                chat.kept = Some(synced.shown.resume(&session.chat.messages, &have));
                chat.total = Some(session.chat.messages.len());
            }
            synced.shown.follow(&session.chat.messages);
            let links = &session.chat.links;
            if synced.links.as_ref().is_none_or(|known| !Rc::ptr_eq(known, links)) {
                let known = synced.links.replace(links.clone());
                if !latest_first {
                    chat.links = Some(links_out(changed_links(links, &known.unwrap_or_default())));
                } else if let Some(known) = known {
                    let new: Vec<_> = changed_links(links, &known).collect();
                    if new.len() > FEW {
                        synced.linked.retain(|token| known.get(token) == links.get(token));
                        let want = synced.shown.want();
                        chat.links = Some(named(links, &mut synced.linked, &session.chat.messages[want..]));
                    } else {
                        synced.linked.extend(new.iter().map(|(token, _)| (*token).clone()));
                        chat.links = Some(links_out(new));
                    }
                }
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
            let reactions = session.chat.reactions.kept();
            if synced.reactions.as_deref() != Some(reactions) {
                chat.reactions = Some(reactions.to_vec());
                synced.reactions = Some(reactions.to_vec());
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
                synced.agent_shown.follow(&synced.agent_read);
                let part = match latest_first {
                    true => synced.agent_shown.next(true, link.outbox.quiet()),
                    false => synced.agent_shown.oldest_first(),
                };
                if let Some((start, messages)) = part {
                    let total = latest_first.then_some(synced.agent_read.len());
                    if latest_first {
                        let part = &synced.agent_read[start..start + messages.len()];
                        chat.links.get_or_insert_default().extend(named(links, &mut synced.linked, part));
                    }
                    chat.agent = Some(AgentChat { id: agent, start, messages, total });
                }
            }
            loop {
                let part = match latest_first {
                    true => synced.shown.next(link.outbox.roomy(), link.outbox.quiet()),
                    false => synced.shown.oldest_first(),
                };
                if let Some((start, messages)) = part {
                    if latest_first {
                        let part = &session.chat.messages[start..start + messages.len()];
                        chat.links.get_or_insert_default().extend(named(links, &mut synced.linked, part));
                    }
                    chat.start = start;
                    chat.messages = Some(messages);
                    chat.total = latest_first.then_some(session.chat.messages.len());
                } else if chat == RemoteChat::default() {
                    break;
                }
                let id = super::plain_id(tab).to_string();
                link.outbox.send(&Wire::Chat { tab: id, chat: Box::new(std::mem::take(&mut chat)) });
                if synced.shown.done() || !link.outbox.roomy() || latest_first && !link.outbox.quiet() {
                    break;
                }
            }
            later |= !synced.shown.done();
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

    pub(super) fn chat_watch(
        &mut self,
        conn: u64,
        tab: &str,
        agent: Option<String>,
        from: Option<usize>,
        have: Option<Vec<Held>>,
        cx: &mut Context<Self>,
    ) {
        if !self.watchers.iter().any(|watcher| watcher.conn == conn && watcher.tab == tab) {
            return;
        }
        let synced = self.chats.entry((conn, tab.to_string())).or_default();
        if have.is_some() {
            *synced = Synced { have, ..Default::default() };
        }
        if let Some(from) = from {
            synced.shown.want = Some(synced.shown.want.map_or(from, |want| want.min(from)));
        }
        if synced.agent != agent {
            synced.agent = agent;
            synced.agent_shown = Shown::from(0);
            synced.agent_read = Rc::default();
            synced.reading = false;
        }
        self.schedule_push(cx);
    }

    pub(super) fn send_chat_watch(&self, key: &Key, tab: &str, agent: Option<String>, have: Option<Vec<Held>>) {
        if self.protocol(key) < CHAT_PROTOCOL {
            return;
        }
        if let Some(link) = self.links.get(key) {
            let from = have.is_some().then_some(0);
            link.outbox.send(&Wire::ChatWatch { tab: tab.to_string(), agent, from, have });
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
        if self.watchers.iter().any(|watcher| watcher.tab == id) {
            self.schedule_push(cx);
        }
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
        let mut messages = (*known).clone();
        let added = agent.messages.into_iter().map(incoming).collect();
        history::lay(&mut messages, agent.start, added, agent.total, None, Message::missing);
        crate::chat::media::record_origins(
            session.chat.remote_media_origins.entry(Some(agent.id)).or_default(),
            &messages,
            origin.clone(),
        );
        session.chat.show_agent(messages);
    }
    if chat.messages.is_some() || chat.kept.is_some() {
        let added = chat.messages.unwrap_or_default();
        let mut messages = session.chat.received();
        let marks = added.iter().map(|message| message.mark).collect();
        let known = &mut session.chat.marks;
        known.resize(messages.len(), 0);
        history::lay(known, chat.start, marks, chat.total, chat.kept, || 0);
        let added = added.into_iter().map(incoming).collect();
        history::lay(&mut messages, chat.start, added, chat.total, chat.kept, Message::missing);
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
    if let Some(reactions) = chat.reactions {
        session.chat.keep_reactions(reactions);
    }
}

pub fn watch_agent(session: &Session, agent: Option<String>, cx: &mut gpui::App) {
    let Some(remote) = session.remote.clone() else { return };
    let Some(uplink) = super::uplink(cx) else { return };
    uplink.update(cx, |uplink, _| uplink.send_chat_watch(&remote.key, &remote.tab, agent, None));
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

pub fn arrived(session: &mut Session, now: u64, cx: &mut Context<Session>) -> bool {
    let Some(last) = session.last_sent() else { return false };
    match session.chat.reached {
        Some((asked, answered)) if asked >= last => {
            return answered.is_some_and(|answered| now.saturating_sub(answered) >= SETTLED);
        }
        _ => session.chat.reached = Some((now, None)),
    }
    let Some(remote) = session.remote.clone() else { return false };
    cx.spawn(async move |session, cx| {
        let answered = cx.update(|cx| {
            let request = Request::Tab { tab: remote.tab, action: TabAction::Unknown };
            super::uplink(cx).map(|uplink| uplink.update(cx, |uplink, _| uplink.ask(remote.key, request)))
        });
        let answer = match answered {
            Some(answered) => answered.await.ok(),
            None => None,
        };
        let lost = |reason: &str| [super::OFFLINE, super::LOST].contains(&reason);
        let there = answer.is_some_and(|answer| !matches!(answer, Response::Failed { reason } if lost(&reason)));
        let _ = session.update(cx, |session, _| {
            if session.chat.reached == Some((now, None)) {
                session.chat.reached = there.then(|| (now, Some(crate::terminal::now_ms())));
            }
        });
    })
    .detach();
    false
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

pub fn tell_reaction(session: &Session, kept: Kept, on: bool, before: Option<Kept>, cx: &mut Context<Session>) {
    let Some(remote) = session.remote.clone() else { return };
    let (id, own) = (session.id.clone(), cx.entity().downgrade());
    cx.defer(move |cx| {
        let Some(uplink) = super::uplink(cx) else { return };
        if uplink.read(cx).links.get(&remote.key).is_some_and(|link| link.hello.protocol < REACT_PROTOCOL) {
            return;
        }
        let action = TabAction::React { kept: kept.clone(), on };
        let answered = uplink.update(cx, |uplink, _| uplink.ask(remote.key, Request::Tab { tab: remote.tab, action }));
        cx.spawn(async move |cx| {
            let reason = match answered.await {
                Ok(Response::Done) => return,
                Ok(Response::Failed { reason }) => reason,
                _ => "The other computer did not answer.".into(),
            };
            let chosen = kept.sent.is_none();
            let _ = own.update(cx, |session, cx| session.undo_reaction(kept, before, cx));
            cx.update(|cx| {
                let workspace = store::store(cx).read(cx).shower_of(&id).map(|workspace| workspace.id.clone());
                if let Some(workspace) = workspace.filter(|_| chosen) {
                    crate::actions::alert(&workspace, "Your reaction did not arrive", reason, cx);
                }
            });
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Message {
        Message::new(Role::User, text)
    }

    #[test]
    fn takes_only_whole_addresses_from_a_computer() {
        let link = |url: &str| ChatLink { token: url.into(), url: Some(url.into()), ..Default::default() };
        let plan = "ftp://192.0.2.10/plans/tulip-beds.png";
        let links = links_in(vec![link(plan), link(&format!("{plan} and tulip-path.png")), link("odd://x")]);
        assert_eq!(links, HashMap::from([(plan.to_string(), Target::Url(plan.to_string()))]));
    }

    #[test]
    fn only_new_and_changed_links_go_out() {
        let link = |token: &str, path: &str| (token.to_string(), Target::File(PathBuf::from(path), None));
        let before = HashMap::from([link("a.rs", "/p/a.rs"), link("b.rs", "/p/b.rs")]);
        let after = HashMap::from([link("a.rs", "/p/a.rs"), link("b.rs", "/q/b.rs"), link("c.rs", "/p/c.rs")]);
        assert_eq!(links_out(&after).len(), 3);
        let mut known = before.clone();
        let changed = links_in(links_out(changed_links(&after, &before)));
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

    fn next(shown: &mut Shown, current: &Rc<Vec<Message>>) -> Option<(usize, Vec<ChatMessage>)> {
        shown.follow(current);
        shown.next(true, true)
    }

    #[test]
    fn an_older_viewer_gets_the_chat_from_the_start() {
        let mut shown = Shown::default();
        let mut next = |current: &Rc<Vec<Message>>| {
            shown.follow(current);
            shown.oldest_first().map(|(start, messages)| (start, messages.len()))
        };
        let first = Rc::new(vec![said("a"), said("b")]);
        assert_eq!(next(&first), Some((0, 2)));
        assert_eq!(next(&first), None);
        assert_eq!(next(&Rc::new(vec![said("a"), said("B"), said("c")])), Some((1, 2)));
        assert_eq!(next(&Rc::new(vec![said("a")])), Some((1, 0)));
        let big = "x".repeat(BATCH / 3);
        let history = Rc::new((0..10).map(|_| said(&big)).collect::<Vec<_>>());
        let starts: Vec<usize> = std::iter::from_fn(|| next(&history)).map(|(start, _)| start).collect();
        assert!(starts.len() > 2 && starts.windows(2).all(|pair| pair[0] < pair[1]), "{starts:?}");
    }

    fn talk(count: usize) -> Vec<Message> {
        (0..count).map(|index| said(&format!("{index} {}", "x".repeat(1000)))).collect()
    }

    fn arrive(known: &mut Vec<ChatMessage>, part: (usize, Vec<ChatMessage>), total: usize) {
        let blank = || ChatMessage { missing: true, ..Default::default() };
        history::lay(known, part.0, part.1, Some(total), None, blank);
    }

    #[test]
    fn the_newest_messages_go_first_and_older_ones_when_asked() {
        let current = Rc::new(talk(1000));
        let mut shown = Shown::default();
        let (start, messages) = next(&mut shown, &current).unwrap();
        assert!(start > 900 && start + messages.len() == 1000, "{start}");
        assert_eq!(messages.last().unwrap().text, current[999].text);
        assert!(next(&mut shown, &current).is_none() && shown.done());
        shown.want = Some(start - 100);
        assert_eq!(next(&mut shown, &current).map(|(from, part)| (from, part.len())), Some((start - 100, 100)));
        shown.want = Some(0);
        assert!(shown.next(true, false).is_none() && !shown.done());
        let mut starts = Vec::new();
        while let Some((start, _)) = next(&mut shown, &current) {
            starts.push(start);
        }
        assert!(starts.windows(2).all(|pair| pair[0] > pair[1]) && starts.last() == Some(&0), "{starts:?}");
    }

    #[test]
    fn only_a_changed_message_goes_out_again() {
        let mut current = talk(50);
        let mut shown = Shown::from(0);
        assert_eq!(next(&mut shown, &Rc::new(current.clone())).unwrap().1.len(), 50);
        current[20] = said("changed");
        current.push(said("new"));
        assert_eq!(next(&mut shown, &Rc::new(current.clone())).map(|(at, part)| (at, part.len())), Some((50, 1)));
        assert_eq!(next(&mut shown, &Rc::new(current.clone())).map(|(at, part)| (at, part.len())), Some((20, 1)));
        current.truncate(10);
        assert_eq!(next(&mut shown, &Rc::new(current.clone())).map(|(at, part)| (at, part.len())), Some((10, 0)));
        assert!(next(&mut shown, &Rc::new(current)).is_none());
    }

    #[test]
    fn a_viewer_that_comes_back_gets_only_what_is_new() {
        let current = Rc::new(talk(300));
        let (mut shown, mut known) = (Shown::default(), Vec::new());
        while let Some(part) = next(&mut shown, &current) {
            arrive(&mut known, part, 300);
        }
        let first = known.iter().position(|message: &ChatMessage| !message.missing).unwrap();
        let have = |known: &[ChatMessage]| history::held(&known.iter().map(|message| message.mark).collect::<Vec<_>>());
        let mut later = (*current).clone();
        later[290] = said("a call that ended");
        later.extend(talk(3));
        let later = Rc::new(later);
        let mut shown = Shown::default();
        let kept = shown.resume(&later, &have(&known));
        assert_eq!(kept, first);
        let mut parts = Vec::new();
        while let Some((start, part)) = next(&mut shown, &later) {
            parts.push((start, part.len()));
        }
        assert_eq!(parts, vec![(300, 3), (290, 1)]);
        let mut other = Shown::default();
        assert_eq!(other.resume(&Rc::new(talk(2)), &have(&known)), 2);
        assert_eq!(other.resume(&current, &[(usize::MAX, 2, 1), (0, usize::MAX, 1), (299, 2, 1)]), 300);
    }

    #[test]
    fn a_chat_of_a_third_computer_goes_on_as_it_arrives() {
        let whole = talk(40);
        let mut half = whole.clone();
        half[..20].fill(Message::missing());
        let mut shown = Shown::from(0);
        assert_eq!(next(&mut shown, &Rc::new(half.clone())).map(|(at, part)| (at, part.len())), Some((20, 20)));
        assert!(next(&mut shown, &Rc::new(half)).is_none() && shown.done());
        assert_eq!(next(&mut shown, &Rc::new(whole)).map(|(at, part)| (at, part.len())), Some((0, 20)));
    }

    #[test]
    fn a_place_after_the_end_of_the_chat_asks_for_nothing() {
        for (want, count) in [(1, 0), (usize::MAX, 5)] {
            let chat = Rc::new(talk(count));
            let mut shown = Shown::from(want);
            assert!(shown.resume(&chat, &[]) == count && shown.want() <= count);
            assert_eq!(next(&mut shown, &chat).map(|(start, part)| (start, part.len())), Some((0, count)));
            shown.want = Some(usize::MAX);
            assert_eq!(shown.want(), count);
            assert!(next(&mut shown, &chat).is_none());
        }
        let long = talk(120);
        let marks: Vec<u64> = long.iter().map(mark).collect();
        let short = Rc::new(long[..19].to_vec());
        let mut shown = Shown::from(79);
        shown.resume(&short, &history::held(&marks));
        assert_eq!(next(&mut shown, &short).unwrap().1.last().unwrap().text, short[18].text);
    }

    #[test]
    fn a_heavy_picture_follows_its_message() {
        let bytes = vec![7; LATER * 2];
        let image = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes));
        let seen = Message { images: vec![Picture { image, width: 40, height: 50 }], ..said("look") };
        let current = Rc::new(vec![seen, said("ok")]);
        let mut shown = Shown::default();
        let (start, messages) = next(&mut shown, &current).unwrap();
        let light = &messages[0];
        assert_eq!((start, messages.len(), light.mark), (0, 2, 0));
        assert_eq!((light.images[0].width, light.images[0].data.len()), (40, 0));
        let (start, messages) = next(&mut shown, &current).unwrap();
        assert_eq!((start, incoming(messages[0].clone()) == current[0]), (0, true));
        assert!(messages[0].mark != 0 && next(&mut shown, &current).is_none());
    }

    #[test]
    fn a_part_brings_the_links_it_shows() {
        let link = |token: &str| (token.to_string(), Target::File(PathBuf::from(token), None));
        let links = HashMap::from([link("src/a.rs"), link("src/b.rs"), link("notes.txt")]);
        let mut told = HashSet::from(["notes.txt".to_string()]);
        let found = named(&links, &mut told, &[said("See src/a.rs and notes.txt.")]);
        assert_eq!(found.iter().map(|link| link.token.as_str()).collect::<Vec<_>>(), vec!["src/a.rs"]);
        assert!(told.contains("src/a.rs") && !told.contains("src/b.rs"));
    }
}
