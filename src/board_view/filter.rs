use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Bounds, Context, Div, Entity, Focusable, InteractiveElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, px,
};

use super::{Card, Column};
use crate::ideas::Idea;
use crate::palette::{Item, Palette};
use crate::store::{Project, Workspace};
use crate::text_input::{InputEvent, SelectAll, TextInput};
use crate::theme::Theme;
use crate::window::WorkspaceView;
use crate::{icons, note_ui, ui};

type Picked = BTreeSet<Option<String>>;

pub(crate) struct Filter {
    input: Entity<TextInput>,
    picked: Rc<RefCell<Picked>>,
    pub(super) folded: bool,
    seen: String,
    spot: Rc<Cell<Bounds<Pixels>>>,
}

impl Filter {
    pub(super) fn new(input: Entity<TextInput>) -> Self {
        Self { input, picked: Default::default(), folded: false, seen: String::new(), spot: Default::default() }
    }

    pub(super) fn query(&self, cx: &App) -> String {
        self.input.read(cx).text.trim().to_string()
    }

    pub(super) fn active(&self, cx: &App) -> bool {
        !self.query(cx).is_empty() || !self.picked.borrow().is_empty()
    }

    pub(super) fn key(&mut self, cx: &App) -> String {
        let key = format!("{}\n{:?}", self.query(cx), self.picked.borrow());
        if key != self.seen {
            self.seen = key.clone();
            self.folded = false;
        }
        key
    }

    pub(super) fn keeps(&self, state: &Workspace, card: &Card, query: &str) -> bool {
        keeps(&self.picked.borrow(), state, card, query)
    }

    fn clear(&self, cx: &mut App) {
        self.picked.borrow_mut().clear();
        self.input.update(cx, |input, cx| input.clear(cx));
    }
}

fn suffix(idea: &Idea) -> Option<&str> {
    let (_, name) = idea.title().rsplit_once(" · ")?;
    Some(name.trim()).filter(|name| !name.is_empty())
}

pub(super) fn own_project(state: &Workspace, idea: &Idea) -> Option<String> {
    let live = idea.tab.as_deref().and_then(|tab| state.project_of(tab)).filter(|project| !project.is_scratch());
    let saved = || {
        let path = idea.project.as_ref()?;
        let open = state.projects.iter().find(|project| &project.path == path);
        Some(open.map_or_else(|| Project::new(path.clone()).display_name(), Project::display_name))
    };
    let named = || {
        let name = suffix(idea)?;
        let open = state.projects.iter().map(Project::display_name).find(|known| known.eq_ignore_ascii_case(name));
        Some(open.unwrap_or_else(|| name.to_owned()))
    };
    live.map(Project::display_name).or_else(saved).or_else(named)
}

pub(super) fn keeps(picked: &Picked, state: &Workspace, card: &Card, query: &str) -> bool {
    let project = picked.is_empty()
        || if card.projects.is_empty() {
            picked.contains(&None)
        } else {
            card.projects.iter().any(|name| picked.contains(&Some(name.clone())))
        };
    project
        && (query.is_empty()
            || card.family(state).iter().any(|idea| {
                crate::sidebar::matches(query, &[idea.title(), &idea.text, &idea.summary])
                    || crate::sidebar::matches(query, &idea.results())
            }))
}

fn counts(state: &Workspace) -> (Vec<(String, usize)>, usize) {
    let ideas = &state.nucleus.ideas;
    let mut named = std::collections::BTreeMap::<String, usize>::new();
    let mut loose = 0;
    for root in crate::ideas::work(ideas) {
        let family = crate::ideas::family(ideas, root);
        let names: BTreeSet<String> = family.iter().filter_map(|idea| own_project(state, idea)).collect();
        loose += usize::from(names.is_empty());
        for name in names {
            *named.entry(name).or_default() += 1;
        }
    }
    (named.into_iter().collect(), loose)
}

fn label(picked: &Picked) -> String {
    let mut names = picked.iter().map(|name| name.as_deref().unwrap_or("No project"));
    match (names.next(), picked.len()) {
        (None, _) => "All projects".into(),
        (Some(name), 1) => name.into(),
        (Some(name), count) => format!("{name} +{}", count - 1),
    }
}

fn items(workspace: &str, picked: &Rc<RefCell<Picked>>, cx: &App) -> Vec<Item> {
    let Some(state) = crate::store::store(cx).read(cx).workspace(workspace) else { return Vec::new() };
    let (mut named, loose) = counts(state);
    let chosen = picked.borrow().clone();
    for name in chosen.iter().flatten() {
        if !named.iter().any(|(known, _)| known == name) {
            named.push((name.clone(), 0));
        }
    }
    let mark = |on: bool| if on { icons::CHECK } else { "" };
    let all = {
        let picked = picked.clone();
        let mut item = Item::new("All projects", move |_, _, cx| {
            picked.borrow_mut().clear();
            cx.notify();
        })
        .glyph(mark(chosen.is_empty()), None);
        item.stays = true;
        item
    };
    let choice = |key: Option<String>, count: usize| {
        let title = key.clone().unwrap_or_else(|| "No project".into());
        let toggle = {
            let (picked, key) = (picked.clone(), key.clone());
            move |_: &mut WorkspaceView, _: &mut Window, cx: &mut Context<WorkspaceView>| {
                let mut picked = picked.borrow_mut();
                if !picked.remove(&key) {
                    picked.insert(key.clone());
                }
                cx.notify();
            }
        };
        let only = {
            let (picked, key) = (picked.clone(), key.clone());
            move |_: &mut WorkspaceView, _: &mut Window, cx: &mut Context<WorkspaceView>| {
                *picked.borrow_mut() = BTreeSet::from([key.clone()]);
                cx.notify();
            }
        };
        let mut item = Item::new(title, toggle).glyph(mark(chosen.contains(&key)), None).detail(count.to_string());
        item.place = key.as_deref().and_then(|name| crate::uplink::mark::of_name(state, name, cx));
        item.alternate = Some(Rc::new(only));
        item.stays = true;
        item
    };
    let loose = (loose > 0 || chosen.contains(&None)).then(|| choice(None, loose));
    std::iter::once(all).chain(named.into_iter().map(|(name, count)| choice(Some(name), count))).chain(loose).collect()
}

fn open_projects(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let (workspace, picked) = (view.workspace.clone(), view.board.filter.picked.clone());
    let live = Rc::new(move |cx: &App| {
        let default = if cfg!(target_os = "macos") { icons::KEY_CMD } else { "ctrl" };
        let enter = icons::KEY_ENTER;
        let note = format!("{} choose {enter}  only this {default} {enter}", icons::CHECK);
        (items(&workspace, &picked, cx), SharedString::from(note))
    });
    let spot = view.board.filter.spot.get();
    let room = f32::from(window.viewport_size().width) - 16.0;
    let width = (crate::settings::here(cx).ui_font_size() * 28.0).min(room);
    let below = point((spot.right() - px(width)).max(px(8.0)), spot.bottom() + px(2.0));
    let palette = cx.new(|cx| Palette::picker("Projects", live, None, cx).dropdown(below, width));
    view.show_palette(palette, window, cx);
}

pub(crate) fn input_event(
    view: &mut WorkspaceView,
    event: &InputEvent,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    match event {
        InputEvent::Cancel => {
            let filter = &view.board.filter;
            if !filter.query(cx).is_empty() {
                filter.input.update(cx, |input, cx| input.clear(cx));
            } else if !filter.picked.borrow().is_empty() {
                filter.picked.borrow_mut().clear();
            } else {
                window.focus(&view.board.focus, cx);
            }
        }
        InputEvent::Submit | InputEvent::Down => {
            view.board.selected = None;
            window.focus(&view.board.focus, cx);
        }
        InputEvent::NextField => open_projects(view, window, cx),
        _ => {}
    }
    cx.notify();
}

pub(super) fn focus(view: &WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let input = view.board.filter.input.clone();
    window.focus(&input.focus_handle(cx), cx);
    input.update(cx, |input, cx| input.select_all(&SelectAll, window, cx));
}

pub(super) fn escape(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> bool {
    let active = view.board.filter.active(cx);
    if active {
        view.board.filter.clear(cx);
        cx.notify();
    }
    active
}

pub(super) struct Tally {
    pub shown: usize,
    pub total: usize,
    pub hidden_needs: usize,
}

pub(super) fn tally(shown: &[Card], hidden: &[Card]) -> Tally {
    Tally {
        shown: shown.len(),
        total: shown.len() + hidden.len(),
        hidden_needs: hidden.iter().filter(|card| card.column == Column::NeedsYou).count(),
    }
}

pub(super) fn row(view: &WorkspaceView, tally: &Tally, theme: &Theme, cx: &Context<WorkspaceView>) -> Div {
    let filter = &view.board.filter;
    let active = filter.active(cx);
    let picked = !filter.picked.borrow().is_empty();
    let spot = filter.spot.clone();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(note_ui::PAD))
        .py(px(3.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().text_color(if active { theme.accent } else { theme.faint }).child(icons::SEARCH))
        .child(div().flex_1().min_w(px(60.0)).child(filter.input.clone()))
        .when(active, |row| {
            let count = match tally.shown {
                0 => "No tasks match".to_string(),
                shown => format!("{shown} of {}", tally.total),
            };
            row.child(div().flex_none().text_color(theme.muted).child(count))
        })
        .when(active, |row| {
            let needs = match tally.hidden_needs {
                0 => None,
                1 => Some("1 hidden needs you".to_string()),
                count => Some(format!("{count} hidden need you")),
            };
            row.child(
                div()
                    .id("board-filter-clear")
                    .flex_none()
                    .flex()
                    .gap(px(8.0))
                    .px(px(4.0))
                    .cursor_pointer()
                    .text_color(theme.muted)
                    .hover(|style| style.bg(theme.hover).text_color(theme.text))
                    .tooltip(ui::tooltip("Clear filters"))
                    .children(needs.map(|needs| div().text_color(theme.orange).child(needs)))
                    .child(icons::CLOSE)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.board.filter.clear(cx);
                        cx.notify();
                    })),
            )
        })
        .child(
            div()
                .id("board-projects")
                .relative()
                .flex()
                .flex_none()
                .max_w(gpui::relative(0.35))
                .items_center()
                .gap(px(6.0))
                .px(px(6.0))
                .cursor_pointer()
                .when(picked, |button| button.bg(theme.accent).text_color(theme.on_accent))
                .when(!picked, |button| {
                    button.text_color(theme.muted).hover(|style| style.bg(theme.hover).text_color(theme.text))
                })
                .child(div().flex_none().child(icons::FOLDER))
                .child(div().min_w_0().truncate().child(label(&filter.picked.borrow())))
                .child(div().flex_none().child(icons::CHEVRON_DOWN))
                .child(
                    canvas(move |bounds, _, _| spot.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .on_click(cx.listener(|view, _, window, cx| open_projects(view, window, cx))),
        )
}
