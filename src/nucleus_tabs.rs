use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::menu::{self, Item};
use crate::motion;
use crate::nucleus_menu::{self, NucleusMenu};
use crate::persist::View;
use crate::sidebar::DragPreview;
use crate::uplink::mark;
use crate::window::WorkspaceView;
use crate::{icons, nucleus, ui};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Chat,
    Board,
    Session(String),
    File(PathBuf, String),
    Diff(PathBuf, String),
    Project(PathBuf),
    View(View, PathBuf),
}

const PINNED: [Tab; 2] = [Tab::Chat, Tab::Board];

impl Tab {
    pub fn file(project: &Path, spec: &str) -> Self {
        let project = project.to_path_buf();
        let file = spec.to_string();
        if crate::file_view::spec_parts(spec).1.is_some() {
            Self::Diff(project, file)
        } else {
            Self::File(project, file)
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File(path, _) | Self::Diff(path, _) | Self::Project(path) | Self::View(_, path) => Some(path),
            Self::Chat | Self::Board | Self::Session(_) => None,
        }
    }

    pub fn closable(&self) -> bool {
        !PINNED.contains(self)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Tabs {
    active: Tab,
    open: Vec<Tab>,
}

impl Tabs {
    pub fn active(&self) -> &Tab {
        &self.active
    }

    pub fn open(&mut self, tab: Tab) {
        if tab.closable() && !self.open.contains(&tab) {
            self.open.push(tab.clone());
        }
        self.active = tab;
    }

    pub fn close(&mut self, tab: &Tab) {
        let Some(index) = self.open.iter().position(|open| open == tab) else { return };
        self.open.remove(index);
        if self.active == *tab {
            self.active = self.open.get(index).or_else(|| self.open.last()).cloned().unwrap_or_default();
        }
    }

    pub fn shift(&mut self, tab: &Tab, to: usize) {
        let Some(from) = self.open.iter().position(|open| open == tab) else { return };
        let tab = self.open.remove(from);
        self.open.insert(to.min(self.open.len()), tab);
    }

    pub fn step(&self, offset: isize) -> Tab {
        let mut tabs = PINNED.iter().chain(&self.open);
        let index = tabs.clone().position(|tab| tab == &self.active).unwrap_or_default();
        let next = (index as isize + offset).rem_euclid((PINNED.len() + self.open.len()) as isize);
        tabs.nth(next as usize).cloned().unwrap_or_default()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.open.iter().position(|tab| *tab == self.active)
    }
}

struct DraggedOpenTab {
    tab: Tab,
    title: String,
    index: usize,
}

fn close_action(tab: &Tab) -> Option<Item> {
    if !tab.closable() {
        return None;
    }
    let close = tab.clone();
    let label = if matches!(tab, Tab::Session(_)) { "Close View" } else { "Close Tab" };
    Some(menu::action(label, move |view, window, cx| nucleus::close_tab(view, &close, window, cx)))
}

fn tab_menu(view: &WorkspaceView, tab: &Tab, cx: &App) -> Vec<Item> {
    let target = tab.clone();
    let select =
        |label| menu::action(label, move |view, window, cx| nucleus::select_tab(view, target.clone(), window, cx));
    let mut items = match tab {
        Tab::Chat => {
            let mut items = vec![select("Go to Chat")];
            if let Some(session) = nucleus::session(view, cx)
                && !session.read(cx).chat.messages.is_empty()
            {
                items.push(menu::action("Copy Conversation as Markdown", move |_, _, cx| {
                    crate::nucleus_view::copy_conversation(&session, cx);
                }));
            }
            let off = view.state(cx).is_some_and(|state| nucleus::is_off(state, cx));
            if !nucleus::watch_only(view, cx) {
                items.push(Item::Separator);
                let label = if off { "Turn On Nucleus" } else { "Turn Off Nucleus" };
                items.push(menu::command(label, "turn_nucleus_on_or_off", cx));
            }
            if !off && !nucleus::watch_only(view, cx) {
                items.push(menu::command("New Conversation", "new_nucleus_conversation", cx));
                if view.state(cx).is_some_and(|state| !state.nucleus.earlier.is_empty()) {
                    items.push(menu::offered(view, "Previous Conversation", "previous_nucleus_conversation", cx));
                }
                items.push(menu::command("Restart Nucleus", "restart_nucleus", cx));
                items.push(menu::command("Choose Agent…", "choose_nucleus_agent", cx));
            }
            items
        }
        Tab::Board => vec![
            select("Go to Board"),
            menu::command("Go to Chat", "toggle_nucleus", cx),
            menu::action("Show Agents", |view, window, cx| nucleus::open_view(view, View::Agents, window, cx)),
            menu::action("Show Projects", |view, window, cx| nucleus::open_view(view, View::Projects, window, cx)),
        ],
        Tab::Session(id) => crate::nucleus_actions::session_menu(view, id, true, cx),
        Tab::File(project, file) | Tab::Diff(project, file) => {
            let (path, _) = crate::file_view::spec_parts(file);
            let mut items = Vec::new();
            if matches!(tab, Tab::Diff(..)) {
                items.push(select("Select Tab"));
            }
            items.extend(crate::file_view::mode_item(view, project, file, cx));
            items.extend(nucleus_menu::file(view, project, path, false, cx));
            items
        }
        Tab::Project(project) => nucleus_menu::project(view, project, cx),
        Tab::View(_, path) => {
            let mut items = vec![select("Select Tab")];
            items.extend(nucleus_menu::project(view, path, cx));
            items
        }
    };
    if let Some(close) = close_action(tab) {
        if !items.is_empty() {
            items.push(Item::Separator);
        }
        items.push(close);
    }
    items
}

pub fn render(view: &WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let Some(tabs) = view.state(cx).map(|state| state.nucleus.tabs.clone()) else { return div().into_any_element() };
    let theme = ui::theme(cx);
    let accent = theme.accent;
    let tab_button = |tab: &Tab, index: Option<usize>, cx: &mut Context<WorkspaceView>| {
        let (glyph, color, title) = match tab {
            Tab::Chat => (icons::NUCLEUS, theme.muted, "Chat".into()),
            Tab::Board => match crate::board_view::needing_user(view, cx) {
                0 => (icons::PLAN, theme.muted, "Board".into()),
                count => (icons::PLAN, theme.orange, format!("Board {count}")),
            },
            Tab::Session(id) => {
                view.store(cx).session(id).map_or((icons::TERMINAL, theme.muted, id.clone()), |session| {
                    let session = session.read(cx);
                    let (glyph, color) = crate::sidebar::tab_glyph(session);
                    (glyph, color.map_or(theme.muted, |color| color.color(theme.dark)), session.display_title())
                })
            }
            Tab::File(_, file) => {
                let name = filename(file);
                let (glyph, color) = icons::file(name);
                (glyph, color.color(theme.dark), name.into())
            }
            Tab::Diff(_, file) => (icons::CHANGES, theme.muted, format!("{} diff", filename(file))),
            Tab::Project(path) => (
                icons::FOLDER,
                theme.muted,
                view.state(cx)
                    .and_then(|state| state.project(path))
                    .map(|project| project.display_name())
                    .unwrap_or_default(),
            ),
            Tab::View(View::Commits, _) => (icons::COMMIT, theme.muted, "Commits".into()),
            Tab::View(kind, _) => (kind.glyph(), theme.muted, kind.title().into()),
        };
        let active = tab == tabs.active();
        let place = view.state(cx).and_then(|state| match tab {
            Tab::Session(id) => mark::of_session(state, view.store(cx).session(id)?.read(cx), cx),
            _ => mark::of_path(state, tab.path()?, cx),
        });
        let place = place
            .map(|place| place.icon(format!("nucleus-tab-place-{tab:?}"), active.then_some(theme.on_accent), &theme));
        let (close, middle) = (tab.clone(), tab.clone());
        let target = tab.clone();
        let menu_tab = tab.clone();
        let edge = if active { theme.text } else { accent };
        let dragged = index.map(|index| (index, DraggedOpenTab { tab: tab.clone(), title: title.clone(), index }));
        ui::tab(
            SharedString::from(format!("nucleus-tab-{tab:?}")),
            (glyph, color),
            div().max_w(px(180.0)).truncate().child(title),
            active,
            true,
            &theme,
        )
        .children(place)
        .nucleus_menu(move |view, cx| tab_menu(view, &menu_tab, cx))
        .on_click(cx.listener(move |view, _, window, cx| nucleus::select_tab(view, target.clone(), window, cx)))
        .when_some(dragged, |this, (index, dragged)| {
            this.on_drag(dragged, |drag: &DraggedOpenTab, _, _, cx| cx.new(|_| DragPreview(drag.title.clone())))
                .drag_over::<DraggedOpenTab>(move |style, drag, _, _| match drag.index.cmp(&index) {
                    Ordering::Less => style.border_l_0().pl(px(9.0)).border_r_2().pr(px(6.0)).border_color(edge),
                    Ordering::Equal => style,
                    Ordering::Greater => style.border_l_2().pl(px(7.0)).border_color(edge),
                })
                .on_drop(cx.listener(move |view, drag: &DraggedOpenTab, _, cx| {
                    nucleus::shift_tab(view, &drag.tab, index, cx);
                }))
        })
        .when(tab.closable(), |this| {
            let dirty = match tab {
                Tab::File(project, file) => crate::file_view::is_dirty(view, project, file, cx),
                _ => false,
            };
            this.child(ui::tab_close("close", active, dirty, &theme).on_click(cx.listener(
                move |view, _, window, cx| {
                    cx.stop_propagation();
                    nucleus::close_tab(view, &close, window, cx);
                },
            )))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |view, _, window, cx| {
                    window.prevent_default();
                    nucleus::close_tab(view, &middle, window, cx)
                }),
            )
        })
    };
    let keys = tabs.open.iter().map(|tab| format!("{tab:?}").into()).collect();
    let list = motion::strip("nucleus-open-tabs-list", keys, window, cx);
    let open =
        tabs.open.iter().enumerate().map(|(index, tab)| list.item(index, px(0.0), tab_button(tab, Some(index), cx)));
    let open = open.collect::<Vec<_>>();
    let (last, hover) = (open.len(), theme.hover);
    ui::tab_strip("nucleus-tabs", cx)
        .drag_over::<DraggedOpenTab>(move |style, _, _, _| style.bg(hover))
        .on_drop(cx.listener(move |view, drag: &DraggedOpenTab, _, cx| {
            nucleus::shift_tab(view, &drag.tab, last, cx);
        }))
        .child(
            div()
                .id("nucleus-pinned-tabs")
                .flex()
                .flex_none()
                .children(PINNED.iter().map(|tab| tab_button(tab, None, cx)))
                .drag_over::<DraggedOpenTab>(move |style, _, _, _| style.border_r_2().border_color(accent))
                .on_drop(cx.listener(|view, drag: &DraggedOpenTab, _, cx| {
                    nucleus::shift_tab(view, &drag.tab, 0, cx);
                })),
        )
        .child(
            div()
                .id("nucleus-open-tabs")
                .flex()
                .min_w_0()
                .track_scroll(&view.nucleus_strip)
                .overflow_x_scroll()
                .child(list.mark())
                .children(open),
        )
        .into_any_element()
}

fn filename(file: &str) -> &str {
    let (path, _) = crate::file_view::spec_parts(file);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_menu_only_dismisses_secondary_views() {
        let label = |tab: Tab| match close_action(&tab) {
            Some(Item::Action { label, .. }) => Some(label.to_string()),
            _ => None,
        };
        assert_eq!(label(Tab::Chat), None);
        assert_eq!(label(Tab::Board), None);
        assert_eq!(label(Tab::Session("agent".into())).as_deref(), Some("Close View"));
        assert_eq!(label(Tab::Project("project".into())).as_deref(), Some("Close Tab"));
    }

    #[test]
    fn chat_and_board_are_pinned_and_secondary_tabs_keep_open_order() {
        let mut tabs = Tabs::default();
        let agent = Tab::Session("agent".into());
        let file = Tab::file(Path::new("/repo"), "lib.rs");
        assert_eq!(tabs.active(), &Tab::Chat);
        assert!(!Tab::Chat.closable());
        tabs.close(&Tab::Chat);
        assert_eq!(tabs.step(1), Tab::Board);
        assert_eq!(tabs.step(-1), Tab::Board);
        assert!(!Tab::Board.closable());
        tabs.open(Tab::Board);
        tabs.close(&Tab::Board);
        assert_eq!(tabs.active(), &Tab::Board);
        assert_eq!(tabs.step(1), Tab::Chat);
        assert_eq!(tabs.step(-1), Tab::Chat);
        tabs.open(agent.clone());
        tabs.open(file.clone());
        tabs.open(agent.clone());
        assert_eq!(tabs.open, [agent.clone(), file.clone()]);
        assert_eq!(tabs.step(-1), Tab::Board);
        assert_eq!(tabs.step(1), file);
        tabs.close(&file);
        assert_eq!(tabs.active(), &agent);
        tabs.close(&agent);
        assert_eq!(tabs.active(), &Tab::Chat);
    }

    #[test]
    fn a_moved_tab_takes_the_place_it_is_dropped_on_and_stays_selected() {
        let mut tabs = Tabs::default();
        let [a, b, c] = ["a", "b", "c"].map(|id| Tab::Session(id.into()));
        for tab in [&a, &b, &c] {
            tabs.open(tab.clone());
        }
        tabs.shift(&a, 1);
        assert_eq!(tabs.open, [b.clone(), a.clone(), c.clone()]);
        tabs.shift(&c, 0);
        assert_eq!(tabs.open, [c.clone(), b.clone(), a.clone()]);
        tabs.shift(&c, 3);
        assert_eq!(tabs.open, [b.clone(), a.clone(), c.clone()]);
        tabs.shift(&b, 0);
        tabs.shift(&Tab::Chat, 2);
        tabs.shift(&Tab::Session("gone".into()), 0);
        assert_eq!(tabs.open, [b, a.clone(), c.clone()]);
        assert_eq!(tabs.active(), &c);
        assert_eq!(tabs.step(-1), a);
    }

    #[test]
    fn file_routes_keep_project_and_revision_identity() {
        let mut tabs = Tabs::default();
        let file = Tab::file(Path::new("/repo"), "lib.rs");
        let diff = Tab::Diff("/repo".into(), "lib.rs".into());
        let commit = Tab::file(Path::new("/repo"), "lib.rs@@abc");
        let other = Tab::file(Path::new("/other"), "lib.rs");
        assert!(matches!(file, Tab::File(..)));
        assert!(matches!(commit, Tab::Diff(..)));
        for tab in [&file, &diff, &commit, &other, &file] {
            tabs.open(tab.clone());
        }
        assert_eq!(tabs.open, [file.clone(), diff.clone(), commit, other]);
        tabs.close(&file);
        assert_eq!(tabs.active(), &diff);
    }
}
