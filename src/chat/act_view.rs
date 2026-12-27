use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClipboardItem, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use super::{Look, react_view};
use crate::acts::{self, Act, Names, Open, Outcome, Piece, Subject};
use crate::hover_card::{self, Spot};
use crate::messages::Call;
use crate::session::{Session, SessionEvent};
use crate::{icons, settings, spinner, ui};

pub const ICON_GAP: Pixels = px(4.0);
const ICON_WIDTH: f32 = 1.0;

fn shape(icon: &str) -> (f32, f32) {
    match icon {
        icons::ADD => (0.405, 0.89),
        icons::AGENT => (0.44, 0.82),
        icons::CHECK => (0.405, 1.0),
        icons::CLOSE => (0.3, 1.2),
        icons::CROSS => (0.3, 1.2),
        icons::DOT => (0.5, 1.0),
        acts::SENT => (0.295, 1.2),
        icons::EDIT => (0.435, 0.83),
        icons::EYE => (0.405, 1.0),
        icons::EYE_CLOSED => (0.415, 0.87),
        icons::FOLDER => (0.435, 0.92),
        icons::KEYBOARD => (0.52, 0.79),
        icons::LIMITS => (0.3, 1.04),
        icons::NOTE => (0.435, 0.93),
        icons::NUCLEUS => (0.355, 1.0),
        icons::PLAN => (0.405, 0.94),
        icons::QUESTION => (0.3, 1.06),
        icons::REFRESH => (0.375, 0.96),
        icons::REPLY => (0.445, 0.96),
        icons::REVIEW => (0.44, 0.79),
        icons::TRASH => (0.345, 0.96),
        icons::WARNING => (0.435, 0.86),
        _ => (0.3, 1.0),
    }
}

pub fn column(look: &Look) -> Pixels {
    px(look.paint.size * ICON_WIDTH) + ICON_GAP
}

fn rise(icon: &str) -> f32 {
    match icon {
        acts::SENT => 0.124,
        icons::REPLY => -0.018,
        _ => 0.0,
    }
}

#[derive(IntoElement)]
pub struct Mark<S: Into<SharedString> + 'static>(pub S, pub Hsla);

impl<S: Into<SharedString> + 'static> RenderOnce for Mark<S> {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let size = window.text_style().font_size.to_pixels(window.rem_size());
        let icon: SharedString = self.0.into();
        let (center, scale) = shape(&icon);
        div()
            .flex_none()
            .relative()
            .top(size * rise(&icon) * scale)
            .w(size * ICON_WIDTH)
            .pl(size * (ICON_WIDTH / 2.0 - center * scale))
            .font_family(settings::FONT)
            .text_size(size * scale)
            .line_height(window.line_height())
            .whitespace_nowrap()
            .text_color(self.1)
            .child(spinner::text(icon))
    }
}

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

pub fn link(element: Stateful<Div>, id: String, open: Open, full: &str, look: &Look) -> Stateful<Div> {
    let theme = look.theme;
    let session = look.paint.session.clone();
    let tab = match &open {
        Open::Tab(id) => look.known.tabs.get(id).cloned(),
        Open::Idea(_) => None,
    };
    element
        .cursor_pointer()
        .hover(|style| style.text_color(theme.accent).underline())
        .map(|this| match (tab, &open) {
            (Some(tab), Open::Tab(target)) => this.when_some(look.paint.hover, |this, card| {
                let build = super::on_tab(&look.paint.session, &tab, target.clone());
                this.relative().child(hover_card::area(card, Spot { key: id.into(), build }))
            }),
            _ => this.tooltip(ui::tooltip(format!("Open card: {full}"))),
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

fn name(id: String, subject: &Subject, color: Hsla, look: &Look) -> AnyElement {
    let (title, open) = look.known.names.find(subject);
    let shown = acts::short(&title);
    let cut = shown != title;
    let base = div().id(SharedString::from(id.clone())).min_w_0().truncate().text_color(color).child(shown);
    match open {
        Some(open) => {
            link(base, id, open, &title, look).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        }
        None => base.when(cut, |this| this.tooltip(ui::tooltip(title))),
    }
    .into_any_element()
}

fn named_first(named: Vec<AnyElement>, rest: Vec<AnyElement>) -> Div {
    let named = div().flex().flex_none().max_w_full().children(named);
    div().flex().min_w_0().overflow_hidden().whitespace_nowrap().child(named).children(rest)
}

fn sentence(id: &str, pieces: &[Piece], failed: bool, look: &Look) -> Div {
    let (words, named) = match failed {
        true => (look.theme.red, look.theme.red),
        false => (look.theme.muted, look.theme.text),
    };
    let first = pieces.iter().position(|piece| matches!(piece, Piece::Name(_)));
    let mut shown: Vec<AnyElement> = pieces
        .iter()
        .enumerate()
        .map(|(at, piece)| match piece {
            Piece::Name(subject) => name(format!("{id}-name-{at}"), subject, named, look),
            Piece::Words(words) if first.is_some_and(|first| at < first) => {
                div().flex_none().child(words.clone()).into_any_element()
            }
            Piece::Words(words) => div().min_w_0().truncate().child(words.clone()).into_any_element(),
        })
        .collect();
    let rest = shown.split_off(first.map_or(0, |first| first + 1));
    named_first(shown, rest).text_color(words)
}

fn color(icon: &str, theme: &crate::theme::Theme) -> Hsla {
    match icon {
        icons::CHECK => theme.green,
        icons::QUESTION | icons::WARNING | icons::REVIEW => theme.yellow,
        icons::CLOSE | icons::CROSS | icons::TRASH | icons::EYE_CLOSED => theme.muted,
        icons::EYE => theme.faint,
        icons::LIMITS => theme.orange,
        _ => theme.blue,
    }
}

fn mark(icon: &'static str, outcome: Outcome, look: &Look) -> Mark<&'static str> {
    let theme = look.theme;
    let (glyph, color) = match outcome {
        Outcome::Running => (spinner::MARK, theme.accent),
        Outcome::Failed if icon == icons::CHECK => (icons::CROSS, theme.red),
        Outcome::Failed => (icon, theme.red),
        Outcome::Stopped => (icon, theme.faint),
        Outcome::Done => (icon, color(icon, theme)),
    };
    Mark(glyph, color)
}

fn item(id: &str, icon: &'static str, pieces: &[Piece], outcome: Outcome, look: &Look) -> Div {
    div().flex().min_w_0().max_w_full().gap(ICON_GAP).child(mark(icon, outcome, look)).child(sentence(
        id,
        pieces,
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
                .children(text.lines().map(|line| {
                    let line = crate::chat_text::run(&line.replace('\t', "    "), None, true, &look.paint);
                    div().min_h(px(6.0)).child(line)
                })),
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

fn row(id: String) -> Stateful<Div> {
    div().id(SharedString::from(id)).flex().gap(px(8.0)).max_w_full().min_w_0().px(super::TOOL_PAD)
}

fn apart(row: impl IntoElement) -> Div {
    div().max_w_full().min_w_0().pt(super::TOOL_GAP).child(row)
}

fn said_text(id: String, text: &str, index: usize, look: &Look) -> Div {
    let born = look.entering.born(super::enter::Part::Message(index));
    crate::motion::born(div(), born, crate::motion::BASE, px(0.0))
        .max_w_full()
        .px(super::TOOL_PAD)
        .child(div().ml(column(look)).child(words(id, text, look)))
}

fn loud(call: &Call) -> bool {
    call.acts.iter().any(|act| !act.quiet)
}

pub fn rows(calls: &[(usize, &Call)], look: &Look) -> Option<Div> {
    let loud: Vec<(usize, &Call)> = calls.iter().filter(|(_, call)| loud(call)).copied().collect();
    loud.first()?;
    let rows = loud.into_iter().flat_map(|(index, call)| {
        let state = outcome(call, call.done < call.count && index >= look.live);
        let id = format!("chat-act-{index}");
        let open = look.opened.contains(&index);
        let acts: Vec<&Act> = call.acts.iter().filter(|act| !act.quiet).collect();
        let texts: Vec<Option<&str>> = acts.iter().map(|act| act.text.as_deref()).collect();
        let told: Vec<_> = if state == Outcome::Done {
            acts.iter().zip(texts.chunks(1)).map(|(act, texts)| (act.icon, told(act, look), texts)).collect()
        } else {
            let mut line = acts::line(&call.acts, state);
            if let Some(why) = why(call, look).filter(|_| state == Outcome::Failed) {
                match line.last_mut() {
                    Some(Piece::Words(words)) => words.push_str(&why),
                    _ => line.push(Piece::Words(why)),
                }
            }
            vec![(acts::icon(&call.acts), line, texts.as_slice())]
        };
        let answered = open && (state == Outcome::Failed || texts.contains(&None));
        let rows = told.into_iter().enumerate().flat_map(|(at, (icon, line, texts))| {
            let id = format!("{id}-{at}");
            let head = row(id.clone()).child(item(&id, icon, &line, state, look));
            let head = if look.replies {
                toggled(head, index, look).child(super::chevron(open, look.theme.muted))
            } else {
                head
            };
            let texts = texts.iter().flatten().filter(|_| open).enumerate();
            let texts = texts.map(|(part, text)| said_text(format!("{id}-text-{part}"), text, index, look));
            std::iter::once(apart(head)).chain(texts).collect::<Vec<_>>()
        });
        rows.chain(answered.then(|| answer(call, index, look))).collect::<Vec<_>>()
    });
    Some(div().max_w(relative(0.85)).min_w_0().flex().flex_col().items_start().children(rows))
}

fn why(call: &Call, look: &Look) -> Option<String> {
    let reason = acts::reason(&call.output)?;
    let loud: Vec<&Act> = call.acts.iter().filter(|act| !act.quiet).collect();
    let (first, others) = loud.split_first()?;
    let row = others.iter().all(|act| act.subject == first.subject).then_some(&first.subject);
    Some(format!(": {}", look.known.names.why(&reason, row)))
}

fn answer(call: &Call, index: usize, look: &Look) -> Div {
    let theme = look.theme;
    let shown = if call.output.is_empty() {
        let none = if call.done < call.count { "no output yet" } else { "no output" };
        div().text_color(theme.faint).child(none)
    } else {
        super::pane(format!("chat-act-output-{index}"), "output", call.output.clone(), theme)
    };
    let born = look.entering.born(super::enter::Part::Call(index));
    crate::motion::born(div(), born, crate::motion::BASE, px(0.0))
        .w_full()
        .px(super::TOOL_PAD)
        .child(div().ml(column(look)).child(shown))
}

pub fn own_tint(look: &Look) -> Hsla {
    look.theme.selection.opacity(0.62)
}

fn toggled(row: Stateful<Div>, index: usize, look: &Look) -> Stateful<Div> {
    let session = look.paint.session.clone();
    let hover = look.theme.hover;
    row.cursor_pointer().hover(move |style| style.bg(hover)).on_click(move |_, _, cx| {
        let _ = session.update(cx, |session, cx| {
            session.chat.toggle_message(index);
            cx.notify();
        });
    })
}

fn told(act: &Act, look: &Look) -> Vec<Piece> {
    let mut line = acts::line(std::slice::from_ref(act), Outcome::Done);
    if let Some(title) = &act.title
        && look.known.names.find(&act.subject).1.is_none()
    {
        for piece in &mut line {
            if let Piece::Name(subject) = piece {
                *subject = Subject::Named(title.clone());
            }
        }
    }
    line
}

fn said(act: &Act, id: String, look: &Look) -> Stateful<Div> {
    row(id.clone())
        .when_some(act.about.as_ref(), |this, about| {
            let about = about.lines().next().unwrap_or_default().to_string();
            this.tooltip(ui::tooltip(format!("In reply to {about}")))
        })
        .child(item(&id, act.icon, &told(act, look), Outcome::Done, look))
}

pub fn by_user(acts: &[Act], id: String, index: usize, marked: bool, look: &Look) -> Div {
    let rows = acts.iter().enumerate().map(|(at, act)| {
        let row = said(act, format!("{id}-{at}"), look);
        if marked && at + 1 == acts.len() { apart(react_view::badge(row, index, look)) } else { apart(row) }
    });
    let column = div().min_w_0().flex().flex_col().items_end().children(rows);
    div()
        .w_full()
        .px(super::EDGE - super::TOOL_PAD)
        .flex()
        .justify_end()
        .child(div().max_w(relative(0.8)).min_w_0().child(column))
}

pub fn reports(reports: &[Act], index: usize, look: &Look) -> Div {
    let open = look.opened.contains(&index);
    let rows = reports.iter().enumerate().flat_map(|(at, act)| {
        let id = format!("chat-report-{index}-{at}");
        let row = said(act, id.clone(), look);
        let row = match act.text.is_some() && look.replies {
            true => toggled(row, index, look).child(super::chevron(open, look.theme.muted)),
            false => row,
        };
        let text = act.text.as_deref().filter(|_| open).map(|text| said_text(format!("{id}-text"), text, index, look));
        std::iter::once(apart(row)).chain(text)
    });
    let column = div().max_w(relative(0.85)).min_w_0().flex().flex_col().items_start().children(rows);
    div().w_full().px(super::EDGE - super::TOOL_PAD).child(column)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext};

    use super::*;
    use crate::measured;

    struct Line(f32);

    impl Render for Line {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let part = |name: &'static str, width: f32| measured::mark(name, div().w(px(width)));
            let named = vec![
                part("before", 40.0).flex_none().into_any_element(),
                part("name", 100.0).min_w_0().into_any_element(),
            ];
            let rest = vec![part("question", 500.0).min_w_0().into_any_element()];
            div().w(px(self.0)).flex().flex_col().items_start().child(
                div().flex().max_w_full().min_w_0().child(
                    div()
                        .flex()
                        .max_w_full()
                        .min_w_0()
                        .child(part("icon", 20.0).flex_none())
                        .child(named_first(named, rest)),
                ),
            )
        }
    }

    #[gpui::test]
    fn a_name_keeps_its_width_until_the_text_after_it_is_gone(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Line(0.0));
        for (width, name, question) in
            [(700.0, 100.0, 500.0), (300.0, 100.0, 140.0), (160.0, 100.0, 0.0), (120.0, 60.0, 0.0)]
        {
            measured::clear();
            view.update(cx, |line, cx| {
                line.0 = width;
                cx.notify();
            });
            cx.run_until_parked();
            let shown = |part| measured::size(part).map(|size| f32::from(size.width));
            assert_eq!((shown("name"), shown("question")), (Some(name), Some(question)), "{width}");
        }
    }
}
