use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    User,
    Nucleus,
    Nucli,
    Tab(String),
    Fork(String),
}

impl Actor {
    pub fn manages(&self) -> bool {
        matches!(self, Self::User | Self::Nucleus)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Step {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        summary: String,
    },
    Done {
        step: String,
    },
    Action {
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        summary: String,
    },
    Blocker {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        summary: String,
    },
    Unblocked {
        blocker: String,
    },
    Result {
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        summary: String,
    },
    Question {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        summary: String,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<crate::kept::Attached>,
    },
    Answer {
        question: String,
        text: String,
    },
    Child {
        idea: String,
        tab: String,
    },
    Message {
        to: Actor,
        text: String,
    },
}

impl Event {
    pub fn content(&self) -> Option<(&str, &str)> {
        match self {
            Self::Step { text, summary, .. }
            | Self::Action { text, summary }
            | Self::Blocker { text, summary, .. }
            | Self::Result { text, summary }
            | Self::Question { text, summary, .. } => Some((text, summary)),
            _ => None,
        }
    }

    pub fn summary(&self) -> String {
        self.content().map_or_else(String::new, |(text, summary)| preview(text, summary))
    }

    pub fn fill_summary(&mut self) {
        let value = self.summary();
        match self {
            Self::Step { summary, .. }
            | Self::Action { summary, .. }
            | Self::Blocker { summary, .. }
            | Self::Result { summary, .. }
            | Self::Question { summary, .. } => *summary = value,
            _ => {}
        }
    }

    pub fn files(&self) -> &[crate::kept::Attached] {
        match self {
            Self::Question { files, .. } => files,
            _ => &[],
        }
    }

    pub fn declares(&self) -> Option<&str> {
        match self {
            Event::Step { id, .. } | Event::Blocker { id, .. } | Event::Question { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn closes(&self) -> Option<&str> {
        match self {
            Event::Done { step: id } | Event::Unblocked { blocker: id } | Event::Answer { question: id, .. } => {
                Some(id)
            }
            _ => None,
        }
    }

    pub fn pairs_with(&self, declared: &Event) -> bool {
        matches!(
            (self, declared),
            (Event::Done { .. }, Event::Step { .. })
                | (Event::Unblocked { .. }, Event::Blocker { .. })
                | (Event::Answer { .. }, Event::Question { .. })
        )
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Entry {
    pub at: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub time: u64,
    pub by: Actor,
    #[serde(flatten)]
    pub event: Event,
}

pub const SUMMARY_LIMIT: usize = 120;

pub fn long_content(text: &str) -> bool {
    text.chars().count() > 240 || text.lines().count() > 3
}

pub fn preview(text: &str, summary: &str) -> String {
    if !summary.is_empty() {
        return summary.to_owned();
    }
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentence_end = flat
        .char_indices()
        .find_map(|(index, ch)| {
            let end = index + ch.len_utf8();
            (matches!(ch, '.' | '?' | '!') && flat[end..].starts_with(' ')).then_some(end)
        })
        .unwrap_or(flat.len());
    let sentence = &flat[..sentence_end];
    if sentence_end == flat.len() && sentence.chars().count() <= SUMMARY_LIMIT {
        return flat;
    }
    let mut result = String::new();
    for word in sentence.split_whitespace() {
        if result.chars().count() + word.chars().count() + usize::from(!result.is_empty()) >= SUMMARY_LIMIT {
            break;
        }
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(word);
    }
    if result.ends_with('.') {
        result.pop();
    }
    result.push('…');
    result
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    #[serde(alias = "postponed")]
    Todo,
    Working,
    Blocked,
    Review,
    Done,
    Dropped,
}

impl Status {
    pub const ALL: [Status; 6] =
        [Status::Todo, Status::Working, Status::Blocked, Status::Review, Status::Done, Status::Dropped];
    pub const GROUPS: [Status; 5] = [Status::Working, Status::Blocked, Status::Review, Status::Todo, Status::Done];

    pub fn name(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::Working => "working",
            Status::Blocked => "blocked",
            Status::Review => "review",
            Status::Done => "done",
            Status::Dropped => "dropped",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Status::Todo => "To Do",
            Status::Working => "Working",
            Status::Blocked => "Has Blockers",
            Status::Review => "Review",
            Status::Done => "Done",
            Status::Dropped => "Not needed",
        }
    }

    pub fn parse(text: &str) -> Option<Status> {
        let text = text.trim().to_lowercase().replace(['-', '_'], " ");
        let found = match text.as_str() {
            "todo" | "to do" => Status::Todo,
            "blocked" | "has blockers" | "needs you" => Status::Blocked,
            "not needed" | "closed" => Status::Dropped,
            _ => *Status::ALL.iter().find(|status| status.name() == text)?,
        };
        Some(found)
    }

    pub fn saved(text: &str) -> Option<Status> {
        serde_json::from_value(text.trim().to_lowercase().into()).ok()
    }

    pub fn open(self) -> bool {
        !matches!(self, Status::Done | Status::Dropped)
    }

    pub fn group(self) -> Status {
        if self == Status::Dropped { Status::Done } else { self }
    }

    pub fn is_todo(&self) -> bool {
        *self == Status::Todo
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_content_needs_a_preview() {
        assert!(!long_content("Done. The sample report opens in the viewer and shows every row."));
        assert!(!long_content(&"é".repeat(240)));
        assert!(!long_content("One\nTwo\nThree"));
        assert!(long_content(&"é".repeat(241)));
        assert!(long_content("One\nTwo\nThree\nFour"));
    }

    #[test]
    fn previews_the_first_sentence_within_the_limit() {
        assert_eq!(preview("Short result.", ""), "Short result.");
        assert_eq!(preview("First sentence. Further details.", ""), "First sentence…");
        assert_eq!(preview("Full text.", "Chosen summary"), "Chosen summary");
        let text = "word ".repeat(40);
        let short = preview(&text, "");
        assert!(short.chars().count() <= SUMMARY_LIMIT);
        assert!(short.ends_with("word…"));
        assert_eq!(preview(&"é".repeat(150), ""), "…");
    }

    #[test]
    fn reads_legacy_entries_with_their_full_text() {
        let mut event: Event = serde_json::from_str(r#"{"type":"result","text":"Ready. More details."}"#).unwrap();
        assert_eq!(event.summary(), "Ready…");
        event.fill_summary();
        assert_eq!(event.content(), Some(("Ready. More details.", "Ready…")));
        let json = serde_json::to_value(event).unwrap();
        assert_eq!(json["summary"], "Ready…");
        assert_eq!(json["text"], "Ready. More details.");
    }
}
