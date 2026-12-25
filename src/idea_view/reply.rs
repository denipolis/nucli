use gpui::{
    AnyElement, App, AppContext, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::palette::{Item, Palette};
use crate::session::{Activity, Kind, Session};
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, menu, note_ui, nucleus, ui};

pub(crate) const OPENING: &str = "In reply to ";
pub(crate) const PREVIEW: &str = "agent activity: ";

pub(crate) fn is_reply(line: &str) -> bool {
    line.starts_with(OPENING)
}

pub(crate) fn has_reply(text: &str) -> bool {
    text.contains(OPENING)
}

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
        if let Some(tab) = view.state(cx).and_then(|state| self.target(state, cx)).map(|it| it.read(cx).id.clone()) {
            crate::uplink::watch(&tab, cx);
        }
        if self.task {
            let reply = self.clone();
            crate::answer::dialog(view, &self.title(), &[], 0, window, cx, move |view, answer, cx| {
                reply.send(view, &answer.text, cx);
            });
            return;
        }
        self.edit(view, "", window, cx);
    }

    fn title(&self) -> String {
        format!("Reply · {}", crate::ideas::preview(&self.item, ""))
    }

    fn edit(&self, view: &mut WorkspaceView, text: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
        let reply = self.clone();
        let send = Item::new("Send reply", move |view, _, cx| reply.send(view, &view.prompt_text, cx));
        let palette = cx.new(|cx| Palette::note_editor(&self.title(), "", send, cx));
        palette.read(cx).input.clone().update(cx, |input, cx| input.insert(text, cx));
        view.show_palette(palette, window, cx);
    }

    fn refuse(&self, view: &WorkspaceView, text: &str, reason: &str, cx: &mut App) {
        if let Some(handle) = crate::store::store(cx).read(cx).windows.get(&view.workspace).copied() {
            let (reply, text) = (self.clone(), text.to_owned());
            cx.defer(move |cx| {
                let _ = handle.update(cx, |view, window, cx| reply.edit(view, &text, window, cx));
            });
        }
        crate::actions::alert(&view.workspace, "Reply not sent", reason.into(), cx);
    }

    fn body<'a>(&self, text: &'a str) -> Option<&'a str> {
        let body = if self.item.starts_with(PREVIEW) {
            let rest = text.rsplit_once(&format!("{OPENING}{PREVIEW}"))?.1;
            let (action, body) = rest.split_once(&format!(" on idea {}\n\n", self.idea))?;
            (!action.contains('\n')).then_some(body)?
        } else {
            text.rsplit_once(&self.heading())?.1
        };
        body.lines().next().map(str::trim)
    }

    fn heading(&self) -> String {
        format!("{OPENING}{} on idea {}\n\n", self.item, self.idea)
    }

    fn target<'a>(&'a self, state: &'a Workspace, cx: &'a App) -> Option<&'a gpui::Entity<Session>> {
        let store = crate::store::store(cx).read(cx);
        let idea = state.nucleus.ideas.iter().find(|idea| idea.id == self.idea)?;
        let agent = self.tab.as_deref().or(idea.tab.as_deref());
        let running = |tab: &str| store.session(tab).is_some_and(|session| session.read(cx).is_running());
        recipient(agent, state.nucleus.tab.as_deref(), running).and_then(|tab| store.session(tab))
    }

    pub fn sent(&self, state: &Workspace, cx: &App) -> Option<AnyElement> {
        let store = crate::store::store(cx).read(cx);
        let idea = state.nucleus.ideas.iter().find(|idea| idea.id == self.idea)?;
        let agent = self.tab.as_ref().or(idea.tab.as_ref());
        let sessions = || agent.into_iter().chain(&state.nucleus.tab).filter_map(|tab| store.session(tab));
        let queued = sessions().find_map(|it| it.read(cx).inbox.iter().rev().find_map(|text| self.body(text)));
        let said = || sessions().find_map(|it| it.read(cx).chat.replies().find_map(|text| self.body(text)));
        let (label, tip, text) = match queued {
            Some(text) => ("Reply queued", "Sent when the agent can take it", text),
            None => ("You replied", "Sent to the agent", said()?),
        };
        let theme = ui::theme(cx);
        let line = div()
            .id(SharedString::from(format!("reply-sent-{}-{}", self.idea, self.item)))
            .flex()
            .gap(px(note_ui::GAP))
            .pr(px(note_ui::END))
            .text_color(if queued.is_some() { theme.orange } else { theme.muted })
            .tooltip(ui::tooltip(format!("{tip}: {text}")))
            .child(note_ui::mark(if queued.is_some() { icons::CLOCK } else { icons::REPLY }, theme.faint))
            .child(div().flex_1().min_w_0().truncate().child(format!("{label}: {text}")));
        Some(line.into_any_element())
    }

    fn send(&self, view: &WorkspaceView, text: &str, cx: &mut App) {
        let text = text.trim();
        if text.is_empty() || nucleus::watch_only(view, cx) {
            return;
        }
        let Some(state) = view.state(cx) else { return };
        if !state.nucleus.ideas.iter().any(|idea| idea.id == self.idea) {
            return self.refuse(view, text, "The idea is gone.", cx);
        }
        let Some(session) = self.target(state, cx).cloned() else {
            return self.refuse(view, text, "There is no running agent for this idea or workspace.", cx);
        };
        let (reply, local) = (format!("{}{text}", self.heading()), state.host.is_none());
        let current = session.read(cx);
        let asks = current.activity == Activity::Waiting || current.asked(&current.terminal.screen_lines()).is_some();
        let starts = current.pending.is_some() || current.kind == Kind::Agent && current.running_agent.is_none();
        if local && (asks || starts || current.holds_inbox()) {
            session.update(cx, |session, _| session.inbox.push(reply));
        } else if !asks && crate::answer::can_answer(current) && (local || current.output_age().is_some()) {
            session.update(cx, |session, cx| session.say(&reply, cx));
        } else {
            let reason = match (asks, crate::answer::can_answer(current)) {
                (true, _) => "The agent is waiting for an answer.",
                (_, false) => "The computer is not connected.",
                _ => "The agent is still loading. Send the reply again.",
            };
            return self.refuse(view, text, reason, cx);
        }
        if local {
            let tab = session.read(cx).id.clone();
            crate::store::store(cx).update(cx, |store, cx| {
                crate::ideas::log_message(store, &tab, crate::ideas::Actor::User, text, cx);
                store.changed(cx);
            });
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
    fn finds_what_the_user_replied_to_an_item() {
        let reply = Reply::to("garden", "blocker soil: No soil test");
        let sent = format!("{}Use the old one\nand say so\n[nucli] tab 1 idles", reply.heading());
        assert!(is_reply(&sent));
        assert_eq!(reply.body(&sent), Some("Use the old one"));
        assert_eq!(reply.body(&format!("[nucli] tab 1 idles\n{sent}")), Some("Use the old one"));
        assert_eq!(reply.body(&format!("{sent}\n{}Newer", reply.heading())), Some("Newer"));
        assert_eq!(Reply::to("garden", "blocker water: No hose").body(&sent), None);
    }

    #[test]
    fn finds_the_reply_to_an_agent_whose_activity_moved_on() {
        let sent = format!("{}Slow down", Reply::to("garden", format!("{PREVIEW}digs a hole")).heading());
        assert_eq!(Reply::to("garden", format!("{PREVIEW}plants a tree")).body(&sent), Some("Slow down"));
        assert_eq!(Reply::to("shed", format!("{PREVIEW}digs a hole")).body(&sent), None);
        assert_eq!(Reply::to("garden", "idea: Garden").body(&sent), None);
    }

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
