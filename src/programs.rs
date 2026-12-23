use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use gpui::{App, BorrowAppContext, Global};

use crate::agents::{self, AgentKind, AgentProfile};
use crate::{paths, settings};

const PATIENCE: Duration = Duration::from_secs(5);
const MOST: u64 = 16 * 1024 * 1024;
const MARK: &str = "nucli-path-mark";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
}

type Versions = HashMap<(PathBuf, SystemTime), Option<String>>;

#[derive(Default)]
pub struct Programs {
    known: HashMap<String, Program>,
    versions: Versions,
    folders: HashMap<PathBuf, bool>,
    pub found: Vec<AgentProfile>,
    pub installed: HashMap<AgentKind, PathBuf>,
    pub loading: bool,
}

impl Global for Programs {}

pub fn get(cx: &App) -> Option<&Programs> {
    cx.try_global::<Programs>()
}

pub fn of<'a>(executable: &str, cx: &'a App) -> Option<&'a Program> {
    get(cx)?.known.get(executable)
}

pub fn has_folder(dir: &Path, cx: &App) -> Option<bool> {
    get(cx)?.folders.get(dir).copied()
}

pub fn missing(executable: &str, cx: &App) -> bool {
    of(executable, cx).is_some_and(|program| program.path.is_none())
}

pub fn ensure(cx: &mut App) {
    let known = |profile: &AgentProfile| {
        of(&profile.executable, cx).is_some() && profile.data_dir().is_none_or(|dir| has_folder(&dir, cx).is_some())
    };
    if get(cx).is_none() || !settings::get(cx).agents.iter().all(known) {
        refresh(cx);
    }
}

pub fn refresh(cx: &mut App) {
    if get(cx).is_some_and(|programs| programs.loading) {
        return;
    }
    let mut versions = cx.default_global::<Programs>().versions.clone();
    cx.update_global::<Programs, _>(|programs, _| programs.loading = true);
    let wanted: Vec<String> = settings::get(cx).agents.iter().map(|profile| profile.executable.clone()).collect();
    let folders: Vec<PathBuf> = settings::get(cx).agents.iter().filter_map(AgentProfile::data_dir).collect();
    cx.spawn(async move |cx| {
        let programs = cx
            .background_executor()
            .spawn(async move {
                let (known, path) = check(&wanted, &mut versions);
                let folders = folders.into_iter().map(|dir| (dir.clone(), dir.is_dir())).collect();
                let directories = agents::search_directories(&path);
                let installed = crate::agent_kind::AGENTS
                    .iter()
                    .filter_map(|agent| {
                        let file = directories.iter().find_map(|dir| agents::executable_in(dir, agent.command))?;
                        Some((agent.kind, file))
                    })
                    .collect();
                Programs { known, versions, folders, found: agents::detect_agents(), installed, loading: false }
            })
            .await;
        cx.update(|cx| {
            cx.set_global(programs);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn check(wanted: &[String], versions: &mut Versions) -> (HashMap<String, Program>, Vec<PathBuf>) {
    let mut path = agents::login_path();
    let mut found: Vec<Option<PathBuf>> = wanted.iter().map(|name| locate(name, &path)).collect();
    if found.iter().any(Option::is_none)
        && let Some(own) = interactive_path()
    {
        path = own;
        for (name, found) in wanted.iter().zip(&mut found) {
            *found = found.take().or_else(|| locate(name, &path));
        }
    }
    let version = |file: &PathBuf, versions: &mut Versions| {
        AgentKind::from_executable(&file.to_string_lossy())?;
        let changed = std::fs::metadata(file).and_then(|meta| meta.modified()).ok()?;
        versions.entry((file.clone(), changed)).or_insert_with(|| read_version(file, &path)).clone()
    };
    let known = wanted
        .iter()
        .cloned()
        .zip(found)
        .map(|(name, path)| {
            let version = path.as_ref().and_then(|file| version(file, versions));
            (name, Program { path, version })
        })
        .collect();
    (known, path)
}

fn locate(executable: &str, path: &[PathBuf]) -> Option<PathBuf> {
    let file = paths::expand(executable.trim());
    if executable.contains(['/', '\\']) {
        return agents::is_executable(&file).then_some(file);
    }
    let name = file.to_str().filter(|name| !name.is_empty())?;
    path.iter().find_map(|dir| agents::executable_in(dir, name))
}

fn interactive_path() -> Option<Vec<PathBuf>> {
    if cfg!(windows) {
        return None;
    }
    let mut command = Command::new(agents::login_shell());
    command.args(["-l", "-i", "-c", &format!("printf '\\n%s%s\\n' {MARK} \"$PATH\"")]);
    let text = output(command, Run::default())?;
    let line = text.lines().rev().find_map(|line| line.strip_prefix(MARK))?;
    Some(std::env::split_paths(line).collect())
}

fn read_version(file: &Path, path: &[PathBuf]) -> Option<String> {
    let mut command = Command::new(file);
    command.arg("--version");
    version_in(&output(command, Run { path, ..Default::default() })?)
}

fn version_in(text: &str) -> Option<String> {
    let numbered = |word: &&str| word.starts_with(|first: char| first.is_ascii_digit()) && word.contains('.');
    let word = text.split_whitespace().map(|word| word.trim_start_matches('v')).find(numbered)?;
    Some(word.trim_end_matches([',', ')']).chars().take(24).collect())
}

pub struct Run<'a> {
    pub path: &'a [PathBuf],
    pub variables: Vec<(String, String)>,
    pub input: &'static str,
    pub patience: Duration,
}

impl Default for Run<'_> {
    fn default() -> Self {
        Run { path: &[], variables: Vec::new(), input: "", patience: PATIENCE }
    }
}

pub fn output(mut command: Command, run: Run) -> Option<String> {
    let Run { path, variables, input, patience } = run;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command
            .env_clear()
            .env("HOME", paths::home())
            .env("USER", std::env::var("USER").unwrap_or_default())
            .env("SHELL", agents::login_shell())
            .env("TERM", "dumb")
            .env(
                "PATH",
                if path.is_empty() {
                    "/usr/bin:/bin:/usr/sbin:/sbin".into()
                } else {
                    std::env::join_paths(path).ok()?
                },
            );
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = path;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .envs(variables)
        .current_dir(paths::home())
        .stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    }
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.by_ref().take(MOST).read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let start = Instant::now();
    while start.elapsed() < patience {
        if let Ok(Some(_)) = child.try_wait() {
            let bytes = receiver.recv_timeout(Duration::from_millis(500)).ok()?;
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(version_in("2.1.0 (Claude Code)").as_deref(), Some("2.1.0"));
        assert_eq!(version_in("codex-cli 0.9.1\n").as_deref(), Some("0.9.1"));
        assert_eq!(version_in("tool v1.2.3, build 4").as_deref(), Some("1.2.3"));
        assert_eq!(version_in("unknown option"), None);
    }

    #[cfg(unix)]
    #[test]
    fn finds_programs_and_gives_up_on_stuck_ones() {
        let path = [PathBuf::from("/bin")];
        assert_eq!(locate("sh", &path), Some("/bin/sh".into()));
        assert_eq!(locate("/bin/sh", &[]), Some("/bin/sh".into()));
        assert_eq!(locate("nucli-no-such-program", &path), None);
        assert_eq!(locate("", &path), None);
        let mut echo = Command::new("/bin/sh");
        echo.args(["-c", "echo 1.2; exit 1"]);
        assert_eq!(output(echo, Run { path: &path, ..Default::default() }).as_deref(), Some("1.2\n"));
    }
}
