use std::collections::{HashMap, HashSet};

use emojis::{Emoji, EmojiVersion, Group};
use gpui::{Div, ParentElement, Pixels, Styled, div};

use crate::markdown::image_tags;
use crate::viz::{closing_fence, fence};

pub const ROW: [&str; 8] = ["👍", "❤️", "🔥", "🎉", "😂", "🤔", "👀", "👎"];

const OPEN: &str = "[react ";
const QUOTE: usize = 40;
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
            quote => Some(gist(quote.strip_prefix('"')?.strip_suffix('"')?)).filter(|quote| !quote.is_empty()),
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

pub fn gist(text: &str) -> String {
    let line = text.lines().find(|line| line.chars().any(char::is_alphanumeric)).unwrap_or_default();
    let line = line.replace(['"', '[', ']', '`', '*', '#'], "");
    let mut out = String::new();
    for word in line.split_whitespace() {
        if !out.is_empty() && out.chars().count() + word.chars().count() >= QUOTE {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().take(QUOTE));
    }
    out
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
}

impl Turn<'_> {
    fn empty(&self) -> bool {
        self.text.is_empty() && !self.pictures
    }
}

pub fn target(turns: &[Turn], from: Speaker, quote: Option<&str>) -> Option<usize> {
    let to = if from == Speaker::User { Speaker::Agent } else { Speaker::User };
    let mut before = turns.iter().enumerate().rev().filter(|(_, turn)| !turn.empty() && turn.speaker == to);
    match quote {
        Some(quote) => before.find(|(_, turn)| gist(turn.text).starts_with(quote)),
        None => before.next(),
    }
    .map(|(index, _)| index)
}

pub fn aim(turns: &[Turn], index: usize, emoji: &'static str, running: bool) -> Reaction {
    let last = !running && target(turns, Speaker::User, None) == Some(index);
    let quote = turns.get(index).filter(|_| !last).map(|turn| gist(turn.text)).filter(|quote| !quote.is_empty());
    Reaction { emoji, quote }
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
        Turn { speaker, text, pictures: false, reactions: &[] }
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
        let reacts = |speaker, reactions| Turn { speaker, text: "", pictures: false, reactions };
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
}
