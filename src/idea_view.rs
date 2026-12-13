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

struct OpenItem<'a> {
    idea: &'a Idea,
    id: &'a str,
    text: &'a str,
    event: Event,
}

fn open_items<'a>(family: &[&'a Idea]) -> Vec<OpenItem<'a>> {
    let mut items = Vec::new();
    for (index, &idea) in family.iter().enumerate() {
        for entry in &idea.log {
            let (id, text, event) = match &entry.event {
                Event::Step { id, text } if index == 0 && idea.closed(id).is_none() => {
                    (id, text, Event::Done { step: id.clone() })
                }
                Event::Blocker { id, text } if idea.closed(id).is_none() => {
                    (id, text, Event::Unblocked { blocker: id.clone() })
                }
                _ => continue,
            };
            items.push(OpenItem { idea, id, text, event });
        }
    }
    items
}

fn resolve(view: &mut WorkspaceView, idea: &str, event: &Event, cx: &mut Context<WorkspaceView>) {
    if let Err(error) = crate::ideas::record_in(&view.workspace, idea, Actor::User, event.clone(), cx) {
        crate::actions::alert(&view.workspace, "Idea not updated", error, cx);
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
    Message,
}

pub fn timeline<'a>(family: &[&'a Idea]) -> Vec<(&'a Idea, &'a crate::ideas::Entry)> {
    let mut entries: Vec<_> = family.iter().flat_map(|idea| idea.log.iter().map(move |entry| (*idea, entry))).collect();
    entries.sort_by_key(|(_, entry)| entry.at);
    entries.dedup_by_key(|(_, entry)| entry.at);
    entries
}

pub fn describe(family: &[&Idea], member: &Idea, entry: &crate::ideas::Entry) -> (Kind, String) {
    let declared = |id: &str| {
        member.log.iter().find_map(|known| match &known.event {
            Event::Step { id: key, text } | Event::Blocker { id: key, text } if key == id => Some(text.clone()),
            _ => None,
        })
    };
    let name = |actor: &Actor| match actor {
        Actor::User => "you".to_string(),
        Actor::Nucleus => "nucleus".to_string(),
        Actor::Nucli => "nucli".to_string(),
        Actor::Tab(tab) => family
            .iter()
            .find(|known| known.tab == *tab)
            .map_or_else(|| crate::control::short(tab).to_string(), |known| known.id.clone()),
    };
    let who = name(&entry.by);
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
        Event::Message { to, text } => (Kind::Message, format!("→ {}: {text}", name(to))),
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
            Event::Question { id, text, options } => {
                let options = match options.is_empty() {
                    true => String::new(),
                    false => format!(" · {}", options.join(" · ")),
                };
                let text = prefixed(idea, member, &format!("{text}{options}"));
                let (idea, question) = (member.id.clone(), id.clone());
                let button = div()
                    .id(SharedString::from(format!("idea-answer-{idea}-{question}")))
                    .flex_none()
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.hover))
                    .child(format!("{} answer", icons::REPLY))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        cx.stop_propagation();
                        answer_dialog(view, &idea, &question, window, cx);
                    }));
                Some(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(div().flex_none().min_w(px(10.0)).text_color(theme.orange).child(icons::QUESTION))
                        .child(div().flex_1().min_w_0().child(text))
                        .child(button)
                        .into_any_element(),
                )
            }
            _ => None,
        })
        .collect();
    group(note, "Questions", theme.orange, questions, &mut rows, cx);
    let mut blockers = Vec::new();
    let mut steps = Vec::new();
    for item in open_items(&family) {
        let owner = item.idea.id.clone();
        let id = SharedString::from(format!("idea-item-{owner}:{}", item.id));
        let text = prefixed(idea, item.idea, item.text);
        let step = matches!(item.event, Event::Done { .. });
        let click = cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            resolve(view, &owner, &item.event, cx);
        });
        let row = div().flex().gap(px(6.0));
        let label = div().flex_1().min_w_0().text_color(theme.text).child(text);
        if step {
            let mark = div()
                .id(id)
                .flex_none()
                .min_w(px(10.0))
                .text_color(theme.muted)
                .cursor_pointer()
                .hover(|style| style.text_color(theme.accent))
                .tooltip(ui::tooltip("Complete step"))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(click)
                .child("○");
            steps.push(row.child(mark).child(label).into_any_element());
        } else {
            let clear = crate::nucleus_view::hover_action(
                format!("clear-{id}"),
                id.clone(),
                icons::CLOSE,
                "Clear blocker",
                &theme,
            )
            .cursor_pointer()
            .on_click(click);
            blockers.push(
                row.id(id.clone())
                    .group(id)
                    .child(div().flex_none().min_w(px(10.0)).text_color(theme.orange).child(icons::CROSS))
                    .child(label)
                    .child(clear)
                    .into_any_element(),
            );
        }
    }
    group(note, "Blockers", theme.orange, blockers, &mut rows, cx);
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
                Kind::Message => (icons::SEND, theme.faint),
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
    let mut actions = Vec::new();
    let mut items: Vec<_> = state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.parent.is_none())
        .filter_map(|idea| {
            let name = idea.note.clone().filter(|name| state.nucleus.notes.iter().any(|known| known.name == *name))?;
            let (done, total) = idea.progress();
            let family = family(state, idea);
            for item in open_items(&family) {
                let (label, glyph, color) = match item.event {
                    Event::Done { .. } => ("Complete step", icons::CHECK, theme.green),
                    _ => ("Clear blocker", icons::CLOSE, theme.orange),
                };
                let owner = item.idea.id.clone();
                let title = format!("{label} · {}", item.text);
                let detail = format!("{owner} · {}", item.id);
                actions.push(
                    palette::Item::new(title, move |view, _, cx| resolve(view, &owner, &item.event, cx))
                        .glyph(glyph, Some(color))
                        .detail(detail)
                        .keywords([item.idea.id.clone(), item.id.to_string()]),
                );
            }
            let asks = family.iter().map(|member| member.pending().len()).sum::<usize>();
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
    if !actions.is_empty() {
        items.push(
            palette::Item::new("Complete a step or clear a blocker…", move |view, window, cx| {
                let palette = cx.new(|cx| Palette::new("steps and blockers", "pick an item", actions.clone(), 0, cx));
                view.show_palette(palette, window, cx);
            })
            .glyph(icons::CHECK, Some(theme.green)),
        );
    }
    let palette = cx.new(|cx| Palette::new("show idea", "flashes its note beside the Nucleus chat", items, 0, cx));
    view.show_palette(palette, window, cx);
}

pub struct Asked {
    pub idea: String,
    pub question: String,
    pub tab: String,
    pub text: String,
    pub options: Vec<String>,
}

pub fn asked(state: &Workspace, tab: Option<&str>) -> Vec<Asked> {
    state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| tab.is_none_or(|tab| idea.tab == tab))
        .flat_map(|idea| {
            idea.pending().into_iter().filter_map(|entry| match &entry.event {
                Event::Question { id, text, options } => Some(Asked {
                    idea: idea.id.clone(),
                    question: id.clone(),
                    tab: idea.tab.clone(),
                    text: text.clone(),
                    options: options.clone(),
                }),
                _ => None,
            })
        })
        .collect()
}

fn answer_dialog(
    view: &mut WorkspaceView,
    idea: &str,
    question: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(asked) = view.state(cx).and_then(|state| {
        asked(state, None).into_iter().find(|asked| asked.idea == idea && asked.question == question)
    }) else {
        return;
    };
    let (idea, question) = (asked.idea.clone(), asked.question.clone());
    let finish = move |option: Option<String>, view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>| {
        let typed = view.prompt_text.trim().to_string();
        let Some(text) = Some(typed).filter(|typed| !typed.is_empty()).or(option) else { return };
        let workspace = view.workspace.clone();
        if let Err(error) = crate::ideas::answer(&workspace, &idea, &question, text, cx) {
            crate::actions::alert(&workspace, "Not answered", error, cx);
        }
    };
    let items: Vec<palette::Item> = match asked.options.is_empty() {
        true => {
            let finish = finish.clone();
            vec![palette::Item::new("answer", move |view, _, cx| finish(None, view, cx)).glyph(icons::REPLY, None)]
        }
        false => asked
            .options
            .iter()
            .map(|option| {
                let (finish, option) = (finish.clone(), option.clone());
                palette::Item::new(option.clone(), move |view, _, cx| finish(Some(option.clone()), view, cx))
                    .glyph(icons::REPLY, None)
            })
            .collect(),
    };
    view.prompt_text.clear();
    let title = format!("{} · {}", asked.idea, asked.text);
    let palette = cx.new(|cx| {
        let mut palette = Palette::new(&title, "type your own answer", items, 0, cx);
        palette.prompt = true;
        palette.choices = true;
        palette
    });
    view.show_palette(palette, window, cx);
}

pub fn answer_next(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let watched = state.nucleus.watching.clone().or_else(|| view.shown_tab.clone());
    let mut open = asked(state, None);
    open.sort_by_key(|asked| Some(&asked.tab) != watched.as_ref());
    match open.as_slice() {
        [] => {}
        [only] => {
            let (idea, question) = (only.idea.clone(), only.question.clone());
            answer_dialog(view, &idea, &question, window, cx);
        }
        _ => {
            let theme = ui::theme(cx);
            let items = open
                .into_iter()
                .map(|asked| {
                    let (idea, question) = (asked.idea.clone(), asked.question.clone());
                    palette::Item::new(asked.text.clone(), move |view, window, cx| {
                        answer_dialog(view, &idea, &question, window, cx)
                    })
                    .glyph(icons::QUESTION, Some(theme.orange))
                    .detail(asked.idea)
                })
                .collect();
            let palette = cx.new(|cx| Palette::new("answer a question", "pick the question", items, 0, cx));
            view.show_palette(palette, window, cx);
        }
    }
}

pub fn chat_strip(
    session: &crate::session::Session,
    theme: &crate::theme::Theme,
    cx: &Context<crate::session::Session>,
) -> Option<AnyElement> {
    let store = crate::store::store(cx).read(cx);
    let (state, tab) = match session.nucleus {
        true => (store.nucleus_of(&session.id)?, None),
        false => (store.workspace_of(&session.id)?, Some(session.id.as_str())),
    };
    let open = asked(state, tab);
    if open.is_empty() {
        return None;
    }
    let keys = if cfg!(target_os = "macos") { format!("{}⌥J", icons::KEY_CMD) } else { "ctrl alt J".into() };
    let rows = open.into_iter().map(|asked| {
        let options = match asked.options.is_empty() {
            true => String::new(),
            false => format!(" · {}", asked.options.join(" · ")),
        };
        let who = match session.nucleus {
            true => store.session(&asked.tab).map(|agent| format!("{} · ", agent.read(cx).display_title())),
            false => None,
        };
        div().flex().gap(px(8.0)).child(div().flex_none().text_color(theme.orange).child(icons::QUESTION)).child(
            div().flex_1().min_w_0().truncate().child(format!(
                "{}{}: {}{options}",
                who.unwrap_or_default(),
                asked.idea,
                asked.text
            )),
        )
    });
    Some(
        div()
            .flex_none()
            .flex()
            .flex_col()
            .mx(px(10.0))
            .mt(px(4.0))
            .mb(px(4.0))
            .px(px(8.0))
            .border_1()
            .border_color(theme.orange)
            .bg(theme.surface)
            .children(rows)
            .child(div().text_color(theme.faint).child(format!("{} answer {keys}", icons::REPLY)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{Entry, Recorded, assign, record};

    #[test]
    fn resolves_open_items_on_the_owning_idea() {
        let mut ideas = vec![
            Idea { id: "feature".into(), tab: "lead".into(), note: None, parent: None, log: Vec::new() },
            Idea {
                id: "docs".into(),
                tab: "helper".into(),
                note: None,
                parent: Some("feature".into()),
                log: Vec::new(),
            },
        ];
        let lead = Actor::Tab("lead".into());
        let helper = Actor::Tab("helper".into());
        let step = Event::Step { id: "build".into(), text: "Build".into() };
        let blocker = Event::Blocker { id: "key".into(), text: "No key".into() };
        record(&mut ideas, "feature", lead.clone(), step.clone()).unwrap();
        record(&mut ideas, "feature", lead, blocker.clone()).unwrap();
        record(&mut ideas, "docs", helper.clone(), step).unwrap();
        record(&mut ideas, "docs", helper, blocker).unwrap();

        let items = open_items(&[&ideas[0], &ideas[1]]);
        assert_eq!(items.len(), 3);
        let actions = items.into_iter().map(|item| (item.idea.id.clone(), item.event)).collect::<Vec<_>>();
        for (idea, event) in [actions[0].clone(), actions[2].clone()] {
            let result = record(&mut ideas, &idea, Actor::User, event.clone()).unwrap();
            let Recorded::New(entry) = result else { panic!() };
            assert_eq!(entry.by, Actor::User);
            assert!(matches!(record(&mut ideas, &idea, Actor::User, event), Ok(Recorded::Repeated(_))));
        }
        assert_eq!(ideas[0].progress(), (1, 1));
        assert_eq!(ideas[1].progress(), (0, 1));
        assert!(ideas[1].blockers().is_empty());
        let family = [&ideas[0], &ideas[1]];
        let remaining = open_items(&family);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].idea.id, "feature");
        assert_eq!(remaining[0].id, "key");
        let activity: Vec<_> = timeline(&family)
            .into_iter()
            .filter(|(_, entry)| entry.by == Actor::User)
            .map(|(idea, entry)| describe(&family, idea, entry).1)
            .collect();
        assert_eq!(activity, ["you did Build", "you cleared No key"]);
    }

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
        assert!(record(&mut ideas, "feature", lead.clone(), Event::Done { step: "api".into() }).is_ok());
        assert!(crate::ideas::log(&mut ideas, Actor::Nucleus, lead.clone(), "Ship it today."));
        assert!(crate::ideas::log(&mut ideas, lead, Actor::Tab("helper".into()), "Formal it is."));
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
                "feature did Build the API",
                "nucleus → feature: Ship it today.",
                "feature → docs: Formal it is."
            ]
        );
    }
}
