use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};

use crate::persist::View;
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

pub fn render(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let Some(tabs) = view.state(cx).map(|state| state.nucleus.tabs.clone()) else { return div().into_any_element() };
    let theme = ui::theme(cx);
    let tab_button = |tab: &Tab, cx: &mut Context<WorkspaceView>| {
        let (glyph, color, title) = match tab {
            Tab::Chat => (icons::NUCLEUS, theme.muted, "Chat".into()),
            Tab::Board => (icons::PLAN, theme.muted, "Board".into()),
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
        let close = tab.clone();
        let target = tab.clone();
        ui::tab(
            SharedString::from(format!("nucleus-tab-{tab:?}")),
            (glyph, color),
            div().max_w(px(180.0)).truncate().child(title),
            active,
            true,
            &theme,
        )
        .on_click(cx.listener(move |view, _, window, cx| nucleus::select_tab(view, target.clone(), window, cx)))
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
        })
    };
    let open = tabs.open.iter().map(|tab| tab_button(tab, cx)).collect::<Vec<_>>();
    ui::tab_strip("nucleus-tabs", cx)
        .children(PINNED.iter().map(|tab| tab_button(tab, cx)))
        .child(
            div()
                .id("nucleus-open-tabs")
                .flex()
                .min_w_0()
                .track_scroll(&view.nucleus_strip)
                .overflow_x_scroll()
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
