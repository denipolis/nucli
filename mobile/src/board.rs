use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use nucli_core::icons;
use nucli_core::ideas::{Entry, Event, Status};
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, NucleusAction, RemoteIdea, RemoteNote, RemoteNucleus, RemoteTab};
use nucli_core::uplink::wire::Key;

use crate::agents::{Group, glyph, group, status};
use crate::home::{Home, Screen};
use crate::link::State;
use crate::nucleus::{Card, nucleus_of};
use crate::{haptic, ui};

const PLAN: &str = "plan";

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Lane {
    #[default]
    Now,
    Todo,
    Done,
    Notes,
}

impl Lane {
    pub const ALL: [Lane; 4] = [Lane::Now, Lane::Todo, Lane::Done, Lane::Notes];

    pub fn title(self) -> &'static str {
        match self {
            Lane::Now => "Now",
            Lane::Todo => "To do",
            Lane::Done => "Done",
            Lane::Notes => "Notes",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stage {
    NeedsYou,
    Review,
    Working,
    Todo,
    Done,
}

impl Stage {
    fn lane(self) -> Lane {
        match self {
            Stage::NeedsYou | Stage::Review | Stage::Working => Lane::Now,
            Stage::Todo => Lane::Todo,
            Stage::Done => Lane::Done,
        }
    }

    fn look(self, live: bool, theme: &Theme) -> (&'static str, &'static str, Hsla) {
        match self {
            Stage::NeedsYou => (icons::QUESTION, "Needs you", theme.orange),
            Stage::Review => (icons::EYE, "Review", theme.cyan),
            Stage::Working if live => (spinner::MARK, "Working", theme.accent),
            Stage::Working => (icons::CLOCK, "Was working", theme.muted),
            Stage::Todo => ("", "To do", theme.muted),
            Stage::Done => (icons::CHECK, "Done", theme.green),
        }
    }
}

fn pending(idea: &RemoteIdea) -> impl Iterator<Item = &Entry> {
    idea.log.iter().filter(|entry| {
        matches!(entry.event, Event::Question { .. } | Event::Blocker { .. })
            && entry.event.declares().is_some_and(|id| {
                !idea.log.iter().any(|other| other.event.closes() == Some(id) && other.event.pairs_with(&entry.event))
            })
    })
}

pub fn questions(nucleus: &RemoteNucleus) -> usize {
    nucleus.ideas.iter().flatten().filter(|idea| idea.status.open()).map(|idea| pending(idea).count()).sum()
}

fn tasks(ideas: &[RemoteIdea]) -> impl Iterator<Item = &RemoteIdea> {
    ideas.iter().filter(|idea| idea.id != PLAN && idea.parent.as_deref().is_none_or(|parent| parent == PLAN))
}

fn family<'a>(ideas: &'a [RemoteIdea], root: &'a RemoteIdea) -> Vec<&'a RemoteIdea> {
    let mut family = vec![root];
    let mut at = 0;
    while at < family.len() {
        let parent = &family[at].id;
        family.extend(ideas.iter().filter(|idea| idea.parent.as_ref() == Some(parent)));
        at += 1;
    }
    family
}

fn workers<'a>(catalog: &'a Catalog, family: &[&RemoteIdea]) -> Vec<&'a RemoteTab> {
    let mut tabs: Vec<&RemoteTab> =
        family.iter().filter_map(|idea| idea.tab.as_deref()).filter_map(|id| catalog.tab(id)).collect();
    tabs.dedup_by(|a, b| a.id == b.id);
    tabs
}

fn stage(family: &[&RemoteIdea], groups: &[Group]) -> Stage {
    let root = family[0];
    let open = || family.iter().filter(|idea| idea.status.open());
    if !root.status.open() {
        Stage::Done
    } else if root.status == Status::Todo && root.parked {
        Stage::Todo
    } else if root.status == Status::Blocked
        || open().any(|idea| pending(idea).next().is_some())
        || groups.iter().any(|group| matches!(group, Group::Waiting | Group::Failed))
    {
        Stage::NeedsYou
    } else if root.status == Status::Review {
        Stage::Review
    } else if root.status == Status::Working || groups.contains(&Group::Working) {
        Stage::Working
    } else {
        Stage::Todo
    }
}

struct Steps {
    done: usize,
    total: usize,
    next: Option<String>,
}

fn steps(family: &[&RemoteIdea]) -> Steps {
    let mut steps = Steps { done: 0, total: 0, next: None };
    let mut add = |done: bool, title: &str| {
        steps.total += 1;
        steps.done += usize::from(done);
        if !done && steps.next.is_none() {
            steps.next = Some(title.lines().next().unwrap_or_default().to_string());
        }
    };
    for (index, idea) in family.iter().enumerate() {
        if index > 0 {
            add(!idea.status.open(), &idea.title);
        }
        for entry in &idea.log {
            if let Event::Step { id, .. } = &entry.event {
                let closed = idea.log.iter().any(|other| matches!(&other.event, Event::Done { step } if step == id));
                add(closed || !idea.status.open(), &entry.event.summary());
            }
        }
    }
    steps
}

fn free(nucleus: &RemoteNucleus) -> impl Iterator<Item = &RemoteNote> {
    nucleus.notes.iter().filter(|note| {
        let owned = |ideas: &Vec<RemoteIdea>| ideas.iter().any(|idea| idea.note.as_ref() == Some(&note.name));
        !nucleus.ideas.as_ref().is_some_and(owned)
    })
}

impl Home {
    pub fn board_section(
        &self,
        key: Key,
        workspace: &str,
        catalog: &Catalog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(nucleus) = nucleus_of(catalog, workspace) else { return div().into_any_element() };
        let ideas = nucleus.ideas.as_deref().unwrap_or_default();
        let tasks: Vec<_> = tasks(ideas)
            .map(|idea| {
                let family = family(ideas, idea);
                let tabs = workers(catalog, &family);
                let groups: Vec<Group> = tabs.iter().map(|tab| group(tab)).collect();
                (stage(&family, &groups), family, tabs)
            })
            .collect();
        let count = |lane: Lane| match lane {
            Lane::Notes => free(nucleus).count(),
            Lane::Now => nucleus.reviews.len() + tasks.iter().filter(|(stage, ..)| stage.lane() == lane).count(),
            _ => tasks.iter().filter(|(stage, ..)| stage.lane() == lane).count(),
        };
        let mut bar = ui::segments(theme);
        for lane in Lane::ALL {
            bar = bar.child(ui::segment(lane.title(), lane.title(), count(lane), lane == self.lane, theme).on_click(
                cx.listener(move |home, _, _, cx| {
                    haptic::select();
                    home.lane = lane;
                    home.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
                    cx.notify();
                }),
            ));
        }
        let card = self.card(key, workspace, catalog, nucleus, cx);
        let mut list = div().flex().flex_col().pb(px(24.0));
        if count(self.lane) == 0 {
            let (glyph, title, detail) = match self.lane {
                Lane::Now => (icons::CHECK, "Nothing needs you", "Work that runs or waits for you shows here."),
                Lane::Todo => (icons::PLAN, "Nothing is queued", "Tell the Nucleus what to do next."),
                Lane::Done => (icons::PLAN, "Nothing is done yet", "Finished work collects here."),
                Lane::Notes => (icons::NOTE, "No notes", "The Nucleus can leave you notes here."),
            };
            list = list.child(ui::empty(glyph, title, detail, theme));
        }
        let new = match self.lane {
            Lane::Todo if nucleus.tab.is_some() => Some("New task"),
            Lane::Notes => Some("New note"),
            _ => None,
        };
        if let Some(label) = new.filter(|_| catalog.control) {
            let (workspace, note) = (workspace.to_string(), self.lane == Lane::Notes);
            let row = ui::row("board-new", theme).text_color(theme.accent).child(icons::ADD).child(label);
            list = list.child(row.on_click(cx.listener(move |home, _, window, cx| match note {
                true => home.new_note(key, &workspace, window, cx),
                false => home.new_task(key, &workspace, window, cx),
            })));
        }
        if self.lane == Lane::Notes {
            for note in free(nucleus) {
                list = list.child(div().px(px(12.0)).pt(px(12.0)).child(self.note_card(&card, note, theme, cx)));
            }
        }
        if self.lane == Lane::Now {
            for review in &nucleus.reviews {
                let review = self.review_card(key, workspace, catalog, review, catalog.control, theme, cx);
                list = list.child(div().px(px(12.0)).pt(px(12.0)).child(review));
            }
        }
        let live = self.link.read(cx).state(&key) != State::Offline;
        for stage in [Stage::NeedsYou, Stage::Review, Stage::Working, Stage::Todo, Stage::Done] {
            let found: Vec<_> = tasks.iter().filter(|(own, ..)| *own == stage && stage.lane() == self.lane).collect();
            if found.is_empty() {
                continue;
            }
            if self.lane == Lane::Now {
                let (glyph, title, color) = stage.look(live, theme);
                list = list.child(ui::group(glyph, title, Some(found.len()), color, theme).border_b_0());
            } else {
                list = list.child(div().h(px(12.0)));
            }
            for (_, family, tabs) in found {
                list = list.child(self.task_card(key, workspace, stage, family, tabs, theme, cx));
            }
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(ui::scroll("board", &self.scroll).child(list))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn task_card(
        &self,
        key: Key,
        workspace: &str,
        stage: Stage,
        family: &[&RemoteIdea],
        tabs: &[&RemoteTab],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let root = family[0];
        let steps = steps(family);
        let ask = family.iter().find_map(|idea| pending(idea).next().map(|entry| entry.event.summary()));
        let ask = ask.filter(|_| stage != Stage::Done);
        let color = root.color.map(|color| color.color(theme.dark));
        let border = if stage == Stage::NeedsYou { theme.orange } else { theme.border };
        let title = if root.title.is_empty() { root.id.clone() } else { root.title.clone() };
        let progress = (steps.total > 0).then(|| {
            let next = steps.next.as_ref().map(|next| format!(" · next: {next}")).unwrap_or_default();
            format!("{} of {} steps{next}", steps.done, steps.total)
        });
        let live = self.link.read(cx).state(&key) != State::Offline;
        let (glyph, _, tint) = stage.look(live, theme);
        let screen = Screen::Idea { key, workspace: workspace.to_string(), idea: root.id.clone() };
        div().px(px(12.0)).pb(px(10.0)).child(
            ui::focusable(SharedString::from(format!("task:{}", root.id)), theme)
                .flex()
                .flex_col()
                .border_1()
                .border_color(border)
                .bg(theme.surface)
                .active(|style| style.bg(theme.hover))
                .on_click(cx.listener(move |home, _, window, cx| home.go(screen.clone(), window, cx)))
                .child(
                    div()
                        .flex()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .py(px(10.0))
                        .when(!glyph.is_empty(), |this| this.child(ui::mark(spinner::text(glyph), tint)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .line_clamp(3)
                                        .when(stage == Stage::Done, |this| this.text_color(theme.muted))
                                        .when_some(color, |this, color| this.text_color(color))
                                        .child(title),
                                )
                                .children(progress.filter(|_| stage != Stage::Done).map(|progress| {
                                    div().truncate().text_size(ui::small()).text_color(theme.muted).child(progress)
                                }))
                                .children(
                                    ask.map(|ask| div().pt(px(4.0)).line_clamp(3).text_color(theme.orange).child(ask)),
                                ),
                        )
                        .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT)),
                )
                .when(steps.total > 0 && stage != Stage::Done, |this| {
                    this.child(
                        div()
                            .h(px(2.0))
                            .bg(theme.border)
                            .child(div().h_full().w(relative(steps.done as f32 / steps.total as f32)).bg(theme.accent)),
                    )
                })
                .when(stage != Stage::Done, |this| {
                    this.children(tabs.iter().take(3).map(|tab| worker_line(tab, theme)))
                }),
        )
    }

    pub fn idea_screen(
        &self,
        key: Key,
        workspace: &str,
        id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let catalog = self.link.read(cx).catalog(&key).cloned().unwrap_or_default();
        let none = RemoteNucleus::default();
        let nucleus = nucleus_of(&catalog, workspace).unwrap_or(&none);
        let ideas = nucleus.ideas.as_deref().unwrap_or_default();
        let page = |header: Div, body: AnyElement| {
            div().flex_1().min_h_0().flex().flex_col().child(header).child(body).into_any_element()
        };
        let Some(root) = ideas.iter().find(|idea| idea.id == id) else {
            let empty = ui::empty(icons::PLAN, "This task is gone", "It was removed on the computer.", theme);
            return page(self.back_bar("Task", theme, cx), empty.into_any_element());
        };
        let family = family(ideas, root);
        let tabs = workers(&catalog, &family);
        let groups: Vec<Group> = tabs.iter().map(|tab| group(tab)).collect();
        let stage = stage(&family, &groups);
        let live = self.link.read(cx).state(&key) != State::Offline;
        let (glyph, word, color) = stage.look(live, theme);
        let card = self.card(key, workspace, &catalog, nucleus, cx);
        let header = self.back_bar("Task", theme, cx).child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .pr(px(12.0))
                .text_size(ui::small())
                .text_color(color)
                .when(!glyph.is_empty(), |this| this.child(spinner::text(glyph)))
                .child(word),
        );
        let title = if root.title.is_empty() { root.id.clone() } else { root.title.clone() };
        let (place, name) = (workspace.to_string(), title.clone());
        let mut list = div()
            .flex()
            .flex_col()
            .pb(px(24.0))
            .child(div().px(px(16.0)).pt(px(14.0)).pb(px(6.0)).font_weight(FontWeight::BOLD).child(title));
        if !root.text.is_empty() || !root.summary.is_empty() {
            list = list.child(
                div()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .text_color(theme.muted)
                    .child(self.idea_content(&card, root, None, theme, cx)),
            );
        }
        let asks: Vec<_> = family
            .iter()
            .filter(|idea| idea.status.open())
            .flat_map(|idea| pending(idea).map(move |entry| (*idea, entry)))
            .collect();
        if !asks.is_empty() {
            list =
                list.child(ui::group(icons::QUESTION, "Needs you", Some(asks.len()), theme.orange, theme).border_b_0());
            for (idea, entry) in asks {
                list = list.child(self.ask_card(&card, idea, entry, theme, cx));
            }
        }
        if !tabs.is_empty() {
            list = list.child(ui::group(icons::AGENT, "Agents", Some(tabs.len()), theme.muted, theme));
            for tab in &tabs {
                list = list.child(self.agent_row(key, &catalog, tab, theme, cx));
            }
        }
        let children = &family[1..];
        let count = steps(&family);
        if count.total > 0 {
            let title = format!("Steps {} of {}", count.done, count.total);
            list = list.child(ui::group(icons::PLAN, title, None, theme.muted, theme));
            for idea in children.iter().filter(|idea| idea.parent.as_deref() == Some(id)) {
                list = list.child(self.child_row(key, workspace, idea, theme, cx));
            }
            for entry in &root.log {
                if let Event::Step { id: step, .. } = &entry.event {
                    let done = root
                        .log
                        .iter()
                        .any(|other| matches!(&other.event, Event::Done { step: closed } if closed == step));
                    let done = done || !root.status.open();
                    let event = (!done && catalog.control).then(|| Event::Done { step: step.clone() });
                    list = list.child(self.log_row(&card, root, entry, step_mark(done, theme), event, theme, cx));
                }
            }
        }
        for (title, glyph, color, wanted) in
            [("Results", icons::CHECK, theme.green, true), ("Activity", icons::HISTORY, theme.muted, false)]
        {
            let found: Vec<_> = family
                .iter()
                .flat_map(|idea| idea.log.iter().map(move |entry| (*idea, entry)))
                .filter(|(_, entry)| match &entry.event {
                    Event::Result { .. } => wanted,
                    Event::Action { .. } => !wanted,
                    _ => false,
                })
                .collect();
            if found.is_empty() {
                continue;
            }
            list = list.child(ui::group(glyph, title, Some(found.len()), color, theme));
            for (idea, entry) in found.into_iter().rev().take(20) {
                list = list.child(self.log_row(&card, idea, entry, (icons::DOT, theme.faint), None, theme, cx));
            }
        }
        let finish = (catalog.control && root.status.open()).then(|| {
            let (workspace, idea) = (workspace.to_string(), root.id.clone());
            let button = match stage {
                Stage::Review => ui::primary("finish", icons::CHECK, "Approve", theme),
                _ => ui::secondary("finish", icons::CHECK, "Mark as done", theme),
            };
            let finish = button.flex_1().on_click(cx.listener(move |home, _, _, cx| {
                haptic::success();
                home.nucleus_act(key, &workspace, NucleusAction::Finish { idea: idea.clone() }, cx)
            }));
            let start = (stage == Stage::Todo && tabs.is_empty() && nucleus.tab.is_some()).then(|| {
                let (workspace, title) = (place, name);
                ui::primary("start", icons::AGENT, "Start agent", theme).flex_1().on_click(
                    cx.listener(move |home, _, window, cx| home.start_task(key, &workspace, &title, window, cx)),
                )
            });
            let bar = div().flex_none().flex().gap(px(8.0)).p(px(12.0)).border_t_1().border_color(theme.border);
            bar.child(finish).children(start)
        });
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(ui::scroll("idea", &self.scroll).child(list))
            .children(finish);
        page(header, body.into_any_element())
    }

    fn child_row(
        &self,
        key: Key,
        workspace: &str,
        idea: &RemoteIdea,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (glyph, color) = step_mark(!idea.status.open(), theme);
        let screen = Screen::Idea { key, workspace: workspace.to_string(), idea: idea.id.clone() };
        ui::row(SharedString::from(format!("child:{}", idea.id)), theme)
            .child(ui::mark(glyph, color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!idea.status.open(), |this| this.text_color(theme.muted))
                    .child(if idea.title.is_empty() { idea.id.clone() } else { idea.title.clone() }),
            )
            .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
            .on_click(cx.listener(move |home, _, window, cx| home.go(screen.clone(), window, cx)))
    }

    #[allow(clippy::too_many_arguments)]
    fn log_row(
        &self,
        card: &Card,
        idea: &RemoteIdea,
        entry: &Entry,
        (glyph, color): (&'static str, Hsla),
        event: Option<Event>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = self.idea_content(card, idea, Some(entry), theme, cx);
        let id = SharedString::from(format!("log:{}:{}", idea.id, entry.at));
        let row = ui::row(id, theme)
            .items_start()
            .py(px(14.0))
            .child(ui::mark(glyph, color))
            .child(div().flex_1().min_w_0().child(content));
        match event {
            Some(event) => row.on_click(self.sender(card, idea, event, cx)).into_any_element(),
            None => row.into_any_element(),
        }
    }

    fn sender(
        &self,
        card: &Card,
        idea: &RemoteIdea,
        event: Event,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static {
        let (key, workspace, idea) = (card.key, card.workspace.to_string(), idea.id.clone());
        cx.listener(move |home, _, _, cx| {
            haptic::success();
            home.nucleus_act(key, &workspace, NucleusAction::IdeaEvent { idea: idea.clone(), event: event.clone() }, cx)
        })
    }

    fn ask_card(&self, card: &Card, idea: &RemoteIdea, entry: &Entry, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .border_1()
            .border_color(theme.orange)
            .bg(theme.surface)
            .flex()
            .flex_col()
            .child(div().px(px(12.0)).py(px(10.0)).child(self.idea_content(card, idea, Some(entry), theme, cx)));
        let option = |id: String| {
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_h(px(46.0))
                .px(px(12.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(theme.border)
                .active(|style| style.bg(theme.hover))
        };
        let number = |text: String| div().flex_none().w(px(16.0)).text_color(theme.muted).child(text);
        let files = entry.event.files();
        let shown = |option: Option<usize>, cx: &mut Context<Self>| {
            let own = files.iter().enumerate().filter(|(_, file)| file.option == option);
            let own: Vec<_> = own
                .map(|(at, file)| {
                    let id = format!("file:{}:{}:{at}", idea.id, entry.at);
                    self.question_file(card.key, id, file, theme, cx)
                })
                .collect();
            let row = div().flex().flex_wrap().gap(px(8.0)).px(px(12.0)).pb(px(10.0));
            (!own.is_empty()).then(|| row.children(own))
        };
        body = body.children(shown(None, cx));
        if !card.control
            && let Event::Question { options, .. } = &entry.event
            && files.iter().any(|file| file.option.is_some())
        {
            for (at, text) in options.iter().enumerate() {
                let label = div().border_t_1().border_color(theme.border).px(px(12.0)).py(px(8.0)).child(text.clone());
                body = body.child(label).children(shown(Some(at), cx));
            }
        }
        if card.control {
            match &entry.event {
                Event::Question { id, options, .. } => {
                    for (at, text) in options.iter().enumerate() {
                        let event = Event::Answer { question: id.clone(), text: text.clone() };
                        body = body.child(
                            option(format!("option:{}:{}:{at}", idea.id, entry.at))
                                .child(number((at + 1).to_string()))
                                .child(div().flex_1().min_w_0().child(text.clone()))
                                .on_click(self.sender(card, idea, event, cx)),
                        );
                        body = body.children(shown(Some(at), cx));
                    }
                    let (key, workspace, idea_id, question) =
                        (card.key, card.workspace.to_string(), idea.id.clone(), id.clone());
                    let title = entry.event.summary();
                    body = body.child(
                        option(format!("other:{}:{}", idea.id, entry.at))
                            .text_color(theme.muted)
                            .child(number(icons::EDIT.into()))
                            .child("Answer in your own words")
                            .on_click(cx.listener(move |home, _, window, cx| {
                                let (workspace, idea, question) =
                                    (workspace.clone(), idea_id.clone(), question.clone());
                                let run = Rc::new(
                                    move |text: String,
                                          home: &mut Home,
                                          _: &mut gpui::Window,
                                          cx: &mut Context<Home>| {
                                        let event = Event::Answer { question: question.clone(), text };
                                        let action = NucleusAction::IdeaEvent { idea: idea.clone(), event };
                                        home.nucleus_act(key, &workspace, action, cx);
                                    },
                                );
                                home.ask(title.clone(), String::new(), run, window, cx);
                            })),
                    );
                }
                Event::Blocker { id, .. } => {
                    let event = Event::Unblocked { blocker: id.clone() };
                    body = body.child(
                        option(format!("unblock:{}:{}", idea.id, entry.at))
                            .text_color(theme.accent)
                            .child(number(icons::CHECK.into()))
                            .child("Solved")
                            .on_click(self.sender(card, idea, event, cx)),
                    );
                }
                _ => {}
            }
        }
        div().px(px(12.0)).pb(px(10.0)).child(body)
    }
}

fn step_mark(done: bool, theme: &Theme) -> (&'static str, Hsla) {
    if done { (icons::CHECK, theme.green) } else { ("○", theme.muted) }
}

fn worker_line(tab: &RemoteTab, theme: &Theme) -> Div {
    let (glyph, color) = glyph(tab);
    let (state, state_color) = status(tab, theme);
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(36.0))
        .px(px(12.0))
        .border_t_1()
        .border_color(theme.border)
        .text_size(ui::small())
        .text_color(theme.muted)
        .child(ui::mark(glyph, color.map_or(theme.muted, |color| color.color(theme.dark))))
        .child(div().flex_1().min_w_0().truncate().child(tab.title.clone()))
        .children(tab.changes.map(|stat| ui::diff(stat.added, stat.removed, theme)))
        .child(div().flex_none().text_color(state_color).child(spinner::text(state)))
}

#[cfg(test)]
mod tests {
    use nucli_core::ideas::Actor;

    use super::*;

    fn idea(id: &str, parent: Option<&str>, status: Status, log: Vec<Event>) -> RemoteIdea {
        let log = log.into_iter().enumerate();
        RemoteIdea {
            id: id.into(),
            title: id.into(),
            parent: parent.map(Into::into),
            status,
            log: log.map(|(at, event)| Entry { at: at as u64, time: 0, by: Actor::Nucleus, event }).collect(),
            ..Default::default()
        }
    }

    fn question(id: &str) -> Event {
        Event::Question {
            id: id.into(),
            text: "Where?".into(),
            summary: String::new(),
            options: vec![],
            about: None,
            files: vec![],
        }
    }

    #[test]
    fn sorts_tasks_by_what_they_need() {
        let step = |id: &str| Event::Step { id: id.into(), text: id.into(), summary: String::new() };
        let ideas = [
            idea(PLAN, None, Status::Todo, vec![]),
            idea(
                "queue",
                Some(PLAN),
                Status::Working,
                vec![step("pick"), Event::Done { step: "pick".into() }, step("move")],
            ),
            idea("tests", Some("queue"), Status::Todo, vec![question("where")]),
            idea(
                "map",
                None,
                Status::Working,
                vec![question("old"), Event::Answer { question: "old".into(), text: "x".into() }],
            ),
        ];
        assert_eq!(tasks(&ideas).map(|idea| idea.id.as_str()).collect::<Vec<_>>(), ["queue", "map"]);
        let queue = family(&ideas, &ideas[1]);
        assert_eq!(queue.len(), 2);
        assert_eq!(stage(&queue, &[]), Stage::NeedsYou);
        let map = family(&ideas, &ideas[3]);
        assert_eq!(stage(&map, &[]), Stage::Working);
        assert_eq!(stage(&map, &[Group::Failed]), Stage::NeedsYou);
        let found = steps(&queue);
        assert_eq!((found.done, found.total, found.next.as_deref()), (1, 3, Some("move")));
        let nucleus = RemoteNucleus { ideas: Some(ideas.to_vec()), ..Default::default() };
        assert_eq!(questions(&nucleus), 1);
    }
}
