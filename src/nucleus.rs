mod conversation;
pub mod handoff;
pub mod memory;
pub mod report;
pub mod skills;
pub mod visualization;

pub use conversation::Continuity;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use gpui::{App, AppContext, Context, Entity, Global, PromptLevel, Window};

use crate::agents::{self, AgentProfile};
use crate::nucleus_tabs::{Tab, Tabs};
use crate::palette::{self, Palette};
use crate::persist::{Note, NucleusFile, SavedTab, Selected, Side, Waiting};
use crate::posts::line;
use crate::session::{Activity, Kind, Session};
use crate::settings::{Feature, NucleusSettings};
use crate::store::{self, Store, Workspace};
use crate::uplink::devices::one_line;
use crate::uplink::protocol::{News, NucleusAction};
use crate::window::WorkspaceView;
use crate::{icons, paths, settings};

#[derive(Clone, Debug, Default)]
pub struct Nucleus {
    pub shown: bool,
    pub profile: Option<String>,
    pub tab: Option<String>,
    pub saved: Option<SavedTab>,
    pub tabs: Tabs,
    pub terminal_project: Option<PathBuf>,
    pub terminal_collapsed: bool,
    pub starting: bool,
    pub off: bool,
    launch: Option<String>,
    pub continuity: Continuity,
    pub earlier: Continuity,
    pub notes: Vec<Note>,
    pub ideas: Vec<crate::ideas::Idea>,
    pub hosted: bool,
    pub reviews: Vec<crate::uplink::protocol::RemoteReview>,
}

impl Nucleus {
    pub fn from_file(file: NucleusFile) -> Nucleus {
        Nucleus {
            shown: file.shown,
            profile: file.profile,
            saved: file.tab,
            terminal_collapsed: file.terminal_collapsed,
            notes: file.notes,
            ideas: file.ideas,
            continuity: file.continuity,
            earlier: file.earlier,
            ..Default::default()
        }
    }

    pub fn watching(&self) -> Option<&String> {
        match self.tabs.active() {
            Tab::Session(id) => Some(id),
            _ => None,
        }
    }

    pub fn shown_tab(&self) -> Option<&String> {
        match self.tabs.active() {
            Tab::Chat => self.tab.as_ref(),
            Tab::Session(id) => Some(id),
            _ => None,
        }
    }

    fn report_title(&self, session: &Session) -> String {
        self.ideas
            .iter()
            .find(|idea| idea.tab.as_deref() == Some(&session.id))
            .map_or_else(|| session.display_title(), |idea| idea.title().to_string())
    }
}

pub struct Agents {
    pub own: Option<String>,
    pub allowed: Vec<AgentProfile>,
    pub default: Option<String>,
    pub models: BTreeMap<String, Vec<String>>,
}

impl Agents {
    pub fn of(workspace: &Workspace, settings: &settings::Settings) -> Agents {
        let nucleus = &settings.nucleus;
        let allowed: Vec<AgentProfile> = settings
            .offered()
            .filter(|profile| nucleus.agents.as_ref().is_none_or(|names| names.contains(&profile.id)))
            .cloned()
            .collect();
        let own = workspace.nucleus.profile.clone();
        let default = pick_default([nucleus.default_agent.as_deref(), own.as_deref()], &allowed);
        let models = nucleus
            .models
            .iter()
            .filter(|(_, models)| !models.is_empty())
            .map(|(name, models)| (name.clone(), models.clone()))
            .collect();
        Agents { own, allowed, default, models }
    }

    pub fn remembered(self, running: &AgentProfile) -> Vec<AgentProfile> {
        self.allowed.into_iter().chain([running.clone()]).collect()
    }

    pub fn default_profile(&self) -> Option<&AgentProfile> {
        self.allowed.iter().find(|profile| Some(&profile.id) == self.default.as_ref())
    }

    pub fn allows(&self, id: &str) -> bool {
        self.allowed.iter().any(|profile| profile.id == id)
    }

    pub fn names(&self) -> String {
        self.allowed.iter().map(|profile| profile.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    pub fn models_of(&self, id: &str) -> Option<&Vec<String>> {
        self.models.get(id)
    }

    pub fn tags(&self, id: &str) -> Vec<String> {
        let mut tags = Vec::new();
        if !self.allows(id) {
            tags.push("not allowed".to_string());
        }
        if self.default.as_deref() == Some(id) {
            tags.push("default".to_string());
        }
        if self.own.as_deref() == Some(id) {
            tags.push("runs the Nucleus".to_string());
        }
        if let Some(models) = self.models_of(id).filter(|_| self.allows(id)) {
            tags.push(format!("models {}", models.join(", ")));
        }
        tags
    }
}

fn pick_default(preferred: [Option<&str>; 2], allowed: &[AgentProfile]) -> Option<String> {
    preferred
        .into_iter()
        .flatten()
        .find_map(|id| allowed.iter().find(|profile| profile.id == id))
        .or(allowed.first())
        .map(|profile| profile.id.clone())
}

pub fn agents_of(workspace: &str, cx: &App) -> Option<Agents> {
    let state = store::store(cx).read(cx).workspace(workspace)?;
    Some(Agents::of(state, settings::of(cx, workspace)))
}

#[derive(Debug, PartialEq)]
enum Timer {
    Off,
    From(Instant),
    Due,
}

fn timer(
    asked: Instant,
    now: Instant,
    wait: Duration,
    waiting: bool,
    queued: bool,
    idle: bool,
    answered: Option<Instant>,
) -> Timer {
    if !waiting || answered.is_some_and(|answered| answered > asked) {
        Timer::Off
    } else if queued {
        Timer::From(now)
    } else if idle && now.duration_since(asked) >= wait {
        Timer::Due
    } else {
        Timer::From(asked)
    }
}

pub fn decides_in(session: &Session, workspace: &str, cx: &App) -> Option<Duration> {
    let asked = session.asked?;
    Some(settings::of(cx, workspace).nucleus.decide_after().saturating_sub(asked.elapsed()))
}

fn waited(wait: Duration) -> String {
    match wait.as_secs() {
        60 => "a minute".into(),
        seconds if seconds.is_multiple_of(60) => format!("{} minutes", seconds / 60),
        seconds => format!("{seconds} seconds"),
    }
}

pub fn brief(workspace: &Workspace, settings: &settings::Settings, computers: &str) -> String {
    let prompt = settings.nucleus.prompt.trim();
    let own = if prompt.is_empty() { String::new() } else { format!("\n## The user's instructions\n\n{prompt}\n") };
    format!("{}{computers}{own}", generated(workspace, &settings.nucleus))
}

fn generated(workspace: &Workspace, nucleus: &NucleusSettings) -> String {
    let path = crate::session::nucli_path()
        .map(|path| format!(" If your shell does not find `nucli`, run it by its full path: `{path}`."))
        .unwrap_or_default();
    skills::core(&workspace.name, &path, &memory::folder(&folder(&workspace.id)), nucleus)
}

pub fn folder(workspace: &str) -> PathBuf {
    paths::config_dir().join("nucleus").join(workspace)
}

pub(crate) fn prepare(
    dir: &std::path::Path,
    kind: Option<agents::AgentKind>,
    text: &str,
    nucleus: &NucleusSettings,
    profiles: &[AgentProfile],
) -> std::io::Result<()> {
    skills::write(dir, kind, text, nucleus)?;
    memory::prepare(dir, profiles)
}

pub fn enabled(workspace: &str, cx: &App) -> bool {
    settings::of(cx, workspace).nucleus.enabled
}

pub fn is_off(workspace: &Workspace, cx: &App) -> bool {
    match workspace.host {
        Some(_) => workspace.nucleus.off,
        None => !enabled(&workspace.id, cx),
    }
}

pub fn turn_on(workspace: &str, on: bool, cx: &mut App) -> Result<(), String> {
    match settings::set(Some(workspace), &["nucleus", "enabled"], on.into(), cx) {
        true => Ok(()),
        false => Err("The settings could not be saved.".into()),
    }
}

struct Asking;

impl Global for Asking {}

pub fn ask_switch(changed: settings::Switches, cx: &mut App) {
    let store = store::store(cx).read(cx);
    let (ids, names): (Vec<String>, Vec<String>) =
        store.workspaces.iter().map(|item| (item.id.clone(), one_line(&item.name))).unzip();
    let wanted = settings::switched(&changed, &ids, cx);
    let near = ids.iter().zip(&wanted).filter(|(_, wanted)| wanted.is_some()).map(|(id, _)| id);
    let window = near.chain(&store.last_workspace).find_map(|id| store.windows.get(id));
    let Some(window) = window.or_else(|| store.windows.values().next()).copied() else { return };
    if cx.has_global::<Asking>() {
        return;
    }
    let word = |on: bool| if on { "on" } else { "off" };
    let mut lines: Vec<String> =
        names.iter().zip(wanted).filter_map(|(name, on)| Some(format!("{name}: {}", word(on?)))).collect();
    if lines.is_empty() {
        lines.push("Workspaces that are not open yet".into());
    }
    let detail = format!(
        "settings.json was changed without your click:\n\n{}\n\nNucli left the switch as it was. Change it only if that was you.",
        lines.join("\n")
    );
    let title = "Turn the Nucleus on or off?";
    let asked = window.update(cx, |_, window, cx| {
        window.prompt(PromptLevel::Warning, title, Some(&detail), &["Cancel", "Change"], cx)
    });
    let Ok(answer) = asked else { return };
    cx.set_global(Asking);
    cx.spawn(async move |cx| {
        let answer = answer.await;
        cx.update(|cx| {
            cx.remove_global::<Asking>();
            if answer == Ok(1) && !settings::apply_switches(changed, cx) {
                eprintln!("settings: the switch of the Nucleus could not be saved");
            }
        });
    })
    .detach();
}

pub fn profiles(cx: &App) -> Vec<AgentProfile> {
    settings::get(cx).agents.iter().filter(|profile| profile.is_launchable()).cloned().collect()
}

pub fn offered(workspace: &str, cx: &App) -> Vec<AgentProfile> {
    settings::of(cx, workspace).offered().cloned().collect()
}

impl Store {
    pub fn nucleus_of(&self, tab: &str) -> Option<&Workspace> {
        self.every_workspace().find(|workspace| workspace.nucleus.tab.as_deref() == Some(tab))
    }

    fn start_nucleus(
        &mut self,
        workspace: &str,
        profile: AgentProfile,
        prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        crate::models::ensure(crate::models::HOUR, cx);
        let profiles = &settings::get(cx).agents;
        let computers = crate::control::computers_brief(cx);
        let enabled = enabled(workspace, cx);
        let Some(target) = self.workspace_mut(workspace).filter(|target| enabled && target.host.is_none()) else {
            return;
        };
        if target.nucleus.tab.is_some() {
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        target.nucleus.starting = true;
        target.nucleus.launch = Some(id.clone());
        target.nucleus.profile = Some(profile.id.clone());
        let saved = target.nucleus.saved.clone();
        let cut = saved.as_ref().and_then(|tab| tab.cut);
        let legacy = saved.as_ref().and_then(|tab| {
            let name = tab.profile.as_ref()?;
            Some((profiles.iter().find(|profile| &profile.id == name)?.clone(), tab.conversation.clone()?))
        });
        let remembered = Agents::of(target, settings::of(cx, workspace)).remembered(&profile);
        let mut continuity = target.nucleus.continuity.clone();
        let dir = folder(workspace);
        let text = brief(target, settings::of(cx, workspace), computers);
        let kind = profile.kind();
        let nucleus = settings::of(cx, workspace).nucleus.clone();
        let model =
            Some(settings::of(cx, workspace).nucleus.model.trim().to_string()).filter(|model| !model.is_empty());
        let workspace = workspace.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let (mut continuity, mut spec, ready) = cx.background_executor().spawn(async move {
                let launch = continuity.plan(&profile, &dir, legacy.as_ref().map(|(profile, id)| (profile, id.as_str())));
                let mut text = text;
                if launch.handoff {
                    text.push_str("\nAnother agent ran the Nucleus since: read the memory index again, and use `nucli idea tree`, `nucli notes` and `nucli tabs` to recover this workspace's current plan and tasks.\n");
                }
                let ready = prepare(&dir, kind, &text, &nucleus, &remembered);
                let mut spec = store::spec(Kind::Agent, Some(profile), None, launch.conversation, launch.resume, dir);
                spec.nucleus = true;
                spec.model = model;
                spec.prompt = prompt;
                spec.cut = cut;
                (continuity, spec, ready)
            }).await;
            let _ = this.update(cx, |store, cx| {
                if !store.workspace(&workspace).is_some_and(|target| target.nucleus.launch.as_ref() == Some(&id)) {
                    return;
                }
                if let Err(error) = ready {
                    eprintln!("nucleus folder: {error}");
                }
                spec.id = Some(id);
                let queued = store.workspace(&workspace).and_then(|target| target.nucleus.saved.clone());
                continuity.begin(spec.profile.as_ref().expect("Nucleus profile"), spec.conversation.clone(), SystemTime::now());
                let tab = store.spawn(spec, cx);
                if let Some(entity) = tab.as_ref().and_then(|id| store.sessions.get(id))
                    && let Some(saved) = &queued
                {
                    entity.update(cx, |session, _| {
                        session.name = saved.name.clone();
                        if saved.kind.is_some() {
                            session.idle_since = saved.idle.unwrap_or(SystemTime::UNIX_EPOCH);
                        }
                        session.inbox.extend_from_slice(&saved.replies);
                        session.chat.draft = saved.draft.clone().unwrap_or_default();
                        session.chat.hold(saved.waiting.clone());
                        session.chat.keep_reactions(saved.reactions.clone());
                    });
                }
                if let Some(target) = store.workspace_mut(&workspace) {
                    if tab.is_some() {
                        target.nucleus.continuity = continuity;
                        target.nucleus.saved = None;
                    }
                    target.nucleus.tab = tab;
                    target.nucleus.starting = false;
                    target.nucleus.launch = None;
                }
                store.changed(cx);
            });
        })
        .detach();
    }

    fn replace_nucleus(
        &mut self,
        workspace: &str,
        profile: Option<AgentProfile>,
        fresh: bool,
        prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.workspace_mut(workspace).filter(|target| target.host.is_none()) else { return };
        let reset = prompt.as_deref().is_some_and(conversation::resets);
        let fresh = fresh || reset;
        if target.nucleus.starting && !fresh {
            return;
        }
        let current = target.nucleus.tab.clone();
        if fresh {
            target.nucleus.earlier = Continuity::default();
            target.nucleus.continuity = Continuity::default();
        }
        if let Some(session) = current.as_ref().and_then(|id| self.sessions.get(id)).cloned() {
            let tab = session.update(cx, |session, _| {
                let tab = session.saved_tab();
                session.inbox.clear();
                tab
            });
            if let Some(target) = self.workspace_mut(workspace) {
                target.nucleus.saved = match fresh {
                    true => kept_for_fresh(tab),
                    false => Some(SavedTab { cut: None, idle: Some(SystemTime::now()), ..tab }),
                };
            }
        } else if fresh && let Some(target) = self.workspace_mut(workspace) {
            target.nucleus.saved = target.nucleus.saved.take().and_then(kept_for_fresh);
        }
        if let Some(id) = current {
            self.close_tab(&id, cx);
        }
        if let Some(profile) = profile {
            self.start_nucleus(workspace, profile, prompt.filter(|_| !reset), cx);
        } else if let Some(target) = self.workspace_mut(workspace) {
            target.nucleus.profile = None;
            target.nucleus.starting = false;
            target.nucleus.launch = None;
            self.changed(cx);
        }
    }

    fn nucleus_profile(&self, workspace: &str, cx: &App) -> Option<AgentProfile> {
        let target = self.workspace(workspace)?;
        let name = target.nucleus.profile.as_ref().or(settings::of(cx, workspace).nucleus.profile.as_ref());
        settings::get(cx).agents.iter().find(|item| Some(&item.id) == name).cloned()
    }

    pub fn wake_nucleus(&mut self, workspace: &str, text: String, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.workspace(workspace).filter(|_| enabled(workspace, cx)) else { return false };
        let session = target.nucleus.tab.as_ref().and_then(|tab| self.sessions.get(tab));
        let resets = conversation::resets(&text);
        if let Some(session) = session.filter(|session| !resets && session.read(cx).is_running()).cloned() {
            session.update(cx, |session, cx| session.hold_message(&text, cx));
        } else if target.nucleus.starting && !resets {
            let waiting = Waiting { text, at: crate::terminal::now_ms(), images: Vec::new() };
            if let Some(target) = self.workspace_mut(workspace) {
                target.nucleus.saved.get_or_insert_default().waiting.push(waiting);
            }
        } else if resets || self.nucleus_profile(workspace, cx).is_some() {
            self.restart_nucleus(workspace, false, Some(text), cx);
        } else {
            return false;
        }
        true
    }

    pub fn follow_nucleus_switch(&mut self, cx: &mut Context<Self>) {
        let (on, off): (Vec<&Workspace>, _) = self.workspaces.iter().partition(|target| enabled(&target.id, cx));
        let back: Vec<String> = on.iter().filter(|target| target.nucleus.off).map(|target| target.id.clone()).collect();
        let off: Vec<String> =
            off.iter().filter(|target| !target.nucleus.off).map(|target| target.id.clone()).collect();
        for workspace in off {
            self.stop_nucleus(&workspace, cx);
        }
        for workspace in back {
            let Some(target) = self.workspace_mut(&workspace) else { continue };
            target.nucleus.off = false;
            if !target.closed && (target.nucleus.saved.is_some() || !target.nucleus.continuity.is_empty()) {
                self.restart_nucleus(&workspace, false, None, cx);
            }
            self.changed(cx);
        }
    }

    fn stop_nucleus(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let current = self.workspace(workspace).and_then(|target| target.nucleus.tab.clone());
        let saved = current.as_ref().and_then(|id| self.sessions.get(id)).map(|session| {
            let tab = session.read(cx).saved_tab();
            SavedTab { cut: None, idle: Some(SystemTime::now()), ..tab }
        });
        if let Some(target) = self.workspace_mut(workspace) {
            target.nucleus.off = true;
            target.nucleus.starting = false;
            target.nucleus.launch = None;
            target.nucleus.saved = saved.or(target.nucleus.saved.take());
        }
        if let Some(id) = current {
            self.close_tab(&id, cx);
        }
        self.changed(cx);
    }

    pub fn restart_nucleus(&mut self, workspace: &str, fresh: bool, prompt: Option<String>, cx: &mut Context<Self>) {
        let profile = self.nucleus_profile(workspace, cx);
        if fresh || profile.is_some() || prompt.as_deref().is_some_and(conversation::resets) {
            self.replace_nucleus(workspace, profile, fresh, prompt, cx);
        }
    }

    pub fn start_fresh_nucleus(
        &mut self,
        tab: &str,
        typed: &str,
        messages: &[crate::messages::Message],
        draft: String,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.nucleus_of(tab) else { return };
        let (id, ideas) = (workspace.id.clone(), workspace.nucleus.ideas.clone());
        let name = workspace.nucleus.profile.clone();
        let Some(profile) = settings::get(cx).agents.iter().find(|item| Some(&item.id) == name.as_ref()).cloned()
        else {
            return;
        };
        let Some(session) = self.sessions.get(tab).cloned() else { return };
        let saved = session.update(cx, |session, _| SavedTab {
            name: session.name.clone(),
            replies: std::mem::take(&mut session.inbox),
            draft: unsent_draft(&session.waiting(), Some(&draft)),
            ..Default::default()
        });
        let prompt = handoff::prompt(typed, messages, &ideas);
        self.close_tab(tab, cx);
        if let Some(target) = self.workspace_mut(&id) {
            target.nucleus.earlier = std::mem::take(&mut target.nucleus.continuity).parked();
            target.nucleus.saved = Some(saved);
        }
        self.start_nucleus(&id, profile, Some(prompt), cx);
    }

    pub fn previous_nucleus(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let Some(target) = self.workspace_mut(workspace).filter(|target| target.host.is_none()) else { return };
        if target.nucleus.starting || target.nucleus.earlier.is_empty() {
            return;
        }
        let earlier = std::mem::take(&mut target.nucleus.earlier);
        target.nucleus.earlier = std::mem::replace(&mut target.nucleus.continuity, earlier).parked();
        self.restart_nucleus(workspace, false, None, cx);
    }

    pub fn restore_nucleus(&mut self, workspace: &str, cx: &mut Context<Self>) {
        if !enabled(workspace, cx) {
            return self.stop_nucleus(workspace, cx);
        }
        let Some(target) = self.workspace(workspace) else { return };
        if target.nucleus.starting || !settings::of(cx, workspace).restore_tabs {
            return;
        }
        let Some(saved) = target.nucleus.saved.as_ref() else { return };
        let name = target.nucleus.profile.as_ref().or(saved.profile.as_ref());
        if let Some(profile) = profiles(cx).into_iter().find(|item| Some(&item.id) == name) {
            self.start_nucleus(workspace, profile, None, cx);
        }
    }

    pub fn nucleus_scope(&self, tab: &str) -> Option<(agents::AgentKind, &std::path::Path)> {
        self.nucleus_of(tab)?.nucleus.continuity.scope()
    }

    pub fn remember_nucleus(
        &mut self,
        tab: &str,
        kind: agents::AgentKind,
        conversation: String,
        observed: SystemTime,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.workspaces.iter_mut().find(|target| target.nucleus.tab.as_deref() == Some(tab))
            && target.nucleus.continuity.observe(kind, conversation, observed)
        {
            self.schedule_save(cx);
        }
    }

    pub fn set_note(&mut self, workspace: &str, note: Note, cx: &mut Context<Self>) {
        if let Some(path) = &note.changes {
            self.refresh_diffstats(vec![path.clone()], cx);
        }
        let Some(target) = self.workspace_mut(workspace) else { return };
        match target.nucleus.notes.iter_mut().find(|known| known.name == note.name) {
            Some(known) => *known = note,
            None => target.nucleus.notes.push(note),
        }
        self.changed(cx);
    }

    pub fn place_note(&mut self, workspace: &str, name: &str, position: [f32; 2], side: Side, cx: &mut Context<Self>) {
        let Some(target) = self.workspace_mut(workspace) else { return };
        let notes = &mut target.nucleus.notes;
        let Some(from) = notes.iter().position(|note| note.name == name) else { return };
        let mut note = notes.remove(from);
        note.position = Some(position);
        note.side = side;
        notes.push(note);
        self.changed(cx);
    }

    pub fn remove_note(&mut self, workspace: &str, name: &str, cx: &mut Context<Self>) -> crate::ideas::Removed {
        let Some(target) = self.workspace_mut(workspace) else { return crate::ideas::Removed::Nothing };
        let nucleus = &mut target.nucleus;
        let removed = crate::ideas::remove_note(&mut nucleus.notes, &mut nucleus.ideas, name);
        self.changed(cx);
        removed
    }

    pub fn set_card(&mut self, workspace: &str, idea: &str, shown: bool, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.workspace_mut(workspace) else { return false };
        let nucleus = &mut target.nucleus;
        let changed = match shown {
            true => crate::ideas::show(&mut nucleus.notes, &mut nucleus.ideas, idea),
            false => crate::ideas::hide(&mut nucleus.notes, &mut nucleus.ideas, idea),
        };
        self.changed(cx);
        changed
    }

    pub fn tell_nucleus(&mut self, workspace: &str, line: String, cx: &mut Context<Self>) -> bool {
        let nucleus = self.workspace(workspace).and_then(|target| target.nucleus.tab.as_ref());
        if let Some(nucleus) = nucleus.and_then(|id| self.sessions.get(id)).cloned() {
            nucleus.update(cx, |nucleus, _| nucleus.inbox.push(line));
            return true;
        }
        let Some(target) = self.workspace_mut(workspace).filter(|target| target.nucleus.starting || target.nucleus.off)
        else {
            return false;
        };
        target.nucleus.saved.get_or_insert_default().replies.push(line);
        self.schedule_save(cx);
        true
    }

    pub fn owe(&mut self, id: &str, text: String, cx: &mut Context<Self>) {
        let Some(entity) = self.sessions.get(id) else { return };
        let now = Instant::now();
        entity.update(cx, |session, _| match &mut session.owed {
            Some(owed) => owed.renew(text, now),
            owed if session.supervised || session.guest.is_some() => *owed = Some(report::Owed::new(text, now)),
            _ => {}
        });
    }

    pub fn report(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        let Some(entity) = self.sessions.get(id).cloned() else { return };
        let owed = entity.update(cx, |session, _| session.owed.take());
        let session = entity.read(cx);
        if !session.led() {
            return;
        }
        let Some(workspace) = self.workspace_of(id) else { return };
        let (workspace, title) = (workspace.id.clone(), workspace.nucleus.report_title(session));
        let waiting = session.activity == Activity::Waiting;
        let asks = waiting || session.ping.is_some_and(|ping| ping.held);
        let news = News {
            subject: format!("tab {}", crate::control::short(id)),
            title,
            text: text.into(),
            tab: Some(id.into()),
            kept: owed.as_ref().and_then(|owed| owed.kept.clone()),
            turn: owed.as_ref().and_then(|owed| owed.turn.clone()),
            report: owed.map(report::Owed::report),
            asks,
            decides: waiting && !session.asks_trust(),
        };
        let (supervised, guest) = (session.supervised, session.guest.clone());
        if let Some(home) = guest.filter(|_| crate::uplink::shares_tab(self, id, cx)) {
            self.tell_home(&home, News { kept: None, ..news.clone() }, cx);
        }
        if !supervised {
            return;
        }
        if news.decides {
            entity.update(cx, |session, _| session.asked = Some(Instant::now()));
        }
        self.tell_nucleus(&workspace, line(news, None), cx);
    }

    pub fn home_workspace(&self, id: &str) -> Option<&Workspace> {
        self.home_of(id).and_then(|home| self.workspace(home)).or_else(|| self.workspace_of(id))
    }

    fn nucleus_for(&self, id: &str) -> Option<gpui::Entity<Session>> {
        let nucleus = self.home_workspace(id)?.nucleus.tab.as_ref()?;
        self.sessions.get(nucleus).cloned()
    }

    pub fn remind(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let asked: Vec<_> =
            self.sessions.values().filter(|session| session.read(cx).asked.is_some()).cloned().collect();
        for entity in asked {
            let session = entity.read(cx);
            let Some(asked) = session.asked else { continue };
            let short = crate::control::short(&session.id).to_string();
            let Some(workspace) = self.home_workspace(&session.id) else { continue };
            let Some(nucleus) = self.nucleus_for(&session.id) else { continue };
            let own = &settings::of(cx, &workspace.id).nucleus;
            let title = workspace.nucleus.report_title(session);
            let wait = own.decide_after();
            let line = format!(
                "[nucli] tab {short} ({title}): the user did not answer in {}, decide now.{}",
                waited(wait),
                skills::hint(skills::AGENT_EVENTS)
            );
            let boss = nucleus.read(cx);
            let prefix = format!("[nucli] tab {short} ");
            let decides = own.on(Feature::DecideUnanswered);
            let next = if !decides {
                Timer::Off
            } else {
                timer(
                    asked,
                    now,
                    wait,
                    session.activity == Activity::Waiting && session.exit.is_none() && !session.asks_trust(),
                    boss.inbox.iter().any(|line| line.starts_with(&prefix)),
                    boss.is_running() && boss.activity == Activity::Idle,
                    session.typed.max(boss.typed),
                )
            };
            let asked = match next {
                Timer::Off => None,
                Timer::From(at) => Some(at),
                Timer::Due => {
                    nucleus.update(cx, |nucleus, _| nucleus.inbox.push(line));
                    None
                }
            };
            entity.update(cx, |session, cx| {
                session.asked = asked;
                cx.notify();
            });
        }
    }

    fn save_waiting(&mut self, cx: &mut Context<Self>) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let waiting = self.sessions.iter().fold(0u64, |sum, (id, session)| {
            let session = session.read(cx);
            let texts: Vec<String> = session.waiting().into_iter().map(|waiting| waiting.text).collect();
            let cut = session.cut_at().is_some();
            if session.remote.is_some() || session.inbox.is_empty() && texts.is_empty() && !cut {
                return sum;
            }
            let mut hasher = DefaultHasher::new();
            (id, &session.inbox, texts, cut).hash(&mut hasher);
            sum.wrapping_add(hasher.finish())
        });
        if std::mem::replace(&mut self.waiting, waiting) != waiting {
            self.schedule_save(cx);
        }
    }

    pub(crate) fn forward_replies(&mut self, tab: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(tab).filter(|session| !session.read(cx).nucleus).cloned() else { return };
        let Some(nucleus) = self.nucleus_for(tab) else { return };
        let replies: Vec<String> = session
            .update(cx, |session, _| session.inbox.extract_if(.., |line| crate::idea_view::is_reply(line)).collect());
        if !replies.is_empty() {
            nucleus.update(cx, |nucleus, _| nucleus.inbox.extend(replies));
            self.schedule_save(cx);
        }
    }

    pub fn deliver(&mut self, cx: &mut Context<Self>) {
        self.queue_handoffs(cx);
        self.save_waiting(cx);
        let sessions: Vec<_> = self.sessions.values().cloned().collect();
        for session in sessions {
            let id = session.read(cx).id.clone();
            if session.read(cx).remote.is_some() {
                let lines = session.update(cx, |session, _| std::mem::take(&mut session.inbox));
                self.tell_there(&id, lines, cx);
                continue;
            }
            if session.read(cx).exit.is_some() {
                self.forward_replies(&id, cx);
            }
            let Some(typed) = session.update(cx, |session, cx| session.flush_inbox(cx)) else { continue };
            self.snapshot(false, cx).write();
            self.handoffs_sent(&id, &typed.join("\n"), cx);
            for text in typed.iter().filter(|line| !crate::idea_view::is_reply(line)).map(|text| report::apart(text)) {
                for line in report::headlines(&text) {
                    crate::ideas::log_message(self, &id, crate::ideas::Actor::Nucli, line, cx);
                }
            }
        }
    }
}

impl Session {
    pub(crate) fn takes_prompt(&self) -> bool {
        if self.running_agent.is_none() || !self.output_age().is_some_and(|age| age >= Duration::from_millis(1500)) {
            return false;
        }
        let lines = self.terminal.screen_lines();
        if self.asks_trust() || self.asked(&lines).is_some() {
            return false;
        }
        idea_prompt_ready(self.agent, &lines)
    }

    pub fn reset_nucleus(&self, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.nucleus || !conversation::resets(text) {
            return false;
        }
        let store = store::store(cx);
        let Some(workspace) = store.read(cx).workspace_of(&self.id).map(|target| target.id.clone()) else {
            return false;
        };
        let tab = self.id.clone();
        let remote = self.remote.is_some();
        cx.defer(move |cx| {
            if remote {
                let action = NucleusAction::Restart { fresh: true, prompt: None };
                crate::uplink::remote_actions::nucleus_action(&workspace, action, cx);
            } else {
                store.update(cx, |store, cx| {
                    if store.workspace(&workspace).is_some_and(|target| target.nucleus.tab.as_ref() == Some(&tab)) {
                        store.restart_nucleus(&workspace, true, None, cx);
                    }
                });
            }
        });
        true
    }

    pub fn reset_nucleus_from_terminal(&self, bytes: &[u8], cx: &mut Context<Self>) -> bool {
        if !self.nucleus || self.remote.is_some() || self.running_agent.is_none() || bytes != b"\r" {
            return false;
        }
        let Ok(row) = usize::try_from(self.terminal.cursor_line().line.0) else { return false };
        let lines = self.terminal.screen_lines();
        let Some(input) = lines.get(row).map(|line| line.trim_start()) else { return false };
        input.strip_prefix(['❯', '›', '>']).is_some_and(|command| self.reset_nucleus(command, cx))
    }

    fn flush_inbox(&mut self, cx: &mut Context<Self>) -> Option<Vec<String>> {
        let typing = self.typed.is_some_and(|typed| typed.elapsed() < std::time::Duration::from_secs(4));
        if self.inbox.is_empty()
            || typing
            || self.pending.is_some()
            || self.chat.holds()
            || !self.is_running()
            || self.holds_inbox()
            || self.keeps_stopped()
        {
            return None;
        }
        if self.nucleus && self.asks_cache() {
            return None;
        }
        if self.activity != Activity::Idle {
            return None;
        }
        let replied = self.inbox.iter().any(|line| crate::idea_view::is_reply(line));
        let young = self.started.elapsed().is_ok_and(|age| age < Duration::from_secs(60));
        let fresh = young && self.kind == Kind::Agent || self.nucleus && self.chat.messages.is_empty();
        let starts = self.idea_fork || fresh || replied && self.kind == Kind::Agent;
        if starts && !self.takes_prompt() || self.asked(&self.terminal.screen_lines()).is_some() {
            return None;
        }
        let mut typed = std::mem::take(&mut self.inbox);
        let stopped = std::mem::take(&mut self.stopped);
        self.told = typed.iter().map(|text| report::apart(text)).collect();
        let text = self.with_reactions(&self.told.join("\n"), cx);
        if replied {
            self.say(&text, cx);
        } else {
            self.type_message(&text, cx);
        }
        typed.retain(|line| !stopped.contains(line));
        Some(typed)
    }
}

pub(crate) fn unsent(tab: SavedTab) -> Option<SavedTab> {
    let kept = SavedTab { replies: tab.replies, draft: tab.draft, waiting: tab.waiting, ..Default::default() };
    (kept != SavedTab::default()).then_some(kept)
}

fn kept_for_fresh(saved: SavedTab) -> Option<SavedTab> {
    let draft = unsent_draft(&saved.waiting, saved.draft.as_deref());
    unsent(SavedTab { draft, waiting: Vec::new(), ..saved })
}

pub(crate) fn unsent_draft(waiting: &[crate::persist::Waiting], draft: Option<&str>) -> Option<String> {
    let texts = waiting.iter().map(|waiting| waiting.text.as_str()).chain(draft);
    let texts: Vec<&str> = texts.map(str::trim).filter(|text| !text.is_empty()).collect();
    Some(texts.join("\n\n")).filter(|text| !text.is_empty())
}

fn idea_prompt_ready(kind: Option<crate::agents::AgentKind>, lines: &[String]) -> bool {
    use crate::agents::AgentKind;
    match kind {
        Some(AgentKind::Codex) => lines.iter().any(|line| line.trim_start().starts_with('›')),
        Some(AgentKind::Claude) => {
            crate::strip::input_rows(lines).is_some() || lines.iter().any(|line| line.trim_start().starts_with('❯'))
        }
        Some(AgentKind::Pi) => crate::strip::frame(lines).is_some(),
        _ => true,
    }
}

fn update(view: &WorkspaceView, cx: &mut App, change: impl FnOnce(&mut Nucleus)) {
    let id = view.workspace.clone();
    store::store(cx).update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(&id) {
            change(&mut target.nucleus);
        }
        store.changed(cx);
    });
}

pub fn shown(view: &WorkspaceView, cx: &App) -> bool {
    view.state(cx).is_some_and(|state| state.nucleus.shown && available(state))
}

fn available(state: &Workspace) -> bool {
    state.host.is_none() || state.nucleus.hosted
}

fn hosted(view: &WorkspaceView, cx: &App) -> bool {
    view.state(cx).is_some_and(|state| state.host.is_some())
}

pub fn watch_only(view: &WorkspaceView, cx: &App) -> bool {
    hosted(view, cx) && !crate::uplink::remote_actions::control(&view.workspace, cx)
}

pub fn session(view: &WorkspaceView, cx: &App) -> Option<gpui::Entity<Session>> {
    let id = view.state(cx)?.nucleus.tab.as_ref()?;
    view.store(cx).session(id).cloned()
}

fn set_shown(view: &mut WorkspaceView, on: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.state(cx).is_none_or(|state| on && !available(state) || state.nucleus.shown == on) {
        return;
    }
    crate::settings_view::leave(view, cx);
    crate::markup::open::leave(view, cx);
    update(view, cx, |nucleus| nucleus.shown = on);
    view.focus_current(window, cx);
    if on {
        ensure(view, window, cx);
        seen(view, cx);
    }
    cx.notify();
}

pub fn show(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    set_shown(view, true, window, cx);
}

pub fn show_direct(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    set_shown(view, false, window, cx);
}

pub fn open_task(view: &mut WorkspaceView, idea: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    update(view, cx, |nucleus| nucleus.tabs.open(Tab::Board));
    show(view, window, cx);
    crate::board_view::open_task(view, idea, window, cx);
}

pub fn go_to_chat(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if shown(view, cx) {
        watch(view, None, window, cx);
    } else {
        update(view, cx, |nucleus| nucleus.tabs.open(Tab::Chat));
        show(view, window, cx);
    }
}

pub fn runs_on(state: &Workspace, cx: &App) -> Option<String> {
    let chosen = || settings::of(cx, &state.id).nucleus.profile.clone().filter(|_| state.host.is_none());
    state.nucleus.profile.clone().or_else(chosen)
}

pub fn runs_claude(workspace: &str, cx: &App) -> bool {
    let store = store::store(cx).read(cx);
    let name = store.workspace(workspace).and_then(|state| runs_on(state, cx));
    profiles(cx).iter().any(|profile| Some(&profile.id) == name.as_ref() && profile.has_cache_choice())
}

pub fn ensure(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx).filter(|state| state.nucleus.shown && state.host.is_none()) else { return };
    if state.nucleus.tab.is_some() || state.nucleus.starting || is_off(state, cx) {
        return;
    }
    let remembered = runs_on(state, cx);
    match profiles(cx).into_iter().find(|profile| Some(&profile.id) == remembered.as_ref()) {
        Some(profile) => start(view, profile, None, cx),
        None => choose(view, window, cx),
    }
}

fn start(view: &WorkspaceView, profile: AgentProfile, prompt: Option<String>, cx: &mut App) {
    let id = view.workspace.clone();
    store::store(cx).update(cx, |store, cx| store.replace_nucleus(&id, Some(profile), false, prompt, cx));
}

pub fn ask(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.state(cx).is_none_or(|state| !available(state)) || stays_off(view, window, cx) {
        return;
    }
    if shown(view, cx) && session(view, cx).is_some() {
        watch(view, None, window, cx);
        return;
    }
    if hosted(view, cx) && !session(view, cx).is_some_and(|session| session.read(cx).is_running()) {
        set_shown(view, true, window, cx);
        return;
    }
    crate::actions::prompt(view, "ask the nucleus", "", window, cx, |text, view, window, cx| {
        if text.is_empty() {
            return;
        }
        if let Some(session) = session(view, cx) {
            if session.read(cx).is_running() {
                session.update(cx, |session, cx| session.say(&text, cx));
            } else {
                let id = view.workspace.clone();
                store::store(cx).update(cx, |store, cx| store.restart_nucleus(&id, false, Some(text), cx));
                set_shown(view, true, window, cx);
            }
            return;
        }
        let remembered = view.state(cx).and_then(|state| runs_on(state, cx));
        match profiles(cx).into_iter().find(|profile| Some(&profile.id) == remembered.as_ref()) {
            Some(profile) if view.state(cx).is_some_and(|state| !state.nucleus.starting) => {
                start(view, profile, Some(text), cx);
                set_shown(view, true, window, cx);
            }
            _ => set_shown(view, true, window, cx),
        }
    });
}

pub fn choose(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if stays_off(view, window, cx) {
        return;
    }
    if hosted(view, cx) {
        choose_there(view, window, cx);
        return;
    }
    let theme = view.theme(cx);
    let profiles = offered(&view.workspace, cx);
    let remembered = view.state(cx).and_then(|state| runs_on(state, cx));
    let last = remembered.or(view.store(cx).last_agent.clone());
    let initial = profiles.iter().position(|profile| Some(&profile.id) == last.as_ref()).unwrap_or(0);
    let items = profiles
        .into_iter()
        .enumerate()
        .map(|(index, profile)| {
            let (glyph, color) = profile.icon();
            let mut item = palette::Item::new(profile.name.clone(), {
                let profile = profile.clone();
                move |view, window, cx| {
                    let id = view.workspace.clone();
                    let _ = switch(&id, &format!("id:{}", profile.id), cx);
                    view.focus_current(window, cx);
                }
            })
            .subtitle(profile.summary())
            .glyph(glyph, Some(color.color(theme.dark)))
            .detail(if index < 9 { (index + 1).to_string() } else { String::new() });
            item.digit = Some(index + 1);
            item
        })
        .collect();
    let name = view.state(cx).map(|state| state.name.clone()).unwrap_or_default();
    let palette = cx.new(|cx| {
        let mut palette = Palette::new("nucleus agent", &format!("runs the Nucleus of {name}"), items, initial, cx);
        palette.digits = true;
        palette
    });
    view.show_palette(palette, window, cx);
}

pub fn new_note(
    view: &mut WorkspaceView,
    at: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if view.state(cx).is_none_or(|state| !available(state)) || watch_only(view, cx) {
        return;
    }
    let (position, side) = match at {
        Some(at) => {
            let (position, side) = crate::nucleus_view::anchor(view, at, window);
            (Some(position), side)
        }
        None => (None, Side::Left),
    };
    crate::nucleus_view::open_note_editor(view, "New note", "", window, cx, move |text, view, window, cx| {
        if text.trim().is_empty() {
            return;
        }
        let workspace = view.workspace.clone();
        match hosted(view, cx) {
            true => {
                let action = NucleusAction::New { text, position, left: side == Side::Left };
                crate::uplink::remote_actions::nucleus_action(&workspace, action, cx);
            }
            false => add_note(&workspace, text, position, side, cx),
        }
        set_shown(view, true, window, cx);
    });
}

fn chat_session(view: &WorkspaceView, cx: &App) -> Option<Entity<Session>> {
    view.shown_tab
        .as_ref()
        .and_then(|tab| view.store(cx).session(tab))
        .filter(|session| session.read(cx).chat.capable)
        .cloned()
}

pub fn quoted(name: &str, title: &str, text: &str) -> String {
    let head = if title.is_empty() { format!("note {name}") } else { format!("note {name}: {title}") };
    if text.is_empty() { head } else { format!("{head}\n{text}") }
}

pub fn attach(view: &WorkspaceView, text: String, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if let Some(session) = chat_session(view, cx) {
        session.update(cx, |session, cx| session.quote(text, window, cx));
    }
}

pub fn attach_note(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if chat_session(view, cx).is_none() {
        return;
    }
    let theme = view.theme(cx);
    let notes: Vec<(String, String, String)> = view
        .state(cx)
        .map(|state| {
            state.nucleus.notes.iter().map(|note| (note.name.clone(), note.title.clone(), note.text.clone())).collect()
        })
        .unwrap_or_default();
    let items: Vec<_> = notes
        .into_iter()
        .enumerate()
        .map(|(index, (name, title, text))| {
            let (glyph, tint) = if name == "plan" { (icons::PLAN, theme.accent) } else { (icons::NOTE, theme.yellow) };
            let label = if title.is_empty() { name.clone() } else { format!("{name} · {title}") };
            let quote = quoted(&name, &title, &text);
            let mut item = palette::Item::new(label, move |view, window, cx| attach(view, quote.clone(), window, cx))
                .glyph(glyph, Some(tint))
                .subtitle(if index < 9 { (index + 1).to_string() } else { String::new() });
            item.digit = Some(index + 1);
            item
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("attach note", "quotes the note into the message you send", items, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn add_note(workspace: &str, text: String, position: Option<[f32; 2]>, side: Side, cx: &mut App) {
    let Some(state) = store::store(cx).read(cx).workspace(workspace) else { return };
    let name = (1..)
        .map(|number| format!("user-{number}"))
        .find(|name| state.nucleus.notes.iter().all(|note| &note.name != name))
        .unwrap_or_default();
    let note = Note { name: name.clone(), title: "your note".into(), text: text.clone(), ..Default::default() };
    store::store(cx).update(cx, |store, cx| {
        store.set_note(workspace, Note { side, position, ..note }, cx);
        store.tell_nucleus(
            workspace,
            format!("[nucli] the user added the note {name}: {text}{}", skills::hint(skills::NOTES)),
            cx,
        );
    });
}

pub fn switch(workspace: &str, profile: &str, cx: &mut App) -> Result<(), String> {
    let profile = crate::agents::find(profiles(cx).iter(), profile)
        .cloned()
        .ok_or_else(|| format!("There is no agent named {profile}."))?;
    let running = store::store(cx).read(cx).workspace(workspace).and_then(|state| state.nucleus.tab.clone());
    store::store(cx).update(cx, |store, cx| {
        let current = running.as_ref().and_then(|tab| store.session(tab)).map(|session| {
            let session = session.read(cx);
            (session.profile.as_ref() == Some(&profile.id), session.is_running())
        });
        match current {
            Some((true, true)) => {}
            Some((true, false)) => store.restart_nucleus(workspace, false, None, cx),
            _ => store.replace_nucleus(workspace, Some(profile), false, None, cx),
        }
    });
    Ok(())
}

fn choose_there(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = view.theme(cx);
    let agents = crate::uplink::remote_actions::nucleus_agents(&view.workspace, cx);
    let remembered = view.state(cx).and_then(|state| state.nucleus.profile.clone());
    let initial = agents.iter().position(|(name, _)| Some(name) == remembered.as_ref()).unwrap_or(0);
    let items = agents
        .into_iter()
        .enumerate()
        .map(|(index, (name, command))| {
            let (glyph, color) = icons::agent(&command);
            let profile = name.clone();
            let mut item = palette::Item::new(name, move |view, window, cx| {
                let action = NucleusAction::Start { profile: profile.clone() };
                crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
                view.focus_current(window, cx);
            })
            .glyph(glyph, Some(color.color(theme.dark)))
            .detail(if index < 9 { (index + 1).to_string() } else { String::new() });
            item.digit = Some(index + 1);
            item
        })
        .collect();
    let name = view.state(cx).map(|state| state.name.clone()).unwrap_or_default();
    let palette = cx.new(|cx| {
        let mut palette =
            Palette::new("nucleus agent", &format!("runs the Nucleus of {name} there"), items, initial, cx);
        palette.digits = true;
        palette
    });
    view.show_palette(palette, window, cx);
}

pub fn previous(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if stays_off(view, window, cx) {
        return;
    }
    let id = view.workspace.clone();
    store::store(cx).update(cx, |store, cx| store.previous_nucleus(&id, cx));
    set_shown(view, true, window, cx);
}

pub fn switch_on(view: &mut WorkspaceView, on: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let id = view.workspace.clone();
    if hosted(view, cx) {
        crate::uplink::remote_actions::turn_nucleus_on(&id, on, cx);
    } else if let Err(reason) = turn_on(&id, on, cx) {
        return crate::actions::alert(&id, "The Nucleus stays as it is", reason, cx);
    }
    go_to_chat(view, window, cx);
    if on {
        ensure(view, window, cx);
    }
}

pub fn toggle(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(off) = view.state(cx).filter(|state| available(state)).map(|state| is_off(state, cx)) else { return };
    if !watch_only(view, cx) {
        switch_on(view, off, window, cx);
    }
}

fn stays_off(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> bool {
    let off = view.state(cx).is_some_and(|state| is_off(state, cx));
    if off {
        set_shown(view, true, window, cx);
    }
    off
}

pub fn restart(view: &mut WorkspaceView, fresh: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if stays_off(view, window, cx) {
        return;
    }
    let id = view.workspace.clone();
    match hosted(view, cx) {
        true => crate::uplink::remote_actions::nucleus_action(&id, NucleusAction::Restart { fresh, prompt: None }, cx),
        false => store::store(cx).update(cx, |store, cx| store.restart_nucleus(&id, fresh, None, cx)),
    }
    set_shown(view, true, window, cx);
}

fn seen(view: &WorkspaceView, cx: &mut App) {
    let shown = view.state(cx).filter(|state| state.nucleus.shown).and_then(|state| state.nucleus.shown_tab().cloned());
    let Some(session) = shown.and_then(|id| view.store(cx).session(&id).cloned()) else { return };
    if session.read(cx).attention {
        session.update(cx, |session, cx| session.mark_seen(cx));
        store::store(cx).update(cx, |store, cx| store.update_badge(cx));
    }
}

pub fn watch(view: &mut WorkspaceView, tab: Option<String>, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    select_tab(view, tab.map(Tab::Session).unwrap_or_default(), window, cx);
}

pub fn select_tab(view: &mut WorkspaceView, tab: Tab, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    crate::settings_view::leave(view, cx);
    crate::markup::open::leave(view, cx);
    if let Tab::Session(id) = &tab
        && let Some(path) = view
            .state(cx)
            .and_then(|state| state.project_of(id))
            .filter(|project| project.terminals.contains(id))
            .map(|project| project.path.clone())
    {
        crate::panel::select_terminal(view, &path, id, window, cx);
        return;
    }
    update(view, cx, |nucleus| nucleus.tabs.open(tab));
    seen(view, cx);
    view.focus_current(window, cx);
}

pub fn close_tab(view: &mut WorkspaceView, tab: &Tab, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if !tab.closable() {
        return;
    }
    match tab {
        Tab::File(project, file) | Tab::Diff(project, file) => {
            crate::file_view::close_nucleus_file(view, project, file, window, cx);
        }
        _ => dismiss_tab(view, tab, window, cx),
    }
}

pub fn shift_tab(view: &WorkspaceView, tab: &Tab, to: usize, cx: &mut Context<WorkspaceView>) {
    update(view, cx, |nucleus| nucleus.tabs.shift(tab, to));
    cx.notify();
}

pub fn dismiss_tab(view: &mut WorkspaceView, tab: &Tab, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    update(view, cx, |nucleus| nucleus.tabs.close(tab));
    seen(view, cx);
    view.focus_current(window, cx);
}

pub fn open_view(
    view: &mut WorkspaceView,
    kind: crate::persist::View,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let path = if kind.list() { Default::default() } else { view.current_project_path(cx).unwrap_or_default() };
    if kind == crate::persist::View::History {
        store::store(cx).update(cx, |store, cx| store.refresh_history(cx));
    }
    select_tab(view, Tab::View(kind, path), window, cx);
}

pub fn selection(state: &Workspace, selected: Option<&Selected>) -> Option<Tab> {
    if !state.nucleus.shown || !available(state) {
        return None;
    }
    Some(match selected {
        Some(Selected::Tab(id)) if state.nucleus.tab.as_ref() != Some(id) => Tab::Session(id.clone()),
        Some(Selected::Project(path)) => Tab::Project(path.clone()),
        _ => Tab::Chat,
    })
}

pub fn reveal(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) -> bool {
    let Some(state) = view.state(cx) else { return false };
    if state.nucleus.tab.as_deref() == Some(id) {
        set_shown(view, true, window, cx);
        watch(view, None, window, cx);
        return true;
    }
    if shown(view, cx) && state.project_of(id).is_some() {
        watch(view, Some(id.to_string()), window, cx);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_conversation_gets_the_waiting_prompts_as_its_draft() {
        let waiting = |text: &str| crate::persist::Waiting { text: text.into(), ..Default::default() };
        let tab = SavedTab {
            id: "old".into(),
            draft: Some("And the roses".into()),
            replies: vec!["[nucli] tab ab: finished".into()],
            waiting: vec![waiting("Plant the beans"), waiting("Rake the leaves")],
            ..Default::default()
        };
        let kept = unsent(tab.clone()).unwrap();
        assert_eq!((kept.id.as_str(), &kept.waiting), ("", &tab.waiting));
        let fresh = kept_for_fresh(tab).unwrap();
        assert_eq!(fresh.draft.as_deref(), Some("Plant the beans\n\nRake the leaves\n\nAnd the roses"));
        assert_eq!((fresh.waiting.len(), fresh.replies.len()), (0, 1));
        assert_eq!(kept_for_fresh(SavedTab { id: "old".into(), ..Default::default() }), None);
    }

    #[test]
    fn idea_chat_waits_for_the_agent_prompt() {
        use crate::agents::AgentKind;
        let starting = ["Starting agent".to_string()];
        assert!(!idea_prompt_ready(Some(AgentKind::Codex), &starting));
        assert!(!idea_prompt_ready(Some(AgentKind::Claude), &starting));
        assert!(idea_prompt_ready(Some(AgentKind::Codex), &["› Ask Codex to do anything".into()]));
        assert!(idea_prompt_ready(Some(AgentKind::Claude), &["❯ ".into()]));
    }

    #[test]
    fn quotes_a_note_or_one_of_its_items() {
        assert_eq!(quoted("plan", "", ""), "note plan");
        assert_eq!(quoted("theme", "Dark theme", "- [ ] Parse"), "note theme: Dark theme\n- [ ] Parse");
        assert_eq!(quoted("plan", "", "Fix search"), "note plan\nFix search");
    }

    #[test]
    fn workspace_selection_stays_in_its_mode() {
        let mut workspace = Workspace::new("Work");
        let direct = Selected::Tab("direct".into());
        let agent = Selected::Tab("agent".into());
        let project = Selected::Project("/repo".into());
        workspace.selected = Some(direct.clone());
        workspace.nucleus.tab = Some("nucleus".into());
        assert_eq!(selection(&workspace, Some(&agent)), None);

        workspace.nucleus.shown = true;
        let agent_tab = selection(&workspace, Some(&agent)).unwrap();
        assert_eq!(agent_tab, Tab::Session("agent".into()));
        workspace.nucleus.tabs.open(agent_tab.clone());
        assert_eq!(workspace.nucleus.shown_tab().map(String::as_str), Some("agent"));
        assert_eq!(selection(&workspace, Some(&project)), Some(Tab::Project("/repo".into())));
        assert_eq!(selection(&workspace, Some(&Selected::Tab("nucleus".into()))), Some(Tab::Chat));
        assert_eq!(selection(&workspace, None), Some(Tab::Chat));
        assert!(workspace.nucleus.shown);

        workspace.nucleus.shown = false;
        assert_eq!(selection(&workspace, Some(&agent)), None);
        assert_eq!(workspace.selected, Some(direct));
        workspace.nucleus.shown = true;
        assert_eq!(workspace.nucleus.tabs.active(), &agent_tab);
    }

    #[test]
    fn keeps_the_nucleus_between_launches() {
        let file = NucleusFile {
            shown: true,
            profile: Some("claude".into()),
            tab: Some(SavedTab { id: "t".into(), ..Default::default() }),
            notes: vec![Note { name: "plan".into(), text: "- [ ] a".into(), ..Default::default() }],
            ideas: Vec::new(),
            ..Default::default()
        };
        let back: NucleusFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(back, file);
        assert_eq!(serde_json::to_string(&NucleusFile::default()).unwrap(), "{}");
        let mut nucleus = Nucleus::from_file(back);
        assert!(nucleus.shown && nucleus.tab.is_none() && nucleus.saved.is_some());
        assert_eq!(nucleus.notes[0].side, crate::persist::Side::Right);
        nucleus.tab = Some("n".into());
        assert_eq!(nucleus.shown_tab().map(String::as_str), Some("n"));
        nucleus.tabs.open(Tab::Session("a".into()));
        assert_eq!(nucleus.shown_tab().map(String::as_str), Some("a"));
        let profile = |name: &str| AgentProfile {
            id: name.into(),
            name: name.into(),
            executable: "claude".into(),
            ..Default::default()
        };
        let mut work = Workspace::new("Work");
        work.nucleus.profile = Some("claude-work".into());
        let settings = settings::Settings {
            agents: vec![profile("claude-personal"), profile("claude-work"), AgentProfile::default()],
            ..Default::default()
        };
        let agents = Agents::of(&work, &settings);
        assert!(!brief(&work, &settings, "").contains("## The user's instructions"));
        let mut own = settings.clone();
        own.nucleus.prompt = "  Answer in German.\n".into();
        assert!(brief(&work, &own, "").ends_with("\n## The user's instructions\n\nAnswer in German.\n"));
        assert_eq!(agents.default.as_deref(), Some("claude-work"));
        assert_eq!(agents.allowed.len(), 2);
        assert_eq!(agents.tags("claude-work"), ["default", "runs the Nucleus"]);
        assert!(agents.tags("claude-personal").is_empty());
        let mut limited = settings.clone();
        limited.nucleus.agents = Some(vec!["claude-personal".into()]);
        limited.nucleus.models.insert("claude-personal".into(), vec!["opus".into(), "sonnet".into()]);
        let agents = Agents::of(&work, &limited);
        assert_eq!(agents.default.as_deref(), Some("claude-personal"));
        assert_eq!(agents.tags("claude-work"), ["not allowed", "runs the Nucleus"]);
        assert_eq!(agents.tags("claude-personal"), ["default", "models opus, sonnet"]);
        limited.nucleus.default_agent = Some("claude-work".into());
        assert_eq!(Agents::of(&work, &limited).default.as_deref(), Some("claude-personal"));
        let mut chosen = settings.clone();
        chosen.nucleus.default_agent = Some("claude-personal".into());
        assert_eq!(Agents::of(&work, &chosen).default.as_deref(), Some("claude-personal"));
        let text = brief(&work, &settings, "");
        assert!(text.contains("\"Work\"") && text.contains("nucli new") && text.contains("nucli-agent-events"));
        assert!(!text.contains("- [ ]"));
    }

    #[test]
    fn defaults_to_the_profile_the_nucleus_runs_on() {
        let profile = |name: &str| AgentProfile {
            id: name.into(),
            name: name.into(),
            executable: "claude".into(),
            ..Default::default()
        };
        let allowed = [profile("claude-work"), profile("claude-personal")];
        assert_eq!(pick_default([None, Some("claude-personal")], &allowed).as_deref(), Some("claude-personal"));
        assert_eq!(pick_default([None, Some("gone")], &allowed).as_deref(), Some("claude-work"));
        assert_eq!(
            pick_default([Some("claude-personal"), Some("claude-work")], &allowed).as_deref(),
            Some("claude-personal")
        );
        assert_eq!(pick_default([Some("gone"), Some("claude-work")], &allowed).as_deref(), Some("claude-work"));
        assert_eq!(pick_default([None, None], &allowed).as_deref(), Some("claude-work"));
        assert_eq!(pick_default([None, None], &[]), None);
    }

    #[test]
    fn remembers_what_its_own_and_the_allowed_profiles_know() {
        let root = std::env::temp_dir().join(format!("nucleus-remembers-{}", uuid::Uuid::new_v4()));
        let dir = root.join("nucleus");
        let old = |name: &str| memory::folder(&crate::history::claude_project_dir(&root.join(name), &dir));
        let agents = ["running", "allowed", "barred"]
            .map(|name| {
                std::fs::create_dir_all(old(name)).unwrap();
                std::fs::write(old(name).join(format!("{name}.md")), name).unwrap();
                AgentProfile {
                    id: name.into(),
                    name: name.into(),
                    executable: "claude".into(),
                    config_dir: root.join(name).to_string_lossy().into_owned(),
                    ..Default::default()
                }
            })
            .to_vec();
        let mut settings = settings::Settings { agents, ..Default::default() };
        settings.nucleus.agents = Some(vec!["allowed".into()]);
        #[cfg(unix)]
        let lock = |mode| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(old("barred"), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        #[cfg(unix)]
        lock(0);
        std::fs::create_dir_all(&dir).unwrap();
        let known = Agents::of(&Workspace::new("Work"), &settings).remembered(&settings.agents[0]);
        memory::prepare(&dir, &known).unwrap();
        #[cfg(unix)]
        lock(0o755);
        let mut names: Vec<_> =
            std::fs::read_dir(memory::folder(&dir)).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["allowed.md", "running.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn decides_for_the_user_after_the_delay() {
        let asked = Instant::now();
        let wait = Duration::from_secs(120);
        let later = asked + wait;
        let soon = asked + Duration::from_secs(30);
        assert_eq!(timer(asked, soon, wait, true, false, true, None), Timer::From(asked));
        assert_eq!(timer(asked, later, wait, true, false, true, None), Timer::Due);
        assert_eq!(timer(asked, later, wait, true, false, true, Some(asked - Duration::from_secs(5))), Timer::Due);
        assert_eq!(timer(asked, later, wait, true, false, false, None), Timer::From(asked));
        assert_eq!(timer(asked, later, wait, true, true, true, None), Timer::From(later));
        assert_eq!(timer(asked, later, wait, false, false, true, None), Timer::Off);
        assert_eq!(timer(asked, later, wait, true, false, true, Some(soon)), Timer::Off);
        let patient = Duration::from_secs(600);
        assert_eq!(timer(asked, later, patient, true, false, true, None), Timer::From(asked));
        assert_eq!(timer(asked, asked + patient, patient, true, false, true, None), Timer::Due);
        assert_eq!(waited(patient), "10 minutes");
        assert_eq!(waited(Duration::from_secs(60)), "a minute");
        assert_eq!(waited(Duration::from_secs(90)), "90 seconds");
    }
}
