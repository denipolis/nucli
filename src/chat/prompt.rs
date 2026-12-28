use std::path::PathBuf;

use alacritty_terminal::term::TermMode;
use gpui::Context;

use nucli_core::prompt::{self, Aside, TAGS, squash};

use super::{Chat, Sent, codex, image_words, untag, whole, without_images};
use crate::messages::{Message, Role};
use crate::session::{Activity, Session};
use crate::terminal::keys;

const LATE: u64 = 10000;

impl Sent {
    pub fn typed_as(images: &[String], text: &str) -> Self {
        let whole = images.iter().map(String::as_str).chain([text]).collect::<Vec<_>>().join("\n\n");
        let found = image_words(&whole);
        let text = without_images(&whole, &found).trim().to_string();
        Self { images: found.into_iter().map(|(_, path)| path).collect::<Vec<PathBuf>>(), ..Self::new(&text) }
    }

    pub(super) fn late(&self) -> bool {
        !self.held && crate::terminal::now_ms().saturating_sub(self.at) >= LATE
    }
}

impl Chat {
    pub fn awaits(&self) -> bool {
        !self.outgoing.is_empty() || self.taken.is_some()
    }

    pub fn stopped(&self) -> bool {
        self.rewound.is_some()
    }

    pub(crate) fn received(&self) -> Vec<Message> {
        self.messages.iter().chain(&self.rewound).cloned().collect()
    }

    fn rewind(&mut self, message: Message) {
        self.rewound = Some(message);
        let messages = (*self.messages).clone();
        self.update(self.length.unwrap_or_default(), messages);
    }
}

impl Session {
    pub(crate) fn holds_enter(&self) -> bool {
        self.is_codex() && codex::starting(&self.terminal.screen_lines())
    }

    pub(crate) fn takes_text(&self) -> bool {
        if self.agent().is_none() || !self.is_running() {
            return true;
        }
        let lines = self.terminal.screen_lines();
        let drawn = || !self.is_codex() || codex::input(&lines).is_some() || self.asked(&lines).is_some();
        self.terminal.mode().contains(TermMode::BRACKETED_PASTE) && drawn()
    }

    pub(crate) fn prompt(&self) -> Option<String> {
        self.shown_prompt().map(|(text, _)| text)
    }

    fn shown_prompt(&self) -> Option<(String, bool)> {
        self.running_agent.as_ref()?;
        let lines = self.terminal.screen_lines();
        if self.asked(&lines).is_some() {
            return None;
        }
        if self.is_codex() {
            return codex::input(&lines).map(|text| (text, false));
        }
        let (top, bottom) = self.input_box(&lines)?;
        lines.get(top + 1..bottom).map(prompt::shown)
    }

    pub(crate) fn stands(&self, typed: &str) -> bool {
        let cut_at_blank = self.is_codex() && typed.contains("\n\n");
        self.shown_prompt().is_some_and(|(shown, cut)| holds(&shown, typed, cut || cut_at_blank))
    }

    pub(super) fn extended(&self, typed: &str) -> bool {
        !self.stands(typed) && self.prompt().is_some_and(|shown| adds(&shown, typed))
    }

    pub(crate) fn erasing(&self, typed: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<u8> {
        prompt::erase(typed, self.terminal.size().cols)
    }

    pub(super) fn clear_prompt(&mut self, sent: &[Sent]) {
        self.terminal.write(&self.erasing(sent.iter().map(Sent::typed)));
    }

    pub(crate) fn keeps_own(&self) -> bool {
        let own = self.chat.own_texts();
        own.iter().any(|typed| self.stands(typed) || self.extended(typed))
    }

    pub(crate) fn draft(&self) -> Option<String> {
        let agent = self.agent().filter(|_| self.running_agent.is_some())?.command;
        prompt::aside(agent)?;
        self.terminal.draft(agent).filter(|_| self.asked(&self.terminal.screen_lines()).is_none())
    }

    pub(crate) fn set_aside(&mut self, typed: &str, cx: &mut Context<Self>) -> Option<String> {
        if self.activity == Activity::Idle && self.chat.shown && self.take_stopped(cx) {
            return None;
        }
        let draft = self.draft()?;
        let aside = prompt::aside(self.agent()?.command).filter(|_| !self.stands(typed));
        match aside {
            Some(Aside::Key(key)) => self.terminal.write(key),
            _ => self.terminal.write(&self.erasing([&draft])),
        }
        aside.filter(|aside| *aside == Aside::Retype).map(|_| draft)
    }

    pub(crate) fn put_back(&mut self, draft: String, typed: &str, cx: &mut Context<Self>) {
        if self.stands(typed) || !self.is_running() {
            self.take_back(vec![Sent::new(&draft)], cx);
        } else {
            self.terminal.write(&keys::paste(&draft, self.terminal.mode()));
        }
    }

    pub fn take_rewound(&mut self, cx: &mut Context<Self>) {
        let settled = self.activity == Activity::Idle
            && self.is_running()
            && !self.typing.busy()
            && self.chat.mirror.is_none()
            && !self.chat.asking
            && !self.chat.tasks.busy();
        let reachable = self.remote.as_ref().is_none_or(|remote| remote.online && remote.control);
        if settled && self.chat.shown && reachable {
            self.take_stopped(cx);
        }
    }

    fn take_stopped(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(last) = self.chat.messages.last().filter(|message| message.role == Role::User).cloned() else {
            return false;
        };
        if last.text.starts_with("[nucli]") {
            return self.remote.is_none() && self.keep_told(last, cx);
        }
        let sent = self.chat.taken.as_ref().filter(|(_, sent)| sent.taken_by(&last));
        let sent = match sent {
            Some((Some(by), _)) if crate::uplink::shows(by, &self.id, cx) => return false,
            Some((_, sent)) => sent.clone(),
            None if self.remote.is_some() => return false,
            None => Sent::new(untag(&whole(last.written(), self.task.as_deref())).trim()),
        };
        if sent.is_command() || !self.stands(&sent.typed()) {
            return false;
        }
        self.clear_prompt(std::slice::from_ref(&sent));
        self.chat.rewind(last);
        self.chat.unsent = Some("stopped unanswered, back in the input");
        self.take_back(vec![sent], cx);
        true
    }

    fn keep_told(&mut self, last: Message, cx: &mut Context<Self>) -> bool {
        let text = last.written();
        let told = squash(&self.told.join("\n")) == squash(&last.text);
        let own = told || [crate::failure::MESSAGE, crate::resume::MESSAGE].contains(&text.as_str());
        if !own || !self.stands(&text) {
            return false;
        }
        self.terminal.write(&self.erasing([&text]));
        let reactions = last.reactions.clone();
        self.chat.rewind(last);
        self.keep_again(&reactions, cx);
        if told {
            self.stopped = std::mem::take(&mut self.told);
            self.inbox.splice(0..0, self.stopped.iter().cloned());
        }
        true
    }

    pub(crate) fn keeps_stopped(&self) -> bool {
        self.chat.stopped() && self.inbox.iter().all(|line| self.stopped.contains(line))
    }
}

fn holds(shown: &str, typed: &str, cut: bool) -> bool {
    prompt::holds(shown, typed, cut, !image_words(typed).is_empty())
}

fn adds(shown: &str, typed: &str) -> bool {
    let (mut plain, mut rest) = (String::new(), shown);
    while let Some(tag) = TAGS.iter().filter_map(|tag| rest.find(tag)).min() {
        plain.push_str(&rest[..tag]);
        rest = rest[tag..].split_once(']').map_or("", |(_, rest)| rest);
    }
    plain.push_str(rest);
    let own = squash(&without_images(typed, &image_words(typed)));
    plain.len() > own.len() && plain.contains(&own) && (!own.is_empty() || plain.len() < shown.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GATE: &str = if cfg!(windows) { "C:/tmp/gate.png" } else { "/tmp/gate.png" };

    #[test]
    fn knows_its_own_text_in_the_prompt_of_the_agent() {
        let shown = |shown: &str, typed: &str| holds(&squash(shown), typed, false);
        assert!(shown("the north\n  gate opens", "the north gate\nopens"));
        assert!(!shown("the north gate opens, says Mira", "the north gate opens"));
        assert!(!shown("the north", "the north gate opens"));
        assert!(!shown("", "the north gate opens"));
        assert!(shown("[Image #1] look at the gate", "look at the gate\n\n/tmp/gate.png"));
        assert!(!shown("[Image #1] look at the fence", "look at the gate\n\n/tmp/gate.png"));
        assert!(!shown("[Pasted text #1 +39 lines]", "the gate"));
        assert!(shown("compare [Image #1] with the plan", "compare with the plan\n\n/tmp/gate.png"));
        let long = (0..40).map(|row| format!("row {row}")).collect::<Vec<_>>().join("\n");
        assert!(shown("[Pasted text #1 +39 lines]", &long));
        assert!(holds(&squash("row 30 row 31 row 32 row 33"), &long, true));
        assert!(!holds(&squash("row 30 row 31 row 99"), &long, true));
    }

    #[test]
    fn sees_text_added_by_hand_to_its_own() {
        let added = |shown: &str, typed: &str| adds(&squash(shown), typed);
        assert!(added("the north gate opens and wait", "the north gate opens"));
        assert!(added("[Image #1] look at the gate and wait", &format!("look at the gate\n\n{GATE}")));
        assert!(added("[Image #1] and wait", GATE));
        assert!(!added("[Image #1]", GATE));
        assert!(!added("the north gate opens", "the north gate opens"));
        assert!(!added("Try something else", "the north gate opens"));
        assert!(!added("Try something else", GATE));
    }

    #[test]
    fn a_message_put_back_before_an_answer_leaves_the_chat_until_it_is_sent_again() {
        let said = |role, text: &str| Message { at: Some(std::time::SystemTime::now()), ..Message::new(role, text) };
        let (asked, answer) = (said(Role::User, "Plan the beds"), said(Role::Assistant, "Planned."));
        let stopped = said(Role::User, "Water the trees");
        let mut chat = Chat { outgoing: vec![Sent::new("Water the trees")], ..Chat::default() };
        chat.update(3, vec![asked.clone(), answer.clone(), stopped.clone()]);
        assert!(chat.outgoing.is_empty() && chat.taken.as_ref().is_some_and(|(_, sent)| sent.taken_by(&stopped)));

        assert!(!chat.stopped());
        chat.rewind(stopped.clone());
        assert_eq!(*chat.messages, [asked.clone(), answer.clone()]);
        assert!(chat.stopped());
        chat.update(4, vec![asked.clone(), answer.clone(), stopped.clone()]);
        assert_eq!(*chat.messages, [asked.clone(), answer.clone()]);
        let again = Message { at: Some(std::time::SystemTime::now()), ..Message::new(Role::User, "Water the trees") };
        chat.update(5, vec![asked.clone(), answer.clone(), again.clone()]);
        assert_eq!(*chat.messages, [asked, answer, again]);
        assert!(!chat.stopped());
    }

    #[test]
    fn a_message_with_a_picture_is_known_by_its_words() {
        let sent = Sent::typed_as(&[], &format!("look at the gate\n\n{GATE}"));
        assert_eq!((sent.text.as_str(), sent.images.as_slice()), ("look at the gate", [GATE.into()].as_slice()));
        assert_eq!(Sent::typed_as(&[GATE.into()], "look at the gate").typed(), sent.typed());
    }
}
