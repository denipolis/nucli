mod agents;
mod chat;
mod chips;
mod file_view;
pub mod git;
mod keys;
pub mod look;
mod memory;
mod models;
mod notifications;
mod nucleus;
pub mod row;
mod search;
mod terminal;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, canvas, div, point, px,
};
use serde_json::Value;

use crate::commands::{self, Find, OpenKeybindingsFile, OpenSettingsFile};
use crate::font_picker::FontPicker;
use crate::icons;
use crate::menu;
use crate::motion::{self, Appear, Kept, Pose};
use crate::palette::{Item, Palette};
use crate::settings::{self, SettingsError};
use crate::settings_list::{Control, PAGES, Page, Setting};
use crate::store;
use crate::text_input::{InputEvent, SelectAll, TextInput};
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;
use row::{Grid, Line, Parts, Press, Row, Sheet, act, icon, link};
pub use row::{button, group};

type Save = Rc<dyn Fn(String, &mut App)>;
type Undo = Rc<dyn Fn(&mut App)>;

struct Field {
    row: SharedString,
    input: Entity<TextInput>,
    saved: String,
    save: Save,
    _subscriptions: [Subscription; 2],
}

struct Removed {
    text: SharedString,
    undo: Undo,
    _expires: Task<()>,
}

pub struct SettingsPage {
    pub focus: FocusHandle,
    pub scope: Option<String>,
    maximized: bool,
    filter: Entity<TextInput>,
    changed_only: bool,
    heads: Vec<(usize, Page)>,
    selected: Option<SharedString>,
    pointed: Option<SharedString>,
    reveal: Rc<Cell<bool>>,
    scroll: ScrollHandle,
    lines: Vec<Line>,
    fields: HashMap<SharedString, Field>,
    order: Vec<SharedString>,
    fresh: Option<SharedString>,
    opened: HashSet<SharedString>,
    spots: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    keys: keys::State,
    font_picker: Entity<FontPicker>,
    file_font_picker: Entity<FontPicker>,
    removed: Option<Removed>,
    strip: Kept<(SharedString, Undo)>,
    pub device: Option<String>,
    agents: agents::State,
    memory: memory::State,
    _filter_subscription: Subscription,
}

impl SettingsPage {
    fn fonts(&self, setting: &Setting) -> &Entity<FontPicker> {
        if setting.key == "editor.font" { &self.file_font_picker } else { &self.font_picker }
    }
}

#[derive(Clone, Default)]
struct Remembered {
    scope: Option<String>,
    maximized: bool,
}

impl gpui::Global for Remembered {}

fn remember(page: &SettingsPage, cx: &mut App) {
    cx.set_global(Remembered { scope: page.scope.clone(), maximized: page.maximized });
}

pub fn show(view: &mut WorkspaceView, page: Option<Page>, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let left = view.settings_left.take().filter(|_| view.settings_fade.pose().is_some());
    if let Some(left) = left {
        view.settings = Some(left);
    }
    if view.settings.is_none() {
        let filter = cx.new(|cx| TextInput::new("Search settings", cx));
        let subscription = cx.subscribe_in(&filter, window, |view, filter, event, window, cx| match event {
            InputEvent::Cancel if filter.read(cx).text.is_empty() => match view.settings.as_ref() {
                Some(page) if memory::is_shown(page, cx) => view.focus_current(window, cx),
                _ => close(view, window, cx),
            },
            InputEvent::Cancel => filter.update(cx, |filter, cx| filter.clear(cx)),
            InputEvent::Down | InputEvent::Submit => step(view, 1, window, cx),
            InputEvent::NextField => turn(view, !window.modifiers().shift, cx),
            InputEvent::Changed => {
                if let Some(page) = &mut view.settings {
                    page.selected = None;
                    page.scroll.set_offset(point(px(0.0), px(0.0)));
                }
                cx.notify();
            }
            InputEvent::Up => {}
        });
        let remembered = cx.try_global::<Remembered>().cloned().unwrap_or_default();
        view.settings = Some(SettingsPage {
            focus: cx.focus_handle(),
            scope: remembered.scope,
            maximized: remembered.maximized,
            filter,
            changed_only: false,
            heads: Vec::new(),
            selected: None,
            pointed: None,
            reveal: Default::default(),
            scroll: ScrollHandle::new(),
            lines: Vec::new(),
            fields: HashMap::new(),
            order: Vec::new(),
            fresh: None,
            opened: HashSet::new(),
            spots: Default::default(),
            keys: Default::default(),
            font_picker: cx.new(|cx| FontPicker::new(false, window, cx)),
            file_font_picker: cx.new(|cx| FontPicker::new(true, window, cx)),
            removed: None,
            strip: Kept::new(motion::BASE),
            device: None,
            agents: Default::default(),
            memory: Default::default(),
            _filter_subscription: subscription,
        });
        memory::resume(view, window, cx);
    }
    if let Some(page) = page {
        open_page(view, page, cx);
    }
    view.focus_current(window, cx);
    cx.notify();
}

pub fn show_setting(
    view: &mut WorkspaceView,
    setting: &'static Setting,
    scope: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    show(view, None, window, cx);
    open_scope(view, scope, cx);
    search::go(view, setting.page, Some(setting.key.into()), window, cx);
}

pub fn toggle(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if view.settings.is_some() {
        close(view, window, cx);
    } else {
        show(view, None, window, cx);
    }
}

pub fn commit_all(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    let ids: Vec<SharedString> = view.settings.iter().flat_map(|page| page.fields.keys().cloned()).collect();
    ids.iter().for_each(|id| commit(view, id, cx));
}

pub fn leave(view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>) {
    commit_all(view, cx);
    let Some(mut page) = view.settings.take() else { return };
    memory::keep(&page, cx);
    page.fresh = None;
    for picker in [&page.font_picker, &page.file_font_picker] {
        picker.update(cx, |picker, _| picker.hide());
    }
    view.settings_left = Some(page);
}

pub fn close(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    leave(view, cx);
    view.focus_current(window, cx);
    cx.notify();
}

pub fn focus(page: &SettingsPage, window: &mut Window, cx: &mut App) {
    let handle = memory::focus(page, window, cx).unwrap_or_else(|| match page.selected {
        Some(_) => page.focus.clone(),
        None => page.filter.focus_handle(cx),
    });
    window.focus(&handle, cx);
}

fn open_page(view: &mut WorkspaceView, page: Page, cx: &mut Context<WorkspaceView>) {
    if let Some(settings) = &mut view.settings {
        settings.selected = None;
        settings.keys = Default::default();
        settings.memory.leave();
        settings.scroll.set_offset(point(px(0.0), px(0.0)));
    }
    store::store(cx).update(cx, |store, cx| {
        store.ui.settings_page = page;
        store.changed(cx);
    });
}

fn open_scope(view: &mut WorkspaceView, scope: Option<String>, cx: &mut Context<WorkspaceView>) {
    if let Some(page) = &mut view.settings {
        page.scope = scope;
        page.memory.leave();
        remember(page, cx);
    }
    cx.notify();
}

fn turn(view: &mut WorkspaceView, forward: bool, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &view.settings else { return };
    if search::searching(page, cx) {
        search::jump(view, forward, cx);
        return;
    }
    let pages: Vec<Page> = Page::all().collect();
    let shown = view.store(cx).ui.settings_page;
    let current = pages.iter().position(|known| *known == shown).unwrap_or(0);
    let next = if forward { current + 1 } else { current + pages.len() - 1 } % pages.len();
    open_page(view, pages[next], cx);
}

fn step(view: &mut WorkspaceView, delta: isize, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &mut view.settings else { return };
    let current = page.selected.as_ref().and_then(|id| page.lines.iter().position(|line| line.id == *id));
    let next = match current {
        Some(index) => index as isize + delta,
        None if delta > 0 => 0,
        None => -1,
    };
    if next < 0 {
        page.selected = None;
        page.scroll.set_offset(point(px(0.0), px(0.0)));
    } else if let Some(line) = page.lines.get(next as usize) {
        page.selected = Some(line.id.clone());
        page.reveal.set(true);
    }
    focus(page, window, cx);
    cx.notify();
}

fn press(view: &mut WorkspaceView, press: Press, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let line = view.settings.as_ref().and_then(|page| {
        let id = page.selected.as_ref()?;
        page.lines.iter().find(|line| line.id == *id)
    });
    if let Some(run) = line.and_then(|line| line.act.clone()) {
        run(press, view, window, cx);
        cx.notify();
    }
}

fn key_down(view: &mut WorkspaceView, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(page) = &view.settings else { return };
    let stroke = &event.keystroke;
    if stroke.key == "escape" {
        if search::searching(page, cx) {
            search::leave(view, cx);
            view.focus_current(window, cx);
        } else {
            close(view, window, cx);
        }
        cx.stop_propagation();
        return;
    }
    if stroke.key == "enter" && stroke.modifiers.secondary(cx) && page.focus.is_focused(window) {
        search::go_to_selected(view, window, cx);
        cx.stop_propagation();
        return;
    }
    if page.focus.is_focused(window)
        && stroke.modifiers.alt
        && matches!(stroke.key.as_str(), "up" | "down")
        && agents::shift_selected(view, stroke.key == "up", cx)
    {
        cx.stop_propagation();
        return;
    }
    let plain = !stroke.modifiers.control && !stroke.modifiers.alt && !stroke.modifiers.platform;
    if !page.focus.is_focused(window) || !plain {
        return;
    }
    match stroke.key.as_str() {
        "up" => step(view, -1, window, cx),
        "down" => step(view, 1, window, cx),
        "enter" => press(view, Press::Open, window, cx),
        "space" => press(view, Press::Toggle, window, cx),
        "left" => press(view, Press::Less, window, cx),
        "right" => press(view, Press::More, window, cx),
        "tab" => turn(view, !stroke.modifiers.shift, cx),
        "backspace" | "delete" => {
            let selected = page.selected.as_ref();
            let line = page.lines.iter().find(|line| Some(&line.id) == selected);
            if let Some(reset) = line.and_then(|line| line.reset.clone()) {
                reset(view, window, cx);
                cx.notify();
            }
        }
        _ => {
            let Some(text) = stroke.key_char.clone().filter(|text| !text.chars().any(char::is_control)) else { return };
            let filter = page.filter.clone();
            window.focus(&filter.focus_handle(cx), cx);
            filter.update(cx, |filter, cx| {
                let end = filter.text.len();
                filter.splice(end..end, &text, cx);
                cx.emit(InputEvent::Changed);
            });
        }
    }
    cx.stop_propagation();
}

fn commit(view: &mut WorkspaceView, id: &SharedString, cx: &mut Context<WorkspaceView>) {
    let Some(field) = view.settings.as_mut().and_then(|page| page.fields.get_mut(id)) else { return };
    let text = field.input.read(cx).text.clone();
    if text != field.saved {
        field.saved.clone_from(&text);
        let save = field.save.clone();
        save(text, cx);
        cx.notify();
    }
}

fn select_row(view: &mut WorkspaceView, id: &SharedString, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    commit(view, id, cx);
    let Some(page) = &mut view.settings else { return };
    page.selected = page.fields.get(id).map(|field| field.row.clone());
    focus(page, window, cx);
    cx.notify();
}

fn next_field(view: &mut WorkspaceView, id: &SharedString, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    commit(view, id, cx);
    let Some(page) = &view.settings else { return };
    let back = window.modifiers().shift;
    let Some(index) = page.order.iter().position(|known| known == id) else { return };
    let count = page.order.len();
    let next = &page.order[if back { index + count - 1 } else { index + 1 } % count];
    if let Some(field) = page.fields.get(next) {
        window.focus(&field.input.focus_handle(cx), cx);
    }
}

pub struct Blank<'a> {
    pub row: &'a SharedString,
    pub id: SharedString,
    pub text: String,
    pub placeholder: &'a str,
    pub multiline: bool,
}

pub fn field(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    blank: Blank,
    save: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<Entity<TextInput>> {
    let id = SharedString::from(format!("{}/{}", sheet.scope().unwrap_or_default(), blank.id));
    let page = view.settings.as_mut()?;
    sheet.fields.push(id.clone());
    let fresh = page.fresh.take_if(|fresh| *fresh == blank.id).is_some();
    if let Some(field) = page.fields.get_mut(&id) {
        let input = field.input.clone();
        if fresh {
            input.update(cx, |input, cx| input.select_all(&SelectAll, window, cx));
            window.focus(&input.focus_handle(cx), cx);
        }
        let idle = !input.focus_handle(cx).is_focused(window) && input.read(cx).text == field.saved;
        if idle && field.saved != blank.text {
            input.update(cx, |input, cx| input.set_text(&blank.text, cx));
            field.saved = blank.text;
        }
        return Some(input);
    }
    let multiline = blank.multiline;
    let input = cx.new(|cx| {
        let input = TextInput::new(blank.placeholder, cx).with_text(&blank.text);
        if multiline { input.multiline().with_text(&blank.text) } else { input }
    });
    let events = cx.subscribe_in(&input, window, {
        let id = id.clone();
        move |view, input, event, window, cx| match event {
            InputEvent::Changed if multiline => commit(view, &id, cx),
            InputEvent::Changed => cx.notify(),
            InputEvent::Submit if multiline => input.update(cx, |input, cx| {
                let at = input.cursor_offset();
                input.splice(at..at, "\n", cx);
            }),
            InputEvent::Submit => select_row(view, &id, window, cx),
            InputEvent::Cancel => {
                let saved = view.settings.as_ref().and_then(|page| page.fields.get(&id)).map(|field| &field.saved);
                if let Some(saved) = saved.cloned() {
                    input.update(cx, |input, cx| input.set_text(&saved, cx));
                }
                select_row(view, &id, window, cx);
            }
            InputEvent::NextField => next_field(view, &id, window, cx),
            InputEvent::Up | InputEvent::Down if multiline => {}
            InputEvent::Up | InputEvent::Down => {
                select_row(view, &id, window, cx);
                step(view, if matches!(event, InputEvent::Up) { -1 } else { 1 }, window, cx);
            }
        }
    });
    let blur = cx.on_blur(&input.focus_handle(cx), window, {
        let id = id.clone();
        move |view, _, cx| commit(view, &id, cx)
    });
    if fresh {
        input.update(cx, |input, cx| input.select_all(&SelectAll, window, cx));
        window.focus(&input.focus_handle(cx), cx);
    }
    page.fields.insert(
        id,
        Field {
            row: blank.row.clone(),
            input: input.clone(),
            saved: blank.text,
            save: Rc::new(save),
            _subscriptions: [events, blur],
        },
    );
    Some(input)
}

pub fn edit_field(view: &WorkspaceView, sheet_scope: Option<&str>, id: &str, window: &mut Window, cx: &mut App) {
    let id = format!("{}/{id}", sheet_scope.unwrap_or_default());
    let Some(field) = view.settings.as_ref().and_then(|page| page.fields.get(id.as_str())) else { return };
    let input = field.input.clone();
    if !input.read(cx).multiline {
        let text = input.read(cx).text.clone();
        input.update(cx, |input, cx| input.set_text(&text, cx));
    }
    window.focus(&input.focus_handle(cx), cx);
}

pub fn offer_undo(
    view: &mut WorkspaceView,
    text: impl Into<SharedString>,
    undo: impl Fn(&mut App) + 'static,
    cx: &mut Context<WorkspaceView>,
) {
    let expires = cx.spawn(async move |view, cx| {
        cx.background_executor().timer(Duration::from_secs(10)).await;
        let _ = view.update(cx, |view, cx| {
            if let Some(page) = &mut view.settings {
                page.removed = None;
            }
            cx.notify();
        });
    });
    if let Some(page) = &mut view.settings {
        page.removed = Some(Removed { text: text.into(), undo: Rc::new(undo), _expires: expires });
    }
    cx.notify();
}

fn row_id(setting: &Setting, scope: Option<&str>) -> SharedString {
    match scope.filter(|scope| settings::is_project(Some(scope))) {
        Some(project) => format!("{project}/{}", setting.key).into(),
        None => setting.key.into(),
    }
}

fn fallback(setting: &Setting, scope: Option<&str>, cx: &App) -> (&'static str, Value) {
    let path = setting.path();
    match scope {
        Some(project) if settings::is_project(scope) => {
            ("Same as its workspace", settings::value(settings::parent(project, cx).as_deref(), &path, cx))
        }
        Some(_) => ("Same as all workspaces", settings::value(None, &path, cx)),
        None => ("Reset to the default", settings::default_value(&path)),
    }
}

fn reset(
    view: &mut WorkspaceView,
    setting: &'static Setting,
    workspace: Option<&str>,
    cx: &mut Context<WorkspaceView>,
) {
    let path = setting.path();
    let before = settings::value(workspace, &path, cx);
    settings::reset(workspace, &path, cx);
    if before != settings::value(workspace, &path, cx) {
        let workspace = workspace.map(String::from);
        offer_undo(
            view,
            format!(
                "{} is back to {}",
                setting.name,
                if workspace.is_some() { "the shared value" } else { "the default" }
            ),
            move |cx| _ = settings::set(workspace.as_deref(), &path, before.clone(), cx),
            cx,
        );
    }
}

fn open_select(
    view: &mut WorkspaceView,
    setting: &'static Setting,
    workspace: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Control::Select(options) = setting.control else { return };
    let value = setting.value(workspace.as_deref(), cx);
    let options = options(cx);
    let initial = options.iter().position(|(_, option)| *option == value).unwrap_or(0);
    let items = options
        .into_iter()
        .enumerate()
        .map(|(index, (label, option))| {
            let workspace = workspace.clone();
            Item::new(label, move |_, window, cx| {
                row::change(setting, workspace.as_deref(), option.clone(), window, cx);
            })
            .glyph(if index == initial { icons::CHECK } else { "" }, None)
        })
        .collect();
    let row = row_id(setting, workspace.as_deref());
    let spot = view.settings.as_ref().and_then(|page| page.spots.borrow().get(&row).copied()).unwrap_or_default();
    let below = point(spot.left(), spot.bottom() + px(2.0));
    let width = f32::from(spot.size.width).max(settings::within(window, cx).ui_font_size() * 26.0);
    if let Some(page) = &mut view.settings {
        page.selected = Some(row);
    }
    let palette = cx.new(|cx| Palette::new(setting.name, "type to filter", items, initial, cx).dropdown(below, width));
    view.show_palette(palette, window, cx);
}

fn next_choice(choices: &[(&str, &str)], value: &Value, press: Press) -> Option<Value> {
    let current = choices.iter().position(|(_, known)| value == known).unwrap_or(0);
    let next = match press {
        Press::Less => current.checked_sub(1)?,
        Press::More => current + 1,
        Press::Open | Press::Toggle => (current + 1) % choices.len(),
    };
    choices.get(next).map(|(_, value)| Value::from(*value))
}

fn press_setting(
    setting: &'static Setting,
    press: Press,
    workspace: Option<&str>,
    view: &mut WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let value = setting.value(workspace, cx);
    let next = match (setting.control, press) {
        (Control::Switch, Press::Less) => Some(Value::Bool(false)),
        (Control::Switch, Press::More) => Some(Value::Bool(true)),
        (Control::Switch, _) => Some(Value::Bool(!value.as_bool().unwrap_or_default())),
        (Control::Choice(choices), press) => next_choice(choices, &value, press),
        (Control::Number { .. }, Press::Less) => row::stepped(setting, &value, -1.0),
        (Control::Number { .. }, Press::More) => row::stepped(setting, &value, 1.0),
        (Control::Number { .. } | Control::Text(_) | Control::List(_) | Control::Custom, Press::Open) => {
            edit_field(view, workspace, setting.key, window, cx);
            None
        }
        (Control::Select(_), Press::Open) => {
            open_select(view, setting, workspace.map(String::from), window, cx);
            None
        }
        (Control::Model(none), Press::Open) => {
            models::open_setting(view, setting, none, workspace.map(String::from), window, cx);
            None
        }
        (Control::Font, Press::Open) => {
            if let Some(fonts) = view.settings.as_ref().map(|page| page.fonts(setting).clone()) {
                fonts.update(cx, |fonts, cx| fonts.show(window, cx));
            }
            None
        }
        _ => None,
    };
    if let Some(next) = next.filter(|next| *next != value) {
        row::change(setting, workspace, next, window, cx);
    }
}

fn line_of(text: &str, path: &[&str]) -> Option<usize> {
    let (mut line, mut depth, mut level) = (1, 0, 0);
    let mut chars = text.char_indices();
    while let Some((start, character)) = chars.next() {
        match character {
            '\n' => line += 1,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth < level + 1 && level > 0 {
                    return None;
                }
            }
            '"' => {
                let mut escaped = false;
                let end = chars.find(|(_, character)| {
                    let ends = *character == '"' && !escaped;
                    escaped = *character == '\\' && !escaped;
                    ends
                });
                let (end, _) = end?;
                let key = text[end + 1..].trim_start().starts_with(':');
                if key && depth == level + 1 && text[start + 1..end] == *path[level] {
                    level += 1;
                    if level == path.len() {
                        return Some(line);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn show_in_file(
    view: &mut WorkspaceView,
    path: &[&str],
    workspace: Option<&str>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let file = crate::paths::settings_file();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let own = workspace.and_then(|id| line_of(&text, &[&settings::keys_of(id), path].concat()));
    crate::file_view::open_config(view, file, own.or_else(|| line_of(&text, path)), window, cx);
}

fn items(setting: &'static Setting, workspace: Option<&str>, names: &[(String, String)], cx: &App) -> Vec<menu::Item> {
    let valued = |label: String, value: Value, run: menu::Run| menu::Item::Action {
        label: label.into(),
        key: setting.show(&value, cx),
        run,
    };
    let own = workspace.map(String::from);
    let mut items = Vec::new();
    if setting.changed(workspace, cx) {
        let (label, value) = fallback(setting, workspace, cx);
        let scope = own.clone();
        items.push(valued(
            format!("{} {label}", icons::DISCARD),
            value,
            Rc::new(move |view, _, cx| reset(view, setting, scope.as_deref(), cx)),
        ));
        if let Some(scope) = own.clone().filter(|_| !settings::is_project(workspace)) {
            items.push(menu::action(format!("{} Use for all workspaces", icons::CHECK), move |_, _, cx| {
                let value = setting.value(Some(&scope), cx);
                if settings::set(None, &setting.path(), value, cx) {
                    settings::reset(Some(&scope), &setting.path(), cx);
                }
            }));
        }
        items.push(menu::Item::Separator);
    }
    if setting.per_workspace() && !names.is_empty() && !settings::is_project(workspace) {
        let general = workspace.map(|_| (None, "All workspaces".to_string(), icons::SETTINGS));
        let others = names.iter().filter(|(id, _)| Some(id.as_str()) != workspace);
        for (scope, name, glyph) in
            general.into_iter().chain(others.map(|(id, name)| (Some(id.clone()), name.clone(), icons::WINDOW)))
        {
            let value = setting.value(scope.as_deref(), cx);
            items.push(valued(
                format!("{glyph} {name}"),
                value,
                Rc::new(move |view, _, cx| open_scope(view, scope.clone(), cx)),
            ));
        }
        items.push(menu::Item::Separator);
    }
    items.push(menu::copy(format!("{} Copy {}", icons::COPY, setting.key), setting.key));
    items.push(menu::action(format!("{} Show in settings.json", icons::CODE), move |view, window, cx| {
        show_in_file(view, &setting.path(), own.as_deref(), window, cx)
    }));
    items
}

pub fn frame_row(setting: &'static Setting, row: Row, sheet: &Sheet, cx: &App) -> Row {
    let workspace = sheet.workspace.clone();
    let theme = &sheet.theme;
    let path = setting.path();
    let names = sheet.names.clone();
    let changed = setting.changed(sheet.scope(), cx);
    let mut row = row
        .act(act({
            let workspace = workspace.clone();
            move |press, view, window, cx| press_setting(setting, press, workspace.as_deref(), view, window, cx)
        }))
        .menu({
            let (workspace, names) = (workspace.clone(), names.clone());
            let searching = sheet.searching;
            move |cx| {
                let mut items = items(setting, workspace.as_deref(), &names, cx);
                if searching {
                    items.insert(0, search::go_item(setting.page, setting.key));
                }
                items
            }
        });
    let fault = settings::fault(sheet.scope(), &path, cx);
    let wrong = fault.is_some();
    if let Some(fault) = fault {
        row = row.warn("Wrong value in the file, not used", theme.red).help(fault);
    } else if setting.key == "notifications" && workspace.is_some() && !settings::get(cx).notifications {
        row = row.warn("Off for all workspaces", theme.orange);
    }
    if changed || wrong {
        let (label, value) = fallback(setting, sheet.scope(), cx);
        let label = if workspace.is_none() { "Default" } else { label };
        let value = setting.show(&value, cx);
        let tip = if value.is_empty() { label.to_string() } else { format!("{label}: {value}") };
        row = row.changed(tip, {
            let workspace = workspace.clone();
            move |view, _, cx| reset(view, setting, workspace.as_deref(), cx)
        });
    }
    if workspace.is_none() && setting.per_workspace() {
        for (id, name) in names.into_iter().filter(|(id, _)| settings::is_set(Some(id), &path, cx)) {
            let tip = format!("{name} has its own: {}", setting.show(&setting.value(Some(&id), cx), cx));
            row = row.icon(own(id, &name, tip, sheet));
        }
    }
    if let Some(mark) = git::mark(setting, sheet, cx) {
        row = row.icon(mark);
    }
    row
}

fn own(id: String, name: &str, tip: String, sheet: &Sheet) -> gpui::Stateful<gpui::Div> {
    let theme = &sheet.theme;
    let accent = theme.accent;
    div()
        .id(SharedString::from(format!("own-{id}")))
        .flex_none()
        .px(px(4.0))
        .text_color(theme.faint)
        .hover(move |style| style.text_color(accent))
        .child(if sheet.grid.notes { format!("{} {name}", icons::WINDOW) } else { icons::WINDOW.into() })
        .tooltip(ui::tooltip(tip))
        .on_click(elsewhere(id))
}

fn elsewhere(id: String) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| {
        let id = id.clone();
        if let Some(Some(view)) = window.root::<WorkspaceView>() {
            view.update(cx, |view, cx| open_scope(view, Some(id), cx));
        }
    }
}

fn setting_row(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    setting: &'static Setting,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let id = sheet.workspace.as_ref().unwrap_or(&view.workspace);
    if setting.key == "nucleus.heartbeat" && !crate::nucleus::runs_claude(id, cx) {
        return;
    }
    let theme = sheet.theme.clone();
    let row = row_id(setting, sheet.scope());
    let workspace = sheet.workspace.clone();
    let input = match setting.control {
        Control::Number { .. } | Control::Text(_) | Control::List(_) => {
            let value = setting.value(sheet.scope(), cx);
            let placeholder = match setting.control {
                Control::Text(placeholder) | Control::List(placeholder) => placeholder,
                _ => "",
            };
            let blank = Blank {
                row: &row,
                id: setting.key.into(),
                text: row::text_of(setting, &value),
                placeholder,
                multiline: false,
            };
            let save = move |text: String, cx: &mut App| {
                if let Some(value) = row::typed(setting, &text) {
                    settings::set(workspace.as_deref(), &setting.path(), value, cx);
                }
            };
            field(view, sheet, blank, save, window, cx)
        }
        _ => None,
    };
    let Some(page) = &view.settings else { return };
    let idle = input.as_ref().is_some_and(|input| !input.focus_handle(cx).is_focused(window));
    let worded =
        matches!(setting.control, Control::Number { .. }) && !(setting.unit.is_empty() && setting.zero.is_empty());
    let scope = sheet.workspace.clone();
    let words = (idle && worded).then(|| {
        div()
            .id(SharedString::from(format!("{}-words", setting.key)))
            .cursor_text()
            .child(setting.show(&setting.value(sheet.scope(), cx), cx))
            .on_click(cx.listener(move |view, _, window, cx| {
                edit_field(view, scope.as_deref(), setting.key, window, cx);
                cx.notify();
            }))
            .into_any_element()
    });
    let parts = Parts { input: input.as_ref(), words, fonts: Some(page.fonts(setting)) };
    let mut control = row::control(setting, sheet.scope(), parts, sheet.grid, &theme, cx);
    if matches!(setting.control, Control::Select(_) | Control::Model(_)) {
        let spots = page.spots.clone();
        let (workspace, spot) = (sheet.workspace.clone(), row.clone());
        control = div()
            .id(SharedString::from(format!("{}-select", setting.key)))
            .relative()
            .child(control)
            .child(
                canvas(move |bounds, _, _| _ = spots.borrow_mut().insert(spot.clone(), bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                press_setting(setting, Press::Open, workspace.as_deref(), view, window, cx);
            }))
            .into_any_element();
    }
    let typed = input.map(|input| input.read(cx).text.clone()).unwrap_or_default();
    let mut row = Row::new(row, setting.name, control).note(setting.note).help(setting.help);
    row = match git::note(setting, sheet.scope(), &typed, sheet, cx) {
        Some((note, Some(color))) => row.warn(note, color),
        Some((note, None)) => row.note(note),
        None => row,
    };
    let row = frame_row(setting, row, sheet, cx);
    sheet.push(row, cx);
}

fn custom(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    setting: &'static Setting,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    match setting.key {
        "agents" | "shells" if sheet.searching => search::named(sheet, setting, cx),
        "theme_dark" | "theme_light" => look::theme_row(sheet, setting, cx),
        "accent" => look::accent_row(view, sheet, setting, window, cx),
        "titlebar_hidden" => look::titlebar_rows(sheet, setting, cx),
        "hidden_agents" => agents::offered(sheet, cx),
        "shells" => terminal::shells(view, sheet, window, cx),
        "env" => terminal::environment(view, sheet, setting, window, cx),
        "hidden_chips" if sheet.searching => chips::chips(sheet, cx),
        "hidden_chips" => chips::board(sheet, cx),
        "chip_order" if sheet.searching => chips::order(sheet, setting, cx),
        "nucleus.prompt" => nucleus::prompt(view, sheet, setting, window, cx),
        "nucleus.agents" => nucleus::agents(view, sheet, cx),
        "uplink.excluded_networks" => crate::uplink::page::networks(sheet, setting, cx),
        _ => {}
    }
}

fn fill(view: &mut WorkspaceView, sheet: &mut Sheet, page: Page, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if page.differs() {
        scope_line(sheet);
    }
    match page {
        Page::Keybindings => return keys::keys(view, sheet, cx),
        Page::Terminal if sheet.workspace.is_none() || page.differs() => terminal::sample(sheet, window, cx),
        Page::Chat => chat::sample(sheet, cx),
        Page::FileView if sheet.workspace.is_none() => file_view::sample(sheet, window, cx),
        _ => {}
    }
    let mut group = "";
    let mut shared = 0;
    for setting in page.settings() {
        if sheet.workspace.is_some() && !setting.per_workspace() {
            shared += 1;
            continue;
        }
        if setting.page == Page::Uplink
            && sheet.workspace.is_none()
            && setting.key != "uplink.enabled"
            && !settings::get(cx).uplink.enabled
        {
            continue;
        }
        let own = matches!(setting.control, Control::Custom);
        let event = setting.key.starts_with("notify.events.");
        if setting.group != group && event {
            notifications::events_heading(sheet);
        } else if setting.group != group && (!own || matches!(setting.key, "env" | "accent" | "titlebar_hidden")) {
            let icons = match setting.group {
                "Theme" => look::theme_icons(&sheet.theme),
                "The Nucleus" => nucleus::restart_icon(view, sheet, cx),
                _ => Vec::new(),
            };
            sheet.heading(setting.group, icons);
        }
        group = setting.group;
        if own {
            custom(view, sheet, setting, window, cx)
        } else if event {
            notifications::event(sheet, setting, cx)
        } else {
            setting_row(view, sheet, setting, window, cx)
        }
        if setting.key == "density" {
            look::font_link(sheet, cx);
        }
        if setting.key == "uplink.enabled" {
            crate::uplink::page::render(view, sheet, window, cx);
        }
    }
    if page == Page::Notifications {
        notifications::quiet(sheet, cx);
    }
    if page == Page::Git {
        git::projects(view, sheet, window, cx);
    }
    if page == Page::Nucleus {
        memory::section(view, sheet, window, cx);
    }
    shared_line(sheet, Some(page), shared, cx);
}

fn scope_line(sheet: &mut Sheet) {
    let name = sheet.names.iter().find(|(id, _)| Some(id.as_str()) == sheet.scope()).map(|(_, name)| name.clone());
    if let Some(name) = name {
        sheet.text(format!("{name} follows all workspaces until you change a row here"), sheet.theme.faint);
    }
}

fn shared_line(sheet: &mut Sheet, page: Option<Page>, shared: usize, cx: &Context<WorkspaceView>) {
    if shared == 0 {
        return;
    }
    let theme = sheet.theme.clone();
    let text = match (shared, sheet.body.is_empty()) {
        _ if page == Some(Page::Agents) => "Agents are added and edited for all workspaces at once".to_string(),
        (1, true) => "This is the same in every workspace".to_string(),
        (_, true) => "These settings are the same in every workspace".to_string(),
        (1, false) => "1 more is the same in every workspace".to_string(),
        (count, false) => format!("{count} more are the same in every workspace"),
    };
    sheet.place(
        "all-workspaces",
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(16.0))
            .pl(px(12.0))
            .pt(px(sheet.grid.line))
            .child(div().text_color(theme.faint).child(text))
            .child(
                link("all-workspaces", "All workspaces", &theme)
                    .on_click(cx.listener(|view, _, _, cx| open_scope(view, None, cx))),
            )
            .into_any_element(),
    );
}

fn query(page: &SettingsPage, cx: &App) -> String {
    page.filter.read(cx).text.trim().to_lowercase()
}

struct Frame {
    size: f32,
    width: f32,
    full: bool,
    wide_nav: bool,
}

pub fn dialog_width(maximized: bool, window: &Window, cx: &App) -> (f32, bool) {
    let scale = settings::here(cx).ui_font_size() / 13.0;
    let available = f32::from(window.viewport_size().width);
    match maximized || available < 900.0 * scale {
        true => (available, true),
        false => ((available * 0.84).clamp(860.0 * scale, 1240.0 * scale), false),
    }
}

impl Frame {
    fn new(view: &WorkspaceView, window: &Window, cx: &App) -> Frame {
        let size = settings::here(cx).ui_font_size();
        let scale = size / 13.0;
        let (width, full) = dialog_width(view.settings.as_ref().is_some_and(|page| page.maximized), window, cx);
        Frame { size, width, full, wide_nav: width >= 800.0 * scale }
    }

    fn nav(&self) -> f32 {
        self.size * if self.wide_nav { 16.0 } else { 3.2 }
    }
}

fn nav(
    frame: &Frame,
    current: Option<Page>,
    hits: Option<&[Page]>,
    scope: Option<&str>,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let mut list = div()
        .id("settings-nav")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(frame.nav()))
        .h_full()
        .pb(px(10.0))
        .overflow_y_scroll()
        .bg(theme.surface)
        .border_r_1()
        .border_color(theme.border);
    for (index, (group, pages)) in PAGES.into_iter().enumerate() {
        list = if frame.wide_nav {
            list.child(div().pt(px(12.0)).pb(px(2.0)).px(px(14.0)).text_color(theme.faint).child(group))
        } else {
            list.child(
                div().my(px(5.0)).when(index > 0, |this| this.border_t_1().border_color(theme.border).pt(px(5.0))),
            )
        };
        for page in Page::all().filter(|page| pages.contains(page)) {
            let active = Some(page) == current;
            let quiet = match hits {
                Some(hits) => !hits.contains(&page),
                None => scope.is_some() && !page.differs(),
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("page-{}", page.title())))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(9.0))
                    .px(px(if frame.wide_nav { 16.0 } else { frame.size }))
                    .py(px(2.0))
                    .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .when(!active, |this| {
                        this.text_color(if quiet { theme.faint } else { theme.muted })
                            .hover(|style| style.bg(theme.hover).text_color(theme.text))
                    })
                    .child(div().flex_none().w(px(frame.size * 1.3)).child(page.glyph()))
                    .when(frame.wide_nav, |this| this.child(div().flex_1().min_w_0().truncate().child(page.title())))
                    .when(!frame.wide_nav, |this| this.tooltip(ui::tooltip(page.title())))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        search::leave(view, cx);
                        open_page(view, page, cx);
                        view.focus_current(window, cx);
                    })),
            );
        }
    }
    list.into_any_element()
}

fn scopes(
    frame: &Frame,
    search: f32,
    names: &[(String, String)],
    scope: Option<&str>,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> Div {
    let char = frame.size * 0.6;
    let all = std::iter::once((None, "All workspaces".to_string()))
        .chain(names.iter().map(|(id, name)| (Some(id.clone()), name.clone())));
    let needed: f32 = all.clone().map(|(_, name)| name.chars().count() as f32 * char + 20.0).sum();
    let row = div().flex().flex_1().min_w_0().overflow_hidden();
    if needed + search + char * 14.0 + 40.0 > frame.width {
        let name = all.clone().find(|(id, _)| id.as_deref() == scope).map(|(_, name)| name).unwrap_or_default();
        let choices: Vec<(Option<String>, String)> = all.collect();
        let current = scope.map(String::from);
        return row.child(
            div()
                .id("scope")
                .flex()
                .min_w_0()
                .gap(px(6.0))
                .px(px(10.0))
                .bg(theme.accent)
                .text_color(theme.on_accent)
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_none().child(icons::CHEVRON_DOWN))
                .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                    let items = choices
                        .iter()
                        .cloned()
                        .map(|(id, name)| {
                            let mark = if id == current { icons::CHECK } else { " " };
                            menu::action(format!("{mark} {name}"), move |view, _, cx| open_scope(view, id.clone(), cx))
                        })
                        .collect();
                    view.open_menu(event.position(), items, cx);
                })),
        );
    }
    row.children(all.map(|(id, name)| {
        let active = id.as_deref() == scope;
        div()
            .id(SharedString::from(format!("scope-{}", id.as_deref().unwrap_or("all"))))
            .flex_none()
            .px(px(10.0))
            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(!active, |this| {
                this.text_color(theme.muted).hover(|style| style.bg(theme.hover).text_color(theme.text))
            })
            .child(name)
            .on_click(cx.listener(move |view, _, _, cx| open_scope(view, id.clone(), cx)))
    }))
}

fn header(
    page: &SettingsPage,
    bindings: bool,
    frame: &Frame,
    names: &[(String, String)],
    scope: Option<&str>,
    theme: &Theme,
    cx: &Context<WorkspaceView>,
) -> Div {
    let search = (frame.width * 0.3).clamp(frame.size * 12.0, frame.size * 24.0);
    let filled = !page.filter.read(cx).text.is_empty();
    let button = |id: &'static str, glyph: &'static str, tip: &'static str| {
        div()
            .id(id)
            .px(px(8.0))
            .text_color(theme.muted)
            .hover(|style| style.bg(theme.hover).text_color(theme.text))
            .child(glyph)
            .tooltip(ui::tooltip(tip))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .pl(px(10.0))
        .pr(px(6.0))
        .py(px(5.0))
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .child(
            row::frame(search, theme)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .bg(theme.background)
                .child(div().flex_none().text_color(theme.faint).child(icons::SEARCH))
                .child(div().flex_1().min_w_0().child(page.filter.clone()))
                .when(filled, |this| {
                    this.child(icon("clear-search", icons::CLOSE, "Clear", theme).on_click(cx.listener(
                        |view, _, _, cx| {
                            if let Some(page) = &view.settings {
                                page.filter.clone().update(cx, |filter, cx| filter.clear(cx));
                            }
                        },
                    )))
                })
                .child(search::filter_button(page.changed_only, theme, cx)),
        )
        .child(scopes(frame, search, names, scope, theme, cx))
        .child(
            div()
                .flex()
                .flex_none()
                .child(
                    button(
                        "settings-file",
                        icons::CODE,
                        if bindings { "Open keybindings.json" } else { "Open settings.json" },
                    )
                    .on_click(move |_, window, cx| window.dispatch_action(file_action(bindings), cx)),
                )
                .when(!frame.full || page.maximized, |this| {
                    let (glyph, tip) = if page.maximized {
                        (icons::CAPTION_RESTORE, "Restore")
                    } else {
                        (icons::CAPTION_MAXIMIZE, "Fill the window")
                    };
                    this.child(button("settings-maximize", glyph, tip).on_click(cx.listener(|view, _, _, cx| {
                        if let Some(page) = &mut view.settings {
                            page.maximized = !page.maximized;
                            remember(page, cx);
                        }
                        cx.notify();
                    })))
                })
                .child(
                    button("settings-close", icons::CLOSE, "Close")
                        .on_click(cx.listener(|view, _, window, cx| close(view, window, cx))),
                ),
        )
}

fn file_action(bindings: bool) -> Box<dyn gpui::Action> {
    if bindings { Box::new(OpenKeybindingsFile) } else { Box::new(OpenSettingsFile) }
}

fn strip(color: gpui::Hsla, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .px(px(16.0))
        .py(px(4.0))
        .bg(theme.elevated)
        .border_color(theme.border)
        .text_color(color)
}

pub fn layer(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let pose = view.settings_fade.follow(view.settings.is_some(), window, cx);
    let Some(pose) = pose.filter(|pose| !pose.open) else {
        view.settings_left = None;
        return pose.map(|pose| render(view, pose, window, cx));
    };
    std::mem::swap(&mut view.settings, &mut view.settings_left);
    let page = render(view, pose, window, cx);
    std::mem::swap(&mut view.settings, &mut view.settings_left);
    Some(page)
}

fn render(view: &mut WorkspaceView, pose: Pose, window: &mut Window, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let Some(page) = &view.settings else { return div().into_any_element() };
    let _layer = ui::within(ui::Layer::Dialog);
    let theme = ui::theme(cx);
    let names: Vec<(String, String)> =
        view.store(cx).workspaces.iter().map(|workspace| (workspace.id.clone(), workspace.name.clone())).collect();
    let workspace = page.scope.clone().filter(|scope| names.iter().any(|(id, _)| id == scope));
    let query = query(page, cx);
    let searching = search::searching(page, cx);
    let changed_only = page.changed_only;
    let stored = view.store(cx).ui.settings_page;
    let current = (!searching).then(|| Page::all().find(|known| *known == stored).unwrap_or_default());
    let hits = searching.then(|| search::pages(&query, changed_only, workspace.as_deref(), cx));
    let frame = Frame::new(view, window, cx);
    let bindings = current == Some(Page::Keybindings);
    let unreadable = if bindings {
        cx.try_global::<commands::Keys>().and_then(|keys| keys.error.clone())
    } else {
        cx.try_global::<SettingsError>().and_then(|error| error.unreadable.clone())
    };
    let margin = if frame.wide_nav { 22.0 } else { 14.0 };
    let content = (frame.width - frame.nav() - margin * 2.0).min(frame.size * 0.6 * 130.0);
    let shown = page.focus.is_focused(window) && window.last_input_was_keyboard();
    let (key, travel, duration) = match current {
        Some(Page::Nucleus) if memory::is_shown(page, cx) => ("memory", motion::NEAR, motion::SLOW),
        Some(current) => (current.title(), motion::NEAR, motion::SLOW),
        None => ("search", px(0.0), motion::BASE),
    };
    let body_id = SharedString::from(format!("settings-body-{key}-{}", workspace.as_deref().unwrap_or_default()));
    let lane = motion::lane(SharedString::from(format!("{body_id}-rows")), searching || bindings, window, cx);
    let mut sheet = Sheet {
        lane: lane.clone(),
        theme: theme.clone(),
        grid: Grid::new(settings::here(cx), content),
        workspace: workspace.clone(),
        names: names.clone(),
        query: query.clone(),
        searching,
        changed_only,
        heads: Vec::new(),
        locked: unreadable.is_some(),
        selected: page.selected.clone().filter(|id| shown || page.pointed.as_ref() == Some(id)),
        reveal: page.reveal.clone(),
        scroll: page.scroll.clone(),
        lines: Vec::new(),
        fields: Vec::new(),
        opened: page.opened.clone(),
        body: Vec::new(),
    };
    page.font_picker.clone().update(cx, |fonts, _| fonts.workspace.clone_from(&workspace));
    let mut panes = None;
    match current {
        Some(Page::Agents) if workspace.is_none() => {
            panes = Some(agents::page(view, &mut sheet, frame.width - frame.nav(), window, cx))
        }
        Some(_) if key == "memory" => panes = Some(memory::page(view, &sheet, margin, cx)),
        Some(current) => fill(view, &mut sheet, current, window, cx),
        None => search::results(view, &mut sheet, window, cx),
    }
    let Sheet { lines, fields, body, locked, heads, .. } = sheet;
    let Some(page) = &mut view.settings else { return div().into_any_element() };
    (page.lines, page.order, page.heads) = (lines, fields, heads);
    let removed = page.removed.as_ref().map(|removed| (removed.text.clone(), removed.undo.clone()));
    let removed = page.strip.follow(removed.as_ref(), |old, new| old.0 == new.0, window, cx);
    let Some(page) = &view.settings else { return div().into_any_element() };
    let content = div()
        .relative()
        .flex()
        .flex_col()
        .w(px(content))
        .mx(px(margin))
        .pt(px(8.0))
        .pb(px(28.0))
        .when(locked, |this| this.opacity(0.5))
        .child(lane.mark())
        .children(body)
        .when(locked, |this| this.child(div().absolute().top_0().left_0().size_full().block_mouse_except_scroll()));
    let panel: Stateful<Div> = div()
        .id("settings-page")
        .key_context("Settings")
        .track_focus(&page.focus)
        .flex()
        .flex_col()
        .w(px(frame.width))
        .map(|this| {
            if frame.full { this.h_full() } else { this.h(gpui::relative(0.88)).border_1().border_color(theme.border) }
        })
        .bg(theme.background)
        .child(crate::spinner::cover())
        .occlude()
        .on_click(|_, _, cx| cx.stop_propagation())
        .capture_any_mouse_down(cx.listener(|view, _, _, cx| {
            if view.settings.as_mut().is_some_and(|page| page.keys.stop()) {
                cx.notify();
            }
        }))
        .on_action(cx.listener(|view, _: &Find, window, cx| {
            if let Some(page) = &mut view.settings {
                page.selected = None;
                let text = page.filter.read(cx).text.clone();
                page.filter.update(cx, |filter, cx| filter.set_text(&text, cx));
                window.focus(&page.filter.focus_handle(cx), cx);
            }
        }))
        .on_key_down(cx.listener(key_down))
        .child(header(page, bindings, &frame, &names, workspace.as_deref(), &theme, cx))
        .when_some(unreadable, |this, error| {
            this.child(
                strip(theme.red, &theme)
                    .border_b_1()
                    .child(div().min_w_0().child(format!("{error}. Fix the file to change anything here")))
                    .child(
                        link("fix-file", if bindings { "Open keybindings.json" } else { "Open settings.json" }, &theme)
                            .on_click(move |_, window, cx| window.dispatch_action(file_action(bindings), cx)),
                    ),
            )
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(nav(&frame, current, hits.as_deref(), workspace.as_deref(), &theme, cx))
                .child(match panes {
                    Some(panes) => div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            div()
                                .size_full()
                                .child(div().size_full().when(locked, |this| this.opacity(0.5)).child(panes))
                                .appear(body_id, duration, travel),
                        )
                        .when(locked, |this| this.child(div().absolute().size_full().block_mouse_except_scroll()))
                        .into_any_element(),
                    None => div()
                        .id("settings-content")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .track_scroll(&page.scroll)
                        .child(div().child(content).appear(body_id, duration, travel))
                        .into_any_element(),
                }),
        )
        .when_some(removed, |this, ((text, undo), pose)| {
            let id = SharedString::from(format!("undo-{text}"));
            let text = div().min_w_0().truncate().child(text).appear(id, motion::BASE, px(0.0));
            let strip = strip(theme.text, &theme).border_t_1().child(text).child(
                div()
                    .id("undo")
                    .flex_none()
                    .px(px(8.0))
                    .text_color(theme.accent)
                    .hover(|style| style.bg(theme.hover))
                    .child(format!("{} Undo", icons::DISCARD))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        undo(cx);
                        if let Some(page) = &mut view.settings {
                            page.removed = None;
                        }
                        cx.notify();
                    })),
            );
            let place = div().flex_none().when(!pose.open, |this| this.absolute().bottom_0().left_0().w_full());
            this.child(place.child(pose.show(strip, motion::NEAR)))
        });
    let shade = div()
        .id("settings-backdrop")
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
    pose.veil(pose.dim(shade, 0.3)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_line_of_a_key() {
        let text = "{\n  \"agents\": [\n    {\"name\": \"a \\\"theme\\\"\", \"theme\": \"x\"}\n  ],\n  \"theme\": \"nucli\",\n  \"workspaces\": {\n    \"w\": {\n      \"theme\": \"x\"\n    }\n  }\n}";
        assert_eq!(line_of(text, &["theme"]), Some(5));
        assert_eq!(line_of(text, &["workspaces", "w", "theme"]), Some(8));
        assert_eq!(line_of(text, &["workspaces", "v", "theme"]), None);
        assert_eq!(line_of(text, &["font"]), None);
    }

    #[test]
    fn choices_stop_at_the_ends_and_wrap_on_enter() {
        let choices = [("A", "a"), ("B", "b")];
        assert_eq!(next_choice(&choices, &"a".into(), Press::Less), None);
        assert_eq!(next_choice(&choices, &"a".into(), Press::More), Some("b".into()));
        assert_eq!(next_choice(&choices, &"b".into(), Press::More), None);
        assert_eq!(next_choice(&choices, &"b".into(), Press::Open), Some("a".into()));
    }
}
