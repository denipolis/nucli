use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    PathPromptOptions, PromptLevel, SharedString, StatefulInteractiveElement, Styled, Task, Window, div, point, px,
};

use crate::editor::{Content, Editor, EditorEvent};
use crate::icons;
use crate::menu::{self, Item};
use crate::motion;
use crate::navigate::{self, Outcome};
use crate::nucleus_tabs::Tab;
use crate::palette::{self, Palette};
use crate::persist::Selected;
use crate::splits::{Direction, Rect, Zone};
use crate::splits_view::DropTarget;
use crate::store::{self, FilePlace};
use crate::ui;
use crate::window::WorkspaceView;
use nucli_core::page::{Place, place};

#[derive(Default)]
pub struct Files {
    pub open: HashMap<String, Entity<Editor>>,
    pub strips: HashMap<String, (gpui::ScrollHandle, Option<String>)>,
    pub window: Option<gpui::AnyWindowHandle>,
    pub back: Vec<Spot>,
    pub forward: Vec<Spot>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    project: PathBuf,
    file: String,
    line: usize,
    col: usize,
}

#[derive(Clone)]
pub struct DraggedFile {
    pub project: PathBuf,
    pub file: String,
    pub title: String,
}

impl DraggedFile {
    pub fn path(&self) -> PathBuf {
        let file = spec_parts(&self.file).0;
        match crate::uplink::place::split(&self.project) {
            Some((key, raw)) => crate::uplink::place::path(&key, &Path::new(raw).join(file).to_string_lossy()),
            None => self.project.join(file),
        }
    }
}

const COMMIT_MARK: &str = "@@";

pub fn spec(path: &str, commit: Option<&str>) -> String {
    match commit {
        Some(commit) => format!("{path}{COMMIT_MARK}{commit}"),
        None => path.to_string(),
    }
}

pub fn spec_parts(spec: &str) -> (&str, Option<&str>) {
    match spec.rsplit_once(COMMIT_MARK) {
        Some((path, commit)) => (path, Some(commit)),
        None => (spec, None),
    }
}

fn key(project: &Path, spec: &str) -> String {
    format!("{}\u{0}{spec}", project.display())
}

pub fn editor_for(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    cx: &mut Context<WorkspaceView>,
) -> Entity<Editor> {
    editor_in(view, project, file, false, cx)
}

fn editor_in(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    plain: bool,
    cx: &mut Context<WorkspaceView>,
) -> Entity<Editor> {
    let id = key(project, file);
    if let Some(editor) = view.files.open.get(&id) {
        return editor.clone();
    }
    let (path, commit) = spec_parts(file);
    let (root, path, commit) = (project.to_path_buf(), path.to_string(), commit.map(String::from));
    let language = view
        .state(cx)
        .and_then(|state| state.project(project))
        .and_then(|project| project.languages.get(file))
        .and_then(|name| crate::highlight::known_language(name));
    let backend = match Path::new(&path).starts_with(crate::paths::config_dir()) {
        true => crate::backend::Backend::Local(root.clone()),
        false => crate::backend::Backend::of(&view.workspace, &root, cx),
    };
    let editor = cx.new(|cx| Editor::new(root, path, commit, plain, language, backend, cx));
    cx.observe(&editor, |_, _, cx| cx.notify()).detach();
    cx.subscribe(&editor, |view, editor, event: &EditorEvent, cx| match event {
        EditorEvent::Menu(position) => {
            let items = editor_menu(view, &editor, cx);
            view.open_menu(*position, items, cx);
        }
        EditorEvent::Navigate { outcome, side, position } => {
            let (outcome, side, position) = (outcome.clone(), *side, *position);
            with_window(view, cx, move |view, window, cx| navigate(view, outcome, side, position, window, cx));
        }
        EditorEvent::References(word) => {
            let word = word.clone();
            with_window(view, cx, move |view, window, cx| references(view, word, None, window, cx));
        }
        EditorEvent::Open(url) => {
            let url = url.clone();
            with_window(view, cx, move |view, window, cx| follow(view, &editor, &url, window, cx));
        }
    })
    .detach();
    view.files.open.insert(id, editor.clone());
    editor
}

fn follow(
    view: &mut WorkspaceView,
    from: &Entity<Editor>,
    url: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Place::File { path, anchor } = place(url) else { return };
    let data = from.read(cx);
    let target = crate::editor::page::target(&data.project, data.full.parent().unwrap_or(Path::new("")), &path);
    if !data.backend.is_remote() && target.is_dir() {
        dir_picker(target, None, None, window, cx);
        return;
    }
    let anchor = anchor.unwrap_or_default();
    let line = anchor.strip_prefix('L').and_then(|line| line.split(['-', 'C']).next()?.parse().ok());
    push_spot(view, cx);
    open_path(view, &target, line, window, cx);
    if line.is_none()
        && !anchor.is_empty()
        && let Some(editor) = active_editor(view, cx)
    {
        editor.update(cx, |editor, cx| editor.show_heading(&anchor, cx));
    }
}

fn with_window(
    view: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
    run: impl FnOnce(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    let Some(handle) = view.files.window else { return };
    let this = cx.entity().downgrade();
    cx.defer(move |cx: &mut App| {
        let _ = handle.update(cx, |_, window, cx| {
            let _ = this.update(cx, |view, cx| run(view, window, cx));
        });
    });
}

fn current_spot(view: &WorkspaceView, cx: &App) -> Option<Spot> {
    let (project, file) = active_file(view, cx)?;
    let editor = view.files.open.get(&key(project, file))?;
    let (line, col) = editor.read(cx).spot();
    Some(Spot { project: project.to_path_buf(), file: file.to_string(), line, col })
}

pub fn push_spot(view: &mut WorkspaceView, cx: &App) {
    let Some(spot) = current_spot(view, cx) else { return };
    if view.files.back.last() != Some(&spot) {
        view.files.back.push(spot);
        if view.files.back.len() > 50 {
            view.files.back.remove(0);
        }
    }
    view.files.forward.clear();
}

fn open_spot(view: &mut WorkspaceView, spot: Spot, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    open_file(view, &spot.project, &spot.file, None, window, cx);
    let editor = editor_for(view, &spot.project, &spot.file, cx);
    editor.update(cx, |editor, cx| {
        editor.goto_text_line(spot.line, spot.col..spot.col);
        cx.notify();
    });
}

pub fn go_back(view: &mut WorkspaceView, forward: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let spot = if forward { view.files.forward.pop() } else { view.files.back.pop() };
    let Some(spot) = spot else { return };
    if let Some(current) = current_spot(view, cx) {
        if forward { view.files.back.push(current) } else { view.files.forward.push(current) }
    }
    open_spot(view, spot, window, cx);
}

fn relative_spec(project: &Path, path: &Path) -> String {
    use crate::uplink::place;
    let text = path.to_string_lossy();
    let inside = || text.strip_prefix(place::plain(project).as_str())?.strip_prefix(['/', '\\']);
    match path.strip_prefix(project) {
        Ok(relative) if !project.as_os_str().is_empty() => relative.to_string_lossy().replace('\\', "/"),
        _ if place::is_away(project) => inside().map(|file| file.replace('\\', "/")).unwrap_or_else(|| text.into()),
        _ => text.into_owned(),
    }
}

fn jump(
    view: &mut WorkspaceView,
    location: &navigate::Location,
    side: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let project = view.current_project_path(cx).unwrap_or_default();
    push_spot(view, cx);
    let same = active_editor(view, cx).is_some_and(|editor| editor.read(cx).full == location.path);
    let file = match active_file(view, cx) {
        Some((_, file)) if same => file.to_string(),
        _ => relative_spec(&project, &location.path),
    };
    open_file(view, &project, &file, None, window, cx);
    let editor = editor_for(view, &project, &file, cx);
    editor.update(cx, |editor, cx| {
        editor.goto_text_line(location.line, location.cols.clone());
        cx.notify();
    });
    if side && !crate::nucleus::shown(view, cx) {
        split(view, Direction::Right, window, cx);
    }
}

fn navigate(
    view: &mut WorkspaceView,
    outcome: Outcome,
    side: bool,
    position: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    match outcome {
        Outcome::Url(url) => cx.open_url(&url),
        Outcome::Definition(name) => references(view, name, position, window, cx),
        Outcome::Locations(found) if found.len() == 1 => jump(view, &found[0], side, window, cx),
        Outcome::Locations(found) if !found.is_empty() => {
            let title = format!("{} definitions of {}", found.len(), found[0].name);
            show_locations(view, found, "definition", &title, side, position, window, cx);
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn show_locations(
    view: &mut WorkspaceView,
    found: Vec<navigate::Location>,
    badge: &str,
    title: &str,
    side: bool,
    position: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let project = view.current_project_path(cx).unwrap_or_default();
    let theme = ui::theme(cx);
    let items: Vec<palette::Item> = found
        .into_iter()
        .map(|location| {
            let name = location.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let (glyph, color) = icons::file(&name);
            let label = format!("{}:{}", relative_spec(&project, &location.path), location.line + 1);
            let detail = location.container.clone().unwrap_or_default();
            let preview = location.preview.clone();
            palette::Item::new(label, move |view, window, cx| jump(view, &location, side, window, cx))
                .glyph(glyph, Some(color.color(theme.dark)))
                .subtitle(preview)
                .detail(detail)
        })
        .collect();
    let palette = cx.new(|cx| {
        let palette = Palette::new(badge, title, items, 0, cx);
        match position {
            Some(position) => palette.anchored_below(position),
            None => palette,
        }
    });
    view.show_palette(palette, window, cx);
}

fn references(
    view: &mut WorkspaceView,
    word: String,
    position: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(project) = view.current_project_path(cx).filter(|path| !path.as_os_str().is_empty()) else { return };
    let request = crate::search::Request {
        text: word.clone(),
        options: crate::find::Options { case: true, word: true, regex: false, preserve: false },
        include: String::new(),
        exclude: String::new(),
        template: None,
        max_file_mb: 0,
        limit: None,
    }
    .limited(&crate::settings::of(cx, &view.workspace).search);
    let progress = store::begin_progress("finding references", cx);
    let backend = crate::backend::Backend::of(&view.workspace, &project, cx);
    let searched = backend.ask::<Result<crate::search::Outcome, String>>(crate::backend::Query::Search { request }, cx);
    cx.spawn_in(window, async move |this, cx| {
        let outcome = searched.await;
        let _ = this.update_in(cx, |view, window, cx| {
            store::finish_progress(progress, cx);
            let Some(Ok(outcome)) = outcome else { return };
            let found: Vec<navigate::Location> = outcome
                .files
                .into_iter()
                .flat_map(|file| {
                    let (path, word) = (project.join(&file.path), word.clone());
                    file.found.into_iter().map(move |found| {
                        let end = if found.hit.end.row == found.hit.start.row {
                            found.hit.end.col
                        } else {
                            found.hit.start.col
                        };
                        navigate::Location {
                            path: path.clone(),
                            line: found.hit.start.row,
                            cols: found.hit.start.col..end,
                            name: word.clone(),
                            kind: "reference",
                            container: None,
                            preview: found.preview.trim().to_string(),
                        }
                    })
                })
                .collect();
            if found.is_empty() {
                return;
            }
            let title = format!("{} references to {word}", found.len());
            show_locations(view, found, "references", &title, false, position, window, cx);
        });
    })
    .detach();
}

pub fn dir_picker(
    dir: PathBuf,
    selected: Option<PathBuf>,
    position: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let listing = dir.clone();
    let rules = crate::settings::within(window, cx).files.clone();
    cx.spawn_in(window, async move |this, cx| {
        let entries = cx.background_executor().spawn(async move { crate::files::read_dir(&listing, "", &rules) }).await;
        let _ = this.update_in(cx, |view, window, cx| show_dir(view, dir, entries, selected, position, window, cx));
    })
    .detach();
}

fn show_dir(
    view: &mut WorkspaceView,
    dir: PathBuf,
    entries: Vec<crate::files::Entry>,
    selected: Option<PathBuf>,
    position: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = ui::theme(cx);
    let project = view.current_project_path(cx).unwrap_or_default();
    let mut items = Vec::new();
    let inside = !project.as_os_str().is_empty() && dir.starts_with(&project);
    if let Some(parent) = dir.parent().filter(|_| !inside || dir != project) {
        let (parent, child) = (parent.to_path_buf(), dir.clone());
        items.push(
            palette::Item::new("..", move |_, window, cx| {
                dir_picker(parent.clone(), Some(child.clone()), position, window, cx)
            })
            .glyph(icons::FOLDER_OPEN, Some(theme.muted))
            .detail("parent folder"),
        );
    }
    let mut initial = items.len();
    for entry in entries {
        let path = dir.join(&entry.name);
        if selected.as_ref().is_some_and(|selected| selected.starts_with(&path)) {
            initial = items.len();
        }
        let item = if entry.is_dir {
            let target = path.clone();
            palette::Item::new(format!("{}/", entry.name), move |_, window, cx| {
                dir_picker(target.clone(), None, position, window, cx)
            })
            .glyph(icons::FOLDER, Some(theme.muted))
        } else {
            let (glyph, color) = icons::file(&entry.name);
            let (target, external) = (path.clone(), path.clone());
            let mut item = palette::Item::new(entry.name.clone(), move |view, window, cx| {
                push_spot(view, cx);
                open_path(view, &target, None, window, cx);
            })
            .glyph(glyph, Some(color.color(theme.dark)));
            item.alternate = Some(std::rc::Rc::new(move |_, _, cx| cx.open_with_system(&external)));
            item
        };
        items.push(item);
    }
    let title = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let placeholder = if inside {
        format!("filter {}", relative_spec(&project, &dir))
    } else {
        format!("filter {}", crate::paths::display(&dir))
    };
    let palette = cx.new(|cx| {
        let palette = Palette::new(&title, &placeholder, items, initial, cx);
        match position {
            Some(position) => palette.anchored_below(position),
            None => palette,
        }
    });
    view.show_palette(palette, window, cx);
}

pub fn symbol_picker(
    view: &mut WorkspaceView,
    selected: Option<usize>,
    position: Option<gpui::Point<gpui::Pixels>>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(editor) = active_editor(view, cx) else { return };
    let theme = ui::theme(cx);
    let data = editor.read(cx);
    let line = |row: usize| data.rows.get(row).and_then(|row| row.new.or(row.old)).unwrap_or(row + 1);
    let items: Vec<palette::Item> = data
        .outline
        .iter()
        .map(|item| {
            let (glyph, color) = icons::symbol(item.kind);
            let (target, at, length) = (editor.clone(), item.at, item.name.len());
            palette::Item::new(format!("{}{}", "  ".repeat(item.depth), item.name), move |view, window, cx| {
                push_spot(view, cx);
                target.update(cx, |editor, cx| {
                    editor.select_at(at, length);
                    cx.notify();
                });
                let focus = target.read(cx).focus.clone();
                window.focus(&focus, cx);
            })
            .glyph(glyph, Some(color.color(theme.dark)))
            .subtitle(item.kind)
            .detail(format!("{}", line(item.start)))
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let initial = selected.unwrap_or_else(|| {
        data.symbol_path().last().and_then(|current| data.outline.iter().position(|item| item == *current)).unwrap_or(0)
    });
    let palette = cx.new(|cx| {
        let palette = Palette::new("symbol", "go to symbol in file", items, initial, cx);
        match position {
            Some(position) => palette.anchored_below(position),
            None => palette,
        }
    });
    view.show_palette(palette, window, cx);
}

pub fn go_to_line(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(editor) = active_editor(view, cx) else { return };
    let last = editor.read(cx).rows.iter().filter_map(|row| row.new).max().unwrap_or(1);
    let title = format!("line 1-{last}, :column");
    crate::actions::prompt(view, &title, "", window, cx, move |text, view, window, cx| {
        let mut parts = text.trim_start_matches(':').split([':', ',']).map(|part| part.trim().parse::<usize>());
        let Some(Ok(line)) = parts.next() else { return };
        let column = parts.next().and_then(Result::ok).unwrap_or(1).saturating_sub(1);
        push_spot(view, cx);
        editor.update(cx, |editor, cx| {
            let line = line.clamp(1, last);
            editor.goto(line, 0..0);
            editor.move_column(column);
            cx.notify();
        });
        let focus = editor.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
}

pub fn set_active_language(view: &WorkspaceView, language: Option<&'static str>, cx: &mut Context<WorkspaceView>) {
    let Some(editor) = active_editor(view, cx) else { return };
    let Some((project, file)) = active_file(view, cx).map(|(root, file)| (root.to_path_buf(), file.to_string())) else {
        return;
    };
    editor.update(cx, |editor, cx| editor.set_language(language, cx));
    let workspace = view.workspace.clone();
    store::store(cx).update(cx, |store, cx| {
        if let Some(project) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&project)) {
            match language {
                Some(language) => project.languages.insert(file, language.to_string()),
                None => project.languages.remove(&file),
            };
        }
        store.changed(cx);
    });
}

pub fn unsaved_in(view: &WorkspaceView, project: &Path, cx: &App) -> Vec<String> {
    let place = key(project, "");
    let open = view.files.open.iter().filter(|(_, editor)| editor.read(cx).dirty);
    let mut files: Vec<String> = open.filter_map(|(id, _)| id.strip_prefix(&place).map(String::from)).collect();
    files.sort();
    files
}

pub fn is_dirty(view: &WorkspaceView, project: &Path, file: &str, cx: &App) -> bool {
    view.files.open.get(&key(project, file)).is_some_and(|editor| editor.read(cx).dirty)
}

pub fn nucleus_editor<'a>(view: &WorkspaceView, cx: &'a App) -> Option<(&'a Path, &'a str)> {
    match view.state(cx)?.nucleus.tabs.active() {
        Tab::File(project, file) => Some((project, file)),
        Tab::Diff(project, file) if spec_parts(file).1.is_some() => Some((project, file)),
        _ => None,
    }
}

fn active_file<'a>(view: &WorkspaceView, cx: &'a App) -> Option<(&'a Path, &'a str)> {
    if crate::nucleus::shown(view, cx) {
        return nucleus_editor(view, cx);
    }
    let project = view.state(cx)?.current_project()?;
    Some((&project.path, project.active_file()?))
}

pub fn shown_editor(view: &WorkspaceView, cx: &App) -> Option<(PathBuf, Entity<Editor>)> {
    if !crate::nucleus::shown(view, cx) && !view.file_shown(cx) {
        return None;
    }
    let project = active_file(view, cx)?.0.to_path_buf();
    Some((project, active_editor(view, cx)?))
}

pub fn active_editor(view: &WorkspaceView, cx: &App) -> Option<Entity<Editor>> {
    let (project, file) = active_file(view, cx)?;
    view.files.open.get(&key(project, file)).cloned()
}

pub fn reference(editor: &Editor, cx: &App) -> String {
    if editor.is_formatted() {
        return match editor.page_lines(cx) {
            Some((first, last)) if first == last => format!("{}:{first}", editor.path),
            Some((first, last)) => format!("{}:{first}-{last}", editor.path),
            None => editor.path.clone(),
        };
    }
    match editor.selection() {
        Some((start, end)) => {
            let last = if end.col == 0 && end.row > start.row { end.row } else { end.row + 1 };
            if last == start.row + 1 {
                format!("{}:{last}", editor.path)
            } else {
                format!("{}:{}-{last}", editor.path, start.row + 1)
            }
        }
        None => editor.path.clone(),
    }
}

fn chat_target(
    view: &WorkspaceView,
    project: &crate::store::Project,
    cx: &App,
) -> Option<Entity<crate::session::Session>> {
    let store = view.store(cx);
    let tabs = project.active_tab.iter().chain(&project.tabs);
    tabs.filter_map(|id| store.session(id).cloned()).find(|session| session.read(cx).chat.capable)
}

pub fn add_to_chat(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let project = view.state(cx).and_then(|state| state.current_project()).cloned();
    let store = view.store(cx);
    let quoted = project
        .iter()
        .flat_map(|project| project.terminals.iter().chain(&project.tabs))
        .filter_map(|id| store.session(id))
        .find(|session| session.read(cx).focus.is_focused(window))
        .and_then(|session| session.read(cx).terminal.selection_text());
    let editor = shown_editor(view, cx).filter(|_| quoted.is_none()).map(|(_, editor)| editor);
    if editor.as_ref().is_some_and(|editor| editor.read(cx).media_here()) {
        crate::markup::open::choose_agent(view, window, cx);
        return;
    }
    if editor.is_some() && crate::nucleus::shown(view, cx) {
        crate::markup::open::add_to_nucleus(view, window, cx);
        return;
    }
    let reference = editor.map(|editor| reference(editor.read(cx), cx));
    let Some(project) = project.filter(|_| quoted.is_some() || reference.is_some()) else { return };
    let Some(session) = chat_target(view, &project, cx) else { return };
    let id = session.read(cx).id.clone();
    view.select(Some(Selected::Tab(id)), window, cx);
    session.update(cx, |session, cx| match (quoted, reference) {
        (Some(text), _) => session.quote_in_chat(text, window, cx),
        (None, Some(reference)) => session.mention(&reference, window, cx),
        (None, None) => {}
    });
}

pub fn focus_active(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some((path, file)) = active_file(view, cx).map(|(path, file)| (path.to_path_buf(), file.to_string())) else {
        return;
    };
    let editor = editor_for(view, &path, &file, cx);
    let focus = editor.read(cx).focus.clone();
    window.focus(&focus, cx);
}

pub fn open_file(
    view: &mut WorkspaceView,
    project: &Path,
    relative: &str,
    line: Option<usize>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    open_as(view, project, relative, line, Open::File, window, cx);
}

pub fn open_changes(
    view: &mut WorkspaceView,
    project: &Path,
    relative: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    open_as(view, project, relative, None, Open::Changes, window, cx);
}

pub fn mode_item(view: &WorkspaceView, project: &Path, file: &str, cx: &App) -> Option<crate::menu::Item> {
    let editor = view.files.open.get(&key(project, file))?.clone();
    let data = editor.read(cx);
    if !data.changed() || data.deleted() || data.commit.is_some() {
        return None;
    }
    let plain = data.plain;
    Some(crate::menu::action(if plain { "Show Diff" } else { "Show File" }, move |_, _, cx| {
        editor.update(cx, |editor, cx| editor.set_plain(!plain, cx))
    }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Open {
    File,
    Changes,
}

impl Open {
    pub fn plain(self) -> bool {
        self == Open::File
    }

    fn show(self, editor: &mut Editor, cx: &mut Context<Editor>) {
        match self {
            Open::File => editor.open_formatted(cx),
            Open::Changes => editor.set_formatted(false, cx),
        }
    }
}

fn open_as(
    view: &mut WorkspaceView,
    project: &Path,
    relative: &str,
    line: Option<usize>,
    open: Open,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    crate::settings_view::leave(view, cx);
    crate::markup::open::leave(view, cx);
    if crate::nucleus::shown(view, cx) {
        let plain = open.plain();
        let editor = editor_in(view, project, relative, plain, cx);
        editor.update(cx, |editor, cx| {
            editor.set_plain(plain, cx);
            open.show(editor, cx);
        });
        crate::nucleus::select_tab(view, Tab::file(project, relative), window, cx);
        if let Some(line) = line
            && let Some(editor) = active_editor(view, cx)
        {
            editor.update(cx, |editor, cx| {
                editor.goto_line(line);
                cx.notify();
            });
        }
        return;
    }
    let workspace = view.workspace.clone();
    let path = project.to_path_buf();
    let name = relative.to_string();
    store::store(cx).update(cx, |store, cx| {
        let Some(state) = store.workspace_mut(&workspace) else { return };
        let Some(target) = state.project_mut(&path) else { return };
        target.show_file(&name);
        target.file_shown = true;
        if !name.contains(COMMIT_MARK) {
            target.recent_files.retain(|file| *file != name);
            target.recent_files.insert(0, name.clone());
            target.recent_files.truncate(20);
        }
        state.selected = Some(Selected::Project(path.clone()));
        store.changed(cx);
    });
    let editor = editor_for(view, project, relative, cx);
    editor.update(cx, |editor, cx| {
        open.show(editor, cx);
        if let Some(line) = line {
            editor.goto_line(line);
            cx.notify();
        }
    });
    let focus = editor.read(cx).focus.clone();
    window.focus(&focus, cx);
    cx.notify();
}

pub fn open_path(
    view: &mut WorkspaceView,
    path: &Path,
    line: Option<usize>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if let Some((key, raw)) = crate::uplink::remote_actions::owner(&view.workspace, path, cx) {
        let Some(state) = view.state(cx) else { return };
        let placed = crate::uplink::place::path(&key, &raw);
        if let Some((project, relative)) = crate::uplink::files::within(&state.projects, &placed) {
            open_file(view, &project, &relative, line, window, cx);
            return;
        }
        let theirs = |project: &&crate::store::Project| project.away() == Some(key);
        let project = state.current_project().filter(theirs).or_else(|| state.projects.iter().find(theirs));
        let project = project.map(|project| project.path.clone()).unwrap_or_default();
        open_file(view, &project, &raw, line, window, cx);
        return;
    }
    let nucleus = crate::nucleus::shown(view, cx);
    let owner = view.state(cx).filter(|_| nucleus).and_then(|state| {
        state
            .projects
            .iter()
            .map(|project| &project.path)
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.as_os_str().len())
            .cloned()
    });
    let project = if nucleus { owner } else { owner.or_else(|| view.current_project_path(cx)) }.unwrap_or_default();
    let relative = if project.as_os_str().is_empty() { None } else { path.strip_prefix(&project).ok() };
    match relative {
        Some(relative) => {
            let relative = relative.to_string_lossy().replace('\\', "/");
            open_file(view, &project, &relative, line, window, cx);
        }
        None => {
            let absolute = path.to_string_lossy().into_owned();
            open_file(view, &project, &absolute, line, window, cx);
        }
    }
}

pub fn open_config(
    view: &mut WorkspaceView,
    path: PathBuf,
    line: Option<usize>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if !path.exists() {
        let _ = crate::paths::write_atomic(&path, b"{\n}\n");
    }
    let project = view.current_project_path(cx).unwrap_or_default();
    let absolute = path.to_string_lossy().into_owned();
    open_file(view, &project, &absolute, line, window, cx);
}

fn remove_tab(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let workspace = view.workspace.clone();
    let (path, name) = (project.to_path_buf(), file.to_string());
    view.files.open.remove(&key(project, file));
    store::store(cx).update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
            target.close_file(&name);
            target.file_shown = target.file_shown && target.active_file().is_some();
        }
        store.changed(cx);
    });
    if view.file_shown(cx) {
        focus_active(view, window, cx);
    } else {
        hide(view, window, cx);
    }
}

pub fn close_tab(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    confirm_close(view, project, file, window, cx, move |view, project, file, window, cx| {
        remove_tab(view, project, file, window, cx);
    });
}

pub fn close_nucleus_file(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let tab = Tab::file(project, file);
    if view.state(cx).and_then(|state| state.project(project)).is_some_and(|project| project.group_of(file).is_some()) {
        crate::nucleus::dismiss_tab(view, &tab, window, cx);
        return;
    }
    confirm_close(view, project, file, window, cx, move |view, project, file, window, cx| {
        view.files.open.remove(&key(project, file));
        crate::nucleus::dismiss_tab(view, &tab, window, cx);
    });
}

fn confirm_close(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    close: impl FnOnce(&mut WorkspaceView, &Path, &str, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    if let Some(editor) = view.files.open.get(&key(project, file)).cloned() {
        editor.update(cx, |editor, cx| editor.autosave(cx));
    }
    let dirty = view.files.open.get(&key(project, file)).filter(|editor| editor.read(cx).dirty).cloned();
    let Some(editor) = dirty else {
        close(view, project, file, window, cx);
        return;
    };
    let name = spec_parts(file).0.rsplit('/').next().unwrap_or(file).to_string();
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Save changes to {name}?"),
        Some("Your changes are lost if you don't save them."),
        &["Save", "Don't Save", "Cancel"],
        cx,
    );
    let (project, file) = (project.to_path_buf(), file.to_string());
    cx.spawn_in(window, async move |this, cx| {
        let Ok(choice) = answer.await else { return };
        if choice == 2 {
            return;
        }
        if choice == 0
            && let Err(reason) = editor.update(cx, |editor, cx| editor.save_file(cx)).await
        {
            let _ = cx.update(|window, cx| tell_unsaved(&[format!("{file}: {reason}")], window, cx));
            return;
        }
        let _ = this.update_in(cx, |view, window, cx| close(view, &project, &file, window, cx));
    })
    .detach();
}

fn under(file: &str, path: &str) -> bool {
    file.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub fn path_moved(
    view: &mut WorkspaceView,
    project: &Path,
    from: &str,
    to: Option<&str>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let files: Vec<String> = view
        .state(cx)
        .and_then(|state| state.project(project))
        .map(|state| {
            state.groups.iter().flat_map(|group| group.files.iter()).filter(|file| under(file, from)).cloned().collect()
        })
        .unwrap_or_default();
    let Some(to) = to else {
        for file in &files {
            remove_tab(view, project, file, window, cx);
        }
        return;
    };
    let renamed: Vec<(String, String)> =
        files.into_iter().map(|file| (format!("{to}{}", &file[from.len()..]), file)).collect();
    for (new, old) in &renamed {
        if let Some(editor) = view.files.open.remove(&key(project, old)) {
            editor.update(cx, |editor, _| {
                editor.full = project.join(new);
                editor.path = new.clone();
            });
            view.files.open.insert(key(project, new), editor);
        }
    }
    let (workspace, path) = (view.workspace.clone(), project.to_path_buf());
    store::store(cx).update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
            for (new, old) in &renamed {
                target.rename_file(old, new);
            }
        }
        store.changed(cx);
    });
}

fn close_tabs(
    view: &mut WorkspaceView,
    project: &Path,
    files: Vec<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    autosave_all(view, cx);
    let (dirty, clean): (Vec<String>, Vec<String>) = files
        .into_iter()
        .partition(|file| view.files.open.get(&key(project, file)).is_some_and(|editor| editor.read(cx).dirty));
    for file in &clean {
        remove_tab(view, project, file, window, cx);
    }
    if let [file] = dirty.as_slice() {
        close_tab(view, project, file, window, cx);
    }
    if dirty.len() < 2 {
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Save changes to {} files?", dirty.len()),
        Some("Your changes are lost if you don't save them."),
        &["Save All", "Don't Save", "Cancel"],
        cx,
    );
    let project = project.to_path_buf();
    cx.spawn_in(window, async move |this, cx| {
        let Ok(choice) = answer.await else { return };
        if choice == 2 {
            return;
        }
        let mut unsaved = Vec::new();
        for file in &dirty {
            let find = |view: &mut WorkspaceView, _: &mut Context<WorkspaceView>| {
                view.files.open.get(&key(&project, file)).cloned().filter(|_| choice == 0)
            };
            let Ok(editor) = this.update(cx, find) else { return };
            if let Some(editor) = editor
                && let Err(reason) = editor.update(cx, |editor, cx| editor.save_file(cx)).await
            {
                unsaved.push(format!("{file}: {reason}"));
                continue;
            }
            let _ = this.update_in(cx, |view, window, cx| remove_tab(view, &project, file, window, cx));
        }
        let _ = cx.update(|window, cx| tell_unsaved(&unsaved, window, cx));
    })
    .detach();
}

pub fn close_active(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some((path, file)) = view
        .state(cx)
        .and_then(|state| state.current_project())
        .and_then(|project| project.active_file().cloned().map(|file| (project.path.clone(), file)))
    else {
        return;
    };
    close_tab(view, &path, &file, window, cx);
}

pub fn hide(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    let path = view.current_project_path(cx).unwrap_or_default();
    let tab = view.state(cx).and_then(|state| state.project(&path)).and_then(|project| project.active_tab.clone());
    store::store(cx).update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
            target.file_shown = false;
        }
        store.changed(cx);
    });
    match tab {
        Some(tab) => view.select_tab(&tab, window, cx),
        None => view.focus_current(window, cx),
    }
    cx.notify();
}

pub struct FileStatus {
    pub position: Option<String>,
    pub language: Option<&'static str>,
    pub icon_file: String,
    pub added: usize,
    pub removed: usize,
    pub commit: Option<String>,
}

pub fn file_status(editor: &Entity<Editor>, cx: &App) -> FileStatus {
    let editor = editor.read(cx);
    let text = editor.content == Content::Text;
    FileStatus {
        position: text.then(|| editor.position_label()),
        language: text.then(|| editor.language_label()),
        icon_file: match editor.language {
            Some(language) => crate::highlight::sample_file(language).unwrap_or("a.txt").to_string(),
            None => {
                Path::new(&editor.full).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
            }
        },
        added: editor.added,
        removed: editor.removed,
        commit: editor.commit.clone(),
    }
}

pub fn autosave_all(view: &WorkspaceView, cx: &mut App) {
    for editor in view.files.open.values().cloned().collect::<Vec<_>>() {
        editor.update(cx, |editor, cx| editor.autosave(cx));
    }
}

pub fn any_dirty(view: &WorkspaceView, cx: &App) -> bool {
    view.files.open.values().any(|editor| editor.read(cx).dirty)
}

pub fn save_all(view: &WorkspaceView, cx: &mut App) -> Task<Vec<String>> {
    let editors: Vec<Entity<Editor>> =
        view.files.open.values().filter(|editor| editor.read(cx).dirty).cloned().collect();
    let saves: Vec<_> = editors
        .into_iter()
        .map(|editor| (editor.read(cx).path.clone(), editor.update(cx, |editor, cx| editor.save_file(cx))))
        .collect();
    cx.spawn(async move |_| {
        let mut unsaved = Vec::new();
        for (file, save) in saves {
            if let Err(reason) = save.await {
                unsaved.push(format!("{file}: {reason}"));
            }
        }
        unsaved
    })
}

pub fn tell_unsaved(unsaved: &[String], window: &mut Window, cx: &mut App) {
    if !unsaved.is_empty() {
        let title = if unsaved.len() == 1 { "A file was not saved" } else { "Some files were not saved" };
        drop(window.prompt(PromptLevel::Warning, title, Some(&unsaved.join("\n")), &["OK"], cx));
    }
}

fn run_with(app: &str, file: &Path) {
    let mut command = if cfg!(target_os = "macos") && app.ends_with(".app") {
        let mut command = std::process::Command::new("open");
        command.arg("-a").arg(app);
        command
    } else {
        std::process::Command::new(app)
    };
    let _ = command.arg(file).spawn();
}

pub fn open_with_menu(view: &WorkspaceView, file: PathBuf, cx: &App) -> Vec<Item> {
    let extension = file.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default();
    let known = view.store(cx).open_with.get(&extension).cloned().unwrap_or_default();
    let mut items = Vec::new();
    {
        let file = file.clone();
        items.push(menu::action("Open in Default App", move |_, _, cx| cx.open_with_system(&file)));
    }
    for app in known {
        let (file, name) =
            (file.clone(), app.rsplit(['/', '\\']).next().unwrap_or(&app).trim_end_matches(".app").to_string());
        items.push(menu::action(format!("Open with {name}"), move |_, _, _| run_with(&app, &file)));
    }
    items.push(menu::action("Open With…", move |_, window, cx| {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: cfg!(target_os = "macos"),
            multiple: false,
            prompt: Some("Open".into()),
        });
        let (file, extension) = (file.clone(), extension.clone());
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(app) = paths.into_iter().next()
            {
                let app = app.to_string_lossy().into_owned();
                run_with(&app, &file);
                let _ = cx.update(|_, cx| {
                    store::store(cx).update(cx, |store, cx| {
                        let list = store.open_with.entry(extension).or_default();
                        list.retain(|known| *known != app);
                        list.insert(0, app);
                        list.truncate(5);
                        store.changed(cx);
                    });
                });
            }
        })
        .detach();
    }));
    items
}

pub fn copy_paths(full: &Path, relative: &str) -> Vec<Item> {
    vec![menu::copy("Copy Path", crate::paths::text(full)), menu::copy("Copy Relative Path", relative)]
}

pub fn path_menu(full: &Path, relative: &str) -> Vec<Item> {
    let reveal = full.to_path_buf();
    let mut items = vec![menu::action(crate::actions::reveal_label(), move |_, _, cx| cx.reveal_path(&reveal))];
    items.extend(copy_paths(full, relative));
    items
}

pub fn file_menu(view: &WorkspaceView, full: &Path, relative: &str, cx: &App) -> Vec<Item> {
    if crate::uplink::remote_actions::is_away(view, full, cx) {
        return copy_paths(full, relative);
    }
    let mut items = open_with_menu(view, full.to_path_buf(), cx);
    items.push(Item::Separator);
    items.extend(path_menu(full, relative));
    items
}

pub(crate) fn editor_menu(view: &WorkspaceView, editor: &Entity<Editor>, cx: &App) -> Vec<Item> {
    let data = editor.read(cx);
    let formatted = data.is_formatted();
    let editable = data.is_editable() && !formatted;
    let selected = if formatted { data.page_lines(cx).is_some() } else { data.selection().is_some() };
    let mut items = Vec::new();
    if editable && data.can_undo() {
        items.push(menu::command("Undo", "undo", cx));
    }
    if editable && data.can_redo() {
        items.push(menu::command("Redo", "redo", cx));
    }
    if !items.is_empty() {
        items.push(Item::Separator);
    }
    if editable && selected {
        items.push(menu::command("Cut", "cut", cx));
    }
    if selected {
        items.push(menu::command("Copy", "copy", cx));
    }
    if editable {
        items.push(menu::command("Paste", "paste", cx));
    }
    items.push(menu::command("Select All", "select_all", cx));
    items.push(Item::Separator);
    items.push(menu::command("Find", "find", cx));
    if editable {
        items.push(menu::command("Replace", "replace", cx));
    }
    if data.is_page() {
        let label = if formatted { "Show Source" } else { "Show Formatted" };
        items.push(menu::command(label, "toggle_formatted", cx));
    }
    if data.added + data.removed > 0 {
        items.push(menu::command("Next Change", "next_change", cx));
        items.push(menu::command("Previous Change", "previous_change", cx));
    }
    if data.dirty {
        items.push(Item::Separator);
        items.push(menu::command("Save", "save", cx));
    }
    items.push(Item::Separator);
    items.extend(file_menu(view, &data.full, &data.path, cx));
    items
}

pub(crate) fn tab_menu(view: &WorkspaceView, project: &Path, files: &[String], index: usize, cx: &App) -> Vec<Item> {
    let file = files[index].clone();
    let path = spec_parts(&file).0.to_string();
    let full = if Path::new(&path).is_absolute() { PathBuf::from(&path) } else { project.join(&path) };
    let closer = |label: &'static str, files: Vec<String>| {
        let project = project.to_path_buf();
        menu::action(label, move |view, window, cx| close_tabs(view, &project, files.clone(), window, cx))
    };
    let others: Vec<String> = files.iter().filter(|other| **other != file).cloned().collect();
    let mut items = vec![closer("Close", vec![file.clone()])];
    if !others.is_empty() {
        items.push(closer("Close Others", others));
    }
    if index + 1 < files.len() {
        items.push(closer("Close to the Right", files[index + 1..].to_vec()));
    }
    items.push(closer("Close All", files.to_vec()));
    items.push(Item::Separator);
    for (label, direction) in [("Split Right", Direction::Right), ("Split Down", Direction::Down)] {
        let (project, file) = (project.to_path_buf(), file.clone());
        items.push(menu::action(label, move |view, window, cx| {
            open_file(view, &project, &file, None, window, cx);
            split(view, direction, window, cx);
        }));
    }
    items.push(Item::Separator);
    items.extend(file_menu(view, &full, &path, cx));
    items
}

#[allow(clippy::too_many_arguments)]
fn tab_strip(
    view: &mut WorkspaceView,
    project: &Path,
    group: &str,
    files: &[String],
    active: Option<&str>,
    (focused, home): (bool, bool),
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let (handle, revealed) = view.files.strips.entry(group.to_string()).or_default();
    if revealed.as_deref() != active {
        if let Some(index) = active.and_then(|active| files.iter().position(|file| file == active)) {
            handle.scroll_to_item(index + 1 + usize::from(home));
        }
        *revealed = active.map(String::from);
    }
    let handle = handle.clone();
    let (drop_project, drop_group, hover) = (project.to_path_buf(), group.to_string(), theme.hover);
    let mut strip = ui::tab_strip("file-tabs", cx)
        .track_scroll(&handle)
        .overflow_x_scroll()
        .drag_over::<DraggedFile>(move |style, _, _, _| style.bg(hover))
        .on_drop(cx.listener(move |view, drag: &DraggedFile, window, cx| {
            move_file(view, &drop_project, &drag.file, &drop_group, FilePlace::Zone(Zone::Center), window, cx);
        }))
        .when(home, |this| {
            this.child(
                div()
                    .id("file-home")
                    .flex_none()
                    .px(px(8.0))
                    .text_color(theme.muted)
                    .hover(|style| style.text_color(theme.accent))
                    .child(icons::HOME)
                    .on_click(cx.listener(|view, _, window, cx| {
                        let workspace = view.workspace.clone();
                        let path = view.current_project_path(cx).unwrap_or_default();
                        store::store(cx).update(cx, |store, cx| {
                            if let Some(target) =
                                store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path))
                            {
                                target.file_shown = false;
                            }
                            store.changed(cx);
                        });
                        view.focus_current(window, cx);
                    })),
            )
        });
    let scope = SharedString::from(format!("file-tabs-{}-{group}", project.display()));
    let place = view.state(cx).and_then(|state| crate::uplink::mark::of_path(state, project, cx));
    let list = motion::strip(scope, files.iter().map(|file| SharedString::from(file.clone())).collect(), window, cx);
    strip = strip.child(list.mark());
    for (index, file) in files.iter().enumerate() {
        let (path, commit) = spec_parts(file);
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        let (glyph, color) = icons::file(&name);
        let selected = active == Some(file.as_str());
        let dirty = is_dirty(view, project, file, cx);
        let (select_project, select_file) = (project.to_path_buf(), file.clone());
        let (close_project, close_file) = (project.to_path_buf(), file.clone());
        let (middle_project, middle_file) = (project.to_path_buf(), file.clone());
        let (menu_project, menu_files) = (project.to_path_buf(), files.to_vec());
        let (drop_project, drop_file, tab_group) = (project.to_path_buf(), file.clone(), group.to_string());
        let label = match commit {
            Some(commit) => format!("{name} @ {}", &commit[..commit.len().min(7)]),
            None => name,
        };
        let dragged = DraggedFile { project: project.to_path_buf(), file: file.clone(), title: label.clone() };
        let accent = theme.accent;
        strip = strip.child(
            list.item(
                index,
                px(0.0),
                ui::tab(
                    ("file-tab", index),
                    (glyph, color.color(theme.dark)),
                    SharedString::from(label),
                    selected,
                    focused,
                    &theme,
                )
                .children(place.as_ref().map(|place| {
                    let fill = (selected && focused).then_some(theme.on_accent);
                    place.icon(format!("file-place-{index}"), fill, &theme)
                }))
                .child(ui::tab_close(("file-close", index), selected && focused, dirty, &theme).on_click(cx.listener(
                    move |view, _, window, cx| {
                        close_tab(view, &close_project, &close_file, window, cx);
                        cx.stop_propagation();
                    },
                )))
                .on_click(cx.listener(move |view, _, window, cx| {
                    open_file(view, &select_project, &select_file, None, window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |view, _, window, cx| {
                        window.prevent_default();
                        close_tab(view, &middle_project, &middle_file, window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                        let items = tab_menu(view, &menu_project, &menu_files, index, cx);
                        view.open_menu(event.position, items, cx);
                    }),
                )
                .on_drag(dragged, |drag: &DraggedFile, _, _, cx| {
                    cx.new(|_| crate::sidebar::DragPreview(drag.title.clone()))
                })
                .drag_over::<DraggedFile>(move |style, _, _, _| style.border_l_2().border_color(accent))
                .on_drop(cx.listener(move |view, drag: &DraggedFile, window, cx| {
                    let place = FilePlace::Before(drop_file.clone());
                    move_file(view, &drop_project, &drag.file, &tab_group, place, window, cx);
                })),
            ),
        );
    }
    strip.into_any_element()
}

fn below(event: &gpui::ClickEvent) -> gpui::Point<gpui::Pixels> {
    let position = event.position();
    point(position.x - px(12.0), position.y + px(10.0))
}

fn crumb(
    id: SharedString,
    glyph: Option<(&'static str, gpui::Hsla)>,
    label: String,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = ui::theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .text_color(theme.muted)
        .hover(|style| style.text_color(theme.text))
        .when_some(glyph, |this, (glyph, color)| this.child(div().text_color(color).child(glyph)))
        .child(label)
}

fn crumbs(editor: &Entity<Editor>, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let (with_icons, with_symbols) =
        (crate::settings::get(cx).breadcrumb_icons, crate::settings::get(cx).breadcrumb_symbols);
    let data = editor.read(cx);
    let full = data.full.clone();
    let local = !data.backend.is_remote();
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    let kept = crate::kept::split(&data.path).is_some();
    if !kept && local && Path::new(&data.path).is_absolute() {
        let home = dirs::home_dir();
        for dir in full.parent().into_iter().flat_map(Path::ancestors) {
            let at_home = home.as_deref() == Some(dir);
            let label = match dir.file_name() {
                _ if at_home => "~".to_string(),
                Some(name) => name.to_string_lossy().into_owned(),
                None => dir.display().to_string(),
            };
            dirs.push((label, dir.to_path_buf()));
            if at_home {
                break;
            }
        }
        dirs.reverse();
    } else if !kept {
        let mut dir = data.project.clone();
        let parts: Vec<&str> = data.path.split('/').filter(|part| !part.is_empty()).collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            dir = dir.join(part);
            dirs.push((part.to_string(), dir.clone()));
        }
    }
    let separator = || div().flex_none().text_color(theme.faint).child("›").into_any_element();
    let mut elements = Vec::new();
    for (index, (label, dir)) in dirs.into_iter().enumerate() {
        let glyph = with_icons.then_some((icons::FOLDER, theme.muted));
        let selected = full.clone();
        elements.push(
            crumb(SharedString::from(format!("crumb-{index}")), glyph, label, cx)
                .on_click(cx.listener(move |_, event: &gpui::ClickEvent, window, cx| {
                    if local {
                        dir_picker(dir.clone(), Some(selected.clone()), Some(below(event)), window, cx)
                    }
                }))
                .into_any_element(),
        );
        elements.push(separator());
    }
    let name = full.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (glyph, color) = icons::file(&name);
    let (parent, selected) = (full.parent().map(Path::to_path_buf).unwrap_or_default(), full.clone());
    elements.push(
        crumb("crumb-file".into(), with_icons.then_some((glyph, color.color(theme.dark))), name, cx)
            .text_color(theme.text)
            .on_click(cx.listener(move |_, event: &gpui::ClickEvent, window, cx| {
                if local {
                    dir_picker(parent.clone(), Some(selected.clone()), Some(below(event)), window, cx)
                }
            }))
            .into_any_element(),
    );
    if with_symbols && data.content == Content::Text {
        let path: Vec<(usize, String, &'static str)> = data
            .symbol_path()
            .into_iter()
            .filter_map(|item| {
                Some((data.outline.iter().position(|known| known == item)?, item.name.clone(), item.kind))
            })
            .collect();
        for (index, name, kind) in path {
            let (glyph, color) = icons::symbol(kind);
            elements.push(separator());
            elements.push(
                crumb(
                    SharedString::from(format!("crumb-symbol-{index}")),
                    with_icons.then_some((glyph, color.color(theme.dark))),
                    name,
                    cx,
                )
                .on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                    symbol_picker(view, Some(index), Some(below(event)), window, cx)
                }))
                .into_any_element(),
            );
        }
    }
    elements
}

fn is_media(editor: &Editor) -> bool {
    matches!(editor.content, Content::Image | Content::Video)
}

pub fn path_bar(view: &WorkspaceView, editor: &Entity<Editor>, cx: &mut Context<WorkspaceView>) -> impl IntoElement {
    let theme = ui::theme(cx);
    let crumbs = crumbs(editor, cx);
    let data = editor.read(cx);
    let (changes, content) = (data.added + data.removed, data.content.clone());
    let full = data.full.clone();
    let local = !data.backend.is_remote();
    let button = |id: &'static str, glyph: &'static str| {
        div().id(id).px(px(5.0)).text_color(theme.muted).hover(|style| style.text_color(theme.accent)).child(glyph)
    };
    let (media, here) = (is_media(data), data.media_here());
    let attaches = data.commit.is_none()
        && content != Content::Missing
        && (!media || here)
        && !crate::markup::open::targets(view, cx).is_empty();
    let page = data.is_page().then(|| data.is_formatted());
    let focus = data.focus.clone();
    let (previous, next) = (editor.clone(), editor.clone());
    let (default_app, reveal) = (full.clone(), full.clone());
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(2.0))
        .border_b_1()
        .border_color(theme.border)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus, cx);
            window.prevent_default();
        })
        .child(
            div()
                .id("crumbs")
                .flex()
                .flex_1()
                .min_w_0()
                .overflow_x_scroll()
                .items_center()
                .gap(px(6.0))
                .children(crumbs),
        )
        .when(changes > 0, |this| {
            this.child(
                button("change-previous", icons::ARROW_UP)
                    .on_click(move |_, _, cx| previous.update(cx, |editor, cx| editor.go_to_change(false, cx))),
            )
            .child(
                button("change-next", icons::ARROW_DOWN)
                    .on_click(move |_, _, cx| next.update(cx, |editor, cx| editor.go_to_change(true, cx))),
            )
        })
        .when_some(page, |this, formatted| {
            let key = crate::commands::key_for("toggle_formatted", cx);
            let side = |id: &'static str, label: &'static str, on: bool| {
                let editor = editor.clone();
                let tip = if key.is_empty() { format!("Show {label}") } else { format!("Show {label} ({key})") };
                div()
                    .id(id)
                    .px(px(6.0))
                    .when(on, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .when(!on, |this| {
                        this.text_color(theme.muted)
                            .hover(|style| style.text_color(theme.accent))
                            .tooltip(ui::tooltip(tip))
                            .on_click(move |_, _, cx| editor.update(cx, |editor, cx| editor.toggle_formatted(cx)))
                    })
                    .child(label)
            };
            this.child(div().flex().flex_none().child(side("page-formatted", "Formatted", formatted)).child(side(
                "page-source",
                "Source",
                !formatted,
            )))
        })
        .when(attaches, |this| {
            let key = crate::commands::key_for("add_to_chat", cx);
            let tip = match media && !key.is_empty() {
                true => format!("Attach to agent ({key})"),
                false => "Attach to agent".to_string(),
            };
            this.child(
                button("file-attach", icons::ATTACH)
                    .flex()
                    .flex_none()
                    .gap(px(5.0))
                    .tooltip(ui::tooltip(tip))
                    .child("Attach to agent")
                    .on_click(cx.listener(|view, _, window, cx| crate::markup::open::choose_agent(view, window, cx))),
            )
        })
        .when(content != Content::Missing && local, |this| {
            this.child(button("file-open", icons::LINK).on_click(cx.listener(
                move |view, event: &gpui::ClickEvent, _, cx| {
                    let items = open_with_menu(view, default_app.clone(), cx);
                    view.open_menu(event.position(), items, cx);
                },
            )))
            .child(button("file-reveal", icons::REVEAL).on_click(move |_, _, cx| cx.reveal_path(&reveal)))
        })
}

pub fn human_size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1048576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1048576.0),
    }
}

pub fn body(editor: &Entity<Editor>, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let content = editor.read(cx).content.clone();
    let full = editor.read(cx).full.clone();
    let video = editor.read(cx).video.clone();
    let local = !editor.read(cx).backend.is_remote();
    match content {
        Content::Image if editor.read(cx).media_here() => {
            let viewer = editor.read(cx).viewer.clone();
            viewer.update(cx, |viewer, cx| viewer.show(&full, cx));
            viewer.into_any_element()
        }
        Content::Video if video.is_some() => div().size_full().children(video).into_any_element(),
        Content::Binary(bytes) => div()
            .id("binary")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_color(theme.muted)
            .child(format!("binary file, {}", human_size(bytes)))
            .when(local, |this| {
                this.child(
                    div()
                        .id("binary-open")
                        .px(px(8.0))
                        .bg(theme.accent)
                        .text_color(theme.on_accent)
                        .child("Open in Default App")
                        .on_click(move |_, _, cx| cx.open_with_system(&full)),
                )
            })
            .into_any_element(),
        Content::Missing => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.faint)
            .child("file not found")
            .into_any_element(),
        Content::Refused(reason) => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme.faint)
            .child(reason)
            .into_any_element(),
        Content::Loading | Content::Video | Content::Image => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(ui::loading("file-loading", "Loading", &theme))
            .into_any_element(),
        Content::Text => editor.clone().into_any_element(),
    }
}

pub fn move_file(
    view: &mut WorkspaceView,
    project: &Path,
    file: &str,
    group: &str,
    place: FilePlace,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    view.drop_target = None;
    let workspace = view.workspace.clone();
    let (path, file, group) = (project.to_path_buf(), file.to_string(), group.to_string());
    store::store(cx).update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
            target.place_file(&file, &group, place);
        }
        store.changed(cx);
    });
    focus_active(view, window, cx);
    cx.notify();
}

fn change_project(
    view: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    change: impl FnOnce(&mut crate::store::Project),
) {
    let workspace = view.workspace.clone();
    let path = view.current_project_path(cx).unwrap_or_default();
    store::store(cx).update(cx, |store, cx| {
        if let Some(target) = store.workspace_mut(&workspace).and_then(|state| state.project_mut(&path)) {
            change(target);
        }
        store.changed(cx);
    });
    focus_active(view, window, cx);
}

pub fn split(view: &mut WorkspaceView, direction: Direction, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    change_project(view, window, cx, |project| project.split_active(direction));
}

pub fn merge_group(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    change_project(view, window, cx, crate::store::Project::merge_group);
}

pub fn focus_group(
    view: &mut WorkspaceView,
    direction: Direction,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    change_project(view, window, cx, |project| project.focus_group(direction));
}

fn open_dropped(
    view: &mut WorkspaceView,
    project: &Path,
    group: &str,
    paths: &[PathBuf],
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let group = group.to_string();
    change_project(view, window, cx, |project| project.focused_group = Some(group));
    for path in paths {
        if crate::uplink::place::is_away(path) && !path.starts_with(project) {
            open_path(view, path, None, window, cx);
            continue;
        }
        if path.is_dir() {
            crate::actions::open_folder(view, path.clone(), window, cx);
            continue;
        }
        let file = crate::file_ops::relative(project, path).unwrap_or_else(|| path.to_string_lossy().into_owned());
        open_file(view, project, &file, None, window, cx);
    }
}

fn group_view(
    view: &mut WorkspaceView,
    project: &crate::store::Project,
    id: &str,
    home: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let Some(group) = project.groups.iter().find(|group| group.id == id) else { return div().into_any_element() };
    let Some(active) = group.active.clone().or_else(|| group.files.first().cloned()) else {
        return div().into_any_element();
    };
    let focused = project.focused_index().is_some_and(|index| project.groups[index].id == id);
    let editor = editor_for(view, &project.path, &active, cx);
    let tracks_itself = editor.read(cx).content.tracks_focus();
    let focus = editor.read(cx).focus.clone();
    let chips = crate::statusbar::every_pane(cx).then(|| crate::statusbar::file_row(&editor, window, cx)).flatten();
    let (drop_project, drop_group, move_group, focus_id) =
        (project.path.clone(), id.to_string(), id.to_string(), id.to_string());
    let (open_project, open_group, external_project, external_group) =
        (project.path.clone(), id.to_string(), project.path.clone(), id.to_string());
    let strip = tab_strip(view, &project.path, id, &group.files, Some(&active), (focused, home), window, cx);
    div()
        .id(SharedString::from(format!("file-group-{id}")))
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .size_full()
        .when(!tracks_itself, |this| this.track_focus(&focus))
        .capture_any_mouse_down(cx.listener(move |view, _, window, cx| {
            if !focused {
                let id = focus_id.clone();
                change_project(view, window, cx, |project| project.focused_group = Some(id));
            }
        }))
        .on_drop(cx.listener(move |view, drag: &crate::file_ops::DraggedPath, window, cx| match drag.folder {
            true => drop(crate::actions::open_folder(view, drag.path.clone(), window, cx)),
            false => open_dropped(view, &open_project, &open_group, std::slice::from_ref(&drag.path), window, cx),
        }))
        .on_drop(cx.listener(move |view, paths: &gpui::ExternalPaths, window, cx| {
            open_dropped(view, &external_project, &external_group, paths.paths(), window, cx)
        }))
        .child(strip)
        .child(path_bar(view, &editor, cx))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .child(body(&editor, cx))
                .on_drag_move::<DraggedFile>(cx.listener(
                    move |view, event: &gpui::DragMoveEvent<DraggedFile>, _, cx| {
                        let inside = event.bounds.contains(&event.event.position);
                        let mine =
                            matches!(&view.drop_target, Some(DropTarget::Files { group, .. }) if *group == move_group);
                        if !inside && !mine {
                            return;
                        }
                        let zone =
                            crate::splits_view::zone_at(event.bounds, view.drop_area.get(), event.event.position);
                        let next = inside.then(|| DropTarget::Files {
                            group: move_group.clone(),
                            file: event.drag(cx).file.clone(),
                            place: FilePlace::Zone(zone),
                        });
                        if view.drop_target != next {
                            view.drop_target = next;
                            cx.notify();
                        }
                    },
                ))
                .on_drop(cx.listener(move |view, drag: &DraggedFile, window, cx| {
                    let place = match &view.drop_target {
                        Some(DropTarget::Files { group, place, .. }) if *group == drop_group => place.clone(),
                        _ => FilePlace::Zone(Zone::Center),
                    };
                    move_file(view, &drop_project, &drag.file, &drop_group, place, window, cx);
                })),
        )
        .children(chips)
        .into_any_element()
}

fn file_name(file: &str) -> String {
    let path = spec_parts(file).0;
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn files_preview(project: &crate::store::Project, target: &DropTarget, cx: &App) -> Option<AnyElement> {
    let DropTarget::Files { group, file, place } = target else { return None };
    let mut result = project.clone();
    result.place_file(file, group, place.clone());
    if result.groups == project.groups && result.file_layout == project.file_layout {
        return None;
    }
    let theme = ui::theme(cx);
    let unit = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
    let mut rects = Vec::new();
    match &result.file_layout {
        Some(layout) => crate::splits::rects(layout, unit, &mut rects),
        None => rects.extend(result.groups.first().map(|group| (group.id.clone(), unit))),
    }
    let focused = result.focused_index().map(|index| result.groups[index].id.clone());
    let (filled, hint) = match place {
        FilePlace::Zone(Zone::Center) | FilePlace::Before(_) => (false, "move here"),
        FilePlace::Zone(zone) => (true, crate::splits_view::zone_hint(*zone)),
    };
    let items = rects
        .into_iter()
        .filter_map(|(id, rect)| {
            let group = result.groups.iter().find(|group| group.id == id)?;
            let name = file_name(group.active.as_ref().or(group.files.first())?);
            let (glyph, color) = icons::file(&name);
            let strong = focused.as_deref() == Some(id.as_str());
            Some(crate::splits_view::Ghost {
                rect,
                glyph: (glyph, color.color(theme.dark)),
                title: name,
                strong,
                filled,
                hint: strong.then(|| hint.to_string()),
            })
        })
        .collect();
    Some(crate::splits_view::ghosts(items, cx))
}

pub fn render(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let Some(project) = view.state(cx).and_then(|state| state.current_project()).cloned() else {
        return div().into_any_element();
    };
    let order = project.group_order();
    let first = order.first().cloned().unwrap_or_default();
    let content = match &project.file_layout {
        Some(layout) => crate::splits_view::layout_tree(layout, theme.border, &mut |id| {
            group_view(view, &project, id, id == first, window, cx)
        }),
        None => group_view(view, &project, &first, true, window, cx),
    };
    let preview = view.drop_target.as_ref().and_then(|target| files_preview(&project, target, cx));
    div()
        .id("file-view")
        .key_context("FileView")
        .relative()
        .flex()
        .size_full()
        .bg(theme.background)
        .on_action(cx.listener(|view, _: &crate::commands::HideFileView, window, cx| hide(view, window, cx)))
        .on_mouse_down(
            MouseButton::Navigate(gpui::NavigationDirection::Back),
            cx.listener(|view, _, window, cx| go_back(view, false, window, cx)),
        )
        .on_mouse_down(
            MouseButton::Navigate(gpui::NavigationDirection::Forward),
            cx.listener(|view, _, window, cx| go_back(view, true, window, cx)),
        )
        .child(content)
        .child(crate::splits_view::area_probe(view))
        .children(preview)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_found_on_another_computer_opens_in_the_tab_of_its_file() {
        use crate::uplink::place;
        let (studio, tower) = ([7; 32], [9; 32]);
        let web = place::path(&studio, "/work/web");
        let through = place::path(&tower, &web.to_string_lossy());
        let shop = place::path(&studio, "C:\\work\\shop");
        for project in [&web, &through] {
            assert_eq!(relative_spec(project, Path::new("/work/web/src/a.rs")), "src/a.rs");
            assert_eq!(relative_spec(project, &project.join("src/a.rs")), "src/a.rs");
            assert_eq!(relative_spec(project, Path::new("/work/web-copy/a.rs")), "/work/web-copy/a.rs");
        }
        assert_eq!(relative_spec(&shop, Path::new("C:\\work\\shop\\src\\a.rs")), "src/a.rs");
        assert_eq!(relative_spec(Path::new("/work/web"), Path::new("/work/web/a.rs")), "a.rs");
        assert_eq!(relative_spec(Path::new(""), Path::new("/work/a.rs")), "/work/a.rs");
    }

    #[test]
    fn files_open_plain_and_changes_open_as_a_diff() {
        assert!(Open::File.plain());
        assert!(!Open::Changes.plain());
    }
}
