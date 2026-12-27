use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, px,
};

use super::{End, Look};
use crate::settings_view::row::button;
use crate::uplink::pairing::primary;
use crate::uplink::protocol::{RemoteTab, Request, Response};
use crate::uplink::wire::Key;
use crate::uplink::{self, sidebar};
use crate::window::WorkspaceView;
use crate::{icons, note_ui, spinner, ui};

#[derive(Clone)]
struct Question {
    ask: String,
    title: String,
    away: Option<(Key, String)>,
}

fn question(view: &WorkspaceView, cx: &App) -> Option<Question> {
    let state = view.state(cx)?;
    let uplink = uplink::uplink(cx)?.read(cx);
    let title = |name: &str, device: &str| format!("{name} on {device} wants to connect with {}", state.name);
    let Some(key) = state.host.as_ref().and_then(|host| crate::uplink::wire::decode_key(&host.key)) else {
        let ask = uplink.asks(cx).into_iter().find(|ask| ask.workspace == state.id)?;
        return Some(Question { title: title(&ask.name, &ask.device), ask: ask.id(), away: None });
    };
    let catalog = uplink.links.get(&key)?.catalog.as_ref().filter(|catalog| catalog.control)?;
    let there = catalog.workspaces.iter().find(|there| there.name == state.name)?;
    let ask = there.asks.first()?;
    Some(Question {
        ask: ask.id.clone(),
        title: title(&ask.workspace, &ask.device),
        away: Some((key, there.id.clone())),
    })
}

fn answer(workspace: String, question: Question, allow: bool, cx: &mut App) {
    let Some((key, there)) = question.away else {
        super::answer(&workspace, &question.ask, allow, cx);
        return;
    };
    let Some(uplink) = uplink::uplink(cx) else { return };
    let request = Request::Connect { workspace: there, ask: question.ask, allow };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
    cx.spawn(async move |cx| {
        if let Ok(Response::Failed { reason }) = answered.await {
            cx.update(|cx| crate::actions::alert(&workspace, "Not connected", reason, cx));
        }
    })
    .detach();
}

pub fn card(view: &WorkspaceView, cx: &Context<WorkspaceView>) -> Option<AnyElement> {
    let question = question(view, cx)?;
    let theme = ui::theme(cx);
    let choice = |button: Stateful<Div>, allow: bool| {
        let (question, workspace) = (question.clone(), view.workspace.clone());
        button.on_click(cx.listener(move |_, _, _, cx| {
            let (question, workspace) = (question.clone(), workspace.clone());
            cx.defer(move |cx| answer(workspace, question, allow, cx));
        }))
    };
    let yes = primary("connection-allow", format!("{} allow", icons::CHECK), &theme);
    let no = button("connection-deny", format!("{} deny", icons::CROSS), &theme);
    let card = div()
        .id("connection-question")
        .occlude()
        .flex()
        .flex_col()
        .max_w(px(520.0))
        .bg(theme.background)
        .border_1()
        .border_color(theme.accent)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .px(px(note_ui::PAD))
                .py(px(4.0))
                .bg(theme.elevated)
                .font_weight(FontWeight::BOLD)
                .child(div().flex_none().text_color(theme.accent).child(icons::NUCLEUS))
                .child(div().min_w_0().child(question.title.clone())),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .p(px(note_ui::PAD))
                .child(
                    div()
                        .text_color(theme.muted)
                        .child("The Nucleus of each workspace can then read what goes on in the other one and work there: start, message and close agents, or ask the Nucleus there."),
                )
                .child(div().flex().gap(px(8.0)).child(choice(yes, true)).child(choice(no, false))),
        );
    Some(
        div()
            .absolute()
            .top(px(12.0))
            .left_0()
            .w_full()
            .px(px(12.0))
            .flex()
            .justify_center()
            .child(card)
            .into_any_element(),
    )
}

pub fn calls(note: &crate::persist::Note, cx: &App) -> bool {
    let look = note.workspace.as_deref().and_then(End::decode).and_then(|end| super::look(&end, cx));
    look.is_some_and(|look| look.since.is_none() && waits(&look))
}

fn waits(look: &Look) -> bool {
    !look.questions.is_empty()
        || look.agents.iter().any(|tab| tab.running && tab.activity == crate::session::Activity::Waiting)
}

fn open(end: End, tab: Option<String>, cx: &mut App) {
    let Some(key) = end.key() else {
        crate::window::open(&end.id, cx);
        if let Some(tab) = tab {
            crate::actions::in_window(&end.id, cx, move |view, window, cx| view.reveal_tab(&tab, window, cx));
        }
        return;
    };
    let Some(uplink) = uplink::uplink(cx) else { return };
    match tab {
        Some(tab) => uplink.update(cx, |uplink, cx| uplink.open_mirror(key, &tab, "", cx)),
        None => {
            let known = uplink.read(cx).known(&key);
            let name = known.and_then(|(catalog, _)| super::there(catalog, &end.id)).map(|there| there.name.clone());
            if let Some(name) = name {
                sidebar::open_workspace(key, name, cx);
            }
        }
    }
}

pub fn lines(note: &str, end: &End, cx: &Context<WorkspaceView>) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let quiet = |text: String| div().text_color(theme.faint).child(text).into_any_element();
    let Some(look) = super::look(end, cx) else {
        return vec![quiet("offline, nothing is known yet".into())];
    };
    let mut lines = Vec::new();
    if let Some(at) = look.since {
        lines.push(quiet(format!("offline since {}", super::since(at))));
    }
    if look.closed {
        lines.push(quiet("closed".into()));
        return lines;
    }
    let mut row = |index: usize, glyph: SharedString, color, title: String, words: String, tab: Option<String>| {
        let end = end.clone();
        let row = note_ui::row(format!("{note}-there-{index}"), &theme)
            .child(note_ui::mark(spinner::text(glyph), color))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(div().flex_none().text_color(theme.faint).child(words))
            .on_click(cx.listener(move |_, _, _, cx| {
                let (end, tab) = (end.clone(), tab.clone());
                cx.defer(move |cx| open(end, tab, cx));
            }));
        lines.push(row.when(look.since.is_some(), |this| this.opacity(0.6)).into_any_element());
    };
    let agent = |tab: &RemoteTab| {
        let live = look.since.is_none().then(|| sidebar::status_glyph(tab, &theme)).flatten();
        live.unwrap_or(("·".into(), theme.faint))
    };
    let mut index = 0;
    for tab in &look.agents {
        let (glyph, color) = agent(tab);
        row(index, glyph, color, tab.title.clone(), super::status(tab), Some(tab.id.clone()));
        index += 1;
    }
    for (title, text) in &look.questions {
        row(index, icons::QUESTION.into(), theme.orange, format!("{title}: {text}"), String::new(), None);
        index += 1;
    }
    if index == 0 {
        lines.push(quiet("no agents".into()));
    }
    lines
}

pub fn glyph(end: &End, cx: &App) -> &'static str {
    let device = end.key().and_then(|key| Some(uplink::uplink(cx)?.read(cx).device(&key)?.os.clone()));
    device.map_or(icons::WINDOW, |os| icons::os(&os))
}

pub fn title(end: &End, cx: &App) -> String {
    super::reach_of(end.clone(), cx).map(|reach| reach.place()).unwrap_or_else(|| "workspace".into())
}
