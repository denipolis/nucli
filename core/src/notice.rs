use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};

use crate::session::Activity;

pub const COMBINE_SECONDS: u64 = 2;
pub const DECIDE_SECONDS: u64 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Waiting,
    Finished,
    Failed,
    Limited,
    Review,
    Reply,
    Bell,
    Program,
}

impl Event {
    pub const ALL: [Event; 8] = [
        Event::Waiting,
        Event::Finished,
        Event::Failed,
        Event::Limited,
        Event::Review,
        Event::Reply,
        Event::Bell,
        Event::Program,
    ];

    pub fn text(self) -> &'static str {
        match self {
            Event::Waiting => "Waits for you",
            Event::Finished => "Finished",
            Event::Failed => "Stopped with an error",
            Event::Limited => "Hit its usage limit",
            Event::Review => "Ready for review",
            Event::Reply => "Replied",
            Event::Bell => "Rang the bell",
            Event::Program => "Sent a notification",
        }
    }

    pub fn known<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Event>, D::Error> {
        let name = Option::<String>::deserialize(source)?;
        Ok(name.and_then(|name| serde_json::from_value(name.into()).ok()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    Exited,
    Limited(u64),
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    Question { idea: String, question: String },
    Blocker { idea: String, blocker: String },
    Dialog { tab: String, since: u64 },
    Permission { tab: String, since: u64 },
    Failure { tab: String, cause: Cause },
    Reply { tab: String, turn: u64 },
    Review { idea: String },
    Done { idea: String },
}

pub type Sent = BTreeSet<Item>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Open,
    Review,
    Done,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub title: String,
    pub standing: Standing,
    pub top: bool,
    pub questions: Vec<Entry>,
    pub blockers: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Own,
    Supervised,
    Nucleus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub tab: String,
    pub name: String,
    pub role: Role,
    pub activity: Activity,
    pub since: u64,
    pub failed: bool,
    pub limited: Option<u64>,
    pub error: Option<String>,
    pub task: Option<String>,
    pub user_only: bool,
    pub typed: u64,
    pub answered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub now: u64,
    pub decides_after: u64,
    pub tasks: BTreeMap<String, Task>,
    pub agents: Vec<Agent>,
}

impl Default for Live {
    fn default() -> Self {
        Live { now: 0, decides_after: DECIDE_SECONDS, tasks: BTreeMap::new(), agents: Vec::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Looking {
    pub nucleus: bool,
    pub tabs: BTreeSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Question,
    Blocker,
    Dialog,
    Permission,
    Failure,
    Reply,
    Review,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub item: Item,
    pub kind: Kind,
    pub idea: Option<String>,
    pub tab: Option<String>,
    pub subject: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Posted {
    pub title: String,
    pub body: String,
    pub idea: Option<String>,
    pub tab: Option<String>,
    pub event: Event,
}

impl Kind {
    fn priority(self) -> u8 {
        match self {
            Kind::Question | Kind::Blocker | Kind::Dialog | Kind::Permission | Kind::Failure => 0,
            Kind::Reply => 1,
            Kind::Review => 2,
            Kind::Done => 3,
        }
    }
}

impl Notice {
    pub fn event(&self) -> Event {
        match (self.kind, &self.item) {
            (Kind::Failure, Item::Failure { cause: Cause::Limited(_), .. }) => Event::Limited,
            (Kind::Failure, _) => Event::Failed,
            (Kind::Question | Kind::Blocker | Kind::Dialog | Kind::Permission, _) => Event::Waiting,
            (Kind::Reply, _) => Event::Reply,
            (Kind::Review, _) => Event::Review,
            (Kind::Done, _) => Event::Finished,
        }
    }

    pub fn body(&self) -> String {
        let subject = &self.subject;
        let detail = &self.detail;
        match self.kind {
            Kind::Question => format!("Question on {subject}: {detail}"),
            Kind::Blocker => format!("Blocked on {subject}: {detail}"),
            Kind::Dialog => format!("{subject} needs your answer"),
            Kind::Permission => "The Nucleus needs your permission to continue".into(),
            Kind::Failure => format!("{subject} stopped: {detail}"),
            Kind::Reply => "The Nucleus replied to your message".into(),
            Kind::Review => format!("{subject} is ready for review"),
            Kind::Done => format!("{subject} is done"),
        }
    }
}

pub fn title(workspace: &str) -> String {
    format!("{workspace} - Nucleus")
}

fn task_title(live: &Live, agent: &Agent) -> String {
    agent
        .task
        .as_ref()
        .and_then(|idea| live.tasks.get(idea))
        .map_or_else(|| agent.name.clone(), |task| task.title.clone())
}

pub fn items(live: &Live) -> Vec<Notice> {
    let mut found = Vec::new();
    for (idea, task) in &live.tasks {
        let make = |item: Item, kind: Kind, detail: &str| Notice {
            item,
            kind,
            idea: Some(idea.clone()),
            tab: None,
            subject: task.title.clone(),
            detail: detail.to_string(),
        };
        if task.standing == Standing::Done {
            if task.top {
                found.push(make(Item::Done { idea: idea.clone() }, Kind::Done, ""));
            }
            continue;
        }
        for question in &task.questions {
            let item = Item::Question { idea: idea.clone(), question: question.id.clone() };
            found.push(make(item, Kind::Question, &question.text));
        }
        for blocker in &task.blockers {
            let item = Item::Blocker { idea: idea.clone(), blocker: blocker.id.clone() };
            found.push(make(item, Kind::Blocker, &blocker.text));
        }
        if task.standing == Standing::Review && task.top {
            found.push(make(Item::Review { idea: idea.clone() }, Kind::Review, ""));
        }
    }
    for agent in &live.agents {
        let make = |item: Item, kind: Kind, subject: String, detail: &str| Notice {
            item,
            kind,
            idea: agent.task.clone(),
            tab: Some(agent.tab.clone()),
            subject,
            detail: detail.to_string(),
        };
        let stop = |found: &mut Vec<Notice>| {
            if agent.failed {
                let item = Item::Failure { tab: agent.tab.clone(), cause: Cause::Exited };
                let text = agent.error.as_deref().unwrap_or("the agent exited with an error");
                found.push(make(item, Kind::Failure, task_title(live, agent), text));
            } else if let Some(reset) = agent.limited {
                let item = Item::Failure { tab: agent.tab.clone(), cause: Cause::Limited(reset) };
                found.push(make(item, Kind::Failure, task_title(live, agent), "the agent hit its usage limit"));
            } else if let Some(error) = &agent.error {
                let item = Item::Failure { tab: agent.tab.clone(), cause: Cause::Error };
                found.push(make(item, Kind::Failure, task_title(live, agent), error));
            }
        };
        match agent.role {
            Role::Own => {}
            Role::Supervised => {
                let waited = live.now.saturating_sub(agent.since);
                if agent.activity == Activity::Waiting
                    && !agent.failed
                    && (agent.user_only || waited >= live.decides_after)
                {
                    let item = Item::Dialog { tab: agent.tab.clone(), since: agent.since };
                    found.push(make(item, Kind::Dialog, task_title(live, agent), ""));
                }
                stop(&mut found);
            }
            Role::Nucleus => {
                if agent.activity == Activity::Waiting && !agent.failed {
                    let item = Item::Permission { tab: agent.tab.clone(), since: agent.since };
                    found.push(make(item, Kind::Permission, agent.name.clone(), ""));
                }
                let stopped = agent.failed || agent.error.is_some();
                if agent.activity == Activity::Idle && agent.answered && agent.typed > 0 && !stopped {
                    let item = Item::Reply { tab: agent.tab.clone(), turn: agent.typed };
                    found.push(make(item, Kind::Reply, agent.name.clone(), ""));
                }
                stop(&mut found);
            }
        }
    }
    found
}

pub fn seed(live: &Live) -> Sent {
    items(live).into_iter().map(|notice| notice.item).collect()
}

fn hidden(notice: &Notice, looking: &Looking) -> bool {
    looking.nucleus || notice.tab.as_ref().is_some_and(|tab| looking.tabs.contains(tab))
}

pub fn decide(live: &Live, looking: &Looking, sent: &mut Sent) -> Vec<Notice> {
    let found = items(live);
    let present: BTreeSet<&Item> = found.iter().map(|notice| &notice.item).collect();
    sent.retain(|item| present.contains(item));
    found.into_iter().filter(|notice| sent.insert(notice.item.clone()) && !hidden(notice, looking)).collect()
}

pub fn post(workspace: &str, mut notices: Vec<Notice>) -> Option<Posted> {
    notices.sort_by_key(|notice| notice.kind.priority());
    let first = notices.first()?;
    let more = notices.len() - 1;
    let body = if more == 0 { first.body() } else { format!("{} (+{more} more)", first.body()) };
    Some(Posted {
        title: title(workspace),
        body,
        idea: first.idea.clone(),
        tab: first.tab.clone(),
        event: first.event(),
    })
}

pub fn shared(workspace: &str, notices: Vec<Notice>) -> Vec<Posted> {
    let (replies, news): (Vec<_>, Vec<_>) = notices.into_iter().partition(|notice| notice.kind == Kind::Reply);
    [news, replies].into_iter().filter_map(|group| post(workspace, group)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(title: &str) -> Task {
        Task { title: title.into(), standing: Standing::Open, top: true, questions: vec![], blockers: vec![] }
    }

    fn agent(tab: &str, role: Role) -> Agent {
        Agent {
            tab: tab.into(),
            name: "Claude".into(),
            role,
            activity: Activity::Idle,
            since: 1,
            failed: false,
            limited: None,
            error: None,
            task: Some("login".into()),
            user_only: false,
            typed: 0,
            answered: false,
        }
    }

    fn live() -> Live {
        let mut live = Live::default();
        live.tasks.insert("login".into(), task("Login"));
        live
    }

    fn away() -> Looking {
        Looking::default()
    }

    fn run(live: &Live, looking: &Looking, sent: &mut Sent) -> Vec<String> {
        decide(live, looking, sent).iter().map(Notice::body).collect()
    }

    fn quiet(live: &Live) -> Sent {
        seed(live)
    }

    #[test]
    fn a_new_question_for_the_user_is_sent_with_the_task() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().questions.push(Entry { id: "q1".into(), text: "Which db?".into() });
        assert_eq!(run(&state, &away(), &mut sent), ["Question on Login: Which db?"]);
    }

    #[test]
    fn a_new_blocker_is_sent() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().blockers.push(Entry { id: "b1".into(), text: "No key".into() });
        assert_eq!(run(&state, &away(), &mut sent), ["Blocked on Login: No key"]);
    }

    #[test]
    fn a_dialog_the_nucleus_may_answer_is_sent_only_when_it_stays_open_past_the_nucleus_time() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut worker = agent("t1", Role::Supervised);
        worker.activity = Activity::Waiting;
        worker.since = 100;
        state.agents.push(worker);
        state.now = 100 + DECIDE_SECONDS - 1;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.now = 100 + DECIDE_SECONDS;
        assert_eq!(run(&state, &away(), &mut sent), ["Login needs your answer"]);
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.decides_after = 600;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.now = 700;
        assert_eq!(run(&state, &away(), &mut sent), ["Login needs your answer"]);
    }

    #[test]
    fn a_dialog_the_nucleus_answers_itself_is_never_sent() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut worker = agent("t1", Role::Supervised);
        worker.activity = Activity::Waiting;
        worker.since = 100;
        state.agents.push(worker);
        state.now = 100 + DECIDE_SECONDS - 1;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].activity = Activity::Working;
        state.now = 100 + 2 * DECIDE_SECONDS;
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn a_dialog_only_the_user_may_answer_is_sent_at_once_and_once_per_dialog() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut worker = agent("t1", Role::Supervised);
        worker.activity = Activity::Waiting;
        worker.user_only = true;
        worker.since = 100;
        state.agents.push(worker);
        state.now = 101;
        assert_eq!(run(&state, &away(), &mut sent), ["Login needs your answer"]);
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].activity = Activity::Working;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].activity = Activity::Waiting;
        state.agents[0].since = 200;
        state.now = 201;
        assert_eq!(run(&state, &away(), &mut sent), ["Login needs your answer"]);
    }

    #[test]
    fn the_nucleus_waiting_for_permission_is_sent() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut nucleus = agent("n", Role::Nucleus);
        nucleus.activity = Activity::Waiting;
        state.agents.push(nucleus);
        assert_eq!(run(&state, &away(), &mut sent), ["The Nucleus needs your permission to continue"]);
    }

    #[test]
    fn the_reply_to_a_typed_message_is_sent_once() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut nucleus = agent("n", Role::Nucleus);
        nucleus.typed = 1;
        state.agents.push(nucleus);
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].answered = true;
        assert_eq!(run(&state, &away(), &mut sent), ["The Nucleus replied to your message"]);
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].typed = 2;
        state.agents[0].answered = false;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].answered = true;
        assert_eq!(run(&state, &away(), &mut sent).len(), 1);
    }

    #[test]
    fn a_reply_is_shared_apart_from_the_news_of_its_turn() {
        let mut state = live();
        state.tasks.get_mut("login").unwrap().standing = Standing::Review;
        state.agents.push(Agent { typed: 1, answered: true, ..agent("n", Role::Nucleus) });
        let found: Vec<_> =
            shared("Garden", items(&state)).into_iter().map(|posted| (posted.event, posted.body)).collect();
        let review = (Event::Review, "Login is ready for review".to_string());
        assert_eq!(found, [review, (Event::Reply, "The Nucleus replied to your message".to_string())]);
    }

    #[test]
    fn a_nucleus_turn_without_a_typed_message_or_news_is_silent() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut nucleus = agent("n", Role::Nucleus);
        nucleus.activity = Activity::Working;
        state.agents.push(nucleus);
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].activity = Activity::Idle;
        state.agents[0].answered = true;
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn a_task_done_or_ready_for_review_is_sent() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().standing = Standing::Review;
        assert_eq!(run(&state, &away(), &mut sent), ["Login is ready for review"]);
        state.tasks.get_mut("login").unwrap().standing = Standing::Done;
        assert_eq!(run(&state, &away(), &mut sent), ["Login is done"]);
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn a_stop_and_a_limit_are_different_events() {
        let mut state = live();
        let mut worker = agent("t1", Role::Supervised);
        worker.failed = true;
        state.agents.push(worker);
        assert_eq!(items(&state)[0].event(), Event::Failed);
        state.agents[0].failed = false;
        state.agents[0].limited = Some(900);
        assert_eq!(items(&state)[0].event(), Event::Limited);
    }

    #[test]
    fn a_reopened_task_that_is_done_again_is_sent_again() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().standing = Standing::Done;
        assert_eq!(run(&state, &away(), &mut sent).len(), 1);
        state.tasks.get_mut("login").unwrap().standing = Standing::Open;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.tasks.get_mut("login").unwrap().standing = Standing::Done;
        assert_eq!(run(&state, &away(), &mut sent).len(), 1);
    }

    #[test]
    fn a_subtask_done_is_silent() {
        let mut state = live();
        state.tasks.insert("sub".into(), Task { top: false, ..task("Sub") });
        let mut sent = quiet(&state);
        state.tasks.get_mut("sub").unwrap().standing = Standing::Done;
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn a_failure_that_stops_the_work_is_sent() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut worker = agent("t1", Role::Supervised);
        worker.failed = true;
        state.agents.push(worker);
        assert_eq!(run(&state, &away(), &mut sent), ["Login stopped: the agent exited with an error"]);
        state.agents[0].failed = false;
        state.agents[0].limited = Some(900);
        assert_eq!(run(&state, &away(), &mut sent), ["Login stopped: the agent hit its usage limit"]);
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn a_turn_cut_by_an_error_is_sent_once_until_the_agent_recovers() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.agents.push(agent("t1", Role::Supervised));
        state.agents[0].error = Some("529 Overloaded".into());
        assert_eq!(items(&state)[0].event(), Event::Failed);
        assert_eq!(run(&state, &away(), &mut sent), ["Login stopped: 529 Overloaded"]);
        state.agents[0].activity = Activity::Working;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].error = None;
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.agents[0].error = Some("Connection refused".into());
        assert_eq!(run(&state, &away(), &mut sent), ["Login stopped: Connection refused"]);
        let mut nucleus = Agent { typed: 1, answered: true, task: None, ..agent("n", Role::Nucleus) };
        nucleus.error = Some("529 Overloaded".into());
        state.agents = vec![nucleus];
        assert_eq!(run(&state, &away(), &mut sent), ["Claude stopped: 529 Overloaded"]);
    }

    #[test]
    fn a_supervised_agent_that_finishes_or_works_sends_nothing() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.agents.push(agent("t1", Role::Supervised));
        for activity in [Activity::Working, Activity::Idle] {
            state.agents[0].activity = activity;
            assert!(run(&state, &away(), &mut sent).is_empty());
        }
    }

    #[test]
    fn an_agent_the_user_runs_alone_is_left_to_its_own_notifications() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut own = agent("t1", Role::Own);
        own.activity = Activity::Waiting;
        own.failed = true;
        state.agents.push(own);
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn nothing_is_sent_while_the_user_looks_and_it_is_not_sent_later() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().questions.push(Entry { id: "q1".into(), text: "Which db?".into() });
        let looking = Looking { nucleus: true, ..Default::default() };
        assert!(run(&state, &looking, &mut sent).is_empty());
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn nothing_is_sent_for_the_agent_tab_the_user_watches() {
        let mut state = live();
        let mut sent = quiet(&state);
        let mut worker = agent("t1", Role::Supervised);
        worker.activity = Activity::Waiting;
        worker.user_only = true;
        state.agents.push(worker);
        let looking = Looking { tabs: ["t1".to_string()].into(), ..Default::default() };
        assert!(run(&state, &looking, &mut sent).is_empty());
    }

    #[test]
    fn what_was_open_at_the_start_is_not_sent() {
        let mut state = live();
        state.tasks.get_mut("login").unwrap().questions.push(Entry { id: "q1".into(), text: "Which db?".into() });
        let mut sent = seed(&state);
        assert!(run(&state, &away(), &mut sent).is_empty());
    }

    #[test]
    fn an_answered_question_is_forgotten_and_a_new_one_is_sent() {
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().questions.push(Entry { id: "q1".into(), text: "Which db?".into() });
        assert_eq!(run(&state, &away(), &mut sent).len(), 1);
        state.tasks.get_mut("login").unwrap().questions.clear();
        assert!(run(&state, &away(), &mut sent).is_empty());
        state.tasks.get_mut("login").unwrap().questions.push(Entry { id: "q2".into(), text: "Which cache?".into() });
        assert_eq!(run(&state, &away(), &mut sent), ["Question on Login: Which cache?"]);
    }

    #[test]
    fn several_events_become_one_notification_that_opens_the_first_need() {
        let mut state = live();
        state.tasks.insert("deploy".into(), task("Deploy"));
        let mut sent = quiet(&state);
        state.tasks.get_mut("deploy").unwrap().standing = Standing::Done;
        state.tasks.get_mut("login").unwrap().blockers.push(Entry { id: "b1".into(), text: "No key".into() });
        let notices = decide(&state, &away(), &mut sent);
        let posted = post("Work", notices).unwrap();
        assert_eq!(posted.title, "Work - Nucleus");
        assert_eq!(posted.body, "Blocked on Login: No key (+1 more)");
        assert_eq!(posted.idea.as_deref(), Some("login"));
    }

    #[test]
    fn one_event_keeps_its_own_text_and_nothing_posts_nothing() {
        assert_eq!(post("Work", vec![]), None);
        let mut state = live();
        let mut sent = quiet(&state);
        state.tasks.get_mut("login").unwrap().standing = Standing::Done;
        let posted = post("Work", decide(&state, &away(), &mut sent)).unwrap();
        assert_eq!(posted.body, "Login is done");
    }
}
