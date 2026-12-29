use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::Page;
use super::view::{Draft, MarkupEvent, MarkupView};
use crate::editor::{Editor, is_image};
use crate::palette::{self, Palette};
use crate::persist::Selected;
use crate::session::Session;
use crate::store::Project;
use crate::uplink::files;
use crate::window::WorkspaceView;
use crate::{icons, motion, video};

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
    attachment: PathBuf,
    session: Entity<Session>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    leave(view, cx);
    let known = view.markup_drafts.iter().find(|draft| draft.attachment == attachment).cloned();
    let draft = known.unwrap_or_else(|| Draft { source: attachment.clone(), attachment, page: Page::default() });
    let markup = cx.new(|cx| MarkupView::new(draft, cx));
    cx.subscribe_in(&markup, window, move |view, markup, event, window, cx| {
        if view.markup.as_ref() != Some(markup) {
            return;
        }
        match event {
            MarkupEvent::Cancel => view.markup = None,
            MarkupEvent::Done(made) => {
                view.markup = None;
                let draft = markup.read(cx).draft.clone();
                let old = draft.attachment.clone();
                keep(view, &old, Draft { attachment: made.path.clone(), ..draft });
                session.update(cx, |session, cx| session.swap_attachment(&old, made.clone(), cx));
            }
        }
        view.focus_current(window, cx);
        cx.notify();
    })
    .detach();
    markup.update(cx, |markup, cx| markup.focus(window, cx));
    view.markup = Some(markup);
    cx.notify();
}

pub fn leave(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(markup) = view.markup.take() else { return };
    let draft = markup.update(cx, |markup, cx| markup.put_away(cx));
    keep(view, &draft.attachment.clone(), draft);
    cx.notify();
}

fn keep(view: &mut WorkspaceView, old: &Path, draft: Draft) {
    view.markup_drafts.retain(|known| known.attachment != old);
    if draft.page != Page::default() {
        view.markup_drafts.push(draft);
    }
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

pub fn mark_up(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.markup.is_some() {
        return;
    }
    let found = targets(view, cx).into_iter().next().and_then(|session| {
        let path = session.read(cx).attached(cx).into_iter().rev().find(|path| can_mark(path))?;
        Some((session, path))
    });
    if let Some((session, path)) = found {
        open(view, path, session, window, cx);
    }
}

fn hand(
    view: &mut WorkspaceView,
    session: &Entity<Session>,
    (project, editor): (&Path, &Entity<Editor>),
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let id = session.read(cx).id.clone();
    let reference = crate::file_view::reference(editor.read(cx), cx);
    let data = editor.read(cx);
    let place = data.place();
    if !data.media_here() && files::together(session.read(cx), &place, cx) {
        let own = view.state(cx).and_then(|state| state.project_of(&id)).is_some_and(|home| home.path == project);
        let lines = reference.strip_prefix(&data.path).unwrap_or_default();
        let text = if own { reference } else { format!("{}{lines}", crate::paths::text(&place)) };
        show(view, &id, window, cx);
        return session.update(cx, |session, cx| session.mention(&text, window, cx));
    }
    let name = crate::uplink::place::name(&place);
    let lines = reference.strip_prefix(&data.path).and_then(|lines| lines.strip_prefix(':'));
    let lines = lines.map(|lines| format!("(lines {lines} of {name})"));
    show(view, &id, window, cx);
    session.update(cx, |session, cx| match &lines {
        Some(lines) => session.mention(lines, window, cx),
        None => {
            session.show_chat(window, cx);
            session.focus_view(window, cx);
        }
    });
    let brought = editor.update(cx, |editor, cx| editor.bring(cx));
    let (session, workspace) = (session.clone(), view.workspace.clone());
    let progress = crate::store::begin_progress(format!("attaching {name}"), cx);
    cx.spawn(async move |_, cx| {
        let brought = brought.await;
        cx.update(|cx| {
            crate::store::finish_progress(progress, cx);
            match brought {
                Ok(file) => session.update(cx, |session, cx| session.attach(vec![file], cx)),
                Err(reason) => crate::actions::alert(&workspace, &format!("{name} was not attached"), reason, cx),
            }
        });
    })
    .detach();
}

pub fn choose_agent(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some((project, editor)) = crate::file_view::shown_editor(view, cx) else { return };
    let mut items: Vec<palette::Item> = targets(view, cx)
        .into_iter()
        .map(|session| {
            let (glyph, title, home) = named(view, &session, cx);
            let elsewhere =
                view.state(cx).and_then(|state| crate::uplink::mark::of_session(state, session.read(cx), cx));
            let place = home.filter(|home| !home.is_scratch()).map(|home| home.display_name());
            let (project, editor) = (project.clone(), editor.clone());
            palette::Item::new(title, move |view, window, cx| {
                hand(view, &session, (&project, &editor), window, cx);
            })
            .subtitle(place.unwrap_or_default())
            .place(elsewhere)
            .glyph(glyph.0, Some(glyph.1))
        })
        .collect();
    if items.is_empty() {
        items.push(palette::Item::new("No agent is open", |_, _, _| {}));
    }
    let palette =
        cx.new(|cx| Palette::new("attach to agent", "which agent?", items, 0, cx).on_enter(icons::ATTACH, "attach"));
    view.show_palette(palette, window, cx);
}

pub fn add_to_nucleus(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some((project, editor)) = crate::file_view::shown_editor(view, cx) else { return };
    let Some(session) = targets(view, cx).into_iter().find(|session| session.read(cx).nucleus) else {
        choose_agent(view, window, cx);
        return;
    };
    hand(view, &session, (&project, &editor), window, cx);
}

fn named(
    view: &WorkspaceView,
    session: &Entity<Session>,
    cx: &gpui::App,
) -> ((&'static str, gpui::Hsla), String, Option<Project>) {
    let (data, theme) = (session.read(cx), crate::ui::theme(cx));
    if data.nucleus {
        return ((icons::NUCLEUS, theme.accent), "Nucleus".into(), None);
    }
    let home = view.state(cx).and_then(|state| state.project_of(&data.id)).cloned();
    let (glyph, color) = crate::chat::profile_glyph(data, cx);
    ((glyph, color.color(theme.dark)), data.display_title().to_string(), home)
}

pub fn layer(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let (markup, pose) = view.markup_kept.follow(view.markup.as_ref(), |old, new| old == new, window, cx)?;
    let theme = crate::ui::theme(cx);
    let (width, full) = crate::settings_view::dialog_width(false, window, cx);
    let vanished = !pose.open && markup.read(cx).plays();
    let panel = div()
        .id("markup-dialog")
        .w(px(width))
        .map(|this| match full {
            true => this.h_full(),
            false => this.h(gpui::relative(0.88)).border_1().border_color(theme.border),
        })
        .bg(theme.background)
        .child(crate::spinner::cover())
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(markup.clone());
    let shade = div()
        .id("markup-backdrop")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_click(move |_, _, cx| markup.update(cx, |markup, cx| markup.step_out(cx)))
        .when(!vanished, |this| this.child(pose.place(panel, -motion::NEAR)));
    Some(pose.veil(pose.dim(shade, 0.3)).into_any_element())
}
