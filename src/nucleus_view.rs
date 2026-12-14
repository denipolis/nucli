use std::io::Read;
use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};

use crate::commands::*;
use crate::nucleus_menu::NucleusMenu;
use crate::nucleus_tabs::Tab;
use crate::persist::{Hosted, Note, Side, View};
use crate::session::{Activity, Session};
use crate::store::Workspace;
use crate::uplink::protocol::NucleusAction;
use crate::window::WorkspaceView;
use crate::{icons, idea_view, menu, note_ui, nucleus, ui};

const FLASH: std::time::Duration = std::time::Duration::from_millis(1200);

#[derive(Default)]
pub struct Flash {
    note: Option<(String, std::time::Instant)>,
    scroll: bool,
    columns: [gpui::ScrollHandle; 2],
}

pub fn flash(view: &mut WorkspaceView, name: String, cx: &mut Context<WorkspaceView>) {
    view.flash.note = Some((name, std::time::Instant::now()));
    view.flash.scroll = true;
    cx.notify();
    cx.spawn(async move |view, cx| {
        cx.background_executor().timer(FLASH).await;
        let _ = view.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

pub struct Diff {
    pub project: PathBuf,
    pub file: String,
    pub review: Option<u64>,
    content: Option<FileContent>,
    changes: bool,
    tokens: Vec<Vec<(std::ops::Range<usize>, crate::highlight::Token)>>,
    line: Option<usize>,
    scroll: gpui::UniformListScrollHandle,
    _load: gpui::Task<()>,
}

fn diff_tokens(
    file: &str,
    lines: &[crate::git::DiffLine],
) -> Vec<Vec<(std::ops::Range<usize>, crate::highlight::Token)>> {
    let Some(language) = crate::highlight::language_name(Path::new(file)) else { return Vec::new() };
    let rows: Vec<crate::editor::Row> = lines
        .iter()
        .map(|line| crate::editor::Row { kind: line.kind, text: line.text.clone(), old: line.old, new: line.new })
        .collect();
    crate::editor::highlights(Some(language), &rows)
}

pub(super) enum FileContent {
    Lines(Vec<crate::git::DiffLine>),
    Image(PathBuf, String),
    Message(&'static str),
}

pub(super) fn preview(path: PathBuf) -> FileContent {
    let unreadable = FileContent::Message("could not read file");
    let Ok(meta) = path.metadata() else { return unreadable };
    if !meta.is_file() {
        return unreadable;
    }
    let Ok(file) = std::fs::File::open(&path) else { return unreadable };
    if meta.len() > 0 && crate::editor::is_image(&path) {
        let details = crate::file_view::image_details(&path);
        return FileContent::Image(path, details);
    }
    let limit = crate::git::MAX_TEXT_SIZE;
    if meta.len() > limit {
        return FileContent::Message("file is too large to preview");
    }
    let mut bytes = Vec::new();
    if file.take(limit + 1).read_to_end(&mut bytes).is_err() {
        return unreadable;
    }
    if bytes.len() as u64 > limit {
        return FileContent::Message("file is too large to preview");
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) if !text.contains('\0') => FileContent::Lines(crate::git::text_lines(text)),
        _ => FileContent::Message("binary preview unavailable"),
    }
}

fn load_diff(project: &Path, file: &str) -> FileContent {
    FileContent::Lines(
        crate::git::file_diff(project, file, None)
            .or_else(|| crate::git::plain_lines(&project.join(file)))
            .unwrap_or_default(),
    )
}

pub fn open_diff(
    view: &mut WorkspaceView,
    project: PathBuf,
    file: String,
    line: Option<usize>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    show_file(view, project, file, line, None, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
pub fn open_review_diff(
    view: &mut WorkspaceView,
    project: PathBuf,
    file: String,
    review: u64,
    untracked: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    show_file(view, project, file, None, None, Some((review, untracked)), window, cx);
}

#[allow(clippy::too_many_arguments)]
fn show_file(
    view: &mut WorkspaceView,
    project: PathBuf,
    file: String,
    line: Option<usize>,
    preview_path: Option<PathBuf>,
    review: Option<(u64, bool)>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let changes = preview_path.is_none();
    let host = crate::uplink::remote_actions::host(&view.workspace, cx);
    let load = match (host, preview_path) {
        (Some(key), Some(_)) => crate::uplink::nucleus::file(key, &project, &file, cx),
        (Some(key), None) => {
            let diff = crate::uplink::nucleus::diff(key, &project, &file, cx);
            cx.background_executor().spawn(async move { FileContent::Lines(diff.await.unwrap_or_default()) })
        }
        (None, Some(path)) => cx.background_executor().spawn(async move { preview(path) }),
        (None, None) => {
            let (dir, path) = (project.clone(), file.clone());
            cx.background_executor().spawn(async move { load_diff(&dir, &path) })
        }
    };
    let tab = Tab::Diff(project.clone(), file.clone());
    let key = tab.clone();
    let name = file.clone();
    let task = cx.spawn(async move |view, cx| {
        let mut content = load.await;
        if let (Some((_, true)), FileContent::Lines(lines)) = (review, &mut content) {
            for line in lines.iter_mut().filter(|line| line.kind == crate::git::LineKind::Context) {
                line.kind = crate::git::LineKind::Added;
                line.old = None;
            }
        }
        let (tokens, target) = match &content {
            FileContent::Lines(lines) => {
                (diff_tokens(&name, lines), line.and_then(|line| lines.iter().position(|row| row.new == Some(line))))
            }
            _ => (Vec::new(), None),
        };
        let _ = view.update(cx, |view, cx| {
            if let Some(diff) = view.nucleus_diffs.get_mut(&key) {
                if let Some(index) = target {
                    diff.scroll.scroll_to_item(index, gpui::ScrollStrategy::Center);
                }
                diff.tokens = tokens;
                diff.content = Some(content);
                cx.notify();
            }
        });
    });
    view.nucleus_diffs.insert(
        tab.clone(),
        Diff {
            project,
            file,
            review: review.map(|(id, _)| id),
            content: None,
            changes,
            tokens: Vec::new(),
            line,
            scroll: gpui::UniformListScrollHandle::new(),
            _load: task,
        },
    );
    nucleus::select_tab(view, tab, window, cx);
}

pub fn open_file(
    view: &mut WorkspaceView,
    path: PathBuf,
    line: Option<usize>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let project = view
        .state(cx)
        .and_then(|state| {
            state
                .projects
                .iter()
                .map(|project| &project.path)
                .filter(|root| path.starts_with(root))
                .max_by_key(|root| root.as_os_str().len())
                .cloned()
        })
        .or_else(|| path.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_default();
    let file = path.strip_prefix(&project).unwrap_or(&path).to_string_lossy().into_owned();
    show_file(view, project, file, line, Some(path), None, window, cx);
}

pub fn active_diff<'a>(view: &'a WorkspaceView, cx: &App) -> Option<&'a Diff> {
    view.nucleus_diffs.get(view.state(cx)?.nucleus.tabs.active())
}

fn diff_view(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    use crate::git::LineKind;
    let diff = active_diff(view, cx)?;
    let theme = ui::theme(cx);
    let (glyph, color) = icons::file(&diff.file);
    let project = view
        .state(cx)
        .and_then(|state| state.project(&diff.project))
        .map(|project| project.display_name())
        .unwrap_or_default();
    let lines = match &diff.content {
        Some(FileContent::Lines(lines)) => Some(lines),
        _ => None,
    };
    let changes = diff.changes;
    let tokens = diff.tokens.clone();
    let (target, scroll) = (diff.line, diff.scroll.clone());
    let (added, removed) = lines.into_iter().flatten().fold((0, 0), |(added, removed), line| match line.kind {
        LineKind::Added => (added + 1, removed),
        LineKind::Removed => (added, removed + 1),
        LineKind::Context => (added, removed),
    });
    let (path, file, line) = (diff.project.clone(), diff.file.clone(), diff.line);
    let review = diff.review;
    let (root, name) = (path.clone(), file.clone());
    let project_path = path.clone();
    let header = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(4.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
        .nucleus_menu(move |view, cx| crate::nucleus_menu::file(view, &root, &name, false, cx))
        .child(div().flex_none().max_w(px(420.0)).truncate().child(diff.file.clone()))
        .child(
            div()
                .flex_none()
                .text_color(theme.faint)
                .child(project)
                .nucleus_menu(move |view, cx| crate::nucleus_menu::project(view, &project_path, cx)),
        )
        .when(added + removed > 0, |this| {
            this.child(div().flex_none().text_color(theme.green).child(format!("+{added}")))
                .child(div().flex_none().text_color(theme.red).child(format!("-{removed}")))
        })
        .child(div().flex_1())
        .child(
            div()
                .id("nucleus-diff-open")
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child("Open file")
                .on_click(cx.listener(move |view, _, window, cx| {
                    if review.is_some_and(|id| crate::review::current_id(view, &path, cx) != Some(id)) {
                        return;
                    }
                    crate::file_view::open_file(view, &path, &file, line, window, cx);
                })),
        );
    let message = |text| div().p(px(12.0)).text_color(theme.faint).child(text).into_any_element();
    let body = match &diff.content {
        None => message(if changes { "reading the diff…" } else { "reading file…" }),
        Some(FileContent::Message(text)) => message(*text),
        Some(FileContent::Image(path, details)) => crate::file_view::image_view(path.clone(), details.clone(), &theme),
        Some(FileContent::Lines(lines)) if lines.is_empty() => {
            message(if changes { "no changes to show" } else { "empty file" })
        }
        Some(FileContent::Lines(lines)) => {
            let lines = lines.clone();
            let count = lines.len();
            let digits = lines.iter().filter_map(|line| line.new.or(line.old)).max().unwrap_or(1).to_string().len();
            let height = px((crate::settings::get(cx).font_size() * crate::settings::get(cx).line_height()).round());
            gpui::uniform_list(
                "nucleus-diff",
                count,
                cx.processor(move |_: &mut WorkspaceView, range: std::ops::Range<usize>, _, cx| {
                    let theme = ui::theme(cx);
                    range
                        .map(|index| {
                            let line = &lines[index];
                            let (marker, background, text) = match line.kind {
                                LineKind::Added => ("+", Some(theme.added), theme.text),
                                LineKind::Removed => ("-", Some(theme.removed), theme.text),
                                LineKind::Context => (" ", None, theme.muted),
                            };
                            let number = |value: Option<usize>| {
                                format!("{:>digits$}", value.map(|value| value.to_string()).unwrap_or_default())
                            };
                            let background =
                                if target.is_some() && line.new == target { Some(theme.selection) } else { background };
                            let content: gpui::AnyElement = match tokens.get(index).filter(|tokens| !tokens.is_empty())
                            {
                                Some(tokens) => {
                                    let highlights: Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> = tokens
                                        .iter()
                                        .map(|(range, token)| {
                                            (
                                                range.clone(),
                                                gpui::HighlightStyle {
                                                    color: Some(crate::editor::token_color(*token, &theme)),
                                                    ..Default::default()
                                                },
                                            )
                                        })
                                        .collect();
                                    gpui::StyledText::new(line.text.clone())
                                        .with_highlights(highlights)
                                        .into_any_element()
                                }
                                None => div().child(line.text.clone()).into_any_element(),
                            };
                            div()
                                .h(height)
                                .w_full()
                                .flex()
                                .gap(px(8.0))
                                .px(px(10.0))
                                .when_some(background, |this, color| this.bg(color))
                                .when(changes, |row| {
                                    row.child(div().flex_none().text_color(theme.faint).child(number(line.old)))
                                })
                                .child(div().flex_none().text_color(theme.faint).child(number(line.new)))
                                .when(changes, |row| row.child(div().flex_none().text_color(text).child(marker)))
                                .child(div().flex_1().min_w_0().truncate().text_color(text).child(content))
                                .into_any_element()
                        })
                        .collect()
                }),
            )
            .track_scroll(&scroll)
            .flex_1()
            .font_family(crate::settings::get(cx).font.clone())
            .text_size(px(crate::settings::get(cx).font_size()))
            .into_any_element()
        }
    };
    Some(div().size_full().flex().flex_col().child(header).child(body).into_any_element())
}

fn status_text(session: &Session) -> String {
    if session.exit.is_none()
        && session.activity == Activity::Idle
        && let Some(at) = session.limited_until()
    {
        return crate::limit::status(at);
    }
    let notice = session.notice.as_ref().filter(|_| session.attention);
    match (session.exit, session.activity, notice) {
        (Some(Some(code)), ..) if code != 0 => format!("exited with code {code}"),
        (Some(_), ..) => "exited".into(),
        (_, Activity::Working, _) if !session.subagents.is_empty() => {
            format!("working, {} subagents", session.subagents.len())
        }
        (_, Activity::Working, _) => "working".into(),
        (_, Activity::Waiting, Some((text, _))) => text.clone(),
        (_, Activity::Waiting, None) => "waiting for a decision".into(),
        _ if session.background => "finished, background tasks running".into(),
        (_, _, Some((text, time))) => format!("{text} · {}", crate::history::relative_age(*time)),
        _ => "idle".into(),
    }
}

pub fn latest(session: &Session) -> Option<String> {
    use crate::messages::Role;
    let message = session.chat.messages.last()?;
    let line = message.text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(match message.role {
        Role::Tool => format!("$ {line}"),
        Role::User => format!("› {line}"),
        Role::Assistant => line.to_string(),
    })
}

fn glyph(session: &Session, theme: &crate::theme::Theme, tick: usize) -> (SharedString, Hsla) {
    crate::sidebar::status_glyph(session, theme, tick).unwrap_or_else(|| ("·".into(), theme.faint))
}

pub fn nucleus_glyph(view: &WorkspaceView, cx: &App) -> Option<(SharedString, Hsla)> {
    let theme = ui::theme(cx);
    let tick = view.store(cx).tick_fast;
    let session = nucleus::session(view, cx)?;
    let session = session.read(cx);
    crate::sidebar::status_glyph(session, &theme, tick)
}

fn notes_width(window: &Window) -> gpui::Pixels {
    (window.viewport_size().width * 0.30).clamp(px(300.0), px(440.0))
}

pub fn frame(id: impl Into<SharedString>, tint: Hsla, selected: bool, theme: &crate::theme::Theme) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .group(id)
        .flex_none()
        .flex()
        .flex_col()
        .bg(theme.surface)
        .border_1()
        .border_color(if selected { theme.accent } else { tint.opacity(0.45) })
}

pub fn title_bar(
    mark: impl IntoElement,
    title: impl Into<SharedString>,
    tint: Hsla,
    selected: bool,
    theme: &crate::theme::Theme,
) -> Div {
    let text = if selected { theme.on_accent } else { theme.text };
    div()
        .flex()
        .items_center()
        .gap(px(note_ui::GAP))
        .pl(px(note_ui::PAD))
        .pr(note_ui::inset())
        .py(px(2.0))
        .bg(if selected { theme.accent } else { tint.opacity(0.14) })
        .child(mark)
        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).text_color(text).child(title.into()))
}

pub fn hover_action(
    id: impl Into<SharedString>,
    group: impl Into<SharedString>,
    label: &'static str,
    tip: &'static str,
    theme: &crate::theme::Theme,
) -> Stateful<Div> {
    note_ui::icon_action(id, label, tip, theme).invisible().group_hover(group.into(), |style| style.visible())
}

#[derive(Clone)]
pub struct DraggedNote {
    pub name: String,
    pub grab: std::rc::Rc<std::cell::Cell<gpui::Point<gpui::Pixels>>>,
}

const NOTES_AREA: &str = "nucleus-notes";

fn note_at(view: &WorkspaceView, drag: &DraggedNote, mouse: gpui::Point<gpui::Pixels>) -> gpui::Point<gpui::Pixels> {
    let origin = view.pane_bounds.borrow().get(NOTES_AREA).map(|area| area.origin).unwrap_or_default();
    mouse - origin - drag.grab.get()
}

pub fn anchor(view: &WorkspaceView, at: gpui::Point<gpui::Pixels>, window: &Window) -> ([f32; 2], Side) {
    let area = view.pane_bounds.borrow().get(NOTES_AREA).copied().unwrap_or_default();
    let at = at - area.origin;
    let side = if at.x + notes_width(window) / 2.0 > area.size.width / 2.0 { Side::Right } else { Side::Left };
    let x = if side == Side::Right { area.size.width - at.x } else { at.x };
    ([f32::from(x).max(0.0), f32::from(at.y).max(0.0)], side)
}

pub fn canvas_menu(position: gpui::Point<gpui::Pixels>) -> Vec<menu::Item> {
    vec![menu::action("New Note Here…", move |view, window, cx| nucleus::new_note(view, Some(position), window, cx))]
}

fn hosted(view: &WorkspaceView, cx: &App) -> bool {
    view.state(cx).is_some_and(|state| state.host.is_some())
}

fn place_note(view: &mut WorkspaceView, drag: &DraggedNote, window: &Window, cx: &mut Context<WorkspaceView>) {
    view.moving_note = None;
    let (position, side) = anchor(view, window.mouse_position() - drag.grab.get(), window);
    if hosted(view, cx) {
        change_note(view, &drag.name, cx, |note| {
            note.position = Some(position);
            note.side = side;
        });
        return;
    }
    let workspace = view.workspace.clone();
    crate::store::store(cx).update(cx, |store, cx| store.place_note(&workspace, &drag.name, position, side, cx));
}

fn remove_note(view: &WorkspaceView, name: &str, cx: &mut App) {
    match hosted(view, cx) {
        true => {
            let action = NucleusAction::Remove { note: name.to_string() };
            crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
        }
        false => remove(&view.workspace, name, cx),
    }
}

pub fn remove(workspace: &str, name: &str, cx: &mut App) {
    crate::store::store(cx).update(cx, |store, cx| {
        if store.remove_note(workspace, name, cx) {
            store.tell_nucleus(workspace, format!("[nucli] the user removed the note {name}."), cx);
        }
    });
}

pub fn edit_text(workspace: &str, name: &str, text: String, cx: &mut App) {
    edit_note(workspace, name, cx, |note| note.text = text.clone());
    crate::store::store(cx).update(cx, |store, cx| {
        store.tell_nucleus(workspace, format!("[nucli] the user edited the note {name}: {text}"), cx)
    });
}

pub fn open_note_editor(
    view: &mut WorkspaceView,
    title: &str,
    text: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    save: impl Fn(String, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
) {
    let item = crate::palette::Item::new("Save", move |view, window, cx| {
        save(std::mem::take(&mut view.prompt_text), view, window, cx);
    });
    let palette = cx.new(|cx| crate::palette::Palette::note_editor(title, text, item, cx));
    view.show_palette(palette, window, cx);
}

fn note_menu(note: &Note) -> Vec<menu::Item> {
    let name = note.name.clone();
    let named = move || name.clone();
    let mut items = Vec::new();
    let (title, rename) = (note.title.clone(), named());
    items.push(menu::action("Rename…", move |view, window, cx| {
        let name = rename.clone();
        crate::actions::prompt(
            view,
            "note title (empty for the default)",
            &title,
            window,
            cx,
            move |text, view, _, cx| change_note(view, &name, cx, |note| note.title = text),
        );
    }));
    let (text, edit) = (note.text.clone(), named());
    items.push(menu::action("Edit Text…", move |view, window, cx| {
        let name = edit.clone();
        open_note_editor(view, "Edit note", &text, window, cx, move |text, view, _, cx| match hosted(view, cx) {
            true => change_note(view, &name, cx, |note| note.text = text),
            false => edit_text(&view.workspace, &name, text, cx),
        });
    }));
    let colors = named();
    items.push(menu::Item::Colors {
        current: note.color,
        run: std::rc::Rc::new(move |color, view, _, cx| change_note(view, &colors, cx, |note| note.color = color)),
    });
    items.push(menu::Item::Separator);
    let fold = named();
    items.push(menu::action(if note.folded { "Unfold" } else { "Fold" }, move |view, _, cx| {
        change_note(view, &fold, cx, |note| note.folded = !note.folded)
    }));
    for (side, label) in [(Side::Left, "Move to the Left Column"), (Side::Right, "Move to the Right Column")] {
        if note.position.is_some() || !note.pinned || note.side != side {
            let dock = named();
            items.push(menu::action(label, move |view, _, cx| {
                change_note(view, &dock, cx, |note| {
                    note.side = side;
                    note.pinned = true;
                    note.position = None;
                })
            }));
        }
    }
    items.push(menu::Item::Separator);
    let remove = named();
    items.push(menu::action("Remove", move |view, _, cx| remove_note(view, &remove, cx)));
    items
}

pub fn progress(text: &str) -> (usize, usize) {
    text.lines().fold((0, 0), |(done, total), line| match crate::chat_text::block(line) {
        crate::chat_text::Block::Item(_, "✓", _) => (done + 1, total + 1),
        crate::chat_text::Block::Item(_, "○", _) => (done, total + 1),
        _ => (done, total),
    })
}

#[cfg(test)]
#[test]
fn multiline_note_round_trips_with_markdown_checklist() {
    let text = "\n## Checklist\n\n- [ ] Open **item**\n    - [x] Nested item\n\n    literal \\n  \n\n";
    let note = Note { text: text.into(), ..Note::default() };
    let json = serde_json::to_string(&note).unwrap();
    let reopened: Note = serde_json::from_str(&json).unwrap();
    assert_eq!(reopened.text, text);
    assert_eq!(progress(&reopened.text), (1, 2));
}

pub fn change_note(
    view: &mut WorkspaceView,
    name: &str,
    cx: &mut Context<WorkspaceView>,
    change: impl FnOnce(&mut Note),
) {
    if !hosted(view, cx) {
        edit_note(&view.workspace, name, cx, change);
        return;
    }
    if nucleus::watch_only(view, cx) {
        return;
    }
    let workspace = view.workspace.clone();
    let Some(before) =
        view.state(cx).and_then(|state| state.nucleus.notes.iter().find(|note| note.name == name).cloned())
    else {
        return;
    };
    let mut after = before.clone();
    change(&mut after);
    for action in crate::uplink::nucleus::note_changes(&before, &after) {
        crate::uplink::remote_actions::nucleus_action(&workspace, action, cx);
    }
    crate::store::store(cx).update(cx, |store, cx| {
        if let Some(known) = store
            .workspace_mut(&workspace)
            .and_then(|state| state.nucleus.notes.iter_mut().find(|note| note.name == after.name))
        {
            *known = after;
        }
        cx.notify();
    });
}

pub fn edit_note(workspace: &str, name: &str, cx: &mut App, change: impl FnOnce(&mut Note)) {
    let store = crate::store::store(cx);
    let Some(mut note) = store
        .read(cx)
        .workspace(workspace)
        .and_then(|state| state.nucleus.notes.iter().find(|note| note.name == name).cloned())
    else {
        return;
    };
    change(&mut note);
    store.update(cx, |store, cx| store.set_note(workspace, note, cx));
}

pub(crate) fn agent_actions(
    view: &WorkspaceView,
    tab: &str,
    owner: Option<&str>,
    group: SharedString,
    cx: &Context<WorkspaceView>,
) -> Div {
    let theme = ui::theme(cx);
    let action = |id: &str, label: &'static str, tip: &'static str| {
        hover_action(format!("agent-{id}-{group}"), group.clone(), label, tip, &theme).cursor_pointer()
    };
    let watched = tab.to_owned();
    let show = action("show", icons::EYE, "Show agent").on_click(cx.listener(move |view, _, window, cx| {
        cx.stop_propagation();
        nucleus::watch(view, Some(watched.clone()), window, cx);
    }));
    let actions = div().flex_none().self_center().flex().gap(px(note_ui::GAP)).child(show);
    if nucleus::watch_only(view, cx) {
        return actions;
    }
    let pending = view.state(cx).and_then(|state| {
        state
            .nucleus
            .ideas
            .iter()
            .filter(|idea| idea.tab.as_deref() == Some(tab) && owner.is_none_or(|id| id == idea.id))
            .find_map(|idea| {
                let crate::ideas::Event::Question { id, .. } = &idea.pending().first()?.event else { return None };
                Some((idea.id.clone(), id.clone()))
            })
    });
    actions.when_some(pending, |this, (idea, question)| {
        this.child(action("answer", icons::REPLY, "Answer").on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            idea_view::answer_dialog(view, &idea, &question, 0, window, cx);
        })))
    })
}

fn change_lines(
    view: &WorkspaceView,
    path: &std::path::Path,
    hosted: Option<&Hosted>,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let store = view.store(cx);
    let (files, stat) = match hosted {
        Some(hosted) => {
            let stat = crate::git::DiffStat { added: hosted.added, removed: hosted.removed, files: hosted.files.len() };
            (hosted.files.clone(), Some(stat))
        }
        None => {
            let mut files: Vec<String> = store
                .changed
                .get(path)
                .into_iter()
                .flatten()
                .map(|file| file.strip_prefix(path).unwrap_or(file).to_string_lossy().into_owned())
                .collect();
            files.sort();
            (files, store.diffstats.get(path).copied())
        }
    };
    if files.is_empty() {
        return vec![div().text_color(theme.faint).child("no uncommitted changes").into_any_element()];
    }
    let total = div()
        .flex()
        .gap(px(note_ui::GAP))
        .pr(px(note_ui::END))
        .text_color(theme.faint)
        .child(format!("{} files", files.len()))
        .children(stat.map(|stat| div().text_color(theme.green).child(format!("+{}", stat.added))))
        .children(stat.map(|stat| div().text_color(theme.red).child(format!("-{}", stat.removed))));
    let rows = files.into_iter().enumerate().map(|(index, file)| {
        let open = active_diff(view, cx).is_some_and(|diff| diff.project == path && diff.file == file);
        let (glyph, color) = icons::file(&file);
        let row = div()
            .id(SharedString::from(format!("note-change-{}-{index}", path.display())))
            .flex()
            .gap(px(note_ui::GAP))
            .pr(px(note_ui::END))
            .when(open, |this| this.bg(theme.selection))
            .hover(|style| style.bg(theme.hover))
            .child(note_ui::mark(glyph, color.color(theme.dark)))
            .child(div().flex_1().min_w_0().truncate().child(file.clone()));
        crate::nucleus_menu::changed_file(row, path.to_path_buf(), file, None, cx).into_any_element()
    });
    vec![
        total.into_any_element(),
        div()
            .id(SharedString::from(format!("note-changes-{}", path.display())))
            .flex()
            .flex_col()
            .max_h(px(200.0))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element(),
    ]
}

fn note_watch_tab<'a>(state: &'a Workspace, note: &Note, has_session: impl FnOnce(&str) -> bool) -> Option<&'a str> {
    let tab = idea_view::of_note(state, note)?.tab.as_deref()?;
    has_session(tab).then_some(tab)
}

fn note_card(view: &WorkspaceView, state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let watched = view.flash.note.as_ref().is_some_and(|(name, at)| *name == note.name && at.elapsed() < FLASH);
    let (glyph, default_tint, title): (SharedString, Hsla, String) = match &note.changes {
        Some(path) => (
            icons::CHANGES.into(),
            theme.cyan,
            format!("changes · {}", state.project(path).map(|project| project.display_name()).unwrap_or_default()),
        ),
        None if note.name == crate::ideas::PLAN => (icons::PLAN.into(), theme.accent, "plan".into()),
        None => {
            let title = idea_view::of_note(state, note).map_or(note.name.as_str(), |idea| idea.title());
            (icons::NOTE.into(), theme.yellow, title.to_string())
        }
    };
    let idea = idea_view::of_note(state, note);
    let color = note.color.or_else(|| idea.and_then(|idea| crate::ideas::color(&state.nucleus.ideas, idea)));
    let tint = color.map_or(default_tint, |color| color.color(theme.dark));
    let title = if note.title.is_empty() { title } else { note.title.clone() };
    let id = SharedString::from(format!("note-{}", note.name));
    let (bounds, key) = (view.pane_bounds.clone(), card_key(&note.name));
    let name = note.name.clone();
    let action = |suffix: &str, label: &'static str, tip: &'static str| {
        hover_action(format!("note-{suffix}-{name}"), id.clone(), label, tip, &theme)
    };
    let questions = idea
        .map_or(0, |idea| idea_view::family(state, idea).iter().map(|member| member.pending().len()).sum::<usize>());
    let (done, total) = if idea.is_some() { (0, 0) } else { progress(&note.text) };
    let tab = note_watch_tab(state, note, |tab| view.store(cx).session(tab).is_some()).map(str::to_string);
    let (fold, remove) = (name.clone(), name.clone());
    let chevron = if note.folded { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    let fold_note = cx.listener(move |view, _, _, cx| {
        cx.stop_propagation();
        change_note(view, &fold, cx, |note| note.folded = !note.folded);
    });
    let chevron = div().flex_none().text_color(if watched { theme.on_accent } else { theme.faint }).child(chevron);
    let own = idea.filter(|idea| note.changes.is_none() && idea.id != crate::ideas::PLAN);
    let status = own.map(|idea| idea_view::card_mark(view, state, idea, cx));
    let reset = match &status {
        Some((idea_view::CardState::Limited(at), ..)) => Some(crate::limit::until(*at)),
        _ => None,
    };
    let (glyph, glyph_tint, words) = match status {
        Some((_, glyph, color, words)) => (glyph, color, Some(words)),
        None => (glyph, tint, None),
    };
    let mark = note_ui::mark(glyph, if watched { theme.on_accent } else { glyph_tint })
        .id(SharedString::from(format!("note-status-{name}")))
        .when_some(words, |this, words| this.tooltip(ui::tooltip(words)));
    let value = (reset.is_some() || total > 0).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(note_ui::GAP))
            .children(reset.map(|at| div().text_color(if watched { theme.on_accent } else { theme.orange }).child(at)))
            .when(total > 0, |this| this.child(note_ui::count(done, total, &theme)))
            .into_any_element()
    });
    let bar = title_bar(mark, title, tint, watched, &theme)
        .id(SharedString::from(format!("note-bar-{name}")))
        .h(px(24.0))
        .child(note_ui::trail_with(
            id.clone(),
            value,
            vec![
                action("remove", icons::CLOSE, "Remove the note")
                    .on_click(cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        remove_note(view, &remove, cx);
                    }))
                    .into_any_element(),
            ],
        ))
        .cursor_pointer();
    let bar = if let Some(tab) = tab {
        bar.child(chevron.id(SharedString::from(format!("note-fold-{name}"))).on_click(fold_note)).on_click(
            cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                nucleus::watch(view, Some(tab.clone()), window, cx);
            }),
        )
    } else {
        bar.child(chevron).on_click(fold_note)
    };
    let mut lines = Vec::new();
    if !note.folded {
        if let Some(path) = &note.changes {
            lines.extend(change_lines(view, path, note.hosted.as_ref(), cx));
        }
        crate::idea_view::rows_top(state, note, &mut lines, cx);
        lines.extend(crate::note_text::rows(view, state, note, cx));
        crate::idea_view::work_rows(view, state, note, &mut lines, cx);
        crate::idea_view::rows_bottom(view, state, note, &mut lines, cx);
    }
    let mut items = note_menu(note);
    let mut own = Vec::new();
    if let Some(path) = &note.changes {
        own = crate::nucleus_menu::project(view, path, cx);
    } else if state.host.is_none()
        && let Some(card) = idea.map(|idea| idea.id.clone())
    {
        own.push(menu::action("Add Item…", move |view, window, cx| {
            crate::nucleus_actions::prompt_item(view, card.clone(), crate::ideas::Status::Todo, window, cx)
        }));
    }
    if !own.is_empty() {
        own.push(menu::Item::Separator);
        items.splice(0..0, own);
    }
    frame(id.clone(), tint, watched, &theme)
        .relative()
        .when(questions > 0, |this| this.border_color(theme.orange))
        .on_drag(DraggedNote { name: name.clone(), grab: Default::default() }, |drag: &DraggedNote, offset, _, cx| {
            drag.grab.set(offset);
            cx.new(|_| gpui::Empty)
        })
        .nucleus_menu(move |_, _| items.clone())
        .child(bar)
        .children(idea.and_then(|idea| idea_view::progress_bar(&idea_view::family(state, idea), tint, &theme)))
        .when(!lines.is_empty(), |this| {
            this.child(
                div().flex().flex_col().gap(px(2.0)).px(px(note_ui::PAD)).pt(px(6.0)).pb(px(8.0)).children(lines),
            )
        })
        .child(
            canvas(move |area, _, _| _ = bounds.borrow_mut().insert(key.clone(), area), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
        .into_any_element()
}

fn card_key(name: &str) -> String {
    format!("note-card-{name}")
}

fn columns(cards: &[(Option<Side>, f32)], room: f32) -> Vec<Side> {
    let mut used = [Side::Left, Side::Right]
        .map(|side| cards.iter().filter(|(pinned, _)| *pinned == Some(side)).map(|(_, height)| height).sum::<f32>());
    let flip = |side: Side| if side == Side::Left { Side::Right } else { Side::Left };
    let mut next = Side::Left;
    cards
        .iter()
        .map(|&(pinned, height)| {
            pinned.unwrap_or_else(|| {
                let other = flip(next);
                let fits = |side: Side| used[side as usize] + height <= room;
                let side = match (fits(next), fits(other)) {
                    (true, _) => next,
                    (false, true) => other,
                    (false, false) if used[other as usize] < used[next as usize] => other,
                    (false, false) => next,
                };
                used[side as usize] += height;
                next = flip(side);
                side
            })
        })
        .collect()
}

fn open_in_normal(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    nucleus::show_direct(view, window, cx);
    view.select_tab(id, window, cx);
}

fn gutter(
    id: &'static str,
    width: gpui::Pixels,
    cards: Vec<AnyElement>,
    scroll: &gpui::ScrollHandle,
) -> Option<AnyElement> {
    (!cards.is_empty()).then(|| {
        div()
            .id(id)
            .track_scroll(scroll)
            .flex_none()
            .w(width)
            .max_h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(8.0))
            .overflow_y_scroll()
            .children(cards)
            .into_any_element()
    })
}

struct Notes {
    left: Option<AnyElement>,
    right: Option<AnyElement>,
    placed: Vec<AnyElement>,
}

fn notes(view: &WorkspaceView, state: &Workspace, window: &Window, cx: &mut Context<WorkspaceView>) -> Notes {
    let width = notes_width(window);
    let viewport = window.viewport_size();
    let area = view.pane_bounds.borrow().get(NOTES_AREA).map_or(viewport, |bounds| bounds.size);
    let moving = view.moving_note.clone();
    let position = |note: &Note| match &moving {
        Some((name, at)) if *name == note.name => Some(*at),
        _ => note
            .position
            .map(|[x, y]| gpui::point(if note.side == Side::Right { area.width - px(x) } else { px(x) }, px(y))),
    };
    let merged = viewport.width - width * 2.0 < px(560.0);
    let shown: Vec<&Note> = state.nucleus.notes.iter().filter(|note| note.tab.is_none()).collect();
    let docked: Vec<(&Note, bool, f32)> = {
        let measured = view.pane_bounds.borrow();
        shown
            .iter()
            .filter(|note| position(note).is_none())
            .map(|note| {
                let height = measured.get(&card_key(&note.name)).map(|card| f32::from(card.size.height));
                (*note, height.is_some(), height.unwrap_or(120.0) + 8.0)
            })
            .collect()
    };
    let cards: Vec<(Option<Side>, f32)> =
        docked.iter().map(|(note, _, height)| (note.pinned.then_some(note.side), *height)).collect();
    let sides = columns(&cards, f32::from(area.height) - 16.0);
    let fresh: Vec<(String, Side)> = docked
        .iter()
        .zip(&sides)
        .filter(|((note, measured, _), _)| !note.pinned && *measured)
        .map(|((note, _, _), side)| (note.name.clone(), *side))
        .collect();
    if !fresh.is_empty() {
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |view, cx| {
                for (name, side) in fresh {
                    change_note(view, &name, cx, |note| {
                        note.side = side;
                        note.pinned = true;
                    });
                }
            })
        });
    }
    let mut sides = sides.into_iter();
    let mut left = Vec::new();
    let mut right = crate::review::cards(view, cx);
    let mut placed = Vec::new();
    let wanted = view.flash.note.as_ref().filter(|_| view.flash.scroll).map(|(name, _)| name.clone());
    let [left_scroll, right_scroll] = &view.flash.columns;
    for note in shown {
        let card = note_card(view, state, note, cx);
        match position(note) {
            Some(at) => {
                let x = at.x.min(area.width - width).max(px(0.0));
                let y = at.y.min(area.height - px(40.0)).max(px(0.0));
                placed.push(
                    div()
                        .id(SharedString::from(format!("note-placed-{}", note.name)))
                        .absolute()
                        .left(x)
                        .top(y)
                        .w(width)
                        .max_h(area.height - y)
                        .overflow_y_scroll()
                        .occlude()
                        .child(card)
                        .into_any_element(),
                );
            }
            None => {
                let (column, scroll) = match sides.next() {
                    Some(Side::Left) if !merged => (&mut left, left_scroll),
                    _ => (&mut right, right_scroll),
                };
                if wanted.as_ref() == Some(&note.name) {
                    scroll.scroll_to_item(column.len());
                }
                column.push(card);
            }
        }
    }
    Notes {
        left: gutter("nucleus-notes-left", width, left, left_scroll),
        right: gutter("nucleus-notes-right", width, right, right_scroll),
        placed,
    }
}

fn header(view: &WorkspaceView, session: &Entity<Session>, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let data = session.read(cx);
    let tick = view.store(cx).tick_fast;
    let (status, color) = glyph(data, &theme, tick);
    let (kind, kind_color) = crate::sidebar::tab_glyph(data);
    let kind_color = kind_color.map(|color| color.color(theme.dark)).unwrap_or(theme.muted);
    let project =
        view.state(cx).and_then(|state| state.project_of(&data.id)).filter(|project| !project.is_scratch()).map(
            |project| {
                let path = project.path.clone();
                div()
                    .flex_none()
                    .text_color(theme.faint)
                    .child(project.display_name())
                    .nucleus_menu(move |view, cx| crate::nucleus_menu::project(view, &path, cx))
            },
        );
    let id = data.id.clone();
    let actions = crate::nucleus_actions::session_menu(view, &id, false, cx);
    let items = actions.clone();
    div()
        .nucleus_menu(move |_, _| items.clone())
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(4.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_none().text_color(color).child(status))
        .child(div().flex_none().text_color(kind_color).child(kind))
        .child(div().flex_none().max_w(px(320.0)).truncate().child(data.display_title()))
        .children(project)
        .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(status_text(data)))
        .when(!actions.is_empty(), |this| {
            this.child(
                div()
                    .id("nucleus-actions")
                    .flex_none()
                    .text_color(theme.faint)
                    .hover(|style| style.text_color(theme.accent))
                    .child(format!("{} actions", icons::ELLIPSIS))
                    .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                        view.open_menu(event.position(), actions.clone(), cx)
                    })),
            )
        })
        .child(
            div()
                .id("nucleus-open")
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child(format!("{} open in tabs", icons::TABS))
                .on_click(cx.listener(move |view, _, window, cx| open_in_normal(view, &id, window, cx))),
        )
        .into_any_element()
}

fn welcome(view: &WorkspaceView, state: &Workspace, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let starting = state.nucleus.starting;
    let profile = state.nucleus.profile.clone();
    let tick = view.store(cx).tick_fast;
    let line = |text: &str, color: Hsla| div().text_color(color).child(text.to_string());
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(div().text_size(px(48.0)).line_height(px(56.0)).text_color(theme.accent).child(icons::NUCLEUS))
        .child(div().font_weight(FontWeight::BOLD).child("NUCLEUS"))
        .child(line("one agent that runs this whole workspace", theme.muted))
        .child(div().h(px(12.0)))
        .child(if starting {
            line(
                &format!(
                    "{} starting {}…",
                    icons::SPINNER[tick % icons::SPINNER.len()],
                    profile.unwrap_or_else(|| "the nucleus".into())
                ),
                theme.accent,
            )
            .into_any_element()
        } else {
            let button = |id: &'static str, text: String| {
                div()
                    .id(id)
                    .px(px(8.0))
                    .border_1()
                    .border_color(theme.accent)
                    .text_color(theme.accent)
                    .hover(|style| style.bg(theme.accent).text_color(theme.on_accent))
                    .child(text)
            };
            let hosted = state.host.is_some();
            let known: Vec<String> = match hosted {
                true => crate::uplink::remote_actions::nucleus_agents(&view.workspace, cx)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
                false => nucleus::profiles(cx).into_iter().map(|item| item.name).collect(),
            };
            let remembered = profile.filter(|name| known.contains(name));
            match remembered {
                _ if hosted && known.is_empty() => {
                    line("its nucleus is not running there; this device can only watch", theme.faint).into_any_element()
                }
                Some(name) => div()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        button("nucleus-start", format!("{} start with {name}", icons::RUN))
                            .on_click(cx.listener(|view, _, window, cx| nucleus::restart(view, true, window, cx))),
                    )
                    .child(
                        div()
                            .id("nucleus-choose")
                            .text_color(theme.faint)
                            .hover(|style| style.text_color(theme.accent))
                            .child(format!("{} another agent", icons::AGENT))
                            .on_click(cx.listener(|view, _, window, cx| nucleus::choose(view, window, cx))),
                    )
                    .into_any_element(),
                None => button("nucleus-choose", format!("{} choose the agent that runs it", icons::AGENT))
                    .on_click(cx.listener(|view, _, window, cx| nucleus::choose(view, window, cx)))
                    .into_any_element(),
            }
        })
        .into_any_element()
}

pub fn render(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let Some(state) = view.state(cx).cloned() else { return div().into_any_element() };
    if !cx.has_active_drag() {
        view.moving_note = None;
    }
    let active = state.nucleus.tabs.active();
    let watched = match active {
        Tab::Session(id) => view.store(cx).session(id).cloned(),
        _ => None,
    };
    let main = match active {
        Tab::Board => crate::board_view::render(view, &state, window, cx),
        Tab::Session(_) if let Some(session) = watched => div()
            .size_full()
            .flex()
            .flex_col()
            .child(header(view, &session, cx))
            .child(div().flex_1().min_h_0().child(session))
            .into_any_element(),
        Tab::Chat | Tab::Session(_) => state
            .nucleus
            .shown_tab()
            .and_then(|id| view.store(cx).session(id))
            .map(|session| div().size_full().child(session.clone()).into_any_element())
            .unwrap_or_else(|| welcome(view, &state, cx)),
        Tab::Diff(..) if active_diff(view, cx).is_some() => {
            diff_view(view, cx).unwrap_or_else(|| div().into_any_element())
        }
        Tab::File(project, file) | Tab::Diff(project, file) => {
            let editor = crate::file_view::editor_for(view, project, file, cx);
            let data = editor.read(cx);
            let fallback_focus = (!matches!(data.content, crate::editor::Content::Text)).then(|| data.focus.clone());
            div()
                .id("nucleus-file-body")
                .size_full()
                .when_some(fallback_focus, |this, focus| this.track_focus(&focus))
                .child(crate::file_view::body(&editor, cx))
                .into_any_element()
        }
        Tab::Project(path) => crate::overview::project(view, path, cx),
        Tab::View(kind, _) if kind.list() => crate::sidebar::render(view, *kind, cx),
        Tab::View(kind, _) => crate::panel::render(view, *kind, window, cx),
    };
    let terminal = crate::panel::terminal_panel(view, window, cx);
    if *active == Tab::Board {
        return div()
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .child(main)
            .children(terminal)
            .into_any_element();
    }
    let Notes { left, right, placed } = notes(view, &state, window, cx);
    view.flash.scroll = false;
    let bounds = view.pane_bounds.clone();
    let overlay = matches!(active, Tab::Chat | Tab::Session(_));
    let width = notes_width(window);
    let roomy = window.viewport_size().width - width * 2.0 >= px(560.0);
    let pad = if overlay && roomy && (left.is_some() || right.is_some()) { width } else { px(0.0) };
    let float = |gutter: Option<AnyElement>, left: bool| {
        gutter.map(|gutter| match overlay {
            true => div()
                .absolute()
                .top_0()
                .max_h_full()
                .when(left, |this| this.left_0())
                .when(!left, |this| this.right_0())
                .child(gutter)
                .into_any_element(),
            false => gutter,
        })
    };
    let (left, right) = (float(left, true), float(right, false));
    let (before, after) = if overlay { (None, left) } else { (left, None) };
    let canvas_row =
        div()
            .id("nucleus-canvas")
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(theme.background)
            .child(
                canvas(move |area, _, _| _ = bounds.borrow_mut().insert(NOTES_AREA.into(), area), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_drag_move(cx.listener(|view, event: &gpui::DragMoveEvent<DraggedNote>, _, cx| {
                let drag = event.drag(cx).clone();
                view.moving_note = Some((drag.name.clone(), note_at(view, &drag, event.event.position)));
                cx.notify();
            }))
            .children(before)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(pad)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().w_full().flex_1().min_h_0().child(main)),
            )
            .children(right)
            .children(after)
            .children(placed)
            .when(cx.has_active_drag(), |this| {
                this.child(
                    div().id("nucleus-drop").absolute().top_0().left_0().size_full().on_drop(
                        cx.listener(|view, drag: &DraggedNote, window, cx| place_note(view, drag, window, cx)),
                    ),
                )
            });
    div().flex().flex_col().flex_1().min_h_0().w_full().child(canvas_row).children(terminal).into_any_element()
}

fn shown_session(view: &WorkspaceView, cx: &App) -> Option<Entity<Session>> {
    if nucleus::shown(view, cx) {
        let tab = view.state(cx).and_then(|state| state.nucleus.shown_tab().cloned());
        tab.and_then(|id| view.store(cx).session(&id).cloned())
    } else {
        view.selected_session(cx)
    }
}

pub fn toggle_chat(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if let Some(session) = shown_session(view, cx) {
        session.update(cx, |session, cx| session.toggle_chat(window, cx));
    }
}

pub fn copy_chat(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(session) = shown_session(view, cx) else { return };
    copy_conversation(&session, cx);
}

pub fn copy_conversation(session: &Entity<Session>, cx: &mut App) {
    let session = session.read(cx);
    if session.chat.messages.is_empty() {
        return;
    }
    let text = session.chat.markdown(&session.display_title());
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
}

pub fn step(view: &mut WorkspaceView, offset: isize, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(tab) = view.state(cx).map(|state| state.nucleus.tabs.step(offset)) else { return };
    nucleus::select_tab(view, tab, window, cx);
}

pub fn register(root: Stateful<gpui::Div>, cx: &mut Context<WorkspaceView>) -> Stateful<gpui::Div> {
    root.on_action(cx.listener(|view, _: &Close, window, cx| {
        if view.settings.is_some() {
            crate::settings_view::close(view, window, cx);
        } else if let Some(tab) = view.state(cx).map(|state| state.nucleus.tabs.active().clone()) {
            nucleus::close_tab(view, &tab, window, cx);
        }
    }))
    .on_action(cx.listener(|view, _: &NextTab, window, cx| step(view, 1, window, cx)))
    .on_action(cx.listener(|view, _: &PreviousTab, window, cx| step(view, -1, window, cx)))
    .on_action(cx.listener(|view, _: &TabSwitcher, window, cx| step(view, 1, window, cx)))
    .on_action(cx.listener(|view, _: &TabSwitcherBack, window, cx| step(view, -1, window, cx)))
    .on_action(cx.listener(|view, _: &FilterList, window, cx| {
        let kind = match view.state(cx).map(|state| state.nucleus.tabs.active()) {
            Some(Tab::View(kind, _)) if kind.list() => *kind,
            _ => View::Projects,
        };
        nucleus::open_view(view, kind, window, cx);
        if let Some(filter) = view.filters.get(&kind) {
            window.focus(&filter.focus_handle(cx), cx);
        }
    }))
    .on_action(cx.listener(|view, _: &ShowProjects, window, cx| nucleus::open_view(view, View::Projects, window, cx)))
    .on_action(cx.listener(|view, _: &ShowAgents, window, cx| nucleus::open_view(view, View::Agents, window, cx)))
    .on_action(cx.listener(|view, _: &ShowHistory, window, cx| nucleus::open_view(view, View::History, window, cx)))
    .on_action(cx.listener(|view, _: &ShowFiles, window, cx| nucleus::open_view(view, View::Files, window, cx)))
    .on_action(cx.listener(|view, _: &ShowChanges, window, cx| nucleus::open_view(view, View::Changes, window, cx)))
    .on_action(cx.listener(|view, _: &ShowCommits, window, cx| nucleus::open_view(view, View::Commits, window, cx)))
    .on_action(cx.listener(|view, _: &RenameTab, window, cx| {
        let Some(Tab::Session(id)) = view.state(cx).map(|state| state.nucleus.tabs.active().clone()) else { return };
        crate::actions::begin_rename(view, crate::window::Rename::Tab(id), window, cx);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::LineKind;

    #[test]
    fn watches_the_session_assigned_to_a_task_note() {
        let mut state = Workspace::new("Workspace");
        state.nucleus.ideas.push(crate::ideas::Idea {
            id: "task".into(),
            note: Some("card".into()),
            tab: Some("agent-tab".into()),
            ..Default::default()
        });
        let note = Note { name: "card".into(), folded: true, ..Default::default() };
        assert_eq!(note_watch_tab(&state, &note, |tab| tab == "agent-tab"), Some("agent-tab"));
        assert_eq!(note_watch_tab(&state, &note, |_| false), None);
        let sticky = Note { name: "sticky".into(), ..Default::default() };
        assert_eq!(note_watch_tab(&state, &sticky, |_| true), None);
    }

    #[test]
    fn previews_unchanged_files_and_keeps_explicit_diffs() {
        let root = std::env::temp_dir().join(format!("nucli-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let git = |args: &[&str]| crate::git::run_checked(&root, args).unwrap();
        git(&["init", "-q"]);
        let text = root.join("sample.txt");
        let png = root.join("sample.png");
        let svg = root.join("sample.svg");
        let empty = root.join("empty");
        let binary = root.join("sample.bin");
        std::fs::write(&text, "before\n").unwrap();
        image::RgbImage::new(1, 1).save(&png).unwrap();
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#).unwrap();
        std::fs::write(&empty, []).unwrap();
        std::fs::write(&binary, [255, 254, 253]).unwrap();
        git(&["add", "--", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=",
            "commit",
            "-qm",
            "add fixtures",
        ]);
        assert!(crate::git::status(&root).unwrap().changes.is_empty());

        assert!(matches!(preview(png), FileContent::Image(_, details) if details.starts_with("1×1")));
        assert!(matches!(preview(svg), FileContent::Image(_, _)));
        assert!(
            matches!(preview(text.clone()), FileContent::Lines(lines) if lines == crate::git::text_lines("before"))
        );
        assert!(matches!(preview(empty), FileContent::Lines(lines) if lines.is_empty()));
        assert!(matches!(preview(binary), FileContent::Message("binary preview unavailable")));
        assert!(matches!(preview(root.join("missing")), FileContent::Message("could not read file")));

        std::fs::write(&text, "after\n").unwrap();
        assert!(matches!(preview(text), FileContent::Lines(lines) if lines == crate::git::text_lines("after")));
        let FileContent::Lines(lines) = load_diff(&root, "sample.txt") else { panic!("expected diff lines") };
        assert_eq!(
            lines.iter().map(|line| (line.kind, line.text.as_str())).collect::<Vec<_>>(),
            [(LineKind::Removed, "before"), (LineKind::Added, "after")]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn alternates_the_columns() {
        let cards = [(None, 10.0); 4];
        assert_eq!(columns(&cards, 100.0), [Side::Left, Side::Right, Side::Left, Side::Right]);
    }

    #[test]
    fn moves_a_card_to_the_column_with_room() {
        let cards = [(None, 90.0), (None, 20.0), (None, 30.0), (None, 20.0)];
        assert_eq!(columns(&cards, 100.0), [Side::Left, Side::Right, Side::Right, Side::Right]);
    }

    #[test]
    fn keeps_a_card_on_the_side_the_user_chose() {
        let cards = [(Some(Side::Right), 10.0), (None, 10.0), (None, 10.0), (Some(Side::Left), 10.0)];
        assert_eq!(columns(&cards, 100.0), [Side::Right, Side::Left, Side::Right, Side::Left]);
    }

    #[test]
    fn folding_does_not_move_cards() {
        let mut cards = vec![(None, 40.0), (None, 40.0), (None, 40.0)];
        let sides = columns(&cards, 100.0);
        for (card, side) in cards.iter_mut().zip(&sides) {
            card.0 = Some(*side);
        }
        cards[0].1 = 8.0;
        cards[1].1 = 300.0;
        assert_eq!(columns(&cards, 100.0), sides);
        cards.push((None, 10.0));
        assert_eq!(columns(&cards, 100.0)[..3], sides[..]);
    }

    #[test]
    fn places_every_card_when_both_columns_are_full() {
        let cards = [(None, 50.0), (None, 30.0), (None, 40.0), (None, 40.0)];
        assert_eq!(columns(&cards, 10.0), [Side::Left, Side::Right, Side::Right, Side::Left]);
    }

    #[test]
    fn counts_the_checklist() {
        assert_eq!(super::progress("# goal\n- [x] a\n  - [ ] b\n- c\n- [X] d"), (2, 3));
        assert_eq!(super::progress("plain"), (0, 0));
    }
}
