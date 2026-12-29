use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use gpui::{App, Context};
use nucli_core::notice::Event;

use crate::agent_info::{self, AgentInfo};
use crate::agents::{self, AgentKind, AgentProfile};
use crate::claude::{self, ClaudeProcess, Subagent};
use crate::notices::Banner;
use crate::persist::Selected;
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
    taken: Vec<String>,
    screen: Option<String>,
    footer: Option<claude::Footer>,
    nucleus: Option<(AgentKind, PathBuf, PathBuf)>,
    chat: Option<(Option<PathBuf>, Option<u64>)>,
    outputs: Vec<PathBuf>,
    nested: bool,
    viewing: Option<(PathBuf, crate::transcript::Format)>,
}

pub struct Probe {
    pub process: Option<ProcessInfo>,
    pub claude: Option<ClaudeProcess>,
    pub subagents: Vec<Subagent>,
    pub branch: Option<String>,
    pub info: Option<AgentInfo>,
    nucleus_conversation: Option<(AgentKind, String, SystemTime)>,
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
    let observed = SystemTime::now();
    let process = process::inspect(job.pid, job.root);
    let name = process.as_ref().map(|info| info.name.clone()).unwrap_or_default();
    let kind = AgentKind::from_executable(&name);
    let dirs = match &job.nucleus {
        Some((agent, dir, _)) if Some(*agent) == kind => vec![dir.clone()],
        _ => config_dirs(&name, job.own.as_ref(), profiles),
    };
    let claude =
        process.as_ref().filter(|_| kind == Some(AgentKind::Claude)).and_then(|info| claude::process(info.pid, &dirs));
    let folder = claude.as_ref().and_then(|status| {
        let cwd = status.cwd.clone()?;
        dirs.iter().map(|dir| claude::subagents_dir(dir, &cwd, &status.session_id)).find(|folder| folder.is_dir())
    });
    let subagents = folder
        .as_ref()
        .map(|folder| {
            let evidence = claude::Evidence {
                idle: claude.as_ref().is_some_and(|status| status.status == "idle"),
                footer: job.footer,
            };
            claude::running_subagents(folder, process.as_ref().and_then(|info| info.started), &evidence)
        })
        .unwrap_or_default();
    let nested = if job.nested { claude::subagent_tasks(&subagents) } else { Vec::new() };
    let viewed = job.viewing.as_ref().map(|(path, format)| crate::messages::read(path, *format));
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
            taken: job.taken.clone(),
            screen: job.screen.clone(),
            dirs: dirs.clone(),
            usage: usage
                && job.own.as_ref().is_none_or(AgentProfile::reports_usage)
                && !(kind == Some(AgentKind::Claude)
                    && job.own.as_ref().is_some_and(|profile| crate::usage::other_api(&profile.env))),
        })
    });
    let subagents = match info.as_ref() {
        Some(info) if kind == Some(AgentKind::Codex) => crate::subagents::codex_children(
            dirs.iter()
                .find(|dir| info.transcript.as_ref().is_some_and(|path| path.starts_with(dir)))
                .or(dirs.first())
                .map(PathBuf::as_path)
                .unwrap_or(std::path::Path::new("")),
            &info.codex_agents,
        ),
        Some(info) if kind == Some(AgentKind::Agy) => info
            .transcript
            .as_deref()
            .map(|path| crate::subagents::antigravity_children(path, job.footer.map(|footer| footer.agents)))
            .unwrap_or_default(),
        _ => subagents,
    };
    let messages = job.chat.as_ref().and_then(|(previous, known)| {
        let info = info.as_ref()?;
        let Some(path) = info.transcript.as_ref() else {
            return (matches!(kind, Some(AgentKind::Agy | AgentKind::Pi)) && previous.is_some())
                .then(|| (0, Vec::new()));
        };
        let format = agent_info::format(&info.agent)?;
        let length = std::fs::metadata(path).ok()?.len();
        let branched = info.branch.as_ref().is_some_and(|branch| crate::messages::branch(path, branch));
        (branched || previous.as_ref() != Some(path) || Some(length) != *known)
            .then(|| (length, crate::messages::read(path, format)))
    });
    let outputs = job.outputs.iter().map(|path| (path.clone(), claude::output(path))).collect();
    let nucleus_conversation = job.nucleus.as_ref().and_then(|(agent, _, root)| {
        let cwd = process.as_ref()?.cwd.as_ref()?;
        if Some(*agent) != kind || cwd != root {
            return None;
        }
        let id = match agent {
            AgentKind::Claude => &claude.as_ref()?.session_id,
            AgentKind::Agy | AgentKind::Codex => {
                let info = info.as_ref()?;
                info.transcript.as_ref()?;
                info.conversation.as_ref()?
            }
            _ => return None,
        };
        Some((*agent, id.clone(), observed))
    });
    Probe { process, claude, subagents, branch, info, nucleus_conversation, messages, outputs, nested, viewed }
}

fn codex_background(lines: &[String], agents: bool) -> bool {
    agents
        || lines.iter().rev().take(12).any(|line| {
            let Some((count, _)) = line.trim().split_once(" background terminal") else { return false };
            count
                .split_whitespace()
                .next_back()
                .is_some_and(|count| count.parse::<usize>().is_ok_and(|count| count > 0))
                && line.contains("/ps to view")
        })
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
            self.apply_look(&session, cx);
        }
        self.follow_nucleus_switch(cx);
        cx.notify();
    }

    pub fn apply_look(&self, session: &gpui::Entity<crate::session::Session>, cx: &mut Context<Self>) {
        let workspace = self.shower_of(&session.read(cx).id).map(|workspace| workspace.id.as_str());
        session.update(cx, |session, cx| {
            session.apply_look(workspace, cx);
            cx.notify();
        });
    }

    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        let mut clicks = crate::notify::clicks();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(id) = clicks.next().await {
                let _ = this.update(cx, |store, cx| match crate::notices::parse_click(&id) {
                    Some((workspace, idea)) => store.show_task(workspace, idea, cx),
                    None => store.show_tab(&id, cx),
                });
            }
        })
        .detach();
        cx.observe_global::<crate::settings::Settings>(|store, cx| store.apply_settings(cx)).detach();
        cx.observe_global::<crate::settings::SettingsError>(|store, cx| store.restore_waiting(cx)).detach();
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
    }

    fn open_projects(&self) -> Vec<PathBuf> {
        self.workspaces
            .iter()
            .filter(|workspace| self.windows.contains_key(&workspace.id))
            .flat_map(|workspace| workspace.projects.iter().filter(|project| project.away().is_none()))
            .map(|project| project.path.clone())
            .collect()
    }

    pub fn keep_branch(&mut self, project: &Path, branch: Option<String>) -> bool {
        let before = match branch.clone() {
            Some(branch) => self.branches.insert(project.to_path_buf(), branch),
            None => self.branches.remove(project),
        };
        before != branch
    }

    pub fn refresh_diffstats(&mut self, mut projects: Vec<PathBuf>, cx: &mut Context<Self>) {
        projects.retain(|path| !crate::uplink::place::is_away(path));
        cx.spawn(async move |this, cx| {
            type Changed = Option<std::collections::HashSet<PathBuf>>;
            type Found = (PathBuf, Option<crate::git::DiffStat>, Changed, Option<String>);
            let stats: Vec<Found> = cx
                .background_executor()
                .spawn(async move {
                    projects
                        .into_iter()
                        .map(|path| {
                            let stat = crate::git::diff_stat(&path);
                            let paths = stat.and_then(|_| crate::git::changed_paths(&path));
                            let branch = crate::git::current_branch(&path);
                            (path, stat, paths, branch)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                let mut changed = false;
                for (path, stat, paths, branch) in stats {
                    changed |= store.keep_branch(&path, branch);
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
        self.review_notices(cx);
        self.poll_subagents(cx);
        self.sync_watchers();
        let every = settings::get(cx).awake_while_working;
        let holds = self.sessions.values().map(|session| session.read(cx)).any(|session| match every {
            true => session.is_agent_at_work(),
            false => session.works_for_another_computer(),
        });
        crate::awake::follow(holds, cx);
        if self.tick % 15 == 1 {
            let projects = self.open_projects();
            self.refresh_diffstats(projects, cx);
        }
        let profiles = settings::get(cx).agents.clone();
        let usage = settings::get(cx).usage_limits;
        let tabs = crate::usage_board::tabs(self.sessions.values().map(|entity| entity.read(cx)));
        if crate::usage_board::refresh(tabs, cx) {
            cx.notify();
        }
        let conversations: Vec<(String, String)> = self
            .sessions
            .values()
            .filter_map(|entity| {
                let session = entity.read(cx);
                Some((session.id.clone(), session.conversation.clone()?))
            })
            .collect();
        let jobs: Vec<Job> = self
            .sessions
            .values()
            .filter_map(|entity| {
                let session = entity.read(cx);
                if session.exit.is_some() {
                    return None;
                }
                let own = session.profile.as_ref().and_then(|name| profiles.iter().find(|profile| &profile.id == name));
                Some(Job {
                    id: session.id.clone(),
                    pid: session.terminal.foreground_pid()?,
                    root: session.terminal.pid,
                    own: own.cloned(),
                    conversation: session.conversation.clone(),
                    taken: conversations
                        .iter()
                        .filter(|(id, _)| *id != session.id)
                        .map(|(_, conversation)| conversation.clone())
                        .collect(),
                    screen: (session.kind == Kind::Agent || session.running_agent.is_some())
                        .then(|| session.terminal.screen_lines().join("\n")),
                    footer: (session.running_agent.is_some() && session.kind == Kind::Agent)
                        .then(|| claude::footer(&session.terminal.screen_lines()))
                        .flatten(),
                    nucleus: self
                        .nucleus_scope(&session.id)
                        .map(|(kind, dir)| (kind, dir.to_path_buf(), session.project.clone())),
                    chat: (session.kind == Kind::Agent || session.running_agent.is_some()).then(|| {
                        (session.agent_info.as_ref().and_then(|info| info.transcript.clone()), session.chat.length)
                    }),
                    outputs: session
                        .chat
                        .background()
                        .into_iter()
                        .filter(|task| task.kind == crate::messages::TaskKind::Shell)
                        .map(|task| task.output)
                        .collect(),
                    nested: session.chat.needs_nested(),
                    viewing: session.chat.agent.as_ref().map(|agent| {
                        let format = session
                            .agent()
                            .map_or(crate::transcript::Format::Claude, |agent| crate::subagents::format(agent.kind));
                        (agent.path.clone(), format)
                    }),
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
                    let mut claimed: Vec<String> = Vec::new();
                    jobs.into_iter()
                        .map(|mut job| {
                            job.taken.extend(claimed.iter().cloned());
                            let probe = probe(&job, &profiles, &known, usage);
                            claimed.extend(probe.info.as_ref().and_then(|info| info.conversation.clone()));
                            (job.id, probe)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                let mut events = Vec::new();
                for (id, probe) in results {
                    let Some(entity) = store.sessions.get(&id).cloned() else { continue };
                    if let Some((kind, conversation, observed)) = probe.nucleus_conversation.clone() {
                        store.remember_nucleus(&id, kind, conversation, observed, cx);
                    }
                    let roots: Vec<std::path::PathBuf> = store
                        .nucleus_of(&id)
                        .map(|workspace| {
                            workspace
                                .projects
                                .iter()
                                .filter(|project| project.away().is_none())
                                .map(|project| project.path.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    let event = entity.update(cx, |session, cx| {
                        session.chat.roots = roots;
                        let event = session.apply(probe, &commands, cx);
                        session.flush_pending(cx);
                        session.return_unsent(cx);
                        session.take_rewound(cx);
                        session.release(cx);
                        event
                    });
                    if let Some(event) = event {
                        events.push((id, event));
                    }
                }
                for (id, (event, text)) in events {
                    let failure = store
                        .sessions
                        .get(&id)
                        .and_then(|session| session.read(cx).failure_report(store.continues(&id, cx)));
                    match event {
                        Event::Finished => store.owe(&id, text.clone(), cx),
                        _ => store.report(&id, failure.as_ref().unwrap_or(&text), cx),
                    }
                    store.mark_attention(&id, Some(event), text, cx);
                }
                store.settle(cx);
                store.refresh_forks(cx);
                store.autoping(cx);
                store.go_on(cx);
                store.nudge_failed(cx);
                store.heartbeat(cx);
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
        let open = self.shower_of(id).map(|workspace| (workspace.id.clone(), None));
        let gone = || self.notices.closed.get(id).map(|(workspace, path)| (workspace.clone(), Some(path.clone())));
        let Some((workspace, project)) = open.or_else(gone) else {
            cx.activate(true);
            return;
        };
        let id = id.to_string();
        cx.defer(move |cx| {
            cx.activate(true);
            if let Some(handle) = crate::window::open(&workspace, cx) {
                let _ = handle.update(cx, |view, window, cx| {
                    window.activate_window();
                    match project {
                        Some(path) if path.as_os_str().is_empty() => {}
                        Some(path) => view.select(Some(Selected::Project(path)), window, cx),
                        None => view.reveal_tab(&id, window, cx),
                    }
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

    pub fn mark_attention(&mut self, id: &str, event: Option<Event>, text: String, cx: &mut Context<Self>) {
        if self.watched(id, cx) {
            return;
        }
        let Some(entity) = self.sessions.get(id).cloned() else { return };
        entity.update(cx, |session, cx| {
            session.attention = true;
            session.notice = Some((text.clone(), std::time::SystemTime::now()));
            session.event = event;
            cx.notify();
        });
        let own = {
            let session = entity.read(cx);
            !session.nucleus && !session.led()
        };
        let title = entity.read(cx).display_title();
        let worked = entity.read(cx).worked.as_secs();
        if let Some(event) = event
            && own
            && settings::get(cx).notifications
            && self.notifies(id, cx)
            && (event != Event::Finished || worked >= settings::get(cx).notify.min_work_seconds.into())
        {
            let workspace = self.workspace_of(id).map(|workspace| workspace.id.clone());
            let project = self
                .workspace_of(id)
                .and_then(|workspace| workspace.project_of(id))
                .filter(|project| !project.is_scratch())
                .map(|project| project.display_name())
                .unwrap_or_default();
            let banner = Banner { title: &title, place: &project, text: &text, id };
            self.announce(workspace.as_deref(), event, banner, cx);
        }
        self.update_badge(cx);
        cx.notify();
    }

    pub fn update_badge(&mut self, cx: &mut Context<Self>) {
        let count = self.sessions.values().filter(|session| session.read(cx).attention).count();
        let badge = settings::get(cx).notify.badge;
        let count = if badge { count } else { 0 };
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

    pub fn apply(&mut self, probe: Probe, agents: &HashSet<String>, cx: &mut Context<Self>) -> Option<(Event, String)> {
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
        let background = agent_running
            && if name.as_deref().and_then(AgentKind::from_executable) == Some(AgentKind::Codex) {
                codex_background(&lines, probe.info.as_ref().is_some_and(|info| info.codex_background))
            } else {
                crate::strip::background(&lines, !subagents.is_empty()).unwrap_or(self.background)
            };
        if (self.nucleus || self.idea_fork)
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
        let kept = self.heartbeat.as_ref().and_then(|heartbeat| heartbeat.kept);
        let mut info = probe.info.map(|info| crate::agent_info::AgentInfo { compacting, kept, ..info });
        if let Some(info) = info.as_mut() {
            let same = self.agent_info.as_ref().is_some_and(|old| old.started == info.started);
            let started = probe.process.as_ref().filter(|_| !same).map(|process| process.skips);
            self.note_skip(started, &lines);
            info.modes = self.modes();
            info.cache_mode = self.cache_mode(info, std::time::SystemTime::now());
        }
        if let Some((old, new)) = self.agent_info.as_ref().zip(info.as_mut()) {
            agent_info::keep_model(old, new);
        }
        let switched_codex = self.agent_info.as_ref().zip(info.as_ref()).is_some_and(|(old, new)| {
            AgentKind::from_executable(&new.agent) == Some(AgentKind::Codex)
                && old.conversation.is_some()
                && old.conversation != new.conversation
        });
        let unseen_turn = self.agent_info.as_ref().zip(info.as_ref()).is_some_and(|(old, new)| {
            let before = if old.transcript == new.transcript {
                old.turns
            } else if old.transcript.is_none() {
                0
            } else {
                new.turns
            };
            new.turn == Some(false) && new.turns > before
        });
        let changed = self.foreground != name
            || self.background != background
            || self.subagents != subagents
            || self.agent_info != info
            || self.outputs != probe.outputs
            || self.chat.tasks.nested != probe.nested
            || probe.viewed.is_some();
        self.background = background;
        self.foreground = name.clone();
        if self.kind != Kind::Agent && self.running_agent.is_none() && agent_running {
            self.idle_since = std::time::SystemTime::now();
        }
        self.running_agent = agent_running.then(|| name.clone().unwrap_or_default());
        self.cwd = probe.process.as_ref().and_then(|info| info.cwd.clone()).or(self.cwd.take());
        self.branch = probe.branch;
        if switched_codex {
            self.switch_codex(probe.messages.as_ref().map(|(_, messages)| messages.as_slice()).unwrap_or_default(), cx);
        }
        self.subagents = subagents;
        self.outputs = probe.outputs;
        self.chat.tasks.nested = probe.nested;
        self.chat.tasks.live = self.subagents.iter().map(|subagent| subagent.id.clone()).collect();
        if !switched_codex && let Some(messages) = probe.viewed {
            self.chat.show_agent(messages);
        }
        self.agent_info = info;
        if let Some((length, messages)) = probe.messages {
            self.chat.update(length, messages);
            self.scan_links(cx);
            cx.notify();
        }
        let goes_on = agent_running && !self.chat.stopped();
        let limit = crate::limit::limited(&self.chat.messages).filter(|_| goes_on);
        if self.limit != limit {
            self.limit = limit;
            cx.emit(crate::session::SessionEvent::Changed);
            cx.notify();
        }
        let failure = match self.exit {
            Some(_) => self.failure.clone(),
            None => crate::failure::failed(&self.chat.messages).filter(|_| goes_on),
        };
        let before = std::mem::replace(&mut self.failure, failure);
        if self.failure != before {
            cx.emit(crate::session::SessionEvent::Changed);
            cx.notify();
        }
        let reported = self.agent.filter(|kind| kind.switches_conversations());
        if let Some(info) = self.agent_info.as_ref().filter(|_| self.kind == Kind::Agent)
            && reported.is_some()
            && AgentKind::from_executable(&info.agent) == reported
            && (switched_codex || info.conversation.is_some())
        {
            self.conversation = info.conversation.clone();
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
        } else if agent_running && (self.codex_asks(&lines) || self.agy_asks(&lines) || self.pi_asks(&lines)) {
            self.activity = Activity::Waiting;
        } else if let Some(info) = self
            .agent_info
            .as_ref()
            .filter(|info| agent_running && AgentKind::from_executable(&info.agent) == Some(AgentKind::Codex))
        {
            let working = info.turn == Some(true) && !crate::chat::codex::abandoned(&lines);
            self.activity = if working { Activity::Working } else { Activity::Idle };
        } else if agent_running && self.agent().is_some_and(|agent| agent.kind == AgentKind::Agy) {
            self.activity = match crate::strip::antigravity_working(&lines) {
                Some(true) => Activity::Working,
                None if previous == Activity::Working => previous,
                _ if crate::strip::antigravity_approval(&lines).is_some() => Activity::Waiting,
                _ => Activity::Idle,
            };
        } else if agent_running {
            if previous == Activity::Waiting {
                self.activity = Activity::Idle;
            }
            let last = self.terminal.activity.last_output.load(Ordering::Acquire);
            let since = self.terminal.activity.busy_since.load(Ordering::Acquire);
            let busy = now.saturating_sub(last) < 1500;
            if busy && now.saturating_sub(since) >= 2000 {
                self.activity = Activity::Working;
            } else if !busy && previous == Activity::Working {
                let worked = last.saturating_sub(since) >= 5000;
                if now.saturating_sub(last) >= 2000 {
                    self.activity = Activity::Idle;
                    if !worked && self.failure.is_none() {
                        if self.typed.is_some() {
                            self.idle_since = std::time::SystemTime::now();
                        }
                        return None;
                    }
                }
            }
        } else {
            self.activity = Activity::Idle;
        }
        let retry = (self.activity == Activity::Working).then(|| self.read_retry(&lines)).flatten();
        let retry = retry.map(|retry| retry.short);
        let changed = changed || self.retry != retry;
        self.retry = retry;
        if previous != self.activity {
            let spent = self.since.elapsed().unwrap_or_default();
            self.worked = if previous == Activity::Working { spent } else { Duration::ZERO };
            self.since = std::time::SystemTime::now();
            self.idle_since = self.since;
        } else if unseen_turn {
            self.worked = Duration::ZERO;
        }
        self.settle_nudges(previous == Activity::Working);
        if changed || previous != self.activity {
            cx.emit(crate::session::SessionEvent::Changed);
            cx.notify();
        }
        let agent = capitalized(self.running_agent.as_deref().unwrap_or("agent"));
        let previous = if unseen_turn && self.activity == Activity::Idle { Activity::Working } else { previous };
        let failed = self.just_failed(before.as_ref()).then_some(Activity::Idle);
        match (change(previous, self.activity).or(failed)?, self.limited_until()) {
            (Activity::Waiting, _) => Some((Event::Waiting, format!("{agent} is waiting for input"))),
            (_, Some(at)) => {
                Some((Event::Limited, format!("{agent} hit its usage limit, {}", crate::limit::status(at))))
            }
            _ => match self.failed() {
                Some(_) if self.is_nudged() => None,
                Some(failure) => Some((Event::Failed, format!("{agent} stopped with an error: {}", failure.text))),
                None => Some((Event::Finished, format!("{agent} finished"))),
            },
        }
    }
}

fn change(previous: Activity, activity: Activity) -> Option<Activity> {
    match (previous, activity) {
        (Activity::Working, Activity::Idle) => Some(Activity::Idle),
        (previous, Activity::Waiting) if previous != Activity::Waiting => Some(Activity::Waiting),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{asks_trust, change, compacting, trust_keys};
    use crate::session::Activity;

    #[test]
    fn shows_codex_background_work_after_the_turn_finishes() {
        use crate::transcript::{Format, Parsed, parse_line};

        let mut parsed = Parsed::default();
        for line in [
            r#"{"type":"event_msg","payload":{"type":"task_started"}}"#,
            r#"{"type":"event_msg","payload":{"type":"sub_agent_activity","kind":"started","agent_thread_id":"worker"}}"#,
            r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#,
        ] {
            parse_line(Format::Codex, line, &mut parsed);
        }
        assert_eq!(parsed.turn, Some(false));
        assert!(super::codex_background(&["› ".into()], !parsed.codex_agents.is_empty()));
        parse_line(
            Format::Codex,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"SubAgentActivity","kind":"completed","agent_thread_id":"worker"}}}"#,
            &mut parsed,
        );
        assert!(parsed.codex_agents.is_empty());
        let shell = "2 background terminals running · /ps to view · /stop to close";
        assert!(super::codex_background(&[shell.into(), "› ".into()], false));
        assert!(!super::codex_background(&["› ".into()], false));
    }

    #[test]
    fn finishes_while_background_tasks_run() {
        let rule = "─".repeat(40);
        let screen = |footer: &str| -> Vec<String> {
            format!("⏺ Started the job\n{rule}\n❯ \n{rule}\n{footer}\n").lines().map(str::to_string).collect()
        };
        assert!(crate::strip::background(&screen("  ⏵⏵ auto mode on · 1 shell · ↓ to manage"), false).unwrap());
        assert!(crate::strip::background(&screen("  1 shell, 1 monitor still running"), false).unwrap());
        assert!(!crate::strip::background(&screen("  ⏵⏵ auto mode on · ← 1 agent"), false).unwrap());
        assert!(!crate::strip::background(&screen("  1 MCP server failed · /mcp"), true).unwrap());
        assert_eq!(change(Activity::Working, Activity::Idle), Some(Activity::Idle));
        assert_eq!(change(Activity::Idle, Activity::Idle), None);
        assert_eq!(change(Activity::Idle, Activity::Waiting), Some(Activity::Waiting));
        assert_eq!(change(Activity::Idle, Activity::Working), None);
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
