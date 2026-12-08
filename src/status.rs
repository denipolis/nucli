use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui::{App, Context};

use crate::agent_info::{self, AgentInfo};
use crate::agent_kind::ConversationId;
use crate::agents::{self, AgentKind, AgentProfile};
use crate::claude::{self, ClaudeProcess, Subagent};
use crate::process::{self, ProcessInfo};
use crate::session::{Activity, Kind, Session};
use crate::settings;
use crate::store::Store;
use crate::terminal::now_ms;

struct Job {
    id: String,
    pid: u32,
    root: Option<u32>,
    own: Option<AgentProfile>,
    conversation: Option<String>,
    chat: Option<Option<u64>>,
    outputs: Vec<PathBuf>,
    nested: bool,
    viewing: Option<PathBuf>,
}

pub struct Probe {
    pub process: Option<ProcessInfo>,
    pub claude: Option<ClaudeProcess>,
    pub subagents: Vec<Subagent>,
    pub branch: Option<String>,
    pub info: Option<AgentInfo>,
    pub messages: Option<(u64, Vec<crate::messages::Message>)>,
    pub outputs: Vec<(PathBuf, String)>,
    pub nested: Vec<crate::messages::Task>,
    pub viewed: Option<Vec<crate::messages::Message>>,
}

fn config_dirs(agent: &str, own: Option<&AgentProfile>, profiles: &[AgentProfile]) -> Vec<PathBuf> {
    let Some(kind) = AgentKind::from_executable(agent) else { return Vec::new() };
    if let Some(dir) = own.filter(|profile| profile.kind() == Some(kind)).and_then(AgentProfile::data_dir) {
        return vec![dir];
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let known = profiles.iter().filter(|profile| profile.kind() == Some(kind)).filter_map(AgentProfile::data_dir);
    for dir in known.chain(kind.agent().config.map(crate::paths::expand)) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn probe(job: &Job, profiles: &[AgentProfile], agents: &HashSet<String>, usage: bool) -> Probe {
    let process = process::inspect(job.pid, job.root);
    let name = process.as_ref().map(|info| info.name.clone()).unwrap_or_default();
    let dirs = config_dirs(&name, job.own.as_ref(), profiles);
    let kind = AgentKind::from_executable(&name);
    let claude =
        process.as_ref().filter(|_| kind == Some(AgentKind::Claude)).and_then(|info| claude::process(info.pid, &dirs));
    let folder = claude.as_ref().and_then(|status| {
        let cwd = status.cwd.clone()?;
        dirs.iter().map(|dir| claude::subagents_dir(dir, &cwd, &status.session_id)).find(|folder| folder.is_dir())
    });
    let subagents = folder
        .as_ref()
        .map(|folder| claude::running_subagents(folder, process.as_ref().and_then(|info| info.started)))
        .unwrap_or_default();
    let nested = if job.nested { claude::subagent_tasks(&subagents) } else { Vec::new() };
    let viewed = job.viewing.as_ref().map(|path| crate::messages::read(path, crate::transcript::Format::Claude));
    let branch = process.as_ref().and_then(|info| info.cwd.as_deref()).and_then(crate::git::current_branch);
    let info = process.as_ref().filter(|_| agents.contains(&name)).map(|info| {
        let own_kind = job.own.as_ref().and_then(AgentProfile::kind);
        let conversation = match &claude {
            Some(status) => Some(status.session_id.clone()),
            None => job.conversation.clone().filter(|_| own_kind.is_some() && own_kind == kind),
        };
        let cwd =
            claude.as_ref().and_then(|status| status.cwd.clone()).or_else(|| info.cwd.clone()).unwrap_or_default();
        agent_info::probe(&agent_info::Request {
            agent: name.clone(),
            pid: info.pid,
            cwd,
            started: info.started,
            conversation,
            dirs: dirs.clone(),
            usage: usage
                && !(kind == Some(AgentKind::Claude)
                    && job.own.as_ref().is_some_and(|profile| crate::usage::other_api(&profile.env))),
        })
    });
    let messages = job.chat.and_then(|known| {
        let info = info.as_ref()?;
        let path = info.transcript.as_ref()?;
        let format = agent_info::format(&info.agent)?;
        let length = std::fs::metadata(path).ok()?.len();
        (Some(length) != known).then(|| (length, crate::messages::read(path, format)))
    });
    let outputs = job.outputs.iter().map(|path| (path.clone(), claude::output(path))).collect();
    Probe { process, claude, subagents, branch, info, messages, outputs, nested, viewed }
}

fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn asks_trust(line: &str) -> bool {
    let text = line.to_lowercase();
    [
        "trust this folder",
        "trust the contents of this directory",
        "allow codex to work in this folder",
        "trust project folder?",
    ]
    .iter()
    .any(|question| text.contains(question))
}

fn trust_keys(lines: &[String], application: bool) -> Option<Vec<u8>> {
    if !lines.iter().any(|line| asks_trust(line)) {
        return None;
    }
    let yes = lines.iter().position(|line| asks_trust(line) && line.to_lowercase().contains("yes"));
    let last = lines.len().checked_sub(1)?;
    Some(yes.and_then(|row| crate::strip::choose(lines, 0, last, row, application)).unwrap_or(b"\r".to_vec()))
}

fn compacting(line: &str) -> bool {
    let text = line.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    text.starts_with("compacting ") || text.starts_with("auto-compacting") || text.contains("detected, auto-compacting")
}

impl Store {
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let sessions: Vec<_> = self.sessions.values().cloned().collect();
        for session in sessions {
            session.update(cx, |session, cx| {
                session.apply_theme(cx);
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        let mut clicks = crate::notify::clicks();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(id) = clicks.next().await {
                let _ = this.update(cx, |store, cx| store.show_tab(&id, cx));
            }
        })
        .detach();
        cx.observe_global::<crate::settings::Settings>(|store, cx| store.apply_settings(cx)).detach();
        cx.observe_global::<crate::ui::ActiveTheme>(|store, cx| store.apply_settings(cx)).detach();
        cx.observe_global::<crate::theme::Themes>(|store, cx| store.apply_settings(cx)).detach();
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(1000)).await;
                if this.update(cx, |store, cx| store.poll(cx)).is_err() {
                    break;
                }
            }
        }));
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(110)).await;
                let alive = this.update(cx, |store, cx| {
                    let busy = !store.progress.is_empty()
                        || store.sessions.values().any(|session| {
                            let session = session.read(cx);
                            session.activity == Activity::Working || session.is_starting()
                        });
                    if busy {
                        store.tick_fast = store.tick_fast.wrapping_add(1);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn open_projects(&self) -> Vec<PathBuf> {
        self.workspaces
            .iter()
            .filter(|workspace| self.windows.contains_key(&workspace.id))
            .flat_map(|workspace| workspace.projects.iter().map(|project| project.path.clone()))
            .collect()
    }

    pub fn refresh_diffstats(&mut self, projects: Vec<PathBuf>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            type Found = (PathBuf, Option<crate::git::DiffStat>, Option<std::collections::HashSet<PathBuf>>);
            let stats: Vec<Found> = cx
                .background_executor()
                .spawn(async move {
                    projects
                        .into_iter()
                        .map(|path| {
                            let stat = crate::git::diff_stat(&path);
                            let paths = stat.and_then(|_| crate::git::changed_paths(&path));
                            (path, stat, paths)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                let mut changed = false;
                for (path, stat, paths) in stats {
                    if store.changed.get(&path) != paths.as_ref() {
                        match paths {
                            Some(paths) => store.changed.insert(path.clone(), paths),
                            None => store.changed.remove(&path),
                        };
                        changed = true;
                    }
                    let previous = store.diffstats.get(&path).copied();
                    match stat {
                        Some(stat) if previous != Some(stat) => {
                            store.diffstats.insert(path, stat);
                            changed = true;
                        }
                        None if previous.is_some() => {
                            store.diffstats.remove(&path);
                            changed = true;
                        }
                        _ => {}
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        self.update_badge(cx);
        self.tick += 1;
        self.sync_watchers();
        if self.tick % 15 == 1 {
            let projects = self.open_projects();
            self.refresh_diffstats(projects, cx);
        }
        let profiles = settings::get(cx).agents.clone();
        let usage = settings::get(cx).usage_limits;
        let jobs: Vec<Job> = self
            .sessions
            .values()
            .filter_map(|entity| {
                let session = entity.read(cx);
                if session.exit.is_some() {
                    return None;
                }
                let own =
                    session.profile.as_ref().and_then(|name| profiles.iter().find(|profile| &profile.name == name));
                Some(Job {
                    id: session.id.clone(),
                    pid: session.terminal.foreground_pid()?,
                    root: session.terminal.pid,
                    own: own.cloned(),
                    conversation: session.conversation.clone(),
                    chat: (session.kind == Kind::Agent || session.running_agent.is_some())
                        .then_some(session.chat.length),
                    outputs: session
                        .chat
                        .background()
                        .into_iter()
                        .filter(|task| task.kind == crate::messages::TaskKind::Shell)
                        .map(|task| task.output)
                        .collect(),
                    nested: session.chat.needs_nested(),
                    viewing: session.chat.agent.as_ref().map(|agent| agent.path.clone()),
                })
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let commands: HashSet<String> = crate::agent_kind::AGENTS
            .iter()
            .map(|agent| agent.command.to_string())
            .chain(profiles.iter().map(|profile| agents::command_name(&profile.executable)))
            .collect();
        let known = commands.clone();
        cx.spawn(async move |this, cx| {
            let results: Vec<(String, Probe)> = cx
                .background_executor()
                .spawn(async move {
                    jobs.iter().map(|job| (job.id.clone(), probe(job, &profiles, &known, usage))).collect()
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                let mut events = Vec::new();
                for (id, probe) in results {
                    let Some(entity) = store.sessions.get(&id).cloned() else { continue };
                    let roots: Vec<std::path::PathBuf> = store
                        .nucleus_of(&id)
                        .map(|workspace| workspace.projects.iter().map(|project| project.path.clone()).collect())
                        .unwrap_or_default();
                    let event = entity.update(cx, |session, cx| {
                        session.chat.roots = roots;
                        let event = session.apply(probe, &commands, cx);
                        session.flush_pending(cx);
                        session.return_unsent(cx);
                        event
                    });
                    if let Some(text) = event {
                        events.push((id, text));
                    }
                }
                for (id, text) in events {
                    store.report(&id, &text, cx);
                    store.mark_attention(&id, Some(text), cx);
                }
                store.autoping(cx);
                store.remind(cx);
                store.deliver(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn show_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if crate::uplink::is_mirror(id) && self.shower_of(id).is_none() {
            let workspace = self.last_workspace.clone().filter(|id| self.windows.contains_key(id));
            let Some(workspace) = workspace.or_else(|| self.windows.keys().next().cloned()) else { return };
            let id = id.to_string();
            cx.defer(move |cx| {
                cx.activate(true);
                if let Some(uplink) = crate::uplink::uplink(cx) {
                    uplink.update(cx, |uplink, cx| uplink.open_by_id(&id, &workspace, cx));
                }
            });
            return;
        }
        let Some(workspace) = self.shower_of(id).map(|workspace| workspace.id.clone()) else { return };
        let id = id.to_string();
        cx.defer(move |cx| {
            cx.activate(true);
            if let Some(handle) = crate::window::open(&workspace, cx) {
                let _ = handle.update(cx, |view, window, cx| {
                    window.activate_window();
                    view.reveal_tab(&id, window, cx);
                });
            }
        });
    }

    pub fn watched(&self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(workspace) = self.shower_of(id) else { return false };
        let Some(window) = self.windows.get(&workspace.id).copied() else { return false };
        workspace.shows(id) && window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false)
    }

    pub fn notifies(&self, id: &str, cx: &App) -> bool {
        let workspace = self.workspace_of(id);
        let project = workspace.and_then(|workspace| workspace.project_of(id));
        let session = self.sessions.get(id).and_then(|session| session.read(cx).notifications);
        session
            .or(project.and_then(|project| project.notifications))
            .or(workspace.and_then(|workspace| workspace.notifications))
            .unwrap_or(true)
    }

    pub fn mark_attention(&mut self, id: &str, text: Option<String>, cx: &mut Context<Self>) {
        if self.watched(id, cx) {
            return;
        }
        let Some(entity) = self.sessions.get(id).cloned() else { return };
        let title = entity.update(cx, |session, cx| {
            session.attention = true;
            let notice = text.clone().unwrap_or_else(|| match session.exit {
                Some(Some(code)) => format!("exited with code {code}"),
                _ => "exited".into(),
            });
            session.notice = Some((notice, std::time::SystemTime::now()));
            cx.notify();
            session.display_title()
        });
        if let Some(text) = text
            && settings::get(cx).notifications
            && self.notifies(id, cx)
        {
            let project = self
                .workspace_of(id)
                .and_then(|workspace| workspace.project_of(id))
                .filter(|project| !project.is_scratch())
                .map(|project| project.display_name())
                .unwrap_or_default();
            crate::notify::post(&title, &project, &text, id);
        }
        self.update_badge(cx);
        cx.notify();
    }

    pub fn update_badge(&mut self, cx: &mut Context<Self>) {
        let count = self.sessions.values().filter(|session| session.read(cx).attention).count();
        crate::notify::badge(count);
        if !cfg!(target_os = "macos") {
            for workspace in self.workspaces.iter().filter(|workspace| !workspace.closed) {
                let Some(handle) = self.windows.get(&workspace.id).copied() else { continue };
                let title = if count > 0 { format!("({count}) {}", workspace.name) } else { workspace.name.clone() };
                if self.titles.get(&workspace.id) == Some(&title) {
                    continue;
                }
                self.titles.insert(workspace.id.clone(), title.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.set_window_title(&title));
                });
            }
        }
    }
}

impl Session {
    pub fn asks_trust(&self) -> bool {
        self.terminal.screen_lines().iter().any(|line| asks_trust(line))
    }

    pub fn apply(&mut self, probe: Probe, agents: &HashSet<String>, cx: &mut Context<Self>) -> Option<String> {
        let name = probe.process.as_ref().map(|info| info.name.clone());
        let agent_running = name.as_ref().is_some_and(|name| agents.contains(name));
        if !crate::terminal::LIFTS_PROMPT {
            self.terminal.anchor_prompt(self.kind != Kind::Agent && !agent_running);
        }
        let lines = if agent_running { self.terminal.screen_lines() } else { Vec::new() };
        let compacting = lines.iter().any(|line| compacting(line));
        self.chat.tasks.note_stopped(&probe.subagents, &lines);
        let subagents: Vec<Subagent> =
            probe.subagents.into_iter().filter(|subagent| !self.chat.tasks.stopped.contains(&subagent.id)).collect();
        let before = self.background;
        self.background =
            agent_running && crate::strip::background(&lines, !subagents.is_empty()).unwrap_or(self.background);
        if self.nucleus
            && agent_running
            && !self.trusted
            && self.started.elapsed().is_ok_and(|age| age.as_secs() < 60)
            && let Some(keys) = trust_keys(
                &self.terminal.screen_lines(),
                self.terminal.mode().contains(alacritty_terminal::term::TermMode::APP_CURSOR),
            )
        {
            self.trusted = true;
            self.terminal.write(&keys);
        }
        let info = probe.info.map(|info| crate::agent_info::AgentInfo { compacting, ..info });
        let changed = self.foreground != name
            || self.subagents != subagents
            || self.agent_info != info
            || self.outputs != probe.outputs
            || self.chat.tasks.nested != probe.nested
            || probe.viewed.is_some();
        self.foreground = name.clone();
        self.running_agent = agent_running.then(|| name.clone().unwrap_or_default());
        self.cwd = probe.process.as_ref().and_then(|info| info.cwd.clone()).or(self.cwd.take());
        self.branch = probe.branch;
        self.subagents = subagents;
        self.outputs = probe.outputs;
        self.chat.tasks.nested = probe.nested;
        self.chat.tasks.live = self.subagents.iter().map(|subagent| subagent.id.clone()).collect();
        if let Some(messages) = probe.viewed {
            self.chat.show_agent(messages);
        }
        self.agent_info = info;
        if let Some((length, messages)) = probe.messages {
            self.chat.update(length, messages);
            self.scan_links(cx);
            cx.notify();
        }
        let limit = crate::limit::limited(&self.chat.messages).filter(|_| agent_running);
        if self.limit != limit {
            self.limit = limit;
            cx.emit(crate::session::SessionEvent::Changed);
            cx.notify();
        }
        let reported = self.agent.filter(|kind| kind.agent().conversation == ConversationId::Reported);
        if let Some(info) = self.agent_info.as_ref().filter(|_| self.kind == Kind::Agent)
            && reported.is_some()
            && AgentKind::from_executable(&info.agent) == reported
            && let Some(id) = info.conversation.clone()
        {
            self.conversation = Some(id);
        }
        let previous = self.activity;
        let now = now_ms();
        if let Some(status) = &probe.claude {
            self.activity = match status.status.as_str() {
                "busy" => Activity::Working,
                "waiting" => Activity::Waiting,
                _ => Activity::Idle,
            };
            if self.kind == Kind::Agent && self.conversation.as_deref() != Some(&status.session_id) {
                self.conversation = Some(status.session_id.clone());
            }
        } else if agent_running && !self.nucleus && self.asks_trust() {
            self.activity = Activity::Waiting;
            self.pending = self.argument.take().or(self.pending.take());
        } else if agent_running {
            let last = self.terminal.activity.last_output.load(Ordering::Acquire);
            let since = self.terminal.activity.busy_since.load(Ordering::Acquire);
            let busy = now.saturating_sub(last) < 1500;
            if busy && now.saturating_sub(since) >= 2000 {
                self.activity = Activity::Working;
            } else if !busy && previous == Activity::Working {
                let worked = last.saturating_sub(since) >= 5000;
                if now.saturating_sub(last) >= 2000 {
                    self.activity = Activity::Idle;
                    if !worked {
                        return None;
                    }
                }
            }
        } else {
            self.activity = Activity::Idle;
        }
        if changed || previous != self.activity {
            cx.emit(crate::session::SessionEvent::Changed);
            cx.notify();
        }
        let agent = capitalized(self.running_agent.as_deref().unwrap_or("agent"));
        let (event, held) = change(previous, self.activity, self.held, before || self.background);
        self.held = held;
        match (event?, self.limited_until()) {
            (Activity::Waiting, _) => Some(format!("{agent} is waiting for input")),
            (_, Some(at)) => Some(format!("{agent} hit its usage limit, {}", crate::limit::status(at))),
            _ => Some(format!("{agent} finished")),
        }
    }
}

fn change(previous: Activity, activity: Activity, held: bool, background: bool) -> (Option<Activity>, bool) {
    match (previous, activity) {
        (Activity::Working, Activity::Idle) if background => (None, true),
        (Activity::Working, Activity::Idle) => (Some(Activity::Idle), false),
        (Activity::Idle, Activity::Idle) if held && !background => (Some(Activity::Idle), false),
        (previous, Activity::Waiting) if previous != Activity::Waiting => (Some(Activity::Waiting), false),
        (_, Activity::Idle) => (None, held),
        _ => (None, false),
    }
}

#[cfg(test)]
mod tests {
    use super::{asks_trust, change, compacting, trust_keys};
    use crate::session::Activity;

    #[test]
    fn finishes_once_the_background_tasks_end() {
        let rule = "─".repeat(40);
        let screen = |footer: &str| -> Vec<String> {
            format!("⏺ Started the job\n{rule}\n❯ \n{rule}\n{footer}\n").lines().map(str::to_string).collect()
        };
        let events = |polls: &[(Activity, &str, bool)]| {
            let (mut previous, mut held, mut before, mut events) = (Activity::Idle, false, false, Vec::new());
            for (activity, footer, agents) in polls {
                let background = crate::strip::background(&screen(footer), *agents).unwrap();
                let (event, next) = change(previous, *activity, held, before || background);
                events.extend(event);
                (previous, held, before) = (*activity, next, background);
            }
            events
        };
        let shells = [
            (Activity::Working, "  ⏵⏵ auto mode on · 1 shell · ↓ to manage", false),
            (Activity::Idle, "  ⏵⏵ auto mode on · 1 shell · ↓ to manage", false),
            (Activity::Working, "  1 shell, 1 monitor still running", false),
            (Activity::Idle, "  1 shell, 1 monitor still running", false),
            (Activity::Idle, "  1 shell, 1 monitor still running", false),
            (Activity::Working, "  ⏵⏵ auto mode on · 1 shell", false),
            (Activity::Idle, "  ⏵⏵ auto mode on · 1 shell", false),
            (Activity::Idle, "  ? for shortcuts", false),
            (Activity::Idle, "  ? for shortcuts", false),
            (Activity::Idle, "  ? for shortcuts", false),
        ];
        assert_eq!(events(&shells), vec![Activity::Idle]);
        let listed = "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 1 agent";
        assert_eq!(
            events(&[(Activity::Working, listed, false), (Activity::Idle, listed, false)]),
            vec![Activity::Idle]
        );
        let helper = [
            (Activity::Working, listed, true),
            (Activity::Idle, listed, true),
            (Activity::Idle, listed, true),
            (Activity::Idle, listed, false),
            (Activity::Idle, listed, false),
            (Activity::Idle, listed, false),
        ];
        assert_eq!(events(&helper), vec![Activity::Idle]);
        let next_turn = [
            (Activity::Working, listed, true),
            (Activity::Idle, listed, true),
            (Activity::Idle, "  esc to interrupt", true),
            (Activity::Working, "  esc to interrupt", true),
            (Activity::Working, listed, false),
        ];
        assert_eq!(events(&next_turn), Vec::new());
        assert_eq!(events(&[next_turn.as_slice(), &[(Activity::Idle, listed, false)]].concat()), vec![Activity::Idle]);
        assert!(!crate::strip::background(&screen("  1 MCP server failed · /mcp"), true).unwrap());
        assert_eq!(change(Activity::Working, Activity::Idle, false, false), (Some(Activity::Idle), false));
        assert_eq!(change(Activity::Idle, Activity::Waiting, true, true), (Some(Activity::Waiting), false));
        assert_eq!(change(Activity::Idle, Activity::Working, true, true), (None, false));
    }

    #[test]
    fn spots_compaction_spinners() {
        assert!(compacting("✻ Compacting conversation… (esc to interrupt)"));
        assert!(compacting(" ⠋ Compacting context... (esc to cancel)"));
        assert!(compacting("⠙ Auto-compacting... (esc to cancel)"));
        assert!(compacting("⠹ Context overflow detected, Auto-compacting... (esc to cancel)"));
        assert!(!compacting("✻ Conversation compacted (ctrl+o for history)"));
        assert!(!compacting("We talked about compacting conversations"));
    }

    #[test]
    fn spots_folder_trust_questions() {
        assert!(asks_trust(" ❯ 1. Yes, I trust this folder"));
        assert!(asks_trust("> Do you trust the contents of this directory?"));
        assert!(asks_trust("› 1. Yes, allow Codex to work in this folder without asking for approval"));
        assert!(!asks_trust("I trust the tests in this repo"));
    }

    #[test]
    fn says_yes_to_folder_trust() {
        let screen = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
        let no_first = screen(
            " Claude Code'll be able to read, edit, and execute files here.\n\n ❯ No, exit\n   Yes, I trust this folder\n\n Enter to confirm · Esc to cancel",
        );
        assert_eq!(trust_keys(&no_first, false), Some(b"\x1b[B\r".to_vec()));
        let yes_first = screen(" ❯ 1. Yes, I trust this folder\n   2. No, exit");
        assert_eq!(trust_keys(&yes_first, false), Some(b"\r".to_vec()));
        assert_eq!(trust_keys(&screen(" > Do you trust the contents of this directory?"), false), Some(b"\r".to_vec()));
        assert_eq!(trust_keys(&screen(" ❯ hello"), false), None);
        let pi =
            screen(" Trust project folder?\n /work/app\n\n → Trust\n   Trust parent folder (/work)\n   Do not trust");
        assert_eq!(trust_keys(&pi, false), Some(b"\r".to_vec()));
    }
}
