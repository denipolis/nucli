use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::agents::{AgentKind, AgentProfile};
use crate::transcript::{Entry, Parsed};
use crate::usage::{Cache, Limit};

type Logs = HashMap<PathBuf, (u64, Shown)>;

#[derive(Clone, Default)]
struct Shown {
    conversation: Option<String>,
    model: Option<String>,
}

static LOGS: Mutex<Option<Logs>> = Mutex::new(None);
static MODELS: Mutex<Option<Cache<Vec<Entry>>>> = Mutex::new(None);

pub struct Conversation {
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
    pub cwd: PathBuf,
}

pub fn log_arguments(profile: &AgentProfile) -> Vec<String> {
    let Some(dir) = profile.data_dir().filter(|_| profile.kind() == Some(AgentKind::Agy)) else { return Vec::new() };
    if profile.arguments.contains("--log-file") {
        return Vec::new();
    }
    let started = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let name = format!("cli-{started}-{}.log", uuid::Uuid::new_v4().simple());
    vec!["--log-file".into(), dir.join("log").join(name).to_string_lossy().into_owned()]
}

fn log(dir: &Path, pid: u32, since: SystemTime) -> Option<PathBuf> {
    let started = format!("Starting language server process with pid {pid}");
    fs::read_dir(dir.join("log")).ok()?.flatten().map(|entry| entry.path()).find(|path| {
        let mut head = Vec::new();
        fs::metadata(path).and_then(|meta| meta.modified()).is_ok_and(|modified| modified >= since)
            && File::open(path).is_ok_and(|file| file.take(4096).read_to_end(&mut head).is_ok())
            && String::from_utf8_lossy(&head).lines().any(|line| line.ends_with(&started))
    })
}

pub fn selected_model(dir: &Path, pid: u32, since: SystemTime) -> Option<String> {
    shown(&log(dir, pid, since)?)?.model
}

pub fn transcript(dir: &Path, pid: u32, since: SystemTime, known: Option<&str>) -> Option<PathBuf> {
    let id = match log(dir, pid, since) {
        Some(log) => shown(&log)?.conversation?,
        None => known?.to_string(),
    };
    let file = dir.join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl");
    file.is_file().then_some(file)
}

pub fn conversation(transcript: &Path) -> Option<String> {
    Some(transcript.ancestors().nth(3)?.file_name()?.to_string_lossy().into_owned())
}

fn shown(log: &Path) -> Option<Shown> {
    let len = fs::metadata(log).ok()?.len();
    let mut guard = LOGS.lock().unwrap_or_else(PoisonError::into_inner);
    let logs = guard.get_or_insert_with(HashMap::new);
    if logs.len() >= 64 && !logs.contains_key(log) {
        logs.clear();
    }
    let (offset, shown) = logs.entry(log.to_path_buf()).or_default();
    if len < *offset {
        (*offset, *shown) = (0, Shown::default());
    }
    let mut bytes = Vec::new();
    let mut file = File::open(log).ok()?;
    file.seek(SeekFrom::Start(*offset)).ok()?;
    file.take(len - *offset).read_to_end(&mut bytes).ok()?;
    if let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') {
        for line in String::from_utf8_lossy(&bytes[..end]).lines() {
            let found = ["] Streaming conversation ", "] Sending user message to conversation "]
                .iter()
                .find_map(|marker| line.split_once(marker))
                .and_then(|(_, rest)| rest.split_whitespace().next());
            if let Some(found) = found {
                shown.conversation = Some(found.to_string());
            }
            if let Some((_, label)) = line.split_once("] Propagating selected model override to backend: label=\"") {
                shown.model = label.split('"').next().filter(|label| !label.is_empty()).map(String::from);
            }
        }
        *offset += end as u64 + 1;
    }
    Some(shown.clone())
}

pub fn conversations(dir: &Path) -> Vec<Conversation> {
    let text = fs::read_to_string(dir.join("cache/conversation_metadata.json")).unwrap_or_default();
    let json: Value = serde_json::from_str(&text).unwrap_or_default();
    json["conversations"]
        .as_object()
        .into_iter()
        .flat_map(|conversations| conversations.values())
        .filter(|conversation| conversation["is_internal"] != true)
        .filter_map(|conversation| {
            let summary = &conversation["summary"];
            let folders = summary["WorkspaceURIs"].as_array().into_iter().flatten().filter_map(Value::as_str);
            Some(Conversation {
                id: summary["ID"].as_str()?.to_string(),
                title: summary["Title"].as_str().filter(|title| !title.is_empty())?.to_string(),
                modified: summary["UpdatedAt"].as_str().and_then(crate::usage::parse_time)?,
                cwd: folders
                    .filter_map(crate::folder_from_url)
                    .find(|folder| !folder.ends_with(crate::nucleus::visualization::GUIDE))?,
            })
        })
        .collect()
}

fn run(arguments: &[&str]) -> Option<String> {
    let executable = crate::agents::executable("agy")?;
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = crate::heartbeat::unseen(&mut Command::new(executable))
        .args(["--log-file", null])
        .args(arguments)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn limits(config: &Path, parsed: &Parsed) -> crate::usage::Reading {
    let family = parsed.model.as_deref().and_then(|model| model.split('-').next()).unwrap_or_default().to_lowercase();
    let reading = crate::usage::online(format!("agy {}", config.display()), || {
        Some(quota(&serde_json::from_str(&run(&["usage", "--json"])?).ok()?))
    });
    let all = reading.limits.clone();
    let current: Vec<Limit> = all.iter().filter(|limit| limit.scope.contains(&family)).cloned().collect();
    let chosen = if family.is_empty() || current.is_empty() { all } else { current };
    let limits = chosen.into_iter().map(|limit| Limit { scope: String::new(), ..limit }).collect();
    crate::usage::Reading { limits, ..reading }
}

fn quota(json: &Value) -> Vec<Limit> {
    let groups = json["command"]["data"]["groups"].as_array().into_iter().flatten();
    groups
        .flat_map(|group| {
            let scope = group["name"].as_str().unwrap_or_default().to_lowercase();
            group["buckets"].as_array().into_iter().flatten().filter_map(move |bucket| {
                let minutes = match bucket["window"].as_str()? {
                    "hourly" => 60,
                    "daily" => 1440,
                    "weekly" => 10080,
                    "monthly" => 43200,
                    _ => return None,
                };
                let remaining = bucket["remaining_fraction"].as_f64()?;
                Some(Limit {
                    minutes,
                    percent: ((1.0 - remaining) * 100.0).round().clamp(0.0, 100.0) as u64,
                    resets: bucket["reset_time"].as_str().and_then(crate::usage::parse_time),
                    scope: scope.clone(),
                })
            })
        })
        .collect()
}

pub fn models() -> Vec<Entry> {
    crate::usage::fetched(&MODELS, "agy".into(), Duration::from_secs(3600), || {
        let listed: Vec<Entry> = run(&["models"])?.lines().filter_map(model).collect();
        (!listed.is_empty()).then_some(listed)
    })
}

fn model(line: &str) -> Option<Entry> {
    let (id, label) = line.split_once('\t')?;
    Some(Entry { name: id.trim().to_string(), detail: label.trim().to_string(), ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_start_has_its_own_log() {
        let profile = |arguments: &str| AgentProfile {
            executable: "agy".into(),
            config_dir: "/agy".into(),
            arguments: arguments.into(),
            ..Default::default()
        };
        let (first, second) = (log_arguments(&profile("")), log_arguments(&profile("")));
        assert_eq!(first[0], "--log-file");
        assert!(Path::new(&first[1]).starts_with(Path::new("/agy").join("log")));
        assert_ne!(first[1], second[1]);
        assert!(log_arguments(&profile("--log-file /x")).is_empty());
        assert!(log_arguments(&AgentProfile { executable: "claude".into(), ..profile("") }).is_empty());
    }

    #[test]
    fn finds_the_log_of_a_process() {
        let dir = std::env::temp_dir().join(format!("nucli-antigravity-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("log")).unwrap();
        let lines =
            "I 1 resolver.go:85] Model ID x\nI 68 server.go:3345] Starting language server process with pid 41\n";
        fs::write(dir.join("log/cli-a.log"), lines).unwrap();
        assert!(log(&dir, 41, SystemTime::UNIX_EPOCH).is_some());
        assert!(log(&dir, 1, SystemTime::UNIX_EPOCH).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_quota_and_models() {
        let json = serde_json::json!({"command": {"data": {"groups": [
            {"name": "Gemini Models", "buckets": [{"window": "weekly", "remaining_fraction": 0.25, "reset_time": "2026-12-13T18:24:56Z"}]},
            {"name": "Claude Models", "buckets": [{"window": "daily", "remaining_fraction": 1}, {"window": "unknown", "remaining_fraction": 1}]}
        ]}}});
        let limits = quota(&json);
        assert_eq!(limits.len(), 2);
        assert_eq!((limits[0].label(), limits[0].percent), ("7d gemini models".to_string(), 75));
        assert_eq!(limits[1].minutes, 1440);
        assert_eq!(
            model("gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)").unwrap().detail,
            "Gemini 4 Hydrogen (High)"
        );
        assert!(model("Fetching available models...").is_none());
    }

    #[test]
    fn lists_saved_conversations() {
        let dir = std::env::temp_dir().join(format!("nucli-antigravity-history-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("cache")).unwrap();
        let summary = |id: &str, title: &str| serde_json::json!({"summary": {"ID": id, "Title": title, "UpdatedAt": "2026-12-04T08:57:21.268585Z", "WorkspaceURIs": ["file:///cache/visualization-authoring", "file:///work/my%20app"]}});
        let json = serde_json::json!({"conversations": {"a": summary("a-1", "Fix it"), "b": summary("b-2", "")}});
        fs::write(dir.join("cache/conversation_metadata.json"), json.to_string()).unwrap();
        let listed = conversations(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id.as_str(), listed[0].title.as_str()), ("a-1", "Fix it"));
        assert_eq!(listed[0].cwd, PathBuf::from("/work/my app"));
        let path = dir.join("brain/a-1/.system_generated/logs/transcript_full.jsonl");
        assert_eq!(conversation(&path).as_deref(), Some("a-1"));
        fs::remove_dir_all(dir).unwrap();
    }
}
