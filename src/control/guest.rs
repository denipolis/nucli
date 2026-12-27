use gpui::{App, AsyncApp, Entity};

use super::{Answer, done, later, run, talk};
use crate::connections::{self, End, Look, Reach};
use crate::ideas::{self, Actor, Event, Idea};
use crate::store;
use crate::uplink::protocol::{Catalog, News, RemoteWorkspace, Request, Response};
use crate::uplink::{self, Uplink, nucleus::idea_in, wire::Key};

pub const HELP: &str = "
Connected workspaces (the user connects them in Settings › Nucleus):
  nucli workspaces                        the connected workspaces: computer, online or not, whether a Nucleus
                                          runs there, running and waiting agents, open questions to the user
  nucli <command> -w <workspace>          run any other command for that workspace, on its computer and with its
                                          settings, projects and agents. <workspace> is its name in lower case
                                          with hyphens, or <computer>/<workspace> when two have the same name
  nucli new -w <workspace> [--direct] ... while a Nucleus runs there, it starts the agents itself: --direct
                                          starts one anyway, for when the user wants you to do it
  nucli talk <workspace> [--on <talk>] <message>
                                          ask the Nucleus there, up to three times until your user writes
                                          again; its answer comes by itself as a [nucli] line; --on goes
                                          on in the same talk (- reads the message from stdin)
  nucli reply <talk> [--later] [--idea <idea>] <answer>
                                          answer a talk that the other Nucleus opened; --later says that
                                          an agent or an open question comes first, on an idea made in
                                          this turn or on <idea>: Nucli sends the result when it is done
  nucli note <name> --workspace <workspace>
                                          show a live card beside the chat: the agents there and what
                                          waits for the user
IDs of tabs and ideas belong to one workspace: without -w a command only knows your own. Paths are those of the
computer of the workspace. An agent you start or message there reports to you, as at home.
";

const PREFIX: &str = "guest:";
const LED: &str = "A Nucleus runs there and starts the agents itself: ask it with `nucli talk`. When the user wants you to start this one, run it again with --direct.";

pub struct Guest {
    pub workspace: String,
    pub from: End,
}

pub fn parse(caller: &str) -> Option<Guest> {
    let (workspace, from) = caller.strip_prefix(PREFIX)?.split_once('/')?;
    Some(Guest { workspace: workspace.into(), from: End::decode(from)? })
}

pub fn guest_of(caller: &str) -> Option<End> {
    parse(caller).map(|guest| guest.from)
}

fn caller(workspace: &str, from: &End) -> String {
    format!("{PREFIX}{workspace}/{}", from.encode())
}

pub fn rules(prompt: &str) -> Option<String> {
    let lines: Vec<&str> = prompt.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    (!lines.is_empty()).then(|| {
        format!(
            " The user's instructions for this workspace, written for its Nucleus (follow what concerns your task): {}",
            lines.join(" / ")
        )
    })
}

pub fn sign(workspace: &str, guest: &End, idea: &str, cx: &mut App) {
    let Some(place) = connections::reach_of(guest.clone(), cx).map(|reach| reach.place()) else { return };
    let text = format!("Started by the Nucleus of {place}.");
    let _ = ideas::change(workspace, cx, |nucleus| {
        let event = Event::Action { summary: text.clone(), text };
        ideas::record(&mut nucleus.ideas, idea, Actor::Nucleus, event).map(|_| ())
    });
}

pub fn tell(caller: &str, subject: &str, title: &str, text: &str, cx: &mut App) -> bool {
    let Some(guest) = parse(caller) else { return false };
    let news = News {
        subject: subject.into(),
        title: title.into(),
        text: text.trim_end_matches('.').into(),
        ..Default::default()
    };
    store::store(cx).update(cx, |store, cx| store.tell_guest(&guest.workspace, &guest.from, news, cx));
    true
}

pub fn sees_tab(caller: Option<&str>, tab: &str, cx: &App) -> bool {
    let Some(guest) = caller.and_then(parse) else { return true };
    if guest.from.computer.is_some() {
        return uplink::shared(tab, cx);
    }
    let store = store::store(cx).read(cx);
    let project = store.workspace_of(tab).and_then(|state| state.project_of(tab)?.uplink);
    store.session(tab).and_then(|session| session.read(cx).uplink).or(project) != Some(false)
}

pub fn sees_project(caller: Option<&str>, project: &store::Project, cx: &App) -> bool {
    let Some(guest) = caller.and_then(parse) else { return true };
    let shared = match guest.from.computer.is_some() {
        true => uplink::project_shared(&project.path, cx),
        false => project.uplink != Some(false),
    };
    project.is_scratch() || shared || project.tabs.iter().any(|tab| sees_tab(caller, tab, cx))
}

pub fn reads(args: &[String]) -> bool {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    matches!(
        words.as_slice(),
        ["tabs" | "projects" | "agents" | "read" | "screen" | "notes", ..] | ["idea", "tree" | "list" | "show", ..]
    )
}

pub fn answer(workspace: &str, computer: Option<&str>, from: &str, args: &[String], cx: &mut App) -> Answer {
    let store = store::store(cx).read(cx);
    if store.workspaces.iter().all(|state| state.id != workspace || state.closed) {
        return done(Err("The workspace is closed, so nothing runs there.".into()));
    }
    let mut args = args.to_vec();
    match args.first().map(String::as_str) {
        Some("talk") => {
            let [_, id, text] = args.as_slice() else { return done(Err("This is not a talk.".into())) };
            let from = End { computer: computer.map(String::from), id: from.into() };
            return done(connections::talks::asked(workspace, from, id, text, cx));
        }
        None | Some("workspaces" | "launch" | "reply") => {
            return done(Err("This command is only for your own workspace.".into()));
        }
        Some("new") => {
            let direct = args.iter().position(|arg| arg == "--direct").map(|at| args.remove(at));
            if direct.is_none() && store.runs_nucleus(workspace, cx) {
                return done(Err(LED.into()));
            }
        }
        _ => {}
    }
    let from = End { computer: computer.map(String::from), id: from.into() };
    run(Some(&caller(workspace, &from)), &args[0], &args[1..], cx)
}

fn aimed(text: &str, place: &str) -> String {
    let parts: Vec<String> = text
        .split('`')
        .enumerate()
        .map(|(at, part)| {
            match at % 2 == 1 && part.starts_with("nucli ") && part != "nucli talk" && !part.contains(" -w ") {
                true => format!("{part} -w {place}"),
                false => part.into(),
            }
        })
        .collect();
    parts.join("`")
}

fn split(args: &[String]) -> Option<(Vec<String>, Option<String>)> {
    let at = args.iter().position(|arg| arg == "-w")?;
    let mut words = args.to_vec();
    let wanted = words.drain(at..(at + 2).min(args.len())).nth(1);
    Some((words, wanted))
}

pub fn route(caller: &str, args: &[String], cx: &mut App) -> Option<Answer> {
    let workspace = store::store(cx).read(cx).nucleus_of(caller).filter(|state| state.host.is_none())?.id.clone();
    let all = connections::reach(&workspace, cx);
    if all.is_empty() {
        return None;
    }
    let aim = split(args);
    let words = aim.as_ref().map_or(args, |(words, _)| words);
    if let Some(reason) = talk::refusal(&workspace, caller, words, aim.is_some(), cx) {
        return Some(done(Err(reason)));
    }
    let Some((words, wanted)) = aim else {
        return match args.first()?.as_str() {
            "workspaces" => Some(done(Ok(connections::listing(&workspace, cx)))),
            "talk" => Some(talk::talk(&workspace, all, &args[1..], cx)),
            "reply" => Some(done(talk::reply(&workspace, &args[1..], cx))),
            _ => None,
        };
    };
    let reach = match wanted.ok_or("-w needs a workspace: run `nucli workspaces`.".to_string()) {
        Ok(wanted) => connections::pick(all, &wanted),
        Err(error) => Err(error),
    };
    let reach = match reach {
        Ok(reach) => reach,
        Err(error) => return Some(done(Err(error))),
    };
    let full = reach.full();
    let told = !reads(&words);
    let answer = match reach.end.key() {
        None => self::answer(&reach.end.id, None, &workspace, &words, cx),
        Some(key) => match reachable(key, &reach, &workspace, &words, cx) {
            Ok(uplink) => later(async move |cx| command(uplink, key, &reach, workspace, words, cx).await, cx),
            Err(answer) => answer,
        },
    };
    Some(Box::new(move || match answer() {
        Ok(text) if told => Ok(format!("{full}:\n{}", aimed(&text, &full))),
        Ok(text) => Ok(format!("{full}:\n{text}")),
        Err(error) => Err(format!("{full}:\n{}", aimed(&error, &full))),
    }))
}

pub fn reachable(key: Key, reach: &Reach, from: &str, args: &[String], cx: &mut App) -> Result<Entity<Uplink>, Answer> {
    let refused = |reason: String| Err(done(Err(reason)));
    let device = &reach.device;
    let Some(uplink) = uplink::uplink(cx) else { return refused("Uplink is off.".into()) };
    let Some((catalog, since)) = uplink.read(cx).known(&key) else {
        return refused(format!("{device} is offline, and nothing is known yet since Nucli started."));
    };
    let Some(there) = connections::there(catalog, &reach.end.id) else {
        return refused(format!("{device} does not share it any more."));
    };
    if let Some(at) = since {
        let answer = saved(args, catalog, there, connections::look(&reach.end, cx).as_ref(), &key);
        if answer.is_none() {
            uplink.update(cx, |uplink, _| uplink.missed.insert((from.into(), key)));
        }
        let at = connections::since(at);
        return Err(done(match answer {
            Some(text) => text.map(|text| format!("({device} is offline since {at}, this is from then)\n{text}")),
            None => Err(format!(
                "{device} is offline since {at}, so nothing was done. Only tabs, projects, idea tree, idea list and idea show answer from what was known then. A [nucli] line tells you when it is back."
            )),
        }));
    }
    if !catalog.control && !reads(args) {
        return refused(format!(
            "{device} lets this computer only watch, so only reading works there. The user can allow control there in Settings › Uplink."
        ));
    }
    Ok(uplink)
}

pub async fn command(
    uplink: Entity<Uplink>,
    key: Key,
    reach: &Reach,
    from: String,
    args: Vec<String>,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let request = Request::Command { workspace: reach.end.id.clone(), from, args };
    let answered = cx.update(|cx| uplink.update(cx, |uplink, _| uplink.ask(key, request)));
    match answered.await {
        Ok(Response::Answer { value }) => Ok(value.as_str().unwrap_or_default().to_string()),
        Ok(Response::Failed { reason }) => Err(reason),
        _ => Err(format!("{} did not answer.", reach.device)),
    }
}

fn saved(
    args: &[String],
    catalog: &Catalog,
    there: &RemoteWorkspace,
    look: Option<&Look>,
    key: &Key,
) -> Option<Result<String, String>> {
    let projects = catalog.projects.iter().filter(|project| project.workspace == there.name);
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["projects"] => {
            let lines: Vec<String> = projects
                .filter(|project| !project.name.is_empty())
                .map(|project| format!("{} · {}", project.name, project.path))
                .collect();
            Some(Ok(if lines.is_empty() { "No projects.".into() } else { lines.join("\n") }))
        }
        ["tabs"] => {
            let mut lines = Vec::new();
            for project in projects {
                let rows: Vec<String> = catalog
                    .tabs
                    .iter()
                    .filter(|tab| tab.workspace == there.name && tab.project == project.path && !tab.panel)
                    .map(|tab| {
                        let program = tab.program.as_deref().or(tab.agent.as_deref()).unwrap_or("-");
                        let id = super::short(&tab.id);
                        format!("  {id}  {program:<14} {:<10} {}", connections::status(tab), tab.title)
                    })
                    .collect();
                match project.name.is_empty() {
                    true if rows.is_empty() => continue,
                    true => lines.push("no project".into()),
                    false => lines.push(format!("{} · {}", project.name, project.path)),
                }
                if rows.is_empty() {
                    lines.push("  no tabs".into());
                }
                lines.extend(rows);
            }
            Some(Ok(if lines.is_empty() { "No tabs.".into() } else { lines.join("\n") }))
        }
        ["idea", words @ ..] => {
            let shared = there.nucleus.as_ref().and_then(|nucleus| nucleus.ideas.as_ref());
            let ideas: Vec<Idea> =
                shared.into_iter().flatten().map(|idea| Idea { tab: idea.tab.clone(), ..idea_in(idea, key) }).collect();
            let state = |id: &str| {
                let tab = look.and_then(|look| look.agents.iter().find(|tab| tab.id == id));
                tab.map(connections::status).unwrap_or("closed".into())
            };
            super::ideas::reading(words, &[&ideas], &Actor::Nucleus, &state)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uplink::protocol::{RemoteIdea, RemoteNucleus, RemoteProject, RemoteTab};

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_workspace_is_taken_out_of_a_command_wherever_it_stands() {
        assert_eq!(split(&words("tabs")), None);
        assert_eq!(split(&words("tabs -w shop")), Some((words("tabs"), Some("shop".into()))));
        assert_eq!(split(&words("read -w shop ab12 3")), Some((words("read ab12 3"), Some("shop".into()))));
        assert_eq!(split(&words("tabs -w")), Some((words("tabs"), None)));
    }

    #[test]
    fn reading_is_told_from_changing() {
        for text in ["tabs", "projects", "agents", "read ab", "screen ab", "notes", "idea tree --all", "idea show plan"]
        {
            assert!(reads(&words(text)), "{text}");
        }
        for text in ["send ab hi", "keys ab y", "new", "close ab", "note a b", "idea add a b", "idea", "open /work"] {
            assert!(!reads(&words(text)), "{text}");
        }
        assert!(!reads(&[]));
    }

    #[test]
    fn the_command_line_lets_every_command_of_the_help_through() {
        let named: Vec<&str> =
            HELP.lines().filter_map(|line| line.strip_prefix("  nucli ")?.split(' ').next()).collect();
        assert!(named.contains(&"talk") && named.contains(&"reply"));
        for command in named.into_iter().filter(|command| !command.starts_with('<')) {
            assert!(crate::cli::COMMANDS.contains(&command), "{command}");
        }
    }

    #[test]
    fn a_guest_carries_where_it_comes_from() {
        let here = End { computer: None, id: "personal".into() };
        let away = End { computer: Some("key".into()), id: "personal".into() };
        for from in [here, away] {
            let guest = parse(&caller("shop", &from)).unwrap();
            assert_eq!((guest.workspace.as_str(), guest.from), ("shop", from));
        }
        assert!(parse("shop").is_none());
    }

    #[test]
    fn replies_name_commands_that_work_there() {
        let text = "Typed into ab12. Check it with `nucli read ab12`, not `git log` or `nucli read ab12 -w home`.";
        let aimed = aimed(text, "studio/shop");
        assert!(
            aimed.contains("`nucli read ab12 -w studio/shop`, not `git log` or `nucli read ab12 -w home`"),
            "{aimed}"
        );
    }

    #[test]
    fn the_instructions_of_a_workspace_are_one_line_for_its_agents() {
        assert_eq!(rules(" \n"), None);
        let rules = rules("- Small commits\n\n- Never push\n").unwrap();
        assert!(rules.ends_with("- Small commits / - Never push") && !rules.contains('\n'), "{rules}");
    }

    #[test]
    fn an_offline_computer_answers_from_what_was_known() {
        let idea = RemoteIdea { id: "login".into(), title: "Login page".into(), ..Default::default() };
        let there = RemoteWorkspace {
            id: "s".into(),
            name: "Shop".into(),
            nucleus: Some(RemoteNucleus { ideas: Some(vec![idea]), ..Default::default() }),
            ..Default::default()
        };
        let project = |name: &str, workspace: &str| RemoteProject {
            path: format!("/work/{name}"),
            name: name.into(),
            workspace: workspace.into(),
            ..Default::default()
        };
        let tab = RemoteTab {
            id: "0123456789".into(),
            title: "Checkout".into(),
            project: "/work/web".into(),
            workspace: "Shop".into(),
            activity: crate::session::Activity::Waiting,
            ..Default::default()
        };
        let catalog = Catalog {
            projects: vec![project("web", "Shop"), project("diary", "Home")],
            tabs: vec![tab],
            ..Default::default()
        };
        let ask = |text: &str| saved(&words(text), &catalog, &there, None, &[0; 32]);
        assert_eq!(ask("projects"), Some(Ok("web · /work/web".into())));
        let tabs = ask("tabs").unwrap().unwrap();
        assert!(tabs.contains("01234567") && tabs.contains("waiting") && !tabs.contains("diary"), "{tabs}");
        assert_eq!(ask("idea tree"), Some(Ok("login · Login page".into())));
        assert!(ask("idea show login").unwrap().unwrap().contains("Login page"));
        assert_eq!(ask("read 0123"), None);
    }
}
