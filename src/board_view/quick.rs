use std::path::PathBuf;

use gpui::{AnyElement, App, Context, IntoElement, SharedString, StatefulInteractiveElement, Styled, Window, px};

use super::drag::{self, Action, Decision};
use super::{Card, Column, agent_status, cards, locate};
use crate::ideas::Pick;
use crate::store::Workspace;
use crate::theme::Theme;
use crate::window::WorkspaceView;
use crate::{icons, note_ui, nucleus, nucleus_actions, nucleus_view};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quick {
    Start,
    OpenNote,
    MarkDone,
    Watch,
    Send,
    OpenChat,
    Answer,
    Unblock,
    MoveToTodo,
    Changes,
    Land,
    Approve,
    RequestChanges,
    Reopen,
}

struct Available {
    moves: [Decision; 5],
    watch: bool,
    send: bool,
    changes: bool,
    reopen: bool,
}

fn actions(column: Column, available: &Available) -> Vec<Quick> {
    use Quick::*;
    let target = |column: Column| available.moves[column as usize];
    let work = target(Column::Working);
    let finish = target(Column::Done);
    match column {
        Column::Todo => [
            (work == Decision::Ask(Action::Start)).then_some(Start),
            (work == Decision::Ask(Action::Answer)).then_some(Answer),
            (work == Decision::Ask(Action::Unblock)).then_some(Unblock),
            (work == Decision::Ask(Action::Send)).then_some(Send),
            Some(OpenNote),
            (finish == Decision::Now(Action::Check)).then_some(MarkDone),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Column::Working => [available.watch.then_some(Watch), available.send.then_some(Send), Some(OpenChat)]
            .into_iter()
            .flatten()
            .collect(),
        Column::NeedsYou => [
            (work == Decision::Ask(Action::Answer)).then_some(Answer),
            (work == Decision::Ask(Action::Unblock)).then_some(Unblock),
            available.watch.then_some(Watch),
            (target(Column::Todo) == Decision::Now(Action::MoveToTodo)).then_some(MoveToTodo),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Column::Review => [
            available.changes.then_some(Changes),
            (finish == Decision::Ask(Action::Land)).then_some(Land),
            (finish == Decision::Ask(Action::Approve)).then_some(Approve),
            (work == Decision::Ask(Action::RequestChanges)).then_some(RequestChanges),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Column::Done => available.reopen.then_some(Reopen).into_iter().collect(),
    }
}

impl Quick {
    fn icon(self) -> (&'static str, &'static str) {
        match self {
            Self::Start => (icons::AGENT, "Start an agent"),
            Self::OpenNote => (icons::NOTE, "Open note"),
            Self::MarkDone => (icons::CHECK, "Mark done"),
            Self::Watch => (icons::EYE, "Watch agent"),
            Self::Send => (icons::SEND, "Send a message"),
            Self::OpenChat => (icons::NUCLEUS, "Open in Chat"),
            Self::Answer => (icons::REPLY, "Answer question"),
            Self::Unblock => (icons::CONTINUE, "Clear blocker"),
            Self::MoveToTodo => (icons::CLOCK, "Move to To do"),
            Self::Changes => (icons::CHANGES, "Review changes"),
            Self::Land => (icons::BRANCH, "Land branch"),
            Self::Approve => (icons::CHECK, "Approve review"),
            Self::RequestChanges => (icons::EDIT, "Request changes"),
            Self::Reopen => (icons::RESTART, "Reopen"),
        }
    }

    fn target(self) -> Option<Column> {
        match self {
            Self::Start | Self::Answer | Self::Unblock | Self::RequestChanges => Some(Column::Working),
            Self::MarkDone | Self::Land | Self::Approve => Some(Column::Done),
            _ => None,
        }
    }
}

fn changes(state: &Workspace, card: &Card) -> Option<PathBuf> {
    let project = card.tab.as_ref().and_then(|tab| state.project_of(tab))?;
    (!project.is_scratch()).then(|| project.path.clone())
}

fn available(view: &WorkspaceView, state: &Workspace, card: &Card, cx: &App) -> Available {
    let tab = card.tab.as_ref().and_then(|tab| view.store(cx).session(tab)).map(|tab| tab.read(cx));
    let writable = !nucleus::watch_only(view, cx);
    Available {
        moves: drag::choices(view, state, card, cx),
        watch: tab.is_some(),
        send: writable
            && tab.is_some_and(|tab| {
                tab.is_running()
                    && tab.activity != crate::session::Activity::Waiting
                    && tab.remote.as_ref().is_none_or(|remote| remote.control && remote.online)
            }),
        changes: changes(state, card).is_some(),
        reopen: writable && card.column == Column::Done,
    }
}

pub(super) fn answers(view: &WorkspaceView, state: &Workspace, card: &Card, cx: &App) -> bool {
    actions(card.column, &available(view, state, card, cx)).contains(&Quick::Answer)
}

pub(super) fn buttons(
    view: &WorkspaceView,
    state: &Workspace,
    card: &Card,
    group: &SharedString,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> Vec<AnyElement> {
    actions(card.column, &available(view, state, card, cx))
        .into_iter()
        .enumerate()
        .map(|(index, action)| {
            let (glyph, tooltip) = action.icon();
            let key = card.key.clone();
            nucleus_view::hover_action(format!("board-quick-{key}-{index}"), group.clone(), glyph, tooltip, theme)
                .w(px(note_ui::MARK))
                .text_center()
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    run(view, &key, action, window, cx);
                }))
                .into_any_element()
        })
        .collect()
}

fn run(view: &mut WorkspaceView, key: &str, action: Quick, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let cards = cards(state, |tab| agent_status(view, state, tab, cx));
    let Some((card, _)) = locate(&cards, Some(key)) else { return };
    if !actions(card.column, &available(view, state, card, cx)).contains(&action) {
        return;
    }
    if let Some(target) = action.target() {
        drag::transition(view, key, card.column, target, window, cx);
        return;
    }
    match action {
        Quick::OpenNote | Quick::OpenChat => {
            nucleus::go_to_chat(view, window, cx);
            nucleus_view::flash(view, card.chat_note(), cx);
        }
        Quick::Watch => nucleus::watch(view, card.tab.clone(), window, cx),
        Quick::Send if card.column == Column::Todo => {
            drag::transition(view, key, card.column, Column::Working, window, cx);
        }
        Quick::Send => {
            if let Some(tab) = &card.tab {
                nucleus_actions::message_agent(view, tab, window, cx);
            }
        }
        Quick::MoveToTodo => drag::move_to_todo(view, key, cx),
        Quick::Changes => {
            if let Some(project) = changes(state, card) {
                let tab = crate::nucleus_tabs::Tab::View(crate::persist::View::Changes, project);
                nucleus::select_tab(view, tab, window, cx);
            }
        }
        Quick::Reopen => nucleus_actions::pick(view, &card.idea, Pick::Reopen, cx),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Decision::{Ask, Now, Refuse};
    use Quick::*;

    #[test]
    fn offers_contextual_actions_in_each_column() {
        let mut available = Available {
            moves: [Refuse, Ask(Action::Start), Refuse, Refuse, Now(Action::Check)],
            watch: false,
            send: false,
            changes: false,
            reopen: false,
        };
        assert_eq!(actions(Column::Todo, &available), [Start, OpenNote, MarkDone]);
        available.watch = true;
        available.send = true;
        assert_eq!(actions(Column::Working, &available), [Watch, Send, OpenChat]);
        available.moves = [Now(Action::MoveToTodo), Ask(Action::Answer), Refuse, Refuse, Refuse];
        assert_eq!(actions(Column::NeedsYou, &available), [Answer, Watch, MoveToTodo]);
        available.moves[1] = Ask(Action::Unblock);
        assert_eq!(actions(Column::NeedsYou, &available), [Unblock, Watch, MoveToTodo]);
        available.moves = [Refuse, Ask(Action::RequestChanges), Refuse, Refuse, Ask(Action::Approve)];
        available.changes = true;
        assert_eq!(actions(Column::Review, &available), [Changes, Approve, RequestChanges]);
        available.moves = [Refuse, Refuse, Refuse, Refuse, Ask(Action::Land)];
        assert_eq!(actions(Column::Review, &available), [Changes, Land]);
        available.reopen = true;
        assert_eq!(actions(Column::Done, &available), [Reopen]);
    }

    #[test]
    fn read_only_cards_offer_navigation() {
        let available = Available { moves: [Refuse; 5], watch: true, send: false, changes: true, reopen: false };
        assert_eq!(actions(Column::Todo, &available), [OpenNote]);
        assert_eq!(actions(Column::Working, &available), [Watch, OpenChat]);
        assert_eq!(actions(Column::NeedsYou, &available), [Watch]);
        assert_eq!(actions(Column::Review, &available), [Changes]);
        assert!(actions(Column::Done, &available).is_empty());
    }
}
