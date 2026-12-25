use gpui::Context;
use serde::{Deserialize, Serialize};

use crate::agents::{AgentKind, AgentProfile};
use crate::messages::{Message, Role};
use crate::session::{Kind, Session};
use crate::store::{self, Store, Workspace};
use crate::{nucleus, settings};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Fork {
    pub id: String,
    pub profile: String,
    pub model: Option<String>,
    pub proposal: Option<Proposal>,
    pub handoffs: Vec<Handoff>,
    conversation: Option<String>,
    earlier: Vec<Turn>,
    turns: Vec<Turn>,
    #[serde(skip)]
    pub tab: Option<String>,
    #[serde(skip)]
    pub starting: bool,
    #[serde(skip)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Proposal {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Handoff {
    pub id: String,
    pub text: String,
    pub sent: bool,
}

impl Handoff {
    fn line(&self, idea: &crate::ideas::Idea) -> String {
        let id = crate::control::short(&self.id);
        format!("[nucli] handoff {id} from {}: {}", crate::idea_view::mention(idea), self.text)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Turn {
    user: bool,
    text: String,
}

impl Fork {
    fn approve(&mut self, id: &str, text: &str) -> bool {
        if self.handoffs.iter().any(|handoff| handoff.id == id) {
            return false;
        }
        if self.proposal.as_ref().is_some_and(|proposal| proposal.id == id) {
            self.proposal = None;
        }
        self.handoffs.push(Handoff { id: id.to_owned(), text: text.to_owned(), sent: false });
        true
    }

    pub fn messages(&self) -> impl Iterator<Item = Message> + '_ {
        self.earlier
            .iter()
            .chain(&self.turns)
            .map(|turn| Message::new(if turn.user { Role::User } else { Role::Assistant }, turn.text.clone()))
    }

    fn capture(&mut self, session: &Session) -> bool {
        let turns: Vec<_> = session
            .chat
            .messages
            .iter()
            .filter(|message| matches!(message.role, Role::User | Role::Assistant) && !message.text.trim().is_empty())
            .map(|message| Turn { user: message.role == Role::User, text: message.text.clone() })
            .collect();
        let changed = self.conversation != session.conversation || (!turns.is_empty() && self.turns != turns);
        if changed {
            self.conversation.clone_from(&session.conversation);
            if !turns.is_empty() {
                self.turns = turns;
            }
        }
        changed
    }
}

fn launch_profile(
    workspace: &Workspace,
    settings: &settings::Settings,
) -> Result<(AgentProfile, Option<String>), String> {
    let agents = nucleus::Agents::of(workspace, settings);
    let config = &settings.nucleus;
    let profile = match config.fork_profile.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => agents.allowed.iter().find(|profile| profile.id == name),
        None => agents.default_profile(),
    }
    .ok_or("Choose an allowed profile for idea chat in Nucleus settings.")?;
    let kind = profile
        .kind()
        .filter(|_| crate::agent_info::format(&crate::agents::command_name(&profile.executable)).is_some());
    let Some(kind) = kind else { return Err("Idea chat requires a profile with a readable transcript.".into()) };
    let allowed = agents.models_of(&profile.id);
    let override_model = config.fork_model.as_deref().map(str::trim).filter(|model| !model.is_empty());
    let model = match (kind.model_flag(), override_model, allowed) {
        (None, None, None) => None,
        (None, _, _) => return Err("The idea chat profile does not support a model override.".into()),
        (Some(_), Some(model), allowed) if allowed.is_none_or(|models| models.iter().any(|entry| entry == model)) => {
            Some(model.to_owned())
        }
        (Some(_), Some(_), _) => return Err("The idea chat model is outside the profile's allowed model list.".into()),
        (Some(_), None, Some(models)) => {
            models.iter().find(|model| economical(model)).or_else(|| models.first()).cloned()
        }
        (Some(_), None, None) => match kind {
            AgentKind::Claude => Some("haiku".into()),
            _ => None,
        },
    };
    Ok((profile.clone(), model))
}

fn economical(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| matches!(part, "mini" | "flash" | "haiku" | "small" | "lite"))
}

impl Store {
    pub(crate) fn fork_for_tab(&self, tab: &str) -> Option<(&Workspace, &crate::ideas::Idea, &Fork)> {
        self.workspaces.iter().filter(|workspace| !workspace.closed).find_map(|workspace| {
            workspace.nucleus.ideas.iter().find_map(|idea| {
                let fork = idea.fork.as_ref()?;
                (fork.tab.as_deref() == Some(tab)).then_some((workspace, idea, fork))
            })
        })
    }

    pub(crate) fn send_to_fork(
        &mut self,
        workspace: &str,
        idea: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let state = self
            .workspace(workspace)
            .filter(|state| !state.closed && state.host.is_none())
            .ok_or("Idea chat is available on the host workspace.")?;
        let (profile, model) = launch_profile(state, settings::of(cx, workspace))?;
        let known = state.nucleus.ideas.iter().find(|known| known.id == idea).ok_or("The idea is gone.")?;
        let tab = known.fork.as_ref().and_then(|fork| fork.tab.clone());
        if let Some(session) = tab.as_deref().and_then(|id| self.session(id)).cloned()
            && session.read(cx).is_running()
        {
            let current = session.read(cx);
            if current.profile.as_deref() != Some(&profile.id) || current.model != model {
                return Err("Stop the idea chat before applying its new profile or model.".into());
            }
            session.update(cx, |session, _| session.inbox.push(text));
            return Ok(());
        }
        let fork = self.fork_mut(workspace, idea).ok_or("The idea is gone.")?;
        if fork.starting {
            fork.queued.push(text);
            cx.notify();
            return Ok(());
        }
        if fork.id.is_empty() {
            fork.id = uuid::Uuid::new_v4().to_string();
        }
        fork.starting = true;
        fork.error = None;
        fork.queued.push(text);
        let key = fork.id.clone();
        let conversation = (fork.profile == profile.id).then(|| fork.conversation.clone()).flatten();
        let dir = nucleus::folder(workspace).join("ideas").join(&key);
        let instructions = instructions(idea);
        let (workspace, idea) = (workspace.to_owned(), idea.to_owned());
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async move {
                    nucleus::skills::instructions(&dir, &instructions)?;
                    let (conversation, resume) = store::resume_target(&profile, &dir, conversation);
                    let mut spec = store::spec(Kind::Agent, Some(profile), None, conversation, resume, dir);
                    spec.idea_fork = true;
                    spec.model = model;
                    Ok::<_, std::io::Error>(spec)
                })
                .await;
            let _ = this.update(cx, |store, cx| {
                let Some(fork) = store.fork_mut(&workspace, &idea).filter(|fork| fork.id == key && fork.starting)
                else {
                    return;
                };
                fork.starting = false;
                let spec = match ready {
                    Ok(spec) => spec,
                    Err(error) => {
                        fork.error = Some(format!("Could not prepare idea chat: {error}"));
                        store.changed(cx);
                        return;
                    }
                };
                let (resume, profile, model, conversation) = (
                    spec.resume,
                    spec.profile.as_ref().map(|profile| profile.id.clone()).unwrap_or_default(),
                    spec.model.clone(),
                    spec.conversation.clone(),
                );
                let id = store.spawn(spec, cx);
                if let Some(old) = tab {
                    store.sessions.remove(&old);
                }
                let fork = store.fork_mut(&workspace, &idea).expect("idea chat exists");
                if id.is_some() {
                    if !resume {
                        fork.earlier.append(&mut fork.turns);
                    }
                    fork.profile = profile;
                    fork.model = model;
                    fork.conversation = conversation;
                    fork.tab.clone_from(&id);
                } else {
                    fork.tab = None;
                    fork.error = Some("Could not start idea chat.".into());
                }
                let queued = if id.is_some() { std::mem::take(&mut fork.queued) } else { Vec::new() };
                if let Some(session) = id.as_ref().and_then(|id| store.session(id)) {
                    session.update(cx, |session, _| session.inbox.extend(queued));
                }
                store.changed(cx);
            });
        })
        .detach();
        Ok(())
    }

    pub(crate) fn answer_fork(
        &mut self,
        workspace: &str,
        root: &str,
        idea: &str,
        question: &str,
        text: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let state = self.workspace_mut(workspace).ok_or("The workspace is closed.")?;
        let recorded = crate::ideas::approve_fork_answer(&mut state.nucleus.ideas, idea, question, text.clone())?;
        if matches!(recorded, crate::ideas::Recorded::Repeated) {
            return Ok(());
        }
        self.changed(cx);
        self.send_to_fork(workspace, root, format!("[nucli] idea {idea}: answer to question {question}: {text}"), cx)
            .map_err(|error| format!("The answer is saved, but the idea chat did not get it. {error}"))
    }

    pub(crate) fn hand_off(
        &mut self,
        workspace: &str,
        idea: &str,
        id: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let fork = self.fork_mut(workspace, idea).ok_or("The idea is gone.")?;
        if !fork.approve(id, text) {
            return Ok(());
        }
        let state = self.workspace_mut(workspace).ok_or("The workspace is closed.")?;
        crate::ideas::handed_off(&mut state.nucleus.ideas, idea, text);
        self.changed(cx);
        self.queue_handoffs(cx);
        Ok(())
    }

    pub(crate) fn queue_handoffs(&mut self, cx: &mut Context<Self>) {
        for workspace in self.workspaces.iter().filter(|workspace| !workspace.closed) {
            let Some(nucleus) = workspace.nucleus.tab.as_ref().and_then(|id| self.sessions.get(id)) else { continue };
            for idea in &workspace.nucleus.ideas {
                for handoff in idea.fork.iter().flat_map(|fork| &fork.handoffs).filter(|handoff| !handoff.sent) {
                    let line = handoff.line(idea);
                    if !nucleus.read(cx).inbox.contains(&line) {
                        nucleus.update(cx, |nucleus, _| nucleus.inbox.push(line));
                    }
                }
            }
        }
    }

    pub(crate) fn saved_ideas(&self, workspace: &Workspace, cx: &gpui::App) -> Vec<crate::ideas::Idea> {
        let mut ideas = workspace.nucleus.ideas.clone();
        for fork in ideas.iter_mut().filter_map(|idea| idea.fork.as_mut()) {
            if let Some(session) = fork.tab.as_ref().and_then(|id| self.sessions.get(id)) {
                fork.queued.extend_from_slice(&session.read(cx).inbox);
            }
        }
        ideas
    }

    pub(crate) fn resume_forks(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let Some(state) = self.workspace_mut(workspace) else { return };
        let forks = state.nucleus.ideas.iter_mut().filter_map(|idea| Some((idea.id.clone(), idea.fork.as_mut()?)));
        let waiting: Vec<(String, String)> = forks
            .filter(|(_, fork)| fork.tab.is_none() && !fork.starting)
            .filter_map(|(idea, fork)| Some((idea, fork.queued.pop()?)))
            .collect();
        for (idea, text) in waiting {
            if let Err(error) = self.send_to_fork(workspace, &idea, text.clone(), cx)
                && let Some(fork) = self.fork_mut(workspace, &idea)
            {
                fork.queued.push(text);
                fork.error = Some(error);
            }
        }
    }

    pub(crate) fn handoffs_sent(&mut self, tab: &str, delivered: &str, cx: &mut Context<Self>) {
        let mut changed = false;
        for workspace in self.workspaces.iter_mut().filter(|workspace| workspace.nucleus.tab.as_deref() == Some(tab)) {
            for idea in &mut workspace.nucleus.ideas {
                let Some(mut fork) = idea.fork.take() else { continue };
                for handoff in fork.handoffs.iter_mut().filter(|handoff| !handoff.sent) {
                    handoff.sent = delivered.contains(&handoff.line(idea));
                    changed |= handoff.sent;
                }
                idea.fork = Some(fork);
            }
        }
        if changed {
            self.changed(cx);
        }
    }

    pub(crate) fn fork_mut(&mut self, workspace: &str, idea: &str) -> Option<&mut Fork> {
        let state = self.workspace_mut(workspace).filter(|state| !state.closed)?;
        let idea = state.nucleus.ideas.iter_mut().find(|known| known.id == idea)?;
        Some(idea.fork.get_or_insert_with(Fork::default))
    }

    pub(crate) fn refresh_forks(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for workspace in &mut self.workspaces {
            for fork in workspace.nucleus.ideas.iter_mut().filter_map(|idea| idea.fork.as_mut()) {
                if let Some(session) = fork.tab.as_ref().and_then(|id| self.sessions.get(id)) {
                    changed |= fork.capture(session.read(cx));
                    if !session.read(cx).is_running() && !session.read(cx).inbox.is_empty() {
                        fork.queued.extend(session.update(cx, |session, _| std::mem::take(&mut session.inbox)));
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.changed(cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn close_orphan_forks(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .sessions
            .iter()
            .filter(|(id, session)| session.read(cx).idea_fork && self.fork_for_tab(id).is_none())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(session) = self.sessions.remove(&id) {
                session.update(cx, |session, _| session.kill());
            }
        }
    }
}

fn instructions(idea: &str) -> String {
    format!(
        "# Idea chat\n\nWork on idea {idea} and its subplan only. Use `nucli idea show {idea}` to read it. Discuss the work and update its plan through `nucli idea`. Ask for a decision with `nucli idea ask {idea} QUESTION TEXT OPTION...` and wait for an approved answer. Offer clear options. Add --summary to idea text, steps and questions (one sentence, up to 120 characters), and keep full details in the text. When a decision is ready for the Nucleus, stage a concise summary with `nucli idea propose {idea} SUMMARY`. Keep replies concise.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_only_an_allowed_profile_and_model() {
        let workspace = Workspace::new("Sample");
        let mut settings = settings::Settings::default();
        let profile = |name: &str| AgentProfile {
            id: name.into(),
            name: name.into(),
            executable: "claude".into(),
            ..Default::default()
        };
        settings.agents = vec![profile("open"), profile("closed")];
        settings.nucleus.agents = Some(vec!["open".into()]);
        settings.nucleus.models.insert("open".into(), vec!["opus".into(), "haiku".into()]);
        let (chosen, model) = launch_profile(&workspace, &settings).unwrap();
        assert_eq!((chosen.name.as_str(), model.as_deref()), ("open", Some("haiku")));
        settings.nucleus.fork_model = Some("sonnet".into());
        assert!(launch_profile(&workspace, &settings).is_err());
        settings.nucleus.fork_model = None;
        settings.nucleus.fork_profile = Some("closed".into());
        assert!(launch_profile(&workspace, &settings).is_err());
    }

    #[test]
    fn an_approval_is_queued_once_and_survives_a_restart() {
        let mut fork =
            Fork { proposal: Some(Proposal { id: "one".into(), text: "Ship it".into() }), ..Default::default() };
        assert!(fork.approve("one", "Ship it"));
        assert!(!fork.approve("one", "Ship it"));
        assert!(fork.proposal.is_none());
        fork.queued.push("Prune the roses".into());
        let restored: Fork = serde_json::from_str(&serde_json::to_string(&fork).unwrap()).unwrap();
        assert_eq!(restored.handoffs, [Handoff { id: "one".into(), text: "Ship it".into(), sent: false }]);
        assert_eq!(restored.queued, ["Prune the roses"]);
    }
}
