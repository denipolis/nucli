use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Actor {
    User,
    Nucleus,
    Tab(String),
}

impl Actor {
    pub(crate) fn manages(&self) -> bool {
        matches!(self, Self::User | Self::Nucleus)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Report {
    Step,
    Progress,
    Blocker,
    Result,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Event {
    Report { id: String, kind: Report, text: String },
    Question { id: String, text: String, options: Vec<String> },
    Answer { question: String, text: String },
    Child { idea: String, tab: String },
}

#[derive(Deserialize, Serialize)]
struct Activity {
    sequence: usize,
    by: Actor,
    #[serde(flatten)]
    event: Event,
}

#[derive(Deserialize, Serialize)]
struct Assignment {
    id: String,
    tab: String,
    note: Option<String>,
    parent: Option<String>,
    by: Actor,
}

#[derive(Deserialize, Serialize)]
struct Idea {
    #[serde(flatten)]
    assignment: Assignment,
    activity: Vec<Activity>,
}

impl Idea {
    fn assigned_to(&self, actor: &Actor) -> bool {
        matches!(actor, Actor::Tab(id) if *id == self.assignment.tab)
    }

    fn append(&mut self, by: Actor, event: Event) -> &Activity {
        let sequence = self.activity.len() + 1;
        self.activity.push(Activity { sequence, by, event });
        &self.activity[sequence - 1]
    }

    fn question(&self, id: &str) -> Option<&Activity> {
        self.activity.iter().find(|entry| matches!(&entry.event, Event::Question { id: known, .. } if known == id))
    }

    fn answer(&self, id: &str) -> Option<&Activity> {
        self.activity.iter().find(|entry| matches!(&entry.event, Event::Answer { question, .. } if question == id))
    }

    fn pending(&self) -> Vec<&str> {
        self.activity
            .iter()
            .filter_map(|entry| match &entry.event {
                Event::Question { id, .. } if self.answer(id).is_none() => Some(id.as_str()),
                _ => None,
            })
            .collect()
    }
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    ideas: Vec<Idea>,
}

pub(crate) enum Command {
    List,
    Show(String),
    Assign { idea: String, query: String, target: Result<String, String>, note: Option<String>, parent: Option<String> },
    Record(String, Event),
    Read(String, String),
}

pub(crate) enum Notice {
    Assigned { idea: String, tab: String },
    Asked { idea: String, question: String },
    Answered { idea: String, question: String, tab: String },
}

pub(crate) struct Outcome {
    pub text: String,
    pub notice: Option<Notice>,
    changed: bool,
}

impl Outcome {
    fn new(value: impl Serialize) -> Result<Self, String> {
        let text = serde_json::to_string(&value).map_err(|error| error.to_string())?;
        Ok(Self { text, notice: None, changed: false })
    }

    fn changed(mut self, notice: Option<Notice>) -> Self {
        self.changed = true;
        self.notice = notice;
        self
    }
}

impl State {
    fn visible(&self, id: &str, actor: &Actor) -> Result<usize, String> {
        self.ideas
            .iter()
            .position(|idea| idea.assignment.id == id && (actor.manages() || idea.assigned_to(actor)))
            .ok_or_else(|| format!("No visible idea {id}. Run `nucli idea list`."))
    }

    fn run(&mut self, actor: Actor, command: Command) -> Result<Outcome, String> {
        match command {
            Command::List => {
                #[derive(Serialize)]
                struct Summary<'a> {
                    #[serde(flatten)]
                    assignment: &'a Assignment,
                    pending: Vec<&'a str>,
                }
                let visible: Vec<_> = self
                    .ideas
                    .iter()
                    .filter(|idea| actor.manages() || idea.assigned_to(&actor))
                    .map(|idea| Summary { assignment: &idea.assignment, pending: idea.pending() })
                    .collect();
                Outcome::new(visible)
            }
            Command::Show(id) => Outcome::new(&self.ideas[self.visible(&id, &actor)?]),
            Command::Read(id, question) => {
                #[derive(Serialize)]
                struct Question<'a> {
                    question: &'a Activity,
                    answer: Option<&'a Activity>,
                }
                let idea = &self.ideas[self.visible(&id, &actor)?];
                let asked = idea.question(&question).ok_or("No such question in this idea.")?;
                Outcome::new(Question { question: asked, answer: idea.answer(&question) })
            }
            Command::Assign { idea, query, target, note, parent } => {
                let parent_index = if let Some(parent) = &parent {
                    let index = self.visible(parent, &actor)?;
                    if !self.ideas[index].assigned_to(&actor) {
                        return Err("Only the assignee can link a child agent.".into());
                    }
                    Some(index)
                } else {
                    if !actor.manages() {
                        return Err("Only the user or Nucleus can assign an idea.".into());
                    }
                    None
                };
                if let Some(known) = self.ideas.iter().find(|known| known.assignment.id == idea) {
                    let known = &known.assignment;
                    let same_tab =
                        target.as_ref().map_or_else(|_| known.tab.starts_with(&query), |tab| *tab == known.tab);
                    if same_tab && known.note == note && known.parent == parent {
                        return Outcome::new(known);
                    }
                    return Err("That idea ID already has an assignment.".into());
                }
                let tab = target?;
                if let Some(index) = parent_index {
                    self.ideas[index].append(actor.clone(), Event::Child { idea: idea.clone(), tab: tab.clone() });
                }
                let assignment = Assignment { id: idea.clone(), tab: tab.clone(), note, parent, by: actor };
                let outcome = Outcome::new(&assignment)?.changed(Some(Notice::Assigned { idea, tab }));
                self.ideas.push(Idea { assignment, activity: Vec::new() });
                Ok(outcome)
            }
            Command::Record(id, event) => {
                let index = self.visible(&id, &actor)?;
                self.ideas[index].record(id, actor, event)
            }
        }
    }
}

impl Idea {
    fn record(&mut self, idea: String, actor: Actor, event: Event) -> Result<Outcome, String> {
        let (previous, notice, conflict) = match &event {
            Event::Answer { question, .. } => {
                if !actor.manages() {
                    return Err("Only the user or Nucleus can answer a question.".into());
                }
                if self.question(question).is_none() {
                    return Err("No such question in this idea.".into());
                }
                (
                    self.answer(question),
                    Some(Notice::Answered { idea, question: question.clone(), tab: self.assignment.tab.clone() }),
                    "That question already has an answer.",
                )
            }
            Event::Report { id, .. } | Event::Question { id, .. } => {
                if !self.assigned_to(&actor) {
                    return Err("Only the assignee can report work or ask a question.".into());
                }
                let previous = self.activity.iter().find(|entry| match &entry.event {
                    Event::Report { id: known, .. } | Event::Question { id: known, .. } => known == id,
                    _ => false,
                });
                let notice =
                    matches!(event, Event::Question { .. }).then(|| Notice::Asked { idea, question: id.clone() });
                (previous, notice, "That activity ID is already in use.")
            }
            Event::Child { .. } => return Err("Use `nucli idea child` to link a child agent.".into()),
        };
        if let Some(previous) = previous {
            return if previous.by == actor && previous.event == event {
                Outcome::new(previous)
            } else {
                Err(conflict.into())
            };
        }
        let activity = self.append(actor, event);
        Ok(Outcome::new(activity)?.changed(notice))
    }
}

pub(crate) fn execute(dir: &Path, workspace: &str, actor: Actor, command: Command) -> Result<Outcome, String> {
    let workspace = uuid::Uuid::parse_str(workspace).map_err(|_| "Invalid workspace ID.")?;
    let path = dir.join(format!("{workspace}.json"));
    let error = |error: std::io::Error| format!("Could not access idea state: {}.", error.kind());
    let _lock = if matches!(command, Command::Assign { .. } | Command::Record(..)) {
        fs::create_dir_all(dir).map_err(error)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .map_err(error)?;
        lock.lock().map_err(error)?;
        Some(lock)
    } else {
        None
    };
    let mut state = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<State>(&bytes).map_err(|_| "Could not read idea state JSON.")?,
        Err(error) if error.kind() == ErrorKind::NotFound => State::default(),
        Err(reason) => return Err(error(reason)),
    };
    let outcome = state.run(actor, command)?;
    if outcome.changed {
        let bytes = serde_json::to_vec(&state).map_err(|error| error.to_string())?;
        nucli_core::uplink::devices::write_private(&path, &bytes).map_err(error)?;
    }
    Ok(outcome)
}
