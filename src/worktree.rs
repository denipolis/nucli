use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::git;
use crate::persist::Worktree;
use crate::settings::{LandWith, WorktreeSettings};
use crate::terminal::Launch;

pub fn slug(text: &str) -> String {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect();
    let mut slug = String::new();
    for word in words {
        if !slug.is_empty() && slug.len() + word.len() >= 40 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word[..word.len().min(40)]);
    }
    slug
}

pub const FOLDER: &str = ".worktrees";

fn folder(project: &Path, branch: &str) -> PathBuf {
    project.join(FOLDER).join(branch)
}

pub fn exclude(project: &Path, line: &str) -> Result<(), String> {
    let file = project.join(git::run_checked(project, &["rev-parse", "--git-path", "info/exclude"])?.trim());
    let failed = |error: std::io::Error| format!("Could not hide {line} from git in {}: {error}", file.display());
    let text = match std::fs::read(&file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(failed(error)),
        read => read.unwrap_or_default(),
    };
    if text.split(|byte| *byte == b'\n').any(|known| known.trim_ascii() == line.as_bytes()) {
        return Ok(());
    }
    let separator = if text.is_empty() || text.ends_with(b"\n") { "" } else { "\n" };
    file.parent().map(std::fs::create_dir_all).transpose().map_err(failed)?;
    let mut exclude = std::fs::OpenOptions::new().create(true).append(true).open(&file).map_err(failed)?;
    writeln!(exclude, "{separator}{line}").map_err(failed)
}

fn has_branch(project: &Path, branch: &str) -> bool {
    git::run(project, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_some()
}

pub fn good_prefix(prefix: &str) -> bool {
    let banned = |c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\\"".contains(c);
    prefix.is_empty()
        || !prefix.starts_with(['-', '/'])
            && !prefix.contains(banned)
            && !["..", "@{", "//", "./"].iter().any(|part| prefix.contains(part))
            && !prefix.split('/').any(|part| part.starts_with('.') || part.ends_with(".lock"))
}

pub fn good_name(name: &str) -> bool {
    !name.is_empty() && good_prefix(name) && !name.ends_with(['/', '.'])
}

pub fn leads_out(entry: &str) -> bool {
    entry.starts_with('~')
        || Path::new(entry).components().any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
}

pub fn suits(project: &Path) -> Result<(), String> {
    let shown = project.display();
    let top = git::run_checked(project, &["rev-parse", "--show-toplevel"]).map_err(|_| match git::installed() {
        true => format!("{shown} is not a git repository, so it cannot have worktrees."),
        false => git::ABSENT.into(),
    })?;
    let top = PathBuf::from(top.trim());
    if std::fs::canonicalize(&top).ok() != std::fs::canonicalize(project).ok() {
        return Err(format!(
            "--worktree needs a project at the top of its git repository; {shown} is inside {}.",
            top.display()
        ));
    }
    git::run(project, &["rev-parse", "--verify", "-q", "HEAD"])
        .map(drop)
        .ok_or_else(|| format!("{shown} has no commit yet, so it cannot have worktrees."))
}

#[derive(Debug, PartialEq)]
pub struct Made {
    pub worktree: Worktree,
    pub copied: usize,
    pub skipped: Vec<String>,
}

pub fn add(
    project: &Path,
    name: &str,
    fallback: &str,
    options: &WorktreeSettings,
    start: Option<&str>,
) -> Result<Made, String> {
    suits(project)?;
    let prefix = options.branch_prefix.trim();
    if !good_prefix(prefix) {
        return Err(format!(
            "The branch prefix \"{prefix}\" cannot start a branch name (Settings › Git and worktrees): nothing was made."
        ));
    }
    if let Some(entry) = options.copy.iter().find(|entry| leads_out(entry)) {
        return Err(format!(
            "\"{entry}\" of the files to copy leads out of the project (Settings › Git and worktrees): nothing was made."
        ));
    }
    exclude(project, &format!("/{FOLDER}/"))?;
    let taken = |name: &str| has_branch(project, &format!("{prefix}{name}")) || folder(project, name).exists();
    let name = if taken(name) { format!("{name}-{fallback}") } else { name.to_string() };
    let (path, branch) = (folder(project, &name), format!("{prefix}{name}"));
    let at = path.to_string_lossy();
    let args: Vec<&str> = ["worktree", "add", "-b", &branch, &at].into_iter().chain(start).collect();
    git::run_checked(project, &args)
        .map_err(|error| format!("Could not make the worktree {}: {error}", path.display()))?;
    let worktree = Worktree { path, branch };
    let filled = remember(&worktree, &[]).and_then(|_| copy(project, &worktree.path, &options.copy));
    match filled {
        Ok((copied, skipped)) => Ok(Made { worktree, copied, skipped }),
        Err(error) => Err(format!("{error}. {}", undo(project, &worktree))),
    }
}

pub fn undo(project: &Path, worktree: &Worktree) -> String {
    let (path, branch) = (worktree.path.display(), &worktree.branch);
    match remove_folder(project, worktree).and_then(|_| git::run_checked(project, &["branch", "-d", branch]).map(drop))
    {
        Ok(()) => "The new worktree and its branch were removed again.".into(),
        Err(error) => format!("The worktree {path} or its branch {branch} stays: {error}"),
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Record {
    branch: String,
    copy: Vec<String>,
    files: BTreeMap<String, (u64, u64)>,
}

fn private(folder: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(folder.join(".git")).ok()?;
    Some(folder.join(text.trim().strip_prefix("gitdir: ")?))
}

fn record(folder: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(private(folder)?.join("nucli.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn stamp(file: &Path) -> Option<(u64, u64)> {
    let meta = file.symlink_metadata().ok()?;
    let changed = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((meta.len(), changed.as_nanos() as u64))
}

pub fn remember(worktree: &Worktree, copy: &[String]) -> Result<(), String> {
    let folder = &worktree.path;
    let files = ignored(folder, copy)?.into_iter().filter_map(|file| {
        let stamp = stamp(&folder.join(&file))?;
        Some((file, stamp))
    });
    let record = Record { branch: worktree.branch.clone(), copy: copy.to_vec(), files: files.collect() };
    let file = private(folder).ok_or_else(|| format!("{} is not a worktree", folder.display()))?.join("nucli.json");
    let text = serde_json::to_string(&record).map_err(|error| error.to_string())?;
    std::fs::write(&file, text).map_err(|error| format!("Could not write {}: {error}", file.display()))
}

pub fn ignored(dir: &Path, entries: &[String]) -> Result<Vec<String>, String> {
    let specs: Vec<String> = entries
        .iter()
        .map(|entry| entry.trim().trim_end_matches('/'))
        .filter(|entry| !entry.is_empty())
        .map(|entry| format!(":(glob){entry}"))
        .collect();
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--"];
    args.extend(specs.iter().map(String::as_str));
    let output = git::run_checked(dir, &args).map_err(|error| format!("Could not list the files to copy: {error}"))?;
    let own = format!("{FOLDER}/");
    Ok(output
        .split('\0')
        .filter(|file| !file.is_empty() && !file.ends_with('/') && !file.starts_with(&own))
        .map(String::from)
        .collect())
}

fn copy(project: &Path, folder: &Path, entries: &[String]) -> Result<(usize, Vec<String>), String> {
    let (mut copied, mut skipped) = (0, Vec::new());
    let files = ignored(project, entries)?;
    let root = std::fs::canonicalize(project).map_err(|error| error.to_string())?;
    for file in &files {
        let (source, target) = (project.join(file), folder.join(file));
        let linked = |part: &Path| !part.as_os_str().is_empty() && folder.join(part).is_symlink();
        if target.symlink_metadata().is_ok() {
            continue;
        }
        if Path::new(file).ancestors().skip(1).any(linked) {
            skipped.push(format!("{file} (its folder is a link)"));
            continue;
        }
        match std::fs::canonicalize(&source) {
            Ok(real) if !real.starts_with(&root) => skipped.push(format!("{file} (a link out of the project)")),
            Ok(real) if real.is_file() => {
                let made = target.parent().map(std::fs::create_dir_all).transpose();
                made.and_then(|_| std::fs::copy(&real, &target))
                    .map_err(|error| format!("Could not copy {file} into the worktree: {error}"))?;
                copied += 1;
            }
            _ => skipped.push(format!("{file} (not a file)")),
        }
    }
    let missed = entries.iter().map(|entry| entry.trim().trim_end_matches('/')).filter(|entry| {
        !entry.is_empty()
            && project.join(entry).exists()
            && !folder.join(entry).exists()
            && !files.iter().any(|file| Path::new(file).starts_with(entry))
    });
    skipped.extend(missed.map(|entry| format!("{entry} (git does not ignore it)")));
    Ok((copied, skipped))
}

fn unlike_the_project(project: &Path, folder: &Path) -> Result<Vec<String>, String> {
    let Some(record) = record(folder) else { return Ok(Vec::new()) };
    let same = |file: &str| {
        let (own, other) = (std::fs::read(folder.join(file)), std::fs::read(project.join(file)));
        matches!((own, other), (Ok(own), Ok(other)) if own == other)
    };
    Ok(ignored(folder, &record.copy)?
        .into_iter()
        .filter(|file| stamp(&folder.join(file)).as_ref() != record.files.get(file) && !same(file))
        .collect())
}

static MAKING: AtomicUsize = AtomicUsize::new(0);
const CLEANUP: Duration = Duration::from_secs(5);

pub struct Making;

impl Making {
    pub fn start() -> Making {
        MAKING.fetch_add(1, Ordering::SeqCst);
        Making
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        MAKING.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn wait_for_cleanup() {
    let start = Instant::now();
    while MAKING.load(Ordering::SeqCst) > 0 && start.elapsed() < CLEANUP {
        std::thread::sleep(Duration::from_millis(20));
    }
}

const SETUP_LIMIT: Duration = Duration::from_secs(1800);
const OUTPUT_LIMIT: usize = 200000;
const SETUP_LINES: usize = 30;

pub fn setup(folder: &Path, launch: &Launch, limit: Option<Duration>) -> Result<(), String> {
    let log = private(folder).ok_or("The worktree is gone")?.join("nucli-setup.log");
    attempt(launch, &log, limit).map_err(|why| {
        let text = std::fs::read(&log).map(|bytes| tail(&String::from_utf8_lossy(&bytes))).unwrap_or_default();
        if text.is_empty() { format!("{why}, without any output") } else { format!("{why}:\n{text}") }
    })
}

pub fn output(launch: &Launch, mark: &str) -> Result<String, String> {
    let log = std::env::temp_dir().join(format!("nucli-run-{}.log", uuid::Uuid::new_v4()));
    nucli_core::uplink::devices::write_private(&log, b"").map_err(|error| error.to_string())?;
    let ran = attempt(launch, &log, None);
    let bytes = std::fs::read(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    let bytes = after(&bytes, mark);
    let from = bytes.len().saturating_sub(OUTPUT_LIMIT);
    let cut = if from > 0 { "[the start is cut]\n" } else { "" };
    let text = format!("{cut}{}", String::from_utf8_lossy(&bytes[from..]).trim_end());
    match ran {
        Ok(()) => Ok(text),
        Err(why) => Err(format!("The command {why}.\n{text}").trim_end().to_string()),
    }
}

fn after<'a>(bytes: &'a [u8], mark: &str) -> &'a [u8] {
    let line = format!("{mark}\n");
    let at = bytes.windows(line.len()).position(|part| part == line.as_bytes());
    at.map_or(bytes, |at| &bytes[at + line.len()..])
}

fn attempt(launch: &Launch, log: &Path, limit: Option<Duration>) -> Result<(), String> {
    let output = std::fs::File::create(log).map_err(|error| format!("Could not write {}: {error}", log.display()))?;
    let errors = output.try_clone().map_err(|error| error.to_string())?;
    let mut command = Command::new(&launch.program);
    if launch.clear_env {
        command.env_clear();
    }
    for key in &launch.remove_env {
        command.env_remove(key);
    }
    command.envs(launch.env.iter().cloned()).current_dir(&launch.cwd);
    command.stdin(Stdio::null()).stdout(output).stderr(errors);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.args(&launch.args);
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        command.env(WINDOWS_COMMAND, one_line(&launch.args)?);
        std::os::windows::process::CommandExt::raw_arg(
            &mut command,
            format!("/V:ON /C chcp 65001>nul & cmd /S /C \"!{WINDOWS_COMMAND}!\""),
        );
        crate::heartbeat::unseen(&mut command);
    }
    let mut child = command.spawn().map_err(|error| format!("did not start: {error}"))?;
    let (start, limit) = (Instant::now(), limit.unwrap_or(SETUP_LIMIT));
    let why = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                break status.code().map_or("was stopped".into(), |code| format!("failed with code {code}"));
            }
            Ok(None) if crate::instance::is_leaving() => {
                stop(&mut child);
                break "was stopped because Nucli quit".into();
            }
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                stop(&mut child);
                break format!("did not finish in {} minutes and was stopped", limit.as_secs() / 60);
            }
            Err(error) => break format!("got lost: {error}"),
        }
    };
    Err(why)
}

#[cfg(windows)]
const WINDOWS_COMMAND: &str = "NUCLI_RUN";

#[cfg(any(windows, test))]
fn one_line(args: &[String]) -> Result<&str, String> {
    let command = args.last().map(|command| command.trim()).unwrap_or_default();
    if command.contains('\n') {
        return Err("has more than one line, and Windows would run only the first. Join the lines with && \
                    or put them into a script file"
            .into());
    }
    Ok(command)
}

fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("taskkill");
        let _ = crate::heartbeat::unseen(command.args(["/T", "/F", "/PID", &child.id().to_string()])).output();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn tail(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| line.trim_end().rsplit('\r').next().unwrap_or_default())
        .map(|line| line.chars().filter(|c| !c.is_control() || *c == '\t').take(400).collect::<String>())
        .filter(|line| !line.trim().is_empty())
        .collect();
    let from = lines.len().saturating_sub(SETUP_LINES);
    let cut = if from > 0 { "...\n" } else { "" };
    format!("{cut}{}", lines[from..].join("\n"))
}

fn dirty(dir: &Path, untracked: bool) -> Result<Vec<String>, String> {
    let mode = if untracked { "--untracked-files=all" } else { "--untracked-files=no" };
    let output = git::run_checked(dir, &["status", "--porcelain", mode])?;
    Ok(output.lines().map(|line| line.get(3..).unwrap_or(line).to_string()).collect())
}

pub fn listed(files: &[String]) -> String {
    let mut text = files.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > 8 {
        text.push_str(&format!(" and {} more", files.len() - 8));
    }
    text
}

#[derive(Debug, PartialEq)]
pub struct Landed {
    pub target: String,
    pub commits: usize,
    pub squashed: Option<String>,
}

static LANDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn land(project: &Path, worktree: &Worktree, method: LandWith) -> Result<Landed, String> {
    let _one_at_a_time = LANDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (path, branch) = (&worktree.path, &worktree.branch);
    let target = git::run_checked(project, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|target| target.trim().to_string())
        .map_err(|_| {
            "The project is not on a branch (detached HEAD): check out the branch to land on first.".to_string()
        })?;
    if !path.is_dir() {
        return Err(format!("The worktree {} is gone.", path.display()));
    }
    let current = git::run(path, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map(|name| name.trim().to_string());
    if current.as_deref() != Some(branch.as_str()) {
        return Err(format!(
            "The worktree {} is not on its branch {branch}: finish or abort the rebase, merge or checkout in progress there and switch back to {branch}, then run nucli land again.",
            path.display()
        ));
    }
    let main = dirty(project, false)?;
    if !main.is_empty() {
        return Err(format!(
            "The project's working tree has uncommitted changes ({}): commit or stash them first; Nucli lands only onto a clean tree.",
            listed(&main)
        ));
    }
    let own = dirty(path, true)?;
    if !own.is_empty() {
        return Err(format!(
            "The worktree of {branch} has uncommitted changes ({}): the agent commits or removes them first, so nothing is lost when the worktree goes.",
            listed(&own)
        ));
    }
    if method != LandWith::Rebase {
        return join(project, branch, target, method);
    }
    if let Err(error) = git::run_checked(path, &["rebase", &target]) {
        let conflicts: Vec<String> = git::run(path, &["diff", "--name-only", "--diff-filter=U"])
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect();
        let _ = git::run(path, &["rebase", "--abort"]);
        let why = if conflicts.is_empty() { error } else { format!("conflicts in {}", listed(&conflicts)) };
        return Err(format!(
            "{branch} does not rebase cleanly onto {target} ({why}). Nothing changed: the rebase was undone. Have the agent run `git rebase {target}` in its worktree, resolve the conflicts and finish the rebase, then run nucli land again."
        ));
    }
    let range = format!("{target}..{branch}");
    let commits =
        git::run(project, &["rev-list", "--count", &range]).and_then(|count| count.trim().parse().ok()).unwrap_or(0);
    git::run_checked(project, &["merge", "--ff-only", "--quiet", branch]).map_err(|error| {
        format!("{branch} is rebased onto {target}, but {target} did not fast-forward to it: {error}")
    })?;
    Ok(Landed { target, commits, squashed: None })
}

fn join(project: &Path, branch: &str, target: String, method: LandWith) -> Result<Landed, String> {
    let hash = |name: &str| {
        git::run_checked(project, &["rev-parse", "--verify", &format!("{name}^{{commit}}")])
            .map(|hash| hash.trim().to_string())
    };
    let (onto, tip) = (hash(&format!("refs/heads/{target}"))?, hash(&format!("refs/heads/{branch}"))?);
    let range = format!("{onto}..{tip}");
    let commits: usize =
        git::run_checked(project, &["rev-list", "--count", &range])?.trim().parse().map_err(|_| "git failed")?;
    let squash = method == LandWith::Squash;
    let landed = Landed { target, commits, squashed: (squash && commits > 0).then(|| tip.clone()) };
    if commits == 0 {
        return Ok(landed);
    }
    let target = &landed.target;
    let tree = joined_tree(project, &onto, &tip).map_err(|error| match error {
        Unjoined::Conflicts(files) => format!(
            "{branch} does not merge cleanly into {target} (conflicts in {}). Nothing changed. Have the agent run `git merge {target}` in its worktree, resolve the conflicts and commit the merge, then run nucli land again.",
            listed(&files)
        ),
        Unjoined::Failed(error) => format!(
            "{branch} could not be merged into {target}. Nothing changed. Landing with a merge commit or a squash needs git 2.38 or newer; the setting is Land with in Settings › Git and worktrees: {error}"
        ),
    })?;
    let unchanged = git::run_checked(project, &["rev-parse", &format!("{onto}^{{tree}}")])?.trim() == tree;
    if squash && unchanged {
        return Ok(landed);
    }
    let message = if squash { squashed_message(project, &range, commits)? } else { merge_message(branch, target) };
    let mut args = vec!["commit-tree", &tree, "-p", &onto, "-m", &message];
    if !squash {
        args.extend(["-p", &tip]);
    }
    if git::run(project, &["config", "--type=bool", "commit.gpgsign"]).is_some_and(|sign| sign.trim() == "true") {
        args.push("-S");
    }
    let commit = git::run_checked(project, &args)
        .map_err(|error| format!("The commit for {branch} could not be made. Nothing changed: {error}"))?;
    git::run_checked(project, &["merge", "--ff-only", "--quiet", commit.trim()])
        .map_err(|error| format!("{target} did not move to the commit made for {branch}. Nothing changed: {error}"))?;
    Ok(landed)
}

enum Unjoined {
    Conflicts(Vec<String>),
    Failed(String),
}

fn joined_tree(project: &Path, onto: &str, tip: &str) -> Result<String, Unjoined> {
    let args = ["merge-tree", "--write-tree", "--name-only", "--no-messages", onto, tip];
    let is_tree = |line: &str| line.len() >= 40 && line.chars().all(|c| c.is_ascii_hexdigit());
    match git::run_checked(project, &args) {
        Ok(output) => match output.lines().next().filter(|line| is_tree(line)) {
            Some(tree) => Ok(tree.to_string()),
            None => Err(Unjoined::Failed(output)),
        },
        Err(output) => {
            let mut lines = output.lines();
            if lines.next().is_some_and(is_tree) {
                return Err(Unjoined::Conflicts(lines.map(String::from).collect()));
            }
            Err(Unjoined::Failed(output))
        }
    }
}

fn merge_message(branch: &str, target: &str) -> String {
    let into = if matches!(target, "main" | "master") { String::new() } else { format!(" into {target}") };
    format!("Merge branch '{branch}'{into}")
}

fn squashed_message(project: &Path, range: &str, commits: usize) -> Result<String, String> {
    let log = |format: &str| git::run_checked(project, &["log", "--reverse", "--no-merges", format, range]);
    let subjects = log("--format=%s")?;
    let first = subjects.lines().next().unwrap_or("Squashed changes");
    if commits == 1 {
        return Ok(log("--format=%B")?.trim().to_string());
    }
    Ok(format!("{first}\n\n{}", log("--format=* %B")?.trim()))
}

pub fn project_of(folder: &Path) -> Option<&Path> {
    let parent = folder.parent()?;
    if parent.file_name()? != FOLDER {
        return None;
    }
    parent.parent()
}

pub fn of(project: &Path, folder: &Path) -> Option<Worktree> {
    if project_of(folder)? != project {
        return None;
    }
    let name = folder.file_name()?.to_string_lossy().into_owned();
    let recorded = || record(folder).map(|record| record.branch).filter(|branch| !branch.is_empty());
    let current = || {
        let head = std::fs::read_to_string(private(folder)?.join("HEAD")).ok()?;
        Some(head.trim().strip_prefix("ref: refs/heads/")?.to_string())
    };
    let branch = recorded().or_else(|| if has_branch(project, &name) { None } else { current() }).unwrap_or(name);
    Some(Worktree { path: folder.to_path_buf(), branch })
}

pub fn repair(project: &Path, worktree: &Worktree) -> Result<(), String> {
    if worktree.path.is_dir() || !has_branch(project, &worktree.branch) {
        return Ok(());
    }
    git::run_checked(project, &["worktree", "prune"])?;
    git::run_checked(project, &["worktree", "add", &worktree.path.to_string_lossy(), &worktree.branch])?;
    remember(worktree, &[])
}

fn remove_folder(project: &Path, worktree: &Worktree) -> Result<(), String> {
    git::run_checked(project, &["worktree", "remove", &worktree.path.to_string_lossy()]).map(drop)
}

pub fn remove(project: &Path, worktree: &Worktree, landed: &Landed, keep_branch: bool) -> Result<(), String> {
    let (path, branch) = (worktree.path.display(), &worktree.branch);
    let own = unlike_the_project(project, &worktree.path)?;
    if !own.is_empty() {
        return Err(format!(
            "git ignores {}, which changed there since the worktree was made, so removing it would lose that. Copy what is needed, then run `git worktree remove {path}` in the project",
            listed(&own)
        ));
    }
    remove_folder(project, worktree)?;
    if keep_branch {
        return Ok(());
    }
    let Some(tip) = &landed.squashed else {
        return git::run_checked(project, &["branch", "-d", branch]).map(drop);
    };
    let now = git::run_checked(project, &["rev-parse", "--verify", &format!("refs/heads/{branch}")])?;
    if now.trim() != tip {
        return Err(format!("{branch} got new commits after it landed"));
    }
    git::run_checked(project, &["branch", "-D", branch]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_for_windows_is_one_line() {
        let args = |command: &str| ["/C".to_string(), command.to_string()];
        assert_eq!(one_line(&args("echo Grüße & dir\n")), Ok("echo Grüße & dir"));
        assert!(one_line(&args("echo one\r\necho two")).unwrap_err().contains("more than one line"));
    }

    #[cfg(windows)]
    #[test]
    fn a_command_on_windows_keeps_its_letters_and_its_code() {
        let run = |command: &str| {
            let folder = std::env::temp_dir();
            output(&crate::session::setup_launch(command, &Default::default(), &folder, &folder), "mark")
        };
        assert_eq!(run("echo \"a & b\" Grüße Привіт! 100%").unwrap(), "\"a & b\" Grüße Привіт! 100%");
        assert!(run("exit 3").unwrap_err().contains("code 3"));
        assert!(run("echo one\necho two").is_err());
    }

    fn repo() -> PathBuf {
        let base = std::env::temp_dir().join(format!("nucli-worktree-{}", uuid::Uuid::new_v4()));
        let dir = base.join("app");
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| git::run_checked(&dir, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        dir
    }

    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        git::run_checked(dir, &["add", "."]).unwrap();
        git::run_checked(dir, &["commit", "-qm", file]).unwrap();
    }

    fn head(dir: &Path, name: &str) -> String {
        git::run_checked(dir, &["rev-parse", name]).unwrap().trim().to_string()
    }

    fn made(project: &Path, name: &str, fallback: &str) -> Worktree {
        add(project, name, fallback, &Default::default(), None).unwrap().worktree
    }

    fn with(copy: &[&str]) -> WorktreeSettings {
        WorktreeSettings { copy: copy.iter().map(|entry| entry.to_string()).collect(), ..Default::default() }
    }

    fn done(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    fn log(dir: &Path, format: &str) -> String {
        git::run_checked(dir, &["log", "-1", format, "main"]).unwrap().trim().to_string()
    }

    #[test]
    fn what_the_shell_says_before_the_command_is_no_output() {
        let said = b"sh: can't access tty; job control turned off\nnucli-1\nLinux\nnucli-1\n";
        assert_eq!(after(said, "nucli-1"), b"Linux\nnucli-1\n");
        assert_eq!(after(b"sh: not found\n", "nucli-1"), b"sh: not found\n");
    }

    #[test]
    fn puts_the_prefix_on_the_branch_only() {
        for good in ["", "me/", "feat-", "a/b/", "v1."] {
            assert!(good_prefix(good), "{good}");
        }
        for bad in ["-x", "/x", "a b", "a..", "a//", "x~", "a/.b", "a@{", "x:", "x.lock/", "a\\"] {
            assert!(!good_prefix(bad), "{bad}");
        }
        let dir = repo();
        let options = WorktreeSettings { branch_prefix: "me/".into(), ..Default::default() };
        let worktree = add(&dir, "theme", "id", &options, None).unwrap().worktree;
        assert_eq!(worktree, Worktree { path: dir.join(".worktrees/theme"), branch: "me/theme".into() });
        assert_eq!(of(&dir, &worktree.path), Some(worktree.clone()));
        assert_eq!(add(&dir, "theme", "id", &options, None).unwrap().worktree.branch, "me/theme-id");
        std::fs::remove_file(private(&worktree.path).unwrap().join("nucli.json")).unwrap();
        assert_eq!(of(&dir, &worktree.path).unwrap().branch, "me/theme");
        git::run_checked(&dir, &["branch", "theme"]).unwrap();
        assert_eq!(of(&dir, &worktree.path).unwrap().branch, "theme");
        std::fs::remove_dir_all(&worktree.path).unwrap();
        repair(&dir, &worktree).unwrap();
        assert_eq!(of(&dir, &worktree.path).unwrap().branch, "me/theme");
        commit(&worktree.path, "b.txt", "b\n");
        let landed = land(&dir, &worktree, LandWith::Rebase).unwrap();
        remove(&dir, &worktree, &landed, false).unwrap();
        assert!(!has_branch(&dir, "me/theme") && has_branch(&dir, "theme"));
        let bad = WorktreeSettings { branch_prefix: "a b".into(), ..Default::default() };
        assert!(add(&dir, "other", "id", &bad, None).unwrap_err().contains("nothing was made"));
        assert!(!dir.join(".worktrees/other").exists() && !has_branch(&dir, "other"));
        done(&dir);
    }

    #[test]
    fn lands_with_a_merge_commit() {
        let dir = repo();
        let worktree = made(&dir, "theme", "id");
        commit(&worktree.path, "b.txt", "b\n");
        commit(&dir, "c.txt", "c\n");
        let (main, theme) = (head(&dir, "main"), head(&dir, "theme"));
        let landed = land(&dir, &worktree, LandWith::Merge).unwrap();
        assert_eq!(landed, Landed { target: "main".into(), commits: 1, squashed: None });
        assert_eq!((head(&dir, "main^1"), head(&dir, "main^2")), (main, theme));
        assert_eq!(log(&dir, "--format=%s"), "Merge branch 'theme'");
        assert!(dir.join("b.txt").is_file() && dir.join("c.txt").is_file());
        assert!(dirty(&dir, true).unwrap().is_empty());
        let now = head(&dir, "main");
        assert_eq!(land(&dir, &worktree, LandWith::Merge).unwrap().commits, 0);
        assert_eq!(head(&dir, "main"), now);
        remove(&dir, &worktree, &landed, true).unwrap();
        assert!(!worktree.path.exists() && has_branch(&dir, "theme"));
        done(&dir);
    }

    #[test]
    fn lands_as_one_commit() {
        let dir = repo();
        let worktree = made(&dir, "theme", "id");
        commit(&worktree.path, "b.txt", "b\n");
        let landed = land(&dir, &worktree, LandWith::Squash).unwrap();
        assert_eq!((log(&dir, "--format=%B"), landed.commits), ("b.txt".into(), 1));
        assert!(git::run(&dir, &["rev-parse", "--verify", "-q", "main^2"]).is_none());
        commit(&worktree.path, "d.txt", "d\n");
        let late = remove(&dir, &worktree, &landed, false).unwrap_err();
        assert!(late.contains("new commits") && has_branch(&dir, "theme"), "{late}");
        let two = made(&dir, "two", "id");
        commit(&two.path, "e.txt", "e\n");
        commit(&two.path, "f.txt", "f\n");
        commit(&dir, "c.txt", "c\n");
        let landed = land(&dir, &two, LandWith::Squash).unwrap();
        assert_eq!(log(&dir, "--format=%B"), "e.txt\n\n* e.txt\n\n* f.txt");
        assert!(dir.join("c.txt").is_file() && dir.join("f.txt").is_file());
        assert!(dirty(&dir, true).unwrap().is_empty());
        remove(&dir, &two, &landed, false).unwrap();
        assert!(!has_branch(&dir, "two"));
        done(&dir);
    }

    #[test]
    fn merges_and_squashes_change_nothing_when_refused() {
        for method in [LandWith::Merge, LandWith::Squash] {
            let dir = repo();
            let worktree = made(&dir, "theme", "id");
            commit(&worktree.path, "a.txt", "one\ntheme\n");
            commit(&dir, "a.txt", "one\nmain\n");
            let heads = || (head(&dir, "main"), head(&dir, "theme"));
            let before = heads();
            let error = land(&dir, &worktree, method).unwrap_err();
            assert!(error.contains("conflicts in a.txt") && error.contains("git merge main"), "{error}");
            assert!(dirty(&dir, true).unwrap().is_empty() && dirty(&worktree.path, true).unwrap().is_empty());
            std::fs::write(worktree.path.join("loose.txt"), "x").unwrap();
            assert!(land(&dir, &worktree, method).unwrap_err().contains("loose.txt"));
            std::fs::remove_file(worktree.path.join("loose.txt")).unwrap();
            std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
            assert!(land(&dir, &worktree, method).unwrap_err().contains("uncommitted changes (a.txt)"));
            assert_eq!(heads(), before);
            git::run_checked(&dir, &["checkout", "a.txt"]).unwrap();
            git::run(&worktree.path, &["merge", "-q", "main"]);
            commit(&worktree.path, "a.txt", "one\nboth\n");
            commit(&worktree.path, "n.txt", "branch\n");
            std::fs::write(dir.join("n.txt"), "mine").unwrap();
            assert!(land(&dir, &worktree, method).unwrap_err().contains("Nothing changed"));
            assert_eq!(std::fs::read_to_string(dir.join("n.txt")).unwrap(), "mine");
            assert_eq!(head(&dir, "main"), before.0);
            std::fs::remove_file(dir.join("n.txt")).unwrap();
            let landed = land(&dir, &worktree, method).unwrap();
            assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\nboth\n");
            remove(&dir, &worktree, &landed, false).unwrap();
            assert!(!has_branch(&dir, "theme"));
            done(&dir);
        }
    }

    #[test]
    fn copies_ignored_files_of_the_project_only() {
        let dir = repo();
        std::fs::create_dir_all(dir.join("certs")).unwrap();
        std::fs::create_dir_all(dir.join("web")).unwrap();
        commit(&dir, ".gitignore", ".env\ncerts/\n");
        for (file, text) in [(".env", "A=1"), ("web/.env", "B=2"), ("certs/key", "k"), ("notes.txt", "n")] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        std::fs::write(dir.parent().unwrap().join("secret"), "s").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("../../secret", dir.join("certs/out")).unwrap();
        let made = add(&dir, "one", "id", &with(&["**/.env", "certs/", "a.txt", "notes.txt", "gone"]), None).unwrap();
        let folder = &made.worktree.path;
        assert_eq!(made.copied, 3);
        assert_eq!(std::fs::read_to_string(folder.join("web/.env")).unwrap(), "B=2");
        assert!(folder.join("certs/key").is_file() && !folder.join("certs/out").exists());
        assert!(!folder.join("notes.txt").exists() && dirty(folder, true).unwrap().is_empty());
        assert_eq!(made.skipped.len(), 1 + cfg!(unix) as usize, "{:?}", made.skipped);
        assert_eq!(add(&dir, "two", "id", &with(&[".env"]), None).unwrap().copied, 1);
        for out in ["../secret", "/etc/hosts", "~/.ssh", "certs/../../secret"] {
            assert!(add(&dir, "bad", "id", &with(&[out]), None).unwrap_err().contains("leads out"), "{out}");
        }
        assert!(!has_branch(&dir, "bad"));
        done(&dir);
    }

    #[test]
    fn keeps_a_worktree_whose_copied_files_changed() {
        let dir = repo();
        commit(&dir, ".gitignore", ".env\ncerts/\n");
        std::fs::create_dir_all(dir.join("certs")).unwrap();
        std::fs::write(dir.join(".env"), "A=1").unwrap();
        std::fs::write(dir.join("certs/key"), "k").unwrap();
        let options = with(&[".env", "certs"]);
        let worktree = add(&dir, "one", "id", &options, None).unwrap().worktree;
        remember(&worktree, &options.copy).unwrap();
        commit(&worktree.path, "b.txt", "b\n");
        let landed = land(&dir, &worktree, LandWith::Rebase).unwrap();
        std::fs::write(worktree.path.join(".env"), "A=1\nB=2").unwrap();
        std::fs::write(worktree.path.join("certs/new"), "n").unwrap();
        let error = remove(&dir, &worktree, &landed, false).unwrap_err();
        assert!(error.contains(".env, certs/new, which changed"), "{error}");
        assert!(worktree.path.join(".env").is_file() && has_branch(&dir, "one"));
        std::fs::write(dir.join(".env"), "A=1\nB=2").unwrap();
        std::fs::remove_file(worktree.path.join("certs/new")).unwrap();
        std::fs::write(dir.join("certs/key"), "newer").unwrap();
        remove(&dir, &worktree, &landed, false).unwrap();
        assert!(!worktree.path.exists() && !has_branch(&dir, "one"));
        done(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn runs_the_setup_command_in_the_worktree() {
        let dir = repo();
        let worktree = made(&dir, "one", "id");
        let launch = |command: &str| Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), command.into()],
            env: vec![("PATH".into(), "/usr/bin:/bin".into()), ("NUCLI_PROJECT".into(), "here".into())],
            clear_env: true,
            remove_env: Vec::new(),
            cwd: worktree.path.clone(),
        };
        let run =
            |command: &str, limit: u64| setup(&worktree.path, &launch(command), Some(Duration::from_millis(limit)));
        run("test $NUCLI_PROJECT = here && test -f a.txt && (sleep 30 &)", 20000).unwrap();
        let error = run("echo first; echo wrong >&2; exit 3", 20000).unwrap_err();
        assert_eq!(error, "failed with code 3:\nfirst\nwrong");
        let start = Instant::now();
        assert!(run("sleep 30", 200).unwrap_err().contains("did not finish"));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(undo(&dir, &worktree).contains("removed again"));
        assert!(!worktree.path.exists() && !has_branch(&dir, "one"));
        let worktree = made(&dir, "two", "id");
        std::fs::write(worktree.path.join("left.txt"), "x").unwrap();
        assert!(undo(&dir, &worktree).contains("stays"));
        assert!(worktree.path.join("left.txt").is_file() && has_branch(&dir, "two"));
        done(&dir);
    }

    #[test]
    fn names_the_branch_after_the_task() {
        assert_eq!(slug("Faster search results!"), "faster-search-results");
        assert_eq!(slug("  Über   theme_2 "), "ber-theme-2");
        assert_eq!(slug("--"), "");
        assert!(slug(&"word ".repeat(20)).len() < 40);
    }

    #[test]
    fn makes_a_worktree_inside_the_project_hidden_from_git() {
        let dir = repo();
        let worktree = made(&dir, "theme", "3f2a9c1d");
        assert_eq!(worktree, Worktree { path: dir.join(".worktrees/theme"), branch: "theme".into() });
        assert!(worktree.path.join("a.txt").is_file());
        let again = made(&dir, "theme", "3f2a9c1d");
        assert_eq!(again.branch, "theme-3f2a9c1d");
        let excluded = std::fs::read_to_string(dir.join(".git/info/exclude")).unwrap();
        assert_eq!(excluded.matches("/.worktrees/").count(), 1);
        assert_eq!(git::run_checked(&dir, &["status", "--porcelain"]).unwrap(), "");
        let nested = made(&worktree.path, "tests", "x");
        assert_eq!(nested.path, worktree.path.join(".worktrees/tests"));
        assert!(std::fs::read_to_string(dir.join(".git/info/exclude")).unwrap().contains("/.worktrees/"));
        assert!(add(&dir.join("sub"), "x", "y", &Default::default(), None).is_err());
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert!(
            add(&dir.join("sub"), "x", "y", &Default::default(), None)
                .unwrap_err()
                .contains("top of its git repository")
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn brings_back_a_missing_worktree_on_its_branch() {
        let dir = repo();
        let worktree = made(&dir, "theme", "id");
        commit(&worktree.path, "b.txt", "b\n");
        assert_eq!(project_of(&worktree.path), Some(dir.as_path()));
        assert_eq!(of(&dir, &worktree.path), Some(worktree.clone()));
        assert_eq!(of(&dir, &dir), None);
        assert_eq!(of(&dir.join("other"), &worktree.path), None);
        std::fs::remove_dir_all(&worktree.path).unwrap();
        repair(&dir, &worktree).unwrap();
        assert!(worktree.path.join("b.txt").is_file());
        assert_eq!(head(&worktree.path, "HEAD"), head(&dir, "theme"));
        repair(&dir, &worktree).unwrap();
        let gone = Worktree { path: dir.join(".worktrees/gone"), branch: "gone".into() };
        repair(&dir, &gone).unwrap();
        assert!(!gone.path.exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn lands_a_branch_on_the_current_branch() {
        let dir = repo();
        let worktree = made(&dir, "theme", "id");
        commit(&worktree.path, "b.txt", "b\n");
        commit(&dir, "c.txt", "c\n");
        let landed = land(&dir, &worktree, LandWith::Rebase).unwrap();
        assert_eq!(landed, Landed { target: "main".into(), commits: 1, squashed: None });
        assert_eq!(head(&dir, "main"), head(&dir, "theme"));
        assert!(dir.join("b.txt").is_file() && dir.join("c.txt").is_file());
        remove(&dir, &worktree, &landed, false).unwrap();
        assert!(!worktree.path.exists() && !has_branch(&dir, "theme"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn refuses_to_land_onto_a_dirty_tree() {
        let dir = repo();
        let worktree = made(&dir, "theme", "id");
        commit(&worktree.path, "b.txt", "b\n");
        std::fs::write(dir.join("a.txt"), "edited\n").unwrap();
        let before = head(&dir, "main");
        assert!(
            land(&dir, &worktree, LandWith::Rebase)
                .unwrap_err()
                .contains("project's working tree has uncommitted changes (a.txt)")
        );
        std::fs::write(dir.join("untracked.txt"), "x").unwrap();
        git::run_checked(&dir, &["checkout", "a.txt"]).unwrap();
        std::fs::write(worktree.path.join("loose.txt"), "x").unwrap();
        assert!(
            land(&dir, &worktree, LandWith::Rebase)
                .unwrap_err()
                .contains("worktree of theme has uncommitted changes (loose.txt)")
        );
        assert_eq!(head(&dir, "main"), before);
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn refuses_to_land_a_branch_that_conflicts() {
        let dir = repo();
        let worktree = made(&dir, "theme", "id");
        commit(&worktree.path, "a.txt", "one\ntheme\n");
        commit(&dir, "a.txt", "one\nmain\n");
        let (main, theme) = (head(&dir, "main"), head(&dir, "theme"));
        let error = land(&dir, &worktree, LandWith::Rebase).unwrap_err();
        assert!(error.contains("conflicts in a.txt") && error.contains("git rebase main"), "{error}");
        assert_eq!((head(&dir, "main"), head(&dir, "theme")), (main, theme));
        assert!(dirty(&worktree.path, true).unwrap().is_empty());
        assert!(git::run(&worktree.path, &["symbolic-ref", "-q", "HEAD"]).is_some());
        git::run_checked(&dir, &["checkout", "-q", "--detach"]).unwrap();
        assert!(land(&dir, &worktree, LandWith::Rebase).unwrap_err().contains("detached HEAD"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
