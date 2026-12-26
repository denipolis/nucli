use std::time::{Duration, SystemTime};

use gpui::Context;

use crate::messages::{Message, Role, command, marker};
use crate::session::{Activity, Session};
use crate::store::Store;

pub const MESSAGE: &str = "[nucli] An error of the network or the server cut your turn. Continue where you stopped.";
const PAUSES: [u64; 6] = [60, 120, 300, 600, 1200, 2400];
const LONGEST: usize = 240;
const LONG_TURN: Duration = Duration::from_secs(600);
pub const REPORT: &str = "an error cut its turn before the end";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    pub passes: bool,
    pub at: Option<SystemTime>,
}

pub fn failed(messages: &[Message]) -> Option<Failure> {
    let last = messages.iter().rev().find(|message| match message.role {
        Role::User => marker(&message.text) || !(message.text.starts_with('[') || command(&message.text).is_some()),
        Role::Assistant | Role::Tool => message.task.is_none(),
    })?;
    let cut = last.role == Role::Assistant && last.error && last.resets.is_none();
    cut.then(|| Failure { text: line(&last.text), passes: last.passes, at: last.at })
}

pub fn line(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean: String = words.chars().filter(|letter| !letter.is_control()).collect();
    match clean.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", clean[..end].trim_end()),
        None => clean,
    }
}

pub fn is_outage(text: &str) -> bool {
    let status = text.split(|letter: char| !letter.is_ascii_digit()).next().and_then(|code| code.parse::<u16>().ok());
    status.is_some_and(|code| (500..600).contains(&code))
        || ["Connection error", "Request timed out", "terminated", "stream disconnected"]
            .iter()
            .any(|start| text.starts_with(start))
}

fn next(tries: usize, at: SystemTime) -> Option<SystemTime> {
    PAUSES.get(tries).map(|pause| at + Duration::from_secs(*pause))
}

impl Session {
    pub fn failed(&self) -> Option<&Failure> {
        self.failure.as_ref().filter(|_| self.is_running() && self.activity == Activity::Idle)
    }

    pub fn failure_words(&self) -> Option<String> {
        self.failed().map(|failure| format!("failed: {}", failure.text))
    }

    pub fn failure_line(&self, continues: bool) -> Option<String> {
        self.failed()?;
        let next = self.next_nudge().filter(|next| continues && *next > SystemTime::now());
        Some(next.map_or("failed".into(), |next| format!("failed, continues at {}", crate::limit::until(next))))
    }

    pub fn trouble(&self) -> Option<&Failure> {
        self.failed().or(self.failure.as_ref().filter(|_| self.nudges > 0 && self.is_running()))
    }

    pub fn is_nudged(&self) -> bool {
        (1..PAUSES.len()).contains(&self.nudges) && self.failure.as_ref().is_some_and(|failure| failure.passes)
    }

    pub fn failure_report(&self, continues: bool) -> Option<String> {
        let failure = self.failed()?;
        let next = match self.nudges {
            0 if continues && self.next_nudge().is_some() => {
                let pause = nucli_core::chips::duration(PAUSES[0]);
                format!(". Nucli tells it to continue in {pause}, and again after longer pauses")
            }
            0 => String::new(),
            tries => format!(". Nucli told it to continue {tries} times and stops trying"),
        };
        Some(format!("{REPORT}: {}{next}", failure.text.trim_end_matches('.')))
    }

    pub(crate) fn settle_nudges(&mut self, ended: bool) {
        let recovered = self.failure.is_none() || ended && self.worked >= LONG_TURN;
        if self.activity == Activity::Idle && recovered {
            self.nudges = 0;
        }
    }

    pub(crate) fn just_failed(&self, before: Option<&Failure>) -> bool {
        self.failed().is_some_and(|failure| before != Some(failure) && failure.at.is_some_and(|at| at > self.started))
    }

    fn next_nudge(&self) -> Option<SystemTime> {
        let failure = self.failure.as_ref().filter(|failure| failure.passes)?;
        next(self.nudges, failure.at.filter(|at| *at > self.started)?)
    }

    pub(crate) fn takes_message(&self) -> bool {
        let typing = self.typed.is_some_and(|typed| typed.elapsed() < Duration::from_secs(4));
        self.activity == Activity::Idle
            && self.takes_prompt()
            && !typing
            && self.pending.is_none()
            && !self.chat.holds()
            && self.limited_until().is_none()
    }

    fn nudge(&mut self, cx: &mut Context<Self>) {
        if self.next_nudge().is_none_or(|next| next > SystemTime::now()) || !self.takes_message() {
            return;
        }
        if self.nudges > 0 {
            self.terminal.write(&[5, 21]);
        }
        self.type_message(MESSAGE, cx);
        self.nudges += 1;
    }
}

impl Store {
    pub(crate) fn continues(&self, id: &str, cx: &gpui::App) -> bool {
        let workspace = self.workspace_of(id).map(|workspace| workspace.id.as_str()).unwrap_or_default();
        crate::settings::of(cx, workspace).continue_after_restart
    }

    pub fn nudge_failed(&mut self, cx: &mut Context<Self>) {
        let cut = |session: &Session| session.failed().is_some() && session.remote.is_none() && !session.idea_fork;
        let cut: Vec<_> = self.sessions.values().filter(|session| cut(session.read(cx))).cloned().collect();
        for entity in cut {
            if self.continues(&entity.read(cx).id, cx) {
                entity.update(cx, |session, cx| session.nudge(cx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(text: &str) -> Message {
        Message { error: true, passes: true, ..Message::new(Role::Assistant, text) }
    }

    fn say(role: Role, text: &str) -> Message {
        Message::new(role, text)
    }

    #[test]
    fn a_turn_failed_when_it_ends_with_an_error_of_the_agent() {
        let ends = |more: Vec<Message>| {
            let start = vec![say(Role::User, "water the beds"), say(Role::Tool, "rake"), error("529\n Overloaded")];
            failed(&[start, more].concat()).map(|failure| failure.text)
        };
        let found = Some("529 Overloaded".to_string());
        assert_eq!(ends(vec![]), found);
        assert_eq!(ends(vec![say(Role::User, "[nucli] tab ab (Pump): Claude finished.")]), found);
        assert_eq!(ends(vec![say(Role::User, MESSAGE)]), found);
        assert_eq!(ends(vec![say(Role::User, "/model small"), say(Role::User, "!ls")]), found);
        assert_eq!(ends(vec![say(Role::User, "go on")]), None);
        assert_eq!(ends(vec![say(Role::User, MESSAGE), say(Role::Assistant, "Watered.")]), None);
        assert_eq!(ends(vec![say(Role::User, MESSAGE), say(Role::Tool, "rake")]), None);
        assert_eq!(ends(vec![say(Role::User, "[Request interrupted by user]")]), None);
        assert_eq!(ends(vec![say(Role::Assistant, "[Request interrupted by user]")]), None);
    }

    #[test]
    fn quoted_errors_tool_errors_and_limits_are_no_failed_turn() {
        let quoted = say(Role::Assistant, "The log says: API Error: 529 Overloaded");
        assert_eq!(failed(&[say(Role::User, "read the log"), quoted]), None);
        let tool = Message {
            call: Some(crate::messages::Call { failed: true, output: "API Error: 500".into(), ..Default::default() }),
            ..say(Role::Tool, "Bash curl")
        };
        assert_eq!(failed(&[say(Role::User, "call it"), tool]), None);
        assert_eq!(failed(&[Message { error: true, ..say(Role::User, "!false") }]), None);
        assert_eq!(failed(&[Message { resets: Some(SystemTime::now()), ..error("limit") }]), None);
        assert_eq!(failed(&[]), None);
    }

    #[test]
    fn only_errors_that_pass_by_themselves_are_outages() {
        for text in ["529: {\"type\":\"overloaded_error\"}", "500 Internal", "Connection error.: other side closed"] {
            assert!(is_outage(text), "{text}");
        }
        for text in ["401: bad key", "400: 500 tokens too many", "429: slow down", "The model does not exist", ""] {
            assert!(!is_outage(text), "{text}");
        }
    }

    #[test]
    fn pauses_grow_and_end() {
        let at = SystemTime::now();
        let waits: Vec<u64> =
            (0..9).map_while(|tries| next(tries, at)).map(|next| next.duration_since(at).unwrap().as_secs()).collect();
        assert_eq!(waits, [60, 120, 300, 600, 1200, 2400]);
    }

    #[test]
    fn shows_an_error_as_one_short_line() {
        assert_eq!(line("400\n\n bad\x1b[0m  request"), "400 bad[0m request");
        assert_eq!(line(&"a".repeat(900)).chars().count(), LONGEST + 1);
    }
}
