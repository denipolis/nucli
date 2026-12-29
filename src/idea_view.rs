pub(crate) mod content;
pub(crate) mod reply;

use gpui::prelude::FluentBuilder;
use std::time::{Duration, SystemTime};

use gpui::{
    AnyElement, App, AppContext, Context, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::ideas::{Actor, Entry, Event, Idea};
use crate::nucleus_menu::NucleusMenu;
use crate::palette::{self, Palette};
use crate::persist::Note;
use crate::session::Activity;
use crate::store::Workspace;
use crate::uplink::mark::{self, Elsewhere};
use crate::window::WorkspaceView;
use crate::{icons, menu, note_ui, spinner, ui};
pub(crate) use reply::{PREVIEW, Reply, has_reply, is_reply};

pub fn of_note<'a>(state: &'a Workspace, note: &Note) -> Option<&'a Idea> {
    crate::ideas::of_note(&state.nucleus.ideas, &note.name)
}

pub fn family<'a>(state: &'a Workspace, idea: &'a Idea) -> Vec<&'a Idea> {
    crate::ideas::family(&state.nucleus.ideas, idea)
}

fn own<'a>(state: &'a Workspace, card: &'a Idea) -> Vec<&'a Idea> {
    let mut found = vec![card];
    let mut index = 0;
    while let Some(parent) = found.get(index).map(|parent| parent.id.as_str()) {
        let children = crate::ideas::children(&state.nucleus.ideas, parent);
        found.extend(children.filter(|child| child.note.is_none() || child.hidden || parent == crate::ideas::PLAN));
        index += 1;
    }
    found
}

pub fn progress_bar(family: &[&Idea], tint: Hsla, theme: &crate::theme::Theme) -> Option<gpui::Div> {
    let (done, total) = crate::ideas::progress(family);
    let fill = if done == total { theme.green } else { tint };
    (total > 0).then(|| div().flex_none().w_full().h(px(2.0)).bg(theme.border).child(note_ui::fill(done, total, fill)))
}

fn summary(family: &[&Idea]) -> Option<String> {
    let (done, total) = family_progress(family);
    if total == 0 {
        return None;
    }
    if done == total {
        return Some(format!("All {total} steps done"));
    }
    let mut parts = vec![format!("{done} of {total} steps")];
    let next = family.iter().flat_map(|member| member.steps()).find(|(_, finished)| !finished);
    parts.extend(next.map(|(text, _)| format!("next: {text}")));
    parts.extend(time_left(family, done, total).map(|seconds| format!("{} left", rough(seconds))));
    Some(parts.join(" · "))
}

fn time_left(family: &[&Idea], done: usize, total: usize) -> Option<u64> {
    let entries = || family.iter().flat_map(|member| &member.log).filter(|entry| entry.time > 0);
    let start = entries().map(|entry| entry.time).min()?;
    let end = entries().filter(|entry| matches!(entry.event, Event::Done { .. })).map(|entry| entry.time).max()?;
    (done > 0).then(|| (end - start) * (total - done) as u64 / done as u64)
}

fn rough(seconds: u64) -> String {
    let minutes = ((seconds + 150) / 300 * 5).max(1);
    if minutes < 60 { format!("~{minutes} min") } else { format!("~{} h", (minutes + 30) / 60) }
}

pub fn family_progress(family: &[&Idea]) -> (usize, usize) {
    family
        .iter()
        .map(|member| member.progress())
        .fold((0, 0), |(done, total), (steps, count)| (done + steps, total + count))
}

pub(crate) fn checked_rows(
    view: &WorkspaceView,
    state: &Workspace,
    root: &Idea,
    member: &Idea,
    rows: &mut Vec<AnyElement>,
    steps: bool,
    cx: &Context<WorkspaceView>,
) {
    let theme = ui::theme(cx);
    for entry in &member.log {
        let (subject, color) = match &entry.event {
            Event::Step { id, text, .. } if steps && member.closed(id).is_some() => {
                (format!("step {id}: {text}"), theme.faint)
            }
            Event::Result { text, .. } if !steps => (format!("result: {text}"), theme.text),
            _ => continue,
        };
        let id = format!("idea-checked-{}-{}", member.id, entry.at);
        let reply = Reply::new(state, &member.id, subject, cx);
        let button = reply.as_ref().map(|reply| reply.button(format!("reply-{id}"), cx));
        let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
        rows.push(
            note_ui::row(id, &theme)
                .items_start()
                .when(!steps, |row| row.px(px(note_ui::END)).py(px(note_ui::ROW_GAP)))
                .when_some(reply, |row, reply| row.nucleus_menu(move |_, _| vec![reply.menu()]))
                .child(note_ui::mark(icons::CHECK, theme.green))
                .child(div().flex_1().min_w_0().text_color(color).child(content::entry(
                    view,
                    member,
                    entry,
                    prefixed(root, member, &entry.event.summary()),
                    cx,
                )))
                .children(button)
                .into_any_element(),
        );
        rows.extend(sent.map(|sent| div().when(!steps, |row| row.px(px(note_ui::END))).child(sent).into_any_element()));
    }
}

pub(crate) fn prefixed(root: &Idea, member: &Idea, text: &str) -> String {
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
    entry: &'a Entry,
}

fn open_items<'a>(family: &[&'a Idea], include_children: bool) -> Vec<OpenItem<'a>> {
    let mut items = Vec::new();
    for (index, &idea) in family.iter().enumerate() {
        for entry in &idea.log {
            let (id, text, event) = match &entry.event {
                Event::Step { id, text, .. } if (include_children || index == 0) && idea.closed(id).is_none() => {
                    (id, text, Event::Done { step: id.clone() })
                }
                Event::Blocker { id, text, .. } if idea.closed(id).is_none() => {
                    (id, text, Event::Unblocked { blocker: id.clone() })
                }
                _ => continue,
            };
            items.push(OpenItem { idea, id, text, event, entry });
        }
    }
    items
}

pub(crate) fn resolve(view: &WorkspaceView, idea: &str, event: &Event, cx: &mut Context<WorkspaceView>) {
    if view.state(cx).is_some_and(|state| state.host.is_some()) {
        crate::uplink::remote_actions::nucleus_action(
            &view.workspace,
            crate::uplink::protocol::NucleusAction::IdeaEvent { idea: idea.to_string(), event: event.clone() },
            cx,
        );
        return;
    }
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

pub fn timeline<'a>(family: &[&'a Idea]) -> Vec<(&'a Idea, &'a Entry)> {
    let mut entries: Vec<_> = family.iter().flat_map(|idea| idea.log.iter().map(move |entry| (*idea, entry))).collect();
    entries.sort_by_key(|(_, entry)| entry.at);
    entries.dedup_by_key(|(_, entry)| entry.at);
    entries
}

pub fn describe(family: &[&Idea], member: &Idea, entry: &Entry) -> (Kind, String) {
    let declared = |id: &str| {
        member.log.iter().find_map(|known| match &known.event {
            Event::Step { id: key, .. } | Event::Blocker { id: key, .. } if key == id => Some(known.event.summary()),
            _ => None,
        })
    };
    let agent = |tab: &str| {
        let known = family.iter().find(|known| known.tab.as_deref() == Some(tab));
        known.and_then(|known| known.name()).map_or_else(|| "the agent".to_string(), |name| format!("agent {name}"))
    };
    let subject = |actor: &Actor| match actor {
        Actor::User => "You".to_string(),
        Actor::Nucleus => "The Nucleus".to_string(),
        Actor::Nucli => "Nucli".to_string(),
        Actor::Tab(tab) => ui::title(&agent(tab)).to_string(),
        Actor::Fork(_) => "The idea chat".to_string(),
    };
    let object = |actor: &Actor| match actor {
        Actor::User => "you".to_string(),
        Actor::Nucleus => "the Nucleus".to_string(),
        Actor::Nucli => "Nucli".to_string(),
        Actor::Tab(tab) => agent(tab),
        Actor::Fork(_) => "the idea chat".to_string(),
    };
    let who = subject(&entry.by);
    let (kind, what) = match &entry.event {
        Event::Step { .. } => (Kind::Plan, format!("planned a step: {}", entry.event.summary())),
        Event::Done { step } => (Kind::Done, format!("completed {}", declared(step).unwrap_or_else(|| step.clone()))),
        Event::Action { .. } => (Kind::Action, format!("noted: {}", entry.event.summary())),
        Event::Blocker { .. } => (Kind::Blocked, format!("reported a blocker: {}", entry.event.summary())),
        Event::Unblocked { blocker } => {
            (Kind::Unblocked, format!("cleared the blocker {}", declared(blocker).unwrap_or_else(|| blocker.clone())))
        }
        Event::Result { .. } => (Kind::Result, format!("recorded a result: {}", entry.event.summary())),
        Event::Question { .. } => (Kind::Asked, format!("asked: {}", entry.event.summary())),
        Event::Answer { text, .. } => (Kind::Decided, format!("answered: {text}")),
        Event::Child { idea, .. } => {
            let child = family.iter().any(|known| known.id == *idea);
            (Kind::Handoff, format!("handed the work to {idea}{}", if child { "" } else { " (gone)" }))
        }
        Event::Message { to, text } => (Kind::Message, format!("sent {} a message: {text}", object(to))),
    };
    (kind, format!("{who} {what}"))
}

fn toggle(
    note: &Note,
    key: &'static str,
    folded: bool,
    cx: &Context<WorkspaceView>,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    let name = note.name.clone();
    cx.listener(move |view, _, _, cx| {
        cx.stop_propagation();
        crate::nucleus_view::change_note(view, &name, cx, |note| {
            note.groups.insert(key.into(), !folded);
        });
    })
}

fn section(
    note: &Note,
    title: &'static str,
    count: usize,
    progress: Option<String>,
    rows: &mut Vec<AnyElement>,
    cx: &Context<WorkspaceView>,
) -> bool {
    if count == 0 {
        return false;
    }
    let folded = note.groups.get(title).copied().unwrap_or(title == "Activity");
    let id = SharedString::from(format!("idea-section-{}-{title}", note.name));
    let count = progress.unwrap_or_else(|| count.to_string());
    let heading = note_ui::section(id, title, Some(count), Vec::new(), folded, None, &ui::theme(cx))
        .when(!rows.is_empty(), |this| this.mt(px(6.0)))
        .on_click(toggle(note, title, folded, cx));
    rows.push(heading.into_any_element());
    !folded
}

pub(crate) fn question(
    view: &WorkspaceView,
    state: &Workspace,
    member: &Idea,
    entry: &Entry,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let Event::Question { id, text, options, files, .. } = &entry.event else { unreachable!() };
    let theme = ui::theme(cx);
    let owner = crate::uplink::remote_actions::host(&state.id, cx);
    let shown = format!("idea-question-{}:{id}", member.id);
    let need = crate::ideas::Need::Question { owner: member, entry };
    let (subject_idea, subject) = need.subject();
    let reply = Reply::new(state, subject_idea, subject, cx);
    let menu = |initial| idea_question_menu(member, id, text, initial, reply.clone());
    let button = reply.as_ref().map(|reply| reply.button(format!("reply-question-{}-{id}", member.id), cx));
    let buttons = button.map(IntoElement::into_any_element).into_iter().collect();
    let block = attention_row(
        icons::QUESTION,
        content::entry(view, member, entry, entry.event.summary(), cx),
        None,
        buttons,
        &theme,
    )
    .children(reply.as_ref().and_then(|reply| reply.sent(state, cx)))
    .children(crate::kept::view::attached(&shown, files, owner, cx))
    .nucleus_menu(menu(0));
    if state.host.is_some() && !crate::uplink::remote_actions::control(&state.id, cx) {
        let rows = options.iter().map(|option| {
            let row = note_ui::line(&theme).child(note_ui::mark("○", theme.muted));
            row.child(div().flex_1().min_w_0().text_color(theme.text).child(option.clone())).into_any_element()
        });
        return block.children(crate::kept::view::choices(&shown, files, owner, rows.collect(), cx)).into_any_element();
    }
    let mut rows = Vec::new();
    for (index, option) in options.iter().enumerate() {
        let (idea, question) = (member.id.clone(), id.clone());
        let key = SharedString::from(format!("idea-option-{idea}:{question}:{index}"));
        let row = note_ui::option(key, "○", option.clone(), Some(index + 1), &theme)
            .nucleus_menu(menu(index))
            .on_click(cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                answer_dialog(view, &idea, &question, index, window, cx);
            }));
        rows.push(row.into_any_element());
    }
    let block = block.children(crate::kept::view::choices(&shown, files, owner, rows, cx));
    let (idea, question) = (member.id.clone(), id.clone());
    let key = SharedString::from(format!("idea-other-{idea}:{question}"));
    let custom = options.len();
    let other = note_ui::option(key, icons::EDIT, "Other…", None, &theme).nucleus_menu(menu(custom)).on_click(
        cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            answer_dialog(view, &idea, &question, custom, window, cx);
        }),
    );
    block.child(other).into_any_element()
}

fn question_menu(
    answer: Option<menu::Run>,
    agent: Option<String>,
    text: &str,
    reply: Option<&Reply>,
) -> Vec<menu::Item> {
    let mut acts = Vec::new();
    if let Some(answer) = answer {
        acts.push(menu::action("Answer…", move |view, window, cx| answer(view, window, cx)));
    }
    if let Some(tab) = agent {
        acts.push(menu::action("Look into the Agent", move |view, window, cx| {
            crate::nucleus::watch(view, Some(tab.clone()), window, cx)
        }));
    }
    acts.extend(reply.map(Reply::menu));
    crate::nucleus_menu::sections([acts, vec![menu::copy("Copy Question", text)]])
}

fn idea_question_menu(
    member: &Idea,
    question: &str,
    text: &str,
    initial: usize,
    reply: Option<Reply>,
) -> impl Fn(&WorkspaceView, &App) -> Vec<menu::Item> + 'static {
    let (idea, question, tab, text) = (member.id.clone(), question.to_owned(), member.tab.clone(), text.to_owned());
    move |view, cx| {
        let (idea, question) = (idea.clone(), question.clone());
        let answer = (!crate::nucleus::watch_only(view, cx)).then(|| {
            std::rc::Rc::new(move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
                answer_dialog(view, &idea, &question, initial, window, cx)
            }) as menu::Run
        });
        let agent = tab.clone().filter(|tab| view.store(cx).session(tab).is_some());
        question_menu(answer, agent, &text, reply.as_ref())
    }
}

pub(crate) fn attention_row(
    glyph: &'static str,
    text: impl IntoElement,
    who: Option<String>,
    actions: Vec<AnyElement>,
    theme: &crate::theme::Theme,
) -> gpui::Div {
    let prompt = div()
        .flex()
        .items_start()
        .gap(px(note_ui::GAP))
        .pr(px(note_ui::END))
        .child(note_ui::mark(glyph, theme.orange))
        .when_some(who, |this, who| this.child(note_ui::chip("", who, theme.faint)))
        .child(div().flex_1().min_w_0().text_color(theme.text).child(text))
        .children(actions);
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .border_l_2()
        .border_color(theme.orange)
        .bg(theme.orange.opacity(0.06))
        .pl(px(note_ui::PAD))
        .pr(px(note_ui::PAD - note_ui::END))
        .py(px(note_ui::END))
        .mb(px(4.0))
        .child(prompt)
}

pub(crate) fn waiting_reply(state: &Workspace, tab: &str, question: &str, cx: &App) -> Option<Reply> {
    let idea = state.nucleus.ideas.iter().find(|idea| idea.tab.as_deref() == Some(tab))?;
    Reply::new(state, &idea.id, format!("question: {question}"), cx)
}

pub(crate) fn waiting_question(
    state: &Workspace,
    tab: &str,
    who: Option<String>,
    cx: &Context<WorkspaceView>,
) -> Option<AnyElement> {
    let theme = ui::theme(cx);
    let session = crate::store::store(cx).read(cx).session(tab)?.read(cx);
    if session.activity != Activity::Waiting || session.exit.is_some() {
        return None;
    }
    let hosted =
        state.nucleus.notes.iter().find(|note| note.tab.as_deref() == Some(tab)).and_then(|note| note.hosted.as_ref());
    let text = crate::answer::question(state, session)?.text;
    let left = hosted
        .map_or_else(|| crate::nucleus::decides_in(session, &state.id, cx), |hosted| hosted.decides)
        .map(|left| left.as_secs());
    let watched = tab.to_string();
    let key = SharedString::from(format!("idea-waiting-{tab}"));
    let open = note_ui::option(key, icons::EYE, "Look into the agent", None, &theme).on_click(cx.listener(
        move |view, _, window, cx| {
            cx.stop_propagation();
            crate::nucleus::watch(view, Some(watched.clone()), window, cx);
        },
    ));
    let reply = waiting_reply(state, tab, &text, cx);
    let buttons = reply.as_ref().map(|reply| reply.button(format!("reply-waiting-{tab}"), cx).into_any_element());
    let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
    let menu = {
        let (tab, text) = (tab.to_owned(), text.clone());
        move |view: &WorkspaceView, cx: &App| {
            let target = tab.clone();
            let answer = (!crate::nucleus::watch_only(view, cx)).then(|| {
                std::rc::Rc::new(
                    move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
                        crate::answer::agent(view, &target, 0, window, cx)
                    },
                ) as menu::Run
            });
            question_menu(answer, Some(tab.clone()), &text, reply.as_ref())
        }
    };
    let mut block = attention_row(icons::QUESTION, text, who, buttons.into_iter().collect(), &theme)
        .children(sent)
        .nucleus_menu(menu)
        .child(open);
    if state.host.is_none() || crate::uplink::remote_actions::control(&state.id, cx) {
        let key = SharedString::from(format!("idea-answer-{tab}"));
        let target = tab.to_string();
        let answer = note_ui::option(key, icons::REPLY, "Answer the agent", None, &theme).on_click(cx.listener(
            move |view, _, window, cx| {
                cx.stop_propagation();
                crate::answer::agent(view, &target, 0, window, cx);
            },
        ));
        block = block.child(answer);
    }
    let block = block.when_some(left, |this, left| {
        this.child(div().pl(note_ui::text_start(0)).pr(px(note_ui::END)).text_color(theme.orange).child(format!(
            "{} {}:{:02}",
            icons::CLOCK,
            left / 60,
            left % 60
        )))
    });
    Some(block.into_any_element())
}

pub(crate) fn is_waiting(tab: &str, cx: &App) -> bool {
    crate::store::store(cx)
        .read(cx)
        .session(tab)
        .is_some_and(|session| session.read(cx).activity == Activity::Waiting && session.read(cx).exit.is_none())
}

pub(crate) fn needs_rows(
    view: &WorkspaceView,
    state: &Workspace,
    family: &[&Idea],
    cx: &Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let Some(root) = family.first() else { return Vec::new() };
    let theme = ui::theme(cx);
    let control = !crate::nucleus::watch_only(view, cx);
    let mut rows = Vec::new();
    for need in crate::ideas::needs(&state.nucleus.ideas, family, |tab| is_waiting(tab, cx)) {
        let subject = need.subject().1;
        match need {
            crate::ideas::Need::Agent { owner, tab } => {
                let who = (owner.id != root.id && !owner.title.is_empty()).then(|| owner.title.clone());
                rows.extend(waiting_question(state, tab, who, cx));
            }
            crate::ideas::Need::Question { owner, entry } => rows.push(question(view, state, owner, entry, cx)),
            crate::ideas::Need::Blocker { owner, id, text, entry } => {
                let event = Event::Unblocked { blocker: id.to_string() };
                let (owner_id, row_id) = (owner.id.clone(), SharedString::from(format!("idea-item-{}:{id}", owner.id)));
                let reply = Reply::new(state, &owner_id, subject, cx);
                let reply_button =
                    reply.as_ref().map(|reply| reply.button(format!("reply-{row_id}"), cx).into_any_element());
                let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
                let menu = {
                    let (owner, event, text) = (owner_id.clone(), event.clone(), prefixed(root, owner, text));
                    move |_: &WorkspaceView, _: &App| {
                        idea_item_menu(&owner, &event, &text, None, reply.as_ref(), control)
                    }
                };
                let click = cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    resolve(view, &owner_id, &event, cx);
                });
                let clear = note_ui::icon_action(format!("clear-{row_id}"), icons::CHECK, "Clear blocker", &theme)
                    .self_start()
                    .cursor_pointer()
                    .on_click(click)
                    .into_any_element();
                let who = (owner.id != root.id).then(|| owner.id.clone());
                let buttons = reply_button.into_iter().chain(control.then_some(clear)).collect();
                rows.push(
                    attention_row(
                        icons::CROSS,
                        content::entry(view, owner, entry, entry.event.summary(), cx),
                        who,
                        buttons,
                        &theme,
                    )
                    .children(sent)
                    .nucleus_menu(menu)
                    .into_any_element(),
                );
            }
        }
    }
    rows
}

pub(crate) fn step_rows(
    view: &WorkspaceView,
    state: &Workspace,
    family: &[&Idea],
    note: Option<&Note>,
    steps: &mut Vec<AnyElement>,
    cx: &Context<WorkspaceView>,
) {
    let Some(idea) = family.first() else { return };
    let theme = ui::theme(cx);
    let control = !crate::nucleus::watch_only(view, cx);
    for item in open_items(family, note.is_none()) {
        if !matches!(item.event, Event::Done { .. }) {
            continue;
        }
        let owner = item.idea.id.clone();
        let id = SharedString::from(format!("idea-item-{owner}:{}", item.id));
        let text = prefixed(idea, item.idea, item.text);
        let quote = note.map(|note| crate::nucleus::quoted(&note.name, &note.title, &text));
        let subject = format!("step {}: {}", item.id, item.text);
        let reply = Reply::new(state, &owner, subject, cx);
        let reply_button = reply.as_ref().map(|reply| reply.button(format!("reply-{id}"), cx).into_any_element());
        let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
        let menu = {
            let (owner, event, text) = (owner.clone(), item.event.clone(), text.clone());
            move |_: &WorkspaceView, _: &App| {
                idea_item_menu(&owner, &event, &text, quote.clone(), reply.as_ref(), control)
            }
        };
        let click = cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            resolve(view, &owner, &item.event, cx);
        });
        let mark = note_ui::mark("○", theme.muted).id(id.clone()).when(control, |mark| {
            mark.cursor_pointer()
                .hover(|style| style.text_color(theme.accent))
                .tooltip(ui::tooltip("Complete step"))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(click)
        });
        steps.push(
            note_ui::row(format!("idea-row-{id}"), &theme)
                .nucleus_menu(menu)
                .child(mark)
                .child(div().flex_1().min_w_0().text_color(theme.text).child(content::entry(
                    view,
                    item.idea,
                    item.entry,
                    prefixed(idea, item.idea, &item.entry.event.summary()),
                    cx,
                )))
                .children(reply_button)
                .into_any_element(),
        );
        steps.extend(sent);
    }
}

fn idea_item_menu(
    owner: &str,
    event: &Event,
    text: &str,
    quote: Option<String>,
    reply: Option<&Reply>,
    control: bool,
) -> Vec<menu::Item> {
    let label = if matches!(event, Event::Done { .. }) { "Complete Step" } else { "Clear Blocker" };
    let (owner, event) = (owner.to_owned(), event.clone());
    let resolve = menu::action(label, move |view, _, cx| resolve(view, &owner, &event, cx));
    let mut acts: Vec<_> = reply.map(Reply::menu).into_iter().chain(control.then_some(resolve)).collect();
    if let Some(quote) = quote {
        acts.push(menu::action("Mention in Chat", move |view, window, cx| {
            crate::nucleus::attach(view, quote.clone(), window, cx)
        }));
    }
    crate::nucleus_menu::sections([acts, vec![menu::copy("Copy Text", text)]])
}

fn review_row(state: &Workspace, idea: &Idea, control: bool, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let id = SharedString::from(format!("idea-review-{}", idea.id));
    let reply = Reply::new(state, &idea.id, "review of the result".to_owned(), cx);
    let button = reply.as_ref().map(|reply| reply.button(format!("reply-{id}"), cx));
    let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
    let target = idea.id.clone();
    let approve = note_ui::icon_action(format!("approve-{id}"), icons::CHECK, "Approve", &theme)
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            crate::board_view::approve(view, &target, window, cx);
        }));
    let row = note_ui::row(id, &theme)
        .gap(px(note_ui::ACTION_GAP))
        .child(
            div()
                .flex_1()
                .flex()
                .gap(px(note_ui::GAP))
                .child(note_ui::mark(icons::EYE, theme.cyan))
                .child(div().text_color(theme.cyan).child("Ready for review")),
        )
        .children(button)
        .children(control.then_some(approve));
    div().flex().flex_col().child(row).children(sent).into_any_element()
}

fn agents_section(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    family: &[&Idea],
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) {
    let mut listed = std::collections::HashSet::new();
    let agents: Vec<&&Idea> = family
        .iter()
        .filter(|member| {
            member.tab.as_ref().is_some_and(|tab| view.store(cx).session(tab).is_some() && listed.insert(tab))
        })
        .collect();
    if section(note, "Agents", agents.len(), None, rows, cx) {
        for member in agents {
            let Some(tab) = &member.tab else { continue };
            let agent = Agent {
                key: member.id.clone(),
                tab,
                idea: Some(&member.id),
                progress: member.progress(),
                depth: crate::ideas::ancestors(&state.nucleus.ideas, member).count().saturating_sub(1),
            };
            rows.extend(agent_rows(view, state, agent, cx));
        }
    }
}

pub fn rows_top(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(idea) = of_note(state, note) else { return };
    let theme = ui::theme(cx);
    let family = own(state, idea);
    let plan = idea.id == crate::ideas::PLAN;
    if !plan && crate::board_view::awaiting_review(view, state, &idea.id, cx) {
        rows.push(review_row(state, idea, !crate::nucleus::watch_only(view, cx), cx));
    }
    if !plan {
        rows.extend(
            summary(&family).map(|text| div().truncate().text_color(theme.muted).child(text).into_any_element()),
        );
        agents_section(view, state, note, &family, rows, cx);
    }
    let needs = needs_rows(view, state, &family, cx);
    if plan {
        if section(note, "Needs you", needs.len(), None, rows, cx) {
            rows.extend(needs);
        }
        return;
    }
    let mut steps = Vec::new();
    step_rows(view, state, &family, Some(note), &mut steps, cx);
    if section(note, "Needs you", needs.len(), None, rows, cx) {
        rows.extend(needs);
    }
    let done: Vec<_> = idea.steps().into_iter().filter_map(|(text, done)| done.then_some(text)).collect();
    let total = steps.len() + done.len();
    let progress = format!("{}/{total}", done.len());
    if section(note, "Steps", total, Some(progress), rows, cx) {
        rows.extend(steps);
        if !done.is_empty() {
            let folded = note.groups.get("Steps done").copied().unwrap_or(true);
            let summary = div()
                .id(SharedString::from(format!("idea-done-{}", idea.id)))
                .pr(px(note_ui::END))
                .text_color(theme.faint)
                .cursor_pointer()
                .hover(|style| style.bg(theme.hover))
                .child(format!("✓ {} done", done.len()))
                .on_click(toggle(note, "Steps done", folded, cx));
            rows.push(summary.into_any_element());
            if !folded {
                checked_rows(view, state, idea, idea, rows, true, cx);
            }
        }
    }
}

pub(crate) fn activity<'a>(family: &[&'a Idea]) -> Vec<(&'a Idea, &'a Entry)> {
    timeline(family)
        .into_iter()
        .filter(|(_, entry)| match &entry.event {
            Event::Step { .. } => false,
            Event::Message { text, .. } => entry.by != Actor::Nucli && !text.starts_with("[nucli]"),
            _ => true,
        })
        .collect()
}

fn visible_activity<T>(entries: &[T], all: bool) -> &[T] {
    if all { entries } else { &entries[entries.len().saturating_sub(6)..] }
}

pub(crate) fn activity_rows(
    view: &WorkspaceView,
    state: &Workspace,
    family: &[&Idea],
    entries: &[(&Idea, &Entry)],
    rows: &mut Vec<AnyElement>,
    cx: &Context<WorkspaceView>,
) {
    let theme = ui::theme(cx);
    for (member, entry) in entries {
        let (kind, text) = describe(family, member, entry);
        let (glyph, color) = match kind {
            Kind::Plan => continue,
            Kind::Done | Kind::Result => (icons::CHECK, theme.green),
            Kind::Action => (icons::DOT, theme.faint),
            Kind::Blocked => (icons::CROSS, theme.orange),
            Kind::Asked => (icons::QUESTION, theme.orange),
            Kind::Unblocked => (icons::CHECK, theme.muted),
            Kind::Decided => (icons::REPLY, theme.accent),
            Kind::Handoff => (icons::ARROW_RIGHT, theme.blue),
            Kind::Message => (icons::SEND, theme.faint),
        };
        let id = format!("idea-activity-{}-{}", member.id, entry.at);
        let reply = Reply::new(state, &member.id, format!("activity entry: {text}"), cx);
        let button = reply.as_ref().map(|reply| reply.button(format!("reply-{id}"), cx));
        let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
        let row = note_ui::row(id, &theme)
            .when_some(reply, |row, reply| row.nucleus_menu(move |_, _| vec![reply.menu()]))
            .tooltip(ui::tooltip(text.clone()))
            .child(note_ui::mark(glyph, color))
            .child(div().flex_1().min_w_0().text_color(theme.muted).child(if entry.event.content().is_some() {
                content::entry(view, member, entry, text, cx)
            } else {
                div().truncate().child(text.replace(['\n', '\r'], " ")).into_any_element()
            }))
            .children(button);
        rows.push(row.into_any_element());
        rows.extend(sent);
    }
}

pub fn rows_bottom(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(idea) = of_note(state, note).filter(|idea| idea.id != crate::ideas::PLAN) else { return };
    let theme = ui::theme(cx);
    let family = own(state, idea);
    let results = idea.results();
    if section(note, "Results", results.len(), None, rows, cx) {
        checked_rows(view, state, idea, idea, rows, false, cx);
    }
    let entries = activity(&family);
    if section(note, "Activity", entries.len(), None, rows, cx) {
        let all = !note.groups.get("Activity all").copied().unwrap_or(true);
        let visible = visible_activity(&entries, all);
        activity_rows(view, state, &family, visible, rows, cx);
        if visible.len() < entries.len() {
            let show = div()
                .id(SharedString::from(format!("idea-all-{}", idea.id)))
                .pr(px(note_ui::END))
                .text_color(theme.faint)
                .cursor_pointer()
                .hover(|style| style.bg(theme.hover))
                .child(format!("show all ({})", entries.len()))
                .on_click(toggle(note, "Activity all", true, cx));
            rows.push(show.into_any_element());
        }
    }
}

pub struct Agent<'a> {
    pub key: String,
    pub tab: &'a str,
    pub idea: Option<&'a str>,
    pub progress: (usize, usize),
    pub depth: usize,
}

pub struct Described {
    pub glyph: &'static str,
    pub color: Hsla,
    pub title: String,
    pub status: (SharedString, Hsla),
    pub second: String,
    pub summary: String,
    pub details: String,
    pub status_time: Option<String>,
    pub place: Option<Elsewhere>,
    pub tooltip: String,
}

pub fn described(
    view: &WorkspaceView,
    state: &Workspace,
    tab: &str,
    idea: Option<&str>,
    cx: &App,
) -> Option<Described> {
    let theme = ui::theme(cx);
    let session = view.store(cx).session(tab)?.read(cx);
    let (glyph, color) = crate::sidebar::tab_glyph(session);
    let limited = session.limited_until();
    let countdown = (session.exit.is_none() && session.activity == Activity::Waiting)
        .then(|| {
            let note = state.nucleus.notes.iter().find(|note| note.tab.as_deref() == Some(tab));
            note.and_then(|note| note.hosted.as_ref())
                .map_or_else(|| crate::nucleus::decides_in(session, &view.workspace, cx), |hosted| hosted.decides)
        })
        .flatten();
    let moment = Moment {
        exit: session.exit,
        activity: session.shown_activity(),
        attention: session.attention,
        failed: session.failed().is_some(),
        background: session.background,
        limited,
        offline: session.is_offline(),
        worked: session.since.elapsed().unwrap_or_default(),
        countdown,
        finished: session.notice.as_ref().map(|(_, time)| *time),
    };
    let retry = session.retrying();
    let words = retry.map_or_else(|| status_words(&moment), String::from);
    let status_time = status_time(&moment);
    let info = session.agent_info.as_ref();
    let program = session.running_agent.clone().or_else(|| session.agent.map(|kind| kind.command().to_string()));
    let profile = session.agent_label().map(String::from).or(program);
    let model = info.and_then(|info| info.model.clone()).or_else(|| session.model.clone());
    let project = crate::uplink::computers::project_name(state, tab, session);
    let place = mark::of_session(state, session, cx);
    let own = session.own_branch().map(String::from);
    let details = second_line(profile.as_deref(), model.as_deref(), None, own.as_deref());
    let second = second_line(profile.as_deref(), model.as_deref(), Some(&words), own.as_deref());
    let summary = second_line(profile.as_deref(), model.as_deref(), Some(&words), None);
    let started = info.and_then(|info| info.started).unwrap_or(session.started);
    let context = info.and_then(|info| {
        let used = nucli_core::chips::tokens(info.tokens?);
        Some(info.window.map_or(used.clone(), |window| format!("{used}/{}", nucli_core::chips::tokens(window))))
    });
    let usage = info.filter(|info| !info.limits.is_empty()).map(|info| {
        let limits: Vec<_> =
            info.limits.iter().map(|limit| format!("{} {}%", limit.label(), limit.current())).collect();
        limits.join(" ")
    });
    let tooltip: Vec<String> = [
        ("tab", Some(crate::uplink::plain_id(tab).to_string())),
        ("idea", idea.map(String::from)),
        ("profile", profile),
        ("model", model),
        ("project", project),
        ("computer", place.as_ref().map(Elsewhere::words)),
        ("branch", own),
        ("status", Some(words)),
        ("started", Some(crate::limit::until(started))),
        ("context", context),
        ("usage", usage),
        ("Cache", info.and_then(|info| info.cache_mode.clone())),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|value| format!("{label}: {value}")))
    .collect();
    Some(Described {
        glyph,
        color: color.map_or(theme.muted, |color| color.color(theme.dark)),
        title: session.display_title(),
        status: match retry {
            Some(_) => (spinner::MARK.into(), theme.red),
            None => status_glyph(
                status(moment.exit, moment.activity, moment.attention, limited.is_some(), moment.failed),
                &theme,
            ),
        },
        second,
        summary,
        details,
        status_time,
        place,
        tooltip: tooltip.join("\n"),
    })
}

struct Moment {
    exit: Option<Option<u32>>,
    activity: Activity,
    attention: bool,
    failed: bool,
    background: bool,
    limited: Option<SystemTime>,
    offline: bool,
    worked: Duration,
    countdown: Option<Duration>,
    finished: Option<SystemTime>,
}

fn status_words(moment: &Moment) -> String {
    match (moment.exit, moment.activity) {
        (Some(Some(code)), _) if code != 0 => format!("exited with code {code}"),
        (Some(_), _) => "exited".into(),
        (_, Activity::Waiting) => {
            moment.countdown.map_or_else(|| "waiting".into(), |left| format!("waiting {}", decision_time(left)))
        }
        (_, Activity::Working) => format!("working {}", nucli_core::chips::duration(moment.worked.as_secs())),
        _ if moment.failed => "failed".into(),
        _ if let Some(at) = moment.limited => crate::limit::status(at),
        _ if moment.offline => "offline".into(),
        _ if moment.background => "background tasks running".into(),
        _ if moment.attention => {
            moment.finished.map_or_else(|| "done".into(), |time| format!("done {}", crate::history::relative_age(time)))
        }
        _ => "idle".into(),
    }
}

fn decision_time(left: Duration) -> String {
    format!("{}:{:02}", left.as_secs() / 60, left.as_secs() % 60)
}

fn status_time(moment: &Moment) -> Option<String> {
    match status(moment.exit, moment.activity, moment.attention, moment.limited.is_some(), moment.failed) {
        Status::Waiting => moment.countdown.map(decision_time),
        Status::Limited => moment.limited.map(crate::limit::until),
        _ => None,
    }
}

fn short_model(model: &str) -> &str {
    let model = model.strip_prefix("claude-").unwrap_or(model);
    match model.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => model,
    }
}

fn second_line(profile: Option<&str>, model: Option<&str>, status: Option<&str>, branch: Option<&str>) -> String {
    [profile, model.map(short_model), status, branch].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

pub fn agent_rows(
    view: &WorkspaceView,
    state: &Workspace,
    agent: Agent,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let size = crate::settings::here(cx).ui_font_size();
    let Some(shown) = described(view, state, agent.tab, agent.idea, cx) else { return Vec::new() };
    let (done, total) = agent.progress;
    let tab = crate::store::store(cx).read(cx).session(agent.tab).is_some().then(|| agent.tab.to_string());
    let group = SharedString::from(format!("idea-agent-{}", agent.key));
    let actions = tab
        .clone()
        .map(|tab| crate::nucleus_view::agent_actions(view, &tab, agent.idea, group.clone(), cx).into_any_element());
    let (status, color) = shown.status;
    let value = div()
        .flex()
        .items_center()
        .gap(px(note_ui::GAP))
        .when(total > 0, |this| this.child(note_ui::count(done, total, &theme)))
        .child(div().text_color(color).child(spinner::text(status)));
    let trail = note_ui::trail_with(group.clone(), Some(value.into_any_element()), actions.into_iter().collect());
    let place = shown.place.map(|place| place.label(None, &theme));
    let block =
        note_ui::agent(shown.glyph, shown.color, shown.title, trail, place, shown.second, size, &theme).flex_1();
    let row = note_ui::row(group, &theme)
        .pl(note_ui::indent(agent.depth))
        .tooltip(ui::tooltip(shown.tooltip))
        .child(block)
        .when_some(tab, |this, tab| {
            let id = tab.clone();
            this.nucleus_menu(move |view, cx| crate::nucleus_actions::session_menu(view, &id, true, cx))
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    crate::nucleus::watch(view, Some(tab.clone()), window, cx);
                }))
        });
    vec![row.into_any_element()]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Working,
    Exited,
    Failed,
    Waiting,
    Limited,
    Done,
    Idle,
}

fn status(exit: Option<Option<u32>>, activity: Activity, attention: bool, limited: bool, failed: bool) -> Status {
    match (exit, activity) {
        (Some(_), _) => Status::Exited,
        (_, Activity::Waiting) => Status::Waiting,
        (_, Activity::Working) => Status::Working,
        _ if failed => Status::Failed,
        _ if limited => Status::Limited,
        _ if attention => Status::Done,
        _ => Status::Idle,
    }
}

fn status_glyph(status: Status, theme: &crate::theme::Theme) -> (SharedString, Hsla) {
    match status {
        Status::Working => (spinner::MARK.into(), theme.accent),
        Status::Exited => (icons::STOP.into(), theme.red),
        Status::Failed => (icons::CROSS.into(), theme.red),
        Status::Waiting => (icons::QUESTION.into(), theme.orange),
        Status::Limited => (icons::LIMITS.into(), theme.orange),
        Status::Done => (icons::CHECK.into(), theme.green),
        Status::Idle => (icons::DOT.into(), theme.muted),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CardState {
    Done,
    Idle,
    Working,
    Limited(SystemTime),
    NeedsYou,
    Failed,
}

fn card_state(members: &[(&Idea, Option<CardState>)]) -> CardState {
    let own = match members.first() {
        Some((root, _)) if !root.status.open() => CardState::Done,
        _ => CardState::Idle,
    };
    let family: Vec<&Idea> = members.iter().map(|(idea, _)| *idea).collect();
    let working = members.iter().any(|(_, agent)| *agent == Some(CardState::Working));
    let claimed = crate::ideas::claimed(&family, working);
    members
        .iter()
        .flat_map(|(idea, agent)| {
            let needs = !claimed.contains(idea.id.as_str())
                && (idea.status == crate::ideas::Status::Blocked
                    || !idea.pending().is_empty()
                    || (idea.status.open() && !idea.blockers().is_empty()));
            [needs.then_some(CardState::NeedsYou), *agent]
        })
        .flatten()
        .fold(own, Ord::max)
}

pub(crate) fn card_mark(
    view: &WorkspaceView,
    state: &Workspace,
    idea: &Idea,
    cx: &App,
) -> (CardState, SharedString, Hsla, String) {
    use crate::ideas::Status as Planned;
    let store = view.store(cx);
    let members: Vec<(&Idea, Option<CardState>)> = family(state, idea)
        .into_iter()
        .map(|member| {
            let session = member.tab.as_ref().and_then(|tab| store.session(tab)).map(|session| session.read(cx));
            let agent =
                session.filter(|session| session.exit.is_none() || session.failed().is_some()).and_then(|session| {
                    match session.shown_activity() {
                        Activity::Waiting => Some(CardState::NeedsYou),
                        Activity::Working => Some(CardState::Working),
                        Activity::Idle if session.failed().is_some() => Some(CardState::Failed),
                        Activity::Idle => session.limited_until().map(CardState::Limited),
                    }
                });
            (member, agent)
        })
        .collect();
    let theme = ui::theme(cx);
    let card = card_state(&members);
    let session = |idea: &&Idea| store.session(idea.tab.as_ref()?).map(|session| session.read(cx));
    let retry = members.iter().filter_map(|(member, _)| session(member)).find_map(|session| session.retrying());
    let (glyph, color, words): (&str, Hsla, String) = match card {
        CardState::Failed => (icons::CROSS, theme.red, "failed".into()),
        CardState::NeedsYou => (icons::QUESTION, theme.orange, "needs you".into()),
        CardState::Limited(at) => (icons::LIMITS, theme.orange, crate::limit::status(at)),
        CardState::Working if let Some(retry) = retry => (spinner::MARK, theme.red, retry.into()),
        CardState::Working => (spinner::MARK, theme.accent, "working".into()),
        CardState::Done => ("✓", theme.green, "done".into()),
        CardState::Idle if idea.status == Planned::Review => (icons::EYE, theme.cyan, "ready for review".into()),
        CardState::Idle => {
            let words = match idea.status {
                Planned::Todo => "to do",
                _ => "idle",
            };
            ("○", theme.muted, words.into())
        }
    };
    (card, glyph.into(), color, words)
}

pub fn work_rows(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    rows: &mut Vec<AnyElement>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(card) = of_note(state, note) else { return };
    let theme = ui::theme(cx);
    let below = rows.len() > 1;
    rows.extend(
        text_rows(view, state, card, 0, cx)
            .enumerate()
            .map(|(index, row)| div().when(below && index == 0, |this| this.mt(px(6.0))).child(row).into_any_element()),
    );
    let items = crate::ideas::shown(&state.nucleus.ideas, &card.id);
    let mut marks = Vec::new();
    let review =
        card.status == crate::ideas::Status::Review || crate::board_view::awaiting_review(view, state, &card.id, cx);
    for status in crate::ideas::Status::GROUPS {
        let members: Vec<&Idea> = items.iter().copied().filter(|item| item.status.group() == status).collect();
        let open = status != crate::ideas::Status::Done;
        if members.is_empty()
            && (!open
                || review
                || crate::nucleus::watch_only(view, cx)
                || !matches!(status, crate::ideas::Status::Todo))
        {
            continue;
        }
        let title = status.title();
        let folded = note.groups.get(title).copied().unwrap_or(!open && card.id != crate::ideas::PLAN);
        let color = crate::note_text::status(title, &theme);
        let add = (!crate::nucleus::watch_only(view, cx) && open).then(|| add_action(note, &card.id, status, cx));
        let count = members.len();
        marks.push((rows.len(), title.to_string()));
        rows.push(crate::note_text::heading(note, title, count, add, folded, color, cx).into_any_element());
        if !folded {
            for member in members {
                marks.push((rows.len(), format!("{title} {}", member.id)));
                idea_rows(view, state, note, member, color, 0, rows, cx);
            }
        }
    }
    let scope = SharedString::from(format!("note-work-{}", note.name));
    crate::motion::blocks(scope, rows, marks, px(crate::note_ui::ROW_GAP), window, cx);
}

pub fn detail_rows(
    view: &WorkspaceView,
    state: &Workspace,
    id: &str,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let Some(idea) = state.nucleus.ideas.iter().find(|idea| idea.id == id) else { return Vec::new() };
    let note = Note { name: format!("board-{id}"), ..Default::default() };
    let mut rows = text_rows(view, state, idea, 0, cx).collect();
    for child in crate::ideas::children(&state.nucleus.ideas, &idea.id) {
        idea_rows(view, state, &note, child, None, 0, &mut rows, cx);
    }
    rows.into_iter()
        .map(|row| div().pl(px(note_ui::END)).py(px(note_ui::ROW_GAP)).child(row).into_any_element())
        .collect()
}

fn text_rows(
    view: &WorkspaceView,
    state: &Workspace,
    idea: &Idea,
    depth: usize,
    cx: &Context<WorkspaceView>,
) -> impl Iterator<Item = AnyElement> {
    let theme = ui::theme(cx);
    (!idea.text.is_empty() || !idea.summary.is_empty())
        .then(|| {
            let id = format!("idea-text-{}", idea.id);
            let reply = Reply::new(state, &idea.id, format!("idea text: {}", idea.text), cx);
            let button = reply.as_ref().map(|reply| reply.button(format!("reply-{id}"), cx));
            let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
            let row = note_ui::row(id, &theme)
                .pl(note_ui::text_start(depth))
                .text_color(theme.muted)
                .child(div().flex_1().min_w_0().child(content::idea(view, idea, cx)))
                .children(button)
                .when_some(reply, |row, reply| row.nucleus_menu(move |_, _| vec![reply.menu()]))
                .into_any_element();
            std::iter::once(row).chain(sent)
        })
        .into_iter()
        .flatten()
}

fn add_action(note: &Note, card: &str, status: crate::ideas::Status, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let title = status.title();
    let id = SharedString::from(format!("note-group-{}-{title}", note.name));
    let card = card.to_string();
    crate::nucleus_view::hover_action(
        format!("note-add-{}-{title}", note.name),
        id,
        icons::ADD,
        "Add an item to this group",
        &theme,
    )
    .on_click(cx.listener(move |view, _, window, cx| {
        cx.stop_propagation();
        crate::nucleus_actions::prompt_item(view, card.clone(), status, window, cx)
    }))
    .into_any_element()
}

pub(crate) fn idea_mark(
    view: &WorkspaceView,
    idea: &Idea,
    color: Option<Hsla>,
    id: SharedString,
    cx: &Context<WorkspaceView>,
) -> gpui::Stateful<gpui::Div> {
    use crate::ideas::{Pick, Status};
    let theme = ui::theme(cx);
    let (glyph, tint, choice) = match idea.status {
        Status::Dropped => ("×", theme.faint, (Pick::Reopen, "Reopen")),
        Status::Done => ("✓", theme.green, (Pick::Reopen, "Reopen")),
        _ if idea.checking() => (icons::CLOCK, theme.accent, (Pick::Withdraw, "Take the check back")),
        _ => ("○", color.unwrap_or(theme.muted), (Pick::Check, "Done? The Nucleus checks it")),
    };
    let owner = idea.id.clone();
    note_ui::mark(glyph.to_string(), tint).id(id).when(!crate::nucleus::watch_only(view, cx), |this| {
        let (pick, tip) = choice;
        this.cursor_pointer()
            .hover(|style| style.text_color(theme.accent))
            .tooltip(ui::tooltip(tip))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                crate::nucleus_actions::pick(view, &owner, pick, cx);
            }))
    })
}

fn badge(view: &WorkspaceView, state: &Workspace, idea: &Idea, cx: &Context<WorkspaceView>) -> Option<AnyElement> {
    let theme = ui::theme(cx);
    let (done, total) = crate::ideas::progress(&family(state, idea));
    if total > 0 {
        return Some(note_ui::count(done, total, &theme).into_any_element());
    }
    let session = idea.tab.as_ref().and_then(|tab| view.store(cx).session(tab))?.read(cx);
    let (glyph, color) = crate::sidebar::status_glyph(session, &theme)?;
    Some(div().flex_none().self_center().text_color(color).child(spinner::text(glyph)).into_any_element())
}

pub(crate) fn mention(idea: &Idea) -> String {
    format!("idea {}: {}", idea.id, idea.title())
}

#[allow(clippy::too_many_arguments)]
fn idea_rows(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    idea: &Idea,
    color: Option<Hsla>,
    depth: usize,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = ui::theme(cx);
    let id = SharedString::from(format!("idea-line-{}-{}", note.name, idea.id));
    let mark = idea_mark(view, idea, color, format!("idea-mark-{}-{}", note.name, idea.id).into(), cx);
    let open = idea.status.open();
    let checking = idea.checking().then(|| div().text_color(theme.faint).child("checking"));
    let badge = badge(view, state, idea, cx);
    let covers = checking.is_some() || badge.is_some();
    let value = div().flex().gap(px(note_ui::GAP)).children(checking).children(badge);
    let reply = Reply::new(state, &idea.id, format!("idea: {}", idea.title()), cx);
    let button = reply.as_ref().map(|reply| {
        let button = reply.button(format!("reply-{id}"), cx);
        button
            .when(covers, |button| button.invisible().group_hover(id.clone(), |style| style.visible()))
            .into_any_element()
    });
    let sent = reply.as_ref().and_then(|reply| reply.sent(state, cx));
    let mut actions: Vec<AnyElement> = button.into_iter().collect();
    if open && !crate::nucleus::watch_only(view, cx) {
        let owner = idea.id.clone();
        let close = crate::nucleus_view::hover_action(
            format!("idea-close-{}-{}", note.name, idea.id),
            id.clone(),
            icons::CLOSE,
            "Not needed: close it",
            &theme,
        )
        .on_click(cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            crate::nucleus_actions::pick(view, &owner, crate::ideas::Pick::Close, cx);
        }));
        actions.push(close.into_any_element());
    }
    let title = div()
        .flex_1()
        .min_w_0()
        .line_clamp(2)
        .text_color(if open { theme.text } else { theme.faint })
        .when(idea.checking(), |this| this.text_color(theme.muted))
        .when(idea.status == crate::ideas::Status::Dropped, |this| this.line_through())
        .child(crate::chat::inline(idea.title(), &theme));
    let row = note_ui::row(id.clone(), &theme)
        .pl(note_ui::indent(depth))
        .child(mark)
        .child(title)
        .child(note_ui::trail_with(id.clone(), Some(value.into_any_element()), actions));
    let tab = idea.tab.clone().filter(|tab| view.store(cx).session(tab).is_some());
    let card = idea.note.clone().filter(|name| *name != note.name && !idea.hidden);
    let row = match (card, tab) {
        (None, None) => row,
        (card, tab) => row.cursor_pointer().on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
            cx.stop_propagation();
            match (&card, &tab) {
                (Some(name), Some(_)) if event.click_count() < 2 => crate::nucleus_view::flash(view, name.clone(), cx),
                (_, Some(tab)) => crate::nucleus::watch(view, Some(tab.clone()), window, cx),
                (Some(name), None) => crate::nucleus_view::flash(view, name.clone(), cx),
                _ => {}
            }
        })),
    };
    let owner = idea.id.clone();
    let row = row.nucleus_menu(move |view, cx| {
        let mut items = crate::nucleus_actions::idea_menu(view, &owner, cx);
        if let Some(reply) = &reply {
            items.insert(0, reply.menu());
        }
        items
    });
    rows.push(row.into_any_element());
    rows.extend(sent);
    if depth == 0 && of_note(state, note).is_some_and(|card| card.id == crate::ideas::PLAN) {
        rows.extend(text_rows(view, state, idea, depth, cx));
        return;
    }
    if let Some(reason) = idea.rejected() {
        rows.push(
            div()
                .pl(note_ui::text_start(depth))
                .pr(px(note_ui::END))
                .text_color(theme.orange)
                .child(content::inline(view, idea.tab.as_deref(), format!("rejected-{}", idea.id), reason, cx))
                .into_any_element(),
        );
    }
    if idea.note.is_none() || idea.hidden {
        rows.extend(text_rows(view, state, idea, depth, cx));
        let children: Vec<&Idea> = crate::ideas::children(&state.nucleus.ideas, &idea.id).collect();
        for child in children {
            idea_rows(view, state, note, child, None, depth + 1, rows, cx);
        }
    }
}

pub fn show(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let theme = ui::theme(cx);
    let mut actions = Vec::new();
    let mut items: Vec<_> = state
        .nucleus
        .ideas
        .iter()
        .filter_map(|idea| {
            let name = idea.note.clone().filter(|name| state.nucleus.notes.iter().any(|known| known.name == *name))?;
            let (done, total) = idea.progress();
            let family = family(state, idea);
            for item in open_items(&family, false) {
                let (label, glyph, color) = match item.event {
                    Event::Done { .. } => ("Complete step", icons::CHECK, theme.green),
                    _ => ("Clear blocker", icons::CLOSE, theme.orange),
                };
                let owner = item.idea.id.clone();
                let title = format!("{label} · {}", item.entry.event.summary());
                let detail = format!("{owner} · {}", item.id);
                actions.push(
                    palette::Item::new(title, move |view, _, cx| resolve(view, &owner, &item.event, cx))
                        .glyph(glyph, Some(color))
                        .detail(detail)
                        .keywords([item.idea.id.clone(), item.id.to_string()]),
                );
            }
            let detail = format!("{done}/{total}");
            let item = palette::Item::new(idea.id.clone(), move |view, window, cx| {
                crate::nucleus::show(view, window, cx);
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

struct Asked {
    idea: String,
    question: String,
    tab: String,
    text: String,
    options: Vec<String>,
    files: Vec<crate::kept::Attached>,
}

fn asked(state: &Workspace) -> Vec<Asked> {
    state
        .nucleus
        .ideas
        .iter()
        .flat_map(|idea| {
            idea.pending().into_iter().filter_map(|entry| match &entry.event {
                Event::Question { id, options, files, .. } => Some(Asked {
                    idea: idea.id.clone(),
                    question: id.clone(),
                    tab: idea.tab.clone().unwrap_or_default(),
                    text: entry.event.summary(),
                    options: options.clone(),
                    files: files.clone(),
                }),
                _ => None,
            })
        })
        .collect()
}

fn answer(view: &WorkspaceView, idea: &str, question: &str, text: String, cx: &mut Context<WorkspaceView>) -> bool {
    if crate::nucleus::watch_only(view, cx) {
        return false;
    }
    if view.state(cx).is_some_and(|state| state.host.is_some()) {
        resolve(view, idea, &Event::Answer { question: question.to_string(), text }, cx);
        return true;
    }
    match crate::ideas::answer(&view.workspace, idea, question, text, cx) {
        Ok(crate::ideas::Recorded::New(_)) => true,
        Ok(crate::ideas::Recorded::Repeated) => false,
        Err(error) => {
            crate::actions::alert(&view.workspace, "Not answered", error, cx);
            false
        }
    }
}

pub(crate) fn answer_dialog(
    view: &mut WorkspaceView,
    idea: &str,
    question: &str,
    initial: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    answer_then(view, idea, question, initial, window, cx, |_, _| {});
}

pub(crate) fn answer_then(
    view: &mut WorkspaceView,
    idea: &str,
    question: &str,
    initial: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    then: impl Fn(&WorkspaceView, &mut Context<WorkspaceView>) + 'static,
) {
    let Some(asked) = view
        .state(cx)
        .and_then(|state| asked(state).into_iter().find(|asked| asked.idea == idea && asked.question == question))
    else {
        return;
    };
    let named = view.state(cx).and_then(|state| state.nucleus.ideas.iter().find(|item| item.id == idea));
    let title = format!("{} · {}", named.map_or(idea, |item| item.title()), asked.text);
    let options = if initial < asked.options.len() { asked.options.clone() } else { Vec::new() };
    let files = asked.files.clone();
    crate::answer::dialog(view, &title, (&options, &files), initial, window, cx, move |view, reply, cx| {
        if answer(view, &asked.idea, &asked.question, reply.text, cx) {
            then(view, cx);
        }
    });
}

pub fn answer_next(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::nucleus::watch_only(view, cx) {
        return;
    }
    let Some(state) = view.state(cx) else { return };
    let watched = state.nucleus.watching().cloned().or_else(|| view.shown_tab.clone());
    let mut open = asked(state);
    open.sort_by_key(|asked| Some(&asked.tab) != watched.as_ref());
    let choose = |asked: &Asked, view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
        let note = view.state(cx).and_then(|state| {
            let idea = state.nucleus.ideas.iter().find(|idea| idea.id == asked.idea)?;
            crate::ideas::card(&state.nucleus.ideas, idea).map(String::from)
        });
        if let Some(name) = note {
            crate::nucleus_view::flash(view, name, cx);
        }
        answer_dialog(view, &asked.idea, &asked.question, 0, window, cx);
    };
    match open.as_slice() {
        [] => {}
        [only] => choose(only, view, window, cx),
        _ => {
            let theme = ui::theme(cx);
            let items = open
                .into_iter()
                .map(|asked| {
                    let idea = asked.idea.clone();
                    palette::Item::new(asked.text.clone(), move |view, window, cx| choose(&asked, view, window, cx))
                        .glyph(icons::QUESTION, Some(theme.orange))
                        .detail(idea)
                })
                .collect();
            let palette = cx.new(|cx| Palette::new("answer a question", "pick the question", items, 0, cx));
            view.show_palette(palette, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn card_status_takes_the_most_urgent_signal() {
        use crate::ideas::Status as Planned;
        let idea = |status| Idea { status, ..Default::default() };
        let (todo, done, blocked) = (idea(Planned::Todo), idea(Planned::Done), idea(Planned::Blocked));
        let reset = SystemTime::UNIX_EPOCH;
        let working = Some(CardState::Working);
        let limited = Some(CardState::Limited(reset));
        assert_eq!(card_state(&[(&todo, None)]), CardState::Idle);
        assert_eq!(card_state(&[(&done, None), (&todo, None)]), CardState::Done);
        assert_eq!(card_state(&[(&done, None), (&todo, working)]), CardState::Working);
        assert_eq!(card_state(&[(&todo, working), (&todo, limited)]), CardState::Limited(reset));
        assert_eq!(card_state(&[(&todo, working), (&blocked, limited)]), CardState::NeedsYou);
        assert_eq!(card_state(&[(&todo, Some(CardState::NeedsYou)), (&todo, working)]), CardState::NeedsYou);
    }

    #[test]
    fn a_working_agent_covers_the_blockers_of_a_checked_idea() {
        let named = |id: &str, parent: Option<&str>| Idea {
            id: id.into(),
            parent: parent.map(String::from),
            status: crate::ideas::Status::Blocked,
            ..Default::default()
        };
        let root = Idea { id: "ship".into(), ..Default::default() };
        let mut step = named("docs", Some("ship"));
        step.check = Some(crate::persist::Check::Pending);
        let below = named("links", Some("docs"));
        let working = Some(CardState::Working);
        assert_eq!(card_state(&[(&root, working), (&step, None), (&below, None)]), CardState::Working);
        assert_eq!(card_state(&[(&root, None), (&step, None), (&below, None)]), CardState::NeedsYou);
        assert_eq!(card_state(&[(&root, None), (&step, Some(CardState::NeedsYou))]), CardState::NeedsYou);
        let other = named("site", Some("ship"));
        assert_eq!(card_state(&[(&root, working), (&step, None), (&other, None)]), CardState::NeedsYou);
    }

    #[test]
    fn mentions_an_idea_by_its_id_and_full_title() {
        let idea = super::Idea { id: "ship".into(), title: "Ship the release · App".into(), ..Default::default() };
        assert_eq!(super::mention(&idea), "idea ship: Ship the release · App");
        let untitled = super::Idea { title: String::new(), ..idea };
        assert_eq!(super::mention(&untitled), "idea ship: ship");
    }

    use super::*;

    #[test]
    fn question_and_item_menus_offer_only_available_actions() {
        use crate::nucleus_menu::labels;
        let answer: menu::Run = std::rc::Rc::new(|_, _, _| {});
        let reply = Reply::to("theme", "step preview");
        assert_eq!(
            labels(&question_menu(Some(answer), Some("tab".into()), "Which tone?", Some(&reply))),
            ["Answer…", "Look into the Agent", "Reply…", "-", "Copy Question"]
        );
        assert_eq!(labels(&question_menu(None, None, "Which tone?", None)), ["Copy Question"]);
        let done = Event::Done { step: "preview".into() };
        assert_eq!(
            labels(&idea_item_menu("theme", &done, "Color preview", Some("note theme".into()), Some(&reply), true)),
            ["Reply…", "Complete Step", "Mention in Chat", "-", "Copy Text"]
        );
        let cleared = Event::Unblocked { blocker: "colors".into() };
        assert_eq!(
            labels(&idea_item_menu("theme", &cleared, "No colors", None, Some(&reply), true)),
            ["Reply…", "Clear Blocker", "-", "Copy Text"]
        );
    }
    use crate::ideas::{Recorded, assign, record};

    #[test]
    fn resolves_open_items_on_the_owning_idea() {
        let mut ideas = vec![
            Idea { id: "feature".into(), tab: Some("lead".into()), ..Default::default() },
            Idea {
                id: "docs".into(),
                tab: Some("helper".into()),
                parent: Some("feature".into()),
                ..Default::default()
            },
        ];
        let lead = Actor::Tab("lead".into());
        let helper = Actor::Tab("helper".into());
        let step = Event::Step { summary: String::new(), id: "build".into(), text: "Build".into() };
        let blocker = Event::Blocker { summary: String::new(), id: "key".into(), text: "No key".into() };
        record(&mut ideas, "feature", lead.clone(), step.clone()).unwrap();
        record(&mut ideas, "feature", lead, blocker.clone()).unwrap();
        record(&mut ideas, "docs", helper.clone(), step).unwrap();
        record(&mut ideas, "docs", helper, blocker).unwrap();

        let family = [&ideas[0], &ideas[1]];
        let all = open_items(&family, true);
        assert_eq!(all.len(), 4);
        assert_eq!(all[2].idea.id, "docs");
        assert_eq!(all[2].event, Event::Done { step: "build".into() });
        let items = open_items(&family, false);
        assert_eq!(items.len(), 3);
        let actions = items.into_iter().map(|item| (item.idea.id.clone(), item.event)).collect::<Vec<_>>();
        for (idea, event) in [actions[0].clone(), actions[2].clone()] {
            let result = record(&mut ideas, &idea, Actor::User, event.clone()).unwrap();
            let Recorded::New(entry) = result else { panic!() };
            assert_eq!(entry.by, Actor::User);
            assert!(matches!(record(&mut ideas, &idea, Actor::User, event), Ok(Recorded::Repeated)));
        }
        assert_eq!(ideas[0].progress(), (1, 1));
        assert_eq!(ideas[1].progress(), (0, 1));
        assert!(ideas[1].blockers().is_empty());
        let family = [&ideas[0], &ideas[1]];
        let remaining = open_items(&family, false);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].idea.id, "feature");
        assert_eq!(remaining[0].id, "key");
        let activity: Vec<_> = timeline(&family)
            .into_iter()
            .filter(|(_, entry)| entry.by == Actor::User)
            .map(|(idea, entry)| describe(&family, idea, entry).1)
            .collect();
        assert_eq!(activity, ["You completed Build", "You cleared the blocker No key"]);
    }

    #[test]
    fn orders_the_activity_of_an_idea_and_its_children() {
        let mut ideas = Vec::new();
        let idea = |id: &str, tab: &str, parent: Option<&str>| Idea {
            id: id.into(),
            tab: Some(tab.into()),
            parent: parent.map(String::from),
            ..Default::default()
        };
        assert!(assign(&mut ideas, idea("feature", "lead", None), Actor::Nucleus).is_ok());
        let lead = Actor::Tab("lead".into());
        let step = Event::Step { summary: String::new(), id: "api".into(), text: "Build the API".into() };
        assert!(record(&mut ideas, "feature", lead.clone(), step).is_ok());
        assert!(assign(&mut ideas, idea("docs", "helper", Some("feature")), lead.clone()).is_ok());
        let ask = Event::Question {
            files: Vec::new(),
            summary: String::new(),
            about: None,
            id: "tone".into(),
            text: "Formal?".into(),
            options: Vec::new(),
        };
        assert!(record(&mut ideas, "docs", Actor::Tab("helper".into()), ask).is_ok());
        let answer = Event::Answer { question: "tone".into(), text: "Yes".into() };
        assert!(matches!(record(&mut ideas, "docs", Actor::User, answer), Ok(Recorded::New(_))));
        assert!(record(&mut ideas, "feature", lead.clone(), Event::Done { step: "api".into() }).is_ok());
        assert!(crate::ideas::log(&mut ideas, Actor::Nucleus, lead.clone(), "Ship it today."));
        assert!(crate::ideas::log(&mut ideas, lead.clone(), Actor::Tab("helper".into()), "Formal it is."));
        assert!(crate::ideas::log(&mut ideas, Actor::Nucli, lead.clone(), "Waiting for input."));
        assert!(crate::ideas::log(&mut ideas, Actor::Nucleus, lead.clone(), "[nucli] tab lead is waiting"));
        assert!(
            record(&mut ideas, "feature", lead, Event::Result { summary: String::new(), text: "Ready".into() }).is_ok()
        );
        let family: Vec<&Idea> = vec![&ideas[0], &ideas[1]];
        let entries = activity(&family);
        let lines = |all| {
            visible_activity(&entries, all)
                .iter()
                .map(|(member, entry)| describe(&family, member, entry).1)
                .collect::<Vec<_>>()
        };
        let expected = [
            "Agent feature handed the work to docs",
            "Agent docs asked: Formal?",
            "You answered: Yes",
            "Agent feature completed Build the API",
            "The Nucleus sent agent feature a message: Ship it today.",
            "Agent feature sent agent docs a message: Formal it is.",
            "Agent feature recorded a result: Ready",
        ];
        assert_eq!(lines(false), expected[1..]);
        assert_eq!(lines(true), expected);

        let numbered = |title: &str| Idea { title: title.into(), ..idea("609a9ba7", "609a9ba7-11", None) };
        let ask = &ideas[1].log[0];
        let entry = Entry { by: Actor::Tab("609a9ba7-11".into()), ..ask.clone() };
        for (title, shown) in [("", "The agent asked: Formal?"), ("Rake", "Agent Rake asked: Formal?")] {
            let idea = numbered(title);
            assert_eq!(describe(&[&idea], &idea, &entry).1, shown);
        }
    }

    #[test]
    fn one_status_per_agent() {
        assert_eq!(status(Some(Some(1)), Activity::Working, true, false, true), Status::Exited);
        assert_eq!(status(Some(None), Activity::Idle, false, false, true), Status::Exited);
        assert_eq!(status(None, Activity::Waiting, true, true, true), Status::Waiting);
        assert_eq!(status(None, Activity::Working, false, false, true), Status::Working);
        assert_eq!(status(None, Activity::Idle, true, true, false), Status::Limited);
        assert_eq!(status(None, Activity::Idle, true, false, false), Status::Done);
        assert_eq!(status(None, Activity::Idle, true, false, true), Status::Failed);
        assert_eq!(status(None, Activity::Idle, false, false, false), Status::Idle);
    }

    #[test]
    fn second_line_names_the_agent_its_status_and_branch() {
        assert_eq!(
            second_line(Some("claude-personal"), Some("claude-opus-20250805"), Some("working 4m"), Some("theme")),
            "claude-personal · opus · working 4m · theme"
        );
        assert_eq!(second_line(Some("codex"), None, Some("idle"), None), "codex · idle");
        assert_eq!(second_line(None, Some("gpt-5-codex"), Some("idle"), None), "gpt-5-codex · idle");
    }

    #[test]
    fn status_words_carry_their_time() {
        let mut moment = Moment {
            exit: None,
            activity: Activity::Working,
            attention: false,
            failed: false,
            background: false,
            limited: None,
            offline: false,
            worked: Duration::from_secs(250),
            countdown: None,
            finished: None,
        };
        assert_eq!(status_words(&moment), "working 4m");
        moment.activity = Activity::Waiting;
        assert_eq!(status_words(&moment), "waiting");
        moment.countdown = Some(Duration::from_secs(119));
        assert_eq!(status_words(&moment), "waiting 1:59");
        moment.activity = Activity::Idle;
        assert_eq!(status_words(&moment), "idle");
        moment.failed = true;
        moment.attention = true;
        assert_eq!(status_words(&moment), "failed");
        moment.failed = false;
        moment.attention = false;
        let reset = SystemTime::now();
        moment.limited = Some(reset);
        assert_eq!(status_words(&moment), format!("limited until {}", crate::limit::until(reset)));
        moment.exit = Some(Some(2));
        assert_eq!(status_words(&moment), "exited with code 2");
    }

    #[test]
    fn summary_names_next_step_and_time_left() {
        let entry = |time, event| Entry { at: time, time, by: Actor::User, event };
        let step = |id: &str, text: &str| Event::Step { summary: String::new(), id: id.into(), text: text.into() };
        let mut idea = Idea { id: "theme".into(), tab: Some("lead".into()), ..Default::default() };
        idea.log = vec![
            entry(1000, step("a", "Parse")),
            entry(1000, step("b", "Round per currency")),
            entry(1000, step("c", "Ship")),
            entry(1000, step("d", "Docs")),
        ];
        assert_eq!(summary(&[&idea]).as_deref(), Some("0 of 4 steps · next: Parse"));
        idea.log.push(entry(1600, Event::Done { step: "a".into() }));
        assert_eq!(summary(&[&idea]).as_deref(), Some("1 of 4 steps · next: Round per currency · ~30 min left"));
        idea.log.push(entry(4600, Event::Done { step: "b".into() }));
        assert_eq!(summary(&[&idea]).as_deref(), Some("2 of 4 steps · next: Ship · ~1 h left"));
    }
    #[test]
    fn board_status_text_shows_only_waiting_and_limit_times() {
        let reset = SystemTime::UNIX_EPOCH + Duration::from_secs(3600);
        let mut moment = Moment {
            exit: None,
            activity: Activity::Waiting,
            attention: false,
            failed: false,
            background: false,
            limited: Some(reset),
            offline: false,
            worked: Duration::ZERO,
            countdown: Some(Duration::from_secs(82)),
            finished: None,
        };
        assert_eq!(status_time(&moment).as_deref(), Some("1:22"));
        moment.activity = Activity::Working;
        assert_eq!(status_time(&moment), None);
        moment.activity = Activity::Idle;
        assert_eq!(status_time(&moment), Some(crate::limit::until(reset)));
        moment.limited = None;
        assert_eq!(status_time(&moment), None);
        moment.attention = true;
        assert_eq!(status_time(&moment), None);
        assert_eq!(
            second_line(Some("profile"), Some("model"), None, Some("task-branch")),
            "profile · model · task-branch",
        );
    }
}
