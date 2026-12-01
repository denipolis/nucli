use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use gpui::{App, Global, Keystroke};
use serde::{Deserialize, Serialize};

use crate::agents::{self, AgentProfile};
use crate::messages::{self, Message, Role};
use crate::session::{Activity, Kind, Session};
use crate::store::{self, Launcher, Store};
use crate::terminal::keys;
use crate::{paths, settings};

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
    pub address: String,
    pub token: String,
}

impl Global for Control {}

type Answer = Box<dyn FnOnce() -> Result<String, String> + Send>;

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
        ("NUCLI_TOKEN".into(), control.token.clone()),
        ("NUCLI_TAB".into(), tab.into()),
    ]
}

pub fn start(cx: &mut App) {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else { return };
    let Ok(address) = listener.local_addr().map(|address| address.to_string()) else { return };
    let token = uuid::Uuid::new_v4().simple().to_string();
    let json = serde_json::json!({ "address": address, "token": token });
    if let Err(error) = nucli_core::uplink::devices::write_private(&file(), format!("{json}\n").as_bytes()) {
        eprintln!("control: {error}");
    }
    cx.set_global(Control { address, token: token.clone() });
    let (calls, mut incoming) = futures::channel::mpsc::unbounded::<Call>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (calls, token) = (calls.clone(), token.clone());
            std::thread::spawn(move || serve(stream, &token, calls));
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

fn serve(stream: TcpStream, token: &str, calls: futures::channel::mpsc::UnboundedSender<Call>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut line = String::new();
    if BufReader::new(stream.take(4 << 20)).read_line(&mut line).is_err() {
        return;
    }
    let reply = match serde_json::from_str::<Request>(&line) {
        Ok(request) if request.token == token => {
            let (reply, answer) = std::sync::mpsc::channel();
            let _ = calls.unbounded_send(Call { request, reply });
            match answer.recv_timeout(Duration::from_secs(30)) {
                Ok(answer) => answer(),
                Err(_) => Err("Nucli did not answer.".into()),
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

fn done(result: Result<String, String>) -> Answer {
    Box::new(move || result)
}

fn handle(request: Request, cx: &mut App) -> Answer {
    let store = store::store(cx);
    let caller = request.tab.filter(|tab| store.read(cx).sessions.contains_key(tab));
    let mut args = request.args.into_iter();
    let command = args.next().unwrap_or_default();
    let args: Vec<String> = args.collect();
    let caller = caller.as_deref();
    match command.as_str() {
        "help" => done(Ok(help(caller, cx))),
        "tabs" => done(Ok(tabs(caller, cx))),
        "projects" => done(Ok(projects(caller, cx))),
        "agents" => done(Ok(profiles(cx))),
        "read" => read(caller, &args, cx),
        "screen" => done(screen(caller, &args, cx)),
        "send" => done(send(caller, &args, cx)),
        "keys" => done(press(caller, &args, cx)),
        "new" => done(new(caller, &args, cx)),
        "close" => done(close(caller, &args, cx)),
        "review" => done(review(caller, &args, cx)),
        _ => done(Err(format!("Unknown command \"{command}\". Run `nucli help`."))),
    }
}

fn help(caller: Option<&str>, cx: &App) -> String {
    let store = store::store(cx).read(cx);
    let session = caller.and_then(|caller| store.session(caller)).map(|session| session.read(cx));
    let mut text = HELP.trim_start().to_string();
    if session.is_some_and(|session| session.orchestrator) {
        text.push_str(crate::orchestrator::GUIDE);
        if caller
            .and_then(|caller| caller_place(store, caller))
            .is_some_and(|place| place.project.as_os_str().is_empty())
        {
            text.push_str(crate::orchestrator::WORKSPACE_GUIDE);
        }
    }
    text
}

const HELP: &str = "
nucli controls Nucli, the terminal this tab runs in.

Tabs are named by the 8 character id that `nucli tabs` prints; any unique prefix works.

  nucli tabs                              tabs you can reach: id, kind, agent, status, title
  nucli projects                          open projects and their uncommitted changes
  nucli agents                            agent profiles that `nucli new` can start
  nucli new <agent> [-p <project>] [prompt]
                                          start an agent tab, with a first prompt if given
  nucli read <tab> [count]                the agent's last turn, or its last <count> messages
  nucli screen <tab>                      what the tab shows right now
  nucli send <tab> <text>                 type a message into the tab and press enter
                                          (- reads the text from stdin)
  nucli keys <tab> <key>...               press keys: enter, escape, up, down, tab, space, y, 1, ctrl-c
  nucli close <tab>                       close a tab
  nucli review [-p <project>] <note> [file...]
                                          ask the user to review uncommitted changes (all, or these files)

Statuses: working, waiting (asks for permission or input), idle, done (finished and not seen yet), exited.
";

pub fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

pub fn status(session: &Session) -> &'static str {
    match (session.exit, session.activity) {
        (Some(_), _) => "exited",
        (_, Activity::Working) => "working",
        (_, Activity::Waiting) => "waiting",
        _ if session.attention => "done",
        _ => "idle",
    }
}

struct Place {
    workspace: String,
    project: PathBuf,
}

fn caller_place(store: &Store, caller: &str) -> Option<Place> {
    let workspace = store.workspaces.iter().find(|workspace| workspace.project_of(caller).is_some())?;
    Some(Place { workspace: workspace.id.clone(), project: workspace.project_of(caller)?.path.clone() })
}

fn reachable(store: &Store, caller: Option<&str>, cx: &App) -> Vec<Place> {
    let own = caller.and_then(|caller| caller_place(store, caller));
    let whole = |workspace: &crate::store::Workspace| -> Vec<Place> {
        workspace
            .all_projects()
            .map(|project| Place { workspace: workspace.id.clone(), project: project.path.clone() })
            .collect()
    };
    let orchestrator =
        caller.and_then(|caller| store.session(caller)).is_some_and(|session| session.read(cx).orchestrator);
    match own {
        Some(place) if orchestrator && place.project.as_os_str().is_empty() => {
            store.workspace(&place.workspace).map(whole).unwrap_or_default()
        }
        Some(place) => vec![place],
        None => store.workspaces.iter().filter(|workspace| !workspace.closed).flat_map(whole).collect(),
    }
}

fn reachable_tabs(store: &Store, caller: Option<&str>, cx: &App) -> Vec<String> {
    reachable(store, caller, cx)
        .iter()
        .filter_map(|place| store.workspace(&place.workspace)?.project(&place.project))
        .flat_map(|project| project.tabs.iter().cloned())
        .collect()
}

fn find(caller: Option<&str>, query: Option<&String>, cx: &App) -> Result<gpui::Entity<Session>, String> {
    let query = query.ok_or("Name a tab: run `nucli tabs` for the ids.")?;
    let store = store::store(cx).read(cx);
    let hits: Vec<String> =
        reachable_tabs(store, caller, cx).into_iter().filter(|id| id.starts_with(query.as_str())).collect();
    match hits.as_slice() {
        [id] => store.session(id).cloned().ok_or_else(|| format!("Tab {query} is gone.")),
        [] => Err(format!("No tab {query} here. Run `nucli tabs`.")),
        _ => Err(format!("{query} matches several tabs; give more characters.")),
    }
}

fn kind_label(session: &Session) -> &'static str {
    if session.orchestrator {
        return "orchestrator";
    }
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
        .or(session.profile.clone())
        .or(session.foreground.clone())
        .or(session.shell.as_deref().map(agents::command_name))
        .unwrap_or_default()
}

fn tabs(caller: Option<&str>, cx: &App) -> String {
    let store = store::store(cx).read(cx);
    let mut lines = Vec::new();
    for place in reachable(store, caller, cx) {
        let Some(project) = store.workspace(&place.workspace).and_then(|workspace| workspace.project(&place.project))
        else {
            continue;
        };
        let rows: Vec<String> = project
            .tabs
            .iter()
            .filter_map(|id| store.session(id))
            .map(|entity| {
                let session = entity.read(cx);
                let you = if caller == Some(session.id.as_str()) { " (you)" } else { "" };
                format!(
                    "  {}  {:<12} {:<10} {:<8} {}{you}",
                    short(&session.id),
                    kind_label(session),
                    program(session),
                    status(session),
                    session.display_title()
                )
            })
            .collect();
        if rows.is_empty() && project.is_scratch() {
            continue;
        }
        lines.push(if project.is_scratch() {
            "no project".to_string()
        } else {
            format!("{} · {}", project.display_name(), paths::display(&project.path))
        });
        if rows.is_empty() {
            lines.push("  no tabs".into());
        }
        lines.extend(rows);
    }
    if lines.is_empty() { "No tabs.".into() } else { lines.join("\n") }
}

fn projects(caller: Option<&str>, cx: &App) -> String {
    let store = store::store(cx).read(cx);
    let lines: Vec<String> = reachable(store, caller, cx)
        .iter()
        .filter(|place| !place.project.as_os_str().is_empty())
        .filter_map(|place| {
            let project = store.workspace(&place.workspace)?.project(&place.project)?;
            let changes = store
                .diffstats
                .get(&project.path)
                .filter(|stat| stat.added + stat.removed > 0)
                .map(|stat| format!(" · {} files +{} -{}", stat.files, stat.added, stat.removed))
                .unwrap_or_default();
            Some(format!("{} · {}{changes}", project.display_name(), project.path.display()))
        })
        .collect();
    if lines.is_empty() { "No projects.".into() } else { lines.join("\n") }
}

fn profiles(cx: &App) -> String {
    settings::get(cx)
        .agents
        .iter()
        .filter(|profile| profile.is_launchable())
        .map(|profile| format!("{:<16} {}", profile.name, profile.summary()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}… ({} more characters)", &text[..end], text[end..].chars().count()),
        None => text.to_string(),
    }
}

fn render(messages: &[Message]) -> String {
    let mut lines = Vec::new();
    for message in messages {
        match message.role {
            Role::User => lines.push(format!("[user]\n{}", clip(&message.text, 2000))),
            Role::Assistant => lines.push(format!("[assistant]\n{}", clip(&message.text, 4000))),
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
                let messages = last_turn(messages::read(&path, format, 4 << 20), count);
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

fn send(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let entity = find(caller, args.first(), cx)?;
    let text = text_argument(args.get(1..).unwrap_or_default())?;
    let session = entity.read(cx);
    if Some(session.id.as_str()) == caller {
        return Err("That is your own tab.".into());
    }
    if session.exit.is_some() {
        return Err(format!("Tab {} has exited.", short(&session.id)));
    }
    if session.activity == Activity::Waiting {
        return Err(format!(
            "Tab {} is waiting for a decision. Look at it with `nucli screen {}` and answer with `nucli keys`.",
            short(&session.id),
            short(&session.id)
        ));
    }
    let id = short(&session.id).to_string();
    let supervisor = caller.map(String::from);
    entity.update(cx, |session, cx| {
        session.supervisor = supervisor.or(session.supervisor.take());
        session.type_message(&text, cx);
    });
    Ok(format!("Sent to {id}."))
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
    launchable()
        .find(|profile| profile.name.eq_ignore_ascii_case(name))
        .or_else(|| launchable().find(|profile| agents::command_name(&profile.executable) == name.to_lowercase()))
        .cloned()
        .ok_or_else(|| format!("No agent profile \"{name}\". These exist:\n{}", profiles_list(cx)))
}

fn profiles_list(cx: &App) -> String {
    let text = profiles(cx);
    if text.is_empty() { "(none)".into() } else { text }
}

fn target_project(caller: Option<&str>, wanted: Option<&str>, cx: &mut App) -> Result<(String, PathBuf), String> {
    let store = store::store(cx);
    let places = reachable(store.read(cx), caller, cx);
    let workspace = caller
        .and_then(|caller| caller_place(store.read(cx), caller))
        .map(|place| place.workspace)
        .or_else(|| store.read(cx).last_workspace.clone().filter(|id| store.read(cx).windows.contains_key(id)))
        .or_else(|| places.first().map(|place| place.workspace.clone()))
        .ok_or("No open workspace.")?;
    let Some(wanted) = wanted else {
        let own = caller.and_then(|caller| caller_place(store.read(cx), caller));
        return Ok((workspace, own.map(|place| place.project).unwrap_or_default()));
    };
    let found = places.iter().find(|place| {
        store.read(cx).workspace(&place.workspace).and_then(|workspace| workspace.project(&place.project)).is_some_and(
            |project| {
                !project.is_scratch()
                    && (project.display_name().eq_ignore_ascii_case(wanted) || project.path == Path::new(wanted))
            },
        )
    });
    if let Some(place) = found {
        return Ok((place.workspace.clone(), place.project.clone()));
    }
    Err(format!("No project \"{wanted}\" here. Run `nucli projects`."))
}

fn new(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let mut rest = args.iter();
    let name = rest.next().ok_or("Name an agent profile: run `nucli agents`.")?;
    let mut project = None;
    let mut words = Vec::new();
    while let Some(arg) = rest.next() {
        if (arg == "-p" || arg == "--project") && project.is_none() && words.is_empty() {
            project = rest.next().cloned();
        } else {
            words.push(arg.clone());
        }
    }
    let profile = profile_named(name, cx)?;
    let (workspace, path) = target_project(caller, project.as_deref(), cx)?;
    let prompt = Some(words.join(" ")).filter(|text| !text.trim().is_empty());
    let launcher = Launcher::Task { profile: profile.clone(), prompt, orchestrator: false };
    let store = store::store(cx);
    let id = store
        .update(cx, |store, cx| store.open_tab(&workspace, &path, launcher, None, cx))
        .ok_or("The agent did not start.")?;
    if let Some(session) = store.read(cx).session(&id).cloned() {
        session.update(cx, |session, _| session.supervisor = caller.map(String::from));
    }
    let place = store
        .read(cx)
        .workspace(&workspace)
        .and_then(|workspace| workspace.project(&path))
        .filter(|project| !project.is_scratch())
        .map(|project| format!(" in {}", project.display_name()))
        .unwrap_or_default();
    Ok(format!("Started {} ({}){place}.", short(&id), profile.name))
}

fn close(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let entity = find(caller, args.first(), cx)?;
    let id = entity.read(cx).id.clone();
    if Some(id.as_str()) == caller {
        return Err("That is your own tab.".into());
    }
    store::store(cx).update(cx, |store, cx| store.close_tab(&id, cx));
    Ok(format!("Closed {}.", short(&id)))
}

fn review(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let (project, rest) = match args {
        [flag, project, rest @ ..] if flag == "-p" || flag == "--project" => (Some(project.as_str()), rest),
        rest => (None, rest),
    };
    let (note, files) = rest.split_first().ok_or("Say what to review: nucli review \"<note>\" [file...]")?;
    let (workspace, path) = target_project(caller, project, cx)?;
    if path.as_os_str().is_empty() {
        return Err("Name the project: nucli review -p <project> ...".into());
    }
    let id = store::store(cx).update(cx, |store, cx| {
        store.request_review(workspace, path, caller.map(String::from), note.clone(), files.to_vec(), cx)
    });
    Ok(format!(
        "Review {id} is waiting for the user. Nucli types the decision into your prompt as a [nucli] line; until then, stop or talk to the user."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: Role, text: &str) -> Message {
        Message { role, text: text.into() }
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
        assert_eq!(clip("abcdef", 3), "abc… (3 more characters)");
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
