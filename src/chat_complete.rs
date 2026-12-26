use crate::agent_kind::{Agent, AgentKind};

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

static LEARNED: std::sync::Mutex<Vec<(AgentKind, Item)>> = std::sync::Mutex::new(Vec::new());

pub fn token(text: &str, cursor: usize) -> Option<(usize, bool, &str)> {
    let before = text.get(..cursor)?;
    let word = before.rsplit(char::is_whitespace).next()?;
    let start = before.len() - word.len();
    if let Some(query) = word.strip_prefix('@') {
        return Some((start, true, query));
    }
    let query = word.strip_prefix('/').filter(|query| start == 0 && !query.contains('/'))?;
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

pub fn commands(query: &str, agent: Option<&Agent>, skills: &[(String, String)], shown: Vec<Item>) -> Vec<Item> {
    let builtin = agent.map_or(&[][..], |agent| agent.commands);
    let prefix = agent.map_or("", |agent| agent.skill_command);
    let learned: Vec<Item> = match agent.filter(|agent| agent.screen_menu) {
        Some(agent) => LEARNED
            .lock()
            .map(|learned| {
                learned.iter().filter(|(kind, _)| *kind == agent.kind).map(|(_, item)| item.clone()).collect()
            })
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let others = skills
        .iter()
        .map(|(name, detail)| Item { text: format!("{prefix}{name}"), detail: detail.clone() })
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

pub fn menu(lines: &[String], input: (usize, usize), agent: &Agent, query: &str) -> Vec<Item> {
    let (top, bottom) = input;
    let typed = lines[top + 1].trim_start().trim_start_matches(['>', '❯', '›']).trim();
    if typed != format!("/{query}") {
        return Vec::new();
    }
    let items = if agent.input_frame {
        listed(&lines[bottom + 1..])
    } else {
        let above = (0..top).rev().take_while(|&row| !lines[row].trim().is_empty()).last().unwrap_or(top);
        let below = (bottom + 1..lines.len()).take_while(|&row| !lines[row].trim().is_empty()).last().unwrap_or(bottom);
        let mut items = parse(&lines[above..top]);
        items.extend(parse(&lines[bottom + 1..=below]));
        items
    };
    if let Ok(mut learned) = LEARNED.lock() {
        learned.retain(|(kind, known)| *kind != agent.kind || !items.iter().any(|item| item.text == known.text));
        learned.extend(items.iter().map(|item| (agent.kind, item.clone())));
    }
    items
}

fn listed(lines: &[String]) -> Vec<Item> {
    lines
        .iter()
        .map_while(|line| {
            let text = line.trim_start().trim_start_matches('→').trim();
            let (name, detail) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
            let command = name.chars().all(|character| character.is_alphanumeric() || "-_:.".contains(character));
            (!name.is_empty() && command).then(|| Item { text: name.to_string(), detail: detail.trim().to_string() })
        })
        .collect()
}

fn parse(lines: &[String]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for line in lines {
        let text = line.trim_start().trim_start_matches(['>', '❯', '›']).trim();
        if text.starts_with("↑/↓ ") {
            break;
        }
        if text.starts_with(['↑', '↓']) {
            continue;
        }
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
        assert_eq!(token("/tmp/garden-marked.png", 22), None);
        assert_eq!(token("plain words", 11), None);
        assert_eq!(token("@a b", 4), None);
        for space in ['\u{a0}', '\u{202f}', '\u{2028}', '\u{3000}'] {
            let text = format!("(edited){space}@src");
            assert_eq!(token(&text, text.len()), Some((8 + space.len_utf8(), true, "src")));
        }
    }

    #[test]
    fn ranks_files_and_commands() {
        let list = vec!["src/main.rs".to_string(), "README.md".to_string(), "src/chat.rs".to_string()];
        assert_eq!(files("chat", &list)[0].text, "src/chat.rs");
        assert_eq!(files("", &list).len(), 3);
        let skills = vec![("deploy".to_string(), "ship it".to_string())];
        let shown = vec![Item { text: "compact".into(), detail: "free context".into() }];
        let (claude, codex) = (Some(AgentKind::Claude.agent()), Some(AgentKind::Codex.agent()));
        assert_eq!(commands("comp", claude, &skills, shown)[0].text, "compact");
        assert_eq!(commands("dep", claude, &skills, Vec::new())[0].text, "deploy");
        assert_eq!(commands("diff", codex, &[], Vec::new())[0].text, "diff");
        assert_eq!(commands("rewi", Some(AgentKind::Agy.agent()), &[], Vec::new())[0].text, "rewind");
        assert!(commands("x", None, &[], Vec::new()).is_empty());
    }

    #[test]
    fn reads_the_agents_own_command_menu() {
        let rule = "─".repeat(40);
        let screen = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
        let above = screen(&format!(
            "earlier output\n\n ❯ /advisor          Let Claude consult a stronger model\n   /deep-research    [dynamic workflow] Deep research harness, fan-out\n                     searches and a cited report.\n{rule}\n❯ /adv\n{rule}\n  ⏵⏵ auto mode on (shift+tab to cycle)"
        ));
        let claude = AgentKind::Claude.agent();
        let input = crate::strip::input_rows(&above).unwrap();
        let items = menu(&above, input, claude, "adv");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0], Item { text: "advisor".into(), detail: "Let Claude consult a stronger model".into() });
        assert_eq!(items[1].detail, "[dynamic workflow] Deep research harness, fan-out searches and a cited report.");
        assert!(menu(&above, input, claude, "advi").is_empty());
        let below =
            screen(&format!("{rule}\n> /mo\n{rule}\n  /model    Set the AI model\n  /mobile   Show a QR code\n"));
        let items = menu(&below, (0, 2), claude, "mo");
        assert_eq!(items.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(), ["model", "mobile"]);
        assert_eq!(commands("mob", Some(claude), &[], Vec::new())[0].text, "mobile");
    }

    #[test]
    fn reads_the_antigravity_menu_without_its_hints() {
        let rule = "─".repeat(90);
        let lines: Vec<String> = format!(
            "{rule}\n> /re\n{rule}\n> /resume  Browse conversations\n  /rewind  Rewind to a message\n  ↓ 3 more\n  ↑/↓ Navigate · enter Select · tab Complete\n                                            auto · Gemini Helium · high"
        )
        .lines()
        .map(str::to_string)
        .collect();
        let input = crate::strip::input_rows(&lines).unwrap();
        let items = menu(&lines, input, AgentKind::Agy.agent(), "re");
        let read: Vec<_> = items.iter().map(|item| (item.text.as_str(), item.detail.as_str())).collect();
        assert_eq!(read, [("resume", "Browse conversations"), ("rewind", "Rewind to a message")]);
    }

    #[test]
    fn reads_the_menu_under_the_pi_editor() {
        let rule = "─".repeat(60);
        let lines: Vec<String> = format!(
            "  Ponytail loaded: full\n\n{rule}\n/co\n{rule}\n→ copy           Copy last agent message to clipboard\n  compact        Manually compact the session context\n  scoped-models  Enable/disable models for Ctrl+P cycling\n  (1/39)\n/work/app\n0.0%/1.0M (auto)            qwen • medium"
        )
        .lines()
        .map(str::to_string)
        .collect();
        let pi = AgentKind::Pi.agent();
        let input = crate::strip::frame(&lines).unwrap();
        let items = menu(&lines, input, pi, "co");
        assert_eq!(
            items.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(),
            ["copy", "compact", "scoped-models"]
        );
        assert_eq!(items[1].detail, "Manually compact the session context");
        assert!(menu(&lines, input, pi, "c").is_empty());
        assert_eq!(commands("scoped", Some(pi), &[], Vec::new())[0].text, "scoped-models");
        assert!(
            commands("cop", Some(AgentKind::Claude.agent()), &[], Vec::new()).iter().all(|item| item.text != "copy")
        );
        let skills = vec![("ponytail".to_string(), "be lazy".to_string())];
        assert_eq!(commands("pony", Some(pi), &skills, Vec::new())[0].text, "skill:ponytail");
    }
}
