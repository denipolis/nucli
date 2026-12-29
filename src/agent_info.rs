use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::agent_kind::{Agent, AgentKind};
use crate::history;
use crate::paths;
use crate::transcript::{self, Entry, Format, Parsed};

pub use nucli_core::chips::AgentInfo;

pub struct Request {
    pub agent: String,
    pub pid: u32,
    pub cwd: PathBuf,
    pub started: Option<SystemTime>,
    pub conversation: Option<String>,
    pub taken: Vec<String>,
    pub screen: Option<String>,
    pub dirs: Vec<PathBuf>,
    pub usage: bool,
}

#[derive(Clone, Default)]
struct Found {
    memory: Vec<Entry>,
    skills: Vec<Entry>,
    servers: Vec<(String, PathBuf)>,
    windows: HashMap<String, u64>,
    models: Vec<Entry>,
    efforts: HashMap<String, Vec<String>>,
    long_context: bool,
}

type Discovered = HashMap<(String, PathBuf, PathBuf), (Instant, Found)>;

static DISCOVERED: Mutex<Option<Discovered>> = Mutex::new(None);
type Located = HashMap<(u32, Option<String>), PathBuf>;

static LOCATED: Mutex<Option<Located>> = Mutex::new(None);

type Listed = Vec<(Entry, Option<u64>, bool)>;

static PI_MODELS: Mutex<Option<crate::usage::Cache<Listed>>> = Mutex::new(None);

const ONE_MILLION: u64 = 1000000;

pub fn format(agent: &str) -> Option<Format> {
    AgentKind::from_executable(agent).and_then(|kind| kind.agent().format)
}

pub fn probe(request: &Request) -> AgentInfo {
    let mut info = AgentInfo { agent: request.agent.clone(), started: request.started, ..Default::default() };
    let Some(agent) = AgentKind::from_executable(&request.agent).map(AgentKind::agent) else { return info };
    let dirs = if request.dirs.is_empty() {
        agent.config.map(paths::expand).into_iter().collect()
    } else {
        request.dirs.clone()
    };
    let (transcript, conversation) = if agent.kind == AgentKind::Codex {
        follow_codex_fork(request, &dirs, locate_codex(request, &dirs))
    } else if let Some(reported) =
        (agent.kind == AgentKind::Pi).then(|| crate::pi::reported(request.pid, since(request))).flatten()
    {
        info.branch = reported.branch;
        (reported.file.filter(|file| file.is_file()), Some(reported.id))
    } else {
        (
            agent.format.and_then(|format| locate(format, request, &dirs, request.conversation.as_deref())),
            request.conversation.clone(),
        )
    };
    let config = transcript
        .as_ref()
        .and_then(|path| dirs.iter().find(|dir| path.starts_with(dir)))
        .or(dirs.first())
        .cloned()
        .unwrap_or_default();
    let mut parsed = transcript
        .as_ref()
        .zip(agent.format)
        .and_then(|(path, format)| transcript::read(path, format))
        .unwrap_or_default();
    let found = discover(agent, &config, &request.cwd);
    if agent.kind == AgentKind::Codex
        && let Some((model, effort)) = request.screen.as_deref().and_then(|screen| codex_screen_model(screen, &found))
    {
        if parsed.model.as_deref() != Some(&model) {
            parsed.window = None;
        }
        parsed.model = Some(model);
        parsed.effort = effort;
    }
    if parsed.model.is_none() {
        let reported = if agent.kind == AgentKind::Agy {
            dirs.iter()
                .find_map(|dir| crate::antigravity::selected_model(dir, request.pid, since(request)))
                .map(|model| (model, None))
        } else {
            request.screen.as_deref().and_then(|screen| crate::screen_model::read(agent.kind, screen))
        };
        if let Some((model, effort)) = reported {
            parsed.model = Some(model);
            parsed.effort = parsed.effort.or(effort);
        }
    }
    parsed.model = parsed.model.map(|model| model_id(model, &found.models));
    info.window = window(&parsed, &found, agent.kind);
    info.model = parsed.model.clone();
    info.effort = parsed.effort.clone();
    info.efforts = agent.effort.as_ref().map_or_else(Vec::new, |effort| {
        let model = parsed.model.as_deref().unwrap_or_default();
        found.efforts.get(model).cloned().unwrap_or_else(|| effort.levels.iter().map(ToString::to_string).collect())
    });
    info.tokens = parsed.tokens;
    info.compactions = parsed.compactions;
    info.conversation = parsed
        .conversation
        .clone()
        .or_else(|| {
            transcript.as_deref().filter(|_| agent.kind == AgentKind::Agy).and_then(crate::antigravity::conversation)
        })
        .or(conversation);
    info.memory = if parsed.memory.is_empty() { found.memory.clone() } else { parsed.memory.clone() };
    info.skills = skills(&parsed, &found);
    info.mcp = servers(&parsed, &found);
    info.models = found.models.clone();
    info.provider = parsed.provider.clone();
    info.replied = parsed.replied;
    info.cache_ttl = parsed.cache_ttl;
    info.turn = parsed.turn;
    info.codex_background = !parsed.codex_agents.is_empty();
    info.codex_agents = parsed.codex_agents.iter().cloned().collect();
    info.codex_agents.sort();
    info.turns = parsed.turns;
    if request.usage {
        let reading = agent.limits.map_or_else(
            || crate::usage::Reading { limits: parsed.limits.clone(), seen: parsed.limits_at, failing: false },
            |limits| limits(&config, &parsed),
        );
        info.limits = reading.limits;
        info.limits_seen = reading.seen;
    }
    info.transcript = transcript;
    info
}

pub fn keep_model(old: &AgentInfo, new: &mut AgentInfo) {
    let same = |info: &AgentInfo| (info.agent.clone(), info.started, info.conversation.clone());
    if new.model.is_none() && same(old) == same(new) {
        new.model = old.model.clone();
        new.effort = new.effort.take().or(old.effort.clone());
        new.efforts = old.efforts.clone();
        new.window = old.window;
    }
}

fn model_id(name: String, models: &[Entry]) -> String {
    let slug = name.to_lowercase().replace(['(', ')'], "").replace(' ', "-");
    let base = name.split(" (").next().unwrap_or_default();
    models
        .iter()
        .find(|model| model.name == name || model.detail == name)
        .or_else(|| models.iter().find(|model| model.name == slug || model.detail == base))
        .map_or(name, |model| model.name.clone())
}

fn window(parsed: &Parsed, found: &Found, kind: AgentKind) -> Option<u64> {
    let model = parsed.model.as_deref().unwrap_or_default();
    let known = parsed
        .window
        .or_else(|| (model.ends_with("[1m]") || found.long_context).then_some(ONE_MILLION))
        .or_else(|| found.windows.get(model).copied())
        .or_else(|| family_window(model));
    match known {
        Some(window) if kind != AgentKind::Codex && parsed.peak > window && window < ONE_MILLION => Some(ONE_MILLION),
        other => other,
    }
}

fn family_window(model: &str) -> Option<u64> {
    let model = model.to_lowercase();
    if ["claude", "opus", "sonnet", "haiku"].iter().any(|name| model.contains(name)) {
        Some(200000)
    } else if model.contains("gemini") {
        Some(1048576)
    } else if model.contains("gpt-4.1") {
        Some(1047576)
    } else if model.contains("gpt-5") {
        Some(400000)
    } else {
        None
    }
}

fn skills(parsed: &Parsed, found: &Found) -> Vec<Entry> {
    let mut skills: Vec<Entry> = if parsed.skills.is_empty() {
        found.skills.clone()
    } else {
        parsed
            .skills
            .iter()
            .map(|listed| match found.skills.iter().find(|skill| skill.name == listed.name) {
                Some(skill) => Entry {
                    path: listed.path.clone().or_else(|| skill.path.clone()),
                    detail: skill.detail.clone(),
                    description: if listed.description.is_empty() {
                        skill.description.clone()
                    } else {
                        listed.description.clone()
                    },
                    ..listed.clone()
                },
                None if listed.path.is_some() => listed.clone(),
                None => Entry { detail: "built-in".into(), ..listed.clone() },
            })
            .collect()
    };
    for used in &parsed.used_skills {
        match skills.iter_mut().find(|skill| skill.name == used.name) {
            Some(skill) => {
                skill.used = true;
                if skill.path.is_none() {
                    skill.path = used.path.clone();
                }
            }
            None => skills.push(used.clone()),
        }
    }
    skills.sort_by_key(|skill| !skill.used);
    skills
}

fn servers(parsed: &Parsed, found: &Found) -> Vec<Entry> {
    let mut servers: BTreeMap<String, Entry> = BTreeMap::new();
    for (name, file) in &found.servers {
        servers.entry(transcript::server_key(name)).or_insert_with(|| Entry {
            name: name.clone(),
            path: Some(file.clone()),
            ..Default::default()
        });
    }
    for (key, name) in &parsed.servers {
        let entry = servers.entry(key.clone()).or_default();
        if entry.name.is_empty() || entry.name == *key {
            entry.name = name.clone();
        }
    }
    for (key, calls) in &parsed.calls {
        let entry = servers.entry(key.clone()).or_default();
        if entry.name.is_empty() {
            entry.name = key.clone();
        }
        entry.used = true;
        entry.detail = if *calls == 1 { "1 call".into() } else { format!("{calls} calls") };
    }
    let mut list: Vec<Entry> = servers.into_values().collect();
    list.sort_by_key(|server| !server.used);
    list
}

fn resolve(template: &str, config: &Path, root: &Path) -> PathBuf {
    if let Some(rest) = template.strip_prefix("{config}/") {
        config.join(rest)
    } else if let Some(rest) = template.strip_prefix("./") {
        root.join(rest)
    } else {
        paths::expand(template)
    }
}

pub fn project_root(cwd: &Path) -> PathBuf {
    cwd.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(cwd).to_path_buf()
}

fn walked(cwd: &Path, to_root: bool) -> Vec<PathBuf> {
    let stop = if to_root { None } else { Some(project_root(cwd)) };
    let mut dirs = Vec::new();
    for dir in cwd.ancestors() {
        dirs.push(dir.to_path_buf());
        if stop.as_deref() == Some(dir) {
            break;
        }
    }
    dirs.reverse();
    dirs
}

fn files_matching(pattern: &str, base: impl Fn(&str) -> PathBuf) -> Vec<PathBuf> {
    if pattern.ends_with('/') {
        let folder = base(pattern);
        let mut files: Vec<PathBuf> = fs::read_dir(&folder)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|extension| extension == "md" || extension == "mdc"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        return files;
    }
    pattern.split('|').map(&base).find(|path| path.is_file()).into_iter().collect()
}

fn discover(agent: &Agent, config: &Path, cwd: &Path) -> Found {
    let key = (agent.command.to_string(), config.to_path_buf(), cwd.to_path_buf());
    let hit = DISCOVERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .get(&key)
        .filter(|(time, _)| time.elapsed() < Duration::from_secs(10))
        .map(|(_, found)| found.clone());
    if let Some(found) = hit {
        return found;
    }
    let found = scan(agent, config, cwd);
    let mut guard = DISCOVERED.lock().unwrap_or_else(PoisonError::into_inner);
    let cache = guard.get_or_insert_with(HashMap::new);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), found.clone()));
    found
}

fn scan(agent: &Agent, config: &Path, cwd: &Path) -> Found {
    let root = project_root(cwd);
    let mut found = Found::default();
    for pattern in agent.global_memory {
        for path in files_matching(pattern, |part| resolve(part, config, &root)) {
            found.memory.push(transcript::memory_entry(&path, "user"));
        }
    }
    let dirs = walked(cwd, agent.to_root);
    for dir in &dirs {
        for pattern in agent.memory {
            for path in files_matching(pattern, |part| dir.join(part)) {
                if !found.memory.iter().any(|entry| entry.path.as_ref() == Some(&path)) {
                    let detail = if pattern.contains("local") { "local" } else { "project" };
                    found.memory.push(transcript::memory_entry(&path, detail));
                }
            }
        }
    }
    for folder in agent.skills.iter().rev() {
        for dir in dirs.iter().rev() {
            skills_in(&dir.join(folder), "project", "", &mut found.skills, 1);
        }
    }
    for folder in agent.global_skills {
        skills_in(&resolve(folder, config, &root), "user", "", &mut found.skills, 1);
    }
    match agent.kind {
        AgentKind::Claude => {
            for dir in dirs.iter().rev() {
                commands_in(&dir.join(".claude/commands"), "project", "", &mut found.skills);
            }
            commands_in(&config.join("commands"), "user", "", &mut found.skills);
            claude_plugins(config, &mut found.skills);
            claude_servers(config, cwd, &root, &mut found.servers);
            claude_windows(config, &mut found);
        }
        AgentKind::Pi => {
            pi_windows(config, &mut found);
            pi_models(config, &mut found);
        }
        AgentKind::Agy => found.models = crate::antigravity::models(),
        AgentKind::Codex => codex_models(config, &mut found),
        _ => {}
    }
    for (template, key) in agent.mcp {
        let file = resolve(template, config, &root);
        let names = if file.extension().is_some_and(|extension| extension == "toml") {
            toml_tables(&fs::read_to_string(&file).unwrap_or_default(), key)
        } else {
            read_json(&file)[*key].as_object().map(|servers| servers.keys().cloned().collect()).unwrap_or_default()
        };
        for name in names {
            if !found.servers.iter().any(|(existing, _)| *existing == name) {
                found.servers.push((name, file.clone()));
            }
        }
    }
    found
}

fn read_json(path: &Path) -> Value {
    fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn toml_tables(text: &str, key: &str) -> Vec<String> {
    let prefix = format!("[{key}.");
    let mut names: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix(&prefix) else { continue };
        let name = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next().unwrap_or_default(),
            None => rest.split(['.', ']']).next().unwrap_or_default(),
        };
        if !name.is_empty() && !names.iter().any(|existing| existing == name) {
            names.push(name.to_string());
        }
    }
    names
}

pub fn frontmatter(text: &str) -> (Option<String>, String) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, String::new());
    }
    let (mut name, mut description) = (None, String::new());
    for line in lines.take_while(|line| line.trim() != "---") {
        let value = |key: &str| line.strip_prefix(key).map(|value| value.trim().trim_matches(['"', '\'']).to_string());
        if let Some(value) = value("name:") {
            name = Some(value).filter(|value| !value.is_empty());
        } else if let Some(value) = value("description:").filter(|value| !value.starts_with(['>', '|'])) {
            description = value;
        }
    }
    (name, description)
}

fn skills_in(folder: &Path, detail: &str, prefix: &str, skills: &mut Vec<Entry>, depth: usize) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    dirs.sort();
    for dir in dirs {
        let file = dir.join("SKILL.md");
        if !file.is_file() {
            if depth > 0 {
                skills_in(&dir, detail, prefix, skills, depth - 1);
            }
            continue;
        }
        let mut head = String::new();
        if let Ok(opened) = File::open(&file) {
            let _ = opened.take(4096).read_to_string(&mut head);
        }
        let (name, description) = frontmatter(&head);
        let name = name.unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
        let name = if prefix.is_empty() { name } else { format!("{prefix}:{name}") };
        if !skills.iter().any(|skill| skill.name == name) {
            skills.push(Entry { name, path: Some(file), detail: detail.into(), description, used: false });
        }
    }
}

fn commands_in(folder: &Path, detail: &str, prefix: &str, skills: &mut Vec<Entry>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "md"))
        .collect();
    files.sort();
    for file in files {
        let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let name = if prefix.is_empty() { stem } else { format!("{prefix}:{stem}") };
        if !skills.iter().any(|skill| skill.name == name) {
            let (_, description) = frontmatter(&fs::read_to_string(&file).unwrap_or_default());
            skills.push(Entry { name, path: Some(file), detail: detail.into(), description, used: false });
        }
    }
}

fn claude_plugins(config: &Path, skills: &mut Vec<Entry>) {
    let installed = read_json(&config.join("plugins/installed_plugins.json"));
    let enabled = read_json(&config.join("settings.json"))["enabledPlugins"].clone();
    for (key, installs) in installed["plugins"].as_object().into_iter().flatten() {
        if enabled.is_object() && enabled[key] != true {
            continue;
        }
        let plugin = key.split('@').next().unwrap_or(key);
        let Some(path) = installs[0]["installPath"].as_str() else { continue };
        skills_in(&Path::new(path).join("skills"), "plugin", plugin, skills, 0);
        commands_in(&Path::new(path).join("commands"), "plugin", plugin, skills);
    }
}

fn claude_servers(config: &Path, cwd: &Path, root: &Path, servers: &mut Vec<(String, PathBuf)>) {
    let file = if config == paths::expand("~/.claude") {
        paths::expand("~/.claude.json")
    } else {
        config.join(".claude.json")
    };
    let json = read_json(&file);
    let project = |path: &Path| json["projects"][path.to_string_lossy().as_ref()]["mcpServers"].clone();
    for list in [json["mcpServers"].clone(), project(cwd), project(root)] {
        for name in list.as_object().into_iter().flat_map(|servers| servers.keys()) {
            if !servers.iter().any(|(existing, _)| existing == name) {
                servers.push((name.clone(), file.clone()));
            }
        }
    }
}

fn codex_models(config: &Path, found: &mut Found) {
    let json = read_json(&config.join("models_cache.json"));
    let mut models: Vec<&Value> =
        json["models"].as_array().into_iter().flatten().filter(|model| model["visibility"] == "list").collect();
    models.sort_by_key(|model| model["priority"].as_i64().unwrap_or(i64::MAX));
    for model in models {
        let Some(id) = model["slug"].as_str() else { continue };
        if let Some(window) = model["context_window"].as_u64() {
            let percent = model["effective_context_window_percent"].as_u64().unwrap_or(100);
            found.windows.insert(id.to_string(), window * percent / 100);
        }
        if let Some(levels) = model["supported_reasoning_levels"].as_array() {
            found.efforts.insert(
                id.to_string(),
                levels.iter().filter_map(|level| level["effort"].as_str()).map(String::from).collect(),
            );
        }
        found.models.push(Entry {
            name: id.to_string(),
            detail: model["display_name"].as_str().unwrap_or(id).to_string(),
            description: model["description"].as_str().unwrap_or_default().to_string(),
            ..Default::default()
        });
    }
}

fn claude_windows(config: &Path, found: &mut Found) {
    let model = read_json(&config.join("settings.json"))["model"].as_str().unwrap_or_default().to_string();
    found.long_context = model.ends_with("[1m]");
    let Ok(entries) = fs::read_dir(config.join("cache/model-catalog")) else { return };
    let mut models: Vec<(bool, Entry)> = Vec::new();
    for entry in entries.flatten() {
        let json = read_json(&entry.path());
        for model in json["catalog"]["config"]["models"].as_array().into_iter().flatten() {
            if let (Some(id), Some(window)) = (model["id"].as_str(), model["runtime"]["max_input_tokens"].as_u64()) {
                found.windows.insert(id.to_string(), window);
            }
            if let (Some(id), Some(levels)) = (model["id"].as_str(), model["runtime"]["effort_levels"].as_array()) {
                found
                    .efforts
                    .insert(id.to_string(), levels.iter().filter_map(Value::as_str).map(String::from).collect());
            }
            if let (Some(id), Some(name)) = (model["id"].as_str(), model["name"].as_str())
                && !models.iter().any(|(_, known)| known.name == id)
            {
                let entry = Entry {
                    name: id.to_string(),
                    detail: name.to_string(),
                    description: model["description"].as_str().unwrap_or_default().to_string(),
                    ..Default::default()
                };
                models.push((model["section"] != "main", entry));
            }
        }
    }
    models.sort_by_key(|(more, _)| *more);
    found.models.extend(models.into_iter().map(|(_, entry)| entry));
}

fn pi_windows(config: &Path, found: &mut Found) {
    let json = read_json(&config.join("models.json"));
    for provider in json["providers"].as_object().into_iter().flat_map(|providers| providers.values()) {
        for model in provider["models"].as_array().into_iter().flatten() {
            let Some(id) = model["id"].as_str() else { continue };
            if let Some(window) = model["contextWindow"].as_u64() {
                found.windows.insert(id.to_string(), window);
            }
            found.efforts.insert(id.to_string(), pi_thinking(model));
        }
    }
}

fn pi_thinking(model: &Value) -> Vec<String> {
    if model["reasoning"] != true {
        return vec!["off".into()];
    }
    let map = &model["thinkingLevelMap"];
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        .into_iter()
        .filter(|level| !map[level].is_null() || (!matches!(*level, "xhigh" | "max") && map.get(level).is_none()))
        .map(String::from)
        .collect()
}

fn pi_models(config: &Path, found: &mut Found) {
    let dir = config.to_path_buf();
    let key = dir.display().to_string();
    let listed = crate::usage::fetched(&PI_MODELS, key, Duration::from_secs(3600), move || {
        let output = crate::heartbeat::unseen(&mut Command::new(crate::agents::executable("pi")?))
            .args(["--offline", "--list-models"])
            .env("PI_CODING_AGENT_DIR", &dir)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let listed = pi_listed(&String::from_utf8_lossy(&output.stdout));
        (!listed.is_empty()).then_some(listed)
    });
    for (entry, window, thinks) in listed {
        if !thinks {
            found.efforts.entry(entry.name.clone()).or_insert_with(|| vec!["off".into()]);
        }
        if let Some(window) = window {
            found.windows.entry(entry.name.clone()).or_insert(window);
        }
        found.models.push(entry);
    }
}

fn pi_listed(text: &str) -> Listed {
    let rows = text.lines().skip_while(|line| !line.starts_with("provider")).skip(1);
    let mut listed: Listed = Vec::new();
    for row in rows {
        let columns: Vec<&str> = row.split_whitespace().collect();
        let [_, id, context, _, thinking, ..] = columns[..] else { continue };
        let (number, scale) = match context.strip_suffix(['K', 'k']) {
            Some(number) => (number, 1000.0),
            None => context.strip_suffix('M').map_or((context, 1.0), |number| (number, 1000000.0)),
        };
        let window = number.parse::<f64>().ok().map(|value| (value * scale) as u64);
        if !listed.iter().any(|(known, ..)| known.name == id) {
            let entry = Entry { name: id.to_string(), detail: id.to_string(), ..Default::default() };
            listed.push((entry, window, thinking != "no"));
        }
    }
    listed
}

fn since(request: &Request) -> SystemTime {
    request.started.map(|time| time - Duration::from_secs(5)).unwrap_or(UNIX_EPOCH)
}

fn locate(format: Format, request: &Request, dirs: &[PathBuf], id: Option<&str>) -> Option<PathBuf> {
    let since = since(request);
    if format == Format::Claude {
        let folders: Vec<PathBuf> = dirs.iter().map(|dir| history::claude_project_dir(dir, &request.cwd)).collect();
        return match id {
            Some(id) => folders.iter().map(|folder| folder.join(format!("{id}.jsonl"))).find(|file| file.is_file()),
            None => folders.iter().find_map(|folder| newest_since(folder, since, |_| true)),
        };
    }
    if format == Format::Antigravity {
        return dirs.iter().find_map(|dir| crate::antigravity::transcript(dir, request.pid, since, id));
    }
    let key = (request.pid, id.map(String::from));
    let cached = LOCATED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .get(&key)
        .filter(|path| path.is_file() && !claimed(path, &request.taken))
        .cloned();
    if cached.is_some() {
        return cached;
    }
    let found = dirs.iter().find_map(|dir| match format {
        Format::Codex => codex_rollout(dir, &request.cwd, id, since, &request.taken, request.screen.as_deref()),
        Format::Pi => {
            let folder = history::pi_session_dir(dir, &request.cwd);
            match id {
                Some(id) => newest_since(&folder, UNIX_EPOCH, |name| name.ends_with(&format!("_{id}.jsonl"))),
                None => newest_since(&folder, since, |_| true),
            }
        }
        Format::Gemini => {
            let slug = read_json(&dir.join("projects.json"))["projects"][request.cwd.to_string_lossy().as_ref()]
                .as_str()
                .map(String::from)?;
            newest_since(&dir.join("tmp").join(slug).join("chats"), since, |name| name.starts_with("session-"))
        }
        Format::Claude | Format::Antigravity => None,
    })?;
    let mut guard = LOCATED.lock().unwrap_or_else(PoisonError::into_inner);
    let located = guard.get_or_insert_with(HashMap::new);
    if located.len() >= 64 {
        located.clear();
    }
    located.insert(key, found.clone());
    Some(found)
}

fn follow_codex_fork(
    request: &Request,
    dirs: &[PathBuf],
    (path, conversation): (Option<PathBuf>, Option<String>),
) -> (Option<PathBuf>, Option<String>) {
    let fork =
        path.as_deref().filter(|_| request.screen.as_deref().and_then(codex_screen_id).is_none()).and_then(|path| {
            let parent = path.file_stem()?.to_str()?;
            let written = fs::metadata(path).and_then(|metadata| metadata.modified()).ok()?;
            dirs.iter().flat_map(|dir| history::codex_files(dir)).filter(|(_, modified)| *modified >= written).find_map(
                |(file, _)| {
                    let (from, _) = history::codex_fork(&file)?;
                    (parent.ends_with(&from)
                        && !claimed(&file, &request.taken)
                        && history::codex_thread(&file).0.is_some())
                    .then_some(file)
                },
            )
        });
    match fork {
        Some(fork) => {
            let id = fork
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.get(stem.len().checked_sub(36)?..));
            let id = id.map(String::from);
            (Some(fork), id)
        }
        None => (path, conversation),
    }
}

fn locate_codex(request: &Request, dirs: &[PathBuf]) -> (Option<PathBuf>, Option<String>) {
    let screen = request.screen.as_deref();
    let screen_id = screen.and_then(codex_screen_id);
    let id = screen_id.or(request.conversation.as_deref());
    let remember = |path: Option<&Path>| {
        let mut located = LOCATED.lock().unwrap_or_else(PoisonError::into_inner);
        let located = located.get_or_insert_with(HashMap::new);
        let key = (request.pid, None);
        if let Some(path) = path {
            located.insert(key, path.to_path_buf());
        } else {
            located.remove(&key);
        }
    };
    if screen_id.is_some_and(|id| request.taken.iter().any(|taken| taken == id)) {
        remember(None);
        return (None, None);
    }
    let path = locate(Format::Codex, request, dirs, id);
    let prompt = screen.filter(|_| screen_id.is_none()).and_then(codex_screen_prompt);
    let footer = screen.filter(|_| screen_id.is_none() && prompt.is_none()).and_then(codex_footer_title);
    if prompt.is_none() && footer.is_none() {
        if screen_id.is_some() {
            remember(path.as_deref());
        }
        return (path, id.map(String::from));
    }
    if prompt.as_ref().is_some_and(String::is_empty) {
        if path.as_ref().is_some_and(|path| history::codex_thread(path).1.is_some()) {
            if let Some(located) = LOCATED.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                located.retain(|(pid, _), _| *pid != request.pid);
            }
            return (None, None);
        }
        return (path, id.map(String::from));
    }
    let matches = |path: &Path| {
        let (cwd, title) = history::codex_thread(path);
        cwd.as_deref() == Some(&request.cwd)
            && title.is_some_and(|title| {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                !title.is_empty()
                    && (prompt.as_ref().is_some_and(|prompt| prompt.starts_with(&title))
                        || footer.as_ref().is_some_and(|(prefix, truncated)| {
                            if *truncated { title.starts_with(prefix) } else { title == *prefix }
                        }))
            })
    };
    if path.as_deref().is_some_and(matches) {
        return (path, id.map(String::from));
    }
    let mut candidates = dirs
        .iter()
        .flat_map(|dir| history::codex_files(dir))
        .map(|(path, _)| path)
        .filter(|path| !claimed(path, &request.taken) && matches(path));
    if let Some(candidate) = candidates.next()
        && candidates.next().is_none()
    {
        remember(Some(&candidate));
        return (Some(candidate), None);
    }
    (path, id.map(String::from))
}

fn newest_since(folder: &Path, since: SystemTime, accept: impl Fn(&str) -> bool) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let modified = entry.metadata().ok()?.modified().ok()?;
            (name.ends_with(".jsonl") && accept(&name) && modified >= since).then(|| (modified, entry.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn claimed(path: &Path, taken: &[String]) -> bool {
    path.file_stem().is_some_and(|stem| taken.iter().any(|id| stem.to_string_lossy().ends_with(id.as_str())))
}

fn shown(screen: &str, prompt: &str) -> bool {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(command) = prompt.strip_prefix('!') {
        return words(screen).contains(&format!("• You ran {}", words(command).chars().take(39).collect::<String>()));
    }
    let prompt: String = words(prompt).chars().take(40).collect();
    !prompt.is_empty() && words(screen).contains(&prompt)
}

fn codex_screen_model(screen: &str, found: &Found) -> Option<(String, Option<String>)> {
    let lines: Vec<String> = screen.lines().map(String::from).collect();
    let (name, effort) = if let Some(header) = lines.iter().rposition(|line| crate::chat::codex::status_panel(line)) {
        let model =
            lines[header + 1..].iter().find_map(|line| crate::chat::codex::screen_text(line).strip_prefix("Model:"))?;
        let (name, details) = model.trim().split_once(" (reasoning ")?;
        (name, details.split([',', ')']).next()?)
    } else {
        let bottom = crate::strip::input_rows(&lines)
            .map(|(_, bottom)| bottom)
            .or_else(|| lines.iter().rposition(|line| line.trim_start().starts_with('›')))?;
        let (model, _) = lines.get(bottom + 1..)?.iter().find_map(|line| line.trim().split_once(" · "))?;
        model.strip_suffix(" fast").unwrap_or(model).rsplit_once(' ')?
    };
    let known = found
        .models
        .iter()
        .find(|model| model.detail.eq_ignore_ascii_case(name) || model.name.eq_ignore_ascii_case(name));
    let effort = effort.trim();
    let listed = known.and_then(|model| found.efforts.get(&model.name));
    if !matches!(
        effort,
        "default" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" | "persistent"
    ) && !listed.is_some_and(|levels| levels.iter().any(|level| level == effort))
    {
        return None;
    }
    let model = known.map(|model| model.name.clone()).unwrap_or_else(|| name.to_lowercase().replace(' ', "-"));
    Some((model, Some(effort.to_string())))
}

fn codex_screen_id(screen: &str) -> Option<&str> {
    let lines: Vec<&str> = screen.lines().map(crate::chat::codex::screen_text).collect();
    let header = lines
        .iter()
        .rposition(|line| crate::chat::codex::status_panel(line) || line.starts_with(">_ OpenAI Codex ("))?;
    lines[header + 1..].iter().find_map(|line| {
        let id = line.strip_prefix("Session ID:").or_else(|| line.strip_prefix("Session:"))?.trim();
        uuid::Uuid::try_parse(id).ok().map(|_| id)
    })
}

pub(crate) fn codex_screen_prompt(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().map(crate::chat::codex::screen_text).collect();
    if lines.iter().any(|line| crate::chat::codex::status_panel(line)) {
        return None;
    }
    let header = lines.iter().rposition(|line| line.starts_with(">_ OpenAI Codex ("))?;
    let composer = lines.iter().rposition(|line| line.starts_with('›'))?;
    let history = lines.get(header + 1..composer)?;
    if let Some(first) = history.iter().position(|line| line.starts_with('›')) {
        let text = history[first].trim_start_matches('›');
        let prompt = std::iter::once(text).chain(history[first + 1..].iter().copied()).collect::<Vec<_>>().join(" ");
        return Some(prompt.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if let Some(first) = history.iter().position(|line| line.starts_with("• You ran ")) {
        let text = history[first].strip_prefix("• You ran ")?;
        let command = std::iter::once(text)
            .chain(history[first + 1..].iter().copied().take_while(|line| !line.is_empty() && !line.starts_with('└')))
            .collect::<Vec<_>>()
            .join(" ");
        return Some(format!("!{}", command.split_whitespace().collect::<Vec<_>>().join(" ")));
    }
    let art = |line: &&str| line.chars().all(|c| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c));
    let welcome = history.iter().filter(|line| !art(line)).count() <= 1
        || history.iter().any(|line| {
            line.starts_with("Tip:")
                || line.starts_with("To get started,")
                || line.split_whitespace().next() == Some("Local") && line.ends_with(" b cycle")
        });
    (welcome
        && lines[composer] == "› Ask Codex to do anything"
        && !history.iter().any(|line| line.starts_with(['•', '■', '◦'])))
    .then(String::new)
}

fn codex_footer_title(screen: &str) -> Option<(String, bool)> {
    let lines: Vec<&str> = screen.lines().map(crate::chat::codex::screen_text).collect();
    let composer = lines.iter().rposition(|line| line.starts_with('›'))?;
    let shortcut = lines[composer + 1..].iter().position(|line| line.contains("? for shortcuts"))? + composer + 1;
    let start = (composer + 1..shortcut).find(|&row| lines[row].contains(" · "))?;
    let footer = lines[start..shortcut].join(" ");
    let title = footer.splitn(3, " · ").nth(2)?.trim();
    let title = title.rsplit_once(" · ").filter(|(_, agent)| agent.ends_with(']')).map_or(title, |(title, _)| title);
    let truncated = title.ends_with('…') || title.ends_with("...");
    let title = title.trim_end_matches('…').trim_end_matches("...");
    (!title.is_empty()).then(|| (title.split_whitespace().collect::<Vec<_>>().join(" "), truncated))
}

pub fn codex_conversation(
    dir: &Path,
    cwd: &Path,
    started: SystemTime,
    taken: &[String],
    screen: &str,
) -> Option<String> {
    let path = codex_rollout(dir, cwd, None, started - Duration::from_secs(5), taken, Some(screen))?;
    transcript::read(&path, Format::Codex)?.conversation
}

fn codex_rollout(
    dir: &Path,
    cwd: &Path,
    id: Option<&str>,
    since: SystemTime,
    taken: &[String],
    screen: Option<&str>,
) -> Option<PathBuf> {
    let screen_id = screen.and_then(codex_screen_id);
    if screen_id.is_some_and(|id| taken.iter().any(|taken| taken == id)) {
        return None;
    }
    let day = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64 / 86400;
    let (first, last) = (day(since) - 1, day(SystemTime::now()) + 1);
    let mut files: Vec<(SystemTime, PathBuf)> = (first..=last)
        .flat_map(|days| {
            let (year, month, day) = civil(days);
            let folder =
                dir.join("sessions").join(format!("{year:04}")).join(format!("{month:02}")).join(format!("{day:02}"));
            fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|entry| {
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, entry.path()))
            })
        })
        .filter(|(modified, path)| *modified >= since && path.extension().is_some_and(|extension| extension == "jsonl"))
        .collect();
    files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    let named = |path: &Path, id: &str| path.file_stem().is_some_and(|stem| stem.to_string_lossy().ends_with(id));
    if let Some(id) = screen_id.or(id) {
        return files.into_iter().map(|(_, path)| path).find(|path| named(path, id)).or_else(|| {
            history::newest(&dir.join("sessions"), usize::MAX, usize::MAX)
                .into_iter()
                .map(|(path, _)| path)
                .find(|path| named(path, id))
        });
    }
    let mut empty = Vec::new();
    for (modified, path) in files.into_iter().filter(|(_, path)| !claimed(path, taken)) {
        let (folder, prompt) = history::codex_thread(&path);
        if folder.as_deref() != Some(cwd) {
            continue;
        }
        match (screen, prompt) {
            (None, _) => return Some(path),
            (Some(screen), Some(prompt)) if shown(screen, &prompt) => return Some(path),
            (Some(_), None) if modified <= since + Duration::from_secs(30) => empty.push(path),
            _ => {}
        }
    }
    if empty.len() == 1 { empty.pop() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nucli-agent-info-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn a_codex_welcome_with_its_logo_is_fresh() {
        let screen = ">_ OpenAI Codex (v0.179.0)\n   /tmp/project\n\n   ⢀⣀⣤⣶\n   ⠈⠻⣿⣿\n\n› Ask Codex to do anything";
        assert_eq!(codex_screen_prompt(screen), Some(String::new()));
    }

    #[test]
    fn a_codex_footer_title_leaves_out_the_agent() {
        let screen =
            "› Ask Codex to do anything\n  model · /tmp/project ·\n  Run a helper · Main [default]\n  ? for shortcuts";
        assert_eq!(codex_footer_title(screen), Some(("Run a helper".into(), false)));
    }

    #[test]
    fn computes_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20405), (2025, 11, 13));
        assert_eq!(civil(-1), (1969, 12, 31));
    }

    #[test]
    fn parses_config_snippets() {
        let toml = "[mcp_servers.github]\ncommand = \"x\"\n[mcp_servers.github.env]\nA = \"1\"\n[mcp_servers.\"my.server\"]\n[other]";
        assert_eq!(toml_tables(toml, "mcp_servers"), ["github", "my.server"]);
        let (name, description) = frontmatter("---\nname: pdf\ndescription: \"Read PDFs\"\n---\n# Body");
        assert_eq!((name.as_deref(), description.as_str()), (Some("pdf"), "Read PDFs"));
        assert_eq!(frontmatter("# no frontmatter").0, None);
    }

    #[test]
    fn discovers_codex_files() {
        let root = temp_dir("codex");
        let (home, repo) = (root.join("codex-home"), root.join("repo"));
        let cwd = repo.join("app");
        write(&repo.join(".git/HEAD"), "ref");
        write(&home.join("AGENTS.md"), "global");
        write(&repo.join("AGENTS.md"), "repo");
        write(&cwd.join("AGENTS.override.md"), "override");
        write(&cwd.join("AGENTS.md"), "ignored");
        write(&repo.join(".agents/skills/pdf/SKILL.md"), "---\nname: pdf\ndescription: PDFs\n---");
        write(&home.join("config.toml"), "[mcp_servers.github]\ncommand = \"gh\"");
        write(
            &home.join("models_cache.json"),
            concat!(
                r#"{"models":[{"slug":"model-b","display_name":"Model B","description":"Second","visibility":"list","priority":2,"context_window":100000,"effective_context_window_percent":95,"supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]},"#,
                r#"{"slug":"model-hidden","visibility":"hide","priority":0},"#,
                r#"{"slug":"model-a","display_name":"Model A","visibility":"list","priority":1}]}"#,
            ),
        );
        let started = SystemTime::now() - Duration::from_secs(60);
        let (year, month, day) = civil(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 / 86400);
        let rollout = home.join(format!("sessions/{year:04}/{month:02}/{day:02}/rollout-2025-c-9.jsonl"));
        let cwd_text = cwd.to_string_lossy().replace('\\', "\\\\");
        write(
            &rollout,
            &format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"c-9\",\"cwd\":\"{cwd_text}\"}}}}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"total_tokens\":5000}},\"model_context_window\":200000}}}}}}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"function_call\",\"name\":\"mcp__github__issue\"}}}}\n"
            ),
        );
        let request = Request {
            agent: "codex".into(),
            pid: 4242,
            cwd: cwd.clone(),
            started: Some(started),
            conversation: None,
            taken: Vec::new(),
            screen: None,
            dirs: vec![home.clone()],
            usage: false,
        };
        let info = probe(&request);
        assert_eq!(info.transcript.as_deref(), Some(rollout.as_path()));
        assert_eq!((info.tokens, info.window), (Some(5000), Some(200000)));
        assert_eq!(info.conversation.as_deref(), Some("c-9"));
        let memory: Vec<_> = info.memory.iter().map(|entry| entry.path.clone().unwrap()).collect();
        assert_eq!(memory, [home.join("AGENTS.md"), repo.join("AGENTS.md"), cwd.join("AGENTS.override.md")]);
        assert_eq!(info.skills[0].name, "pdf");
        assert_eq!(info.mcp[0].name, "github");
        assert_eq!(info.mcp[0].detail, "1 call");
        assert!(info.mcp[0].used);
        let models: Vec<_> = info.models.iter().map(|model| (model.name.as_str(), model.detail.as_str())).collect();
        assert_eq!(models, [("model-a", "Model A"), ("model-b", "Model B")]);
        let found = discover(AgentKind::Codex.agent(), &home, &cwd);
        assert_eq!(found.windows.get("model-b"), Some(&95000));
        assert_eq!(found.efforts["model-b"], ["low", "high"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_codex_live_model_and_effort_from_the_footer() {
        let root = temp_dir("codex-footer");
        write(
            &root.join("models_cache.json"),
            r#"{"models":[{"slug":"gpt-6.3-astra","display_name":"GPT-6.3-Astra","visibility":"list","supported_reasoning_levels":[{"effort":"persistent"}]},{"slug":"gpt-6.1-terra","display_name":"GPT-6.1 Terra","visibility":"list"}]}"#,
        );
        let screen = |model: &str| {
            format!(
                "  >_ OpenAI Codex (v0.179.0)\n──────────────────────────────\n› Ask Codex to do anything\n──────────────────────────────\n  {model} · ~/project\n  ← for agents · ? for shortcuts"
            )
        };
        let mut request = Request {
            agent: "codex".into(),
            pid: 4243,
            cwd: root.clone(),
            started: Some(SystemTime::now()),
            conversation: None,
            taken: Vec::new(),
            screen: Some(screen("GPT-6.3-Astra persistent")),
            dirs: vec![root.clone()],
            usage: false,
        };
        let info = probe(&request);
        assert_eq!((info.model.as_deref(), info.effort.as_deref()), (Some("gpt-6.3-astra"), Some("persistent")));
        assert_eq!(info.efforts, ["persistent"]);
        request.screen = Some(screen("GPT-6.3-Astra persistent fast"));
        let info = probe(&request);
        assert_eq!((info.model.as_deref(), info.effort.as_deref()), (Some("gpt-6.3-astra"), Some("persistent")));
        request.screen = Some(screen("GPT-6.1 Terra high"));
        let info = probe(&request);
        assert_eq!((info.model.as_deref(), info.effort.as_deref()), (Some("gpt-6.1-terra"), Some("high")));
        assert!(info.efforts.contains(&"high".into()));
        request.screen = Some("  >_ OpenAI Codex (v0.179.0)\n     /project\n\n› Ask Codex to do anything\n\n  GPT-6.3-Astra persistent · ~/project\n  ← for agents · ? for shortcuts\n  ∞ Persistent".into());
        let info = probe(&request);
        assert_eq!((info.model.as_deref(), info.effort.as_deref()), (Some("gpt-6.3-astra"), Some("persistent")));
        request.screen = Some("  >_ Session status                                                                            v0.179.0\n  Overview   Configuration   Session\n  Model:               GPT-6.3-Astra (reasoning persistent, summaries auto)\n  esc close".into());
        assert_eq!(probe(&request).effort.as_deref(), Some("persistent"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn follows_codex_conversation_switches_in_the_same_process() {
        let root = temp_dir("codex-switches");
        let now = SystemTime::now();
        let (year, month, day) = civil(now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 / 86400);
        let folder = root.join(format!("sessions/{year:04}/{month:02}/{day:02}"));
        let id_a = "01900000-0000-7000-8000-000000000001";
        let id_b = "01900000-0000-7000-8000-000000000002";
        let path_a = folder.join(format!("rollout-a-{id_a}.jsonl"));
        let path_b = folder.join(format!("rollout-b-{id_b}.jsonl"));
        for (path, id, prompt) in [(&path_a, id_a, "Local probe A"), (&path_b, id_b, "Local probe B")] {
            write(
                path,
                &format!(
                    "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/work\"}}}}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"item_completed\",\"item\":{{\"type\":\"UserMessage\",\"content\":[{{\"type\":\"text\",\"text\":\"{prompt}\"}}]}}}}}}\n"
                ),
            );
        }
        assert_eq!(fs::metadata(&path_a).unwrap().len(), fs::metadata(&path_b).unwrap().len());
        let screen = |history: &str| {
            format!(
                "  >_ OpenAI Codex (v0.179.0)\n     /work\n\n  Tip: Use the desktop app.\n\n{history}\n› Ask Codex to do anything\n\n  GPT-6.2-Sol low · /work\n  ← for agents · ? for shortcuts"
            )
        };
        let mut request = Request {
            agent: "codex".into(),
            pid: 4244,
            cwd: PathBuf::from("/work"),
            started: Some(now),
            conversation: Some(id_a.into()),
            taken: Vec::new(),
            screen: Some(screen("› Local probe A\n\n■ Conversation interrupted")),
            dirs: vec![root.clone()],
            usage: false,
        };
        let info = probe(&request);
        assert_eq!(info.transcript.as_ref(), Some(&path_a));
        request.screen = Some(screen("› Local probe B\n\n■ Conversation interrupted"));
        let info = probe(&request);
        assert_eq!(info.transcript.as_ref(), Some(&path_b));
        assert_eq!(info.conversation.as_deref(), Some(id_b));
        request.conversation = Some(id_b.into());
        request.screen = Some(format!(
            "  >_ Session status                                                                            v0.179.0\n  Overview   Configuration   Session\n  Session:             {id_a}\n  esc close"
        ));
        let info = probe(&request);
        assert_eq!(info.transcript.as_ref(), Some(&path_a));
        assert_eq!(info.conversation.as_deref(), Some(id_a));
        request.conversation = Some(id_a.into());
        request.screen = Some(screen(""));
        let info = probe(&request);
        assert!(info.transcript.is_none() && info.conversation.is_none());
        request.conversation = Some(id_a.into());
        request.screen = Some("  >_ OpenAI Codex (v0.179.0)\n     /work\n\n  ⢀⣀⣤⣶⣶⣶⣤⣤⣀\n\n  Local  ⌃x b cycle\n  ⚠ weekly limit: 9% left · /status\n\n› Ask Codex to do anything\n\n  GPT-6.2-Sol low · /work\n  ← for agents · ? for shortcuts".into());
        let info = probe(&request);
        assert!(info.transcript.is_none() && info.conversation.is_none());
        request.conversation = Some(id_a.into());
        request.screen = Some("• A scrolled reply\n\n› Ask Codex to do anything\n\n  GPT-6.2-Sol low · /work · Local\n  probe B…\n  ← for agents · ? for shortcuts".into());
        assert_eq!(probe(&request).conversation.as_deref(), Some(id_b));
        request.conversation = None;
        request.screen = Some(screen("› Local probe B\n\n■ Conversation interrupted"));
        assert_eq!(probe(&request).conversation.as_deref(), Some(id_b));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn locates_a_reported_codex_session_beyond_recent_history() {
        let root = temp_dir("codex-older-switch");
        let folder = root.join("sessions/2025/01/01");
        let id = "01900000-0000-7000-8000-000000000003";
        let path = folder.join(format!("rollout-old-{id}.jsonl"));
        write(&path, "");
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1000000000))
            .unwrap();
        for index in 0..300 {
            write(&folder.join(format!("rollout-newer-{index}.jsonl")), "");
        }
        assert!(!history::codex_files(&root).iter().any(|(file, _)| file == &path));
        let screen = format!("  >_ Session status     v0.179.0\n  Session: {id}\n  esc close");
        assert_eq!(
            codex_rollout(
                &root,
                Path::new("/work"),
                None,
                SystemTime::now() - Duration::from_secs(5),
                &[],
                Some(&screen)
            ),
            Some(path)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn skips_codex_rollouts_other_tabs_claimed() {
        let home = temp_dir("codex-claimed");
        let now = SystemTime::now();
        let (year, month, day) = civil(now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 / 86400);
        let folder = home.join(format!("sessions/{year:04}/{month:02}/{day:02}"));
        let meta = r#"{"type":"session_meta","payload":{"cwd":"/work"}}"#;
        write(&folder.join("rollout-x-older.jsonl"), meta);
        write(&folder.join("rollout-y-newer.jsonl"), meta);
        let since = now - Duration::from_secs(60);
        let found = |taken: &[String]| {
            codex_rollout(&home, Path::new("/work"), None, since, taken, None)
                .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        };
        assert!(found(&[]).is_some());
        let one = found(&[]).unwrap();
        let other = if one.contains("older") { "newer" } else { "older" };
        let id = one.trim_end_matches(".jsonl").rsplit('-').next().unwrap().to_string();
        assert!(found(std::slice::from_ref(&id)).is_some_and(|name| name.contains(other)));
        assert_eq!(found(&["older".into(), "newer".into()]), None);
        let prompted = |prompt: &str| {
            format!(
                r#"{meta}
{{"type":"event_msg","payload":{{"type":"user_message","message":"{prompt}"}}}}"#
            )
        };
        write(&folder.join("rollout-x-older.jsonl"), &prompted("Rename the parser module"));
        write(&folder.join("rollout-y-newer.jsonl"), &prompted("Add a test for the totals"));
        let on = |screen: &str| {
            codex_rollout(&home, Path::new("/work"), None, since, &[], Some(screen))
                .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        };
        assert_eq!(on("  >_ Codex\n› Rename the parser\nmodule\n").as_deref(), Some("rollout-x-older.jsonl"));
        assert_eq!(on("› Add a test for the totals").as_deref(), Some("rollout-y-newer.jsonl"));
        assert_eq!(on("› Ask Codex to do anything"), None);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn matches_an_empty_codex_tab_when_the_rollout_is_unambiguous() {
        let home = temp_dir("codex-empty");
        let now = SystemTime::now();
        let (year, month, day) = civil(now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 / 86400);
        let folder = home.join(format!("sessions/{year:04}/{month:02}/{day:02}"));
        let id = "01900000-0000-7000-8000-000000000001";
        let empty = folder.join(format!("rollout-a-{id}.jsonl"));
        let other = folder.join("rollout-b-other.jsonl");
        let meta = r#"{"type":"session_meta","payload":{"cwd":"/work"}}"#;
        let since = now - Duration::from_secs(5);
        let search =
            |screen: &str, taken: &[String]| codex_rollout(&home, Path::new("/work"), None, since, taken, Some(screen));
        let composer = "› Ask anything";
        assert_eq!(search(composer, &[]), None);
        write(&empty, meta);
        write(
            &other,
            &format!(
                "{meta}\n{}",
                r#"{"type":"event_msg","payload":{"type":"user_message","message":"Run the fixtures"}}"#
            ),
        );
        assert_eq!(search(composer, &[]), Some(empty.clone()));
        assert_eq!(search("› Run the fixtures", &[]), Some(other.clone()));
        let modified = fs::metadata(&other).unwrap().modified().unwrap();
        write(&other, meta);
        File::options().write(true).open(&other).unwrap().set_modified(modified).unwrap();
        assert_eq!(search(composer, &[]), None);
        assert_eq!(search(composer, &["other".into()]), Some(empty.clone()));
        let status = format!("│ >_ Session status │\n│ Session: {id} │");
        assert_eq!(search(&status, &[]), Some(empty));
        assert_eq!(search(&status, &[id.into()]), None);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn matches_a_codex_conversation_started_with_a_shell_command() {
        let home = temp_dir("codex-shell-first");
        let now = SystemTime::now();
        let (year, month, day) = civil(now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 / 86400);
        let folder = home.join(format!("sessions/{year:04}/{month:02}/{day:02}"));
        let id = "01900000-0000-7000-8000-000000000001";
        let path = folder.join(format!("rollout-{id}.jsonl"));
        write(
            &path,
            &format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"/work\"}}}}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"<user_shell_command>\\n<command>\\nprintf fresh-shell\\n</command>\\n<result>\\nOutput:\\nfresh-shell\\n</result>\\n</user_shell_command>\"}}]}}}}"
            ),
        );
        let screen = "  >_ OpenAI Codex (v0.179.0)\n     /work\n\n• You ran printf fresh-shell\n  └ fresh-shell\n\n› Ask Codex to do anything\n\n  GPT-6.2-Sol low · /work";
        assert_eq!(codex_screen_prompt(screen).as_deref(), Some("!printf fresh-shell"));
        assert_eq!(history::codex_thread(&path).1.as_deref(), Some("!printf fresh-shell"));
        assert_eq!(
            codex_rollout(&home, Path::new("/work"), None, now - Duration::from_secs(60), &[], Some(screen)),
            Some(path)
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn merges_claude_listing_with_disk() {
        let root = temp_dir("claude");
        let (config, cwd) = (root.join("config"), root.join("work"));
        write(&cwd.join(".git/HEAD"), "ref");
        write(&config.join("skills/summary/SKILL.md"), "---\nname: summary\n---");
        write(&cwd.join(".mcp.json"), r#"{"mcpServers":{"redis":{}}}"#);
        write(
            &config.join("cache/model-catalog/x.json"),
            concat!(
                r#"{"catalog":{"config":{"models":[{"id":"claude-old","name":"Old","section":"overflow"},"#,
                r#"{"id":"claude-next","name":"Next","section":"main","runtime":{"max_input_tokens":1000000,"effort_levels":["low","max"]}}]}}}"#,
            ),
        );
        let transcript = history::claude_project_dir(&config, &cwd).join("s-1.jsonl");
        write(
            &transcript,
            concat!(
                r#"{"type":"attachment","attachment":{"type":"skill_listing","content":"- summary: Short\n- update-config: Settings"}}"#,
                "\n",
                r#"{"type":"assistant","message":{"model":"claude-next","usage":{"input_tokens":300000},"content":[{"type":"tool_use","name":"mcp__redis__get"}]}}"#,
                "\n",
            ),
        );
        let request = Request {
            agent: "claude".into(),
            pid: 1,
            cwd: cwd.clone(),
            started: None,
            conversation: Some("s-1".into()),
            taken: Vec::new(),
            screen: None,
            dirs: vec![config.clone()],
            usage: false,
        };
        let info = probe(&request);
        assert_eq!(info.window, Some(1000000));
        assert_eq!(info.tokens, Some(300000));
        assert_eq!(info.efforts, ["low", "max"]);
        let models: Vec<_> = info.models.iter().map(|model| (model.name.as_str(), model.detail.as_str())).collect();
        assert_eq!(models, [("claude-next", "Next"), ("claude-old", "Old")]);
        let skills: Vec<_> = info.skills.iter().map(|skill| (skill.name.as_str(), skill.detail.as_str())).collect();
        assert_eq!(skills, [("summary", "user"), ("update-config", "built-in")]);
        assert_eq!(info.mcp.len(), 1);
        assert_eq!(info.mcp[0].path.as_deref(), Some(cwd.join(".mcp.json").as_path()));
        assert!(info.mcp[0].used);
        assert_eq!(info.memory, Vec::new());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lists_the_thinking_levels_pi_allows() {
        let levels = |model: Value| pi_thinking(&model).join(" ");
        assert_eq!(levels(serde_json::json!({"reasoning": false})), "off");
        assert_eq!(levels(serde_json::json!({"reasoning": true})), "off minimal low medium high");
        assert_eq!(
            levels(serde_json::json!({"reasoning": true, "thinkingLevelMap": {"minimal": null, "max": "max"}})),
            "off low medium high max"
        );
    }

    #[test]
    fn shows_the_model_of_a_new_claude_chat() {
        let root = temp_dir("claude-new");
        let (config, cwd) = (root.join("config"), root.join("work"));
        write(
            &config.join("cache/model-catalog/x.json"),
            r#"{"catalog":{"config":{"models":[{"id":"claude-a-1","name":"A 1","section":"main","runtime":{"max_input_tokens":500000}},{"id":"claude-b-2","name":"B 2","section":"main"}]}}}"#,
        );
        let screen =
            |model: &str| Some(format!(" ▐▛███▛█   Claude Code v2.1.354\n▝▜██████▀  {model} · Claude Max\n\n❯"));
        let mut request = Request {
            agent: "claude".into(),
            pid: 1,
            cwd: cwd.clone(),
            started: None,
            conversation: Some("s-1".into()),
            taken: Vec::new(),
            screen: screen("A 1 with high effort"),
            dirs: vec![config.clone()],
            usage: false,
        };
        let model = |info: &AgentInfo| info.model.clone().unwrap_or_default();
        let fresh = probe(&request);
        assert_eq!((model(&fresh).as_str(), fresh.effort.as_deref()), ("claude-a-1", Some("high")));
        assert_eq!((fresh.window, fresh.transcript.as_ref()), (Some(500000), None));
        request.screen = screen("Unlisted 9");
        assert_eq!(model(&probe(&request)), "Unlisted 9");

        request.screen = Some("❯ /help".into());
        let mut scrolled = probe(&request);
        assert_eq!(scrolled.model, None);
        keep_model(&fresh, &mut scrolled);
        assert_eq!((model(&scrolled).as_str(), scrolled.window), ("claude-a-1", Some(500000)));
        let mut other = AgentInfo { conversation: Some("s-2".into()), ..probe(&request) };
        keep_model(&fresh, &mut other);
        assert_eq!(other.model, None);

        let transcript = history::claude_project_dir(&config, &cwd).join("s-1.jsonl");
        let mut lines = String::from(
            "{\"type\":\"assistant\",\"message\":{\"model\":\"claude-b-2\",\"usage\":{\"input_tokens\":7}}}\n",
        );
        write(&transcript, &lines);
        request.screen = screen("A 1");
        assert_eq!(model(&probe(&request)), "claude-b-2");
        lines.push_str("{\"type\":\"user\",\"message\":{\"content\":\"<local-command-stdout>Set model to `A 1` and saved as your default for new sessions</local-command-stdout>\"}}\n");
        write(&transcript, &lines);
        assert_eq!(model(&probe(&request)), "claude-a-1");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn follows_antigravity_conversations() {
        let root = temp_dir("antigravity");
        let (home, cwd) = (root.join("agy"), root.join("work"));
        let log = home.join("log/cli-1.log");
        let turn =
            |model: &str| format!("{{\"type\": \"PLANNER_RESPONSE\", \"model\": \"{model}\", \"input_tokens\": 7}}\n");
        let transcript = |id: &str| home.join(format!("brain/{id}/.system_generated/logs/transcript_full.jsonl"));
        write(&home.join("log/cli-0.log"), "I1 server.go] Starting language server process with pid 1\n");
        write(
            &log,
            "I1 server.go] Starting language server process with pid 4242\nI2 m.go:379] Propagating selected model override to backend: label=\"Gemini C (High)\"\n",
        );
        write(&transcript("a-1"), &turn("gemini-a"));
        write(&transcript("b-2"), &turn("gemini-b"));
        let request = Request {
            agent: "agy".into(),
            pid: 4242,
            cwd,
            started: Some(SystemTime::now() - Duration::from_secs(60)),
            conversation: None,
            taken: Vec::new(),
            screen: None,
            dirs: vec![home.clone()],
            usage: false,
        };
        let info = probe(&request);
        assert_eq!((info.model.as_deref(), info.transcript), (Some("Gemini C (High)"), None));
        let mut text = fs::read_to_string(&log).unwrap();
        text.push_str("I2 x.go] Streaming conversation a-1\n");
        fs::write(&log, text).unwrap();
        let info = probe(&request);
        assert_eq!(info.transcript.as_deref(), Some(transcript("a-1").as_path()));
        assert_eq!((info.model.as_deref(), info.tokens, info.window), (Some("gemini-a"), Some(7), Some(1048576)));
        let mut text = fs::read_to_string(&log).unwrap();
        text.push_str("I3 server.go] Sending user message to conversation b-2 (items=1)\n");
        fs::write(&log, text).unwrap();
        assert_eq!(probe(&request).model.as_deref(), Some("gemini-b"));
        let mut text = fs::read_to_string(&log).unwrap();
        text.push_str("I4 x.go] Streaming conversation c-3\n");
        fs::write(&log, text).unwrap();
        assert_eq!(probe(&request).transcript, None);
        fs::remove_file(&log).unwrap();
        let request = Request { conversation: Some("a-1".into()), ..request };
        assert_eq!(probe(&request).transcript.as_deref(), Some(transcript("a-1").as_path()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_reported_models_by_id() {
        let entry = |name: &str, detail: &str| Entry { name: name.into(), detail: detail.into(), ..Default::default() };
        let models = [entry("claude-a-1", "A 1"), entry("gemini-4-b-xhigh", "Gemini B (XHigh)")];
        let id = |name: &str| model_id(name.into(), &models);
        assert_eq!(id("claude-a-1"), "claude-a-1");
        assert_eq!(id("A 1 (1M context)"), "claude-a-1");
        assert_eq!(id("Gemini B (XHigh)"), "gemini-4-b-xhigh");
        assert_eq!(id("Gemini 4 B (XHigh)"), "gemini-4-b-xhigh");
        assert_eq!(id("Gemini 5 (High)"), "Gemini 5 (High)");
    }

    #[test]
    fn lists_pi_models() {
        let text = "provider  model                                 context  max-out  thinking  images\nsplash    unsloth/Qwen4-35B-A3B-GGUF:UD-Q4_K_M  1.0M     32.8K    yes       yes\nanthropic claude-sonnet-4-5  200K  64K  yes  yes\nopenrouter claude-sonnet-4-5  200K  64K  yes  yes\n";
        let listed = pi_listed(text);
        assert_eq!(listed.len(), 2);
        assert_eq!((listed[0].0.name.as_str(), listed[0].1), ("unsloth/Qwen4-35B-A3B-GGUF:UD-Q4_K_M", Some(1000000)));
        assert_eq!(listed[1].1, Some(200000));
        assert!(pi_listed("No models available. Use /login.").is_empty());
    }

    #[test]
    fn grows_unknown_windows() {
        let parsed = Parsed { model: Some("claude-sonnet".into()), peak: 250000, ..Default::default() };
        assert_eq!(window(&parsed, &Found::default(), AgentKind::Claude), Some(1000000));
        let parsed = Parsed { model: Some("local-model".into()), ..Default::default() };
        assert_eq!(window(&parsed, &Found::default(), AgentKind::Claude), None);
        let parsed =
            Parsed { model: Some("gpt-6.2-sol".into()), peak: 800000, window: Some(400000), ..Default::default() };
        assert_eq!(window(&parsed, &Found::default(), AgentKind::Codex), Some(400000));
    }
}
