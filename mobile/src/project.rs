use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Action, Catalog, RemoteChange, RemoteCommit, RemoteEntry, Response};
use nucli_core::uplink::wire::Key;

use crate::agents::project_name;
use crate::device::age;
use crate::home::{Home, Pane, Panel, Screen};
use crate::link::State;
use crate::menus::delete_entry;
use crate::sheet::Sheet;
use crate::{haptic, ui};

const PANELS: [(Panel, &str); 4] =
    [(Panel::Tabs, "Tabs"), (Panel::Files, "Files"), (Panel::Changes, "Changes"), (Panel::Log, "Commits")];

pub fn status_color(status: &str, theme: &Theme) -> gpui::Hsla {
    match status {
        "M" => theme.yellow,
        "D" => theme.red,
        _ => theme.green,
    }
}

fn short(path: &str) -> String {
    let inside = ["/Users/", "/home/"].iter().find_map(|root| path.strip_prefix(root)?.split_once('/'));
    inside.map_or_else(|| path.to_string(), |(_, rest)| format!("~/{rest}"))
}

impl Home {
    pub fn project(
        &mut self,
        key: Key,
        project: &str,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link = self.link.read(cx);
        let control = link.control(&key);
        let offline = link.catalog(&key).is_none();
        let away = link.state(&key) == State::Offline;
        let catalog = link.catalog(&key).cloned().unwrap_or_default();
        let remote = catalog.projects.iter().find(|item| item.path == project);
        let scratch = remote.is_some_and(|item| item.name.is_empty());
        let name = if scratch { "Without a project".to_string() } else { project_name(&catalog, project) };
        let folder = self.pane.folder.clone();
        let deep = !folder.is_empty();
        let (title, detail) = if deep {
            (folder.rsplit('/').next().unwrap_or(&folder).to_string(), format!("{name}/{folder}"))
        } else {
            (name, short(project))
        };
        let (root, held) = (project.to_string(), folder.clone());
        let header = ui::bar(theme)
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(ui::headline(title, detail, theme))
            .when(!scratch && !away, |this| {
                let root = root.clone();
                this.child(
                    ui::button("search", icons::SEARCH, theme).on_click(
                        cx.listener(move |home, _, window, cx| home.open_search(key, root.clone(), window, cx)),
                    ),
                )
            })
            .when(control && !deep, |this| {
                let root = root.clone();
                this.child(
                    ui::button("create", icons::ADD, theme)
                        .on_click(cx.listener(move |home, _, _, cx| home.show_create(Some(root.clone()), cx))),
                )
            })
            .when(control && !scratch, |this| {
                this.child(ui::button("more", icons::ELLIPSIS, theme).on_click(cx.listener(move |home, _, _, cx| {
                    let sheet = if held.is_empty() {
                        home.project_menu(key, &root, cx)
                    } else {
                        home.folder_menu(key, &root, &held)
                    };
                    home.show(sheet, cx)
                })))
            });
        let running = catalog.tabs.iter().filter(|tab| tab.project == project).count();
        let mut segments = ui::segments(theme);
        for (panel, label) in PANELS {
            let path = project.to_string();
            let count = if panel == Panel::Tabs { running } else { 0 };
            segments = segments.child(ui::segment(label, label, count, panel == self.pane.panel, theme).on_click(
                cx.listener(move |home, _, _, cx| {
                    haptic::select();
                    home.open_pane(key, path.clone(), panel, String::new(), cx)
                }),
            ));
        }
        let mut list = div().flex().flex_col().pb(px(24.0)).children(self.notice_row(theme));
        if offline {
            list = list.child(ui::empty(icons::DISCONNECT, "The computer is offline", "", theme));
        } else {
            list = list.child(match &self.pane.data {
                _ if self.pane.panel == Panel::Tabs => self.tabs_pane(key, project, &catalog, control, theme, cx),
                None => self.loading(theme),
                Some(Response::Failed { reason }) => div().child(ui::hint(reason.clone(), theme).py(px(24.0))),
                Some(Response::Files { entries }) => self.files_pane(key, project, entries, control, theme, cx),
                Some(Response::Changes { branch, changes }) => {
                    self.changes_pane(key, project, branch, changes, control, theme, cx)
                }
                Some(Response::Log { commits }) => self.log_pane(key, project, commits, control, theme, cx),
                Some(_) => div(),
            });
        }
        let staged = match &self.pane.data {
            Some(Response::Changes { changes, .. }) if self.pane.panel == Panel::Changes => {
                changes.iter().filter(|change| change.staged).count()
            }
            _ => 0,
        };
        let strip = self.away_strip(key, theme, cx);
        let scroll = ui::scroll("project", &self.scroll).child(list).into_any_element();
        let commit = (control && staged > 0).then(|| self.commit_box(staged, theme, cx));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .children(strip)
            .when(!scratch && !deep, |this| this.child(segments))
            .child(self.pullable(key, scroll, theme, window, cx))
            .children(commit)
            .into_any_element()
    }

    pub fn notice_row(&self, theme: &Theme) -> Option<Div> {
        let notice = self.notice.as_ref()?;
        Some(div().px(px(16.0)).py(px(8.0)).text_color(theme.yellow).child(notice.clone()))
    }

    fn tabs_pane(
        &self,
        key: Key,
        project: &str,
        catalog: &Catalog,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let tabs: Vec<_> = catalog.tabs.iter().filter(|tab| tab.project == project).collect();
        let mut list = div().flex().flex_col();
        if tabs.is_empty() {
            let path = project.to_string();
            let empty =
                ui::empty(icons::AGENT, "Nothing runs here", "Agents and shells of this project show here.", theme);
            return list.child(empty.when(control, |this| {
                this.child(
                    ui::primary("first-tab", icons::ADD, "New tab", theme)
                        .mt(px(16.0))
                        .w(px(200.0))
                        .on_click(cx.listener(move |home, _, _, cx| home.show_create(Some(path.clone()), cx))),
                )
            }));
        }
        for tab in tabs {
            let detail = [tab.branch.clone(), tab.notice.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            list = list.child(self.tab_row(key, tab, detail, theme, cx));
        }
        list
    }

    fn files_pane(
        &self,
        key: Key,
        project: &str,
        entries: &[RemoteEntry],
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let pane: &Pane = &self.pane;
        let mut list = div().flex().flex_col();
        if entries.is_empty() {
            list = list.child(ui::empty(icons::FOLDER, "This folder is empty", "", theme));
        }
        for entry in entries {
            let path =
                if pane.folder.is_empty() { entry.name.clone() } else { format!("{}/{}", pane.folder, entry.name) };
            let (glyph, color) = if entry.folder {
                (icons::FOLDER, theme.accent)
            } else {
                let (glyph, color) = icons::file(&entry.name);
                (glyph, color.color(theme.dark))
            };
            let (folder, root) = (entry.folder, project.to_string());
            let held = (root.clone(), path.clone());
            let id = SharedString::from(format!("entry:{path}"));
            let delete = delete_entry(key, &root, &path);
            let row = ui::row(id.clone(), theme)
                .child(ui::mark(glyph, color))
                .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
                .when(folder, |this| this.child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT)))
                .on_click(cx.listener(move |home, _, window, cx| {
                    if folder {
                        home.open_folder(key, root.clone(), path.clone(), window, cx)
                    } else {
                        home.go(Screen::File { key, project: root.clone(), path: path.clone() }, window, cx)
                    }
                }))
                .when(control, |this| {
                    this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                        let sheet = home.entry_menu(key, &held.0, &held.1, folder);
                        home.show(sheet, cx)
                    })))
                });
            list = if control {
                list.child(self.swipeable(id, row, "Delete", delete, theme, cx))
            } else {
                list.child(row)
            };
        }
        if control {
            let (root, folder) = (project.to_string(), pane.folder.clone());
            list = list.child(
                ui::row("folder-menu", theme)
                    .text_color(theme.accent)
                    .child(ui::mark(icons::ADD, theme.accent))
                    .child("New file or folder")
                    .on_click(cx.listener(move |home, _, _, cx| {
                        let sheet = home.folder_menu(key, &root, &folder);
                        home.show(sheet, cx)
                    })),
            );
        }
        list
    }

    fn commit_box(&self, staged: usize, theme: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .flex()
            .items_end()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(div().flex_1().min_w_0().child(self.message.clone()))
            .child(
                ui::primary("commit", icons::CHECK, format!("Commit {staged}"), theme)
                    .flex_none()
                    .on_click(cx.listener(|home, _, _, cx| home.commit_staged(cx))),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn changes_pane(
        &self,
        key: Key,
        project: &str,
        branch: &str,
        changes: &[RemoteChange],
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let root = project.to_string();
        let mut list = div().flex().flex_col().child(
            ui::row("branch", theme)
                .child(ui::mark(icons::BRANCH, theme.accent))
                .child(div().flex_1().min_w_0().truncate().child(branch.to_string()))
                .when(control, |this| {
                    this.child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_DOWN))
                        .on_click(cx.listener(move |home, _, _, cx| home.branches(key, &root, cx)))
                }),
        );
        list = list.children(self.notes_row(key, project, theme, cx));
        if changes.is_empty() {
            list = list.child(ui::empty(icons::CHECK, "No changes", "Everything is committed.", theme));
        }
        for (staged, title) in [(true, "Staged"), (false, "Changes")] {
            let rows: Vec<_> = changes.iter().filter(|change| change.staged == staged).collect();
            if rows.is_empty() {
                continue;
            }
            let paths: Vec<String> = rows.iter().map(|change| change.path.clone()).collect();
            let mut heading = ui::group("", title, Some(rows.len()), theme.muted, theme);
            if control {
                let link = |id: SharedString, label: &'static str| {
                    div()
                        .id(id)
                        .flex_none()
                        .my(px(-7.0))
                        .py(px(7.0))
                        .pl(px(8.0))
                        .active(|style| style.text_color(theme.text))
                        .child(label)
                };
                if !staged {
                    let (root, paths) = (project.to_string(), paths.clone());
                    heading = heading.child(link("discard-all".into(), "Discard").text_color(theme.red).on_click(
                        cx.listener(move |home, _, _, cx| {
                            let (root, paths) = (root.clone(), paths.clone());
                            let detail = format!(
                                "Discard changes to {}? This cannot be undone. New files go to the trash.",
                                ui::count(paths.len(), "file")
                            );
                            let run = std::rc::Rc::new(
                                move |home: &mut Home, _: &mut gpui::Window, cx: &mut Context<Home>| {
                                    home.act(key, &root, Action::Discard { paths: paths.clone() }, cx)
                                },
                            );
                            let (title, button) = ("Discard changes?".into(), "Discard".into());
                            home.show(Sheet::Confirm { title, detail, button, run }, cx)
                        }),
                    ));
                }
                let root = project.to_string();
                let label = if staged { "Unstage all" } else { "Stage all" };
                heading = heading.child(
                    link(SharedString::from(format!("all-{title}")), label).text_color(theme.accent).on_click(
                        cx.listener(move |home, _, _, cx| {
                            haptic::press();
                            let paths = paths.clone();
                            let action = if staged { Action::Unstage { paths } } else { Action::Stage { paths } };
                            home.act(key, &root, action, cx)
                        }),
                    ),
                );
            }
            list = list.child(heading);
            for change in rows {
                list = list.child(self.change_row(key, project, change, None, theme, cx));
            }
        }
        list
    }

    fn log_pane(
        &self,
        key: Key,
        project: &str,
        commits: &[RemoteCommit],
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div().flex().flex_col();
        if commits.is_empty() {
            list = list.child(ui::empty(icons::COMMIT, "No commits yet", "", theme));
        }
        for commit in commits {
            let short: String = commit.hash.chars().take(7).collect();
            let (hash, root) = (commit.hash.clone(), project.to_string());
            let refs = commit
                .refs
                .iter()
                .map(|reference| reference.strip_prefix("remote: ").unwrap_or(reference))
                .collect::<Vec<_>>()
                .join(", ");
            let held = (project.to_string(), commit.clone());
            list = list.child(
                ui::row(SharedString::from(format!("commit:{}", commit.hash)), theme)
                    .child(ui::mark(icons::COMMIT, theme.faint))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .when(!refs.is_empty(), |this| {
                                this.child(div().truncate().text_size(ui::small()).text_color(theme.accent).child(refs))
                            })
                            .child(div().truncate().child(commit.subject.clone()))
                            .child(div().truncate().text_size(ui::small()).text_color(theme.faint).child(format!(
                                "{short} · {} · {}",
                                commit.author,
                                age(commit.time.max(0) as u64)
                            ))),
                    )
                    .on_click(cx.listener(move |home, _, window, cx| {
                        home.go(Screen::Commit { key, project: root.clone(), hash: hash.clone() }, window, cx)
                    }))
                    .when(control, |this| {
                        this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                            let sheet = home.commit_menu(key, &held.0, &held.1);
                            home.show(sheet, cx)
                        })))
                    }),
            );
        }
        list
    }

    pub fn pane_changes(&self) -> Vec<RemoteChange> {
        match (&self.view, &self.pane.data) {
            (Some(Response::Commit { changes, .. }), _) | (None, Some(Response::Changes { changes, .. })) => {
                changes.clone()
            }
            _ => Vec::new(),
        }
    }

    pub fn change_row(
        &self,
        key: Key,
        project: &str,
        change: &nucli_core::uplink::protocol::RemoteChange,
        commit: Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let (path, root) = (change.path.clone(), project.to_string());
        let control = self.link.read(cx).control(&key);
        let held = (project.to_string(), change.clone(), commit.clone());
        let quick = (project.to_string(), change.path.clone(), change.staged);
        let name = change.path.rsplit('/').next().unwrap_or(&change.path).to_string();
        let folder = change.path.strip_suffix(&name).unwrap_or("").trim_end_matches('/').to_string();
        ui::row(SharedString::from(format!("change:{}:{}:{}", change.staged, change.path, commit.is_some())), theme)
            .child(ui::mark(change.status.clone(), status_color(&change.status, theme)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(name))
                    .when(!folder.is_empty(), |this| {
                        this.child(div().truncate().text_size(ui::small()).text_color(theme.faint).child(folder))
                    }),
            )
            .child(ui::diff(change.added, change.removed, theme))
            .when(control && held.2.is_none(), |this| {
                this.child(
                    div()
                        .id(SharedString::from(format!("quick:{}:{}", quick.2, quick.1)))
                        .flex_none()
                        .size(px(44.0))
                        .mr(px(-12.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(ui::large())
                        .text_color(theme.accent)
                        .active(|style| style.bg(theme.selection))
                        .child(if quick.2 { icons::REMOVE } else { icons::ADD })
                        .on_click(cx.listener(move |home, _, _, cx| {
                            let paths = vec![quick.1.clone()];
                            let action = if quick.2 { Action::Unstage { paths } } else { Action::Stage { paths } };
                            cx.stop_propagation();
                            home.act(key, &quick.0, action, cx)
                        })),
                )
            })
            .on_click(cx.listener(move |home, _, window, cx| {
                let walk = home.pane_changes();
                home.go_diff((key, root.clone(), path.clone()), commit.clone(), walk, window, cx)
            }))
            .when(control, |this| {
                this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                    let (root, change, commit) = &held;
                    let sheet = match commit {
                        Some(hash) => home.commit_file_menu(key, root, hash, change),
                        None => home.change_menu(key, root, change),
                    };
                    home.show(sheet, cx)
                })))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_the_home_folder() {
        assert_eq!(short("/Users/mira/work/ferry"), "~/work/ferry");
        assert_eq!(short("/home/mira/ferry"), "~/ferry");
        assert_eq!(short("/srv/ferry"), "/srv/ferry");
        assert_eq!(short("C:\\work\\ferry"), "C:\\work\\ferry");
    }
}
