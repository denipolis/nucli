use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use gpui::{Image, ImageFormat, ListAlignment, ListState, px};
use nucli_core::uplink::protocol::{ChatLink, ChatMessage, ChatRole, RemoteChat, RemoteSubagent};

const STUCK: Duration = Duration::from_secs(6);

pub struct Shown {
    pub message: ChatMessage,
    pub pictures: Vec<(Arc<Image>, u32, u32)>,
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
    pub expanded: HashSet<usize>,
    list: Option<ListState>,
}

fn shown(mut message: ChatMessage) -> Shown {
    let pictures = std::mem::take(&mut message.images)
        .into_iter()
        .filter_map(|picture| {
            let format = ImageFormat::from_mime_type(&picture.format)?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(picture.data).ok()?;
            Some((Arc::new(Image::from_bytes(format, bytes)), picture.width, picture.height))
        })
        .collect();
    Shown { message, pictures }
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

pub fn clear_input(text: &str) -> Vec<u8> {
    let lines = text.lines().count() + 1;
    std::iter::once(5).chain(std::iter::repeat_n(21, lines * 2 + 2)).collect()
}

impl Chat {
    pub fn shown(&self) -> &[Shown] {
        if self.agent.is_some() { &self.agent_messages } else { &self.messages }
    }

    pub fn rows(&self) -> usize {
        self.shown().len() + if self.agent.is_some() { 0 } else { self.sent.len() }
    }

    pub fn list(&mut self) -> ListState {
        let count = self.rows();
        self.list.get_or_insert_with(|| ListState::new(count, ListAlignment::Bottom, px(600.0))).clone()
    }

    fn relist(&mut self, first: usize) {
        let count = self.rows();
        if let Some(list) = &self.list {
            let old = list.item_count();
            let first = first.min(old).min(count);
            list.splice(first..old, count - first);
        }
    }

    pub fn remeasure(&self, row: usize) {
        if let Some(list) = &self.list {
            list.remeasure_items(row..row + 1);
        }
    }

    pub fn apply(&mut self, chat: RemoteChat) {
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
            self.agent_messages.truncate(agent.start);
            first = first.min(self.agent_messages.len());
            self.agent_messages.extend(agent.messages.into_iter().map(shown));
        }
        if let Some(added) = chat.messages {
            self.messages.truncate(chat.start);
            self.expanded.retain(|index| *index < chat.start);
            if self.agent.is_none() {
                first = first.min(self.messages.len());
            }
            self.messages.extend(added.into_iter().map(shown));
            let messages = &self.messages;
            self.sent.retain(|sent| {
                !messages
                    .iter()
                    .skip(sent.after)
                    .any(|shown| shown.message.role == ChatRole::User && taken(&sent.text, &shown.message.text))
            });
        }
        if first != usize::MAX {
            self.relist(first);
        }
    }

    pub fn show_agent(&mut self, agent: Option<String>) {
        self.agent = agent;
        self.agent_messages.clear();
        self.expanded.clear();
        if let Some(list) = &self.list {
            list.reset(self.rows());
        }
    }

    pub fn send(&mut self, text: &str) {
        self.sent.push(Sent { text: text.to_string(), after: self.messages.len(), at: Instant::now() });
        self.relist(self.messages.len());
        if let Some(list) = &self.list {
            list.scroll_to_end();
        }
    }

    pub fn stuck(&mut self, idle: bool) -> Option<String> {
        let stuck = |sent: &Sent| sent.at.elapsed() >= STUCK && !sent.text.starts_with(['/', '!']);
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

    fn user(text: &str) -> ChatMessage {
        ChatMessage { role: ChatRole::User, text: text.into(), ..Default::default() }
    }

    #[test]
    fn delivers_by_index_and_words() {
        let mut chat = Chat::default();
        chat.apply(RemoteChat { messages: Some(vec![user("fix it")]), ..Default::default() });
        chat.send("fix   it");
        chat.send("! ls");
        chat.apply(RemoteChat { start: 1, messages: Some(vec![user("fix it")]), ..Default::default() });
        assert_eq!(chat.sent.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>(), vec!["! ls"]);
        chat.apply(RemoteChat { start: 2, messages: Some(vec![user("!ls")]), ..Default::default() });
        assert!(chat.sent.is_empty());
        assert!(!taken("", "anything"));
        assert_eq!(clear_input("a\nb"), vec![5, 21, 21, 21, 21, 21, 21, 21, 21]);
    }

    #[test]
    fn keeps_what_did_not_change() {
        let mut chat = Chat::default();
        let link = ChatLink { token: "a.rs".into(), path: Some("/p/a.rs".into()), ..Default::default() };
        chat.apply(RemoteChat {
            messages: Some(vec![user("a"), user("b")]),
            links: Some(vec![link]),
            changed: Some(vec!["a.rs".into()]),
            ..Default::default()
        });
        chat.apply(RemoteChat { start: 1, messages: Some(vec![user("c")]), ..Default::default() });
        let texts: Vec<&str> = chat.messages.iter().map(|shown| shown.message.text.as_str()).collect();
        assert_eq!(texts, vec!["a", "c"]);
        assert!(chat.links.contains_key("a.rs") && chat.changed == vec!["a.rs".to_string()]);
    }

    #[test]
    fn shows_a_subagent_in_place_of_the_chat() {
        let mut chat = Chat::default();
        chat.apply(RemoteChat { messages: Some(vec![user("a")]), ..Default::default() });
        chat.send("b");
        assert_eq!(chat.rows(), 2);
        chat.show_agent(Some("x".into()));
        let agent = nucli_core::uplink::protocol::AgentChat { id: "x".into(), start: 0, messages: vec![user("c")] };
        chat.apply(RemoteChat { agent: Some(agent), ..Default::default() });
        assert_eq!((chat.rows(), chat.shown()[0].message.text.as_str()), (1, "c"));
        chat.show_agent(None);
        assert_eq!(chat.rows(), 2);
    }
}
