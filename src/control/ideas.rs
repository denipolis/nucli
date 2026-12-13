use gpui::App;
use serde::Serialize;

use super::{caller_place, find, find_tab_id};
use crate::ideas::{self, Actor, Event, Idea, Recorded};
use crate::persist::{Note, Side};
use crate::session::Kind;
use crate::store;

pub const HELP: &str = "Track the work on an idea and the questions it raises. Replies are JSON.

  nucli idea assign <idea> <tab> [<note>]     assign an idea to an agent tab; its progress shows on
                                              the note <note>, else <idea> (made when missing), which the
                                              plan note lists
  nucli idea child <idea> <child-idea> <tab>  assign a child idea to an agent you started with nucli new
  nucli idea list                             the ideas you see: progress, blockers, results, open questions
  nucli idea show <idea>                      an idea and its activity, in order
  nucli idea step <idea> <step> <text>        plan a step
  nucli idea done <idea> <step>               complete a step
  nucli idea report <idea> <text>             say in one line what you did
  nucli idea block <idea> <blocker> <text>    report what blocks you
  nucli idea unblock <idea> <blocker>         clear a blocker
  nucli idea result <idea> <text>             report a result
  nucli idea ask <idea> <question> <text> [<option>...]
                                              ask the user, with suggested answers; the answer is typed
                                              into your prompt as [nucli] idea <idea>: answer to ...
  nucli idea answer <idea> <question> <text>  answer a question once (the user and the Nucleus)

An agent works on the ideas assigned to it; the user and the Nucleus on all of them.
Messages sent to or by an idea's agent with nucli send, and the [nucli] lines it gets, join its activity.
IDs are up to 64 ASCII letters, digits, - and _. Idea IDs are unique across workspaces; step, blocker
and question IDs within their idea. Repeating a command changes nothing.
Permission prompts stay with nucli screen and nucli keys, change reviews with nucli review.
";

fn id(value: &str) -> Result<String, String> {
    let fits = value.len() <= 64
        && value.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    match fits {
        true => Ok(value.into()),
        false => Err(format!("\"{value}\" is not an ID: use up to 64 ASCII letters, digits, - and _.")),
    }
}

fn text(value: &str) -> Result<String, String> {
    match value.trim().is_empty() {
        true => Err("Give a text that is not empty.".into()),
        false => Ok(value.into()),
    }
}

fn json(value: impl Serialize) -> Result<String, String> {
    serde_json::to_string(&value).map_err(|error| error.to_string())
}

pub(super) fn actor(caller: Option<&str>, cx: &App) -> Actor {
    match caller {
        None => Actor::User,
        Some(tab) if super::is_nucleus(Some(tab), cx) => Actor::Nucleus,
        Some(tab) => Actor::Tab(tab.into()),
    }
}

fn workspace_of_idea(caller: Option<&str>, idea: &str, actor: &Actor, cx: &App) -> Result<String, String> {
    let store = store::store(cx).read(cx);
    let own = caller.and_then(|caller| caller_place(&store.workspaces, caller)).map(|place| place.workspace);
    store
        .workspaces
        .iter()
        .filter(|workspace| !workspace.closed && own.as_ref().is_none_or(|own| *own == workspace.id))
        .find(|workspace| workspace.nucleus.ideas.iter().any(|known| known.id == idea && known.visible_to(actor)))
        .map(|workspace| workspace.id.clone())
        .ok_or_else(|| format!("No idea {idea} here. Run `nucli idea list`."))
}

pub(super) fn handle(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<String, String> {
    let actor = actor(caller, cx);
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => Ok(HELP.into()),
        ["list"] => list(caller, &actor, cx),
        ["show", idea] => {
            let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
            let store = store::store(cx).read(cx);
            let ideas = &store.workspace(&workspace).ok_or("The workspace is closed.")?.nucleus.ideas;
            json(ideas.iter().find(|known| known.id == *idea))
        }
        ["assign", idea, tab, note @ ..] if note.len() <= 1 => {
            if !actor.manages() {
                return Err("Only the user or the Nucleus assigns an idea.".into());
            }
            let note = note.first().map(|note| note.to_string());
            assign(caller, actor, id(idea)?, tab, note, None, cx)
        }
        ["child", parent, idea, tab] => {
            let workspace = workspace_of_idea(caller, parent, &actor, cx)?;
            let owns = store::store(cx)
                .read(cx)
                .workspace(&workspace)
                .and_then(|state| state.nucleus.ideas.iter().find(|known| known.id == *parent))
                .is_some_and(|known| matches!(&actor, Actor::Tab(tab) if *tab == known.tab));
            if !owns {
                return Err(format!("Only the agent idea {parent} is assigned to links children to it."));
            }
            assign(caller, actor, id(idea)?, tab, None, Some(parent.to_string()), cx)
        }
        ["step", idea, step, words] => {
            record(caller, actor, idea, Event::Step { id: id(step)?, text: text(words)? }, cx)
        }
        ["done", idea, step] => record(caller, actor, idea, Event::Done { step: id(step)? }, cx),
        ["report", idea, words] => record(caller, actor, idea, Event::Action { text: text(words)? }, cx),
        ["block", idea, blocker, words] => {
            record(caller, actor, idea, Event::Blocker { id: id(blocker)?, text: text(words)? }, cx)
        }
        ["unblock", idea, blocker] => record(caller, actor, idea, Event::Unblocked { blocker: id(blocker)? }, cx),
        ["result", idea, words] => record(caller, actor, idea, Event::Result { text: text(words)? }, cx),
        ["ask", idea, question, words, options @ ..] => {
            let options = options.iter().map(|option| text(option)).collect::<Result<_, _>>()?;
            record(caller, actor, idea, Event::Question { id: id(question)?, text: text(words)?, options }, cx)
        }
        ["answer", idea, question, words] => {
            record(caller, actor, idea, Event::Answer { question: id(question)?, text: text(words)? }, cx)
        }
        _ => Err("Run `nucli idea help` for the commands.".into()),
    }
}

fn list(caller: Option<&str>, actor: &Actor, cx: &App) -> Result<String, String> {
    #[derive(Serialize)]
    struct Summary<'a> {
        id: &'a str,
        tab: &'a str,
        note: Option<&'a str>,
        parent: Option<&'a str>,
        progress: (usize, usize),
        blockers: Vec<&'a str>,
        results: Vec<&'a str>,
        pending: Vec<&'a str>,
    }
    let store = store::store(cx).read(cx);
    let own = caller.and_then(|caller| caller_place(&store.workspaces, caller)).map(|place| place.workspace);
    let ideas: Vec<Summary> = store
        .workspaces
        .iter()
        .filter(|workspace| !workspace.closed && own.as_ref().is_none_or(|own| *own == workspace.id))
        .flat_map(|workspace| &workspace.nucleus.ideas)
        .filter(|idea| idea.visible_to(actor))
        .map(|idea| Summary {
            id: &idea.id,
            tab: crate::control::short(&idea.tab),
            note: idea.note.as_deref(),
            parent: idea.parent.as_deref(),
            progress: idea.progress(),
            blockers: idea.blockers(),
            results: idea.results(),
            pending: idea
                .pending()
                .into_iter()
                .filter_map(|entry| match &entry.event {
                    Event::Question { id, .. } => Some(id.as_str()),
                    _ => None,
                })
                .collect(),
        })
        .collect();
    json(ideas)
}

fn assign(
    caller: Option<&str>,
    actor: Actor,
    idea: String,
    tab: &str,
    note: Option<String>,
    parent: Option<String>,
    cx: &mut App,
) -> Result<String, String> {
    let session = match &parent {
        None => find(caller, Some(&tab.to_string()), cx)?,
        Some(_) => started_by(caller, tab, cx)?,
    };
    let session = session.read(cx);
    if session.kind != Kind::Agent || session.remote.is_some() {
        return Err(format!("Tab {tab} is not an agent on this computer."));
    }
    let tab = session.id.clone();
    let store = store::store(cx);
    let workspace = store.read(cx).workspace_of(&tab).map(|state| state.id.clone()).ok_or("The tab is gone.")?;
    let elsewhere = store
        .read(cx)
        .workspaces
        .iter()
        .any(|state| state.id != workspace && state.nucleus.ideas.iter().any(|known| known.id == idea));
    if elsewhere {
        return Err(format!("Idea {idea} is used in another workspace."));
    }
    if let Some(note) = &note
        && !store
            .read(cx)
            .workspace(&workspace)
            .is_some_and(|state| state.nucleus.notes.iter().any(|known| known.name == *note))
    {
        return Err(format!("No note {note}. Run `nucli notes`."));
    }
    let note = parent.is_none().then(|| note.unwrap_or_else(|| idea.clone()));
    let assigned = Idea { id: idea.clone(), tab: tab.clone(), note: note.clone(), parent, log: Vec::new() };
    let fresh = store.update(cx, |store, cx| {
        let state = store.workspace_mut(&workspace).ok_or("The workspace is closed.")?;
        let fresh = ideas::assign(&mut state.nucleus.ideas, assigned, actor)?;
        let missing = note.filter(|name| !state.nucleus.notes.iter().any(|known| known.name == *name));
        if let Some(name) = missing {
            store.set_note(&workspace, Note { name, side: Side::Left, ..Default::default() }, cx);
        }
        if fresh {
            store.changed(cx);
        }
        Ok::<_, String>(fresh)
    })?;
    if fresh && let Some(session) = store.read(cx).session(&tab).cloned() {
        let line = format!("[nucli] idea {idea} is assigned to you. Run `nucli idea help` and report your work on it.");
        session.update(cx, |session, _| session.inbox.push(line));
    }
    Ok(format!("Idea {idea} is assigned to {}.", crate::control::short(&tab)))
}

fn started_by(caller: Option<&str>, tab: &str, cx: &App) -> Result<gpui::Entity<crate::session::Session>, String> {
    let store = store::store(cx).read(cx);
    let started: Vec<String> = store
        .sessions
        .iter()
        .filter(|(_, session)| session.read(cx).launched_by.as_deref() == caller)
        .map(|(id, _)| id.clone())
        .collect();
    let id = find_tab_id(&started, tab).map_err(|_| format!("You started no tab {tab} with `nucli new`."))?;
    store.session(id).cloned().ok_or_else(|| format!("Tab {tab} is gone."))
}

fn record(caller: Option<&str>, actor: Actor, idea: &str, event: Event, cx: &mut App) -> Result<String, String> {
    let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
    match ideas::record_in(&workspace, idea, actor, event, cx)? {
        Recorded::New(entry) | Recorded::Repeated(entry) => json(entry),
    }
}
