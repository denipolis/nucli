use std::path::Path;

use gpui::{App, AppContext, Context, Window};

use crate::agents::{self, AgentProfile};
use crate::palette::{self, Palette};
use crate::session::{Activity, Session};
use crate::store::{self, Launcher, Store, Workspace};
use crate::window::WorkspaceView;
use crate::{icons, settings};

pub const GUIDE: &str = "
You are an orchestrator. The user gives you tasks and you get them done through coding agents that run in other Nucli tabs. Do not edit code yourself.

- Start one agent per task: nucli new <agent> \"<task>\". Write each task so it stands on its own: the goal, where to look, the constraints and how to check the result. Pick the agent from `nucli agents`; ask the user when unsure.
- Continue an agent's work with nucli send <tab> \"<message>\" instead of starting another agent.
- Do not poll, sleep or wait in a loop. When an agent you started or messaged finishes, waits for a decision or exits, Nucli types a line starting with [nucli] into your prompt. Until then, talk to the user or stop.
- On [nucli] ... finished: nucli read <tab>, check the result against the task, send the agent what is missing, and report to the user in a few lines.
- On [nucli] ... waiting: nucli screen <tab>. Answer with nucli keys only when the choice is safe and inside the task; otherwise ask the user.
- When work is ready for the user, ask for a review: nucli review \"<what changed and why, in two lines>\" [file...]. The user sees the changed files in Nucli and approves (the files get staged) or declines with a reason; the answer arrives as a [nucli] line. On decline, send the reason to the agent. Do not commit unless the user asks.
- Close agents whose work is done and reported with nucli close <tab>.
- Keep your replies short: what runs where, what finished, what needs the user.
";

pub const WORKSPACE_GUIDE: &str = "
You run the whole workspace: `nucli tabs` and `nucli projects` list every project. Start agents in a project with -p <project>. When a project has its own orchestrator (kind orchestrator in `nucli tabs`), hand that project's tasks to it with nucli send instead of starting agents there yourself.
";

pub fn intro(workspace: &Workspace, project: &Path) -> String {
    let place = match workspace.project(project).filter(|project| !project.is_scratch()) {
        Some(project) => format!("the project {} ({})", project.display_name(), project.path.display()),
        None => format!("the workspace {}", workspace.name),
    };
    format!(
        "You are the Nucli orchestrator of {place}. Run `nucli help` and follow it, then tell me in one short line that you are ready."
    )
}

pub fn existing(view: &WorkspaceView, project: &Path, cx: &App) -> Option<String> {
    let project = view.state(cx)?.project(project)?;
    project
        .tabs
        .iter()
        .find(|id| {
            view.store(cx).session(id).is_some_and(|session| {
                let session = session.read(cx);
                session.orchestrator && session.is_running()
            })
        })
        .cloned()
}

pub fn open(view: &mut WorkspaceView, project: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    match existing(view, project, cx) {
        Some(id) => view.select_tab(&id, window, cx),
        None => choose(view, project, window, cx),
    }
}

fn choose(view: &mut WorkspaceView, project: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = crate::ui::theme(cx);
    let last = view.store(cx).last_agent.clone();
    let profiles: Vec<AgentProfile> =
        settings::get(cx).agents.iter().filter(|profile| profile.is_launchable()).cloned().collect();
    let initial = profiles.iter().position(|profile| Some(&profile.name) == last.as_ref()).unwrap_or(0);
    let items = profiles
        .into_iter()
        .enumerate()
        .map(|(index, profile)| {
            let target = project.to_path_buf();
            let (glyph, color) = icons::agent(&agents::command_name(&profile.executable));
            let mut item = palette::Item::new(profile.name.clone(), {
                let profile = profile.clone();
                move |view, window, cx| start(view, &target, profile.clone(), window, cx)
            })
            .subtitle(profile.summary())
            .glyph(glyph, Some(color.color(theme.dark)))
            .detail(if index < 9 { (index + 1).to_string() } else { String::new() });
            item.digit = Some(index + 1);
            item
        })
        .collect();
    let name = view
        .state(cx)
        .and_then(|state| state.project(project))
        .filter(|project| !project.is_scratch())
        .map(|project| project.display_name())
        .or_else(|| view.state(cx).map(|state| format!("workspace {}", state.name)))
        .unwrap_or_default();
    let palette = cx.new(|cx| {
        let mut palette = Palette::new("new orchestrator", &format!("for {name}"), items, initial, cx);
        palette.digits = true;
        palette
    });
    view.show_palette(palette, window, cx);
}

fn start(
    view: &mut WorkspaceView,
    project: &Path,
    profile: AgentProfile,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(prompt) = view.state(cx).map(|state| intro(state, project)) else { return };
    let workspace = view.workspace.clone();
    let launcher = Launcher::Task { profile, prompt: Some(prompt), orchestrator: true };
    let id = store::store(cx).update(cx, |store, cx| {
        let id = store.open_tab(&workspace, project, launcher, None, cx)?;
        if let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(project)) {
            target.tabs.retain(|tab| *tab != id);
            target.tabs.insert(0, id.clone());
        }
        store.changed(cx);
        Some(id)
    });
    if let Some(id) = id {
        view.select_tab(&id, window, cx);
    }
}

impl Store {
    pub fn report(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(id) else { return };
        let session = session.read(cx);
        let line = format!(
            "[nucli] tab {} ({}): {text}. Read it with `nucli read {}`.",
            crate::control::short(id),
            session.display_title(),
            crate::control::short(id)
        );
        let Some(supervisor) = session.supervisor.as_ref().and_then(|id| self.sessions.get(id)).cloned() else {
            return;
        };
        supervisor.update(cx, |supervisor, _| supervisor.inbox.push(line));
    }

    pub fn deliver(&mut self, cx: &mut Context<Self>) {
        for session in self.sessions.values() {
            session.update(cx, |session, cx| session.flush_inbox(cx));
        }
    }
}

impl Session {
    fn flush_inbox(&mut self, cx: &mut Context<Self>) {
        let typing = self.typed.is_some_and(|typed| typed.elapsed() < std::time::Duration::from_secs(4));
        if self.inbox.is_empty() || typing || self.pending.is_some() || !self.is_running() {
            return;
        }
        if self.activity != Activity::Idle {
            return;
        }
        let text = std::mem::take(&mut self.inbox).join("\n");
        self.type_message(&text, cx);
    }
}
