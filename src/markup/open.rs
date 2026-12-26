use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Styled,
    Window, div, px,
};

use super::Page;
use super::export::{Job, Source};
use super::view::{Draft, MarkupEvent, MarkupView, Outcome, address};
use crate::editor::{Content, Editor, is_image};
use crate::persist::Selected;
use crate::session::Session;
use crate::store;
use crate::video;
use crate::window::WorkspaceView;

pub fn can_mark(path: &Path) -> bool {
    is_image(path) || video::is_video(path)
}

fn takes(session: &Entity<Session>, cx: &gpui::App) -> bool {
    let session = session.read(cx);
    session.chat.capable
        && session.subagent.is_none()
        && (session.is_running() || session.nucleus)
        && session.remote.as_ref().is_none_or(|remote| remote.control)
}

pub fn targets(view: &WorkspaceView, cx: &gpui::App) -> Vec<Entity<Session>> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let mut ids: Vec<String> = Vec::new();
    let nucleus = state.nucleus.tab.clone();
    if state.nucleus.shown {
        ids.extend(state.nucleus.shown_tab().cloned());
        ids.extend(nucleus.clone());
    }
    ids.extend(state.selected_tab().map(str::to_string));
    if let Some(project) = state.current_project() {
        ids.extend(project.active_tab.iter().chain(&project.tabs).cloned());
    }
    ids.extend(state.ordered_tabs());
    ids.extend(nucleus);
    let store = view.store(cx);
    let mut found: Vec<Entity<Session>> = Vec::new();
    for session in ids.iter().filter_map(|id| store.session(id)) {
        if !found.contains(session) && takes(session, cx) {
            found.push(session.clone());
        }
    }
    found
}

pub fn open(
    view: &mut WorkspaceView,
    path: PathBuf,
    chip: Option<Entity<Session>>,
    start: Option<f64>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    leave(view, cx);
    let known = view.markup_drafts.iter().find(|draft| draft.of(&path)).cloned();
    let draft =
        known.map_or_else(|| Draft { source: path, ..Default::default() }, |draft| Draft { sent: false, ..draft });
    let start = start.or_else(|| draft.page.moments().first().copied()).or(draft.page.cut.map(|(from, _)| from));
    let from_chip = chip.is_some();
    let target = chip.or_else(|| targets(view, cx).into_iter().next());
    let markup = cx.new(|cx| {
        let mut markup = MarkupView::new(draft, start, window, cx);
        (markup.target, markup.chip) = (target, from_chip);
        markup
    });
    cx.subscribe_in(&markup, window, |view, markup, event, window, cx| {
        if view.markup.as_ref() != Some(markup) {
            return;
        }
        match event {
            MarkupEvent::Close => close(view, window, cx),
            MarkupEvent::Choose(position) => choose(view, *position, cx),
            MarkupEvent::Done(outcome) => deliver(view, outcome, window, cx),
        }
    })
    .detach();
    markup.update(cx, |markup, cx| markup.focus(window, cx));
    view.markup = Some(markup);
    cx.notify();
}

pub fn leave(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(markup) = view.markup.take() else { return };
    let draft = markup.update(cx, |markup, cx| markup.put_away(cx));
    keep(view, draft);
    cx.notify();
}

fn keep(view: &mut WorkspaceView, draft: Draft) {
    view.markup_drafts.retain(|known| known.source != draft.source);
    if draft.page != Page::default() || !draft.message.trim().is_empty() {
        view.markup_drafts.push(draft);
    }
}

pub fn close(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    leave(view, cx);
    view.focus_current(window, cx);
}

fn choose(view: &mut WorkspaceView, position: Point<Pixels>, cx: &mut Context<WorkspaceView>) {
    let items = targets(view, cx)
        .into_iter()
        .map(|session| {
            let (_, name) = address(&session, cx);
            crate::menu::action(name, move |view, window, cx| {
                if let Some(markup) = view.markup.clone() {
                    markup.update(cx, |markup, cx| {
                        markup.target = Some(session.clone());
                        markup.focus(window, cx);
                        cx.notify();
                    });
                }
            })
        })
        .collect();
    view.open_menu(position, items, cx);
}

fn deliver(view: &mut WorkspaceView, outcome: &Outcome, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(markup) = view.markup.clone() else { return };
    let (target, chip, before) = {
        let markup = markup.read(cx);
        (markup.target.clone(), markup.chip, markup.draft.clone())
    };
    let Some(session) = target.filter(|session| takes(session, cx)) else {
        markup.update(cx, |markup, cx| {
            markup.target = None;
            cx.notify();
        });
        return;
    };
    leave(view, cx);
    let (draft, id) = (&outcome.draft, session.read(cx).id.clone());
    let olds: Vec<PathBuf> = before.files.iter().chain([&before.source]).cloned().collect();
    show(view, &id, window, cx);
    session.update(cx, |session, cx| {
        let olds = if chip || !outcome.send { olds } else { Vec::new() };
        let aside = outcome.send && !chip;
        session.place_marked(&olds, draft.files.clone(), &draft.message, outcome.send, aside, window, cx);
    });
    keep(view, Draft { message: String::new(), ..draft.clone() });
    cx.notify();
}

fn show(view: &mut WorkspaceView, id: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let nucleus = view.state(cx).is_some_and(|state| state.nucleus.tab.as_deref() == Some(id));
    match nucleus {
        true => {
            crate::nucleus::show(view, window, cx);
            crate::nucleus::select_tab(view, Default::default(), window, cx);
        }
        false => view.select(Some(Selected::Tab(id.to_string())), window, cx),
    }
}

fn shown_media(view: &WorkspaceView, cx: &gpui::App) -> Option<Entity<Editor>> {
    if !crate::nucleus::shown(view, cx) && !view.file_shown(cx) {
        return None;
    }
    let editor = crate::file_view::active_editor(view, cx)?;
    editor.read(cx).media_here().then_some(editor)
}

pub fn mark_file(
    view: &mut WorkspaceView,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let (path, video) = (editor.read(cx).full.clone(), editor.read(cx).video.clone());
    let start = video.map(|video| {
        video.update(cx, |video, cx| {
            video.pause(cx);
            video.time()
        })
    });
    open(view, path, None, start, window, cx);
}

pub fn mark_up(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.markup.is_some() {
        return;
    }
    if let Some(editor) = shown_media(view, cx) {
        mark_file(view, &editor, window, cx);
        return;
    }
    let found = targets(view, cx).into_iter().next().and_then(|session| {
        let path = session.read(cx).attached(cx).into_iter().rev().find(|path| can_mark(path))?;
        Some((session, path))
    });
    if let Some((session, path)) = found {
        open(view, path, Some(session), None, window, cx);
    }
}

pub fn send_file(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> bool {
    let Some(editor) = shown_media(view, cx) else { return false };
    let Some(session) = targets(view, cx).into_iter().next() else { return true };
    let path = editor.read(cx).full.clone();
    let id = session.read(cx).id.clone();
    if editor.read(cx).content == Content::Image {
        show(view, &id, window, cx);
        session.update(cx, |session, cx| {
            session.place_marked(&[], vec![path], "", false, false, window, cx);
        });
        return true;
    }
    let Some(video) = editor.read(cx).video.clone() else { return true };
    let details = video.update(cx, |video, cx| {
        video.pause(cx);
        video.details()
    });
    let Some(details) = details else { return true };
    let progress = store::begin_progress("reading the video", cx);
    let workspace = view.workspace.clone();
    cx.spawn_in(window, async move |view, cx| {
        let files = cx
            .background_executor()
            .spawn(
                async move { super::export::run(Job { path, page: Page::default(), source: Source::Video(details) }) },
            )
            .await;
        let _ = view.update_in(cx, |view, window, cx| {
            store::finish_progress(progress, cx);
            match files {
                Ok(files) => {
                    show(view, &id, window, cx);
                    session.update(cx, |session, cx| {
                        session.place_marked(&[], files, "", false, false, window, cx);
                    });
                }
                Err(reason) => crate::actions::alert(&workspace, "The video was not sent", reason, cx),
            }
        });
    })
    .detach();
    true
}

pub fn layer(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let (markup, pose) = view.markup_kept.follow(view.markup.as_ref(), |old, new| old == new, window, cx)?;
    if !pose.open && markup.read(cx).plays() {
        return None;
    }
    let page = pose.place(div().size_full().child(markup), px(0.0));
    let page = div().absolute().top_0().left_0().size_full().occlude().child(page);
    Some(pose.veil(page).into_any_element())
}
