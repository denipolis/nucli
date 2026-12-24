use crate::strip;

const LONGEST: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Working {
    pub word: String,
    pub note: Option<String>,
    pub numbers: Option<String>,
}

impl Working {
    pub fn read(lines: &[String], doing: Option<&str>, thought: Option<&str>) -> Working {
        let line = strip::activity(lines).unwrap_or_default();
        let (subject, numbers) = match line.rsplit_once('(') {
            Some((subject, rest)) if !rest.trim_end().trim_end_matches(')').contains(')') => (subject, numbers(rest)),
            _ => (line.as_str(), None),
        };
        let subject = subject.trim().trim_end_matches(['…', '.']).trim_end();
        if subject.to_lowercase().contains("compacting") {
            return Working { word: format!("{subject}…"), note: None, numbers };
        }
        let doing = doing.unwrap_or("reasoning");
        let mut letters = doing.chars();
        let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
        let note = Some(subject.to_string())
            .filter(|subject| subject.contains(' '))
            .or_else(|| thought.map(String::from))
            .filter(|note| !note.eq_ignore_ascii_case(doing));
        Working { word: format!("{first}{}…", letters.as_str()), note, numbers }
    }
}

fn numbers(text: &str) -> Option<String> {
    let kept: Vec<&str> = text
        .trim_end()
        .trim_end_matches(')')
        .split(['·', '•'])
        .map(|part| part.trim().trim_start_matches(['↓', '↑']).trim_start())
        .filter(|part| strip::elapsed(part) || part.ends_with(" tokens"))
        .collect();
    (!kept.is_empty()).then(|| kept.join(" · "))
}

pub fn gist(thought: &str) -> Option<String> {
    let lines = || thought.lines().rev().map(str::trim).filter(|line| line.chars().any(char::is_alphanumeric));
    let heading = |line: &&str| line.len() > 4 && line.starts_with("**") && line.ends_with("**");
    let line = lines().find(heading).or_else(|| lines().next())?;
    let line = line.trim_start_matches(['#', '-', '>', ' ']).replace("**", "").replace('`', "");
    Some(line.chars().take(LONGEST).collect())
}

pub fn command_phrase(command: &str) -> &'static str {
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

pub fn tool_phrase(tool: &str, detail: &str) -> &'static str {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str, doing: Option<&str>, thought: Option<&str>) -> (String, Option<String>, Option<String>) {
        let working = Working::read(&[line.to_string()], doing, thought);
        (working.word, working.note, working.numbers)
    }

    fn shown(word: &str, note: Option<&str>, numbers: Option<&str>) -> (String, Option<String>, Option<String>) {
        (word.into(), note.map(String::from), numbers.map(String::from))
    }

    #[test]
    fn says_in_its_own_words_what_the_agent_does() {
        let line = "✻ Pondering… (6m 27s · ↓ 25.1k tokens · thought for 3s)";
        assert_eq!(read(line, None, None), shown("Reasoning…", None, Some("6m 27s · 25.1k tokens")));
        assert_eq!(
            read(line, Some("running tests"), Some("Let me count the beds.")),
            shown("Running tests…", Some("Let me count the beds."), Some("6m 27s · 25.1k tokens"))
        );
        assert_eq!(read("✻ Building… (esc to interrupt)", None, None), shown("Reasoning…", None, None));
        assert_eq!(read(" ⠙ Working", None, None), shown("Reasoning…", None, None));
        assert_eq!(read("", None, None), shown("Reasoning…", None, None));
    }

    #[test]
    fn keeps_the_subject_an_agent_gives_its_work() {
        let subject = shown("Reasoning…", Some("Watering the beds"), Some("12s"));
        assert_eq!(read("• Watering the beds (12s • esc to interrupt)", None, Some("older")), subject);
        assert_eq!(
            read("✻ Watering the beds (north)… (12s)", None, None),
            shown("Reasoning…", Some("Watering the beds (north)"), Some("12s"))
        );
        assert_eq!(
            read("• Reading files (12s)", Some("reading files"), None),
            shown("Reading files…", None, Some("12s"))
        );
        assert_eq!(
            read("✻ Compacting conversation… (3s)", Some("running tests"), Some("older")),
            shown("Compacting conversation…", None, Some("3s"))
        );
    }

    #[test]
    fn takes_the_heading_or_the_last_line_of_a_thought() {
        assert_eq!(gist("**Counting beds**\n\nThere are three.").as_deref(), Some("Counting beds"));
        assert_eq!(gist("First.\n- Then `water` them.\n```").as_deref(), Some("Then water them."));
        assert_eq!(gist("  \n"), None);
        assert_eq!(gist(&"ё".repeat(900)).map(|line| line.chars().count()), Some(LONGEST));
    }
}
