use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use std::time::SystemTime;

use serde_json::Value;

use crate::agents::{AgentKind, AgentProfile};
use crate::history;

const SETTINGS: &str = r#"{"showThinkingSummaries":true}"#;
pub const EFFORT_VARIABLE: &str = "CLAUDE_CODE_EFFORT_LEVEL";

pub fn arguments(profile: &AgentProfile, nucleus: Option<&Path>) -> Vec<String> {
    if profile.kind() != Some(AgentKind::Claude) || profile.arguments.contains("--settings") {
        return Vec::new();
    }
    settings_file("claude-settings", SETTINGS, nucleus)
        .map(|path| vec!["--settings".into(), path.to_string_lossy().into_owned()])
        .unwrap_or_default()
}

pub fn settings_file(name: &str, settings: &str, nucleus: Option<&Path>) -> Option<PathBuf> {
    let memory = nucleus.map(|dir| (dir, crate::nucleus::memory::folder(dir))).filter(|(_, memory)| memory.is_dir());
    let (name, settings) = match memory {
        Some((dir, memory)) => {
            let mut settings: Value = serde_json::from_str(settings).ok()?;
            settings["autoMemoryDirectory"] = memory.to_string_lossy().into();
            (format!("{name}-{}.json", dir.file_name()?.to_string_lossy()), settings.to_string())
        }
        None => (format!("{name}.json"), settings.to_string()),
    };
    let path = crate::paths::cache_dir().join(name);
    if fs::read_to_string(&path).ok().as_ref() != Some(&settings) {
        crate::paths::write_atomic(&path, settings.as_bytes()).ok()?;
    }
    Some(path)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeProcess {
    pub session_id: String,
    pub status: String,
    pub cwd: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subagent {
    pub id: String,
    pub description: String,
    pub kind: String,
    pub latest: Option<String>,
    pub path: PathBuf,
    pub waiting: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Footer {
    pub agents: usize,
    pub other: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Evidence {
    pub idle: bool,
    pub footer: Option<Footer>,
}

pub fn process(pid: u32, dirs: &[PathBuf]) -> Option<ClaudeProcess> {
    dirs.iter().find_map(|dir| {
        let json = read_json(&dir.join("sessions").join(format!("{pid}.json")))?;
        Some(ClaudeProcess {
            session_id: json["sessionId"].as_str()?.to_string(),
            status: json["status"].as_str().unwrap_or_default().to_string(),
            cwd: json["cwd"].as_str().map(PathBuf::from),
        })
    })
}

pub fn subagents_dir(dir: &Path, cwd: &Path, session_id: &str) -> PathBuf {
    history::claude_project_dir(dir, cwd).join(session_id).join("subagents")
}

static DEAD: Mutex<Option<HashMap<PathBuf, SystemTime>>> = Mutex::new(None);

fn dead(path: &Path, modified: SystemTime) -> bool {
    let guard = DEAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.as_ref().and_then(|dead| dead.get(path)).is_some_and(|at| *at >= modified)
}

pub fn running_subagents(folder: &Path, since: Option<SystemTime>, evidence: &Evidence) -> Vec<Subagent> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut ended: HashMap<String, Option<SystemTime>> = HashMap::new();
    let mut answered = HashMap::new();
    let parent =
        folder.parent().and_then(|dir| Some(dir.with_file_name(format!("{}.jsonl", dir.file_name()?.to_str()?))));
    if let Some(parent) = &parent {
        merge(&mut ended, crate::messages::notices(parent));
        answered = crate::messages::agent_calls(parent);
    }
    let files: Vec<(String, PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".jsonl")?.strip_prefix("agent-")?.to_string();
            Some((id, entry.path(), entry.metadata().ok()?.modified().ok()?))
        })
        .collect();
    for (_, path, _) in &files {
        merge(&mut ended, crate::messages::notices(path));
    }
    let mut running: Vec<(SystemTime, Subagent)> = files
        .into_iter()
        .filter(|(id, path, modified)| !covers(&ended, id, *modified) && !dead(path, *modified))
        .filter_map(|(id, path, modified)| {
            let meta_path = folder.join(format!("agent-{id}.meta.json"));
            let meta = read_json(&meta_path).unwrap_or_default();
            let tool = meta["toolUseId"].as_str();
            let settled = (meta["finished"] == true || meta["stoppedByUser"] == true)
                && fs::metadata(&meta_path)
                    .and_then(|data| data.modified())
                    .is_ok_and(|at| modified <= at + Duration::from_secs(2));
            let answered = tool.is_some_and(|tool| covers(&answered, tool, modified));
            let reported = tool.is_some_and(|tool| covers(&ended, tool, modified));
            if settled || answered || reported {
                return None;
            }
            let tail = tail(&path)?;
            let done = finished(&tail);
            let waiting = done
                && since.is_some_and(|since| modified >= since)
                && crate::messages::read(&path, crate::transcript::Format::Claude)
                    .iter()
                    .filter_map(|message| message.task.as_ref())
                    .any(|task| task.status.is_none() && !ended.contains_key(&task.id));
            if done && !waiting {
                return None;
            }
            let description = meta["description"].as_str().unwrap_or(&id).to_string();
            Some((
                modified,
                Subagent {
                    description,
                    kind: meta["agentType"].as_str().unwrap_or_default().into(),
                    latest: if done { None } else { latest(&tail) },
                    path,
                    waiting,
                    id,
                },
            ))
        })
        .collect();
    running.sort_by_key(|(modified, _)| *modified);
    corroborated(running, evidence)
}

fn merge(into: &mut HashMap<String, Option<SystemTime>>, from: HashMap<String, Option<SystemTime>>) {
    for (id, at) in from {
        let known = into.entry(id).or_insert(at);
        *known = match (*known, at) {
            (Some(old), Some(new)) => Some(old.max(new)),
            _ => None,
        };
    }
}

fn covers(ended: &HashMap<String, Option<SystemTime>>, id: &str, modified: SystemTime) -> bool {
    match ended.get(id) {
        None => false,
        Some(None) => true,
        Some(Some(at)) => modified <= *at + Duration::from_secs(2),
    }
}

pub fn footer(lines: &[String]) -> Option<Footer> {
    let tasks = nucli_core::strip::tasks(lines)?;
    let mut footer = Footer::default();
    for (_, task) in tasks {
        let (count, noun) = task.split_once(' ').unwrap_or_default();
        let count = count.parse::<usize>().unwrap_or(0);
        if noun.starts_with("agent") {
            footer.agents += count;
        } else if ["shell", "monitor", "background task"].iter().any(|kind| noun.starts_with(kind)) {
            footer.other += count;
        }
    }
    Some(footer)
}

fn corroborated(running: Vec<(SystemTime, Subagent)>, evidence: &Evidence) -> Vec<Subagent> {
    let (true, Some(footer)) = (evidence.idle, evidence.footer) else {
        return running.into_iter().map(|(_, subagent)| subagent).collect();
    };
    let mut left = running.len();
    let mut waiting = running.iter().filter(|(_, subagent)| subagent.waiting).count();
    let mut gone = Vec::new();
    let kept = running
        .into_iter()
        .filter(|(modified, subagent)| {
            left -= 1;
            let rank = subagent.waiting.then(|| {
                waiting -= 1;
                waiting
            });
            let keep =
                if footer.agents > 0 { left < footer.agents } else { rank.is_some_and(|rank| rank < footer.other) };
            if !keep {
                gone.push((subagent.path.clone(), *modified));
            }
            keep
        })
        .map(|(_, subagent)| subagent)
        .collect();
    let mut guard = DEAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.get_or_insert_with(HashMap::new).extend(gone);
    kept
}

pub fn subagent_tasks(subagents: &[Subagent]) -> Vec<crate::messages::Task> {
    subagents
        .iter()
        .flat_map(|subagent| {
            let owner = subagent.description.clone();
            crate::messages::read(&subagent.path, crate::transcript::Format::Claude)
                .into_iter()
                .filter_map(|message| message.task)
                .filter(|task| task.status.is_none())
                .map(move |task| crate::messages::Task { owner: Some(owner.clone()), ..task })
        })
        .collect()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(size.saturating_sub(65536))).ok()?;
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn output(path: &Path) -> String {
    let text = tail(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(200)..].join("\n")
}

fn latest(text: &str) -> Option<String> {
    text.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find_map(|json| {
        if json["type"] != "assistant" {
            return None;
        }
        let block = json["message"]["content"].as_array()?.iter().rev().find(|block| block["type"] == "tool_use")?;
        let name = block["name"].as_str().unwrap_or_default();
        Some(format!("{}({})", name.rsplit("__").next().unwrap_or(name), crate::messages::detail(&block["input"])))
    })
}

fn finished(text: &str) -> bool {
    let Some(last) = text.lines().map(str::trim).rfind(|line| !line.is_empty()) else { return false };
    let Ok(json) = serde_json::from_str::<Value>(last) else { return false };
    json["toolEndsTurn"] == true
        || json["isApiErrorMessage"] == true
        || (json["type"] == "assistant" && json["message"]["stop_reason"] == "end_turn")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nucli-claude-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str, age: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    }

    #[test]
    fn asks_for_thoughts_unless_the_agent_has_its_own_settings() {
        let profile = |executable: &str, arguments: &str| AgentProfile {
            executable: executable.into(),
            arguments: arguments.into(),
            ..Default::default()
        };
        let asked = arguments(&profile("claude", "--verbose"), None);
        assert_eq!(asked[0], "--settings");
        assert_eq!(fs::read_to_string(&asked[1]).unwrap(), SETTINGS);
        assert!(arguments(&profile("claude", "--settings mine.json"), None).is_empty());
        assert!(arguments(&profile("codex", ""), None).is_empty());
    }

    #[test]
    fn the_nucleus_keeps_its_memory_in_its_own_folder() {
        let nucleus = temp_dir("nucleus");
        let plain = settings_file("claude-test", SETTINGS, None).unwrap();
        assert_eq!(settings_file("claude-test", SETTINGS, Some(&nucleus)).as_ref(), Some(&plain));
        let memory = crate::nucleus::memory::folder(&nucleus);
        fs::create_dir_all(&memory).unwrap();
        let path = settings_file("claude-test", SETTINGS, Some(&nucleus)).unwrap();
        assert_ne!(path, plain);
        let settings: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings["autoMemoryDirectory"], memory.to_string_lossy().as_ref());
        assert_eq!(settings["showThinkingSummaries"], true);
        fs::remove_file(path).unwrap();
        fs::remove_dir_all(nucleus).unwrap();
    }

    #[test]
    fn reads_process_status() {
        let root = temp_dir("process");
        let (first, second) = (root.join("first"), root.join("second"));
        write(&first.join("sessions/42.json"), "{\"status\":\"busy\"}", 0);
        write(&first.join("sessions/42.abc.key"), "secret", 0);
        write(&second.join("sessions/42.json"), r#"{"sessionId":"s1","status":"idle","cwd":"/work"}"#, 0);
        assert_eq!(
            process(42, &[first.clone(), second]),
            Some(ClaudeProcess { session_id: "s1".into(), status: "idle".into(), cwd: Some("/work".into()) })
        );
        assert_eq!(process(7, &[first]), None);
        assert_eq!(
            subagents_dir(Path::new("/c"), Path::new("/work/my.app"), "s1"),
            Path::new("/c/projects/-work-my-app/s1/subagents")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lists_running_subagents() {
        let folder = temp_dir("subagents");
        let busy = r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}"#;
        let grep = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Grep","input":{"pattern":"fn main"}}]}}"#;
        write(&folder.join("agent-new.jsonl"), &format!("{}\n{grep}\n{busy}\n\n", "x".repeat(70000)), 5);
        write(&folder.join("agent-new.meta.json"), r#"{"description":"Search code","agentType":"Explore"}"#, 5);
        write(&folder.join("agent-old.jsonl"), "{\"type\":\"user\"}\n{\"type\":\"assistant\",\"message\":", 60);
        write(&folder.join("agent-done.jsonl"), r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#, 1);
        write(&folder.join("agent-tool.jsonl"), r#"{"type":"user","toolEndsTurn":true}"#, 1);
        write(&folder.join("agent-stale.jsonl"), busy, 601);
        write(&folder.join("notes.jsonl"), busy, 1);
        let shell = concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"x"}}]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"started"}]},"toolUseResult":{"backgroundTaskId":"b1","backgroundOutputPath":"/tmp/b1"}}"#
        );
        let done = r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#;
        let told = r#"{"type":"user","message":{"content":"<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>"}}"#;
        write(&folder.join("agent-wait.jsonl"), &format!("{}\n{done}\n", shell.replace("b1", "b2")), 900);
        write(&folder.join("agent-told.jsonl"), &format!("{shell}\n{told}\n{done}\n"), 30);
        write(&folder.join("agent-gone.jsonl"), &format!("{shell}\n{done}\n"), 4000);
        let since = Some(SystemTime::now() - Duration::from_secs(3600));
        let unknown = Evidence::default();
        let sub = |id: &str, description: &str, kind: &str, latest: Option<&str>, waiting: bool| Subagent {
            id: id.into(),
            description: description.into(),
            kind: kind.into(),
            latest: latest.map(String::from),
            path: folder.join(format!("agent-{id}.jsonl")),
            waiting,
        };
        assert_eq!(
            running_subagents(&folder, since, &unknown),
            [
                sub("wait", "wait", "", None, true),
                sub("stale", "stale", "", None, false),
                sub("old", "old", "", None, false),
                sub("new", "Search code", "Explore", Some("Grep(fn main)"), false),
            ]
        );
        assert!(running_subagents(&folder.join("missing"), since, &unknown).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    fn session(name: &str) -> (PathBuf, PathBuf) {
        let root = temp_dir(name);
        let folder = root.join("s1").join("subagents");
        fs::create_dir_all(&folder).unwrap();
        (root, folder)
    }

    const SHELL: &str = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"x"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"started"}]},"toolUseResult":{"backgroundTaskId":"b1","backgroundOutputPath":"/tmp/b1"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#
    );
    const BUSY: &str = r#"{"type":"assistant","message":{"stop_reason":"tool_use"}}"#;
    const NOTICE: &str = r#"{"type":"queue-operation","operation":"enqueue","content":"<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>\n</task-notification>"}"#;

    fn ids(list: Vec<Subagent>) -> Vec<String> {
        list.into_iter().map(|subagent| subagent.id).collect()
    }

    fn quiet() -> Option<SystemTime> {
        Some(SystemTime::now() - Duration::from_secs(86400))
    }

    #[test]
    fn a_task_ended_in_the_parent_transcript_ends_the_waiting_subagent() {
        let (root, folder) = session("ended-parent");
        write(&folder.join("agent-a.jsonl"), SHELL, 120);
        let evidence = Evidence::default();
        assert_eq!(ids(running_subagents(&folder, quiet(), &evidence)), ["a"]);
        write(&root.join("s1.jsonl"), &format!("{NOTICE}\n"), 100);
        assert!(running_subagents(&folder, quiet(), &evidence).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_task_ended_in_a_sibling_transcript_ends_the_waiting_subagent() {
        let (root, folder) = session("ended-sibling");
        write(&folder.join("agent-a.jsonl"), SHELL, 120);
        write(&folder.join("agent-b.jsonl"), &format!("{NOTICE}\n{BUSY}"), 1);
        assert_eq!(ids(running_subagents(&folder, quiet(), &Evidence::default())), ["b"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_async_subagent_that_was_reported_ended_leaves_the_list() {
        let (root, folder) = session("ended-async");
        write(&folder.join("agent-a7.jsonl"), BUSY, 1);
        write(&folder.join("agent-a8.jsonl"), BUSY, 1);
        let notice = NOTICE.replace("b1", "a7").replace("completed", "killed");
        write(&root.join("s1.jsonl"), &format!("{notice}\n"), 1);
        assert_eq!(ids(running_subagents(&folder, quiet(), &Evidence::default())), ["a8"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_waiting_subagent_needs_background_work_while_the_parent_is_idle() {
        let (root, folder) = session("waiting-idle");
        write(&folder.join("agent-a.jsonl"), SHELL, 120);
        let idle = |footer| Evidence { idle: true, footer };
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(None))), ["a"]);
        let busy = Evidence { idle: false, footer: Some(Footer::default()) };
        assert_eq!(ids(running_subagents(&folder, quiet(), &busy)), ["a"]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(Some(Footer { agents: 0, other: 1 })))), ["a"]);
        assert!(running_subagents(&folder, quiet(), &idle(Some(Footer::default()))).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_quiet_subagent_stays_while_the_parent_works_and_goes_when_it_is_idle_and_lists_none() {
        let (root, folder) = session("quiet");
        write(&folder.join("agent-a.jsonl"), BUSY, 7200);
        write(&folder.join("agent-b.jsonl"), BUSY, 3600);
        let busy = Evidence { idle: false, footer: Some(Footer::default()) };
        assert_eq!(ids(running_subagents(&folder, quiet(), &busy)), ["a", "b"]);
        let idle = |agents| Evidence { idle: true, footer: Some(Footer { agents, other: 0 }) };
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(5))), ["a", "b"]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(1))), ["b"]);
        assert!(running_subagents(&folder, quiet(), &idle(0)).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_parent_footer_caps_the_running_subagents_newest_first() {
        let (root, folder) = session("cap");
        write(&folder.join("agent-a.jsonl"), SHELL.replace("b1", "b2").as_str(), 300);
        write(&folder.join("agent-b.jsonl"), BUSY, 200);
        write(&folder.join("agent-c.jsonl"), SHELL.replace("b1", "b3").as_str(), 100);
        write(&folder.join("agent-d.jsonl"), BUSY, 50);
        let idle = |agents, other| Evidence { idle: true, footer: Some(Footer { agents, other }) };
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(9, 0))), ["a", "b", "c", "d"]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(3, 0))), ["b", "c", "d"]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &idle(0, 1))), ["c"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_subagent_judged_gone_stays_gone_until_its_transcript_changes() {
        let (root, folder) = session("gone");
        write(&folder.join("agent-a.jsonl"), BUSY, 600);
        let idle = Evidence { idle: true, footer: Some(Footer::default()) };
        let busy = Evidence { idle: false, footer: None };
        assert_eq!(ids(running_subagents(&folder, quiet(), &busy)), ["a"]);
        assert!(running_subagents(&folder, quiet(), &idle).is_empty());
        assert!(running_subagents(&folder, quiet(), &busy).is_empty());
        write(&folder.join("agent-a.jsonl"), BUSY, 0);
        assert_eq!(ids(running_subagents(&folder, quiet(), &busy)), ["a"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_the_footer_counts() {
        let rule = "─".repeat(20);
        let screen = |footer: &str| -> Vec<String> {
            format!("⏺ Done\n{rule}\n❯ \n{rule}\n{footer}\n").lines().map(str::to_string).collect()
        };
        assert_eq!(footer(&screen("  ? for shortcuts")), Some(Footer::default()));
        assert_eq!(footer(&screen("  ⏵⏵ auto mode on · 2 shells · ← 3 agents")), Some(Footer { agents: 3, other: 2 }));
        assert_eq!(footer(&["no input box".to_string()]), None);
    }

    const CALL: &str = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"call1","name":"Agent","input":{}}]}}"#;
    const ANSWER: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call1","content":"x"}]},"toolUseResult":{"agentId":"a","status":"completed"}}"#;
    const LAUNCH: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call1","content":"x"}]},"toolUseResult":{"agentId":"a","isAsync":true,"status":"async_launched"}}"#;
    const INTERRUPTED: &str = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call1","content":"stopped","is_error":true}]}}"#;
    const NEXT: &str = r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"ok"}]}}"#;
    const PROMPT: &str = r#"{"type":"user","message":{"content":"next"}}"#;
    const META: &str = r#"{"toolUseId":"call1","description":"Check"}"#;

    fn parent(root: &Path, lines: &[&str]) {
        write(&root.join("s1.jsonl"), &format!("{}\n", lines.join("\n")), 1);
    }

    fn working() -> Evidence {
        Evidence { idle: false, footer: None }
    }

    #[test]
    fn a_foreground_subagent_ends_with_its_result_in_the_parent() {
        for (name, lines) in [
            ("answered", vec![CALL, ANSWER]),
            ("interrupted", vec![CALL, INTERRUPTED]),
            ("moved-on", vec![CALL, NEXT]),
            ("prompted", vec![CALL, PROMPT]),
        ] {
            let (root, folder) = session(name);
            write(&folder.join("agent-a.jsonl"), BUSY, 900);
            write(&folder.join("agent-a.meta.json"), META, 900);
            parent(&root, &[CALL]);
            assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"], "{name} before");
            parent(&root, &lines);
            assert!(running_subagents(&folder, quiet(), &working()).is_empty(), "{name}");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_parallel_call_stays_until_its_own_result_arrives() {
        let (root, folder) = session("parallel");
        let second = CALL.replace("call1", "call2");
        let answer = ANSWER.replace("call1", "call2");
        write(&folder.join("agent-a.jsonl"), BUSY, 900);
        write(&folder.join("agent-a.meta.json"), META, 900);
        write(&folder.join("agent-b.jsonl"), BUSY, 900);
        write(&folder.join("agent-b.meta.json"), &META.replace("call1", "call2"), 900);
        parent(&root, &[CALL, &second, &answer]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_background_subagent_ends_with_its_notice_by_agent_or_by_call() {
        let (root, folder) = session("background");
        write(&folder.join("agent-a.jsonl"), BUSY, 900);
        write(&folder.join("agent-a.meta.json"), META, 900);
        parent(&root, &[CALL, LAUNCH, NEXT]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        let notice = r#"{"type":"queue-operation","operation":"enqueue","content":"<task-notification>\n<task-id>zz</task-id>\n<tool-use-id>call1</tool-use-id>\n<status>failed</status>\n</task-notification>"}"#;
        parent(&root, &[CALL, LAUNCH, NEXT, notice]);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_subagent_the_harness_marked_finished_is_not_running_whatever_its_shell_does() {
        let (root, folder) = session("flagged");
        write(&folder.join("agent-a.jsonl"), SHELL, 120);
        write(&folder.join("agent-a.meta.json"), META, 120);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        write(&folder.join("agent-a.meta.json"), r#"{"toolUseId":"call1","finished":true}"#, 60);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        write(&folder.join("agent-a.jsonl"), SHELL, 5);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_subagent_stopped_by_the_user_or_cut_off_by_an_api_error_is_not_running() {
        let (root, folder) = session("cut");
        write(&folder.join("agent-a.jsonl"), BUSY, 60);
        write(&folder.join("agent-a.meta.json"), r#"{"stoppedByUser":true}"#, 30);
        let error =
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"content":[{"type":"text","text":"limit"}]}}"#;
        write(&folder.join("agent-b.jsonl"), &format!("{BUSY}\n{error}\n"), 10);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_parent_transcript_is_read_whatever_its_json_spacing() {
        let (root, folder) = session("spaced");
        write(&folder.join("agent-a.jsonl"), BUSY, 900);
        write(&folder.join("agent-a.meta.json"), META, 900);
        let spaced = |line: &str| line.replace("\":", "\": ").replace(",\"", ", \"");
        parent(&root, &[&spaced(CALL), &spaced(ANSWER)]);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    fn stamp(seconds_ago: u64) -> String {
        let at = SystemTime::now() - Duration::from_secs(seconds_ago);
        chrono::DateTime::<chrono::Utc>::from(at).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    }

    fn notice_at(seconds_ago: u64, id: &str) -> String {
        format!(
            r#"{{"type":"queue-operation","timestamp":"{}","operation":"enqueue","content":"<task-notification>\n<task-id>{id}</task-id>\n<status>completed</status>\n</task-notification>"}}"#,
            stamp(seconds_ago)
        )
    }

    fn result_at(seconds_ago: u64) -> String {
        ANSWER.replacen(
            "{\"type\":\"user\"",
            &format!("{{\"type\":\"user\",\"timestamp\":\"{}\"", stamp(seconds_ago)),
            1,
        )
    }

    #[test]
    fn a_background_subagent_continued_after_its_notice_runs_again_and_ends_at_its_next_notice() {
        let (root, folder) = session("continued-background");
        write(&folder.join("agent-a.jsonl"), BUSY, 200);
        write(&folder.join("agent-a.meta.json"), META, 200);
        parent(&root, &[CALL, LAUNCH, &notice_at(100, "a")]);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        write(&folder.join("agent-a.jsonl"), BUSY, 10);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        parent(&root, &[CALL, LAUNCH, &notice_at(100, "a"), &notice_at(5, "call1")]);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        write(&folder.join("agent-a.jsonl"), BUSY, 1);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_foreground_subagent_continued_after_its_result_runs_again() {
        let (root, folder) = session("continued-foreground");
        write(&folder.join("agent-a.jsonl"), BUSY, 200);
        write(&folder.join("agent-a.meta.json"), META, 200);
        parent(&root, &[CALL, &result_at(100)]);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        write(&folder.join("agent-a.jsonl"), BUSY, 10);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_subagent_judged_gone_while_idle_runs_again_when_continued_after_a_restart() {
        let (root, folder) = session("continued-restart");
        write(&folder.join("agent-a.jsonl"), BUSY, 200);
        write(&folder.join("agent-a.meta.json"), META, 200);
        parent(&root, &[CALL, &notice_at(100, "call1")]);
        assert!(running_subagents(&folder, quiet(), &working()).is_empty());
        let idle = Evidence { idle: true, footer: Some(Footer::default()) };
        assert!(running_subagents(&folder, quiet(), &idle).is_empty());
        write(&folder.join("agent-a.jsonl"), BUSY, 3);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["a"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_latest_notice_for_an_id_counts_whichever_transcript_holds_it() {
        let (root, folder) = session("latest");
        write(&folder.join("agent-a.jsonl"), BUSY, 50);
        write(&folder.join("agent-a.meta.json"), META, 200);
        write(&folder.join("agent-b.jsonl"), &format!("{}\n", notice_at(5, "a")), 4);
        parent(&root, &[CALL, &notice_at(100, "a")]);
        assert_eq!(ids(running_subagents(&folder, quiet(), &working())), ["b"]);
        fs::remove_dir_all(root).unwrap();
    }
}
