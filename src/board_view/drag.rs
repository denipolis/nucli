use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Context, Div, FontWeight, IntoElement, ParentElement, Pixels, Render, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::{Answer, Card, Column, agent_status, answer_target, cards};
use crate::ideas::{Actor, Event, Status as IdeaStatus};
use crate::session::Activity;
use crate::store::Workspace;
use crate::theme::Theme;
use crate::uplink::protocol::NucleusAction;
use crate::window::WorkspaceView;
use crate::{icons, note_ui, nucleus, nucleus_actions, palette, review, settings, ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct State {
    editable: bool,
    checked: bool,
    parked: bool,
    working: bool,
    agent: bool,
    start: bool,
    answer: bool,
    blocker: bool,
    branch: bool,
    review: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Queue,
    MoveToTodo,
    Block,
    Check,
    Reopen,
    Start,
    Send,
    Answer,
    Unblock,
    RequestReview,
    MoveToReview,
    FinishWhileWorking,
    FinishBlocked,
    Resume,
    Land,
    Approve,
    RequestChanges,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Now(Action),
    Ask(Action),
    Refuse,
}

fn decision(state: State, source: Column, target: Column) -> Decision {
    use Action::*;
    use Column::*;
    use Decision::*;
    if !state.editable || source == target {
        return Refuse;
    }
    match (source, target) {
        (Done, Todo)
            if state.checked && !state.working && !state.answer && !state.blocker && !state.branch && !state.review =>
        {
            Now(Reopen)
        }
        (Done, _) => Refuse,
        (NeedsYou, Todo) => Now(MoveToTodo),
        (NeedsYou | Todo, Working) if state.answer => Ask(Answer),
        (NeedsYou | Todo, Working) if state.blocker => Ask(Unblock),
        (Todo, Done | Review) if state.parked && (state.answer || state.blocker) => Refuse,
        (NeedsYou, _) if state.answer || state.blocker => Refuse,
        (NeedsYou, Working) if state.agent => Ask(Resume),
        (NeedsYou, Done) if !state.working && !state.branch && !state.review => Ask(FinishBlocked),
        (Review, Working) if state.review => Ask(RequestChanges),
        (_, Done) if state.review && !state.working => Ask(Approve),
        (_, Done) if state.branch && !state.working => Ask(Land),
        (_, Done) if state.review || state.branch => Refuse,
        (_, Done) if state.working => Ask(FinishWhileWorking),
        (_, Done) => Now(Check),
        (Working, Review) if state.working && state.agent => Ask(RequestReview),
        (Working, Review) if !state.working => Now(MoveToReview),
        (_, Working) if state.branch => Refuse,
        (_, Working) if state.agent => Ask(Send),
        (_, Working) if state.start => Ask(Start),
        (Todo | Working, NeedsYou) => Now(Block),
        (Working, Todo) if !state.working => Now(Queue),
        _ => Refuse,
    }
}

fn refusal(state: State, source: Column, target: Column) -> &'static str {
    use Column::*;
    if !state.editable {
        "This Board is read only."
    } else if source == target {
        "The card is already there."
    } else if source == Done && target != Todo {
        "A done card can only reopen to To Do."
    } else if state.answer && matches!(source, NeedsYou | Todo) {
        "Answer its question first."
    } else if state.blocker && matches!(source, NeedsYou | Todo) {
        "Clear its blocker first."
    } else if state.working && matches!(target, Todo | Done) {
        "Its agent is still working."
    } else if state.review && matches!(target, Todo | Done) {
        "Decide its review first."
    } else if state.branch && matches!(target, Todo | Working | Done) {
        "Its branch has not landed."
    } else if target == Working {
        "It has no agent, and none can start."
    } else if target == Review && !state.agent {
        "It has no agent."
    } else if target == Review {
        "Only work in progress goes to review."
    } else if target == NeedsYou {
        "Only planned or running work can be blocked."
    } else {
        "Only planned work moves to To Do."
    }
}

struct Actions {
    state: State,
    agent: Option<String>,
    branch: Option<String>,
    review: Option<u64>,
    answer: Option<Answer>,
    blocker: Option<(String, String, String)>,
}

impl Actions {
    fn for_card(view: &WorkspaceView, state: &Workspace, card: &Card, cx: &App) -> Self {
        let session = |tab: &str| view.store(cx).session(tab).map(|session| session.read(cx));
        let running = |tab: &str| session(tab).is_some_and(|session| session.is_running());
        let waiting =
            |tab: &str| running(tab) && session(tab).is_some_and(|session| session.activity == Activity::Waiting);
        let editable = !nucleus::watch_only(view, cx);
        let checked =
            state.nucleus.ideas.iter().find(|idea| idea.id == card.idea).is_some_and(|idea| !idea.status.open());
        let working = card
            .tabs
            .iter()
            .any(|tab| running(tab) && session(tab).is_some_and(|session| session.activity == Activity::Working));
        let agent =
            card.tab.clone().filter(|tab| running(tab)).or_else(|| card.tabs.iter().find(|tab| running(tab)).cloned());
        let branch = card.tab.clone().filter(|tab| {
            session(tab).is_some_and(|session| session.own_branch().is_some() && session.activity != Activity::Working)
        });
        let review = card.tab.as_ref().and_then(|tab| review::for_agent(view, state, tab, cx));
        let answer = answer_target(state, card, waiting);
        let blocker = card.attention.as_ref().and_then(|attention| {
            let id = attention.blocker.clone()?;
            Some((attention.owner.clone(), id, attention.text.clone()))
        });
        let start = !checked
            && agent.is_none()
            && state.all_projects().any(|project| !project.is_scratch())
            && match state.host.is_some() {
                true => !nucleus_actions::starters(&state.id, cx).is_empty(),
                false => !nucleus::profiles(cx).is_empty(),
            };
        Self {
            state: State {
                editable,
                checked,
                parked: card.parked,
                working,
                agent: agent.is_some(),
                start,
                answer: answer.is_some(),
                blocker: blocker.is_some(),
                branch: branch.is_some(),
                review: review.is_some(),
            },
            agent,
            branch,
            review,
            answer,
            blocker,
        }
    }
}

#[derive(Clone)]
pub(super) struct DraggedCard {
    key: String,
    source: Column,
    state: State,
    preview: Preview,
}

impl DraggedCard {
    pub(super) fn accepts(&self, target: Column) -> bool {
        decision(self.state, self.source, target) != Decision::Refuse
    }
}

#[derive(Clone)]
struct Preview {
    title: String,
    project: String,
    progress: (usize, usize),
    width: Pixels,
    tint: gpui::Hsla,
    theme: Rc<Theme>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (done, total) = self.progress;
        let settings = settings::here(cx);
        div()
            .w(self.width)
            .font_family(settings::FONT)
            .text_size(px(settings.ui_font_size()))
            .line_height(px(settings.ui_line(1.5)))
            .bg(self.theme.selection)
            .border_1()
            .border_color(self.tint)
            .px(px(note_ui::PAD))
            .py(px(8.0))
            .child(
                div()
                    .line_clamp(3)
                    .text_ellipsis()
                    .font_weight(FontWeight::BOLD)
                    .text_color(self.theme.text)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap(px(note_ui::GAP))
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().text_color(self.theme.muted).child(self.project.clone()))
                    .child(note_ui::meter(done, total, self.tint, &self.theme)),
            )
    }
}

pub(super) fn tile(
    tile: Stateful<Div>,
    view: &WorkspaceView,
    state: &Workspace,
    card: &Card,
    width: Pixels,
    cx: &Context<WorkspaceView>,
) -> Stateful<Div> {
    let source = card.column;
    let actions = Actions::for_card(view, state, card, cx);
    let theme = ui::theme(cx);
    let dimmed = view.board.dragging.as_ref().is_some_and(|drag| drag.key == card.key);
    let view = cx.weak_entity();
    tile.when(dimmed, |tile| tile.opacity(0.35)).when(actions.state.editable, |tile| {
        tile.on_drag(
            DraggedCard {
                key: card.key.clone(),
                source,
                state: actions.state,
                preview: Preview {
                    title: card.title.clone(),
                    project: card.project.clone(),
                    progress: card.progress,
                    width: width - px(note_ui::PAD * 2.0),
                    tint: card.color.map_or(theme.accent, |color| color.color(theme.dark)),
                    theme,
                },
            },
            move |drag, _, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.board.dragging = Some(drag.clone());
                    view.board.drop_hint = None;
                    cx.notify();
                });
                cx.new(|_| drag.preview.clone())
            },
        )
    })
}

fn current(view: &WorkspaceView, key: &str, cx: &App) -> Option<(Card, Actions)> {
    let state = view.state(cx)?;
    let mut cards = cards(state, |id| agent_status(view, state, id, cx));
    let index = cards.iter().position(|card| card.key == key)?;
    let card = cards.swap_remove(index);
    let actions = Actions::for_card(view, state, &card, cx);
    Some((card, actions))
}

fn hint(view: &mut WorkspaceView, message: &'static str, cx: &mut Context<WorkspaceView>) {
    view.board.drop_hint = Some(message);
    cx.notify();
    cx.spawn(async move |view, cx| {
        cx.background_executor().timer(Duration::from_secs(3)).await;
        let _ = view.update(cx, |view, cx| {
            if view.board.drop_hint == Some(message) {
                view.board.drop_hint = None;
                cx.notify();
            }
        });
    })
    .detach();
}

pub(super) fn drop_card(
    view: &mut WorkspaceView,
    drag: &DraggedCard,
    target: Column,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    view.board.dragging = None;
    cx.notify();
    transition(view, &drag.key, drag.source, target, window, cx);
}

pub(super) fn choices(view: &WorkspaceView, state: &Workspace, card: &Card, cx: &App) -> [Decision; 5] {
    let actions = Actions::for_card(view, state, card, cx);
    super::COLUMNS.map(|target| decision(actions.state, card.column, target))
}

pub(super) fn transition(
    view: &mut WorkspaceView,
    key: &str,
    source: Column,
    target: Column,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some((card, actions)) = current(view, key, cx).filter(|(card, _)| card.column == source) else {
        hint(view, "This card changed.", cx);
        return;
    };
    match decision(actions.state, source, target) {
        Decision::Refuse => hint(view, refusal(actions.state, source, target), cx),
        Decision::Now(action) => apply(view, &card, action, cx),
        Decision::Ask(action) => ask(view, card, actions, action, target, window, cx),
    }
}

pub(super) fn move_to_todo(view: &mut WorkspaceView, key: &str, cx: &mut Context<WorkspaceView>) {
    if let Some((card, actions)) = current(view, key, cx)
        && decision(actions.state, card.column, Column::Todo) == Decision::Now(Action::MoveToTodo)
    {
        apply(view, &card, Action::MoveToTodo, cx);
    }
}

fn move_idea(workspace: &str, id: &str, status: IdeaStatus, cx: &mut App) {
    let idea = crate::store::store(cx)
        .read(cx)
        .workspace(workspace)
        .and_then(|state| state.nucleus.ideas.iter().find(|idea| idea.id == id))
        .cloned();
    if let Some(idea) = idea {
        nucleus_actions::move_item(workspace, &idea, status, cx);
    }
}

fn apply(view: &mut WorkspaceView, card: &Card, action: Action, cx: &mut Context<WorkspaceView>) {
    let status = match action {
        Action::Queue => IdeaStatus::Todo,
        Action::MoveToTodo => IdeaStatus::Todo,
        Action::Block => IdeaStatus::Blocked,
        Action::MoveToReview => IdeaStatus::Review,
        Action::Check | Action::FinishWhileWorking | Action::FinishBlocked => IdeaStatus::Done,
        Action::Reopen => {
            nucleus_actions::pick(view, &card.idea, crate::ideas::Pick::Reopen, cx);
            return;
        }
        _ => return,
    };
    move_idea(&view.workspace, &card.idea, status, cx);
}

fn ask(
    view: &mut WorkspaceView,
    card: Card,
    actions: Actions,
    action: Action,
    target: Column,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    match action {
        Action::Answer => {
            let planned = view
                .state(cx)
                .and_then(|state| state.nucleus.ideas.iter().find(|idea| idea.id == card.idea).map(|idea| idea.status));
            let resumed = move |view: &WorkspaceView, cx: &mut Context<WorkspaceView>| {
                let unchanged = view.state(cx).is_some_and(|state| {
                    state.nucleus.ideas.iter().any(|idea| idea.id == card.idea && Some(idea.status) == planned)
                });
                if unchanged {
                    move_idea(&view.workspace, &card.idea, IdeaStatus::Working, cx);
                }
            };
            match actions.answer {
                Some(Answer::Agent(tab)) => crate::answer::agent_then(view, &tab, 0, window, cx, resumed),
                Some(Answer::Idea(idea, question)) => {
                    crate::idea_view::answer_then(view, &idea, &question, 0, window, cx, resumed)
                }
                None => {}
            }
        }
        Action::Start => start(view, &card, window, cx),
        Action::RequestChanges => {
            if let Some(id) = actions.review {
                review::decline_then(view, id, window, cx, move |workspace, cx| {
                    move_idea(workspace, &card.idea, IdeaStatus::Working, cx);
                });
            }
        }
        _ => {
            let (label, placeholder) = match action {
                Action::Unblock => ("Clear blocker", "The agent will be notified"),
                Action::Send => ("Send task to agent", "Write a message for the agent"),
                Action::Resume => ("Clear blocker and send task", "Write a message for the agent"),
                Action::RequestReview => ("Ask the agent for review", "Optional instructions for the agent"),
                Action::FinishWhileWorking => ("Mark done while the agent is working", "The agent will keep running"),
                Action::FinishBlocked => ("Mark blocked task done", "Confirm the task is complete"),
                Action::Land => ("Land branch", "Confirm when the branch is ready to land"),
                Action::Approve => ("Approve review", "Optional next action for the agent"),
                _ => return,
            };
            let (target_title, _, _) = target.labels(&view.theme(cx));
            let subject = actions
                .blocker
                .as_ref()
                .filter(|_| action == Action::Unblock)
                .map_or(card.title.as_str(), |(_, _, text)| text);
            let title = format!("{target_title} · {subject}");
            note_ui::confirm(
                view,
                &title,
                placeholder,
                label,
                window,
                cx,
                Rc::new(move |view, _, cx| {
                    let Some((fresh, fresh_actions)) = current(view, &card.key, cx).filter(|(item, actions)| {
                        item.column == card.column
                            && decision(actions.state, item.column, target) == Decision::Ask(action)
                    }) else {
                        hint(view, "This card changed before you confirmed.", cx);
                        return;
                    };
                    if fresh_actions.agent != actions.agent
                        || fresh_actions.branch != actions.branch
                        || fresh_actions.blocker != actions.blocker
                        || fresh_actions.review != actions.review
                    {
                        hint(view, "This card changed before you confirmed.", cx);
                        return;
                    }
                    finish(view, &fresh, fresh_actions, action, cx);
                }),
            );
        }
    }
}

fn finish(view: &mut WorkspaceView, card: &Card, actions: Actions, action: Action, cx: &mut Context<WorkspaceView>) {
    match action {
        Action::Unblock => {
            let hosted = view.state(cx).is_some_and(|state| state.host.is_some());
            if let Some((idea, blocker, _)) = actions.blocker {
                if hosted {
                    let event = Event::Unblocked { blocker };
                    accepted_then(view, NucleusAction::IdeaEvent { idea, event }, &card.idea, IdeaStatus::Working, cx);
                    return;
                }
                match crate::ideas::record_in(&view.workspace, &idea, Actor::User, Event::Unblocked { blocker }, cx) {
                    Ok(_) => move_idea(&view.workspace, &card.idea, IdeaStatus::Working, cx),
                    Err(error) => crate::actions::alert(&view.workspace, "Idea not updated", error, cx),
                }
            }
        }
        Action::Send | Action::Resume | Action::RequestReview => {
            let text = view.prompt_text.trim();
            let text = if action == Action::RequestReview {
                format!("Please request a review for {} when it is ready. {text}", card.title)
            } else if text.is_empty() {
                hint(view, "Write a message to send this task to the agent.", cx);
                return;
            } else {
                text.to_owned()
            };
            if let Some(tab) = actions.agent {
                let workspace = view.workspace.clone();
                let idea = card.idea.clone();
                nucleus_actions::send_then(&view.workspace, &tab, text, cx, move |cx| {
                    if action != Action::RequestReview {
                        move_idea(&workspace, &idea, IdeaStatus::Working, cx);
                    }
                });
            }
        }
        Action::FinishWhileWorking | Action::FinishBlocked => apply(view, card, action, cx),
        Action::Land => {
            if let Some(tab) = actions.branch {
                let workspace = view.workspace.clone();
                let idea = card.idea.clone();
                nucleus_actions::land_then(&view.workspace, &tab, cx, move |cx| {
                    move_idea(&workspace, &idea, IdeaStatus::Done, cx);
                });
            }
        }
        Action::Approve => {
            let hosted = view.state(cx).is_some_and(|state| state.host.is_some());
            if let Some(id) = actions.review {
                let said = view.prompt_text.trim().to_owned();
                if hosted {
                    let action = NucleusAction::Approve { review: id, said };
                    if actions.branch.is_none() {
                        accepted_then(view, action, &card.idea, IdeaStatus::Done, cx);
                    } else {
                        crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
                    }
                    return;
                }
                match review::approve(&view.workspace, id, said, false, cx) {
                    Ok(()) if actions.branch.is_none() => apply(view, card, Action::Check, cx),
                    Ok(()) => {}
                    Err(error) => crate::actions::alert(&view.workspace, "Review decision", error, cx),
                }
            }
        }
        _ => {}
    }
}

fn accepted_then(
    view: &WorkspaceView,
    action: NucleusAction,
    idea: &str,
    status: IdeaStatus,
    cx: &mut Context<WorkspaceView>,
) {
    let accepted = crate::uplink::remote_actions::nucleus_accepted(&view.workspace, action, cx);
    let (workspace, idea) = (view.workspace.clone(), idea.to_string());
    cx.spawn(async move |_, cx| {
        if accepted.await {
            cx.update(|cx| move_idea(&workspace, &idea, status, cx));
        }
    })
    .detach();
}

fn start(view: &mut WorkspaceView, card: &Card, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let starters = nucleus_actions::starters(&view.workspace, cx);
    let mut items = Vec::new();
    for project in state.all_projects().filter(|project| !project.is_scratch()) {
        for starter in &starters {
            let (key, source) = (card.key.clone(), card.column);
            let path = project.path.to_string_lossy().to_string();
            let agent = starter.agent.clone();
            items.push(
                palette::Item::new(
                    format!("Start {} in {}", starter.name, project.display_name()),
                    move |view, _, cx| {
                        let Some((card, _)) = current(view, &key, cx).filter(|(card, actions)| {
                            card.column == source
                                && decision(actions.state, source, Column::Working) == Decision::Ask(Action::Start)
                        }) else {
                            hint(view, "This card changed before you confirmed.", cx);
                            return;
                        };
                        let idea = view
                            .state(cx)
                            .and_then(|state| state.nucleus.ideas.iter().find(|idea| idea.id == card.idea).cloned());
                        if let Some(idea) = idea {
                            nucleus_actions::start_with_prompt(
                                &view.workspace,
                                &idea,
                                path.clone(),
                                agent.clone(),
                                view.prompt_text.trim(),
                                cx,
                            );
                        }
                    },
                )
                .glyph(icons::AGENT, None),
            );
        }
    }
    if items.is_empty() {
        return;
    }
    view.prompt_text.clear();
    let palette = cx.new(|cx| {
        let mut palette = nucleus_actions::start_palette(&card.title, "Optional instructions for the agent", items, cx);
        palette.confirm_with_text(cx);
        palette
    });
    view.show_palette(palette, window, cx);
}

#[cfg(test)]
mod tests {
    use super::super::COLUMNS;
    use super::*;
    use Action::*;
    use Decision::{Ask, Now, Refuse};

    #[test]
    fn routes_every_column_pair_for_the_work_in_each_column() {
        let plan = State { editable: true, ..Default::default() };
        let states = [
            State { start: true, ..plan },
            State { working: true, agent: true, ..plan },
            State { answer: true, ..plan },
            State { review: true, ..plan },
            State { checked: true, ..plan },
        ];
        let expected = [
            [Refuse, Ask(Start), Now(Block), Refuse, Now(Check)],
            [Refuse, Refuse, Now(Block), Ask(RequestReview), Ask(FinishWhileWorking)],
            [Now(MoveToTodo), Ask(Answer), Refuse, Refuse, Refuse],
            [Refuse, Ask(RequestChanges), Refuse, Refuse, Ask(Approve)],
            [Now(Reopen), Refuse, Refuse, Refuse, Refuse],
        ];
        for (index, source) in COLUMNS.into_iter().enumerate() {
            for (target_index, target) in COLUMNS.into_iter().enumerate() {
                assert_eq!(
                    decision(states[index], source, target),
                    expected[index][target_index],
                    "{source:?} to {target:?}",
                );
                let readonly = State { editable: false, ..states[index] };
                assert_eq!(decision(readonly, source, target), Refuse);
            }
        }
    }

    #[test]
    fn says_why_a_card_cannot_move() {
        use Column::*;
        let plan = State { editable: true, ..Default::default() };
        assert_eq!(refusal(plan, Todo, Review), "It has no agent.");
        assert_eq!(refusal(plan, Todo, Working), "It has no agent, and none can start.");
        assert_eq!(refusal(State { working: true, agent: true, ..plan }, Working, Todo), "Its agent is still working.");
        assert_eq!(refusal(State { answer: true, ..plan }, NeedsYou, Done), "Answer its question first.");
        assert_eq!(refusal(plan, Done, Working), "A done card can only reopen to To Do.");
    }

    #[test]
    fn moves_to_todo_without_answering_and_requires_attention_to_resume() {
        use Column::*;
        let waiting = State { editable: true, answer: true, ..Default::default() };
        assert_eq!(decision(waiting, NeedsYou, Todo), Now(MoveToTodo));
        let blocked = State { blocker: true, answer: false, ..waiting };
        assert_eq!(decision(blocked, NeedsYou, Todo), Now(MoveToTodo));
        let parked = State { parked: true, ..waiting };
        assert_eq!(decision(parked, Todo, Working), Ask(Answer));
        assert_eq!(decision(parked, Todo, Done), Refuse);
        assert_eq!(decision(parked, Todo, NeedsYou), Now(Block));
    }

    #[test]
    fn routes_blockers_branch_landing_and_existing_agents() {
        use Column::*;
        let plan = State { editable: true, ..Default::default() };
        assert_eq!(decision(State { blocker: true, ..plan }, NeedsYou, Working), Ask(Unblock));
        assert_eq!(decision(State { agent: true, ..plan }, NeedsYou, Working), Ask(Resume));
        assert_eq!(decision(plan, NeedsYou, Done), Ask(FinishBlocked));
        assert_eq!(decision(State { branch: true, ..plan }, Review, Done), Ask(Land));
        assert_eq!(decision(State { branch: true, review: true, ..plan }, Review, Done), Ask(Approve));
        assert_eq!(decision(State { agent: true, ..plan }, Todo, Working), Ask(Send));
        assert_eq!(decision(plan, Working, Todo), Now(Queue));
        assert_eq!(decision(plan, Working, Review), Now(MoveToReview));
    }
}
