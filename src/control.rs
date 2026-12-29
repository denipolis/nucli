use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::StreamExt;
use futures::future::Either;
use gpui::{App, AsyncApp, Global, Keystroke};
use ring::hmac;
use serde::{Deserialize, Serialize};

use crate::agents::{self, AgentProfile, CacheTime};
use crate::cli::MAY_HAVE_RUN;
use crate::messages::{self, Message, Role, plain};
use crate::note_text::Edit;
use crate::persist::{Note, Side, Worktree};
use crate::session::{Activity, Kind, Session};
use crate::settings::{Feature, Isolate, LandWith, NucleusSettings, WorktreeSettings};
use crate::store::{self, Launcher, Store};
use crate::terminal::keys;
use crate::worktree::Made;
use crate::{paths, settings};

pub(crate) mod computers;
mod ideas;

pub use computers::{
    Aim, Guest, OFF, aim, answer as guest, brief as computers_brief, from_guest, holder_of, home, homeward, link,
    locate, named, reads as guest_reads, run_here, slug,
};

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub token: String,
    #[serde(default)]
    pub tab: Option<String>,
    pub args: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    pub text: String,
}

pub struct Control {
    address: String,
    credentials: std::sync::Arc<Credentials>,
}

impl Global for Control {}

pub type Answer = Box<dyn FnOnce() -> Result<String, String> + Send>;

thread_local! {
    static SCOPE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn scope() -> Option<String> {
    SCOPE.with(|scope| scope.borrow().clone())
}

pub fn user(workspace: &str, args: Vec<String>, cx: &mut App) -> gpui::Task<Result<String, String>> {
    SCOPE.with(|scope| *scope.borrow_mut() = Some(workspace.to_string()));
    let answer = handle(Request { token: String::new(), tab: None, args }, cx);
    SCOPE.with(|scope| *scope.borrow_mut() = None);
    cx.background_executor().spawn(settled(answer))
}

struct Credentials {
    user: String,
    tabs: hmac::Key,
}

impl Credentials {
    fn new() -> Self {
        Self {
            user: uuid::Uuid::new_v4().simple().to_string(),
            tabs: hmac::Key::new(hmac::HMAC_SHA256, uuid::Uuid::new_v4().as_bytes()),
        }
    }

    fn tab_token(&self, tab: &str) -> String {
        URL_SAFE_NO_PAD.encode(hmac::sign(&self.tabs, tab.as_bytes()).as_ref())
    }

    fn allows(&self, request: &Request) -> bool {
        match request.tab.as_deref() {
            Some(tab) => URL_SAFE_NO_PAD
                .decode(&request.token)
                .is_ok_and(|token| hmac::verify(&self.tabs, tab.as_bytes(), &token).is_ok()),
            None => request.token == self.user,
        }
    }
}

struct Call {
    request: Request,
    reply: std::sync::mpsc::Sender<Answer>,
}

pub fn file() -> PathBuf {
    paths::data_dir().join("control.json")
}

pub fn variables(tab: &str, cx: &App) -> Vec<(String, String)> {
    let Some(control) = cx.try_global::<Control>() else { return Vec::new() };
    vec![
        ("NUCLI_ADDRESS".into(), control.address.clone()),
        ("NUCLI_TOKEN".into(), control.credentials.tab_token(tab)),
        ("NUCLI_TAB".into(), tab.into()),
    ]
}

pub fn start(cx: &mut App) {
    if cx.has_global::<Control>() {
        return;
    }
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else { return };
    let Ok(address) = listener.local_addr().map(|address| address.to_string()) else { return };
    let credentials = std::sync::Arc::new(Credentials::new());
    let json = serde_json::json!({ "address": address, "token": credentials.user });
    if let Err(error) = nucli_core::uplink::devices::write_private(&file(), format!("{json}\n").as_bytes()) {
        eprintln!("control: {error}");
    }
    cx.set_global(Control { address, credentials: credentials.clone() });
    let (calls, mut incoming) = futures::channel::mpsc::unbounded::<Call>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (calls, credentials) = (calls.clone(), credentials.clone());
            std::thread::spawn(move || serve(stream, &credentials, calls));
        }
    });
    cx.spawn(async move |cx| {
        while let Some(call) = incoming.next().await {
            let answer = cx.update(|cx| handle(call.request, cx));
            let _ = call.reply.send(answer);
        }
    })
    .detach();
}

fn serve(stream: TcpStream, credentials: &Credentials, calls: futures::channel::mpsc::UnboundedSender<Call>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut line = String::new();
    if BufReader::new(stream.take(4 << 20)).read_line(&mut line).is_err() {
        return;
    }
    let reply = match serde_json::from_str::<Request>(&line) {
        Ok(request) if credentials.allows(&request) => {
            let (reply, answer) = std::sync::mpsc::channel();
            let _ = calls.unbounded_send(Call { request, reply });
            match answer.recv_timeout(Duration::from_secs(30)) {
                Ok(answer) => answer(),
                Err(_) => Err(format!("Nucli did not answer in 30 seconds. {MAY_HAVE_RUN}")),
            }
        }
        Ok(_) => Err("Wrong token.".into()),
        Err(error) => Err(format!("Bad request: {error}")),
    };
    let reply = match reply {
        Ok(text) => Reply { ok: true, text },
        Err(text) => Reply { ok: false, text },
    };
    if let Ok(json) = serde_json::to_string(&reply) {
        let _ = writeln!(writer, "{json}");
    }
}

#[cfg(test)]
pub fn as_caller(caller: &str, command: &str, args: &[String], cx: &mut App) -> Answer {
    run(Some(caller), command, args, cx)
}

#[cfg(test)]
pub fn as_routed(caller: &str, args: &[String], cx: &mut App) -> Option<Answer> {
    computers::route(Some(caller), &args[0], &args[1..], cx)
}

fn seen(caller: Option<&str>, command: &str, args: &[String], cx: &mut App) {
    if !matches!(command, "read" | "screen" | "close") {
        return;
    }
    let (Some(caller), Ok(target)) = (caller, find(caller, args.first(), cx)) else { return };
    let id = short(&target.read(cx).id).to_string();
    if let Some(session) = store::store(cx).read(cx).sessions.get(caller).cloned() {
        session.update(cx, |session, _| session.inbox.retain(|line| !stale(line, &id, command)));
    }
    if command == "read" {
        target.update(cx, |target, _| {
            if target.activity == Activity::Idle && !target.background {
                target.owed = None;
            }
        });
    }
}

fn stale(line: &str, id: &str, command: &str) -> bool {
    line.starts_with(&format!("[nucli] tab {id} "))
        && (command == "close"
            || line.contains(&format!("`nucli {command} {id}`"))
            || command == "read"
                && line.contains(crate::nucleus::report::MARK)
                && !line.contains(&format!("`nucli screen {id}`")))
}

fn done(result: Result<String, String>) -> Answer {
    Box::new(move || result)
}

fn later(run: impl AsyncFnOnce(&mut AsyncApp) -> Result<String, String> + 'static, cx: &mut App) -> Answer {
    let (sender, receiver) = futures::channel::oneshot::channel();
    cx.spawn(async move |cx| {
        let _ = sender.send(run(cx).await);
    })
    .detach();
    Box::new(move || futures::executor::block_on(receiver).unwrap_or_else(|_| Err("Nucli did not answer.".into())))
}

pub async fn settled(answer: Answer) -> Result<String, String> {
    let (tell, told) = futures::channel::oneshot::channel();
    std::thread::spawn(move || tell.send(answer()));
    told.await.unwrap_or_else(|_| Err("Nucli did not answer.".into()))
}

fn handle(request: Request, cx: &mut App) -> Answer {
    let launching = request.tab.is_none() && request.args.first().is_some_and(|command| command == "launch");
    if launching && crate::instance::is_leaving() {
        return done(Err(crate::instance::QUITTING.into()));
    }
    if !cx.has_global::<store::StoreHandle>() {
        return done(if launching {
            cx.activate(true);
            Ok(String::new())
        } else {
            Err("Nucli is still setting up.".into())
        });
    }
    let store = store::store(cx);
    let caller = request.tab.as_deref();
    if caller.is_some_and(|tab| !store.read(cx).sessions.contains_key(tab)) {
        return done(Err("The calling tab is gone.".into()));
    }
    let mut args = request.args.into_iter();
    let command = args.next().unwrap_or_default();
    let args: Vec<String> = args.collect();
    if command != "idea" || args.first().is_none_or(|word| word != "ask") {
        return dispatch(caller, &command, args, cx);
    }
    let (args, wanted) = match crate::kept::asked(&args) {
        Ok(asked) => asked,
        Err(reason) => return done(Err(reason)),
    };
    if wanted.is_empty() {
        return dispatch(caller, &command, args, cx);
    }
    let caller = request.tab.clone();
    later(
        async move |cx| {
            let files = cx.background_executor().spawn(async move { crate::kept::keep_all(wanted) }).await?;
            let args = crate::kept::joined(args, files, None);
            let answer = cx.update(|cx| dispatch(caller.as_deref(), &command, args, cx));
            settled(answer).await
        },
        cx,
    )
}

fn dispatch(caller: Option<&str>, command: &str, args: Vec<String>, cx: &mut App) -> Answer {
    let store = store::store(cx);
    if let Some(tab) = caller
        && store.read(cx).session(tab).is_some_and(|session| session.read(cx).idea_fork)
    {
        return done(match command {
            "help" => Ok(ideas::FORK_HELP.into()),
            "idea" => ideas::fork(tab, &args, cx),
            _ => Err("Idea chat can only use scoped idea commands.".into()),
        });
    }
    if let Some(answer) = caller.and_then(|tab| homeward(tab, command, &args, cx)) {
        return answer;
    }
    seen(caller, command, &args, cx);
    computers::route(caller, command, &args, cx).unwrap_or_else(|| run(caller, command, &args, cx))
}

fn run(caller: Option<&str>, command: &str, args: &[String], cx: &mut App) -> Answer {
    if let Some(reason) = nucleus_settings(caller, cx).and_then(|nucleus| switched_off(command, &nucleus)) {
        return done(Err(reason.into()));
    }
    match command {
        "launch" if caller.is_none() => {
            cx.activate(true);
            crate::open_folders(args.iter().map(std::path::PathBuf::from).collect(), cx);
            done(Ok(String::new()))
        }
        "help" => done(help(caller, args, cx)),
        "tabs" => done(Ok(tabs(caller, cx))),
        "projects" => done(Ok(projects(caller, cx))),
        "agents" => {
            crate::models::ensure(crate::models::HOUR, cx);
            done(Ok(profiles(caller, cx)))
        }
        "read" => read(caller, args, cx),
        "screen" => done(screen(caller, args, cx)),
        "send" => send(caller, args, cx).unwrap_or_else(|error| done(Err(error))),
        "keys" => done(press(caller, args, cx)),
        "new" => new(caller, args, cx).unwrap_or_else(|error| done(Err(error))),
        "land" => land(caller, args, cx).unwrap_or_else(|error| done(Err(error))),
        "close" => done(close(caller, args, cx)),
        "review" => done(review(caller, args, cx)),
        "open" => done(open(caller, args, cx)),
        "note" => done(note(caller, args, cx)),
        "notes" => done(notes(caller, cx)),
        "idea" => done(ideas::handle(caller, args, cx)),
        _ => done(Err(format!("nucli: unknown command \"{command}\". Run `nucli help`."))),
    }
}

fn help(caller: Option<&str>, args: &[String], cx: &App) -> Result<String, String> {
    let nucleus = nucleus_settings(caller, cx);
    if args.first().is_some_and(|topic| topic == crate::nucleus::skills::VISUALIZATION) {
        return Ok(crate::nucleus::skills::visualization_help(args.get(1).is_some_and(|arg| arg == "examples")));
    }
    let Some(topic) = args.first() else {
        let mut text = reference(nucleus.as_ref());
        if computers::any(cx) {
            text.push_str(computers::HELP);
        }
        if let Some(nucleus) = &nucleus {
            text.push_str(&crate::nucleus::skills::index(nucleus));
        }
        return Ok(text);
    };
    nucleus
        .and_then(|nucleus| crate::nucleus::skills::topic(topic, &nucleus))
        .ok_or_else(|| format!("No help topic \"{topic}\". Run `nucli help`."))
}

fn nucleus_settings(caller: Option<&str>, cx: &App) -> Option<NucleusSettings> {
    let workspace = store::store(cx).read(cx).nucleus_of(caller?)?.id.clone();
    Some(settings::of(cx, &workspace).nucleus.clone())
}

pub fn may_open(caller: Option<&str>, cx: &App) -> Result<(), String> {
    let off = nucleus_settings(caller, cx).and_then(|nucleus| switched_off("open", &nucleus));
    off.map_or(Ok(()), |reason| Err(reason.into()))
}

fn switched_off(command: &str, nucleus: &NucleusSettings) -> Option<&'static str> {
    let off = |feature| !nucleus.on(feature);
    match command {
        "open" if off(Feature::OpenProjects) => {
            Some("Adding projects is off for the Nucleus (Settings › Nucleus): ask the user to add the folder.")
        }
        "land" if off(Feature::Land) => {
            Some("Landing is off for the Nucleus (Settings › Nucleus): tell the user the branch is ready to land.")
        }
        "review" if off(Feature::Reviews) => {
            Some("Reviews are off for the Nucleus (Settings › Nucleus): tell the user in the chat what is ready.")
        }
        _ => None,
    }
}

const SWITCHED_COMMANDS: [(Feature, &str); 3] =
    [(Feature::OpenProjects, "  nucli open "), (Feature::Land, "  nucli land "), (Feature::Reviews, "  nucli review ")];

pub fn reference(nucleus: Option<&NucleusSettings>) -> String {
    let off: Vec<&str> = SWITCHED_COMMANDS
        .iter()
        .filter(|(feature, _)| nucleus.is_some_and(|nucleus| !nucleus.on(*feature)))
        .map(|(_, start)| *start)
        .collect();
    let mut skip = false;
    HELP.trim_start()
        .lines()
        .filter(|line| {
            if line.starts_with("  nucli ") {
                skip = off.iter().any(|start| line.starts_with(start));
            } else if !line.starts_with("    ") {
                skip = false;
            }
            !skip
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

pub const HELP: &str = "
nucli controls Nucli, the terminal this tab runs in.

  nucli help nucli-visualization          draw charts, diagrams, tables, mockups and media in chat

Tabs are named by the 8 character id that `nucli tabs` prints; any unique prefix works.

  nucli tabs                              tabs you can reach: id, kind, program, agent profile,
                                          status, title; (branch <name>) marks a tab in a worktree
                                          of its own, (nucleus) the tabs the Nucleus started or
                                          messaged, which report to it, (subagent of <id>) a
                                          subagent of that tab, shown as a tab of its own
  nucli projects                          open projects and their uncommitted changes
  nucli agents                            agent profiles that `nucli new` can start, with the usage
                                          limits a running tab of the profile reports and the
                                          levels --effort takes (for the Nucleus also its default,
                                          allowlists and reported models)
  nucli new [<agent>] [-p <project>] [--title <title>] [--idea <idea>] [--worktree] [--model <model>]
            [--effort <level>] [--cache <time>] [prompt]
                                          start an agent tab, with a first prompt if given; without
                                          <agent> the Nucleus starts its default agent
                                          (- reads the prompt from stdin); --title titles its
                                          task idea (the Nucleus only); --idea puts it on an idea
                                          instead of a new one; --worktree starts it in a
                                          new git worktree in <project>/.worktrees, on a new branch
                                          named after the title (or the tab id); --model picks the
                                          agent's model where its CLI takes one; --effort picks how
                                          hard this agent thinks, one of the levels in `nucli agents`,
                                          else its profile decides; --cache 1h+heartbeat
                                          keeps a Claude agent's cache over long waits, unless the
                                          user chose a cache time (the Nucleus only)
  nucli land <tab>                        put the commits of a --worktree tab on the project's
                                          current branch (rebased, as a merge or squashed, as the
                                          user chose in Settings), then close the tab and remove
                                          its worktree and branch; refused on conflicts and
                                          uncommitted changes, never pushes (the Nucleus only)
  nucli read <tab> [count]                the agent's last turn, or its last <count> messages;
                                          the last message comes in full, earlier long ones are cut
  nucli screen <tab>                      what the tab shows right now
  nucli send <tab> <text>                 type a message into the tab and press enter
                                          (- reads the text from stdin); refused while the tab
                                          shows a question, menu or dialog; says whether the
                                          message reached the agent's conversation (not checked
                                          for / and ! commands); a subagent tab cannot be typed
                                          into, so the message goes to its parent agent with a
                                          mention of the subagent, and the reply says so
  nucli keys <tab> <key>...               press keys: enter, escape, up, down, tab, space, y, 1, ctrl-c
  nucli close <tab>                       close a tab
  nucli review [-p <project>] [--check <reported check>]... [--option <next step>]... <note> [file...]
                                          review uncommitted changes (all, or these files); --check reports
                                          what was run and its result; --option suggests a next step
  nucli open <folder>                     add a folder to the workspace as a project (the Nucleus only)
  nucli note <name> [--title <title>] [--changes <project>] [--left|--right]
             [--color <color>] [text]     show a note to the user beside the Nucleus chat, or update it
                                          (\\n starts a new line, - reads the text from stdin;
                                          the Nucleus only); notes hold free text, not tracked work
  nucli note <name> --done <item>         check a line of the note's text, named by its text or prefix
  nucli note <name> --add <item> [--group <group>]
                                          add a line at the end of the note, or of its ## <group>
  nucli note <name> --move <item> --group <group>
                                          move a line and the lines under it to the end of a group
  nucli note <name> --remove <item>       remove a line and the lines under it
  nucli note rm <name>... | --all         remove notes; a card of an idea is hidden and its idea stays
  nucli notes                             the notes, with their text
  nucli idea help                         track all work as ideas: the plan, pieces of work, steps, statuses,
                                          checks, agents, questions and results

Statuses: working, waiting (asks for permission or input), limited until <time> (hit its usage limit; Nucli tells
it to continue soon after the reset), offline (its computer is off or out of reach), failed (an error cut its turn before the end, and it stands still until
something makes it go on; `nucli read` shows the error), background (its turn ended while background shells, monitors or agents
still run; it reported finished, and reports again if one wakes it), idle, done (finished and not seen yet), exited.
";

pub fn short(id: &str) -> &str {
    let id = crate::uplink::plain_id(id);
    &id[..id.len().min(8)]
}

pub fn status(session: &Session) -> String {
    let word = match (session.exit, session.activity, session.limited_until()) {
        (Some(_), ..) => "exited",
        _ if session.is_offline() => "offline",
        (_, Activity::Working, _) => "working",
        (_, Activity::Waiting, _) => "waiting",
        _ if session.failed().is_some() => "failed",
        (_, _, Some(at)) => return crate::limit::status(at),
        _ if session.background => "background",
        _ if session.attention => "done",
        _ => "idle",
    };
    word.into()
}

struct Place {
    workspace: String,
    project: PathBuf,
    nucleus: bool,
}

fn caller_place(workspaces: &[crate::store::Workspace], caller: &str) -> Option<Place> {
    workspaces.iter().find_map(|workspace| {
        let place = |project: PathBuf, nucleus: bool| Place { workspace: workspace.id.clone(), project, nucleus };
        if workspace.nucleus.tab.as_deref() == Some(caller) {
            return Some(place(PathBuf::new(), true));
        }
        workspace.project_of(caller).map(|project| place(project.path.clone(), false))
    })
}

fn is_nucleus(caller: Option<&str>, cx: &App) -> bool {
    caller.is_some_and(|caller| store::store(cx).read(cx).nucleus_of(caller).is_some())
}

fn reachable(store: &Store, caller: Option<&str>) -> Vec<Place> {
    let own = caller.and_then(|caller| caller_place(&store.workspaces, caller));
    let whole = |workspace: &crate::store::Workspace| -> Vec<Place> {
        workspace
            .all_projects()
            .map(|project| Place { workspace: workspace.id.clone(), project: project.path.clone(), nucleus: false })
            .collect()
    };
    match own {
        Some(place) if place.nucleus => store.workspace(&place.workspace).map(whole).unwrap_or_default(),
        Some(place) => vec![place],
        None if caller.is_some() && !computers::is_guest(caller) => Vec::new(),
        None => {
            let scope = scope();
            let open = |workspace: &&crate::store::Workspace| {
                !workspace.closed && scope.as_ref().is_none_or(|scope| *scope == workspace.id)
            };
            store.workspaces.iter().filter(open).flat_map(whole).collect()
        }
    }
}

fn reachable_tabs(store: &Store, caller: Option<&str>) -> Vec<String> {
    let nuclei = store.workspaces.iter().filter(|_| computers::is_guest(caller)).filter(|state| !state.closed);
    reachable(store, caller)
        .iter()
        .filter_map(|place| store.workspace(&place.workspace)?.project(&place.project))
        .flat_map(|project| project.tabs.iter().cloned())
        .chain(nuclei.filter_map(|state| state.nucleus.tab.clone()))
        .collect()
}

fn find(caller: Option<&str>, query: Option<&String>, cx: &App) -> Result<gpui::Entity<Session>, String> {
    let query = query.ok_or("Name a tab: run `nucli tabs` for the ids.")?;
    let store = store::store(cx).read(cx);
    let mut tabs = reachable_tabs(store, caller);
    tabs.retain(|tab| computers::sees_tab(caller, tab, cx));
    let id = find_tab_id(&tabs, query)?;
    store.session(id).cloned().ok_or_else(|| format!("Tab {query} is gone."))
}

fn find_tab_id<'a>(tabs: impl IntoIterator<Item = &'a String>, query: &str) -> Result<&'a str, String> {
    let plain = crate::uplink::plain_id;
    let hits: Vec<&String> = tabs.into_iter().filter(|id| plain(id).starts_with(plain(query))).collect();
    match hits.as_slice() {
        [id] => Ok(id),
        [] => Err(format!("No tab {query} here. Run `nucli tabs`.")),
        _ => Err(format!("{query} matches several tabs; give more characters.")),
    }
}

fn kind_label(session: &Session) -> &'static str {
    match session.kind {
        Kind::Agent => "agent",
        _ if session.running_agent.is_some() => "agent",
        _ => "shell",
    }
}

fn program(session: &Session) -> String {
    session
        .running_agent
        .clone()
        .or(session.agent_label().map(String::from))
        .or(session.foreground.clone())
        .or(session.shell.as_deref().map(agents::command_name))
        .unwrap_or_else(|| if session.remote.is_some() { "shell".into() } else { String::new() })
}

fn tab_row(caller: Option<&str>, session: &Session) -> String {
    let you = if caller == Some(session.id.as_str()) { " (you)" } else { "" };
    let nucleus = if session.supervised { " (nucleus)" } else { "" };
    let sub =
        session.subagent.as_ref().map(|link| format!(" (subagent of {})", short(&link.parent))).unwrap_or_default();
    let branch = session.own_branch().map(|branch| format!(" (branch {branch})")).unwrap_or_default();
    format!(
        "  {}  {:<6} {:<10} {:<14} {:<10} {}{branch}{nucleus}{sub}{you}",
        short(&session.id),
        kind_label(session),
        program(session),
        session.agent_label().unwrap_or("-"),
        status(session),
        session.display_title()
    )
}

fn tabs(caller: Option<&str>, cx: &App) -> String {
    let store = store::store(cx).read(cx);
    let mut lines = Vec::new();
    for place in reachable(store, caller) {
        let Some(project) = store.workspace(&place.workspace).and_then(|workspace| workspace.project(&place.project))
        else {
            continue;
        };
        if !computers::sees_project(caller, project, cx) {
            continue;
        }
        let rows: Vec<String> = project
            .tabs
            .iter()
            .filter(|tab| computers::sees_tab(caller, tab, cx))
            .filter_map(|id| store.session(id))
            .map(|session| {
                let (row, remote) = (tab_row(caller, session.read(cx)), session.read(cx).remote.as_ref());
                match remote.filter(|_| project.is_scratch()) {
                    Some(remote) => format!("{row} (on {})", slug(&remote.device)),
                    None => row,
                }
            })
            .collect();
        if rows.is_empty() && project.is_scratch() {
            continue;
        }
        lines.push(if project.is_scratch() { "no project".to_string() } else { computers::place(project, cx) });
        if rows.is_empty() {
            lines.push("  no tabs".into());
        }
        lines.extend(rows);
    }
    for state in store.workspaces.iter().filter(|state| computers::is_guest(caller) && !state.closed) {
        let tab = state.nucleus.tab.as_ref().filter(|tab| computers::sees_tab(caller, tab, cx));
        if let Some(session) = tab.and_then(|tab| store.session(tab)) {
            lines.push(format!("the Nucleus of {}", state.name));
            lines.push(tab_row(caller, session.read(cx)));
        }
    }
    if lines.is_empty() {
        lines.push("No tabs.".into());
    }
    lines.extend(computers::others(caller, cx));
    lines.join("\n")
}

fn projects(caller: Option<&str>, cx: &App) -> String {
    let store = store::store(cx).read(cx);
    let lines: Vec<String> = reachable(store, caller)
        .iter()
        .filter(|place| !place.project.as_os_str().is_empty())
        .filter_map(|place| {
            let project = store.workspace(&place.workspace)?.project(&place.project)?;
            let project = Some(project).filter(|project| computers::sees_project(caller, project, cx))?;
            let changes = store
                .diffstats
                .get(&project.path)
                .filter(|stat| stat.added + stat.removed > 0)
                .map(|stat| format!(" · {} files +{} -{}", stat.files, stat.added, stat.removed))
                .unwrap_or_default();
            Some(match project.away() {
                Some(_) => format!("{}{changes}", computers::place(project, cx)),
                None => format!("{} · {}{changes}", project.display_name(), project.path.display()),
            })
        })
        .collect();
    if lines.is_empty() { "No projects.".into() } else { lines.join("\n") }
}

fn nucleus_agents(caller: Option<&str>, cx: &App) -> Option<crate::nucleus::Agents> {
    let workspace = store::store(cx).read(cx).nucleus_of(caller?)?.id.clone();
    crate::nucleus::agents_of(&workspace, cx)
}

fn agent_line(profile: &AgentProfile, tags: &[String], limits: &str) -> String {
    let tags = if tags.is_empty() { String::new() } else { format!(" · {}", tags.join(", ")) };
    format!("{:<16} {}{tags}{limits}", profile.name, profile.summary())
}

const REPORTED: usize = 40;

fn reported_models(
    models: &[nucli_core::chips::Entry],
    allowed: Option<&Vec<String>>,
    effort: impl Fn(&str) -> Option<String>,
) -> String {
    let models: Vec<_> = models
        .iter()
        .filter(|model| allowed.is_none_or(|allowed| allowed.contains(&model.name)))
        .map(|model| {
            let about = (!model.description.is_empty()).then(|| format!("{:?}", model.description));
            let details: Vec<_> = about.into_iter().chain(effort(&model.name)).collect();
            match details.is_empty() {
                true => format!("{:?}", model.name),
                false => format!("{:?} ({})", model.name, details.join(", ")),
            }
        })
        .collect();
    let more = match models.len().saturating_sub(REPORTED) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let models = &models[..models.len().min(REPORTED)];
    if models.is_empty() { String::new() } else { format!(" · reported models {}{more}", models.join(", ")) }
}

fn effort_note(usual: &[String], levels: &[String]) -> Option<String> {
    let more: Vec<_> = levels.iter().filter(|level| !usual.contains(level)).cloned().collect();
    match (levels.is_empty(), usual.iter().all(|level| levels.contains(level))) {
        (true, _) => (!usual.is_empty()).then(|| "no effort".into()),
        (_, true) => (!more.is_empty()).then(|| format!("effort also {}", more.join(", "))),
        _ => Some(format!("effort only {}", levels.join(", "))),
    }
}

fn settings_for<'a>(caller: Option<&str>, cx: &'a App) -> &'a settings::Settings {
    let store = store::store(cx).read(cx);
    match caller.and_then(|caller| store.nucleus_of(caller).or_else(|| store.workspace_of(caller))) {
        Some(workspace) => settings::of(cx, &workspace.id),
        None => settings::get(cx),
    }
}

fn turned_off(name: &str) -> String {
    format!("{name} is off (Settings › Agents): pick another agent from `nucli agents`, or ask the user to turn it on.")
}

fn profiles(caller: Option<&str>, cx: &App) -> String {
    let nucleus = nucleus_agents(caller, cx);
    let store = store::store(cx).read(cx);
    let nucleus_caller = nucleus.is_some();
    let mut lines: Vec<String> = settings_for(caller, cx)
        .offered()
        .map(|profile| {
            let tabs = store.sessions.values().map(|session| session.read(cx)).filter(|session| {
                session.profile.as_deref() == Some(profile.id.as_str())
                    && (!nucleus_caller || (session.remote.is_none() && session.is_running()))
            });
            let limits = tabs
                .clone()
                .filter_map(|session| session.agent_info.as_ref())
                .find(|info| !info.limits.is_empty())
                .map(|info| {
                    let text: Vec<_> =
                        info.limits.iter().map(|limit| format!("{} {}%", limit.label(), limit.current())).collect();
                    let label = if nucleus_caller { "usage " } else { "" };
                    format!(" · {label}{}", text.join(" "))
                })
                .unwrap_or_default();
            let tags = nucleus.as_ref().map(|agents| agents.tags(&profile.id)).unwrap_or_default();
            let mut line = agent_line(profile, &tags, &limits);
            let models = crate::models::of(profile, cx);
            let efforts = crate::models::efforts(profile, None, models);
            if !efforts.is_empty() {
                line.push_str(&format!(" · effort {}", efforts.join(", ")));
            }
            if let Some(agents) = nucleus.as_ref().filter(|agents| agents.allows(&profile.id)) {
                if let Some(at) = tabs.clone().filter_map(Session::limited_until).max() {
                    line.push_str(&format!(" · tab {}", crate::limit::status(at)));
                }
                if profile.kind().and_then(|kind| kind.model_flag()).is_some() {
                    let allowed = agents.models_of(&profile.id);
                    let listed = crate::models::entries(models, allowed.is_none());
                    let running = || tabs.filter_map(|session| session.agent_info.as_ref()).map(|info| &info.models);
                    let listed = if listed.is_empty() {
                        running().find(|models| !models.is_empty()).cloned().unwrap_or_default()
                    } else {
                        listed
                    };
                    line.push_str(&reported_models(&listed, allowed, |model| {
                        effort_note(&efforts, &crate::models::efforts(profile, Some(model), models))
                    }));
                }
            }
            line
        })
        .collect();
    if let Some(default) = nucleus.as_ref().and_then(|agents| agents.default.as_ref()) {
        let default = settings::get(cx).agent_name(default);
        lines.push(format!("Default when no profile is specified: {default}."));
    }
    let most = nucleus_settings(caller, cx).map_or(0, |nucleus| nucleus.max_agents);
    if let Some(workspace) = caller.filter(|_| most > 0).and_then(|caller| store.nucleus_of(caller)) {
        let running = reporting(&workspace.id, cx).len();
        lines.push(format!("Agents at the same time: {running} of at most {most}."));
    }
    lines.join("\n")
}

fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}… ({} more characters)", &text[..end], text[end..].chars().count()),
        None => text.to_string(),
    }
}

pub fn told(messages: &[Message]) -> String {
    render(messages)
}

pub fn tab_here(caller: Option<&str>, tab: &str, cx: &App) -> Result<String, String> {
    find(caller, Some(&tab.to_string()), cx).map(|session| session.read(cx).id.clone())
}

fn render(messages: &[Message]) -> String {
    let last = messages.iter().rposition(|message| message.role != Role::Tool);
    let mut lines = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let limit = |limit: usize| if Some(index) == last { usize::MAX } else { limit };
        match message.role {
            Role::User => {
                lines.push(format!("[user]\n{}", clip(&message.text, limit(2000))));
                if !message.output.is_empty() {
                    lines.push(format!("[output]\n{}", clip(&plain(&message.output), limit(4000))));
                }
            }
            Role::Assistant => lines.push(format!("[assistant]\n{}", clip(&message.text, limit(4000)))),
            Role::Tool => lines.extend(message.text.lines().map(|line| format!("  $ {}", clip(line, 160)))),
        }
    }
    lines.join("\n")
}

fn last_turn(messages: Vec<Message>, count: Option<usize>) -> Vec<Message> {
    let start = match count {
        Some(count) => messages.len().saturating_sub(count),
        None => messages.iter().rposition(|message| message.role == Role::User).unwrap_or(0),
    };
    messages[start..].to_vec()
}

fn read(caller: Option<&str>, args: &[String], cx: &App) -> Answer {
    let entity = match find(caller, args.first(), cx) {
        Ok(entity) => entity,
        Err(error) => return done(Err(error)),
    };
    let count = args.get(1).and_then(|count| count.parse::<usize>().ok());
    let session = entity.read(cx);
    let header =
        format!("{} · {} · {} · {}", short(&session.id), program(session), status(session), session.display_title());
    let transcript = session
        .agent_info
        .as_ref()
        .and_then(|info| Some((info.transcript.clone()?, crate::agent_info::format(&info.agent)?)));
    let fallback = session.terminal.text(80);
    Box::new(move || {
        let body = match transcript {
            Some((path, format)) => {
                let messages = last_turn(messages::read(&path, format), count);
                if messages.is_empty() { "(no messages yet)".to_string() } else { render(&messages) }
            }
            None => fallback,
        };
        Ok(format!("{header}\n{body}"))
    })
}

fn screen(caller: Option<&str>, args: &[String], cx: &App) -> Result<String, String> {
    let entity = find(caller, args.first(), cx)?;
    let mut lines = entity.read(cx).terminal.screen_lines();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    Ok(lines.join("\n"))
}

fn text_argument(args: &[String]) -> Result<String, String> {
    let text = args.join(" ");
    if text.trim().is_empty() { Err("Nothing to send.".into()) } else { Ok(text) }
}

fn reached(messages: &[Message], known: usize, sent: &crate::chat::Sent) -> bool {
    messages.iter().filter(|message| message.role == Role::User).skip(known).any(|message| sent.taken_by(message))
}

fn checks_delivery(text: &str) -> bool {
    crate::messages::command(text).is_none()
}

fn user_count(messages: &[Message]) -> usize {
    messages.iter().filter(|message| message.role == Role::User).count()
}

fn check_send_limit(
    id: &str,
    limit: Option<crate::limit::Limited>,
    now: std::time::SystemTime,
    grace: std::time::Duration,
) -> Result<(), String> {
    match crate::limit::active_reset(limit, now, grace) {
        Some(reset) => Err(format!("Tab {id} is {}.", crate::limit::status(reset))),
        None => Ok(()),
    }
}

fn send(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let entity = find(caller, args.first(), cx)?;
    let text = text_argument(args.get(1..).unwrap_or_default())?;
    let session = entity.read(cx);
    let id = short(&session.id).to_string();
    if Some(session.id.as_str()) == caller {
        return Err("That is your own tab.".into());
    }
    if session.subagent.is_some() {
        let full = session.id.clone();
        let parent = store::store(cx).update(cx, |store, cx| store.tell_parent(&full, &text, cx));
        let Some(parent) = parent else { return Err(format!("The parent agent of tab {id} is gone.")) };
        let reply = format!(
            "Tab {id} is a subagent and cannot be typed into: the message went to its parent agent {} with a mention of the subagent.",
            short(&parent)
        );
        return Ok(Box::new(move || Ok(reply)));
    }
    if session.exit.is_some() {
        return Err(format!("Tab {id} has exited."));
    }
    check_send_limit(&id, session.limit, std::time::SystemTime::now(), session.limit_grace)?;
    let agent = session.kind == Kind::Agent || session.running_agent.is_some();
    if session.activity == Activity::Waiting || agent && session.asked(&session.terminal.screen_lines()).is_some() {
        return Err(format!(
            "Tab {id} shows a question, menu or dialog, which would take the message as keys. Look at it with `nucli screen {id}` and answer with `nucli keys {id} <key>...`."
        ));
    }
    let working = session.activity == Activity::Working;
    let transcript = session
        .agent_info
        .as_ref()
        .and_then(|info| Some((info.transcript.clone()?, crate::agent_info::format(&info.agent)?)));
    let codex = transcript.as_ref().and_then(|(_, format)| {
        (*format == crate::transcript::Format::Codex)
            .then(|| (user_count(&session.chat.messages), crate::terminal::now_ms()))
    });
    let guest = computers::led_by(caller);
    let supervised = is_nucleus(caller, cx);
    let noted = transcript.is_some() && checks_delivery(&text);
    let own = text.clone();
    let text = entity.update(cx, |session, cx| {
        session.supervised |= supervised;
        session.guest = guest.or(session.guest.take());
        let text = session.with_reactions(&text, cx);
        if noted {
            session.chat.note(&text);
        }
        session.type_message(&text, cx);
        text
    });
    let typing = entity.read(cx).typing.watch();
    let (target, by) = (entity.read(cx).id.clone(), ideas::actor(caller, cx));
    store::store(cx).update(cx, |store, cx| crate::ideas::log_message(store, &target, by, &own, cx));
    Ok(Box::new(move || {
        if !checks_delivery(&text) {
            return Ok(format!(
                "Typed into {id}; a command stays out of its conversation, so delivery is not checked."
            ));
        }
        let Some((path, format)) = transcript else {
            return Ok(format!("Typed into {id}; its conversation is unknown, so delivery is not checked."));
        };
        let (known, sent) = match codex {
            Some((known, at)) => {
                let mut sent = crate::chat::Sent::for_codex(&text, true);
                sent.at = at;
                (known, sent)
            }
            None => (user_count(&messages::read(&path, format)), crate::chat::Sent::new(&text)),
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(250));
            if reached(&messages::read(&path, format), known, &sent) {
                return Ok(format!("Sent to {id}: the message is in its conversation."));
            }
        }
        match working {
            true => Ok(format!(
                "Typed into {id} while it works: the message is not in its conversation yet and waits in its queue. Check it later with `nucli read {id}`."
            )),
            false if typing.strong_count() > 1 => Ok(format!(
                "Typed into {id}, which has not reacted yet: Nucli enters the message as soon as it does. Do not send it again, check it later with `nucli read {id}`."
            )),
            false => Err(format!(
                "The message did not reach {id}: it is not in its conversation after 5 seconds. Look at the tab with `nucli screen {id}`."
            )),
        }
    }))
}

fn key_bytes(
    key: &str,
    mode: alacritty_terminal::term::TermMode,
    os: gpui::OperatingSystem,
) -> Result<Vec<u8>, String> {
    let name = match key.to_lowercase().as_str() {
        "esc" => "escape".to_string(),
        "return" => "enter".to_string(),
        other => other.to_string(),
    };
    let Ok(keystroke) = Keystroke::parse_with_os(&name, os) else { return Err(format!("Unknown key \"{key}\".")) };
    if let Some(bytes) = keys::encode(&keystroke, mode, false) {
        return Ok(bytes);
    }
    if keystroke.modifiers.number_of_modifiers() == 0 && keystroke.key.chars().count() == 1 {
        return Ok(keystroke.key.clone().into_bytes());
    }
    if keystroke.key == "space" {
        return Ok(b" ".to_vec());
    }
    Err(format!("Unknown key \"{key}\"."))
}

fn press(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let entity = find(caller, args.first(), cx)?;
    let names = args.get(1..).unwrap_or_default();
    if names.is_empty() {
        return Err("Name the keys to press.".into());
    }
    let (mode, os) = (entity.read(cx).terminal.mode(), cx.platform_info().os);
    let bytes: Vec<Vec<u8>> = names.iter().map(|key| key_bytes(key, mode, os)).collect::<Result<_, _>>()?;
    entity.update(cx, |session, _| {
        for key in bytes {
            session.terminal.write(&key);
        }
    });
    Ok(format!("Pressed {}.", names.join(" ")))
}

fn profile_named(name: &str, cx: &App) -> Result<AgentProfile, String> {
    let profiles = &settings::get(cx).agents;
    let launchable = || profiles.iter().filter(|profile| profile.is_launchable());
    agents::find(launchable(), name)
        .or_else(|| launchable().find(|profile| agents::command_name(&profile.executable) == name.to_lowercase()))
        .cloned()
        .ok_or_else(|| format!("No agent profile \"{name}\". These exist:\n{}", profiles_list(cx)))
}

fn profiles_list(cx: &App) -> String {
    let text = profiles(None, cx);
    if text.is_empty() { "(none)".into() } else { text }
}

pub fn target_project(caller: Option<&str>, wanted: Option<&str>, cx: &mut App) -> Result<(String, PathBuf), String> {
    let store = store::store(cx);
    let places = reachable(store.read(cx), caller);
    let workspace = caller
        .and_then(|caller| caller_place(&store.read(cx).workspaces, caller))
        .map(|place| place.workspace)
        .or_else(scope)
        .or_else(|| match computers::is_guest(caller) {
            true => crate::uplink::landing(cx),
            false => store.read(cx).last_workspace.clone().filter(|id| store.read(cx).windows.contains_key(id)),
        })
        .or_else(|| places.first().filter(|_| !computers::is_guest(caller)).map(|place| place.workspace.clone()))
        .ok_or("No open workspace.")?;
    let Some(wanted) = wanted else {
        let own = caller.and_then(|caller| caller_place(&store.read(cx).workspaces, caller));
        return Ok((workspace, own.map(|place| place.project).unwrap_or_default()));
    };
    if !computers::is_guest(caller) && computers::is_own(wanted, cx) {
        return Ok((workspace, PathBuf::new()));
    }
    let found = places.iter().find(|place| {
        store.read(cx).workspace(&place.workspace).and_then(|workspace| workspace.project(&place.project)).is_some_and(
            |project| {
                !project.is_scratch()
                    && computers::sees_project(caller, project, cx)
                    && (project.display_name().eq_ignore_ascii_case(wanted)
                        || project.path == Path::new(wanted)
                        || computers::named_there(project, wanted, cx))
            },
        )
    });
    if let Some(place) = found {
        return Ok((place.workspace.clone(), place.project.clone()));
    }
    Err(format!("No project \"{wanted}\" here. Run `nucli projects`."))
}

#[derive(Debug, Default, PartialEq)]
pub struct NewTab {
    pub profile: Option<String>,
    pub project: Option<String>,
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub worktree: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub idea: Option<String>,
    pub cache: Option<CacheTime>,
    pub id: Option<String>,
    pub package: Option<String>,
    pub like: Option<(String, String)>,
}

fn new_tab(args: &[String]) -> Result<NewTab, String> {
    let mut rest = args.iter().peekable();
    let profile = rest.next_if(|first| !first.starts_with('-')).cloned();
    let (mut project, mut title, mut worktree, mut model, mut words) = (None, None, false, None, Vec::new());
    let mut idea = None;
    let mut cache = None;
    let mut effort = None;
    let mut id = None;
    let mut package = None;
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-p" | "--project" if project.is_none() && words.is_empty() => project = rest.next().cloned(),
            "--title" if title.is_none() && words.is_empty() => {
                title = Some(rest.next().cloned().ok_or("--title needs a value.")?)
            }
            "--worktree" if !worktree && words.is_empty() => worktree = true,
            "--idea" if idea.is_none() && words.is_empty() => {
                idea = Some(rest.next().cloned().ok_or("--idea needs a value.")?)
            }
            "--cache" if cache.is_none() && words.is_empty() => {
                let value = rest.next().ok_or("--cache needs a value.")?;
                let choice = CacheTime::ALL.into_iter().find(|choice| choice.key() == value);
                let keys = CacheTime::ALL.map(CacheTime::key).join(", ");
                cache = Some(choice.ok_or_else(|| format!("--cache takes one of: {keys}."))?);
            }
            "--model" if model.is_none() && words.is_empty() => {
                model = Some(rest.next().cloned().ok_or("--model needs a value.")?)
            }
            "--effort" if effort.is_none() && words.is_empty() => {
                effort = Some(rest.next().cloned().ok_or("--effort needs a value.")?)
            }
            "--id" if id.is_none() && words.is_empty() => id = Some(rest.next().cloned().ok_or("--id needs a value.")?),
            "--package" if package.is_none() && words.is_empty() => {
                package = Some(rest.next().cloned().ok_or("--package needs a value.")?)
            }
            option if words.is_empty() && option.starts_with('-') && !option.contains(char::is_whitespace) => {
                return Err(format!("nucli new does not take {option} here. Run `nucli help`."));
            }
            _ => words.push(arg.clone()),
        }
    }
    let prompt = Some(words.join(" ")).filter(|text| !text.trim().is_empty());
    Ok(NewTab { profile, project, title, prompt, worktree, model, effort, idea, cache, id, package, like: None })
}

fn pick_model(
    profile: &AgentProfile,
    model: Option<String>,
    allowed: Option<&Vec<String>>,
) -> Result<Option<String>, String> {
    let model = match (model, allowed) {
        (Some(model), Some(allowed)) if !allowed.contains(&model) => {
            return Err(format!(
                "{model} is not a model the Nucleus may use with {} (Settings › Nucleus): {}.",
                profile.name,
                allowed.join(", ")
            ));
        }
        (Some(model), _) => Some(model),
        (None, allowed) => allowed.and_then(|allowed| allowed.first().cloned()),
    };
    if model.is_some() && profile.kind().and_then(|kind| kind.model_flag()).is_none() {
        return Err(format!("{} does not let Nucli choose its model: start it without --model.", profile.name));
    }
    Ok(model)
}

fn check_effort(
    profile: &AgentProfile,
    model: Option<&str>,
    effort: &str,
    models: &[crate::models::Model],
) -> Result<(), String> {
    let name = &profile.name;
    if profile.kind().is_none_or(|kind| kind.agent().start_effort.is_none()) {
        return Err(format!("{name} does not let Nucli choose its effort: start it without --effort."));
    }
    let levels = crate::models::efforts(profile, model, models);
    let with = model.map(|model| format!(" with {model}")).unwrap_or_default();
    if levels.is_empty() {
        return Err(format!("{name}{with} takes no effort: start it without --effort."));
    }
    if levels.iter().any(|level| level == effort) {
        return Ok(());
    }
    let own = |known: &&crate::models::Model| known.efforts.iter().flatten().any(|level| level == effort);
    let other = models.iter().find(own).filter(|_| model.is_none());
    let hint = other.map(|known| format!(" Some models take it, such as --model {}.", known.id)).unwrap_or_default();
    Err(format!("\"{effort}\" is not an effort of {name}{with}. It takes: {}.{hint}", levels.join(", ")))
}

fn reporting(workspace: &str, cx: &App) -> Vec<String> {
    let store = store::store(cx).read(cx);
    let tabs = store.workspace(workspace).into_iter().flat_map(|workspace| workspace.all_projects());
    let mut tabs: Vec<&String> = tabs.flat_map(|project| &project.tabs).collect();
    let away = store.led.iter().filter(|led| led.workspace == workspace).map(|led| &led.tab);
    tabs.extend(away.filter(|tab| !tabs.contains(tab)).collect::<Vec<_>>());
    tabs.into_iter()
        .filter_map(|id| Some(store.session(id)?.read(cx)))
        .filter(|session| session.led() && !session.nucleus && !session.idea_fork && session.is_running())
        .map(|session| format!("{} ({}): {}", short(&session.id), session.display_title(), status(session)))
        .collect()
}

fn check_room(nucleus: &NucleusSettings, running: &[String], starting: usize) -> Result<(), String> {
    let (most, count) = (nucleus.max_agents as usize, running.len() + starting);
    if most == 0 || count < most {
        return Ok(());
    }
    let close = if nucleus.on(Feature::CloseFinished) {
        "close one that is done with `nucli close <tab>`"
    } else {
        "ask the user to close one that is done"
    };
    let listed: String = running.iter().map(|line| format!("\n  {line}")).collect();
    let starting = if starting > 0 { format!("\n  {starting} more starting in a worktree") } else { String::new() };
    Err(format!(
        "Not started: the user lets the Nucleus run {most} {} at the same time (Settings › Nucleus) and {count} {} open:{listed}{starting}\nKeep the task for later. Start it once a [nucli] line says an agent finished and its tab is closed: {close}. Work that belongs to a running agent's own task goes to it with `nucli send <tab>`.",
        if most == 1 { "agent" } else { "agents" },
        if count == 1 { "is" } else { "are" },
    ))
}

fn new(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let wanted = new_tab(args)?;
    if (wanted.id.is_some() || wanted.package.is_some()) && !computers::is_guest(caller) {
        return Err("Unknown option. Run `nucli help`.".into());
    }
    start_new(caller, wanted, cx)
}

pub fn take_over(
    caller: Option<&str>,
    mut wanted: NewTab,
    key: Option<crate::uplink::wire::Key>,
    cx: &mut App,
) -> Result<Answer, String> {
    if let Some(key) = key {
        let raw = wanted.project.as_deref().map(|path| crate::uplink::place::raw(Path::new(path))).unwrap_or_default();
        return computers::start(caller, Aim { key, raw }, wanted, false, cx);
    }
    let profile = match (&wanted.profile, &wanted.like) {
        (Some(name), _) => profile_named(name, cx)?,
        (None, like) => {
            let offered: Vec<&AgentProfile> = settings::get(cx).offered().collect();
            let (name, command) = like.clone().unwrap_or_default();
            let same = |profile: &&&AgentProfile| agents::command_name(&profile.executable) == command;
            let found = offered.iter().find(|profile| profile.name == name).or_else(|| offered.iter().find(same));
            (*found.or(offered.first()).ok_or("There is no agent profile to start (Settings › Agents).")?).clone()
        }
    };
    if wanted.like.as_ref().is_some_and(|(_, command)| *command != agents::command_name(&profile.executable)) {
        (wanted.model, wanted.effort) = (None, None);
    }
    wanted.profile = Some(profile.name);
    start_new(caller, wanted, cx)
}

fn start_new(caller: Option<&str>, wanted: NewTab, cx: &mut App) -> Result<Answer, String> {
    let supervised = is_nucleus(caller, cx);
    let away = computers::is_guest(caller);
    let moved = wanted.package.is_some();
    if wanted.title.is_some() && !supervised && !away && !moved {
        return Err("--title titles the task idea, which only the Nucleus gets.".into());
    }
    if caller.is_some() && !supervised && !moved && wanted.idea.is_some() {
        return Err("Only the user and the Nucleus start an agent on an idea.".into());
    }
    let switches = nucleus_settings(caller, cx);
    if wanted.worktree && !moved && switches.as_ref().is_some_and(|nucleus| !nucleus.on(Feature::Worktrees)) {
        return Err(
            "Worktrees are off for the Nucleus (Settings › Nucleus): start the agent without --worktree.".into()
        );
    }
    let notes = supervised && switches.as_ref().is_none_or(|nucleus| nucleus.on(Feature::TaskNotes));
    if let Some(aim) = computers::target(caller, wanted.project.as_deref(), cx)? {
        return computers::start(caller, aim, wanted, notes, cx);
    }
    let NewTab { profile, project, title, prompt, worktree, model, effort, idea, cache: asked, id, package, .. } =
        wanted;
    let nucleus = nucleus_agents(caller, cx);
    let profile = match (profile, &nucleus) {
        (Some(name), _) => profile_named(&name, cx)?,
        (None, Some(agents)) => agents
            .default_profile()
            .cloned()
            .ok_or("There is no agent profile to start: the user adds one in Settings › Agents or allows one in Settings › Nucleus.")?,
        (None, None) => return Err("Name an agent profile: run `nucli agents`.".into()),
    };
    if settings_for(caller, cx).hides(&profile.id) {
        return Err(turned_off(&profile.name));
    }
    if let Some(agents) = nucleus.as_ref().filter(|agents| !moved && !agents.allows(&profile.id)) {
        return Err(format!(
            "{} is not an agent the Nucleus may start (Settings › Nucleus). Allowed: {}; the default is {}.",
            profile.name,
            agents.names(),
            agents.default.as_deref().map_or("none", |id| settings::get(cx).agent_name(id))
        ));
    }
    let model = pick_model(
        &profile,
        model,
        nucleus.as_ref().filter(|_| !moved).and_then(|agents| agents.models_of(&profile.id)),
    )?;
    if let Some(effort) = &effort {
        check_effort(&profile, model.as_deref(), effort, crate::models::of(&profile, cx))?;
    }
    let other = nucleus
        .as_ref()
        .and_then(|agents| agents.default.clone())
        .filter(|default| *default != profile.id)
        .map(|default| format!(", not the default {}", settings::get(cx).agent_name(&default)))
        .unwrap_or_default();
    let (workspace, path) = target_project(caller, project.as_deref(), cx)?;
    if settings::of(cx, &workspace).hides(&profile.id) {
        return Err(turned_off(&profile.name));
    }
    let own = settings::of_project(cx, &workspace, &path);
    let (options, env) = (own.worktrees.clone(), own.env.clone());
    let limits = switches.filter(|_| supervised);
    let every = !worktree
        && options.isolate == Isolate::Every
        && !path.as_os_str().is_empty()
        && limits.as_ref().map_or(away, |nucleus| nucleus.on(Feature::Worktrees));
    let kept = limits.as_ref().and_then(|nucleus| nucleus.features.get(&Feature::ShortCache).copied());
    let chosen = (limits.is_some() || away).then(|| profile.cache_choice(kept));
    let (cache, kept_choice) = match chosen.zip(asked) {
        Some(_) if !profile.has_cache_choice() => (chosen, " It has no cache time to choose.".to_string()),
        Some((chosen, asked)) if chosen != CacheTime::ShortKept && chosen != asked => {
            (Some(chosen), format!(" Its cache stays {}, the user's choice.", chosen.label()))
        }
        Some((_, asked)) => (Some(asked), String::new()),
        None => (chosen, String::new()),
    };
    let lands = limits.as_ref().map_or(away, |nucleus| nucleus.on(Feature::Land));
    if let Some(nucleus) = limits.as_ref().filter(|_| !moved) {
        let starting = store::store(cx).read(cx).starting_agents.get(&workspace).copied().unwrap_or_default();
        check_room(nucleus, &reporting(&workspace, cx), starting)?;
    }
    let launched_by = caller.filter(|_| !away).map(String::from);
    let guest = computers::led_by(caller);
    let id = match id {
        Some(id) if uuid::Uuid::parse_str(&id).is_err() || store::store(cx).read(cx).session(&id).is_some() => {
            return Err("--id takes a fresh UUID.".into());
        }
        id => id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
    };
    let name = crate::worktree::slug(title.as_deref().unwrap_or_default());
    let tracked = match &idea {
        Some(idea) => store::store(cx)
            .read(cx)
            .workspace(&workspace)
            .is_some_and(|target| target.nucleus.ideas.iter().any(|known| &known.id == idea))
            .then(|| idea.clone()),
        None => notes.then(|| short(&id).to_string()),
    };
    let ideas_at = idea.as_ref().filter(|_| moved).and_then(|idea| {
        let holds = |state: &&store::Workspace| state.nucleus.ideas.iter().any(|known| known.id == *idea);
        store::store(cx).read(cx).workspaces.iter().find(holds).map(|state| state.id.clone())
    });
    let tracked = tracked.or_else(|| idea.clone().filter(|_| ideas_at.is_some()));
    let prompt = match tracked {
        Some(tracked) => {
            let read = crate::agent_info::format(&crate::agents::command_name(&profile.executable)).is_some();
            let note = ideas::assigned_line(&tracked, read);
            Some(prompt.map(|prompt| format!("{prompt}\n\n{note}")).unwrap_or(note))
        }
        None => prompt,
    };
    let (fallback, project, holds) = (short(&id).to_string(), path.clone(), workspace.clone());
    let start = move |worktree: Option<Worktree>, cx: &mut App| {
        let cwd = worktree.as_ref().map(|worktree| worktree.path.clone());
        let launcher = Launcher::Task {
            profile: profile.clone(),
            prompt,
            id: Some(id),
            cwd,
            model: model.clone(),
            effort: effort.clone(),
            cache,
        };
        let store = store::store(cx);
        let Some(id) = store.update(cx, |store, cx| store.open_tab(&workspace, &path, launcher, None, cx)) else {
            return Err(match worktree {
                Some(worktree) => format!(
                    "The agent did not start; its worktree {} on the branch {} stays.",
                    paths::display(&worktree.path),
                    worktree.branch
                ),
                None => "The agent did not start.".into(),
            });
        };
        let branch = worktree
            .as_ref()
            .map(|worktree| format!(" on the branch {} in {}", worktree.branch, paths::display(&worktree.path)))
            .unwrap_or_default();
        if let Some(session) = store.read(cx).session(&id).cloned() {
            session.update(cx, |session, _| {
                session.supervised = supervised;
                session.guest = guest.clone();
                session.launched_by = launched_by;
                session.worktree = worktree;
                if away || moved {
                    session.name = title.clone();
                }
            });
        }
        let task = put_on_idea(ideas_at.as_ref().unwrap_or(&workspace), idea, notes, &id, title, cx);
        let place = store
            .read(cx)
            .workspace(&workspace)
            .and_then(|workspace| workspace.project(&path))
            .filter(|project| !project.is_scratch())
            .map(|project| format!(" in {}", project.display_name()))
            .unwrap_or_default();
        let note = task.map(|task| format!(", on the idea {task}")).unwrap_or_default();
        let model = model.as_ref().map(|model| format!(", model {model}")).unwrap_or_default();
        let effort = effort.as_ref().map(|effort| format!(", effort {effort}")).unwrap_or_default();
        Ok(format!(
            "Started {} ({}{other}{model}{effort}){place}{branch}{note}.{kept_choice}",
            short(&id),
            profile.name
        ))
    };
    if !worktree && !every {
        let Some(package) = package else { return Ok(done(start(None, cx))) };
        return Ok(later(
            async move |cx| {
                let opened = move || open_package(&package)?.leave_notes(&project);
                cx.background_executor().spawn(async move { opened() }).await?;
                cx.update(|cx| start(None, cx))
            },
            cx,
        ));
    }
    if project.as_os_str().is_empty() {
        return Err("--worktree needs a project: name it with -p <project>.".into());
    }
    let name = if name.is_empty() { fallback.clone() } else { name };
    let place = limits.map(|_| holds);
    if let Some(place) = &place {
        store::store(cx).update(cx, |store, _| *store.starting_agents.entry(place.clone()).or_default() += 1);
    }
    let tab = fallback.clone();
    let work = async move |cx: &mut AsyncApp| {
        let unsuited = if every {
            let project = project.clone();
            cx.background_executor().spawn(async move { crate::worktree::suits(&project).err() }).await
        } else {
            None
        };
        let made = match &unsuited {
            Some(_) => Ok(None),
            None => prepare(project, name, fallback, options, env, package).await.map(Some),
        };
        cx.update(|cx| {
            if let Some(place) = &place {
                store::store(cx).update(cx, |store, _| {
                    if let Some(count) = store.starting_agents.get_mut(place) {
                        *count = count.saturating_sub(1);
                    }
                });
            }
            let made = made?;
            let notes = made.as_ref().map(made_notes).unwrap_or_default();
            let reply = start(made.map(|made| made.worktree), cx)?;
            Ok(match unsuited {
                Some(reason) => format!("{reply} It works in the project's folder: {reason}"),
                None if every => format!(
                    "{reply}{notes} The user wants every agent in a worktree of its own, so have it commit there{}.",
                    if lands { format!("; `nucli land {tab}` brings that to the project") } else { String::new() }
                ),
                None => format!("{reply}{notes}"),
            })
        })
    };
    Ok(patient(caller.filter(|_| !away && !moved), SETTING_UP, work, cx))
}

const SETTING_UP: &str = "The new worktree is still being set up. The agent starts after that and a [nucli] line tells you. Do not start it again.";

pub fn patient(
    caller: Option<&str>,
    waits: &'static str,
    work: impl AsyncFnOnce(&mut AsyncApp) -> Result<String, String> + 'static,
    cx: &mut App,
) -> Answer {
    let caller = caller.map(String::from);
    later(
        async move |cx| {
            let work = cx.spawn(async move |cx| work(cx).await);
            let Some(caller) = caller else { return work.await };
            let timer = cx.background_executor().timer(SETUP_PATIENCE);
            match futures::future::select(work, timer).await {
                Either::Left((result, _)) => result,
                Either::Right((_, work)) => {
                    cx.spawn(async move |cx| {
                        let text = work.await.unwrap_or_else(|error| error);
                        cx.update(|cx| {
                            if let Some(session) = store::store(cx).read(cx).session(&caller).cloned() {
                                session.update(cx, |session, _| session.inbox.push(format!("[nucli] {text}")));
                            }
                        });
                    })
                    .detach();
                    Ok(waits.into())
                }
            }
        },
        cx,
    )
}

fn put_on_idea(
    workspace: &str,
    idea: Option<String>,
    notes: bool,
    tab: &str,
    title: Option<String>,
    cx: &mut App,
) -> Option<String> {
    let tab = tab.to_string();
    match idea {
        Some(idea) => crate::ideas::change(workspace, cx, |nucleus| {
            let known = nucleus.ideas.iter_mut().find(|known| known.id == idea).ok_or(format!("No idea {idea}."))?;
            known.tab = Some(tab);
            match known.checking() {
                true => known.parked = false,
                false => crate::ideas::set_status(known, crate::ideas::Status::Working),
            }
            Ok(idea.clone())
        })
        .ok(),
        None if notes => crate::ideas::change(workspace, cx, |nucleus| {
            let task = short(&tab).to_string();
            crate::ideas::ensure_plan(&mut nucleus.notes, &mut nucleus.ideas);
            let fresh = crate::ideas::Idea {
                id: task.clone(),
                title: title.unwrap_or_else(|| task.clone()),
                tab: Some(tab),
                status: crate::ideas::Status::Working,
                parent: Some(crate::ideas::PLAN.into()),
                ..Default::default()
            };
            crate::ideas::assign(&mut nucleus.ideas, fresh, crate::ideas::Actor::Nucleus)?;
            Ok(task)
        })
        .ok(),
        None => None,
    }
}

const SETUP_PATIENCE: Duration = Duration::from_secs(45);

async fn prepare(
    project: PathBuf,
    name: String,
    fallback: String,
    options: WorktreeSettings,
    env: std::collections::BTreeMap<String, String>,
    package: Option<String>,
) -> Result<Made, String> {
    let (sender, receiver) = futures::channel::oneshot::channel();
    let making = crate::worktree::Making::start();
    std::thread::spawn(move || {
        let _making = making;
        let _ = sender.send(set_up(&project, &name, &fallback, &options, &env, package));
    });
    receiver.await.unwrap_or_else(|_| Err("Nucli could not make the worktree.".into()))
}

fn set_up(
    project: &Path,
    name: &str,
    fallback: &str,
    options: &WorktreeSettings,
    env: &std::collections::BTreeMap<String, String>,
    package: Option<String>,
) -> Result<Made, String> {
    let package = package.map(|package| open_package(&package)).transpose()?;
    let start = package.as_ref().map(|package| package.bring(project)).transpose()?;
    let made = crate::worktree::add(project, name, fallback, options, start.as_deref())?;
    if let Some(package) = package {
        let folder = &made.worktree.path;
        let noted = crate::worktree::exclude(project, &format!("/{}", crate::pack::LEFT))
            .and_then(|_| package.unfold(folder))
            .and_then(|_| package.leave_notes(folder));
        noted.map_err(|error| format!("{error}. {}", crate::worktree::undo(project, &made.worktree)))?;
    }
    let folder = &made.worktree.path;
    let command = options.setup.trim();
    let ran = if command.is_empty() {
        Ok(())
    } else {
        let launch = crate::session::setup_launch(command, env, project, folder);
        crate::worktree::setup(folder, &launch, None)
            .map_err(|error| format!("The setup command `{command}` (Settings › Git and worktrees) {error}\n"))
    };
    let quits = || if crate::instance::is_leaving() { Err(format!("{} ", crate::instance::QUITTING)) } else { Ok(()) };
    match ran.and_then(|_| crate::worktree::remember(&made.worktree, &options.copy)).and_then(|_| quits()) {
        Ok(()) => Ok(made),
        Err(error) => {
            Err(format!("{error}The agent did not start. {}", crate::worktree::undo(project, &made.worktree)))
        }
    }
}

fn open_package(path: &str) -> Result<crate::pack::Package, String> {
    let path = Path::new(path);
    let package = crate::pack::open(path, crate::handover::fresh());
    crate::handover::done_with(path);
    package
}

fn made_notes(made: &Made) -> String {
    let copied = match made.copied {
        0 => String::new(),
        1 => " Copied 1 ignored file there.".into(),
        count => format!(" Copied {count} ignored files there."),
    };
    let skipped = match made.skipped.as_slice() {
        [] => String::new(),
        skipped => format!(" Not copied: {}.", crate::worktree::listed(skipped)),
    };
    format!("{copied}{skipped}")
}

fn land(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let store = store::store(cx);
    if caller.and_then(|caller| caller_place(&store.read(cx).workspaces, caller)).is_some_and(|place| !place.nucleus) {
        return Err("Only the Nucleus lands branches.".into());
    }
    let entity = find(caller, args.first(), cx)?;
    let session = entity.read(cx);
    let id = session.id.clone();
    let Some(worktree) = session.worktree.clone() else {
        return Err(format!(
            "Tab {} has no worktree of its own: only tabs started with nucli new --worktree land.",
            short(&id)
        ));
    };
    if session.activity == Activity::Working {
        return Err(format!("Tab {} is still working: land it once it finished.", short(&id)));
    }
    let (workspace, project) = store
        .read(cx)
        .workspace_of(&id)
        .and_then(|workspace| Some((workspace.id.clone(), workspace.project_of(&id)?.path.clone())))
        .filter(|(_, path)| !path.as_os_str().is_empty())
        .ok_or("The tab is not in a project.")?;
    let options = &settings::of_project(cx, &workspace, &project).worktrees;
    let (method, keep) = (options.land, options.keep_branch);
    Ok(later(
        async move |cx| {
            let (from, branch) = (project.clone(), worktree.clone());
            let landed =
                cx.background_executor().spawn(async move { crate::worktree::land(&from, &branch, method) }).await?;
            cx.update(|cx| store::store(cx).update(cx, |store, cx| store.close_tab(&id, cx)));
            let (folder, branch) = (paths::display(&worktree.path), worktree.branch.clone());
            let target = landed.target.clone();
            let commits = match landed.commits {
                1 => "1 commit".to_string(),
                count => format!("{count} commits"),
            };
            let how = match method {
                LandWith::Rebase => format!("{commits}, fast-forward"),
                _ if landed.commits == 0 => "nothing new".into(),
                LandWith::Merge => format!("{commits}, merge commit"),
                LandWith::Squash => format!("{commits}, squashed"),
            };
            let removed = cx
                .background_executor()
                .spawn(async move { crate::worktree::remove(&project, &worktree, &landed, keep) })
                .await;
            let cleanup = match removed {
                Ok(()) if keep => "closed its tab and removed its worktree, its branch stays".to_string(),
                Ok(()) => "closed its tab and removed its worktree and branch".to_string(),
                Err(error) => {
                    format!("closed its tab, but the worktree {folder} or the branch {branch} stays: {error}")
                }
            };
            Ok(format!("Landed {branch} on {target} ({how}); {cleanup}."))
        },
        cx,
    ))
}

fn close(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let entity = find(caller, args.first(), cx)?;
    let id = entity.read(cx).id.clone();
    if Some(id.as_str()) == caller {
        return Err("That is your own tab.".into());
    }
    let kept = entity.read(cx).worktree.as_ref().map(|worktree| {
        format!("; its worktree {} on the branch {} stays", paths::display(&worktree.path), worktree.branch)
    });
    store::store(cx).update(cx, |store, cx| store.close_tab(&id, cx));
    Ok(format!("Closed {}{}.", short(&id), kept.unwrap_or_default()))
}

fn open(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let path = paths::expand(args.first().ok_or("Name a folder: nucli open <folder>.")?);
    if !path.is_absolute() || !path.is_dir() {
        return Err(format!("{} is not a folder.", path.display()));
    }
    let store = store::store(cx);
    if caller.and_then(|caller| caller_place(&store.read(cx).workspaces, caller)).is_some_and(|place| !place.nucleus) {
        return Err("Only the Nucleus opens projects.".into());
    }
    let (workspace, _) = target_project(caller, None, cx)?;
    let (owner, path) = store.update(cx, |store, cx| store.add_project(&workspace, path, cx));
    let store = store.read(cx);
    let name = store
        .workspace(&owner)
        .and_then(|state| state.project(&path))
        .map(|project| project.display_name())
        .unwrap_or_default();
    if owner != workspace {
        if is_nucleus(caller, cx) {
            return Err("This folder cannot be added here. Tell the user, who can add it by hand.".into());
        }
        let other = store.workspace(&owner).map(|state| state.name.clone()).unwrap_or_default();
        return Err(format!("{name} is a project of the workspace {other}, out of reach from here."));
    }
    Ok(format!("{name} is a project now: use -p {name}."))
}

fn note_workspace(caller: Option<&str>, cx: &mut App) -> Result<String, String> {
    if caller.is_some_and(|caller| !is_nucleus(Some(caller), cx)) {
        return Err("Only the Nucleus keeps notes.".into());
    }
    target_project(caller, None, cx).map(|(workspace, _)| workspace)
}

fn color_named(name: &str) -> Result<crate::theme::ItemColor, String> {
    crate::theme::ItemColor::ALL.into_iter().find(|color| color.title().eq_ignore_ascii_case(name)).ok_or_else(|| {
        let names: Vec<String> =
            crate::theme::ItemColor::ALL.iter().map(|color| color.title().to_lowercase()).collect();
        format!("No color \"{name}\". These exist: {}.", names.join(", "))
    })
}

fn note_text(words: &[String]) -> String {
    unescape(&words.join(" ")).trim_end().to_string()
}

fn unescape(text: &str) -> String {
    text.replace("\\\\n", "\u{0}").replace("\\n", "\n").replace('\u{0}', "\\n")
}

fn note(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let workspace = note_workspace(caller, cx)?;
    let store = store::store(cx);
    if let [command, names @ ..] = args
        && command == "rm"
        && !names.is_empty()
    {
        let known: Vec<String> = store
            .read(cx)
            .workspace(&workspace)
            .map(|state| state.nucleus.notes.iter().map(|note| note.name.clone()).collect())
            .unwrap_or_default();
        let names: Vec<String> = match names {
            [all] if all == "--all" => known.clone(),
            _ => names.to_vec(),
        };
        let missing: Vec<&str> = names.iter().filter(|name| !known.contains(name)).map(String::as_str).collect();
        if !missing.is_empty() {
            return Err(format!("No note {}. Run `nucli notes`.", missing.join(", ")));
        }
        let (mut gone, mut hidden) = (Vec::new(), Vec::new());
        for name in &names {
            match store.update(cx, |store, cx| store.remove_note(&workspace, name, cx)) {
                crate::ideas::Removed::Card => hidden.push(name.clone()),
                _ => gone.push(name.clone()),
            }
        }
        let mut reply = format!("Removed {}.", if gone.is_empty() { "no notes".into() } else { gone.join(", ") });
        if !hidden.is_empty() {
            reply.push_str(&format!(" Hid the cards {}; their ideas stay.", hidden.join(", ")));
        }
        return Ok(reply);
    }
    let mut rest = args.iter();
    let name = rest.next().filter(|name| !name.starts_with("--")).ok_or("Name the note: nucli note <name> [text].")?;
    let known = store
        .read(cx)
        .workspace(&workspace)
        .and_then(|state| state.nucleus.notes.iter().find(|note| &note.name == name).cloned());
    let fresh = known.is_none();
    let mut note = known.unwrap_or_else(|| Note { name: name.clone(), ..Default::default() });
    let mut side = None;
    let (mut words, mut edits) = (Vec::new(), Vec::new());
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().cloned().ok_or(format!("{arg} needs a value."));
        match arg.as_str() {
            "--done" => edits.push(Edit::Done(value()?)),
            "--reject" | "--tab" => return Err(format!("{arg}: track work with `nucli idea` (nucli idea help).")),
            "--add" => edits.push(Edit::Add(value()?, None)),
            "--move" => edits.push(Edit::Move(value()?, String::new())),
            "--remove" => edits.push(Edit::Remove(value()?)),
            "--group" => match edits.last_mut() {
                Some(Edit::Add(_, group)) => *group = Some(value()?),
                Some(Edit::Move(_, group)) => *group = value()?,
                _ => return Err("--group follows --add or --move.".into()),
            },
            "--title" => note.title = value()?,
            "--changes" => note.changes = Some(target_project(caller, Some(&value()?), cx)?.1),
            "--color" => note.color = Some(color_named(&value()?)?),
            "--left" => side = Some(Side::Left),
            "--right" => side = Some(Side::Right),
            _ => words.push(arg.clone()),
        }
    }
    let edited = !edits.is_empty();
    if !words.is_empty() && edited {
        return Err("Give the note's whole text or line edits, not both.".into());
    }
    if fresh && edited {
        return Err(format!("No note {name} to edit. Run `nucli notes`."));
    }
    if !words.is_empty() {
        note.text = note_text(&words);
    }
    for change in &edits {
        note.text = crate::note_text::edit(&note.text, change)?;
    }
    if side.is_some() {
        note.position = None;
        note.pinned = true;
    }
    note.side = side.unwrap_or(match fresh {
        true if note.tab.is_none() && note.changes.is_none() => Side::Left,
        true => Side::Right,
        false => note.side,
    });
    store.update(cx, |store, cx| store.set_note(&workspace, note, cx));
    Ok(format!("{} the note {name}.", if fresh { "Showed" } else { "Updated" }))
}

fn notes(caller: Option<&str>, cx: &mut App) -> Result<String, String> {
    let workspace = note_workspace(caller, cx)?;
    let store = store::store(cx).read(cx);
    let Some(state) = store.workspace(&workspace) else { return Err("No workspace.".into()) };
    let lines: Vec<String> = state
        .nucleus
        .notes
        .iter()
        .map(|note| {
            let mut head = vec![note.name.clone()];
            head.extend(Some(note.title.clone()).filter(|title| !title.is_empty()));
            if let Some(idea) = crate::ideas::of_note(&state.nucleus.ideas, &note.name) {
                head.push(format!("card of idea {}", idea.id));
            }
            if let Some(tab) = &note.tab {
                let status = store.session(tab).map(|session| status(session.read(cx))).unwrap_or("closed".into());
                head.push(format!("tab {} {status}", short(tab)));
            }
            if let Some(path) = &note.changes {
                let name = state.project(path).map(|project| project.display_name()).unwrap_or_default();
                head.push(format!("changes of {name}"));
            }
            head.push(match (note.position, note.side) {
                (Some(_), _) => "placed by the user".into(),
                (None, Side::Left) => "left".into(),
                (None, Side::Right) => "right".into(),
            });
            let body: String = note.text.lines().map(|line| format!("\n  {line}").trim_end().to_string()).collect();
            format!("{}{body}", head.join(" · "))
        })
        .collect();
    let hidden: Vec<String> = state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.hidden)
        .map(|idea| format!("{} · card of idea {} · hidden", idea.note.as_deref().unwrap_or(&idea.id), idea.id))
        .collect();
    let lines: Vec<String> = lines.into_iter().chain(hidden).collect();
    Ok(if lines.is_empty() { "No notes.".into() } else { lines.join("\n") })
}

#[derive(Debug, PartialEq)]
struct ReviewArgs {
    project: Option<String>,
    checks: Vec<String>,
    options: Vec<String>,
    note: String,
    files: Vec<String>,
}

fn review_args(args: &[String]) -> Result<ReviewArgs, String> {
    let mut rest = args.iter();
    let (mut project, mut checks, mut options, mut words) = (None, Vec::new(), Vec::new(), Vec::new());
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-p" | "--project" if project.is_none() && words.is_empty() => {
                project = Some(rest.next().cloned().ok_or("-p needs a project.")?)
            }
            "--option" | "--check" => {
                let text = rest.next().map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
                let text = text.filter(|text| !text.is_empty()).ok_or_else(|| format!("{arg} needs a text."))?;
                match arg.as_str() {
                    "--check" => checks.push(text),
                    _ => options.push(text),
                }
            }
            _ => words.push(arg.clone()),
        }
    }
    let (note, files) =
        words.split_first().ok_or("Say what to review: nucli review [--option '<next step>']... '<note>' [file...]")?;
    Ok(ReviewArgs { project, checks, options, note: note.clone(), files: files.to_vec() })
}

fn review(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let ReviewArgs { project, checks, options, note, files } = review_args(args)?;
    let (workspace, project) = target_project(caller, project.as_deref(), cx)?;
    if project.as_os_str().is_empty() {
        return Err("Name the project: nucli review -p <project> ...".into());
    }
    let review = crate::review::Review {
        id: 0,
        workspace,
        project,
        requester: caller.map(String::from),
        note,
        checks,
        options,
        wanted: files,
        files: None,
    };
    let id = store::store(cx).update(cx, |store, cx| store.request_review(review, cx));
    Ok(format!(
        "Review {id} is waiting for the user. Nucli types the decision into your prompt as a [nucli] line; until then, stop or talk to the user."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, text: &str) -> Message {
        Message::new(role, text)
    }

    #[test]
    fn refuses_sends_until_the_usage_limit_clears() {
        let reset = std::time::UNIX_EPOCH + Duration::from_secs(1000);
        let limit = crate::limit::limited(&[Message {
            resets: Some(reset),
            error: true,
            ..message(Role::Assistant, "You've hit your usage limit.")
        }]);
        let grace = Duration::from_secs(300);
        let end = reset + grace;
        assert!(
            check_send_limit("task", limit, reset - Duration::from_secs(1), grace)
                .unwrap_err()
                .contains("limited until")
        );
        assert!(check_send_limit("task", limit, end - Duration::from_secs(1), grace).is_err());
        assert_eq!(check_send_limit("task", limit, end, grace), Ok(()));
        assert_eq!(check_send_limit("task", None, reset, grace), Ok(()));
    }

    #[test]
    fn holds_back_agents_past_the_limit_of_the_nucleus() {
        let running = ["a1b2c3d4 (Faster search): working".to_string(), "e5f6a7b8 (Login page): done".to_string()];
        let mut nucleus = NucleusSettings::default();
        assert_eq!(check_room(&nucleus, &running, 5), Ok(()));
        nucleus.max_agents = 3;
        assert_eq!(check_room(&nucleus, &running, 0), Ok(()));
        assert!(check_room(&nucleus, &running, 1).unwrap_err().contains("1 more starting"));
        nucleus.max_agents = 2;
        let refused = check_room(&nucleus, &running, 0).unwrap_err();
        assert!(refused.contains("run 2 agents at the same time"), "{refused}");
        assert!(refused.contains("\n  e5f6a7b8 (Login page): done\n"), "{refused}");
        assert!(refused.contains("nucli close <tab>"), "{refused}");
        nucleus.features.insert(Feature::CloseFinished, false);
        assert!(check_room(&nucleus, &running, 0).unwrap_err().contains("ask the user to close"));
    }

    #[test]
    fn binds_a_token_to_its_tab_and_launch() {
        let credentials = Credentials::new();
        let request =
            |token: String, tab: Option<&str>| Request { token, tab: tab.map(String::from), args: Vec::new() };
        assert!(credentials.allows(&request(credentials.tab_token("a"), Some("a"))));
        assert!(!credentials.allows(&request(credentials.tab_token("a"), Some("nucleus"))));
        assert!(!credentials.allows(&request(credentials.tab_token("a"), None)));
        assert!(credentials.allows(&request(credentials.user.clone(), None)));
        assert!(!credentials.allows(&request(credentials.user.clone(), Some("a"))));
        assert!(!Credentials::new().allows(&request(credentials.tab_token("a"), Some("a"))));
    }

    #[test]
    fn drops_lines_the_nucleus_already_handled() {
        let line = "[nucli] tab c2437f2a (count): Claude finished. See it with `nucli read c2437f2a`.";
        assert!(stale(line, "c2437f2a", "read"));
        assert!(stale(line, "c2437f2a", "close"));
        assert!(!stale(line, "c2437f2a", "screen"));
        assert!(!stale(line, "d8e25878", "close"));
    }

    #[test]
    fn reads_the_last_turn() {
        let messages = vec![
            message(Role::User, "a"),
            message(Role::Assistant, "b"),
            message(Role::User, "c"),
            message(Role::Tool, "Bash ls"),
            message(Role::Assistant, "d"),
        ];
        assert_eq!(last_turn(messages.clone(), None).len(), 3);
        assert_eq!(last_turn(messages, Some(4)).len(), 4);
        assert_eq!(
            render(&[message(Role::Tool, "Bash ls"), message(Role::Assistant, "ok")]),
            "  $ Bash ls\n[assistant]\nok"
        );
        let shell = Message { output: std::sync::Arc::from("a\nb"), ..message(Role::User, "!ls") };
        assert_eq!(render(&[shell]), "[user]\n!ls\n[output]\na\nb");
        assert_eq!(clip("abcdef", 3), "abc… (3 more characters)");
        let long = "x".repeat(5000);
        let shown =
            render(&[message(Role::Assistant, &long), message(Role::Assistant, &long), message(Role::Tool, "Bash ls")]);
        assert_eq!(shown.matches("(1000 more characters)").count(), 1);
        assert!(shown.contains(&format!("[assistant]\n{long}\n  $ Bash ls")));
        assert_eq!(note_text(&["- [ ] a\\n- [x]".into(), "b ".into()]), "- [ ] a\n- [x] b");
        assert_eq!(note_text(&["a.txt: a\\\\nb".into()]), "a.txt: a\\nb");
    }

    #[test]
    fn checks_that_a_sent_message_reached_the_agent() {
        let messages = vec![message(Role::User, "continue"), message(Role::Assistant, "ok")];
        let known = user_count(&messages);
        let sent = crate::chat::Sent::new("continue");
        assert!(!reached(&messages, known, &sent));
        let mut later = messages.clone();
        later.push(message(Role::User, "something else"));
        assert!(!reached(&later, known, &sent));
        later.push(message(Role::User, "continue"));
        assert!(reached(&later, known, &sent));
        assert!(checks_delivery("continue") && checks_delivery("/tmp/tour.mp4"));
        assert!(!checks_delivery("/compact") && !checks_delivery("!ls"));
    }

    #[test]
    fn confirms_a_codex_send_using_the_pre_dispatch_time() {
        let at = |time| crate::usage::parse_time_precise(time).unwrap();
        let user = |time| Message { at: Some(at(time)), ..message(Role::User, "continue") };
        let mut sent = crate::chat::Sent::for_codex("continue", true);
        sent.at = at("2026-12-20T09:32:27.500Z").duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let old = user("2026-12-20T09:32:27.100Z");
        let new = user("2026-12-20T09:32:27.856Z");
        assert!(!reached(std::slice::from_ref(&old), 0, &sent));
        assert!(reached(&[old, new], 1, &sent));
    }

    #[test]
    fn reads_the_new_tab_options() {
        let args = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(
            new_tab(&args("claude -p app --title Faster_search fix the search")).unwrap(),
            NewTab {
                profile: Some("claude".into()),
                project: Some("app".into()),
                title: Some("Faster_search".into()),
                prompt: Some("fix the search".into()),
                ..Default::default()
            }
        );
        let isolated = new_tab(&args("claude --worktree -p app fix --worktree")).unwrap();
        assert!(isolated.worktree && isolated.prompt.as_deref() == Some("fix --worktree"));
        let mut piped = args("claude --title Faster -p app");
        piped.push("line one\nline two".into());
        let tab = new_tab(&piped).unwrap();
        assert_eq!((tab.project.as_deref(), tab.prompt.as_deref()), (Some("app"), Some("line one\nline two")));
        assert_eq!(new_tab(&args("claude fix --title x")).unwrap().title, None);
        assert!(new_tab(&args("claude --title")).is_err());
        assert!(new_tab(&args("--help")).is_err() && new_tab(&args("claude --tittle x go")).is_err());
        assert_eq!(new_tab(&["--dry is broken".into()]).unwrap().prompt.as_deref(), Some("--dry is broken"));
        assert_eq!(new_tab(&[]).unwrap().profile, None);
        let default = new_tab(&args("-p app --title Faster fix the search")).unwrap();
        assert_eq!(default.profile, None);
        assert_eq!((default.project.as_deref(), default.prompt.as_deref()), (Some("app"), Some("fix the search")));
        assert_eq!(new_tab(&args("--worktree -p app fix")).unwrap().profile, None);
        let cached = new_tab(&args("claude --cache 1h+heartbeat go")).unwrap();
        assert_eq!((cached.cache, cached.prompt.as_deref()), (Some(CacheTime::LongKept), Some("go")));
        assert!(new_tab(&args("claude --cache forever go")).is_err());
        let model = new_tab(&args("codex --model gpt-5 -p app go")).unwrap();
        assert_eq!((model.model.as_deref(), model.prompt.as_deref()), (Some("gpt-5"), Some("go")));
        assert!(new_tab(&args("codex --model")).is_err());
        let effort = new_tab(&args("codex --effort high -p app go --effort low")).unwrap();
        assert_eq!((effort.effort.as_deref(), effort.prompt.as_deref()), (Some("high"), Some("go --effort low")));
        assert!(new_tab(&args("codex --effort")).is_err());
    }

    #[test]
    fn checks_the_effort_of_a_new_agent() {
        let profile = |name: &str| AgentProfile { name: name.into(), executable: name.into(), ..Default::default() };
        let model = |id: &str, efforts: &[&str]| crate::models::Model {
            id: id.into(),
            efforts: Some(efforts.iter().map(ToString::to_string).collect()),
            ..Default::default()
        };
        let models = [model("big", &["low", "high", "ultra"]), model("small", &["low", "high"]), model("plain", &[])];
        let codex = profile("codex");
        let refused = |model: Option<&str>, effort: &str| check_effort(&codex, model, effort, &models).unwrap_err();
        assert!(check_effort(&codex, Some("big"), "ultra", &models).is_ok());
        assert!(check_effort(&codex, None, "high", &models).is_ok());
        assert_eq!(
            refused(Some("small"), "ultra"),
            "\"ultra\" is not an effort of codex with small. It takes: low, high."
        );
        assert_eq!(
            refused(None, "ultra"),
            "\"ultra\" is not an effort of codex. It takes: low, high. Some models take it, such as --model big."
        );
        assert_eq!(refused(None, "hihg"), "\"hihg\" is not an effort of codex. It takes: low, high.");
        assert!(refused(Some("plain"), "low").contains("takes no effort"));
        assert!(check_effort(&codex, None, "xhigh", &[]).is_ok());
        assert!(check_effort(&profile("goose"), None, "low", &[]).unwrap_err().contains("without --effort"));
        let own = AgentProfile { model: "small".into(), ..codex.clone() };
        assert!(check_effort(&own, None, "ultra", &models).is_err());
        assert!(check_effort(&own, Some("big"), "ultra", &models).is_ok());
    }

    #[test]
    fn switches_off_what_the_settings_turn_off() {
        let mut nucleus = NucleusSettings::default();
        assert_eq!(reference(Some(&nucleus)), reference(None));
        assert_eq!(reference(None), HELP.trim_start());
        assert!(["open", "land", "review", "new"].iter().all(|command| switched_off(command, &nucleus).is_none()));
        for feature in [Feature::OpenProjects, Feature::Land, Feature::Reviews] {
            nucleus.features.insert(feature, false);
        }
        assert!(["open", "land", "review"].iter().all(|command| switched_off(command, &nucleus).is_some()));
        assert!(switched_off("new", &nucleus).is_none());
        let text = reference(Some(&nucleus));
        assert!(!text.contains("nucli land") && !text.contains("nucli open") && !text.contains("nucli review"));
        assert!(!text.contains("put the commits of a --worktree tab"));
        assert!(text.contains("  nucli close") && text.contains("  nucli note"));
    }

    #[test]
    fn picks_an_allowed_model() {
        let claude = AgentProfile { name: "claude-work".into(), executable: "claude".into(), ..Default::default() };
        let goose = AgentProfile { name: "goose".into(), executable: "goose".into(), ..Default::default() };
        let allowed = vec!["opus".to_string(), "sonnet".to_string()];
        assert_eq!(pick_model(&claude, None, Some(&allowed)).unwrap().as_deref(), Some("opus"));
        assert_eq!(pick_model(&claude, Some("sonnet".into()), Some(&allowed)).unwrap().as_deref(), Some("sonnet"));
        assert!(pick_model(&claude, Some("haiku".into()), Some(&allowed)).unwrap_err().contains("opus, sonnet"));
        assert_eq!(pick_model(&claude, Some("haiku".into()), None).unwrap().as_deref(), Some("haiku"));
        assert_eq!(pick_model(&claude, None, None).unwrap(), None);
        assert!(pick_model(&goose, Some("x".into()), None).is_err());
        assert_eq!(pick_model(&goose, None, None).unwrap(), None);
    }

    #[test]
    fn marks_the_default_agent() {
        let profile = AgentProfile {
            id: "claude-personal".into(),
            name: "claude-personal".into(),
            executable: "claude".into(),
            ..Default::default()
        };
        assert_eq!(
            agent_line(&profile, &["default".into(), "runs the Nucleus".into()], " · 5h 10%"),
            "claude-personal  claude · default, runs the Nucleus · 5h 10%"
        );
        assert_eq!(agent_line(&profile, &[], ""), "claude-personal  claude");
    }

    #[test]
    fn reports_only_models_within_the_allowlist() {
        let catalog = [
            nucli_core::chips::Entry {
                name: "routine".into(),
                description: "Economical for small edits".into(),
                ..Default::default()
            },
            nucli_core::chips::Entry {
                name: "reasoning".into(),
                description: "Supports long-context diagnosis".into(),
                ..Default::default()
            },
        ];
        let all = reported_models(&catalog, None, |_| None);
        assert!(all.contains("\"routine\" (\"Economical for small edits\")"));
        assert!(all.contains("\"reasoning\" (\"Supports long-context diagnosis\")"));
        let allowed = vec!["routine".into()];
        assert_eq!(
            reported_models(&catalog, Some(&allowed), |_| None),
            " · reported models \"routine\" (\"Economical for small edits\")"
        );
        assert!(reported_models(&[], Some(&allowed), |_| None).is_empty());
        let many = vec![catalog[0].clone(); REPORTED + 2];
        assert!(reported_models(&many, None, |_| None).ends_with(" and 2 more"));
        let usual = ["low".to_string(), "high".to_string()];
        assert_eq!(
            reported_models(&catalog[1..], None, |_| effort_note(&usual[1..], &usual)),
            " · reported models \"reasoning\" (\"Supports long-context diagnosis\", effort also low)"
        );
        assert_eq!(effort_note(&usual, &usual), None);
        assert_eq!(effort_note(&usual, &[]).as_deref(), Some("no effort"));
        assert_eq!(effort_note(&usual, &usual[1..]).as_deref(), Some("effort only high"));
    }

    #[test]
    fn reads_the_review_options() {
        let args = |list: &[&str]| list.iter().map(|text| text.to_string()).collect::<Vec<_>>();
        assert_eq!(
            review_args(&args(&[
                "-p",
                "app",
                "--option",
                "commit it",
                "--check",
                " cargo test: 2 passed ",
                "faster search",
                "src",
                "--option",
                " add\n tests "
            ]))
            .unwrap(),
            ReviewArgs {
                project: Some("app".into()),
                checks: vec!["cargo test: 2 passed".into()],
                options: vec!["commit it".into(), "add tests".into()],
                note: "faster search".into(),
                files: vec!["src".into()],
            }
        );
        assert_eq!(review_args(&args(&["note"])).unwrap().options, Vec::<String>::new());
        assert!(review_args(&args(&["note", "--option"])).is_err());
        assert!(review_args(&args(&["note", "--check", " "])).is_err());
        assert!(review_args(&args(&["note"])).unwrap().checks.is_empty());
        assert!(review_args(&args(&["note", "--option", " "])).is_err());
        assert!(review_args(&args(&["-p", "app"])).is_err());
    }

    #[test]
    fn names_keys() {
        let mode = alacritty_terminal::term::TermMode::default();
        assert_eq!(key_bytes("enter", mode, gpui::OperatingSystem::Mac).unwrap(), b"\r".to_vec());
        assert_eq!(key_bytes("esc", mode, gpui::OperatingSystem::Mac).unwrap(), b"\x1b".to_vec());
        assert_eq!(key_bytes("1", mode, gpui::OperatingSystem::Mac).unwrap(), b"1".to_vec());
        assert_eq!(key_bytes("ctrl-c", mode, gpui::OperatingSystem::Mac).unwrap(), b"\x03".to_vec());
        assert!(key_bytes("nope-x", mode, gpui::OperatingSystem::Mac).is_err());
    }
}
