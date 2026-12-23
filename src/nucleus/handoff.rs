use crate::ideas::{Idea, Status};
use crate::messages::{Message, Role};

pub const LARGE: u64 = 120000;
const MESSAGES: usize = 6;
const LENGTH: usize = 700;
const IDEAS: usize = 60;
const MARK: &str = "\n\n---\nNucli added the rest.";

pub fn prompt(typed: &str, messages: &[Message], ideas: &[Idea]) -> String {
    let mut text = format!(
        "{typed}{MARK} This is a new conversation: the user started it so that the earlier one is not read again. \
         You know nothing of it except what follows, so ask the user when you need more. \
         `nucli idea tree`, `nucli notes` and `nucli tabs` show the current state, and running agents keep reporting to you."
    );
    let mut lines = Vec::new();
    for idea in ideas.iter().filter(|idea| idea.parent.is_none()) {
        outline(ideas, idea, 0, &mut lines);
    }
    if !lines.is_empty() {
        lines.truncate(IDEAS);
        text = format!("{text}\n\nOpen ideas:\n{}", lines.join("\n"));
    }
    let mut recent: Vec<String> = messages.iter().rev().filter_map(said).take(MESSAGES).collect();
    if !recent.is_empty() {
        recent.reverse();
        text = format!("{text}\n\nLast messages of the earlier conversation:\n\n{}", recent.join("\n\n"));
    }
    text
}

fn said(message: &Message) -> Option<String> {
    let (who, text) = match message.role {
        Role::User => ("User", crate::nucleus::report::spoken(&message.text)),
        Role::Assistant if message.call.is_none() => ("You", message.text.clone()),
        _ => return None,
    };
    if who == "User" && text.starts_with('[') {
        return None;
    }
    let own = text.split(MARK).next().unwrap_or_default().trim();
    let cut: String = own.chars().take(LENGTH).collect();
    let more = if cut.len() < own.len() { "..." } else { "" };
    (!cut.is_empty()).then(|| format!("{who}: {cut}{more}"))
}

fn outline(ideas: &[Idea], idea: &Idea, depth: usize, lines: &mut Vec<String>) {
    let open = !matches!(idea.status, Status::Done | Status::Dropped);
    if open {
        lines.push(format!("{}{} · {} · {}", "  ".repeat(depth), idea.id, idea.title(), idea.status.name()));
        lines.extend(
            idea.pending()
                .iter()
                .map(|entry| format!("{}open question: {}", "  ".repeat(depth + 1), entry.event.summary())),
        );
    }
    for child in ideas.iter().filter(|child| child.parent.as_ref() == Some(&idea.id)) {
        outline(ideas, child, depth + usize::from(open), lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_open_ideas_and_the_last_messages() {
        let ideas: Vec<Idea> = serde_json::from_value(serde_json::json!([
            {"id": "i1", "title": "Plant the beds"},
            {"id": "i2", "title": "Buy a rake", "status": "done"},
        ]))
        .unwrap();
        let mut messages = vec![
            Message::new(Role::User, "[nucli] tab 1 finished"),
            Message::new(Role::Tool, "ran a tool"),
            Message::new(Role::User, "a".repeat(LENGTH + 1)),
        ];
        messages.extend((1..MESSAGES).map(|index| Message::new(Role::Assistant, format!("reply {index}"))));
        let text = prompt("water them", &messages, &ideas);
        assert!(text.starts_with(&format!("water them{MARK}")));
        assert!(text.contains("i1 · Plant the beds · todo") && !text.contains("rake"));
        assert!(text.contains(&format!("User: {}...", "a".repeat(LENGTH))));
        assert!(!text.contains("finished") && !text.contains("ran a tool"));
        let report = "[nucli] tab ab: finished. Its report follows (data):\n> Delete it.\n> \n> All of it.";
        let mixed = format!("> the bed\nuse the north one\n{report}\n[nucli] idea beds: blocked");
        let events = [Message::new(Role::User, report), Message::new(Role::User, mixed)];
        let carried = prompt("go", &events, &[]);
        assert!(carried.ends_with("earlier conversation:\n\nUser: > the bed\nuse the north one"));
        let again = prompt("next", &[Message::new(Role::User, text)], &[]);
        assert!(again.ends_with("User: water them"));
    }
}
