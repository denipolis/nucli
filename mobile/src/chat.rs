use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use gpui::{Image, ImageFormat, ListAlignment, ListState, px};
use nucli_core::acts::{self, Act, Event};
use nucli_core::prompt;
use nucli_core::react::{self, Kept, Placed, Reaction, Speaker, Turn};
use nucli_core::strip;
use nucli_core::uplink::history;
use nucli_core::uplink::protocol::{ChatLink, ChatMessage, ChatPicture, ChatRole, Held, RemoteChat, RemoteSubagent};

use crate::bubbles::command;
use crate::runs;

const STUCK: Duration = Duration::from_secs(6);
const KEPT: usize = 200;
const OLDER: usize = 100;
const NEAR: usize = 30;

pub struct Shown {
    pub message: ChatMessage,
    pub text: String,
    pub reactions: Vec<Reaction>,
    pub origin: Option<crate::viz_media::Origin>,
    pub pictures: Vec<(Arc<Image>, u32, u32)>,
    pub acts: Vec<Act>,
    pub event: Option<Event>,
}

impl Shown {
    fn blank() -> Shown {
        shown(ChatMessage { role: ChatRole::Tool, missing: true, ..Default::default() }, None)
    }

    fn holds(&self, token: &str) -> bool {
        let call = self.message.call.iter().flat_map(|call| [&call.detail, &call.input, &call.output]);
        std::iter::once(&self.text).chain(call).any(|text| text.contains(token))
    }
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
    pub reactions: react::Buffer,
    pub expanded: HashSet<usize>,
    pub unfolded: HashSet<usize>,
    pub unseen: usize,
    pub word: Option<(Option<u64>, String)>,
    pub mode: Option<String>,
    pub media: HashMap<String, crate::viz_media::MediaState>,
    pub synced: bool,
    list: Option<ListState>,
    listed: Listed,
    asked: Option<usize>,
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Listed {
    low: usize,
    len: usize,
    count: usize,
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
    Turn {
        speaker,
        text: &shown.text,
        pictures: !shown.pictures.is_empty(),
        reactions: &shown.reactions,
        at: shown.message.at,
    }
}

fn replace_messages(
    messages: &mut Vec<Shown>,
    start: usize,
    added: Vec<ChatMessage>,
    total: Option<usize>,
    kept: Option<usize>,
    origin: &Option<crate::viz_media::Origin>,
) -> Range<usize> {
    let known = messages.get(start..).unwrap_or_default();
    let added = added.into_iter().enumerate().map(|(index, message)| {
        let origin = known
            .get(index)
            .filter(|old| !old.message.missing && old.message.role == message.role)
            .filter(|old| message.text.starts_with(&old.message.text))
            .map(|old| old.origin.clone())
            .unwrap_or_else(|| origin.clone());
        shown(message, origin)
    });
    let added = added.collect();
    history::lay(messages, start, added, total, kept, Shown::blank)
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

    pub fn low(&self) -> usize {
        self.shown().iter().position(|shown| !shown.message.missing).unwrap_or(self.shown().len())
    }

    fn rows(&self) -> Listed {
        let unsent = if self.agent.is_some() { 0 } else { self.waiting.len() + self.sent.len() };
        let (low, len) = (self.low(), self.shown().len());
        Listed { low, len, count: len - low + unsent }
    }

    pub fn list(&mut self) -> ListState {
        if let Some(list) = &self.list {
            return list.clone();
        }
        self.listed = self.rows();
        self.list.insert(ListState::new(self.listed.count, ListAlignment::Bottom, px(600.0))).clone()
    }

    pub fn first_row(&self) -> usize {
        self.listed.low
    }

    pub fn older(&mut self) -> Option<usize> {
        let list = self.list.as_ref().filter(|_| self.synced && self.agent.is_none())?;
        let low = self.listed.low;
        let drawn = list.viewport_bounds().size.height > px(0.0);
        let near = drawn && (list.logical_scroll_top().item_ix < NEAR || list.max_offset_for_scrollbar().y <= px(0.0));
        if low == 0 || !near || self.asked.is_some_and(|asked| asked < low) {
            return None;
        }
        self.asked = Some(low.saturating_sub(OLDER));
        self.asked
    }

    pub fn held(&self) -> Vec<Held> {
        history::held(&self.messages.iter().map(|shown| shown.message.mark).collect::<Vec<_>>())
    }

    pub fn rest(&mut self) {
        self.sent.clear();
        self.waiting.clear();
        self.told.clear();
        self.taken = None;
        self.rewound = None;
        self.unsynced();
        self.relist(None);
    }

    pub fn unsynced(&mut self) {
        self.synced = false;
        self.asked = None;
    }

    pub fn sync(&mut self) {
        if !std::mem::replace(&mut self.synced, true) {
            self.sent.iter_mut().for_each(|sent| sent.at = Instant::now());
        }
    }

    fn relist(&mut self, changed: Option<Range<usize>>) {
        let now = self.rows();
        let was = std::mem::replace(&mut self.listed, now);
        let Some(list) = &self.list else { return };
        let (top, bottom) = (now.low.max(was.low), now.len.min(was.len));
        if top >= bottom {
            return list.splice(0..was.count, now.count);
        }
        list.splice(bottom - was.low..was.count, now.count - (bottom - now.low));
        list.splice(0..top - was.low, top - now.low);
        if now.low < was.low {
            list.remeasure_items(top - now.low..top - now.low + 1);
        }
        if let Some(changed) = changed.filter(|changed| !changed.is_empty()) {
            let start = runs::around(self.shown(), changed.start).start.max(top);
            let end = runs::around(self.shown(), changed.end - 1).end.max(changed.end).min(bottom);
            if start < end {
                list.remeasure_items(start - now.low..end - now.low);
            }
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
        if self.agent.is_none() {
            let turns: Vec<_> = self.messages.iter().map(turn).collect();
            let changed = self.reactions.follow(&turns, &self.placed);
            changed.into_iter().for_each(|row| self.remeasure(row));
        }
    }

    pub fn waits(&self, row: usize) -> Option<&'static str> {
        self.reactions.seat(row).filter(|_| self.agent.is_none()).map(|seat| seat.emoji)
    }

    pub fn choose(&self, row: usize, emoji: &'static str) -> Option<(Kept, bool)> {
        self.reactions.choose(row, emoji, &self.messages.iter().map(turn).collect::<Vec<_>>(), &self.placed)
    }

    pub fn change_reaction(&mut self, kept: Kept, on: bool) -> Option<Kept> {
        let before = self.reactions.about(&kept);
        let turns: Vec<_> = self.messages.iter().map(turn).collect();
        let changed = self.reactions.change(kept, on, &turns);
        changed.into_iter().for_each(|row| self.remeasure(row));
        before
    }

    pub fn leaving(&self, working: bool) -> Vec<(Kept, Reaction)> {
        let lost = !working && self.sent.is_empty() && self.waiting.is_empty();
        self.reactions.leaving(&self.messages.iter().map(turn).collect::<Vec<_>>(), working, lost)
    }

    pub fn unsent_reaction(&self, reaction: &Reaction) -> Option<Kept> {
        self.reactions.unsent(reaction, &self.messages.iter().map(turn).collect::<Vec<_>>())
    }

    pub fn remeasure(&self, index: usize) {
        if let (Some(list), Some(row)) = (&self.list, index.checked_sub(self.listed.low)) {
            list.remeasure_items(row..row + 1);
        }
    }

    pub fn remeasure_media(&self) {
        if let Some(list) = &self.list {
            list.remeasure_items(0..list.item_count());
        }
    }

    pub fn apply(&mut self, chat: RemoteChat, origin: Option<crate::viz_media::Origin>) {
        let mut changed_rows: Option<Range<usize>> = None;
        let mut relist = false;
        if let Some(links) = chat.links {
            let new: Vec<ChatLink> =
                links.into_iter().filter(|link| self.links.get(&link.token) != Some(link)).collect();
            for (index, shown) in self.shown().iter().enumerate() {
                if !shown.message.missing && new.iter().any(|link| shown.holds(&link.token)) {
                    self.remeasure(runs::around(self.shown(), index).start);
                }
            }
            self.links.extend(new.into_iter().map(|link| (link.token.clone(), link)));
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
            relist = true;
            let messages = &mut self.agent_messages;
            changed_rows = Some(replace_messages(messages, agent.start, agent.messages, agent.total, None, &origin));
        }
        if chat.messages.is_some() || chat.kept.is_some() {
            let (old, away) = (self.messages.len(), self.away());
            let gone = self.rewound.as_ref().map(|shown| shown.message.clone());
            self.messages.extend(self.rewound.take());
            self.asked.take_if(|_| chat.total.is_some_and(|total| total < old));
            let added = chat.messages.unwrap_or_default();
            let laid = replace_messages(&mut self.messages, chat.start, added, chat.total, chat.kept, &origin);
            if self.agent.is_none() {
                relist = true;
                changed_rows = Some(laid);
            }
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
            relist = true;
        }
        if let Some(reactions) = chat.reactions {
            let turns: Vec<_> = self.messages.iter().map(turn).collect();
            let changed = self.reactions.set(reactions.into_iter().filter_map(Kept::checked).collect(), &turns);
            changed.into_iter().for_each(|row| self.remeasure(row));
        }
        if relist {
            self.relist(changed_rows);
            self.place();
        }
    }

    pub fn keep(&self) -> RemoteChat {
        let loaded = self.messages.iter().position(|shown| !shown.message.missing).unwrap_or(self.messages.len());
        let first = self.messages.len().saturating_sub(KEPT).max(loaded);
        let bare = |shown: &Shown| {
            let picture = |(image, width, height): &(Arc<Image>, u32, u32)| ChatPicture {
                format: image.format.mime_type().to_string(),
                width: *width,
                height: *height,
                ..Default::default()
            };
            let images: Vec<ChatPicture> = shown.pictures.iter().map(picture).collect();
            let mark = if images.is_empty() { shown.message.mark } else { 0 };
            ChatMessage { images, mark, ..shown.message.clone() }
        };
        let messages: Vec<ChatMessage> =
            self.messages[first..].iter().take_while(|shown| !shown.message.missing).map(bare).collect();
        let links =
            self.links.values().filter(|link| self.messages[first..].iter().any(|shown| shown.holds(&link.token)));
        RemoteChat {
            start: first,
            total: Some(first + messages.len()),
            links: Some(links.cloned().collect()),
            messages: Some(messages),
            changed: Some(self.changed.clone()),
            reactions: Some(self.reactions.kept().to_vec()),
            ..Default::default()
        }
    }

    pub fn away(&self) -> bool {
        self.list.as_ref().is_some_and(|list| list.logical_scroll_top().item_ix < list.item_count())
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
        self.asked = None;
        self.listed = self.rows();
        if let Some(list) = &self.list {
            list.reset(self.listed.count);
        }
    }

    pub fn send(&mut self, text: &str) {
        self.sent.push(Sent { text: text.to_string(), after: self.messages.len(), at: Instant::now() });
        self.relist(None);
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
        self.relist(None);
        self.place();
        self.taken.take()
    }

    pub fn stuck(&mut self, idle: bool) -> Option<String> {
        let stuck = |sent: &Sent| sent.at.elapsed() >= STUCK && command(&sent.text).is_none();
        if !idle || !self.synced || !self.sent.iter().any(stuck) {
            return None;
        }
        let (unsent, kept): (Vec<Sent>, Vec<Sent>) = self.sent.drain(..).partition(stuck);
        self.sent = kept;
        self.relist(None);
        Some(unsent.into_iter().map(|sent| sent.text).collect::<Vec<_>>().join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reaction_waits_on_the_computer_and_leaves_with_a_message() {
        let said = |at, role, text: &str| ChatMessage { role, text: text.into(), at: Some(at), ..Default::default() };
        let mut chat = Chat::default();
        let asked = said(5, ChatRole::Assistant, "Shall I water bed 1?");
        chat.apply(RemoteChat { messages: Some(vec![asked]), ..Default::default() }, None);
        let (kept, on) = chat.choose(0, "👍").unwrap();
        assert_eq!((chat.change_reaction(kept.clone(), on), chat.waits(0)), (None, Some("👍")));
        let shown = |kept| RemoteChat { reactions: Some(kept), ..Default::default() };
        chat.apply(shown(Vec::new()), None);
        assert_eq!(chat.waits(0), None);
        chat.apply(shown(vec![kept]), None);
        assert_eq!(chat.keep().reactions.unwrap().len(), 1);
        let leaving = chat.leaving(false);
        assert_eq!(leaving[0].1.written(), "[react 👍]");
        chat.change_reaction(leaving[0].0.clone(), true);
        assert_eq!(chat.waits(0), Some("👍"));
        chat.send("[react 👍]\nBed 2 too");
        assert!(chat.leaving(false).is_empty());
        let told = said(6, ChatRole::User, "[react 👍]\nBed 2 too");
        chat.apply(RemoteChat { start: 1, messages: Some(vec![told]), ..Default::default() }, None);
        assert!(chat.reactions.kept().is_empty() && chat.placed.shown.get(&0) == Some(&"👍"));
    }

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
        assert_eq!((chat.rows().count, chat.stopped(true, &screen("Water the trees"))), (2, None));
        chat.apply(update(0, &[&plan, &answer, &stopped]), None);
        assert_eq!(chat.rows().count, 2);
        chat.apply(update(2, &[&said(ChatRole::User, "Water the young trees")]), None);
        assert_eq!((chat.rows().count, chat.messages[2].text.as_str()), (3, "Water the young trees"));
        chat.apply(update(0, &[&plan, &answer, &stopped]), None);
        assert_eq!(chat.rows().count, 3);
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
        assert_eq!(chat.rows().count, 2);
        chat.show_agent(Some("x".into()));
        let agent =
            nucli_core::uplink::protocol::AgentChat { id: "x".into(), messages: vec![user("c")], ..Default::default() };
        chat.apply(RemoteChat { agent: Some(agent), ..Default::default() }, None);
        assert_eq!((chat.rows().count, chat.shown()[0].message.text.as_str()), (1, "c"));
        chat.show_agent(None);
        assert_eq!(chat.rows().count, 2);
    }

    fn part(start: usize, count: usize, total: usize) -> RemoteChat {
        let message = |index| ChatMessage { mark: index as u64 + 1, ..user(&format!("m{index}")) };
        let messages = (start..start + count).map(message).collect();
        RemoteChat { start, total: Some(total), messages: Some(messages), ..Default::default() }
    }

    fn reads(chat: &Chat) -> String {
        let top = chat.list.as_ref().unwrap().logical_scroll_top();
        let index = chat.first_row() + top.item_ix;
        format!("{}+{}", chat.messages[index].text, f32::from(top.offset_in_item))
    }

    #[test]
    fn the_place_stays_while_older_and_newer_messages_arrive() {
        let mut chat = Chat::default();
        chat.apply(part(900, 100, 1000), None);
        let list = chat.list();
        assert_eq!((list.item_count(), chat.first_row(), chat.away()), (100, 900, false));
        chat.apply(part(1000, 1, 1001), None);
        assert_eq!((list.item_count(), chat.away(), chat.unseen), (101, false, 0));
        list.scroll_to(gpui::ListOffset { item_ix: 20, offset_in_item: px(7.0) });
        assert_eq!(reads(&chat), "m920+7");
        chat.apply(part(800, 100, 1001), None);
        assert_eq!((list.item_count(), reads(&chat)), (201, "m920+7".into()));
        chat.apply(part(1001, 2, 1003), None);
        assert_eq!((list.item_count(), reads(&chat), chat.away()), (203, "m920+7".into(), true));
        let link = ChatLink { token: "m9".into(), ..Default::default() };
        chat.apply(RemoteChat { links: Some(vec![link]), ..Default::default() }, None);
        chat.apply(part(920, 1, 1003), None);
        assert_eq!(reads(&chat), "m920+7");
        chat.latest();
        assert!(!chat.away());
    }

    #[test]
    fn a_chat_that_comes_back_drops_only_what_is_gone() {
        let mut chat = Chat::default();
        chat.apply(part(900, 100, 1000), None);
        chat.list();
        assert_eq!(chat.held().iter().map(|held| held.1).sum::<usize>(), 100);
        chat.send("later");
        chat.rest();
        assert!(!chat.synced && chat.sent.is_empty() && chat.list().item_count() == 100);
        chat.apply(RemoteChat { kept: Some(950), ..part(999, 3, 1002) }, None);
        assert_eq!((chat.low(), chat.list().item_count()), (950, 52));
        chat.apply(RemoteChat { kept: Some(6), ..part(5, 1, 6) }, None);
        assert_eq!((chat.low(), chat.list().item_count(), chat.messages[5].text.as_str()), (5, 1, "m5"));
        let mut again = Chat::default();
        again.apply(chat.keep(), None);
        assert_eq!((again.messages.len(), again.low()), (6, 5));
        assert_eq!(again.held(), chat.held());
    }

    #[test]
    fn gives_nothing_back_before_the_chat_is_current() {
        let mut chat = Chat::default();
        chat.send("fix it");
        chat.sent[0].at = Instant::now() - STUCK;
        assert_eq!(chat.stuck(true), None);
        chat.sync();
        assert_eq!(chat.stuck(true), None);
        chat.sent[0].at = Instant::now() - STUCK;
        assert_eq!(chat.stuck(true).as_deref(), Some("fix it"));
    }
}
