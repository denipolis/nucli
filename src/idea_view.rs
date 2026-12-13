use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::ideas::{Actor, Event, Idea};
use crate::palette::{self, Palette};
use crate::persist::Note;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub fn of_note<'a>(state: &'a Workspace, note: &Note) -> Option<&'a Idea> {
    state.nucleus.ideas.iter().find(|idea| idea.parent.is_none() && idea.note.as_deref() == Some(note.name.as_str()))
}

pub fn family<'a>(state: &'a Workspace, idea: &'a Idea) -> Vec<&'a Idea> {
    let mut found = vec![idea];
    let mut index = 0;
    while let Some(parent) = found.get(index).map(|parent| parent.id.clone()) {
        found.extend(state.nucleus.ideas.iter().filter(|child| child.parent.as_deref() == Some(parent.as_str())));
        index += 1;
    }
    found
}

pub fn progress(state: &Workspace, note: &Note) -> (usize, usize) {
    of_note(state, note).map_or((0, 0), Idea::progress)
}

fn line(glyph: &'static str, color: Hsla, text: String, muted: Hsla) -> AnyElement {
    div()
        .flex()
        .gap(px(6.0))
        .child(div().flex_none().min_w(px(10.0)).text_color(color).child(glyph))
        .child(div().flex_1().min_w_0().text_color(muted).child(text))
        .into_any_element()
}

fn group(
    note: &Note,
    title: &str,
    color: Hsla,
    lines: Vec<AnyElement>,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) {
    if lines.is_empty() {
        return;
    }
    let folded = crate::note_text::folded(note, title);
    rows.push(crate::note_text::heading(note, title, lines.len(), folded, Some(color), cx));
    if !folded {
        rows.extend(lines);
    }
}

fn depth(state: &Workspace, idea: &Idea) -> usize {
    std::iter::successors(idea.parent.as_deref(), |parent| {
        state.nucleus.ideas.iter().find(|known| known.id == *parent).and_then(|known| known.parent.as_deref())
    })
    .count()
}

fn prefixed(root: &Idea, member: &Idea, text: &str) -> String {
    match member.id == root.id {
        true => text.to_string(),
        false => format!("{}: {text}", member.id),
    }
}

pub enum Kind {
    Plan,
    Done,
    Action,
    Blocked,
    Unblocked,
    Result,
    Asked,
    Decided,
    Handoff,
}

pub fn timeline<'a>(family: &[&'a Idea]) -> Vec<(&'a Idea, &'a crate::ideas::Entry)> {
    let mut entries: Vec<_> = family.iter().flat_map(|idea| idea.log.iter().map(move |entry| (*idea, entry))).collect();
    entries.sort_by_key(|(_, entry)| entry.at);
    entries
}

pub fn describe(family: &[&Idea], member: &Idea, entry: &crate::ideas::Entry) -> (Kind, String) {
    let declared = |id: &str| {
        member.log.iter().find_map(|known| match &known.event {
            Event::Step { id: key, text } | Event::Blocker { id: key, text } if key == id => Some(text.clone()),
            _ => None,
        })
    };
    let who = match &entry.by {
        Actor::User => "you".to_string(),
        Actor::Nucleus => "nucleus".to_string(),
        Actor::Tab(_) => member.id.clone(),
    };
    let (kind, what) = match &entry.event {
        Event::Step { text, .. } => (Kind::Plan, format!("plans {text}")),
        Event::Done { step } => (Kind::Done, format!("did {}", declared(step).unwrap_or_else(|| step.clone()))),
        Event::Action { text } => (Kind::Action, text.clone()),
        Event::Blocker { text, .. } => (Kind::Blocked, format!("is blocked: {text}")),
        Event::Unblocked { blocker } => {
            (Kind::Unblocked, format!("cleared {}", declared(blocker).unwrap_or_else(|| blocker.clone())))
        }
        Event::Result { text } => (Kind::Result, format!("result: {text}")),
        Event::Question { text, .. } => (Kind::Asked, format!("asks: {text}")),
        Event::Answer { text, .. } => (Kind::Decided, format!("decided: {text}")),
        Event::Child { idea, .. } => {
            let child = family.iter().any(|known| known.id == *idea);
            (Kind::Handoff, format!("hands off {idea}{}", if child { "" } else { " (gone)" }))
        }
    };
    (kind, format!("{who} {what}"))
}

pub fn rows(state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let Some(idea) = of_note(state, note) else { return Vec::new() };
    let theme = ui::theme(cx);
    let family = family(state, idea);
    let mut rows = Vec::new();
    let questions = family
        .iter()
        .flat_map(|member| member.pending().into_iter().map(move |entry| (*member, entry)))
        .filter_map(|(member, entry)| match &entry.event {
            Event::Question { text, options, .. } => {
                let options = match options.is_empty() {
                    true => String::new(),
                    false => format!(" · {}", options.join(" · ")),
                };
                let text = prefixed(idea, member, &format!("{text}{options}"));
                Some(line(icons::QUESTION, theme.orange, text, theme.text))
            }
            _ => None,
        })
        .collect();
    group(note, "Questions", theme.orange, questions, &mut rows, cx);
    let blockers = family
        .iter()
        .flat_map(|member| member.blockers().into_iter().map(move |text| prefixed(idea, member, text)))
        .map(|text| line(icons::CROSS, theme.orange, text, theme.text))
        .collect();
    group(note, "Blockers", theme.orange, blockers, &mut rows, cx);
    let steps = idea
        .steps()
        .into_iter()
        .filter(|(_, done)| !done)
        .map(|(text, _)| line("○", theme.muted, text.into(), theme.text))
        .collect();
    group(note, "Steps", theme.blue, steps, &mut rows, cx);
    let results =
        idea.results().into_iter().map(|text| line(icons::CHECK, theme.green, text.into(), theme.text)).collect();
    group(note, "Results", theme.green, results, &mut rows, cx);
    let agents = family.iter().skip(1).map(|child| agent_row(state, child, cx)).collect();
    group(note, "Agents", theme.blue, agents, &mut rows, cx);
    let activity = timeline(&family)
        .into_iter()
        .map(|(member, entry)| {
            let (kind, text) = describe(&family, member, entry);
            let (glyph, color) = match kind {
                Kind::Plan => ("○", theme.faint),
                Kind::Done | Kind::Result => (icons::CHECK, theme.green),
                Kind::Action => (icons::DOT, theme.faint),
                Kind::Blocked => (icons::CROSS, theme.orange),
                Kind::Asked => (icons::QUESTION, theme.orange),
                Kind::Unblocked => (icons::CHECK, theme.muted),
                Kind::Decided => (icons::REPLY, theme.accent),
                Kind::Handoff => (icons::ARROW_RIGHT, theme.blue),
            };
            line(glyph, color, text, theme.muted)
        })
        .collect();
    group(note, "Activity", theme.muted, activity, &mut rows, cx);
    rows
}

fn agent_row(state: &Workspace, child: &Idea, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let store = crate::store::store(cx).read(cx);
    let session = store.session(&child.tab).map(|session| session.read(cx));
    let (glyph, color): (SharedString, Hsla) = session
        .and_then(|session| crate::sidebar::status_glyph(session, &theme, store.tick_fast))
        .unwrap_or_else(|| (icons::AGENT.into(), theme.faint));
    let title = session.map_or_else(|| "closed tab".to_string(), |session| session.display_title());
    let (done, total) = child.progress();
    let asks = child.pending().len();
    let tab = session.is_some().then(|| child.tab.clone());
    div()
        .id(SharedString::from(format!("idea-agent-{}", child.id)))
        .flex()
        .gap(px(6.0))
        .pl(px((depth(state, child) - 1) as f32 * 8.0))
        .child(div().flex_none().min_w(px(10.0)).text_color(color).child(glyph))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(div().flex_none().text_color(theme.faint).child(child.id.clone()))
        .when(asks > 0, |this| {
            this.child(div().flex_none().text_color(theme.orange).child(format!("{} {asks}", icons::QUESTION)))
        })
        .when(total > 0, |this| {
            let color = if done == total { theme.green } else { theme.faint };
            this.child(div().flex_none().text_color(color).child(format!("{done}/{total}")))
        })
        .when_some(tab, |this, tab| {
            this.cursor_pointer().hover(|style| style.bg(theme.hover)).on_click(cx.listener(
                move |view, _, window, cx| {
                    cx.stop_propagation();
                    crate::nucleus::watch(view, Some(tab.clone()), window, cx);
                },
            ))
        })
        .into_any_element()
}

pub fn plan_rows(state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    if note.name != "plan" {
        return Vec::new();
    }
    let theme = ui::theme(cx);
    let lines = state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.parent.is_none())
        .map(|idea| {
            let family = family(state, idea);
            let asks = family.iter().map(|member| member.pending().len()).sum::<usize>();
            let blocked = family.iter().any(|member| !member.blockers().is_empty());
            let (done, total) = idea.progress();
            let finished = total > 0 && done == total && asks == 0 && !blocked;
            let linked =
                idea.note.as_ref().and_then(|name| state.nucleus.notes.iter().find(|known| known.name == *name));
            let title = linked
                .map(|linked| if linked.title.is_empty() { linked.name.clone() } else { linked.title.clone() })
                .unwrap_or_else(|| idea.id.clone());
            let badge = match (asks, blocked) {
                (0, false) => None,
                (0, true) => Some((icons::CROSS.to_string(), theme.orange)),
                (asks, _) => Some((format!("{} {asks}", icons::QUESTION), theme.orange)),
            };
            let row = div()
                .id(SharedString::from(format!("plan-idea-{}", idea.id)))
                .flex()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(10.0))
                        .text_color(if finished { theme.green } else { theme.muted })
                        .child(if finished { "✓" } else { "○" }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(finished, |this| this.text_color(theme.faint))
                        .child(title),
                )
                .children(badge.map(|(text, color)| div().flex_none().text_color(color).child(text)))
                .when(total > 0, |this| {
                    let color = if done == total { theme.green } else { theme.faint };
                    this.child(div().flex_none().text_color(color).child(format!("{done}/{total}")))
                });
            match linked.map(|linked| linked.name.clone()) {
                Some(name) => row
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.hover))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        crate::nucleus_view::flash(view, name.clone(), cx);
                    }))
                    .into_any_element(),
                None => row.into_any_element(),
            }
        })
        .collect();
    let mut rows = Vec::new();
    group(note, "Ideas", theme.accent, lines, &mut rows, cx);
    rows
}

pub fn show(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let theme = ui::theme(cx);
    let items: Vec<_> = state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.parent.is_none())
        .filter_map(|idea| {
            let name = idea.note.clone().filter(|name| state.nucleus.notes.iter().any(|known| known.name == *name))?;
            let (done, total) = idea.progress();
            let asks = family(state, idea).iter().map(|member| member.pending().len()).sum::<usize>();
            let detail = match asks {
                0 => format!("{done}/{total}"),
                asks => format!("{} {asks} · {done}/{total}", icons::QUESTION),
            };
            let item = palette::Item::new(idea.id.clone(), move |view, window, cx| {
                crate::nucleus::set_shown(view, true, window, cx);
                crate::nucleus_view::flash(view, name.clone(), cx);
            })
            .glyph(icons::NOTE, Some(theme.yellow))
            .detail(detail);
            Some(item)
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("show idea", "flashes its note beside the Nucleus chat", items, 0, cx));
    view.show_palette(palette, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{Entry, Recorded, assign, record};

    #[test]
    fn orders_the_activity_of_an_idea_and_its_children() {
        let mut ideas = Vec::new();
        let idea = |id: &str, tab: &str, parent: Option<&str>| Idea {
            id: id.into(),
            tab: tab.into(),
            note: None,
            parent: parent.map(String::from),
            log: Vec::new(),
        };
        assert!(assign(&mut ideas, idea("feature", "lead", None), Actor::Nucleus).is_ok());
        let lead = Actor::Tab("lead".into());
        let step = Event::Step { id: "api".into(), text: "Build the API".into() };
        assert!(record(&mut ideas, "feature", lead.clone(), step).is_ok());
        assert!(assign(&mut ideas, idea("docs", "helper", Some("feature")), lead.clone()).is_ok());
        let ask = Event::Question { id: "tone".into(), text: "Formal?".into(), options: Vec::new() };
        assert!(record(&mut ideas, "docs", Actor::Tab("helper".into()), ask).is_ok());
        let answer = Event::Answer { question: "tone".into(), text: "Yes".into() };
        assert!(matches!(record(&mut ideas, "docs", Actor::User, answer), Ok(Recorded::New(_))));
        assert!(record(&mut ideas, "feature", lead, Event::Done { step: "api".into() }).is_ok());
        let family: Vec<&Idea> = vec![&ideas[0], &ideas[1]];
        let lines: Vec<String> = timeline(&family)
            .into_iter()
            .map(|(member, entry): (&Idea, &Entry)| describe(&family, member, entry).1)
            .collect();
        assert_eq!(
            lines,
            [
                "feature plans Build the API",
                "feature hands off docs",
                "docs asks: Formal?",
                "you decided: Yes",
                "feature did Build the API"
            ]
        );
    }
}
