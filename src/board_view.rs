mod detail;

use std::collections::HashSet;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::ideas::{Event, Idea};
use crate::menu::{self, Item};
use crate::nucleus_menu::{NucleusMenu, sections};
use crate::persist::Note;
use crate::session::Activity;
use crate::store::Workspace;
use crate::theme::{ItemColor, Theme};
use crate::window::WorkspaceView;
use crate::{icons, idea_view, note_text, note_ui, nucleus, nucleus_view, resize, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Todo,
    Working,
    NeedsYou,
    Review,
    Done,
}

impl Column {
    fn labels(self, theme: &Theme) -> (&'static str, gpui::Hsla, &'static str) {
        match self {
            Column::Todo => ("To Do", theme.muted, "Nothing queued"),
            Column::Working => ("Working", theme.blue, "No work in progress"),
            Column::NeedsYou => ("Needs you", theme.orange, "Nothing waiting"),
            Column::Review => ("Review", theme.cyan, "Nothing to review"),
            Column::Done => ("Done", theme.green, "Nothing completed"),
        }
    }
}

const COLUMNS: [Column; 5] = [Column::Todo, Column::Working, Column::NeedsYou, Column::Review, Column::Done];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    #[default]
    Idle,
    Working,
    Review,
    Blocked,
    Waiting,
}

impl Status {
    fn agent(activity: Activity, worktree: bool, review: bool) -> Self {
        match activity {
            Activity::Waiting => Self::Waiting,
            _ if review => Self::Review,
            Activity::Working => Self::Working,
            Activity::Idle if worktree => Self::Review,
            Activity::Idle => Self::Idle,
        }
    }
}

#[derive(Default)]
struct Work {
    checked: bool,
    blocked: bool,
    started: bool,
    progress: (usize, usize),
    status: Status,
}

impl Work {
    fn group(&mut self, group: Option<&str>) {
        if let Some(title) = group {
            self.blocked |= title.eq_ignore_ascii_case("Has Blockers");
            self.started |= title.eq_ignore_ascii_case("Working");
        }
    }

    fn column(&self) -> Column {
        let (done, total) = self.progress;
        if self.checked {
            Column::Done
        } else if self.blocked || matches!(self.status, Status::Waiting | Status::Blocked) {
            Column::NeedsYou
        } else if self.status == Status::Review {
            Column::Review
        } else if self.status == Status::Working {
            Column::Working
        } else if done > 0 && done == total {
            Column::Done
        } else if self.started || done > 0 {
            Column::Working
        } else {
            Column::Todo
        }
    }
}

struct Attention {
    owner: String,
    text: String,
}

impl Attention {
    fn for_idea(idea: &Idea) -> Option<(Status, Self)> {
        let (status, text) = match idea.pending().first().map(|entry| &entry.event) {
            Some(Event::Question { text, .. }) => (Status::Waiting, text.as_str()),
            _ => (Status::Blocked, *idea.blockers().first()?),
        };
        Some((status, Self { owner: idea.id.clone(), text: text.to_owned() }))
    }
}

struct Card {
    key: String,
    title: String,
    project: String,
    color: Option<ItemColor>,
    note: Option<String>,
    plan: Option<note_text::Listed>,
    idea: Option<String>,
    attention: Option<Attention>,
    tabs: Vec<String>,
    tab: Option<String>,
    progress: (usize, usize),
    column: Column,
}

fn label(note: &Note) -> &str {
    if note.title.is_empty() { &note.name } else { &note.title }
}

fn card(
    state: &Workspace,
    item: Option<note_text::Listed>,
    note: Option<&Note>,
    idea: Option<&Idea>,
    status: &impl Fn(&str) -> Status,
    agents: &mut HashSet<String>,
) -> Card {
    let notes = &state.nucleus.notes;
    let mut work = Work::default();
    let mut tabs = Vec::new();
    let mut title = note.map(label).or_else(|| idea.map(|idea| idea.id.as_str())).unwrap_or_default().to_owned();
    let mut project = String::new();
    if let Some(item) = &item {
        work.checked = !item.open;
        work.group(item.group.as_deref());
        let (text, link) = note_text::linked(&item.key);
        let text = note_text::plain(text);
        let (name, folder) = text.rsplit_once(" · ").unwrap_or((text, ""));
        project = folder.to_owned();
        if !name.is_empty() {
            title = name.to_owned();
        } else if title.is_empty() {
            title = link.unwrap_or_default().to_owned();
        }
    }
    if note.is_none()
        && let Some(id) = item.as_ref().and_then(|item| note_text::link_tab(state, &item.key))
    {
        tabs.push((id.clone(), status(&id), None));
    }
    if let Some(note) = note {
        if let Some(id) = note.tab.as_deref() {
            tabs.push((id.to_owned(), status(id), None));
        }
        let steps = note_text::items(note);
        work.progress = (steps.iter().filter(|step| !step.open).count(), steps.len());
        for (id, open) in note_text::tab_links(state, note) {
            let current = status(&id);
            tabs.push((id, if open || current == Status::Review { current } else { Status::Idle }, None));
        }
        for step in steps {
            if step.open {
                work.group(step.group.as_deref());
            }
        }
    }
    if let Some(idea) = idea {
        let family = idea_view::family(state, idea);
        work.progress = idea_view::family_progress(&family);
        for member in family {
            tabs.push((member.tab.clone(), status(&member.tab), Attention::for_idea(member)));
        }
    }
    let mut attention = None;
    let mut tab = None;
    let mut members = Vec::new();
    for (id, current, need) in tabs {
        let priority = need.as_ref().map_or(Status::Idle, |(status, _)| *status);
        let current = current.max(priority);
        if !members.contains(&id) {
            agents.insert(id.clone());
            members.push(id.clone());
        }
        let selected = attention.as_ref().map_or(Status::Idle, |(status, _)| *status);
        if tab.is_none() || (current, priority) > (work.status, selected) {
            work.status = current;
            tab = Some(id);
            attention = need;
        }
    }
    if project.is_empty()
        && let Some(source) = tab.as_deref().and_then(|id| state.project_of(id)).filter(|p| !p.is_scratch())
    {
        project = source.display_name();
    }
    let column = work.column();
    let progress = if work.progress.1 == 0 { (usize::from(work.checked), 1) } else { work.progress };
    let key = match (&item, idea) {
        (Some(item), _) => format!("plan:{}", item.key),
        (_, Some(idea)) => format!("idea:{}", idea.id),
        _ => format!("task:{}", note.unwrap().name),
    };
    let target = note.map(|note| note.name.clone());
    Card {
        key,
        title,
        project,
        color: note.and_then(|note| note_text::color(notes, note)),
        note: target.or_else(|| item.as_ref().map(|_| "plan".to_owned())),
        plan: item,
        idea: idea.map(|idea| idea.id.clone()),
        attention: attention.map(|(_, item)| item),
        tabs: members,
        tab,
        progress,
        column,
    }
}

fn cards(state: &Workspace, status: impl Fn(&str) -> Status) -> Vec<Card> {
    let notes = &state.nucleus.notes;
    let mut cards = Vec::new();
    let mut represented = HashSet::new();
    let mut agents = HashSet::new();
    if let Some(plan) = notes.iter().find(|note| note.name == "plan") {
        for item in note_text::items(plan) {
            let note = note_text::linked(&item.key).1.and_then(|link| note_text::target(notes, link));
            let idea = note.and_then(|note| idea_view::of_note(state, note));
            if let Some(idea) = idea {
                represented.insert(&idea.id);
            }
            cards.push(card(state, Some(item), note, idea, &status, &mut agents));
        }
    }
    for idea in &state.nucleus.ideas {
        if idea.parent.is_none() && !represented.contains(&idea.id) {
            let note = notes.iter().find(|note| Some(&note.name) == idea.note.as_ref());
            cards.push(card(state, None, note, Some(idea), &status, &mut agents));
        }
    }
    for note in notes {
        if note.tab.as_ref().is_some_and(|id| !agents.contains(id)) {
            cards.push(card(state, None, Some(note), None, &status, &mut agents));
        }
    }
    cards
}

fn agent_status(view: &WorkspaceView, state: &Workspace, id: &str, cx: &App) -> Status {
    let store = view.store(cx);
    let Some(session) = store.session(id) else { return Status::Idle };
    let session = session.read(cx);
    let project = state.project_of(id);
    let review = if state.host.is_some() {
        project.is_some_and(|project| crate::review::current_id(view, &project.path, cx).is_some())
    } else {
        store.reviews.iter().any(|review| {
            review.workspace == state.id
                && (review.requester.as_deref() == Some(id)
                    || ((review.requester.is_none() || review.requester == state.nucleus.tab)
                        && project.is_some_and(|project| project.path == review.project)))
        })
    };
    let activity = if session.exit.is_some() { Activity::Idle } else { session.activity };
    Status::agent(activity, session.worktree.is_some(), review)
}

const MIN_WIDTH: f32 = 168.0;

pub(crate) struct Widths([f32; COLUMNS.len()]);

impl Default for Widths {
    fn default() -> Self {
        Self([1.0 / COLUMNS.len() as f32; COLUMNS.len()])
    }
}

impl Widths {
    fn extra(&self, index: usize, viewport: f32) -> f32 {
        let count = COLUMNS.len() as f32;
        (viewport.max(216.0 * count) - MIN_WIDTH * count) * self.0[index]
    }

    pub fn pair(&self, index: usize, viewport: f32) -> (f32, f32) {
        (self.extra(index, viewport), self.extra(index + 1, viewport))
    }

    pub fn resize(&mut self, index: usize, (left, right): (f32, f32), delta: f32) {
        if left + right > 0.0 {
            let weight = self.0[index] + self.0[index + 1];
            let fraction = ((left + delta) / (left + right)).clamp(0.0, 1.0);
            self.0[index] = weight * fraction;
            self.0[index + 1] = weight - self.0[index];
        }
    }
}

pub struct Board {
    pub focus: FocusHandle,
    selected: Option<String>,
    detail: Option<detail::Detail>,
    expanded: bool,
    pub(crate) widths: Widths,
    across: ScrollHandle,
    down: [ScrollHandle; COLUMNS.len()],
}

impl Board {
    pub fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            selected: None,
            detail: None,
            expanded: true,
            widths: Default::default(),
            across: Default::default(),
            down: Default::default(),
        }
    }
}

fn open(view: &mut WorkspaceView, key: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    view.board.selected = Some(key.to_owned());
    view.board.detail = Some(detail::Detail::default());
    window.focus(&view.board.focus, cx);
    cx.notify();
}

fn toggle(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let board = &mut view.board;
    board.expanded = !board.expanded;
    board.selected = Some("done".into());
    board.across.scroll_to_item(Column::Done as usize);
    window.focus(&board.focus, cx);
    cx.notify();
}

type Grid = [Vec<Option<Card>>; COLUMNS.len()];

fn grid(cards: Vec<Card>, expanded: bool) -> (Grid, usize) {
    let mut grid: Grid = Default::default();
    grid[Column::Done as usize].push(None);
    let mut done = 0;
    for card in cards {
        if card.column == Column::Done {
            done += 1;
            if !expanded {
                continue;
            }
        }
        grid[card.column as usize].push(Some(card));
    }
    (grid, done)
}

fn card_index(col: usize, row: usize) -> usize {
    row.saturating_sub(usize::from(col == Column::Done as usize))
}

fn navigate(grid: &Grid, (col, row): (usize, usize), key: &str) -> (usize, usize) {
    let next = match key {
        "up" => return (col, row.saturating_sub(1)),
        "down" => return (col, (row + 1).min(grid[col].len() - 1)),
        "left" => (0..col).rev().find(|&index| !grid[index].is_empty()),
        "right" => (col + 1..grid.len()).find(|&index| !grid[index].is_empty()),
        _ => None,
    };
    next.map_or((col, row), |index| {
        let aligned = card_index(col, row) + usize::from(index == Column::Done as usize);
        (index, aligned.min(grid[index].len() - 1))
    })
}

fn agent_line(
    view: &WorkspaceView,
    state: &Workspace,
    card: &Card,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> gpui::Div {
    let row = div().flex().items_center().gap(px(note_ui::GAP)).pr(px(note_ui::END)).text_color(theme.muted);
    let Some(id) = &card.tab else { return row.text_color(theme.faint).child("Unassigned") };
    let Some(session) = view.store(cx).session(id) else { return row.text_color(theme.faint).child("Closed tab") };
    let session = session.read(cx);
    let (glyph, color) = crate::sidebar::tab_glyph(session);
    let (status, tint) = match (session.exit, session.activity) {
        (Some(_), _) => ("exited".to_string(), theme.faint),
        (_, Activity::Waiting) => ("waiting".into(), theme.orange),
        (_, Activity::Working) => ("working".into(), theme.blue),
        _ if let Some(at) = session.limited_until() => (crate::limit::status(at), theme.orange),
        _ => ("idle".into(), theme.muted),
    };
    let countdown = if session.exit.is_none() && session.activity == Activity::Waiting {
        state
            .nucleus
            .notes
            .iter()
            .find(|note| note.tab.as_ref() == Some(id))
            .and_then(|note| note.hosted.as_ref())
            .map_or_else(|| nucleus::decides_in(session), |hosted| hosted.decides)
    } else {
        None
    };
    let name = session.profile.clone().unwrap_or_else(|| session.display_title());
    row.child(note_ui::mark(glyph, color.map_or(theme.muted, |color| color.color(theme.dark))))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .child(div().truncate().text_color(tint).child(status))
        .when_some(countdown, |row, left| {
            let seconds = left.as_secs();
            row.child(note_ui::chip(icons::CLOCK, format!("{}:{:02}", seconds / 60, seconds % 60), theme.orange))
        })
}

fn tile(
    view: &WorkspaceView,
    state: &Workspace,
    card: &Card,
    selected: bool,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let tint = card.color.map_or(theme.accent, |color| color.color(theme.dark));
    let (done, total) = card.progress;
    let project = div().flex_1().min_w_0().truncate().text_color(theme.muted).child(card.project.clone());
    let agent = agent_line(view, state, card, theme, cx);
    let key = card.key.clone();
    let group = SharedString::from(format!("board-{key}"));
    let actions = card.tab.as_ref().filter(|tab| view.store(cx).session(tab).is_some()).map(|tab| {
        let owner = card.attention.as_ref().map(|item| item.owner.as_str());
        nucleus_view::agent_actions(view, tab, owner, group.clone(), cx).into_any_element()
    });
    let mark = card.plan.as_ref().and_then(|item| {
        let plan = state.nucleus.notes.iter().find(|note| note.name == "plan")?;
        let marker = if item.open { "○" } else { "✓" };
        Some(note_text::item_mark(view, plan, &item.key, marker, None, format!("check-{key}").into(), cx))
    });
    div()
        .id(group.clone())
        .group(group.clone())
        .flex_none()
        .flex()
        .flex_col()
        .border_1()
        .border_color(if selected { theme.accent } else { theme.border })
        .bg(if selected { theme.selection } else { theme.surface })
        .hover(|style| style.bg(theme.hover))
        .cursor_pointer()
        .tooltip(ui::tooltip(card.title.clone()))
        .child(
            div()
                .flex()
                .flex_col()
                .border_l_2()
                .border_color(tint)
                .gap(px(3.0))
                .px(px(note_ui::PAD))
                .py(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(note_ui::GAP))
                        .pr(px(note_ui::END))
                        .children(mark)
                        .child(
                            div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(card.title.clone()),
                        )
                        .child(note_ui::trail_with(group.clone(), None, actions.into_iter().collect())),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(note_ui::GAP))
                        .pr(px(note_ui::END))
                        .child(project)
                        .child(note_ui::meter(done, total, tint, theme)),
                )
                .child(agent)
                .when_some(card.attention.as_ref(), |body, item| {
                    body.child(div().truncate().text_color(theme.orange).child(item.text.clone()))
                }),
        )
        .nucleus_menu({
            let key = key.clone();
            move |view, cx| card_menu(view, &key, false, cx)
        })
        .on_click(cx.listener(move |view, _, window, cx| open(view, &key, window, cx)))
        .into_any_element()
}

#[derive(Debug, PartialEq)]
enum Answer {
    Agent(String),
    Idea(String, String),
}

fn answer_target(state: &Workspace, card: &Card, waiting: impl Fn(&str) -> bool) -> Option<Answer> {
    if let Some(tab) = card.tab.as_ref().filter(|tab| waiting(tab)) {
        return Some(Answer::Agent(tab.clone()));
    }
    let owner = &card.attention.as_ref()?.owner;
    let idea = state.nucleus.ideas.iter().find(|idea| &idea.id == owner)?;
    idea.pending().into_iter().find_map(|entry| match &entry.event {
        Event::Question { id, .. } => Some(Answer::Idea(owner.clone(), id.clone())),
        _ => None,
    })
}

fn card_menu(view: &WorkspaceView, key: &str, detail: bool, cx: &App) -> Vec<Item> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let cards = cards(state, |id| agent_status(view, state, id, cx));
    let Some((card, row)) = locate(&cards, Some(key)) else { return Vec::new() };
    let mut nav = Vec::new();
    if detail {
        let column = card.column;
        nav.push(menu::action("Back to Board", move |view, window, cx| detail::back(view, column, row, window, cx)));
    } else {
        let key = key.to_owned();
        nav.push(menu::action("Open Detail", move |view, window, cx| open(view, &key, window, cx)));
    }
    let chat = card.chat_note(state);
    nav.push(menu::action("Open in Chat", move |view, window, cx| {
        nucleus::go_to_chat(view, window, cx);
        nucleus_view::flash(view, chat.clone(), cx);
    }));
    let waiting =
        |tab: &str| view.store(cx).session(tab).is_some_and(|session| session.read(cx).activity == Activity::Waiting);
    let answer = answer_target(state, card, waiting).filter(|_| !nucleus::watch_only(view, cx)).map(|target| {
        menu::action("Answer…", move |view, window, cx| match &target {
            Answer::Agent(tab) => crate::answer::agent(view, tab, 0, window, cx),
            Answer::Idea(idea, question) => idea_view::answer_dialog(view, idea, question, 0, window, cx),
        })
    });
    let plan = state.nucleus.notes.iter().find(|note| note.name == "plan");
    let own = match (&card.plan, plan, &card.tab) {
        (Some(item), Some(plan), _) => {
            crate::nucleus_actions::item_menu(state, plan, item.group.as_deref(), Some(item.open), &item.key, cx)
        }
        (_, _, Some(tab)) => crate::nucleus_actions::session_menu(view, tab, true, cx),
        _ => Vec::new(),
    };
    sections([nav, answer.into_iter().collect(), own, vec![menu::copy("Copy Title", card.title.clone())]])
}

fn column_menu(column: Column, expanded: bool) -> Vec<Item> {
    let fold =
        (column == Column::Done).then(|| menu::action(if expanded { "Fold Done" } else { "Expand Done" }, toggle));
    let reset = menu::action("Reset Column Widths", |view, _, cx| {
        view.board.widths = Widths::default();
        cx.notify();
    });
    sections([fold.into_iter().collect(), vec![reset]])
}

fn key(card: &Option<Card>) -> &str {
    card.as_ref().map_or("done", |card| &card.key)
}

fn locate<'a>(cards: &'a [Card], selected: Option<&str>) -> Option<(&'a Card, usize)> {
    let key = selected?;
    let index = cards.iter().position(|card| card.key == key)?;
    let card = &cards[index];
    let row = cards[..index].iter().filter(|other| other.column == card.column).count();
    Some((card, row))
}

pub fn render(
    view: &mut WorkspaceView,
    state: &Workspace,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let cards = cards(state, |id| agent_status(view, state, id, cx));
    if let Some(detail) = &view.board.detail {
        if let Some((card, row)) = locate(&cards, view.board.selected.as_deref()) {
            return detail.render(view, state, card, row, window, cx);
        }
        view.board.detail = None;
    }
    let board = &view.board;
    let theme = ui::theme(cx);
    let (grid, count) = grid(cards, board.expanded);
    let selected = grid
        .iter()
        .enumerate()
        .find_map(|(col, cards)| {
            let row = cards.iter().position(|card| Some(key(card)) == board.selected.as_deref())?;
            Some((col, row))
        })
        .unwrap_or_else(|| (grid.iter().position(|cards| !cards.is_empty()).unwrap(), 0));
    let columns = COLUMNS.into_iter().map(|column| {
        let col = column as usize;
        let entries = &grid[col];
        let (title, color, empty) = column.labels(&theme);
        let folded = column == Column::Done && !board.expanded;
        let heading = if column == Column::Done {
            note_ui::section("board-done", title, Some(count.to_string()), Vec::new(), folded, Some(color), &theme)
                .cursor_pointer()
                .when(selected == (col, 0), |bar| bar.bg(theme.selection))
                .on_click(cx.listener(|view, _, window, cx| toggle(view, window, cx)))
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(note_ui::GAP))
                .pr(px(note_ui::END))
                .text_color(color)
                .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
                .child(note_ui::trail(entries.len().to_string()))
                .into_any_element()
        };
        let tiles = entries
            .iter()
            .enumerate()
            .filter_map(|(row, card)| Some(tile(view, state, card.as_ref()?, (col, row) == selected, &theme, cx)));
        div()
            .flex()
            .flex_col()
            .h_full()
            .relative()
            .flex_none()
            .w(px(MIN_WIDTH + board.widths.extra(col, window.viewport_size().width.into())))
            .when(col > 0, |column| column.border_l_1().border_color(theme.border))
            .child(
                div()
                    .flex_none()
                    .nucleus_menu(move |view, _| column_menu(column, view.board.expanded))
                    .bg(theme.surface)
                    .px(px(note_ui::PAD))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(heading),
            )
            .when(!folded, |column| {
                column.child(
                    div()
                        .id(("board-column", col))
                        .track_scroll(&board.down[col])
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p(px(note_ui::PAD))
                        .gap(px(8.0))
                        .when(entries.iter().all(Option::is_none), |list| {
                            list.child(div().text_color(theme.faint).child(empty))
                        })
                        .children(tiles),
                )
            })
            .when(col > 0, |column| {
                column.child(
                    div()
                        .absolute()
                        .left(px(-4.0))
                        .top_0()
                        .w(px(7.0))
                        .h_full()
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .hover(|style| style.bg(theme.accent.opacity(0.4)))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(resize::start(resize::Drag::Board(col - 1))),
                        ),
                )
            })
    });
    div()
        .id("nucleus-board")
        .track_focus(&board.focus)
        .track_scroll(&board.across)
        .overflow_x_scroll()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .children(columns)
        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
            let stroke = &event.keystroke;
            if stroke.modifiers != gpui::Modifiers::default() || view.menu.is_some() {
                return;
            }
            match stroke.key.as_str() {
                "enter" => match &grid[selected.0][selected.1] {
                    Some(card) => open(view, &card.key, window, cx),
                    None => toggle(view, window, cx),
                },
                direction @ ("up" | "down" | "left" | "right") => {
                    let (col, row) = navigate(&grid, selected, direction);
                    let board = &mut view.board;
                    board.selected = Some(key(&grid[col][row]).to_owned());
                    board.across.scroll_to_item(col);
                    board.down[col].scroll_to_item(card_index(col, row));
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{Actor, Event, record};

    fn note(name: &str, text: &str) -> Note {
        Note { name: name.into(), text: text.into(), ..Default::default() }
    }

    #[test]
    fn columns_share_space_and_resize_only_the_pair_including_done() {
        let mut widths = Widths::default();
        let pixels =
            |widths: &Widths, viewport| COLUMNS.map(|column| MIN_WIDTH + widths.extra(column as usize, viewport));
        assert_eq!(pixels(&widths, 800.0), [216.0; 5]);
        assert_eq!(pixels(&widths, 1400.0), [280.0; 5]);
        let start = widths.pair(3, 1400.0);
        widths.resize(3, start, -42.0);
        assert_eq!(pixels(&widths, 1400.0), [280.0, 280.0, 280.0, 238.0, 322.0]);
        widths.resize(3, start, 500.0);
        assert_eq!(pixels(&widths, 1400.0), [280.0, 280.0, 280.0, 392.0, MIN_WIDTH]);
        widths.resize(3, start, -500.0);
        assert_eq!(pixels(&widths, 800.0), [216.0, 216.0, 216.0, MIN_WIDTH, 264.0]);
    }

    #[test]
    fn arrows_skip_empty_columns_and_reach_the_done_header_and_cards() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![note("plan", "- [ ] One\n- [ ] Two\n## Has Blockers\n- [ ] Three\n- [x] Four")];
        let (folded, count) = grid(cards(&state, |_| Status::Idle), false);
        assert_eq!(count, 1);
        assert_eq!(navigate(&folded, (0, 0), "down"), (0, 1));
        assert_eq!(navigate(&folded, (0, 1), "right"), (2, 0));
        assert_eq!(navigate(&folded, (2, 0), "right"), (4, 0));
        assert_eq!(navigate(&folded, (4, 0), "down"), (4, 0));
        let (expanded, _) = grid(cards(&state, |_| Status::Idle), true);
        assert_eq!(navigate(&expanded, (2, 0), "right"), (4, 1));
        assert_eq!(navigate(&expanded, (4, 1), "up"), (4, 0));
        assert_eq!(navigate(&expanded, (4, 1), "left"), (2, 0));
    }

    #[test]
    fn plan_groups_and_checked_items_map_to_columns() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![note(
            "plan",
            "## To Do\n- [ ] Queue\n## working\n- [ ] Build · app\n## Has Blockers\n- [ ] Decide\n- [x] ~~Skip~~\n```\n- [ ] Example\n```",
        )];
        let cards = cards(&state, |_| Status::Idle);
        assert_eq!(
            cards.iter().map(|card| card.column).collect::<Vec<_>>(),
            [Column::Todo, Column::Working, Column::NeedsYou, Column::Done]
        );
        assert_eq!(cards[0].note.as_deref(), Some("plan"));
        assert_eq!(cards[1].title, "Build");
        assert_eq!(cards[1].project, "app");
        assert_eq!(cards[3].title, "Skip");
        assert_eq!(cards[3].progress, (1, 1));
    }

    #[test]
    fn subplan_rolls_up_steps_and_prioritizes_the_waiting_agent() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![
            note("plan", "- [ ] Search @search"),
            Note { color: Some(ItemColor::Teal), ..note("search", "- [x] Read\n- [ ] Build @abc\n- [ ] Test @tests") },
            Note { tab: Some("abcdef".into()), ..note("build", "") },
            Note { tab: Some("helper".into()), ..note("tests", "") },
        ];
        let visible = cards(&state, |id| if id == "helper" { Status::Waiting } else { Status::Review });
        assert_eq!(visible.len(), 1);
        let card = &visible[0];
        assert_eq!(card.column, Column::NeedsYou);
        assert_eq!(card.progress, (1, 3));
        assert_eq!(card.color, Some(ItemColor::Teal));
        assert_eq!(card.note.as_deref(), Some("search"));
        assert_eq!(card.tab.as_deref(), Some("helper"));
        assert_eq!(cards(&state, |_| Status::Review)[0].column, Column::Review);
        assert_eq!(cards(&state, |_| Status::Idle)[0].column, Column::Working);
        state.nucleus.notes[1].text = "- [x] Build @abc\n- [x] Test @tests".into();
        assert_eq!(cards(&state, |_| Status::Review)[0].column, Column::Review);
        assert_eq!(cards(&state, |_| Status::Idle)[0].column, Column::Done);
        state.nucleus.notes[0].text = "- [x] Search @search".into();
        assert_eq!(cards(&state, |_| Status::Waiting)[0].column, Column::Done);
    }

    #[test]
    fn detail_follows_the_selected_task_into_done_and_handles_removal() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![note("plan", "- [x] First\n- [ ] Other\n- [ ] Ship")];
        let before = cards(&state, |_| Status::Idle);
        let selected = Some(before[1].key.as_str());
        let (card, row) = locate(&before, selected).unwrap();
        assert_eq!((card.title.as_str(), card.column, row), ("Ship", Column::Todo, 1));
        state.nucleus.notes[0].text = "- [x] First\n- [ ] Other\n- [x] Ship".into();
        let after = cards(&state, |_| Status::Idle);
        let (card, row) = locate(&after, selected).unwrap();
        assert_eq!((card.column, row), (Column::Done, 1));
        assert!(!card.plan.as_ref().unwrap().open);
        state.nucleus.notes.clear();
        assert!(locate(&cards(&state, |_| Status::Idle), selected).is_none());
    }

    #[test]
    fn detail_keeps_distinct_agents_and_routes_chat_to_a_visible_note() {
        let mut state = Workspace::new("Test");
        state.scratch.tabs.push("direct".into());
        state.nucleus.notes = vec![
            note("plan", "- [ ] Ship @release\n- [ ] Check @dir"),
            note("release", "- [ ] Package @pack\n- [ ] Verify @pack\n- Review @docs"),
            Note { tab: Some("builder".into()), ..note("pack", "") },
            Note { tab: Some("writer".into()), ..note("docs", "") },
            Note { tab: Some("tester".into()), ..note("tests", "- [ ] Test") },
        ];
        let visible = cards(&state, |_| Status::Idle);
        assert_eq!(visible.len(), 3);
        assert_eq!(visible[0].tabs, ["builder", "writer"]);
        assert_eq!(visible[0].chat_note(&state), "release");
        assert_eq!(visible[1].tabs, ["direct"]);
        assert_eq!(visible[1].chat_note(&state), "plan");
        assert_eq!(visible[2].source(&state).unwrap().text, "- [ ] Test");
        assert_eq!(visible[2].chat_note(&state), "plan");
        state.nucleus.notes.push(note("verification", "- Tests @tests"));
        assert_eq!(visible[2].chat_note(&state), "verification");
    }

    #[test]
    fn reviews_and_landable_branches_follow_agent_activity() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![Note { tab: Some("agent".into()), ..note("task", "") }];
        for (activity, branch, review, expected) in [
            (Activity::Idle, false, false, Column::Todo),
            (Activity::Working, true, false, Column::Working),
            (Activity::Idle, true, false, Column::Review),
            (Activity::Working, false, true, Column::Review),
            (Activity::Waiting, true, true, Column::NeedsYou),
        ] {
            let cards = cards(&state, |_| Status::agent(activity, branch, review));
            assert_eq!(cards[0].column, expected);
            assert_eq!(cards[0].tab.as_deref(), Some("agent"));
        }
    }

    #[test]
    fn answers_go_to_a_waiting_agent_or_the_open_idea_question() {
        let mut state = Workspace::new("Test");
        state.nucleus.ideas =
            vec![Idea { id: "docs".into(), note: None, tab: "writer".into(), parent: None, log: vec![] }];
        let add = |state: &mut Workspace, event| {
            record(&mut state.nucleus.ideas, "docs", Actor::Tab("writer".into()), event).unwrap();
        };
        add(&mut state, Event::Blocker { id: "access".into(), text: "Access".into() });
        let card = |state: &Workspace| cards(state, |_| Status::Idle).remove(0);
        assert_eq!(answer_target(&state, &card(&state), |_| false), None);
        assert_eq!(answer_target(&state, &card(&state), |_| true), Some(Answer::Agent("writer".into())));
        add(&mut state, Event::Question { id: "tone".into(), text: "Tone?".into(), options: vec![] });
        assert_eq!(answer_target(&state, &card(&state), |_| false), Some(Answer::Idea("docs".into(), "tone".into())));
    }

    #[test]
    fn column_menus_fold_done_and_reset_widths() {
        use crate::nucleus_menu::labels;
        assert_eq!(labels(&column_menu(Column::Done, true)), ["Fold Done", "-", "Reset Column Widths"]);
        assert_eq!(labels(&column_menu(Column::Done, false)), ["Expand Done", "-", "Reset Column Widths"]);
        assert_eq!(labels(&column_menu(Column::Todo, true)), ["Reset Column Widths"]);
    }

    #[test]
    fn linked_and_unlinked_ideas_count_family_progress_and_open_decisions_once() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![note("plan", "- [ ] Ship @release"), note("release", "- [ ] Draft")];
        state.nucleus.ideas = vec![
            Idea { id: "ship".into(), note: Some("release".into()), tab: "lead".into(), parent: None, log: vec![] },
            Idea { id: "docs".into(), note: None, tab: "writer".into(), parent: Some("ship".into()), log: vec![] },
        ];
        let add = |state: &mut Workspace, event| {
            record(&mut state.nucleus.ideas, "docs", Actor::Tab("writer".into()), event).unwrap();
        };
        add(&mut state, Event::Step { id: "publish".into(), text: "Publish".into() });
        add(&mut state, Event::Done { step: "publish".into() });
        let visible = cards(&state, |_| Status::Idle);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].progress, (1, 1));
        assert_eq!(visible[0].column, Column::Done);
        add(&mut state, Event::Blocker { id: "access".into(), text: "Access".into() });
        let blocked = cards(&state, |_| Status::Idle);
        assert_eq!(blocked[0].attention.as_ref().unwrap().text, "Access");
        let waiting = cards(&state, |id| if id == "lead" { Status::Waiting } else { Status::Idle });
        assert_eq!(waiting[0].tab.as_deref(), Some("lead"));
        assert!(waiting[0].attention.is_none());
        assert_eq!(cards(&state, |_| Status::Review)[0].column, Column::NeedsYou);
        add(&mut state, Event::Unblocked { blocker: "access".into() });
        state.nucleus.notes.remove(0);
        add(&mut state, Event::Question { id: "confirm".into(), text: "Ready?".into(), options: vec![] });
        let visible = cards(&state, |_| Status::Idle);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].column, Column::NeedsYou);
        assert_eq!(visible[0].tab.as_deref(), Some("writer"));
        assert_eq!(visible[0].title, "release");
        let question = visible[0].attention.as_ref().unwrap();
        assert_eq!((question.owner.as_str(), question.text.as_str()), ("docs", "Ready?"));
        assert_eq!(visible[0].tabs, ["lead", "writer"]);
        let family = visible[0].family(&state);
        assert_eq!(family.len(), 2);
        assert_eq!(family[1].pending().len(), 1);
        assert_eq!(visible[0].chat_note(&state), "release");
    }
}
