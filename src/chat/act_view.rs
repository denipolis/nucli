use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClipboardItem, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, px, relative,
};

use super::Look;
use crate::acts::{self, Act, Names, Open, Outcome, Piece};
use crate::messages::Call;
use crate::session::{Session, SessionEvent};
use crate::{icons, spinner, ui};

#[derive(Default)]
pub struct Known {
    pub names: Names,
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

pub fn link(element: Stateful<Div>, open: Open, full: &str, look: &Look) -> Stateful<Div> {
    let theme = look.theme;
    let session = look.paint.session.clone();
    let tab = match &open {
        Open::Tab(id) => look.known.tabs.get(id).cloned(),
        Open::Idea(_) => None,
    };
    element
        .cursor_pointer()
        .hover(|style| style.text_color(theme.accent).underline())
        .map(|this| match tab {
            Some(tab) => this.tooltip(move |_, cx| super::preview(&tab, cx)),
            None => this.tooltip(ui::tooltip(format!("Open card: {full}"))),
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let event = match &open {
                Open::Tab(id) => SessionEvent::Watch(id.clone()),
                Open::Idea(id) => SessionEvent::ShowIdea(id.clone()),
            };
            let _ = session.update(cx, |session, cx| {
                if session.chat.selection.ordered().is_none() {
                    cx.emit(event);
                }
            });
        })
}

fn name(id: String, subject: &acts::Subject, full: bool, color: Hsla, look: &Look) -> AnyElement {
    let (title, open) = look.known.names.find(subject);
    let shown = if full { title.clone() } else { acts::short(&title) };
    let cut = shown != title;
    let base = div().id(SharedString::from(id)).min_w_0().truncate().text_color(color).child(shown);
    match open {
        Some(open) => link(base, open, &title, look).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        None => base.when(cut, |this| this.tooltip(ui::tooltip(title))),
    }
    .into_any_element()
}

fn sentence(id: &str, pieces: &[Piece], full: bool, failed: bool, look: &Look) -> Div {
    let (words, named) = match failed {
        true => (look.theme.red, look.theme.red),
        false => (look.theme.muted, look.theme.text),
    };
    div().flex().min_w_0().overflow_hidden().whitespace_nowrap().text_color(words).children(
        pieces.iter().enumerate().map(|(at, piece)| match piece {
            Piece::Words(words) => div().flex_none().child(words.clone()).into_any_element(),
            Piece::Name(subject) => name(format!("{id}-name-{at}"), subject, full, named, look),
        }),
    )
}

fn color(icon: &str, theme: &crate::theme::Theme) -> Hsla {
    match icon {
        icons::CHECK => theme.green,
        icons::QUESTION | icons::WARNING | icons::REVIEW => theme.yellow,
        icons::CLOSE | icons::CROSS | icons::TRASH | icons::EYE_CLOSED => theme.muted,
        icons::EYE => theme.faint,
        _ => theme.blue,
    }
}

const DOT: &str = "●";

fn mark(icon: &'static str, shown: &'static str, outcome: Outcome, look: &Look) -> Div {
    let theme = look.theme;
    let (glyph, color) = match outcome {
        Outcome::Running => (spinner::MARK, theme.accent),
        Outcome::Failed => (shown, theme.red),
        Outcome::Stopped => (shown, theme.faint),
        Outcome::Done => (shown, color(icon, theme)),
    };
    div().flex_none().text_color(color).child(spinner::text(glyph))
}

fn item(id: &str, icon: &'static str, pieces: &[Piece], outcome: Outcome, full: bool, look: &Look) -> Div {
    let shown = if full { DOT } else { icon };
    div().flex().min_w_0().gap(px(7.0)).child(mark(icon, shown, outcome, look)).child(sentence(
        id,
        pieces,
        full,
        outcome == Outcome::Failed,
        look,
    ))
}

fn outcome(call: &Call, running: bool) -> Outcome {
    match () {
        _ if call.failed || acts::refused(&call.acts, &call.output) => Outcome::Failed,
        _ if running => Outcome::Running,
        _ if call.done < call.count => Outcome::Stopped,
        _ => Outcome::Done,
    }
}

pub fn small(look: &Look) -> gpui::Pixels {
    px((look.paint.size * 0.92).round())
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

fn list(id: &str, acts: &[Act], state: Outcome, look: &Look) -> Div {
    div().flex().flex_col().children(acts.iter().enumerate().map(|(at, act)| {
        let id = format!("{id}-{at}");
        let line = acts::line(std::slice::from_ref(act), state);
        let about = act.about.as_ref().map(|about| super::inline(about.lines().next().unwrap_or_default(), look.theme));
        div()
            .py(px(2.0))
            .child(item(&id, act.icon, &line, state, true, look))
            .children(about.map(|about| div().pl(px(20.0)).text_color(look.theme.faint).child(about)))
            .children(act.text.as_ref().map(|text| words(format!("{id}-text"), text, look).ml(px(20.0))))
    }))
}

fn strip(id: String, tint: Hsla, look: &Look) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .max_w_full()
        .min_w_0()
        .gap(px(16.0))
        .pl(px(8.0))
        .pr(px(10.0))
        .py(px(1.0))
        .text_size(small(look))
        .bg(tint)
}

fn toggled(strip: Stateful<Div>, index: usize, tint: Hsla, look: &Look) -> Stateful<Div> {
    let session = look.paint.session.clone();
    strip.cursor_pointer().hover(move |style| style.bg(tint)).on_click(move |_, _, cx| {
        let _ = session.update(cx, |session, cx| {
            session.chat.toggle_message(index);
            cx.notify();
        });
    })
}

fn hidden(count: usize, look: &Look) -> Option<Div> {
    (count > 0).then(|| div().flex_none().ml(px(-6.0)).text_color(look.theme.faint).child(format!("+{count}")))
}

fn opened(index: usize, look: &Look) -> Div {
    crate::motion::born(div(), look.entering.born(super::enter::Part::Call(index)), crate::motion::BASE, px(0.0))
        .max_w_full()
        .px(px(8.0))
        .py(px(4.0))
        .text_size(small(look))
}

pub fn loud(call: &Call) -> bool {
    call.acts.iter().any(|act| !act.quiet)
}

pub fn label(calls: &[(usize, &Call)], look: &Look) -> Option<Div> {
    let theme = look.theme;
    let loud: Vec<(usize, &Call)> = calls.iter().filter(|(_, call)| loud(call)).copied().collect();
    let index = calls.first()?.0;
    let last = loud.last()?;
    let state = |(at, call): &(usize, &Call)| outcome(call, call.done < call.count && *at >= look.live);
    let id = format!("chat-act-{index}");
    let of = |wanted: Outcome| loud.iter().filter(move |call| state(call) == wanted).map(|(_, call)| *call);
    let failed: Vec<&Call> = of(Outcome::Failed).collect();
    let line = |call: &Call, state: Outcome| (acts::icon(&call.acts), acts::line(&call.acts, state), state);
    let (items, rest) = if state(last) == Outcome::Running {
        (vec![line(last.1, Outcome::Running)], 0)
    } else {
        let done: Vec<Act> = calls
            .iter()
            .filter(|call| state(call) == Outcome::Done)
            .flat_map(|(_, call)| call.acts.iter().cloned())
            .collect();
        let mut items: Vec<_> = failed.first().map(|call| line(call, Outcome::Failed)).into_iter().collect();
        let any = done.iter().any(|act| !act.quiet);
        let (told, mut rest) = acts::summary(&done, if any { 2 - items.len() } else { 0 }, &look.known.names);
        items.extend(told.into_iter().map(|(icon, line)| (icon, line, Outcome::Done)));
        let stopped: Vec<&Call> = of(Outcome::Stopped).collect();
        let shown = (2 - items.len()).min(stopped.len());
        items.extend(stopped[..shown].iter().map(|call| line(call, Outcome::Stopped)));
        rest += stopped.len() - shown + failed.len().saturating_sub(1);
        (items, rest)
    };
    let open = look.opened.contains(&index);
    let head = strip(id.clone(), theme.accent.opacity(0.17), look)
        .children(
            items
                .iter()
                .enumerate()
                .map(|(at, (icon, line, state))| item(&format!("{id}-{at}"), icon, line, *state, false, look)),
        )
        .children(hidden(rest, look));
    let head = if look.replies { toggled(head, index, theme.accent.opacity(0.3), look) } else { head };
    let reason = failed.first().filter(|_| !open).and_then(|call| why(call, look));
    let body = open.then(|| {
        opened(index, look).children(calls.iter().map(|call| {
            let (at, state) = (call.0, state(call));
            let why = (state == Outcome::Failed).then(|| why(call.1, look)).flatten();
            div().child(list(&format!("{id}-{at}"), &call.1.acts, state, look)).children(why)
        }))
    });
    Some(
        div()
            .max_w(relative(0.85))
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .child(head)
            .children(reason)
            .children(body),
    )
}

fn why(call: &Call, look: &Look) -> Option<Div> {
    acts::reason(&call.output).map(|reason| {
        div()
            .pl(px(23.0))
            .pr(px(10.0))
            .py(px(1.0))
            .text_size(small(look))
            .text_color(look.theme.red)
            .child(look.known.names.clear(&reason))
    })
}

pub fn own_tint(look: &Look) -> Hsla {
    look.theme.selection.opacity(0.62)
}

pub fn said(act: &Act, id: String, look: &Look) -> Stateful<Div> {
    let line = acts::line(std::slice::from_ref(act), Outcome::Done);
    strip(id.clone(), own_tint(look), look)
        .when_some(act.about.as_ref(), |this, about| {
            let about = about.lines().next().unwrap_or_default().to_string();
            this.tooltip(ui::tooltip(format!("In reply to {about}")))
        })
        .child(item(&id, act.icon, &line, Outcome::Done, false, look))
}

pub fn by_user(acts: &[Act], index: usize, look: &Look) -> Div {
    let id = format!("chat-deed-{index}");
    let (items, rest) = acts::summary(acts, 1, &look.known.names);
    let more = acts.len() > 1;
    let open = more && look.opened.contains(&index);
    let head = strip(id.clone(), own_tint(look), look)
        .children(items.iter().map(|(icon, line)| item(&id, icon, line, Outcome::Done, false, look)))
        .children(hidden(rest, look));
    let head = if more && look.replies { toggled(head, index, look.theme.selection, look) } else { head };
    let body = open.then(|| opened(index, look).child(list(&id, acts, Outcome::Done, look)));
    div()
        .w_full()
        .px(px(14.0))
        .pt(px(10.0))
        .flex()
        .justify_end()
        .child(div().max_w(relative(0.8)).min_w_0().flex().flex_col().items_end().child(head).children(body))
}
