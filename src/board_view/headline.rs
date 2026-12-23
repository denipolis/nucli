use std::time::Duration;

use crate::ideas::Need;
use crate::messages::{Message, Role};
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

fn command_phrase(command: &str) -> &'static str {
    let words: Vec<_> = command
        .split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | ';' | '&' | '|' | '(' | ')' | '='))
        .collect();
    if words.iter().any(|word| matches!(*word, "test" | "tests" | "pytest" | "jest" | "vitest" | "cargo-nextest")) {
        "running tests"
    } else if words.iter().any(|word| matches!(*word, "build" | "compile")) {
        "building"
    } else if words.iter().any(|word| matches!(*word, "clippy" | "lint" | "check" | "fmt")) {
        "checking code"
    } else if words.contains(&"gh") && words.contains(&"run") {
        "checking CI"
    } else if words.contains(&"git") {
        "checking changes"
    } else if words.iter().any(|word| matches!(*word, "rg" | "grep" | "find")) {
        "searching files"
    } else {
        "running a command"
    }
}

fn tool_phrase(tool: &str, detail: &str) -> &'static str {
    match tool.to_ascii_lowercase().as_str() {
        "apply_patch" | "edit" | "multiedit" | "notebookedit" | "edit_file" | "replace" => "editing files",
        "write" | "write_file" | "write_to_file" => "writing files",
        "read" | "read_file" => "reading files",
        "bash" | "exec" | "exec_command" | "shell" | "run_shell_command" | "run_command" => command_phrase(detail),
        "grep" | "glob" | "search" => "searching files",
        "webfetch" | "websearch" | "web_search" | "search_web" | "web.run" => "browsing",
        "task" | "agent" | "spawn_agent" | "invoke_subagent" => "delegating work",
        "update_plan" | "todowrite" => "updating the plan",
        _ => "using a tool",
    }
}

pub(super) fn phrase(message: &Message) -> Option<&'static str> {
    if let Some(call) = &message.call {
        return Some(tool_phrase(&call.name, &call.detail));
    }
    let line = message.text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(match message.role {
        Role::User if crate::messages::command(line) == Some(crate::messages::Command::Shell) => {
            command_phrase(crate::messages::bare(line))
        }
        Role::User => "reading a message",
        Role::Assistant => "replying",
        Role::Tool => {
            let (tool, detail) = line.split_once(' ').unwrap_or((line, ""));
            tool_phrase(tool, detail)
        }
    })
}

pub(super) fn latest(session: &Session) -> Option<String> {
    session.chat.messages.iter().rev().find_map(phrase).map(str::to_owned)
}

pub(super) fn doing(session: &Session) -> Option<String> {
    session.working().then(|| latest(session)).flatten()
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
            Need::Question { .. } => "Question awaiting your answer".into(),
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
                    event: Event::Blocker { summary: String::new(), id: "key".into(), text: "No key".into() },
                },
                Entry {
                    at: 2,
                    time: 0,
                    by: Actor::Nucleus,
                    event: Event::Question {
                        summary: String::new(),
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
        assert_eq!(headline(&needs, &busy, false), (Tone::Attention, "Question awaiting your answer (+1 more)".into()));
        let only: Vec<_> = needs.into_iter().skip(1).collect();
        assert_eq!(headline(&only, &busy, false), (Tone::Attention, "Blocked: No key".into()));
    }

    #[test]
    fn words_the_latest_action_of_an_agent() {
        let phrase = |role, text| super::phrase(&Message::new(role, text));
        assert_eq!(phrase(Role::Tool, "Edit src/file-9.rs"), Some("editing files"));
        assert_eq!(phrase(Role::Tool, "Bash cargo test\nmore"), Some("running tests"));
        assert_eq!(phrase(Role::Tool, "Read a.rs"), Some("reading files"));
        assert_eq!(phrase(Role::Tool, "mcp__chrome__navigate https://a.b"), Some("using a tool"));
        assert_eq!(phrase(Role::Assistant, "Done with it."), Some("replying"));
        assert_eq!(phrase(Role::User, "fix it"), Some("reading a message"));
        assert_eq!(phrase(Role::Tool, "  \n"), None);
        let call = crate::messages::Call {
            name: "exec_command".into(),
            detail: "cargo test --workspace".into(),
            ..Default::default()
        };
        assert_eq!(super::phrase(&Message { call: Some(call), ..Message::new(Role::Tool, "") }), Some("running tests"));
    }
}
