use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use futures::StreamExt;
use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Point, Size, Task,
};
use nucli_core::notice;

use crate::agents::{self, AgentKind, AgentProfile, CacheTime, ShellProfile};
use crate::settings;
use crate::store::PROGRESS_DELAY;
use crate::terminal::{self, Event, GridSize, Launch, Terminal};
use crate::theme::ItemColor;
use crate::ui;
use crate::window::WorkspaceView;

pub use nucli_core::session::{Activity, Kind};

pub enum SessionEvent {
    Changed,
    Exited(Option<u32>),
    Attention(notice::Event, String),
    OpenPath(PathBuf, Option<usize>),
    OpenFolder(PathBuf),
    Run(String),
    Watch(String),
    ShowIdea(String),
    Menu(gpui::Point<gpui::Pixels>, Option<crate::terminal::links::Target>),
    ContextMenu(gpui::Bounds<gpui::Pixels>),
    LimitsMenu(gpui::Bounds<gpui::Pixels>),
    ModelMenu(gpui::Bounds<gpui::Pixels>),
    ModeMenu(gpui::Bounds<gpui::Pixels>),
    CanvasMenu(gpui::Point<gpui::Pixels>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub parent: String,
    pub id: String,
    pub path: PathBuf,
    pub kind: AgentKind,
}

#[derive(Clone)]
pub struct Spec {
    pub workspace: String,
    pub project: Option<PathBuf>,
    pub shell_name: Option<String>,
    pub id: Option<String>,
    pub kind: Kind,
    pub profile: Option<AgentProfile>,
    pub shell: Option<String>,
    pub conversation: Option<String>,
    pub resume: bool,
    pub cwd: PathBuf,
    pub restored: Option<String>,
    pub prompt: Option<String>,
    pub nucleus: bool,
    pub idea_fork: bool,
    pub cache: Option<CacheTime>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cut: Option<u64>,
}

pub struct Session {
    pub id: String,
    pub kind: Kind,
    pub profile: Option<String>,
    label: Option<String>,
    pub agent: Option<AgentKind>,
    pub shell: Option<String>,
    pub shell_name: Option<String>,
    pub name: Option<String>,
    pub title: Option<String>,
    pub color: Option<ItemColor>,
    pub tint: Option<ItemColor>,
    pub conversation: Option<String>,
    pub project: PathBuf,
    pub terminal: Terminal,
    pub focus: FocusHandle,
    pub exit: Option<Option<u32>>,
    pub activity: Activity,
    pub attention: bool,
    pub notice: Option<(String, SystemTime)>,
    pub event: Option<notice::Event>,
    pub worked: Duration,
    pub cwd: Option<PathBuf>,
    pub foreground: Option<String>,
    pub running_agent: Option<String>,
    pub branch: Option<String>,
    pub subagents: Vec<crate::claude::Subagent>,
    pub subagent: Option<Link>,
    pub outputs: Vec<(std::path::PathBuf, String)>,
    pub agent_info: Option<crate::agent_info::AgentInfo>,
    pub started: SystemTime,
    pub since: SystemTime,
    pub idle_since: SystemTime,
    pub view: terminal::view::ViewState,
    pub uplink: Option<bool>,
    pub notifications: Option<bool>,
    pub remote: Option<Remote>,
    pub pending: Option<String>,
    pub nucleus: bool,
    pub idea_fork: bool,
    pub supervised: bool,
    pub guest: Option<crate::posts::End>,
    pub launched_by: Option<String>,
    pub trusted: bool,
    pub task: Option<String>,
    pub worktree: Option<crate::persist::Worktree>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub argument: Option<String>,
    pub inbox: Vec<String>,
    pub told: Vec<String>,
    pub stopped: Vec<String>,
    pub owed: Option<crate::nucleus::report::Owed>,
    pub kept: Option<u64>,
    pub waited: Option<String>,
    pub typed: Option<std::time::Instant>,
    pub wrote: bool,
    pub typing: crate::typing::Typing,
    pub asked: Option<std::time::Instant>,
    pub background: bool,
    pub limit: Option<crate::limit::Limited>,
    pub retry: Option<String>,
    pub limit_grace: std::time::Duration,
    pub ping: Option<crate::limit::Ping>,
    pub failure: Option<crate::failure::Failure>,
    pub nudges: usize,
    pub cut: Option<crate::resume::Cut>,
    pub cache: Option<CacheTime>,
    pub heartbeat: Option<crate::heartbeat::Heartbeat>,
    pub chat: crate::chat::Chat,
    _events: Task<()>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub key: crate::uplink::wire::Key,
    pub device: String,
    pub tab: String,
    pub project: String,
    pub root: String,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub changes: Option<crate::git::DiffStat>,
    pub led: bool,
    pub computer: Option<String>,
    pub beyond: bool,
    pub cut: bool,
    pub online: bool,
    pub control: bool,
}

impl Remote {
    pub fn scoped(&self, path: &str) -> String {
        match crate::uplink::place::split(Path::new(&self.root)) {
            Some((key, _)) if !crate::uplink::place::is_away(Path::new(path)) => {
                crate::uplink::place::path(&key, path).to_string_lossy().into_owned()
            }
            _ => path.to_string(),
        }
    }

    pub fn off(&self) -> Option<&str> {
        match (self.online, self.beyond) {
            (false, _) => Some(&self.device),
            (_, true) => Some(self.computer.as_deref().unwrap_or(&self.device)),
            _ => None,
        }
    }

    pub fn place(&self, path: &Path) -> PathBuf {
        crate::uplink::place::path(&self.key, &self.scoped(&path.to_string_lossy()))
    }

    pub fn home(&self) -> PathBuf {
        if self.root.is_empty() { PathBuf::new() } else { crate::uplink::place::path(&self.key, &self.root) }
    }
}

impl EventEmitter<SessionEvent> for Session {}

fn agent_title(title: &str) -> &str {
    let title = match title.split_once("Action Required | ") {
        Some((mark, rest)) if mark.starts_with('[') => rest,
        _ => title,
    };
    title
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '✳' | '✶' | '✻' | '✽' | '✢' | '*' | '·' | '\u{25D0}'..='\u{25D3}' | '\u{2800}'..='\u{28FF}')
        })
        .trim_end()
}

fn own_title(title: &str) -> Option<&str> {
    let title = title.trim();
    let program = title.as_bytes().get(1..3) == Some(b":\\".as_slice());
    let after = title.to_ascii_lowercase().find(".exe").filter(|_| program).map(|at| &title[at + 4..]);
    let shown = match after {
        Some("") => "",
        Some(after) => after.strip_prefix(" - ").unwrap_or(title).trim(),
        None => title,
    };
    (!shown.is_empty()).then_some(shown)
}

fn pick_title(title: Option<&str>, task: Option<&str>, profile: Option<&str>) -> Option<String> {
    let generic = |title: &str| {
        let title = title.to_lowercase();
        crate::agent_kind::AGENTS.iter().any(|agent| agent.titles.contains(&title.as_str()))
            || profile.is_some_and(|profile| profile.to_lowercase() == title)
    };
    let task = task.and_then(|task| task.lines().map(str::trim).find(|line| !line.is_empty()));
    if let Some(title) = title.filter(|title| !title.is_empty() && (task.is_none() || !generic(title))) {
        return Some(title.to_string());
    }
    task.map(|task| match task.char_indices().nth(60) {
        Some((end, _)) => format!("{}…", &task[..end]),
        None => task.to_string(),
    })
}

pub fn default_size(settings: &settings::Settings) -> GridSize {
    let size = settings.font_size();
    GridSize { cols: 100, rows: 30, cell_width: size * 0.6, cell_height: size * settings.line_height() }
}

pub fn is_working(running: bool, activity: Activity, output_age: Option<std::time::Duration>) -> bool {
    running
        && (activity == Activity::Working
            || (activity == Activity::Idle && output_age.is_some_and(|age| age < std::time::Duration::from_secs(10))))
}

impl Session {
    pub fn spawn(spec: Spec, size: GridSize, cx: &mut App) -> anyhow::Result<Entity<Session>> {
        let id = spec.id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let own = settings::of(cx, &spec.workspace);
        let chat = match spec.profile.as_ref().map(|profile| profile.view.as_str()) {
            Some("chat") => true,
            Some("terminal") => false,
            _ => own.agent_chat,
        };
        let visuals = chat && own.chat.visuals;
        let command = cx.background_executor().spawn(async move {
            let command = command(&spec, visuals, &[]);
            (spec, command)
        });
        let (spec, (program, args, mut profile_env)) = cx.foreground_executor().block_on(command);
        let settings = settings::of(cx, &spec.workspace);
        let shell = spec
            .shell
            .as_deref()
            .filter(|_| spec.kind != Kind::Agent)
            .and_then(|path| ShellProfile::find(&settings.shells, spec.shell_name.as_deref(), path));
        let (args, own) = match shell {
            Some(shell) => (shell.start_arguments(), Some(&shell.env)),
            None => (args, None),
        };
        let project = spec.project.as_deref().unwrap_or(Path::new(""));
        let env = &settings::of_project(cx, &spec.workspace, project).env;
        profile_env = variables(env).chain(own.into_iter().flat_map(variables)).chain(profile_env).collect();
        let options = settings.terminal.clone();
        let cache =
            spec.cache.filter(|_| profile_env.iter().any(|(name, _)| crate::agent_kind::is_cache_variable(name)));
        let heartbeat = crate::heartbeat::Heartbeat::new(&spec, profile_env.clone(), visuals);
        profile_env.extend(crate::control::variables(&id, cx));
        let launch = environment(program, args, profile_env, spec.cwd.clone());
        let settings = settings::of(cx, &spec.workspace);
        let cursor = terminal::cursor_style(settings.cursor, settings.blinks());
        let (mut terminal, events) = Terminal::spawn(launch, size, cursor)?;
        terminal.set_history(options.scrollback());
        terminal.set_prompt_at_bottom(options.prompt_at_bottom, false);
        terminal.anchor_prompt(spec.kind != Kind::Agent);
        if let Some(text) = spec.restored.as_deref().filter(|text| !text.trim().is_empty()) {
            let body = text.replace('\n', "\r\n");
            let mark = terminal::RESTORED_MARK;
            terminal.feed(format!("\x1b[2m{body}\x1b[0m\r\n\x1b[2m{mark}\x1b[0m\r\n").as_bytes());
        }
        Ok(Session::create(id, spec.kind, Some(spec.workspace.clone()), terminal, events, cx, |session| {
            session.profile = spec.profile.as_ref().map(|profile| profile.id.clone());
            session.label = spec.profile.as_ref().map(|profile| profile.name.clone());
            session.agent = spec.profile.as_ref().and_then(AgentProfile::kind);
            session.shell = spec.shell.clone();
            session.shell_name = spec.shell_name.clone();
            session.conversation = spec.conversation.clone();
            session.project = spec.cwd.clone();
            session.pending = spec.prompt.clone().filter(|_| !prompt_argument(&spec));
            session.argument = spec.prompt.clone().filter(|_| prompt_argument(&spec));
            session.nucleus = spec.nucleus;
            session.idea_fork = spec.idea_fork;
            session.cache = cache;
            session.heartbeat = heartbeat;
            session.model = spec.model.clone();
            session.effort = spec.effort.clone();
            session.task = spec.prompt.clone();
            session.cut = spec.cut.filter(|_| spec.resume).map(crate::resume::Cut::new);
            session.chat.capable = spec.profile.as_ref().is_some_and(|profile| {
                crate::agent_info::format(&crate::agents::command_name(&profile.executable)).is_some()
            });
            session.chat.shown = session.chat.capable && (spec.nucleus || chat);
        }))
    }

    pub fn mirror(
        id: String,
        remote: Remote,
        tab: &crate::uplink::protocol::RemoteTab,
        requests: terminal::Requests,
        cx: &mut App,
    ) -> (Entity<Session>, std::sync::mpsc::Sender<terminal::Feed>) {
        let settings = settings::get(cx);
        let cursor = terminal::cursor_style(settings.cursor, settings.blinks());
        let (terminal, events, feeds) = Terminal::mirror(default_size(settings), cursor, requests);
        let workspace = crate::store::store(cx).read(cx).workspace_of(&id).map(|workspace| workspace.id.clone());
        let chat = workspace.map_or(settings.agent_chat, |workspace| settings::of(cx, &workspace).agent_chat);
        let entity = Session::create(id, tab.kind, None, terminal, events, cx, |session| {
            session.remote = Some(remote);
            session.idle_since = SystemTime::UNIX_EPOCH;
            session.apply_remote(tab, chat);
        });
        (entity, feeds)
    }

    fn create(
        id: String,
        kind: Kind,
        workspace: Option<String>,
        terminal: Terminal,
        mut events: futures::channel::mpsc::UnboundedReceiver<Event>,
        cx: &mut App,
        setup: impl FnOnce(&mut Session),
    ) -> Entity<Session> {
        cx.new(|cx| {
            let task = cx.spawn(async move |this: gpui::WeakEntity<Session>, cx: &mut gpui::AsyncApp| {
                while let Some(event) = events.next().await {
                    if this.update(cx, |session, cx| session.handle(event, cx)).is_err() {
                        break;
                    }
                }
            });
            cx.spawn(async move |this: gpui::WeakEntity<Session>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(530)).await;
                    let alive = this.update(cx, |session, cx| {
                        if session.view.focused && session.view.blinks && session.exit.is_none() {
                            session.view.cursor_hidden = !session.view.cursor_hidden;
                            cx.notify();
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.spawn(async move |this: gpui::WeakEntity<Session>, cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(PROGRESS_DELAY).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
            let mut session = Session {
                id,
                kind,
                profile: None,
                agent: None,
                shell: None,
                shell_name: None,
                name: None,
                title: None,
                color: None,
                tint: None,
                conversation: None,
                project: PathBuf::new(),
                terminal,
                focus: cx.focus_handle(),
                exit: None,
                activity: Activity::Idle,
                attention: false,
                notice: None,
                event: None,
                worked: Duration::ZERO,
                cwd: None,
                foreground: None,
                running_agent: None,
                branch: None,
                subagents: Vec::new(),
                subagent: None,
                outputs: Vec::new(),
                agent_info: None,
                started: SystemTime::now(),
                since: SystemTime::now(),
                idle_since: SystemTime::now(),
                view: Default::default(),
                uplink: None,
                notifications: None,
                remote: None,
                pending: None,
                nucleus: false,
                idea_fork: false,
                supervised: false,
                guest: None,
                launched_by: None,
                trusted: false,
                task: None,
                worktree: None,
                model: None,
                effort: None,
                argument: None,
                inbox: Vec::new(),
                told: Vec::new(),
                stopped: Vec::new(),
                owed: None,
                kept: None,
                waited: None,
                typed: None,
                wrote: false,
                typing: Default::default(),
                asked: None,
                background: false,
                limit: None,
                retry: None,
                limit_grace: nucli_core::chips::LIMIT_GRACE,
                ping: None,
                failure: None,
                nudges: 0,
                cut: None,
                cache: None,
                heartbeat: None,
                label: None,
                chat: Default::default(),
                _events: task,
            };
            setup(&mut session);
            session.apply_look(workspace.as_deref(), cx);
            session
        })
    }

    pub fn inheritance(&self) -> (Option<String>, Option<AgentKind>, PathBuf, Option<String>) {
        (self.profile.clone(), self.agent, self.project.clone(), self.running_agent.clone())
    }

    pub fn for_subagent(
        inherited: (Option<String>, Option<AgentKind>, PathBuf, Option<String>),
        link: Link,
        description: &str,
        cx: &mut App,
    ) -> Entity<Session> {
        let settings = settings::get(cx);
        let cursor = terminal::cursor_style(settings.cursor, settings.blinks());
        let (terminal, events, _feeds) = Terminal::mirror(default_size(settings), cursor, Box::new(|_| true));
        let (profile, agent, project, running_agent) = inherited;
        let description = description.to_string();
        Session::create(link.id.clone(), Kind::Agent, None, terminal, events, cx, move |session| {
            session.name = Some(description);
            session.profile = profile;
            session.agent = agent;
            session.project = project;
            session.running_agent = running_agent;
            session.activity = Activity::Working;
            session.chat.capable = true;
            session.chat.shown = true;
            session.subagent = Some(link);
        })
    }

    pub fn apply_remote(&mut self, tab: &crate::uplink::protocol::RemoteTab, chat_first: bool) -> bool {
        let before = (
            self.name.clone(),
            self.color,
            self.activity,
            self.attention,
            self.foreground.clone(),
            self.running_agent.clone(),
            self.exit,
            self.remote.clone(),
            self.agent_info.clone(),
            self.limit,
            (self.failure.clone(), self.retry.clone()),
        );
        self.name = Some(tab.title.clone()).filter(|title| !title.is_empty());
        self.color = tab.color;
        if self.activity != tab.activity {
            self.since = SystemTime::now();
            self.idle_since = self.since;
        }
        self.idle_since = tab.idle.unwrap_or(self.idle_since);
        self.activity = tab.activity;
        self.attention = tab.attention;
        self.foreground = tab.program.clone();
        self.running_agent = tab.agent.clone();
        self.exit = (!tab.running).then_some(Some(u32::from(tab.failed)));
        self.agent_info = tab.info.clone();
        self.limit = tab.limited_until().map(|reset| crate::limit::Limited { reset, at: None });
        self.retry = tab.retrying.clone();
        self.failure =
            tab.error.as_ref().map(|text| crate::failure::Failure { text: text.clone(), passes: false, at: None });
        self.project = PathBuf::from(crate::uplink::place::plain(Path::new(&tab.project)));
        self.profile = tab.profile.clone();
        self.nucleus = tab.nucleus;
        self.subagent = tab.parent.as_ref().map(|parent| Link {
            parent: crate::uplink::sibling_id(&self.id, parent),
            id: crate::uplink::plain_id(&self.id).to_string(),
            path: PathBuf::new(),
            kind: tab.agent.as_deref().and_then(AgentKind::from_executable).unwrap_or(AgentKind::Claude),
        });
        let chat = self.chat.capable;
        if chat != tab.chat {
            self.chat.capable = tab.chat;
            self.chat.shown = tab.chat && (tab.nucleus || chat_first);
        }
        if let Some(remote) = &mut self.remote {
            remote.root = tab.project.clone();
            remote.cwd = tab.cwd.clone();
            remote.branch = tab.branch.clone();
            remote.worktree = tab.worktree.clone();
            remote.changes = tab.changes;
            remote.led = tab.supervised;
            remote.computer = tab.computer.clone();
            remote.beyond = tab.offline;
            remote.cut = tab.cut;
        }
        let after = (
            self.name.clone(),
            self.color,
            self.activity,
            self.attention,
            self.foreground.clone(),
            self.running_agent.clone(),
            self.exit,
            self.remote.clone(),
            self.agent_info.clone(),
            self.limit,
            (self.failure.clone(), self.retry.clone()),
        );
        before != after || chat != self.chat.capable
    }

    fn handle(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Wakeup => {
                self.terminal.take_wakeup();
                self.follow_codex_output(cx);
                self.refresh_search(cx);
                cx.notify();
            }
            Event::Title(title) => {
                self.title = title.as_deref().and_then(own_title).map(String::from);
                cx.emit(SessionEvent::Changed);
                cx.notify();
            }
            Event::Bell => cx.emit(SessionEvent::Attention(notice::Event::Bell, "Needs attention".into())),
            Event::Notify(text) => cx.emit(SessionEvent::Attention(notice::Event::Program, text)),
            Event::Clipboard(text) => {
                if self.options(cx).clipboard_write && (self.remote.is_none() || self.in_use(cx)) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Event::Exit(code) => {
                self.exit = Some(code);
                self.activity = Activity::Idle;
                self.finish_codex_delivery(code, cx);
                let own = self.remote.is_none() && !self.nucleus && !self.idea_fork && self.subagent.is_none();
                let kept = own && self.settings(cx).tabs.close_on_exit == settings::CloseOnExit::Never;
                if code != Some(0) || kept {
                    let text = match code {
                        Some(code) => format!("\r\n\x1b[2m[process exited with code {code}]\x1b[0m\r\n"),
                        None => "\r\n\x1b[2m[process exited]\x1b[0m\r\n".to_string(),
                    };
                    self.terminal.feed(text.as_bytes());
                }
                self.failure = (self.kind == Kind::Agent && self.subagent.is_none())
                    .then(|| self.terminal.text(30))
                    .and_then(|output| {
                        let columns = self.terminal.size().cols;
                        crate::failure::exited(code, &output, columns, !self.chat.messages.is_empty())
                    });
                cx.emit(SessionEvent::Exited(code));
                cx.notify();
            }
        }
    }

    fn in_use(&self, cx: &mut App) -> bool {
        let input = self.chat.composer.as_ref().map(|composer| composer.read(cx).focus_handle(cx));
        let Some(window) = cx.active_window().and_then(|window| window.downcast::<WorkspaceView>()) else {
            return false;
        };
        let used = window.update(cx, |view, window, cx| {
            let state = crate::store::store(cx).read(cx).workspace(&view.workspace);
            let shown = state.is_some_and(|state| state.visible_tabs().contains(&self.id));
            let focused = input.iter().chain([&self.focus]).any(|focus| focus.is_focused(window));
            shown && focused && window.is_window_active()
        });
        used.unwrap_or(false)
    }

    pub fn controls(&self) -> bool {
        self.remote.as_ref().is_none_or(|remote| remote.control)
    }

    pub fn settings<'a>(&self, cx: &'a App) -> &'a settings::Settings {
        let workspace = crate::store::store(cx).read(cx).workspace_of(&self.id);
        workspace.map_or_else(|| settings::get(cx), |workspace| settings::of(cx, &workspace.id))
    }

    pub fn options<'a>(&self, cx: &'a App) -> &'a settings::TerminalSettings {
        &self.settings(cx).terminal
    }

    pub fn display_title(&self) -> String {
        if let Some(name) = self.name.as_ref().filter(|name| !name.is_empty()) {
            return name.clone();
        }
        let agent = self.kind == Kind::Agent || self.running_agent.is_some();
        let title = self.title.as_deref().map(|title| if agent { agent_title(title) } else { title.trim() });
        if let Some(title) = pick_title(title, self.task.as_deref(), self.agent_label()) {
            return title;
        }
        match self.kind {
            Kind::Agent => self.agent_label().unwrap_or("agent").into(),
            _ => self.shell.as_deref().map(agents::command_name).unwrap_or_else(|| "shell".into()),
        }
    }

    pub fn placed(&self, path: &Path) -> PathBuf {
        match &self.remote {
            Some(remote) => remote.place(path),
            None => path.to_path_buf(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.exit.is_none()
    }

    pub fn output_age(&self) -> Option<std::time::Duration> {
        let last = self.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire);
        (last > 0).then(|| std::time::Duration::from_millis(crate::terminal::now_ms().saturating_sub(last)))
    }

    pub fn working(&self) -> bool {
        let told = self.remote.is_some() || self.agent().is_some_and(|agent| agent.kind.reports_status());
        is_working(self.is_running(), self.activity, self.output_age().filter(|_| !told))
    }

    pub fn is_agent_at_work(&self) -> bool {
        self.remote.is_none()
            && self.subagent.is_none()
            && self.is_running()
            && (self.kind == Kind::Agent || self.running_agent.is_some())
            && self.activity == Activity::Working
    }

    pub fn works_for_another_computer(&self) -> bool {
        self.guest.is_some() && self.is_agent_at_work()
    }

    pub fn shown_activity(&self) -> Activity {
        if self.working() { Activity::Working } else { self.activity }
    }

    pub fn retrying(&self) -> Option<&str> {
        self.retry.as_deref().filter(|_| self.exit.is_none() && self.activity == Activity::Working)
    }

    pub fn read_retry(&self, lines: &[String]) -> Option<nucli_core::retry::Retry> {
        let error = self.chat.messages.last().filter(|message| message.error && message.resets.is_none());
        nucli_core::retry::read(lines, error.map(|message| message.text.as_str()))
    }

    pub fn program(&self) -> Option<&str> {
        let shell = self.shell.as_deref().map(agents::command_name);
        self.foreground
            .as_deref()
            .filter(|name| Some(*name) != shell.as_deref() && !agents::KNOWN_SHELLS.contains(name))
    }

    pub fn terminal_title(&self) -> String {
        if let Some(name) = self.name.as_ref().filter(|name| !name.is_empty()) {
            return name.clone();
        }
        let shell = || self.shell.as_deref().map(agents::command_name).unwrap_or_else(|| "shell".into());
        if self.is_running() { self.foreground.clone().unwrap_or_else(shell) } else { shell() }
    }

    pub fn silent_for(&self) -> Option<Duration> {
        let silent = self.is_running()
            && self.subagent.is_none()
            && self.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire) == 0;
        let age = self.started.elapsed().unwrap_or_default();
        Some(age).filter(|age| silent && *age < Duration::from_secs(15))
    }

    pub fn is_offline(&self) -> bool {
        self.remote.as_ref().is_some_and(|remote| remote.off().is_some())
    }

    pub fn is_starting(&self) -> bool {
        self.remote.is_none() && self.silent_for().is_some_and(|age| age >= PROGRESS_DELAY)
    }

    pub fn apply_look(&mut self, workspace: Option<&str>, cx: &App) {
        let settings = workspace.map_or_else(|| settings::get(cx), |workspace| settings::of(cx, workspace));
        let custom = crate::theme::custom(cx);
        let own =
            self.profile_theme(cx).map(|id| std::rc::Rc::new(crate::theme::resolve(&id, settings.is_dark(cx), custom)));
        let theme = own.clone().unwrap_or_else(|| ui::theme_of(workspace, cx));
        self.terminal.set_colors(terminal::view::color_table(&theme));
        self.view.theme = own;
        self.view.blinks = settings.blinks();
        self.view.cursor_hidden &= self.view.blinks;
        if let Some(profile) = self.own_profile(crate::settings::get(cx)) {
            self.label = Some(profile.name.clone());
        }
        self.limit_grace = settings.limits.grace();
        self.tint = self.own_profile(settings).and_then(|profile| profile.color);
        self.terminal.set_cursor(terminal::cursor_style(settings.cursor, settings.blinks()));
    }

    pub fn profile_theme(&self, cx: &App) -> Option<String> {
        let profile = self.own_profile(settings::get(cx))?;
        Some(profile.theme.clone()).filter(|theme| !theme.is_empty())
    }

    fn own_profile<'a>(&self, settings: &'a settings::Settings) -> Option<&'a AgentProfile> {
        let name = self.profile.as_ref().filter(|_| self.remote.is_none())?;
        settings.agent(name)
    }

    pub fn agent_label(&self) -> Option<&str> {
        self.label.as_deref().or(self.profile.as_deref())
    }

    pub fn led(&self) -> bool {
        self.supervised || self.guest.is_some()
    }

    pub fn own_branch(&self) -> Option<&str> {
        let here = self.worktree.as_ref().map(|worktree| worktree.branch.as_str());
        here.or_else(|| self.remote.as_ref()?.worktree.as_deref())
    }

    pub fn saved_tab(&self) -> crate::persist::SavedTab {
        crate::persist::SavedTab {
            id: self.id.clone(),
            kind: Some(self.kind),
            profile: self.profile.clone(),
            shell: self.shell.clone(),
            shell_name: self.shell_name.clone(),
            name: self.name.clone(),
            color: self.color,
            conversation: self.conversation.clone(),
            cwd: self.cwd.clone(),
            uplink: self.uplink,
            notifications: self.notifications,
            supervised: self.supervised,
            guest: self.guest.clone(),
            launched_by: self.launched_by.clone(),
            task: self.task.clone(),
            draft: self.chat.kept_draft(),
            worktree: self.worktree.clone(),
            model: self.model.clone(),
            effort: self.effort.as_ref().map(|started| effort_now(started, self.agent_info.as_ref())),
            replies: self.inbox.clone(),
            waiting: self.waiting(),
            reactions: self.chat.reactions.kept().to_vec(),
            cut: self.cut_at(),
            idle: (self.kind == Kind::Agent).then(|| self.rested().unwrap_or_else(SystemTime::now)),
        }
    }

    pub fn unsent_there(&self) -> Option<String> {
        let draft = self.chat.kept_draft();
        match self.is_offline() {
            true => crate::nucleus::unsent_draft(&self.waiting(), draft.as_deref()),
            false => draft,
        }
    }

    pub fn lost_there(&self) -> Option<String> {
        let mut waiting = self.chat.waiting(false);
        let held = self.chat.held_texts();
        waiting.retain(|waiting| self.is_offline() || waiting.at <= self.chat.cut && !held.contains(&waiting.text));
        crate::nucleus::unsent_draft(&waiting, self.chat.kept_draft().as_deref())
    }

    pub fn rested(&self) -> Option<SystemTime> {
        (self.activity == Activity::Idle).then_some(self.idle_since)
    }

    pub fn kill(&mut self) {
        if self.exit.is_none() {
            self.terminal.kill();
        }
    }

    pub fn cell_at(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let (origin, cell) = self.view.layout?;
        let x = f32::from(position.x - origin.x) / f32::from(cell.width);
        let y = f32::from(position.y - origin.y) / f32::from(cell.height);
        if x < 0.0 || y < 0.0 {
            return None;
        }
        Some((x as usize, y as usize))
    }

    pub fn cell_size(&self) -> Option<Size<Pixels>> {
        self.view.layout.map(|(_, cell)| cell)
    }

    pub fn working_dir(&self) -> &Path {
        self.cwd.as_deref().unwrap_or(&self.project)
    }

    pub fn flush_pending(&mut self, cx: &mut Context<Self>) {
        let last = self.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire);
        let settled = last > 0 && crate::terminal::now_ms().saturating_sub(last) >= 1500;
        if !settled || self.running_agent.is_none() || self.activity == Activity::Waiting {
            return;
        }
        if !self.nucleus && !self.chat.messages.is_empty() {
            self.pending = None;
            return;
        }
        if self.pending.is_some()
            && self.nucleus
            && (self.asks_trust() || self.asked(&self.terminal.screen_lines()).is_some())
        {
            return;
        }
        if let Some(text) = self.pending.take() {
            self.type_message(&text, cx);
        }
    }
}

fn prompt_argument(spec: &Spec) -> bool {
    !cfg!(windows) && spec.profile.as_ref().and_then(AgentProfile::kind).is_some()
}

fn nucli_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

pub fn nucli_path() -> Option<String> {
    std::env::current_exe().ok().map(|path| path.to_string_lossy().into_owned())
}

fn with_nucli(path: &std::ffi::OsStr) -> String {
    let dirs = nucli_dir().into_iter().chain(std::env::split_paths(path));
    std::env::join_paths(dirs).unwrap_or_else(|_| path.to_os_string()).to_string_lossy().into_owned()
}

fn effort_now(started: &str, info: Option<&crate::agent_info::AgentInfo>) -> String {
    let shown = info.and_then(|info| info.effort.as_ref().filter(|level| info.efforts.contains(level)));
    shown.map_or(started, String::as_str).to_string()
}

pub fn command(spec: &Spec, visuals: bool, more: &[String]) -> (String, Vec<String>, Vec<(String, String)>) {
    let extra: Vec<String> = match (&spec.profile, &spec.conversation) {
        (Some(profile), Some(id)) => match profile.kind() {
            Some(kind) if spec.resume => kind.resume_arguments(id),
            Some(kind) => kind.new_arguments(id),
            None => Vec::new(),
        },
        _ => Vec::new(),
    };
    let kind = spec.profile.as_ref().and_then(AgentProfile::kind);
    let model = kind
        .and_then(|kind| kind.model_flag())
        .zip(spec.model.clone())
        .map(|(flag, model)| vec![flag.to_string(), model])
        .unwrap_or_default();
    let effort = kind
        .and_then(|kind| kind.agent().start_effort.as_ref())
        .zip(spec.effort.as_ref())
        .map(|(start, level)| (start.arguments)(level))
        .unwrap_or_default();
    let prompt = spec.prompt.clone().filter(|_| prompt_argument(spec)).map(|prompt| {
        let flag = kind.and_then(|kind| kind.agent().prompt_flag);
        flag.or_else(|| prompt.starts_with('-').then_some("--")).map(String::from).into_iter().chain([prompt])
    });
    let mut visualization = Vec::new();
    if visuals
        && !spec.nucleus
        && spec.kind == Kind::Agent
        && let (Some(profile), Ok(executable)) = (&spec.profile, std::env::current_exe())
    {
        let cache = crate::paths::cache_dir();
        visualization = crate::nucleus::visualization::arguments(profile, &spec.cwd, &executable, cache);
    }
    let log = spec.profile.as_ref().map(crate::antigravity::log_arguments).unwrap_or_default();
    let nucleus = spec.nucleus.then_some(spec.cwd.as_path());
    let own =
        |profile: &AgentProfile| [crate::pi::arguments(profile), crate::claude::arguments(profile, nucleus)].concat();
    let mut extra: Vec<String> = kind
        .filter(|_| spec.nucleus || spec.idea_fork)
        .map(|kind| {
            let skills = spec
                .nucleus
                .then_some(&spec.cwd)
                .and_then(|cwd| crate::nucleus::skills::directory(cwd, kind))
                .filter(|path| path.is_dir());
            kind.nucleus_arguments(nucli_path().as_deref(), &spec.cwd, skills.as_deref())
        })
        .unwrap_or_default()
        .into_iter()
        .chain(visualization)
        .chain(log)
        .chain(spec.profile.as_ref().filter(|_| spec.kind == Kind::Agent).map(own).unwrap_or_default())
        .chain(model)
        .chain(effort)
        .chain(extra)
        .chain(more.iter().cloned())
        .chain(prompt.into_iter().flatten())
        .collect();
    if spec.cut.is_some() && kind == Some(AgentKind::Codex) && extra.iter().any(|argument| argument == "-c") {
        extra.splice(0..0, ["-c".to_string(), "check_for_update_on_startup=false".to_string()]);
    }
    let own_model = spec.model.is_none();
    let cache = spec.profile.as_ref().zip(spec.cache).and_then(|(profile, choice)| profile.cache_variable(choice));
    let mut profile = spec.profile.clone();
    if let Some(profile) = profile.as_mut().filter(|_| spec.effort.is_some()) {
        profile.effort.clear();
        if kind == Some(AgentKind::Claude) {
            profile.env.insert(crate::claude::EFFORT_VARIABLE.into(), String::new());
        }
    }
    match (&profile, spec.kind) {
        (Some(profile), Kind::Agent) => {
            if cfg!(windows) {
                let env = cache
                    .into_iter()
                    .chain(profile.environment())
                    .map(|(key, value)| (key, crate::paths::expand(&value).to_string_lossy().into_owned()))
                    .collect();
                let args =
                    std::iter::once("/C".to_string()).chain(profile.windows_command(own_model, &extra)).collect();
                ("cmd.exe".into(), args, env)
            } else {
                let path = nucli_dir()
                    .map(|dir| format!("PATH={}:\"$PATH\" ", agents::quote(&dir.to_string_lossy())))
                    .unwrap_or_default();
                let (command, mut env) = profile.shell_command(own_model, &extra);
                env.extend(cache);
                let command = format!("{path}{command}");
                (agents::login_shell(), vec!["-l".into(), "-i".into(), "-c".into(), command], env)
            }
        }
        _ => {
            let shell = spec.shell.clone().unwrap_or_else(default_shell);
            let args = if cfg!(windows) { Vec::new() } else { vec!["-l".into()] };
            (shell, args, Vec::new())
        }
    }
}

fn variables(env: &std::collections::BTreeMap<String, String>) -> impl Iterator<Item = (String, String)> {
    env.iter()
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, value)| (name.clone(), crate::paths::expand(value).to_string_lossy().into_owned()))
}

pub fn default_shell() -> String {
    if cfg!(windows) {
        agents::find_in_path("pwsh.exe")
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()))
    } else {
        agents::login_shell()
    }
}

fn blocked(key: &str) -> bool {
    key == "CLAUDECODE"
        || key.starts_with("CLAUDE_")
        || key.starts_with("CODEX_")
        || key == "PI_CODING_AGENT_DIR"
        || key.starts_with("TERM_PROGRAM")
        || key == "TERM_SESSION_ID"
        || key.starts_with("NUCLI_")
}

pub fn setup_launch(
    command: &str,
    env: &std::collections::BTreeMap<String, String>,
    project: &Path,
    folder: &Path,
) -> Launch {
    let (program, args) = if cfg!(windows) {
        ("cmd.exe".to_string(), vec!["/C".to_string(), command.to_string()])
    } else {
        (agents::login_shell(), vec!["-l".into(), "-i".into(), "-c".into(), command.to_string()])
    };
    let project = ("NUCLI_PROJECT".to_string(), project.to_string_lossy().into_owned());
    environment(program, args, variables(env).chain([project]).collect(), folder.to_path_buf())
}

pub fn environment(program: String, args: Vec<String>, extra: Vec<(String, String)>, cwd: PathBuf) -> Launch {
    let mut env: Vec<(String, String)> = Vec::new();
    let clear_env = cfg!(target_os = "macos");
    if clear_env {
        for key in ["HOME", "USER", "LOGNAME", "TMPDIR", "SSH_AUTH_SOCK", "__CF_USER_TEXT_ENCODING"] {
            if let Ok(value) = std::env::var(key) {
                env.push((key.into(), value));
            }
        }
        if std::env::var("HOME").is_err() {
            env.push(("HOME".into(), crate::paths::home().to_string_lossy().into_owned()));
        }
        env.push(("LANG".into(), std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into())));
    }
    let path =
        if clear_env { "/usr/bin:/bin:/usr/sbin:/sbin".into() } else { std::env::var_os("PATH").unwrap_or_default() };
    env.push(("PATH".into(), with_nucli(&path)));
    let remove_env = std::env::vars().map(|(key, _)| key).filter(|key| blocked(key)).collect();
    if !cfg!(windows) {
        env.push(("SHELL".into(), agents::login_shell()));
    }
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env.push(("TERM_PROGRAM".into(), "Nucli".into()));
    env.push(("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()));
    env.push(("CLICOLOR".into(), "1".into()));
    env.push(("FORCE_HYPERLINK".into(), "1".into()));
    env.extend(extra);
    Launch { program, args, env, clear_env, remove_env, cwd }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_the_prompt_after_an_option() {
        let profile =
            AgentProfile { id: "c".into(), name: "c".into(), executable: "claude".into(), ..Default::default() };
        let spec = Spec {
            workspace: String::new(),
            project: None,
            shell_name: None,
            id: None,
            kind: Kind::Agent,
            profile: Some(profile),
            shell: None,
            conversation: Some("id".into()),
            resume: false,
            cwd: PathBuf::from("/"),
            restored: None,
            prompt: Some("go".into()),
            nucleus: true,
            idea_fork: false,
            cache: None,
            model: Some("opus".into()),
            effort: None,
            cut: None,
        };
        let (_, args, _) = command(&spec, true, &[]);
        let line = args.last().unwrap();
        if cfg!(windows) {
            assert!(
                args[..3] == ["/C", "claude", "--allowedTools"]
                    && args[3].starts_with("Bash(nucli:*),Bash(")
                    && args[4..7] == ["--disallowedTools", "ListAgents", "--settings"]
                    && args[8..] == ["--model", "opus", "--session-id", "id"],
                "{args:?}"
            );
        } else {
            assert!(
                line.contains("exec 'claude' '--allowedTools' 'Bash(nucli:*),Bash(/")
                    && line.contains(":*)' '--disallowedTools' 'ListAgents' '--settings' '/")
                    && line.ends_with("claude-settings.json' '--model' 'opus' '--session-id' 'id' 'go'"),
                "{line}"
            );
        }
    }

    #[test]
    fn the_effort_of_a_task_replaces_the_one_of_the_profile() {
        let started = |executable: &str, arguments: &str, effort: Option<&str>, resume: bool| {
            let spec = Spec {
                workspace: String::new(),
                project: None,
                shell_name: None,
                id: None,
                kind: Kind::Agent,
                profile: Some(AgentProfile {
                    executable: executable.into(),
                    arguments: arguments.into(),
                    effort: "low".into(),
                    ..Default::default()
                }),
                shell: None,
                conversation: Some("id".into()),
                resume,
                cwd: PathBuf::from("/"),
                restored: None,
                prompt: None,
                nucleus: false,
                idea_fork: false,
                cache: None,
                model: None,
                effort: effort.map(String::from),
                cut: None,
            };
            command(&spec, false, &[]).1.join(" ").replace('\'', "")
        };
        for resume in [false, true] {
            let line = started("claude", "", Some("high"), resume);
            assert!(line.contains("--effort high") && !line.contains("--effort low"), "{line}");
            let line = started("codex", "", Some("high"), resume);
            assert!(line.contains("-c model_reasoning_effort=high") && !line.contains("effort=low"), "{line}");
        }
        assert!(started("pi", "", Some("high"), false).contains("--thinking high"));
        assert!(started("claude", "", None, false).contains("--effort low"));
        let cleared = |line: &str| line.contains(crate::claude::EFFORT_VARIABLE);
        assert_eq!(cleared(&started("claude", "", Some("high"), false)), !cfg!(windows));
        assert!(!cleared(&started("claude", "", None, false)) && !cleared(&started("codex", "", Some("high"), false)));
        let line = started("claude", "--effort max", Some("high"), false);
        assert!(line.find("--effort max") < line.find("--effort high"), "{line}");
        assert!(!started("goose", "", Some("high"), false).contains("high"));
    }

    #[test]
    fn a_restored_tab_keeps_the_effort_chosen_last() {
        let info = |effort: Option<&str>| crate::agent_info::AgentInfo {
            effort: effort.map(String::from),
            efforts: vec!["low".into(), "high".into()],
            ..Default::default()
        };
        assert_eq!(effort_now("low", None), "low");
        assert_eq!(effort_now("low", Some(&info(None))), "low");
        assert_eq!(effort_now("low", Some(&info(Some("high")))), "high");
        assert_eq!(effort_now("low", Some(&info(Some("odd")))), "low");
    }

    #[test]
    fn a_short_cache_is_passed_unless_the_user_chose_one() {
        let root = std::env::temp_dir().join(format!("nucli-cache-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut profile = AgentProfile {
            executable: "claude".into(),
            config_dir: root.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let passed = |profile: &AgentProfile, started: bool| {
            let spec = Spec {
                workspace: String::new(),
                project: None,
                shell_name: None,
                id: None,
                kind: Kind::Agent,
                profile: Some(profile.clone()),
                shell: None,
                conversation: None,
                resume: false,
                cwd: root.clone(),
                restored: None,
                prompt: None,
                nucleus: false,
                idea_fork: false,
                cache: started.then_some(CacheTime::ShortKept),
                model: None,
                effort: None,
                cut: None,
            };
            let (_, _, env) = command(&spec, false, &[]);
            env.contains(&("CLAUDE_CODE_PROMPT_CACHE_TTL".into(), "5m".into()))
        };
        assert!(passed(&profile, true) && !passed(&profile, false));
        std::fs::write(root.join("settings.json"), r#"{"promptCacheTtl": "1h"}"#).unwrap();
        assert!(!passed(&profile, true));
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        assert!(passed(&profile, true));
        profile.env.insert("ENABLE_PROMPT_CACHING_1H".into(), "1".into());
        assert!(!passed(&profile, true));
        profile.env.clear();
        profile.executable = "codex".into();
        assert!(!passed(&profile, true));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn visualization_discovery_is_part_of_agent_start_and_resume() {
        let root = std::env::temp_dir().join(format!("nucli-launch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut spec = Spec {
            workspace: String::new(),
            project: None,
            shell_name: None,
            id: None,
            kind: Kind::Agent,
            profile: None,
            shell: None,
            conversation: Some("conversation-id".into()),
            resume: false,
            cwd: root.clone(),
            restored: None,
            prompt: Some("caller prompt".into()),
            nucleus: false,
            idea_fork: false,
            cache: None,
            model: Some("model-name".into()),
            effort: None,
            cut: None,
        };
        let marker = "nucli_chat_visualization";
        for (agent, flag) in [
            ("claude", "--append-system-prompt"),
            ("pi", "--append-system-prompt"),
            ("codex", marker),
            ("agy", "--add-dir"),
        ] {
            spec.profile = Some(AgentProfile {
                executable: agent.into(),
                config_dir: root.to_string_lossy().into_owned(),
                ..Default::default()
            });
            for resume in [false, true] {
                spec.resume = resume;
                let (_, args, _) = command(&spec, true, &[]);
                let line = args.join(" ");
                assert!(line.contains(flag), "{agent}: {line}");
                assert!(line.contains("model-name"));
                if resume {
                    assert!(line.contains("conversation-id"), "{agent}: {line}");
                }
                if !cfg!(windows) {
                    assert!(line.ends_with("'caller prompt'"), "{agent}: {line}");
                    assert_eq!(line.contains("'--prompt-interactive' 'caller prompt'"), agent == "agy", "{line}");
                }
                let (_, args, _) = command(&spec, false, &[]);
                assert!(!args.join(" ").contains(flag));
            }
        }
        spec.profile = Some(AgentProfile { executable: "codex".into(), ..Default::default() });
        let asks = |spec: &Spec, visuals| {
            !command(spec, visuals, &[]).1.join(" ").contains("check_for_update_on_startup=false")
        };
        assert!(asks(&spec, true));
        spec.cut = Some(1);
        assert!(!asks(&spec, true) && asks(&spec, false));
        spec.cut = None;
        spec.profile = Some(AgentProfile { executable: "gemini".into(), ..Default::default() });
        for resume in [false, true] {
            spec.resume = resume;
            let (_, args, env) = command(&spec, true, &[]);
            let (_, off_args, off_env) = command(&spec, false, &[]);
            assert!(args.join(" ").contains("--include-directories"));
            assert!(args.join(" ").contains("model-name"));
            assert!(!off_args.join(" ").contains("--include-directories"));
            assert_eq!(env, off_env);
        }
        spec.profile = Some(AgentProfile { executable: "opencode".into(), ..Default::default() });
        assert_eq!(command(&spec, true, &[]), command(&spec, false, &[]));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_agents_after_their_task() {
        assert_eq!(
            pick_title(Some("Claude Code"), Some("\nfix the login\nmore"), None).as_deref(),
            Some("fix the login")
        );
        assert_eq!(pick_title(Some("Fix login bug"), Some("fix the login"), None).as_deref(), Some("Fix login bug"));
        assert_eq!(pick_title(Some("work"), Some("task"), Some("Work")).as_deref(), Some("task"));
        assert_eq!(pick_title(Some("Claude Code"), None, None).as_deref(), Some("Claude Code"));
        assert_eq!(pick_title(None, None, None), None);
        assert_eq!(pick_title(None, Some(&"x".repeat(70)), None).map(|title| title.chars().count()), Some(61));
    }

    #[test]
    fn a_windows_program_path_is_no_title() {
        assert_eq!(own_title("C:\\WINDOWS\\system32\\cmd.exe"), None);
        assert_eq!(own_title("C:\\Windows\\System32\\CMD.EXE - ping  sample.test"), Some("ping  sample.test"));
        for title in ["C:\\beds\\plan.md", "C:\\beds\\rake.exe.txt", "npm run rake.exe", "Plan the beds"] {
            assert_eq!(own_title(title), Some(title));
        }
        assert_eq!(own_title("  "), None);
    }

    #[test]
    fn strips_status_from_agent_titles() {
        assert_eq!(agent_title("✳ hey there"), "hey there");
        assert_eq!(agent_title("⠂ working * hard "), "working * hard");
        assert_eq!(agent_title("◐ thinking"), "thinking");
        assert_eq!(agent_title("✳"), "");
        assert_eq!(agent_title("plain"), "plain");
        assert_eq!(agent_title("[ ! ] Action Required | app"), "app");
        assert_eq!(agent_title("[ . ] Action Required | app"), "app");
    }

    #[test]
    fn recent_output_is_never_idle() {
        use std::time::Duration;
        let fresh = Some(Duration::from_secs(2));
        let stale = Some(Duration::from_secs(60));
        assert!(is_working(true, Activity::Idle, fresh));
        assert!(!is_working(true, Activity::Idle, stale));
        assert!(is_working(true, Activity::Working, stale));
        assert!(!is_working(true, Activity::Idle, None));
        assert!(!is_working(false, Activity::Working, fresh));
        assert!(!is_working(true, Activity::Waiting, fresh));
    }
}
