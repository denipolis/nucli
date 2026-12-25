use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClipboardItem, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px, relative,
};

use super::{Look, pane, running_for};
use crate::acts::{self, Act, Names, Open, Outcome, Piece};
use crate::messages::Call;
use crate::session::{Session, SessionEvent};
use crate::{icons, spinner, ui};

#[derive(Default)]
pub struct Known {
    names: Names,
    tabs: HashMap<String, Entity<Session>>,
}

pub fn known(session: &Session, cx: &App) -> Known {
    let store = crate::store::store(cx).read(cx);
    let Some(workspace) = store.workspace_of(&session.id) else { return Known::default() };
    let own = |id: &str| crate::uplink::plain_id(id).to_string();
    let tabs: HashMap<String, Entity<Session>> = workspace
        .all_projects()
        .flat_map(|project| project.tabs.iter().chain(&project.terminals))
        .chain(&workspace.nucleus.tab)
        .filter_map(|id| Some((own(id), store.session(id)?.clone())))
        .collect();
    let title = |(id, tab): (&String, &Entity<Session>)| {
        let shown = if *id == own(&session.id) { session.display_title() } else { tab.read(cx).display_title() };
        (id.clone(), shown)
    };
    let names = Names {
        nucleus: workspace.nucleus.tab.as_deref().map(own),
        tabs: tabs.iter().map(title).collect(),
        ideas: workspace
            .nucleus
            .ideas
            .iter()
            .map(|idea| (idea.id.clone(), idea.title().to_string(), idea.tab.as_deref().map(own)))
            .collect(),
    };
    Known { names, tabs }
}

fn name(at: usize, id: &str, subject: &acts::Subject, look: &Look) -> AnyElement {
    let theme = look.theme;
    let (name, open) = look.known.names.find(subject);
    let base = div().min_w_0().max_w(px(420.0)).truncate().text_color(theme.text).child(name);
    let Some(open) = open else { return base.into_any_element() };
    let session = look.paint.session.clone();
    let tab = match &open {
        Open::Tab(id) => look.known.tabs.get(id).cloned(),
        Open::Idea(_) => None,
    };
    base.id(SharedString::from(format!("{id}-name-{at}")))
        .cursor_pointer()
        .hover(|style| style.text_color(theme.accent).underline())
        .map(|this| match tab {
            Some(tab) => this.tooltip(move |_, cx| super::preview(&tab, cx)),
            None => this.tooltip(ui::tooltip("Open card")),
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let event = match &open {
                Open::Tab(id) => SessionEvent::Watch(id.clone()),
                Open::Idea(id) => SessionEvent::ShowIdea(id.clone()),
            };
            let _ = session.update(cx, |_, cx| cx.emit(event));
        })
        .into_any_element()
}

pub fn sentence(id: &str, pieces: &[Piece], look: &Look) -> Div {
    div().flex().min_w_0().overflow_hidden().whitespace_nowrap().text_color(look.theme.muted).children(
        pieces.iter().enumerate().map(|(at, piece)| match piece {
            Piece::Words(words) => div()
                .flex_none()
                .when(words.starts_with(" +"), |this| this.text_color(look.theme.faint))
                .child(words.clone())
                .into_any_element(),
            Piece::Name(subject) => name(at, id, subject, look),
        }),
    )
}

pub fn mark(icon: &'static str, outcome: Outcome, look: &Look) -> Div {
    let (glyph, color) = match outcome {
        Outcome::Running => (spinner::MARK, look.theme.accent),
        Outcome::Failed => (icon, look.theme.red),
        Outcome::Stopped => (icon, look.theme.faint),
        Outcome::Done => (icon, look.theme.muted),
    };
    div().flex_none().text_color(color).child(spinner::text(glyph))
}

pub fn outcome(call: &Call, running: bool) -> Outcome {
    match () {
        _ if call.failed || acts::refused(&call.acts, &call.output) => Outcome::Failed,
        _ if running => Outcome::Running,
        _ if call.done < call.count => Outcome::Stopped,
        _ => Outcome::Done,
    }
}

pub fn more(call: &Call) -> bool {
    !call.output.is_empty() || call.acts.len() > 1 || call.acts.iter().any(|act| act.text.is_some())
}

pub fn why(call: &Call, look: &Look) -> Option<Div> {
    (outcome(call, false) == Outcome::Failed)
        .then(|| acts::reason(&call.output))
        .flatten()
        .map(|reason| div().pl(px(22.0)).pr(px(6.0)).text_color(look.theme.red).child(look.known.names.clear(&reason)))
}

pub fn command(call: &Call) -> String {
    let json = call.input.starts_with('{').then(|| serde_json::from_str::<serde_json::Value>(&call.input).ok());
    let json = json.flatten().unwrap_or_default();
    let command = ["command", "cmd", "CommandLine"].iter().find_map(|key| json[*key].as_str());
    let command = command.unwrap_or(&call.input);
    let first = command.lines().next().unwrap_or_default();
    match first.char_indices().nth(100) {
        Some((at, _)) => format!("{}…", &first[..at]),
        None if command.lines().nth(1).is_some() => format!("{first} …"),
        None => first.to_string(),
    }
}

fn words(id: String, text: &str, look: &Look) -> Div {
    let theme = look.theme;
    let copy = text.to_string();
    let group = SharedString::from(format!("{id}-group"));
    div()
        .group(group.clone())
        .mt(px(3.0))
        .flex()
        .gap(px(10.0))
        .bg(theme.surface)
        .border_l_2()
        .border_color(theme.accent.opacity(0.5))
        .child(
            div()
                .id(SharedString::from(id.clone()))
                .flex_1()
                .min_w_0()
                .max_h(px(360.0))
                .overflow_y_scroll()
                .px(px(12.0))
                .py(px(6.0))
                .text_color(theme.muted)
                .children(
                    text.lines()
                        .map(|line| div().min_h(px(6.0)).child(super::inline(&line.replace('\t', "    "), theme))),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id}-copy")))
                .flex_none()
                .p(px(6.0))
                .invisible()
                .group_hover(group, |style| style.visible())
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .cursor_pointer()
                .tooltip(ui::tooltip("Copy"))
                .child(icons::COPY)
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
        )
}

fn list(id: &str, acts: &[Act], look: &Look) -> Div {
    div().children(acts.iter().enumerate().map(|(at, act)| {
        let id = format!("{id}-{at}");
        let line = acts::line(std::slice::from_ref(act), Outcome::Done);
        div()
            .pt(px(4.0))
            .child(
                div().flex().gap(px(8.0)).child(mark(act.icon, Outcome::Done, look)).child(sentence(&id, &line, look)),
            )
            .children(act.text.as_ref().map(|text| words(format!("{id}-text"), text, look).ml(px(22.0))))
    }))
}

pub fn details(call: &Call, index: usize, look: &Look) -> Div {
    let id = format!("chat-act-{index}");
    let failed = outcome(call, false) == Outcome::Failed;
    let single = call.acts.len() == 1;
    let said = call.acts.first().and_then(|act| act.text.as_ref()).filter(|_| single);
    let listed = (!single && !failed).then(|| list(&id, &call.acts, look));
    let output = !call.output.is_empty() && (failed || !single || said.is_none());
    div()
        .ml(px(16.0))
        .flex()
        .flex_col()
        .children(said.map(|text| words(format!("{id}-text"), text, look)))
        .children(listed)
        .when(!single && failed, |this| {
            this.child(pane(format!("{id}-input"), "input", call.input.clone(), look.theme))
        })
        .when(output, |this| this.child(pane(format!("{id}-output"), "output", call.output.clone(), look.theme)))
}

pub fn run(id: &str, calls: &[&Call], others: &str, look: &Look) -> Div {
    let failed: Vec<&&Call> = calls.iter().filter(|call| outcome(call, false) == Outcome::Failed).collect();
    let done: Vec<Act> = calls
        .iter()
        .filter(|call| outcome(call, false) == Outcome::Done)
        .flat_map(|call| call.acts.iter().cloned())
        .collect();
    let mut line = Vec::new();
    let mut join = |mut part: Vec<Piece>| {
        if !line.is_empty() && !part.is_empty() {
            line.push(Piece::Words(", ".into()));
            if let Some(Piece::Words(words)) = part.first_mut() {
                *words = acts::lowered(words);
            }
        }
        line.append(&mut part);
    };
    failed.iter().take(1).for_each(|call| join(acts::line(&call.acts, Outcome::Failed)));
    if failed.len() > 1 {
        join(vec![Piece::Words(format!("{} more failed", failed.len() - 1))]);
    }
    let mut rest = acts::summary(&done, 3);
    let hidden = rest.pop_if(|piece| matches!(piece, Piece::Words(words) if words.starts_with(" +")));
    join(rest);
    let stopped = calls.iter().filter(|call| outcome(call, false) == Outcome::Stopped);
    stopped.take(1).for_each(|call| join(acts::line(&call.acts, Outcome::Stopped)));
    if !others.is_empty() {
        join(vec![Piece::Words(others.into())]);
    }
    line.extend(hidden);
    sentence(id, &line, look)
}

pub fn chevron(open: bool, look: &Look) -> Div {
    let glyph = if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
    div().flex_none().text_color(look.theme.faint).child(glyph)
}

pub fn header(call: &Call, index: usize, running: Option<Option<std::time::SystemTime>>, look: &Look) -> Div {
    let state = outcome(call, running.is_some());
    let line = acts::line(&call.acts, state);
    div()
        .flex()
        .gap(px(8.0))
        .child(mark(acts::icon(&call.acts), state, look))
        .child(sentence(&format!("chat-act-{index}"), &line, look))
        .children(running.and_then(|at| running_for(at, look.theme)))
}

pub fn by_user(acts: &[Act], index: usize, look: &Look) -> Div {
    let theme = look.theme;
    let id = format!("chat-deed-{index}");
    let more = acts.len() > 1 || acts.iter().any(|act| act.text.is_some());
    let open = more && look.opened.contains(&index);
    let session = look.paint.session.clone();
    let line = div()
        .id(SharedString::from(id.clone()))
        .flex()
        .gap(px(8.0))
        .px(px(6.0))
        .min_w_0()
        .max_w_full()
        .child(mark(acts::icon(acts), Outcome::Done, look))
        .child(sentence(&id, &acts::summary(acts, 3), look))
        .when(more, |this| {
            this.child(chevron(open, look)).hover(|style| style.bg(theme.hover)).on_click(move |_, _, cx| {
                let _ = session.update(cx, |session, cx| {
                    session.chat.toggle_message(index);
                    cx.notify();
                });
            })
        });
    let body = open.then(|| {
        let born = look.entering.born(super::enter::Part::Message(index));
        let body = match acts {
            [act] => div().children(act.text.as_ref().map(|text| words(format!("{id}-text"), text, look))),
            acts => list(&id, acts, look),
        };
        crate::motion::born(div(), born, crate::motion::BASE, px(0.0)).max_w_full().px(px(6.0)).child(body)
    });
    div()
        .w_full()
        .px(px(8.0))
        .pt(px(8.0))
        .flex()
        .justify_end()
        .child(div().max_w(relative(0.8)).min_w_0().flex().flex_col().items_end().child(line).children(body))
}
