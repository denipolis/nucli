use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global, Task, WindowHandle};
use nucli_core::notice::Event;

use crate::agents::{AgentProfile, CacheTime, ShellProfile};
use crate::history::Conversation;
use crate::paths;
use crate::persist::{
    FileGroup, Layout, ProjectFile, RemoteFile, SavedTab, Selected, StateFile, Ui, WindowState, WorkspaceFile,
};
use crate::session::{self, Activity, Kind, Session, SessionEvent, Spec};
use crate::settings;
use crate::splits::{self, Direction, Zone};
use crate::theme::ItemColor;
use crate::uplink::protocol::RemoteTab;
use crate::window::WorkspaceView;

pub struct StoreHandle(pub Entity<Store>);

impl Global for StoreHandle {}

pub fn store(cx: &App) -> Entity<Store> {
    cx.global::<StoreHandle>().0.clone()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Recent {
    Tab(String),
    File(PathBuf, String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FilePlace {
    Before(String),
    Zone(Zone),
}

fn file_group(files: Vec<String>, active: Option<String>) -> FileGroup {
    FileGroup { id: uuid::Uuid::new_v4().to_string(), files, active }
}

#[derive(Clone, Debug, Default)]
pub struct Project {
    pub path: PathBuf,
    pub name: Option<String>,
    pub color: Option<ItemColor>,
    pub collapsed: bool,
    pub tabs: Vec<String>,
    pub terminals: Vec<String>,
    pub active_tab: Option<String>,
    pub active_terminal: Option<String>,
    pub terminal_shown: bool,
    pub groups: Vec<FileGroup>,
    pub file_layout: Option<Layout>,
    pub focused_group: Option<String>,
    pub file_shown: bool,
    pub recent_files: Vec<String>,
    pub last_launcher: Option<String>,
    pub last_agent: Option<String>,
    pub last_shell: Option<String>,
    pub saved: Vec<SavedTab>,
    pub saved_terminals: Vec<SavedTab>,
    pub expanded: BTreeSet<String>,
    pub languages: BTreeMap<String, String>,
    pub uplink: Option<bool>,
    pub notifications: Option<bool>,
    pub offline: bool,
    pub shut: bool,
    pub closed: bool,
    pub computer: Option<String>,
}

fn rename_in<'a>(names: impl IntoIterator<Item = &'a mut Option<String>>, from: &str, to: &str) {
    names.into_iter().filter(|name| name.as_deref() == Some(from)).for_each(|name| *name = Some(to.into()));
}

impl Project {
    fn rename_shell(&mut self, from: &str, to: &str) {
        let saved = self.saved.iter_mut().chain(&mut self.saved_terminals).map(|tab| &mut tab.shell_name);
        rename_in(saved.chain([&mut self.last_launcher]), from, to);
    }

    pub fn new(path: PathBuf) -> Project {
        Project { path, ..Default::default() }
    }

    pub fn away(&self) -> Option<crate::uplink::wire::Key> {
        crate::uplink::place::split(&self.path).map(|(key, _)| key)
    }

    pub fn is_scratch(&self) -> bool {
        self.path.as_os_str().is_empty()
    }

    pub fn selected_terminal(&self) -> Option<&String> {
        self.active_terminal.as_ref().or_else(|| self.terminals.first())
    }

    pub fn cwd(&self) -> PathBuf {
        if self.is_scratch() { paths::home() } else { self.path.clone() }
    }

    pub fn display_name(&self) -> String {
        if self.is_scratch() {
            return paths::display(&paths::home());
        }
        self.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| {
            if crate::uplink::place::is_away(&self.path) {
                return crate::uplink::place::name(&self.path);
            }
            self.path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| paths::display(&self.path))
        })
    }

    pub fn focused_index(&self) -> Option<usize> {
        self.focused_group
            .as_ref()
            .and_then(|id| self.groups.iter().position(|group| group.id == *id))
            .or((!self.groups.is_empty()).then_some(0))
    }

    pub fn active_file(&self) -> Option<&String> {
        self.groups.get(self.focused_index()?)?.active.as_ref()
    }

    pub fn group_of(&self, file: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.files.iter().any(|open| open == file))
    }

    pub fn group_order(&self) -> Vec<String> {
        match &self.file_layout {
            Some(layout) => splits::tabs(layout),
            None => self.groups.iter().map(|group| group.id.clone()).collect(),
        }
    }

    fn change_layout(&mut self, change: impl FnOnce(&mut Vec<Layout>)) {
        let mut layouts: Vec<Layout> = self.file_layout.take().into_iter().collect();
        change(&mut layouts);
        self.file_layout = layouts.pop();
    }

    pub fn show_file(&mut self, file: &str) {
        let index = match self.group_of(file) {
            Some(index) => index,
            None => {
                if self.groups.is_empty() {
                    self.groups.push(file_group(Vec::new(), None));
                }
                let index = self.focused_index().unwrap_or(0);
                let group = &mut self.groups[index];
                let at = group
                    .active
                    .as_ref()
                    .and_then(|active| group.files.iter().position(|open| open == active))
                    .map_or(group.files.len(), |index| index + 1);
                group.files.insert(at, file.to_string());
                index
            }
        };
        self.groups[index].active = Some(file.to_string());
        self.focused_group = Some(self.groups[index].id.clone());
    }

    fn remove_group(&mut self, index: usize) {
        let order = self.group_order();
        let id = self.groups.remove(index).id;
        self.change_layout(|layouts| splits::remove(layouts, &id));
        if self.focused_group.as_deref() == Some(id.as_str()) {
            let position = order.iter().position(|group| *group == id).unwrap_or(0);
            let next = order[..position].last().or(order.get(position + 1)).cloned();
            self.focused_group = next.or_else(|| self.groups.first().map(|group| group.id.clone()));
        }
    }

    pub fn rename_file(&mut self, from: &str, to: &str) {
        for group in &mut self.groups {
            for file in group.files.iter_mut().chain(group.active.as_mut()) {
                if file == from {
                    *file = to.to_string();
                }
            }
        }
        for file in &mut self.recent_files {
            if file == from {
                *file = to.to_string();
            }
        }
        if let Some(language) = self.languages.remove(from) {
            self.languages.insert(to.to_string(), language);
        }
    }

    pub fn close_file(&mut self, file: &str) {
        let Some(index) = self.group_of(file) else { return };
        let group = &mut self.groups[index];
        let Some(position) = group.files.iter().position(|open| open == file) else { return };
        group.files.remove(position);
        if group.active.as_deref() == Some(file) {
            group.active = group.files.get(position).or_else(|| group.files.get(position.wrapping_sub(1))).cloned();
        }
        if group.files.is_empty() {
            self.remove_group(index);
        }
    }

    pub fn place_file(&mut self, file: &str, target: &str, place: FilePlace) {
        let Some(source) = self.group_of(file) else { return };
        let alone = self.groups[source].files.len() == 1;
        let same = self.groups[source].id == target;
        let unchanged = match &place {
            FilePlace::Before(before) => before == file,
            FilePlace::Zone(Zone::Center) => same,
            FilePlace::Zone(Zone::Edge(_)) => same && alone,
            FilePlace::Zone(Zone::Outer(_)) => alone && self.groups.len() == 1,
        };
        if unchanged || !self.groups.iter().any(|group| group.id == target) {
            return;
        }
        self.close_file(file);
        let file = file.to_string();
        let direction = match place {
            FilePlace::Zone(Zone::Edge(direction)) => Some((direction, false)),
            FilePlace::Zone(Zone::Outer(direction)) => Some((direction, true)),
            _ => None,
        };
        let Some((direction, outer)) = direction else {
            let Some(group) = self.groups.iter_mut().find(|group| group.id == target) else { return };
            let position = match place {
                FilePlace::Before(before) => group.files.iter().position(|open| *open == before),
                FilePlace::Zone(_) => None,
            };
            group.files.insert(position.unwrap_or(group.files.len()), file.clone());
            group.active = Some(file);
            self.focused_group = Some(target.to_string());
            return;
        };
        let anchor =
            self.groups.iter().find(|group| group.id == target).or(self.groups.first()).map(|group| group.id.clone());
        let group = file_group(vec![file.clone()], Some(file));
        let id = group.id.clone();
        self.groups.push(group);
        if let Some(anchor) = anchor {
            self.change_layout(|layouts| {
                if outer {
                    splits::wrap(layouts, &anchor, &id, direction);
                } else {
                    splits::arrange(layouts, &anchor, &id, Zone::Edge(direction));
                }
            });
        }
        self.focused_group = Some(id);
    }

    pub fn split_active(&mut self, direction: Direction) {
        let Some(index) = self.focused_index() else { return };
        let target = self.groups[index].id.clone();
        if let Some(file) = self.groups[index].active.clone() {
            self.place_file(&file, &target, FilePlace::Zone(Zone::Edge(direction)));
        }
    }

    pub fn merge_group(&mut self) {
        let Some(index) = self.focused_index().filter(|_| self.groups.len() > 1) else { return };
        let files = std::mem::take(&mut self.groups[index].files);
        let active = self.groups[index].active.take();
        self.remove_group(index);
        let Some(target) = self.focused_index() else { return };
        self.groups[target].files.extend(files);
        if active.is_some() {
            self.groups[target].active = active;
        }
    }

    pub fn focus_group(&mut self, direction: Direction) {
        let (Some(layout), Some(current)) = (&self.file_layout, &self.focused_group) else { return };
        if let Some(next) = splits::neighbor(layout, current, direction) {
            self.focused_group = Some(next);
        }
    }

    fn repair_files(&mut self) {
        self.groups.retain(|group| !group.files.is_empty());
        let mut ids: Vec<String> = self.groups.iter().map(|group| group.id.clone()).collect();
        let mut order = self.file_layout.as_ref().map(splits::tabs).unwrap_or_else(|| ids.clone());
        ids.sort();
        order.sort();
        if ids != order || (self.file_layout.is_none() && self.groups.len() > 1) {
            let files: Vec<String> = self.groups.iter().flat_map(|group| group.files.clone()).collect();
            let active = self.active_file().cloned().or_else(|| files.first().cloned());
            self.groups = if files.is_empty() { Vec::new() } else { vec![file_group(files, active)] };
            self.file_layout = None;
        }
        self.focused_group = self.focused_index().map(|index| self.groups[index].id.clone());
    }

    fn from_file(mut file: ProjectFile) -> Project {
        if crate::uplink::place::is_away(&file.path) {
            (file.tabs, file.terminals) = Default::default();
        }
        let mut project = Project {
            path: file.path,
            name: file.name,
            color: file.color,
            collapsed: file.collapsed,
            active_tab: file.active_tab,
            terminal_shown: file.terminal_shown,
            groups: if file.file_groups.is_empty() && !file.open_files.is_empty() {
                vec![file_group(file.open_files, file.active_file)]
            } else {
                file.file_groups
            },
            file_layout: file.file_layout,
            focused_group: file.focused_group,
            file_shown: file.file_shown,
            languages: file.languages,
            recent_files: file.recent_files,
            last_launcher: file.last_launcher,
            last_agent: file.last_agent,
            last_shell: file.last_shell,
            saved: file.tabs,
            saved_terminals: file.terminals,
            uplink: file.uplink,
            notifications: file.notifications,
            ..Default::default()
        };
        project.offline = project.away().is_some();
        project.repair_files();
        project
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub key: String,
    pub device: String,
    pub workspace: String,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub host: Option<Host>,
    pub closed: bool,
    pub projects: Vec<Project>,
    pub scratch: Project,
    pub window: WindowState,
    pub selected: Option<Selected>,
    pub mru: Vec<Recent>,
    pub layouts: Vec<Layout>,
    pub notifications: Option<bool>,
    pub uplink: Option<bool>,
    pub nucleus: crate::nucleus::Nucleus,
}

impl Workspace {
    pub fn new(name: &str) -> Workspace {
        Workspace {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            host: None,
            closed: false,
            projects: Vec::new(),
            scratch: Project::default(),
            window: WindowState::default(),
            selected: None,
            mru: Vec::new(),
            layouts: Vec::new(),
            notifications: None,
            uplink: None,
            nucleus: Default::default(),
        }
    }

    pub fn title(&self) -> String {
        match &self.host {
            Some(host) => format!("{} › {}", host.device, self.name),
            None => self.name.clone(),
        }
    }

    pub fn all_projects(&self) -> impl Iterator<Item = &Project> {
        self.projects.iter().chain(std::iter::once(&self.scratch))
    }

    pub fn project(&self, path: &Path) -> Option<&Project> {
        self.all_projects().find(|project| project.path == path)
    }

    pub fn project_mut(&mut self, path: &Path) -> Option<&mut Project> {
        if path.as_os_str().is_empty() {
            return Some(&mut self.scratch);
        }
        self.projects.iter_mut().find(|project| project.path == path)
    }

    pub fn stamp_ideas(&mut self) {
        for idea in &mut self.nucleus.ideas {
            let Some(tab) = &idea.tab else { continue };
            let held = |project: &&Project| project.tabs.contains(tab) || project.terminals.contains(tab);
            if let Some(project) = self.projects.iter().find(held)
                && idea.project.as_ref() != Some(&project.path)
            {
                idea.project = Some(project.path.clone());
            }
        }
    }

    pub fn project_of(&self, tab: &str) -> Option<&Project> {
        self.all_projects().find(|project| project.tabs.iter().chain(&project.terminals).any(|id| id == tab))
    }

    pub fn project_of_mut(&mut self, tab: &str) -> Option<&mut Project> {
        if self.scratch.tabs.iter().chain(&self.scratch.terminals).any(|id| id == tab) {
            return Some(&mut self.scratch);
        }
        self.projects.iter_mut().find(|project| project.tabs.iter().chain(&project.terminals).any(|id| id == tab))
    }

    fn beside(&self, tab: &str, lives: impl Fn(&String) -> bool) -> Option<Selected> {
        let project = self.project_of(tab)?;
        let index = project.tabs.iter().position(|id| id == tab).unwrap_or(0);
        let (before, after) = project.tabs.split_at(index);
        let next = after.iter().chain(before.iter().rev()).find(|id| *id != tab && lives(id));
        match next {
            Some(next) => Some(Selected::Tab(next.clone())),
            None => (!project.is_scratch()).then(|| Selected::Project(project.path.clone())),
        }
    }

    pub fn ordered_tabs(&self) -> Vec<String> {
        self.all_projects().flat_map(|project| project.tabs.iter().cloned()).collect()
    }

    pub fn current_project(&self) -> Option<&Project> {
        match &self.selected {
            Some(Selected::Project(path)) => self.project(path),
            Some(Selected::Tab(id)) => self.project_of(id),
            None => None,
        }
    }

    pub fn selected_tab(&self) -> Option<&str> {
        match &self.selected {
            Some(Selected::Tab(id)) => Some(id),
            _ => None,
        }
    }

    pub fn file_shown(&self) -> bool {
        matches!(self.selected, Some(Selected::Project(_)))
            && self.current_project().is_some_and(|project| project.file_shown && project.active_file().is_some())
    }

    pub fn shown(&self) -> Option<Recent> {
        if self.file_shown() {
            let project = self.current_project()?;
            return Some(Recent::File(project.path.clone(), project.active_file()?.clone()));
        }
        self.selected_tab().map(|id| Recent::Tab(id.to_string()))
    }

    fn touch_mru(&mut self) {
        let Some(shown) = self.shown() else { return };
        if self.mru.first() != Some(&shown) {
            self.mru.retain(|entry| *entry != shown);
            self.mru.insert(0, shown);
        }
    }

    pub fn forget_tab(&mut self, id: &str) {
        self.mru.retain(|entry| !matches!(entry, Recent::Tab(tab) if tab == id));
    }

    pub fn visible_tabs(&self) -> Vec<String> {
        if self.nucleus.shown {
            return self.nucleus.shown_tab().into_iter().chain(self.nucleus_terminal()).cloned().collect();
        }
        let mut tabs: Vec<String> = match self.selected_tab() {
            Some(id) => match crate::splits::group(&self.layouts, id) {
                Some(index) => crate::splits::tabs(&self.layouts[index]),
                None => vec![id.to_string()],
            },
            None => Vec::new(),
        };
        let project = if self.selected.is_some() { self.current_project() } else { Some(&self.scratch) };
        if let Some(terminal) =
            project.filter(|project| project.terminal_shown).and_then(|project| project.active_terminal.as_ref())
        {
            tabs.push(terminal.clone());
        }
        tabs
    }

    pub fn nucleus_terminal_project(&self) -> &Project {
        let opened = self.nucleus.terminal_project.as_deref().and_then(|path| self.project(path));
        opened
            .filter(|project| !project.terminals.is_empty())
            .or_else(|| self.current_project())
            .unwrap_or(&self.scratch)
    }

    pub fn nucleus_terminal(&self) -> Option<&String> {
        (!self.nucleus.terminal_collapsed).then(|| self.nucleus_terminal_project().selected_terminal()).flatten()
    }

    pub fn normalize_groups(&mut self) {
        let groups: Vec<Vec<String>> = self.layouts.iter().map(crate::splits::tabs).collect();
        for project in self.projects.iter_mut().chain(std::iter::once(&mut self.scratch)) {
            for members in &groups {
                let Some(first) = project.tabs.iter().position(|tab| members.contains(tab)) else { continue };
                let ordered: Vec<String> = members.iter().filter(|tab| project.tabs.contains(tab)).cloned().collect();
                if project.tabs.get(first..first + ordered.len()) == Some(ordered.as_slice()) {
                    continue;
                }
                project.tabs.retain(|tab| !members.contains(tab));
                project.tabs.splice(first..first, ordered);
            }
        }
    }

    fn holds(&self, id: &str) -> bool {
        self.project_of(id).is_some() || self.nucleus.tab.as_deref() == Some(id)
    }

    pub fn shows(&self, id: &str) -> bool {
        self.visible_tabs().iter().any(|tab| tab == id) && (self.nucleus.shown || !self.file_shown())
    }

    pub(crate) fn from_file(file: WorkspaceFile) -> Workspace {
        let migrate = file.nucleus.version < crate::ideas::VERSION;
        let mut workspace = Workspace {
            id: file.id,
            name: file.name,
            host: None,
            closed: file.closed,
            projects: file.projects.into_iter().map(Project::from_file).collect(),
            scratch: Project::from_file(ProjectFile { path: PathBuf::new(), ..file.scratch }),
            window: file.window,
            selected: file.selected,
            mru: Vec::new(),
            layouts: file.layouts,
            notifications: file.notifications,
            uplink: file.uplink,
            nucleus: crate::nucleus::Nucleus::from_file(file.nucleus),
        };
        if migrate {
            let tabs: Vec<String> = workspace.all_projects().flat_map(|project| project.tabs.clone()).collect();
            let nucleus = &mut workspace.nucleus;
            crate::ideas::migrate(&mut nucleus.notes, &mut nucleus.ideas, &tabs);
        }
        let nucleus = &mut workspace.nucleus;
        crate::ideas::sync_notes(&mut nucleus.notes, &mut nucleus.ideas);
        workspace
    }
}

#[derive(Clone)]
pub enum Launcher {
    Agent(AgentProfile),
    Task {
        profile: AgentProfile,
        prompt: Option<String>,
        id: Option<String>,
        cwd: Option<PathBuf>,
        model: Option<String>,
        effort: Option<String>,
        cache: Option<CacheTime>,
    },
    Shell(ShellProfile),
    Resume(Conversation),
    Terminal,
}

pub struct Store {
    pub workspaces: Vec<Workspace>,
    pub remotes: Vec<Workspace>,
    pub sessions: HashMap<String, Entity<Session>>,
    pub windows: HashMap<String, WindowHandle<WorkspaceView>>,
    pub unrestored: std::collections::HashSet<String>,
    pub titles: HashMap<String, String>,
    pub last_launcher: Option<String>,
    pub last_agent: Option<String>,
    pub last_shell: Option<String>,
    pub last_folder: Option<PathBuf>,
    pub last_workspace: Option<String>,
    pub ui: Ui,
    pub open_with: BTreeMap<String, Vec<String>>,
    pub skip_close_confirm_until: u64,
    pub picks: crate::picks::Picks,
    pub files: HashMap<(String, PathBuf), std::rc::Rc<Vec<String>>>,
    pub conversations: HashMap<PathBuf, Vec<Conversation>>,
    pub history: Option<Vec<Conversation>>,
    conversations_loading: std::collections::HashSet<PathBuf>,
    pub tick: usize,
    pub progress: Vec<Progress>,
    pub starting_agents: HashMap<String, usize>,
    next_progress: u64,
    pub diffstats: HashMap<PathBuf, crate::git::DiffStat>,
    pub branches: HashMap<PathBuf, String>,
    pub changed: HashMap<PathBuf, std::collections::HashSet<PathBuf>>,
    pub revisions: HashMap<PathBuf, u64>,
    pub git_revisions: HashMap<PathBuf, u64>,
    pub commit_revisions: HashMap<PathBuf, u64>,
    pub reviews: Vec<crate::review::Review>,
    pub next_review: u64,
    pub watchers: crate::watcher::Watchers,
    pub notices: crate::notices::Notices,
    pub subagent_closed: std::collections::HashSet<String>,
    pub posts: Vec<crate::posts::Waiting>,
    pub led: Vec<crate::posts::Led>,
    pub marks: BTreeMap<PathBuf, bool>,
    pub drafts: Vec<(String, String)>,
    pub remote_notifications: Vec<(String, bool)>,
    save_task: Option<Task<()>>,
    pub(crate) waiting: u64,
    pub(crate) poll_task: Option<Task<()>>,
}

impl Store {
    pub fn load() -> Store {
        Store::from_file(StateFile::read().unwrap_or_default())
    }

    pub(crate) fn from_file(mut state: StateFile) -> Store {
        state.ui.docks.normalize();
        let mut workspaces: Vec<Workspace> = state.workspaces.into_iter().map(Workspace::from_file).collect();
        if workspaces.is_empty() {
            workspaces.push(Workspace::new("Personal"));
        }
        let remotes = state
            .remotes
            .into_iter()
            .map(|file| Workspace {
                id: file.id,
                host: Some(Host { key: file.key, device: file.device, workspace: file.workspace }),
                closed: file.closed,
                window: file.window,
                selected: file.selected,
                projects: file.projects.into_iter().map(Project::from_file).collect(),
                scratch: Project::from_file(ProjectFile { path: PathBuf::new(), ..file.scratch }),
                layouts: file.layouts,
                nucleus: crate::nucleus::Nucleus::from_file(crate::persist::NucleusFile {
                    shown: file.nucleus,
                    ..Default::default()
                }),
                ..Workspace::new(&file.name)
            })
            .collect();
        Store {
            workspaces,
            remotes,
            sessions: HashMap::new(),
            windows: HashMap::new(),
            unrestored: std::collections::HashSet::new(),
            titles: HashMap::new(),
            last_launcher: state.last_launcher,
            last_agent: state.last_agent,
            last_shell: state.last_shell,
            last_folder: state.last_folder,
            last_workspace: state.last_workspace,
            ui: state.ui,
            open_with: state.open_with,
            skip_close_confirm_until: state.skip_close_confirm_until,
            picks: state.picks,
            files: HashMap::new(),
            conversations: HashMap::new(),
            history: None,
            conversations_loading: Default::default(),
            tick: 0,
            progress: Vec::new(),
            starting_agents: HashMap::new(),
            next_progress: 0,
            diffstats: HashMap::new(),
            branches: HashMap::new(),
            changed: HashMap::new(),
            revisions: HashMap::new(),
            git_revisions: HashMap::new(),
            commit_revisions: HashMap::new(),
            reviews: Vec::new(),
            next_review: 0,
            watchers: Default::default(),
            notices: Default::default(),
            subagent_closed: Default::default(),
            posts: state.posts,
            led: state.led,
            marks: state.marks,
            drafts: state.drafts,
            remote_notifications: state.remote_notifications,
            save_task: None,
            waiting: 0,
            poll_task: None,
        }
    }

    pub fn every_workspace(&self) -> impl Iterator<Item = &Workspace> {
        self.workspaces.iter().chain(&self.remotes)
    }

    pub fn workspace(&self, id: &str) -> Option<&Workspace> {
        self.every_workspace().find(|workspace| workspace.id == id)
    }

    pub fn workspace_mut(&mut self, id: &str) -> Option<&mut Workspace> {
        self.workspaces.iter_mut().chain(&mut self.remotes).find(|workspace| workspace.id == id)
    }

    pub fn workspace_of(&self, tab: &str) -> Option<&Workspace> {
        self.every_workspace().find(|workspace| workspace.holds(tab))
    }

    pub fn workspace_of_project(&self, path: &Path) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.projects.iter().any(|project| project.path == path))
    }

    pub fn session(&self, id: &str) -> Option<&Entity<Session>> {
        self.sessions.get(id)
    }

    pub fn changed(&mut self, cx: &mut Context<Self>) {
        self.close_orphan_forks(cx);
        self.workspaces.iter_mut().for_each(Workspace::normalize_groups);
        self.workspaces.iter_mut().for_each(Workspace::stamp_ideas);
        self.workspaces.iter_mut().chain(&mut self.remotes).for_each(Workspace::touch_mru);
        cx.notify();
        self.schedule_save(cx);
    }

    pub fn rename_shell(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        rename_in([&mut self.last_launcher], from, to);
        for workspace in &mut self.workspaces {
            let projects = workspace.projects.iter_mut().chain([&mut workspace.scratch]);
            projects.for_each(|project| project.rename_shell(from, to));
        }
        for session in self.sessions.values() {
            session.update(cx, |session, _| {
                if session.remote.is_none() {
                    rename_in([&mut session.shell_name], from, to);
                }
            });
        }
        self.changed(cx);
        self.snapshot(false, cx).write();
    }

    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            let _ = this.update(cx, |store, cx| store.snapshot(false, cx).write());
        }));
    }

    pub fn remember<'a>(&mut self, leaving: impl IntoIterator<Item = &'a Project>) {
        let marked = leaving.into_iter().filter_map(|project| Some((project.path.clone(), project.uplink?)));
        self.marks.extend(marked);
    }

    fn returning(&mut self, path: PathBuf) -> Project {
        let same = |known: &&PathBuf| {
            **known == path || known.canonicalize().is_ok_and(|real| path.canonicalize().is_ok_and(|path| path == real))
        };
        let known = self.marks.keys().find(same).cloned();
        Project { uplink: known.and_then(|known| self.marks.remove(&known)), ..Project::new(path) }
    }

    pub fn add_project(&mut self, workspace: &str, path: PathBuf, cx: &mut Context<Self>) -> (String, PathBuf) {
        if let Some(owner) = self.workspace_of_project(&path) {
            return (owner.id.clone(), path);
        }
        let project = self.returning(path.clone());
        if let Some(target) = self.workspace_mut(workspace) {
            target.projects.push(project);
        }
        self.last_folder = Some(path.clone());
        self.changed(cx);
        (workspace.to_string(), path)
    }

    pub fn add_away(&mut self, workspace: &str, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let target = self.workspace(workspace).filter(|target| target.host.is_none());
        if target.is_none_or(|target| target.project(&path).is_some()) {
            return false;
        }
        let project = self.returning(path);
        let Some(target) = self.workspace_mut(workspace) else { return false };
        target.projects.push(project);
        self.changed(cx);
        true
    }

    pub fn launcher_name(launcher: &Launcher) -> Option<String> {
        match launcher {
            Launcher::Agent(profile) | Launcher::Task { profile, .. } => Some(profile.id.clone()),
            Launcher::Shell(shell) => Some(shell.name.clone()),
            Launcher::Resume(conversation) => Some(conversation.profile.clone()),
            Launcher::Terminal => None,
        }
    }

    pub fn terminal_shell(&self, workspace: &str, cx: &App) -> String {
        if let Some(shell) = settings::of(cx, workspace).default_shell() {
            return shell.path.clone();
        }
        let shells = &settings::get(cx).shells;
        self.last_shell
            .clone()
            .filter(|path| shells.iter().any(|shell| &shell.path == path) || Path::new(path).is_file())
            .or_else(|| shells.iter().find(|shell| shell.is_launchable()).map(|shell| shell.path.clone()))
            .unwrap_or_else(session::default_shell)
    }

    pub fn open_tab(
        &mut self,
        workspace: &str,
        project: &Path,
        launcher: Launcher,
        after: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let cwd = self.workspace(workspace).filter(|state| state.host.is_none())?.project(project)?;
        let cwd = Some(cwd).filter(|project| project.away().is_none())?.cwd();
        let profiles = settings::get(cx).agents.clone();
        let worktree = match &launcher {
            Launcher::Resume(conversation) => {
                crate::worktree::of(project, &conversation.cwd).filter(|worktree| worktree.path.is_dir())
            }
            _ => None,
        };
        let (mut spec, panel) = match &launcher {
            Launcher::Agent(profile) | Launcher::Task { profile, .. } => {
                let conversation = profile
                    .kind()
                    .filter(|kind| kind.assigns_conversation_id())
                    .map(|_| uuid::Uuid::new_v4().to_string());
                let mut spec = spec(Kind::Agent, Some(profile.clone()), None, conversation, false, cwd);
                if let Launcher::Task { prompt, id, cwd, model, effort, cache, .. } = &launcher {
                    spec.prompt = prompt.clone();
                    spec.id = id.clone();
                    spec.cwd = cwd.clone().unwrap_or(spec.cwd);
                    spec.model = model.clone();
                    spec.effort = effort.clone();
                    spec.cache = *cache;
                }
                (spec, false)
            }
            Launcher::Resume(conversation) => {
                let profile = profiles.iter().find(|profile| profile.id == conversation.profile).cloned()?;
                let inside = Some(&conversation.cwd).filter(|own| own.starts_with(project) && own.is_dir()).cloned();
                let cwd = worktree.as_ref().map(|worktree| worktree.path.clone()).or(inside).unwrap_or(cwd);
                (spec(Kind::Agent, Some(profile), None, Some(conversation.id.clone()), true, cwd), false)
            }
            Launcher::Shell(shell) => {
                self.last_shell = Some(shell.path.clone());
                let mut spec = spec(Kind::Shell, None, Some(shell.path.clone()), None, false, cwd);
                spec.shell_name = Some(shell.name.clone());
                (spec, false)
            }
            Launcher::Terminal => {
                let path = self.terminal_shell(workspace, cx);
                let settings = settings::of(cx, workspace);
                let name = settings.default_shell().map(|shell| &shell.name).or(self.last_launcher.as_ref());
                let shell = ShellProfile::find(&settings.shells, name.map(String::as_str), &path);
                let name = shell.map(|shell| shell.name.clone());
                let mut spec = spec(Kind::Terminal, None, Some(path), None, false, cwd);
                spec.shell_name = name;
                (spec, true)
            }
        };
        spec.workspace = workspace.to_string();
        spec.project = Some(project.to_path_buf());
        let id = self.spawn(spec, cx)?;
        if let Some(session) = self.sessions.get(&id).filter(|_| worktree.is_some()) {
            session.update(cx, |session, _| session.worktree = worktree);
        }
        let name = Self::launcher_name(&launcher);
        if name.is_some() {
            self.last_launcher = name.clone();
        }
        let agent = name
            .clone()
            .filter(|_| matches!(launcher, Launcher::Agent(_) | Launcher::Task { .. } | Launcher::Resume(_)));
        if agent.is_some() {
            self.last_agent = agent.clone();
        }
        let target = self.workspace_mut(workspace)?.project_mut(project)?;
        if panel {
            target.terminals.push(id.clone());
            target.active_terminal = Some(id.clone());
            target.terminal_shown = true;
        } else {
            let position =
                after.and_then(|after| target.tabs.iter().position(|tab| *tab == after)).map(|index| index + 1);
            target.tabs.insert(position.unwrap_or(target.tabs.len()), id.clone());
            target.collapsed = false;
            if name.is_some() {
                target.last_launcher = name;
            }
            if agent.is_some() {
                target.last_agent = agent;
            }
        }
        self.changed(cx);
        Some(id)
    }

    pub fn spawn(&mut self, spec: Spec, cx: &mut Context<Self>) -> Option<String> {
        let size = session::default_size(settings::of(cx, &spec.workspace));
        let entity = match Session::spawn(spec, size, cx) {
            Ok(entity) => entity,
            Err(error) => {
                eprintln!("spawn failed: {error:?}");
                return None;
            }
        };
        let id = entity.read(cx).id.clone();
        cx.subscribe(&entity, |store, entity, event, cx| store.on_session_event(entity, event, cx)).detach();
        self.sessions.insert(id.clone(), entity);
        Some(id)
    }

    pub fn add_mirror(&mut self, entity: Entity<Session>, cx: &mut Context<Self>) {
        let id = entity.read(cx).id.clone();
        cx.subscribe(&entity, |store, entity, event, cx| store.on_session_event(entity, event, cx)).detach();
        if let Some(at) = self.drafts.iter().position(|(tab, _)| *tab == id) {
            let (_, draft) = self.drafts.remove(at);
            entity.update(cx, |session, _| session.chat.draft = draft);
        }
        if let Some((_, on)) = self.remote_notifications.iter().find(|(tab, _)| *tab == id) {
            entity.update(cx, |session, _| session.notifications = Some(*on));
        }
        self.sessions.insert(id.clone(), entity);
        self.mark_led(&id, cx);
        cx.notify();
    }

    pub fn keep_notifications(&mut self, id: &str, on: Option<bool>) {
        let kept = &mut self.remote_notifications;
        kept.retain(|(tab, _)| tab != id);
        kept.extend(on.map(|on| (id.to_string(), on)));
        kept.drain(..kept.len().saturating_sub(REMOTE_NOTIFICATIONS));
    }

    fn draft_key(&self, tab: &str) -> String {
        let nucleus = self.remotes.iter().find(|remote| remote.nucleus.tab.as_deref() == Some(tab));
        nucleus.map_or_else(|| tab.to_string(), |remote| format!("nucleus:{}", remote.id))
    }

    pub fn recall_nucleus_drafts(&mut self, cx: &mut Context<Self>) {
        for remote in &self.remotes {
            let Some(session) = remote.nucleus.tab.as_ref().and_then(|tab| self.sessions.get(tab)) else { continue };
            let key = format!("nucleus:{}", remote.id);
            if let Some(at) = self.drafts.iter().position(|(kept, _)| *kept == key) {
                let (_, draft) = self.drafts.remove(at);
                session.update(cx, |session, _| session.chat.draft = draft);
            }
        }
    }

    fn drafts_there(&self, cx: &App) -> Vec<(String, String)> {
        let mirrors = self.sessions.values().map(|session| session.read(cx)).filter(|session| session.remote.is_some());
        let mut drafts: Vec<_> =
            mirrors.filter_map(|session| Some((self.draft_key(&session.id), session.unsent_there()?))).collect();
        drafts.sort();
        drafts
    }

    pub fn remove_mirror(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.remove(id) else { return };
        if let Some(draft) = session.read(cx).lost_there() {
            self.drafts.push((self.draft_key(id), draft));
            self.drafts.drain(..self.drafts.len().saturating_sub(DRAFTS));
        }
        let sessions = &self.sessions;
        for workspace in self.workspaces.iter_mut().chain(&mut self.remotes) {
            if matches!(&workspace.selected, Some(Selected::Tab(tab)) if tab == id) {
                workspace.selected = workspace.beside(id, |tab| sessions.contains_key(tab));
            }
            workspace.forget_tab(id);
            workspace.nucleus.tabs.close(&crate::nucleus_tabs::Tab::Session(id.to_string()));
        }
        self.changed(cx);
    }

    pub fn shower_of(&self, id: &str) -> Option<&Workspace> {
        let selects = |workspace: &&Workspace| matches!(&workspace.selected, Some(Selected::Tab(tab)) if tab == id);
        let used = self.every_workspace().find(|workspace| Some(&workspace.id) == self.last_workspace.as_ref());
        used.filter(|workspace| workspace.holds(id) || selects(workspace))
            .or_else(|| self.workspace_of(id))
            .or_else(|| self.every_workspace().find(selects))
    }

    fn window_of(&self, id: &str) -> Option<WindowHandle<WorkspaceView>> {
        let workspace = self.shower_of(id)?;
        self.windows.get(&workspace.id).copied()
    }

    fn on_session_event(&mut self, entity: Entity<Session>, event: &SessionEvent, cx: &mut Context<Self>) {
        let id = entity.read(cx).id.clone();
        if let SessionEvent::Exited(code) = event {
            let text = entity.read(cx).exit_words(*code);
            self.report(&id, &text, cx);
        }
        match event {
            SessionEvent::Changed => cx.notify(),
            SessionEvent::Exited(_) if entity.read(cx).idea_fork => self.refresh_forks(cx),
            SessionEvent::Exited(Some(0)) if entity.read(cx).nucleus => cx.notify(),
            SessionEvent::Exited(code) => {
                let session = entity.read(cx);
                let failed = session.kind == Kind::Agent && session.remote.is_none();
                let closes = if session.remote.is_some() || session.nucleus || session.subagent.is_some() {
                    *code == Some(0)
                } else {
                    let workspace = self.workspace_of(&id).map(|workspace| workspace.id.as_str()).unwrap_or_default();
                    settings::of(cx, workspace).tabs.closes(*code, session.started.elapsed().unwrap_or_default())
                };
                if *code != Some(0) {
                    let text = entity.read(cx).exit_words(*code);
                    self.mark_attention(&id, failed.then_some(Event::Failed), text, cx);
                }
                if closes {
                    self.remove_tab(&id, cx);
                }
                cx.notify();
            }
            SessionEvent::Attention(event, text) => self.mark_attention(&id, Some(*event), text.clone(), cx),
            SessionEvent::OpenPath(path, line) => {
                if let Some(window) = self.window_of(&id) {
                    let (path, line) = (entity.read(cx).placed(path), *line);
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| view.open_path(&path, line, window, cx));
                    });
                }
            }
            SessionEvent::OpenFolder(path) => {
                if let Some(window) = self.window_of(&id) {
                    let path = entity.read(cx).placed(path);
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| crate::files::open(view, &path, window, cx));
                    });
                }
            }
            SessionEvent::Run(command) => {
                if let Some(window) = self.window_of(&id) {
                    let command = command.clone();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| crate::panel::run(view, &command, window, cx));
                    });
                }
            }
            SessionEvent::Watch(tab) => {
                let host = &id[..id.len() - crate::uplink::plain_id(&id).len()];
                let named = |other: &&String| crate::uplink::plain_id(other).starts_with(tab.as_str());
                let near =
                    |other: &&String| other.starts_with(host) && crate::uplink::is_mirror(other) == !host.is_empty();
                let mut found: Vec<String> = self.sessions.keys().filter(named).filter(near).cloned().collect();
                if let Some(state) = self.workspace_of(&id).filter(|_| found.is_empty() && host.is_empty()) {
                    let placed = |other: &&String| state.project_of(other).is_some();
                    found = self.sessions.keys().filter(named).filter(placed).cloned().collect();
                }
                if let (Some(window), [found]) = (self.window_of(&id), found.as_slice()) {
                    let found = found.clone();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| view.reveal_tab(&found, window, cx));
                    });
                }
            }
            SessionEvent::ShowIdea(idea) => {
                if let Some(window) = self.window_of(&id) {
                    let idea = idea.clone();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| {
                            crate::nucleus_actions::open_card(view, &idea, crate::ideas::PLAN, window, cx);
                        });
                    });
                }
            }
            SessionEvent::ContextMenu(field) | SessionEvent::LimitsMenu(field) => {
                if let (Some(window), Some(info)) = (self.window_of(&id), entity.read(cx).agent_info.clone()) {
                    let items = match event {
                        SessionEvent::ContextMenu(_) => {
                            crate::statusbar::context_menu(&info, entity.downgrade(), entity.read(cx).controls())
                        }
                        _ => crate::statusbar::limits_menu(&info, settings::get(cx).limits.high()),
                    };
                    let field = *field;
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| view.open_list(field, items, window, cx));
                    });
                }
            }
            SessionEvent::ModelMenu(field) => {
                if let (Some(window), Some(info)) = (self.window_of(&id), entity.read(cx).agent_info.clone()) {
                    let (field, session) = (*field, entity.downgrade());
                    let items = crate::chat::model_menu(&info, session);
                    let items = if entity.read(cx).controls() { items } else { crate::menu::view_only(items) };
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| view.open_list(field, items, window, cx));
                    });
                }
            }
            SessionEvent::ModeMenu(field) => {
                if entity.read(cx).modes().is_empty() {
                    entity.update(cx, |session, _| session.terminal.write(crate::modes::NEXT));
                } else if let Some(window) = self.window_of(&id) {
                    let field = *field;
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, window, cx| {
                            let items = crate::modes::menu(&entity, cx);
                            view.open_list(field, items, window, cx)
                        });
                    });
                }
            }
            SessionEvent::Menu(position, target) => {
                if let Some(window) = self.window_of(&id) {
                    let (position, target) = (*position, target.clone());
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, _, cx| {
                            let items = crate::actions::terminal_menu(view, &id, target, cx);
                            view.open_menu(position, items, cx);
                        });
                    });
                }
            }
            SessionEvent::CanvasMenu(position) => {
                if let Some(window) = self.window_of(&id) {
                    let position = *position;
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |view, _, cx| {
                            view.open_menu(position, crate::nucleus_view::canvas_menu(position), cx)
                        });
                    });
                }
            }
        }
    }

    pub fn select(&mut self, workspace: &str, selected: Option<Selected>, cx: &mut Context<Self>) {
        let selected =
            selected.filter(|selected| !matches!(selected, Selected::Project(path) if path.as_os_str().is_empty()));
        if let Some(Selected::Tab(id)) = &selected
            && let Some(session) = self.sessions.get(id)
        {
            session.update(cx, |session, cx| session.mark_seen(cx));
            if crate::uplink::is_mirror(id) {
                session.update(cx, |session, cx| session.apply_look(Some(workspace), cx));
            }
        }
        let Some(target) = self.workspace_mut(workspace) else { return };
        target.touch_mru();
        if let Some(Selected::Tab(id)) = &selected
            && let Some(project) = target.project_of_mut(id)
        {
            if project.tabs.contains(id) {
                project.active_tab = Some(id.clone());
            }
            project.file_shown = false;
        }
        target.selected = selected;
        self.changed(cx);
    }

    pub fn follow(&mut self, old: &str, fresh: &str, cx: &mut Context<Self>) {
        let shown =
            |state: &&Workspace| state.selected == Some(Selected::Tab(old.into())) && state.project_of(fresh).is_some();
        let shown: Vec<String> = self.workspaces.iter().filter(shown).map(|state| state.id.clone()).collect();
        for workspace in shown {
            self.select(&workspace, Some(Selected::Tab(fresh.into())), cx);
        }
    }

    pub fn close_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.sessions.get(id).is_some_and(|session| session.read(cx).subagent.is_some()) {
            self.dismiss_subagent(id);
        }
        if let Some(session) = self.sessions.get(id) {
            session.update(cx, |session, _| session.kill());
        }
        self.remove_tab(id, cx);
    }

    pub fn remove_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.forward_replies(id, cx);
        if let Some(target) = self.workspaces.iter_mut().find(|workspace| workspace.nucleus.tab.as_deref() == Some(id))
        {
            target.nucleus.tab = None;
            if let Some(entity) = self.sessions.remove(id) {
                entity.update(cx, |session, _| session.kill());
            }
            self.changed(cx);
            return;
        }
        let Some(workspace) = self.workspace_of(id).map(|workspace| workspace.id.clone()) else {
            self.remove_mirror(id, cx);
            return;
        };
        if let Some(project) = self.workspace_of(id).and_then(|workspace| workspace.project_of(id)) {
            let place = (workspace.clone(), project.path.clone());
            self.notices.closed.insert(id.to_string(), place);
        }
        let target = self.workspace_mut(&workspace).expect("workspace exists");
        let was_selected = target.selected == Some(Selected::Tab(id.to_string()));
        let project = target.project_of_mut(id).expect("project exists");
        let project_path = project.path.clone();
        let mut next = None;
        if let Some(index) = project.tabs.iter().position(|tab| tab == id) {
            project.tabs.remove(index);
            next = project.tabs.get(index).or_else(|| project.tabs.get(index.wrapping_sub(1))).cloned();
            if project.active_tab.as_deref() == Some(id) {
                project.active_tab = next.clone();
            }
        }
        if let Some(index) = project.terminals.iter().position(|tab| tab == id) {
            project.terminals.remove(index);
            if project.active_terminal.as_deref() == Some(id) {
                project.active_terminal =
                    project.terminals.get(index).or_else(|| project.terminals.get(index.wrapping_sub(1))).cloned();
            }
            if project.terminals.is_empty() {
                project.terminal_shown = false;
            }
        }
        target.forget_tab(id);
        target.nucleus.tabs.close(&crate::nucleus_tabs::Tab::Session(id.to_string()));
        target.nucleus.notes.retain(|note| note.tab.as_deref() != Some(id));
        crate::splits::remove(&mut target.layouts, id);
        if was_selected {
            target.selected = Some(match next {
                Some(next) => Selected::Tab(next),
                None => Selected::Project(project_path),
            });
            if matches!(&target.selected, Some(Selected::Project(path)) if path.as_os_str().is_empty()) {
                target.selected = None;
            }
        }
        if let Some(entity) = self.sessions.remove(id) {
            entity.update(cx, |session, _| session.kill());
        }
        for child in crate::subagents::children(self, id, cx) {
            self.remove_tab(&child, cx);
        }
        self.changed(cx);
    }

    pub fn snapshot(&self, with_output: bool, cx: &App) -> StateFile {
        if with_output {
            let _ = std::fs::create_dir_all(paths::scrollback_dir());
        }
        let taken = std::cell::RefCell::new(
            self.sessions.values().filter_map(|session| session.read(cx).conversation.clone()).collect::<Vec<_>>(),
        );
        let saved = |ids: &[String], fallback: &[SavedTab], restore: bool| -> Vec<SavedTab> {
            let ids: Vec<&String> = ids.iter().filter(|id| !crate::uplink::is_mirror(id)).collect();
            if ids.is_empty() && !fallback.is_empty() {
                return fallback.to_vec();
            }
            if !restore {
                return Vec::new();
            }
            let waiting = fallback.iter().filter(|tab| !ids.contains(&&tab.id)).cloned();
            ids.iter()
                .filter_map(|id| self.sessions.get(*id))
                .filter(|entity| entity.read(cx).subagent.is_none())
                .map(|entity| {
                    let session = entity.read(cx);
                    if with_output && session.kind != Kind::Agent {
                        let lines = settings::get(cx).terminal.restored_lines as usize;
                        let text = session.terminal.text(lines);
                        if lines == 0 {
                            let _ = std::fs::remove_file(crate::persist::scrollback_file(&session.id));
                        } else if !text.trim().is_empty() {
                            let _ = std::fs::write(crate::persist::scrollback_file(&session.id), text);
                        }
                    }
                    let mut tab = session.saved_tab();
                    if with_output
                        && session.agent.is_some_and(|kind| {
                            kind.agent().conversation == crate::agent_kind::ConversationId::LookedUp
                        })
                        && tab.conversation.is_none()
                    {
                        tab.conversation = codex_conversation(session, &taken.borrow(), cx);
                        taken.borrow_mut().extend(tab.conversation.clone());
                    }
                    tab
                })
                .chain(waiting)
                .collect()
        };
        let project_file = |project: &Project, restore: bool| ProjectFile {
            path: project.path.clone(),
            name: project.name.clone(),
            color: project.color,
            collapsed: project.collapsed,
            tabs: match project.away() {
                None => saved(&project.tabs, &project.saved, restore),
                Some(_) => Vec::new(),
            },
            terminals: match project.away() {
                None => saved(&project.terminals, &project.saved_terminals, restore),
                Some(_) => Vec::new(),
            },
            active_tab: project.active_tab.as_deref().map(|id| self.without_subagent(id, cx)),
            terminal_shown: project.terminal_shown,
            file_groups: project.groups.clone(),
            file_layout: project.file_layout.clone(),
            focused_group: project.focused_group.clone(),
            file_shown: project.file_shown,
            languages: project.languages.clone(),
            recent_files: project.recent_files.clone(),
            last_launcher: project.last_launcher.clone(),
            last_agent: project.last_agent.clone(),
            last_shell: project.last_shell.clone(),
            uplink: project.uplink,
            notifications: project.notifications,
            ..Default::default()
        };
        let state = StateFile {
            workspaces: self
                .workspaces
                .iter()
                .map(|workspace| (workspace, settings::of(cx, &workspace.id).restore_tabs))
                .map(|(workspace, restore)| WorkspaceFile {
                    id: workspace.id.clone(),
                    name: workspace.name.clone(),
                    closed: workspace.closed,
                    window: workspace.window.clone(),
                    selected: match &workspace.selected {
                        Some(Selected::Tab(id)) => Some(Selected::Tab(self.without_subagent(id, cx))),
                        other => other.clone(),
                    },
                    projects: workspace.projects.iter().map(|project| project_file(project, restore)).collect(),
                    scratch: project_file(&workspace.scratch, restore),
                    layouts: workspace.layouts.clone(),
                    notifications: workspace.notifications,
                    uplink: workspace.uplink,
                    nucleus: crate::persist::NucleusFile {
                        terminal_collapsed: workspace.nucleus.terminal_collapsed,
                        shown: workspace.nucleus.shown,
                        profile: workspace.nucleus.profile.clone(),
                        tab: match workspace.nucleus.tab.as_ref().and_then(|id| self.sessions.get(id)) {
                            Some(session) => {
                                let tab = session.read(cx).saved_tab();
                                match restore {
                                    true => Some(tab),
                                    false => crate::nucleus::unsent(tab),
                                }
                            }
                            None => workspace.nucleus.saved.clone(),
                        },
                        continuity: workspace.nucleus.continuity.clone(),
                        earlier: workspace.nucleus.earlier.clone(),
                        notes: workspace.nucleus.notes.clone(),
                        ideas: self.saved_ideas(workspace, cx),
                        version: match workspace.nucleus.notes.is_empty() && workspace.nucleus.ideas.is_empty() {
                            true => 0,
                            false => crate::ideas::VERSION,
                        },
                    },
                })
                .collect(),
            remotes: self
                .remotes
                .iter()
                .filter_map(|workspace| {
                    let host = workspace.host.as_ref()?;
                    let remote_file = |project: &Project| ProjectFile {
                        tabs: Vec::new(),
                        terminals: Vec::new(),
                        ..project_file(project, false)
                    };
                    Some(RemoteFile {
                        id: workspace.id.clone(),
                        name: workspace.name.clone(),
                        key: host.key.clone(),
                        device: host.device.clone(),
                        workspace: host.workspace.clone(),
                        closed: workspace.closed,
                        nucleus: workspace.nucleus.shown,
                        window: workspace.window.clone(),
                        selected: workspace.selected.clone(),
                        projects: workspace.projects.iter().map(remote_file).collect(),
                        scratch: remote_file(&workspace.scratch),
                        layouts: workspace.layouts.clone(),
                    })
                })
                .collect(),
            last_launcher: self.last_launcher.clone(),
            last_agent: self.last_agent.clone(),
            last_shell: self.last_shell.clone(),
            last_folder: self.last_folder.clone(),
            last_workspace: self.last_workspace.clone(),
            ui: self.ui.clone(),
            open_with: self.open_with.clone(),
            skip_close_confirm_until: self.skip_close_confirm_until,
            picks: self.picks.clone(),
            keep_awake: crate::awake::is_on(cx),
            posts: self.posts.clone(),
            led: self.led.iter().map(|led| self.seen_last(led, cx)).collect(),
            marks: self.marks.clone(),
            drafts: self.drafts.iter().cloned().chain(self.drafts_there(cx)).collect(),
            remote_notifications: self.remote_notifications.clone(),
        };
        if with_output {
            crate::persist::prune_scrollback(&state);
        }
        state
    }

    fn seen_last(&self, led: &crate::posts::Led, cx: &App) -> crate::posts::Led {
        let session = self.session(&led.tab).map(|session| session.read(cx));
        let Some((session, remote)) = session.and_then(|session| Some((session, session.remote.as_ref()?))) else {
            return led.clone();
        };
        let seen = RemoteTab {
            project: remote.root.clone(),
            activity: Activity::Idle,
            attention: false,
            notice: None,
            info: None,
            retrying: None,
            ..crate::uplink::remote_tab(self, session, "", cx)
        };
        crate::posts::Led { seen: Some(seen), ..led.clone() }
    }

    pub fn restore_waiting(&mut self, cx: &mut Context<Self>) {
        if settings::agents_unknown(cx) {
            return;
        }
        for workspace in std::mem::take(&mut self.unrestored) {
            if self.windows.contains_key(&workspace) {
                self.restore(&workspace, cx);
            }
        }
    }

    pub fn restore(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let Some(target) = self.workspace(workspace) else { return };
        if target.host.is_none() && settings::agents_unknown(cx) {
            self.unrestored.insert(workspace.to_string());
            return;
        }
        let missing: Vec<(PathBuf, crate::persist::Worktree)> = target
            .all_projects()
            .flat_map(|project| project.saved.iter().map(move |tab| (project.path.clone(), tab)))
            .filter_map(|(path, tab)| Some((path, tab.worktree.clone()?)))
            .filter(|(_, worktree)| !worktree.path.is_dir())
            .collect();
        if missing.is_empty() {
            return self.restore_tabs(workspace, cx);
        }
        let workspace = workspace.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    for (project, worktree) in &missing {
                        if let Err(error) = crate::worktree::repair(project, worktree) {
                            eprintln!("worktree {} not restored: {error}", worktree.path.display());
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |store, cx| store.restore_tabs(&workspace, cx));
        })
        .detach();
    }

    fn restore_tabs(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let Some(target) = self.workspace(workspace) else { return };
        let mut jobs: Vec<(PathBuf, SavedTab, bool)> = Vec::new();
        for project in target.all_projects() {
            for tab in &project.saved {
                jobs.push((project.path.clone(), tab.clone(), false));
            }
            for tab in &project.saved_terminals {
                jobs.push((project.path.clone(), tab.clone(), true));
            }
        }
        let profiles = settings::get(cx).agents.clone();
        let mut waiting = std::collections::HashSet::new();
        for (path, tab, panel) in jobs {
            let kind = saved_kind(&tab, panel);
            if kind == Kind::Agent && !profiles.iter().any(|profile| Some(&profile.id) == tab.profile.as_ref()) {
                waiting.insert(tab.id.clone());
                continue;
            }
            let Some(id) = self.reopen_tab(workspace, &path, &tab, kind, cx) else { continue };
            if let Some(project) = self.workspace_mut(workspace).and_then(|workspace| workspace.project_mut(&path)) {
                if panel { project.terminals.push(id) } else { project.tabs.push(id) }
            }
        }
        if let Some(target) = self.workspace_mut(workspace) {
            for project in target.projects.iter_mut().chain(std::iter::once(&mut target.scratch)) {
                project.saved.retain(|tab| waiting.contains(&tab.id));
                project.saved_terminals.retain(|tab| waiting.contains(&tab.id));
                if project.active_terminal.is_none() {
                    project.active_terminal = project.terminals.first().cloned();
                }
            }
            let valid: std::collections::HashSet<String> = target
                .all_projects()
                .flat_map(|project| project.tabs.iter().chain(&project.terminals).cloned())
                .collect();
            let stays = |tab: &String| valid.contains(tab) || crate::uplink::is_mirror(tab);
            if matches!(&target.selected, Some(Selected::Tab(id)) if !stays(id)) {
                target.selected = None;
            }
            target.layouts.retain(|layout| crate::splits::tabs(layout).iter().all(stays));
            target.nucleus.notes.retain(|note| note.tab.as_ref().is_none_or(stays));
        }
        self.restore_nucleus(workspace, cx);
        self.resume_forks(workspace, cx);
        cx.notify();
    }

    fn reopen_tab(
        &mut self,
        workspace: &str,
        path: &Path,
        tab: &SavedTab,
        kind: Kind,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let cwd = self.workspace(workspace)?.project(path)?.cwd();
        let worktree = tab.worktree.clone().filter(|worktree| worktree.path.is_dir());
        let mut draft = tab.draft.clone();
        let mut spec = match kind {
            Kind::Agent => {
                let profile = settings::get(cx).agents.iter().find(|item| Some(&item.id) == tab.profile.as_ref())?;
                let cwd = worktree.as_ref().map_or(cwd, |worktree| worktree.path.clone());
                let (conversation, resume) = resume_target(profile, &cwd, tab.conversation.clone());
                let mut spec = spec(Kind::Agent, Some(profile.clone()), None, conversation, resume, cwd);
                let (prompt, restored_draft) = restored_input(tab, profile.kind(), resume);
                spec.prompt = prompt;
                draft = restored_draft;
                spec.model = tab.model.clone();
                spec.effort = tab.effort.clone();
                spec.cut = tab.cut;
                spec
            }
            _ => {
                let folder = tab.cwd.clone().filter(|dir| dir.is_dir()).unwrap_or(cwd);
                let mut spec = spec(kind, None, tab.shell.clone(), None, false, folder);
                spec.shell_name = tab.shell_name.clone();
                let kept = settings::get(cx).terminal.restored_lines > 0;
                spec.restored = crate::persist::read_scrollback(&tab.id).filter(|_| kept);
                spec
            }
        };
        spec.id = Some(tab.id.clone());
        spec.workspace = workspace.to_string();
        spec.project = Some(path.to_path_buf());
        let id = self.spawn(spec, cx)?;
        self.sessions.get(&id)?.update(cx, |session, _| {
            session.name = tab.name.clone();
            session.color = tab.color;
            session.uplink = tab.uplink;
            session.notifications = tab.notifications;
            session.supervised = tab.supervised;
            session.guest = tab.guest.clone();
            session.launched_by = tab.launched_by.clone();
            session.task = tab.task.clone();
            session.idle_since = tab.idle.unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            session.worktree = worktree;
            session.chat.draft = draft.unwrap_or_default();
            session.inbox.extend_from_slice(&tab.replies);
            session.chat.hold(tab.waiting.clone());
            session.chat.keep_reactions(tab.reactions.clone());
        });
        Some(id)
    }

    pub fn start_again(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Entity<Session>> {
        let session = self.session(id)?.read(cx);
        if session.is_running() {
            return None;
        }
        let mut tab = session.saved_tab();
        tab.idle = Some(std::time::SystemTime::now());
        let unasked = !tab.led() && session.chat.messages.is_empty();
        tab.draft = tab.draft.or(tab.task.clone().filter(|_| unasked));
        let workspace = self.workspace_of(id)?;
        let (path, workspace) = (workspace.project_of(id)?.path.clone(), workspace.id.clone());
        self.reopen_tab(&workspace, &path, &tab, Kind::Agent, cx)?;
        self.update_badge(cx);
        self.changed(cx);
        self.session(id).cloned()
    }

    pub fn close_workspace(&mut self, workspace: &str, cx: &mut Context<Self>) {
        self.refresh_forks(cx);
        if let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == workspace) {
            let ids: Vec<String> = remote
                .all_projects()
                .flat_map(|project| project.tabs.iter().chain(&project.terminals).cloned())
                .collect();
            remote.closed = true;
            remote.projects.clear();
            remote.scratch = Project::default();
            remote.selected = None;
            for id in ids {
                self.sessions.remove(&id);
            }
            self.windows.remove(workspace);
            self.changed(cx);
            return;
        }
        let state = self.snapshot(true, cx);
        let Some(mut file) = state.workspaces.into_iter().find(|file| file.id == workspace) else { return };
        if self.windows.len() > 1 {
            file.forget_cuts();
        }
        let ids: Vec<String> = self
            .workspace(workspace)
            .map(|workspace| {
                workspace
                    .all_projects()
                    .flat_map(|project| project.tabs.iter().chain(&project.terminals).cloned())
                    .chain(workspace.nucleus.tab.clone())
                    .chain(workspace.nucleus.ideas.iter().filter_map(|idea| idea.fork.as_ref()?.tab.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            if let Some(entity) = self.sessions.remove(&id) {
                entity.update(cx, |session, _| session.kill());
            }
        }
        if let Some(target) = self.workspace_mut(workspace) {
            let mut restored = Workspace::from_file(file);
            restored.closed = true;
            *target = restored;
        }
        self.windows.remove(workspace);
        self.changed(cx);
    }

    pub fn conversations_for(&self, path: &Path) -> Option<&Vec<Conversation>> {
        self.conversations.get(path)
    }

    pub fn begin(&mut self, text: impl Into<String>, cx: &mut Context<Self>) -> u64 {
        self.next_progress += 1;
        let id = self.next_progress;
        self.progress.push(Progress { id, text: text.into(), started: Instant::now() });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PROGRESS_DELAY).await;
            let _ = this.update(cx, |store, cx| {
                if store.progress.iter().any(|item| item.id == id) {
                    cx.notify();
                }
            });
        })
        .detach();
        id
    }

    pub fn finish(&mut self, id: u64, cx: &mut Context<Self>) {
        let shown = self.progress.iter().any(|item| item.id == id && item.started.elapsed() >= PROGRESS_DELAY);
        self.progress.retain(|item| item.id != id);
        if shown {
            cx.notify();
        }
    }

    pub fn refresh_conversations(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.conversations_loading.insert(path.clone()) {
            return;
        }
        let sources = crate::history::sources(&settings::get(cx).agents);
        let progress = self.begin("loading conversations", cx);
        cx.spawn(async move |this, cx| {
            let lookup = if path.as_os_str().is_empty() { paths::home() } else { path.clone() };
            let list = cx.background_executor().spawn(async move { crate::history::list(&lookup, &sources, 30) }).await;
            let _ = this.update(cx, |store, cx| {
                store.finish(progress, cx);
                store.conversations_loading.remove(&path);
                if store.conversations.get(&path) != Some(&list) {
                    store.conversations.insert(path, list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let sources = crate::history::sources(&settings::get(cx).agents);
        let limit = settings::get(cx).history.limit.clamp(10, 2000) as usize;
        let progress = self.begin("loading history", cx);
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async move { crate::history::all(&sources, limit) }).await;
            let _ = this.update(cx, |store, cx| {
                store.finish(progress, cx);
                store.history = Some(list);
                cx.notify();
            });
        })
        .detach();
    }
}

pub const PROGRESS_DELAY: Duration = Duration::from_millis(200);

pub struct Progress {
    pub id: u64,
    pub text: String,
    pub started: Instant,
}

const DRAFTS: usize = 100;
const REMOTE_NOTIFICATIONS: usize = 200;

pub fn begin_progress(text: impl Into<String>, cx: &mut App) -> u64 {
    store(cx).update(cx, |store, cx| store.begin(text, cx))
}

pub fn finish_progress(id: u64, cx: &mut App) {
    store(cx).update(cx, |store, cx| store.finish(id, cx));
}

pub fn spec(
    kind: Kind,
    profile: Option<AgentProfile>,
    shell: Option<String>,
    conversation: Option<String>,
    resume: bool,
    cwd: PathBuf,
) -> Spec {
    Spec {
        workspace: String::new(),
        project: None,
        shell_name: None,
        id: None,
        kind,
        profile,
        shell,
        conversation,
        resume,
        cwd,
        restored: None,
        prompt: None,
        nucleus: false,
        idea_fork: false,
        cache: None,
        model: None,
        effort: None,
        cut: None,
    }
}

fn codex_conversation(session: &Session, taken: &[String], cx: &App) -> Option<String> {
    let name = session.profile.as_ref()?;
    let profile = settings::get(cx).agent(name)?;
    let cwd = session.worktree.as_ref().map_or(&session.project, |worktree| &worktree.path);
    let screen = session.terminal.screen_lines().join("\n");
    crate::agent_info::codex_conversation(&profile.data_dir()?, cwd, session.started, taken, &screen)
}

fn saved_kind(tab: &SavedTab, panel: bool) -> Kind {
    tab.kind.unwrap_or(if panel { Kind::Terminal } else { Kind::Shell })
}

fn restored_input(
    tab: &SavedTab,
    agent: Option<crate::agents::AgentKind>,
    resume: bool,
) -> (Option<String>, Option<String>) {
    let task = tab.task.clone().filter(|_| tab.led() && !resume);
    if agent == Some(crate::agents::AgentKind::Codex) {
        (None, tab.draft.clone().or(task))
    } else {
        (task, tab.draft.clone())
    }
}

pub fn resume_target(profile: &AgentProfile, cwd: &Path, conversation: Option<String>) -> (Option<String>, bool) {
    use crate::agents::AgentKind;
    match (profile.kind(), conversation) {
        (Some(AgentKind::Claude), Some(id)) => {
            let exists =
                profile.data_dir().is_some_and(|dir| crate::history::claude_conversation_exists(&dir, cwd, &id));
            if exists { (Some(id), true) } else { (Some(uuid::Uuid::new_v4().to_string()), false) }
        }
        (Some(_), Some(id)) => (Some(id), true),
        (Some(kind), None) if kind.assigns_conversation_id() => (Some(uuid::Uuid::new_v4().to_string()), false),
        _ => (None, false),
    }
}

pub fn init(cx: &mut App) -> Entity<Store> {
    let entity = cx.new(|_| Store::load());
    cx.set_global(StoreHandle(entity.clone()));
    cx.set_global(crate::kept::Kept::default());
    entity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_a_codex_task_without_resubmitting_the_first_prompt() {
        use crate::agents::AgentKind;

        let mut tab: SavedTab = serde_json::from_str(r#"{"task":"Run the fixtures","supervised":true}"#).unwrap();
        assert_eq!(restored_input(&tab, Some(AgentKind::Codex), false), (None, tab.task.clone()));
        assert_eq!(restored_input(&tab, Some(AgentKind::Codex), true), (None, None));
        tab.draft = Some("Follow up".into());
        assert_eq!(restored_input(&tab, Some(AgentKind::Codex), false), (None, tab.draft.clone()));
        assert_eq!(restored_input(&tab, Some(AgentKind::Claude), false), (tab.task.clone(), tab.draft.clone()));
    }

    #[test]
    fn a_renamed_shell_reaches_saved_tabs() {
        let mut project = Project::new(PathBuf::from("garden"));
        project.saved_terminals = vec![SavedTab { shell_name: Some("sh".into()), ..Default::default() }];
        project.rename_shell("sh", "plain");
        assert_eq!(project.saved_terminals[0].shell_name.as_deref(), Some("plain"));
    }

    #[test]
    fn collapsing_the_nucleus_terminal_hides_the_shell_and_keeps_the_selections() {
        let mut workspace = Workspace::new("Work");
        let path = PathBuf::from("project");
        let mut project = Project::new(path.clone());
        project.terminals.extend(["first".to_string(), "second".to_string()]);
        project.active_terminal = Some("second".into());
        workspace.projects.push(project);
        workspace.selected = Some(Selected::Project(path.clone()));
        workspace.nucleus.shown = true;
        workspace.nucleus.tab = Some("chat".into());

        assert_eq!(workspace.visible_tabs(), ["chat", "second"]);
        workspace.nucleus.tabs.open(crate::nucleus_tabs::Tab::File(path.clone(), "file.txt".into()));
        assert_eq!(workspace.visible_tabs(), ["second"]);

        workspace.nucleus.terminal_collapsed = true;
        assert!(workspace.visible_tabs().is_empty());
        workspace.nucleus.terminal_collapsed = false;
        assert_eq!(workspace.visible_tabs(), ["second"]);
        assert_eq!(workspace.nucleus.tabs.active(), &crate::nucleus_tabs::Tab::File(path, "file.txt".into()));

        workspace.nucleus.shown = false;
        assert!(workspace.visible_tabs().is_empty());
    }

    #[test]
    fn nucleus_terminal_follows_the_opened_project_until_its_shells_close() {
        let mut workspace = Workspace::new("Work");
        let (opened, current) = (PathBuf::from("opened"), PathBuf::from("current"));
        let mut project = Project::new(opened.clone());
        project.terminals.push("there".into());
        workspace.projects.push(project);
        workspace.projects.push(Project::new(current.clone()));
        workspace.selected = Some(Selected::Project(current.clone()));
        workspace.nucleus.terminal_project = Some(opened.clone());

        assert_eq!(workspace.nucleus_terminal_project().path, opened);
        assert_eq!(workspace.nucleus_terminal().map(String::as_str), Some("there"));

        workspace.project_mut(&opened).unwrap().terminals.clear();
        assert_eq!(workspace.nucleus_terminal_project().path, current);
        assert_eq!(workspace.nucleus_terminal(), None);

        workspace.selected = None;
        assert!(workspace.nucleus_terminal_project().is_scratch());
    }

    fn files(project: &Project) -> Vec<Vec<&str>> {
        project
            .group_order()
            .iter()
            .filter_map(|id| project.groups.iter().find(|group| group.id == *id))
            .map(|group| group.files.iter().map(String::as_str).collect())
            .collect()
    }

    fn group(project: &Project, file: &str) -> String {
        project.groups[project.group_of(file).unwrap()].id.clone()
    }

    #[test]
    fn places_files_in_groups() {
        let mut project = Project::default();
        project.show_file("a");
        project.show_file("b");
        project.show_file("c");
        assert_eq!(files(&project), vec![vec!["a", "b", "c"]]);
        project.place_file("c", &group(&project, "a"), FilePlace::Zone(Zone::Edge(Direction::Right)));
        assert_eq!(files(&project), vec![vec!["a", "b"], vec!["c"]]);
        assert_eq!(project.active_file().map(String::as_str), Some("c"));
        project.place_file("c", &group(&project, "c"), FilePlace::Zone(Zone::Edge(Direction::Left)));
        assert_eq!(files(&project), vec![vec!["a", "b"], vec!["c"]]);
        project.place_file("b", &group(&project, "c"), FilePlace::Zone(Zone::Edge(Direction::Down)));
        assert_eq!(files(&project), vec![vec!["a"], vec!["c"], vec!["b"]]);
        project.place_file("a", &group(&project, "c"), FilePlace::Zone(Zone::Outer(Direction::Down)));
        assert_eq!(files(&project), vec![vec!["c"], vec!["b"], vec!["a"]]);
        assert!(matches!(&project.file_layout, Some(Layout::Column { children }) if children.len() == 3));
        project.place_file("a", &group(&project, "c"), FilePlace::Before("c".into()));
        assert_eq!(files(&project), vec![vec!["a", "c"], vec!["b"]]);
        project.focused_group = Some(group(&project, "b"));
        project.merge_group();
        assert_eq!(files(&project), vec![vec!["a", "c", "b"]]);
        assert!(project.file_layout.is_none());
        project.split_active(Direction::Down);
        assert_eq!(files(&project), vec![vec!["a", "c"], vec!["b"]]);
        project.focus_group(Direction::Up);
        assert_eq!(project.active_file().map(String::as_str), Some("c"));
        for file in ["a", "b", "c"] {
            project.close_file(file);
        }
        assert!(project.groups.is_empty());
        assert!(project.file_layout.is_none());
        assert_eq!(project.active_file(), None);
    }

    #[test]
    fn keeps_groups_together() {
        let mut workspace = Workspace::new("test");
        workspace.scratch.tabs = ["a", "x", "b", "y", "c"].map(String::from).to_vec();
        crate::splits::split(&mut workspace.layouts, "c", "a", true, false);
        workspace.normalize_groups();
        assert_eq!(workspace.scratch.tabs, ["c", "a", "x", "b", "y"].map(String::from).to_vec());
    }

    #[test]
    fn remembers_tabs_and_files() {
        let path = PathBuf::from("/p");
        let mut workspace = Workspace::new("test");
        let mut project = Project::new(path.clone());
        project.tabs = vec!["t".into()];
        workspace.projects.push(project);
        workspace.selected = Some(Selected::Tab("t".into()));
        workspace.touch_mru();
        workspace.selected = Some(Selected::Project(path.clone()));
        let project = workspace.project_mut(&path).unwrap();
        project.show_file("a");
        project.file_shown = true;
        workspace.touch_mru();
        workspace.project_mut(&path).unwrap().show_file("b");
        workspace.touch_mru();
        workspace.selected = Some(Selected::Tab("t".into()));
        workspace.touch_mru();
        let file = |name: &str| Recent::File(path.clone(), name.into());
        assert_eq!(workspace.mru, vec![Recent::Tab("t".into()), file("b"), file("a")]);
        workspace.forget_tab("t");
        assert_eq!(workspace.mru, vec![file("b"), file("a")]);
    }
}
