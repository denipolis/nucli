use std::time::Duration;

use crate::ideas::Need;
use crate::messages::Role;
use crate::session::Session;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerState {
    Working,
    Idle,
    Closed,
}

pub(super) struct Worker {
    pub name: String,
    pub state: WorkerState,
    pub action: Option<String>,
    pub ago: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Attention,
    Working,
    Idle,
    Done,
}

pub(super) fn ago(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        _ => format!("{}h ago", seconds / 3600),
    }
}

pub(super) fn state_of(session: &Session) -> WorkerState {
    match (session.is_running(), session.working()) {
        (false, _) => WorkerState::Closed,
        (true, true) => WorkerState::Working,
        (true, false) => WorkerState::Idle,
    }
}

pub(super) fn phrase(role: Role, text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line: String = line.chars().take(90).collect();
    let (tool, rest) = line.split_once(' ').unwrap_or((&line, ""));
    Some(match role {
        Role::User => "reading a message".to_string(),
        Role::Assistant => format!("replying: {line}"),
        Role::Tool => {
            let verb = match tool {
                "Edit" | "MultiEdit" | "NotebookEdit" => "editing",
                "Write" => "writing",
                "Read" => "reading",
                "Bash" => "running",
                "Grep" | "Glob" => "searching",
                "WebFetch" | "WebSearch" => "browsing",
                "Task" | "Agent" => "delegating",
                _ => return Some(format!("using {line}")),
            };
            if rest.is_empty() { verb.to_string() } else { format!("{verb} {rest}") }
        }
    })
}

pub(super) fn latest(session: &Session) -> Option<String> {
    let message = session.chat.messages.last()?;
    phrase(message.role, &message.text)
}

pub(super) fn agent_name(session: &Session) -> String {
    let name = session.agent.map(|kind| kind.agent().name).or(session.profile.as_deref()).unwrap_or("The agent");
    name.split_whitespace().next().unwrap_or(name).to_string()
}

fn more(count: usize, what: &str) -> String {
    if count > 1 { format!(" (+{} more{what})", count - 1) } else { String::new() }
}

pub(super) fn headline(needs: &[Need], workers: &[Worker], done: bool) -> (Tone, String) {
    if let Some(first) = needs.first() {
        let text = first.text();
        let line = match first {
            Need::Agent { .. } => text,
            Need::Question { .. } => format!("Needs your decision: {text}"),
            Need::Blocker { .. } => format!("Blocked: {text}"),
        };
        return (Tone::Attention, format!("{line}{}", more(needs.len(), "")));
    }
    let working: Vec<&Worker> = workers.iter().filter(|worker| worker.state == WorkerState::Working).collect();
    if let Some(worker) = working.first() {
        let since = worker.ago.map(ago);
        let line = match (worker.action.as_deref(), since) {
            (Some(action), Some(since)) => format!("{} is {action}, {since}", worker.name),
            (Some(action), None) => format!("{} is {action}", worker.name),
            (None, Some(since)) => format!("{} is working, last output {since}", worker.name),
            (None, None) => format!("{} is working", worker.name),
        };
        return (Tone::Working, format!("{line}{}", more(working.len(), " working")));
    }
    if let Some(worker) = workers.iter().find(|worker| worker.state == WorkerState::Idle) {
        let since = worker.ago.map(|elapsed| format!(", last output {}", ago(elapsed))).unwrap_or_default();
        return (Tone::Idle, format!("{} is idle{since}", worker.name));
    }
    if done {
        return (Tone::Done, "Done".into());
    }
    (Tone::Idle, "No agent works on it".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{Actor, Entry, Event, Idea};

    fn worker(name: &str, state: WorkerState, action: Option<&str>, seconds: u64) -> Worker {
        Worker { name: name.into(), state, action: action.map(String::from), ago: Some(Duration::from_secs(seconds)) }
    }

    #[test]
    fn words_the_time_since_the_last_action() {
        assert_eq!(ago(Duration::from_secs(12)), "12s ago");
        assert_eq!(ago(Duration::from_secs(185)), "3m ago");
        assert_eq!(ago(Duration::from_secs(7300)), "2h ago");
    }

    #[test]
    fn says_what_is_going_on_now() {
        let none = headline(&[], &[], false);
        assert_eq!(none, (Tone::Idle, "No agent works on it".into()));
        assert_eq!(headline(&[], &[], true), (Tone::Done, "Done".into()));
        let busy = [worker("Claude", WorkerState::Working, Some("editing src/main.rs"), 12)];
        assert_eq!(headline(&[], &busy, false), (Tone::Working, "Claude is editing src/main.rs, 12s ago".into()));
        let two = [busy.into_iter().next().unwrap(), worker("Codex", WorkerState::Working, None, 3)];
        assert!(headline(&[], &two, false).1.ends_with("(+1 more working)"));
        let idle = [worker("Claude", WorkerState::Idle, None, 300)];
        assert_eq!(headline(&[], &idle, false).1, "Claude is idle, last output 5m ago");
        let closed = [worker("Claude", WorkerState::Closed, None, 0)];
        assert_eq!(headline(&[], &closed, false).1, "No agent works on it");
    }

    #[test]
    fn puts_what_needs_the_user_before_everything_else() {
        let blocked = Idea {
            id: "work".into(),
            log: vec![
                Entry {
                    at: 1,
                    time: 0,
                    by: Actor::Nucleus,
                    event: Event::Blocker { id: "key".into(), text: "No key".into() },
                },
                Entry {
                    at: 2,
                    time: 0,
                    by: Actor::Nucleus,
                    event: Event::Question {
                        id: "q".into(),
                        text: "Which db?".into(),
                        options: Vec::new(),
                        about: None,
                    },
                },
            ],
            ..Default::default()
        };
        let ideas = [blocked];
        let family: Vec<&Idea> = ideas.iter().collect();
        let needs = crate::ideas::needs(&ideas, &family, |_| false);
        let busy = [worker("Claude", WorkerState::Working, None, 1)];
        assert_eq!(
            headline(&needs, &busy, false),
            (Tone::Attention, "Needs your decision: Which db? (+1 more)".into())
        );
        let only: Vec<_> = needs.into_iter().skip(1).collect();
        assert_eq!(headline(&only, &busy, false), (Tone::Attention, "Blocked: No key".into()));
    }

    #[test]
    fn words_the_latest_action_of_an_agent() {
        assert_eq!(phrase(Role::Tool, "Edit src/file-9.rs").as_deref(), Some("editing src/file-9.rs"));
        assert_eq!(phrase(Role::Tool, "Bash cargo test\nmore").as_deref(), Some("running cargo test"));
        assert_eq!(phrase(Role::Tool, "Read a.rs").as_deref(), Some("reading a.rs"));
        assert_eq!(
            phrase(Role::Tool, "mcp__chrome__navigate https://a.b").as_deref(),
            Some("using mcp__chrome__navigate https://a.b")
        );
        assert_eq!(phrase(Role::Assistant, "Done with it.").as_deref(), Some("replying: Done with it."));
        assert_eq!(phrase(Role::User, "fix it").as_deref(), Some("reading a message"));
        assert_eq!(phrase(Role::Tool, "  \n"), None);
    }
}
