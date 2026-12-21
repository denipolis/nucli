use gpui::{App, AppContext, Context, Div, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, px};

use crate::palette::{Item, Palette};
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, menu, note_ui, nucleus, ui};

#[derive(Clone)]
pub(crate) struct Reply {
    idea: String,
    item: String,
    tab: Option<String>,
    task: bool,
}

impl Reply {
    pub fn new(state: &Workspace, idea: &str, item: impl Into<String>, cx: &App) -> Option<Self> {
        let allowed = state.host.is_none() || crate::uplink::remote_actions::control(&state.id, cx);
        allowed.then(|| Self::to(idea, item))
    }

    pub(super) fn to(idea: &str, item: impl Into<String>) -> Self {
        Self { idea: idea.to_owned(), item: item.into(), tab: None, task: false }
    }

    pub fn for_task(state: &Workspace, idea: &str, title: &str, cx: &App) -> Option<Self> {
        Self::new(state, idea, format!("task: {title}"), cx).map(|mut reply| {
            reply.task = true;
            reply
        })
    }

    pub fn on_tab(mut self, tab: &str) -> Self {
        self.tab = Some(tab.to_owned());
        self
    }

    pub fn button(&self, id: impl Into<SharedString>, cx: &Context<WorkspaceView>) -> Stateful<Div> {
        let reply = self.clone();
        note_ui::icon_action(id, icons::REPLY, if self.task { "Reply to task" } else { "Reply" }, &ui::theme(cx))
            .w(px(note_ui::MARK))
            .text_center()
            .self_start()
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                reply.open(view, window, cx);
            }))
    }

    pub fn menu(&self) -> menu::Item {
        let reply = self.clone();
        menu::action(if self.task { "Reply to task…" } else { "Reply…" }, move |view, window, cx| {
            reply.open(view, window, cx)
        })
    }

    fn open(&self, view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
        if nucleus::watch_only(view, cx) {
            return;
        }
        let title = format!("Reply · {}", self.item.lines().next().unwrap_or(&self.idea));
        let reply = self.clone();
        if self.task {
            crate::answer::dialog(view, &title, &[], 0, window, cx, move |view, answer, cx| {
                reply.send(view, &answer.text, cx);
            });
            return;
        }
        let send = Item::new("Send reply", move |view, _, cx| reply.send(view, &view.prompt_text, cx));
        let palette = cx.new(|cx| Palette::note_editor(&title, "", send, cx));
        view.show_palette(palette, window, cx);
    }

    fn send(&self, view: &WorkspaceView, text: &str, cx: &mut App) {
        let text = text.trim();
        if text.is_empty() || nucleus::watch_only(view, cx) {
            return;
        }
        let Some(state) = view.state(cx) else { return };
        let store = view.store(cx);
        let Some(idea) = state.nucleus.ideas.iter().find(|idea| idea.id == self.idea) else {
            crate::actions::alert(&view.workspace, "Reply not sent", "The idea is gone.".into(), cx);
            return;
        };
        let agent = self.tab.as_deref().or(idea.tab.as_deref());
        let target = recipient(agent, state.nucleus.tab.as_deref(), |tab| {
            store.session(tab).is_some_and(|session| session.read(cx).is_running())
        });
        let Some(session) = target.and_then(|tab| store.session(tab)).cloned() else {
            crate::actions::alert(
                &view.workspace,
                "Reply not sent",
                "There is no running agent for this idea or workspace.".into(),
                cx,
            );
            return;
        };
        let reply = format!("In reply to {} on idea {}\n\n{text}", self.item, self.idea);
        if state.host.is_none() {
            session.update(cx, |session, _| session.inbox.push(reply));
        } else if crate::answer::can_answer(session.read(cx))
            && session.read(cx).activity != crate::session::Activity::Waiting
            && session.read(cx).asked(&session.read(cx).terminal.screen_lines()).is_none()
        {
            session.update(cx, |session, cx| session.say(&reply, cx));
        } else {
            crate::actions::alert(&view.workspace, "Reply not sent", "The agent is waiting for an answer.".into(), cx);
        }
    }
}

fn recipient<'a>(agent: Option<&'a str>, nucleus: Option<&'a str>, running: impl Fn(&str) -> bool) -> Option<&'a str> {
    agent.filter(|tab| running(tab)).or_else(|| nucleus.filter(|tab| running(tab)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_go_to_the_agent_when_it_runs() {
        assert_eq!(recipient(Some("worker"), Some("coordinator"), |_| true), Some("worker"));
        assert_eq!(recipient(Some("worker"), Some("coordinator"), |tab| tab == "coordinator"), Some("coordinator"));
        assert_eq!(recipient(Some("worker"), Some("coordinator"), |_| false), None);
    }

    #[test]
    fn replies_without_an_agent_go_to_the_nucleus() {
        assert_eq!(recipient(None, Some("coordinator"), |_| true), Some("coordinator"));
        assert_eq!(recipient(None, None, |_| true), None);
    }
}
