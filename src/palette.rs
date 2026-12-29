use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, px, relative, uniform_list,
};

use crate::fuzzy::{self, Found};
use crate::icons;
use crate::picks::{self, Picks};
use crate::text_input::{InputEvent, TextInput};
use crate::ui;
use crate::uplink::mark::Elsewhere;
use crate::window::WorkspaceView;

const PICTURE: (f32, f32) = (600.0, 260.0);

pub type Run = Rc<dyn Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>)>;

#[derive(Clone)]
pub struct Item {
    pub title: SharedString,
    pub subtitle: SharedString,
    pub glyph: &'static str,
    pub color: Option<Hsla>,
    pub detail: SharedString,
    pub place: Option<Elsewhere>,
    pub section: SharedString,
    pub kind: Option<Kind>,
    pub key: SharedString,
    pub id: SharedString,
    pub keywords: Vec<SharedString>,
    pub rank: i32,
    pub path: bool,
    pub digit: Option<usize>,
    pub hidden_when_empty: bool,
    pub run: Run,
    pub alternate: Option<Run>,
    pub preview: Option<Run>,
    pub star: Option<bool>,
    pub stays: bool,
    pub off: Option<SharedString>,
    pub pictures: Vec<crate::kept::view::Shown>,
}

impl Item {
    pub fn new(
        title: impl Into<SharedString>,
        run: impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
    ) -> Item {
        Item {
            title: title.into(),
            subtitle: SharedString::default(),
            glyph: "",
            color: None,
            place: None,
            detail: SharedString::default(),
            section: SharedString::default(),
            kind: None,
            key: SharedString::default(),
            id: SharedString::default(),
            keywords: Vec::new(),
            rank: 0,
            path: false,
            digit: None,
            hidden_when_empty: false,
            run: Rc::new(run),
            alternate: None,
            preview: None,
            star: None,
            stays: false,
            off: None,
            pictures: Vec::new(),
        }
    }

    pub fn pictures(mut self, pictures: Vec<crate::kept::view::Shown>) -> Item {
        self.pictures = pictures;
        self
    }

    pub fn subtitle(mut self, text: impl Into<SharedString>) -> Item {
        self.subtitle = text.into();
        self
    }

    pub fn glyph(mut self, glyph: &'static str, color: Option<Hsla>) -> Item {
        self.glyph = glyph;
        self.color = color;
        self
    }

    pub fn detail(mut self, text: impl Into<SharedString>) -> Item {
        self.detail = text.into();
        self
    }

    pub fn place(mut self, place: Option<Elsewhere>) -> Item {
        self.place = place;
        self
    }

    pub fn section(mut self, text: impl Into<SharedString>) -> Item {
        self.section = text.into();
        self
    }

    pub fn rank(mut self, rank: i32) -> Item {
        self.rank = rank;
        self
    }

    pub fn kind(mut self, kind: Kind, key: impl Into<SharedString>) -> Item {
        self.kind = Some(kind);
        self.key = key.into();
        self
    }

    pub fn id(mut self, id: impl Into<SharedString>) -> Item {
        self.id = id.into();
        self
    }

    pub fn keywords(mut self, words: impl IntoIterator<Item = impl Into<SharedString>>) -> Item {
        self.keywords.extend(words.into_iter().map(Into::into));
        self
    }

    fn keyword(&self, index: usize) -> Option<&SharedString> {
        self.keywords.get(index)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Tab,
    File,
    Project,
    Workspace,
    Agent,
    Shell,
    Conversation,
    Command,
    Setting,
}

impl Kind {
    const ALL: [Kind; 9] = [
        Kind::Tab,
        Kind::File,
        Kind::Project,
        Kind::Workspace,
        Kind::Agent,
        Kind::Shell,
        Kind::Conversation,
        Kind::Command,
        Kind::Setting,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Tab => "tab",
            Kind::File => "file",
            Kind::Project => "project",
            Kind::Workspace => "workspace",
            Kind::Agent => "agent",
            Kind::Shell => "shell",
            Kind::Conversation => "conversation",
            Kind::Command => "command",
            Kind::Setting => "setting",
        }
    }

    fn section(self) -> &'static str {
        match self {
            Kind::Tab => "tabs",
            Kind::File => "recent files",
            Kind::Project => "projects",
            Kind::Workspace => "workspaces",
            Kind::Agent => "new agent",
            Kind::Shell => "new shell",
            Kind::Conversation => "conversations",
            Kind::Command => "commands",
            Kind::Setting => "settings",
        }
    }

    fn order(self) -> usize {
        Kind::ALL.iter().position(|kind| *kind == self).unwrap_or(0)
    }
}

const SHOWN: usize = 300;
const RECENT: usize = 8;

pub enum PaletteEvent {
    Confirm(Item, bool),
    Preview(Item),
    Dismiss,
    Text(String),
}

#[derive(Debug, PartialEq)]
pub enum Row {
    Header(SharedString),
    Item { index: usize, found: Found },
    Typed,
}

fn item_row(index: usize) -> Row {
    Row::Item { index, found: Found::default() }
}

fn query_of(text: &str, everything: bool) -> (&str, bool) {
    match text.trim_start().strip_prefix('>') {
        Some(rest) if everything => (rest.trim(), true),
        _ => (text.trim(), false),
    }
}

fn shown(item: &Item, scoped: bool) -> bool {
    !scoped || item.kind == Some(Kind::Command)
}

pub fn rank(items: &[Item], query: &str, scoped: bool, picks: &Picks, now: u64) -> Vec<Row> {
    let query = fuzzy::Query::new(query);
    let mut ranked: Vec<(u8, i32, usize, Found)> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| shown(item, scoped))
        .filter_map(|(index, item)| {
            let kind = item.kind.map_or("", Kind::label);
            let keywords = item.keywords.iter().map(|word| word.as_ref());
            let found = fuzzy::find(&query, &item.title, item.path, &item.id, kind, keywords)?;
            let remembered = !item.key.is_empty();
            let learned = remembered && picks.learned(&item.key, query.lower());
            let tier = if learned { fuzzy::EXACT + 1 } else { found.tier };
            let boost = if remembered { picks.boost(&item.key, now) } else { 0 };
            Some((tier, found.score + item.rank + boost, index, found))
        })
        .collect();
    let order = |a: &(u8, i32, usize, Found), b: &(u8, i32, usize, Found)| {
        b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2))
    };
    if ranked.len() > SHOWN {
        ranked.select_nth_unstable_by(SHOWN, order);
        ranked.truncate(SHOWN);
    }
    ranked.sort_by(order);
    ranked.into_iter().map(|(_, _, index, found)| Row::Item { index, found }).collect()
}

pub fn browse(items: &[Item], scoped: bool, picks: &Picks, now: u64) -> Vec<Row> {
    let keyed: std::collections::HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| shown(item, scoped) && picks.contains(&item.key))
        .map(|(index, item)| (item.key.as_ref(), index))
        .collect();
    let recent: Vec<usize> =
        picks.recent(now).into_iter().filter_map(|key| keyed.get(key).copied()).take(RECENT).collect();
    let mut rows = Vec::new();
    if !recent.is_empty() {
        rows.push(Row::Header("recent".into()));
        rows.extend(recent.iter().map(|index| item_row(*index)));
    }
    let mut rest: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(index, item)| shown(item, scoped) && !item.hidden_when_empty && !recent.contains(index))
        .map(|(index, _)| index)
        .collect();
    rest.sort_by_key(|index| items[*index].kind.map_or(Kind::ALL.len(), Kind::order));
    let mut section = None;
    for index in rest {
        let kind = items[index].kind;
        if kind != section {
            section = kind;
            if let Some(kind) = kind {
                rows.push(Row::Header(kind.section().into()));
            }
        }
        rows.push(item_row(index));
    }
    rows
}

fn choice_rows(items: &[Item], typed: bool) -> Vec<Row> {
    let mut rows = sections(items);
    if typed {
        rows.push(Row::Typed);
    }
    rows
}

fn first_selected(rows: &[Row]) -> usize {
    rows.iter()
        .position(|row| matches!(row, Row::Typed))
        .or_else(|| rows.iter().position(|row| matches!(row, Row::Item { .. })))
        .unwrap_or(0)
}

fn shown_typed(text: &str) -> String {
    text.trim().replace('\n', " ")
}

fn sections(items: &[Item]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut section = SharedString::default();
    for (index, item) in items.iter().enumerate() {
        if item.hidden_when_empty {
            continue;
        }
        if item.section != section && !item.section.is_empty() {
            rows.push(Row::Header(item.section.clone()));
        }
        section = item.section.clone();
        rows.push(item_row(index));
    }
    rows
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Choices {
    None,
    Immediate,
    Confirm,
    ConfirmWithText,
}

impl Choices {
    fn confirms(self) -> bool {
        matches!(self, Self::Confirm | Self::ConfirmWithText)
    }

    fn reads_text(self, row: Option<&Row>) -> bool {
        matches!(self, Self::None | Self::ConfirmWithText) || matches!(row, Some(Row::Typed))
    }

    fn click(self, selected: &mut usize, row: usize) -> bool {
        *selected = row;
        !self.confirms()
    }
}

pub type Live = Rc<dyn Fn(&App) -> (Vec<Item>, SharedString)>;
pub type Typed = Rc<dyn Fn(&str) -> Item>;

pub struct Palette {
    pub input: Entity<TextInput>,
    pub title: SharedString,
    pub items: Vec<Item>,
    rows: Vec<Row>,
    selected: usize,
    pub prompt: bool,
    multiline_prompt: bool,
    pub choices: Choices,
    pub confirm_label: SharedString,
    pub digits: bool,
    pub anchor: Option<gpui::Point<gpui::Pixels>>,
    pub below: bool,
    width: Option<f32>,
    everything: bool,
    scoped: bool,
    scroll: UniformListScrollHandle,
    live: Option<Live>,
    typed: Option<Typed>,
    typed_shown: bool,
    note: SharedString,
    enter: (&'static str, &'static str),
    _subscription: Subscription,
    _watch: Option<Subscription>,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Palette {
    pub fn new(title: &str, placeholder: &str, items: Vec<Item>, initial: usize, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        Self::with_input(title, input, items, initial, false, cx)
    }

    pub fn set_prompt(&mut self, cx: &mut Context<Self>) {
        self.prompt = true;
        self.input.update(cx, |input, cx| {
            input.multiline = true;
            cx.notify();
        });
    }

    pub fn answer(title: &str, items: Vec<Item>, initial: usize, cx: &mut Context<Self>) -> Self {
        let mut palette = Self::new(title, "type your own answer", items, initial, cx);
        palette.set_prompt(cx);
        palette.choices = Choices::Confirm;
        palette.scroll.scroll_to_item(palette.selected, gpui::ScrollStrategy::Center);
        palette
    }

    pub(crate) fn confirm_with_text(&mut self, cx: &mut Context<Self>) {
        self.set_prompt(cx);
        self.choices = Choices::ConfirmWithText;
        self.filter(cx);
    }

    pub fn note_editor(title: &str, text: &str, save: Item, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("", cx).multiline().with_text(text));
        Self::with_input(title, input, vec![save], 0, true, cx)
    }

    fn with_input(
        title: &str,
        input: Entity<TextInput>,
        items: Vec<Item>,
        initial: usize,
        multiline_prompt: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&input, |palette: &mut Palette, _, event, cx| match event {
            InputEvent::Changed | InputEvent::Up | InputEvent::Down if palette.multiline_prompt => {}
            InputEvent::Changed => {
                let text = palette.input.read(cx).text.clone();
                if palette.digits
                    && let Ok(digit) = text.parse::<usize>()
                    && let Some(item) = palette.items.iter().find(|item| item.digit == Some(digit))
                {
                    cx.emit(PaletteEvent::Confirm(item.clone(), false));
                    return;
                }
                if palette.prompt {
                    cx.emit(PaletteEvent::Text(text));
                }
                if palette.choices != Choices::ConfirmWithText {
                    palette.filter(cx);
                }
            }
            InputEvent::Submit if palette.multiline_prompt => palette.input.update(cx, |input, cx| {
                input.insert("\n", cx);
            }),
            InputEvent::Submit => palette.confirm(false, cx),
            InputEvent::Cancel => cx.emit(PaletteEvent::Dismiss),
            InputEvent::Up => palette.move_by(-1, cx),
            InputEvent::Down => palette.move_by(1, cx),
            InputEvent::NextField => {}
        });
        let mut palette = Palette {
            input,
            title: title.to_string().into(),
            items,
            rows: Vec::new(),
            selected: 0,
            prompt: multiline_prompt,
            multiline_prompt,
            choices: Choices::None,
            confirm_label: "Confirm".into(),
            digits: false,
            anchor: None,
            below: false,
            width: None,
            everything: false,
            scoped: false,
            scroll: UniformListScrollHandle::new(),
            live: None,
            typed: None,
            typed_shown: false,
            note: SharedString::default(),
            enter: (icons::OPEN, "open"),
            _subscription: subscription,
            _watch: None,
        };
        if multiline_prompt {
            return palette;
        }
        palette.filter(cx);
        if let Some(row) =
            palette.rows.iter().position(|row| matches!(row, Row::Item { index, .. } if *index == initial))
        {
            palette.selected = row;
        }
        palette
    }

    pub fn picker(title: &str, live: Live, typed: Option<Typed>, cx: &mut Context<Self>) -> Self {
        let (items, note) = live(cx);
        let initial = items.iter().position(|item| item.glyph == icons::CHECK).unwrap_or(0);
        let placeholder = if typed.is_some() { "filter or type a name" } else { "type to filter" };
        let mut palette = Self::new(title, placeholder, items, initial, cx);
        palette.scroll.scroll_to_item(palette.selected, gpui::ScrollStrategy::Center);
        palette._watch = Some(cx.observe_global::<crate::models::Models>(Self::refresh));
        Palette { live: Some(live), typed, note, ..palette }
    }

    pub fn confirmed(&mut self, cx: &mut Context<Self>) {
        if self.typed_shown && self.current().is_some_and(|item| item.title == self.input.read(cx).text.trim()) {
            self.input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some((items, note)) = self.live.as_ref().map(|live| live(cx)) else { return };
        let current = self.current().map(|item| item.title.clone());
        let was = self.selected;
        (self.items, self.note, self.typed_shown) = (items, note, false);
        self.rows = self.found(cx);
        self.selected = current
            .and_then(|title| {
                let same = |row: &Row| matches!(row, Row::Item { index, .. } if self.items[*index].title == title);
                self.rows.iter().position(same)
            })
            .unwrap_or_else(|| first_selected(&self.rows));
        if self.selected != was {
            self.scroll.scroll_to_item(self.selected, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    pub fn everything(mut self, commands: bool, cx: &mut Context<Self>) -> Self {
        self.everything = true;
        if commands {
            self.input.update(cx, |input, cx| input.insert(">", cx));
        }
        self.filter(cx);
        self
    }

    pub fn on_enter(mut self, glyph: &'static str, word: &'static str) -> Self {
        self.enter = (glyph, word);
        self
    }

    pub fn anchored(mut self, position: gpui::Point<gpui::Pixels>) -> Self {
        self.anchor = Some(position);
        self
    }

    pub fn anchored_below(mut self, position: gpui::Point<gpui::Pixels>) -> Self {
        self.anchor = Some(position);
        self.below = true;
        self
    }

    pub fn dropdown(self, position: gpui::Point<gpui::Pixels>, width: f32) -> Self {
        Self { width: Some(width), ..self.anchored_below(position) }
    }

    pub fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        let current = self.current().map(|item| (item.key.clone(), item.title.clone()));
        self.items = items;
        self.filter(cx);
        if let Some((key, title)) = current
            && let Some(row) = self.rows.iter().position(|row| match row {
                Row::Item { index, .. } => {
                    let item = &self.items[*index];
                    if key.is_empty() { item.title == title } else { item.key == key }
                }
                Row::Header(_) | Row::Typed => false,
            })
        {
            self.selected = row;
            self.scroll.scroll_to_item(self.selected, gpui::ScrollStrategy::Center);
        }
    }

    fn current(&self) -> Option<&Item> {
        match self.rows.get(self.selected)? {
            Row::Item { index, .. } => self.items.get(*index),
            Row::Header(_) | Row::Typed => None,
        }
    }

    fn found(&mut self, cx: &App) -> Vec<Row> {
        let text = self.input.read(cx).text.clone();
        let (query, scoped) = query_of(&text, self.everything);
        self.scoped = scoped;
        if std::mem::take(&mut self.typed_shown) {
            self.items.pop();
        }
        let store = crate::store::store(cx);
        let picks = &store.read(cx).picks;
        let mut rows = if self.prompt && self.choices != Choices::None {
            choice_rows(&self.items, self.choices != Choices::ConfirmWithText && !query.is_empty())
        } else if self.prompt && !query.is_empty() {
            Vec::new()
        } else if !query.is_empty() {
            rank(&self.items, query, scoped, picks, picks::now())
        } else if self.everything {
            browse(&self.items, scoped, picks, picks::now())
        } else {
            sections(&self.items)
        };
        if let Some(typed) = self.typed.as_ref().filter(|_| !query.is_empty())
            && !self.items.iter().any(|item| item.title == query)
        {
            rows.push(item_row(self.items.len()));
            self.items.push(typed(query));
            self.typed_shown = true;
        }
        rows
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        self.rows = self.found(cx);
        self.selected = first_selected(&self.rows);
        self.scroll.scroll_to_item(self.selected, gpui::ScrollStrategy::Top);
        self.preview(cx);
        cx.notify();
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = self.current().filter(|item| item.preview.is_some()).cloned() {
            cx.emit(PaletteEvent::Preview(item));
        }
    }

    fn move_by(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let mut next = self.selected as i32;
        loop {
            next += delta;
            if next < 0 || next >= self.rows.len() as i32 {
                return;
            }
            if !matches!(self.rows[next as usize], Row::Header(_)) {
                break;
            }
        }
        self.selected = next as usize;
        self.scroll.scroll_to_item(self.selected, gpui::ScrollStrategy::Center);
        self.preview(cx);
        cx.notify();
    }

    fn click(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.choices.click(&mut self.selected, row) {
            self.confirm(false, cx);
        } else {
            cx.notify();
        }
    }

    pub fn confirm(&mut self, alternate: bool, cx: &mut Context<Self>) {
        if self.prompt {
            let typed = self.choices.reads_text(self.rows.get(self.selected));
            let text = if typed { self.input.read(cx).text.clone() } else { String::new() };
            cx.emit(PaletteEvent::Text(text));
            if let Some(item) = self.current().or(self.items.first()).cloned() {
                cx.emit(PaletteEvent::Confirm(item, alternate));
            }
            return;
        }
        if let Some(item) = self.current().cloned() {
            if !item.key.is_empty() {
                let text = self.input.read(cx).text.clone();
                let query = query_of(&text, self.everything).0.to_string();
                crate::store::store(cx).update(cx, |store, cx| {
                    store.picks.record(&item.key, &query, picks::now());
                    store.schedule_save(cx);
                });
            }
            cx.emit(PaletteEvent::Confirm(item, alternate));
        }
    }

    fn key_down(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let step = match event.keystroke.key.as_str() {
            "enter" if event.keystroke.modifiers.secondary(cx) => {
                cx.stop_propagation();
                if !self.choices.confirms() {
                    self.confirm(true, cx);
                }
                return;
            }
            "pageup" => -1,
            "pagedown" => 1,
            _ => return,
        };
        cx.stop_propagation();
        for _ in 0..10 {
            self.move_by(step, cx);
        }
    }
}

fn highlighted(text: &SharedString, positions: &[usize], accent: Hsla, active: bool) -> gpui::Div {
    if positions.is_empty() {
        return div().child(text.clone());
    }
    let mut row = div().flex();
    let mut current = String::new();
    let mut current_marked = false;
    let flush = |row: gpui::Div, text: &mut String, marked: bool| -> gpui::Div {
        if text.is_empty() {
            return row;
        }
        let part = std::mem::take(text);
        if !marked {
            return row.child(part);
        }
        let mark = div().text_color(accent).font_weight(FontWeight::BOLD);
        row.child(if active { mark.underline() } else { mark }.child(part))
    };
    for (index, character) in text.chars().enumerate() {
        let marked = positions.binary_search(&index).is_ok();
        if marked != current_marked {
            row = flush(row, &mut current, current_marked);
            current_marked = marked;
        }
        current.push(character);
    }
    flush(row, &mut current, current_marked)
}

fn hint(glyph: &str, word: &str, key: &str) -> String {
    if key.is_empty() { format!("{glyph} {word}") } else { format!("{glyph} {word} {key}") }
}

impl Palette {
    fn hints(&self, choices: bool, count: usize) -> String {
        let (enter, esc) = (icons::KEY_ENTER, icons::KEY_ESC);
        let close = hint(icons::CLOSE, "close", esc);
        if choices && count > 0 {
            return [
                hint(icons::KEY_UP_DOWN, "move", ""),
                hint(icons::CHECK, "choose", enter),
                hint(icons::CLOSE, "cancel", esc),
            ]
            .join("  ");
        }
        if self.prompt {
            return [hint(icons::CHECK, "ok", enter), hint(icons::CLOSE, "cancel", esc)].join("  ");
        }
        let mut hints = vec![hint(icons::KEY_UP_DOWN, "move", "")];
        if !self.everything {
            hints.extend([hint(self.enter.0, self.enter.1, enter), close]);
            return hints.join("  ");
        }
        let kind = self.current().and_then(|item| item.kind);
        let switches = kind == Some(Kind::Setting) && self.current().is_some_and(|item| item.alternate.is_some());
        hints.push(match kind {
            Some(Kind::Command) => hint(icons::RUN, "run", enter),
            _ if switches => hint(icons::RUN, "switch", enter),
            _ => hint(icons::OPEN, "open", enter),
        });
        if self.current().is_some_and(|item| item.alternate.is_some()) {
            let primary = if cfg!(target_os = "macos") { icons::KEY_CMD } else { "ctrl " };
            let (glyph, word) = if switches { (icons::SETTINGS, "settings") } else { (icons::REVEAL, "default app") };
            hints.push(hint(glyph, word, &format!("{primary}{enter}")));
        }
        hints.push(if self.scoped {
            hint(icons::SEARCH, "everything", icons::KEY_BACKSPACE)
        } else {
            hint(icons::COMMAND, "commands", ">")
        });
        hints.push(close);
        hints.join("  ")
    }
}

impl Palette {
    fn confirm_text(&self) -> String {
        format!("{} Enter", self.confirm_label)
    }

    fn footer(label: String, theme: &crate::theme::Theme, cx: &Context<Self>) -> gpui::Div {
        div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .p(px(10.0))
            .child(
                div()
                    .id("palette-cancel")
                    .cursor_pointer()
                    .px(px(6.0))
                    .text_color(theme.muted)
                    .hover(|style| style.bg(theme.hover))
                    .child("Cancel Esc")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismiss))),
            )
            .child(
                div()
                    .id("palette-confirm")
                    .cursor_pointer()
                    .px(px(6.0))
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
                    .child(label)
                    .on_click(cx.listener(|palette, _, _, cx| palette.confirm(false, cx))),
            )
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        if self.multiline_prompt {
            let save_key = if cfg!(target_os = "macos") { "⌘Enter" } else { "Ctrl+Enter" };
            return div()
                .w(px(640.0).min(window.viewport_size().width - px(16.0)))
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.accent)
                .on_key_down(cx.listener(Self::key_down))
                .child(div().px(px(10.0)).py(px(6.0)).text_color(theme.text).child(self.title.clone()))
                .child(
                    div()
                        .mx(px(10.0))
                        .px(px(6.0))
                        .py(px(4.0))
                        .min_h(px(100.0))
                        .bg(theme.background)
                        .border_1()
                        .border_color(theme.border)
                        .child(self.input.clone()),
                )
                .child(Self::footer(format!("{} {save_key}", self.items[0].title), &theme, cx));
        }
        let size = crate::settings::here(cx).ui_font_size();
        let line = px(crate::settings::here(cx).ui_line(1.9));
        let kind_width = px((size * 0.62 * 12.0).round());
        let count = self.rows.len();
        let selected = self.selected;
        let list = uniform_list(
            "palette-list",
            count,
            cx.processor(move |palette: &mut Palette, range: std::ops::Range<usize>, _, cx| {
                let _layer = ui::within(ui::Layer::Popup);
                let theme = ui::theme(cx);
                range
                    .map(|row_index| match &palette.rows[row_index] {
                        Row::Header(title) => div()
                            .id(("palette-row", row_index))
                            .h(line)
                            .w_full()
                            .px(px(10.0))
                            .flex()
                            .items_end()
                            .text_color(theme.faint)
                            .child(ui::title(title))
                            .into_any_element(),
                        Row::Typed => {
                            let active = row_index == selected;
                            let text = palette.input.read(cx).text.clone();
                            div()
                                .id(("palette-row", row_index))
                                .h(line)
                                .w_full()
                                .px(px(10.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .when(active, |row| row.bg(theme.accent))
                                .text_color(if active { theme.on_accent } else { theme.text })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .when(palette.choices.confirms(), |row| {
                                    row.cursor_pointer().when(!active, |row| row.hover(|style| style.bg(theme.hover)))
                                })
                                .on_click(cx.listener(move |palette, _, _, cx| palette.click(row_index, cx)))
                                .child(div().w(px(16.0)).flex_none().child(icons::EDIT))
                                .child(div().flex_1().min_w_0().truncate().child(format!(
                                    "{} {}",
                                    palette.items.len() + 1,
                                    shown_typed(&text)
                                )))
                                .into_any_element()
                        }
                        Row::Item { index, found } => {
                            let item = &palette.items[*index];
                            let active = row_index == selected;
                            let (text, faint) =
                                if active { (theme.on_accent, theme.on_accent) } else { (theme.text, theme.muted) };
                            let off = item.off.is_some() && !active;
                            let (text, faint) = if off { (theme.faint, theme.faint) } else { (text, faint) };
                            let mark = match (active, off) {
                                (true, _) => theme.on_accent,
                                (_, true) => theme.muted,
                                _ => theme.accent,
                            };
                            let subtitle = match &item.off {
                                Some(reason) => div().child(reason.clone()),
                                None if item.id.is_empty() => div().child(item.subtitle.clone()),
                                None => highlighted(&item.id, &found.id, mark, active),
                            };
                            let keyword = found.keyword.and_then(|index| item.keyword(index)).cloned();
                            div()
                                .id(("palette-row", row_index))
                                .h(line)
                                .w_full()
                                .px(px(10.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .when(active, |row| row.bg(theme.accent))
                                .text_color(text)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .when(palette.choices.confirms(), |row| {
                                    row.cursor_pointer().when(!active, |row| row.hover(|style| style.bg(theme.hover)))
                                })
                                .on_click(cx.listener(move |palette, _, _, cx| palette.click(row_index, cx)))
                                .child(
                                    div()
                                        .w(px(16.0))
                                        .flex_none()
                                        .text_color(if active {
                                            theme.on_accent
                                        } else {
                                            item.color.unwrap_or(theme.muted)
                                        })
                                        .child(item.glyph),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(10.0))
                                        .overflow_hidden()
                                        .child(match palette.prompt && palette.choices != Choices::None {
                                            true => div().min_w_0().truncate().child(format!(
                                                "{} {}",
                                                index + 1,
                                                item.title
                                            )),
                                            false => highlighted(&item.title, &found.title, mark, active).flex_none(),
                                        })
                                        .child(subtitle.min_w_0().truncate().text_color(faint))
                                        .when_some(keyword, |row, keyword| {
                                            row.child(
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .gap(px(4.0))
                                                    .text_color(faint)
                                                    .child(icons::TAG)
                                                    .child(highlighted(
                                                        &keyword,
                                                        &(0..keyword.chars().count()).collect::<Vec<_>>(),
                                                        mark,
                                                        active,
                                                    )),
                                            )
                                        }),
                                )
                                .children(
                                    item.place.as_ref().map(|place| {
                                        place.label(active.then_some(theme.on_accent), &theme).flex_none()
                                    }),
                                )
                                .child(div().flex_none().text_color(faint).child(item.detail.clone()))
                                .when_some(item.star, |row, first| {
                                    let (glyph, tip) = match first {
                                        true => (icons::STAR, "The default"),
                                        false => (icons::STAR_OUTLINE, "Make it the default"),
                                    };
                                    let item = item.clone();
                                    row.child(
                                        div()
                                            .id("palette-star")
                                            .flex_none()
                                            .px(px(4.0))
                                            .text_color(match (active, first) {
                                                (true, _) => theme.on_accent,
                                                (false, true) => theme.accent,
                                                (false, false) => theme.muted,
                                            })
                                            .child(glyph)
                                            .tooltip(ui::tooltip(tip))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.stop_propagation();
                                                cx.emit(PaletteEvent::Confirm(item.clone(), true));
                                            })),
                                    )
                                })
                                .when(palette.everything, |row| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .w(kind_width)
                                            .text_color(if active { theme.on_accent } else { theme.faint })
                                            .child(item.kind.map_or("", Kind::label)),
                                    )
                                })
                                .into_any_element()
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .h(line * (count.clamp(1, 14) as f32));
        let choices = self.prompt && self.choices != Choices::None;
        let title = if self.scoped { "commands" } else { self.title.as_ref() };
        let width = match (self.width, self.anchor.is_some(), self.everything) {
            (Some(width), ..) => width,
            (_, true, _) => 520.0,
            (_, false, true) => 760.0,
            (_, false, false) => 640.0,
        };
        let mut body = div()
            .w(px(width))
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.accent)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .map(|title| match (self.prompt, self.choices.confirms()) {
                                (true, true) => title.min_w_0().flex_1(),
                                (true, false) => title.flex_none(),
                                (false, _) => title.flex_none().max_w(relative(0.7)).truncate(),
                            })
                            .px(px(4.0))
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            .child(ui::title(title)),
                    )
                    .when(!self.prompt, |this| this.child(self.input.clone())),
            );
        if self.prompt {
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .min_h(line)
                    .px(px(10.0))
                    .py(px(5.0))
                    .when(count > 0, |row| row.border_b_1().border_color(theme.border))
                    .child(div().w(px(16.0)).flex_none().text_color(theme.muted).child(icons::EDIT))
                    .child(div().flex_1().min_w_0().child(self.input.clone())),
            );
        }
        if let Some(Row::Item { index, .. }) = self.rows.get(selected)
            && let pictures = &self.items[*index].pictures
            && !pictures.is_empty()
        {
            let shown = pictures.iter().map(|(file, owner)| crate::kept::view::picture(file, *owner, PICTURE, cx));
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .children(shown),
            );
        }
        if count > 0 {
            body = body.child(list);
        }
        if self.choices.confirms() {
            return body.child(Self::footer(self.confirm_text(), &theme, cx));
        }
        if self.width.is_some() {
            let note = div().px(px(10.0)).py(px(3.0)).border_t_1().border_color(theme.border).text_color(theme.muted);
            return body
                .when(!self.note.is_empty(), |body| body.child(note.child(crate::spinner::text(self.note.clone()))));
        }
        let hints = self.hints(choices, count);
        body.child(
            div().px(px(10.0)).py(px(3.0)).border_t_1().border_color(theme.border).text_color(theme.faint).child(hints),
        )
    }
}

use gpui::prelude::FluentBuilder;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{self, COMMANDS};

    const NOW: u64 = 1000000000;

    fn items() -> Vec<Item> {
        let mut items: Vec<Item> = COMMANDS
            .iter()
            .map(|command| {
                Item::new(command.title, |_, _, _| {})
                    .id(command.name)
                    .kind(Kind::Command, format!("command:{}", command.name))
                    .keywords(commands::keywords(command))
            })
            .collect();
        for path in [
            "src/main.rs",
            "src/domain/model.rs",
            "src/terminal/mod.rs",
            "docs/close.md",
            "src/chat.rs",
            "terminal.tsx",
        ] {
            let mut item = Item::new(path, |_, _, _| {}).kind(Kind::File, format!("file:{path}")).rank(-50);
            item.path = true;
            item.hidden_when_empty = true;
            items.push(item);
        }
        items.push(Item::new("claude", |_, _, _| {}).kind(Kind::Tab, "tab:1").keywords(["nucli"]).rank(12));
        items.push(Item::new("nucli", |_, _, _| {}).kind(Kind::Project, "project:/nucli").rank(10));
        items
    }

    fn titles(items: &[Item], rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Header(title) => format!("# {title}"),
                Row::Item { index, .. } => items[*index].title.to_string(),
                Row::Typed => "typed".into(),
            })
            .collect()
    }

    fn top(query: &str, picks: &Picks) -> Vec<String> {
        let items = items();
        titles(&items, &rank(&items, query, false, picks, NOW))
    }

    #[test]
    fn finds_by_title_keyword_and_id() {
        let none = Picks::default();
        let terminal = top("terminal", &none);
        assert!(terminal[..4].contains(&"Chat or Terminal".to_string()));
        assert!(terminal.iter().position(|title| title == "terminal.tsx").unwrap() > 3);
        assert_eq!(top("terminal.tsx", &none)[0], "terminal.tsx");
        assert_eq!(top("kill", &none)[0], "Close");
        assert_eq!(top("toggle_chat", &none)[0], "Chat or Terminal");
        assert_eq!(top("toggle chat", &none)[0], "Chat or Terminal");
        assert_eq!(top("chat terminal", &none)[0], "Chat or Terminal");
        assert_eq!(top("close", &none)[0], "Close");
        assert_eq!(top("preferences", &none)[0], "Settings…");
        assert_eq!(top("nucli", &none)[..2], ["nucli", "claude"]);
    }

    #[test]
    fn ranks_kinds_together() {
        let none = Picks::default();
        let main = top("main", &none);
        let position = |title: &str| main.iter().position(|found| found == title).unwrap();
        assert!(position("src/main.rs") < position("src/domain/model.rs"));
        let close = top("close", &none);
        assert!(close.iter().position(|title| title == "docs/close.md").unwrap() < 8);
        assert!(top("file main", &none)[0] == "src/main.rs");
        let items = items();
        let scoped = titles(&items, &rank(&items, "main", true, &none, NOW));
        assert!(scoped.iter().all(|title| !title.ends_with(".rs")));
    }

    #[test]
    fn history_reorders_within_a_tier() {
        let mut picks = Picks::default();
        for _ in 0..3 {
            picks.record("command:close_project", "", NOW - 60);
        }
        assert_eq!(top("close", &picks)[0], "Close");
        assert_eq!(top("clo", &picks)[0], "Close Project");
        picks.record("command:toggle_chat", "ch", NOW);
        assert_eq!(top("ch", &picks)[0], "Chat or Terminal");
        assert_eq!(top("CH ", &picks)[0], "Chat or Terminal");
    }

    #[test]
    fn browses_recent_then_kinds() {
        let items = items();
        let mut picks = Picks::default();
        picks.record("command:split_right", "", NOW - 3 * 86400);
        picks.record("file:src/chat.rs", "", NOW - 60);
        picks.record("command:gone", "", NOW);
        let rows = titles(&items, &browse(&items, false, &picks, NOW));
        assert_eq!(rows[..4], ["# recent", "src/chat.rs", "Split Right", "# tabs"]);
        assert!(rows.contains(&"# projects".to_string()) && rows.contains(&"# commands".to_string()));
        assert!(!rows.contains(&"src/main.rs".to_string()));
        assert_eq!(rows.iter().filter(|row| *row == "Split Right").count(), 1);
        let scoped = titles(&items, &browse(&items, true, &picks, NOW));
        assert_eq!(scoped[..3], ["# recent", "Split Right", "# commands"]);
        assert_eq!(query_of(" > split", true), ("split", true));
        assert_eq!(query_of("> split", false), ("> split", false));
    }

    fn options() -> Vec<Item> {
        ["Yes", "No", "Later"].map(|title| Item::new(title, |_, _, _| {})).into()
    }

    #[test]
    fn answer_clicks_select_without_submitting_even_on_the_selected_or_typed_row() {
        let mut selected = 0;
        for row in [1, 1, 2, 3] {
            assert!(!Choices::Confirm.click(&mut selected, row));
            assert_eq!(selected, row);
        }
        assert!(Choices::Immediate.click(&mut selected, 1));
        assert!(Choices::None.click(&mut selected, 0));
    }

    #[test]
    fn keeps_every_option_while_typing() {
        let rows = choice_rows(&options(), true);
        assert_eq!(titles(&options(), &rows), ["Yes", "No", "Later", "typed"]);
        assert_eq!(first_selected(&rows), 3);
    }

    #[test]
    fn selects_the_first_option_without_typed_text() {
        let rows = choice_rows(&options(), false);
        assert_eq!(titles(&options(), &rows), ["Yes", "No", "Later"]);
        assert_eq!(first_selected(&rows), 0);
    }

    #[test]
    fn shows_typed_text_on_one_line() {
        assert_eq!(shown_typed("  first\nsecond \n"), "first second");
    }
    #[gpui::test]
    fn the_start_of_an_agent_says_so_and_waits_for_its_button(cx: &mut gpui::TestAppContext) {
        cx.update(crate::store::init);
        let agents = || vec![Item::new("Claude", |_, _, _| {}), Item::new("Codex", |_, _, _| {})];
        let start = cx.new(|cx| crate::nucleus_actions::start_palette("Water the trees", "which agent?", agents(), cx));
        let started = Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = started.clone();
        let _events = cx.update(|cx| {
            cx.subscribe(&start, move |_, event, _| {
                if let PaletteEvent::Confirm(item, _) = event {
                    heard.borrow_mut().push(item.title.clone());
                }
            })
        });
        start.read_with(cx, |start, _| {
            assert_eq!(
                (start.title.as_ref(), start.confirm_text()),
                ("start an agent for Water the trees", "Start agent Enter".into())
            );
        });
        start.update(cx, |start, cx| start.click(1, cx));
        cx.run_until_parked();
        assert!(started.borrow().is_empty());
        start.update(cx, |start, cx| start.confirm(false, cx));
        cx.run_until_parked();
        assert_eq!(*started.borrow(), ["Codex"]);
        let other = cx.new(|cx| Palette::answer("Which bed first?", agents(), 0, cx));
        other.read_with(cx, |other, _| {
            assert_eq!((other.title.as_ref(), other.confirm_text()), ("Which bed first?", "Confirm Enter".into()));
        });
    }

    #[test]
    fn confirmation_keeps_text_with_the_selected_action() {
        let row = Row::Item { index: 0, found: Default::default() };
        assert!(Choices::ConfirmWithText.reads_text(Some(&row)));
        assert!(!Choices::Confirm.reads_text(Some(&row)));
        assert!(Choices::Confirm.reads_text(Some(&Row::Typed)));
        let mut selected = 0;
        assert!(!Choices::ConfirmWithText.click(&mut selected, 1));
        assert_eq!(selected, 1);
    }
}
