use std::collections::HashSet;

use gpui::App;
use serde::{Deserialize, Serialize};

use crate::persist::{Check, Note, Side};
use crate::store;
use crate::theme::ItemColor;

mod text;

pub use text::{migrate, project};

pub const PLAN: &str = "plan";
pub const VERSION: u32 = 1;
pub const REJECTED_FOR: std::time::Duration = std::time::Duration::from_secs(300);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    User,
    Nucleus,
    Nucli,
    Tab(String),
    Fork(String),
}

impl Actor {
    pub fn manages(&self) -> bool {
        matches!(self, Self::User | Self::Nucleus)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Step {
        id: String,
        text: String,
    },
    Done {
        step: String,
    },
    Action {
        text: String,
    },
    Blocker {
        id: String,
        text: String,
    },
    Unblocked {
        blocker: String,
    },
    Result {
        text: String,
    },
    Question {
        id: String,
        text: String,
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<String>,
    },
    Answer {
        question: String,
        text: String,
    },
    Child {
        idea: String,
        tab: String,
    },
    Message {
        to: Actor,
        text: String,
    },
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

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    #[serde(alias = "postponed")]
    Todo,
    Working,
    Blocked,
    Review,
    Done,
    Dropped,
}

impl Status {
    pub const ALL: [Status; 6] =
        [Status::Todo, Status::Working, Status::Blocked, Status::Review, Status::Done, Status::Dropped];
    pub const GROUPS: [Status; 5] = [Status::Working, Status::Blocked, Status::Review, Status::Todo, Status::Done];

    pub fn name(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::Working => "working",
            Status::Blocked => "blocked",
            Status::Review => "review",
            Status::Done => "done",
            Status::Dropped => "dropped",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Status::Todo => "To Do",
            Status::Working => "Working",
            Status::Blocked => "Has Blockers",
            Status::Review => "Review",
            Status::Done => "Done",
            Status::Dropped => "Not needed",
        }
    }

    pub fn parse(text: &str) -> Option<Status> {
        let text = text.trim().to_lowercase().replace(['-', '_'], " ");
        let found = match text.as_str() {
            "todo" | "to do" => Status::Todo,
            "blocked" | "has blockers" | "needs you" => Status::Blocked,
            "not needed" | "closed" => Status::Dropped,
            _ => *Status::ALL.iter().find(|status| status.name() == text)?,
        };
        Some(found)
    }

    pub fn saved(text: &str) -> Option<Status> {
        serde_json::from_value(text.trim().to_lowercase().into()).ok()
    }

    pub fn open(self) -> bool {
        !matches!(self, Status::Done | Status::Dropped)
    }

    pub fn group(self) -> Status {
        if self == Status::Dropped { Status::Done } else { self }
    }

    fn is_todo(&self) -> bool {
        *self == Status::Todo
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Idea {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab: Option<String>,
    #[serde(default, skip_serializing_if = "Status::is_todo")]
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ItemColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parked_note: Option<Note>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub parked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fork: Option<crate::idea_fork::Fork>,
    #[serde(skip)]
    pub check: Option<Check>,
}

impl Idea {
    pub fn title(&self) -> &str {
        if self.title.is_empty() { &self.id } else { &self.title }
    }

    pub fn checking(&self) -> bool {
        self.check == Some(Check::Pending)
    }

    pub fn rejected(&self) -> Option<&str> {
        match &self.check {
            Some(Check::Rejected(reason, at)) if at.elapsed() < REJECTED_FOR => Some(reason),
            _ => None,
        }
    }

    pub fn visible_to(&self, actor: &Actor) -> bool {
        actor.manages() || self.assigned_to(actor)
    }

    fn assigned_to(&self, actor: &Actor) -> bool {
        matches!(actor, Actor::Tab(tab) if Some(tab) == self.tab.as_ref())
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

    pub fn open_blockers(&self) -> Vec<(&str, &str)> {
        self.log
            .iter()
            .filter_map(|entry| match &entry.event {
                Event::Blocker { id, text } if self.closed(id).is_none() => Some((id.as_str(), text.as_str())),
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
        self.open_questions().filter(|entry| !matches!(entry.by, Actor::Fork(_))).collect()
    }

    pub(crate) fn open_questions(&self) -> impl Iterator<Item = &Entry> {
        self.log.iter().filter(|entry| matches!(&entry.event, Event::Question { id, .. } if self.closed(id).is_none()))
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
    if let Some(known) = ideas.iter_mut().find(|known| known.id == idea.id) {
        let same = known.tab == idea.tab && known.parent == idea.parent;
        return match (same, known.parent == idea.parent && by.manages()) {
            (true, _) => Ok(false),
            (false, true) => {
                known.tab = idea.tab;
                Ok(true)
            }
            (false, false) => Err(format!("Idea {} is already assigned.", idea.id)),
        };
    }
    if let Some(parent) = &idea.parent {
        let at = next(ideas);
        let parent = ideas.iter_mut().find(|known| known.id == *parent).ok_or("No such parent idea.")?;
        if let Some(tab) = &idea.tab {
            let event = Event::Child { idea: idea.id.clone(), tab: tab.clone() };
            parent.log.push(Entry { at, time: now(), by, event });
        }
    }
    ideas.push(idea);
    Ok(true)
}

pub fn family<'a>(ideas: &'a [Idea], root: &'a Idea) -> Vec<&'a Idea> {
    let mut found = vec![root];
    let mut index = 0;
    while let Some(parent) = found.get(index).map(|parent| parent.id.as_str()) {
        found.extend(ideas.iter().filter(|child| child.parent.as_deref() == Some(parent)));
        index += 1;
    }
    found
}

pub fn ancestors<'a>(ideas: &'a [Idea], idea: &'a Idea) -> impl Iterator<Item = &'a Idea> {
    std::iter::successors(Some(idea), |member| {
        let parent = member.parent.as_ref()?;
        ideas.iter().find(|known| known.id == *parent)
    })
    .skip(1)
}

pub fn pending_questions<'a>(ideas: &'a [Idea], family: &[&'a Idea]) -> Vec<(&'a Idea, &'a Entry)> {
    let own = family.iter().flat_map(|&member| member.pending().into_iter().map(move |entry| (member, entry)));
    let inherited = family.first().into_iter().flat_map(|root| {
        ancestors(ideas, root).flat_map(move |owner| {
            owner.pending().into_iter().filter_map(move |entry| match &entry.event {
                Event::Question { about: Some(about), .. } if about == &root.id => Some((owner, entry)),
                _ => None,
            })
        })
    });
    own.chain(inherited).collect()
}

#[derive(Clone, Copy, Debug)]
pub enum Need<'a> {
    Agent { owner: &'a Idea, tab: &'a str },
    Question { owner: &'a Idea, entry: &'a Entry },
    Blocker { owner: &'a Idea, id: &'a str, text: &'a str },
}

impl Need<'_> {
    pub fn text(&self) -> String {
        match self {
            Need::Agent { owner, .. } => format!("{} waits for you", owner.title()),
            Need::Question { entry, .. } => match &entry.event {
                Event::Question { text, .. } => text.clone(),
                _ => String::new(),
            },
            Need::Blocker { text, .. } => (*text).to_string(),
        }
    }

    pub fn owner(&self) -> &Idea {
        match self {
            Need::Agent { owner, .. } | Need::Question { owner, .. } | Need::Blocker { owner, .. } => owner,
        }
    }
}

pub fn needs<'a>(ideas: &'a [Idea], family: &[&'a Idea], waiting: impl Fn(&str) -> bool) -> Vec<Need<'a>> {
    let mut found: Vec<Need> =
        pending_questions(ideas, family).into_iter().map(|(owner, entry)| Need::Question { owner, entry }).collect();
    let mut tabs = HashSet::new();
    for &owner in family {
        if let Some(tab) = owner.tab.as_deref().filter(|tab| waiting(tab) && tabs.insert(*tab)) {
            found.push(Need::Agent { owner, tab });
        }
    }
    for &owner in family {
        for entry in &owner.log {
            if let Event::Blocker { id, text } = &entry.event
                && owner.closed(id).is_none()
            {
                found.push(Need::Blocker { owner, id, text });
            }
        }
    }
    found
}

pub fn children<'a>(ideas: &'a [Idea], parent: &'a str) -> impl Iterator<Item = &'a Idea> + 'a {
    ideas.iter().filter(move |idea| idea.parent.as_deref() == Some(parent))
}

pub fn work(ideas: &[Idea]) -> Vec<&Idea> {
    ideas.iter().filter(|idea| idea.id != PLAN && idea.parent.as_deref().is_none_or(|parent| parent == PLAN)).collect()
}

pub fn shown<'a>(ideas: &'a [Idea], card: &'a str) -> Vec<&'a Idea> {
    match card {
        PLAN => work(ideas),
        _ => children(ideas, card).collect(),
    }
}

pub fn progress(family: &[&Idea]) -> (usize, usize) {
    let children = family.iter().skip(1);
    let (done, total) =
        children.fold((0, 0), |(done, total), idea| (done + usize::from(!idea.status.open()), total + 1));
    family
        .iter()
        .map(|member| member.progress())
        .fold((done, total), |(done, total), (steps, count)| (done + steps, total + count))
}

pub fn card<'a>(ideas: &'a [Idea], idea: &'a Idea) -> Option<&'a str> {
    std::iter::successors(Some(idea), |member| ideas.iter().find(|known| Some(&known.id) == member.parent.as_ref()))
        .find_map(|member| member.note.as_deref())
}

pub fn color(ideas: &[Idea], idea: &Idea) -> Option<ItemColor> {
    std::iter::successors(Some(idea), |member| ideas.iter().find(|known| Some(&known.id) == member.parent.as_ref()))
        .find_map(|member| member.color)
}

pub fn of_note<'a>(ideas: &'a [Idea], note: &str) -> Option<&'a Idea> {
    ideas.iter().find(|idea| idea.note.as_deref() == Some(note))
}

pub fn fresh_id(ideas: &[Idea], title: &str) -> String {
    let base = crate::worktree::slug(title);
    let base = if base.is_empty() { "item".to_string() } else { base };
    let taken = |id: &str| ideas.iter().any(|idea| idea.id == id);
    (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|id| !taken(id)).unwrap_or(base)
}

pub fn ensure_note(notes: &mut Vec<Note>, idea: &mut Idea) {
    if idea.parent.is_none() && idea.note.is_none() {
        idea.note = Some(idea.id.clone());
    }
    if let Some(name) = idea.note.as_ref().filter(|name| !notes.iter().any(|note| note.name == **name)) {
        notes.push(Note { name: name.clone(), side: Side::Left, ..Default::default() });
    }
}

fn place_note(notes: &mut Vec<Note>, idea: &mut Idea, automatic: bool) {
    let mut note = idea.parked_note.take().unwrap_or_else(|| Note {
        name: idea.note.clone().unwrap_or_else(|| idea.id.clone()),
        side: Side::Left,
        ..Default::default()
    });
    let base = note.name.clone();
    let mut suffix = 2;
    while notes.iter().any(|existing| existing.name == note.name) {
        note.name = format!("{base}-{suffix}");
        suffix += 1;
    }
    note.automatic = automatic;
    idea.note = Some(note.name.clone());
    notes.push(note);
}

pub fn sync_notes(notes: &mut Vec<Note>, ideas: &mut [Idea]) {
    let parents: HashSet<String> = ideas.iter().filter_map(|idea| idea.parent.clone()).collect();
    for idea in ideas {
        let piece = idea.parent.as_deref() == Some(PLAN)
            && (parents.contains(&idea.id)
                || idea.tab.is_some()
                || idea.log.iter().any(|entry| matches!(entry.event, Event::Step { .. })));
        let root = idea.parent.is_none();
        if let Some(at) = notes.iter().position(|note| Some(&note.name) == idea.note.as_ref()) {
            if idea.hidden {
                idea.parked_note = Some(notes.remove(at));
            } else if !root && !piece && notes[at].automatic {
                idea.parked_note = Some(notes.remove(at));
                idea.note = None;
            }
        } else if (piece || root) && !idea.hidden {
            place_note(notes, idea, true);
        }
    }
}

pub fn card_shown(notes: &[Note], idea: &Idea) -> bool {
    idea.note.as_ref().is_some_and(|name| notes.iter().any(|note| note.name == *name))
}

pub fn hide(notes: &mut Vec<Note>, ideas: &mut [Idea], id: &str) -> bool {
    let Some(idea) = ideas.iter_mut().find(|idea| idea.id == id) else { return false };
    let Some(name) = idea.note.clone() else { return false };
    idea.hidden = true;
    if let Some(at) = notes.iter().position(|note| note.name == name) {
        idea.parked_note = Some(notes.remove(at));
    }
    true
}

pub fn show(notes: &mut Vec<Note>, ideas: &mut [Idea], id: &str) -> bool {
    let Some(idea) = ideas.iter_mut().find(|idea| idea.id == id) else { return false };
    idea.hidden = false;
    if card_shown(notes, idea) {
        return false;
    }
    place_note(notes, idea, false);
    true
}

pub fn ensure_plan(notes: &mut Vec<Note>, ideas: &mut Vec<Idea>) {
    if !ideas.iter().any(|idea| idea.id == PLAN) {
        let mut plan = Idea { id: PLAN.into(), title: "Plan".into(), ..Default::default() };
        ensure_note(notes, &mut plan);
        ideas.insert(0, plan);
    }
}

pub fn remove(notes: &mut Vec<Note>, ideas: &mut Vec<Idea>, id: &str) -> bool {
    let Some(root) = ideas.iter().find(|idea| idea.id == id) else { return false };
    let gone: Vec<(String, Option<String>)> =
        family(ideas, root).iter().map(|idea| (idea.id.clone(), idea.note.clone())).collect();
    ideas.retain(|idea| !gone.iter().any(|(id, _)| *id == idea.id));
    notes.retain(|note| !gone.iter().any(|(_, name)| name.as_ref() == Some(&note.name)));
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    Nothing,
    Note,
    Card,
}

pub fn remove_note(notes: &mut Vec<Note>, ideas: &mut [Idea], name: &str) -> Removed {
    let owners: Vec<String> =
        ideas.iter().filter(|idea| idea.note.as_deref() == Some(name)).map(|idea| idea.id.clone()).collect();
    if owners.is_empty() {
        let before = notes.len();
        notes.retain(|note| note.name != name);
        return if notes.len() == before { Removed::Nothing } else { Removed::Note };
    }
    for id in owners {
        hide(notes, ideas, &id);
    }
    Removed::Card
}

pub struct Removal {
    pub title: String,
    pub children: usize,
}

pub fn removal(ideas: &[Idea], id: &str) -> Option<Removal> {
    let root = ideas.iter().find(|idea| idea.id == id)?;
    Some(Removal { title: root.title().to_string(), children: family(ideas, root).len() - 1 })
}

pub fn set_parent(ideas: &mut Vec<Idea>, id: &str, parent: Option<&str>) -> Result<(), String> {
    let at = ideas.iter().position(|idea| idea.id == id).ok_or_else(|| format!("No idea {id}."))?;
    if ideas[at].parent.as_deref() == parent {
        return Ok(());
    }
    if let Some(parent) = parent {
        let target = ideas.iter().find(|idea| idea.id == parent).ok_or_else(|| format!("No idea {parent}."))?;
        if family(ideas, &ideas[at]).iter().any(|member| member.id == target.id) {
            return Err(format!("Idea {parent} is {id} or one of its children."));
        }
    }
    let mut idea = ideas.remove(at);
    idea.parent = parent.map(String::from);
    ideas.push(idea);
    Ok(())
}

pub fn set_status(idea: &mut Idea, status: Status) {
    idea.status = status;
    idea.parked = false;
    if !status.open() || idea.checking() {
        idea.check = None;
    }
}

pub fn park(idea: &mut Idea) {
    set_status(idea, Status::Todo);
    idea.parked = true;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Check,
    Withdraw,
    Close,
    Reopen,
}

fn hint() -> String {
    crate::nucleus::skills::hint(crate::nucleus::skills::IDEAS)
}

const VERIFY: &str = ": verify it, then confirm it with `nucli idea check <idea>` or refuse it with `nucli idea reject <idea> <reason>`.";

pub fn pick(idea: &mut Idea, pick: Pick, verify: bool) -> String {
    let about = format!("\"{}\" (idea {})", idea.title(), idea.id);
    match pick {
        Pick::Check if verify => {
            idea.check = Some(Check::Pending);
            format!("[nucli] the user checked {about}{}{}", VERIFY.replace("<idea>", &idea.id), hint())
        }
        Pick::Check => {
            set_status(idea, Status::Done);
            format!("[nucli] the user checked {about}; it counts as done.")
        }
        Pick::Withdraw => {
            idea.check = None;
            format!("[nucli] the user unchecked {about} before you confirmed it: leave it open.")
        }
        Pick::Close => {
            set_status(idea, Status::Dropped);
            format!("[nucli] the user closed {about} as not needed: stop the work on it.{}", hint())
        }
        Pick::Reopen => {
            set_status(idea, Status::Todo);
            format!("[nucli] the user reopened {about}.{}", hint())
        }
    }
}

pub fn change<T>(
    workspace: &str,
    cx: &mut App,
    run: impl FnOnce(&mut crate::nucleus::Nucleus) -> Result<T, String>,
) -> Result<T, String> {
    store::store(cx).update(cx, |store, cx| {
        let state = store.workspace_mut(workspace).ok_or("The workspace is closed.")?;
        let done = run(&mut state.nucleus)?;
        sync_notes(&mut state.nucleus.notes, &mut state.nucleus.ideas);
        store.changed(cx);
        Ok(done)
    })
}

pub fn record(ideas: &mut [Idea], id: &str, by: Actor, event: Event) -> Result<Recorded, String> {
    record_with_approval(ideas, id, by, event, false)
}

fn record_with_approval(
    ideas: &mut [Idea],
    id: &str,
    by: Actor,
    event: Event,
    approved: bool,
) -> Result<Recorded, String> {
    let at = next(ideas);
    let index = ideas.iter().position(|idea| idea.id == id).ok_or_else(|| format!("No idea {id}."))?;
    let idea = &ideas[index];
    let allowed = match (&by, &event) {
        (Actor::Fork(_), Event::Step { .. } | Event::Question { .. }) => true,
        (Actor::Fork(_), _) => false,
        (_, Event::Answer { .. }) => by.manages(),
        (_, Event::Child { .. } | Event::Message { .. }) => {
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
    if let Event::Question { about: Some(about), .. } = &event
        && !ideas.iter().any(|target| target.id == *about && ancestors(ideas, target).any(|parent| parent.id == id))
    {
        return Err(format!("Idea {about} must be a descendant of {id}."));
    }
    let idea = &mut ideas[index];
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
        if matches!(&event, Event::Answer { .. })
            && let Some(declared) = idea.declared(key)
            && matches!(declared.by, Actor::Fork(_)) != approved
        {
            return Err("Answer the idea chat question in its approval dialog.".into());
        }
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
    if matches!(entry.event, Event::Question { .. } | Event::Blocker { .. }) {
        let mut up = Some(id.to_owned());
        while let Some(known) = up.take() {
            if let Some(idea) = ideas.iter_mut().find(|idea| idea.id == known) {
                idea.parked = false;
                up = idea.parent.clone();
            }
        }
    }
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
    for idea in ideas
        .iter_mut()
        .filter(|idea| idea.tab.as_ref().is_some_and(|known| tabs.iter().any(|tab| known.starts_with(tab.as_str()))))
    {
        let event = Event::Message { to: to.clone(), text: line.clone() };
        idea.log.push(Entry { at, time: now(), by: by.clone(), event });
        logged = true;
    }
    logged
}

pub(crate) fn handed_off(ideas: &mut [Idea], id: &str, text: &str) {
    let at = next(ideas);
    if let Some(idea) = ideas.iter_mut().find(|idea| idea.id == id) {
        let event = Event::Message { to: Actor::Nucleus, text: text.to_owned() };
        idea.log.push(Entry { at, time: now(), by: Actor::User, event });
    }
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

pub(crate) fn approve_fork_answer(
    ideas: &mut [Idea],
    idea: &str,
    question: &str,
    text: String,
) -> Result<Recorded, String> {
    record_with_approval(ideas, idea, Actor::User, Event::Answer { question: question.into(), text }, true)
}

pub fn record_in(workspace: &str, idea: &str, by: Actor, event: Event, cx: &mut App) -> Result<Recorded, String> {
    let store = store::store(cx);
    let (recorded, tab) = store.update(cx, |store, cx| {
        let state = store.workspace_mut(workspace).ok_or("The workspace is closed.")?;
        let recorded = record(&mut state.nucleus.ideas, idea, by.clone(), event)?;
        let tab = state.nucleus.ideas.iter().find(|known| known.id == idea).and_then(|known| known.tab.clone());
        if matches!(recorded, Recorded::New(_)) {
            sync_notes(&mut state.nucleus.notes, &mut state.nucleus.ideas);
            store.changed(cx);
        }
        Ok::<_, String>((recorded, tab))
    })?;
    if let Recorded::New(entry) = &recorded
        && !matches!(entry.by, Actor::Fork(_))
    {
        notify(workspace, idea, tab.as_deref(), entry, cx);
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

fn notify(workspace: &str, idea: &str, tab: Option<&str>, entry: &Entry, cx: &mut App) {
    let store = store::store(cx);
    if let Some(line) = agent_message(idea, entry)
        && let Some(session) = tab.and_then(|tab| store.read(cx).session(tab)).cloned()
    {
        session.update(cx, |session, _| session.inbox.push(line));
    }
    match &entry.event {
        Event::Question { id, text, options, about } if matches!(entry.by, Actor::Tab(_)) => {
            let subject = about.as_ref().map_or_else(String::new, |about| format!(" about idea {about}"));
            let tab = tab.unwrap_or_default();
            let title = store.read(cx).session(tab).map(|session| session.read(cx).display_title()).unwrap_or_default();
            let options = match options.is_empty() {
                true => String::new(),
                false => format!(" (options: {})", options.join(" | ")),
            };
            let line = format!(
                "[nucli] idea {idea}: tab {} ({title}) asks{subject}: {text}{options}. Answer it with `nucli idea answer {idea} {id} <answer>` once the user decides or when it is routine.{}",
                crate::control::short(tab),
                hint()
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
        let idea = Idea { id: "feature".into(), tab: Some("agent".into()), ..Default::default() };
        assert_eq!(assign(&mut ideas, idea, Actor::Nucleus), Ok(true));
        ideas
    }

    fn agent() -> Actor {
        Actor::Tab("agent".into())
    }

    fn board() -> (Vec<Note>, Vec<Idea>) {
        let mut notes = vec![Note { name: "free".into(), text: "sticky".into(), ..Default::default() }];
        let mut ideas = Vec::new();
        ensure_plan(&mut notes, &mut ideas);
        let work =
            Idea { id: "work".into(), parent: Some(PLAN.into()), tab: Some("agent".into()), ..Default::default() };
        let step = Idea { id: "step".into(), parent: Some("work".into()), ..Default::default() };
        ideas.extend([work, step]);
        let block = Event::Blocker { id: "key".into(), text: "No key".into() };
        record(&mut ideas, "work", Actor::Nucleus, block).unwrap();
        sync_notes(&mut notes, &mut ideas);
        (notes, ideas)
    }

    #[test]
    fn lists_every_question_blocker_and_waiting_agent_once() {
        let (_, mut ideas) = board();
        let ask = Event::Question { about: None, id: "q".into(), text: "Which db?".into(), options: Vec::new() };
        record(&mut ideas, "step", Actor::Nucleus, ask).unwrap();
        let more = Event::Blocker { id: "second".into(), text: "No access".into() };
        record(&mut ideas, "work", Actor::Nucleus, more).unwrap();
        let family = family(&ideas, ideas.iter().find(|idea| idea.id == "work").unwrap());
        let kinds = |needs: &[Need]| {
            needs
                .iter()
                .map(|need| match need {
                    Need::Question { .. } => "question",
                    Need::Agent { .. } => "agent",
                    Need::Blocker { .. } => "blocker",
                })
                .collect::<Vec<_>>()
        };
        let all = needs(&ideas, &family, |tab| tab == "agent");
        assert_eq!(kinds(&all), ["question", "agent", "blocker", "blocker"]);
        assert_eq!(all[0].text(), "Which db?");
        assert_eq!(all[2].text(), "No key");
        assert_eq!(kinds(&needs(&ideas, &family, |_| false)), ["question", "blocker", "blocker"]);
        let unblock = Event::Unblocked { blocker: "key".into() };
        record(&mut ideas, "work", Actor::Nucleus, unblock).unwrap();
        let family = super::family(&ideas, ideas.iter().find(|idea| idea.id == "work").unwrap());
        assert_eq!(
            needs(&ideas, &family, |_| false).iter().map(Need::text).collect::<Vec<_>>(),
            ["Which db?", "No access"]
        );
        let plan = ideas.iter().find(|idea| idea.id == PLAN).unwrap();
        assert_eq!(needs(&ideas, &super::family(&ideas, plan), |_| false).len(), 2);
    }

    #[test]
    fn removing_a_card_hides_its_idea_and_keeps_it() {
        let (mut notes, mut ideas) = board();
        let at = notes.iter().position(|note| note.name == "work").unwrap();
        notes[at].folded = true;
        notes[at].position = Some([5.0, 6.0]);
        let before = ideas.clone();
        assert_eq!(remove_note(&mut notes, &mut ideas, "work"), Removed::Card);
        assert!(notes.iter().all(|note| note.name != "work"));
        assert_eq!(ideas.len(), before.len());
        let work = ideas.iter().find(|idea| idea.id == "work").unwrap();
        assert!(work.hidden);
        assert_eq!(work.log, before.iter().find(|idea| idea.id == "work").unwrap().log);
        sync_notes(&mut notes, &mut ideas);
        assert!(notes.iter().all(|note| note.name != "work"));
        assert!(show(&mut notes, &mut ideas, "work"));
        let back = notes.iter().find(|note| note.name == "work").unwrap();
        assert!(back.folded && back.position == Some([5.0, 6.0]));
        assert!(!ideas.iter().find(|idea| idea.id == "work").unwrap().hidden);
        sync_notes(&mut notes, &mut ideas);
        assert_eq!(notes.iter().filter(|note| note.name == "work").count(), 1);
    }

    #[test]
    fn a_hidden_card_stays_hidden_when_its_idea_changes() {
        let (mut notes, mut ideas) = board();
        remove_note(&mut notes, &mut ideas, "work");
        let ask = Event::Question { about: None, id: "q".into(), text: "Which?".into(), options: Vec::new() };
        record(&mut ideas, "work", Actor::Nucleus, ask).unwrap();
        let block = Event::Blocker { id: "second".into(), text: "No access".into() };
        record(&mut ideas, "work", Actor::Nucleus, block).unwrap();
        sync_notes(&mut notes, &mut ideas);
        assert!(notes.iter().all(|note| note.name != "work"));
        let work = ideas.iter().find(|idea| idea.id == "work").unwrap();
        assert_eq!((work.pending().len(), work.blockers().len()), (1, 2));
    }

    #[test]
    fn removing_every_note_keeps_every_idea() {
        let (mut notes, mut ideas) = board();
        let names: Vec<String> = notes.iter().map(|note| note.name.clone()).collect();
        let outcomes: Vec<Removed> = names.iter().map(|name| remove_note(&mut notes, &mut ideas, name)).collect();
        assert!(outcomes.contains(&Removed::Note) && outcomes.contains(&Removed::Card));
        let before = board().1;
        assert_eq!(
            ideas.iter().map(|idea| &idea.id).collect::<Vec<_>>(),
            before.iter().map(|idea| &idea.id).collect::<Vec<_>>()
        );
        assert!(notes.is_empty());
        assert_eq!(remove_note(&mut notes, &mut ideas, "free"), Removed::Nothing);
        sync_notes(&mut notes, &mut ideas);
        assert!(notes.is_empty());
        assert!(ideas.iter().filter(|idea| idea.hidden).count() >= 2);
    }

    #[test]
    fn plan_and_steps_show_and_hide_like_any_card() {
        let (mut notes, mut ideas) = board();
        assert_eq!(remove_note(&mut notes, &mut ideas, PLAN), Removed::Card);
        assert!(ideas.iter().any(|idea| idea.id == PLAN && idea.hidden));
        assert!(show(&mut notes, &mut ideas, PLAN));
        assert!(!hide(&mut notes, &mut ideas, "step"));
        assert!(show(&mut notes, &mut ideas, "step"));
        sync_notes(&mut notes, &mut ideas);
        let step = ideas.iter().find(|idea| idea.id == "step").unwrap();
        assert!(card_shown(&notes, step));
        assert!(hide(&mut notes, &mut ideas, "step"));
        sync_notes(&mut notes, &mut ideas);
        assert!(!card_shown(&notes, ideas.iter().find(|idea| idea.id == "step").unwrap()));
    }

    #[test]
    fn hidden_cards_survive_a_restart_and_old_files_load_whole() {
        let (mut notes, mut ideas) = board();
        remove_note(&mut notes, &mut ideas, "work");
        let file = crate::persist::NucleusFile { notes, ideas: ideas.clone(), version: VERSION, ..Default::default() };
        let back: crate::persist::NucleusFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(back.ideas, ideas);
        let mut old: crate::persist::NucleusFile = serde_json::from_str(
            r#"{"version": 1, "notes": [{"name": "plan"}, {"name": "work", "folded": true}],
                "ideas": [{"id": "plan", "note": "plan"}, {"id": "work", "parent": "plan", "note": "work", "tab": "agent"}]}"#,
        )
        .unwrap();
        sync_notes(&mut old.notes, &mut old.ideas);
        assert_eq!(old.ideas.len(), 2);
        assert!(old.ideas.iter().all(|idea| !idea.hidden));
        assert!(old.notes.iter().any(|note| note.name == "work" && note.folded));
    }

    #[test]
    fn removing_an_idea_still_deletes_it_with_its_children() {
        let (mut notes, mut ideas) = board();
        assert!(remove(&mut notes, &mut ideas, "work"));
        assert!(ideas.iter().all(|idea| idea.id != "work" && idea.id != "step"));
        assert!(notes.iter().all(|note| note.name != "work"));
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
        let ask = Event::Question {
            about: None,
            id: "q".into(),
            text: "Which?".into(),
            options: vec!["A".into(), "B".into()],
        };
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
    fn reporting_follows_the_tab_assigned_by_a_manager() {
        let mut ideas = vec![Idea { id: "feature".into(), ..Default::default() }];
        let assignment = |tab: &str| Idea { id: "feature".into(), tab: Some(tab.into()), ..Default::default() };
        let report = || Event::Action { text: "Ran the fixtures".into() };
        let first = Actor::Tab("first-agent-tab".into());
        let next = Actor::Tab("next-agent-tab".into());
        assert_eq!(assign(&mut ideas, assignment("first-agent-tab"), Actor::User), Ok(true));
        assert!(ideas[0].visible_to(&first));
        assert!(record(&mut ideas, "feature", first.clone(), report()).is_ok());
        assert!(assign(&mut ideas, assignment("next-agent-tab"), first.clone()).is_err());
        assert!(!ideas[0].visible_to(&next));

        assert_eq!(assign(&mut ideas, assignment("next-agent-tab"), Actor::Nucleus), Ok(true));
        assert_eq!(assign(&mut ideas, assignment("next-agent-tab"), Actor::Nucleus), Ok(false));
        assert!(ideas[0].visible_to(&next));
        assert!(record(&mut ideas, "feature", next, report()).is_ok());
        assert!(!ideas[0].visible_to(&first));
        assert!(record(&mut ideas, "feature", first, report()).is_err());
    }

    #[test]
    fn links_a_child_to_its_parent() {
        let mut ideas = ideas();
        let child = Idea {
            id: "child".into(),
            tab: Some("helper".into()),
            parent: Some("feature".into()),
            ..Default::default()
        };
        assert_eq!(assign(&mut ideas, child.clone(), agent()), Ok(true));
        assert_eq!(assign(&mut ideas, child, agent()), Ok(false));
        assert_eq!(ideas[0].log[0].event, Event::Child { idea: "child".into(), tab: "helper".into() });
        let other = Idea { id: "child".into(), tab: Some("peer".into()), ..Default::default() };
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
        let worker = Idea { id: "docs".into(), tab: Some("helper".into()), ..Default::default() };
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
    fn parses_status_names_and_titles() {
        for status in Status::ALL {
            assert_eq!(Status::parse(status.name()), Some(status));
            assert_eq!(Status::parse(status.title()), Some(status));
        }
        assert_eq!(Status::parse("Needs you"), Some(Status::Blocked));
        assert_eq!(Status::parse("later"), None);
    }

    #[test]
    fn old_saved_state_reads_the_retired_status_as_todo() {
        assert_eq!(Status::parse("old name"), None);
        let old: Idea = serde_json::from_str(r#"{"id":"a","status":"postponed"}"#).unwrap();
        assert_eq!((old.status, old.parked), (Status::Todo, false));
        assert_eq!(Status::saved("Postponed"), Some(Status::Todo));
        assert_eq!(Status::parse("postponed"), None);
        let moved = Idea { status: Status::Done, ..Default::default() };
        assert!(!moved.parked);
        assert_eq!(Status::parse("Notes"), None);
    }

    #[test]
    fn moves_an_idea_under_another_and_refuses_a_cycle() {
        let mut ideas = vec![
            Idea { id: "a".into(), note: Some("a".into()), ..Default::default() },
            Idea { id: "b".into(), parent: Some("a".into()), ..Default::default() },
            Idea { id: "c".into(), note: Some("c".into()), ..Default::default() },
        ];
        assert!(set_parent(&mut ideas, "a", Some("b")).is_err());
        assert!(set_parent(&mut ideas, "c", Some("b")).is_ok());
        assert_eq!(family(&ideas, &ideas[0]).len(), 3);
        let mut notes = vec![Note { name: "a".into(), ..Default::default() }];
        assert!(remove(&mut notes, &mut ideas, "a"));
        assert!(ideas.is_empty() && notes.is_empty());
    }

    #[test]
    fn the_user_check_waits_for_the_nucleus() {
        let mut idea = Idea { id: "docs".into(), title: "Docs".into(), ..Default::default() };
        let told = pick(&mut idea, Pick::Check, true);
        assert!(told.starts_with("[nucli] the user checked \"Docs\" (idea docs): verify it"));
        assert!(idea.checking() && idea.status == Status::Todo);
        pick(&mut idea, Pick::Withdraw, true);
        assert!(!idea.checking());
        pick(&mut idea, Pick::Check, false);
        assert_eq!(idea.status, Status::Done);
        pick(&mut idea, Pick::Reopen, true);
        assert_eq!(idea.status, Status::Todo);
        assert!(pick(&mut idea, Pick::Close, true).contains("as not needed"));
        assert_eq!(idea.status, Status::Dropped);
    }

    #[test]
    fn survives_a_restart() {
        let mut ideas = ideas();
        let ask = Event::Question { about: None, id: "q".into(), text: "Which?".into(), options: Vec::new() };
        assert!(record(&mut ideas, "feature", agent(), ask).is_ok());
        let file = crate::persist::NucleusFile { ideas: ideas.clone(), ..Default::default() };
        let back: crate::persist::NucleusFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(back.ideas, ideas);
    }

    #[test]
    fn gives_saved_work_with_steps_or_an_agent_cards() {
        let mut file: crate::persist::NucleusFile = serde_json::from_str(
            r#"{
                "version": 1,
                "notes": [{"name": "plan"}, {"name": "legacy", "folded": true}],
                "ideas": [
                    {"id": "plan", "note": "plan"},
                    {"id": "alpha", "parent": "plan"},
                    {"id": "beta", "parent": "plan", "tab": "agent"},
                    {"id": "gamma", "parent": "plan"},
                    {"id": "delta", "parent": "plan"},
                    {"id": "step", "parent": "delta"},
                    {"id": "legacy", "parent": "delta", "note": "legacy"}
                ]
            }"#,
        )
        .unwrap();
        let step = Event::Step { id: "sample".into(), text: "Check sample".into() };
        record(&mut file.ideas, "alpha", Actor::User, step).unwrap();
        sync_notes(&mut file.notes, &mut file.ideas);
        assert_eq!(
            file.ideas.iter().map(|idea| idea.note.as_deref()).collect::<Vec<_>>(),
            [Some("plan"), Some("alpha"), Some("beta"), None, Some("delta"), None, Some("legacy")]
        );
        assert!(file.notes[1].folded);
        let saved = file.notes.clone();
        sync_notes(&mut file.notes, &mut file.ideas);
        assert_eq!(file.notes, saved);
    }

    #[test]
    fn keeps_an_automatic_cards_layout_when_the_idea_moves() {
        let (mut ideas, mut notes) = (Vec::new(), Vec::new());
        ensure_plan(&mut notes, &mut ideas);
        for (id, tab) in [("alpha", None), ("beta", Some("agent".into()))] {
            assign(
                &mut ideas,
                Idea { id: id.into(), tab, parent: Some(PLAN.into()), ..Default::default() },
                Actor::Nucleus,
            )
            .unwrap();
        }
        sync_notes(&mut notes, &mut ideas);
        let note = notes.iter_mut().find(|note| note.name == "beta").unwrap();
        note.folded = true;
        note.side = Side::Right;
        note.pinned = true;
        note.position = Some([40.0, 60.0]);
        let layout = note.clone();
        set_parent(&mut ideas, "beta", Some("alpha")).unwrap();
        sync_notes(&mut notes, &mut ideas);
        assert_eq!(card(&ideas, &ideas[2]), Some("alpha"));
        assert!(notes.iter().all(|note| note.name != "beta"));
        let saved = serde_json::to_string(&ideas).unwrap();
        let mut ideas = serde_json::from_str(&saved).unwrap();
        set_parent(&mut ideas, "beta", Some(PLAN)).unwrap();
        sync_notes(&mut notes, &mut ideas);
        assert_eq!(notes.iter().find(|note| note.name == "beta"), Some(&layout));
        assert!(notes.iter().all(|note| note.name != "alpha"));
    }
}
