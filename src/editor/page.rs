use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Pixels, ScrollStrategy, Styled, Task, Window, div, px,
};
use nucli_core::page::{Drawing, Highlighter, Look, Matcher, Picture, Place, Reader, ReaderEvent, Source, place};

use super::{
    Content, DocumentEnd, DocumentStart, Editor, EditorEvent, MoveDown, MoveUp, PageDown, PageUp, Pos, cell, file_text,
};
use crate::backend::Backend;
use crate::commands::{self, NextChange, PreviousChange};
use crate::find::Query;
use crate::git::LineKind;
use crate::settings;
use crate::store;
use crate::terminal::view::font;
use crate::ui;

const PICTURE: u64 = 16 * 1024 * 1024;
const STILL: u32 = 1280;
const LINES: f32 = 3.0;

pub struct Shown {
    reader: Entity<Reader>,
    edits: Option<u64>,
}

pub struct FromFile {
    pub backend: Backend,
    pub project: PathBuf,
    pub folder: PathBuf,
}

pub fn flat(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

pub fn target(project: &Path, folder: &Path, path: &str) -> PathBuf {
    match path.strip_prefix('/') {
        Some(rest) if !project.as_os_str().is_empty() => flat(&project.join(rest)),
        _ => flat(&folder.join(path)),
    }
}

fn inside(path: &Path, roots: &[&Path]) -> Result<PathBuf, String> {
    let path = path.canonicalize().map_err(|_| "not found")?;
    let within =
        |root: &&Path| !root.as_os_str().is_empty() && root.canonicalize().is_ok_and(|root| path.starts_with(root));
    if roots.iter().any(within) { Ok(path) } else { Err("outside the project".into()) }
}

fn is_clip(path: &Path) -> bool {
    use std::io::Read;
    let mut start = [0; 12];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));
    read.is_ok() && (&start[4..8] == b"ftyp" || start.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]))
}

fn first_still(path: &Path) -> Result<Drawing, String> {
    let still = is_clip(path).then(|| crate::video::stills(path, &[0.0], STILL).pop().flatten()).flatten();
    still.map(nucli_core::page::still).ok_or_else(|| "no picture".to_string())
}

impl Source for FromFile {
    fn look(&self, window: &Window, cx: &App) -> Look {
        let settings = settings::here(cx);
        let (size, cell) = cell(settings, window);
        Look {
            theme: ui::theme(cx),
            font: font(settings.editor_font(), false, false, settings.ligatures),
            size: size.into(),
            advance: cell.width.into(),
            selectable: true,
            centered: true,
            tip: Some(Rc::new(|text, window, cx| ui::tooltip(text)(window, cx))),
        }
    }

    fn media(&self, picture: &Picture, cx: &mut App) -> Task<Result<Drawing, String>> {
        let Place::File { path, .. } = place(&picture.src) else { return Task::ready(Err("not a file".into())) };
        let (path, video) = (target(&self.project, &self.folder, &path), picture.video);
        if let Backend::Remote { key, .. } = &self.backend {
            if video {
                return Task::ready(Err("on the other computer".into()));
            }
            let (root, path) = match crate::uplink::files::source(key, &path.to_string_lossy(), cx) {
                Ok(source) => source,
                Err(reason) => return Task::ready(Err(reason)),
            };
            let fetched = crate::uplink::files::download_media(*key, Path::new(&root), &path, PICTURE, cx);
            return cx.background_executor().spawn(async move {
                let file = fetched.await.ok_or("not found")?;
                let drawing = nucli_core::page::picture(&file);
                let _ = std::fs::remove_file(&file);
                let _ = file.parent().map(std::fs::remove_dir);
                drawing
            });
        }
        let (project, folder) = (self.project.clone(), self.folder.clone());
        cx.background_executor().spawn(async move {
            let path = inside(&path, &[&project, &folder])?;
            if video { first_still(&path) } else { nucli_core::page::picture(&path) }
        })
    }

    fn highlighter(&self) -> Option<Highlighter> {
        Some(crate::chat_text::line_tokens)
    }
}

pub fn matches(query: &Query, text: &str) -> Vec<std::ops::Range<usize>> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    let mut found = Vec::new();
    query.walk_lines(text.split('\n').map(|line| (line, false)), |hit, _| {
        if let (Some(from), Some(to)) = (starts.get(hit.start.row), starts.get(hit.end.row)) {
            found.push(from + hit.start.col..to + hit.end.col);
        }
    });
    found
}

impl Editor {
    pub fn is_page(&self) -> bool {
        self.content == Content::Text && !self.deleted() && self.current_language() == Some("Markdown")
    }

    pub fn is_formatted(&self) -> bool {
        self.formatted && self.is_page()
    }

    pub fn set_formatted(&mut self, formatted: bool, cx: &mut Context<Self>) {
        if self.formatted == formatted {
            return;
        }
        if self.is_formatted() {
            self.follow_page(cx);
            self.reveal(self.cursor, ScrollStrategy::Top);
            self.exact = true;
        } else if self.is_page() {
            let row = self.line(self.top_index()).row;
            self.reveal(Pos { row, col: 0 }, ScrollStrategy::Top);
        }
        self.formatted = formatted;
        cx.notify();
    }

    fn top_index(&self) -> usize {
        let state = self.scroll.0.borrow();
        let count = if self.lines.is_empty() { self.rows.len() } else { self.lines.len() };
        let above = |height: Pixels| -state.base_handle.offset().y / height.max(px(1.0)) * count as f32;
        state.last_item_size.map_or(0, |size| above(size.contents.height).round() as usize)
    }

    pub fn toggle_formatted(&mut self, cx: &mut Context<Self>) {
        if !self.is_page() {
            return;
        }
        let formatted = !self.formatted;
        self.set_formatted(formatted, cx);
        store::store(cx).update(cx, |store, cx| {
            store.ui.formatted = formatted;
            store.changed(cx);
        });
    }

    pub fn open_formatted(&mut self, cx: &mut Context<Self>) {
        let formatted = self.commit.is_none() && store::store(cx).read(cx).ui.formatted;
        self.set_formatted(formatted, cx);
    }

    pub fn show_heading(&mut self, name: &str, cx: &mut Context<Self>) {
        self.formatted = true;
        self.reveal = None;
        let reader = self.reader(cx);
        reader.update(cx, |reader, cx| reader.show_anchor(name, cx));
        cx.notify();
    }

    pub fn page_lines(&self, cx: &App) -> Option<(usize, usize)> {
        let (first, next) = self.page.as_ref().filter(|_| self.is_formatted())?.reader.read(cx).selected_lines()?;
        let lines: Vec<&str> =
            self.rows.iter().filter(|row| row.kind != LineKind::Removed).map(|row| row.text.trim()).collect();
        let until = next.map_or(lines.len(), |next| next - 1).min(lines.len());
        let last = lines[..until].iter().rposition(|line| !line.is_empty()).map_or(first, |at| at + 1);
        Some((first, last.max(first)))
    }

    fn row_line(&self, row: usize) -> usize {
        self.rows.iter().take(row + 1).filter(|row| row.kind != LineKind::Removed).count().max(1)
    }

    fn follow_page(&mut self, cx: &App) {
        let Some(line) = self.page.as_ref().and_then(|page| page.reader.read(cx).top_line()) else { return };
        let rows = self.rows.iter().enumerate().filter(|(_, row)| row.kind != LineKind::Removed);
        if let Some((row, _)) = rows.into_iter().nth(line.saturating_sub(1)) {
            self.cursor = Pos { row, col: 0 };
            self.anchor = None;
        }
    }

    fn reader(&mut self, cx: &mut Context<Self>) -> Entity<Reader> {
        if let Some(page) = &self.page {
            return page.reader.clone();
        }
        let source = FromFile {
            backend: self.backend.clone(),
            project: self.project.clone(),
            folder: self.full.parent().map(Path::to_path_buf).unwrap_or_default(),
        };
        let reader = cx.new(|cx| Reader::new(source, cx));
        cx.subscribe(&reader, |editor, _, event, cx| match event {
            ReaderEvent::Open(url) => cx.emit(EditorEvent::Open(url.clone())),
            ReaderEvent::Menu(position) => cx.emit(EditorEvent::Menu(*position)),
            ReaderEvent::Scrolled => {
                editor.follow_page(cx);
                cx.notify();
            }
        })
        .detach();
        self.page = Some(Shown { reader: reader.clone(), edits: None });
        reader
    }

    fn finder(&self, cx: &App) -> (Option<Matcher>, Option<usize>) {
        let Some(find) = &self.find else { return (None, None) };
        let text = &find.input.read(cx).text;
        let query = (!text.is_empty()).then(|| Query::new(text, store::store(cx).read(cx).ui.find).ok()).flatten();
        let matcher = query.map(|query| Rc::new(move |text: &str| matches(&query, text)) as Matcher);
        (matcher, find.hits.get(find.current).map(|hit| self.row_line(hit.start.row)))
    }

    pub fn go_to_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.added + self.removed > 0 {
            self.set_formatted(false, cx);
            self.jump_change(forward, cx);
        }
    }

    fn page_scroll(&mut self, by: Pixels, cx: &mut Context<Self>) {
        self.reader(cx).update(cx, |reader, cx| reader.scroll(by, cx));
    }

    pub(super) fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let reader = self.reader(cx);
        let edits = self.edits;
        if let Some(page) = self.page.as_mut().filter(|page| page.edits != Some(edits)) {
            page.edits = Some(edits);
            let text = file_text(&self.rows, self.trailing_newline);
            reader.update(cx, |reader, cx| reader.set_text(text, cx));
        }
        if let Some((pos, _)) = self.reveal.take() {
            let line = self.row_line(pos.row);
            reader.update(cx, |reader, cx| reader.show_line(line, cx));
        }
        let (matcher, line) = self.finder(cx);
        reader.update(cx, |reader, _| reader.set_matcher(matcher, line));
        let step = px(settings::here(cx).editor_font_size() * 1.6 * LINES);
        let edge = |end: bool| {
            let reader = reader.clone();
            move |_: &mut Editor, cx: &mut Context<Editor>| {
                reader.update(cx, |reader, cx| reader.scroll_to_edge(end, cx))
            }
        };
        let (top, bottom) = (edge(false), edge(true));
        let (up, down, copied, all) = (reader.clone(), reader.clone(), reader.clone(), reader.clone());
        div()
            .id("editor-page")
            .key_context("FileView")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .when(self.find.is_some(), |this| this.pt(px(settings::here(cx).ui_line(1.6) + 18.0)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|editor, _, window, cx| window.focus(&editor.focus, cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|editor, _, window, cx| window.focus(&editor.focus, cx)),
            )
            .on_action(cx.listener(|editor, _: &commands::Find, window, cx| editor.open_find(false, window, cx)))
            .on_action(cx.listener(|editor, _: &commands::Replace, window, cx| {
                editor.set_formatted(false, cx);
                editor.open_find(true, window, cx);
            }))
            .on_action(cx.listener(|editor, _: &commands::HideFileView, window, cx| match editor.find.is_some() {
                true => editor.close_find(window, cx),
                false => cx.propagate(),
            }))
            .on_action(cx.listener(|editor, _: &commands::FindNext, _, cx| editor.find_step(1, cx)))
            .on_action(cx.listener(|editor, _: &commands::FindPrevious, _, cx| editor.find_step(-1, cx)))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(|editor, _: &commands::ToggleFormatted, _, cx| editor.toggle_formatted(cx)))
            .on_action(cx.listener(|editor, _: &NextChange, _, cx| editor.go_to_change(true, cx)))
            .on_action(cx.listener(|editor, _: &PreviousChange, _, cx| editor.go_to_change(false, cx)))
            .on_action(cx.listener(move |editor, _: &MoveUp, _, cx| editor.page_scroll(-step, cx)))
            .on_action(cx.listener(move |editor, _: &MoveDown, _, cx| editor.page_scroll(step, cx)))
            .on_action(cx.listener(move |_, _: &PageUp, _, cx| up.update(cx, |up, cx| up.scroll_page(false, cx))))
            .on_action(
                cx.listener(move |_, _: &PageDown, _, cx| down.update(cx, |down, cx| down.scroll_page(true, cx))),
            )
            .on_action(cx.listener(move |editor, _: &DocumentStart, _, cx| top(editor, cx)))
            .on_action(cx.listener(move |editor, _: &DocumentEnd, _, cx| bottom(editor, cx)))
            .on_action(
                cx.listener(move |_, _: &commands::SelectAll, _, cx| all.update(cx, |all, cx| all.select_all(cx))),
            )
            .on_action(cx.listener(move |_, _: &commands::Copy, _, cx| {
                if let Some(text) = copied.read(cx).selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .child(reader)
            .children(self.find_bar(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::Options;

    #[test]
    fn resolves_links_from_the_folder_and_from_the_project() {
        let at = |path: &str| target(Path::new("/work/garden"), Path::new("/work/garden/docs"), path);
        assert_eq!(at("plan.md"), Path::new("/work/garden/docs/plan.md"));
        assert_eq!(at("../img/./bed.png"), Path::new("/work/garden/img/bed.png"));
        assert_eq!(at("/img/bed.png"), Path::new("/work/garden/img/bed.png"));
        assert_eq!(target(Path::new(""), Path::new("/notes"), "/etc/x"), Path::new("/etc/x"));
    }

    #[test]
    fn pictures_stay_in_the_project() {
        let root = std::env::temp_dir().join(format!("nucli-page-{}", std::process::id()));
        std::fs::create_dir_all(root.join("project/docs")).unwrap();
        std::fs::write(root.join("project/bed.png"), "x").unwrap();
        std::fs::write(root.join("outside.png"), "x").unwrap();
        let (project, folder) = (root.join("project"), root.join("project/docs"));
        let allowed = |path: &str| inside(&target(&project, &folder, path), &[&project, &folder]);
        assert!(allowed("../bed.png").is_ok());
        assert_eq!(allowed("../../outside.png"), Err("outside the project".to_string()));
        assert_eq!(allowed("missing.png"), Err("not found".to_string()));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("outside.png"), root.join("project/link.png")).unwrap();
            assert_eq!(allowed("../link.png"), Err("outside the project".to_string()));
        }
        assert!(!is_clip(&root.join("project/bed.png")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn finds_matches_on_every_line_of_a_run() {
        let query = Query::new("bed", Options::default()).unwrap();
        assert_eq!(matches(&query, "bed one\ntwo Beds"), vec![0..3, 12..15]);
    }
}
