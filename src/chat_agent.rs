use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, list, px,
};

use crate::chat::{Chat, Look, Row};
use crate::chat_text::Paint;
use crate::messages::{Message, Role};
use crate::session::Session;
use crate::{icons, spinner, ui};

pub struct AgentView {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub path: PathBuf,
    messages: Rc<Vec<Message>>,
    rows: Vec<Row>,
    list: ListState,
    pub expanded: HashSet<usize>,
    pub opened: HashSet<usize>,
    loaded: bool,
    arrived: Option<(std::ops::Range<usize>, std::time::Instant)>,
}

impl AgentView {
    pub fn remeasure(&self, row: usize) {
        self.list.remeasure_items(row..row + 1);
    }

    pub fn lay_out(&mut self, fold: bool) {
        if fold {
            self.expanded.clear();
        }
        self.list.remeasure();
    }

    pub fn messages(&self) -> Rc<Vec<Message>> {
        self.messages.clone()
    }

    pub fn row_of(&self, index: usize) -> Option<usize> {
        self.rows.iter().position(|row| row.end() > index)
    }
}

impl Chat {
    pub fn show_agent(&mut self, messages: Vec<Message>) -> bool {
        let Some(agent) = self.agent.as_mut() else { return false };
        if agent.loaded && *agent.messages == messages {
            return false;
        }
        let loaded = std::mem::replace(&mut agent.loaded, true);
        let first = agent
            .messages
            .iter()
            .zip(&messages)
            .position(|(old, new)| old != new)
            .unwrap_or(agent.messages.len().min(messages.len()));
        agent.messages = Rc::new(messages);
        let rows = crate::chat::rows(&agent.messages);
        let row = rows.iter().position(|row| row.end() > first).unwrap_or(rows.len());
        let old = agent.list.item_count();
        let row = row.min(old);
        agent.list.splice(row..old, rows.len() - row);
        if loaded && (old + 1..=old + crate::chat::ARRIVING).contains(&rows.len()) {
            agent.arrived = Some((old..rows.len(), std::time::Instant::now()));
        }
        agent.rows = rows;
        true
    }
}

impl Session {
    pub fn view_agent(
        &mut self,
        id: String,
        label: String,
        kind: String,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.chat.capable {
            return;
        }
        if !self.chat.shown {
            self.toggle_chat(window, cx);
        }
        self.chat.selection.clear();
        self.chat.agent = Some(AgentView {
            id,
            label,
            kind,
            path: path.clone(),
            messages: Rc::new(Vec::new()),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Bottom, px(400.0)),
            expanded: HashSet::new(),
            opened: HashSet::new(),
            loaded: false,
            arrived: None,
        });
        cx.notify();
        if self.remote.is_some() {
            let agent = self.chat.agent.as_ref().map(|agent| agent.id.clone());
            crate::uplink::chat::watch_agent(self, agent, cx);
            return;
        }
        let format =
            self.agent().map_or(crate::transcript::Format::Claude, |agent| crate::subagents::format(agent.kind));
        cx.spawn(async move |session, cx| {
            let target = path.clone();
            let messages = cx.background_executor().spawn(async move { crate::messages::read(&target, format) }).await;
            let _ = session.update(cx, |session, cx| {
                if session.chat.agent.as_ref().is_some_and(|agent| agent.path == path) {
                    session.chat.show_agent(messages);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_conversation(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if crate::store::store(cx).read(cx).sessions.contains_key(id) {
            crate::store::store(cx).update(cx, |store, cx| store.show_tab(id, cx));
            return;
        }
        let mut task = self.chat.messages.iter().rev().filter_map(|message| message.task.as_ref());
        if let Some(task) = task.find(|task| task.id == id).cloned() {
            self.view_agent(task.id, task.label, String::new(), task.output, window, cx);
        }
    }

    pub fn close_agent(&mut self, cx: &mut Context<Self>) {
        if self.chat.agent.take().is_some() && self.remote.is_some() {
            crate::uplink::chat::watch_agent(self, None, cx);
        }
        cx.notify();
    }
}

pub fn body(session: &Session, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> Option<AnyElement> {
    let agent = session.chat.agent.as_ref()?;
    let id = session.id.clone();
    let running = session.subagents.iter().any(|subagent| subagent.id == agent.id);
    let messages = agent.messages.clone();
    let arrived = agent.arrived.clone();
    let entering = session.chat.entering.clone();
    let rows = agent.rows.clone();
    let expanded = agent.expanded.clone();
    let opened = agent.opened.clone();
    let subagents = session.subagents.clone();
    let links = session.chat.links.clone();
    let code = session.chat.code.clone();
    let known = std::rc::Rc::new(crate::chat::act_view::known(session, cx));
    let project = format!("{}/", session.project.display());
    let settings = crate::settings::here(cx);
    let (options, (size, _)) = (settings.chat, settings.chat_text());
    let entity = cx.entity().downgrade();
    let item_theme = ui::theme(cx);
    let live = match running {
        true => messages.iter().rposition(|message| message.role != Role::Tool).map_or(0, |index| index + 1),
        false => usize::MAX,
    };
    let items = list(agent.list.clone(), move |index, window, cx| {
        let runs = crate::chat_text::Runs::default();
        let (edits, tabs, marks) = Default::default();
        let look = Look {
            theme: &item_theme,
            project: project.clone(),
            live,
            queue: false,
            pending_label: None,
            last: messages.len().saturating_sub(1),
            messages: &messages,
            opened: &opened,
            folded: &expanded,
            edits: &edits,
            subagents: &subagents,
            replies: true,
            reacts: false,
            marks: &marks,
            entering: &entering,
            known: &known,
            options,
            paint: Paint {
                theme: &item_theme,
                range: None,
                runs: &runs,
                links: &links,
                tabs: &tabs,
                size,
                session: entity.clone(),
                query: "",
                current: None,
                code: &code,
                images: &[],
            },
        };
        let row = match rows.get(index) {
            Some(Row::Message(at)) => crate::chat::bubble(&messages[*at], *at, false, &look),
            Some(Row::Tools(start, end)) => crate::chat::tools(
                &messages[*start..*end],
                *start,
                index,
                options.run_open(expanded.contains(start)),
                &look,
                entity.clone(),
            ),
            None => div().into_any_element(),
        };
        match &arrived {
            Some((range, born)) if range.contains(&index) => {
                crate::motion::since(div(), *born, crate::motion::FAR, window, cx).child(row).into_any_element()
            }
            _ => row,
        }
    })
    .flex_1()
    .min_h_0();
    let header = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(crate::chat::EDGE)
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .id(SharedString::from(format!("chat-agent-back-{id}")))
                .flex_none()
                .px(px(4.0))
                .text_color(theme.muted)
                .hover(|style| style.bg(theme.hover).text_color(theme.accent))
                .child(format!("{} main", icons::CHEVRON_LEFT))
                .tooltip(ui::tooltip("Back to the main conversation"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|session, _, _, cx| session.close_agent(cx))),
        )
        .child(div().flex_none().text_color(theme.cyan).child(icons::AGENT))
        .child(div().min_w_0().truncate().child(agent.label.clone()))
        .child(div().flex_none().text_color(theme.faint).child(agent.kind.clone()))
        .child(div().flex_1())
        .child(div().flex_none().text_color(if running { theme.accent } else { theme.faint }).child(if running {
            spinner::text(format!("{} running", spinner::MARK))
        } else {
            "finished".into_any_element()
        }));
    let empty = agent.loaded && agent.rows.is_empty();
    Some(
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .pb(px(8.0))
            .child(header)
            .child(items)
            .when(empty, |this| {
                this.child(div().px(crate::chat::EDGE).text_color(theme.faint).child("no messages yet"))
            })
            .into_any_element(),
    )
}
