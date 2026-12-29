use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, ExternalPaths, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle,
    Window, div, px, uniform_list,
};

use serde::{Deserialize, Serialize};

use crate::actions::in_window;
use crate::backend::{Backend, Query};
use crate::file_ops::DraggedPath;
use crate::icons;
use crate::motion;
use crate::settings::{self, FileSettings};
use crate::store;
use crate::ui;
use crate::window::WorkspaceView;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
    pub letter: Option<char>,
    pub folder_new: Option<bool>,
    pub ignored: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Scan {
    entries: HashMap<String, Vec<Entry>>,
    letters: HashMap<String, char>,
    folders: HashMap<String, bool>,
    ignored: HashSet<String>,
}

pub fn read_dir(root: &Path, relative: &str, rules: &FileSettings) -> Vec<Entry> {
    let folder = if relative.is_empty() { root.to_path_buf() } else { root.join(relative) };
    let Ok(read) = std::fs::read_dir(folder) else { return Vec::new() };
    let hidden = crate::search::globs(&rules.hidden.join(",")).ok().flatten();
    let mut entries: Vec<Entry> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
            if hidden.as_ref().is_some_and(|hidden| hidden.is_match(&path).unwrap_or(false)) {
                return None;
            }
            let is_dir = entry.path().is_dir();
            Some(Entry { name, is_dir })
        })
        .collect();
    entries.sort_by(|a, b| {
        let kind = if rules.folders_first { b.is_dir.cmp(&a.is_dir) } else { std::cmp::Ordering::Equal };
        kind.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

pub fn list(root: &Path, expanded: &BTreeSet<String>, rules: &FileSettings) -> HashMap<String, Vec<Entry>> {
    let mut entries = HashMap::new();
    entries.insert(String::new(), read_dir(root, "", rules));
    for folder in expanded {
        entries.insert(folder.clone(), read_dir(root, folder, rules));
    }
    entries
}

pub fn decorations(root: &Path) -> Scan {
    let mut result = Scan::default();
    let Some(tree) = crate::git::tree_status(root) else { return result };
    for (path, status, staged) in tree.changes {
        let letter = result.letters.entry(path.clone()).or_insert(status);
        if !staged {
            *letter = status;
        }
        let is_new = matches!(status, 'U' | 'A');
        let mut parent = path.as_str();
        while let Some((folder, _)) = parent.rsplit_once('/') {
            let current = result.folders.entry(folder.to_string()).or_insert(is_new);
            *current = *current && is_new;
            parent = folder;
        }
    }
    result.ignored = tree.ignored.into_iter().collect();
    result
}

fn build_rows(scan: &Scan, expanded: &BTreeSet<String>, show_ignored: bool) -> Vec<TreeRow> {
    fn walk(
        scan: &Scan,
        expanded: &BTreeSet<String>,
        folder: &str,
        depth: usize,
        ignored: bool,
        show_ignored: bool,
        rows: &mut Vec<TreeRow>,
    ) {
        let Some(entries) = scan.entries.get(folder) else { return };
        for entry in entries {
            let path = if folder.is_empty() { entry.name.clone() } else { format!("{folder}/{}", entry.name) };
            let is_ignored = ignored || scan.ignored.contains(&path);
            if is_ignored && !show_ignored {
                continue;
            }
            let is_expanded = entry.is_dir && expanded.contains(&path);
            rows.push(TreeRow {
                path: path.clone(),
                name: entry.name.clone(),
                depth,
                is_dir: entry.is_dir,
                expanded: is_expanded,
                letter: scan.letters.get(&path).copied(),
                folder_new: scan.folders.get(&path).copied(),
                ignored: is_ignored,
            });
            if is_expanded {
                walk(scan, expanded, &path, depth + 1, is_ignored, show_ignored, rows);
            }
        }
    }
    let mut rows = Vec::new();
    walk(scan, expanded, "", 0, false, show_ignored, &mut rows);
    rows
}

pub struct FilesPanel {
    workspace: String,
    root: PathBuf,
    remote: bool,
    revision: u64,
    scans: HashMap<PathBuf, Scan>,
    rows: Vec<TreeRow>,
    rules: FileSettings,
    listing: u64,
    decorating: bool,
    stale: bool,
    unfolded: Option<(String, Instant)>,
    wanted: Option<String>,
    scroll: UniformListScrollHandle,
}

impl FilesPanel {
    fn new(workspace: String, root: PathBuf, cx: &mut Context<Self>) -> Self {
        let store = store::store(cx);
        cx.observe(&store, |panel, store, cx| {
            let revision = store.read(cx).revision(&panel.root);
            if revision != panel.revision {
                panel.revision = revision;
                panel.reload(cx);
            }
        })
        .detach();
        cx.observe_global::<settings::Settings>(|panel, cx| {
            let rules = &settings::of(cx, &panel.workspace).files;
            if *rules != panel.rules {
                panel.rules = rules.clone();
                panel.rebuild(cx);
                panel.list(cx);
            }
        })
        .detach();
        let remote = Backend::of(&workspace, &root, cx).is_remote();
        let rules = settings::of(cx, &workspace).files.clone();
        let mut panel = FilesPanel {
            workspace,
            root,
            remote,
            revision: 0,
            scans: HashMap::new(),
            rows: Vec::new(),
            rules,
            listing: 0,
            decorating: false,
            stale: false,
            unfolded: None,
            wanted: None,
            scroll: UniformListScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn expanded(&self, cx: &App) -> BTreeSet<String> {
        store::store(cx)
            .read(cx)
            .workspace(&self.workspace)
            .and_then(|state| state.project(&self.root))
            .map(|project| project.expanded.clone())
            .unwrap_or_default()
    }

    fn set_root(&mut self, root: &Path, cx: &mut Context<Self>) {
        if self.root != root {
            self.root = root.to_path_buf();
            self.remote = Backend::of(&self.workspace, root, cx).is_remote();
            self.revision = store::store(cx).read(cx).revision(root);
            self.rebuild(cx);
            self.reload(cx);
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let expanded = self.expanded(cx);
        let shown = self.rules.show_ignored;
        self.rows = self.scans.get(&self.root).map(|scan| build_rows(scan, &expanded, shown)).unwrap_or_default();
        if let Some(row) = self.wanted.as_ref().and_then(|wanted| self.rows.iter().position(|row| row.path == *wanted))
        {
            self.scroll.scroll_to_item(row, ScrollStrategy::Top);
            self.wanted = None;
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.list(cx);
        self.decorate(cx);
    }

    fn list(&mut self, cx: &mut Context<Self>) {
        self.listing += 1;
        let listing = self.listing;
        let root = self.root.clone();
        let expanded = self.expanded(cx).into_iter().collect();
        let listed =
            Backend::of(&self.workspace, &root, cx).ask(Query::List { expanded, files: self.rules.clone() }, cx);
        cx.spawn(async move |this, cx| {
            let Some(entries) = listed.await else { return };
            let _ = this.update(cx, |panel, cx| {
                if panel.listing == listing {
                    panel.scans.entry(root).or_default().entries = entries;
                    panel.rebuild(cx);
                    if let Some(hidden) = panel.wanted.take().filter(|_| !panel.remote) {
                        open_outside(&panel.root.join(hidden), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn decorate(&mut self, cx: &mut Context<Self>) {
        if self.decorating {
            self.stale = true;
            return;
        }
        self.decorating = true;
        let root = self.root.clone();
        let decorated = Backend::of(&self.workspace, &root, cx).ask::<Scan>(Query::Decorations, cx);
        cx.spawn(async move |this, cx| {
            let answer = decorated.await;
            let _ = this.update(cx, |panel, cx| {
                panel.decorating = false;
                let Some(found) = answer else { return };
                let scan = panel.scans.entry(root.clone()).or_default();
                (scan.letters, scan.folders, scan.ignored) = (found.letters, found.folders, found.ignored);
                if panel.root == root {
                    panel.rebuild(cx);
                }
                if std::mem::take(&mut panel.stale) {
                    panel.decorate(cx);
                }
            });
        })
        .detach();
    }

    fn drop(&mut self, sources: Vec<PathBuf>, folder: String, cut: bool, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if self.remote {
            if let Some((key, project)) = crate::uplink::remote_actions::owner(&self.workspace, &root, cx) {
                crate::uplink::files::upload(key, &project, &folder, sources, &self.workspace, cx);
            }
            return;
        }
        in_window(&self.workspace, cx, move |_, window, cx| {
            crate::file_ops::transfer(&root, sources, &folder, cut, window, cx)
        });
    }

    fn take(&mut self, path: &Path, folder: String, cut: bool, cx: &mut Context<Self>) {
        if !self.remote && !crate::uplink::place::is_away(path) {
            return self.drop(vec![path.to_path_buf()], folder, cut, cx);
        }
        let (root, path) = (self.root.clone(), path.to_path_buf());
        in_window(&self.workspace, cx, move |view, _, cx| {
            crate::uplink::remote_actions::carry(view, &path, &root, &folder, cut, cx)
        });
    }

    #[cfg(test)]
    pub(crate) fn names(&self) -> Vec<String> {
        self.rows.iter().map(|row| row.path.clone()).collect()
    }

    fn unfold(&mut self, path: &str, cx: &mut Context<Self>) {
        let (workspace, root) = (self.workspace.clone(), self.root.clone());
        let parents = path.match_indices('/').map(|(at, _)| path[..at].to_string());
        let folders: Vec<String> = parents.chain([path.to_string()]).filter(|folder| !folder.is_empty()).collect();
        store::store(cx).update(cx, |store, _| {
            if let Some(project) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&root)) {
                project.expanded.extend(folders);
            }
        });
        self.unfolded = (!cx.reduce_motion()).then(|| (format!("{path}/"), Instant::now()));
        self.wanted = Some(path.to_string()).filter(|path| !path.is_empty());
        self.rebuild(cx);
        self.list(cx);
    }

    fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        let (workspace, root, path) = (self.workspace.clone(), self.root.clone(), path.to_string());
        let opened = (!cx.reduce_motion()).then(|| (format!("{path}/"), Instant::now()));
        self.unfolded = None;
        store::store(cx).update(cx, |store, _| {
            if let Some(project) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&root))
                && !project.expanded.remove(&path)
            {
                project.expanded.insert(path);
                self.unfolded = opened;
            }
        });
        self.rebuild(cx);
        self.list(cx);
    }
}

pub(crate) fn file_menu(
    view: &WorkspaceView,
    root: &Path,
    path: &str,
    is_dir: bool,
    cx: &App,
) -> Vec<crate::menu::Item> {
    if crate::uplink::remote_actions::is_away(view, root, cx) {
        crate::uplink::remote_actions::file_menu(view, root, path, is_dir, cx)
    } else {
        crate::file_ops::menu(root, path, is_dir, view, cx)
    }
}

fn parent(path: &str) -> String {
    path.rsplit_once('/').map(|(parent, _)| parent.to_string()).unwrap_or_default()
}

impl Render for FilesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.unfolded.as_ref().is_some_and(|(_, born)| born.elapsed() < motion::BASE) {
            window.request_animation_frame();
        }
        let count = self.rows.len();
        let absent = crate::uplink::computers::absent(&self.workspace, &self.root, cx);
        if let Some(reason) = absent.filter(|_| count == 0) {
            let theme = ui::theme(cx);
            return div().p(px(10.0)).text_color(theme.muted).child(reason).into_any_element();
        }
        let line = px(settings::here(cx).ui_line(1.7));
        uniform_list(
            "files-list",
            count,
            cx.processor(move |panel: &mut FilesPanel, range: std::ops::Range<usize>, _, cx| {
                let theme = ui::theme(cx);
                range
                    .map(|index| {
                        let row = panel.rows[index].clone();
                        let (glyph, color) = if row.is_dir {
                            (if row.expanded { icons::FOLDER_OPEN } else { icons::FOLDER }, theme.accent)
                        } else {
                            let (glyph, color) = icons::file(&row.name);
                            (glyph, color.color(theme.dark))
                        };
                        let text = match row.letter {
                            _ if row.ignored => theme.faint,
                            Some('M') => theme.yellow,
                            Some('D') => theme.red,
                            Some('A' | 'U') => theme.green,
                            _ => theme.text,
                        };
                        let right: Option<(SharedString, gpui::Hsla)> = match (row.letter, row.folder_new) {
                            (Some(letter), _) => Some((letter.to_string().into(), text)),
                            (None, Some(true)) => Some((icons::DOT.into(), theme.green)),
                            (None, Some(false)) => Some((icons::DOT.into(), theme.orange)),
                            _ => None,
                        };
                        let (click, menu_row) = (row.clone(), row.clone());
                        let folder = if row.is_dir { row.path.clone() } else { parent(&row.path) };
                        let (drop_folder, external_folder) = (folder.clone(), folder);
                        let path = crate::uplink::place::under(&panel.root, &row.path);
                        let dragged = DraggedPath { path, title: row.name.clone(), folder: row.is_dir };
                        let selection = theme.selection;
                        let target = row.is_dir;
                        let born = panel.unfolded.as_ref().filter(|(folder, _)| row.path.starts_with(folder.as_str()));
                        motion::born(div(), born.map(|(_, born)| *born), motion::BASE, px(0.0))
                            .id(("file-row", index))
                            .h(line)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .pl(px(8.0 + row.depth as f32 * 12.0))
                            .pr(px(8.0))
                            .text_color(text)
                            .hover(|style| style.bg(theme.hover))
                            .when(target, |this| {
                                this.drag_over::<DraggedPath>(move |style, _, _, _| style.bg(selection))
                                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(selection))
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(if row.ignored { theme.faint } else { color })
                                    .child(glyph),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
                            .when_some(right, |this, (label, color)| {
                                this.child(div().flex_none().text_color(color).child(label))
                            })
                            .on_drag(dragged, |drag: &DraggedPath, _, _, cx| {
                                cx.new(|_| crate::sidebar::DragPreview(drag.title.clone()))
                            })
                            .on_drop(cx.listener(move |panel, drag: &DraggedPath, window, cx| {
                                panel.take(&drag.path, drop_folder.clone(), !window.modifiers().alt, cx);
                            }))
                            .on_drop(cx.listener(move |panel, paths: &ExternalPaths, _, cx| {
                                panel.drop(paths.paths().to_vec(), external_folder.clone(), false, cx);
                            }))
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                if click.is_dir {
                                    panel.toggle(&click.path, cx);
                                } else {
                                    let (root, path) = (panel.root.clone(), click.path.clone());
                                    in_window(&panel.workspace, cx, move |view, window, cx| {
                                        crate::file_view::open_file(view, &root, &path, None, window, cx)
                                    });
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |panel, event: &gpui::MouseDownEvent, _, cx| {
                                    let (root, row, position) = (panel.root.clone(), menu_row.clone(), event.position);
                                    cx.stop_propagation();
                                    in_window(&panel.workspace, cx, move |view, _, cx| {
                                        let items = file_menu(view, &root, &row.path, row.is_dir, cx);
                                        view.open_menu(position, items, cx);
                                    });
                                }),
                            )
                            .into_any_element()
                    })
                    .collect::<Vec<AnyElement>>()
            }),
        )
        .size_full()
        .track_scroll(&self.scroll)
        .on_drop(cx.listener(|panel, drag: &DraggedPath, window, cx| {
            panel.take(&drag.path, String::new(), !window.modifiers().alt, cx);
        }))
        .on_drop(cx.listener(|panel, paths: &ExternalPaths, _, cx| {
            panel.drop(paths.paths().to_vec(), String::new(), false, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|panel, event: &gpui::MouseDownEvent, _, cx| {
                let (root, position) = (panel.root.clone(), event.position);
                in_window(&panel.workspace, cx, move |view, _, cx| {
                    let items = file_menu(view, &root, "", true, cx);
                    view.open_menu(position, items, cx);
                });
            }),
        )
        .into_any_element()
    }
}

fn open_outside(folder: &Path, cx: &App) {
    match folder.extension() {
        Some(_) => cx.reveal_path(folder),
        None => cx.open_with_system(folder),
    }
}

pub fn open(view: &mut WorkspaceView, folder: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let away = crate::uplink::remote_actions::owner(&view.workspace, folder, cx);
    let owner = match &away {
        Some((key, raw)) => crate::uplink::files::within(&state.projects, &crate::uplink::place::path(key, raw)),
        None => state
            .projects
            .iter()
            .filter(|project| !project.is_scratch() && folder.starts_with(&project.path))
            .max_by_key(|project| project.path.as_os_str().len())
            .map(|project| {
                let relative = folder.strip_prefix(&project.path).unwrap_or(folder);
                (project.path.clone(), relative.to_string_lossy().replace('\\', "/"))
            }),
    };
    let Some((root, relative)) = owner else {
        if away.is_none() {
            open_outside(folder, cx);
        }
        return;
    };
    if crate::nucleus::shown(view, cx) {
        let tab = crate::nucleus_tabs::Tab::View(crate::persist::View::Files, root.clone());
        crate::nucleus::select_tab(view, tab, window, cx);
    } else {
        if view.current_project_path(cx).as_ref() != Some(&root) {
            crate::actions::show_project(view, &root, window, cx);
        }
        crate::docks_view::show(crate::persist::View::Files, cx);
    }
    let panel = tree(view, &root, cx);
    panel.update(cx, |panel, cx| panel.unfold(&relative, cx));
}

pub fn panel(
    view: &mut WorkspaceView,
    path: &Path,
    _window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    tree(view, path, cx).into_any_element()
}

fn tree(view: &mut WorkspaceView, path: &Path, cx: &mut Context<WorkspaceView>) -> Entity<FilesPanel> {
    let entity: Entity<FilesPanel> = match view.panel.files.clone() {
        Some(entity) => entity,
        None => {
            let (workspace, root) = (view.workspace.clone(), path.to_path_buf());
            let entity = cx.new(|cx| FilesPanel::new(workspace, root, cx));
            view.panel.files = Some(entity.clone());
            entity
        }
    };
    let root = path.to_path_buf();
    entity.update(cx, |panel, cx| panel.set_root(&root, cx));
    entity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_names_and_orders_as_asked() {
        let root = std::env::temp_dir().join(format!("nucli-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("zed/.git")).unwrap();
        for name in ["a.log", "b.txt", ".DS_Store", "zed/c.log", "zed/d.txt"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        let names = |relative: &str, rules: &FileSettings| {
            read_dir(&root, relative, rules).into_iter().map(|entry| entry.name).collect::<Vec<_>>()
        };
        let usual = FileSettings::default();
        assert_eq!(names("", &usual), ["zed", "a.log", "b.txt"]);
        assert_eq!(names("zed", &usual), ["c.log", "d.txt"]);
        let own = FileSettings { hidden: vec!["*.log".into()], folders_first: false, ..usual };
        assert_eq!(names("", &own), [".DS_Store", "b.txt", "zed"]);
        assert_eq!(names("zed", &own), [".git", "d.txt"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builds_tree_rows() {
        let mut scan = Scan::default();
        scan.entries.insert(
            String::new(),
            vec![Entry { name: "src".into(), is_dir: true }, Entry { name: "a.txt".into(), is_dir: false }],
        );
        scan.entries.insert("src".into(), vec![Entry { name: "main.rs".into(), is_dir: false }]);
        scan.letters.insert("src/main.rs".into(), 'M');
        scan.folders.insert("src".into(), false);
        scan.ignored.insert("a.txt".into());
        let expanded = BTreeSet::from(["src".to_string()]);
        let rows = build_rows(&scan, &expanded, true);
        assert_eq!(build_rows(&scan, &expanded, false).len(), 2);
        assert_eq!(rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(), vec!["src", "src/main.rs", "a.txt"]);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[1].letter, Some('M'));
        assert_eq!(rows[0].folder_new, Some(false));
        assert!(rows[2].ignored);
        assert_eq!(build_rows(&scan, &BTreeSet::new(), true).len(), 2);
    }
}
