use super::{Act, MARK, OPENING, WORDS, from_user, report};

const QUOTE: &str = "> ";

pub fn headlines(text: &str) -> impl Iterator<Item = &str> {
    let mut quoting = false;
    text.lines().filter(move |line| {
        let marked = line.contains(MARK) || line.contains(WORDS);
        quoting = line.starts_with("[nucli]") && marked || quoting && line.starts_with(QUOTE);
        !(quoting && line.starts_with(QUOTE))
    })
}

pub struct Event {
    pub acts: Vec<Act>,
    pub reports: Vec<Act>,
    pub acts_first: bool,
}

impl Event {
    pub fn said(&self) -> impl Iterator<Item = (usize, &Act, &str)> {
        let mut next = 0;
        self.acts.iter().filter_map(move |act| {
            let text = act.text.as_deref()?;
            let first = next;
            next += text.lines().count();
            Some((first, act, text))
        })
    }
}

pub fn event(text: &str) -> Option<Event> {
    let told = text.starts_with("[nucli]");
    if !told && !text.starts_with(OPENING) {
        return None;
    }
    let (acts, rest) = from_user(text);
    if !told && acts.is_empty() {
        return None;
    }
    let asked = unasked(&rest);
    let reports = headlines(&asked)
        .filter(|line| line.starts_with("[nucli]"))
        .map(|line| Act { text: spoken_in(&asked, line), ..report(line) })
        .collect();
    Some(Event { acts_first: text.lines().next() != rest.lines().next(), acts, reports })
}

fn spoken_in(text: &str, line: &str) -> Option<String> {
    line.contains(WORDS).then_some(())?;
    let words = text[text.find(line)? + line.len()..].trim_start_matches('\n').lines();
    let words: Vec<&str> = words.map_while(|line| line.strip_prefix('>')).map(|line| line.trim_start()).collect();
    Some(words.join("\n")).filter(|words| !words.is_empty())
}

fn unasked(text: &str) -> String {
    let mut text = text.to_string();
    while let Some(start) = text.find(". Answer it with `nucli idea answer ") {
        let end = text[start..].find('\n').map_or(text.len(), |end| start + end);
        let options = text[..start].rfind(" (options: ").filter(|_| text[..start].ends_with(')'));
        text.replace_range(options.unwrap_or(start)..end, "");
    }
    text
}
