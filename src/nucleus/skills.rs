use std::io;
use std::path::{Path, PathBuf};

use crate::agent_kind::AGENTS;
use crate::agents::AgentKind;
use crate::settings::{Feature, NucleusSettings};

pub const START_AGENTS: &str = "nucli-start-agents";
pub const AGENT_EVENTS: &str = "nucli-agent-events";
pub const IDEAS: &str = "nucli-ideas";
pub const REVIEW: &str = "nucli-review";
pub const NOTES: &str = "nucli-notes";

pub const VISUALIZATION: &str = "nucli-visualization";
pub const VISUALIZATION_BODY: &str = include_str!("skills/visualization.md");
pub const CHAT_CUE: &str = "For charts, flowcharts, diagrams, tables, mockups, reports, images or videos in Nucli chat, run `nucli help nucli-visualization`. React in Nucli chat with a line like `[react 👍]`, any emoji: it shows on the user's last message. When a reply would only say ok, noted, done or thanks, reply with that line alone, without words. The user's reactions, to your last message or the one quoted, come in front of the next message or `[nucli]` line; 👍 on a question means yes. Act on a yes, but never answer or mention a reaction.";
pub const REACT_CUE: &str = "React in Nucli chat with a line like `[react 👍]`, any emoji: it shows on the user's last message. When a reply would only say ok, noted, done or thanks, reply with that line alone, without words. The user's reactions, to your last message or the one quoted, come in front of the next message or `[nucli]` line; 👍 on a question means yes. Act on a yes, but never answer or mention a reaction.";
const VISUALIZATION_EXAMPLES: &str = include_str!("skills/visualization-examples.md");

pub fn visualization_help(examples: bool) -> String {
    if examples { format!("{VISUALIZATION_BODY}\n{VISUALIZATION_EXAMPLES}") } else { VISUALIZATION_BODY.into() }
}

const PREFIX: &str = "nucli-";
const OWNER: &str = "\n  generator: nucli\n";
const SIGNATURE: &str = "# Nucleus\n\nYou are the Nucleus of the Nucli workspace";
const INSTRUCTION_FILES: [&str; 4] = ["AGENTS.md", "CLAUDE.md", "GEMINI.md", "QWEN.md"];

const CORE: &str = include_str!("skills/core.md");

pub struct Skill {
    pub name: &'static str,
    pub description: &'static str,
    pub when: &'static str,
    body: &'static str,
}

pub const SKILLS: [Skill; 6] = [
    Skill {
        name: START_AGENTS,
        description: "Decide between a new agent and a running one, choose its profile, model, effort, project and worktree, and word its brief. Use before every nucli new and nucli send.",
        when: "before every `nucli new` and `nucli send`.",
        body: include_str!("skills/start-agents.md"),
    },
    Skill {
        name: AGENT_EVENTS,
        description: "Handle a [nucli] line about an agent tab (finished, waiting, usage limit, cut by an error, exited, the user did not answer), and land or close tabs. Use whenever a [nucli] tab line arrives.",
        when: "a `[nucli]` line about a tab arrives, or you land or close one.",
        body: include_str!("skills/agent-events.md"),
    },
    Skill {
        name: IDEAS,
        description: "Track work as ideas - the plan, steps, statuses, results, questions and the user's checks. Use when you change or answer on an idea, or a [nucli] line is about one.",
        when: "you build the plan, change or answer on an idea, or a `[nucli]` line is about one.",
        body: include_str!("skills/ideas.md"),
    },
    Skill {
        name: REVIEW,
        description: "Ask the user to review changes with nucli review and act on the decision. Use when changes are ready for the user, or a [nucli] review line arrives.",
        when: "changes are ready for the user, or a `[nucli]` review line arrives.",
        body: include_str!("skills/review.md"),
    },
    Skill {
        name: VISUALIZATION,
        description: "Draw charts, flowcharts, diagrams, tables, mockups, reports, images and videos in Nucli chat.",
        when: "you show a chart, diagram, table, mockup, image or video.",
        body: VISUALIZATION_BODY,
    },
    Skill {
        name: NOTES,
        description: "Show, change or remove notes and cards beside the Nucleus chat. Use before any nucli note command, or when a [nucli] line is about a note.",
        when: "you show, change or remove a note or a card, or a `[nucli]` line is about one.",
        body: include_str!("skills/notes.md"),
    },
];

pub fn hint(skill: &str) -> String {
    format!(" Skill: {skill}.")
}

fn enabled(key: &str, nucleus: &NucleusSettings) -> bool {
    Feature::ALL.iter().find(|feature| feature.key() == key).is_none_or(|feature| nucleus.on(*feature))
}

fn render(text: &str, nucleus: &NucleusSettings) -> String {
    let mut open: Vec<bool> = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let marker = line.trim().strip_prefix("{{").and_then(|rest| rest.strip_suffix("}}"));
        match marker {
            Some("/") => {
                open.pop();
            }
            Some(key) => {
                let (negated, key) = key.strip_prefix('!').map_or((false, key), |key| (true, key));
                let parent = open.last().copied().unwrap_or(true);
                open.push(parent && enabled(key, nucleus) != negated);
            }
            None if open.last().copied().unwrap_or(true) => lines.push(line),
            None => {}
        }
    }
    let mut out = String::new();
    let mut blank = true;
    for line in lines {
        let empty = line.trim().is_empty();
        if empty && blank {
            continue;
        }
        blank = empty;
        out.push_str(line);
        out.push('\n');
    }
    format!("{}\n", out.trim_end())
}

fn body(skill: &Skill, nucleus: &NucleusSettings) -> String {
    render(skill.body, nucleus)
}

fn active<'a>(nucleus: &'a NucleusSettings) -> impl Iterator<Item = (&'static Skill, String)> + 'a {
    SKILLS.iter().map(|skill| (skill, body(skill, nucleus))).filter(|(_, text)| !text.trim().is_empty())
}

pub fn core(workspace: &str, path: &str, memory: &Path, nucleus: &NucleusSettings) -> String {
    let list: Vec<String> = active(nucleus).map(|(skill, _)| format!("- `{}`: {}", skill.name, skill.when)).collect();
    render(CORE, nucleus)
        .replace("{path}", path)
        .replace("{memory}", &memory.to_string_lossy())
        .replace("{skills}", &list.join("\n"))
        .replace("{workspace}", workspace)
}

pub fn topic(name: &str, nucleus: &NucleusSettings) -> Option<String> {
    let name = name.trim();
    active(nucleus)
        .find(|(skill, _)| skill.name == name || skill.name.strip_prefix(PREFIX) == Some(name))
        .map(|(_, text)| text)
}

pub fn index(nucleus: &NucleusSettings) -> String {
    let list: Vec<String> = active(nucleus).map(|(skill, _)| format!("  {}", skill.name)).collect();
    format!("\nSkills for the Nucleus, printed by `nucli help <name>`:\n{}\n", list.join("\n"))
}

fn file(skill: &Skill, text: &str) -> String {
    format!(
        "---\nname: {}\ndescription: {}\nmetadata:\n  generator: nucli\n---\n\n{text}",
        skill.name, skill.description
    )
}

pub fn directory(dir: &Path, kind: AgentKind) -> Option<PathBuf> {
    kind.agent().skills.first().map(|folder| dir.join(folder))
}

fn plain(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| !meta.file_type().is_symlink())
}

fn write_if_changed(path: &Path, text: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() != Some(text) {
        std::fs::write(path, text)?;
    }
    Ok(())
}

fn owned(skill_file: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(skill_file) else { return false };
    let Some(rest) = text.strip_prefix("---\n") else { return false };
    rest.split("\n---\n").next().is_some_and(|front| format!("\n{front}\n").contains(OWNER))
}

fn remove_stale(root: &Path, keep: &[&str]) {
    if !plain(root) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let folder = entry.path();
        if !name.starts_with(PREFIX) || keep.contains(&name.as_str()) || !plain(&folder) {
            continue;
        }
        let skill = folder.join("SKILL.md");
        if plain(&skill) && owned(&skill) {
            let _ = std::fs::remove_file(&skill);
            let _ = std::fs::remove_dir(&folder);
        }
    }
}

pub fn write_visualization(dir: &Path) -> io::Result<()> {
    let skill = SKILLS.iter().find(|skill| skill.name == VISUALIZATION).unwrap();
    let mut folder = dir.to_path_buf();
    for component in [".agents", "skills", VISUALIZATION] {
        folder.push(component);
        if folder.symlink_metadata().is_ok() && !plain(&folder) {
            return Err(io::Error::other("Visualization skill directory is a link"));
        }
    }
    std::fs::create_dir_all(&folder)?;
    let path = folder.join("SKILL.md");
    if path.symlink_metadata().is_ok() && (!plain(&path) || !owned(&path)) {
        return Err(io::Error::other("Visualization skill already exists"));
    }
    let text = file(skill, VISUALIZATION_BODY);
    write_if_changed(&path, &text.replacen(skill.description, &format!("{} {REACT_CUE}", skill.description), 1))
}

fn write_skills(dir: &Path, kind: Option<AgentKind>, nucleus: &NucleusSettings) -> io::Result<()> {
    let target = kind.and_then(|kind| directory(dir, kind));
    let mut keep: Vec<&str> = Vec::new();
    if let Some(root) = target.as_ref().filter(|root| !root.exists() || plain(root)) {
        let wanted: Vec<_> = active(nucleus).collect();
        if !wanted.is_empty() {
            std::fs::create_dir_all(root)?;
        }
        for (skill, text) in wanted {
            let folder = root.join(skill.name);
            if folder.exists() && !plain(&folder) {
                continue;
            }
            let path = folder.join("SKILL.md");
            if path.symlink_metadata().is_ok() && (!plain(&path) || !owned(&path)) {
                continue;
            }
            std::fs::create_dir_all(&folder)?;
            write_if_changed(&path, &file(skill, &text))?;
            keep.push(skill.name);
        }
    }
    for agent in AGENTS {
        for folder in agent.skills.iter().take(1) {
            let root = dir.join(folder);
            let current = target.as_ref() == Some(&root);
            remove_stale(&root, if current { &keep } else { &[] });
        }
    }
    Ok(())
}

fn write_instructions(dir: &Path, kind: Option<AgentKind>, text: &str) -> io::Result<()> {
    let own = kind.and_then(AgentKind::instruction_file);
    for name in INSTRUCTION_FILES {
        let path = dir.join(name);
        let always = name == "AGENTS.md" || name == "CLAUDE.md";
        if always || own == Some(name) {
            write_if_changed(&path, text)?;
        } else if plain(&path) && std::fs::read_to_string(&path).is_ok_and(|old| old.starts_with(SIGNATURE)) {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

pub fn instructions(dir: &Path, text: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    write_instructions(dir, None, text)
}

pub fn write(dir: &Path, kind: Option<AgentKind>, text: &str, nucleus: &NucleusSettings) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    write_instructions(dir, kind, text)?;
    write_skills(dir, kind, nucleus)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(mask: usize) -> NucleusSettings {
        let mut nucleus = NucleusSettings::default();
        for (index, feature) in Feature::ALL.iter().enumerate() {
            nucleus.features.insert(*feature, mask & (1 << index) != 0);
        }
        nucleus
    }

    fn every_text(nucleus: &NucleusSettings) -> Vec<(String, String)> {
        let mut texts = vec![("core".to_string(), core("Work", " Path.", Path::new("/memory"), nucleus))];
        texts.extend(active(nucleus).map(|(skill, text)| (skill.name.to_string(), text)));
        texts
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nucli-skills-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(root: &Path) -> Vec<String> {
        let mut found: Vec<String> = std::fs::read_dir(root)
            .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        found.sort();
        found
    }

    #[test]
    fn visualization_examples_parse() {
        let short = visualization_help(false);
        assert_eq!(short, VISUALIZATION_BODY);
        let full = visualization_help(true);
        assert!(full.starts_with(&short));
        for (text, count) in [(&short, 1), (&full, 11)] {
            let text = text.replace("\r\n", "\n");
            let examples: Vec<_> =
                text.split("```viz\n").skip(1).map(|part| part.split("\n```").next().unwrap()).collect();
            assert_eq!(examples.len(), count);
            for example in examples {
                assert!(nucli_core::viz::parse(example).is_some(), "{example}");
            }
        }
    }

    #[test]
    fn visualization_packaging_keeps_user_skill() {
        let dir = scratch("visualization-user");
        let folder = dir.join(".agents/skills").join(VISUALIZATION);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("SKILL.md");
        std::fs::write(&file, "User-owned skill").unwrap();
        assert!(write_visualization(&dir).is_err());
        write(&dir, Some(AgentKind::Codex), "text\n", &NucleusSettings::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "User-owned skill");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renders_cleanly_for_every_combination_of_the_switches() {
        let all = 1 << Feature::ALL.len();
        for mask in 0..all {
            let nucleus = settings(mask);
            for (name, text) in every_text(&nucleus) {
                let label = format!("{name} {mask:b}");
                assert!(!text.contains("{{") && !text.contains("}}"), "{label}");
                assert!(
                    !text.contains("{skills}")
                        && !text.contains("{path}")
                        && !text.contains("{memory}")
                        && !text.contains("{workspace}")
                );
                assert!(!text.contains("\n\n\n") && !text.starts_with('\n') && text.ends_with("\n"), "{label}");
                assert!(!text.ends_with("\n\n") && !text.contains(" \n"), "{label}");
                for (feature, forbidden) in [
                    (Feature::Land, ["nucli land", "land a worktree"]),
                    (Feature::Reviews, ["nucli review", "nucli-review"]),
                    (Feature::OpenProjects, ["nucli open", "nucli open"]),
                    (Feature::Worktrees, ["--worktree", ".worktrees"]),
                ] {
                    if !nucleus.on(feature) {
                        for word in forbidden {
                            assert!(!text.to_lowercase().contains(word), "{label}: {word}");
                        }
                    }
                }
            }
            assert_eq!(topic(REVIEW, &nucleus).is_some(), nucleus.on(Feature::Reviews));
            assert_eq!(
                core("Work", "", Path::new("/memory"), &nucleus).contains("`nucli-review`"),
                nucleus.on(Feature::Reviews)
            );
            assert!(topic(START_AGENTS, &nucleus).is_some() && topic(AGENT_EVENTS, &nucleus).is_some());
        }
    }

    #[test]
    fn marks_features_that_exist_and_balances_them() {
        for text in std::iter::once(CORE).chain(SKILLS.iter().map(|skill| skill.body)) {
            let mut depth = 0i32;
            for line in text.lines().filter_map(|line| line.trim().strip_prefix("{{")?.strip_suffix("}}")) {
                if line == "/" {
                    depth -= 1;
                } else {
                    depth += 1;
                    let key = line.trim_start_matches('!');
                    assert!(Feature::ALL.iter().any(|feature| feature.key() == key), "{key}");
                }
                assert!(depth >= 0);
            }
            assert_eq!(depth, 0);
        }
    }

    #[test]
    fn describes_every_skill_for_all_agents() {
        let nucleus = NucleusSettings::default();
        let core = core("Work", "", Path::new("/memory"), &nucleus);
        assert!(core.len() <= 5100, "{}", core.len());
        for (index, skill) in SKILLS.iter().enumerate() {
            let name = skill.name;
            assert!(name.starts_with(PREFIX) && name.len() <= 64, "{name}");
            assert!(name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'));
            assert!(!name.contains("--") && !name.ends_with('-'));
            assert!(SKILLS[..index].iter().all(|other| other.name != name));
            let description = skill.description;
            assert!(!description.is_empty() && description.len() <= 350, "{name}");
            assert!(!description.contains(['<', '>', '#']) && !description.contains(": "), "{name}");
            assert!(core.contains(&format!("`{name}`: {}", skill.when)), "{name}");
            let text = topic(name, &nucleus).unwrap();
            assert!(text.len() <= 4000 && text.starts_with("# "), "{name}");
            assert_eq!(topic(name.strip_prefix(PREFIX).unwrap(), &nucleus), Some(text.clone()));
            let first = file(skill, &text);
            assert!(first.starts_with(&format!("---\nname: {name}\ndescription: ")) && owned_text(&first));
        }
        assert!(topic("unknown", &nucleus).is_none() && topic("", &nucleus).is_none());
        assert!(index(&nucleus).contains(START_AGENTS));
    }

    fn owned_text(text: &str) -> bool {
        let dir = scratch("owned");
        let path = dir.join("SKILL.md");
        std::fs::write(&path, text).unwrap();
        let result = owned(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        result
    }

    #[test]
    fn names_only_commands_that_exist() {
        let nucleus = NucleusSettings::default();
        for (name, text) in every_text(&nucleus) {
            let mut rest = text.as_str();
            while let Some(at) = rest.find("`nucli ") {
                let word: String = rest[at + 7..].chars().take_while(|c| c.is_ascii_lowercase()).collect();
                assert!(crate::cli::COMMANDS.contains(&word.as_str()), "{name}: {word}");
                rest = &rest[at + 7..];
            }
        }
    }

    #[test]
    fn hints_name_an_existing_skill() {
        for name in [START_AGENTS, AGENT_EVENTS, IDEAS, REVIEW, NOTES] {
            assert!(SKILLS.iter().any(|skill| skill.name == name));
            assert_eq!(hint(name), format!(" Skill: {name}."));
        }
    }

    #[test]
    fn writes_the_files_of_the_running_agent_once() {
        let dir = scratch("write");
        let nucleus = NucleusSettings::default();
        std::fs::write(dir.join("AGENTS.md"), "an older, longer text\n").unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "an older, longer text\n").unwrap();
        write(&dir, Some(AgentKind::Claude), "text\n", &nucleus).unwrap();
        let root = dir.join(".claude/skills");
        let mut expected: Vec<String> = SKILLS.iter().map(|skill| skill.name.to_string()).collect();
        expected.sort();
        assert_eq!(names(&root), expected);
        assert_eq!(std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(), "text\n");
        assert_eq!(std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap(), "text\n");
        let path = root.join(START_AGENTS).join("SKILL.md");
        let first = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&dir, Some(AgentKind::Claude), "text\n", &nucleus).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), first);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("metadata:\n  generator: nucli\n---\n\n# Start and brief agents\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn follows_the_agent_and_the_switches() {
        let dir = scratch("follow");
        let mut nucleus = NucleusSettings::default();
        write(&dir, Some(AgentKind::Claude), "text\n", &nucleus).unwrap();
        nucleus.features.insert(Feature::Reviews, false);
        write(&dir, Some(AgentKind::Claude), "text\n", &nucleus).unwrap();
        assert!(!names(&dir.join(".claude/skills")).contains(&REVIEW.to_string()));
        assert_eq!(names(&dir.join(".claude/skills")).len(), 5);
        write(&dir, Some(AgentKind::Codex), "text\n", &nucleus).unwrap();
        assert!(names(&dir.join(".claude/skills")).is_empty());
        assert_eq!(names(&dir.join(".agents/skills")).len(), 5);
        write(&dir, Some(AgentKind::Aider), "text\n", &nucleus).unwrap();
        assert!(names(&dir.join(".agents/skills")).is_empty());
        write(&dir, None, "text\n", &nucleus).unwrap();
        assert_eq!(directory(&dir, AgentKind::Pi), Some(dir.join(".pi/skills")));
        assert_eq!(directory(&dir, AgentKind::Aider), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn never_touches_what_the_user_made() {
        let dir = scratch("user");
        let nucleus = NucleusSettings::default();
        let root = dir.join(".claude/skills");
        let mine = root.join("mine");
        let lookalike = root.join("nucli-mine");
        let extra = root.join(START_AGENTS);
        for folder in [&mine, &lookalike, &extra] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(mine.join("SKILL.md"), "---\nname: mine\n---\nmine\n").unwrap();
        std::fs::write(lookalike.join("SKILL.md"), "---\nname: nucli-mine\n---\nmine\n").unwrap();
        std::fs::write(extra.join("notes.txt"), "keep").unwrap();
        std::fs::write(root.join("loose.md"), "keep").unwrap();
        write(&dir, Some(AgentKind::Claude), "text\n", &nucleus).unwrap();
        write(&dir, Some(AgentKind::Codex), "text\n", &nucleus).unwrap();
        assert_eq!(std::fs::read_to_string(mine.join("SKILL.md")).unwrap(), "---\nname: mine\n---\nmine\n");
        assert_eq!(std::fs::read_to_string(lookalike.join("SKILL.md")).unwrap(), "---\nname: nucli-mine\n---\nmine\n");
        assert_eq!(std::fs::read_to_string(extra.join("notes.txt")).unwrap(), "keep");
        assert_eq!(std::fs::read_to_string(root.join("loose.md")).unwrap(), "keep");
        assert!(!extra.join("SKILL.md").exists() && extra.is_dir());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn leaves_links_alone() {
        let dir = scratch("links");
        let outside = scratch("outside");
        let nucleus = NucleusSettings::default();
        let owned_skill = outside.join(START_AGENTS);
        std::fs::create_dir_all(&owned_skill).unwrap();
        let marked = file(&SKILLS[0], "# x\n");
        std::fs::write(owned_skill.join("SKILL.md"), &marked).unwrap();
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(".claude/skills")).unwrap();
        write(&dir, Some(AgentKind::Claude), "text\n", &nucleus).unwrap();
        write(&dir, Some(AgentKind::Codex), "text\n", &nucleus).unwrap();
        assert_eq!(names(&outside), [START_AGENTS.to_string()]);
        assert_eq!(std::fs::read_to_string(owned_skill.join("SKILL.md")).unwrap(), marked);
        let folder = dir.join(".agents/skills");
        std::fs::remove_dir_all(folder.join(REVIEW)).unwrap();
        std::os::unix::fs::symlink(&outside, folder.join(REVIEW)).unwrap();
        write(&dir, Some(AgentKind::Codex), "text\n", &nucleus).unwrap();
        assert_eq!(names(&outside), [START_AGENTS.to_string()]);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn writes_the_instruction_file_of_gemini_and_qwen_only_for_them() {
        let dir = scratch("instructions");
        let nucleus = NucleusSettings::default();
        let text = "# Nucleus\n\nYou are the Nucleus of the Nucli workspace \"x\".\n";
        write(&dir, Some(AgentKind::Gemini), text, &nucleus).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("GEMINI.md")).unwrap(), text);
        assert!(!dir.join("QWEN.md").exists());
        write(&dir, Some(AgentKind::Qwen), text, &nucleus).unwrap();
        assert!(!dir.join("GEMINI.md").exists() && dir.join("QWEN.md").exists());
        std::fs::write(dir.join("GEMINI.md"), "my own rules\n").unwrap();
        write(&dir, Some(AgentKind::Claude), text, &nucleus).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("GEMINI.md")).unwrap(), "my own rules\n");
        assert!(!dir.join("QWEN.md").exists());
        assert_eq!(AgentKind::Codex.instruction_file(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
