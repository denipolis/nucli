use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::Context;
use nucli_core::notice::{self, Agent, Entry, Event, Live, Looking, Notice, Role, Sent, Standing, Task};
use nucli_core::uplink::protocol::RemoteNotice;

use crate::ideas::{self, Idea, PLAN, Status};
use crate::messages::Role as Speaker;
use crate::session::Session;
use crate::settings::{self, Alert, NotifyWhen};
use crate::store::{Store, Workspace};

const KEEP: Duration = Duration::from_secs(90);
const SETTLE: usize = 3;

#[derive(Default)]
pub struct Notices {
    sent: HashMap<String, Sent>,
    queue: Vec<(Instant, String, Notice)>,
    pub recent: Vec<(Instant, String, RemoteNotice)>,
    pub closed: HashMap<String, (String, PathBuf)>,
}

pub struct Banner<'a> {
    pub title: &'a str,
    pub place: &'a str,
    pub text: &'a str,
    pub id: &'a str,
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or_default()
}

fn task_of(idea: &Idea) -> Option<Task> {
    let standing = match idea.status {
        Status::Dropped => return None,
        Status::Done => Standing::Done,
        Status::Review => Standing::Review,
        _ => Standing::Open,
    };
    let questions = idea
        .pending()
        .into_iter()
        .filter_map(|entry| match &entry.event {
            ideas::Event::Question { id, .. } => Some(Entry { id: id.clone(), text: entry.event.summary() }),
            _ => None,
        })
        .collect();
    let blockers = idea.open_blockers().into_iter().map(|(id, text)| Entry { id: id.into(), text }).collect();
    let top = idea.parent.as_deref().is_none_or(|parent| parent == PLAN);
    Some(Task { title: idea.title().to_string(), standing, top, questions, blockers })
}

fn typed_turns(messages: &[crate::messages::Message]) -> (u64, bool) {
    let typed = |text: &str| !text.starts_with("[nucli]");
    let count = messages.iter().filter(|message| message.role == Speaker::User && typed(&message.text)).count();
    let last = messages.iter().rposition(|message| message.role == Speaker::User && typed(&message.text));
    let answered = last.is_some_and(|at| {
        messages[at + 1..].iter().any(|message| message.role == Speaker::Assistant && !message.error)
    });
    (count as u64, answered)
}

fn agent_of(workspace: &Workspace, session: &Session, role: Role) -> Agent {
    let (typed, answered) = if role == Role::Nucleus { typed_turns(&session.chat.messages) } else { (0, false) };
    let name = session
        .profile
        .clone()
        .or_else(|| session.running_agent.clone())
        .map(|name| name.split_whitespace().next().unwrap_or(&name).to_string())
        .unwrap_or_else(|| "The agent".into());
    Agent {
        tab: session.id.clone(),
        name,
        role,
        activity: session.activity,
        since: seconds(session.since),
        failed: matches!(session.exit, Some(code) if code != Some(0)),
        limited: session.limited_until().map(seconds),
        error: session.trouble().map(|failure| failure.text.clone()),
        task: workspace
            .nucleus
            .ideas
            .iter()
            .find(|idea| idea.tab.as_deref() == Some(session.id.as_str()))
            .map(|idea| idea.id.clone()),
        user_only: session.asks_trust(),
        typed,
        answered,
    }
}

impl Store {
    fn live_of(&self, workspace: &Workspace, cx: &gpui::App) -> Live {
        let tasks = workspace
            .nucleus
            .ideas
            .iter()
            .filter(|idea| idea.id != PLAN)
            .filter_map(|idea| Some((idea.id.clone(), task_of(idea)?)))
            .collect::<BTreeMap<_, _>>();
        let mut agents = Vec::new();
        if let Some(session) = workspace.nucleus.tab.as_ref().and_then(|tab| self.session(tab)) {
            agents.push(agent_of(workspace, session.read(cx), Role::Nucleus));
        }
        for project in workspace.all_projects() {
            for tab in &project.tabs {
                let Some(session) = self.session(tab).map(|session| session.read(cx)) else { continue };
                if session.supervised && !session.nucleus && !session.idea_fork {
                    agents.push(agent_of(workspace, session, Role::Supervised));
                }
            }
        }
        let decides_after = settings::of(cx, &workspace.id).nucleus.decide_after().as_secs();
        Live { now: seconds(SystemTime::now()), decides_after, tasks, agents }
    }

    fn looking_of(&self, workspace: &Workspace, live: &Live, cx: &mut Context<Self>) -> Looking {
        let active = self
            .windows
            .get(&workspace.id)
            .copied()
            .is_some_and(|window| window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false));
        let tabs: BTreeSet<String> =
            live.agents.iter().filter(|agent| self.watched(&agent.tab, cx)).map(|agent| agent.tab.clone()).collect();
        Looking { nucleus: active && workspace.nucleus.shown, tabs }
    }

    pub fn review_notices(&mut self, cx: &mut Context<Self>) {
        let open: Vec<String> = self
            .workspaces
            .iter()
            .filter(|workspace| !workspace.closed)
            .map(|workspace| workspace.id.clone())
            .collect();
        self.notices.sent.retain(|id, _| open.contains(id));
        let enabled = settings::get(cx).notifications;
        let settling = self.tick <= SETTLE;
        for id in open {
            let Some(workspace) = self.workspaces.iter().find(|workspace| workspace.id == id) else { continue };
            if workspace.host.is_some() {
                continue;
            }
            let live = self.live_of(workspace, cx);
            let notifies = enabled && workspace.notifications.unwrap_or(true);
            let workspace = workspace.clone();
            let looking = self.looking_of(&workspace, &live, cx);
            if settling || !self.notices.sent.contains_key(&id) {
                self.notices.sent.insert(id.clone(), notice::seed(&live));
                continue;
            }
            let sent = self.notices.sent.entry(id.clone()).or_default();
            let found = notice::decide(&live, &looking, sent);
            if notifies {
                let now = Instant::now();
                self.notices.queue.extend(found.into_iter().map(|found| (now, id.clone(), found)));
            }
        }
        self.flush_notices(cx);
    }

    fn flush_notices(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.notices.recent.retain(|(at, ..)| now.duration_since(*at) < KEEP);
        let due = self
            .notices
            .queue
            .first()
            .is_some_and(|(at, ..)| now.duration_since(*at) >= Duration::from_secs(notice::COMBINE_SECONDS));
        if !due {
            return;
        }
        let mut grouped: BTreeMap<String, Vec<Notice>> = BTreeMap::new();
        for (_, id, found) in std::mem::take(&mut self.notices.queue) {
            grouped.entry(id).or_default().push(found);
        }
        for (id, notices) in grouped {
            let Some(workspace) = self.workspaces.iter().find(|known| known.id == id).map(|known| known.name.clone())
            else {
                continue;
            };
            let own = settings::of(cx, &id).notify.clone();
            let heard: Vec<Notice> =
                notices.iter().filter(|notice| own.alert(notice.event()) != Alert::Off).cloned().collect();
            let loudest = heard.iter().map(Notice::event).max_by_key(|event| own.alert(*event));
            let shown = notice::post(&workspace, heard);
            let Some(posted) = notice::post(&workspace, notices) else { continue };
            let target = |posted: &notice::Posted| match (&posted.idea, &posted.tab) {
                (Some(idea), _) => format!("idea:{id}:{idea}"),
                (None, Some(tab)) => tab.clone(),
                (None, None) => String::new(),
            };
            let tab =
                posted.tab.clone().or_else(|| self.workspaces.iter().find(|known| known.id == id)?.nucleus.tab.clone());
            self.notices.recent.push((
                now,
                workspace,
                RemoteNotice {
                    id: format!("{} {}", target(&posted), posted.body),
                    title: posted.title.clone(),
                    body: posted.body.clone(),
                    tab: tab.unwrap_or_default(),
                    idea: posted.idea.clone(),
                    event: Some(posted.event),
                },
            ));
            if let (Some(shown), Some(loudest)) = (shown, loudest) {
                let body = if own.text { shown.body.as_str() } else { shown.event.text() };
                let banner = Banner { title: &shown.title, place: "", text: body, id: &target(&shown) };
                self.show_banner(own.when, own.alert(loudest), banner, cx);
            }
        }
        cx.notify();
    }

    fn in_front(&self, cx: &mut Context<Self>) -> bool {
        let windows: Vec<_> = self.windows.values().copied().collect();
        windows.into_iter().any(|window| window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false))
    }

    fn show_banner(&mut self, when: NotifyWhen, alert: Alert, banner: Banner, cx: &mut Context<Self>) {
        if alert != Alert::Off && (when == NotifyWhen::TabHidden || !self.in_front(cx)) {
            crate::notify::post(&banner, alert == Alert::Sound);
        }
    }

    pub fn announce(&mut self, workspace: Option<&str>, event: Event, banner: Banner, cx: &mut Context<Self>) {
        let own = workspace.map_or_else(|| settings::get(cx), |id| settings::of(cx, id)).notify.clone();
        let text = if own.text { banner.text } else { event.text() };
        self.show_banner(own.when, own.alert(event), Banner { text, ..banner }, cx);
    }

    pub fn show_task(&mut self, workspace: &str, idea: &str, cx: &mut Context<Self>) {
        let (workspace, idea) = (workspace.to_string(), idea.to_string());
        cx.defer(move |cx| {
            cx.activate(true);
            if let Some(handle) = crate::window::open(&workspace, cx) {
                let _ = handle.update(cx, |view, window, cx| {
                    window.activate_window();
                    crate::nucleus::open_task(view, &idea, window, cx);
                });
            }
        });
    }
}

pub fn parse_click(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("idea:")?.split_once(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_workspace_and_task_of_a_click() {
        assert_eq!(parse_click("idea:w1:login"), Some(("w1", "login")));
        assert_eq!(parse_click("0aff273f"), None);
    }

    #[test]
    fn counts_typed_messages_and_whether_the_last_was_answered() {
        use crate::messages::Message;
        let say = |role, text: &str| Message::new(role, text.to_string());
        let mut messages = vec![say(Speaker::User, "[nucli] tab 1: finished"), say(Speaker::Assistant, "ok")];
        assert_eq!(typed_turns(&messages), (0, false));
        messages.push(say(Speaker::User, "Fix the login"));
        assert_eq!(typed_turns(&messages), (1, false));
        messages.push(say(Speaker::Assistant, "Started"));
        assert_eq!(typed_turns(&messages), (1, true));
        messages.push(say(Speaker::User, "[nucli] tab 1: finished"));
        messages.push(say(Speaker::Assistant, "Checked"));
        assert_eq!(typed_turns(&messages), (1, true));
    }
}
