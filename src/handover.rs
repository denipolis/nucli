use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, AsyncApp, Task};
use serde_json::{Value, json};

use crate::control::{Aim, Answer, NewTab};
use crate::pack::{self, Manifest, Wanted};
use crate::session::{Activity, Kind};
use crate::store;
use crate::uplink::protocol::{ABSENT, Post, Request, Response, Step};
use crate::uplink::transfer::valid_name;
use crate::uplink::wire::{self, Key};
use crate::uplink::{self, mirror_id, place};
use crate::{agents, messages, paths, settings};

const LIMIT: u64 = 2000000000;
const NOTES_HEAD: usize = 20000;
const NOTES_TAIL: usize = 180000;
const PATIENCE: Duration = Duration::from_secs(15);
const AGAIN: Duration = Duration::from_secs(2);
const PASSING: Duration = Duration::from_secs(24 * 3600);
const COPY: &str = "Run `nucli copy <from> <to> [--open]`: at least one of them is <computer>:<path>.";
const ONLY_FOLDERS: &str = "Only a folder opens as a project.";
const MOVE: &str = "Run `nucli move <tab> <computer>[/<project>] [<agent>]`.";
const ASIDE: &str = "The other computer did not answer.";

pub fn shelf() -> PathBuf {
    let folder = paths::data_dir().join("handover");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder);
    }
    #[cfg(not(unix))]
    let _ = std::fs::create_dir_all(&folder);
    folder
}

pub fn fresh() -> PathBuf {
    shelf().join(uuid::Uuid::new_v4().simple().to_string())
}

pub fn passing(name: &str) -> PathBuf {
    fresh().join(name)
}

pub fn clean() {
    let old = |path: &Path, age: Duration| {
        let changed = path.metadata().and_then(|meta| meta.modified()).ok();
        changed.and_then(|at| at.elapsed().ok()).is_some_and(|since| since > age)
    };
    for entry in std::fs::read_dir(shelf()).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && path.file_name().is_some_and(|name| name != "standby") && old(&path, PASSING) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

pub fn done_with(file: &Path) {
    if let Some(folder) = file.parent().filter(|folder| folder.parent() == Some(shelf().as_path())) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

pub fn elsewhere(path: &str) -> Option<(&str, &str)> {
    let (computer, rest) = path.split_once(':')?;
    let named = computer.len() > 1 && !computer.starts_with(['/', '.', '~']) && !computer.contains('\\');
    named.then_some((computer, rest))
}

fn full(path: &str, base: &str) -> PathBuf {
    let path = paths::expand(path);
    let base = if base.is_empty() { paths::home() } else { PathBuf::from(base) };
    base.join(path)
}

fn look(path: &Path) -> Result<Value, String> {
    let meta = path.metadata().map_err(|_| format!("{} does not exist.", path.display()))?;
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(json!({ "path": path, "folder": meta.is_dir(), "name": name }))
}

fn last_part(path: &str) -> Option<&str> {
    let part = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next();
    part.filter(|part| valid_name(part) && *part != "~")
}

fn landing(asked: &str, found: &str, folder: bool) -> Result<String, String> {
    match last_part(asked) {
        Some(part) if part == found => Ok(part.into()),
        Some(part) => Err(format!("{part} was asked for and {found} came back, so nothing was copied.")),
        None if folder && valid_name(found) && !found.starts_with('.') => Ok(found.into()),
        None => Err("Nothing was copied: name the file or folder to copy.".into()),
    }
}

fn boxed(folder: &Path) -> Result<PathBuf, String> {
    let out = passing("folder.tar");
    out.parent().map(std::fs::create_dir_all).transpose().map_err(|error| error.to_string())?;
    pack::archive(folder, &out)?;
    Ok(out)
}

fn put_down(from: &Path, name: &str, folder: bool, target: &Path, into: bool) -> Result<PathBuf, String> {
    let target = if into || target.is_dir() { target.join(name) } else { target.to_path_buf() };
    let failed = |error: std::io::Error| format!("Could not write {}: {error}", target.display());
    let parent = target.parent().ok_or("Name a path to copy to.")?;
    std::fs::create_dir_all(parent).map_err(failed)?;
    if folder {
        if target.symlink_metadata().is_ok() {
            return Err(format!("{} exists already.", target.display()));
        }
        let stage = parent.join(format!(".nucli-{}", uuid::Uuid::new_v4().simple()));
        let moved = pack::extract(from, &stage).and_then(|_| {
            let inner = std::fs::read_dir(&stage).ok().and_then(|mut entries| entries.next()?.ok());
            let inner = inner.filter(|inner| inner.file_type().is_ok_and(|kind| kind.is_dir()));
            std::fs::rename(inner.ok_or("This is not a folder.")?.path(), &target).map_err(failed)
        });
        let _ = std::fs::remove_dir_all(&stage);
        moved?;
    } else {
        let part = parent.join(format!(".nucli-{}", uuid::Uuid::new_v4().simple()));
        let copied = std::fs::copy(from, &part).and_then(|_| std::fs::rename(&part, &target)).map_err(failed);
        if copied.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        copied?;
    }
    done_with(from);
    Ok(target)
}

fn projects(cx: &App) -> Vec<PathBuf> {
    let store = store::store(cx).read(cx);
    let open = store.workspaces.iter().filter(|state| !state.closed).flat_map(|state| &state.projects);
    let own = open.filter(|project| project.away().is_none()).map(|project| project.path.clone());
    own.filter(|path| uplink::project_shared(path, cx)).collect()
}

fn holds(project: &Path, root: &str) -> bool {
    let commit = root.bytes().all(|byte| byte.is_ascii_hexdigit()) && !root.is_empty();
    commit && crate::git::run(project, &["cat-file", "-e", &format!("{root}^{{commit}}")]).is_some()
}

fn repository(project: Option<PathBuf>, root: &str, open: Vec<PathBuf>) -> Result<Value, String> {
    let project = match project {
        Some(project) if holds(&project, root) => Some(project),
        Some(project) => {
            return Err(format!("{} is another project: the commits of this task are not from it.", project.display()));
        }
        None => open.into_iter().find(|project| holds(project, root)),
    };
    let tips = project.as_ref().and_then(|project| {
        crate::git::run(project, &["for-each-ref", "--format=%(objectname)", "refs/heads", "refs/remotes"])
    });
    let tips: Vec<String> = tips.unwrap_or_default().lines().take(200).map(String::from).collect();
    Ok(json!({ "project": project, "tips": tips }))
}

fn notes_of(tab: &str, title: &str, task: Option<&str>, talked: &str, before: Option<&str>) -> String {
    let cut = |text: &str| -> String {
        let letters: Vec<char> = text.chars().collect();
        if letters.len() <= NOTES_HEAD + NOTES_TAIL {
            return text.to_string();
        }
        let head: String = letters[..NOTES_HEAD].iter().collect();
        let tail: String = letters[letters.len() - NOTES_TAIL..].iter().collect();
        format!("{head}\n\n[a part in the middle is left out]\n\n{tail}")
    };
    let own = |text: &str| -> String {
        let lines =
            text.lines().filter(|line| !(line.starts_with("[nucli] idea ") && line.contains(" is assigned to you.")));
        lines.collect::<Vec<_>>().join("\n").trim_end().to_string()
    };
    let task = task.map(|task| format!("## Task\n\n{}\n\n", own(task))).unwrap_or_default();
    let before = before.map(|before| format!("\n## Before it came to that computer\n\n{}\n", cut(before)));
    format!(
        "# {title}\n\nThe notes of tab {tab}, for the agent that takes over.\n\n{task}## Conversation\n\n{}\n{}",
        cut(&own(talked)),
        before.unwrap_or_default()
    )
}

struct Tab {
    manifest: Manifest,
    folder: PathBuf,
    project: PathBuf,
    copy: Vec<String>,
    session: gpui::Entity<crate::session::Session>,
}

fn tab_of(tab: &str, cx: &App) -> Result<Tab, String> {
    let store = store::store(cx).read(cx);
    let session = store.session(tab).ok_or("This tab is gone.")?;
    let held = session.read(cx);
    if held.remote.is_some() || held.kind != Kind::Agent || held.nucleus || held.idea_fork || held.subagent.is_some() {
        return Err("Only the work of an agent that runs in a tab of its own computer moves.".into());
    }
    let state = store.workspace_of(tab).ok_or("This tab is gone.")?;
    let project = state.project_of(tab).filter(|project| !project.is_scratch());
    let project = project.ok_or("This agent works outside of a project, so there is no folder to move. Start one there with `nucli new -p <computer>`.")?;
    let own = settings::of_project(cx, &state.id, &project.path);
    let profile = held.profile.as_ref().and_then(|id| settings::get(cx).agents.iter().find(|known| known.id == *id));
    let idea = state.nucleus.ideas.iter().find(|idea| idea.tab.as_deref() == Some(tab));
    let manifest = Manifest {
        name: project.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        title: idea.map_or_else(|| held.display_title(), |idea| idea.title().to_string()),
        agent: profile.map(|profile| profile.name.clone()).unwrap_or_default(),
        command: profile.map(|profile| agents::command_name(&profile.executable)).unwrap_or_default(),
        model: held.model.clone(),
        effort: held.saved_tab().effort,
        ..Default::default()
    };
    Ok(Tab {
        manifest,
        folder: held.worktree.as_ref().map_or_else(|| project.path.clone(), |worktree| worktree.path.clone()),
        project: project.path.clone(),
        copy: own.worktrees.copy.clone(),
        session: session.clone(),
    })
}

fn root_of(folder: &Path) -> String {
    let roots = crate::git::run(folder, &["rev-list", "--max-parents=0", "HEAD"]).unwrap_or_default();
    roots.lines().last().unwrap_or_default().to_string()
}

async fn halt(session: &gpui::Entity<crate::session::Session>, cx: &mut AsyncApp) -> Result<(), String> {
    let working = |cx: &mut AsyncApp| session.read_with(cx, |session, _| session.activity == Activity::Working);
    let start = std::time::Instant::now();
    let mut pressed: Option<std::time::Instant> = None;
    while working(cx) {
        if pressed.is_none_or(|at| at.elapsed() > AGAIN) {
            session.update(cx, |session, _| session.terminal.write(b"\x1b"));
            pressed = Some(std::time::Instant::now());
        }
        if start.elapsed() > PATIENCE {
            return Err(
                "The agent is still working and did not stop. Move it once it finished, or interrupt it first.".into(),
            );
        }
        cx.background_executor().timer(Duration::from_millis(200)).await;
    }
    Ok(())
}

fn opened(workspace: &str, path: PathBuf, by: Option<String>, cx: &mut App) -> Result<Value, String> {
    let store = store::store(cx);
    let (owner, path) = store.update(cx, |store, cx| store.add_project(workspace, path, cx));
    let kept = by.is_some() && !uplink::project_shared(&path, cx);
    let (by, name) = (by.unwrap_or_else(|| "An agent".into()), store::Project::new(path.clone()).display_name());
    let text = format!("{by} brought the project {name} here and opened it: {}.", paths::display(&path));
    if let Some(uplink) = uplink::uplink(cx) {
        uplink.update(cx, |uplink, cx| {
            uplink.tell(owner, text, cx);
            uplink.push_catalogs(true, cx);
        });
    }
    if kept {
        return Err(format!("{} is there now, but that computer does not share this folder.", path.display()));
    }
    Ok(json!(path))
}

pub fn step(step: Step, by: Option<String>, cx: &mut App) -> Task<Result<Value, String>> {
    let work = |run: Box<dyn FnOnce() -> Result<Value, String> + Send>, cx: &mut App| {
        cx.background_executor().spawn(async move { run() })
    };
    match step {
        Step::Look { path, base } => work(Box::new(move || look(&full(&path, &base))), cx),
        Step::Box { path } => work(Box::new(move || boxed(Path::new(&path)).map(|path| json!(path))), cx),
        Step::Put { from, name, folder, path, base, open } => {
            if !valid_name(&name) {
                return Task::ready(Err(format!("\"{name}\" is not a valid file name.")));
            }
            let last = || store::store(cx).read(cx).last_workspace.clone().filter(|_| by.is_none());
            let workspace = match open {
                true if !folder => return Task::ready(Err(ONLY_FOLDERS.into())),
                true => match uplink::landing(cx).or_else(last) {
                    None => return Task::ready(Err("No workspace of that computer is open to other devices.".into())),
                    found => found,
                },
                false => None,
            };
            let into = path.is_empty() || path.ends_with(['/', '\\']);
            let put = cx
                .background_executor()
                .spawn(async move { put_down(Path::new(&from), &name, folder, &full(&path, &base), into) });
            cx.spawn(async move |cx| {
                let path = put.await?;
                match workspace {
                    Some(workspace) => cx.update(|cx| opened(&workspace, path, by, cx)),
                    None => Ok(json!(path)),
                }
            })
        }
        Step::Task { .. } | Step::Repository { .. } if !crate::git::installed() => Task::ready(Err(format!(
            "Git is not installed on {}, so no task can move from or to it.",
            crate::settings::get(cx).uplink.device_name()
        ))),
        Step::Task { tab } => match tab_of(&tab, cx) {
            Ok(Tab { manifest, folder, project, .. }) => work(
                Box::new(move || {
                    let root = root_of(&folder);
                    Ok(json!({ "manifest": manifest, "root": root, "project": project }))
                }),
                cx,
            ),
            Err(error) => Task::ready(Err(error)),
        },
        Step::Repository { project, root } => {
            let open = projects(cx);
            work(Box::new(move || repository(project.map(PathBuf::from), &root, open)), cx)
        }
        Step::Pack { tab, known, unlike, limit, halts } => {
            let found = match tab_of(&tab, cx) {
                Ok(found) => found,
                Err(error) => return Task::ready(Err(error)),
            };
            cx.spawn(async move |cx| {
                if halts {
                    halt(&found.session, cx).await?;
                }
                let (title, task, transcript, screen) = found.session.read_with(cx, |session, _| {
                    let transcript = session.agent_info.as_ref();
                    let transcript = transcript
                        .and_then(|info| Some((info.transcript.clone()?, crate::agent_info::format(&info.agent)?)));
                    (found.manifest.title.clone(), session.task.clone(), transcript, session.terminal.text(400))
                });
                let Tab { manifest, folder, copy, .. } = found;
                let run = move || {
                    let talked = transcript.map(|(path, format)| crate::control::told(&messages::read(&path, format)));
                    let talked = talked.filter(|text| !text.trim().is_empty()).unwrap_or(screen);
                    let before = std::fs::read_to_string(folder.join(pack::LEFT)).ok();
                    let notes =
                        notes_of(crate::control::short(&tab), &title, task.as_deref(), &talked, before.as_deref());
                    let out = passing("task.tar");
                    out.parent().map(std::fs::create_dir_all).transpose().map_err(|error| error.to_string())?;
                    let wanted = Wanted { folder, known, copy, limit: limit.unwrap_or(LIMIT), unlike };
                    match pack::make(&wanted, manifest, &notes, &out) {
                        Ok(Some(manifest)) => Ok(json!({ "path": out, "manifest": manifest })),
                        other => {
                            done_with(&out);
                            other.map(|_| Value::Null)
                        }
                    }
                };
                cx.background_executor().spawn(async move { run() }).await
            })
        }
        Step::Unknown => Task::ready(Err("That computer does not know this step: update Nucli there.".into())),
    }
}

pub fn by_user(tab: &str, computer: &str, cx: &mut App) -> Task<Result<String, String>> {
    let workspace = store::store(cx).read(cx).workspace_of(tab).map(|state| state.id.clone()).unwrap_or_default();
    crate::control::user(&workspace, vec!["move".into(), tab.into(), computer.into()], cx)
}

pub fn asking(tab: &str, computer: &str, cx: &App) -> Result<String, String> {
    let computer = word(&crate::control::slug(&crate::control::named(computer, cx)?.device.name));
    Ok(format!(
        "Move your task to {computer}. Its project is not open there: `nucli move {} {computer}` says what you can do about it.",
        word(crate::control::short(tab))
    ))
}

pub fn ask_agent(tab: &str, computer: &str, cx: &mut App) -> Task<Result<String, String>> {
    let text = match asking(tab, computer, cx) {
        Ok(text) => text,
        Err(reason) => return Task::ready(Err(reason)),
    };
    let workspace = store::store(cx).read(cx).workspace_of(tab).map(|state| state.id.clone()).unwrap_or_default();
    crate::control::user(&workspace, vec!["send".into(), tab.into(), text], cx)
}

pub fn stop(tab: &str, line: &str, cx: &mut App) {
    let store = store::store(cx);
    let idea = store.read(cx).workspace_of(tab).and_then(|state| {
        let idea = state.nucleus.ideas.iter().find(|idea| idea.tab.as_deref() == Some(tab))?;
        Some((state.id.clone(), idea.id.clone()))
    });
    if let Some((workspace, idea)) = idea {
        note(&workspace, &idea, line, cx);
    }
    let tab = tab.to_string();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        cx.update(|cx| store.update(cx, |store, cx| store.close_tab(&tab, cx)));
    })
    .detach();
}

fn note(workspace: &str, idea: &str, text: &str, cx: &mut App) {
    let event = crate::ideas::Event::Action { text: text.into(), summary: text.into() };
    let _ = crate::ideas::change(workspace, cx, |nucleus| {
        crate::ideas::record(&mut nucleus.ideas, idea, crate::ideas::Actor::Nucleus, event).map(|_| ())
    });
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Spot {
    Here,
    There(Key),
}

impl Spot {
    fn key(self) -> Option<Key> {
        match self {
            Spot::Here => None,
            Spot::There(key) => Some(key),
        }
    }

    pub fn name(self, cx: &App) -> String {
        match self {
            Spot::Here => crate::control::slug(&settings::get(cx).uplink.device_name()),
            Spot::There(key) => uplink::uplink(cx)
                .map(|uplink| crate::control::slug(&uplink.read(cx).device_name(&key)))
                .unwrap_or_default(),
        }
    }
}

async fn at(spot: Spot, wanted: Step, cx: &mut AsyncApp) -> Result<Value, String> {
    let Spot::There(key) = spot else { return cx.update(|cx| step(wanted, None, cx)).await };
    let answered = cx.update(|cx| {
        let uplink = uplink::uplink(cx)?;
        Some(uplink.update(cx, |uplink, _| uplink.ask(key, Request::Step { step: wanted })))
    });
    match answered.ok_or("Uplink is off.")?.await {
        Ok(Response::Answer { value }) => Ok(value),
        Ok(Response::Failed { reason }) => Err(reason),
        _ => Err(ASIDE.into()),
    }
}

async fn fetch(spot: Spot, path: &str, cx: &mut AsyncApp) -> Result<PathBuf, String> {
    let Spot::There(key) = spot else { return Ok(PathBuf::from(path)) };
    let target = passing("file");
    let request = Request::Fetch { path: path.into() };
    let fetched = cx.update(|cx| {
        let uplink = uplink::uplink(cx)?;
        Some(uplink.update(cx, |uplink, cx| uplink.fetch(key, request, (target, u64::MAX), cx)))
    });
    fetched.ok_or("Uplink is off.")?.await.unwrap_or_else(|_| Err(ASIDE.into()))
}

async fn carry(spot: Spot, file: PathBuf, cx: &mut AsyncApp) -> Result<String, String> {
    let Spot::There(key) = spot else { return Ok(file.to_string_lossy().into_owned()) };
    let sent = cx.update(|cx| {
        let uplink = uplink::uplink(cx)?;
        Some(uplink.update(cx, |uplink, cx| uplink.put(key, file.clone(), cx)))
    });
    let sent = sent.ok_or("Uplink is off.")?.await.unwrap_or_else(|_| Err(ASIDE.into()));
    done_with(&file);
    match sent? {
        Response::Answer { value } => Ok(value.as_str().unwrap_or_default().to_string()),
        _ => Err(ASIDE.into()),
    }
}

fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_string()
}

fn side(caller: Option<&str>, path: &str, cx: &mut App) -> Result<(Spot, String, String), String> {
    let Some((computer, rest)) = elsewhere(path) else { return Ok((Spot::Here, String::new(), path.into())) };
    if crate::control::slug(computer) == Spot::Here.name(cx) {
        return Ok((Spot::Here, String::new(), rest.into()));
    }
    let aim = crate::control::aim(computer, cx)?;
    let Aim { key, raw } =
        aim.ok_or_else(|| format!("No computer {computer} in the network. Run `nucli computers`."))?;
    crate::control::link(caller, key, false, cx)?;
    Ok((Spot::There(key), raw, rest.into()))
}

pub fn word(text: &str) -> String {
    let plain = |letter: char| letter.is_alphanumeric() || "-_./:~+@".contains(letter);
    if text.chars().all(plain) { text.into() } else { agents::quote(text) }
}

fn one_line(text: &str) -> bool {
    !text.contains(char::is_control)
}

fn called(name: &str) -> &str {
    if valid_name(name) && one_line(name) { name } else { "This project" }
}

fn may_open_here(source: Spot, cx: &App) -> Result<(), String> {
    let Spot::There(key) = source else { return Ok(()) };
    let controls =
        uplink::uplink(cx).is_some_and(|uplink| uplink.read(cx).device(&key).is_some_and(|device| device.controls()));
    match controls {
        true => Ok(()),
        false => Err(format!(
            "{} may not control this computer, so its folder does not open by itself. Copy it without --open, then the user opens it.",
            source.name(cx)
        )),
    }
}

struct Absent<'a> {
    name: &'a str,
    from: &'a str,
    target: &'a str,
    tab: &'a str,
    agent: bool,
    opens: bool,
}

fn absent(Absent { name, from, target, tab, agent, opens }: Absent) -> String {
    let usable = called(name) == name && one_line(from);
    let computer = if agent { word(target) } else { target.into() };
    let project = if agent && usable { word(name) } else { called(name).into() };
    let nothing =
        format!("{project} is not open on {computer}, so the task did not move and its agent goes on. {ABSENT}");
    if !agent || !usable {
        return format!(
            "{nothing} An agent can do it: bring the folder over, set up what the project needs there, then hand the task over. Or open the project on {computer} yourself first."
        );
    }
    let (there, folder) = (word(&format!("{target}/{name}")), word(&format!("{target}:~/Projects/")));
    let (from, tab) = (word(from), word(tab));
    let bring = match opens {
        true => format!("`nucli copy {from} {folder} --open` brings the whole folder over and opens it there."),
        false => format!(
            "`nucli copy {from} {folder}` brings the whole folder over. It does not open by itself, because its computer may not control this one: ask the user to open it."
        ),
    };
    format!(
        "{nothing} You can do it when the task needs it. Ask the user first if they did not ask for this, and before anything is installed outside of the project folder.\n\
         1. {bring} Any other new folder there works too.\n\
         2. `nucli new -p {there} '<what to set up>'` starts an agent there that sets up the tools and dependencies the project needs, `nucli run {there} '<command>'` runs one command there.\n\
         3. `nucli move {tab} {there}` hands the task over then.\n\
         If the user opens the project on {computer} themselves, only step 3 is left."
    )
}

pub fn copy(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let (flags, places): (Vec<_>, Vec<_>) = args.iter().partition(|word| *word == "--open");
    let (open, [from, to]) = (!flags.is_empty(), &places[..]) else { return Err(COPY.into()) };
    if open {
        crate::control::may_open(caller, cx)?;
    }
    let home = crate::control::home(caller, cx);
    let (source, base, path) = side(caller, from, cx)?;
    let (target, into, place) = side(caller, to, cx)?;
    if source == Spot::Here && target == Spot::Here {
        return Err(COPY.into());
    }
    if open {
        may_open_here(source, cx)?;
    }
    let names = (source.name(cx), target.name(cx));
    Ok(crate::control::patient(
        caller,
        "The copy still runs. A [nucli] line tells you when it is done. Do not start it again.",
        async move |cx| {
            let found = at(source, Step::Look { path: path.clone(), base }, cx).await?;
            let folder = found["folder"] == true;
            if open && !folder {
                return Err(ONLY_FOLDERS.into());
            }
            let name = landing(&path, &text(&found, "name"), folder)?;
            let path = text(&found, "path");
            let sent = match folder {
                true => text(&json!({ "path": at(source, Step::Box { path: path.clone() }, cx).await? }), "path"),
                false => path.clone(),
            };
            let file = fetch(source, &sent, cx).await?;
            let from = carry(target, file, cx).await?;
            if open {
                cx.update(|cx| may_open_here(source, cx))?;
            }
            let step = Step::Put { from, name: name.clone(), folder, path: place, base: into, open };
            let landed = at(target, step, cx).await?;
            let landed = landed.as_str().unwrap_or_default();
            let copied = format!("Copied {path} of {} to {landed} on {}.", names.0, names.1);
            if !open {
                return Ok(copied);
            }
            let name = uplink::place::name(Path::new(landed));
            if let (Spot::There(_), Some(home)) = (target, home) {
                let text = format!("An agent brought the project {name} to {} and opened it there: {landed}.", names.1);
                cx.update(|cx| {
                    if let Some(uplink) = uplink::uplink(cx) {
                        uplink.update(cx, |uplink, cx| uplink.tell(home, text, cx));
                    }
                });
            }
            Ok(format!("{copied} It is open there as a project: use {}.", word(&format!("{}/{name}", names.1))))
        },
        cx,
    ))
}

pub fn hand_over(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let (tab, wanted, agent) = match args {
        [tab, wanted] => (tab, wanted, None),
        [tab, wanted, agent] => (tab, wanted, Some(agent.clone())),
        _ => return Err(MOVE.into()),
    };
    let (source, id) = match crate::control::locate(caller, tab, cx)? {
        Some((key, id)) => (Spot::There(key), id),
        None => match crate::control::tab_here(caller, tab, cx) {
            Ok(id) => (Spot::Here, id),
            Err(error) => match crate::standby::find(tab) {
                Some(kept) => (Spot::There(wire::decode_key(&kept.computer).ok_or(error)?), kept.tab),
                None => return Err(error),
            },
        },
    };
    let here = Spot::Here.name(cx);
    let (name, project) = wanted.split_once('/').map_or((wanted.as_str(), None), |(name, rest)| (name, Some(rest)));
    let (target, project) = match crate::control::slug(name) == here {
        true => {
            let project = project.filter(|project| !project.is_empty());
            let found = project.map(|project| crate::control::target_project(None, Some(project), cx)).transpose()?;
            (Spot::Here, found.map(|(_, path)| path.to_string_lossy().into_owned()))
        }
        false => {
            let aim = crate::control::aim(wanted, cx)?;
            let Aim { key, raw } =
                aim.ok_or_else(|| format!("No computer {name} in the network. Run `nucli computers`."))?;
            crate::control::link(caller, key, false, cx)?;
            (Spot::There(key), Some(raw).filter(|raw| !raw.is_empty()))
        }
    };
    if source == target {
        return Err(format!("Tab {} already runs on {}.", crate::control::short(&id), target.name(cx)));
    }
    let online = source
        .key()
        .is_none_or(|key| uplink::uplink(cx).is_some_and(|uplink| uplink.read(cx).links.contains_key(&key)));
    let kept = crate::standby::find(&id);
    if !online && kept.is_none() {
        return Err(format!(
            "{} is offline and no copy of this work is here, so it cannot move before that computer is back.",
            source.name(cx)
        ));
    }
    if online && let Spot::There(key) = source {
        crate::control::link(caller, key, false, cx)?;
    }
    let old = source.key().map_or_else(|| id.clone(), |key| mirror_id(&key, &id));
    let store = store::store(cx).read(cx);
    let idea = store.workspaces.iter().filter(|state| !state.closed).find_map(|state| {
        let idea = state.nucleus.ideas.iter().find(|idea| idea.tab.as_deref() == Some(old.as_str()))?;
        Some((state.id.clone(), idea.id.clone()))
    });
    let (caller, names) = (caller.map(String::from), (source.name(cx), target.name(cx)));
    let asker = caller.clone();
    Ok(crate::control::patient(
        asker.as_deref(),
        "The task still moves. A [nucli] line tells you when it runs there. Do not move it again.",
        async move |cx| {
            let task = match (online, &kept) {
                (false, Some(kept)) => {
                    let root = kept.manifest.work.as_ref().map(|work| work.root.clone());
                    json!({ "manifest": kept.manifest, "root": root })
                }
                _ => at(source, Step::Task { tab: id.clone() }, cx).await?,
            };
            let root = text(&task, "root");
            if root.is_empty() {
                return Err(pack::UNCOMMITTED.into());
            }
            let found = at(target, Step::Repository { project, root }, cx).await?;
            if found["project"].is_null() {
                let name = text(&task["manifest"], "name");
                return Err(match &kept {
                    Some(kept) if !online => format!(
                        "{} is not open on {}, and {}, which has it, is offline. Open it on {} first, for example from its git remote, then move the task again. Its work is kept here: {}.",
                        called(&name),
                        names.1,
                        names.0,
                        names.1,
                        kept.file().display()
                    ),
                    _ => {
                        let path = text(&task, "project");
                        let from = if source == Spot::Here { path } else { format!("{}:{path}", names.0) };
                        let opens = cx.update(|cx| may_open_here(source, cx)).is_ok();
                        let (tab, agent) = (crate::control::short(&id), caller.is_some());
                        absent(Absent { name: &name, from: &from, target: &names.1, tab, agent, opens })
                    }
                });
            }
            let (file, manifest) = match online {
                true => {
                    let known: Vec<String> = serde_json::from_value(found["tips"].clone()).unwrap_or_default();
                    let step = Step::Pack { tab: id.clone(), known, unlike: None, limit: None, halts: true };
                    let packed = at(source, step, cx).await?;
                    let manifest: Manifest =
                        serde_json::from_value(packed["manifest"].clone()).map_err(|error| error.to_string())?;
                    (fetch(source, &text(&packed, "path"), cx).await?, manifest)
                }
                false => {
                    let kept = kept.ok_or(ASIDE)?;
                    let copy = passing("task.tar");
                    copy.parent().map(std::fs::create_dir_all).transpose().map_err(|error| error.to_string())?;
                    std::fs::copy(kept.file(), &copy).map_err(|error| error.to_string())?;
                    (copy, kept.manifest)
                }
            };
            let package = carry(target, file, cx).await?;
            let project = text(&found, "project");
            let title = manifest.title.clone();
            let fresh = uuid::Uuid::new_v4().to_string();
            let prompt = format!(
                "You take over the task \"{title}\" from an agent on {}. All of its work is in your folder: its commits are on your branch and what it had not committed is uncommitted here. The task and the whole conversation are in {} there: read that first, then go on where it stopped.",
                names.0,
                pack::LEFT
            );
            let tab = NewTab {
                profile: agent,
                project: Some(match target {
                    Spot::Here => project.clone(),
                    Spot::There(key) => place::path(&key, &project).to_string_lossy().into_owned(),
                }),
                title: Some(title.clone()),
                prompt: Some(prompt),
                worktree: true,
                model: manifest.model.clone(),
                effort: manifest.effort.clone(),
                idea: idea.as_ref().map(|(_, idea)| idea.clone()),
                cache: None,
                id: Some(fresh.clone()),
                package: Some(package),
                like: Some((manifest.agent.clone(), manifest.command.clone())),
            };
            let started = cx.update(|cx| crate::control::take_over(caller.as_deref(), tab, target.key(), cx))?;
            let started = crate::control::settled(started).await?;
            let line = format!("Moved from {} to {}.", names.0, names.1);
            cx.update(|cx| {
                if let Some((home, idea)) = &idea {
                    note(home, idea, &line, cx);
                }
                let fresh = target.key().map_or(fresh.clone(), |key| mirror_id(&key, &fresh));
                store::store(cx).update(cx, |store, cx| store.follow(&old, &fresh, cx));
                match source {
                    Spot::Here => stop(&id, &line, cx),
                    Spot::There(key) => {
                        let post = Post::Stop { tab: id.clone(), line: line.clone() };
                        store::store(cx).update(cx, |store, cx| {
                            store.unlead(&old, cx);
                            store.post(&wire::encode_key(&key), post, cx);
                        });
                    }
                }
            });
            let after = match online {
                true => format!("The old tab on {} is closed, its folder stays as it was.", names.0),
                false => format!(
                    "{} is off: this went on from the copy kept here, and what came after it is missing. Its tab closes once that computer is back.",
                    names.0
                ),
            };
            Ok(format!("{started} {after}"))
        },
        cx,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stand_as_one_word_in_the_steps_for_an_agent() {
        let steps = |name: &str, from: &str, target: &str, opens: bool| {
            absent(Absent { name, from, target, tab: "ab12", agent: true, opens })
        };
        let plain = steps("shop", "/work/shop", "studio", true);
        assert!(plain.contains("`nucli copy /work/shop studio:~/Projects/ --open`"), "{plain}");
        assert!(plain.contains("`nucli move ab12 studio/shop`"), "{plain}");
        let user_opens = steps("shop", "studio:/work/shop", "macbook", false);
        assert!(user_opens.contains("`nucli copy studio:/work/shop macbook:~/Projects/`"), "{user_opens}");
        assert!(user_opens.contains("ask the user to open it") && !user_opens.contains("--open"), "{user_opens}");
        let odd = steps("a shop;b", "red shed;c:/work/a shop", "studio;{touch,x}", true);
        let outside: String = odd.split('\'').step_by(2).collect();
        assert!(odd.contains("'studio;{touch,x}/a shop;b'") && !outside.contains([';', '{']), "{odd}");
        for (name, from) in [("a\nb", "/work/a"), ("a/b", "/work/a"), ("", "/work/a"), ("a", "/work/a\nb")] {
            let text = steps(name, from, "studio", true);
            assert!(!text.contains("nucli copy") && !text.contains('\n'), "{text}");
        }
        assert!(steps("a\nb", "/work/a", "studio", true).starts_with("This project is not open on studio"));
    }

    #[test]
    fn notes_keep_what_happened_on_every_computer_before() {
        let task = "Rake\n\n[nucli] idea a is assigned to you. Report.";
        let first = notes_of("a", "Rake", Some(task), "[user]\nRake", None);
        assert!(first.contains("## Task\n\nRake\n\n## Conversation") && !first.contains("assigned"), "{first}");
        let second = notes_of("b", "Rake", None, "[assistant]\nHalf done", Some(&first));
        let third = notes_of("c", "Rake", None, "[assistant]\nDone", Some(&second));
        let at = |text: &str| third.find(text).unwrap();
        assert!(at("Done") < at("Half done") && at("Half done") < at("[user]\nRake"), "{third}");
    }

    #[test]
    fn a_copy_has_the_name_that_was_asked_for() {
        for asked in ["web/notes.txt", "notes.txt", "~/notes.txt", "C:\\web\\notes.txt", "web/notes.txt/"] {
            assert_eq!(landing(asked, "notes.txt", false).as_deref(), Ok("notes.txt"), "{asked}");
            assert!(landing(asked, ".profile", false).is_err() && landing(asked, "other", true).is_err(), "{asked}");
        }
        for asked in ["", "~", "/", ".", "web/..", "~/"] {
            assert_eq!(landing(asked, "web", true).as_deref(), Ok("web"), "{asked}");
            assert!(landing(asked, "web", false).is_err() && landing(asked, ".config", true).is_err(), "{asked}");
        }
    }

    #[test]
    fn a_computer_and_a_path_are_told_apart() {
        assert_eq!(elsewhere("studio:web/a.txt"), Some(("studio", "web/a.txt")));
        assert_eq!(elsewhere("studio:"), Some(("studio", "")));
        for own in ["C:\\work", "./a:b", "/a:b", "~/a:b", "notes.txt"] {
            assert_eq!(elsewhere(own), None, "{own}");
        }
    }
}
