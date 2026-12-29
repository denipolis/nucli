use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::paths;
use crate::theme::ItemColor;

pub use crate::agent_kind::AgentKind;

pub const KNOWN_SHELLS: [&str; 12] =
    ["zsh", "bash", "sh", "fish", "nu", "dash", "ksh", "tcsh", "csh", "pwsh", "powershell", "cmd"];

pub fn command_name(executable: &str) -> String {
    let name = executable.rsplit(['/', '\\']).next().unwrap_or(executable).to_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    name
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct AgentProfile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub name: String,
    pub executable: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub config_dir: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub theme: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub permissions: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub view: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ItemColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cache: String,
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CacheTime {
    Short,
    ShortKept,
    Long,
    LongKept,
}

impl CacheTime {
    pub const ALL: [CacheTime; 4] = [CacheTime::Short, CacheTime::ShortKept, CacheTime::Long, CacheTime::LongKept];

    pub fn key(self) -> &'static str {
        match self {
            CacheTime::Short => "5m",
            CacheTime::ShortKept => "5m+heartbeat",
            CacheTime::Long => "1h",
            CacheTime::LongKept => "1h+heartbeat",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CacheTime::Short => "5 minutes",
            CacheTime::ShortKept => "5 minutes + heartbeat",
            CacheTime::Long => "1 hour",
            CacheTime::LongKept => "1 hour + heartbeat",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            CacheTime::Short => "Agents seldom wait",
            CacheTime::ShortKept => "Cheapest: waits up to 20 min",
            CacheTime::Long => "Often waits over 20 min",
            CacheTime::LongKept => "Waits of 1 to 4 hours",
        }
    }

    pub fn ttl(self) -> Duration {
        match self {
            CacheTime::Short | CacheTime::ShortKept => Duration::from_secs(300),
            CacheTime::Long | CacheTime::LongKept => Duration::from_secs(3600),
        }
    }

    pub fn every(self) -> Option<Duration> {
        match self {
            CacheTime::ShortKept => Some(Duration::from_secs(270)),
            CacheTime::LongKept => Some(Duration::from_secs(3300)),
            CacheTime::Short | CacheTime::Long => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartField {
    Model,
    Effort,
    Permissions,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Variable,
    Secret,
    Program,
    More,
}

pub const HIDDEN: &str = "••••••••";

pub fn is_variable(name: &str) -> bool {
    !name.starts_with(|first: char| first.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(|character| character.is_ascii_alphanumeric() || character == '_')
}

pub fn is_secret(name: &str, value: &str) -> bool {
    let name = name.to_uppercase();
    let signed_in =
        value.split_once("://").and_then(|(_, rest)| rest.split('/').next()).is_some_and(|host| host.contains('@'));
    signed_in || ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"].iter().any(|word| name.contains(word))
}

fn private(index: usize) -> String {
    format!("NUCLI_ENV_{index}")
}

fn readable_path(text: &str) -> String {
    let named = text.contains("$HOME") || text.contains("${HOME}");
    if named { readable(&paths::expand(text).to_string_lossy()) } else { readable(text) }
}

fn readable(text: &str) -> String {
    let plain = |text: &str| {
        !text.is_empty()
            && text.chars().all(|character| character.is_alphanumeric() || "_-./:=,@%+".contains(character))
    };
    match text.strip_prefix("~/") {
        Some(rest) if rest.is_empty() || plain(rest) => text.into(),
        Some(rest) => format!("~/{}", quote(rest)),
        None if plain(text) || text == "~" => text.into(),
        None => quote(text),
    }
}

impl AgentProfile {
    pub fn kind(&self) -> Option<AgentKind> {
        AgentKind::from_executable(&self.executable)
    }

    pub fn is_launchable(&self) -> bool {
        !self.executable.trim().is_empty()
    }

    pub fn has_cache_choice(&self) -> bool {
        self.kind().is_some_and(|kind| kind.agent().cache.is_some())
    }

    pub fn cache_choice(&self, short: Option<bool>) -> CacheTime {
        CacheTime::ALL.into_iter().find(|choice| choice.key() == self.cache).unwrap_or(match short {
            Some(true) => CacheTime::Short,
            Some(false) => CacheTime::Long,
            None => CacheTime::ShortKept,
        })
    }

    pub fn cache_variable(&self, choice: CacheTime) -> Option<(String, String)> {
        let cache = self.kind()?.agent().cache.as_ref()?;
        let chosen = |text: &str| cache.chosen.iter().any(|word| text.contains(word));
        let settings = self.data_dir().and_then(|dir| std::fs::read_to_string(dir.join(cache.settings)).ok());
        let own = self.env.keys().any(|key| chosen(key))
            || chosen(&self.arguments)
            || settings.is_some_and(|settings| chosen(&settings));
        let value = if choice.ttl() < Duration::from_secs(3600) { "5m" } else { "1h" };
        (!own).then(|| (cache.variable.into(), value.into()))
    }

    pub fn data_dir(&self) -> Option<PathBuf> {
        let agent = self.kind()?.agent();
        let configured = if self.config_dir.is_empty() {
            agent
                .config_variable
                .and_then(|variable| self.env.get(variable).cloned())
                .or(agent.config.map(String::from))?
        } else {
            self.config_dir.clone()
        };
        Some(paths::expand(&configured))
    }

    pub fn summary(&self) -> String {
        match self.kind() {
            Some(kind) if !self.config_dir.is_empty() => {
                format!("{} · {}", kind.display_name(), self.config_dir)
            }
            _ if self.arguments.is_empty() => self.executable.clone(),
            _ => format!("{} {}", self.executable, self.arguments),
        }
    }

    pub fn environment(&self) -> Vec<(String, String)> {
        let mut variables: Vec<(String, String)> =
            self.env.iter().filter(|(key, _)| is_variable(key)).map(|(k, v)| (k.clone(), v.clone())).collect();
        if let Some(variable) = self.kind().and_then(|kind| kind.agent().config_variable)
            && !self.config_dir.is_empty()
        {
            variables.retain(|(key, _)| key != variable);
            variables.push((variable.into(), self.config_dir.clone()));
        }
        variables
    }

    pub fn icon(&self) -> (&'static str, ItemColor) {
        let (glyph, color) = crate::icons::agent(&command_name(&self.executable));
        (glyph, self.color.unwrap_or(color))
    }

    pub fn same_account(&self, other: &AgentProfile) -> bool {
        match (self.kind(), other.kind()) {
            (Some(kind), Some(other_kind)) => kind == other_kind && self.data_dir() == other.data_dir(),
            (None, None) => paths::expand(&self.executable) == paths::expand(&other.executable),
            _ => false,
        }
    }

    pub fn reports_usage(&self) -> bool {
        self.usage != Some(false)
    }

    fn start_value(&self, field: StartField) -> &str {
        match field {
            StartField::Model => self.model.trim(),
            StartField::Effort => self.effort.trim(),
            StartField::Permissions => self.permissions.trim(),
        }
    }

    fn start_flags(&self, field: StartField) -> &'static [&'static str] {
        let Some(agent) = self.kind().map(AgentKind::agent) else { return &[] };
        let start = match field {
            StartField::Model if agent.model_flag.is_none() => return &[],
            StartField::Model if agent.kind == AgentKind::Aider => return &["--model"],
            StartField::Model => return &["--model", "-m"],
            StartField::Effort => &agent.start_effort,
            StartField::Permissions => &agent.start_permissions,
        };
        start.as_ref().map_or(&[], |start| start.flags)
    }

    pub fn has_flag(&self, field: StartField) -> bool {
        let flags = self.start_flags(field);
        self.arguments.split_whitespace().any(|word| {
            let word = word.trim_matches(['\'', '"']);
            let name = word.split_once('=').map_or(word, |(name, _)| name);
            flags.contains(&name)
        })
    }

    pub fn start_arguments(&self, model: bool) -> Vec<String> {
        let Some(agent) = self.kind().map(AgentKind::agent) else { return Vec::new() };
        let chosen = |field| Some(self.start_value(field)).filter(|value| !value.is_empty() && !self.has_flag(field));
        let model = agent.model_flag.zip(chosen(StartField::Model)).filter(|_| model);
        let effort = agent.start_effort.as_ref().zip(chosen(StartField::Effort));
        let permissions = agent.start_permissions.as_ref().zip(chosen(StartField::Permissions));
        model
            .into_iter()
            .flat_map(|(flag, model)| [flag.to_string(), model.to_string()])
            .chain(effort.into_iter().chain(permissions).flat_map(|(start, value)| (start.arguments)(value)))
            .collect()
    }

    pub fn shell_command(&self, model: bool, extra: &[String]) -> (String, Vec<(String, String)>) {
        let (names, values): (Vec<String>, Vec<String>) = self.environment().into_iter().unzip();
        let assignments = names.iter().enumerate().map(|(index, name)| format!("{name}=\"${}\"", private(index)));
        let cleared = (0..names.len()).map(|index| format!("{}=", private(index)));
        let program = std::iter::once(quote(&paths::expand(&self.executable).to_string_lossy()))
            .chain(self.start_arguments(model).into_iter().map(|argument| quote(&argument)))
            .chain((!self.arguments.is_empty()).then(|| self.arguments.clone()))
            .chain(extra.iter().map(|argument| quote(argument)));
        let command =
            assignments.chain(cleared).chain(["exec".to_string()]).chain(program).collect::<Vec<_>>().join(" ");
        let environment = values
            .iter()
            .enumerate()
            .map(|(index, value)| (private(index), paths::expand(value).to_string_lossy().into_owned()));
        (command, environment.collect())
    }

    pub fn shown_command(&self) -> Vec<(Part, String)> {
        let variables = self.environment().into_iter().map(|(name, value)| match is_secret(&name, &value) {
            true => (Part::Secret, format!("{name}={HIDDEN}")),
            false => (Part::Variable, format!("{name}={}", readable_path(&value))),
        });
        let program = std::iter::once(readable_path(&self.executable))
            .chain(self.start_arguments(true).into_iter().map(|argument| readable(&argument)));
        variables
            .chain([(Part::Program, program.collect::<Vec<_>>().join(" "))])
            .chain((!self.arguments.trim().is_empty()).then(|| (Part::More, self.arguments.trim().to_string())))
            .collect()
    }

    pub fn copied_command(&self) -> String {
        let parts = self.shown_command().into_iter().filter(|(part, _)| *part != Part::Secret);
        parts.map(|(_, text)| text).collect::<Vec<_>>().join(" ")
    }

    pub fn windows_command(&self, model: bool, extra: &[String]) -> Vec<String> {
        std::iter::once(paths::expand(&self.executable).to_string_lossy().into_owned())
            .chain(self.start_arguments(model))
            .chain(self.arguments.split_whitespace().map(String::from))
            .chain(extra.iter().cloned())
            .collect()
    }
}

pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct ShellProfile {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

pub const SHELL_ARGUMENTS: &str = if cfg!(windows) { "" } else { "-l" };

impl ShellProfile {
    pub fn start_arguments(&self) -> Vec<String> {
        self.arguments.as_deref().unwrap_or(SHELL_ARGUMENTS).split_whitespace().map(String::from).collect()
    }

    pub fn find<'a>(shells: &'a [ShellProfile], name: Option<&str>, path: &str) -> Option<&'a ShellProfile> {
        let same = || shells.iter().filter(|shell| shell.path == path);
        same().find(|shell| Some(shell.name.as_str()) == name).or_else(|| same().next())
    }

    pub fn is_launchable(&self) -> bool {
        let path = paths::expand(&self.path);
        path.is_file() || (!path.is_absolute() && find_in_path(&self.path).is_some())
    }
}

pub fn login_shell() -> String {
    if cfg!(all(test, unix)) {
        return "/bin/sh".into();
    }
    std::env::var("SHELL")
        .ok()
        .filter(|shell| Path::new(shell).is_file())
        .unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh".into() } else { "/bin/bash".into() })
}

pub fn detect_shells() -> Vec<ShellProfile> {
    let mut shells: Vec<ShellProfile> = Vec::new();
    let mut add = |name: String, path: String| {
        if shells.iter().any(|shell| shell.path == path) {
            return;
        }
        let name = if shells.iter().any(|shell| shell.name == name) { path.clone() } else { name };
        shells.push(ShellProfile { name, path, ..Default::default() });
    };
    if cfg!(windows) {
        let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let candidates = [
            ("PowerShell", find_in_path("pwsh.exe")),
            (
                "Windows PowerShell",
                Some(PathBuf::from(format!("{system}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"))),
            ),
            ("Command Prompt", Some(PathBuf::from(format!("{system}\\System32\\cmd.exe")))),
            ("Git Bash", Some(PathBuf::from(format!("{program_files}\\Git\\bin\\bash.exe")))),
            ("WSL", Some(PathBuf::from(format!("{system}\\System32\\wsl.exe")))),
        ];
        for (name, path) in candidates {
            if let Some(path) = path.filter(|path| path.is_file()) {
                add(name.into(), path.to_string_lossy().into_owned());
            }
        }
        return shells;
    }
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let paths = std::iter::once(login_shell()).chain(
        listed.lines().map(str::trim).filter(|line| line.starts_with('/')).map(String::from).collect::<Vec<_>>(),
    );
    for path in paths {
        if is_executable(Path::new(&path)) {
            add(command_name(&path), path);
        }
    }
    shells
}

pub fn detect_agents() -> Vec<AgentProfile> {
    let path = login_path();
    let directories = search_directories(&path);
    let in_path: HashSet<&PathBuf> = path.iter().collect();
    crate::agent_kind::AGENTS
        .iter()
        .flat_map(|agent| {
            let name = agent.command;
            let Some((dir, file)) = directories.iter().find_map(|dir| executable_in(dir, name).map(|file| (dir, file)))
            else {
                return Vec::new();
            };
            let executable = if in_path.contains(dir) { name.to_string() } else { file.to_string_lossy().into_owned() };
            variants(name, agent.name, &executable, agent.profile_markers)
        })
        .map(|profile| AgentProfile { id: new_id(), ..profile })
        .collect()
}

pub fn executable(name: &str) -> Option<PathBuf> {
    search_directories(&login_path()).iter().find_map(|dir| executable_in(dir, name))
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn slug(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase()
}

pub fn find<'a>(profiles: impl Iterator<Item = &'a AgentProfile> + Clone, key: &str) -> Option<&'a AgentProfile> {
    let by_id = |id: &str| profiles.clone().find(|profile| profile.id == id);
    if let Some(id) = key.strip_prefix("id:") {
        return by_id(id);
    }
    profiles
        .clone()
        .find(|profile| profile.name.eq_ignore_ascii_case(key))
        .or_else(|| by_id(key))
        .or_else(|| profiles.clone().find(|profile| slug(&profile.name) == slug(key)))
}

fn title(words: &str) -> String {
    let capital = |word: &str| {
        let mut letters = word.chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>())
    };
    words.split('-').filter_map(capital).collect::<Vec<_>>().join(" ")
}

fn variants(name: &str, shown: &str, executable: &str, markers: &[&str]) -> Vec<AgentProfile> {
    let plain = AgentProfile { name: shown.into(), executable: executable.into(), ..Default::default() };
    if markers.is_empty() {
        return vec![plain];
    }
    let home = paths::home();
    let default_dir = format!(".{name}");
    let mut dirs: Vec<String> = std::fs::read_dir(&home)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|entry| *entry == default_dir || entry.starts_with(&format!("{default_dir}-")))
                .filter(|entry| {
                    home.join(entry).is_dir() && markers.iter().any(|marker| home.join(entry).join(marker).exists())
                })
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    let extra: Vec<AgentProfile> = dirs
        .iter()
        .filter(|dir| **dir != default_dir)
        .map(|dir| AgentProfile {
            name: format!("{shown} {}", title(&dir[default_dir.len() + 1..])),
            executable: executable.into(),
            config_dir: format!("~/{dir}"),
            ..Default::default()
        })
        .collect();
    if dirs.contains(&default_dir) || extra.is_empty() { std::iter::once(plain).chain(extra).collect() } else { extra }
}

pub fn login_path() -> Vec<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    }
    let output = Command::new(login_shell())
        .args(["-l", "-c", "printf %s \"$PATH\""])
        .env_clear()
        .env("HOME", paths::home())
        .env("USER", std::env::var("USER").unwrap_or_default())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) => {
            String::from_utf8_lossy(&output.stdout).split(':').filter(|p| !p.is_empty()).map(PathBuf::from).collect()
        }
        Err(_) => Vec::new(),
    }
}

pub fn search_directories(path: &[PathBuf]) -> Vec<PathBuf> {
    let home = paths::home();
    let nvm = home.join(".nvm/versions/node");
    let mut node: Vec<PathBuf> = std::fs::read_dir(&nvm)
        .map(|entries| entries.flatten().map(|entry| entry.path().join("bin")).collect())
        .unwrap_or_default();
    node.sort();
    node.reverse();
    let mut known: Vec<PathBuf> = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".local/bin"),
        home.join(".claude/local"),
        home.join(".bun/bin"),
        home.join(".npm-global/bin"),
        home.join(".volta/bin"),
        home.join("Library/pnpm"),
        home.join(".local/share/pnpm"),
        home.join(".deno/bin"),
        home.join(".cargo/bin"),
        home.join("go/bin"),
        home.join(".opencode/bin"),
        home.join(".amp/bin"),
    ];
    if cfg!(windows) {
        if let Some(appdata) = dirs::config_dir() {
            known.push(appdata.join("npm"));
        }
        known.push(home.join(".local\\bin"));
    }
    let mut seen = HashSet::new();
    path.iter().cloned().chain(known).chain(node).filter(|dir| seen.insert(dir.clone())).collect()
}

pub fn executable_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let candidates: Vec<String> = if cfg!(windows) {
        ["exe", "cmd", "bat"].iter().map(|ext| format!("{name}.{ext}")).collect()
    } else {
        vec![name.to_string()]
    };
    candidates.into_iter().map(|file| dir.join(file)).find(|file| is_executable(file))
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let file = dir.join(name);
        is_executable(&file).then_some(file)
    })
}

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_agent_by_name_slug_or_id() {
        let profile = |id: &str, name: &str| AgentProfile { id: id.into(), name: name.into(), ..Default::default() };
        let agents = [profile("claude-garden", "Claude Work"), profile("b", "Claude Code Personal")];
        let found = |key: &str| find(agents.iter(), key).map(|agent| agent.id.as_str());
        assert_eq!(found("claude work"), Some("claude-garden"));
        assert_eq!(found("claude-work"), Some("claude-garden"));
        assert_eq!(found("claude-garden"), Some("claude-garden"));
        assert_eq!(found("claude-code-personal"), Some("b"));
        assert_eq!(found("id:b"), Some("b"));
        assert_eq!(found("id:Claude Work"), None);
        assert_eq!(title("garden-shed"), "Garden Shed");
    }

    #[test]
    fn a_cache_time_of_the_profile_wins_over_the_old_switch() {
        let mut profile = AgentProfile { executable: "claude".into(), ..Default::default() };
        assert_eq!(profile.cache_choice(None), CacheTime::ShortKept);
        assert_eq!(profile.cache_choice(Some(true)), CacheTime::Short);
        assert_eq!(profile.cache_choice(Some(false)), CacheTime::Long);
        profile.cache = "1h+heartbeat".into();
        assert_eq!(profile.cache_choice(Some(true)), CacheTime::LongKept);
    }

    #[test]
    fn command_line() {
        let mut profile = AgentProfile {
            name: "work".into(),
            executable: "claude".into(),
            arguments: "--model opus".into(),
            config_dir: "/tmp/it's".into(),
            ..Default::default()
        };
        profile.env.insert("CLAUDE_CONFIG_DIR".into(), "/ignored".into());
        profile.env.insert("A".into(), "1".into());
        assert_eq!(profile.kind(), Some(AgentKind::Claude));
        let (command, environment) = profile.shell_command(true, &["--session-id".into(), "x y".into()]);
        assert_eq!(
            command,
            "A=\"$NUCLI_ENV_0\" CLAUDE_CONFIG_DIR=\"$NUCLI_ENV_1\" NUCLI_ENV_0= NUCLI_ENV_1= exec 'claude' --model opus '--session-id' 'x y'"
        );
        let expected = [("NUCLI_ENV_0", "1"), ("NUCLI_ENV_1", "/tmp/it's")];
        assert_eq!(environment, expected.map(|(name, value)| (name.to_string(), value.to_string())));
        assert_eq!(command_name("C:\\npm\\claude.CMD"), "claude");
        assert_eq!(AgentKind::from_executable("/usr/bin/codex"), Some(AgentKind::Codex));
    }

    #[cfg(unix)]
    #[test]
    fn the_shown_command_is_the_one_that_runs() {
        use std::os::unix::fs::PermissionsExt;

        let folder = std::env::temp_dir().join(format!("nucli-shown-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("claude");
        let script = "#!/bin/sh\nprintf '%s|' \"$@\" \"$CLAUDE_CONFIG_DIR\" \"$NOTE\" \"$GARDEN_KEY\"\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = |command: &str, environment: Vec<(String, String)>| {
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", command])
                .envs(environment)
                .env("HOME", paths::home())
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        let mut profile = AgentProfile {
            executable: program.to_string_lossy().into_owned(),
            config_dir: "~/my notes".into(),
            model: "opus[1m]".into(),
            effort: "high".into(),
            permissions: "plan".into(),
            arguments: "--add-dir 'a b'".into(),
            ..Default::default()
        };
        profile.env.insert("NOTE".into(), "it's $HOME `x`".into());
        let shown = |profile: &AgentProfile| {
            profile.shown_command().into_iter().map(|(_, text)| text).collect::<Vec<_>>().join(" ")
        };
        let (command, environment) = profile.shell_command(true, &[]);
        let ran = run(&command, environment);
        let folder_text = paths::home().join("my notes").display().to_string();
        let note = format!("it's {} `x`", paths::home().display());
        let arguments = "--model|opus[1m]|--effort|high|--permission-mode|plan|--add-dir|a b";
        assert_eq!(ran, format!("{arguments}|{folder_text}|{note}||"));
        assert_eq!(run(&shown(&profile), Vec::new()), ran);

        profile.env.insert("GARDEN_KEY".into(), "seed-42".into());
        let (command, environment) = profile.shell_command(true, &[]);
        assert!(!command.contains("seed-42") && !shown(&profile).contains("seed-42"));
        assert!(run(&command, environment).ends_with("|seed-42|"));
        assert!(profile.copied_command().contains("--model") && !profile.copied_command().contains("GARDEN_KEY"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_start_field_never_repeats_an_argument() {
        let mut profile = AgentProfile {
            executable: "claude".into(),
            model: "opus".into(),
            effort: "high".into(),
            arguments: "--effort=low".into(),
            ..Default::default()
        };
        assert!(profile.has_flag(StartField::Effort) && !profile.has_flag(StartField::Model));
        assert_eq!(profile.start_arguments(true), ["--model", "opus"]);
        assert!(profile.start_arguments(false).is_empty());
        profile.arguments = "--effortless".into();
        assert_eq!(profile.start_arguments(false), ["--effort", "high"]);
        profile.executable = "some-tool".into();
        assert!(profile.start_arguments(true).is_empty());
    }

    #[test]
    fn every_start_choice_gives_a_known_flag() {
        for agent in &crate::agent_kind::AGENTS {
            for start in [&agent.start_effort, &agent.start_permissions].into_iter().flatten() {
                for (choice, _) in start.choices {
                    let arguments = (start.arguments)(choice);
                    let known = |argument: &String| start.flags.iter().any(|flag| argument.contains(flag));
                    assert!(arguments.iter().any(known), "{} {choice}", agent.command);
                }
            }
        }
    }

    #[test]
    fn finds_secrets_and_valid_names() {
        assert!(is_secret("GARDEN_API_KEY", "x") && is_secret("db_password", "x"));
        assert!(
            is_secret("HTTP_PROXY", "http://user:pass@localhost:1") && !is_secret("HTTP_PROXY", "http://localhost")
        );
        assert!(!is_secret("EDITOR", "vi"));
        assert!(
            is_variable("_A1") && !is_variable("1A") && !is_variable("A B") && !is_variable("") && !is_variable("A=B")
        );
        let mut profile = AgentProfile { executable: "claude".into(), ..Default::default() };
        profile.env.insert("A;touch x".into(), "1".into());
        assert_eq!(profile.shell_command(true, &[]).0, "exec 'claude'");
    }

    #[test]
    fn keeps_a_windows_path_in_one_argument() {
        let profile = AgentProfile {
            name: "work".into(),
            executable: "claude".into(),
            arguments: "--model  opus".into(),
            ..Default::default()
        };
        let tools = "Bash(nucli:*),Bash(C:\\Users\\Some One\\Nucli Dev\\nucli.exe:*)";
        let folder = std::path::Path::new("/no such/\"n\"");
        let extra =
            AgentKind::Claude.nucleus_arguments(Some("C:\\Users\\Some One\\Nucli Dev\\nucli.exe"), folder, None);
        assert_eq!(extra, ["--allowedTools", tools, "--disallowedTools", "ListAgents"]);
        assert_eq!(
            profile.windows_command(true, &extra),
            ["claude", "--model", "opus", "--allowedTools", tools, "--disallowedTools", "ListAgents"]
        );
        assert_eq!(
            profile.shell_command(true, &extra).0,
            format!("exec 'claude' --model  opus '--allowedTools' '{tools}' '--disallowedTools' 'ListAgents'")
        );
        assert_eq!(
            AgentKind::Claude.nucleus_arguments(None, folder, None),
            ["--allowedTools", "Bash(nucli:*)", "--disallowedTools", "ListAgents"]
        );
        let skills = std::path::Path::new("/n/.pi/skills");
        assert_eq!(
            AgentKind::Pi.nucleus_arguments(None, folder, Some(skills)),
            ["--no-approve", "--skill", "/n/.pi/skills"]
        );
        assert!(AgentKind::Pi.nucleus_arguments(None, folder, None).is_empty());
        let codex = AgentKind::Codex.nucleus_arguments(None, folder, Some(skills));
        assert_eq!(codex[..2], ["-c", "sandbox_workspace_write.network_access=true"]);
        assert_eq!(codex[2..], ["-c", r#"projects={"/no such/\"n\""={trust_level="trusted"}}"#]);
    }
}
