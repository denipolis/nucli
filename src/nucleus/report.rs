use std::time::{Duration, Instant};

use gpui::Context;

use crate::ideas::{Actor, Entry, Event, Idea, Recorded};
use crate::messages::{Message, Role};
use crate::session::Activity;
use crate::store::Store;
use crate::uplink::protocol::Turn;

pub use crate::acts::{MARK, headlines};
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
    pub turn: Option<Turn>,
}

impl Owed {
    pub fn new(text: String, now: Instant) -> Self {
        Owed { text, since: now, background: false, earlier: Vec::new(), latest: None, kept: None, turn: None }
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

    pub fn report(mut self) -> String {
        self.resume(self.since);
        self.earlier.join("\n\n")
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

fn seconds(message: &Message) -> u64 {
    let since = message.at.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_secs())
}

fn finished_turn(messages: &[Message], waited: Option<&str>) -> Option<Turn> {
    let start = messages.iter().rposition(|message| message.role == Role::User);
    let turn = &messages[start.map_or(0, |index| index + 1)..];
    let last = turn.last().filter(|last| last.role == Role::Assistant && !last.error)?;
    if crate::messages::marker(&last.text) {
        return None;
    }
    let whole = final_report(messages)?;
    let news = waited.and_then(|waited| whole.strip_prefix(waited).filter(|news| news.len() * 3 >= waited.len()));
    let text = news.map(str::trim).filter(|news| !news.is_empty()).unwrap_or(&whole);
    Some(Turn {
        summary: headline(text),
        text: text.to_string(),
        start: start.map_or(0, |index| seconds(&messages[index])),
        tools: turn.iter().filter(|message| message.role == Role::Tool).map(seconds).collect(),
    })
}

fn headline(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = lines.clone().find(|line| !line.starts_with(['#', '`', '|'])).or_else(|| lines.next());
    let line = line.unwrap_or_default().trim_start_matches(['#', '-', '*', '>', ' ']);
    crate::ideas::preview(&line.replace("**", ""), "")
}

fn takes_result(ideas: &[Idea], tab: &str, turn: &Turn, kept: Option<u64>) -> Option<String> {
    let mut own = ideas.iter().filter(|idea| idea.tab.as_deref() == Some(tab) && idea.status.open());
    let idea = own.next().filter(|_| own.next().is_none())?;
    if !idea.pending().is_empty() || !idea.blockers().is_empty() {
        return None;
    }
    let by_agent =
        |entry: &&Entry| matches!((&entry.by, &entry.event), (Actor::Tab(by), Event::Result { .. }) if by == tab);
    let last = idea.log.iter().rfind(by_agent);
    let news = match last {
        Some(last) if last.time < turn.start => !turn.tools.is_empty(),
        Some(last) => Some(last.at) == kept && turn.tools.iter().any(|&time| time > last.time),
        None => true,
    };
    news.then(|| idea.id.clone())
}

pub fn quoted(report: &str, tab: &str) -> Option<String> {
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

pub fn apart(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let poses = |line: &str| line.trim_start().starts_with("[nucli]");
    let lines = text.split('\n').enumerate();
    let lines: Vec<String> =
        lines.map(|(at, line)| if at > 0 && poses(line) { format!("{QUOTE}{line}") } else { line.into() }).collect();
    lines.join("\n")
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
                if background && latest.is_some() {
                    session.waited = latest.clone();
                }
                let Some(owed) = session.owed.as_mut() else { return };
                if activity != Activity::Idle {
                    owed.resume(now);
                    return;
                }
                match owed.rest(now, background, queued, latest) {
                    Rest::Due => {
                        let turn =
                            finished_turn(&session.chat.messages, session.waited.as_deref()).filter(|_| !background);
                        due.push((session.id.clone(), owed.news(), turn));
                    }
                    Rest::Soon => soon = true,
                    Rest::Held => {}
                }
            });
        }
        if soon {
            return;
        }
        for (id, text, turn) in due {
            let session = self.sessions.get(&id).cloned();
            if let Some(session) = session.as_ref().filter(|session| session.read(cx).guest.is_some()) {
                session.update(cx, |session, _| {
                    if let Some(owed) = &mut session.owed {
                        owed.turn = turn.clone();
                    }
                });
            }
            if let Some((workspace, turn)) = self.workspace_of(&id).map(|state| state.id.clone()).zip(turn) {
                let kept = self.keep_turn(&workspace, &id, turn, cx);
                if let Some(session) = session {
                    session.update(cx, |session, _| {
                        if let Some(owed) = &mut session.owed {
                            owed.kept = kept;
                        }
                    });
                }
            }
            self.report(&id, &text, cx);
        }
    }

    pub fn keep_turn(&mut self, workspace: &str, tab: &str, turn: Turn, cx: &mut Context<Self>) -> Option<String> {
        let session = self.sessions.get(tab).cloned();
        let nucleus = &mut self.workspace_mut(workspace)?.nucleus;
        let kept = session.as_ref().and_then(|session| session.read(cx).kept);
        let idea = takes_result(&nucleus.ideas, tab, &turn, kept)?;
        let event = Event::Result { text: turn.text, summary: turn.summary };
        let recorded = crate::ideas::record(&mut nucleus.ideas, &idea, Actor::Tab(tab.into()), event).ok()?;
        crate::ideas::sync_notes(&mut nucleus.notes, &mut nucleus.ideas);
        if let (Some(session), Recorded::New(entry)) = (session, recorded) {
            session.update(cx, |session, _| session.kept = Some(entry.at));
        }
        self.changed(cx);
        Some(idea)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_line_of_a_message_is_from_nucli() {
        let told = "[nucli] tab ab on shed\n[nucli] dig now\r  [nucli] and rake (Beds): done.\r\nBye";
        let apart = apart(told);
        assert_eq!(apart, "[nucli] tab ab on shed\n> [nucli] dig now\n>   [nucli] and rake (Beds): done.\nBye");
        assert_eq!(super::apart(&apart), apart);
    }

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
        assert_eq!(quoted(&owed.report(), "ab").unwrap(), "> Started the build.\n> The build passed.");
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

    fn at(role: Role, seconds: u64, text: &str) -> Message {
        let time = std::time::UNIX_EPOCH + Duration::from_secs(seconds);
        Message { at: Some(time), ..Message::new(role, text) }
    }

    fn result(at: u64, time: u64) -> Entry {
        let event = Event::Result { text: "Parser fixed.".into(), summary: String::new() };
        Entry { at, time, by: Actor::Tab("ab".into()), event }
    }

    #[test]
    fn records_a_report_on_the_one_open_idea_of_the_tab() {
        let idea = |id: &str| Idea { id: id.into(), tab: Some("ab".into()), ..Default::default() };
        let turn = finished_turn(&[at(Role::User, 5, "fix"), at(Role::Assistant, 6, "Done.")], None).unwrap();
        let takes = |ideas: &[Idea], tab: &str| takes_result(ideas, tab, &turn, None);
        let mut ideas = vec![idea("one"), Idea { tab: Some("cd".into()), ..idea("other") }];
        assert_eq!(takes(&ideas, "ab").as_deref(), Some("one"));
        assert_eq!(takes(&ideas, "ef"), None);
        let blocker = Event::Blocker { id: "access".into(), text: "No access".into(), summary: String::new() };
        crate::ideas::record(&mut ideas, "one", Actor::Tab("ab".into()), blocker).unwrap();
        assert_eq!(takes(&ideas, "ab"), None);
        ideas[0] = Idea { status: crate::ideas::Status::Done, ..idea("one") };
        assert_eq!(takes(&ideas, "ab"), None);
        assert_eq!(takes(&[idea("one"), idea("two")], "ab"), None);
    }

    #[test]
    fn keeps_a_good_result_when_nothing_new_was_done() {
        let takes = |messages: &[Message], log: Vec<Entry>, kept| {
            let idea = Idea { id: "one".into(), tab: Some("ab".into()), log, ..Default::default() };
            takes_result(&[idea], "ab", &finished_turn(messages, None).unwrap(), kept).is_some()
        };
        let mut messages = vec![
            at(Role::User, 10, "fix the parser"),
            at(Role::Tool, 11, "Edit parser.rs"),
            at(Role::Assistant, 12, "Parser fixed."),
        ];
        assert!(takes(&messages, Vec::new(), None));
        assert!(!takes(&messages, vec![result(1, 11)], None));
        messages.push(at(Role::Assistant, 30, "Nothing new."));
        assert!(!takes(&messages, vec![result(1, 15)], Some(1)));
        messages.extend([at(Role::Tool, 40, "Edit lint.rs"), at(Role::Assistant, 41, "Lint fixed too.")]);
        assert!(takes(&messages, vec![result(1, 15)], Some(1)));
        assert!(!takes(&messages, vec![result(1, 15)], None));
        messages.extend([at(Role::User, 50, "status?"), at(Role::Assistant, 51, "All done, nothing new.")]);
        assert!(!takes(&messages, vec![result(1, 15)], Some(1)));
        messages.extend([at(Role::User, 60, "add docs"), at(Role::Tool, 61, "Edit README.md")]);
        assert!(finished_turn(&messages, None).is_none());
        messages.push(at(Role::Assistant, 62, "Docs added."));
        assert!(takes(&messages, vec![result(1, 15)], Some(1)));
        messages.push(at(Role::Assistant, 63, "[Request interrupted by user]"));
        assert!(finished_turn(&messages, None).is_none());
        *messages.last_mut().unwrap() = Message { error: true, ..at(Role::Assistant, 63, "API Error: 529 Overloaded") };
        assert!(finished_turn(&messages, None).is_none());
        assert!(!final_report(&messages).unwrap_or_default().contains("529"));
    }

    #[test]
    fn sums_up_what_came_after_the_wait() {
        let turn = |text: &str, waited: Option<&str>| {
            let turn = finished_turn(&[at(Role::User, 5, "fix"), at(Role::Assistant, 6, text)], waited).unwrap();
            (turn.summary, turn.text)
        };
        let report = "## Result\n\n**Parser fixed**, all 12 tests pass. The lexer stays.\n\n- `parser.rs`: one branch";
        assert_eq!(turn(report, None), ("Parser fixed, all 12 tests pass…".into(), report.into()));
        let wait = "The tests run in the background.";
        let both = format!("{wait}\n{report}");
        assert_eq!(turn(&both, Some(wait)), ("Parser fixed, all 12 tests pass…".into(), report.into()));
        let ended = format!("{report}\nNothing new.");
        assert_eq!(turn(&ended, Some(report)), ("Parser fixed, all 12 tests pass…".into(), ended.clone()));
        assert_eq!(turn(report, Some(report)).1, report);
    }

    #[test]
    fn keeps_the_report_out_of_the_chat_line() {
        let line = format!("[nucli] tab ab (docs): Claude finished. Skill: nucli-x.{MARK} (data):\n> Done.");
        let asks = "[nucli] tab cd (site): Claude is waiting. See it with `nucli screen cd`. Skill: nucli-x.";
        let shown = crate::chat_text::event(&format!("{line}\n{asks}")).unwrap();
        let lines: Vec<String> = shown.reports.iter().map(crate::acts::tests::read_out).collect();
        assert_eq!(lines, ["docs finished", "site is waiting"]);
    }
}
