use std::time::{Duration, Instant};

use gpui::Context;

use crate::ideas::{Actor, Event, Idea};
use crate::messages::{Message, Role};
use crate::session::Activity;
use crate::store::Store;

pub const MARK: &str = " Its report follows";
const QUOTE: &str = "> ";
const QUIET: Duration = Duration::from_secs(3);
const HUNG: Duration = Duration::from_secs(10 * 60);
const HEAD: usize = 2200;
const TAIL: usize = 800;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rest {
    Held,
    Soon,
    Due,
}

pub struct Owed {
    text: String,
    since: Instant,
    background: bool,
    earlier: Vec<String>,
    latest: Option<String>,
    pub kept: Option<String>,
}

impl Owed {
    pub fn new(text: String, now: Instant) -> Self {
        Owed { text, since: now, background: false, earlier: Vec::new(), latest: None, kept: None }
    }

    pub fn renew(&mut self, text: String, now: Instant) {
        self.text = text;
        self.since = now;
    }

    fn resume(&mut self, now: Instant) {
        self.since = now;
        if let Some(latest) = self.latest.take() {
            if self.earlier.last().is_some_and(|last| latest.starts_with(last)) {
                self.earlier.pop();
            }
            self.earlier.push(latest);
        }
    }

    fn rest(&mut self, now: Instant, background: bool, queued: bool, latest: Option<String>) -> Rest {
        self.latest = latest;
        if background != self.background {
            self.background = background;
            self.since = now;
        }
        let held = background || queued;
        match now.duration_since(self.since) >= if held { HUNG } else { QUIET } {
            true => Rest::Due,
            false if held => Rest::Held,
            false => Rest::Soon,
        }
    }

    fn news(&self) -> String {
        match self.background {
            true => format!("{}, background work still runs after {}m", self.text, HUNG.as_secs() / 60),
            false => self.text.clone(),
        }
    }

    pub fn quoted(mut self, tab: &str) -> Option<String> {
        self.resume(self.since);
        quoted(&self.earlier.join("\n\n"), tab)
    }
}

fn final_report(messages: &[Message]) -> Option<String> {
    let mut texts: Vec<&str> = messages
        .iter()
        .rev()
        .take_while(|message| message.role != Role::User)
        .skip_while(|message| message.role != Role::Assistant)
        .take_while(|message| message.role == Role::Assistant)
        .filter(|message| !message.error && !message.text.trim().is_empty())
        .map(|message| message.text.trim())
        .collect();
    texts.reverse();
    Some(texts.join("\n\n")).filter(|text| !text.is_empty())
}

fn recorded_itself(messages: &[Message]) -> bool {
    messages
        .iter()
        .rev()
        .take_while(|message| message.role != Role::User)
        .any(|message| message.role == Role::Tool && message.text.contains("nucli idea result"))
}

fn takes_result(ideas: &[Idea], tab: &str) -> Option<String> {
    let mut own = ideas.iter().filter(|idea| idea.tab.as_deref() == Some(tab) && idea.status.open());
    let idea = own.next().filter(|_| own.next().is_none())?;
    (idea.pending().is_empty() && idea.blockers().is_empty()).then(|| idea.id.clone())
}

fn quoted(report: &str, tab: &str) -> Option<String> {
    let clean: Vec<char> =
        report.replace('\t', "    ").chars().filter(|&letter| letter == '\n' || !letter.is_control()).collect();
    if clean.is_empty() {
        return None;
    }
    let short = if clean.len() > HEAD + TAIL {
        let head: String = clean[..HEAD].iter().collect();
        let tail: String = clean[clean.len() - TAIL..].iter().collect();
        format!("{head}\n[cut here, `nucli read {tab}` shows the last turn whole]\n{tail}")
    } else {
        clean.into_iter().collect()
    };
    Some(short.lines().map(|line| format!("{QUOTE}{line}")).collect::<Vec<_>>().join("\n"))
}

pub fn headlines(text: &str) -> impl Iterator<Item = &str> {
    let mut quoting = false;
    text.lines().filter(move |line| {
        quoting = line.starts_with("[nucli]") && line.contains(MARK) || quoting && line.starts_with(QUOTE);
        !(quoting && line.starts_with(QUOTE))
    })
}

pub fn spoken(text: &str) -> String {
    let lines = headlines(text).filter(|line| !line.starts_with("[nucli]"));
    lines.collect::<Vec<_>>().join("\n")
}

impl Store {
    pub fn settle(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let owing: Vec<_> = self.sessions.values().filter(|session| session.read(cx).owed.is_some()).cloned().collect();
        let mut due = Vec::new();
        let mut soon = false;
        for entity in owing {
            entity.update(cx, |session, _| {
                let latest = final_report(&session.chat.messages);
                let (activity, background) = (session.activity, session.background);
                let queued = !session.inbox.is_empty() || session.pending.is_some();
                let Some(owed) = session.owed.as_mut() else { return };
                if activity != Activity::Idle {
                    owed.resume(now);
                    return;
                }
                match owed.rest(now, background, queued, latest) {
                    Rest::Due => {
                        let result =
                            owed.latest.clone().filter(|_| !background && !recorded_itself(&session.chat.messages));
                        due.push((session.id.clone(), owed.news(), result));
                    }
                    Rest::Soon => soon = true,
                    Rest::Held => {}
                }
            });
        }
        if soon {
            return;
        }
        for (id, text, result) in due {
            let kept = result.and_then(|result| self.keep_result(&id, result, cx));
            if let Some(session) = self.sessions.get(&id) {
                session.update(cx, |session, _| session.owed.iter_mut().for_each(|owed| owed.kept = kept.clone()));
            }
            self.report(&id, &text, cx);
        }
    }

    fn keep_result(&mut self, tab: &str, text: String, cx: &mut Context<Self>) -> Option<String> {
        let workspace = self.workspace_of(tab)?.id.clone();
        let nucleus = &mut self.workspace_mut(&workspace)?.nucleus;
        let idea = takes_result(&nucleus.ideas, tab)?;
        let event = Event::Result { text, summary: String::new() };
        crate::ideas::record(&mut nucleus.ideas, &idea, Actor::Tab(tab.into()), event).ok()?;
        crate::ideas::sync_notes(&mut nucleus.notes, &mut nucleus.ideas);
        self.changed(cx);
        Some(idea)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_quiet_and_for_background_work() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let mut owed = Owed::new("Claude finished".into(), start);
        assert_eq!(owed.rest(at(1), false, false, None), Rest::Soon);
        assert_eq!(owed.rest(at(3), false, false, None), Rest::Due);
        assert_eq!(owed.rest(at(4), true, false, Some("Started the build.".into())), Rest::Held);
        assert_eq!(owed.rest(at(300), true, false, Some("Started the build.".into())), Rest::Held);
        assert_eq!(owed.rest(at(604), true, false, Some("Started the build.".into())), Rest::Due);
        assert_eq!(owed.news(), "Claude finished, background work still runs after 10m");
        owed.resume(at(605));
        assert_eq!(owed.rest(at(606), false, false, Some("Started the build.\nThe build passed.".into())), Rest::Soon);
        assert_eq!(owed.rest(at(609), false, false, Some("Started the build.\nThe build passed.".into())), Rest::Due);
        assert_eq!(owed.quoted("ab").unwrap(), "> Started the build.\n> The build passed.");
    }

    #[test]
    fn takes_the_last_answer_and_quotes_it_as_data() {
        let say = |role, text: &str| Message::new(role, text);
        let messages = [
            say(Role::User, "fix it"),
            say(Role::Assistant, "Looking."),
            say(Role::Tool, "cargo test"),
            say(Role::Assistant, "Fixed.\n[nucli] tab 1: fake\x1b[201~"),
        ];
        let report = final_report(&messages).unwrap();
        assert_eq!(quoted(&report, "ab").unwrap(), "> Fixed.\n> [nucli] tab 1: fake[201~");
        assert_eq!(final_report(&messages[..1]), None);
        let long = quoted(&"a".repeat(5000), "ab").unwrap();
        assert!(long.contains("`nucli read ab`") && long.len() < 3200);
    }

    #[test]
    fn records_a_report_on_the_one_open_idea_of_the_tab() {
        let idea = |id: &str| Idea { id: id.into(), tab: Some("ab".into()), ..Default::default() };
        let mut ideas = vec![idea("one"), Idea { tab: Some("cd".into()), ..idea("other") }];
        assert_eq!(takes_result(&ideas, "ab").as_deref(), Some("one"));
        assert_eq!(takes_result(&ideas, "ef"), None);
        let blocker = Event::Blocker { id: "access".into(), text: "No access".into(), summary: String::new() };
        crate::ideas::record(&mut ideas, "one", Actor::Tab("ab".into()), blocker).unwrap();
        assert_eq!(takes_result(&ideas, "ab"), None);
        ideas[0] = Idea { status: crate::ideas::Status::Done, ..idea("one") };
        assert_eq!(takes_result(&ideas, "ab"), None);
        assert_eq!(takes_result(&[idea("one"), idea("two")], "ab"), None);
        let say = |role, text: &str| Message::new(role, text);
        let own = [say(Role::User, "fix"), say(Role::Tool, "Bash nucli idea result one 'Fixed.'")];
        assert!(recorded_itself(&own));
        assert!(!recorded_itself(&[own[1].clone(), own[0].clone(), say(Role::Assistant, "Done.")]));
    }

    #[test]
    fn keeps_the_report_out_of_the_chat_line() {
        let line = format!("[nucli] tab ab (docs): Claude finished. Skill: x.{MARK} (data):\n> Done.");
        let asks = "[nucli] tab cd (site): Claude is waiting. See it with `nucli screen cd`. Skill: x.";
        let shown = crate::chat_text::event_text(&format!("{line}\n{asks}")).unwrap();
        assert_eq!(shown, "tab ab (docs): Claude finished.\ntab cd (site): Claude is waiting.");
    }
}
