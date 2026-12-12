use std::path::PathBuf;

use gpui::App;

use super::{Answer, caller_place, done, find_tab_id, later};
use crate::ideas::{self, Actor, Command, Event, Notice, Report};
use crate::session::Kind;
use crate::store::{self, Workspace};

#[cfg(test)]
mod tests;

pub(crate) const HELP: &str = "Track work and decisions in a workspace. Commands return JSON.

  nucli idea workspaces                       list open local workspaces from an external terminal
  nucli idea --workspace <workspace-id> ...   select a workspace from an external terminal

  nucli idea assign <idea> <tab> [<note>]     assign an idea to an agent tab and optionally link a note by name
  nucli idea list                            list visible assignments and pending question IDs
  nucli idea show <idea>                     show an assignment and its ordered activity, including child links
  nucli idea child <idea> <child-idea> <tab>  assign a new child idea to an agent you started with nucli new
  nucli idea report <idea> <event> <step|progress|blocker|result> <text>
                                             record work on an assigned idea
  nucli idea ask <idea> <question> <text> [<option>...]
                                             ask a question, with optional suggested answers
  nucli idea answer <idea> <question> <text>  resolve a question once as the user or Nucleus
  nucli idea read <idea> <question>           get the question and its answer (null while pending)

The user and Nucleus can assign, answer and read across the selected workspace.
Agents can read, report, ask and link children on their own assignments.
Tabs accept unique ID prefixes. Quote each text or option with spaces.
Start each idea, event or question ID with an ASCII letter or digit. Use up to 64 ASCII letters, digits, hyphens and underscores.
Idea IDs are unique per workspace. Report and question IDs are unique per idea.
Repeat the same command with the same IDs and payload to retry it safely.
Use nucli screen and nucli keys for terminal prompts, and nucli review for change reviews.
";

pub(crate) fn wants_help(args: &[String]) -> bool {
    args.is_empty() || matches!(args, [arg] if matches!(arg.as_str(), "help" | "--help" | "-h"))
}

struct Scope<'a> {
    workspace: &'a Workspace,
    project: Option<PathBuf>,
    actor: Actor,
}

fn scope<'a, 'b>(
    caller: Option<&str>,
    args: &'b [String],
    workspaces: &'a [Workspace],
) -> Result<(Scope<'a>, &'b [String]), String> {
    let (id, project, actor, args) = if let Some(tab) = caller {
        let place = caller_place(workspaces, tab).ok_or("The calling tab has no local workspace.")?;
        let actor = if place.nucleus { Actor::Nucleus } else { Actor::Tab(tab.into()) };
        (place.workspace, (!place.nucleus).then_some(place.project), actor, args)
    } else if let [flag, id, rest @ ..] = args
        && flag == "--workspace"
    {
        (id.clone(), None, Actor::User, rest)
    } else {
        return Err(
            "Select a workspace with `nucli idea --workspace <id> <command>`. Run `nucli idea workspaces` to list IDs."
                .into(),
        );
    };
    let workspace = workspaces
        .iter()
        .find(|workspace| !workspace.closed && workspace.host.is_none() && workspace.id == id)
        .ok_or("No open local workspace with that ID.")?;
    Ok((Scope { workspace, project, actor }, args))
}

fn id(value: &str) -> Result<String, String> {
    if value.len() > 64
        || !value.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(
            "Start the ID with an ASCII letter or digit. Use up to 64 ASCII letters, digits, hyphens and underscores."
                .into(),
        );
    }
    Ok(value.into())
}

fn text(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("Provide nonempty text.".into());
    }
    Ok(value.into())
}

fn parse(
    args: &[String],
    target: impl FnOnce(&str, Option<&str>, bool) -> Result<String, String>,
) -> Result<Command, String> {
    let Some((verb, args)) = args.split_first() else { return Err("Run `nucli idea help` for commands.".into()) };
    match (verb.as_str(), args) {
        ("list", []) => Ok(Command::List),
        ("show", [idea]) => Ok(Command::Show(id(idea)?)),
        ("read", [idea, question]) => Ok(Command::Read(id(idea)?, id(question)?)),
        ("assign", [idea, query, note @ ..]) if note.len() <= 1 => {
            let note = note.first().cloned();
            Ok(Command::Assign {
                idea: id(idea)?,
                query: id(query)?,
                target: target(query, note.as_deref(), false),
                note,
                parent: None,
            })
        }
        ("child", [parent, idea, query]) => Ok(Command::Assign {
            idea: id(idea)?,
            query: id(query)?,
            target: target(query, None, true),
            note: None,
            parent: Some(id(parent)?),
        }),
        ("report", [idea, event, kind, words]) => {
            let kind = match kind.as_str() {
                "step" => Report::Step,
                "progress" => Report::Progress,
                "blocker" => Report::Blocker,
                "result" => Report::Result,
                _ => return Err("Choose step, progress, blocker or result for the report kind.".into()),
            };
            Ok(Command::Record(id(idea)?, Event::Report { id: id(event)?, kind, text: text(words)? }))
        }
        ("ask", [idea, question, words, options @ ..]) => {
            let options = options.iter().map(|option| text(option)).collect::<Result<_, _>>()?;
            Ok(Command::Record(id(idea)?, Event::Question { id: id(question)?, text: text(words)?, options }))
        }
        ("answer", [idea, question, words]) => {
            Ok(Command::Record(id(idea)?, Event::Answer { question: id(question)?, text: text(words)? }))
        }
        _ => Err("Invalid idea command. Run `nucli idea help`.".into()),
    }
}

struct AgentTab<'a> {
    launched_by: Option<&'a str>,
}

impl Scope<'_> {
    fn target<'a>(
        &self,
        query: &str,
        note: Option<&str>,
        child: bool,
        agent: impl FnOnce(&str) -> Option<AgentTab<'a>>,
    ) -> Result<String, String> {
        let tabs = self
            .workspace
            .all_projects()
            .filter(|project| self.project.as_ref().is_none_or(|path| &project.path == path))
            .flat_map(|project| &project.tabs);
        let id = find_tab_id(tabs, query)?;
        let target = agent(id).ok_or("Select a local agent tab.")?;
        if child && !matches!(&self.actor, Actor::Tab(tab) if target.launched_by == Some(tab.as_str())) {
            return Err("Select a child tab you started with `nucli new`.".into());
        }
        if let Some(note) = note
            && !self
                .workspace
                .nucleus
                .notes
                .iter()
                .any(|known| known.name == note && known.tab.as_deref().is_none_or(|tab| tab == id))
        {
            return Err("Select a workspace note for this tab or a note without a tab.".into());
        }
        Ok(id.into())
    }
}

enum Prepared {
    Immediate(String),
    Execute { workspace: String, actor: Actor, command: Command },
}

fn prepare<'a>(
    caller: Option<&str>,
    args: &[String],
    workspaces: &[Workspace],
    agent: impl FnOnce(&str) -> Option<AgentTab<'a>>,
) -> Result<Prepared, String> {
    if wants_help(args) {
        return Ok(Prepared::Immediate(HELP.into()));
    }
    if matches!(args, [verb] if verb == "workspaces") {
        if caller.is_some() {
            return Err("Run this command from an external terminal.".into());
        }
        let entries: Vec<_> = workspaces
            .iter()
            .filter(|workspace| !workspace.closed && workspace.host.is_none())
            .map(|workspace| serde_json::json!({"id": workspace.id, "name": workspace.name}))
            .collect();
        return serde_json::to_string(&entries).map(Prepared::Immediate).map_err(|error| error.to_string());
    }
    let (scope, args) = scope(caller, args, workspaces)?;
    let command = parse(args, |tab, note, child| scope.target(tab, note, child, agent))?;
    Ok(Prepared::Execute { workspace: scope.workspace.id.clone(), actor: scope.actor, command })
}

pub(super) fn handle(caller: Option<&str>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let state = store::store(cx).read(cx);
    let prepared = prepare(caller, args, &state.workspaces, |tab| {
        let session = state.session(tab)?.read(cx);
        (session.kind == Kind::Agent && session.remote.is_none())
            .then_some(AgentTab { launched_by: session.launched_by.as_deref() })
    })?;
    let (workspace, actor, command) = match prepared {
        Prepared::Immediate(text) => return Ok(done(Ok(text))),
        Prepared::Execute { workspace, actor, command } => (workspace, actor, command),
    };
    let dir = crate::paths::data_dir().join("ideas");
    Ok(later(
        async move |cx| {
            let id = workspace.clone();
            let outcome =
                cx.background_executor().spawn(async move { ideas::execute(&dir, &id, actor, command) }).await?;
            if let Some(notice) = outcome.notice {
                cx.update(|cx| notify(&workspace, notice, cx));
            }
            Ok(outcome.text)
        },
        cx,
    ))
}

fn notify(workspace: &str, notice: Notice, cx: &mut App) {
    let store = store::store(cx);
    let (tab, message) = match notice {
        Notice::Assigned { idea, tab } => (
            tab,
            format!("[nucli] Idea {idea} is assigned to you. Run `nucli idea show {idea}` and `nucli idea help`."),
        ),
        Notice::Answered { idea, question, tab } => (
            tab,
            format!(
                "[nucli] Question {question} on idea {idea} was answered. Run `nucli idea read {idea} {question}`."
            ),
        ),
        Notice::Asked { idea, question } => {
            store.update(cx, |store, cx| {
                store.tell_nucleus(
                    workspace,
                    format!("[nucli] Question {question} on idea {idea}. Run `nucli idea read {idea} {question}`."),
                    cx,
                );
            });
            return;
        }
    };
    let state = store.read(cx);
    if let Some(session) = state.session(&tab)
        && state.workspace_of(&tab).is_some_and(|known| known.id == workspace)
    {
        session.clone().update(cx, |session, _| session.inbox.push(message));
    }
}
