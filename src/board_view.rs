mod composer;
mod detail;
mod drag;
mod filter;
mod headline;
mod idea_chat;
mod quick;
mod rows;

pub(crate) use composer::LeaveInput;
pub(crate) use filter::input_event as filter_event;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::idea_view::Reply;
use crate::ideas::{Event, Idea};
use crate::menu::{self, Item};
use crate::motion::{self, Appear};
use crate::nucleus_menu::{NucleusMenu, sections};
use crate::session::Activity;
use crate::store::Workspace;
use crate::theme::{ItemColor, Theme};
use crate::uplink::mark;
use crate::window::WorkspaceView;
use crate::{icons, idea_view, note_ui, nucleus, resize, spinner, ui};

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
    Missing,
    #[default]
    Idle,
    Working,
    Review,
    Failed,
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
    planned: crate::ideas::Status,
    parked: bool,
    status: Status,
}

impl Work {
    fn column(&self) -> Column {
        use crate::ideas::Status as Planned;
        match self.planned {
            Planned::Done | Planned::Dropped => Column::Done,
            Planned::Todo if self.parked => Column::Todo,
            Planned::Blocked => Column::NeedsYou,
            _ if matches!(self.status, Status::Waiting | Status::Blocked | Status::Failed) => Column::NeedsYou,
            Planned::Review => Column::Review,
            _ if self.status == Status::Review => Column::Review,
            Planned::Working => Column::Working,
            _ if self.status == Status::Working => Column::Working,
            Planned::Todo => Column::Todo,
        }
    }
}

struct Attention {
    files: Vec<crate::kept::Attached>,
    owner: String,
    text: String,
    agent: Option<String>,
    blocker: Option<String>,
    subject: (String, String),
}

struct Card {
    key: String,
    title: String,
    summary: String,
    project: String,
    projects: Vec<String>,
    color: Option<ItemColor>,
    note: Option<String>,
    idea: String,
    parked: bool,
    attention: Option<Attention>,
    more: usize,
    latest: Option<String>,
    tabs: Vec<String>,
    tab: Option<String>,
    progress: (usize, usize),
    column: Column,
}

#[derive(Debug, Hash, PartialEq, Eq)]
enum CardRow<'a> {
    Title,
    Summary(&'a str),
    Project { name: &'a str, progress: bool },
    Agent(&'a str),
    Attention { text: &'a str, more: usize },
    Latest(&'a str),
    Parked,
}

impl Card {
    fn task_reply(&self, state: &Workspace, cx: &App) -> Option<Reply> {
        let reply = Reply::for_task(state, &self.idea, &self.title, cx)?;
        Some(match &self.tab {
            Some(tab) => reply.on_tab(tab),
            None => reply,
        })
    }

    fn reply(&self, state: &Workspace, cx: &App) -> Option<Reply> {
        let attention = self.attention.as_ref()?;
        let waiting = attention.agent.as_deref().and_then(|tab| {
            let session = crate::store::store(cx).read(cx).session(tab)?.read(cx);
            idea_view::waiting_reply(state, tab, &crate::answer::question(state, session)?.text, cx)
        });
        waiting.or_else(|| Reply::new(state, &attention.subject.0, &*attention.subject.1, cx))
    }

    fn replied(&self, state: &Workspace, cx: &App) -> Option<AnyElement> {
        let sent = |reply: Option<Reply>| reply.and_then(|reply| reply.sent(state, cx));
        sent(self.reply(state, cx)).or_else(|| sent(self.task_reply(state, cx)))
    }

    fn rows(&self) -> impl Iterator<Item = CardRow<'_>> {
        let project = !self.project.trim().is_empty();
        let progress = self.progress.1 > 0;
        let notice = self
            .attention
            .as_ref()
            .filter(|item| !item.text.trim().is_empty())
            .map(|item| CardRow::Attention { text: &item.text, more: self.more })
            .or_else(|| self.parked.then_some(CardRow::Parked));
        [
            Some(CardRow::Title),
            (project || progress).then_some(CardRow::Project { name: self.project.trim(), progress }),
            (!self.summary.is_empty()).then_some(CardRow::Summary(&self.summary)),
            self.tab.as_deref().map(CardRow::Agent),
            self.latest.as_deref().filter(|_| self.column == Column::Working).map(CardRow::Latest),
            notice,
        ]
        .into_iter()
        .flatten()
    }
}

fn card(
    state: &Workspace,
    idea: &Idea,
    status: &impl Fn(&str) -> Status,
    latest: &impl Fn(&str) -> Option<String>,
) -> Card {
    let ideas = &state.nucleus.ideas;
    let family = crate::ideas::family(ideas, idea);
    let working = family.iter().any(|member| member.tab.as_deref().is_some_and(|tab| status(tab) == Status::Working));
    let claimed = crate::ideas::claimed(&family, working);
    let stands = |need: &crate::ideas::Need| {
        matches!(need, crate::ideas::Need::Agent { .. }) || !claimed.contains(need.owner().id.as_str())
    };
    let planned = match idea.status {
        crate::ideas::Status::Blocked if claimed.contains(idea.id.as_str()) => crate::ideas::Status::Working,
        status => status,
    };
    let mut work = Work { planned, parked: idea.parked, ..Default::default() };
    let waiting = |tab: &str| status(tab) == Status::Waiting;
    let mut selected = Status::Idle;
    let mut tab = None;
    let mut members: Vec<String> = Vec::new();
    for member in &family {
        let priority = crate::ideas::needs(ideas, &[*member], waiting)
            .iter()
            .filter(|need| stands(need))
            .map(|need| match need {
                crate::ideas::Need::Blocker { .. } => Status::Blocked,
                _ => Status::Waiting,
            })
            .max()
            .unwrap_or(Status::Idle);
        let agent = member.tab.as_deref().map(status);
        let present = member.tab.as_ref().filter(|_| agent != Some(Status::Missing));
        let current = agent.unwrap_or(Status::Idle).max(priority);
        if let Some(id) = present
            && !members.contains(id)
        {
            members.push(id.clone());
        }
        if (current, priority) > (work.status, selected) || (tab.is_none() && work.status == current) {
            work.status = current;
            tab = present.cloned().or(tab);
            selected = priority;
        }
    }
    let mut needs = crate::ideas::needs(ideas, &family, waiting);
    needs.retain(stands);
    let attention = needs.first().map(|need| Attention {
        owner: need.owner().id.clone(),
        text: need.text(),
        files: match need {
            crate::ideas::Need::Question { entry, .. } => entry.event.files().to_vec(),
            _ => Vec::new(),
        },
        agent: match need {
            crate::ideas::Need::Agent { tab, .. } => Some((*tab).to_owned()),
            _ => None,
        },
        blocker: match need {
            crate::ideas::Need::Blocker { id, .. } => Some((*id).to_owned()),
            _ => None,
        },
        subject: {
            let (idea, item) = need.subject();
            (idea.to_owned(), item)
        },
    });
    let mut projects: Vec<String> = Vec::new();
    let shown_member = family.iter().find(|member| tab.is_some() && member.tab == tab).copied();
    for member in [Some(idea), shown_member].into_iter().flatten().chain(family.iter().copied()) {
        if let Some(name) = filter::own_project(state, member)
            && !projects.contains(&name)
        {
            projects.push(name);
        }
    }
    let project = projects.first().cloned().unwrap_or_default();
    let title = match idea.title().rsplit_once(" · ") {
        Some((head, tail)) if tail.trim().eq_ignore_ascii_case(&project) => head,
        _ => idea.title(),
    };
    let note = crate::ideas::card(ideas, idea).map(String::from);
    let shown = note.as_ref().and_then(|name| state.nucleus.notes.iter().find(|known| known.name == *name));
    let (done, total) = crate::ideas::progress(&family);
    let open = idea.status.open();
    Card {
        key: format!("idea:{}", idea.id),
        title: title.to_owned(),
        summary: idea.summary(),
        project,
        projects,
        color: crate::ideas::color(ideas, idea).or(shown.and_then(|note| note.color)),
        note,
        idea: idea.id.clone(),
        parked: idea.parked,
        attention,
        more: needs.len().saturating_sub(1),
        latest: tab.as_deref().and_then(latest),
        tabs: members,
        tab,
        progress: if total == 0 { (usize::from(!open), 1) } else { (done, total) },
        column: work.column(),
    }
}

fn cards(state: &Workspace, status: impl Fn(&str) -> Status) -> Vec<Card> {
    cards_live(state, status, |_| None)
}

fn cards_live(
    state: &Workspace,
    status: impl Fn(&str) -> Status,
    latest: impl Fn(&str) -> Option<String>,
) -> Vec<Card> {
    crate::ideas::work(&state.nucleus.ideas).into_iter().map(|idea| card(state, idea, &status, &latest)).collect()
}

fn live_cards(view: &WorkspaceView, state: &Workspace, cx: &App) -> Vec<Card> {
    let latest = |tab: &str| {
        let session = view.store(cx).session(tab)?.read(cx);
        let last = session.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire);
        let elapsed = std::time::Duration::from_millis(crate::terminal::now_ms().saturating_sub(last));
        let ago = (last > 0).then(|| headline::ago(elapsed));
        match (headline::doing(session), ago) {
            (Some(action), Some(ago)) => Some(format!("{ago} · {action}")),
            (action, ago) => action.or(ago),
        }
    };
    cards_live(state, |id| agent_status(view, state, id, cx), latest)
}

pub(crate) fn awaiting_review(view: &WorkspaceView, state: &Workspace, id: &str, cx: &App) -> bool {
    let editable = match state.host.is_some() {
        true => crate::uplink::remote_actions::control(&state.id, cx),
        false => !crate::nucleus::watch_only(view, cx),
    };
    editable
        && crate::ideas::work(&state.nucleus.ideas).into_iter().find(|idea| idea.id == id).is_some_and(|idea| {
            card(state, idea, &|tab| agent_status(view, state, tab, cx), &|_| None).column == Column::Review
        })
}

pub(crate) fn approve(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    if state.host.is_none() {
        drag::transition(view, &format!("idea:{id}"), Column::Review, Column::Done, window, cx);
        return;
    }
    let tab = state.nucleus.ideas.iter().find(|idea| idea.id == id).and_then(|idea| idea.tab.clone());
    match tab.and_then(|tab| crate::review::for_agent(view, state, &tab, cx)) {
        Some(review) => crate::review::approve_dialog(view, review, window, cx),
        None => {
            let action = crate::uplink::protocol::NucleusAction::Finish { idea: id.to_owned() };
            crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
        }
    }
}

pub fn needing_user(view: &WorkspaceView, cx: &App) -> usize {
    let Some(state) = view.state(cx) else { return 0 };
    live_cards(view, state, cx).iter().filter(|card| card.column == Column::NeedsYou).count()
}

fn agent_status(view: &WorkspaceView, state: &Workspace, id: &str, cx: &App) -> Status {
    let store = view.store(cx);
    let Some(session) = store.session(id) else { return Status::Missing };
    let session = session.read(cx);
    if session.failed().is_some() {
        return Status::Failed;
    }
    let review = crate::review::for_agent(view, state, id, cx).is_some();
    let activity = if session.exit.is_some() { Activity::Idle } else { session.activity };
    Status::agent(activity, session.own_branch().is_some(), review)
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
    composer: composer::Composer,
    chat: idea_chat::Chat,
    selected: Option<String>,
    detail: Option<detail::Detail>,
    expanded: bool,
    pub(crate) widths: Widths,
    across: ScrollHandle,
    down: [ScrollHandle; COLUMNS.len()],
    rows: rows::Rows,
    dragging: Option<drag::DraggedCard>,
    filter: filter::Filter,
    drop_hint: Option<&'static str>,
}

impl Board {
    pub fn new(search: gpui::Entity<crate::text_input::TextInput>, cx: &App) -> Self {
        Self {
            filter: filter::Filter::new(search),
            focus: cx.focus_handle(),
            composer: composer::Composer::default(),
            chat: Default::default(),
            selected: None,
            detail: None,
            expanded: true,
            widths: Default::default(),
            across: Default::default(),
            down: Default::default(),
            rows: Default::default(),
            dragging: None,
            drop_hint: None,
        }
    }
}

impl Board {
    fn reveal(&mut self, col: usize, index: usize) {
        self.down[col].scroll_to_item(index + 1);
        self.rows.jumped[col] = true;
    }

    fn detail_idea(&self) -> Option<String> {
        self.detail.as_ref()?;
        self.selected.as_deref()?.strip_prefix("idea:").map(str::to_owned)
    }
}

fn open(view: &mut WorkspaceView, key: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    view.board.selected = Some(key.to_owned());
    view.board.detail = Some(detail::Detail::default());
    window.focus(&view.board.focus, cx);
    cx.notify();
}

pub(crate) fn open_task(view: &mut WorkspaceView, idea: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    open(view, &format!("idea:{idea}"), window, cx);
}

fn toggle(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let filtering = view.board.filter.active(cx);
    let board = &mut view.board;
    match filtering {
        true => board.filter.folded = !board.filter.folded,
        false => board.expanded = !board.expanded,
    }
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
    key: &str,
    id: &str,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let Some(shown) = idea_view::described(view, state, id, None, cx) else {
        return gpui::Empty.into_any_element();
    };
    let (glyph, color) = shown.status;
    let trail = note_ui::trail(
        div()
            .flex()
            .items_center()
            .gap(px(note_ui::GAP))
            .text_color(color)
            .children(shown.status_time)
            .child(spinner::text(glyph)),
    );
    let size = crate::settings::here(cx).ui_font_size();
    let place = shown.place.map(|place| place.label(None, theme));
    div()
        .id(SharedString::from(format!("board-agent-{key}")))
        .tooltip(ui::tooltip(shown.tooltip))
        .child(note_ui::agent(shown.glyph, shown.color, shown.title, trail, place, shown.details, size, theme))
        .into_any_element()
}

fn tile(
    view: &WorkspaceView,
    state: &Workspace,
    card: &Card,
    selected: bool,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> gpui::Stateful<gpui::Div> {
    let tint = card.color.map_or(theme.accent, |color| color.color(theme.dark));
    let (done, total) = card.progress;
    let key = card.key.clone();
    let group = SharedString::from(format!("board-{key}"));
    let meter = || note_ui::meter(done, total, tint, theme);
    let line = || div().flex().items_center().gap(px(note_ui::GAP));
    let notice =
        |text: String| div().truncate().text_color(if card.parked { theme.muted } else { theme.orange }).child(text);
    let rows = card.rows().map(|row| match row {
        CardRow::Title => {
            let root = state.nucleus.ideas.iter().find(|idea| idea.id == card.idea);
            let chat = root.and_then(|idea| idea.fork.as_ref()).filter(|fork| !fork.id.is_empty()).map(|_| {
                let asks = card.family(state).iter().any(|member| {
                    member.open_questions().any(|entry| matches!(entry.by, crate::ideas::Actor::Fork(_)))
                });
                div().flex_none().text_color(if asks { theme.orange } else { theme.muted }).child(icons::CHAT)
            });
            let mark = root.map(|idea| idea_view::idea_mark(view, idea, None, format!("check-{key}").into(), cx));
            let mut actions = quick::buttons(view, state, card, &group, theme, cx);
            if let Some(reply) = card.task_reply(state, cx).filter(|_| !quick::answers(view, state, card, cx)) {
                actions.push(
                    reply
                        .button(format!("reply-task-{key}"), cx)
                        .self_center()
                        .invisible()
                        .group_hover(group.clone(), |style| style.visible())
                        .into_any_element(),
                );
            }
            let overlay = div()
                .absolute()
                .top_0()
                .right_0()
                .flex()
                .gap(px(note_ui::ACTION_GAP))
                .pl(px(note_ui::GAP))
                .bg(theme.hover)
                .invisible()
                .group_hover(group.clone(), |style| style.visible());
            line()
                .items_start()
                .relative()
                .children(mark)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_clamp(3)
                        .text_ellipsis()
                        .font_weight(FontWeight::BOLD)
                        .child(card.title.clone()),
                )
                .children(chat)
                .when(!actions.is_empty(), |row| row.child(overlay.children(actions)))
                .into_any_element()
        }
        CardRow::Project { name, progress } => line()
            .flex_wrap()
            .when(!name.is_empty(), |row| {
                let place =
                    mark::of_name(state, name, cx).map(|place| place.icon(format!("board-place-{key}"), None, theme));
                let name = div().min_w_0().truncate().text_color(theme.muted).child(name.to_owned());
                row.child(line().flex_grow(1.0).max_w_full().min_w_0().child(name).children(place))
            })
            .when(progress, |row| row.child(meter().ml_auto()))
            .into_any_element(),
        CardRow::Summary(text) => div()
            .line_clamp(2)
            .text_ellipsis()
            .text_color(theme.muted)
            .child(idea_view::content::inline(view, card.tab.as_deref(), format!("board-summary-{key}"), text, cx))
            .into_any_element(),
        CardRow::Agent(id) => agent_line(view, state, &key, id, theme, cx),
        CardRow::Attention { text, more } => {
            let asked = card
                .attention
                .as_ref()
                .and_then(|item| item.agent.as_ref())
                .and_then(|tab| view.store(cx).session(tab))
                .and_then(|session| crate::answer::question(state, session.read(cx)))
                .map(|question| question.text);
            let owner = crate::uplink::remote_actions::host(&state.id, cx);
            let row = line()
                .child(notice(asked.unwrap_or_else(|| text.to_owned())).flex_1().min_w_0())
                .when(more > 0, |row| row.child(div().flex_none().text_color(theme.faint).child(format!("+{more}"))));
            div()
                .flex()
                .flex_col()
                .gap(px(note_ui::ROW_GAP))
                .child(row)
                .children(crate::kept::view::strip(card.attention.as_ref().map_or(&[], |item| &item.files), owner, cx))
                .into_any_element()
        }
        CardRow::Latest(text) => div().truncate().text_color(theme.muted).child(text.to_owned()).into_any_element(),
        CardRow::Parked => {
            let question = card
                .tab
                .as_ref()
                .and_then(|tab| view.store(cx).session(tab))
                .and_then(|session| crate::answer::question(state, session.read(cx)));
            notice(question.map_or_else(|| "Moved out of Needs you".into(), |question| question.text))
                .into_any_element()
        }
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
                .gap(px(note_ui::ROW_GAP))
                .pl(px(note_ui::PAD))
                .pr(note_ui::inset())
                .py(px(note_ui::END))
                .children(rows)
                .children(card.replied(state, cx)),
        )
        .nucleus_menu({
            let key = key.clone();
            move |view, cx| card_menu(view, &key, false, cx)
        })
        .on_click(cx.listener(move |view, _, window, cx| open(view, &key, window, cx)))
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
    let root = state.nucleus.ideas.iter().find(|idea| idea.id == card.idea)?;
    let family = crate::ideas::family(&state.nucleus.ideas, root);
    crate::ideas::pending_questions(&state.nucleus.ideas, &family).into_iter().find_map(|(idea, entry)| {
        match &entry.event {
            Event::Question { id, .. } if &idea.id == owner => Some(Answer::Idea(owner.clone(), id.clone())),
            _ => None,
        }
    })
}

fn card_menu(view: &WorkspaceView, key: &str, detail: bool, cx: &App) -> Vec<Item> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let cards = live_cards(view, state, cx);
    let Some((card, row)) = locate(&cards, Some(key)) else { return Vec::new() };
    let mut nav = Vec::new();
    if detail {
        let column = card.column;
        nav.push(menu::action("Back to Board", move |view, window, cx| detail::back(view, column, row, window, cx)));
    } else {
        let key = key.to_owned();
        nav.push(menu::action("Open Detail", move |view, window, cx| open(view, &key, window, cx)));
    }
    let (chat, idea) = (card.chat_note(), card.idea.clone());
    nav.push(menu::action("Open in Chat", move |view, window, cx| {
        crate::nucleus_actions::open_card(view, &idea, &chat, window, cx)
    }));
    let waiting =
        |tab: &str| view.store(cx).session(tab).is_some_and(|session| session.read(cx).activity == Activity::Waiting);
    let answer = answer_target(state, card, waiting).filter(|_| !nucleus::watch_only(view, cx)).map(|target| {
        menu::action("Answer…", move |view, window, cx| match &target {
            Answer::Agent(tab) => crate::answer::agent(view, tab, 0, window, cx),
            Answer::Idea(idea, question) => idea_view::answer_dialog(view, idea, question, 0, window, cx),
        })
    });
    let already_grouped =
        state.nucleus.ideas.iter().any(|idea| idea.id == card.idea && idea.status == crate::ideas::Status::Todo);
    let to_todo = (already_grouped && !nucleus::watch_only(view, cx) && card.column == Column::NeedsYou).then(|| {
        let key = card.key.clone();
        menu::action("Move to To Do", move |view, _, cx| drag::move_to_todo(view, &key, cx))
    });
    let reply = card.task_reply(state, cx).map(|reply| reply.menu());
    let notice_reply = card.reply(state, cx).map(|reply| reply.menu());
    let own = crate::nucleus_actions::idea_menu(view, &card.idea, cx);
    sections([
        nav,
        answer.into_iter().chain(reply).chain(notice_reply).chain(to_todo).collect(),
        own,
        vec![menu::copy("Copy Title", card.title.clone())],
    ])
}

fn column_menu(column: Column, expanded: bool, plan_hidden: bool) -> Vec<Item> {
    let plan = plan_hidden.then(|| {
        menu::action("Show Plan Beside Chat", |view, window, cx| {
            crate::nucleus_actions::show_card(view, crate::ideas::PLAN, window, cx)
        })
    });
    let fold =
        (column == Column::Done).then(|| menu::action(if expanded { "Fold Done" } else { "Expand Done" }, toggle));
    let reset = menu::action("Reset Column Widths", |view, _, cx| {
        view.board.widths = Widths::default();
        cx.notify();
    });
    sections([fold.into_iter().chain(plan).collect(), vec![reset]])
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
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let cards = live_cards(view, state, cx);
    let shown = view.board.detail.as_ref().and(view.board.selected.as_deref());
    let shown = shown.filter(|key| locate(&cards, Some(key)).is_some()).unwrap_or_default().to_owned();
    let page = motion::changed("board-page", shown, window, cx);
    let key_of_filter = view.board.filter.key(cx);
    let query = view.board.filter.query(cx);
    if view.board.detail.is_some() {
        if let Some((card, row)) = locate(&cards, view.board.selected.as_deref()) {
            let detail = detail::Detail::render(view, state, card, row, window, cx);
            let shown = motion::born(div(), page, motion::SLOW, motion::FAR);
            return shown.flex().flex_col().flex_1().min_h_0().w_full().child(detail).into_any_element();
        }
        view.board.detail = None;
    }
    if !cx.has_active_drag() {
        view.board.dragging = None;
    }
    let input = composer::render(view, None, window, cx);
    let filtering = view.board.filter.active(cx);
    let (cards, hidden): (Vec<_>, Vec<_>) =
        cards.into_iter().partition(|card| view.board.filter.keeps(state, card, &query));
    let tally = filter::tally(&cards, &hidden);
    let board_expanded = if filtering { !view.board.filter.folded } else { view.board.expanded };
    let theme = ui::theme(cx);
    let mut totals = [0; COLUMNS.len()];
    for card in cards.iter().chain(&hidden) {
        totals[card.column as usize] += 1;
    }
    let filter_row = filter::row(view, &tally, &theme, cx);
    let (grid, count) = grid(cards, board_expanded);
    let board = &view.board;
    let selected = grid
        .iter()
        .enumerate()
        .find_map(|(col, cards)| {
            let row = cards.iter().position(|card| Some(key(card)) == board.selected.as_deref())?;
            Some((col, row))
        })
        .unwrap_or_else(|| {
            let first =
                grid.iter().enumerate().find_map(|(col, cards)| Some((col, cards.iter().position(Option::is_some)?)));
            first.unwrap_or((Column::Done as usize, 0))
        });
    let lists = COLUMNS.map(|column| {
        let keys = grid[column as usize].iter().flatten().map(|card| SharedString::from(card.key.clone())).collect();
        let scope = SharedString::from(format!("board-cards-{}-{key_of_filter}", column as usize));
        motion::list(scope, keys, window, cx)
    });
    let scope = SharedString::from(format!("board-done-{key_of_filter}"));
    let unfolded = motion::changed(scope, if board_expanded { "open" } else { "folded" }, window, cx);
    let jumped = std::mem::take(&mut view.board.rows.jumped);
    let board = &view.board;
    let columns = COLUMNS.into_iter().map(|column| {
        let col = column as usize;
        let entries = &grid[col];
        let (title, color, empty) = column.labels(&theme);
        let folded = column == Column::Done && !board_expanded;
        let tasks = |shown: usize| match filtering {
            true => format!("{shown}/{}", totals[col]),
            false => shown.to_string(),
        };
        let heading = if column == Column::Done {
            note_ui::section("board-done", title, Some(tasks(count)), Vec::new(), folded, Some(color), &theme)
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
                .child(note_ui::trail(tasks(entries.len())))
                .into_any_element()
        };
        let width = px(MIN_WIDTH + board.widths.extra(col, window.viewport_size().width.into()));
        let skipped = entries.iter().take_while(|card| card.is_none()).count();
        let list = &lists[col];
        let shown = match folded {
            true => Vec::new(),
            false => board.rows.plan(entries.iter().flatten(), width, &board.down[col], jumped[col], window, cx),
        };
        let tiles = shown.into_iter().enumerate().filter_map(|(index, row)| {
            let card = entries[index + skipped].as_ref()?;
            let holder = div().flex_none();
            Some(match row {
                rows::Row::Away(height) => list.item_in(holder.h(height), index, motion::FAR, gpui::Empty),
                rows::Row::Drawn(looks) => {
                    let tile = tile(view, state, card, (col, index + skipped) == selected, &theme, cx);
                    let tile = drag::tile(tile, view, state, card, width, cx);
                    list.item_in(board.rows.measured(holder, &card.key, looks), index, motion::FAR, tile)
                }
            })
        });
        let drop_tint = theme.accent.opacity(0.13);
        let accepts = board.dragging.as_ref().is_some_and(|card| card.accepts(column));
        let dimmed = board.dragging.is_some() && !accepts;
        let group = SharedString::from(format!("board-drop-{col}"));
        div()
            .id(group.clone())
            .group(group.clone())
            .flex()
            .flex_col()
            .h_full()
            .relative()
            .flex_none()
            .w(width)
            .when(dimmed, |column| column.opacity(0.45))
            .when(col > 0, |column| column.border_l_1().border_color(theme.border))
            .drag_over::<drag::DraggedCard>(
                move |style, card, _, _| {
                    if card.accepts(column) { style.bg(drop_tint) } else { style }
                },
            )
            .on_drop(cx.listener(move |view, card: &drag::DraggedCard, window, cx| {
                drag::drop_card(view, card, column, window, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .nucleus_menu(move |view, cx| {
                        let hidden = view.state(cx).is_some_and(|state| {
                            !nucleus::watch_only(view, cx)
                                && state.nucleus.ideas.iter().any(|idea| idea.id == crate::ideas::PLAN && idea.hidden)
                        });
                        column_menu(column, view.board.expanded, hidden)
                    })
                    .bg(theme.surface)
                    .px(px(note_ui::PAD))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(heading),
            )
            .when(!folded, |column| {
                column.child(
                    motion::born(div(), unfolded.filter(|_| col == Column::Done as usize), motion::BASE, px(0.0))
                        .id(("board-column", col))
                        .track_scroll(&board.down[col])
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p(px(note_ui::PAD))
                        .gap(px(rows::GAP))
                        .when(entries.iter().all(Option::is_none), |list| {
                            let hidden = filtering && totals[col] > 0;
                            let text = match hidden {
                                true => format!("{} hidden by filters", totals[col]),
                                false => empty.to_string(),
                            };
                            list.child(div().text_color(theme.faint).child(text))
                        })
                        .child(lists[col].mark())
                        .children(tiles),
                )
            })
            .when(accepts, |column| {
                column.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(theme.accent)
                        .invisible()
                        .group_drag_over::<drag::DraggedCard>(group, |style| style.visible()),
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
    let hint = board.drop_hint;
    div()
        .id("nucleus-board")
        .track_focus(&board.focus)
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .flex_1()
        .min_h_0()
        .on_action(cx.listener(|view, _: &crate::commands::Find, window, cx| filter::focus(view, window, cx)))
        .child(filter_row)
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    motion::born(div(), page, motion::BASE, px(0.0))
                        .id("board-columns")
                        .track_scroll(&board.across)
                        .overflow_x_scroll()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .children(columns),
                )
                .when_some(hint, |area, hint| {
                    let shown = div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border)
                        .text_color(theme.text)
                        .child(hint);
                    let shown = shown.appear("board-hint", motion::FAST, px(0.0));
                    area.child(div().absolute().bottom(px(8.0)).left(px(10.0)).right(px(10.0)).flex().child(shown))
                }),
        )
        .children(input)
        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
            let stroke = &event.keystroke;
            if !view.board.focus.is_focused(window) || view.menu.is_some() {
                return;
            }
            if composer::focus_input(view, event, window, cx) || stroke.modifiers != gpui::Modifiers::default() {
                return;
            }
            match stroke.key.as_str() {
                "escape" if filter::escape(view, cx) => {}
                "enter" => match &grid[selected.0][selected.1] {
                    Some(card) => open(view, &card.key, window, cx),
                    None => toggle(view, window, cx),
                },
                direction @ ("up" | "down" | "left" | "right") => {
                    let (col, row) = navigate(&grid, selected, direction);
                    let board = &mut view.board;
                    board.selected = Some(key(&grid[col][row]).to_owned());
                    board.across.scroll_to_item(col);
                    board.reveal(col, card_index(col, row));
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
    use crate::ideas::{Actor, Event, PLAN, Status as Planned, record};
    use crate::persist::Note;

    fn note(name: &str, text: &str) -> Note {
        Note { name: name.into(), text: text.into(), ..Default::default() }
    }

    fn planned(notes: Vec<Note>, tabs: &[&str]) -> Workspace {
        let mut state = Workspace::new("Test");
        state.scratch.tabs = tabs.iter().map(|tab| tab.to_string()).collect();
        state.nucleus.notes = notes;
        let tabs = state.scratch.tabs.clone();
        crate::ideas::migrate(&mut state.nucleus.notes, &mut state.nucleus.ideas, &tabs);
        state
    }

    fn set(state: &mut Workspace, title: &str, status: Planned) {
        let idea = state.nucleus.ideas.iter_mut().find(|idea| idea.title() == title).unwrap();
        crate::ideas::set_status(idea, status);
    }

    fn panel(state: &Workspace) -> Vec<(String, Planned)> {
        crate::ideas::shown(&state.nucleus.ideas, PLAN)
            .iter()
            .map(|idea| (idea.id.clone(), idea.status.group()))
            .collect()
    }

    fn board(state: &Workspace) -> Vec<String> {
        cards(state, |_| Status::Idle).into_iter().map(|card| card.idea).collect()
    }

    #[test]
    fn filters_by_words_and_by_the_project_of_the_family() {
        let mut state = Workspace::new("Test");
        let mut kite = crate::store::Project::new("/work/kite".into());
        kite.tabs = vec!["writer".into()];
        state.projects = vec![kite];
        state.nucleus.ideas = vec![
            Idea { id: "ship".into(), title: "Ship".into(), ..Default::default() },
            Idea {
                id: "guide".into(),
                title: "Guide".into(),
                text: "Explain the Harbor map".into(),
                tab: Some("writer".into()),
                parent: Some("ship".into()),
                ..Default::default()
            },
            Idea { id: "paint".into(), title: "Paint · Lantern".into(), ..Default::default() },
            Idea { id: "old".into(), title: "Old".into(), project: Some("/gone/anchor".into()), ..Default::default() },
            Idea { id: "loose".into(), title: "Loose".into(), ..Default::default() },
        ];
        let found = |state: &Workspace, picked: &[Option<&str>], query: &str| {
            let picked = picked.iter().map(|name| name.map(String::from)).collect();
            cards(state, |_| Status::Idle)
                .into_iter()
                .filter(|card| filter::keeps(&picked, state, card, query))
                .map(|card| card.idea)
                .collect::<Vec<_>>()
        };
        assert_eq!(found(&state, &[], "harbor"), ["ship"]);
        assert_eq!(found(&state, &[Some("kite")], ""), ["ship"]);
        assert_eq!(found(&state, &[Some("Lantern"), Some("anchor")], ""), ["paint", "old"]);
        assert_eq!(found(&state, &[None], ""), ["loose"]);
        assert_eq!(found(&state, &[Some("kite")], "paint"), Vec::<String>::new());
        state.stamp_ideas();
        state.projects.clear();
        state.nucleus.ideas[1].tab = None;
        assert_eq!(found(&state, &[Some("kite")], ""), ["ship"]);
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
        let state = planned(vec![note("plan", "- [ ] One\n- [ ] Two\n## Has Blockers\n- [ ] Three\n- [x] Four")], &[]);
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
    fn card_rows_give_progress_a_line_below_the_title() {
        let state = planned(vec![note("plan", "- [ ] Release notes")], &[]);
        let mut card = cards(&state, |_| Status::Idle).remove(0);
        assert_eq!(card.rows().collect::<Vec<_>>(), [CardRow::Title, CardRow::Project { name: "", progress: true }]);

        card.progress = (0, 0);
        assert_eq!(card.rows().collect::<Vec<_>>(), [CardRow::Title]);

        card.project = "Editor".into();
        assert_eq!(
            card.rows().collect::<Vec<_>>(),
            [CardRow::Title, CardRow::Project { name: "Editor", progress: false }]
        );

        card.progress = (2, 3);
        assert_eq!(
            card.rows().collect::<Vec<_>>(),
            [CardRow::Title, CardRow::Project { name: "Editor", progress: true }]
        );

        card.project = " ".into();
        assert_eq!(card.rows().collect::<Vec<_>>(), [CardRow::Title, CardRow::Project { name: "", progress: true }]);
    }

    #[test]
    fn card_rows_include_only_present_agent_and_attention() {
        let state = planned(vec![note("plan", "- [ ] Release notes · Editor")], &[]);
        let mut card = cards(&state, |_| Status::Idle).remove(0);
        let title = || CardRow::Title;
        let project = || CardRow::Project { name: "Editor", progress: true };
        card.tab = Some("writer".into());
        assert_eq!(card.rows().collect::<Vec<_>>(), [title(), project(), CardRow::Agent("writer")]);

        card.attention = Some(Attention {
            files: Vec::new(),
            owner: card.idea.clone(),
            text: "Which tone?".into(),
            agent: None,
            blocker: None,
            subject: Default::default(),
        });
        card.more = 2;
        for parked in [false, true] {
            card.parked = parked;
            assert_eq!(
                card.rows().collect::<Vec<_>>(),
                [title(), project(), CardRow::Agent("writer"), CardRow::Attention { text: "Which tone?", more: 2 }]
            );
        }

        card.project.clear();
        card.tab = None;
        assert_eq!(
            card.rows().collect::<Vec<_>>(),
            [
                title(),
                CardRow::Project { name: "", progress: true },
                CardRow::Attention { text: "Which tone?", more: 2 }
            ]
        );
        card.attention = None;
        assert_eq!(
            card.rows().collect::<Vec<_>>(),
            [CardRow::Title, CardRow::Project { name: "", progress: true }, CardRow::Parked]
        );
        card.column = Column::Working;
        card.latest = Some("Edited src/main.rs · 4s ago".into());
        assert_eq!(
            card.rows().collect::<Vec<_>>(),
            [
                CardRow::Title,
                CardRow::Project { name: "", progress: true },
                CardRow::Latest("Edited src/main.rs · 4s ago"),
                CardRow::Parked
            ]
        );
        card.column = Column::Todo;
        assert_eq!(
            card.rows().collect::<Vec<_>>(),
            [CardRow::Title, CardRow::Project { name: "", progress: true }, CardRow::Parked]
        );
    }

    #[test]
    fn statuses_and_checked_items_map_to_columns() {
        let state = planned(
            vec![note(
                "plan",
                "## To Do\n- [ ] Queue\n## working\n- [ ] Build · app\n## Has Blockers\n- [ ] Decide\n- [x] ~~Skip~~\n```\n- [ ] Example\n```",
            )],
            &[],
        );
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
        let mut state = planned(
            vec![
                note("plan", "- [ ] Search @search"),
                Note {
                    color: Some(ItemColor::Teal),
                    ..note("search", "- [x] Read\n- [ ] Build @abc\n- [ ] Test @tests")
                },
                Note { tab: Some("abcdef".into()), ..note("build", "") },
                Note { tab: Some("helper".into()), ..note("tests", "") },
            ],
            &["abcdef", "helper"],
        );
        let visible = cards(&state, |id| if id == "helper" { Status::Waiting } else { Status::Review });
        assert_eq!(visible.len(), 1);
        let card = &visible[0];
        assert_eq!(card.column, Column::NeedsYou);
        assert_eq!(card.progress, (1, 3));
        assert_eq!(card.color, Some(ItemColor::Teal));
        assert_eq!(card.note.as_deref(), Some("search"));
        assert_eq!(card.tab.as_deref(), Some("helper"));
        assert_eq!(card.tabs, ["abcdef", "helper"]);
        assert_eq!(cards(&state, |_| Status::Review)[0].column, Column::Review);
        assert_eq!(cards(&state, |_| Status::Idle)[0].column, Column::Todo);
        let visible = cards(&state, |id| if id == "helper" { Status::Missing } else { Status::Idle });
        assert_eq!(visible[0].tabs, ["abcdef"]);
        assert_eq!(visible[0].tab.as_deref(), Some("abcdef"));
        let visible = cards(&state, |_| Status::Missing);
        assert!(visible[0].tabs.is_empty());
        assert!(visible[0].tab.is_none());
        set(&mut state, "Search", Planned::Done);
        assert_eq!(cards(&state, |_| Status::Waiting)[0].column, Column::Done);
    }

    #[test]
    fn detail_follows_the_selected_task_into_done_and_handles_removal() {
        let mut state = planned(vec![note("plan", "- [x] First\n- [ ] Other\n- [ ] Ship")], &[]);
        let before = cards(&state, |_| Status::Idle);
        let selected = Some(before[2].key.as_str());
        let (card, row) = locate(&before, selected).unwrap();
        assert_eq!((card.title.as_str(), card.column, row), ("Ship", Column::Todo, 1));
        set(&mut state, "Ship", Planned::Done);
        let after = cards(&state, |_| Status::Idle);
        let (card, row) = locate(&after, selected).unwrap();
        assert_eq!((card.column, row), (Column::Done, 1));
        let state = &mut state;
        crate::ideas::remove(&mut state.nucleus.notes, &mut state.nucleus.ideas, "ship");
        assert!(locate(&cards(state, |_| Status::Idle), selected).is_none());
    }

    #[test]
    fn chat_goes_to_the_card_of_the_idea() {
        let state = planned(
            vec![
                note("plan", "- [ ] Ship @release\n- [ ] Check @dir"),
                note("release", "- [ ] Package @pack\n- [ ] Verify @pack\n- Review @docs"),
                Note { tab: Some("builder".into()), ..note("pack", "") },
                Note { tab: Some("writer".into()), ..note("docs", "") },
                Note { tab: Some("tester".into()), ..note("tests", "- [ ] Test") },
            ],
            &["direct", "builder", "writer", "tester"],
        );
        let visible = cards(&state, |_| Status::Idle);
        assert_eq!(visible.len(), 4);
        assert_eq!(visible[0].tabs, ["builder"]);
        assert_eq!(visible[0].chat_note(), "release");
        assert_eq!(visible[1].tabs, ["direct"]);
        assert_eq!(visible[1].chat_note(), "plan");
        assert_eq!(visible[2].tabs, ["writer"]);
        assert_eq!(visible[3].tabs, ["tester"]);
        assert_eq!(visible[3].progress, (0, 1));
        let release = state.nucleus.ideas.iter().find(|idea| idea.title() == "Ship").unwrap();
        assert_eq!(release.text, "- Review @docs");
    }

    #[test]
    fn reviews_and_landable_branches_follow_agent_activity() {
        let state = planned(vec![Note { tab: Some("agent".into()), ..note("task", "") }], &["agent"]);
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
        state.nucleus.notes = vec![note("docs", "")];
        state.nucleus.ideas = vec![Idea {
            id: "docs".into(),
            note: Some("docs".into()),
            tab: Some("writer".into()),
            ..Default::default()
        }];
        let add = |state: &mut Workspace, event| {
            record(&mut state.nucleus.ideas, "docs", Actor::Tab("writer".into()), event).unwrap();
        };
        add(&mut state, Event::Blocker { summary: String::new(), id: "access".into(), text: "Access".into() });
        let card = |state: &Workspace| cards(state, |_| Status::Idle).remove(0);
        assert_eq!(answer_target(&state, &card(&state), |_| false), None);
        assert_eq!(answer_target(&state, &card(&state), |_| true), Some(Answer::Agent("writer".into())));
        add(
            &mut state,
            Event::Question {
                files: Vec::new(),
                summary: String::new(),
                about: None,
                id: "tone".into(),
                text: "Tone?".into(),
                options: vec![],
            },
        );
        assert_eq!(answer_target(&state, &card(&state), |_| false), Some(Answer::Idea("docs".into(), "tone".into())));
    }

    #[test]
    fn a_checked_idea_stays_in_working_while_its_agent_checks_it() {
        let mut state = Workspace::new("Test");
        state.nucleus.ideas = vec![Idea {
            id: "docs".into(),
            tab: Some("writer".into()),
            status: Planned::Blocked,
            check: Some(crate::persist::Check::Pending),
            ..Default::default()
        }];
        let blocker = Event::Blocker { summary: String::new(), id: "access".into(), text: "Access".into() };
        record(&mut state.nucleus.ideas, "docs", Actor::Nucleus, blocker).unwrap();
        let checking = cards(&state, |_| Status::Working);
        assert_eq!((checking[0].column, checking[0].attention.is_some()), (Column::Working, false));
        assert_eq!(cards(&state, |_| Status::Failed)[0].column, Column::NeedsYou);
        let stopped = cards(&state, |_| Status::Idle);
        assert_eq!((stopped[0].column, stopped[0].attention.is_some()), (Column::NeedsYou, true));
        assert_eq!(cards(&state, |_| Status::Waiting)[0].column, Column::NeedsYou);
    }

    #[test]
    fn column_menus_fold_done_and_reset_widths() {
        use crate::nucleus_menu::labels;
        assert_eq!(labels(&column_menu(Column::Done, true, false)), ["Fold Done", "-", "Reset Column Widths"]);
        assert_eq!(labels(&column_menu(Column::Done, false, false)), ["Expand Done", "-", "Reset Column Widths"]);
        assert_eq!(labels(&column_menu(Column::Todo, true, false)), ["Reset Column Widths"]);
    }

    #[test]
    fn child_ideas_count_family_progress_and_open_decisions_once() {
        let mut state = Workspace::new("Test");
        state.nucleus.notes = vec![note("release", "")];
        state.nucleus.ideas = vec![
            Idea { id: "ship".into(), note: Some("release".into()), tab: Some("lead".into()), ..Default::default() },
            Idea { id: "docs".into(), tab: Some("writer".into()), parent: Some("ship".into()), ..Default::default() },
        ];
        let add = |state: &mut Workspace, event| {
            record(&mut state.nucleus.ideas, "docs", Actor::Tab("writer".into()), event).unwrap();
        };
        add(&mut state, Event::Step { summary: String::new(), id: "publish".into(), text: "Publish".into() });
        add(&mut state, Event::Done { step: "publish".into() });
        let visible = cards(&state, |_| Status::Idle);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].progress, (1, 2));
        add(&mut state, Event::Blocker { summary: String::new(), id: "access".into(), text: "Access".into() });
        let blocked = cards(&state, |_| Status::Idle);
        assert_eq!(blocked[0].attention.as_ref().unwrap().text, "Access");
        let waiting = cards(&state, |id| if id == "lead" { Status::Waiting } else { Status::Idle });
        assert_eq!(waiting[0].tab.as_deref(), Some("lead"));
        assert_eq!(waiting[0].attention.as_ref().unwrap().agent.as_deref(), Some("lead"));
        assert_eq!(waiting[0].more, 1);
        assert_eq!(cards(&state, |_| Status::Review)[0].column, Column::NeedsYou);
        add(&mut state, Event::Unblocked { blocker: "access".into() });
        add(
            &mut state,
            Event::Question {
                files: Vec::new(),
                summary: String::new(),
                about: None,
                id: "confirm".into(),
                text: "Ready?".into(),
                options: vec![],
            },
        );
        let visible = cards(&state, |_| Status::Idle);
        assert_eq!(visible[0].column, Column::NeedsYou);
        assert_eq!(visible[0].tab.as_deref(), Some("writer"));
        let question = visible[0].attention.as_ref().unwrap();
        assert_eq!((question.owner.as_str(), question.text.as_str()), ("docs", "Ready?"));
        assert_eq!(visible[0].tabs, ["lead", "writer"]);
        assert_eq!(visible[0].family(&state).len(), 2);
        assert_eq!(visible[0].chat_note(), "release");
    }

    #[test]
    fn board_and_note_panel_list_the_same_ideas() {
        let mut state = planned(
            vec![
                note("plan", "## Working\n- [ ] Theme @theme\n## To Do\n- [ ] Docs\n- [x] Old"),
                note("theme", "- [ ] Read\n- [ ] Test"),
                Note { tab: Some("agent".into()), ..note("task", "") },
            ],
            &["agent"],
        );
        state.nucleus.notes.push(note("banner", ""));
        let mut banner = Idea { id: "banner".into(), ..Default::default() };
        crate::ideas::ensure_note(&mut state.nucleus.notes, &mut banner);
        state.nucleus.ideas.push(banner);
        let listed: Vec<String> = panel(&state).into_iter().map(|(id, _)| id).collect();
        assert_eq!(listed, board(&state));
        assert_eq!(listed, ["theme", "docs", "old", "task", "banner"]);
    }

    #[test]
    fn removing_every_note_keeps_the_board() {
        let mut state = planned(
            vec![
                note("plan", "- [ ] Theme @theme\n- [ ] Docs"),
                note("theme", "- [ ] Read"),
                Note { tab: Some("agent".into()), ..note("task", "") },
            ],
            &["agent"],
        );
        assert_eq!(board(&state).len(), 3);
        let names: Vec<String> = state.nucleus.notes.iter().map(|note| note.name.clone()).collect();
        for name in names {
            let nucleus = &mut state.nucleus;
            crate::ideas::remove_note(&mut nucleus.notes, &mut nucleus.ideas, &name);
        }
        assert_eq!(board(&state).len(), 3);
        assert!(
            state.nucleus.notes.is_empty()
                && state.nucleus.ideas.iter().all(|idea| idea.hidden || idea.parent.is_some())
        );
    }

    #[test]
    fn removing_an_idea_removes_it_everywhere() {
        let mut state = planned(vec![note("plan", "- [ ] Theme @theme\n- [ ] Docs"), note("theme", "- [ ] Read")], &[]);
        let nucleus = &mut state.nucleus;
        assert!(crate::ideas::remove(&mut nucleus.notes, &mut nucleus.ideas, "theme"));
        assert_eq!(board(&state), ["docs"]);
        assert_eq!(panel(&state), [("docs".to_string(), Planned::Todo)]);
        assert!(!state.nucleus.notes.iter().any(|note| note.name == "theme"));
        assert!(!state.nucleus.ideas.iter().any(|idea| idea.title() == "Read"));
    }

    #[test]
    fn a_move_or_check_shows_in_both_views() {
        let mut state = planned(vec![note("plan", "- [ ] Docs\n- [ ] Theme")], &[]);
        let column = |state: &Workspace| cards(state, |_| Status::Idle)[0].column;
        for (status, expected) in [
            (Planned::Working, Column::Working),
            (Planned::Blocked, Column::NeedsYou),
            (Planned::Review, Column::Review),
            (Planned::Done, Column::Done),
            (Planned::Todo, Column::Todo),
        ] {
            set(&mut state, "Docs", status);
            assert_eq!(column(&state), expected);
            assert_eq!(panel(&state)[0], ("docs".to_string(), status));
        }
        let idea = state.nucleus.ideas.iter_mut().find(|idea| idea.id == "docs").unwrap();
        crate::ideas::pick(idea, crate::ideas::Pick::Check, false);
        assert_eq!(column(&state), Column::Done);
        assert_eq!(panel(&state)[0].1, Planned::Done);
    }
    #[test]
    fn work_moved_to_todo_keeps_its_question_until_it_changes() {
        let mut state = Workspace::new("Test");
        state.nucleus.ideas.push(Idea { id: "docs".into(), tab: Some("writer".into()), ..Default::default() });
        record(
            &mut state.nucleus.ideas,
            "docs",
            Actor::Tab("writer".into()),
            Event::Question {
                files: Vec::new(),
                summary: String::new(),
                about: None,
                id: "tone".into(),
                text: "Which tone?".into(),
                options: vec!["Formal".into()],
            },
        )
        .unwrap();
        let card = |state: &Workspace| cards(state, |_| Status::Waiting).remove(0);
        assert_eq!(card(&state).column, Column::NeedsYou);
        crate::ideas::park(&mut state.nucleus.ideas[0]);
        let parked = card(&state);
        assert_eq!(parked.column, Column::Todo);
        assert!(parked.parked);
        assert_eq!(parked.attention.unwrap().text, "Which tone?");
        assert_eq!(state.nucleus.ideas[0].pending().len(), 1);
        crate::ideas::set_status(&mut state.nucleus.ideas[0], Planned::Working);
        assert_eq!(card(&state).column, Column::NeedsYou);
    }
}
