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

static LEARNED: std::sync::Mutex<Vec<Item>> = std::sync::Mutex::new(Vec::new());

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

pub fn commands(query: &str, agent: &str, skills: &[(String, String)], shown: Vec<Item>) -> Vec<Item> {
    let builtin = match agent {
        "codex" => CODEX,
        "gemini" => GEMINI,
        _ => &[],
    };
    let learned =
        if agent == "claude" { LEARNED.lock().map(|learned| learned.clone()).unwrap_or_default() } else { Vec::new() };
    let others = skills
        .iter()
        .map(|(name, detail)| Item { text: name.clone(), detail: detail.clone() })
        .chain(learned)
        .chain(builtin.iter().map(|(name, detail)| Item { text: name.to_string(), detail: detail.to_string() }));
    let mut items = shown;
    for item in ranked(query, others, false) {
        if items.len() < SHOWN && !items.iter().any(|known| known.text == item.text) {
            items.push(item);
        }
    }
    items
}

pub fn menu(lines: &[String], query: &str) -> Vec<Item> {
    let Some((top, bottom)) = crate::strip::input_rows(lines) else { return Vec::new() };
    let typed = lines[top + 1].trim_start().trim_start_matches(['>', '❯', '›']).trim();
    if typed != format!("/{query}") {
        return Vec::new();
    }
    let above = (0..top).rev().take_while(|&row| !lines[row].trim().is_empty()).last().unwrap_or(top);
    let below = (bottom + 1..lines.len()).take_while(|&row| !lines[row].trim().is_empty()).last().unwrap_or(bottom);
    let mut items = parse(&lines[above..top]);
    items.extend(parse(&lines[bottom + 1..=below]));
    if let Ok(mut learned) = LEARNED.lock() {
        learned.retain(|known| !items.iter().any(|item| item.text == known.text));
        learned.extend(items.iter().cloned());
    }
    items
}

fn parse(lines: &[String]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for line in lines {
        let text = line.trim_start().trim_start_matches(['>', '❯', '›']).trim();
        let command = text.strip_prefix('/').map(|rest| rest.split_once(char::is_whitespace).unwrap_or((rest, "")));
        if let Some((name, detail)) = command.filter(|(name, _)| !name.is_empty() && !name.contains('/')) {
            items.push(Item { text: name.to_string(), detail: detail.trim().to_string() });
        } else if let Some(item) = items.last_mut() {
            item.detail = format!("{} {text}", item.detail).trim().to_string();
        }
    }
    items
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
        let shown = vec![Item { text: "compact".into(), detail: "free context".into() }];
        assert_eq!(commands("comp", "claude", &skills, shown)[0].text, "compact");
        assert_eq!(commands("dep", "claude", &skills, Vec::new())[0].text, "deploy");
        assert_eq!(commands("diff", "codex", &[], Vec::new())[0].text, "diff");
        assert!(commands("x", "unknown", &[], Vec::new()).is_empty());
    }

    #[test]
    fn reads_the_agents_own_command_menu() {
        let rule = "─".repeat(40);
        let screen = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
        let above = screen(&format!(
            "earlier output\n\n ❯ /advisor          Let Claude consult a stronger model\n   /deep-research    [dynamic workflow] Deep research harness, fan-out\n                     searches and a cited report.\n{rule}\n❯ /adv\n{rule}\n  ⏵⏵ auto mode on (shift+tab to cycle)"
        ));
        let items = menu(&above, "adv");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], Item { text: "advisor".into(), detail: "Let Claude consult a stronger model".into() });
        assert_eq!(items[1].detail, "[dynamic workflow] Deep research harness, fan-out searches and a cited report.");
        assert!(menu(&above, "advi").is_empty());
        let below =
            screen(&format!("{rule}\n> /mo\n{rule}\n  /model    Set the AI model\n  /mobile   Show a QR code\n"));
        let items = menu(&below, "mo");
        assert_eq!(items.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(), ["model", "mobile"]);
        assert_eq!(commands("mob", "claude", &[], Vec::new())[0].text, "mobile");
    }
}
