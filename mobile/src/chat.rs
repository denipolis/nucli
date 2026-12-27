use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use gpui::{Image, ImageFormat, ListAlignment, ListState, px};
use nucli_core::acts::{self, Act, Event};
use nucli_core::prompt;
use nucli_core::react::{self, Placed, Reaction, Speaker, Turn};
use nucli_core::strip;
use nucli_core::uplink::protocol::{ChatLink, ChatMessage, ChatRole, RemoteChat, RemoteSubagent};

use crate::bubbles::command;
use crate::runs;

const STUCK: Duration = Duration::from_secs(6);
const KEPT: usize = 200;

pub struct Shown {
    pub message: ChatMessage,
    pub text: String,
    pub reactions: Vec<Reaction>,
    pub origin: Option<crate::viz_media::Origin>,
    pub pictures: Vec<(Arc<Image>, u32, u32)>,
    pub acts: Vec<Act>,
    pub event: Option<Event>,
}

pub struct Sent {
    pub text: String,
    pub after: usize,
    pub at: Instant,
}

#[derive(Default)]
pub struct Chat {
    pub messages: Vec<Shown>,
    pub links: HashMap<String, ChatLink>,
    pub changed: Vec<String>,
    pub subagents: Vec<RemoteSubagent>,
    pub agent: Option<String>,
    pub agent_messages: Vec<Shown>,
    pub sent: Vec<Sent>,
    taken: Option<String>,
    rewound: Option<Shown>,
    pub waiting: Vec<String>,
    told: Vec<String>,
    pub placed: Placed,
    pub expanded: HashSet<usize>,
    pub unfolded: HashSet<usize>,
    pub unseen: usize,
    pub word: Option<(Option<u64>, String)>,
    pub mode: Option<String>,
    pub media: HashMap<String, crate::viz_media::MediaState>,
    list: Option<ListState>,
}

fn shown(mut message: ChatMessage, origin: Option<crate::viz_media::Origin>) -> Shown {
    let pictures = std::mem::take(&mut message.images)
        .into_iter()
        .filter_map(|picture| {
            let format = ImageFormat::from_mime_type(&picture.format)?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(picture.data).ok()?;
            Some((Arc::new(Image::from_bytes(format, bytes)), picture.width, picture.height))
        })
        .collect();
    let (reactions, text) = match message.role {
        ChatRole::Tool => None,
        _ => react::take(&message.text),
    }
    .unwrap_or_else(|| (Vec::new(), message.text.clone()));
    let acts = match &message.call {
        Some(call) if call.server.is_none() => acts::read(&call.input, &call.output),
        _ => Vec::new(),
    };
    let event = (message.role == ChatRole::User).then(|| acts::event(&text)).flatten();
    Shown { message, text, reactions, pictures, origin, acts, event }
}

pub fn turn(shown: &Shown) -> Turn<'_> {
    let speaker = match shown.message.role {
        ChatRole::Tool => Speaker::Other,
        _ if shown.message.error || shown.message.task.is_some() => Speaker::Other,
        ChatRole::User if shown.event.as_ref().is_some_and(|event| event.acts.is_empty()) => Speaker::Event,
        ChatRole::User => Speaker::User,
        ChatRole::Assistant => Speaker::Agent,
    };
    Turn { speaker, text: &shown.text, pictures: !shown.pictures.is_empty(), reactions: &shown.reactions }
}

fn replace_messages(
    messages: &mut Vec<Shown>,
    start: usize,
    added: Vec<ChatMessage>,
    origin: &Option<crate::viz_media::Origin>,
) {
    let start = start.min(messages.len());
    let replaced = messages.split_off(start);
    messages.extend(added.into_iter().enumerate().map(|(index, message)| {
        let origin = replaced
            .get(index)
            .filter(|old| old.message.role == message.role && message.text.starts_with(&old.message.text))
            .map(|old| old.origin.clone())
            .unwrap_or_else(|| origin.clone());
        shown(message, origin)
    }));
}

fn said(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let bangs = text.len() - text.trim_start_matches('!').len();
    format!("{}{}", &text[..bangs], text[bangs..].trim_start())
}

pub fn taken(sent: &str, message: &str) -> bool {
    let mine = said(sent);
    !mine.is_empty() && said(message).ends_with(&mine)
}

impl Chat {
    pub fn shown(&self) -> &[Shown] {
        if self.agent.is_some() { &self.agent_messages } else { &self.messages }
    }

    pub fn rows(&self) -> usize {
        self.shown().len() + if self.agent.is_some() { 0 } else { self.waiting.len() + self.sent.len() }
    }

    pub fn list(&mut self) -> ListState {
        let count = self.rows();
        self.list.get_or_insert_with(|| ListState::new(count, ListAlignment::Bottom, px(600.0))).clone()
    }

    fn relist(&mut self, first: usize) {
        let count = self.rows();
        let first = if first < self.shown().len() { runs::around(self.shown(), first).start } else { first };
        if let Some(list) = &self.list {
            let old = list.item_count();
            let first = first.min(old).min(count);
            list.splice(first..old, count - first);
        }
    }

    fn place(&mut self) {
        let placed = react::place(&self.shown().iter().map(turn).collect::<Vec<_>>());
        let old = std::mem::replace(&mut self.placed, placed);
        for (row, emoji) in &self.placed.shown {
            if old.shown.get(row) != Some(emoji) {
                self.remeasure(*row);
            }
        }
    }

    pub fn remeasure(&self, row: usize) {
        if let Some(list) = &self.list {
            list.remeasure_items(row..row + 1);
        }
    }

    pub fn remeasure_media(&self) {
        if let Some(list) = &self.list {
            list.remeasure_items(0..list.item_count());
        }
    }

    pub fn apply(&mut self, chat: RemoteChat, origin: Option<crate::viz_media::Origin>) {
        let mut first = usize::MAX;
        if let Some(links) = chat.links {
            self.links.extend(links.into_iter().map(|link| (link.token.clone(), link)));
            first = 0;
        }
        if let Some(changed) = chat.changed {
            self.changed = changed;
        }
        if let Some(subagents) = chat.subagents {
            self.subagents = subagents;
        }
        if let Some(agent) = chat.agent
            && self.agent.as_ref() == Some(&agent.id)
        {
            first = first.min(agent.start.min(self.agent_messages.len()));
            replace_messages(&mut self.agent_messages, agent.start, agent.messages, &origin);
        }
        if let Some(added) = chat.messages {
            let (old, away) = (self.messages.len(), self.away());
            if self.agent.is_none() {
                first = first.min(chat.start.min(self.messages.len()));
            }
            let gone = self.rewound.as_ref().map(|shown| shown.message.clone());
            self.messages.extend(self.rewound.take());
            replace_messages(&mut self.messages, chat.start, added, &origin);
            let messages = &self.messages;
            if away {
                let news = messages.iter().skip(old).filter(|shown| shown.message.role == ChatRole::Assistant);
                self.unseen += news.count();
            }
            self.expanded.retain(|index| *index < messages.len());
            self.unfolded.retain(|index| *index < messages.len());
            for sent in self.sent.extract_if(.., |sent| {
                let after = messages.iter().skip(sent.after);
                let mut users = after.filter(|shown| shown.message.role == ChatRole::User);
                users.any(|shown| taken(&sent.text, &shown.message.text))
            }) {
                self.taken = Some(sent.text);
            }
            if gone.is_some_and(|gone| self.messages.last().is_some_and(|last| last.message == gone)) {
                self.rewound = self.messages.pop();
            }
        }
        if let Some(waiting) = chat.waiting {
            self.sent.retain(|sent| !waiting.iter().any(|text| said(text) == said(&sent.text)));
            self.waiting = waiting;
            if self.agent.is_none() {
                first = first.min(self.messages.len());
            }
        }
        if first != usize::MAX {
            self.relist(first);
            self.place();
        }
    }

    pub fn keep(&self) -> RemoteChat {
        let first = self.messages.len().saturating_sub(KEPT);
        RemoteChat {
            messages: Some(self.messages[first..].iter().map(|shown| shown.message.clone()).collect()),
            links: Some(self.links.values().cloned().collect()),
            changed: Some(self.changed.clone()),
            ..Default::default()
        }
    }

    pub fn away(&self) -> bool {
        self.list.as_ref().is_some_and(|list| list.is_scrolled_to_end() == Some(false))
    }

    pub fn latest(&mut self) {
        self.unseen = 0;
        if let Some(list) = &self.list {
            list.scroll_to_end();
        }
    }

    pub fn toggle(&mut self, index: usize, run: bool) {
        let open = if run { &mut self.unfolded } else { &mut self.expanded };
        if !open.remove(&index) {
            open.insert(index);
        }
        if index < self.shown().len() {
            self.remeasure(runs::around(self.shown(), index).start);
        }
    }

    pub fn show_agent(&mut self, agent: Option<String>) {
        self.agent = agent;
        self.agent_messages.clear();
        self.expanded.clear();
        self.unfolded.clear();
        self.place();
        if let Some(list) = &self.list {
            list.reset(self.rows());
        }
    }

    pub fn send(&mut self, text: &str) {
        self.sent.push(Sent { text: text.to_string(), after: self.messages.len(), at: Instant::now() });
        self.relist(self.messages.len());
        self.latest();
    }

    pub fn unsent(&self, index: usize) -> Option<&str> {
        self.waiting.iter().chain(self.sent.iter().map(|sent| &sent.text)).nth(index).map(String::as_str)
    }

    pub fn untold(&mut self) -> Option<Vec<String>> {
        let prompts = self.sent.iter().filter(|sent| command(&sent.text).is_none());
        let texts: Vec<String> = prompts.map(|sent| sent.text.clone()).collect();
        (self.told != texts).then(|| {
            self.told.clone_from(&texts);
            texts
        })
    }

    pub fn stopped(&mut self, idle: bool, lines: &[String]) -> Option<String> {
        let last = self.messages.last().filter(|shown| shown.message.role == ChatRole::User)?;
        let text = self.taken.as_ref().filter(|text| command(text).is_none() && taken(text, &last.message.text))?;
        let (top, bottom) = strip::input_rows(lines).filter(|_| idle && self.agent.is_none())?;
        let (shown, cut) = prompt::shown(&lines[top + 1..bottom]);
        if !prompt::holds(&shown, text, cut, text.contains(['/', '\\'])) {
            return None;
        }
        self.rewound = self.messages.pop();
        self.relist(self.messages.len());
        self.place();
        self.taken.take()
    }

    pub fn stuck(&mut self, idle: bool) -> Option<String> {
        let stuck = |sent: &Sent| sent.at.elapsed() >= STUCK && command(&sent.text).is_none();
        if !idle || !self.sent.iter().any(stuck) {
            return None;
        }
        let (unsent, kept): (Vec<Sent>, Vec<Sent>) = self.sent.drain(..).partition(stuck);
        self.sent = kept;
        self.relist(self.messages.len());
        Some(unsent.into_iter().map(|sent| sent.text).collect::<Vec<_>>().join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_a_reaction_on_the_message_it_answers() {
        let mut chat = Chat::default();
        let said = |role, text: &str| ChatMessage { role, text: text.into(), ..Default::default() };
        let messages = vec![
            said(ChatRole::User, "Swap beds 1 and 2."),
            said(ChatRole::Assistant, "[react 👌]\nSwapped."),
            said(ChatRole::User, "[react 🎉]"),
        ];
        chat.apply(RemoteChat { messages: Some(messages), ..Default::default() }, None);
        assert_eq!(chat.messages[1].text, "Swapped.");
        assert_eq!(chat.placed.shown, HashMap::from([(0, "👌"), (1, "🎉")]));
        assert_eq!(chat.placed.hidden, HashSet::from([2]));
    }

    fn user(text: &str) -> ChatMessage {
        ChatMessage { role: ChatRole::User, text: text.into(), ..Default::default() }
    }

    #[test]
    fn streamed_message_keeps_its_original_workspace_and_project() {
        let mut chat = Chat::default();
        let original = crate::viz_media::Origin {
            key: [1; 32],
            tab: "tab".into(),
            project: "/old".into(),
            workspace: "Workspace A".into(),
        };
        let moved =
            crate::viz_media::Origin { project: "/new".into(), workspace: "Workspace B".into(), ..original.clone() };
        let partial = ChatMessage { text: "Report\n```viz\nimage\nchart.png".into(), ..Default::default() };
        chat.apply(RemoteChat { messages: Some(vec![partial.clone()]), ..Default::default() }, Some(original));
        chat.apply(
            RemoteChat {
                messages: Some(vec![ChatMessage { text: format!("{}\n```", partial.text), ..partial }]),
                ..Default::default()
            },
            Some(moved),
        );
        let origin = chat.messages[0].origin.as_ref().unwrap();
        assert_eq!((&origin.project[..], &origin.workspace[..]), ("/old", "Workspace A"));
    }

    #[test]
    fn streamed_visualization_history_preserves_original_messages() {
        let partial = "Report\n```viz\nimage\nchart.png";
        let complete = format!("{partial}\n```\n\n```viz\nvideo\nclip.mp4\n```\nFinished");
        let mut chat = Chat::default();
        for text in [partial, &complete] {
            let update = RemoteChat {
                start: 1,
                messages: Some(vec![ChatMessage {
                    text: text.into(),
                    role: ChatRole::Assistant,
                    ..Default::default()
                }]),
                ..Default::default()
            };
            if chat.messages.is_empty() {
                chat.apply(RemoteChat { messages: Some(vec![user("Show the report")]), ..Default::default() }, None);
            }
            let wire = serde_json::to_string(&update).unwrap();
            chat.apply(serde_json::from_str(&wire).unwrap(), None);
            assert_eq!(chat.messages[0].message.text, "Show the report");
            assert_eq!(chat.messages[1].message.text, text);
        }
    }

    #[test]
    fn delivers_by_index_and_words() {
        let mut chat = Chat::default();
        chat.apply(RemoteChat { messages: Some(vec![user("fix it")]), ..Default::default() }, None);
        chat.send("fix   it");
        chat.send("! ls");
        chat.apply(RemoteChat { start: 1, messages: Some(vec![user("fix it")]), ..Default::default() }, None);
        assert_eq!(chat.sent.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>(), vec!["! ls"]);
        chat.apply(RemoteChat { start: 2, messages: Some(vec![user("!ls")]), ..Default::default() }, None);
        assert!(chat.sent.is_empty());
        assert!(!taken("", "anything"));
    }

    #[test]
    fn takes_back_a_message_the_agent_put_into_its_input() {
        let said = |role, text: &str| ChatMessage { role, text: text.into(), at: Some(7), ..Default::default() };
        let rule = "─".repeat(40);
        let screen = |text: &str| [rule.clone(), format!("❯ {text}"), rule.clone()];
        let (plan, answer) = (user("Plan the beds"), said(ChatRole::Assistant, "Planned."));
        let stopped = said(ChatRole::User, "Water the trees");
        let update = |start, messages: &[&ChatMessage]| RemoteChat {
            start,
            messages: Some(messages.iter().map(|message| (*message).clone()).collect()),
            ..Default::default()
        };
        let mut chat = Chat::default();
        chat.apply(update(0, &[&plan, &answer]), None);
        chat.send("Water the trees");
        chat.apply(update(2, &[&stopped]), None);
        assert_eq!(chat.stopped(true, &screen("")), None);
        assert_eq!(chat.stopped(true, &screen("Water the trees and wait")), None);
        assert_eq!(chat.stopped(false, &screen("Water the trees")), None);
        assert_eq!(chat.stopped(true, &screen("Water the trees")).as_deref(), Some("Water the trees"));
        assert_eq!((chat.rows(), chat.stopped(true, &screen("Water the trees"))), (2, None));
        chat.apply(update(0, &[&plan, &answer, &stopped]), None);
        assert_eq!(chat.rows(), 2);
        chat.apply(update(2, &[&said(ChatRole::User, "Water the young trees")]), None);
        assert_eq!((chat.rows(), chat.messages[2].text.as_str()), (3, "Water the young trees"));
        chat.apply(update(0, &[&plan, &answer, &stopped]), None);
        assert_eq!(chat.rows(), 3);
        chat.apply(update(0, &[&stopped]), None);
        assert_eq!(chat.stopped(true, &screen("Water the trees")), None);
    }

    #[test]
    fn keeps_what_did_not_change() {
        let mut chat = Chat::default();
        let link = ChatLink { token: "a.rs".into(), path: Some("/p/a.rs".into()), ..Default::default() };
        chat.apply(
            RemoteChat {
                messages: Some(vec![user("a"), user("b")]),
                links: Some(vec![link]),
                changed: Some(vec!["a.rs".into()]),
                ..Default::default()
            },
            None,
        );
        chat.apply(RemoteChat { start: 1, messages: Some(vec![user("c")]), ..Default::default() }, None);
        let texts: Vec<&str> = chat.messages.iter().map(|shown| shown.message.text.as_str()).collect();
        assert_eq!(texts, vec!["a", "c"]);
        assert!(chat.links.contains_key("a.rs") && chat.changed == vec!["a.rs".to_string()]);
    }

    #[test]
    fn shows_a_subagent_in_place_of_the_chat() {
        let mut chat = Chat::default();
        chat.apply(RemoteChat { messages: Some(vec![user("a")]), ..Default::default() }, None);
        chat.send("b");
        assert_eq!(chat.rows(), 2);
        chat.show_agent(Some("x".into()));
        let agent = nucli_core::uplink::protocol::AgentChat { id: "x".into(), start: 0, messages: vec![user("c")] };
        chat.apply(RemoteChat { agent: Some(agent), ..Default::default() }, None);
        assert_eq!((chat.rows(), chat.shown()[0].message.text.as_str()), (1, "c"));
        chat.show_agent(None);
        assert_eq!(chat.rows(), 2);
    }
}
