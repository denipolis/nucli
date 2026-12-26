use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, px,
};
use nucli_core::page::{Drawing, EDGE, Highlighter, Look, Picture, Place, Reader, ReaderEvent, Source, beside, place};

use super::table::{LEFT, Sheet, quiet};
use super::{Dialog, STRIP, delete, folder, refresh};
use crate::backend::Backend;
use crate::commands::{Copy, Save, SelectAll};
use crate::editor::page::FromFile;
use crate::nucleus::memory::facts::{self, Draft, Fact, Saved};
use crate::settings_view::row::{button, frame};
use crate::settings_view::undo;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::window::WorkspaceView;
use crate::{actions, icons, menu, motion, motion::Appear, settings, ui};

pub type Run = fn(&mut WorkspaceView, String, Fact, &mut Window, &mut Context<WorkspaceView>);

pub struct Open {
    fact: Fact,
    reader: Entity<Reader>,
    focus: FocusHandle,
    edit: Option<Edit>,
    _events: Subscription,
}

struct Edit {
    old: Fact,
    disk: Option<Fact>,
    title: Entity<TextInput>,
    line: Entity<TextInput>,
    text: Entity<TextInput>,
    height: Rc<Cell<f32>>,
    saving: bool,
    error: Option<String>,
    _events: [Subscription; 3],
}

#[derive(Clone)]
struct Kept {
    workspace: String,
    old: Fact,
    disk: Option<Fact>,
    draft: Draft,
}

#[derive(Default)]
struct Unsaved(HashMap<String, Kept>);

impl Global for Unsaved {}

struct Written(FromFile);

impl Source for Written {
    fn look(&self, _: &Window, cx: &App) -> Look {
        let size = settings::here(cx).ui_font_size();
        Look {
            theme: ui::theme(cx),
            font: gpui::font(settings::FONT),
            size,
            advance: size * 0.6,
            selectable: true,
            centered: false,
            tip: Some(Rc::new(|text, window, cx| {
                let _layer = ui::within(ui::Layer::Dialog);
                ui::tooltip(text)(window, cx)
            })),
        }
    }

    fn media(&self, picture: &Picture, cx: &mut App) -> Task<Result<Drawing, String>> {
        self.0.media(picture, cx)
    }

    fn highlighter(&self) -> Option<Highlighter> {
        self.0.highlighter()
    }
}

impl Open {
    pub fn is_edited(&self) -> bool {
        self.edit.is_some()
    }

    pub fn shows(&self, file: &Path) -> bool {
        self.fact.file == file
    }
}

impl Edit {
    fn inputs(&self) -> [&Entity<TextInput>; 3] {
        [&self.title, &self.line, &self.text]
    }

    fn draft(&self, cx: &App) -> Draft {
        let [title, line, text] = self.inputs().map(|input| input.read(cx).text.clone());
        Draft { title, line, text }
    }

    fn differs(&self) -> bool {
        !facts::same(self.disk.as_ref(), Some(&self.old))
    }

    fn fill(&self, draft: &Draft, cx: &mut App) {
        for (input, text) in self.inputs().into_iter().zip([&draft.title, &draft.line, &draft.text]) {
            input.update(cx, |input, cx| {
                input.set_text(text, cx);
                input.move_to_end(cx);
            });
        }
    }
}

fn unsaved(dialog: &Dialog, cx: &App) -> Option<Kept> {
    let edit = dialog.open.as_ref()?.edit.as_ref().filter(|edit| !edit.saving)?;
    let draft = edit.draft(cx);
    (draft != edit.old.draft()).then(|| Kept {
        workspace: dialog.workspace.clone(),
        old: edit.old.clone(),
        disk: edit.disk.clone(),
        draft,
    })
}

pub fn keep(dialog: &Dialog, cx: &mut App) {
    if let Some(kept) = unsaved(dialog, cx) {
        cx.default_global::<Unsaved>().0.insert(kept.workspace.clone(), kept);
    }
}

pub fn resume(view: &mut WorkspaceView, workspace: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if let Some(kept) = cx.default_global::<Unsaved>().0.remove(workspace) {
        write(view, kept, window, cx);
    }
}

pub fn follow(open: &mut Option<Open>, facts: &[Fact], cx: &mut Context<WorkspaceView>) -> bool {
    let Some(shown) = open.as_mut() else { return false };
    let now = facts.iter().find(|fact| fact.file == shown.fact.file);
    match (&mut shown.edit, now) {
        (Some(edit), now) => {
            if !edit.saving && !facts::same(edit.disk.as_ref(), now) {
                edit.disk = now.cloned();
                cx.notify();
            }
            false
        }
        (None, Some(now)) => {
            if *now != shown.fact {
                shown.fact = now.clone();
                shown.reader.update(cx, |reader, cx| reader.set_text(now.text.clone(), cx));
                cx.notify();
            }
            false
        }
        (None, None) => {
            *open = None;
            true
        }
    }
}

pub fn focus(dialog: &Dialog, window: &Window, cx: &App) -> Option<FocusHandle> {
    let open = dialog.open.as_ref()?;
    let Some(edit) = &open.edit else { return Some(open.focus.clone()) };
    let handles = edit.inputs().map(|input| input.focus_handle(cx));
    let focused = handles.iter().find(|handle| handle.is_focused(window));
    Some(focused.unwrap_or(&handles[2]).clone())
}

fn opened(view: &mut WorkspaceView) -> Option<&mut Open> {
    view.memory.dialog.as_mut()?.open.as_mut()
}

pub fn show(
    view: &mut WorkspaceView,
    workspace: String,
    fact: Fact,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    drop_edit(view, cx);
    let dir = folder(&workspace);
    let beside = dir.join(&fact.file).parent().map(Path::to_path_buf).unwrap_or_default();
    let source = Written(FromFile { backend: Backend::Local(dir.clone()), project: dir, folder: beside });
    let reader = cx.new(|cx| Reader::new(source, cx));
    reader.update(cx, |reader, cx| reader.set_text(fact.text.clone(), cx));
    let events = cx.subscribe_in(&reader, window, |view, _, event, window, cx| match event {
        ReaderEvent::Open(url) => visit(view, url, window, cx),
        ReaderEvent::Menu(position) => {
            let items = reader_items(view, cx);
            view.open_menu(*position, items, cx);
        }
        ReaderEvent::Scrolled => {}
    });
    let Some(dialog) = &mut view.memory.dialog else { return };
    dialog.selected = Some(fact.file.clone());
    dialog.open = Some(Open { fact, reader, focus: cx.focus_handle(), edit: None, _events: events });
    view.focus_current(window, cx);
    cx.notify();
}

pub fn edit(
    view: &mut WorkspaceView,
    workspace: String,
    fact: Fact,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let draft = fact.draft();
    write(view, Kept { workspace, disk: Some(fact.clone()), old: fact, draft }, window, cx);
}

fn write(view: &mut WorkspaceView, kept: Kept, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.memory.dialog.as_ref().is_none_or(|dialog| dialog.workspace != kept.workspace) {
        return;
    }
    let shown = opened(view).is_some_and(|open| open.shows(&kept.old.file));
    if !shown {
        show(view, kept.workspace.clone(), kept.old.clone(), window, cx);
    }
    let Draft { title, line, text } = &kept.draft;
    let title = cx.new(|cx| TextInput::new("Title", cx).with_text(title));
    let line = cx.new(|cx| TextInput::new("When it matters, in a few words", cx).with_text(line));
    let text = cx.new(|cx| TextInput::new("What the Nucleus should know", cx).multiline().with_text(text));
    let events = [&title, &line, &text].map(|input| cx.subscribe_in(input, window, typed));
    let edit = Edit {
        old: kept.old,
        disk: kept.disk,
        title,
        line,
        text,
        height: Default::default(),
        saving: false,
        error: None,
        _events: events,
    };
    if let Some(open) = opened(view) {
        open.edit = Some(edit);
    }
    view.focus_current(window, cx);
    cx.notify();
}

fn typed(
    view: &mut WorkspaceView,
    input: &Entity<TextInput>,
    event: &InputEvent,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(edit) = opened(view).and_then(|open| open.edit.as_ref()) else { return };
    let inputs = edit.inputs().map(Clone::clone);
    let at = inputs.iter().position(|known| known == input).unwrap_or_default();
    let many = input.read(cx).multiline;
    let next = match event {
        InputEvent::Changed => return cx.notify(),
        InputEvent::Cancel => return cancel(view, window, cx),
        InputEvent::Submit if many => return input.update(cx, |input, cx| input.insert("\n", cx)),
        InputEvent::Up | InputEvent::Down if many => return,
        InputEvent::Up => at.saturating_sub(1),
        InputEvent::NextField if window.modifiers().shift => (at + 2) % 3,
        InputEvent::Submit | InputEvent::Down | InputEvent::NextField => (at + 1) % 3,
    };
    window.focus(&inputs[next].focus_handle(cx), cx);
}

fn drop_edit(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let Some(open) = opened(view) else { return };
    let title = open.fact.title.clone();
    let Some(edit) = &open.edit else { return };
    if edit.saving {
        return;
    }
    let kept = view.memory.dialog.as_ref().and_then(|dialog| unsaved(dialog, cx));
    if let Some(open) = opened(view) {
        open.edit = None;
    }
    if let Some(kept) = kept {
        offer_draft(view, format!("Your changes to {title} are dropped"), kept, cx);
    }
}

fn offer_draft(view: &mut WorkspaceView, text: String, kept: Kept, cx: &mut Context<WorkspaceView>) {
    let own = view.workspace.clone();
    let undo = move |cx: &mut App| {
        let kept = kept.clone();
        actions::in_window(&own, cx, move |view, window, cx| write(view, kept, window, cx));
    };
    undo::offer(view, STRIP, text, undo, cx);
}

fn cancel(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let gone = opened(view).and_then(|open| open.edit.as_ref()).is_some_and(|edit| edit.disk.is_none());
    drop_edit(view, cx);
    if gone {
        return back(view, window, cx);
    }
    refresh(view, cx);
    view.focus_current(window, cx);
    cx.notify();
}

fn back(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    drop_edit(view, cx);
    if let Some(dialog) = &mut view.memory.dialog {
        dialog.open = None;
    }
    view.focus_current(window, cx);
    cx.notify();
}

fn save(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(dialog) = &mut view.memory.dialog else { return };
    let dir = folder(&dialog.workspace);
    let Some(open) = &mut dialog.open else { return };
    let file = open.fact.file.clone();
    let Some(edit) = open.edit.as_mut().filter(|edit| !edit.saving) else { return };
    edit.saving = true;
    edit.error = None;
    let (old, seen, draft) = (edit.old.clone(), edit.disk.clone(), edit.draft(cx));
    let saved = cx.background_executor().spawn(async move { facts::save(&dir, &file, seen.as_ref(), &old, &draft) });
    cx.spawn_in(window, async move |view, cx| {
        let saved = saved.await;
        let _ = view.update_in(cx, |view, window, cx| {
            let Some(open) = opened(view) else { return };
            let Some(edit) = open.edit.as_mut() else { return };
            edit.saving = false;
            match saved {
                Ok(Saved::Done(fact)) => {
                    open.edit = None;
                    open.reader.update(cx, |reader, cx| reader.set_text(fact.text.clone(), cx));
                    open.fact = fact;
                    refresh(view, cx);
                    view.focus_current(window, cx);
                }
                Ok(Saved::Differs(now)) => edit.disk = now,
                Err(error) => edit.error = Some(format!("Could not save: {error}")),
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn take(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let kept = view.memory.dialog.as_ref().and_then(|dialog| unsaved(dialog, cx));
    let Some(edit) = opened(view).and_then(|open| open.edit.as_mut()) else { return };
    let Some(now) = edit.disk.clone() else { return };
    edit.old = now.clone();
    edit.fill(&now.draft(), cx);
    if let Some(kept) = kept {
        offer_draft(view, "Your text is replaced by the new version".into(), kept, cx);
    }
    cx.notify();
}

fn visit(view: &mut WorkspaceView, url: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Place::File { path, .. } = place(url) else { return };
    let Some(dialog) = &view.memory.dialog else { return };
    let Some(open) = &dialog.open else { return };
    let Some(target) = beside(&open.fact.file.to_string_lossy().replace('\\', "/"), &path) else { return };
    let facts = view.memory.facts(&dialog.workspace).unwrap_or_default();
    if let Some(fact) = facts.iter().find(|fact| fact.file == Path::new(&target)) {
        show(view, dialog.workspace.clone(), fact.clone(), window, cx);
    }
}

fn act_on(run: Run) -> impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + Clone {
    move |view, window, cx| {
        let Some(dialog) = &view.memory.dialog else { return };
        let Some(fact) = dialog.open.as_ref().map(|open| open.fact.clone()) else { return };
        run(view, dialog.workspace.clone(), fact, window, cx);
    }
}

const DELETE: Run = |_, workspace, fact, _, cx| delete(workspace, fact, cx);

fn reader_items(view: &mut WorkspaceView, cx: &App) -> Vec<menu::Item> {
    let text = opened(view).and_then(|open| open.reader.read(cx).selected_text());
    let mut items: Vec<menu::Item> =
        text.into_iter().map(|text| menu::copy(format!("{} Copy", icons::COPY), text)).collect();
    items.push(menu::action(format!("{} Edit", icons::EDIT), act_on(edit)));
    items.push(menu::action(format!("{} Delete", icons::TRASH), act_on(DELETE)));
    items
}

fn key_down(view: &mut WorkspaceView, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(open) = opened(view) else { return };
    let stroke = &event.keystroke;
    let strong = stroke.modifiers.secondary(cx);
    if open.edit.is_some() {
        match stroke.key.as_str() {
            "s" | "enter" if strong => save(view, window, cx),
            "escape" => cancel(view, window, cx),
            _ => return,
        }
        return cx.stop_propagation();
    }
    if strong || stroke.modifiers.control || stroke.modifiers.alt {
        return;
    }
    let reader = open.reader.clone();
    let step = px(settings::here(cx).ui_font_size() * 4.8);
    match stroke.key.as_str() {
        "escape" | "left" => back(view, window, cx),
        "enter" => act_on(edit)(view, window, cx),
        "backspace" | "delete" => act_on(DELETE)(view, window, cx),
        "up" => reader.update(cx, |reader, cx| reader.scroll(-step, cx)),
        "down" => reader.update(cx, |reader, cx| reader.scroll(step, cx)),
        "pageup" => reader.update(cx, |reader, cx| reader.scroll_page(false, cx)),
        "pagedown" | "space" => reader.update(cx, |reader, cx| reader.scroll_page(true, cx)),
        "home" => reader.update(cx, |reader, cx| reader.scroll_to_edge(false, cx)),
        "end" => reader.update(cx, |reader, cx| reader.scroll_to_edge(true, cx)),
        _ => return,
    }
    cx.stop_propagation();
}

pub fn page(view: &WorkspaceView, sheet: &Sheet, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let open = view.memory.dialog.as_ref()?.open.as_ref()?;
    let theme = sheet.theme.clone();
    let back = div()
        .id("memory-back")
        .relative()
        .ml(px(-16.0))
        .pl(px(16.0))
        .flex_1()
        .min_w_0()
        .hover(|style| style.text_color(theme.accent))
        .child(div().absolute().left_0().text_color(theme.muted).child(icons::CHEVRON_LEFT))
        .child(sheet.name())
        .on_click(cx.listener(|view, _, window, cx| back(view, window, cx)));
    let bar = sheet.bar().child(back);
    let pane = div().id("memory-open").flex().flex_col().flex_1().min_h_0().on_key_down(cx.listener(key_down));
    let id = SharedString::from(format!("memory-{}-{}", open.fact.file.display(), open.is_edited()));
    let shown = |body: gpui::Div| body.flex().flex_col().flex_1().min_h_0().appear(id, motion::SLOW, motion::NEAR);
    let pane = match &open.edit {
        Some(edit) => pane
            .on_action(cx.listener(|view, _: &Save, window, cx| save(view, window, cx)))
            .child(bar.child(buttons(edit, &theme, cx)).child(sheet.close(cx)))
            .child(shown(div().child(fields(edit, sheet, cx)))),
        None => {
            let act = |id, glyph, label, run: Run| {
                quiet(id, glyph, label, &theme)
                    .mr(px(24.0))
                    .on_click(cx.listener(move |view, _, window, cx| act_on(run)(view, window, cx)))
            };
            let bar = bar
                .child(act("memory-edit", icons::EDIT, "Edit", edit))
                .child(act("memory-delete", icons::TRASH, "Delete", DELETE))
                .child(sheet.close(cx));
            pane.track_focus(&open.focus)
                .on_action(cx.listener(|view, _: &Copy, _, cx| {
                    if let Some(text) = opened(view).and_then(|open| open.reader.read(cx).selected_text()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }))
                .on_action(cx.listener(|view, _: &SelectAll, _, cx| {
                    if let Some(open) = opened(view) {
                        open.reader.update(cx, |reader, cx| reader.select_all(cx));
                    }
                }))
                .child(bar)
                .child(shown(
                    div()
                        .child(headline(&open.fact, cx))
                        .child(div().flex_1().min_h_0().pl(px(LEFT - EDGE)).child(open.reader.clone())),
                ))
        }
    };
    Some(pane.into_any_element())
}

fn headline(fact: &Fact, cx: &App) -> impl IntoElement + use<> {
    let theme = ui::theme(cx);
    let size = settings::here(cx).ui_font_size() * 1.3;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .mx(px(LEFT))
        .pt(px(16.0))
        .pb(px(12.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .text_size(px(size))
                .line_height(px((size * 1.5).round()))
                .font_weight(FontWeight::BOLD)
                .child(fact.title.clone()),
        )
        .child(
            div()
                .flex()
                .gap(px(24.0))
                .pt(px(2.0))
                .child(div().flex_1().min_w_0().text_color(theme.muted).child(fact.line.clone()))
                .child(
                    div().flex_none().text_color(theme.faint).child(facts::day(fact.modified, chrono::Local::now())),
                ),
        )
}

fn buttons(edit: &Edit, theme: &Theme, cx: &Context<WorkspaceView>) -> impl IntoElement + use<> {
    let label = if edit.differs() { "Save anyway" } else { "Save" };
    let text = format!("{} {label}", icons::CHECK);
    div()
        .flex()
        .flex_none()
        .gap(px(10.0))
        .mr(px(16.0))
        .child(
            button("memory-cancel", "Cancel", theme)
                .on_click(cx.listener(|view, _, window, cx| cancel(view, window, cx))),
        )
        .child(
            button("memory-save", text, theme)
                .bg(theme.accent)
                .border_color(theme.accent)
                .text_color(theme.on_accent)
                .when(edit.saving, |this| this.opacity(0.6))
                .on_click(cx.listener(|view, _, window, cx| save(view, window, cx))),
        )
}

fn warning(edit: &Edit, theme: &Theme, cx: &Context<WorkspaceView>) -> Option<AnyElement> {
    let (color, text) = match (&edit.error, &edit.disk) {
        (Some(error), _) => (theme.red, SharedString::from(error.clone())),
        _ if !edit.differs() => return None,
        (None, Some(_)) => (theme.orange, "The Nucleus changed this memory while you were editing".into()),
        (None, None) => (theme.orange, "The Nucleus deleted this memory while you were editing".into()),
    };
    let replace = edit.error.is_none() && edit.disk.is_some();
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .px(px(8.0))
            .py(px(3.0))
            .mb(px(8.0))
            .border_1()
            .border_color(color)
            .child(div().flex_none().text_color(color).child(icons::WARNING))
            .child(div().flex_1().min_w_0().child(text))
            .when(replace, |this| {
                this.child(
                    div()
                        .id("memory-take")
                        .flex_none()
                        .text_color(theme.accent)
                        .hover(|style| style.underline())
                        .child("Use the new version")
                        .on_click(cx.listener(|view, _, _, cx| take(view, cx))),
                )
            })
            .into_any_element(),
    )
}

fn fields(edit: &Edit, sheet: &Sheet, cx: &mut Context<WorkspaceView>) -> impl IntoElement + use<> {
    let theme = sheet.theme.clone();
    let field = |label: &'static str, input: &Entity<TextInput>| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(sheet.row))
            .child(div().flex_none().w(px(sheet.title)).child(label))
            .child(frame(0.0, &theme).flex_1().min_w_0().child(input.clone()))
    };
    let line = settings::here(cx).ui_line(1.6).round();
    let known = edit.height.get();
    edit.text.update(cx, |input, _| input.max_lines = ((known - 10.0) / line).floor().max(3.0));
    let (height, this) = (edit.height.clone(), cx.weak_entity());
    let measure = canvas(
        move |bounds, window, _| {
            if height.replace(bounds.size.height.into()) != f32::from(bounds.size.height) {
                window.on_next_frame(move |_, cx| _ = this.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, _, _, _| {},
    );
    let focus = edit.text.focus_handle(cx);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(px(LEFT))
        .pt(px(12.0))
        .pb(px(20.0))
        .children(warning(edit, &theme, cx))
        .child(field("Title", &edit.title))
        .child(field("In one line", &edit.line))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .mt(px(8.0))
                .px(px(8.0))
                .py(px(4.0))
                .overflow_hidden()
                .cursor_text()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(measure.absolute().top_0().left_0().size_full())
                .child(edit.text.clone())
                .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx)),
        )
}
