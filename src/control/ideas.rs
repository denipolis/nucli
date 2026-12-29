use gpui::App;
use serde::Serialize;

use super::computers::{started_there, take_on};
use super::{caller_place, find, find_tab_id, home, locate, scope};
use crate::ideas::{self, Actor, Event, Idea, PLAN, Recorded, Status};
use crate::session::Kind;
use crate::store;
use crate::uplink::mirror_id;
use crate::uplink::wire::Key;

pub const HELP: &str = "Track all work as ideas: the plan, its pieces of work, their steps and the agents on them.
`list` and `show` reply in JSON.

  nucli idea add <idea> <title> [--parent <idea>|-] [--tab <tab>] [--status <status>] [--color <color>]
                 [--text <text>] [--summary <summary>]             add an idea under <parent>, else under the plan (made when
                                              missing); --parent - makes it a card of its own
  nucli idea title <idea> <title>             rename an idea
  nucli idea text <idea> <text> [--summary <summary>]               set its details (Markdown; \\n starts a new line)
  nucli idea move <idea> <status>             set its status: todo, working, blocked, review, done or
                                              dropped (not needed); todo keeps a question, blocker or
                                              waiting agent in To Do
  nucli idea check <idea>                     mark it done; confirms the user's check of it
  nucli idea reject <idea> <reason>           refuse the user's check of it: the reason shows on it
  nucli idea reopen <idea>                    mark it to do again
  nucli idea parent <idea> <parent>           put it under another idea
  nucli idea parent <idea> --none             make it top-level with its own card (- also works)
  nucli idea color <idea> <color>|-           color it and its children
  nucli idea card <idea> [--hide]             show the idea's card beside the chat, or hide it; hiding
                                              changes nothing on the idea
  nucli idea remove <idea>... | --all         remove ideas with their children and cards
  nucli idea tree [--all]                     the open ideas as a tree: status, agent, progress, checks;
                                              --all adds the finished ones
  nucli idea assign <idea> <tab> [<note>]     assign or reassign an idea to an agent tab; a new idea is a card of
                                              its own, shown on the note <note>, else <idea>
  nucli idea child <idea> <child-idea> <tab>  assign a child idea to an agent you started with nucli new
  nucli idea list [--all]                     the open ideas you see: progress, blockers, open questions;
                                              --all adds the finished ones
  nucli idea show <idea>                      an idea and its activity, in order
  nucli idea step <idea> <step> <text> [--summary <summary>]        plan a step
  nucli idea done <idea> <step>               complete a step
  nucli idea report <idea> <text> [--summary <summary>]             record what you did
  nucli idea block <idea> <blocker> <text> [--summary <summary>]    report what blocks you
  nucli idea unblock <idea> <blocker>         clear a blocker
  nucli idea result <idea> <text> [--summary <summary>]             report a result
  nucli idea ask <idea> [--about <descendant>] <question> <text> [<option>...] [--summary <summary>]
                 [--file <path>]... [--option-file <number> <path>]...
                                              ask on the idea that the decision concerns, with options
                                              in order and the recommendation first; use --about when
                                              asking from a parent about a descendant. The answer comes
                                              back as [nucli] idea <idea>: answer to ...
                                              --file attaches a picture, a Markdown file or any other file
                                              to the question, --option-file to one option (1 is the first):
                                              the user sees the pictures on the question, side by side for
                                              the options. Nucli keeps a copy, so the file may change or go
  nucli idea answer <idea> <question> <text>  answer a question once (the user and the Nucleus)

The plan card lists each piece of work by status. A direct child with steps or an agent also gets its own
card beside the chat. Click its line in the plan to find it. The Board shows all pieces of work.
An agent works on the ideas assigned to it and may move and describe them; the user and the Nucleus on all.
Messages sent to or by an idea's agent with nucli send, and the [nucli] lines it gets, join its activity.
IDs are up to 64 ASCII letters, digits, - and _. Idea IDs are unique; step, blocker
and question IDs within their idea. Repeating a command changes nothing.
Use --summary for a single sentence (up to 120 characters) visible to the user. Keep full Markdown details in text.
Put every user decision on its idea with nucli idea ask. Keep decision options out of idea text and notes.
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
        false => Ok(super::unescape(value).trim_end().to_string()),
    }
}

fn validate_summary(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.contains(['\n', '\r']) || value.chars().count() > ideas::SUMMARY_LIMIT {
        return Err(format!(
            "--summary must be one nonempty line of at most {} characters. Shorten it.",
            ideas::SUMMARY_LIMIT
        ));
    }
    Ok(value.to_string())
}

fn summary_flag<'a>(args: &'a [&'a str]) -> Result<(&'a [&'a str], String), String> {
    match args {
        [rest @ .., "--summary", value] => Ok((rest, validate_summary(value)?)),
        [.., "--summary"] => Err("--summary needs a short sentence.".into()),
        _ => Ok((args, String::new())),
    }
}

fn content(words: &str, rest: &[&str]) -> Result<(String, String), String> {
    let (rest, summary) = summary_flag(rest)?;
    if !rest.is_empty() {
        return Err("Use <text> [--summary <summary>].".into());
    }
    Ok((words.to_string(), summary))
}

fn full_idea(mut idea: Idea) -> Idea {
    idea.fork = None;
    idea.tab = idea.tab.map(|tab| crate::uplink::plain_id(&tab).to_string());
    idea.project = idea.project.map(|path| crate::uplink::place::plain(&path).into());
    idea.fill_summaries();
    idea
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

fn parent_id(value: &str) -> Option<&str> {
    (!matches!(value, "" | "-" | "none" | "--none")).then_some(value)
}

fn parent_target<'a>(args: &[&'a str]) -> Result<Option<&'a str>, String> {
    match args {
        [value] | ["--parent", value] => Ok(parent_id(value)),
        _ => Err("Run `nucli idea parent <idea> <parent>|--none`.".into()),
    }
}

fn workspace_of_idea(caller: Option<&str>, idea: &str, actor: &Actor, cx: &App) -> Result<String, String> {
    let store = store::store(cx).read(cx);
    let near = caller.filter(|caller| !crate::uplink::is_mirror(caller));
    let own = near.and_then(|caller| caller_place(&store.workspaces, caller)).map(|place| place.workspace);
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
        ["list" | "tree"] | ["list" | "tree", "--all"] => {
            let store = store::store(cx).read(cx);
            let near = caller.filter(|caller| !crate::uplink::is_mirror(caller));
            let own = near.and_then(|caller| caller_place(&store.workspaces, caller)).map(|place| place.workspace);
            let open = |state: &&store::Workspace| !state.closed && own.as_ref().is_none_or(|own| *own == state.id);
            let ideas: Vec<&[Idea]> =
                store.workspaces.iter().filter(open).map(|state| state.nucleus.ideas.as_slice()).collect();
            let status = |tab: &str| {
                store.session(tab).map(|session| super::status(session.read(cx))).unwrap_or("closed".into())
            };
            reading(&words, &ideas, &actor, &status).unwrap_or_else(|| Err("Run `nucli idea help`.".into()))
        }
        ["add", idea, title, rest @ ..] => add(caller, &actor, idea, title, rest, cx),
        ["title", idea, words] => {
            let title = text(words)?.trim().to_string();
            edit(caller, &actor, idea, false, cx, move |_, idea| {
                idea.title = title;
                Ok(())
            })
        }
        ["text", idea, words, rest @ ..] => {
            let (body, summary) = content(words, rest)?;
            edit(caller, &actor, idea, false, cx, move |_, idea| {
                idea.text = super::unescape(&body).trim_end().to_string();
                idea.summary = summary;
                Ok(())
            })
        }
        ["move", idea, status] => move_idea(caller, &actor, idea, status_named(status)?, cx),
        ["check", idea] => edit(caller, &actor, idea, true, cx, |_, idea| {
            ideas::set_status(idea, Status::Done);
            Ok(())
        }),
        ["reopen", idea] => edit(caller, &actor, idea, true, cx, |_, idea| {
            ideas::set_status(idea, Status::Todo);
            Ok(())
        }),
        ["reject", idea, reason] => {
            let reason = text(reason)?.split_whitespace().collect::<Vec<_>>().join(" ");
            edit(caller, &actor, idea, true, cx, move |_, idea| match idea.checking() {
                true => {
                    idea.check = Some(crate::persist::Check::Rejected(reason, std::time::Instant::now()));
                    Ok(())
                }
                false => Err(format!("The user did not check idea {}.", idea.id)),
            })
        }
        ["color", idea, color] => {
            let color = match *color {
                "-" | "none" => None,
                name => Some(super::color_named(name)?),
            };
            edit(caller, &actor, idea, true, cx, move |_, idea| {
                idea.color = color;
                Ok(())
            })
        }
        ["parent", idea, args @ ..] => {
            let parent = parent_target(args)?;
            let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
            manages(&actor)?;
            let id = idea.to_string();
            ideas::change(&workspace, cx, |nucleus| ideas::set_parent(&mut nucleus.ideas, &id, parent))?;
            Ok(format!("Moved idea {id}."))
        }
        ["card", idea, flag @ ..] if flag.is_empty() || *flag == ["--hide"] => {
            manages(&actor)?;
            let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
            let (id, shown) = (idea.to_string(), flag.is_empty());
            ideas::change(&workspace, cx, |nucleus| {
                match shown {
                    true => ideas::show(&mut nucleus.notes, &mut nucleus.ideas, &id),
                    false => ideas::hide(&mut nucleus.notes, &mut nucleus.ideas, &id),
                }
                .then_some(())
                .ok_or_else(|| format!("Idea {id} has no card to {}.", if shown { "show" } else { "hide" }))
            })?;
            Ok(format!("{} the card of idea {id}.", if shown { "Showed" } else { "Hid" }))
        }
        ["remove", "--all"] => {
            manages(&actor)?;
            let workspace = super::note_workspace(caller, cx)?;
            ideas::change(&workspace, cx, |nucleus| {
                let ids: Vec<String> = nucleus.ideas.iter().map(|idea| idea.id.clone()).collect();
                for id in ids {
                    ideas::remove(&mut nucleus.notes, &mut nucleus.ideas, &id);
                }
                Ok(())
            })?;
            Ok("Removed every idea.".into())
        }
        ["remove", first, rest @ ..] => {
            manages(&actor)?;
            let mut removed = Vec::new();
            for idea in std::iter::once(first).chain(rest) {
                let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
                ideas::change(&workspace, cx, |nucleus| {
                    Ok(ideas::remove(&mut nucleus.notes, &mut nucleus.ideas, idea))
                })?;
                removed.push(idea.to_string());
            }
            Ok(format!("Removed {}.", removed.join(", ")))
        }
        ["show", idea] => {
            let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
            let store = store::store(cx).read(cx);
            let ideas = &store.workspace(&workspace).ok_or("The workspace is closed.")?.nucleus.ideas;
            reading(&["show", idea], &[ideas], &actor, &|_| String::new()).ok_or("The idea is gone.")?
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
                .is_some_and(|known| matches!(&actor, Actor::Tab(tab) if Some(tab) == known.tab.as_ref()));
            if !owns {
                return Err(format!("Only the agent idea {parent} is assigned to links children to it."));
            }
            assign(caller, actor, id(idea)?, tab, None, Some((parent.to_string(), workspace)), cx)
        }
        ["step", idea, step, words, rest @ ..] => {
            let (text, summary) = content(words, rest)?;
            let text = self::text(&text)?;
            record(caller, actor, idea, Event::Step { id: id(step)?, text, summary }, cx)
        }
        ["done", idea, step] => record(caller, actor, idea, Event::Done { step: id(step)? }, cx),
        ["report", idea, words, rest @ ..] => {
            let (text, summary) = content(words, rest)?;
            let text = self::text(&text)?;
            record(caller, actor, idea, Event::Action { text, summary }, cx)
        }
        ["block", idea, blocker, words, rest @ ..] => {
            let (text, summary) = content(words, rest)?;
            let text = self::text(&text)?;
            record(caller, actor, idea, Event::Blocker { id: id(blocker)?, text, summary }, cx)
        }
        ["unblock", idea, blocker] => record(caller, actor, idea, Event::Unblocked { blocker: id(blocker)? }, cx),
        ["result", idea, words, rest @ ..] => {
            let (text, summary) = content(words, rest)?;
            let text = self::text(&text)?;
            record(caller, actor, idea, Event::Result { text, summary }, cx)
        }
        ["ask", idea, args @ ..] => record(caller, actor, idea, question_event(args)?, cx),
        ["answer", idea, question, words] => {
            record(caller, actor, idea, Event::Answer { question: id(question)?, text: text(words)? }, cx)
        }
        _ => Err("Run `nucli idea help` for the commands.".into()),
    }
}

pub(super) fn reading(
    words: &[&str],
    ideas: &[&[Idea]],
    actor: &Actor,
    status: &dyn Fn(&str) -> String,
) -> Option<Result<String, String>> {
    Some(match words {
        ["list"] => list(ideas, actor, false),
        ["list", "--all"] => list(ideas, actor, true),
        ["tree"] => Ok(tree(ideas, actor, false, status)),
        ["tree", "--all"] => Ok(tree(ideas, actor, true, status)),
        ["show", id] => match ideas.iter().flat_map(|ideas| ideas.iter()).find(|known| known.id == *id) {
            Some(idea) => json(full_idea(idea.clone())),
            None => Err(format!("No idea {id} here. Run `nucli idea list`.")),
        },
        _ => return None,
    })
}

fn question_event(args: &[&str]) -> Result<Event, String> {
    let (words, files) = crate::kept::parted(args);
    if crate::kept::unsent(&words) {
        return Err("The Nucli on your computer is older and sends no files with a question. Ask again without --file and --option-file and name the paths in the question.".into());
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (about, args) = match words.as_slice() {
        ["--about", target, rest @ ..] => (Some(id(target)?), rest),
        args => (None, args),
    };
    let [question, words, options @ ..] = args else {
        return Err("Run `nucli idea help` for the question syntax.".into());
    };
    let (options, summary) = summary_flag(options)?;
    let options: Vec<String> = options.iter().map(|option| text(option)).collect::<Result<_, _>>()?;
    if let Some(missing) = files.iter().filter_map(|file| file.option).find(|option| *option >= options.len()) {
        return Err(format!("The question has no option {}, so no file goes to it.", missing + 1));
    }
    Ok(Event::Question { summary, id: id(question)?, text: text(words)?, options, about, files })
}

fn manages(actor: &Actor) -> Result<(), String> {
    match actor.manages() {
        true => Ok(()),
        false => Err("Only the user or the Nucleus does that.".into()),
    }
}

fn status_named(name: &str) -> Result<Status, String> {
    Status::parse(name).ok_or_else(|| {
        let names: Vec<&str> = Status::ALL.iter().map(|status| status.name()).collect();
        format!("No status \"{name}\". These exist: {}.", names.join(", "))
    })
}

fn move_idea(caller: Option<&str>, actor: &Actor, id: &str, target: Status, cx: &mut App) -> Result<String, String> {
    let workspace = workspace_of_idea(caller, id, actor, cx)?;
    let store = store::store(cx).read(cx);
    let state = store.workspace(&workspace).ok_or("The workspace is closed.")?;
    let idea = state.nucleus.ideas.iter().find(|idea| idea.id == id).ok_or("The idea is gone.")?;
    let parked = target == Status::Todo && actor.manages() && {
        let waiting = |tab: &str| {
            store.session(tab).is_some_and(|session| {
                let session = session.read(cx);
                session.exit.is_none() && session.activity == crate::session::Activity::Waiting
            })
        };
        needs_user(&state.nucleus.ideas, idea, waiting)
    };
    let found = ideas::change(&workspace, cx, |nucleus| {
        let idea = nucleus.ideas.iter_mut().find(|idea| idea.id == id).ok_or("The idea is gone.")?;
        match parked {
            true => ideas::park(idea),
            false => ideas::set_status(idea, target),
        }
        Ok(changed(idea))
    })?;
    Ok(found)
}

fn needs_user(ideas: &[Idea], root: &Idea, waiting: impl Fn(&str) -> bool) -> bool {
    root.status == Status::Blocked
        || ideas::family(ideas, root).into_iter().any(|idea| {
            !idea.pending().is_empty() || !idea.blockers().is_empty() || idea.tab.as_deref().is_some_and(&waiting)
        })
}

fn edit(
    caller: Option<&str>,
    actor: &Actor,
    idea: &str,
    managed: bool,
    cx: &mut App,
    change: impl FnOnce(&Actor, &mut Idea) -> Result<(), String>,
) -> Result<String, String> {
    let workspace = workspace_of_idea(caller, idea, actor, cx)?;
    if managed {
        manages(actor)?;
    }
    let found = ideas::change(&workspace, cx, |nucleus| {
        let found = nucleus.ideas.iter_mut().find(|known| known.id == idea).ok_or("The idea is gone.")?;
        change(actor, found)?;
        Ok(changed(found))
    })?;
    Ok(found)
}

fn changed(idea: &Idea) -> String {
    format!("Idea {} is {}.", idea.id, idea.status.name())
}

fn recorded(idea: &str, recorded: &Recorded) -> String {
    match recorded {
        Recorded::New(_) => format!("Recorded on idea {idea}."),
        Recorded::Repeated => format!("Already recorded on idea {idea}."),
    }
}

#[derive(Serialize)]
struct Summary<'a> {
    id: &'a str,
    title: &'a str,
    text: &'a str,
    summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    log: Option<Vec<ideas::Entry>>,
    status: &'a str,
    tab: Option<&'a str>,
    note: Option<&'a str>,
    parent: Option<&'a str>,
    progress: (usize, usize),
    checking: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    hidden: bool,
}

fn summary(idea: &Idea) -> Summary<'_> {
    Summary {
        id: &idea.id,
        title: idea.title(),
        text: &idea.text,
        summary: idea.summary(),
        log: None,
        status: idea.status.name(),
        tab: idea.tab.as_deref().map(crate::control::short),
        note: idea.note.as_deref(),
        parent: idea.parent.as_deref(),
        progress: idea.progress(),
        checking: idea.checking(),
        hidden: idea.hidden,
    }
}

fn add(
    caller: Option<&str>,
    actor: &Actor,
    idea: &str,
    title: &str,
    rest: &[&str],
    cx: &mut App,
) -> Result<String, String> {
    manages(actor)?;
    let mut fresh = Idea { id: id(idea)?, title: text(title)?.trim().to_string(), ..Default::default() };
    let mut parent = (fresh.id != PLAN).then(|| PLAN.to_string());
    let mut agent = None;
    let mut flags = rest.iter();
    while let Some(flag) = flags.next() {
        let value = *flags.next().ok_or(format!("{flag} needs a value."))?;
        match *flag {
            "--parent" => parent = parent_id(value).map(String::from),
            "--tab" => agent = Some(value),
            "--status" => fresh.status = status_named(value)?,
            "--color" => fresh.color = Some(super::color_named(value)?),
            "--text" => fresh.text = super::unescape(value).trim_end().to_string(),
            "--summary" => fresh.summary = validate_summary(value)?,
            _ => return Err(format!("Unknown option {flag}. Run `nucli idea help`.")),
        }
    }
    if fresh.text.is_empty() && !fresh.summary.is_empty() {
        fresh.text = fresh.summary.clone();
    }
    fresh.parent = parent;
    let agent = agent.map(|tab| wanted(caller, tab, cx)).transpose()?;
    let workspace = match &agent {
        Some(agent) => agent.workspace(caller, None, cx)?,
        None => super::note_workspace(caller, cx)?,
    };
    if let Some(holder) = holder(&fresh.id, cx) {
        return Err(match holder == workspace || *actor == Actor::User {
            true => format!("Idea {} exists. Run `nucli idea tree`.", fresh.id),
            false => reserved(&fresh.id),
        });
    }
    fresh.tab = agent.map(|agent| agent.taken_on(caller, &workspace, cx)).transpose()?;
    let (id, tab, by) = (fresh.id.clone(), fresh.tab.clone(), actor.clone());
    ideas::change(&workspace, cx, |nucleus| {
        if fresh.parent.as_deref() == Some(PLAN) {
            ideas::ensure_plan(&mut nucleus.notes, &mut nucleus.ideas);
        }
        ideas::assign(&mut nucleus.ideas, fresh, by)
    })?;
    if let Some(tab) = tab {
        tell_assigned(&id, &tab, cx);
    }
    Ok(format!("Added idea {id}."))
}

enum Wanted {
    Here(String),
    There(Key, String),
}

impl Wanted {
    fn workspace(&self, caller: Option<&str>, idea: Option<&str>, cx: &App) -> Result<String, String> {
        let store = store::store(cx).read(cx);
        match self {
            Wanted::Here(tab) => store.workspace_of(tab).map(|state| state.id.clone()).ok_or("The tab is gone.".into()),
            Wanted::There(key, tab) => {
                let known = || {
                    let led = store.home_of(&mirror_id(key, tab)).map(String::from);
                    idea.and_then(|idea| holder(idea, cx)).or(led).filter(|_| caller.is_none() && scope().is_none())
                };
                known().or_else(|| home(caller, cx)).ok_or("No open workspace.".into())
            }
        }
    }

    fn tab(&self) -> String {
        match self {
            Wanted::Here(tab) => tab.clone(),
            Wanted::There(key, tab) => mirror_id(key, tab),
        }
    }

    fn taken_on(self, caller: Option<&str>, workspace: &str, cx: &mut App) -> Result<String, String> {
        match self {
            Wanted::Here(tab) => Ok(tab),
            Wanted::There(key, tab) => take_on(caller, (key, tab), workspace, cx),
        }
    }
}

fn wanted(caller: Option<&str>, tab: &str, cx: &App) -> Result<Wanted, String> {
    match locate(caller, tab, cx)? {
        Some((key, tab)) => Ok(Wanted::There(key, tab)),
        None => Ok(Wanted::Here(find(caller, Some(&tab.to_string()), cx)?.read(cx).id.clone())),
    }
}

fn holder(idea: &str, cx: &App) -> Option<String> {
    let mut all = store::store(cx).read(cx).workspaces.iter();
    let holds = |state: &&store::Workspace| state.nucleus.ideas.iter().any(|known| known.id == idea);
    all.find(holds).map(|state| state.id.clone())
}

fn reserved(id: &str) -> String {
    format!("The ID {id} cannot be used. Choose another one.")
}

pub(super) fn tell_assigned(idea: &str, tab: &str, cx: &mut App) {
    let store = store::store(cx);
    let capable = |session: &gpui::Entity<crate::session::Session>| session.read(cx).chat.capable;
    let line = assigned_line(idea, store.read(cx).session(tab).is_none_or(capable));
    store.update(cx, |store, cx| store.push_line(tab, line, cx));
}

pub(super) fn assigned_line(idea: &str, read: bool) -> String {
    let result = match read {
        true => "Your last message of a turn is recorded as its result: start it with one sentence of at most 120 characters that tells the user what changed for them, without branch names, commits or file names.".to_string(),
        false => format!("Report on it once, when the work is done: `nucli idea result {idea} '<full result>' --summary '<what changed for the user, at most 120 characters, no branches or commits>'`."),
    };
    format!(
        "[nucli] idea {idea} is assigned to you. {result} A decision for the user: `nucli idea ask {idea} <question> '<prompt>' '<recommended option>' '<other option>' --summary '<one sentence>'`. What the user has to see for it goes on the question: `--file <path>` adds a picture, Markdown or other file, `--option-file <number> <path>` a picture of one option. Blocked: `nucli idea block {idea} <blocker> '<text>' --summary '<one sentence>'`. These need no `nucli idea help`."
    )
}

fn left_out(count: usize) -> Option<String> {
    let ideas = if count == 1 { "finished idea is" } else { "finished ideas are" };
    (count > 0).then(|| format!("{count} {ideas} left out: `nucli idea tree --all` or `nucli idea show <idea>`."))
}

fn tree(groups: &[&[Idea]], actor: &Actor, all: bool, status: &dyn Fn(&str) -> String) -> String {
    let (mut lines, mut seen) = (Vec::new(), 0);
    for ideas in groups {
        seen += ideas.iter().filter(|idea| idea.visible_to(actor)).count();
        let roots = ideas
            .iter()
            .filter(|idea| idea.parent.is_none() || !ideas.iter().any(|known| Some(&known.id) == idea.parent.as_ref()));
        for root in roots {
            lines.extend(branch(ideas, root, 0, actor, all, status));
        }
    }
    let hidden = seen - lines.len();
    if lines.is_empty() {
        lines.push(if hidden > 0 { "No open ideas.".into() } else { "No ideas.".into() });
    }
    lines.extend(left_out(hidden));
    lines.join("\n")
}

fn branch(
    ideas: &[Idea],
    idea: &Idea,
    depth: usize,
    actor: &Actor,
    all: bool,
    status: &dyn Fn(&str) -> String,
) -> Vec<String> {
    if !all && !ideas::stands(ideas, idea) {
        return Vec::new();
    }
    let mut lines = Vec::new();
    if idea.visible_to(actor) {
        let mut parts = vec![format!("{}{} · {}", "  ".repeat(depth), idea.id, idea.title())];
        let summary = idea.summary();
        parts.extend((!summary.is_empty()).then_some(summary));
        parts.extend((idea.status != Status::Todo).then(|| idea.status.name().to_string()));
        parts.extend(idea.tab.as_ref().map(|tab| format!("tab {} {}", crate::control::short(tab), status(tab))));
        let (done, total) = ideas::progress(&ideas::family(ideas, idea));
        parts.extend((total > 0).then(|| format!("{done}/{total}")));
        parts.extend(idea.checking().then(|| "checking".to_string()));
        parts.extend(idea.note.as_ref().map(|note| match idea.hidden {
            true => "card hidden".to_string(),
            false => format!("card {note}"),
        }));
        lines.push(parts.join(" · "));
    }
    for child in ideas::children(ideas, &idea.id) {
        lines.extend(branch(ideas, child, depth + 1, actor, all, status));
    }
    lines
}

fn list(groups: &[&[Idea]], actor: &Actor, all: bool) -> Result<String, String> {
    #[derive(Serialize)]
    struct Pending<'a> {
        id: &'a str,
        text: &'a str,
        options: &'a [String],
    }
    #[derive(Serialize)]
    struct Summary<'a> {
        id: &'a str,
        title: &'a str,
        summary: String,
        status: &'a str,
        tab: Option<&'a str>,
        note: Option<&'a str>,
        parent: Option<&'a str>,
        progress: (usize, usize),
        blockers: Vec<&'a str>,
        pending: Vec<Pending<'a>>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        hidden: bool,
    }
    let ideas: Vec<Summary> = groups
        .iter()
        .flat_map(|ideas| ideas.iter().filter(move |idea| all || ideas::stands(ideas, idea)))
        .filter(|idea| idea.visible_to(actor))
        .map(|idea| Summary {
            id: &idea.id,
            title: idea.title(),
            summary: idea.summary(),
            status: idea.status.name(),
            tab: idea.tab.as_deref().map(crate::control::short),
            note: idea.note.as_deref(),
            parent: idea.parent.as_deref(),
            progress: idea.progress(),
            hidden: idea.hidden,
            blockers: idea.blockers(),
            pending: idea
                .pending()
                .into_iter()
                .filter_map(|entry| match &entry.event {
                    Event::Question { id, text, options, .. } => Some(Pending { id, text, options }),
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
    parent: Option<(String, String)>,
    cx: &mut App,
) -> Result<String, String> {
    let agent = match &parent {
        None => wanted(caller, tab, cx)?,
        Some(_) => started_by(caller, tab, cx)?,
    };
    let store = store::store(cx);
    if let Wanted::Here(id) = &agent
        && store.read(cx).session(id).is_some_and(|session| {
            let session = session.read(cx);
            session.kind != Kind::Agent && session.running_agent.is_none()
        })
    {
        return Err(format!("Tab {tab} is not an agent."));
    }
    let workspace = match (&agent, &parent) {
        (Wanted::There(..), Some((_, workspace))) => workspace.clone(),
        _ => agent.workspace(caller, Some(&idea), cx)?,
    };
    let parent = parent.map(|(parent, _)| parent);
    let elsewhere = store
        .read(cx)
        .workspaces
        .iter()
        .any(|state| state.id != workspace && state.nucleus.ideas.iter().any(|known| known.id == idea));
    if elsewhere {
        return Err(match actor {
            Actor::User => format!("Idea {idea} is used in another workspace."),
            _ => reserved(&idea),
        });
    }
    let held = store
        .read(cx)
        .workspace(&workspace)
        .and_then(|state| state.nucleus.ideas.iter().find(|known| known.id == idea))
        .map(|known| known.tab.clone());
    if !actor.manages() && held.as_ref().is_some_and(|held| held.as_ref() != Some(&agent.tab())) {
        return Err(format!("Idea {idea} is already assigned."));
    }
    let known = held.is_some();
    if !known
        && let Some(note) = &note
        && !store
            .read(cx)
            .workspace(&workspace)
            .is_some_and(|state| state.nucleus.notes.iter().any(|known| known.name == *note))
    {
        return Err(format!("No note {note}. Run `nucli notes`."));
    }
    let tab = agent.taken_on(caller, &workspace, cx)?;
    let note = note.filter(|_| parent.is_none() && !known);
    let mut assigned = Idea { id: idea.clone(), tab: Some(tab.clone()), note, parent, ..Default::default() };
    let fresh = ideas::change(&workspace, cx, |nucleus| {
        if let Some(found) = nucleus.ideas.iter().find(|found| found.id == assigned.id) {
            assigned.parent = found.parent.clone();
        }
        ideas::assign(&mut nucleus.ideas, assigned, actor)
    })?;
    if fresh {
        tell_assigned(&idea, &tab, cx);
    }
    Ok(format!("Idea {idea} is assigned to {}.", crate::control::short(&tab)))
}

fn started_by(caller: Option<&str>, tab: &str, cx: &App) -> Result<Wanted, String> {
    if let Some((key, tab)) = started_there(caller, tab, cx) {
        return Ok(Wanted::There(key, tab));
    }
    let store = store::store(cx).read(cx);
    let started: Vec<String> = store
        .sessions
        .iter()
        .filter(|(_, session)| session.read(cx).launched_by.as_deref() == caller)
        .map(|(id, _)| id.clone())
        .collect();
    let id = find_tab_id(&started, tab).map_err(|_| format!("You started no tab {tab} with `nucli new`."))?;
    Ok(Wanted::Here(id.to_string()))
}

fn record(caller: Option<&str>, actor: Actor, idea: &str, event: Event, cx: &mut App) -> Result<String, String> {
    let workspace = workspace_of_idea(caller, idea, &actor, cx)?;
    Ok(recorded(idea, &ideas::record_in(&workspace, idea, actor, event, cx)?))
}

#[cfg(test)]
mod move_tests {
    use super::*;

    #[test]
    fn the_assignment_after_a_prompt_is_not_part_of_the_words_shown() {
        use crate::messages::user_text;
        for line in [assigned_line("beds", true), assigned_line("beds", false)] {
            let (own, picture) = ("Water the beds\n\nTwice a week", "\n\n[Image #1]");
            assert_eq!(user_text(&format!("{own}\n\n{line}")).as_deref(), Some(own));
            assert_eq!(user_text(&format!("{own}\n\n{line}{picture}")), Some(format!("{own}{picture}")));
            assert_eq!(user_text(&line).as_deref(), Some(line.as_str()));
        }
        for text in ["Why [nucli] idea beds is assigned to you.", "Look\n\n[nucli] idea beds is blocked: no seeds"] {
            assert_eq!(user_text(text).as_deref(), Some(text));
        }
    }

    #[test]
    fn explicit_summary_is_validated_and_question_options_survive() {
        let long = "x".repeat(ideas::SUMMARY_LIMIT + 1);
        assert!(validate_summary(&long).unwrap_err().contains("120"));
        assert!(validate_summary("two\nlines").is_err());
        assert_eq!(validate_summary(&"é".repeat(ideas::SUMMARY_LIMIT)).unwrap().chars().count(), ideas::SUMMARY_LIMIT);
        let event =
            question_event(&["q", "Full question. Details.", "Yes", "No", "--summary", "Choose an option"]).unwrap();
        assert_eq!(event.summary(), "Choose an option");
        assert!(
            matches!(event, Event::Question { options, text, .. } if options == ["Yes", "No"] && text == "Full question. Details.")
        );
        assert!(content("full", &["--summary", &long]).is_err());
    }

    #[test]
    fn ask_preserves_options_and_accepts_a_descendant() {
        assert_eq!(
            question_event(&["--about", "panel", "color", "Which color?", "Amber", "Blue"]),
            Ok(Event::Question {
                files: Vec::new(),
                summary: String::new(),
                id: "color".into(),
                text: "Which color?".into(),
                options: vec!["Amber".into(), "Blue".into()],
                about: Some("panel".into()),
            }),
        );
        assert!(matches!(question_event(&["color", "Which color?"]), Ok(Event::Question { about: None, .. })));
        assert!(question_event(&["--about", "panel", "color"]).is_err());
        let older = question_event(&["color", "Which color?", "Amber", "Blue", "--file", "/home/mira/plan.md"]);
        assert!(older.unwrap_err().contains("older"));
    }

    #[test]
    fn parent_accepts_each_form_for_a_top_level_idea() {
        for args in [&["-"][..], &["--none"], &[""], &["none"], &["--parent", "-"], &["--parent", ""]] {
            assert_eq!(parent_target(args), Ok(None));
        }
        assert_eq!(parent_target(&["sample"]), Ok(Some("sample")));
        assert_eq!(parent_target(&["--parent", "sample"]), Ok(Some("sample")));
        assert!(parent_target(&[]).is_err());
    }

    #[test]
    fn leaves_out_finished_ideas_with_nothing_open_below() {
        let idea = |id: &str, parent: &str, status| Idea {
            id: id.into(),
            parent: Some(parent.to_string()),
            status,
            ..Default::default()
        };
        let mut ideas = [
            idea("old", PLAN, Status::Done),
            idea("half", PLAN, Status::Done),
            idea("step", "half", Status::Working),
            idea("ticked", PLAN, Status::Done),
            idea("dropped", PLAN, Status::Dropped),
        ];
        ideas[3].check = Some(crate::persist::Check::Pending);
        let shown: Vec<&str> =
            ideas.iter().filter(|idea| ideas::stands(&ideas, idea)).map(|idea| idea.id.as_str()).collect();
        assert_eq!(shown, ["half", "step", "ticked"]);
        assert_eq!(left_out(0), None);
        assert!(left_out(1).unwrap().starts_with("1 finished idea is left out"));
        assert!(left_out(2).unwrap().contains("nucli idea tree --all"));
    }

    #[test]
    fn moving_to_todo_preserves_unresolved_attention() {
        let root = Idea { id: "work".into(), tab: Some("agent".into()), ..Default::default() };
        assert!(!needs_user(std::slice::from_ref(&root), &root, |_| false));
        assert!(needs_user(std::slice::from_ref(&root), &root, |tab| tab == "agent"));
        let child = Idea {
            id: "child".into(),
            parent: Some(root.id.clone()),
            tab: Some("child-agent".into()),
            ..Default::default()
        };
        for event in [
            Event::Question {
                files: Vec::new(),
                summary: String::new(),
                about: None,
                id: "ask".into(),
                text: "Choose".into(),
                options: vec![],
            },
            Event::Blocker { summary: String::new(), id: "access".into(), text: "Access".into() },
        ] {
            let mut family = vec![root.clone(), child.clone()];
            ideas::record(&mut family, "child", Actor::Tab("child-agent".into()), event).unwrap();
            assert!(needs_user(&family, &family[0], |_| false));
        }
    }
}

pub(super) const FORK_HELP: &str = "Work on this idea and its subplan.
  nucli idea list
  nucli idea tree
  nucli idea show <idea>
  nucli idea title <idea> <title>
  nucli idea text <idea> <text> [--summary <summary>]
  nucli idea step <idea> <step> <text> [--summary <summary>]
  nucli idea ask <idea> [--about <descendant>] <question> <text> <option>... [--summary <summary>]
             [--file <path>]... [--option-file <number> <path>]...
  nucli idea propose <idea> <summary>
Questions and proposals wait for the user's approval in the Board.";

fn fork_target<'a>(family: &[&'a Idea], id: &str) -> Result<&'a Idea, String> {
    family.iter().copied().find(|idea| idea.id == id).ok_or_else(|| "That idea is outside this idea chat.".into())
}

pub(super) fn fork(tab: &str, args: &[String], cx: &mut App) -> Result<String, String> {
    let store = store::store(cx);
    let (state, root, fork) = store.read(cx).fork_for_tab(tab).ok_or("The idea chat is gone.")?;
    let family = ideas::family(&state.nucleus.ideas, root);
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let workspace = state.id.clone();
    let root_id = root.id.clone();
    let actor = Actor::Fork(fork.id.clone());
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => Ok(FORK_HELP.into()),
        ["tree"] => {
            let status = |tab: &str| {
                let session = store.read(cx).session(tab);
                session.map(|session| super::status(session.read(cx))).unwrap_or("closed".into())
            };
            Ok(branch(&state.nucleus.ideas, root, 0, &Actor::Nucleus, true, &status).join("\n"))
        }
        ["list"] => json(
            family
                .iter()
                .map(|idea| {
                    let mut item = summary(idea);
                    item.log = Some(full_idea((*idea).clone()).log);
                    if idea.id == root_id {
                        item.parent = None;
                    }
                    item
                })
                .collect::<Vec<_>>(),
        ),
        ["show", target] => {
            let mut idea = fork_target(&family, target)?.clone();
            if idea.id == root_id {
                idea.parent = None;
            }
            json(full_idea(idea))
        }
        ["title" | "text", target, value, rest @ ..] => {
            let target = fork_target(&family, target)?.id.clone();
            let title = words[0] == "title";
            let (value, summary) = if title && rest.is_empty() {
                (text(value)?.trim().to_owned(), String::new())
            } else if !title {
                content(value, rest)?
            } else {
                return Err("Use title <idea> <title>.".into());
            };
            ideas::change(&workspace, cx, move |nucleus| {
                let idea = nucleus.ideas.iter_mut().find(|idea| idea.id == target).ok_or("The idea is gone.")?;
                if title {
                    idea.title = value;
                } else {
                    idea.text = super::unescape(&value).trim_end().to_string();
                    idea.summary = summary;
                }
                Ok(changed(idea))
            })
        }
        ["step", target, step, words, rest @ ..] => {
            let target = fork_target(&family, target)?.id.clone();
            let (text, summary) = content(words, rest)?;
            let event = Event::Step { summary, id: id(step)?, text: self::text(&text)? };
            Ok(recorded(&target, &ideas::record_in(&workspace, &target, actor, event, cx)?))
        }
        ["ask", target, args @ ..] => {
            let target = fork_target(&family, target)?.id.clone();
            let event = question_event(args)?;
            if matches!(&event, Event::Question { options, .. } if options.is_empty()) {
                return Err("Idea chat questions need at least one option.".into());
            }
            Ok(recorded(&target, &ideas::record_in(&workspace, &target, actor, event, cx)?))
        }
        ["propose", target, words] if *target == root_id => {
            let text = text(words)?;
            store.update(cx, |store, cx| {
                let fork = store.fork_mut(&workspace, &root_id).ok_or("The idea chat is gone.")?;
                if fork.proposal.as_ref().is_none_or(|proposal| proposal.text != text) {
                    fork.proposal = Some(crate::idea_fork::Proposal { id: uuid::Uuid::new_v4().to_string(), text });
                    store.changed(cx);
                }
                Ok("Decision ready for approval.".into())
            })
        }
        _ => Err("Run `nucli idea help` for the scoped idea chat commands.".into()),
    }
}

#[cfg(test)]
mod fork_tests {
    use super::*;

    #[test]
    fn fork_scope_contains_only_the_root_and_its_descendants() {
        let idea = |id: &str, parent: Option<&str>| Idea {
            id: id.into(),
            parent: parent.map(str::to_owned),
            ..Default::default()
        };
        let ideas = [
            idea("plan", None),
            idea("work", Some("plan")),
            idea("step", Some("work")),
            idea("detail", Some("step")),
            idea("other", Some("plan")),
            idea("other-step", Some("other")),
        ];
        let family = ideas::family(&ideas, &ideas[1]);
        for id in ["work", "step", "detail"] {
            assert!(fork_target(&family, id).is_ok());
        }
        for id in ["plan", "other", "other-step", "missing"] {
            assert!(fork_target(&family, id).is_err());
        }
    }

    #[test]
    fn fork_questions_require_board_approval() {
        let mut ideas = vec![Idea { id: "work".into(), ..Default::default() }];
        let fork = Actor::Fork("chat".into());
        let question = question_event(&["choice", "Which?", "One"]).unwrap();
        assert!(ideas::record(&mut ideas, "work", fork.clone(), question).is_ok());
        let answer = Event::Answer { question: "choice".into(), text: "One".into() };
        for actor in [Actor::User, Actor::Nucleus, fork] {
            assert!(ideas::record(&mut ideas, "work", actor, answer.clone()).is_err());
        }
        assert!(ideas::approve_fork_answer(&mut ideas, "work", "choice", "One".into()).is_ok());
    }
}
