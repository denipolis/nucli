use std::time::Duration;

use gpui::Context;

use super::{Chat, Sent, words};
use crate::messages::{Command, command, unnoted};
use crate::persist::Waiting;
use crate::session::{Activity, Session};
use crate::uplink::wire::Key;

const UNREAD: Duration = Duration::from_secs(30);

impl Sent {
    fn held(waiting: Waiting) -> Self {
        Sent { at: waiting.at, images: waiting.images, held: true, ..Sent::new(&waiting.text) }
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    pub(super) fn is_command(&self) -> bool {
        command(&self.text).is_some()
    }

    pub(super) fn is_slash(&self) -> bool {
        command(&self.text) == Some(Command::Slash)
    }
}

impl Chat {
    pub fn holds(&self) -> bool {
        self.outgoing.iter().any(|sent| sent.held)
    }

    pub fn waiting(&self, busy: bool) -> Vec<Waiting> {
        let noted = self.noted.iter().map(|(_, sent)| sent);
        let mut waiting: Vec<&Sent> = self.outgoing.iter().chain(noted).collect();
        waiting.retain(|sent| busy || sent.held || !sent.is_command());
        waiting.sort_by_key(|sent| sent.at);
        waiting
            .into_iter()
            .map(|sent| Waiting { text: sent.text.clone(), at: sent.at, images: sent.images.clone() })
            .collect()
    }

    pub fn hold(&mut self, waiting: Vec<Waiting>) {
        if !waiting.is_empty() {
            self.outgoing.splice(0..0, waiting.into_iter().map(Sent::held));
            self.relist(self.rows.len());
        }
    }

    pub fn note(&mut self, text: &str) {
        self.noted.push((None, Sent::new(text)));
    }

    pub fn note_all(&mut self, by: Key, texts: Vec<String>) {
        let (mut known, others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.noted).into_iter().partition(|(from, _)| *from == Some(by));
        self.noted = others;
        for text in texts {
            let at = known.iter().position(|(_, sent)| sent.text == text);
            self.noted.push(at.map_or_else(|| (Some(by), Sent::new(&text)), |at| known.remove(at)));
        }
    }

    pub fn held_texts(&self) -> Vec<String> {
        self.outgoing.iter().filter(|sent| sent.held && !sent.uploading).map(|sent| unnoted(&sent.typed())).collect()
    }

    pub fn own_texts(&self) -> Vec<String> {
        self.outgoing.iter().filter(|sent| !sent.held && !sent.is_command()).map(Sent::typed).collect()
    }

    pub fn show_held(&mut self, texts: Vec<String>) {
        let known: Vec<String> = texts.iter().map(|text| words(&unnoted(text))).collect();
        self.outgoing.retain(|sent| sent.uploading || !sent.held && !known.contains(&words(&unnoted(&sent.typed()))));
        let at = crate::terminal::now_ms();
        self.hold(texts.into_iter().map(|text| Waiting { text, at, images: Vec::new() }).collect());
        self.relist(self.rows.len());
    }
}

impl Session {
    pub fn waiting(&self) -> Vec<Waiting> {
        let busy = self.activity != Activity::Idle || self.limited_until().is_some();
        let at = self.started.duration_since(std::time::UNIX_EPOCH).map_or(0, |at| at.as_millis() as u64);
        let first = self.pending.iter().filter(|_| !self.led());
        let first = first.map(|text| Waiting { text: text.clone(), at, images: Vec::new() });
        first.chain(self.chat.waiting(busy)).collect()
    }

    pub fn hold_message(&mut self, text: &str, cx: &mut Context<Self>) {
        self.chat.outgoing.push(Sent { held: true, ..Sent::new(text) });
        self.chat.relist(self.chat.rows.len());
        cx.defer(|cx| crate::store::store(cx).update(cx, |store, cx| store.schedule_save(cx)));
        cx.notify();
    }

    pub(super) fn holds_own(&self) -> bool {
        self.remote.is_none() && self.chat.holds()
    }

    pub(crate) fn knows_transcript(&self) -> bool {
        let absent = || {
            let path = self.agent_info.as_ref().and_then(|info| info.transcript.as_ref());
            self.started.elapsed().is_ok_and(|age| age >= UNREAD) && path.is_none_or(|path| !path.exists())
        };
        self.chat.length.is_some() || absent()
    }

    pub fn release(&mut self, cx: &mut Context<Self>) {
        if !self.holds_own() {
            self.chat.releasing = false;
            return;
        }
        let pause = Duration::from_secs(if self.chat.releasing { 1 } else { 4 });
        let typing = self.typed.is_some_and(|typed| typed.elapsed() < pause);
        if typing
            || !self.is_running()
            || self.pending.is_some()
            || self.asks_cache()
            || self.limited_until().is_some()
            || !self.knows_transcript()
            || self.asked(&self.terminal.screen_lines()).is_some()
        {
            return;
        }
        let ready = match self.activity {
            Activity::Idle => self.takes_prompt(),
            Activity::Working => self.chat.releasing,
            _ => false,
        };
        let Some(at) = self.chat.outgoing.iter().position(|sent| sent.held).filter(|_| ready) else { return };
        let sent = self.chat.outgoing.remove(at);
        if sent.is_command() {
            self.take_back(vec![sent], cx);
        } else {
            self.type_sent(Sent { held: false, at: crate::terminal::now_ms(), ..sent }, cx);
            if let Some(sent) = self.chat.outgoing.pop() {
                self.chat.outgoing.insert(at, sent);
            }
        }
        self.chat.releasing = self.chat.holds();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::{listed, noted, shell_word};
    use super::*;
    use crate::messages::{Message, NOTE, Role};
    use crate::persist::SavedTab;

    fn texts(waiting: &[Waiting]) -> Vec<&str> {
        waiting.iter().map(|waiting| waiting.text.as_str()).collect()
    }

    fn restarted(chat: &Chat) -> Chat {
        let tab = SavedTab { waiting: chat.waiting(true), ..Default::default() };
        let tab: SavedTab = serde_json::from_str(&serde_json::to_string(&tab).unwrap()).unwrap();
        let mut chat = Chat::default();
        chat.hold(tab.waiting);
        chat
    }

    #[test]
    fn the_assignment_of_an_idea_never_shows_and_goes_along_when_the_prompt_is_sent_again() {
        let (own, line) = ("Water the beds\n\nTwice a week", "[nucli] idea beds is assigned to you. Report on it.");
        let task = format!("{own}\n\n{line}");
        let rows: Vec<String> = format!("> {task}").lines().map(String::from).collect();
        let restored = super::super::restored(&rows, &[Message::new(Role::User, own)], Some(&task));
        assert_eq!(restored.as_deref(), Some(task.as_str()));

        let mut chat = Chat { draft: task.clone(), ..Chat::default() };
        assert_eq!(chat.kept_draft().as_deref(), Some(task.as_str()));
        assert_eq!(chat.learn(&task, true), own);
        assert_eq!(chat.assigned.as_deref(), Some(line));
        assert_eq!(chat.kept_draft().as_deref(), Some(task.as_str()));
        chat.draft = own.into();
        assert_eq!(chat.kept_draft().as_deref(), Some(task.as_str()));
    }

    #[test]
    fn the_note_of_a_marked_video_is_typed_but_never_shown() {
        let path = if cfg!(windows) { "C:/tmp/a b/tour-marked.mp4" } else { "/tmp/a b/tour-marked.mp4" };
        let note = format!("{NOTE}0:06.0 long. 1 at 0:01.5.");
        let mut chat = Chat::default();
        chat.notes.insert(path.into(), note.clone());
        let file = shell_word(path.as_ref());
        let text = noted(&format!("Keep it open\n\n{}", listed(std::slice::from_ref(&file), &chat.notes)), &chat.notes);
        assert_eq!(text, format!("Keep it open\n\n{file}\n{note}"));
        assert_eq!(noted(&text, &chat.notes), text);
        chat.outgoing = vec![Sent { held: true, ..Sent::new(&text) }];
        assert_eq!(chat.outgoing[0].typed(), text);
        assert_eq!(chat.held_texts(), [format!("Keep it open\n\n{file}")]);

        let mut chat = restarted(&chat);
        assert_eq!(chat.outgoing[0].typed(), text);
        let line = serde_json::json!({"type": "user", "message": {"role": "user", "content": text}}).to_string();
        let folder = std::env::temp_dir().join("nucli-tests").join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("chat.jsonl"), line + "\n").unwrap();
        let read = crate::messages::read(&folder.join("chat.jsonl"), crate::transcript::Format::Claude);
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(read[0].text, format!("Keep it open\n\n{file}"));
        assert!(chat.outgoing[0].taken_by(&read[0]));

        let sent = chat.outgoing.remove(0);
        assert_eq!(chat.learn(&sent.text, false), format!("Keep it open\n\n{file}"));
        assert_eq!(chat.learn(&sent.text, true), "Keep it open");
        assert_eq!((chat.attachments.as_slice(), &chat.notes[Path::new(path)]), ([path.into()].as_slice(), &note));
    }

    #[test]
    fn a_video_alone_is_a_message_and_no_command() {
        let video = format!("/tmp/nucli-paste/tour-marked.mp4\n{NOTE}0:06.0 long. 1 at 0:01.5.");
        let sent = [video.as_str(), "'/tmp/a b/tour.mp4'", "/compact", "!ls"].map(Sent::new);
        assert_eq!(sent.each_ref().map(Sent::is_command), [false, false, true, true]);
        assert_eq!(sent.each_ref().map(Sent::is_slash), [false, false, true, false]);
        let chat = Chat { outgoing: sent.to_vec(), ..Chat::default() };
        assert_eq!(texts(&chat.waiting(false)), [video.as_str(), "'/tmp/a b/tour.mp4'"]);
    }

    #[test]
    fn a_waiting_prompt_survives_a_restart_and_a_delivered_one_is_not_sent_again() {
        let first = Sent::new("Plant the beans");
        let image = Sent { images: vec!["/tmp/plan.png".into()], ..Sent::new("Water the plan") };
        let mut chat = Chat { outgoing: vec![first, image], ..Chat::default() };
        chat.note("Rake the leaves");
        let mut chat = restarted(&chat);
        assert_eq!(chat.held_texts(), ["Plant the beans", "Water the plan\n\n/tmp/plan.png", "Rake the leaves"]);
        assert!(chat.outgoing.iter().all(|sent| sent.pending_label() == Some("queued")));
        assert!(chat.own_texts().is_empty());

        let delivered =
            Message { at: Some(std::time::SystemTime::now()), ..Message::new(Role::User, "Plant the beans") };
        chat.update(1, vec![delivered.clone()]);
        assert_eq!(chat.held_texts(), ["Water the plan\n\n/tmp/plan.png", "Rake the leaves"]);
        assert_eq!(restarted(&chat).held_texts(), chat.held_texts());

        let old = std::time::SystemTime::now() - Duration::from_secs(600);
        let earlier = Message { at: Some(old), ..Message::new(Role::User, "Rake the leaves") };
        chat.update(2, vec![earlier, delivered]);
        assert!(chat.held_texts().contains(&"Rake the leaves".to_string()));
    }

    #[test]
    fn commands_are_saved_only_while_the_agent_is_busy() {
        let chat = Chat { outgoing: vec![Sent::new("/compact"), Sent::new("Go on")], ..Chat::default() };
        assert_eq!(texts(&chat.waiting(true)), ["/compact", "Go on"]);
        assert_eq!(texts(&chat.waiting(false)), ["Go on"]);
    }

    #[test]
    fn the_host_keeps_what_waits_in_a_remote_chat() {
        let mut host = Chat::default();
        host.note("Rake the leaves");
        host.note_all([1; 32], vec!["Plant the beans".into(), "Go on".into()]);
        host.noted[1].1.at = 7;
        host.note_all([2; 32], vec!["Prune the roses".into()]);
        host.note_all([1; 32], vec!["Plant the beans".into()]);
        let waiting = host.waiting(false);
        assert_eq!(texts(&waiting), ["Plant the beans", "Rake the leaves", "Prune the roses"]);
        assert_eq!(waiting[0].at, 7);
        host.note_all([1; 32], Vec::new());
        assert_eq!(texts(&host.waiting(false)), ["Rake the leaves", "Prune the roses"]);

        let mut viewer = Chat { outgoing: vec![Sent::new("Prune  the roses"), Sent::new("Go on")], ..Chat::default() };
        viewer.show_held(restarted(&host).held_texts());
        assert_eq!(viewer.held_texts(), ["Rake the leaves", "Prune the roses"]);
        assert_eq!(viewer.own_texts(), ["Go on"]);
        viewer.show_held(Vec::new());
        assert_eq!(viewer.outgoing.len(), 1);
    }
}
