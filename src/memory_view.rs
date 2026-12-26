mod open;
mod table;

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Pixels,
    ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, point, px,
};

use crate::commands::{Close, Find};
use crate::motion::{self, Fade, Pose};
use crate::nucleus::memory::facts::{self, Fact};
use crate::settings_view::{self, undo};
use crate::text_input::{InputEvent, SelectAll, TextInput};
use crate::window::WorkspaceView;
use crate::{actions, icons, menu, nucleus, ui};
use table::{Fit, Sort};

const EVERY: Duration = Duration::from_secs(2);
const PAGE: isize = 10;
const STRIP: undo::Place = |view| Some(&mut view.memory.dialog.as_mut()?.undo);

type Known = Option<Rc<Vec<Fact>>>;

pub struct State {
    known: HashMap<String, Known>,
    asked: Vec<String>,
    reading: Option<Task<()>>,
    dialog: Option<Dialog>,
    left: Option<Dialog>,
    fade: Fade,
}

impl Default for State {
    fn default() -> State {
        State {
            known: HashMap::new(),
            asked: Vec::new(),
            reading: None,
            dialog: None,
            left: None,
            fade: Fade::new(motion::BASE),
        }
    }
}

struct Dialog {
    workspace: String,
    search: Entity<TextInput>,
    selected: Option<PathBuf>,
    sort: Sort,
    fit: Cell<Fit>,
    scroll: ScrollHandle,
    grabbed: Option<Pixels>,
    open: Option<open::Open>,
    undo: undo::Strip,
    _events: Subscription,
}

impl State {
    pub fn is_open(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn facts(&self, workspace: &str) -> Option<Rc<Vec<Fact>>> {
        self.known.get(workspace).map(|known| known.clone().unwrap_or_default())
    }

    fn rows(&self, cx: &App) -> Vec<(Fact, String)> {
        let Some(dialog) = &self.dialog else { return Vec::new() };
        let facts = self.facts(&dialog.workspace).unwrap_or_default();
        table::rows(&facts, &dialog.query(cx), dialog.sort)
    }

    fn beside(&self, file: &Path, cx: &App) -> Option<PathBuf> {
        let rows = self.rows(cx);
        let at = rows.iter().position(|(fact, _)| fact.file == file)?;
        let next = rows.get(at + 1).or_else(|| rows.get(at.checked_sub(1)?))?;
        Some(next.0.file.clone())
    }
}

impl Dialog {
    fn query(&self, cx: &App) -> String {
        self.search.read(cx).text.trim().to_lowercase()
    }
}

fn folder(workspace: &str) -> PathBuf {
    nucleus::memory::folder(&nucleus::folder(workspace))
}

fn polled(view: &WorkspaceView, cx: &App) -> Vec<String> {
    let mut ids = settings_view::memory::wanted(view, cx);
    ids.extend(view.memory.dialog.as_ref().map(|dialog| dialog.workspace.clone()).filter(|id| !ids.contains(id)));
    ids
}

fn refresh(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    view.memory.reading = Some(cx.spawn(async move |view, cx| {
        loop {
            let asked = view.update(cx, |view, cx| {
                let ids = polled(view, cx);
                if ids.is_empty() {
                    view.memory.reading = None;
                }
                ids
            });
            let Some(ids) = asked.ok().filter(|ids| !ids.is_empty()) else { return };
            let read = cx.background_executor().spawn(async move {
                let known = |id: String| (facts::read(&folder(&id)), id);
                ids.into_iter().map(known).collect::<Vec<_>>()
            });
            let read = read.await;
            if view.update(cx, |view, cx| apply(view, read, cx)).is_err() {
                return;
            }
            cx.background_executor().timer(EVERY).await;
        }
    }));
}

fn apply(view: &mut WorkspaceView, read: Vec<(Option<Vec<Fact>>, String)>, cx: &mut Context<WorkspaceView>) {
    for (facts, id) in read {
        let dialog = view.memory.dialog.as_mut().filter(|dialog| dialog.workspace == id);
        let gone =
            dialog.is_some_and(|dialog| open::follow(&mut dialog.open, facts.as_deref().unwrap_or_default(), cx));
        if gone {
            actions::in_window(&view.workspace, cx, |view, window, cx| view.focus_current(window, cx));
            cx.notify();
        }
        let facts = facts.map(Rc::new);
        if view.memory.known.get(&id) != Some(&facts) {
            view.memory.known.insert(id, facts);
            cx.notify();
        }
    }
}

pub fn ensure(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let wanted = polled(view, cx);
    let memory = &mut view.memory;
    let missing = wanted.iter().any(|id| !memory.known.contains_key(id));
    if !wanted.is_empty() && (memory.reading.is_none() || missing && memory.asked != wanted) {
        memory.asked = wanted;
        refresh(view, cx);
    }
}

pub fn show(view: &mut WorkspaceView, workspace: String, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.store(cx).workspace(&workspace).is_none_or(|state| state.host.is_some()) {
        let detail = "The Nucleus of this workspace keeps it there. Open it in Nucli on that computer.";
        return actions::alert(&view.workspace, "The memory is on the other computer", detail.into(), cx);
    }
    if view.memory.known.contains_key(&workspace) {
        return present(view, workspace, window, cx);
    }
    let dir = folder(&workspace);
    let read = cx.background_executor().spawn(async move { facts::read(&dir) });
    cx.spawn_in(window, async move |view, cx| {
        let read = read.await;
        let _ = view.update_in(cx, |view, window, cx| {
            apply(view, vec![(read, workspace.clone())], cx);
            present(view, workspace, window, cx);
        });
    })
    .detach();
}

fn present(view: &mut WorkspaceView, workspace: String, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.memory.dialog.as_ref().is_some_and(|dialog| dialog.workspace == workspace) {
        return view.focus_current(window, cx);
    }
    crate::markup::open::leave(view, cx);
    leave(view, cx);
    let search = cx.new(|cx| TextInput::new("Search", cx));
    let events = cx.subscribe_in(&search, window, typed);
    view.memory.dialog = Some(Dialog {
        workspace: workspace.clone(),
        search,
        selected: None,
        sort: Default::default(),
        fit: Default::default(),
        scroll: ScrollHandle::new(),
        grabbed: None,
        open: None,
        undo: Default::default(),
        _events: events,
    });
    refresh(view, cx);
    open::resume(view, &workspace, window, cx);
    view.focus_current(window, cx);
    cx.notify();
}

pub fn leave(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(dialog) = view.memory.dialog.take() else { return };
    open::keep(&dialog, cx);
    view.memory.left = Some(dialog);
}

fn close(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    leave(view, cx);
    view.focus_current(window, cx);
    cx.notify();
}

pub fn focus(view: &WorkspaceView, window: &mut Window, cx: &mut App) -> bool {
    let Some(dialog) = &view.memory.dialog else { return false };
    let handle = open::focus(dialog, window, cx).unwrap_or_else(|| dialog.search.focus_handle(cx));
    window.focus(&handle, cx);
    true
}

fn typed(
    view: &mut WorkspaceView,
    input: &Entity<TextInput>,
    event: &InputEvent,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    match event {
        InputEvent::Changed => {
            if let Some(dialog) = &mut view.memory.dialog {
                dialog.selected = None;
                dialog.scroll.set_offset(point(px(0.0), px(0.0)));
            }
            cx.notify();
        }
        InputEvent::Cancel if input.read(cx).text.is_empty() => close(view, window, cx),
        InputEvent::Cancel => input.update(cx, |input, cx| input.clear(cx)),
        InputEvent::Up => step(view, -1, cx),
        InputEvent::Down => step(view, 1, cx),
        InputEvent::Submit => {
            let Some(dialog) = &view.memory.dialog else { return };
            let (workspace, selected) = (dialog.workspace.clone(), dialog.selected.clone());
            let mut rows = view.memory.rows(cx).into_iter().map(|(fact, _)| fact);
            let fact = rows.find(|fact| selected.as_ref().is_none_or(|file| fact.file == *file));
            if let Some(fact) = fact {
                open::show(view, workspace, fact, window, cx);
            }
        }
        InputEvent::NextField => {}
    }
}

fn step(view: &mut WorkspaceView, delta: isize, cx: &mut Context<WorkspaceView>) {
    let rows = view.memory.rows(cx);
    let Some(dialog) = &mut view.memory.dialog else { return };
    let current = dialog.selected.as_ref().and_then(|file| rows.iter().position(|(fact, _)| fact.file == *file));
    let next = match current {
        Some(at) => at as isize + delta,
        None if delta > 0 => 0,
        None => return,
    };
    let next = if delta.abs() > 1 { next.max(0) } else { next }.min(rows.len() as isize - 1);
    dialog.selected = usize::try_from(next).ok().and_then(|at| rows.get(at)).map(|(fact, _)| fact.file.clone());
    dialog.scroll.scroll_to_item(next.max(0) as usize);
    cx.notify();
}

fn delete(workspace: String, fact: Fact, cx: &mut Context<WorkspaceView>) {
    let dir = folder(&workspace);
    let (from, file) = (dir.clone(), fact.file.clone());
    let removed = cx.background_executor().spawn(async move { facts::remove(&from, &file) });
    cx.spawn(async move |this, cx| {
        let removed = removed.await;
        let _ = this.update(cx, |view, cx| {
            let own = view.workspace.clone();
            let removed = match removed {
                Ok(removed) => removed,
                Err(error) => {
                    let title = format!("Could not delete {}", fact.title);
                    return actions::alert(&own, &title, error.to_string(), cx);
                }
            };
            let beside = view.memory.beside(&fact.file, cx);
            if let Some(dialog) = view.memory.dialog.as_mut().filter(|dialog| dialog.workspace == workspace) {
                dialog.selected = beside;
                dialog.open.take_if(|open| open.shows(&fact.file));
            }
            actions::in_window(&own, cx, |view, window, cx| view.focus_current(window, cx));
            let title = fact.title.clone();
            let this = cx.weak_entity();
            let restore = move |cx: &mut App| {
                let (dir, removed) = (dir.clone(), removed.clone());
                let (this, own, title) = (this.clone(), own.clone(), title.clone());
                let restored = cx.background_executor().spawn(async move { facts::restore(&dir, &removed) });
                cx.spawn(async move |cx| {
                    let restored = restored.await;
                    let _ = this.update(cx, |view, cx| {
                        if let Err(error) = restored {
                            let title = format!("Could not bring back {title}");
                            actions::alert(&own, &title, error.to_string(), cx);
                        }
                        refresh(view, cx);
                    });
                })
                .detach();
            };
            undo::offer(view, STRIP, format!("Deleted {}", fact.title), restore, cx);
            refresh(view, cx);
        });
    })
    .detach();
}

fn items(workspace: &str, fact: &Fact) -> Vec<menu::Item> {
    let item = |glyph: &str, label: &str, run: open::Run| {
        let (workspace, fact) = (workspace.to_string(), fact.clone());
        menu::action(format!("{glyph} {label}"), move |view, window, cx| {
            run(view, workspace.clone(), fact.clone(), window, cx)
        })
    };
    vec![
        item(icons::CHEVRON_RIGHT, "Open", open::show),
        item(icons::EDIT, "Edit", open::edit),
        menu::Item::Separator,
        item(icons::TRASH, "Delete", |_, workspace, fact, _, cx| delete(workspace, fact, cx)),
    ]
}

pub fn layer(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let pose = view.memory.fade.follow(view.memory.is_open(), window, cx);
    let Some(pose) = pose.filter(|pose| !pose.open) else {
        view.memory.left = None;
        return pose.and_then(|pose| render(view, pose, window, cx));
    };
    std::mem::swap(&mut view.memory.dialog, &mut view.memory.left);
    let dialog = render(view, pose, window, cx);
    std::mem::swap(&mut view.memory.dialog, &mut view.memory.left);
    dialog
}

fn render(
    view: &mut WorkspaceView,
    pose: Pose,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let _layer = ui::within(ui::Layer::Dialog);
    if pose.open {
        ensure(view, cx);
    }
    name_search(view, cx);
    let theme = ui::theme(cx);
    let (sheet, height) = table::sheet(view, window, cx)?;
    let reads = view.memory.dialog.as_ref()?.open.is_some();
    let content = if reads { open::page(view, &sheet, cx) } else { table::page(view, &sheet, cx) }?;
    let undo = undo::render(view, STRIP, table::LEFT, window, cx);
    let tall = settings_view::dialog_width(false, window, cx).1;
    let panel = div()
        .id("memory-dialog")
        .key_context("Settings")
        .relative()
        .flex()
        .flex_col()
        .w(px(sheet.width))
        .h(px(height))
        .max_h(gpui::relative(if tall { 1.0 } else { 0.88 }))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .child(crate::spinner::cover())
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_action(cx.listener(|view, _: &Close, window, cx| close(view, window, cx)))
        .on_action(cx.listener(|view, _: &Find, window, cx| find(view, window, cx)))
        .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
            match event.keystroke.key.as_str() {
                "pageup" => step(view, -PAGE, cx),
                "pagedown" => step(view, PAGE, cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .child(content)
        .children(undo);
    let shade = div()
        .id("memory-backdrop")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_click(cx.listener(|view, _, window, cx| close(view, window, cx)))
        .child(pose.place(panel, -motion::NEAR));
    Some(pose.veil(pose.dim(shade, 0.3)).into_any_element())
}

fn name_search(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(dialog) = &view.memory.dialog else { return };
    let text = match view.memory.facts(&dialog.workspace).map(|facts| facts.len()) {
        None | Some(0 | 1) => "Search".to_string(),
        Some(count) => format!("Search {count} memories"),
    };
    dialog.search.update(cx, |input, _| input.placeholder = text.into());
}

fn find(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let edited = |dialog: &Dialog| dialog.open.as_ref().is_some_and(open::Open::is_edited);
    let Some(dialog) = view.memory.dialog.as_mut().filter(|dialog| !edited(dialog)) else { return };
    dialog.open = None;
    let search = dialog.search.clone();
    search.update(cx, |input, cx| input.select_all(&SelectAll, window, cx));
    window.focus(&search.focus_handle(cx), cx);
    cx.notify();
}
