use std::collections::HashMap;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::chips::{AgentInfo, DiffStat, LIMIT_GRACE, UsageRow};
use crate::notice::Event;
use crate::session::{Activity, Kind};
use crate::terminal::Feed;
use crate::theme::ItemColor;

pub const PROTOCOL: u32 = 13;
pub const BOARD_PROTOCOL: u32 = 13;
pub const NUCLEUS_OFF_PROTOCOL: u32 = 13;
pub const STOP_SUBAGENT_PROTOCOL: u32 = 13;
pub const QUESTION_FILES_PROTOCOL: u32 = 13;
pub const PACE_PROTOCOL: u32 = 13;
pub const REACT_PROTOCOL: u32 = 12;
pub const LATEST_FIRST_PROTOCOL: u32 = 11;
pub const PART_PROTOCOL: u32 = 11;
pub const NETWORK_PROTOCOL: u32 = 10;
pub const SAME_PROTOCOL: u32 = 9;
pub const ABSENT: &str = "Nucli does not bring a project to another computer by itself.";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Hello {
    pub name: String,
    pub os: String,
    pub version: String,
    pub port: u16,
    pub protocol: u32,
    pub fast_heartbeat: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sign: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub network: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub members: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub left: String,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

fn unmarked(mark: &u64) -> bool {
    *mark == 0
}

impl Hello {
    pub fn shares_network(&self, other: &Hello) -> bool {
        let own = [&self.network, &self.left];
        own.into_iter().any(|id| !id.is_empty() && (*id == other.network || *id == other.left))
    }

    pub fn mismatch(&self) -> Option<String> {
        let app = if self.os == "ios" { "Nucli Uplink" } else { "Nucli" };
        match self.protocol.cmp(&PROTOCOL) {
            std::cmp::Ordering::Less => Some(format!("older {app} {}, update it", self.version)),
            std::cmp::Ordering::Greater => Some(format!("newer {app} {}, update this one", self.version)),
            std::cmp::Ordering::Equal => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct RemoteTab {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub agent: Option<String>,
    pub program: Option<String>,
    pub activity: Activity,
    pub attention: bool,
    pub running: bool,
    pub failed: bool,
    pub color: Option<ItemColor>,
    pub project: String,
    pub workspace: String,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    pub notice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "Event::known")]
    pub event: Option<Event>,
    pub muted: bool,
    pub changes: Option<DiffStat>,
    pub info: Option<AgentInfo>,
    pub panel: bool,
    pub limited: Option<SystemTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retrying: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub chat: bool,
    pub profile: Option<String>,
    pub nucleus: bool,
    pub supervised: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle: Option<SystemTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub offline: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

impl RemoteTab {
    pub fn limited_until(&self) -> Option<SystemTime> {
        let now = SystemTime::now();
        let year = std::time::Duration::from_secs(366 * 86400);
        self.limited.filter(|reset| *reset < now + year && now < *reset + LIMIT_GRACE)
    }

    pub fn retry(&self) -> Option<&str> {
        self.retrying.as_deref().filter(|_| self.running && self.activity == Activity::Working)
    }

    pub fn stopped(&self) -> Option<&str> {
        self.error.as_deref().filter(|_| (self.running || self.failed) && self.activity == Activity::Idle)
    }

    fn cause(&self, before: &RemoteTab) -> Event {
        if self.activity == Activity::Waiting && before.activity != Activity::Waiting {
            Event::Waiting
        } else {
            self.event.unwrap_or(Event::Finished)
        }
    }

    pub fn alert(&self, before: &RemoteTab) -> Option<String> {
        if self.muted {
            None
        } else if self.activity == Activity::Waiting && before.activity != Activity::Waiting {
            Some("is waiting for input".into())
        } else if self.attention && (!before.attention || self.error.is_some() && before.error.is_none()) {
            Some(self.notice.clone().unwrap_or_else(|| "finished".into()))
        } else {
            None
        }
    }
}

impl Catalog {
    pub fn keep_awake_request(&self) -> Option<Request> {
        self.keep_awake.filter(|_| self.control).map(|enabled| Request::SetKeepAwake { enabled: !enabled })
    }

    pub fn launchers(&self, workspace: &str) -> impl Iterator<Item = &RemoteLauncher> {
        let own = self.workspaces.iter().find(|item| item.name == workspace).and_then(|item| item.agents.as_ref());
        let shared = self.launchers.iter().filter(move |launcher| own.is_none() || !launcher.agent);
        own.into_iter().flatten().chain(shared)
    }

    pub fn tab(&self, id: &str) -> Option<&RemoteTab> {
        self.tabs.iter().find(|tab| tab.id == id).or_else(|| {
            self.workspaces
                .iter()
                .filter_map(|workspace| workspace.nucleus.as_ref()?.tab.as_ref())
                .find(|tab| tab.id == id)
        })
    }
}

impl Default for RemoteTab {
    fn default() -> Self {
        RemoteTab {
            id: String::new(),
            title: String::new(),
            kind: Kind::Shell,
            agent: None,
            program: None,
            activity: Activity::Idle,
            attention: false,
            running: true,
            failed: false,
            color: None,
            project: String::new(),
            workspace: String::new(),
            cwd: None,
            branch: None,
            worktree: None,
            notice: None,
            event: None,
            muted: false,
            changes: None,
            info: None,
            panel: false,
            limited: None,
            retrying: None,
            error: None,
            chat: false,
            profile: None,
            nucleus: false,
            supervised: false,
            parent: None,
            idle: None,
            computer: None,
            offline: false,
            cut: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    User,
    Tool,
    #[default]
    #[serde(other)]
    Assistant,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatTaskKind {
    Agent,
    Monitor,
    #[default]
    #[serde(other)]
    Shell,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ChatCall {
    pub name: String,
    pub detail: String,
    pub server: Option<String>,
    pub count: usize,
    pub done: usize,
    pub result: Option<String>,
    pub failed: bool,
    pub added: usize,
    pub removed: usize,
    pub diff: Vec<String>,
    pub input: String,
    pub output: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ChatTask {
    pub id: String,
    pub kind: ChatTaskKind,
    pub label: String,
    pub detail: String,
    pub output: String,
    pub status: Option<String>,
    pub at: Option<u64>,
    pub owner: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ChatPicture {
    pub format: String,
    pub data: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
    pub call: Option<ChatCall>,
    pub at: Option<u64>,
    pub took: Option<u64>,
    pub images: Vec<ChatPicture>,
    pub error: bool,
    pub task: Option<ChatTask>,
    pub resets: Option<u64>,
    pub output: String,
    pub thought: Option<String>,
    #[serde(skip)]
    pub missing: bool,
    #[serde(skip_serializing_if = "unmarked")]
    pub mark: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ChatLink {
    pub token: String,
    pub url: Option<String>,
    pub path: Option<String>,
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteSubagent {
    pub id: String,
    pub description: String,
    pub kind: String,
    pub latest: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AgentChat {
    pub id: String,
    pub start: usize,
    pub messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteChat {
    pub start: usize,
    pub messages: Option<Vec<ChatMessage>>,
    pub links: Option<Vec<ChatLink>>,
    pub changed: Option<Vec<String>>,
    pub subagents: Option<Vec<RemoteSubagent>>,
    pub nested: Option<Vec<ChatTask>>,
    pub agent: Option<AgentChat>,
    pub waiting: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reactions: Option<Vec<crate::react::Kept>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteProject {
    pub path: String,
    pub name: String,
    pub color: Option<ItemColor>,
    pub workspace: String,
    pub muted: bool,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<DiffStat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub offline: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shut: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteWorkspace {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub name: String,
    pub open: bool,
    pub muted: bool,
    pub nucleus: Option<RemoteNucleus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<RemoteLauncher>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shelved: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteNucleus {
    pub tab: Option<RemoteTab>,
    pub profile: Option<String>,
    pub starting: bool,
    pub off: bool,
    pub notes: Vec<RemoteNote>,
    pub hidden: Vec<RemoteNote>,
    pub reviews: Vec<RemoteReview>,
    pub ideas: Option<Vec<RemoteIdea>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteIdea {
    pub id: String,
    pub title: String,
    pub text: String,
    pub summary: String,
    pub tab: Option<String>,
    pub status: crate::ideas::Status,
    pub color: Option<ItemColor>,
    pub note: Option<String>,
    pub hidden: bool,
    pub parked: bool,
    pub parent: Option<String>,
    pub log: Vec<crate::ideas::Entry>,
    pub check: Option<RemoteCheck>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub same: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteNote {
    pub name: String,
    pub title: String,
    pub text: String,
    pub tab: Option<String>,
    pub changes: Option<String>,
    pub left: bool,
    pub pinned: bool,
    pub color: Option<ItemColor>,
    pub folded: bool,
    pub groups: std::collections::BTreeMap<String, bool>,
    pub position: Option<[f32; 2]>,
    pub checks: Vec<RemoteCheck>,
    pub latest: Option<String>,
    pub decides: Option<u64>,
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub same: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteCheck {
    pub item: String,
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteReview {
    pub id: u64,
    pub project: String,
    pub from: String,
    pub note: String,
    pub options: Vec<String>,
    pub files: Option<Vec<RemoteChange>>,
    pub scope: Option<Vec<String>>,
    pub checks: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteLauncher {
    pub name: String,
    pub agent: bool,
    pub command: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Catalog {
    pub tabs: Vec<RemoteTab>,
    pub projects: Vec<RemoteProject>,
    pub workspaces: Vec<RemoteWorkspace>,
    pub launchers: Vec<RemoteLauncher>,
    pub control: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_awake: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notices: Option<Vec<RemoteNotice>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<UsageRow>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
}

trait Listed: Clone + PartialEq {
    fn name(&self) -> &str;
    fn stub(&self) -> Self;
    fn same(&self) -> bool;
}

impl Listed for RemoteIdea {
    fn name(&self) -> &str {
        &self.id
    }

    fn stub(&self) -> Self {
        RemoteIdea { id: self.id.clone(), same: true, ..Default::default() }
    }

    fn same(&self) -> bool {
        self.same
    }
}

impl Listed for RemoteNote {
    fn name(&self) -> &str {
        &self.name
    }

    fn stub(&self) -> Self {
        RemoteNote { name: self.name.clone(), same: true, ..Default::default() }
    }

    fn same(&self) -> bool {
        self.same
    }
}

fn by_name<T: Listed>(list: &[T]) -> HashMap<&str, &T> {
    list.iter().map(|item| (item.name(), item)).collect()
}

fn shorten<T: Listed>(list: &mut [T], sent: &[T]) {
    let sent = by_name(sent);
    for item in list {
        if sent.get(item.name()).is_some_and(|sent| **sent == *item) {
            *item = item.stub();
        }
    }
}

fn restore<T: Listed>(list: &mut [T], known: &[T]) {
    let known = by_name(known);
    for item in list.iter_mut().filter(|item| item.same()) {
        if let Some(known) = known.get(item.name()) {
            *item = (*known).clone();
        }
    }
}

impl Catalog {
    pub fn shut(&self) -> bool {
        *self == Catalog::default()
    }

    pub fn offers(&self, project: &str) -> bool {
        self.projects.iter().any(|known| known.path == project && known.computer.is_none() && !known.name.is_empty())
    }

    pub fn shelf_of(&self, project: &str) -> Option<&str> {
        let holds = |workspace: &&RemoteWorkspace| workspace.shelved.iter().any(|path| path == project);
        let shelf = self.workspaces.iter().find(holds).filter(|_| !self.offers(project));
        shelf.map(|workspace| workspace.name.as_str())
    }

    pub fn runs(&self, tab: &str) -> bool {
        self.tabs.iter().any(|known| known.id == tab && known.computer.is_none())
    }

    pub fn since(&self, sent: &Catalog) -> Catalog {
        let mut short = self.clone();
        short.each_nucleus(sent, |nucleus, sent| {
            shorten(&mut nucleus.notes, &sent.notes);
            shorten(&mut nucleus.hidden, &sent.hidden);
            if let (Some(ideas), Some(sent)) = (&mut nucleus.ideas, &sent.ideas) {
                shorten(ideas, sent);
            }
        });
        short
    }

    pub fn complete(&mut self, known: &Catalog) {
        self.each_nucleus(known, |nucleus, known| {
            restore(&mut nucleus.notes, &known.notes);
            restore(&mut nucleus.hidden, &known.hidden);
            if let (Some(ideas), Some(known)) = (&mut nucleus.ideas, &known.ideas) {
                restore(ideas, known);
            }
        });
    }

    fn each_nucleus(&mut self, other: &Catalog, change: impl Fn(&mut RemoteNucleus, &RemoteNucleus)) {
        for workspace in &mut self.workspaces {
            let other = other.workspaces.iter().find(|other| other.id == workspace.id);
            if let (Some(nucleus), Some(other)) =
                (&mut workspace.nucleus, other.and_then(|other| other.nucleus.as_ref()))
            {
                change(nucleus, other);
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteNotice {
    pub id: String,
    pub title: String,
    pub body: String,
    pub tab: String,
    pub idea: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "Event::known")]
    pub event: Option<Event>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub id: String,
    pub tab: String,
    pub title: String,
    pub text: String,
    pub notice: bool,
    pub event: Event,
}

pub fn alerts(previous: &Catalog, catalog: &Catalog, tells: impl Fn(&str) -> bool) -> Vec<Alert> {
    let mut found = Vec::new();
    for tab in catalog.tabs.iter().filter(|tab| tab.computer.is_none() || !tells(&tab.id)) {
        let Some(before) = previous.tabs.iter().find(|old| old.id == tab.id) else { continue };
        if catalog.notices.is_some() && (tab.nucleus || tab.supervised) {
            continue;
        }
        let Some(text) = tab.alert(before) else { continue };
        let title = if tab.nucleus { "Nucleus".to_string() } else { tab.title.clone() };
        found.push(Alert {
            id: tab.id.clone(),
            tab: tab.id.clone(),
            title,
            text,
            notice: false,
            event: tab.cause(before),
        });
    }
    let known: Vec<&str> = previous.notices.iter().flatten().map(|notice| notice.id.as_str()).collect();
    for notice in catalog.notices.iter().flatten().filter(|notice| !known.contains(&notice.id.as_str())) {
        found.push(Alert {
            id: notice.id.clone(),
            tab: notice.tab.clone(),
            title: notice.title.clone(),
            text: notice.body.clone(),
            notice: true,
            event: notice.event.unwrap_or(Event::Waiting),
        });
    }
    found
}

pub type Held = (usize, usize, u64);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello(Hello),
    Catalog(Catalog),
    Watch {
        tab: String,
    },
    Unwatch {
        tab: String,
    },
    Resize {
        tab: String,
        cols: u16,
        rows: u16,
        #[serde(default)]
        used: bool,
    },
    Hide {
        tab: String,
    },
    Clear {
        tab: String,
    },
    Open {
        project: String,
        launcher: String,
        #[serde(default)]
        workspace: String,
        #[serde(default)]
        panel: bool,
    },
    Opened {
        tab: String,
    },
    NotOpened {
        reason: String,
    },
    Stop {
        tab: String,
        reason: Stop,
    },
    Seen {
        tab: String,
    },
    Read {
        bytes: usize,
    },
    Request {
        id: u64,
        request: Request,
    },
    Sending {
        id: u64,
        size: u64,
    },
    Sent {
        id: u64,
    },
    Response {
        id: u64,
        response: Response,
    },
    Unpair,
    Approved,
    Ping,
    ChatWatch {
        tab: String,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        have: Option<Vec<Held>>,
    },
    Chat {
        tab: String,
        chat: Box<RemoteChat>,
    },
    Waiting {
        tab: String,
        texts: Vec<String>,
    },
    Network(super::network::Gossip),
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    History,
    OwnHistory,
    SetKeepAwake {
        enabled: bool,
    },
    Resume {
        conversation: String,
    },
    Folders {
        path: String,
    },
    AddProject {
        path: String,
        workspace: Option<String>,
    },
    OpenWorkspace {
        workspace: String,
    },
    RenameWorkspace {
        workspace: String,
        name: String,
    },
    MuteWorkspace {
        workspace: String,
        muted: bool,
    },
    Files {
        project: String,
        folder: String,
    },
    File {
        project: String,
        path: String,
    },
    Changes {
        project: String,
    },
    Diff {
        project: String,
        path: String,
        commit: Option<String>,
    },
    Log {
        project: String,
    },
    Commit {
        project: String,
        hash: String,
    },
    Branches {
        project: String,
    },
    Tree {
        project: String,
    },
    Download {
        project: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<(u64, u64)>,
    },
    Upload {
        project: String,
        folder: String,
        name: String,
        size: u64,
    },
    Attach {
        tab: String,
        name: String,
        size: u64,
    },
    Query {
        project: String,
        query: serde_json::Value,
    },
    Act {
        project: String,
        action: Action,
    },
    Tab {
        tab: String,
        action: TabAction,
    },
    Nucleus {
        workspace: String,
        action: NucleusAction,
    },
    Command {
        from: String,
        #[serde(default)]
        led: bool,
        args: Vec<String>,
    },
    Run {
        project: String,
        command: String,
    },
    Idea {
        tab: String,
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<crate::kept::Attached>,
    },
    Post {
        id: String,
        post: Post,
    },
    Step {
        step: Step,
    },
    Fetch {
        path: String,
    },
    Put {
        name: String,
        size: u64,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Step {
    Look {
        path: String,
        base: String,
    },
    Box {
        path: String,
    },
    Put {
        from: String,
        name: String,
        folder: bool,
        path: String,
        base: String,
        #[serde(default)]
        open: bool,
    },
    Task {
        tab: String,
    },
    Repository {
        project: Option<String>,
        root: String,
    },
    Pack {
        tab: String,
        known: Vec<String>,
        unlike: Option<String>,
        limit: Option<u64>,
        halts: bool,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Post {
    News {
        workspace: String,
        news: Box<News>,
    },
    Tell {
        tab: String,
        line: String,
        #[serde(default)]
        home: Option<String>,
    },
    Idea {
        tab: String,
        args: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<crate::kept::Attached>,
    },
    Stop {
        tab: String,
        line: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct News {
    pub subject: String,
    pub title: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
    pub asks: bool,
    pub decides: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Turn {
    pub text: String,
    pub summary: String,
    pub start: u64,
    pub tools: Vec<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum NucleusAction {
    TurnOn {
        on: bool,
    },
    Start {
        profile: String,
    },
    Board {
        deed: Deed,
    },
    Restart {
        fresh: bool,
        #[serde(default)]
        prompt: Option<String>,
    },
    Fold {
        note: String,
        folded: bool,
    },
    Group {
        note: String,
        group: String,
        folded: bool,
    },
    Color {
        note: String,
        color: Option<ItemColor>,
    },
    Title {
        note: String,
        title: String,
    },
    Text {
        note: String,
        text: String,
    },
    Place {
        note: String,
        position: [f32; 2],
        left: bool,
    },
    Dock {
        note: String,
        left: bool,
    },
    Remove {
        note: String,
    },
    Pick {
        note: String,
        item: String,
        pick: NotePick,
    },
    Finish {
        idea: String,
    },
    IdeaEvent {
        idea: String,
        event: crate::ideas::Event,
    },
    New {
        text: String,
        position: Option<[f32; 2]>,
        left: bool,
    },
    Approve {
        review: u64,
        said: String,
    },
    StageAndApprove {
        review: u64,
        said: String,
    },
    Decline {
        review: u64,
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Deed {
    Add {
        card: String,
        title: String,
        status: crate::ideas::Status,
    },
    Move {
        idea: String,
        status: crate::ideas::Status,
    },
    Remove {
        idea: String,
    },
    Card {
        idea: String,
        shown: bool,
    },
    Assign {
        idea: String,
        tab: String,
        note: Option<String>,
    },
    Start {
        idea: String,
        project: String,
        profile: String,
        instructions: String,
    },
    Send {
        tab: String,
        text: String,
    },
    Close {
        tab: String,
    },
    Land {
        tab: String,
    },
    #[serde(other)]
    Unknown,
}

impl Deed {
    pub fn tab(&self) -> Option<&String> {
        match self {
            Deed::Assign { tab, .. } | Deed::Send { tab, .. } | Deed::Close { tab } | Deed::Land { tab } => Some(tab),
            _ => None,
        }
    }

    pub fn map_tab(mut self, name: impl FnOnce(String) -> String) -> Deed {
        if let Deed::Assign { tab, .. } | Deed::Send { tab, .. } | Deed::Close { tab } | Deed::Land { tab } = &mut self
        {
            *tab = name(std::mem::take(tab));
        }
        self
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotePick {
    Check,
    Withdraw,
    Close,
    Reopen,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    Create {
        path: String,
        folder: bool,
    },
    Rename {
        from: String,
        to: String,
    },
    Duplicate {
        path: String,
    },
    Delete {
        path: String,
    },
    Paste {
        source: String,
        from: String,
        folder: String,
        cut: bool,
    },
    Open {
        path: String,
    },
    Reveal {
        path: String,
    },
    Stage {
        paths: Vec<String>,
    },
    Unstage {
        paths: Vec<String>,
    },
    Discard {
        paths: Vec<String>,
    },
    Commit {
        message: String,
    },
    Switch {
        branch: String,
    },
    Track {
        remote: String,
    },
    Detach {
        hash: String,
    },
    Branch {
        name: String,
        at: Option<String>,
    },
    Tag {
        name: String,
        at: String,
    },
    CherryPick {
        hash: String,
    },
    Revert {
        hash: String,
    },
    Reset {
        hash: String,
        mode: Reset,
    },
    DeleteBranch {
        name: String,
    },
    DeleteTag {
        name: String,
    },
    Restore {
        hash: String,
        path: String,
    },
    RenameProject {
        name: String,
    },
    ColorProject {
        color: Option<ItemColor>,
    },
    MoveProject {
        workspace: String,
    },
    MuteProject {
        muted: bool,
    },
    CloseProject,
    Write {
        path: String,
        text: String,
    },
    Replace {
        path: String,
        request: serde_json::Value,
        hits: serde_json::Value,
    },
    #[serde(other)]
    Unknown,
}

impl Action {
    pub fn of_workspace(&self) -> bool {
        matches!(
            self,
            Action::RenameProject { .. }
                | Action::ColorProject { .. }
                | Action::MoveProject { .. }
                | Action::MuteProject { .. }
                | Action::CloseProject
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Reset {
    Soft,
    Mixed,
    Hard,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum TabAction {
    Rename {
        title: String,
    },
    Color {
        color: Option<ItemColor>,
    },
    MoveOut,
    HandOver {
        computer: String,
        #[serde(default)]
        ask: bool,
    },
    Mute {
        muted: bool,
    },
    Mode {
        mode: String,
    },
    React {
        kept: crate::react::Kept,
        on: bool,
    },
    StopSubagent,
    Close,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    History {
        conversations: Vec<RemoteConversation>,
    },
    Files {
        entries: Vec<RemoteEntry>,
    },
    File {
        text: String,
        truncated: bool,
        binary: bool,
    },
    Changes {
        branch: String,
        changes: Vec<RemoteChange>,
    },
    Diff {
        lines: Vec<RemoteLine>,
    },
    Log {
        commits: Vec<RemoteCommit>,
    },
    Commit {
        date: String,
        message: String,
        stats: String,
        changes: Vec<RemoteChange>,
    },
    Branches {
        current: String,
        branches: Vec<String>,
    },
    Tree {
        files: Vec<String>,
    },
    Attached {
        text: String,
    },
    Answer {
        value: serde_json::Value,
    },
    Done,
    Failed {
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteConversation {
    pub id: String,
    pub title: String,
    pub modified: u64,
    pub agent: String,
    pub profile: String,
    pub cwd: String,
    pub project: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteEntry {
    pub name: String,
    pub folder: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteChange {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub added: usize,
    pub removed: usize,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Added,
    Removed,
    #[default]
    #[serde(other)]
    Context,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteLine {
    pub kind: LineKind,
    pub text: String,
    pub old: Option<usize>,
    pub new: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct RemoteCommit {
    pub hash: String,
    pub parents: Vec<String>,
    pub refs: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    Behind,
    NotShared,
    #[serde(other)]
    Closed,
}

pub enum Frame {
    Message(Message),
    Feed(String, Feed),
    Input(String, Vec<u8>),
    Chunk(u64, Vec<u8>),
}

const MESSAGE: u8 = 0;
const START: u8 = 1;
const OUTPUT: u8 = 2;
const LOCAL: u8 = 3;
const SIZE: u8 = 4;
const FLUSH: u8 = 5;
const INPUT: u8 = 6;
const CHUNK: u8 = 7;

pub fn message(message: &Message) -> Vec<u8> {
    let mut frame = vec![MESSAGE];
    serde_json::to_writer(&mut frame, message).expect("messages serialize");
    frame
}

fn tagged(kind: u8, tab: &str, extra: usize) -> Vec<u8> {
    let tab = &tab.as_bytes()[..tab.len().min(255)];
    let mut frame = Vec::with_capacity(2 + tab.len() + extra);
    frame.push(kind);
    frame.push(tab.len() as u8);
    frame.extend_from_slice(tab);
    frame
}

fn size(frame: &mut Vec<u8>, cols: usize, rows: usize) {
    frame.extend_from_slice(&(cols.min(u16::MAX as usize) as u16).to_be_bytes());
    frame.extend_from_slice(&(rows.min(u16::MAX as usize) as u16).to_be_bytes());
}

pub fn feed(tab: &str, feed: &Feed) -> Vec<u8> {
    match feed {
        Feed::Start { cols, rows } => {
            let mut frame = tagged(START, tab, 4);
            size(&mut frame, *cols, *rows);
            frame
        }
        Feed::Size { cols, rows } => {
            let mut frame = tagged(SIZE, tab, 4);
            size(&mut frame, *cols, *rows);
            frame
        }
        Feed::Bytes { local, data } => {
            let mut frame = tagged(if *local { LOCAL } else { OUTPUT }, tab, data.len());
            frame.extend_from_slice(data);
            frame
        }
        Feed::Flush | Feed::Receipt(_) => tagged(FLUSH, tab, 0),
    }
}

pub fn input(tab: &str, data: &[u8]) -> Vec<u8> {
    let mut frame = tagged(INPUT, tab, data.len());
    frame.extend_from_slice(data);
    frame
}

pub fn chunk(id: u64, data: &[u8]) -> Vec<u8> {
    let mut frame = tagged(CHUNK, &id.to_string(), data.len());
    frame.extend_from_slice(data);
    frame
}

fn known(message: Message) -> Message {
    match message {
        Message::Response { id, response: Response::Unknown } => {
            Message::Response { id, response: Response::Failed { reason: "This answer needs a newer Nucli.".into() } }
        }
        message => message,
    }
}

pub fn decode(frame: &[u8]) -> Option<Frame> {
    let (&kind, rest) = frame.split_first()?;
    if kind == MESSAGE {
        return serde_json::from_slice(rest).ok().map(known).map(Frame::Message);
    }
    let (&length, rest) = rest.split_first()?;
    let tab = std::str::from_utf8(rest.get(..length as usize)?).ok()?.to_string();
    let body = &rest[length as usize..];
    let dimensions = || {
        let cols = u16::from_be_bytes([*body.first()?, *body.get(1)?]) as usize;
        let rows = u16::from_be_bytes([*body.get(2)?, *body.get(3)?]) as usize;
        Some((cols, rows))
    };
    let feed = match kind {
        START => dimensions().map(|(cols, rows)| Feed::Start { cols, rows })?,
        SIZE => dimensions().map(|(cols, rows)| Feed::Size { cols, rows })?,
        OUTPUT => Feed::Bytes { local: false, data: body.to_vec() },
        LOCAL => Feed::Bytes { local: true, data: body.to_vec() },
        FLUSH => Feed::Flush,
        INPUT => return Some(Frame::Input(tab, body.to_vec())),
        CHUNK => return Some(Frame::Chunk(tab.parse().ok()?, body.to_vec())),
        _ => return None,
    };
    Some(Frame::Feed(tab, feed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chips::UsageState;

    #[test]
    fn a_catalog_names_what_stayed_the_same_and_comes_back_whole() {
        let idea = |id: &str, text: &str| RemoteIdea { id: id.into(), text: text.into(), ..Default::default() };
        let note = |name: &str, text: &str| RemoteNote { name: name.into(), text: text.into(), ..Default::default() };
        let catalog = |ideas: Vec<RemoteIdea>, notes: Vec<RemoteNote>, hidden: Vec<RemoteNote>| Catalog {
            workspaces: vec![RemoteWorkspace {
                id: "garden".into(),
                nucleus: Some(RemoteNucleus { ideas: Some(ideas), notes, hidden, ..Default::default() }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let long = "Rake the beds. ".repeat(1000);
        let before = catalog(vec![idea("a", &long), idea("b", &long)], vec![note("plan", &long)], vec![]);
        let after = catalog(
            vec![idea("c", "New"), idea("b", &long), idea("a", "Done")],
            vec![note("plan", &long)],
            vec![note("b", "Hidden")],
        );
        let short = after.since(&before);
        let bytes = serde_json::to_vec(&short).unwrap();
        assert!(bytes.len() < 2000, "{}", bytes.len());
        let mut read: Catalog = serde_json::from_slice(&bytes).unwrap();
        read.complete(&before);
        assert_eq!(read, after);
        let mut whole = after.since(&Catalog::default());
        assert_eq!(whole, after);
        whole.complete(&before);
        assert_eq!(whole, after);
    }

    #[test]
    fn a_tab_names_its_parent_only_when_it_has_one() {
        let plain = serde_json::to_value(RemoteTab::default()).unwrap();
        assert!(plain.get("parent").is_none());
        let child = RemoteTab {
            parent: Some("p1".into()),
            retrying: Some("retrying 8/10: no connection".into()),
            running: true,
            activity: Activity::Working,
            ..Default::default()
        };
        let json = serde_json::to_string(&child).unwrap();
        let read: RemoteTab = serde_json::from_str(&json).unwrap();
        assert_eq!((read.parent.as_deref(), read.retry()), (Some("p1"), Some("retrying 8/10: no connection")));
        assert_eq!(RemoteTab { activity: Activity::Idle, ..read }.retry(), None);
        let older: RemoteTab = serde_json::from_str(r#"{"id":"a","title":"t"}"#).unwrap();
        assert_eq!((older.parent, older.retrying), (None, None));
    }

    #[test]
    fn keep_awake_requires_a_supported_catalog_with_control() {
        let older: Catalog = serde_json::from_str(r#"{"control":true}"#).unwrap();
        assert_eq!(older.keep_awake, None);
        assert_eq!(older.keep_awake_request(), None);
        assert_eq!(Catalog::default().keep_awake_request(), None);
        for enabled in [false, true] {
            let view = Catalog { keep_awake: Some(enabled), ..Default::default() };
            assert_eq!(view.keep_awake_request(), None);
            let control = Catalog { control: true, ..view };
            assert_eq!(control.keep_awake_request(), Some(Request::SetKeepAwake { enabled: !enabled }));
        }
    }

    #[test]
    fn frames_round_trip() {
        let hello = Message::Hello(Hello {
            name: "mac".into(),
            os: "macos".into(),
            version: "2".into(),
            port: 7,
            protocol: PROTOCOL,
            fast_heartbeat: true,
            ..Default::default()
        });
        assert!(matches!(decode(&message(&hello)), Some(Frame::Message(decoded)) if decoded == hello));
        let catalog = Message::Catalog(Catalog { tabs: vec![RemoteTab::default()], ..Default::default() });
        assert!(matches!(decode(&message(&catalog)), Some(Frame::Message(decoded)) if decoded == catalog));
        let request = Message::Request {
            id: 7,
            request: Request::Diff { project: "/p".into(), path: "a.rs".into(), commit: None },
        };
        assert!(matches!(decode(&message(&request)), Some(Frame::Message(decoded)) if decoded == request));
        let act = Message::Request {
            id: 8,
            request: Request::Act {
                project: "/p".into(),
                action: Action::Reset { hash: "abc".into(), mode: Reset::Hard },
            },
        };
        assert!(matches!(decode(&message(&act)), Some(Frame::Message(decoded)) if decoded == act));
        let tab = Message::Request {
            id: 9,
            request: Request::Tab { tab: "t".into(), action: TabAction::Color { color: Some(ItemColor::Teal) } },
        };
        assert!(matches!(decode(&message(&tab)), Some(Frame::Message(decoded)) if decoded == tab));
        let lines = vec![RemoteLine { kind: LineKind::Added, text: "x".into(), old: None, new: Some(1) }];
        let response = Message::Response { id: 7, response: Response::Diff { lines } };
        assert!(matches!(decode(&message(&response)), Some(Frame::Message(decoded)) if decoded == response));
        let start = feed("tab", &Feed::Start { cols: 80, rows: 24 });
        assert!(matches!(decode(&start), Some(Frame::Feed(tab, Feed::Start { cols: 80, rows: 24 })) if tab == "tab"));
        let bytes = feed("t", &Feed::Bytes { local: true, data: b"hi".to_vec() });
        assert!(matches!(decode(&bytes), Some(Frame::Feed(_, Feed::Bytes { local: true, data })) if data == b"hi"));
        assert!(matches!(decode(&input("t", b"ls\r")), Some(Frame::Input(tab, data)) if tab == "t" && data == b"ls\r"));
        assert!(matches!(decode(&chunk(42, b"\x00\xff")), Some(Frame::Chunk(42, data)) if data == b"\x00\xff"));
    }

    #[test]
    fn chats_round_trip_and_fall_back() {
        let message = ChatMessage {
            role: ChatRole::User,
            text: "!ls".into(),
            output: "a.rs\nb.rs".into(),
            call: Some(ChatCall { name: "Edit".into(), diff: vec!["+a".into()], ..Default::default() }),
            at: Some(1700000000000),
            images: vec![ChatPicture { format: "png".into(), data: "AAAA".into(), width: 2, height: 3 }],
            task: Some(ChatTask { kind: ChatTaskKind::Monitor, ..Default::default() }),
            ..Default::default()
        };
        let chat = Message::Chat {
            tab: "t".into(),
            chat: Box::new(RemoteChat {
                start: 4,
                messages: Some(vec![message]),
                links: Some(vec![ChatLink {
                    token: "a.rs:3".into(),
                    path: Some("/p/a.rs".into()),
                    line: Some(3),
                    folder: None,
                    url: None,
                }]),
                agent: Some(AgentChat { id: "a1".into(), ..Default::default() }),
                ..Default::default()
            }),
        };
        assert!(matches!(decode(&self::message(&chat)), Some(Frame::Message(decoded)) if decoded == chat));
        let watch = Message::ChatWatch {
            tab: "t".into(),
            agent: None,
            from: Some(3),
            have: Some(vec![(3, 32, u64::MAX), (35, 1, 7)]),
        };
        assert!(matches!(decode(&self::message(&watch)), Some(Frame::Message(decoded)) if decoded == watch));
        let newer = br#"{"type":"chat","tab":"t","chat":{"messages":[{"role":"narrator","task":{"kind":"robot"}}]}}"#;
        let Some(Frame::Message(Message::Chat { chat, .. })) = decode(&[b"\x00".as_slice(), newer].concat()) else {
            panic!("dropped a newer chat")
        };
        let messages = chat.messages.unwrap_or_default();
        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[0].task.as_ref().map(|task| task.kind), Some(ChatTaskKind::Shell));
        let older: RemoteTab = serde_json::from_str(r#"{"id":"t","kind":"agent"}"#).unwrap();
        assert!(!older.chat);
    }

    #[test]
    fn nucleus_travels_and_falls_back() {
        let nucleus = RemoteNucleus {
            tab: Some(RemoteTab { id: "n".into(), nucleus: true, ..Default::default() }),
            profile: Some("Claude".into()),
            notes: vec![RemoteNote {
                name: "plan".into(),
                text: "- [ ] ship".into(),
                checks: vec![RemoteCheck { item: "ship".into(), reason: None }],
                ..Default::default()
            }],
            reviews: vec![RemoteReview { id: 3, files: Some(Vec::new()), ..Default::default() }],
            ..Default::default()
        };
        let catalog = Catalog {
            workspaces: vec![RemoteWorkspace { name: "w".into(), nucleus: Some(nucleus), ..Default::default() }],
            ..Default::default()
        };
        let message = Message::Catalog(catalog.clone());
        assert!(matches!(decode(&self::message(&message)), Some(Frame::Message(decoded)) if decoded == message));
        assert!(catalog.tab("n").is_some_and(|tab| tab.nucleus));
        let pick = Request::Nucleus {
            workspace: "w".into(),
            action: NucleusAction::Pick { note: "plan".into(), item: "ship".into(), pick: NotePick::Check },
        };
        let message = Message::Request { id: 2, request: pick };
        assert!(matches!(decode(&self::message(&message)), Some(Frame::Message(decoded)) if decoded == message));
        let newer: Request =
            serde_json::from_str(r#"{"kind":"nucleus","workspace":"w","action":{"do":"dance"}}"#).unwrap();
        assert!(matches!(newer, Request::Nucleus { action: NucleusAction::Unknown, .. }));
        let picked: NucleusAction =
            serde_json::from_str(r#"{"do":"pick","note":"n","item":"i","pick":"later"}"#).unwrap();
        assert!(matches!(picked, NucleusAction::Pick { pick: NotePick::Unknown, .. }));
        let older: RemoteWorkspace = serde_json::from_str(r#"{"name":"w","open":true}"#).unwrap();
        assert!(older.nucleus.is_none());
    }

    #[test]
    fn a_catalog_carries_usage_rows() {
        let row = UsageRow { name: "Work".into(), state: UsageState::Fresh, ..Default::default() };
        let catalog = Catalog { usage: vec![row], ..Default::default() };
        let text = serde_json::to_string(&catalog).unwrap();
        assert_eq!(serde_json::from_str::<Catalog>(&text).unwrap(), catalog);
        assert!(serde_json::from_str::<Catalog>("{}").unwrap().usage.is_empty());
        let later: UsageRow = serde_json::from_str(r#"{"state":"something_new"}"#).unwrap();
        assert_eq!(later.state, UsageState::NotReported);
    }

    #[test]
    fn a_workspace_can_offer_its_own_agents() {
        let launcher = |name: &str, agent| RemoteLauncher { name: name.into(), agent, ..Default::default() };
        let own = RemoteWorkspace { name: "own".into(), agents: Some(vec![launcher("b", true)]), ..Default::default() };
        let catalog = Catalog {
            launchers: vec![launcher("a", true), launcher("b", true), launcher("sh", false)],
            workspaces: vec![own, RemoteWorkspace { name: "plain".into(), ..Default::default() }],
            ..Default::default()
        };
        let names = |workspace| catalog.launchers(workspace).map(|item| item.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("own"), ["b", "sh"]);
        assert_eq!(names("plain"), ["a", "b", "sh"]);
    }

    #[test]
    fn review_scope_and_explicit_staging_round_trip() {
        let older: RemoteReview = serde_json::from_str(r#"{"id":3}"#).unwrap();
        assert_eq!(older.scope, None);
        assert!(older.checks.is_empty());
        let review =
            RemoteReview { scope: Some(vec!["src".into()]), checks: vec!["Unit tests passed".into()], ..older };
        assert_eq!(serde_json::from_str::<RemoteReview>(&serde_json::to_string(&review).unwrap()).unwrap(), review);
        let stage = NucleusAction::StageAndApprove { review: 3, said: "continue".into() };
        assert_eq!(serde_json::from_str::<NucleusAction>(&serde_json::to_string(&stage).unwrap()).unwrap(), stage);
    }

    #[test]
    fn a_host_that_decides_replaces_the_alerts_of_its_nucleus_and_supervised_tabs() {
        let tab = |id: &str, supervised: bool, activity| RemoteTab {
            id: id.into(),
            supervised,
            activity,
            ..Default::default()
        };
        let before = Catalog {
            tabs: vec![tab("own", false, Activity::Idle), tab("sup", true, Activity::Idle)],
            notices: Some(vec![]),
            ..Default::default()
        };
        let notice = RemoteNotice {
            id: "q".into(),
            title: "Work - Nucleus".into(),
            body: "Question".into(),
            tab: "sup".into(),
            idea: None,
            event: Some(Event::Waiting),
        };
        let after = Catalog {
            tabs: vec![tab("own", false, Activity::Waiting), tab("sup", true, Activity::Waiting)],
            notices: Some(vec![notice.clone()]),
            ..Default::default()
        };
        let found = alerts(&before, &after, |_| false);
        assert_eq!(found.iter().map(|alert| alert.id.as_str()).collect::<Vec<_>>(), ["own", "q"]);
        assert!(alerts(&after, &after, |_| false).is_empty());
        let older = Catalog { notices: None, ..after.clone() };
        let found = alerts(&Catalog { notices: None, ..before }, &older, |_| false);
        assert_eq!(found.iter().map(|alert| alert.id.as_str()).collect::<Vec<_>>(), ["own", "sup"]);
    }

    #[test]
    fn a_tab_passed_on_by_another_computer_is_told_once() {
        let passed = |activity| Catalog {
            tabs: vec![RemoteTab { id: "rake".into(), computer: Some("shed".into()), activity, ..Default::default() }],
            ..Default::default()
        };
        let (before, after) = (passed(Activity::Idle), passed(Activity::Waiting));
        let mut shed = after.clone();
        shed.tabs[0].computer = None;
        assert!(shed.runs("rake") && !after.runs("rake"));
        assert!(alerts(&before, &after, |tab| shed.runs(tab)).is_empty());
        assert_eq!(alerts(&before, &after, |tab| after.runs(tab)).len(), 1);
    }

    #[test]
    fn alerts_when_a_tab_starts_waiting_or_finishes() {
        let idle = RemoteTab::default();
        let waiting = RemoteTab { activity: Activity::Waiting, ..Default::default() };
        let done = RemoteTab { attention: true, notice: Some("Claude finished".into()), ..Default::default() };
        assert_eq!(waiting.alert(&idle).as_deref(), Some("is waiting for input"));
        assert_eq!(waiting.alert(&waiting), None);
        assert_eq!(done.alert(&idle).as_deref(), Some("Claude finished"));
        assert_eq!(done.alert(&done), None);
        assert_eq!((waiting.cause(&idle), done.cause(&idle)), (Event::Waiting, Event::Finished));
        let bell = RemoteTab { event: Some(Event::Bell), ..done.clone() };
        assert_eq!(bell.cause(&idle), Event::Bell);
        let failed = RemoteTab { error: Some("529 Overloaded".into()), event: Some(Event::Failed), ..done.clone() };
        assert!(failed.alert(&done).is_some() && failed.alert(&failed).is_none());
        assert_eq!((failed.cause(&done), failed.stopped()), (Event::Failed, Some("529 Overloaded")));
        assert_eq!(RemoteTab { activity: Activity::Working, ..failed }.stopped(), None);
        let newer: RemoteTab = serde_json::from_str(r#"{"id":"a","event":"danced"}"#).unwrap();
        assert_eq!((newer.id.as_str(), newer.event), ("a", None));
        assert_eq!(RemoteTab { muted: true, ..waiting.clone() }.alert(&idle), None);
        let message =
            Message::Request { id: 1, request: Request::MuteWorkspace { workspace: "w".into(), muted: true } };
        assert!(matches!(decode(&self::message(&message)), Some(Frame::Message(decoded)) if decoded == message));
    }

    #[test]
    fn names_the_side_to_update() {
        let peer = |os: &str, protocol| Hello { os: os.into(), version: "2.0".into(), protocol, ..Default::default() };
        assert_eq!(peer("macos", PROTOCOL).mismatch(), None);
        assert_eq!(peer("macos", PROTOCOL - 1).mismatch().as_deref(), Some("older Nucli 2.0, update it"));
        assert_eq!(peer("ios", PROTOCOL + 1).mismatch().as_deref(), Some("newer Nucli Uplink 2.0, update this one"));
    }

    #[test]
    fn limited_tabs_stay_limited_until_a_minute_after_the_reset() {
        use std::time::Duration;
        let now = SystemTime::now();
        let tab = RemoteTab { limited: Some(now + Duration::from_secs(600)), ..Default::default() };
        assert_eq!(tab.limited_until(), tab.limited);
        let past = RemoteTab { limited: Some(now - Duration::from_secs(120)), ..Default::default() };
        assert_eq!(past.limited_until(), None);
        let years = RemoteTab { limited: Some(now + Duration::from_secs(3650 * 86400)), ..Default::default() };
        assert_eq!(years.limited_until(), None);
        let end = format!(r#"{{"limited":{{"secs_since_epoch":{},"nanos_since_epoch":999999999}}}}"#, i64::MAX - 1);
        if let Ok(end) = serde_json::from_str::<RemoteTab>(&end) {
            assert_eq!(end.limited_until(), None);
        }
        let older: RemoteTab = serde_json::from_str(r#"{"id":"t"}"#).unwrap();
        assert_eq!(older.limited, None);
        let catalog = Message::Catalog(Catalog { tabs: vec![tab], ..Default::default() });
        assert!(matches!(decode(&message(&catalog)), Some(Frame::Message(decoded)) if decoded == catalog));
    }

    #[test]
    fn ignores_unknown_and_broken_frames() {
        assert!(matches!(decode(b"\x00{\"type\":\"from_the_future\"}"), Some(Frame::Message(Message::Unknown))));
        assert!(decode(b"").is_none());
        assert!(decode(b"\x01\x05ab").is_none());
        assert!(decode(b"\x01\x01a\x00").is_none());
        assert!(decode(b"\x09\x01a").is_none());
        assert!(decode(b"\x00not json").is_none());
    }

    #[test]
    fn unknown_variants_from_a_newer_peer_fall_back() {
        let message = |json: &str| match decode(&[b"\x00", json.as_bytes()].concat()) {
            Some(Frame::Message(message)) => message,
            _ => panic!("dropped {json}"),
        };
        let catalog = message(
            r#"{"type":"catalog","tabs":[{"id":"t","kind":"robot","activity":"napping","color":"ultraviolet"}],"projects":[{"path":"/p","color":"ultraviolet"}]}"#,
        );
        let Message::Catalog(catalog) = catalog else { panic!("not a catalog") };
        assert_eq!(catalog.tabs[0].id, "t");
        assert_eq!(catalog.tabs[0].kind, Kind::Shell);
        assert_eq!(catalog.tabs[0].activity, Activity::Idle);
        assert_eq!(catalog.tabs[0].color, Some(ItemColor::Gray));
        assert_eq!(catalog.projects[0].color, Some(ItemColor::Gray));
        let request = |json: &str| match message(json) {
            Message::Request { id: 7, request } => request,
            other => panic!("not a request: {other:?}"),
        };
        assert_eq!(request(r#"{"type":"request","id":7,"request":{"kind":"teleport","to":"x"}}"#), Request::Unknown);
        assert_eq!(
            request(r#"{"type":"request","id":7,"request":{"kind":"act","project":"/p","action":{"do":"fly"}}}"#),
            Request::Act { project: "/p".into(), action: Action::Unknown }
        );
        assert_eq!(
            request(
                r#"{"type":"request","id":7,"request":{"kind":"act","project":"/p","action":{"do":"reset","hash":"abc","mode":"keep"}}}"#
            ),
            Request::Act { project: "/p".into(), action: Action::Reset { hash: "abc".into(), mode: Reset::Unknown } }
        );
        assert_eq!(
            request(r#"{"type":"request","id":7,"request":{"kind":"tab","tab":"t","action":{"do":"pin"}}}"#),
            Request::Tab { tab: "t".into(), action: TabAction::Unknown }
        );
        assert_eq!(
            message(r#"{"type":"response","id":7,"response":{"kind":"hologram","depth":3}}"#),
            Message::Response {
                id: 7,
                response: Response::Failed { reason: "This answer needs a newer Nucli.".into() }
            }
        );
        assert_eq!(
            message(r#"{"type":"response","id":7,"response":{"kind":"diff","lines":[{"kind":"moved","text":"x"}]}}"#),
            Message::Response {
                id: 7,
                response: Response::Diff { lines: vec![RemoteLine { text: "x".into(), ..Default::default() }] }
            }
        );
        assert_eq!(
            message(r#"{"type":"stop","tab":"t","reason":"asleep"}"#),
            Message::Stop { tab: "t".into(), reason: Stop::Closed }
        );
    }
}
