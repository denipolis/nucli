use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px,
};
use nucli_core::thumbs;

use super::{Attached, FOLDER, Look, bring, look, place};
use crate::uplink::wire::Key;
use crate::window::WorkspaceView;
use crate::{icons, note_ui, ui};

const SHOWN: (f32, f32) = (360.0, 200.0);
const CHOICE: (f32, f32) = (260.0, 120.0);
const SMALL: (f32, f32) = (84.0, 52.0);
const NARROW: f32 = 120.0;
const STRIP: usize = 4;
const COLUMNS: usize = 2;

pub type Shown = (Attached, Option<Key>);

pub fn of_option(files: &[Attached], option: usize) -> impl Iterator<Item = &Attached> {
    files.iter().filter(move |file| file.option == Some(option))
}

pub fn of_question(files: &[Attached]) -> impl Iterator<Item = &Attached> {
    files.iter().filter(|file| file.option.is_none())
}

pub fn chosen(files: &[Attached], option: usize) -> Vec<Attached> {
    let pictures = |file: &&Attached| file.is_picture();
    let own: Vec<_> = of_option(files, option).filter(pictures).cloned().collect();
    if own.is_empty() { of_question(files).filter(pictures).cloned().collect() } else { own }
}

fn drawn(file: &Attached, owner: Option<Key>, (width, height): (f32, f32), cx: &App) -> AnyElement {
    let theme = ui::theme(cx);
    let middle = || div().size_full().flex().items_center().justify_center();
    match look(file, owner, cx) {
        Look::Picture(image) => {
            let image = img(thumbs::picture(image, width, height))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .object_fit(ObjectFit::Contain);
            div().relative().size_full().child(image).into_any_element()
        }
        Look::Loading => middle()
            .text_color(theme.accent)
            .child(crate::spinner::loading(if width < NARROW { "" } else { "Loading" }))
            .into_any_element(),
        Look::Failed(reason, _) => middle()
            .flex_col()
            .text_center()
            .text_color(theme.faint)
            .child(icons::EYE_CLOSED)
            .when(width >= NARROW, |this| this.px(px(note_ui::GAP)).child(reason))
            .into_any_element(),
    }
}

pub fn picture(file: &Attached, owner: Option<Key>, room: (f32, f32), cx: &App) -> Div {
    let (width, height) = file.fit(room.0, room.1);
    let shown = drawn(file, owner, (width, height), cx);
    let frame = div().w_full().aspect_ratio(width / height).overflow_hidden().bg(ui::theme(cx).background);
    div().w(px(width)).max_w_full().min_w_0().child(frame.child(shown))
}

fn file(id: String, file: &Attached, tile: bool, owner: Option<Key>, cx: &Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let opened = file.clone();
    let shown = div()
        .id(SharedString::from(id))
        .max_w_full()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            open(view, opened.clone(), window, cx);
        }));
    if file.is_picture() {
        return shown
            .border_1()
            .border_color(theme.border)
            .hover(|style| style.border_color(theme.accent))
            .tooltip(ui::tooltip(format!("Open {}", file.name)))
            .map(|this| match tile {
                true => this
                    .w_full()
                    .h(px(CHOICE.1))
                    .overflow_hidden()
                    .bg(theme.background)
                    .child(drawn(file, owner, CHOICE, cx)),
                false => this.child(picture(file, owner, SHOWN, cx)),
            })
            .into_any_element();
    }
    let (glyph, color) = icons::file(&file.name);
    shown
        .flex()
        .gap(px(note_ui::GAP))
        .px(px(note_ui::END))
        .py(px(2.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .hover(|style| style.border_color(theme.accent))
        .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
        .child(div().min_w_0().truncate().text_color(theme.text).child(file.name.clone()))
        .child(div().flex_none().text_color(theme.faint).child(crate::file_view::human_size(file.size)))
        .into_any_element()
}

pub fn attached(id: &str, files: &[Attached], owner: Option<Key>, cx: &Context<WorkspaceView>) -> Option<Div> {
    let shown: Vec<_> = of_question(files)
        .enumerate()
        .map(|(index, item)| file(format!("{id}-file-{index}"), item, false, owner, cx))
        .collect();
    (!shown.is_empty()).then(|| {
        let row = div().flex().flex_wrap().items_start().gap(px(note_ui::GAP));
        row.pl(px(note_ui::INDENT)).pr(px(note_ui::END)).py(px(2.0)).children(shown)
    })
}

pub fn choices(
    id: &str,
    files: &[Attached],
    owner: Option<Key>,
    rows: Vec<AnyElement>,
    cx: &Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let (mut tiles, mut plain) = (Vec::new(), Vec::new());
    for (option, row) in rows.into_iter().enumerate() {
        let shown: Vec<_> = of_option(files, option)
            .enumerate()
            .map(|(index, item)| file(format!("{id}-choice-{option}-{index}"), item, true, owner, cx))
            .collect();
        if shown.is_empty() {
            plain.push(row);
            continue;
        }
        let tile = div()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(2.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(div().flex().flex_col().items_center().gap(px(2.0)).p(px(note_ui::END)).children(shown))
            .child(div().pl(px(note_ui::END)).child(row));
        tiles.push(tile);
    }
    let grid = (!tiles.is_empty()).then(|| {
        let columns = tiles.len().min(COLUMNS);
        let widest = columns as f32 * (CHOICE.0 + 2.0 * note_ui::END) + note_ui::GAP;
        let grid = div().grid().grid_cols(columns as u16).max_w(px(widest)).gap(px(note_ui::GAP));
        grid.pr(px(note_ui::END)).py(px(2.0)).children(tiles).into_any_element()
    });
    grid.into_iter().chain(plain).collect()
}

pub fn strip(files: &[Attached], owner: Option<Key>, cx: &App) -> Option<Div> {
    let theme = ui::theme(cx);
    let pictures: Vec<_> = files.iter().filter(|file| file.is_picture()).collect();
    let (more, others) = (pictures.len().saturating_sub(STRIP), files.len() - pictures.len());
    (!files.is_empty()).then(|| {
        let mut row = div().flex().flex_wrap().items_center().gap(px(note_ui::GAP)).text_color(theme.faint);
        row = row.children(pictures.into_iter().take(STRIP).map(|file| picture(file, owner, SMALL, cx)));
        row.when(more > 0, |row| row.child(format!("+{more}")))
            .when(others > 0, |row| row.child(format!("{} {others}", icons::ATTACH)))
    })
}

fn open(view: &mut WorkspaceView, file: Attached, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::uplink::remote_actions::host(&view.workspace, cx).is_some() {
        let path = std::path::PathBuf::from(format!("{FOLDER}/{}", file.place()));
        return view.open_path(&path, None, window, cx);
    }
    let path = place(&file);
    if path.is_file() {
        return view.open_path(&path, None, window, cx);
    }
    cx.spawn_in(window, async move |view, cx| {
        let brought = bring(file.clone(), None, cx).await;
        let _ = view.update_in(cx, |view, window, cx| match brought {
            Ok(path) => view.open_path(&path, None, window, cx),
            Err(reason) => crate::actions::alert(&view.workspace, &format!("{} is not here", file.name), reason, cx),
        });
    })
    .detach();
}
