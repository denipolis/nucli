use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::Context;
use nucli_core::notice::Event;

use crate::messages::{Message, marker};
use crate::session::{Activity, Kind, Session};
use crate::store::Store;

pub const MESSAGE: &str = "[nucli] Nucli restarted in the middle of your turn, which also stopped the commands it was running. Continue where you stopped.";
const RETRY: Duration = Duration::from_secs(30);
const QUIET: Duration = Duration::from_millis(1500);
const TRIES: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    pub at: u64,
    tries: u8,
    sent: Option<Instant>,
    held: bool,
}

impl Cut {
    pub fn new(at: u64) -> Self {
        Cut { at, tries: 0, sent: None, held: false }
    }

    fn unfinished(&self, turn: Option<bool>, messages: &[Message], started: SystemTime) -> bool {
        let stopped = |message: &Message| marker(&message.text);
        let newer = |message: &Message| message.at.is_some_and(|at| at > started);
        if messages.iter().any(|message| newer(message) && !stopped(message)) {
            return false;
        }
        let cut = UNIX_EPOCH + Duration::from_millis(self.at);
        match messages.last().filter(|last| stopped(last)) {
            Some(last) => last.at.is_some_and(|at| (cut..=started).contains(&at)),
            None => turn == Some(true),
        }
    }

    fn step(&self, now: Instant, ready: bool, question: bool) -> Step {
        let waits = self.sent.is_some_and(|sent| now.duration_since(sent) < RETRY);
        match () {
            _ if waits => Step::Wait,
            _ if self.tries >= TRIES => Step::Drop,
            _ if question && !self.held => Step::Hold,
            _ if question || !ready => Step::Wait,
            _ => Step::Send,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Wait,
    Drop,
    Hold,
    Send,
}

impl Session {
    pub fn cut_at(&self) -> Option<u64> {
        let working = self.kind == Kind::Agent
            && self.is_agent_at_work()
            && self.limited_until().is_none()
            && self.asked(&self.terminal.screen_lines()).is_none();
        self.cut.map(|cut| cut.at).or_else(|| working.then(crate::terminal::now_ms))
    }

    fn go_on(&mut self, cx: &mut Context<Self>) -> (Step, bool) {
        let Some((cut, info)) = self.cut.zip(self.agent_info.as_ref()) else { return (Step::Wait, false) };
        if self.running_agent.is_none() || !self.knows_transcript() {
            return (Step::Wait, false);
        }
        if !cut.unfinished(info.turn, &self.chat.messages, self.started) {
            self.cut = None;
            return (Step::Drop, false);
        }
        let typing = self.typed.is_some_and(|typed| typed.elapsed() < Duration::from_secs(4));
        let settled = self.output_age().is_some_and(|age| age >= QUIET);
        let question =
            settled && (self.activity == Activity::Waiting || self.asked(&self.terminal.screen_lines()).is_some());
        let ready = self.activity == Activity::Idle
            && self.takes_prompt()
            && !typing
            && self.pending.is_none()
            && !self.chat.holds()
            && self.limited_until().is_none();
        let now = Instant::now();
        let step = cut.step(now, ready, question);
        match step {
            Step::Send => {
                if cut.tries > 0 {
                    self.terminal.write(&[5, 21]);
                }
                self.type_message(MESSAGE, cx);
                self.cut = Some(Cut { tries: cut.tries + 1, sent: Some(now), held: false, ..cut });
            }
            Step::Hold => self.cut = Some(Cut { held: true, ..cut }),
            Step::Drop => self.cut = None,
            Step::Wait => {}
        }
        (step, cut.tries == 0)
    }
}

impl Store {
    pub fn go_on(&mut self, cx: &mut Context<Self>) {
        let cut: Vec<_> = self.sessions.values().filter(|session| session.read(cx).cut.is_some()).cloned().collect();
        for entity in cut {
            let id = entity.read(cx).id.clone();
            let workspace = self.workspace_of(&id).map(|workspace| workspace.id.as_str()).unwrap_or_default();
            if !crate::settings::of(cx, workspace).continue_after_restart {
                entity.update(cx, |session, _| session.cut = None);
                continue;
            }
            match entity.update(cx, |session, cx| session.go_on(cx)) {
                (Step::Send, true) => self.report(&id, "a restart cut its turn, Nucli told it to continue", cx),
                (Step::Hold, _) => {
                    self.report(
                        &id,
                        "a restart cut its turn, but it shows a question: once it is answered, Nucli tells it to continue",
                        cx,
                    );
                    let text = "Nucli restarted, answer its question to continue".into();
                    self.mark_attention(&id, Some(Event::Waiting), text, cx);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Role;

    fn message(role: Role, seconds: u64, text: &str) -> Message {
        Message { at: Some(UNIX_EPOCH + Duration::from_secs(seconds)), ..Message::new(role, text) }
    }

    #[test]
    fn continues_only_a_turn_the_restart_cut() {
        let cut = Cut::new(100000);
        let started = UNIX_EPOCH + Duration::from_secs(110);
        let asked = message(Role::User, 50, "Water the beds");
        let stop = |seconds| message(Role::Assistant, seconds, "[Request interrupted by user]");
        let unfinished =
            |turn, more: Vec<Message>| cut.unfinished(turn, &[vec![asked.clone()], more].concat(), started);
        assert!(unfinished(Some(true), vec![]));
        assert!(!unfinished(Some(false), vec![message(Role::Assistant, 99, "Done.")]));
        assert!(!unfinished(None, vec![]));
        assert!(!unfinished(Some(false), vec![stop(99)]));
        assert!(unfinished(Some(false), vec![stop(101)]));
        assert!(!unfinished(Some(true), vec![stop(111)]));
        assert!(!unfinished(Some(true), vec![message(Role::Tool, 111, "rake")]));
        assert!(!unfinished(Some(true), vec![message(Role::User, 112, MESSAGE)]));
        assert!(!unfinished(Some(false), vec![message(Role::User, 112, MESSAGE), stop(113)]));
    }

    #[test]
    fn sends_once_and_waits_for_a_question() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let cut = Cut::new(1);
        assert_eq!(cut.step(start, false, false), Step::Wait);
        assert_eq!(cut.step(start, true, false), Step::Send);
        assert_eq!(cut.step(start, false, true), Step::Hold);
        let held = Cut { held: true, ..cut };
        assert_eq!(held.step(start, false, true), Step::Wait);
        assert_eq!(held.step(start, true, false), Step::Send);
        let sent = |tries| Cut { tries, sent: Some(start), ..cut };
        assert_eq!(sent(1).step(after(29), true, false), Step::Wait);
        assert_eq!(sent(1).step(after(30), false, false), Step::Wait);
        assert_eq!(sent(1).step(after(30), true, false), Step::Send);
        assert_eq!(sent(3).step(after(30), true, false), Step::Drop);
    }
}
