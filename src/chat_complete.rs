#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub text: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub start: usize,
    pub end: usize,
    pub file: bool,
    pub items: Vec<Item>,
    pub selected: usize,
}

const SHOWN: usize = 8;

const CLAUDE: &[(&str, &str)] = &[
    ("add-dir", "add a working folder"),
    ("agents", "manage subagents"),
    ("clear", "start a new conversation"),
    ("compact", "summarize the conversation to free context"),
    ("config", "open the settings"),
    ("context", "show what fills the context"),
    ("cost", "show the session's cost"),
    ("doctor", "check the installation"),
    ("export", "export the conversation"),
    ("help", "list the commands"),
    ("hooks", "manage hooks"),
    ("init", "write a CLAUDE.md for this project"),
    ("mcp", "manage MCP servers"),
    ("memory", "edit the memory files"),
    ("model", "choose the model"),
    ("permissions", "manage tool permissions"),
    ("resume", "resume a conversation"),
    ("review", "review a pull request"),
    ("rewind", "go back to an earlier point"),
    ("status", "show the version, model and account"),
    ("usage", "show the plan's usage limits"),
    ("exit", "quit"),
];

const CODEX: &[(&str, &str)] = &[
    ("model", "choose the model and reasoning"),
    ("approvals", "choose what runs without asking"),
    ("review", "review the current changes"),
    ("new", "start a new conversation"),
    ("init", "write an AGENTS.md for this project"),
    ("compact", "summarize the conversation to free context"),
    ("diff", "show the git diff"),
    ("mention", "mention a file"),
    ("status", "show the session's settings and usage"),
    ("mcp", "list the MCP tools"),
    ("quit", "quit"),
];

const GEMINI: &[(&str, &str)] = &[
    ("help", "list the commands"),
    ("clear", "clear the screen and the context"),
    ("compress", "summarize the conversation to free context"),
    ("chat", "save and resume conversations"),
    ("memory", "manage the memory"),
    ("stats", "show the session's usage"),
    ("tools", "list the tools"),
    ("mcp", "list the MCP servers"),
    ("quit", "quit"),
];

pub fn token(text: &str, cursor: usize) -> Option<(usize, bool, &str)> {
    let before = text.get(..cursor)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |index| index + 1);
    let word = &before[start..];
    if let Some(query) = word.strip_prefix('@') {
        return Some((start, true, query));
    }
    let query = word.strip_prefix('/').filter(|_| start == 0)?;
    Some((start, false, query))
}

fn ranked(query: &str, candidates: impl Iterator<Item = Item>, path: bool) -> Vec<Item> {
    let mut scored: Vec<(i32, Item)> = candidates
        .filter_map(|item| {
            if query.is_empty() {
                return Some((0, item));
            }
            let score =
                if path { crate::fuzzy::score_path(query, &item.text) } else { crate::fuzzy::score(query, &item.text) };
            score.map(|(score, _)| (score, item))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.text.len().cmp(&b.1.text.len())));
    scored.into_iter().take(SHOWN).map(|(_, item)| item).collect()
}

pub fn files(query: &str, files: &[String]) -> Vec<Item> {
    ranked(query, files.iter().map(|file| Item { text: file.clone(), detail: String::new() }), true)
}

pub fn commands(query: &str, agent: &str, skills: &[(String, String)]) -> Vec<Item> {
    let builtin = match agent {
        "claude" => CLAUDE,
        "codex" => CODEX,
        "gemini" => GEMINI,
        _ => &[],
    };
    let all = skills
        .iter()
        .map(|(name, detail)| Item { text: name.clone(), detail: detail.clone() })
        .chain(builtin.iter().map(|(name, detail)| Item { text: name.to_string(), detail: detail.to_string() }));
    ranked(query, all, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_word_being_completed() {
        assert_eq!(token("look at @src/ma", 15), Some((8, true, "src/ma")));
        assert_eq!(token("@", 1), Some((0, true, "")));
        assert_eq!(token("/comp", 5), Some((0, false, "comp")));
        assert_eq!(token("say /comp", 9), None);
        assert_eq!(token("plain words", 11), None);
        assert_eq!(token("@a b", 4), None);
    }

    #[test]
    fn ranks_files_and_commands() {
        let list = vec!["src/main.rs".to_string(), "README.md".to_string(), "src/chat.rs".to_string()];
        assert_eq!(files("chat", &list)[0].text, "src/chat.rs");
        assert_eq!(files("", &list).len(), 3);
        let skills = vec![("deploy".to_string(), "ship it".to_string())];
        let found = commands("comp", "claude", &skills);
        assert_eq!(found[0].text, "compact");
        assert_eq!(commands("dep", "claude", &skills)[0].text, "deploy");
        assert!(commands("x", "unknown", &[]).is_empty());
    }
}
