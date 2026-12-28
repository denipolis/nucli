use std::collections::{HashMap, HashSet};

use emojis::{Emoji, EmojiVersion, Group};
use gpui::{Div, ParentElement, Pixels, Styled, div};
use serde::{Deserialize, Serialize};

use crate::markdown::image_tags;
use crate::viz::{closing_fence, fence};

pub const ROW: [&str; 8] = ["👍", "❤️", "🔥", "🎉", "😂", "🤔", "👀", "👎"];

const OPEN: &str = "[react ";
const QUOTE: usize = 40;
const OPENING: usize = 160;
const NEWEST: EmojiVersion = EmojiVersion::new(15, 0);
const FONT: &str = if cfg!(target_os = "ios") {
    crate::fonts::FAMILY
} else if cfg!(target_os = "macos") {
    "Helvetica"
} else if cfg!(windows) {
    "Segoe UI Emoji"
} else {
    "Noto Color Emoji"
};
const RISE: f32 = if cfg!(any(target_os = "macos", target_os = "ios")) { 0.1 } else { 0.0 };

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: &'static str,
    pub quote: Option<String>,
}

impl Reaction {
    fn read(line: &str) -> Option<Reaction> {
        let inner = line.trim().strip_prefix(OPEN)?.strip_suffix(']')?.trim();
        let (mark, quote) = inner.split_once(' ').unwrap_or((inner, ""));
        let quote = match quote.trim() {
            "" => None,
            quote => Some(opening(quote.strip_prefix('"')?.strip_suffix('"')?)).filter(|quote| !quote.is_empty()),
        };
        Some(Reaction { emoji: find(mark)?, quote })
    }

    pub fn written(&self) -> String {
        match &self.quote {
            Some(quote) => format!("{OPEN}{} \"{quote}\"]", self.emoji),
            None => format!("{OPEN}{}]", self.emoji),
        }
    }
}

fn find(mark: &str) -> Option<&'static str> {
    emojis::get(mark)
        .or_else(|| emojis::get_by_shortcode(mark.strip_prefix(':')?.strip_suffix(':')?))
        .map(|emoji| emoji.as_str())
}

fn tagged(line: &str) -> usize {
    let end = |at: usize, start: usize, end: usize| if line[at..start].trim().is_empty() { end } else { at };
    image_tags(line).into_iter().fold(0, |at, (range, _)| end(at, range.start, range.end))
}

pub fn take(text: &str) -> Option<(Vec<Reaction>, String)> {
    if !text.contains(OPEN) {
        return None;
    }
    let mut found = Vec::new();
    let mut kept = Vec::new();
    let mut tags = String::new();
    let mut code: Option<(char, usize)> = None;
    for line in text.lines() {
        match code {
            Some((marker, length)) if closing_fence(line, marker, length) => code = None,
            Some(_) => {}
            None => {
                let (tag, own) = line.split_at(tagged(line));
                if let Some(reaction) = Reaction::read(own) {
                    found.push(reaction);
                    tags.push_str(tag);
                    continue;
                }
                code = fence(line).map(|(marker, length, _)| (marker, length));
            }
        }
        kept.push(line);
    }
    (!found.is_empty()).then(|| (found, format!("{tags} {}", kept.join("\n").trim()).trim().to_string()))
}

pub fn write(reactions: &[Reaction], text: &str) -> String {
    let lines = reactions.iter().map(Reaction::written).chain((!text.is_empty()).then(|| text.to_string()));
    lines.collect::<Vec<_>>().join("\n")
}

fn worded(line: &&str) -> bool {
    line.chars().any(char::is_alphanumeric)
}

fn words<'a>(lines: impl Iterator<Item = &'a str>, most: usize) -> String {
    let mut out = String::new();
    for word in lines.flat_map(str::split_whitespace) {
        let word = word.replace(|letter: char| letter.is_control() || "\"[]`*#".contains(letter), "");
        if word.is_empty() {
            continue;
        }
        if !out.is_empty() && out.chars().count() + word.chars().count() >= most {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().take(most));
    }
    out
}

pub fn gist(text: &str) -> String {
    words(text.lines().find(worded).into_iter(), QUOTE)
}

fn opening(text: &str) -> String {
    words(text.lines().skip_while(|line| !worded(line)), OPENING)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speaker {
    User,
    Agent,
    Event,
    Other,
}

#[derive(Clone, Copy)]
pub struct Turn<'a> {
    pub speaker: Speaker,
    pub text: &'a str,
    pub pictures: bool,
    pub reactions: &'a [Reaction],
    pub at: Option<u64>,
}

impl Turn<'_> {
    fn empty(&self) -> bool {
        self.text.is_empty() && !self.pictures
    }
}

pub fn target(turns: &[Turn], from: Speaker, quote: Option<&str>) -> Option<usize> {
    let to = if from == Speaker::Agent { Speaker::User } else { Speaker::Agent };
    let mut before = turns.iter().enumerate().rev().filter(|(_, turn)| !turn.empty() && turn.speaker == to);
    match quote {
        Some(quote) => before.find(|(_, turn)| opening(turn.text).starts_with(quote)),
        None => before.next(),
    }
    .map(|(index, _)| index)
}

pub fn aim(turns: &[Turn], index: usize, emoji: &'static str, running: bool) -> Reaction {
    let last = !running && target(turns, Speaker::User, None) == Some(index);
    let quote = turns.get(index).filter(|_| !last).map(|turn| {
        let short = gist(turn.text);
        let meant = target(turns, Speaker::User, Some(&short)) == Some(index);
        if meant { short } else { opening(turn.text) }
    });
    Reaction { emoji, quote: quote.filter(|quote| !quote.is_empty()) }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[serde(default)]
pub struct Kept {
    pub emoji: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    pub quote: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
}

impl Kept {
    pub fn new(emoji: &str, turn: &Turn) -> Kept {
        Kept { emoji: emoji.into(), at: turn.at, quote: opening(turn.text), sent: None }
    }

    pub fn checked(self) -> Option<Kept> {
        Some(Kept {
            emoji: find(&self.emoji)?.into(),
            at: self.at,
            quote: opening(&self.quote),
            sent: self.sent.and_then(|sent| Reaction::read(&sent)).map(|sent| sent.written()),
        })
    }

    fn about(&self, other: &Kept) -> bool {
        self.at == other.at && self.quote == other.quote
    }

    fn row(&self, turns: &[Turn]) -> Option<usize> {
        let same = |turn: &Turn| turn.speaker == Speaker::Agent && turn.at == self.at && !turn.empty();
        turns.iter().rposition(|turn| same(turn) && opening(turn.text).starts_with(&self.quote))
    }

    fn arrived(&self, turns: &[Turn], placed: &Placed) -> bool {
        let Some(row) = self.row(turns) else { return false };
        let sent = self.sent.as_deref().and_then(Reaction::read);
        placed.shown.get(&row).is_some_and(|shown| *shown == self.emoji)
            || sent.is_some_and(|sent| {
                let after = turns[row..].iter().filter(|turn| turn.speaker != Speaker::Agent);
                after.flat_map(|turn| turn.reactions).any(|reaction| *reaction == sent)
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    pub row: usize,
    pub emoji: &'static str,
    pub sent: bool,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Buffer {
    kept: Vec<Kept>,
    seats: Vec<Seat>,
}

impl Buffer {
    pub fn kept(&self) -> &[Kept] {
        &self.kept
    }

    pub fn seat(&self, row: usize) -> Option<Seat> {
        self.seats.iter().find(|seat| seat.row == row).copied()
    }

    pub fn seats(&self) -> &[Seat] {
        &self.seats
    }

    pub fn set(&mut self, kept: Vec<Kept>, turns: &[Turn]) -> Vec<usize> {
        self.kept = kept;
        self.settle(turns)
    }

    pub fn change(&mut self, kept: Kept, on: bool, turns: &[Turn]) -> Vec<usize> {
        let old = self.kept.iter().position(|known| known.about(&kept));
        match (old, on) {
            (Some(at), true) => self.kept[at] = kept,
            (Some(at), false) => drop(self.kept.remove(at)),
            (None, true) => self.kept.push(kept),
            (None, false) => {}
        }
        self.settle(turns)
    }

    pub fn follow(&mut self, turns: &[Turn], placed: &Placed) -> Vec<usize> {
        self.kept.retain(|kept| !kept.arrived(turns, placed));
        self.settle(turns)
    }

    pub fn drop_gone(&mut self, turns: &[Turn]) {
        self.kept.retain(|kept| kept.row(turns).is_some());
    }

    pub fn about(&self, kept: &Kept) -> Option<Kept> {
        self.kept.iter().find(|known| known.about(kept)).cloned()
    }

    fn settle(&mut self, turns: &[Turn]) -> Vec<usize> {
        let seat =
            |kept: &Kept| Some(Seat { row: kept.row(turns)?, emoji: find(&kept.emoji)?, sent: kept.sent.is_some() });
        let seats = self.kept.iter().filter_map(seat).collect();
        let old = std::mem::replace(&mut self.seats, seats);
        let differs = |row: &usize| {
            let was = old.iter().find(|seat| seat.row == *row).map(|seat| seat.emoji);
            was != self.seat(*row).map(|seat| seat.emoji)
        };
        old.iter().chain(&self.seats).map(|seat| seat.row).filter(differs).collect()
    }

    pub fn choose(&self, row: usize, emoji: &'static str, turns: &[Turn], placed: &Placed) -> Option<(Kept, bool)> {
        let kept = Kept::new(emoji, turns.get(row)?);
        match self.seat(row) {
            Some(seat) if seat.emoji == emoji => (!seat.sent).then_some((kept, false)),
            waits if placed.shown.get(&row) == Some(&emoji) => waits.map(|_| (kept, false)),
            _ => Some((kept, true)),
        }
    }

    pub fn unsent(&self, reaction: &Reaction, turns: &[Turn]) -> Option<Kept> {
        let written = reaction.written();
        if let Some(kept) = self.kept.iter().find(|kept| kept.sent.as_ref() == Some(&written)) {
            return Some(Kept { sent: None, ..kept.clone() });
        }
        let row = target(turns, Speaker::User, reaction.quote.as_deref())?;
        self.seat(row).is_none().then(|| Kept::new(reaction.emoji, &turns[row]))
    }

    pub fn leaving(&self, turns: &[Turn], running: bool, lost: bool) -> Vec<(Kept, Reaction)> {
        let mut leaving = Vec::new();
        for kept in self.kept.iter().filter(|kept| lost || kept.sent.is_none()) {
            let Some(emoji) = find(&kept.emoji) else { continue };
            let row = kept.row(turns);
            let reaction = match row {
                Some(row) => aim(turns, row, emoji, running),
                None if kept.quote.is_empty() => continue,
                None => Reaction { emoji, quote: Some(kept.quote.clone()) },
            };
            leaving.push((row, Kept { sent: Some(reaction.written()), ..kept.clone() }, reaction));
        }
        leaving.sort_by_key(|(row, ..)| *row);
        leaving.into_iter().map(|(_, kept, reaction)| (kept, reaction)).collect()
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Placed {
    pub shown: HashMap<usize, &'static str>,
    pub hidden: HashSet<usize>,
}

pub fn place(turns: &[Turn]) -> Placed {
    let mut placed = Placed::default();
    for (index, turn) in turns.iter().enumerate().filter(|(_, turn)| !turn.reactions.is_empty()) {
        for reaction in turn.reactions {
            if let Some(target) = target(&turns[..index], turn.speaker, reaction.quote.as_deref()) {
                placed.shown.insert(target, reaction.emoji);
            }
        }
        if turn.empty() {
            placed.hidden.insert(index);
        }
    }
    placed
}

pub fn search(query: &str) -> Vec<&'static Emoji> {
    let query = query.trim().to_lowercase();
    let names = |emoji: &'static Emoji| {
        std::iter::once(emoji.name().to_lowercase()).chain(emoji.shortcodes().map(|code| code.replace('_', " ")))
    };
    let mut found: Vec<&'static Emoji> = emojis::iter()
        .filter(|emoji| emoji.emoji_version() <= NEWEST && !(cfg!(windows) && emoji.group() == Group::Flags))
        .filter(|emoji| query.split_whitespace().all(|word| names(emoji).any(|name| name.contains(word))))
        .collect();
    if !query.is_empty() {
        found.sort_by_key(|emoji| !names(emoji).any(|name| name.starts_with(&query)));
    }
    found
}

pub fn glyph(emoji: &'static str, size: Pixels) -> Div {
    div().flex_none().font_family(FONT).text_size(size).line_height(size * 1.2).child(emoji)
}

pub fn centered(emoji: &'static str, size: Pixels) -> Div {
    glyph(emoji, size).relative().top(size * RISE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(speaker: Speaker, text: &'static str) -> Turn<'static> {
        Turn { speaker, text, pictures: false, reactions: &[], at: None }
    }

    #[test]
    fn takes_reactions_out_of_a_message() {
        let plain = |emoji| Reaction { emoji, quote: None };
        assert_eq!(take("[react 👍]"), Some((vec![plain("👍")], String::new())));
        assert_eq!(take("[react :tada:]\n\nDone.\n"), Some((vec![plain("🎉")], "Done.".into())));
        assert_eq!(take("Sown.\n[react ❤]"), Some((vec![plain("❤️")], "Sown.".into())));
        let quoted = Reaction { emoji: "👎", quote: Some("Bed 2 holds beans".into()) };
        assert_eq!(quoted.written(), "[react 👎 \"Bed 2 holds beans\"]");
        assert_eq!(take(&write(std::slice::from_ref(&quoted), "Why?")), Some((vec![quoted], "Why?".into())));
        let behind = "[Image #6] [react 👍 \"Bed 2 holds beans\"]\n[react ❤️]\n[react 🎉]";
        let bed = Reaction { emoji: "👍", quote: Some("Bed 2 holds beans".into()) };
        assert_eq!(take(behind), Some((vec![bed, plain("❤️"), plain("🎉")], "[Image #6]".into())));
        assert_eq!(
            take("[Image #1] [Image #2] [react 👍]\nLook"),
            Some((vec![plain("👍")], "[Image #1] [Image #2] Look".into()))
        );
        for text in ["no reaction", "[react soon]", "say `[react 👍]` here", "```\n[react 👍]\n```", "[react 👍 later]"]
        {
            assert_eq!(take(text), None, "{text}");
        }
        for emoji in ROW {
            assert_eq!(find(emoji), Some(emoji));
        }
    }

    #[test]
    fn puts_reactions_beside_the_message_they_answer() {
        use Speaker::*;
        let thumb = [Reaction { emoji: "👍", quote: None }];
        let older = [Reaction { emoji: "🔥", quote: Some("Bed 1".into()) }];
        let reacts = |speaker, reactions| Turn { speaker, text: "", pictures: false, reactions, at: None };
        let mut turns = vec![
            turn(User, "What goes into bed 1?"),
            turn(Agent, "**Bed 1** gets peas."),
            turn(User, "And bed 2?"),
            reacts(Agent, &thumb),
            turn(Other, "Read plan.md"),
            turn(Agent, "Beans. Shall I write it down?"),
            reacts(User, &thumb),
            reacts(Agent, &thumb),
            reacts(User, &older),
        ];
        let placed = place(&turns);
        assert_eq!(placed.shown, HashMap::from([(5, "👍"), (2, "👍"), (1, "🔥")]));
        assert_eq!(placed.hidden, HashSet::from([3, 6, 7, 8]));
        turns.push(turn(Event, "[nucli] tab ab: finished"));
        turns.push(reacts(Agent, &thumb));
        let placed = place(&turns);
        assert_eq!(placed.shown.get(&2), Some(&"👍"));
        assert!(placed.hidden.contains(&10));
        assert_eq!(place(&[reacts(Agent, &thumb)]).hidden, HashSet::from([0]));
    }

    #[test]
    fn quotes_only_what_is_not_the_last_answer() {
        use Speaker::*;
        let turns = [turn(Agent, "## Bed 1\nPeas."), turn(User, "And bed 2?"), turn(Agent, "Beans.")];
        assert_eq!(aim(&turns, 2, "👍", false).written(), "[react 👍]");
        assert_eq!(aim(&turns, 2, "👍", true).written(), "[react 👍 \"Beans.\"]");
        let older = aim(&turns, 0, "👀", false);
        assert_eq!(older.written(), "[react 👀 \"Bed 1\"]");
        assert_eq!(target(&turns, User, older.quote.as_deref()), Some(0));
        assert!(gist(&"seedling ".repeat(20)).chars().count() <= QUOTE);
    }

    #[test]
    fn searches_emoji_by_name_and_shortcode() {
        let first = |query| search(query).first().map(|emoji| emoji.as_str());
        assert_eq!(first("rocket"), Some("🚀"));
        assert_eq!(first("Thumbs up"), Some("👍"));
        assert!(search("ok").iter().any(|emoji| emoji.as_str() == "👌"));
        assert!(search("").len() > 1000);
        assert!(search("zzzz").is_empty());
    }

    #[test]
    fn a_waiting_reaction_stays_on_its_message_and_leaves_once() {
        use Speaker::{Agent, Event, User};
        let at = |at, text| Turn { at: Some(at), ..turn(Agent, text) };
        let mut turns = vec![at(1, "Done.\n\nBed 1 is dug."), turn(User, "Go on"), at(2, "Done.\n\nBed 2 is dug.")];
        let mut buffer = Buffer::default();
        let none = Placed::default();
        let (kept, on) = buffer.choose(0, "🎉", &turns, &none).unwrap();
        assert!(on);
        assert_eq!(buffer.change(kept.clone(), on, &turns), [0]);
        assert_eq!(buffer.choose(0, "🎉", &turns, &none), Some((kept, false)));
        let (kept, on) = buffer.choose(0, "👍", &turns, &none).unwrap();
        buffer.change(kept, on, &turns);
        let (last, on) = buffer.choose(2, "🔥", &turns, &none).unwrap();
        buffer.change(last, on, &turns);

        let saved = serde_json::to_string(buffer.kept()).unwrap();
        let mut buffer = Buffer::default();
        buffer.set(serde_json::from_str(&saved).unwrap(), &[]);
        assert!(buffer.seats().is_empty());
        turns.push(at(3, "Bed 3 is next."));
        buffer.follow(&turns, &none);
        assert_eq!(buffer.seat(0), Some(Seat { row: 0, emoji: "👍", sent: false }));

        let leaving = buffer.leaving(&turns, false, false);
        let written: Vec<String> = leaving.iter().map(|(_, reaction)| reaction.written()).collect();
        assert_eq!(written, ["[react 👍 \"Done. Bed 1 is dug.\"]", "[react 🔥 \"Done.\"]"]);
        let reactions: Vec<Reaction> = leaving.iter().map(|(_, reaction)| reaction.clone()).collect();
        for (kept, _) in leaving {
            buffer.change(kept, true, &turns);
        }
        assert!(buffer.seat(0).unwrap().sent && buffer.leaving(&turns, false, false).is_empty());
        assert_eq!(buffer.leaving(&turns, false, true).len(), 2);
        let back = buffer.unsent(&reactions[1], &turns).unwrap();
        assert_eq!((back.emoji.as_str(), back.at, back.sent.as_deref()), ("🔥", Some(2), None));

        turns.push(Turn { reactions: &reactions, ..turn(Event, "[nucli] tab ab: finished") });
        let placed = place(&turns);
        assert_eq!(placed.shown, HashMap::from([(0, "👍"), (2, "🔥")]));
        assert!(placed.hidden.is_empty() && buffer.follow(&turns, &placed).len() == 2);
        assert!(buffer.kept().is_empty() && buffer.choose(0, "👍", &turns, &placed).is_none());
    }

    #[test]
    fn a_reaction_to_a_message_that_is_gone_leaves_only_from_an_unread_chat() {
        let turns = [turn(Speaker::Agent, "Bed 1 is dug.")];
        let mut buffer = Buffer::default();
        buffer.change(Kept::new("👍", &turns[0]), true, &turns);
        let written = |buffer: &Buffer, turns: &[Turn]| {
            buffer.leaving(turns, false, false).iter().map(|(_, reaction)| reaction.written()).collect::<Vec<_>>()
        };
        assert_eq!(written(&buffer, &turns), ["[react 👍]"]);
        assert_eq!(written(&buffer, &[]), ["[react 👍 \"Bed 1 is dug.\"]"]);
        buffer.drop_gone(&[]);
        assert!(buffer.kept().is_empty());
        let long = "Shall I write the plan of the garden down for bed 1 or for bed 2 as well?";
        buffer.change(Kept::new("👍", &turn(Speaker::Agent, long)), true, &[]);
        assert_eq!(written(&buffer, &[]), [format!("[react 👍 \"{long}\"]")]);
    }

    #[test]
    fn a_reaction_from_another_device_holds_only_an_emoji_and_first_words() {
        let kept = |emoji: &str, quote: &str| Kept { emoji: emoji.into(), quote: quote.into(), ..Default::default() };
        assert_eq!(kept("rm -rf", "Bed").checked(), None);
        assert_eq!(kept(":tada:", "Bed 1\"]\nDig").checked(), Some(kept("🎉", "Bed 1 Dig")));
        assert_eq!(kept("👍", "Bed\u{3} 1\u{9b}2 \u{1b}\u{7f}Dig").checked(), Some(kept("👍", "Bed 12 Dig")));
    }
}
