use std::ops::Range;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, px, rems,
};
use nucli_core::acts::{self, Act, Event, Outcome, Piece};
use nucli_core::chips::duration;
use nucli_core::uplink::protocol::{ChatCall, ChatRole};
use nucli_core::{icons, spinner, tools};

use crate::bubbles::{Look, code_block, label};
use crate::chat::Shown;
use crate::ui;

const LINES: usize = 60;
const LONG: u64 = 10000;

pub type Edits = Vec<(String, usize, usize)>;

pub fn around(shown: &[Shown], index: usize) -> Range<usize> {
    let called = |shown: &Shown| shown.message.call.is_some();
    let start = shown[..index].iter().rposition(|shown| !called(shown)).map_or(0, |at| at + 1);
    let end = shown[index..].iter().position(|shown| !called(shown)).map_or(shown.len(), |at| index + at);
    start..end
}

pub fn turn_end(shown: &[Shown], index: usize, working: bool) -> bool {
    let after = shown[index + 1..].iter().find(|shown| match shown.message.role {
        ChatRole::User => shown.event.is_none(),
        ChatRole::Assistant => true,
        ChatRole::Tool => false,
    });
    shown[index].message.role == ChatRole::Assistant
        && after.map_or(!working, |shown| shown.message.role == ChatRole::User)
}

pub fn edits(shown: &[Shown], end: usize, changed: &[String]) -> Edits {
    let asked = |shown: &Shown| shown.message.role == ChatRole::User && shown.event.is_none();
    let start = shown[..end].iter().rposition(asked).unwrap_or(0);
    let mut files = Edits::new();
    for call in shown[start..end].iter().filter_map(|shown| shown.message.call.as_ref()) {
        if call.failed || !tools::edits(&call.name, call.server.as_deref()) || !changed.contains(&call.detail) {
            continue;
        }
        match files.iter_mut().find(|(file, _, _)| *file == call.detail) {
            Some((_, added, removed)) => {
                *added += call.added;
                *removed += call.removed;
            }
            None => files.push((call.detail.clone(), call.added, call.removed)),
        }
    }
    files
}

pub fn name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

pub fn footer(index: usize, took: Option<u64>, edits: &Edits, look: &Look) -> Option<Stateful<Div>> {
    let theme = look.theme;
    let took = took.filter(|took| *took >= LONG);
    if took.is_none() && edits.is_empty() {
        return None;
    }
    let (added, removed) = edits.iter().fold((0, 0), |(a, r), (_, added, removed)| (a + added, r + removed));
    let what = match edits.as_slice() {
        [] => None,
        [(file, _, _)] => Some(name(file).to_string()),
        files => Some(ui::count(files.len(), "file")),
    };
    let files = look.files.clone();
    let row = div()
        .id(SharedString::from(format!("turn-{index}")))
        .flex()
        .items_center()
        .gap(px(8.0))
        .pl(px(22.0))
        .pr(px(12.0))
        .pt(px(6.0))
        .text_size(ui::small())
        .text_color(theme.faint)
        .children(took.map(|took| div().flex_none().child(format!("worked {}", duration(took / 1000)))));
    Some(match what {
        Some(what) => row
            .min_h(px(32.0))
            .child(div().flex_none().text_color(theme.accent).child(icons::CHANGES))
            .child(div().min_w_0().truncate().text_color(theme.muted).child(what))
            .child(ui::diff(added, removed, theme))
            .child(div().flex_none().child(icons::CHEVRON_RIGHT))
            .active(|style| style.bg(theme.hover))
            .on_click(move |_, window, cx| files(index, window, cx)),
        None => row,
    })
}

pub fn run(shown: &[Shown], run: Range<usize>, look: &Look) -> Option<AnyElement> {
    let theme = look.theme;
    let start = run.start;
    let ends = run.end == shown.len();
    let (acting, others): (Vec<usize>, Vec<usize>) = run.partition(|index| !shown[*index].acts.is_empty());
    let acting: Vec<usize> = acting.into_iter().filter(|at| shown[*at].acts.iter().any(|act| !act.quiet)).collect();
    if acting.is_empty() && others.is_empty() {
        return None;
    }
    let live = |index: &usize| {
        let call = shown[*index].message.call.as_ref();
        ends && look.working && call.is_some_and(|call| call.done < call.count)
    };
    let calls: Vec<&ChatCall> = others.iter().filter_map(|index| shown[*index].message.call.as_ref()).collect();
    let head = (others.len() > 1).then(|| {
        let open = look.unfolded.contains(&start);
        let unfold = look.unfold.clone();
        let now = others.iter().rev().find(|index| live(index)).filter(|_| !open);
        let line = match now.and_then(|index| shown[*index].message.call.as_ref()) {
            Some(call) => line(call, true, None, look),
            None => {
                let color = match () {
                    _ if others.iter().any(live) => theme.accent,
                    _ if calls.iter().any(|call| call.failed) => theme.red,
                    _ => theme.green,
                };
                let glyph = if color == theme.accent { spinner::MARK } else { icons::DOT };
                let kinds = calls.iter().map(|call| (tools::tally(&call.name, call.server.as_deref()), call.count));
                let (added, removed) =
                    calls.iter().fold((0, 0), |(added, removed), call| (added + call.added, removed + call.removed));
                bare()
                    .items_start()
                    .py(px(6.0))
                    .child(div().flex_none().text_color(color).child(spinner::text(glyph)))
                    .child(div().min_w_0().text_color(theme.muted).child(tools::summary(kinds)))
                    .child(ui::diff(added, removed, theme))
            }
        };
        tappable(format!("run-{start}"), look)
            .child(line.child(chevron(open, look)))
            .on_click(move |_, window, cx| unfold(start, window, cx))
    });
    let rows = others.iter().map(|index| call(*index, &shown[*index], live(index), look));
    let body = match (others.len(), head) {
        (_, None) => div().children(rows),
        (_, Some(head)) => div().child(head).when(look.unfolded.contains(&start), |this| {
            this.child(div().ml(px(18.0)).border_l_1().border_color(theme.border).children(rows))
        }),
    };
    let deeds = acting.iter().map(|index| deed(*index, &shown[*index], live(index), look));
    Some(div().flex().flex_col().min_w_0().child(body).children(deeds).into_any_element())
}

fn bare() -> Div {
    div().flex().flex_1().items_center().gap(px(6.0)).min_w_0()
}

fn tappable(id: String, look: &Look) -> Stateful<Div> {
    let hover = look.theme.hover;
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .min_h(px(32.0))
        .px(px(12.0))
        .active(move |style| style.bg(hover))
}

fn chevron(open: bool, look: &Look) -> Div {
    div().flex_none().text_color(look.theme.faint).child(if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT })
}

fn line(call: &ChatCall, live: bool, open: Option<bool>, look: &Look) -> Div {
    let theme = look.theme;
    let detail = look.links.get(&call.detail).map_or_else(|| call.detail.clone(), label);
    let (dot, color) = match () {
        _ if live => (spinner::MARK, theme.accent),
        _ if call.failed => (icons::DOT, theme.red),
        _ if call.done < call.count => (icons::DOT, theme.faint),
        _ => (icons::DOT, theme.green),
    };
    let count = if call.count > 1 { format!(" ×{}", call.count) } else { String::new() };
    let detail = if detail.is_empty() { count } else { format!("{}{count}", detail.replace('\n', " ")) };
    bare()
        .child(div().flex_none().text_color(color).child(spinner::text(dot)))
        .child(div().flex_none().font_weight(FontWeight::BOLD).child(call.name.clone()))
        .child(div().min_w_0().truncate().text_color(theme.muted).child(detail))
        .child(ui::diff(call.added, call.removed, theme))
        .children(open.map(|open| chevron(open, look)))
}

fn clipped(text: &str) -> Vec<String> {
    let count = text.lines().count();
    let more = (count > LINES).then(|| format!("… {} more lines", count - LINES));
    text.lines().take(LINES).map(String::from).chain(more).collect()
}

fn content(call: &ChatCall) -> Vec<Vec<String>> {
    if !call.diff.is_empty() {
        return vec![clipped(&call.diff.join("\n"))];
    }
    let detail = (call.detail.contains('\n') || call.detail.chars().count() > 32).then(|| clipped(&call.detail));
    let output = if call.output.trim().is_empty() { call.result.as_deref().unwrap_or_default() } else { &call.output };
    let output = (!output.trim().is_empty()).then(|| clipped(output));
    detail.into_iter().chain(output).collect()
}

fn call(index: usize, shown: &Shown, live: bool, look: &Look) -> Div {
    let Some(call) = &shown.message.call else { return div() };
    let content = content(call);
    let open = look.expanded.contains(&index);
    let expand = look.expand.clone();
    let hold = look.hold.clone();
    let row = tappable(format!("message-{index}"), look)
        .relative()
        .child(ui::hold(move |_, window, cx| hold(index, window, cx)))
        .child(line(call, live, (!content.is_empty()).then_some(open), look))
        .on_click(move |_, window, cx| expand(index, window, cx));
    let content = content.into_iter().filter(|_| open).map(|lines| code_block(lines, look.theme));
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(row)
        .child(div().flex().flex_col().gap(px(4.0)).px(px(12.0)).when(open, |this| this.pb(px(6.0))).children(content))
}

fn sentence(pieces: Vec<Piece>, failed: bool, look: &Look) -> Div {
    let theme = look.theme;
    let (words, named) = if failed { (theme.red, theme.red) } else { (theme.muted, theme.text) };
    div().flex().min_w_0().overflow_hidden().whitespace_nowrap().text_color(words).children(pieces.into_iter().map(
        |piece| {
            match piece {
                Piece::Name(subject) => div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .text_color(named)
                    .child(acts::short(&look.names.find(&subject).0)),
                Piece::Words(words) => div().min_w_0().truncate().child(words),
            }
        },
    ))
}

fn sign(icon: &'static str, outcome: Outcome, look: &Look) -> Div {
    let theme = look.theme;
    let (glyph, color) = match outcome {
        Outcome::Running => (spinner::MARK, theme.accent),
        Outcome::Failed if icon == icons::CHECK => (icons::CROSS, theme.red),
        Outcome::Failed => (icon, theme.red),
        Outcome::Stopped => (icon, theme.faint),
        Outcome::Done => (icon, acts::color(icon, theme)),
    };
    div().flex_none().w(rems(1.0)).flex().justify_center().text_color(color).child(spinner::text(glyph))
}

fn deed(index: usize, shown: &Shown, live: bool, look: &Look) -> Div {
    let Some(call) = &shown.message.call else { return div() };
    let outcome = match () {
        _ if call.failed || acts::refused(&shown.acts, &call.output) => Outcome::Failed,
        _ if live => Outcome::Running,
        _ if call.done < call.count => Outcome::Stopped,
        _ => Outcome::Done,
    };
    if outcome == Outcome::Done {
        let loud = shown.acts.iter().filter(|act| !act.quiet);
        return div().children(loud.enumerate().map(|(at, act)| told(index, format!("deed-{index}-{at}"), act, look)));
    }
    let mut pieces = acts::line(&shown.acts, outcome);
    if let Some(why) = look.names.failure(&shown.acts, &call.output).filter(|_| outcome == Outcome::Failed) {
        pieces.push(Piece::Words(format!(": {why}")));
    }
    let row = bare().child(sign(acts::icon(&shown.acts), outcome, look)).child(sentence(
        pieces,
        outcome == Outcome::Failed,
        look,
    ));
    let open = look.expanded.contains(&index);
    let expand = look.expand.clone();
    div()
        .child(
            tappable(format!("deed-{index}"), look)
                .child(row.child(chevron(open, look)))
                .on_click(move |_, window, cx| expand(index, window, cx)),
        )
        .when(open, |this| this.child(div().px(px(12.0)).child(code_block(clipped(&call.output), look.theme))))
}

fn told(index: usize, id: String, act: &Act, look: &Look) -> Div {
    let theme = look.theme;
    let target = look.names.find(&act.subject).1;
    let open = look.expanded.contains(&index);
    let row = bare()
        .child(sign(act.icon, Outcome::Done, look))
        .child(sentence(look.names.told(act), false, look))
        .when(act.text.is_some() || target.is_some(), |this| this.child(chevron(open && act.text.is_some(), look)));
    let (expand, follow) = (look.expand.clone(), look.follow.clone());
    let row = tappable(id.clone(), look).child(row);
    let Some(text) = &act.text else {
        return div().child(match target {
            Some(target) => row.on_click(move |_, window, cx| follow(target.clone(), window, cx)),
            None => row,
        });
    };
    let row = row.on_click(move |_, window, cx| expand(index, window, cx));
    let words = open.then(|| {
        div()
            .ml(px(34.0))
            .mr(px(12.0))
            .px(px(10.0))
            .py(px(6.0))
            .bg(theme.surface)
            .border_l_2()
            .border_color(theme.accent.opacity(0.5))
            .text_color(theme.muted)
            .children(text.lines().map(|line| div().min_h(px(6.0)).child(line.to_string())))
            .children(target.map(|target| {
                div()
                    .id(SharedString::from(format!("{id}-open")))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .text_color(theme.accent)
                    .child(format!("Open {}", acts::short(&look.names.find(&act.subject).0)))
                    .on_click(move |_, window, cx| follow(target.clone(), window, cx))
            }))
    });
    div().child(row).children(words)
}

pub fn event(
    index: usize,
    event: &Event,
    look: &Look,
    mut reaction: Option<Div>,
    said: impl Fn(String, String, Option<Div>) -> AnyElement,
) -> AnyElement {
    let own = event.acts.iter().enumerate().flat_map(|(at, act)| {
        let mut mark = if at + 1 == event.acts.len() { reaction.take() } else { None };
        let id = format!("deed-{index}-{at}");
        let target = look.names.find(&act.subject).1;
        let follow = look.follow.clone();
        let line = div()
            .id(SharedString::from(id.clone()))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .min_h(px(32.0))
            .pl(px(40.0))
            .pr(px(12.0))
            .child(sign(act.icon, Outcome::Done, look))
            .child(sentence(look.names.told(act), false, look))
            .when_some(target, |this, target| this.on_click(move |_, window, cx| follow(target.clone(), window, cx)));
        let words = act.text.clone().map(|text| said(id, text, mark.take()));
        std::iter::once(line.relative().children(mark).into_any_element()).chain(words)
    });
    let own = div().flex().flex_col().children(own).into_any_element();
    let reports = event.reports.iter().enumerate();
    let reports = div()
        .flex()
        .flex_col()
        .children(reports.map(|(at, act)| told(index, format!("report-{index}-{at}"), act, look)))
        .into_any_element();
    let order = if event.acts_first { [own, reports] } else { [reports, own] };
    div().flex().flex_col().children(order).into_any_element()
}

#[cfg(test)]
mod tests {
    use nucli_core::uplink::protocol::{ChatMessage, RemoteChat};

    use super::*;
    use crate::chat::Chat;

    #[test]
    fn folds_calls_and_lists_what_a_turn_edited() {
        let said = |role, text: &str| ChatMessage { role, text: text.into(), ..Default::default() };
        let edit = |file: &str, failed| ChatMessage {
            role: ChatRole::Tool,
            call: Some(ChatCall {
                name: "Edit".into(),
                detail: file.into(),
                added: 2,
                removed: 1,
                failed,
                ..Default::default()
            }),
            ..Default::default()
        };
        let messages = vec![
            said(ChatRole::User, "Go"),
            edit("/p/a.rs", false),
            edit("/p/a.rs", false),
            edit("/p/b.rs", true),
            said(ChatRole::Assistant, "Half done."),
            said(ChatRole::User, "[nucli] tab ab (Pump): Claude finished."),
            edit("/p/c.rs", false),
            said(ChatRole::Assistant, "Done."),
            said(ChatRole::User, "Next"),
            said(ChatRole::Assistant, "On it."),
        ];
        let mut chat = Chat::default();
        chat.apply(RemoteChat { messages: Some(messages), ..Default::default() }, None);
        let shown = chat.shown();
        assert_eq!((around(shown, 1), around(shown, 3), around(shown, 6)), (1..4, 1..4, 6..7));
        let ends = |working| (0..shown.len()).filter(|index| turn_end(shown, *index, working)).collect::<Vec<_>>();
        assert_eq!((ends(false), ends(true)), (vec![7, 9], vec![7]));
        let changed = ["/p/a.rs".to_string(), "/p/b.rs".to_string()];
        assert_eq!(edits(shown, 7, &changed), vec![("/p/a.rs".to_string(), 4, 2)]);
    }
}
