use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveTime, Offset, TimeDelta, Utc};
use gpui::Context;
use nucli_core::notice::Event;

use crate::messages::{Message, Role};
use crate::session::{Activity, Session};
use crate::store::Store;
use crate::terminal::now_ms;

const RETRY: Duration = Duration::from_secs(30);
const TRIES: u8 = 3;

type Zone<'a> = &'a dyn Fn(Option<&str>, DateTime<Utc>) -> Option<FixedOffset>;

pub fn parse(text: &str, at: SystemTime) -> Option<SystemTime> {
    reset(text, at.into(), &offset)
}

fn offset(zone: Option<&str>, at: DateTime<Utc>) -> Option<FixedOffset> {
    match zone {
        Some("UTC" | "GMT" | "Etc/UTC" | "Etc/GMT") => Some(Utc.fix()),
        Some(name) if iana_time_zone::get_timezone().ok().as_deref() != Some(name) => None,
        _ => Some(at.with_timezone(&Local).offset().fix()),
    }
}

fn reset(text: &str, now: DateTime<Utc>, zone: Zone) -> Option<SystemTime> {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("limit") {
        return None;
    }
    if let Some((_, epoch)) = text.split_once('|').filter(|_| lower.contains("limit reached|")) {
        return Some(UNIX_EPOCH + Duration::from_secs(epoch.trim().parse().ok()?));
    }
    let start = ["resets at ", "reset at ", "resets ", "try again at "]
        .iter()
        .find_map(|word| lower.find(word).map(|index| index + word.len()))?;
    let rest = &text[start..];
    let name = rest.split_once('(').and_then(|(_, tail)| tail.split_once(')')).map(|(name, _)| name.trim());
    let words: Vec<String> = rest
        .split('(')
        .next()?
        .split_whitespace()
        .map(|word| word.trim_end_matches([',', '.']).to_ascii_lowercase())
        .filter(|word| word != "at")
        .collect();
    let (index, time) = words
        .iter()
        .enumerate()
        .find_map(|(index, word)| Some((index, clock(word, words.get(index + 1).map(String::as_str))?)))?;
    let (day, year) = match &words[..index] {
        [] => (None, None),
        [month, day] => (Some((month_number(month)?, day_number(day)?)), None),
        [month, day, year] => (Some((month_number(month)?, day_number(day)?)), Some(year.parse::<i32>().ok()?)),
        _ => return None,
    };
    let here = zone(name, now)?;
    let local = now.with_timezone(&here).naive_local();
    let mut target = match day {
        Some((month, day)) => NaiveDate::from_ymd_opt(year.unwrap_or(local.year()), month, day)?.and_time(time),
        None => local.date().and_time(time),
    };
    if day.is_none() && target <= local {
        target += TimeDelta::days(1);
    }
    if day.is_some() && year.is_none() && target < local - TimeDelta::days(1) {
        target = target.with_year(local.year() + 1)?;
    }
    let guess = (target - TimeDelta::seconds(here.local_minus_utc().into())).and_utc();
    let there = zone(name, guess)?;
    Some((target - TimeDelta::seconds(there.local_minus_utc().into())).and_utc().into())
}

fn clock(word: &str, next: Option<&str>) -> Option<NaiveTime> {
    let meridiem = ["am", "pm"].into_iter().find(|meridiem| word.ends_with(meridiem) || next == Some(meridiem));
    let digits = word.trim_end_matches(char::is_alphabetic);
    if digits.is_empty() || meridiem.is_none() && (!digits.contains(':') || digits.len() != word.len()) {
        return None;
    }
    let (hour, minute) = digits.split_once(':').unwrap_or((digits, "0"));
    let (hour, minute) = (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?);
    let hour = match meridiem {
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some("am") => hour % 12,
        Some(_) => hour % 12 + 12,
        None => hour,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

fn day_number(word: &str) -> Option<u32> {
    word.trim_end_matches(char::is_alphabetic).parse().ok()
}

fn month_number(word: &str) -> Option<u32> {
    let months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let index = months.iter().position(|month| word.starts_with(month))?;
    Some(index as u32 + 1)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limited {
    pub reset: SystemTime,
    pub at: Option<SystemTime>,
}

pub fn limited(messages: &[Message]) -> Option<Limited> {
    let last = messages.iter().rev().find(|message| match message.role {
        Role::Tool => false,
        Role::User => !message.is_aside(),
        Role::Assistant => true,
    })?;
    Some(Limited { reset: last.resets?, at: last.at })
}

pub fn until(at: SystemTime) -> String {
    let at = DateTime::<Local>::from(at);
    let format = if at.date_naive() == Local::now().date_naive() { "%-H:%M" } else { "%b %-d %-H:%M" };
    at.format(format).to_string()
}

pub fn status(at: SystemTime) -> String {
    format!("limited until {}", until(at))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ping {
    pub reset: SystemTime,
    pub tries: u8,
    pub at: SystemTime,
    pub held: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Wait,
    Ping,
    Hold,
}

fn step(limit: Limited, now: SystemTime, grace: Duration, last: Option<Ping>, ready: bool, question: bool) -> Step {
    let same = last.filter(|last| last.reset == limit.reset);
    if now < limit.reset + grace || !ready || last.is_some_and(|last| last.reset > limit.reset) {
        return Step::Wait;
    }
    let answered = |last: &Ping| limit.at.is_some_and(|at| at > last.at);
    if same.is_some_and(|last| last.tries > 0 && (last.tries >= TRIES || now < last.at + RETRY || answered(&last))) {
        return Step::Wait;
    }
    match (question, same.is_some_and(|last| last.held)) {
        (true, true) => Step::Wait,
        (true, false) => Step::Hold,
        (false, _) => Step::Ping,
    }
}

pub fn active_reset(limit: Option<Limited>, now: SystemTime, grace: Duration) -> Option<SystemTime> {
    limit.map(|limit| limit.reset).filter(|reset| now < *reset + grace)
}

impl Session {
    pub fn limited_until(&self) -> Option<SystemTime> {
        active_reset(self.limit, SystemTime::now(), self.limit_grace)
    }

    pub fn holds_inbox(&self) -> bool {
        let now = SystemTime::now();
        self.cut.is_some()
            || self.limit.is_some_and(|limit| {
                now < limit.reset + self.limit_grace
                    || self
                        .ping
                        .is_some_and(|ping| ping.reset == limit.reset && ping.tries > 0 && now < ping.at + RETRY)
            })
    }

    fn autoping(&mut self, now: SystemTime, message: &str, cx: &mut Context<Self>) -> (Step, bool) {
        let Some(limit) = self.limit.filter(|_| self.remote.is_none()) else { return (Step::Wait, false) };
        let reset = limit.reset;
        let typing = self.typed.is_some_and(|typed| typed.elapsed() < Duration::from_secs(4));
        let last = self.terminal.activity.last_output.load(Ordering::Acquire);
        let settled = last > 0 && now_ms().saturating_sub(last) >= 1500;
        let ready = self.is_running()
            && self.activity != Activity::Working
            && settled
            && !typing
            && !self.typing.busy()
            && self.pending.is_none()
            && !self.chat.holds();
        let lines = self.terminal.screen_lines();
        if ready && now >= reset + self.limit_grace && self.codex_nudges(&lines) {
            self.terminal.write(b"\x1b");
            return (Step::Wait, false);
        }
        let question = self.activity == Activity::Waiting || self.asked(&lines).is_some();
        let tries = self.ping.filter(|ping| ping.reset == reset).map_or(0, |ping| ping.tries);
        let next = step(limit, now, self.limit_grace, self.ping, ready, question);
        match next {
            Step::Ping => {
                if tries > 0 {
                    self.terminal.write(&self.erasing([message]));
                }
                self.type_message(message, cx);
                self.ping = Some(Ping { reset, tries: tries + 1, at: now, held: false });
            }
            Step::Hold => self.ping = Some(Ping { reset, tries, at: now, held: true }),
            Step::Wait => {}
        }
        (next, tries == 0)
    }
}

impl Store {
    pub fn autoping(&mut self, cx: &mut Context<Self>) {
        let now = SystemTime::now();
        let message = |id: &str| {
            let workspace = self.workspace_of(id).map(|workspace| workspace.id.as_str()).unwrap_or_default();
            let settings = crate::settings::of(cx, workspace);
            settings.auto_ping.then(|| settings.limits.message().to_string())
        };
        let sessions: Vec<_> = self
            .sessions
            .values()
            .filter(|session| session.read(cx).limit.is_some())
            .filter_map(|session| Some((session.clone(), message(&session.read(cx).id)?)))
            .collect();
        for (entity, message) in sessions {
            let (next, first) = entity.update(cx, |session, cx| session.autoping(now, &message, cx));
            let id = entity.read(cx).id.clone();
            match next {
                Step::Ping if first => self.report(&id, "its usage limit reset, Nucli told it to continue", cx),
                Step::Hold => {
                    self.report(
                        &id,
                        "its usage limit reset, but it shows a question: once it is answered, Nucli tells it to continue",
                        cx,
                    );
                    let text = "Usage limit reset, answer its question to continue".into();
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

    const GRACE: Duration = nucli_core::chips::LIMIT_GRACE;

    fn zones(zone: Option<&str>, at: DateTime<Utc>) -> Option<FixedOffset> {
        let summer = at.month() > 3 && at.month() < 11;
        let hours = match zone {
            None | Some("Europe/Berlin") => {
                if summer {
                    2
                } else {
                    1
                }
            }
            Some("America/New_York") => {
                if summer {
                    -4
                } else {
                    -5
                }
            }
            Some("Asia/Tokyo") => 9,
            Some("UTC") => 0,
            _ => return None,
        };
        FixedOffset::east_opt(hours * 3600)
    }

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
    }

    fn reads(text: &str, now: &str) -> Option<DateTime<Utc>> {
        reset(text, utc(now), &zones).map(DateTime::<Utc>::from)
    }

    #[test]
    fn reads_the_reset_time_of_a_usage_limit() {
        let now = "2026-12-07T05:20:00Z";
        let cases = [
            ("You've hit your 5-hour limit · resets 9am (Europe/Berlin)", "2026-12-07T08:00:00Z"),
            ("You've hit your 5-hour limit · resets 2:30pm (Europe/Berlin)", "2026-12-07T13:30:00Z"),
            ("You've hit your Fable limit · resets 8pm (Europe/Berlin)", "2026-12-07T19:00:00Z"),
            ("You've hit your weekly limit · resets Dec 9 at 2pm (Europe/Berlin)", "2026-12-09T13:00:00Z"),
            ("You've hit your 5-hour limit · resets 9am (America/New_York)", "2026-12-07T14:00:00Z"),
            ("You've hit your 5-hour limit · resets 9am (Asia/Tokyo)", "2026-12-08T00:00:00Z"),
            ("You've hit your 5-hour limit · resets 12pm (UTC)", "2026-12-07T12:00:00Z"),
            ("5-hour limit reached ∙ resets 3 PM", "2026-12-07T14:00:00Z"),
            ("Claude usage limit reached. Your limit will reset at 7pm (Europe/Berlin).", "2026-12-07T18:00:00Z"),
            ("You've hit your limit · resets 17:45 (Europe/Berlin)", "2026-12-07T16:45:00Z"),
            ("Claude AI usage limit reached|1796630400", "2026-12-07T08:00:00Z"),
            ("You've hit your usage limit. Upgrade to Pro or try again at 9:38 PM.", "2026-12-07T20:38:00Z"),
            ("You've hit your usage limit. Try again at Dec 9th, 2026 6:24 AM.", "2026-12-09T05:24:00Z"),
        ];
        for (text, expected) in cases {
            assert_eq!(reads(text, now), Some(utc(expected)), "{text}");
        }
    }

    #[test]
    fn rolls_over_midnight_and_the_year() {
        assert_eq!(
            reads("You've hit your 5-hour limit · resets 1am (Europe/Berlin)", "2026-12-07T22:30:00Z"),
            Some(utc("2026-12-08T00:00:00Z"))
        );
        assert_eq!(
            reads("You've hit your 5-hour limit · resets 12am (Europe/Berlin)", "2026-12-07T21:00:00Z"),
            Some(utc("2026-12-07T23:00:00Z"))
        );
        assert_eq!(
            reads("You've hit your weekly limit · resets Jan 2 at 3pm (Europe/Berlin)", "2026-12-31T20:00:00Z"),
            Some(utc("2027-01-02T14:00:00Z"))
        );
        assert_eq!(
            reads("You've hit your weekly limit · resets Apr 2 at 3pm (America/New_York)", "2027-03-30T12:00:00Z"),
            Some(utc("2027-04-02T19:00:00Z"))
        );
    }

    #[test]
    fn ignores_other_text() {
        let now = "2026-12-07T05:20:00Z";
        for text in [
            "Your usage limit was reached, so I stopped here.",
            "Login reached its time limit · Please run /login",
            "The cache resets 9am every day",
            "You've hit your 5-hour limit · resets 9am (Mars/Olympus)",
            "You've hit your 5-hour limit · resets soon",
            "You've hit your 5-hour limit · resets Dec 6th",
        ] {
            assert_eq!(reads(text, now), None, "{text}");
        }
    }

    #[test]
    fn takes_the_reset_of_the_last_limit_error() {
        let at = |seconds: u64| Some(UNIX_EPOCH + Duration::from_secs(seconds));
        let error = Message { resets: at(100), at: at(40), error: true, ..Message::new(Role::Assistant, "limit") };
        let messages = |extra: Vec<Message>| [vec![Message::new(Role::User, "fix it"), error.clone()], extra].concat();
        let found = Some(Limited { reset: at(100).unwrap(), at: at(40) });
        assert_eq!(limited(&messages(Vec::new())), found);
        assert_eq!(limited(&messages(vec![Message::new(Role::User, "[nucli] tab ab: finished")])), found);
        assert_eq!(limited(&messages(vec![Message::new(Role::User, crate::settings::LIMIT_MESSAGE)])), None);
        assert_eq!(limited(&messages(vec![Message::new(Role::Assistant, "Done.")])), None);
        assert_eq!(limited(&[Message { error: true, ..Message::new(Role::Assistant, "Overloaded") }]), None);
    }

    #[test]
    fn pings_once_per_reset_after_a_minute() {
        let time = |seconds: u64| UNIX_EPOCH + Duration::from_secs(seconds);
        let reset = time(1000);
        let limit = |reset| Limited { reset, at: Some(time(500)) };
        let pinged = |tries, at, held| Some(Ping { reset, tries, at: time(at), held });
        let slow = Duration::from_secs(600);
        assert_eq!(step(limit(reset), time(1599), slow, None, true, false), Step::Wait);
        assert_eq!(step(limit(reset), time(1600), slow, None, true, false), Step::Ping);
        assert_eq!(active_reset(Some(limit(reset)), time(1599), slow), Some(reset));
        assert_eq!(active_reset(Some(limit(reset)), time(1600), slow), None);
        assert_eq!(step(limit(reset), time(1059), GRACE, None, true, false), Step::Wait);
        assert_eq!(step(limit(reset), time(1060), GRACE, None, true, false), Step::Ping);
        assert_eq!(step(limit(reset), time(1060), GRACE, None, false, false), Step::Wait);
        assert_eq!(step(limit(reset), time(1060), GRACE, None, true, true), Step::Hold);
        assert_eq!(step(limit(reset), time(1100), GRACE, pinged(0, 1060, true), true, true), Step::Wait);
        assert_eq!(step(limit(reset), time(1061), GRACE, pinged(0, 1060, true), true, false), Step::Ping);
        assert_eq!(step(limit(reset), time(1080), GRACE, pinged(1, 1060, false), true, false), Step::Wait);
        assert_eq!(step(limit(reset), time(1090), GRACE, pinged(1, 1060, false), true, false), Step::Ping);
        assert_eq!(step(limit(reset), time(1200), GRACE, pinged(1, 1060, false), true, true), Step::Hold);
        assert_eq!(step(limit(reset), time(5000), GRACE, pinged(3, 1120, false), true, false), Step::Wait);
        assert_eq!(step(limit(time(900)), time(5000), GRACE, pinged(1, 1060, false), true, false), Step::Wait);
        assert_eq!(step(limit(time(2000)), time(2060), GRACE, pinged(3, 1120, false), true, false), Step::Ping);
        let again = Limited { reset, at: Some(time(1070)) };
        assert_eq!(step(again, time(1200), GRACE, pinged(1, 1060, false), true, false), Step::Wait);
        assert_eq!(
            step(Limited { reset, at: None }, time(1200), GRACE, pinged(1, 1060, false), true, false),
            Step::Ping
        );
    }
}
