use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::process::Command;
use std::time::Duration;

use gpui::{App, BorrowAppContext, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use nucli_core::chips::Entry;

use crate::agent_kind::AgentKind;
use crate::agents::{self, AgentProfile};
use crate::picks::now;
use crate::programs::{self, Run};
use crate::{paths, settings};

const PATIENCE: Duration = Duration::from_secs(30);
const MARK: &str = "nucli-models-mark";
pub const FRESH: u64 = 600;
pub const HOUR: u64 = 3600;
const NEWEST: &str = "Always the newest";
const FIXED: &str = "One version";

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub about: String,
    pub group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
}

pub struct Source {
    pub ask: Ask,
    pub read: fn(&str) -> Vec<Model>,
}

pub enum Ask {
    Command { arguments: &'static [&'static str], input: &'static str },
    File(&'static str),
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct List {
    seen: u64,
    models: Vec<Model>,
}

#[derive(Default)]
pub struct Models {
    lists: HashMap<String, List>,
    asked: HashMap<String, u64>,
    asking: HashSet<String>,
}

impl Global for Models {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Listed,
    Asking,
    Silent,
    Unused,
}

fn key(profile: &AgentProfile) -> String {
    let mut hasher = DefaultHasher::new();
    paths::expand(profile.executable.trim()).hash(&mut hasher);
    for (name, value) in profile.environment() {
        (name, paths::expand(&value)).hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

fn source(profile: &AgentProfile) -> Option<&'static Source> {
    profile.kind().map(AgentKind::agent).filter(|agent| agent.model_flag.is_some())?.models.as_ref()
}

fn unused(profile: &AgentProfile) -> bool {
    let own_folder = profile.kind().is_some_and(|kind| kind.agent().config_variable.is_some());
    own_folder && profile.data_dir().is_some_and(|dir| !dir.is_dir())
}

pub fn of<'a>(profile: &AgentProfile, cx: &'a App) -> &'a [Model] {
    let list = cx.try_global::<Models>().and_then(|models| models.lists.get(&key(profile)));
    list.map_or(&[], |list| &list.models)
}

pub fn efforts(profile: &AgentProfile, model: Option<&str>, models: &[Model]) -> Vec<String> {
    let Some(start) = profile.kind().and_then(|kind| kind.agent().start_effort.as_ref()) else { return Vec::new() };
    let plain = |id: &str| id.trim().trim_end_matches("[1m]").to_string();
    let model = plain(model.unwrap_or(&profile.model));
    let known = models.iter().find(|known| plain(&known.id) == model);
    if let Some(levels) = known.and_then(|known| known.efforts.clone()) {
        return levels;
    }
    let mut lists = models.iter().filter_map(|model| model.efforts.as_ref()).filter(|levels| levels.len() > 1);
    match lists.next() {
        Some(first) => {
            first.iter().filter(|level| lists.clone().all(|levels| levels.contains(level))).cloned().collect()
        }
        None => start.choices.iter().map(|(level, _)| level.to_string()).collect(),
    }
}

pub fn state(profile: &AgentProfile, cx: &App) -> State {
    let key = key(profile);
    match cx.try_global::<Models>() {
        Some(models) if models.lists.get(&key).is_some_and(|list| !list.models.is_empty()) => State::Listed,
        _ if unused(profile) => State::Unused,
        Some(models) if models.asked.contains_key(&key) && !models.asking.contains(&key) => State::Silent,
        _ => State::Asking,
    }
}

pub fn entries(models: &[Model], once: bool) -> Vec<Entry> {
    let mut names = HashSet::new();
    models
        .iter()
        .filter(|model| !once || model.name.is_empty() || names.insert(&model.name))
        .map(|model| Entry {
            name: model.id.clone(),
            detail: model.name.clone(),
            description: match (model.name == model.id || model.name.is_empty(), model.about.is_empty()) {
                (true, _) => model.about.clone(),
                (false, true) => model.name.clone(),
                (false, false) => format!("{}: {}", model.name, model.about),
            },
            ..Default::default()
        })
        .collect()
}

fn file() -> std::path::PathBuf {
    paths::cache_dir().join("models.json")
}

pub fn ensure(age: u64, cx: &mut App) {
    if !cx.has_global::<Models>() {
        let lists = std::fs::read(file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
        cx.set_global(Models { lists: lists.unwrap_or_default(), ..Default::default() });
    }
    let now = now();
    for profile in settings::get(cx).agents.clone() {
        let Some(source) = source(&profile).filter(|_| !unused(&profile)) else { continue };
        let key = key(&profile);
        let models = cx.global::<Models>();
        let last = models.asked.get(&key).copied().max(models.lists.get(&key).map(|list| list.seen)).unwrap_or(0);
        if models.asking.contains(&key) || (last..=last + age).contains(&now) {
            continue;
        }
        cx.update_global::<Models, _>(|models, _| models.asking.insert(key.clone()));
        cx.spawn(async move |cx| {
            let listed = cx.background_executor().spawn(async move { ask(&profile, source) }).await;
            cx.update(|cx| finish(key, listed, cx));
        })
        .detach();
    }
}

fn finish(key: String, listed: Vec<Model>, cx: &mut App) {
    let kept: HashSet<String> = settings::get(cx).agents.iter().map(self::key).collect();
    let lists = cx.update_global::<Models, _>(|models, _| {
        models.asking.remove(&key);
        models.asked.insert(key.clone(), now());
        if listed.is_empty() {
            return None;
        }
        models.lists.insert(key, List { seen: now(), models: listed });
        models.lists.retain(|key, _| kept.contains(key));
        serde_json::to_vec(&models.lists).ok()
    });
    if let Some(lists) = lists {
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = paths::write_atomic(&file(), &lists) {
                    eprintln!("models: {error}");
                }
            })
            .detach();
    }
    cx.refresh_windows();
}

fn ask(profile: &AgentProfile, source: &Source) -> Vec<Model> {
    let text = match source.ask {
        Ask::File(name) => profile.data_dir().and_then(|dir| std::fs::read_to_string(dir.join(name)).ok()),
        Ask::Command { arguments, input } => answer(profile, arguments, input),
    };
    let mut models = text.map(|text| (source.read)(&text)).unwrap_or_default();
    let mut known = HashSet::new();
    models.retain(|model| !model.id.is_empty() && known.insert(model.id.clone()));
    if models.iter().all(|model| model.group == models[0].group) {
        models.iter_mut().for_each(|model| model.group.clear());
    }
    models
}

fn answer(profile: &AgentProfile, arguments: &[&str], input: &'static str) -> Option<String> {
    let arguments: Vec<String> = arguments.iter().map(|argument| argument.to_string()).collect();
    if cfg!(windows) {
        let variables = profile.environment();
        let variables = variables.iter().map(|(name, value)| (name.clone(), text(&paths::expand(value)))).collect();
        let mut command = Command::new(agents::executable(&profile.executable)?);
        command.args(arguments);
        return programs::output(command, Run { variables, input, patience: PATIENCE, ..Default::default() });
    }
    let plain = AgentProfile {
        name: String::new(),
        executable: profile.executable.trim().into(),
        config_dir: profile.config_dir.clone(),
        env: profile.env.clone(),
        ..Default::default()
    };
    let (line, variables) = plain.shell_command(false, &arguments);
    let mut command = Command::new(agents::login_shell());
    command.args(["-l", "-i", "-c", &format!("printf '\\n%s\\n' {MARK}; {line}")]);
    let text = programs::output(command, Run { variables, input, patience: PATIENCE, ..Default::default() })?;
    text.split_once(&format!("\n{MARK}\n")).map(|(_, answer)| answer.to_string())
}

fn text(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn json_line(text: &str, wanted: impl Fn(&Value) -> bool) -> Value {
    let lines = text.lines().filter(|line| line.starts_with('{'));
    lines.filter_map(|line| serde_json::from_str(line).ok()).find(wanted).unwrap_or_default()
}

fn words<'a>(values: impl IntoIterator<Item = &'a Value>) -> Vec<String> {
    values.into_iter().filter_map(Value::as_str).map(String::from).collect()
}

fn word(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_string()
}

pub fn claude(text: &str) -> Vec<Model> {
    let answer = json_line(text, |line| line["type"] == "control_response");
    let listed = answer["response"]["response"]["models"].as_array().cloned().unwrap_or_default();
    let told = listed.iter().any(|model| model["supportedEffortLevels"].is_array());
    let (mut newest, mut fixed, mut others) = (Vec::new(), Vec::new(), Vec::new());
    for model in listed.iter().filter(|model| model["value"] != "default") {
        let entry = |id: String, group: &str| Model {
            id,
            name: word(&model["displayName"]),
            about: word(&model["description"]),
            group: group.into(),
            efforts: told.then(|| words(model["supportedEffortLevels"].as_array().into_iter().flatten())),
        };
        let (id, resolved) = (word(&model["value"]), word(&model["resolvedModel"]));
        if resolved.is_empty() || resolved == id {
            others.push(entry(id, FIXED));
        } else {
            newest.push(entry(id, NEWEST));
            fixed.push(entry(resolved, FIXED));
        }
    }
    newest.into_iter().chain(fixed).chain(others).collect()
}

pub fn codex(text: &str) -> Vec<Model> {
    let json = json_line(text, |line| line["models"].is_array());
    let mut models: Vec<&Value> =
        json["models"].as_array().into_iter().flatten().filter(|model| model["visibility"] == "list").collect();
    models.sort_by_key(|model| model["priority"].as_i64().unwrap_or(i64::MAX));
    models
        .into_iter()
        .map(|model| Model {
            id: word(&model["slug"]),
            name: word(&model["display_name"]),
            about: word(&model["description"]),
            efforts: model["supported_reasoning_levels"]
                .as_array()
                .map(|levels| words(levels.iter().map(|level| &level["effort"]))),
            ..Default::default()
        })
        .collect()
}

pub fn pi(text: &str) -> Vec<Model> {
    let rows = text.lines().skip_while(|line| !line.starts_with("provider")).skip(1);
    let listed: Vec<(&str, &str, &str, bool)> = rows
        .filter_map(|row| {
            let mut columns = row.split_whitespace();
            Some((columns.next()?, columns.next()?, columns.next()?, columns.nth(1) == Some("no")))
        })
        .collect();
    listed
        .iter()
        .map(|(provider, id, context, plain)| {
            let twins = listed.iter().filter(|(_, other, ..)| other == id).count();
            Model {
                id: if twins > 1 { format!("{provider}/{id}") } else { id.to_string() },
                about: format!("{context} context"),
                group: provider.to_string(),
                efforts: plain.then(|| vec!["off".into()]),
                ..Default::default()
            }
        })
        .collect()
}

pub fn paths_of(text: &str) -> Vec<Model> {
    text.lines()
        .map(|line| line.trim().trim_start_matches("- "))
        .filter(|line| !line.contains(char::is_whitespace))
        .filter_map(|line| {
            let (provider, _) = line.split_once('/')?;
            Some(Model { id: line.into(), group: provider.into(), ..Default::default() })
        })
        .collect()
}

pub fn agy(text: &str) -> Vec<Model> {
    let named = text.lines().filter_map(|line| line.split_once('\t'));
    named.map(|(id, name)| Model { id: id.trim().into(), name: name.trim().into(), ..Default::default() }).collect()
}

pub fn gemini(text: &str) -> Vec<Model> {
    let mut models: Vec<Model> = Vec::new();
    for line in text.lines() {
        if let Some(about) = line.trim().strip_prefix("Description:") {
            if let Some(model) = models.last_mut() {
                model.about = about.trim().into();
            }
        } else if let Some((id, name)) = line.strip_suffix(')').and_then(|line| line.split_once(" ("))
            && !id.is_empty()
            && !id.contains(char::is_whitespace)
        {
            models.push(Model { id: id.into(), name: name.into(), ..Default::default() });
        }
    }
    models
}

pub fn cursor(text: &str) -> Vec<Model> {
    let named = text.lines().filter_map(|line| line.trim().split_once(" - "));
    named
        .filter(|(id, _)| !id.contains(char::is_whitespace))
        .map(|(id, name)| Model { id: id.into(), name: name.trim().into(), ..Default::default() })
        .collect()
}

pub fn copilot(text: &str) -> Vec<Model> {
    text.lines()
        .skip_while(|line| !line.trim_start().starts_with("`model`:"))
        .skip(1)
        .map_while(|line| line.trim().strip_prefix("- \"")?.strip_suffix('"'))
        .map(|id| Model { id: id.into(), ..Default::default() })
        .collect()
}

pub fn qwen(text: &str) -> Vec<Model> {
    let json: Value = serde_json::from_str(text).unwrap_or_default();
    let providers = json["modelProviders"].as_object().into_iter().flatten();
    providers
        .flat_map(|(provider, models)| {
            models.as_array().into_iter().flatten().map(|model| Model {
                id: word(&model["id"]),
                name: word(&model["name"]),
                about: word(&model["description"]),
                group: provider.clone(),
                ..Default::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(models: &[Model]) -> Vec<&str> {
        models.iter().map(|model| model.id.as_str()).collect()
    }

    #[test]
    fn reads_the_answers_of_clis() {
        let models = claude(concat!(
            r#"{"type":"system","subtype":"init"}"#,
            "\n",
            r#"{"type":"control_response","response":{"response":{"models":[{"value":"default","resolvedModel":"claude-big-2","displayName":"Default"},"#,
            r#"{"value":"big","resolvedModel":"claude-big-2","displayName":"Big 2","description":"For hard work"},{"value":"claude-big-1","resolvedModel":"claude-big-1","displayName":"Big 1"}]}}}"#,
        ));
        assert_eq!(ids(&models), ["big", "claude-big-2", "claude-big-1"]);
        assert_eq!((models[0].group.as_str(), models[1].group.as_str()), (NEWEST, FIXED));
        let told: Vec<_> = entries(&models, true).into_iter().map(|entry| (entry.name, entry.description)).collect();
        assert_eq!(told[0], ("big".into(), "Big 2: For hard work".into()));
        assert_eq!(told[1], ("claude-big-1".into(), "Big 1".into()));
        assert_eq!((models[1].name.as_str(), models[1].about.as_str()), ("Big 2", "For hard work"));
        assert_eq!(models[0].efforts, None);
        let models = codex(concat!(
            r#"{"models":[{"slug":"second","visibility":"list","priority":2},{"slug":"secret","visibility":"hide","priority":0},"#,
            r#"{"slug":"first","display_name":"First","visibility":"list","priority":1}]}"#
        ));
        assert_eq!(ids(&models), ["first", "second"]);
        let table = "provider  model       context  max-out\nalpha     large:free  1.0M     32K\nalpha     small       128K     8K\nbeta      small       128K     8K\n";
        assert_eq!(ids(&pi(table)), ["large:free", "alpha/small", "beta/small"]);
        let thinking =
            pi("provider model context max-out thinking images\na small 8K 8K no no\na large 8K 8K yes no\n");
        assert_eq!((thinking[0].efforts.as_deref(), &thinking[1].efforts), (Some(&["off".to_string()][..]), &None));
        assert!(pi("No models available. Use /login.").is_empty());
        assert_eq!(
            ids(&paths_of("Models which match \"/\":\n- alpha/large\nbeta/small\n")),
            ["alpha/large", "beta/small"]
        );
        assert_eq!(ids(&agy("Fetching available models...\nlarge-high\tLarge (High)\n")), ["large-high"]);
        let models = gemini(
            "Available Gemini Models:\n\nauto (Auto)\n  Description:   Lets the CLI decide\n  Context limit: 10 input tokens (all)\n\nlarge (Large)\n",
        );
        assert_eq!(ids(&models), ["auto", "large"]);
        assert_eq!(models[0].about, "Lets the CLI decide");
        assert_eq!(
            ids(&cursor("Available models\n\nauto - Auto\nlarge-2 - Large 2\n\nTip: use --model <id> - or /model\n")),
            ["auto", "large-2"]
        );
        assert_eq!(
            ids(&copilot(
                "  `logLevel`: x\n    - \"all\"\n\n  `model`: the model\n    - \"large\"\n    - \"small\"\n\n  `mouse`: y\n    - \"on\"\n"
            )),
            ["large", "small"]
        );
        assert_eq!(ids(&qwen(r#"{"modelProviders":{"alpha":[{"id":"large"},{"id":"small"}]}}"#)), ["large", "small"]);
        assert!(qwen("not json").is_empty());
    }

    #[test]
    fn knows_the_efforts_of_a_model() {
        let profile = |executable: &str| AgentProfile { executable: executable.into(), ..Default::default() };
        let models = claude(concat!(
            r#"{"type":"control_response","response":{"response":{"models":[{"value":"big","resolvedModel":"claude-big-2","supportedEffortLevels":["low","high","max"]},"#,
            r#"{"value":"mid","resolvedModel":"claude-mid-1","supportedEffortLevels":["low","high"]},{"value":"tiny","resolvedModel":"claude-tiny-1"}]}}}"#,
        ));
        let mut claude = profile("claude");
        assert_eq!(efforts(&claude, Some("big[1m]"), &models), ["low", "high", "max"]);
        assert_eq!(efforts(&claude, Some("claude-mid-1"), &models), ["low", "high"]);
        assert!(efforts(&claude, Some("tiny"), &models).is_empty());
        assert_eq!(efforts(&claude, None, &models), ["low", "high"]);
        assert_eq!(efforts(&claude, Some("unknown"), &models), ["low", "high"]);
        claude.model = "big".into();
        assert_eq!(efforts(&claude, None, &models), ["low", "high", "max"]);
        assert_eq!(efforts(&claude, None, &[]), ["low", "medium", "high", "xhigh", "max"]);
        let models = codex(
            r#"{"models":[{"slug":"first","visibility":"list","supported_reasoning_levels":[{"effort":"low"},{"effort":"ultra"}]}]}"#,
        );
        assert_eq!(efforts(&profile("codex"), Some("first"), &models), ["low", "ultra"]);
        let models = pi("provider model context max-out thinking images\na small 8K 8K no no\na large 8K 8K yes no\n");
        assert_eq!(efforts(&profile("pi"), Some("small"), &models), ["off"]);
        assert_eq!(efforts(&profile("pi"), None, &models).len(), 7);
        assert!(efforts(&profile("goose"), None, &[]).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn asks_a_program_with_the_environment_of_its_profile() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nucli-models-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("agy");
        std::fs::write(
            &program,
            "#!/bin/sh\nprintf 'Fetching\\n%s\\tLarge\\n%s\\tAgain\\n' \"$ACCOUNT\" \"$ACCOUNT\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let profile = |account: &str| AgentProfile {
            executable: program.to_string_lossy().into_owned(),
            env: [("ACCOUNT".to_string(), account.to_string())].into(),
            arguments: "--broken".into(),
            ..Default::default()
        };
        let source = source(&profile("one")).unwrap();
        assert_eq!(ids(&ask(&profile("one"), source)), ["one"]);
        assert_eq!(ids(&ask(&profile("two"), source)), ["two"]);
        assert_ne!(key(&profile("one")), key(&profile("two")));
        std::fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        assert!(ask(&profile("one"), source).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
