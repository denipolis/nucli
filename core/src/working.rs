use crate::strip;

const LONGEST: usize = 480;
const LINES: usize = 6;
const REASONING: &str = "Reasoning…";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Working {
    pub word: String,
    pub note: Option<String>,
    pub thought: Option<String>,
    pub numbers: Option<String>,
    spun: Option<String>,
}

impl Working {
    pub fn hold<T: PartialEq>(&mut self, turn: T, held: &mut Option<(T, String)>) {
        if let Some(word) = self.spun.clone() {
            *held = Some((turn, word));
        } else if self.word == REASONING {
            self.word = held.as_ref().filter(|(of, _)| *of == turn).map(|(_, word)| word.clone()).unwrap_or_default();
        }
    }

    pub fn read(lines: &[String], doing: Option<&str>, thought: Option<&str>, reasons: bool) -> Working {
        let line = strip::activity(lines).filter(|line| !strip::retrying(line)).unwrap_or_default();
        let (subject, numbers) = match line.rsplit_once('(') {
            Some((subject, rest)) if !rest.trim_end().trim_end_matches(')').contains(')') => (subject, numbers(rest)),
            _ => (line.as_str(), None),
        };
        let subject = subject.trim().trim_end_matches(['…', '.']).trim_end();
        if subject.to_lowercase().contains("compacting") {
            return Working { word: format!("{subject}…"), note: None, thought: None, numbers, spun: None };
        }
        let spun = (!subject.is_empty() && strip::claude_spins(lines)).then(|| format!("{}…", capital(subject)));
        let tool = doing;
        let doing = doing.unwrap_or("reasoning");
        let subject = Some(subject).filter(|subject| subject.contains(' ') && !subject.eq_ignore_ascii_case(doing));
        let (note, heading) = if reasons { (None, subject) } else { (subject, None) };
        let thought = match (heading, thought) {
            (Some(heading), Some(thought)) if thought.starts_with(heading) => Some(thought),
            (heading, thought) => heading.or(thought),
        };
        Working {
            word: spun.clone().filter(|_| tool.is_none()).unwrap_or_else(|| format!("{}…", capital(doing))),
            note: note.filter(|_| tool.is_some() || spun.is_none()).map(String::from),
            thought: thought.map(String::from),
            numbers,
            spun,
        }
    }
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}", letters.as_str())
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
    let heading = |line: &&str| line.len() > 4 && line.starts_with("**") && line.ends_with("**");
    let lines: Vec<&str> =
        thought.lines().map(str::trim).filter(|line| line.chars().any(char::is_alphanumeric)).collect();
    let section = &lines[lines.iter().rposition(heading).unwrap_or(0)..];
    let mut room = LONGEST;
    let kept = section.iter().rev().take(LINES).take_while(|line| {
        let fits = room == LONGEST || line.chars().count() <= room;
        room = room.saturating_sub(line.chars().count());
        fits
    });
    let text = section[section.len() - kept.count()..]
        .iter()
        .map(|line| line.trim_start_matches(['#', '>', ' ']).replace("**", "").replace('`', ""))
        .collect::<Vec<_>>()
        .join("\n");
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => Some(format!("{}…", text[..end].trim_end())),
        None => Some(text).filter(|text| !text.is_empty()),
    }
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
        let working = Working::read(&[line.to_string()], doing, thought, false);
        assert_eq!(working.thought.as_deref(), thought.filter(|_| !working.word.starts_with("Compacting")));
        (working.word, working.note, working.numbers)
    }

    fn shown(word: &str, note: Option<&str>, numbers: Option<&str>) -> (String, Option<String>, Option<String>) {
        (word.into(), note.map(String::from), numbers.map(String::from))
    }

    #[test]
    fn says_in_its_own_words_what_the_agent_does() {
        let line = "✻ Pondering… (6m 27s · ↓ 25.1k tokens · thought for 3s)";
        assert_eq!(read(line, None, None), shown("Pondering…", None, Some("6m 27s · 25.1k tokens")));
        assert_eq!(
            read(line, Some("running tests"), Some("Let me count the beds.")),
            shown("Running tests…", None, Some("6m 27s · 25.1k tokens"))
        );
        assert_eq!(read("✻ Building… (esc to interrupt)", None, None), shown("Building…", None, None));
        assert_eq!(read(" ⠙ Working", None, None), shown("Reasoning…", None, None));
        assert_eq!(read("", None, None), shown("Reasoning…", None, None));
    }

    #[test]
    fn keeps_the_to_do_an_agent_works_on() {
        let line = "✻ Watering the beds (north)… (12s)";
        assert_eq!(read(line, None, Some("Dry soil.")), shown("Watering the beds (north)…", None, Some("12s")));
        assert_eq!(
            read(line, Some("running tests"), None),
            shown("Running tests…", Some("Watering the beds (north)"), Some("12s"))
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
    fn holds_the_word_of_claude_for_the_turn() {
        let mut held = None;
        let mut word = |line: &str, doing: Option<&str>, turn: u8| {
            let mut working = Working::read(&[line.to_string()], doing, None, false);
            working.hold(turn, &mut held);
            working.word
        };
        assert_eq!(word("", None, 1), "");
        assert_eq!(word("✻ Pondering… (3s)", None, 1), "Pondering…");
        assert_eq!(word("", None, 1), "Pondering…");
        assert_eq!(word("", Some("reading files"), 1), "Reading files…");
        assert_eq!(word("✻ Sprouting… (4s)", Some("reading files"), 1), "Reading files…");
        assert_eq!(word("", None, 1), "Sprouting…");
        assert_eq!(word("", None, 2), "");
    }

    #[test]
    fn takes_a_subject_that_heads_the_reasoning_as_the_thought() {
        let read = |thought| {
            let line = "• Counting beds (12s • esc to interrupt)".to_string();
            let working = Working::read(&[line], None, thought, true);
            assert_eq!((working.word.as_str(), working.note), ("Reasoning…", None));
            working.thought
        };
        assert_eq!(read(None).as_deref(), Some("Counting beds"));
        assert_eq!(read(Some("Watering\nDry.")).as_deref(), Some("Counting beds"));
        assert_eq!(read(Some("Counting beds\nThree.")).as_deref(), Some("Counting beds\nThree."));
    }

    #[test]
    fn takes_the_end_of_a_thought() {
        assert_eq!(gist("**Soil**\n\nDry.\n\n**Counting beds**\n\nThree.").as_deref(), Some("Counting beds\nThree."));
        assert_eq!(gist("First.\n- Then `water` them.\n```").as_deref(), Some("First.\n- Then water them."));
        assert_eq!(gist("1\n2\n3\n4\n5\n6\n7\n8").as_deref(), Some("3\n4\n5\n6\n7\n8"));
        assert_eq!(gist(&format!("{}\nDry.", "a".repeat(LONGEST))).as_deref(), Some("Dry."));
        assert_eq!(gist("  \n"), None);
        assert_eq!(gist(&"ё".repeat(900)).map(|line| line.chars().count()), Some(LONGEST + 1));
    }
}
