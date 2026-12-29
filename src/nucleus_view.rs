use std::path::Path;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyElement, App, AppContext, Context, Div, Entity, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};

use crate::commands::*;
use crate::motion;
use crate::nucleus_menu::NucleusMenu;
use crate::nucleus_tabs::Tab;
use crate::persist::{Hosted, Note, Side, View};
use crate::session::{Activity, Session};
use crate::store::Workspace;
use crate::uplink::protocol::NucleusAction;
use crate::window::WorkspaceView;
use crate::{icons, idea_view, menu, note_ui, nucleus, spinner, ui};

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

pub fn shows_file(view: &WorkspaceView, project: &Path, file: &str, cx: &App) -> bool {
    view.state(cx).is_some_and(
        |state| matches!(state.nucleus.tabs.active(), Tab::File(root, name) if root == project && name == file),
    )
}

fn status_text(session: &Session) -> String {
    if session.exit.is_none()
        && session.activity == Activity::Idle
        && let Some(at) = session.limited_until()
    {
        return crate::limit::status(at);
    }
    if let Some(words) = session.failure_words() {
        return words;
    }
    let notice = session.notice.as_ref().filter(|_| session.attention);
    match (session.exit, session.activity, notice) {
        (Some(Some(code)), ..) if code != 0 => format!("exited with code {code}"),
        (Some(_), ..) => "exited".into(),
        (_, Activity::Working, _) if let Some(retry) = session.retrying() => retry.into(),
        (_, Activity::Working, _) => crate::subagents::working(session.subagents.len()),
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

fn glyph(session: &Session, theme: &crate::theme::Theme) -> (SharedString, Hsla) {
    crate::sidebar::status_glyph(session, theme).unwrap_or_else(|| ("·".into(), theme.faint))
}

pub fn nucleus_glyph(view: &WorkspaceView, cx: &App) -> Option<(SharedString, Hsla)> {
    let theme = ui::theme(cx);
    let session = nucleus::session(view, cx)?;
    let session = session.read(cx);
    crate::sidebar::status_glyph(session, &theme)
}

fn notes_width(window: &Window) -> gpui::Pixels {
    let window = window.viewport_size().width;
    (window * 0.30).clamp(px(300.0), px(440.0)).min(window * 0.4)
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
        if store.remove_note(workspace, name, cx) == crate::ideas::Removed::Note {
            store.tell_nucleus(
                workspace,
                format!(
                    "[nucli] the user removed the note {name}.{}",
                    crate::nucleus::skills::hint(crate::nucleus::skills::NOTES)
                ),
                cx,
            );
        }
    });
}

pub fn edit_text(workspace: &str, name: &str, text: String, cx: &mut App) {
    edit_note(workspace, name, cx, |note| note.text = text.clone());
    crate::store::store(cx).update(cx, |store, cx| {
        store.tell_nucleus(
            workspace,
            format!(
                "[nucli] the user edited the note {name}: {text}{}",
                crate::nucleus::skills::hint(crate::nucleus::skills::NOTES)
            ),
            cx,
        )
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

fn note_menu(note: &Note, card: bool) -> Vec<menu::Item> {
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
    items.push(menu::action(if card { "Hide Card" } else { "Remove" }, move |view, _, cx| {
        remove_note(view, &remove, cx)
    }));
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
    let actions = div().flex_none().self_center().flex().gap(px(note_ui::ACTION_GAP)).child(show);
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
        let open = shows_file(view, path, &file, cx);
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

fn note_card(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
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
    let mark = note_ui::mark(spinner::text(glyph), if watched { theme.on_accent } else { glyph_tint })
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
                action("remove", icons::CLOSE, if idea.is_some() { "Hide the card" } else { "Remove the note" })
                    .on_click(cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        remove_note(view, &remove, cx);
                    }))
                    .into_any_element(),
            ],
        ))
        .cursor_pointer()
        .child(chevron)
        .on_click(fold_note);
    let mut lines = Vec::new();
    if !note.folded {
        if let Some(path) = &note.changes {
            lines.extend(change_lines(view, path, note.hosted.as_ref(), cx));
        }
        crate::idea_view::rows_top(view, state, note, &mut lines, cx);
        lines.extend(crate::note_text::rows(view, state, note, window, cx));
        crate::idea_view::work_rows(view, state, note, &mut lines, window, cx);
        crate::idea_view::rows_bottom(view, state, note, &mut lines, cx);
    }
    let mut items = note_menu(note, idea.is_some());
    let mut own = Vec::new();
    if let Some(path) = &note.changes {
        own = crate::nucleus_menu::project(view, path, cx);
    } else if !nucleus::watch_only(view, cx)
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
    let scope = SharedString::from(format!("note-fold-{}", note.name));
    let unfolded = motion::changed(scope, if note.folded { "folded" } else { "open" }, window, cx);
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
            let body = div().flex().flex_col().gap(px(note_ui::ROW_GAP)).p(px(note_ui::PAD)).children(lines);
            this.child(motion::born(body, unfolded, motion::BASE, px(0.0)))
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
            .h_full()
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

fn column(
    side: &str,
    cards: Vec<(SharedString, AnyElement)>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let (keys, cards): (Vec<_>, Vec<_>) = cards.into_iter().unzip();
    let list = motion::list(SharedString::from(format!("notes-{side}")), keys, window, cx);
    let mark = (!cards.is_empty()).then(|| list.mark().into_any_element());
    let item = |(index, card)| list.item(index, motion::FAR, card);
    mark.into_iter().chain(cards.into_iter().enumerate().map(item)).collect()
}

fn merged(window: &Window) -> bool {
    window.viewport_size().width - notes_width(window) * 2.0 < px(560.0)
}

fn room(merged: bool, width: f32, left: bool, right: bool) -> [f32; 2] {
    [left || (!merged && right), right || (!merged && left)].map(|kept| if kept { width } else { 0.0 })
}

fn notes(view: &WorkspaceView, state: &Workspace, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Notes {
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
    let merged = merged(window);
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
    let trail = window.use_keyed_state("notes-trail", cx, |_, _| motion::Trail::<Note>::default());
    let now: Vec<Note> = shown.iter().map(|note| (*note).clone()).collect();
    let trailed = trail.update(cx, |trail, cx| trail.follow(&now, |a, b| a.name == b.name, window, cx));
    let mut sides = sides.into_iter();
    let mut left = Vec::new();
    let (mut right, mut leaving_reviews) = (Vec::new(), Vec::new());
    for (at, (key, card, pose)) in crate::review::cards(view, window, cx).into_iter().enumerate() {
        match pose {
            Some(pose) => leaving_reviews.push((at + 1, pose.over(card).into_any_element())),
            None => right.push((key, card)),
        }
    }
    let reviews = right.len() + leaving_reviews.len();
    let mut placed = Vec::new();
    let mut placed_keys = Vec::new();
    let wanted = view.flash.note.as_ref().filter(|_| view.flash.scroll).map(|(name, _)| name.clone());
    let [left_scroll, right_scroll] = &view.flash.columns;
    let float = |note: &Note, at, born, card| float_note(&note.name, at, area, width, born, card);
    for note in shown {
        let card = note_card(view, state, note, window, cx);
        let key = SharedString::from(note.name.clone());
        match position(note) {
            Some(at) => {
                placed.push((note, at, card));
                placed_keys.push(key);
            }
            None => {
                let (column, scroll) = match sides.next() {
                    Some(Side::Left) if !merged => (&mut left, left_scroll),
                    _ => (&mut right, right_scroll),
                };
                if wanted.as_ref() == Some(&note.name) {
                    scroll.scroll_to_item(column.len() + 1);
                }
                column.push((key, card));
            }
        }
    }
    let (left_scroll, right_scroll) = (left_scroll.clone(), right_scroll.clone());
    let mut left = column("left", left, window, cx);
    let mut right = column("right", right, window, cx);
    for (at, card) in leaving_reviews {
        right.insert(at.min(right.len()), card);
    }
    let mut leaving = Vec::new();
    let mut above = [1, 1 + reviews];
    for (note, pose) in trailed {
        let to_left = note.side == Side::Left && !merged;
        let side = usize::from(!to_left);
        match pose {
            None if position(&note).is_none() => above[side] += 1,
            None => {}
            Some(pose) => {
                let card = note_card(view, state, &note, window, cx);
                match position(&note) {
                    Some(at) => {
                        let card = pose.show(div().child(card), px(0.0)).into_any_element();
                        leaving.push(float(&note, at, None, card));
                    }
                    None => {
                        let column = if to_left { &mut left } else { &mut right };
                        column.insert(above[side].min(column.len()), pose.over(card).into_any_element());
                    }
                }
            }
        }
    }
    let arrived = motion::list("notes-placed", placed_keys, window, cx);
    let placed = placed
        .into_iter()
        .enumerate()
        .map(|(index, (note, at, card))| float(note, at, arrived.born(index), card))
        .chain(leaving)
        .collect();
    Notes {
        left: gutter("nucleus-notes-left", width, left, &left_scroll),
        right: gutter("nucleus-notes-right", width, right, &right_scroll),
        placed,
    }
}

fn float_note(
    name: &str,
    at: gpui::Point<gpui::Pixels>,
    area: gpui::Size<gpui::Pixels>,
    width: gpui::Pixels,
    born: Option<std::time::Instant>,
    card: AnyElement,
) -> AnyElement {
    let x = at.x.min(area.width - width).max(px(0.0));
    let y = at.y.min(area.height - px(40.0)).max(px(0.0));
    div()
        .id(SharedString::from(format!("note-placed-{name}")))
        .absolute()
        .left(x)
        .top(y)
        .w(width)
        .max_h(area.height - y)
        .overflow_y_scroll()
        .occlude()
        .child(motion::born(div(), born, motion::BASE, px(0.0)).child(card))
        .into_any_element()
}

#[cfg(test)]
struct Placed(Option<std::time::Instant>, std::rc::Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>);

#[cfg(test)]
impl gpui::Render for Placed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let area = gpui::size(px(800.0), px(600.0));
        let seen = self.1.clone();
        let card = div()
            .on_children_prepainted(move |cards, _, _| seen.set(cards.first().map(|card| card.origin)))
            .child(div().h(px(50.0)).w_full())
            .into_any_element();
        let note = float_note("sample", gpui::point(px(120.0), px(80.0)), area, px(300.0), self.0, card);
        div().relative().flex().w(area.width).h(area.height).child(div().flex_1()).child(note)
    }
}

#[cfg(test)]
#[gpui::test]
fn a_note_that_arrives_placed_stays_where_it_was_put(cx: &mut gpui::TestAppContext) {
    for born in [None, Some(std::time::Instant::now())] {
        let seen = std::rc::Rc::default();
        let (_, window) = cx.add_window_view(|_, _| Placed(born, std::rc::Rc::clone(&seen)));
        window.run_until_parked();
        assert_eq!(seen.get(), Some(gpui::point(px(120.0), px(80.0))), "arriving: {}", born.is_some());
    }
}

fn header(
    view: &WorkspaceView,
    session: &Entity<Session>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let data = session.read(cx);
    let (status, color) = glyph(data, &theme);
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
    let place = view.state(cx).and_then(|state| crate::uplink::mark::of_session(state, data, cx));
    let id = data.id.clone();
    let scope = SharedString::from(format!("header-status-{id}"));
    let born = motion::changed(scope, format!("{color:?}"), window, cx);
    let status =
        motion::born(div().flex_none().text_color(color).child(spinner::text(status)), born, motion::BASE, px(0.0));
    let data = session.read(cx);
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
        .child(status)
        .child(div().flex_none().text_color(kind_color).child(kind))
        .child(div().flex_none().max_w(px(320.0)).truncate().child(data.display_title()))
        .children(place.map(|place| place.label(None, &theme).flex_none()))
        .children(project)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(if data.failed().is_some() { theme.red } else { theme.muted })
                .child(status_text(data)),
        )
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
    let profile = nucleus::runs_on(state, cx);
    let line = |text: &str, color: Hsla| div().text_color(color).child(spinner::text(text.to_string()));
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
                &format!("{} starting {}", spinner::MARK, profile.unwrap_or_else(|| "the nucleus".into())),
                theme.accent,
            )
            .into_any_element()
        } else if nucleus::is_off(state, cx) && nucleus::watch_only(view, cx) {
            line("turned off; this device can only watch", theme.faint).into_any_element()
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
                false => nucleus::profiles(cx).into_iter().map(|item| item.id).collect(),
            };
            let remembered = profile.filter(|name| known.contains(name));
            match remembered {
                _ if nucleus::is_off(state, cx) => div()
                    .flex()
                    .gap(px(12.0))
                    .child(line("turned off", theme.faint))
                    .child(
                        button("nucleus-on", format!("{} turn on", icons::RUN))
                            .on_click(cx.listener(|view, _, window, cx| nucleus::switch_on(view, true, window, cx))),
                    )
                    .into_any_element(),
                _ if hosted && known.is_empty() => {
                    line("its nucleus is not running there; this device can only watch", theme.faint).into_any_element()
                }
                Some(name) => div()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        button(
                            "nucleus-start",
                            format!("{} start with {}", icons::RUN, crate::settings::get(cx).agent_name(&name)),
                        )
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

fn watch_agents(state: &Workspace, cx: &mut Context<WorkspaceView>) {
    if state.host.is_some() {
        return;
    }
    let store = crate::store::store(cx).read(cx);
    let tabs = state.nucleus.ideas.iter().filter_map(|idea| idea.tab.as_ref());
    let busy = tabs.filter(|tab| crate::uplink::is_mirror(tab)).filter(|tab| {
        let session = store.session(tab).map(|session| session.read(cx));
        session.is_some_and(|session| session.is_running() && session.activity != Activity::Idle)
    });
    for tab in busy.cloned().collect::<Vec<_>>() {
        crate::uplink::watch(&tab, cx);
    }
}

pub fn render(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let Some(state) = view.state(cx).cloned() else { return div().into_any_element() };
    if !cx.has_active_drag() {
        view.moving_note = None;
    }
    watch_agents(&state, cx);
    let active = state.nucleus.tabs.active();
    let watched = match active {
        Tab::Session(id) => view.store(cx).session(id).cloned(),
        _ => None,
    };
    let front = match active {
        Tab::Session(_) if watched.is_some() => watched.clone(),
        Tab::Chat | Tab::Session(_) => state.nucleus.shown_tab().and_then(|id| view.store(cx).session(id)).cloned(),
        _ => None,
    };
    let gliding = front.map(|session| session.read(cx).view.gliding.clone()).unwrap_or_default();
    let main = match active {
        Tab::Board => crate::board_view::render(view, &state, window, cx),
        Tab::Session(_) if let Some(session) = watched => div()
            .size_full()
            .flex()
            .flex_col()
            .child(header(view, &session, window, cx))
            .child(div().flex_1().min_h_0().child(session))
            .into_any_element(),
        Tab::Chat | Tab::Session(_) => state
            .nucleus
            .shown_tab()
            .and_then(|id| view.store(cx).session(id))
            .map(|session| div().size_full().child(session.clone()).into_any_element())
            .unwrap_or_else(|| welcome(view, &state, cx)),
        Tab::File(project, file) | Tab::Diff(project, file) => {
            let editor = crate::file_view::editor_for(view, project, file, cx);
            let data = editor.read(cx);
            let fallback_focus = (!data.content.tracks_focus()).then(|| data.focus.clone());
            div()
                .id("nucleus-file-body")
                .size_full()
                .flex()
                .flex_col()
                .when_some(fallback_focus, |this, focus| this.track_focus(&focus))
                .child(crate::file_view::path_bar(view, &editor, cx))
                .child(div().flex_1().min_h_0().child(crate::file_view::body(&editor, cx)))
                .into_any_element()
        }
        Tab::Project(path) => crate::overview::project(view, path, cx),
        Tab::View(kind, _) if kind.list() => crate::sidebar::render(view, *kind, window, cx),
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
    let width = f32::from(notes_width(window));
    let [left_room, right_room] = room(merged(window), width, overlay && left.is_some(), overlay && right.is_some());
    let spacer = |id: &'static str, side: usize, room: f32| {
        let gliding = gliding.clone();
        div().flex_none().with_spring(id, motion::glide(room), move |this, at| {
            let width = at.max(0.0);
            let mut off = gliding.get();
            off[side] = width - room;
            gliding.set(off);
            this.w(px(width))
        })
    };
    let float = |gutter: Option<AnyElement>, left: bool| {
        gutter.map(|gutter| match overlay {
            true => div()
                .absolute()
                .top_0()
                .h_full()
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
            .children(overlay.then(|| spacer("nucleus-room-left", 0, left_room)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().w_full().flex_1().min_h_0().child(main)),
            )
            .children(overlay.then(|| spacer("nucleus-room-right", 1, right_room)))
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

pub fn shown_session(view: &WorkspaceView, cx: &App) -> Option<Entity<Session>> {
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

    #[test]
    fn keeps_the_chat_clear_of_the_cards() {
        assert_eq!(room(true, 300.0, false, true), [0.0, 300.0]);
        assert_eq!(room(false, 300.0, false, true), [300.0, 300.0]);
        assert_eq!(room(false, 300.0, false, false), [0.0, 0.0]);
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
