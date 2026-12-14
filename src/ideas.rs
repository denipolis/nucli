use gpui::App;
use serde::{Deserialize, Serialize};

use crate::store;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    User,
    Nucleus,
    Nucli,
    Tab(String),
}

impl Actor {
    pub fn manages(&self) -> bool {
        matches!(self, Self::User | Self::Nucleus)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Step { id: String, text: String },
    Done { step: String },
    Action { text: String },
    Blocker { id: String, text: String },
    Unblocked { blocker: String },
    Result { text: String },
    Question { id: String, text: String, options: Vec<String> },
    Answer { question: String, text: String },
    Child { idea: String, tab: String },
    Message { to: Actor, text: String },
}

impl Event {
    fn declares(&self) -> Option<&str> {
        match self {
            Event::Step { id, .. } | Event::Blocker { id, .. } | Event::Question { id, .. } => Some(id),
            _ => None,
        }
    }

    fn closes(&self) -> Option<&str> {
        match self {
            Event::Done { step: id } | Event::Unblocked { blocker: id } | Event::Answer { question: id, .. } => {
                Some(id)
            }
            _ => None,
        }
    }

    fn pairs_with(&self, declared: &Event) -> bool {
        matches!(
            (self, declared),
            (Event::Done { .. }, Event::Step { .. })
                | (Event::Unblocked { .. }, Event::Blocker { .. })
                | (Event::Answer { .. }, Event::Question { .. })
        )
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Entry {
    pub at: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub time: u64,
    pub by: Actor,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Idea {
    pub id: String,
    pub tab: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<Entry>,
}

impl Idea {
    pub fn visible_to(&self, actor: &Actor) -> bool {
        actor.manages() || self.assigned_to(actor)
    }

    fn assigned_to(&self, actor: &Actor) -> bool {
        matches!(actor, Actor::Tab(tab) if *tab == self.tab)
    }

    fn declared(&self, id: &str) -> Option<&Entry> {
        self.log.iter().find(|entry| entry.event.declares() == Some(id))
    }

    pub fn closed(&self, id: &str) -> Option<&Entry> {
        self.log.iter().find(|entry| entry.event.closes() == Some(id))
    }

    pub fn steps(&self) -> Vec<(&str, bool)> {
        self.log
            .iter()
            .filter_map(|entry| match &entry.event {
                Event::Step { id, text } => Some((text.as_str(), self.closed(id).is_some())),
                _ => None,
            })
            .collect()
    }

    pub fn progress(&self) -> (usize, usize) {
        let steps = self.steps();
        (steps.iter().filter(|(_, done)| *done).count(), steps.len())
    }

    pub fn blockers(&self) -> Vec<&str> {
        self.log
            .iter()
            .filter_map(|entry| match &entry.event {
                Event::Blocker { id, text } if self.closed(id).is_none() => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn results(&self) -> Vec<&str> {
        self.log
            .iter()
            .filter_map(|entry| match &entry.event {
                Event::Result { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn pending(&self) -> Vec<&Entry> {
        self.log
            .iter()
            .filter(|entry| matches!(&entry.event, Event::Question { id, .. } if self.closed(id).is_none()))
            .collect()
    }
}

pub enum Recorded {
    New(Entry),
    Repeated(Entry),
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

fn next(ideas: &[Idea]) -> u64 {
    ideas.iter().flat_map(|idea| &idea.log).map(|entry| entry.at).max().unwrap_or(0) + 1
}

pub fn assign(ideas: &mut Vec<Idea>, idea: Idea, by: Actor) -> Result<bool, String> {
    if let Some(known) = ideas.iter().find(|known| known.id == idea.id) {
        return match known.tab == idea.tab && known.note == idea.note && known.parent == idea.parent {
            true => Ok(false),
            false => Err(format!("Idea {} is already assigned.", idea.id)),
        };
    }
    if let Some(parent) = &idea.parent {
        let event = Event::Child { idea: idea.id.clone(), tab: idea.tab.clone() };
        let at = next(ideas);
        let parent = ideas.iter_mut().find(|known| known.id == *parent).ok_or("No such parent idea.")?;
        parent.log.push(Entry { at, time: now(), by, event });
    }
    ideas.push(idea);
    Ok(true)
}

pub fn record(ideas: &mut [Idea], id: &str, by: Actor, event: Event) -> Result<Recorded, String> {
    let at = next(ideas);
    let idea = ideas.iter_mut().find(|idea| idea.id == id).ok_or_else(|| format!("No idea {id}."))?;
    let allowed = match &event {
        Event::Answer { .. } => by.manages(),
        Event::Question { .. } => idea.assigned_to(&by),
        Event::Child { .. } | Event::Message { .. } => {
            return Err("Use `nucli idea child` to link a child agent.".into());
        }
        _ => by.manages() || idea.assigned_to(&by),
    };
    if !allowed {
        return Err(match event {
            Event::Answer { .. } => "Only the user or the Nucleus answers a question.".into(),
            _ => format!("Idea {id} is not assigned to you."),
        });
    }
    let same = |previous: &Entry| previous.by == by && previous.event == event;
    if let Some(key) = event.declares()
        && let Some(previous) = idea.declared(key)
    {
        return match same(previous) {
            true => Ok(Recorded::Repeated(previous.clone())),
            false => Err(format!("{key} is already used on idea {id}.")),
        };
    }
    if let Some(key) = event.closes() {
        if !idea.declared(key).is_some_and(|declared| event.pairs_with(&declared.event)) {
            return Err(format!("Nothing named {key} on idea {id} to close that way."));
        }
        if let Some(previous) = idea.closed(key) {
            return match matches!(event, Event::Answer { .. }) && !same(previous) {
                true => Err("That question already has an answer.".into()),
                false => Ok(Recorded::Repeated(previous.clone())),
            };
        }
    }
    if let Some(previous) = idea.log.iter().find(|previous| same(previous)) {
        return Ok(Recorded::Repeated(previous.clone()));
    }
    let entry = Entry { at, time: now(), by, event };
    idea.log.push(entry.clone());
    Ok(Recorded::New(entry))
}

pub fn log(ideas: &mut [Idea], by: Actor, to: Actor, text: &str) -> bool {
    if text.starts_with("[nucli] idea ") {
        return false;
    }
    let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) else { return false };
    let line = match line.chars().count() > 160 {
        true => format!("{}…", line.chars().take(159).collect::<String>()),
        false => line.to_string(),
    };
    let subject = text.strip_prefix("[nucli] tab ").and_then(|rest| rest.split_whitespace().next());
    let tabs: Vec<String> = [&by, &to]
        .into_iter()
        .filter_map(|actor| match actor {
            Actor::Tab(tab) => Some(tab.clone()),
            _ => None,
        })
        .chain(subject.map(String::from))
        .collect();
    let at = next(ideas);
    let mut logged = false;
    for idea in ideas.iter_mut().filter(|idea| tabs.iter().any(|tab| idea.tab.starts_with(tab.as_str()))) {
        let event = Event::Message { to: to.clone(), text: line.clone() };
        idea.log.push(Entry { at, time: now(), by: by.clone(), event });
        logged = true;
    }
    logged
}

pub fn log_message(
    store: &mut store::Store,
    recipient: &str,
    by: Actor,
    text: &str,
    cx: &mut gpui::Context<store::Store>,
) {
    let Some(workspace) = store.workspace_of(recipient).map(|state| state.id.clone()) else { return };
    let to = match store.nucleus_of(recipient).is_some() {
        true => Actor::Nucleus,
        false => Actor::Tab(recipient.into()),
    };
    if let Some(state) = store.workspace_mut(&workspace)
        && log(&mut state.nucleus.ideas, by, to, text)
    {
        store.changed(cx);
    }
}

pub fn answer(workspace: &str, idea: &str, question: &str, text: String, cx: &mut App) -> Result<Recorded, String> {
    record_in(workspace, idea, Actor::User, Event::Answer { question: question.into(), text }, cx)
}

pub fn record_in(workspace: &str, idea: &str, by: Actor, event: Event, cx: &mut App) -> Result<Recorded, String> {
    let store = store::store(cx);
    let (recorded, tab) = store.update(cx, |store, cx| {
        let state = store.workspace_mut(workspace).ok_or("The workspace is closed.")?;
        let recorded = record(&mut state.nucleus.ideas, idea, by.clone(), event)?;
        let tab = state.nucleus.ideas.iter().find(|known| known.id == idea).map(|known| known.tab.clone());
        if matches!(recorded, Recorded::New(_)) {
            store.changed(cx);
        }
        Ok::<_, String>((recorded, tab))
    })?;
    if let (Recorded::New(entry), Some(tab)) = (&recorded, tab) {
        notify(workspace, idea, &tab, entry, cx);
    }
    Ok(recorded)
}

fn agent_message(idea: &str, entry: &Entry) -> Option<String> {
    let message = match &entry.event {
        Event::Answer { question, text } => format!("answer to question {question}: {text}"),
        Event::Done { step } if entry.by == Actor::User => format!("the user completed step {step}"),
        Event::Unblocked { blocker } if entry.by == Actor::User => format!("the user cleared blocker {blocker}"),
        _ => return None,
    };
    Some(format!("[nucli] idea {idea}: {message}"))
}

fn notify(workspace: &str, idea: &str, tab: &str, entry: &Entry, cx: &mut App) {
    let store = store::store(cx);
    if let Some(line) = agent_message(idea, entry)
        && let Some(session) = store.read(cx).session(tab).cloned()
    {
        session.update(cx, |session, _| session.inbox.push(line));
    }
    match &entry.event {
        Event::Question { id, text, options } => {
            let title = store.read(cx).session(tab).map(|session| session.read(cx).display_title()).unwrap_or_default();
            let options = match options.is_empty() {
                true => String::new(),
                false => format!(" (options: {})", options.join(" | ")),
            };
            let line = format!(
                "[nucli] idea {idea}: tab {} ({title}) asks: {text}{options}. Answer it with `nucli idea answer {idea} {id} <answer>` once the user decides or when it is routine.",
                crate::control::short(tab)
            );
            store.update(cx, |store, cx| store.tell_nucleus(workspace, line, cx));
        }
        _ => {
            if let Some(line) = nucleus_message(idea, entry) {
                store.update(cx, |store, cx| store.tell_nucleus(workspace, line, cx));
            }
        }
    }
}

fn nucleus_message(idea: &str, entry: &Entry) -> Option<String> {
    match &entry.event {
        Event::Answer { question, text } if entry.by == Actor::User => {
            Some(format!("[nucli] idea {idea}: the user answered question {question}: {text}"))
        }
        Event::Done { .. } | Event::Unblocked { .. } => agent_message(idea, entry),
        Event::Blocker { text, .. } if entry.by != Actor::Nucleus => {
            Some(format!("[nucli] idea {idea} is blocked: {text}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ideas() -> Vec<Idea> {
        let mut ideas = Vec::new();
        let idea = Idea { id: "feature".into(), tab: "agent".into(), note: None, parent: None, log: Vec::new() };
        assert_eq!(assign(&mut ideas, idea, Actor::Nucleus), Ok(true));
        ideas
    }

    fn agent() -> Actor {
        Actor::Tab("agent".into())
    }

    #[test]
    fn tells_the_agent_when_the_user_resolves_an_item() {
        for (event, message) in [
            (Event::Done { step: "build".into() }, "[nucli] idea feature: the user completed step build"),
            (Event::Unblocked { blocker: "key".into() }, "[nucli] idea feature: the user cleared blocker key"),
        ] {
            let mut entry = Entry { at: 1, time: 0, by: Actor::User, event };
            assert_eq!(agent_message("feature", &entry).as_deref(), Some(message));
            entry.by = agent();
            assert_eq!(agent_message("feature", &entry), None);
        }
    }

    #[test]
    fn tells_the_nucleus_when_the_user_resolves_an_item() {
        for (event, message) in [
            (Event::Done { step: "build".into() }, "[nucli] idea feature: the user completed step build"),
            (Event::Unblocked { blocker: "key".into() }, "[nucli] idea feature: the user cleared blocker key"),
        ] {
            let mut entry = Entry { at: 1, time: 0, by: Actor::User, event };
            assert_eq!(nucleus_message("feature", &entry).as_deref(), Some(message));
            for by in [agent(), Actor::Nucleus] {
                entry.by = by;
                assert_eq!(nucleus_message("feature", &entry), None);
            }
        }
    }

    #[test]
    fn answers_a_question_once() {
        let mut ideas = ideas();
        let ask = Event::Question { id: "q".into(), text: "Which?".into(), options: vec!["A".into(), "B".into()] };
        assert!(matches!(record(&mut ideas, "feature", agent(), ask.clone()), Ok(Recorded::New(_))));
        assert!(matches!(record(&mut ideas, "feature", agent(), ask), Ok(Recorded::Repeated(_))));
        assert_eq!(ideas[0].pending().len(), 1);
        let answer = |text: &str| Event::Answer { question: "q".into(), text: text.into() };
        assert!(record(&mut ideas, "feature", agent(), answer("A")).is_err());
        assert!(matches!(record(&mut ideas, "feature", Actor::User, answer("A")), Ok(Recorded::New(_))));
        assert!(matches!(record(&mut ideas, "feature", Actor::User, answer("A")), Ok(Recorded::Repeated(_))));
        assert_eq!(
            record(&mut ideas, "feature", Actor::Nucleus, answer("B")).err().as_deref(),
            Some("That question already has an answer.")
        );
        assert!(ideas[0].pending().is_empty());
        assert_eq!(ideas[0].log.iter().map(|entry| entry.at).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn links_a_child_to_its_parent() {
        let mut ideas = ideas();
        let child = Idea {
            id: "child".into(),
            tab: "helper".into(),
            note: None,
            parent: Some("feature".into()),
            log: Vec::new(),
        };
        assert_eq!(assign(&mut ideas, child.clone(), agent()), Ok(true));
        assert_eq!(assign(&mut ideas, child, agent()), Ok(false));
        assert_eq!(ideas[0].log[0].event, Event::Child { idea: "child".into(), tab: "helper".into() });
        let other = Idea { id: "child".into(), tab: "peer".into(), note: None, parent: None, log: Vec::new() };
        assert!(assign(&mut ideas, other, Actor::Nucleus).is_err());
    }

    #[test]
    fn tracks_steps_blockers_and_results() {
        let mut ideas = ideas();
        let mut run = |by: Actor, event: Event| record(&mut ideas, "feature", by, event);
        let step = |id: &str, text: &str| Event::Step { id: id.into(), text: text.into() };
        assert!(run(agent(), step("parse", "Parse")).is_ok());
        assert!(run(agent(), step("write", "Write")).is_ok());
        assert!(run(agent(), step("parse", "Other")).is_err());
        assert!(run(Actor::Tab("peer".into()), Event::Done { step: "parse".into() }).is_err());
        assert!(matches!(run(agent(), Event::Done { step: "parse".into() }), Ok(Recorded::New(_))));
        assert!(matches!(run(Actor::Nucleus, Event::Done { step: "parse".into() }), Ok(Recorded::Repeated(_))));
        assert!(run(agent(), Event::Unblocked { blocker: "parse".into() }).is_err());
        assert!(run(agent(), Event::Blocker { id: "key".into(), text: "No key".into() }).is_ok());
        assert!(run(agent(), Event::Result { text: "Parser done".into() }).is_ok());
        assert!(run(agent(), Event::Action { text: "Read the loader".into() }).is_ok());
        assert!(matches!(run(agent(), Event::Result { text: "Parser done".into() }), Ok(Recorded::Repeated(_))));
        assert_eq!(ideas[0].progress(), (1, 2));
        assert_eq!(ideas[0].steps(), [("Parse", true), ("Write", false)]);
        assert_eq!(ideas[0].blockers(), ["No key"]);
        assert_eq!(ideas[0].results(), ["Parser done"]);
        assert!(record(&mut ideas, "feature", agent(), Event::Unblocked { blocker: "key".into() }).is_ok());
        assert!(ideas[0].blockers().is_empty());
    }

    #[test]
    fn logs_the_messages_an_idea_agent_sends_and_gets() {
        let mut ideas = ideas();
        let worker = Idea { id: "docs".into(), tab: "helper".into(), note: None, parent: None, log: Vec::new() };
        assert_eq!(assign(&mut ideas, worker, Actor::Nucleus), Ok(true));
        let helper = Actor::Tab("helper".into());
        assert!(log(&mut ideas, Actor::Nucleus, agent(), "Use the new schema.\nDetails follow."));
        assert!(log(&mut ideas, agent(), helper.clone(), "Take the docs."));
        assert!(log(&mut ideas, Actor::Nucli, Actor::Nucleus, "[nucli] tab helper (docs): finished. See it."));
        assert!(log(&mut ideas, Actor::Nucli, agent(), "[nucli] review 1 approved by the user: 2 files staged."));
        assert!(!log(&mut ideas, Actor::Nucli, agent(), "[nucli] idea feature: answer to question q: A"));
        assert!(!log(&mut ideas, Actor::Nucleus, Actor::Tab("other".into()), "Hello"));
        let texts = |idea: &Idea| -> Vec<(u64, String)> {
            idea.log
                .iter()
                .filter_map(|entry| match &entry.event {
                    Event::Message { text, .. } => Some((entry.at, text.clone())),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            texts(&ideas[0]),
            [
                (1, "Use the new schema.".to_string()),
                (2, "Take the docs.".to_string()),
                (4, "[nucli] review 1 approved by the user: 2 files staged.".to_string())
            ]
        );
        assert_eq!(
            texts(&ideas[1]),
            [(2, "Take the docs.".to_string()), (3, "[nucli] tab helper (docs): finished. See it.".to_string())]
        );
    }

    #[test]
    fn survives_a_restart() {
        let mut ideas = ideas();
        let ask = Event::Question { id: "q".into(), text: "Which?".into(), options: Vec::new() };
        assert!(record(&mut ideas, "feature", agent(), ask).is_ok());
        let file = crate::persist::NucleusFile { ideas: ideas.clone(), ..Default::default() };
        let back: crate::persist::NucleusFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(back.ideas, ideas);
    }
}
