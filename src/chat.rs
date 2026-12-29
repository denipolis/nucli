use alacritty_terminal::term::TermMode;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, StyledText, Window, div, img, list, px, relative,
};

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nucli_core::prompt::squash;
use nucli_core::quoted::unquote;
use nucli_core::react::{self, Reaction};
use nucli_core::thumbs;
use nucli_core::working::{Working, tool_phrase};

use crate::chat_text::{Paint, Selection, ansi, marks, run};
use crate::hover_card::{self, Act, Build, HoverCard, Preview, Spot};
use crate::markup::export::Made;
use crate::messages::{Call, Command, Message, NOTE, Role, assignment, bare, command, is_note, plain, unnoted};
use crate::nucleus_menu::NucleusMenu;
use crate::session::{Activity, Session};
use crate::settings::{ChatSend, ChatSettings};
use crate::store::PROGRESS_DELAY;
use crate::terminal::links::{self, Target, has_target, located, split_position, tokens};
use crate::text_input::{InputEvent, TextInput};
use crate::{icons, spinner, ui};

pub(crate) mod act_view;
mod bar;
mod bar_view;
pub(crate) mod codex;
mod enter;
pub(crate) mod media;
mod prompt;
pub(crate) mod react_view;
mod viz;
mod waiting;

use react_view::Marks;

#[derive(Clone, Copy, Default, PartialEq)]
enum Peek {
    #[default]
    Off,
    Terminal,
    Declined,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dispatch {
    Sending,
    Unconfirmed,
    Failed,
}

#[derive(Clone)]
struct CodexSubmission {
    local: bool,
    dispatch: std::rc::Rc<std::cell::Cell<Dispatch>>,
    queued: bool,
}

impl CodexSubmission {
    fn new(local: bool) -> Self {
        Self { local, dispatch: std::rc::Rc::new(std::cell::Cell::new(Dispatch::Sending)), queued: false }
    }
}

#[derive(Clone)]
pub struct Sent {
    pub text: String,
    pub at: u64,
    pub images: Vec<PathBuf>,
    pictures: Vec<crate::messages::Picture>,
    after: Option<usize>,
    now: bool,
    held: bool,
    uploading: bool,
    codex: Option<CodexSubmission>,
    origin: Option<Box<(Sent, Vec<PathBuf>)>>,
}

impl Sent {
    pub fn new(text: &str) -> Sent {
        Sent {
            text: text.to_string(),
            at: crate::terminal::now_ms(),
            images: Vec::new(),
            pictures: Vec::new(),
            after: None,
            now: false,
            held: false,
            uploading: false,
            codex: None,
            origin: None,
        }
    }

    pub fn for_codex(text: &str, local: bool) -> Self {
        Self { codex: Some(CodexSubmission::new(local)), ..Self::new(text) }
    }

    pub fn typed(&self) -> String {
        let images = self.images.iter().map(|path| shell_word(path)).collect::<Vec<_>>().join(" ");
        [self.text.as_str(), images.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    fn placed(self, files: &[PathBuf], there: &[String], notes: &Notes) -> Sent {
        let origin = Some(Box::new((self.clone(), files.to_vec())));
        let (images, paths) = there.split_at(self.images.len());
        let images = images.iter().map(|path| PathBuf::from(unquote(path))).collect();
        let paths: Vec<String> = paths.iter().map(|path| shell_word(&PathBuf::from(unquote(path)))).collect();
        let told = files.iter().zip(&paths);
        let told = told.filter_map(|(file, path)| Some((PathBuf::from(unquote(path)), notes.get(file)?.clone())));
        let notes: Notes = told.collect();
        let files = noted(&listed(&paths, &notes), &notes);
        let text = [self.text, files].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        Sent { text, images, origin, ..self }
    }

    pub fn taken_by(&self, message: &Message) -> bool {
        let after = match &self.codex {
            Some(codex) if codex.local => message.at.is_none_or(|at| {
                at.duration_since(std::time::UNIX_EPOCH).is_ok_and(|at| at.as_millis() >= u128::from(self.at))
            }),
            _ => {
                self.after.is_some()
                    || message.at.is_none_or(|at| {
                        at.duration_since(std::time::UNIX_EPOCH).map_or(0, |at| at.as_millis() as u64) + 5000 >= self.at
                    })
            }
        };
        let (reactions, own) = lifted(&unnoted(&self.text));
        let (received, text) = lifted(&unnoted(&message.written()));
        let after = after && reactions.iter().all(|reaction| received.contains(reaction));
        let mut text = untag(&text);
        for path in &self.images {
            text = text.replace(&shell_word(path), " ");
        }
        let (theirs, mine) = (said(&text), said(&untag(&own)));
        match mine.is_empty() {
            true if !reactions.is_empty() && self.images.is_empty() => after,
            true => after && theirs.is_empty() && (!message.images.is_empty() || !message.text.is_empty()),
            false if self.codex.is_some() && command(&mine) != Some(Command::Shell) => after && theirs == mine,
            false => after && theirs.ends_with(&mine),
        }
    }

    fn joined(all: &[Sent]) -> Sent {
        Sent {
            text: all.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>().join("\n"),
            images: all.iter().flat_map(|sent| sent.images.clone()).collect(),
            ..all[0].clone()
        }
    }

    fn queued(&self) -> bool {
        !self.now && self.codex.as_ref().is_none_or(|codex| codex.queued)
    }

    pub fn pending_label(&self) -> Option<&'static str> {
        if self.uploading {
            return Some("sending");
        }
        if self.held {
            return Some("queued");
        }
        let codex = self.codex.as_ref()?;
        Some(match (codex.queued, codex.dispatch.get()) {
            (true, _) => "queued",
            (_, Dispatch::Sending) => "sending",
            (_, Dispatch::Unconfirmed) if self.late() => "not taken yet",
            (_, Dispatch::Unconfirmed) => "sending",
            (_, Dispatch::Failed) => "dispatch failed",
        })
    }
}

fn lifted(text: &str) -> (Vec<Reaction>, String) {
    react::take(text).unwrap_or_else(|| (Vec::new(), text.to_string()))
}

fn shell_word(path: &std::path::Path) -> String {
    let path = path.to_string_lossy().into_owned();
    if path.contains(char::is_whitespace) { crate::agents::quote(&path) } else { path }
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn said(text: &str) -> String {
    let text = words(text);
    let bangs = text.len() - text.trim_start_matches('!').len();
    format!("{}{}", &text[..bangs], text[bangs..].trim_start())
}

fn image_words(text: &str) -> Vec<(std::ops::Range<usize>, PathBuf)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(|c: char| !c.is_whitespace()).map(|skip| at + skip) {
        let rest = &text[start..];
        let bare = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (length, word) = match nucli_core::quoted::end(rest) {
            Some(end) => (end, unquote(&rest[..end])),
            None => (bare, rest[..bare].to_string()),
        };
        let path = PathBuf::from(word);
        if path.is_absolute() && crate::editor::is_image(&path) {
            found.push((start..start + length, path));
        }
        at = start + length;
    }
    found
}

fn without_images(text: &str, found: &[(std::ops::Range<usize>, PathBuf)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, _) in found {
        out.push_str(&text[at..range.start]);
        at = range.end;
        if text[at..].starts_with(' ') && (out.is_empty() || out.ends_with(char::is_whitespace)) {
            at += 1;
        }
    }
    out + &text[at..]
}

type Notes = BTreeMap<PathBuf, String>;

fn send_files(own: Entity<Session>, sent: Sent, files: Vec<PathBuf>, cx: &mut App) {
    let session = own.read(cx);
    let notes = session.chat.notes.clone();
    let workspace = crate::store::store(cx).read(cx).workspace_of(&session.id).filter(|_| session.nucleus);
    let workspace = workspace.map(|workspace| workspace.id.clone());
    let uploads: Vec<PathBuf> = sent.images.iter().chain(&files).cloned().collect();
    let there = crate::uplink::files::deliver(own.clone(), uploads, cx);
    own.update(cx, |session, cx| session.show_upload(&sent, &files, cx));
    cx.spawn(async move |cx| {
        let there: Option<Vec<String>> = there.await.into_iter().collect();
        cx.update(|cx| own.update(cx, |session, cx| session.end_upload(sent.at, cx)));
        let arrived = match there {
            Some(there) => {
                let images = sent.images.clone();
                let read =
                    async move { images.iter().filter_map(|path| crate::messages::picture_file(path)).collect() };
                let pictures = cx.background_executor().spawn(read).await;
                let placed = Sent { pictures, ..sent.clone().placed(&files, &there, &notes) };
                cx.update(|cx| hand_over(&own, workspace.as_deref(), placed, cx)).await
            }
            None => false,
        };
        if !arrived {
            cx.update(|cx| {
                let session = listener(&own, workspace.as_deref(), cx).unwrap_or(own);
                session.update(cx, |session, cx| {
                    session.chat.notes.extend(notes);
                    session.take_back(vec![sent], cx);
                    session.attach(files, cx);
                });
            });
        }
    })
    .detach();
}

fn listener(own: &Entity<Session>, nucleus_of: Option<&str>, cx: &App) -> Option<Entity<Session>> {
    let Some(workspace) = nucleus_of else { return Some(own.clone()) };
    let store = crate::store::store(cx).read(cx);
    store.session(store.workspace(workspace)?.nucleus.tab.as_ref()?).cloned()
}

fn hand_over(own: &Entity<Session>, nucleus_of: Option<&str>, sent: Sent, cx: &mut App) -> gpui::Task<bool> {
    let session = listener(own, nucleus_of, cx);
    match (session.filter(|session| nucleus_of.is_none() || session.read(cx).is_running()), nucleus_of) {
        (Some(session), _) => {
            session.update(cx, |session, cx| session.send(sent, cx));
            gpui::Task::ready(true)
        }
        (None, Some(workspace)) => crate::uplink::remote_actions::wake_nucleus(workspace, sent.typed(), cx),
        (None, None) => gpui::Task::ready(false),
    }
}

fn listed(files: &[String], notes: &Notes) -> String {
    let noted = files.iter().any(|file| notes.contains_key(&PathBuf::from(unquote(file))));
    files.join(if noted { "\n" } else { " " })
}

fn noted(text: &str, notes: &Notes) -> String {
    let own = unnoted(text);
    let known: Vec<(String, &String)> = notes.iter().map(|(path, note)| (shell_word(path), note)).collect();
    let mut lines = Vec::new();
    for line in own.split('\n') {
        lines.push(line);
        lines.extend(known.iter().filter(|(path, _)| line.contains(path)).map(|(_, note)| note.as_str()));
    }
    lines.join("\n")
}

fn told(text: &str) -> Vec<(PathBuf, String)> {
    let pairs = text.lines().zip(text.lines().skip(1)).filter(|(_, note)| is_note(note));
    let pairs = pairs.map(|(path, note)| (PathBuf::from(unquote(path.trim())), note.trim().to_string()));
    pairs.filter(|(path, _)| path.is_absolute()).collect()
}

fn shortens(token: &str) -> bool {
    token.starts_with('@') || split_position(token).1.is_some()
}

fn insert_word(composer: &mut TextInput, word: &str, cx: &mut Context<TextInput>) {
    let before = composer.text[..composer.cursor_offset()].chars().next_back();
    let gap = before.is_some_and(|before| !before.is_whitespace());
    composer.insert(&format!("{}{word} ", if gap { " " } else { "" }), cx);
}

fn untag(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, _) in crate::chat_text::image_tags(text) {
        out.push_str(&text[at..range.start]);
        out.push(' ');
        at = range.end;
    }
    out + &text[at..]
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum CacheGate {
    #[default]
    Closed,
    Asking(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum CacheChoice {
    Send,
    Fresh,
    Cancel,
}

impl CacheChoice {
    fn face(self) -> (&'static str, &'static str) {
        match self {
            CacheChoice::Send => (icons::SEND, "Send"),
            CacheChoice::Fresh => (icons::ADD, "Start fresh"),
            CacheChoice::Cancel => (icons::CLOSE, "Don't send"),
        }
    }
}

const WRITING: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Chat {
    pub(crate) remote_media_origins: std::collections::HashMap<Option<String>, Vec<media::RecordedOrigin>>,
    pub capable: bool,
    word: Option<(Option<std::time::SystemTime>, String)>,
    pub shown: bool,
    pub length: Option<u64>,
    pub messages: std::rc::Rc<Vec<Message>>,
    pub marks: Vec<u64>,
    replies: Vec<usize>,
    pub outgoing: Vec<Sent>,
    noted: Vec<(Option<crate::uplink::wire::Key>, Sent)>,
    releasing: bool,
    touched: Option<std::time::Instant>,
    pub told: Vec<String>,
    pub reached: Option<(u64, Option<u64>)>,
    pub cut: u64,
    codex_screen: Vec<String>,
    codex_queue: Vec<String>,
    codex_error: Option<String>,
    codex_question_opened: bool,
    pub asking: bool,
    pub limit_wait: Option<String>,
    pub attachments: Vec<PathBuf>,
    notes: Notes,
    assigned: Option<String>,
    pub unsent: Option<&'static str>,
    taken: Option<(Option<crate::uplink::wire::Key>, Sent)>,
    rewound: Option<Message>,
    cache_gate: CacheGate,
    cache_told: bool,
    cache_focus: Option<gpui::FocusHandle>,
    dialog: bool,
    printed: bool,
    peek: Peek,
    pub selection: Selection,
    pub hover: Option<gpui::WeakEntity<HoverCard>>,
    pub reply: Option<String>,
    placed: std::rc::Rc<react::Placed>,
    pub(crate) reactions: react::Buffer,
    board_mention: Option<String>,
    pub links: std::rc::Rc<std::collections::HashMap<String, Target>>,
    checked: HashSet<String>,
    scanned: usize,
    pub roots: Vec<PathBuf>,
    pub changed: Option<std::rc::Rc<HashSet<String>>>,
    unseen: usize,
    stepped: Option<usize>,
    drawn: Option<gpui::ListOffset>,
    laid_out: Option<(ChatSettings, f32)>,
    hooked: bool,
    files_open: bool,
    pub tasks: crate::chat_tasks::Tasks,
    pub completion: Option<crate::chat_complete::Completion>,
    pub found: Vec<crate::chat_text::Spot>,
    pub draft: String,
    pub code: std::rc::Rc<crate::chat_text::Code>,
    pub agent: Option<crate::chat_agent::AgentView>,
    pub mode: Option<String>,
    pub switch: crate::modes::Switch,
    files: Option<std::rc::Rc<Vec<String>>>,
    loading_files: bool,
    dismissed: Option<usize>,
    pub mirror: Option<String>,
    menu: Option<(String, Vec<crate::chat_complete::Item>)>,
    rows: Vec<Row>,
    expanded: HashSet<usize>,
    opened: HashSet<usize>,
    recall: Option<(usize, String)>,
    list: Option<ListState>,
    listed_outgoing: usize,
    arrived: Option<(std::ops::Range<usize>, std::time::Instant)>,
    pub(crate) entering: enter::Entering,
    thought: enter::Settling,
    run: enter::Settling,
    pub(crate) composer: Option<Entity<TextInput>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Message(usize),
    Tools(usize, usize),
}

impl Row {
    pub fn start(self) -> usize {
        match self {
            Row::Message(index) | Row::Tools(index, _) => index,
        }
    }

    pub fn end(self) -> usize {
        match self {
            Row::Message(index) => index + 1,
            Row::Tools(_, end) => end,
        }
    }
}

pub fn rows(messages: &[Message]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        let start = index;
        if messages[index].is_missing() {
            index += 1;
            continue;
        }
        while index < messages.len() && messages[index].role == Role::Tool && !messages[index].is_missing() {
            index += 1;
        }
        if index > start {
            rows.push(Row::Tools(start, index));
        } else {
            rows.push(Row::Message(index));
            index += 1;
        }
    }
    rows
}

pub struct Changed {
    pub first: usize,
    pub tail: usize,
}

impl Changed {
    pub fn between(old: &[Message], new: &[Message], old_rows: &[Row], new_rows: &[Row]) -> Changed {
        let pairs = || old.iter().zip(new);
        let first = pairs().position(|(old, new)| old != new).unwrap_or(old.len().min(new.len()));
        let last = match old.len() == new.len() {
            true => pairs().rposition(|(old, new)| old != new).map_or(first, |last| last + 1),
            false => new.len(),
        };
        let row = new_rows.iter().position(|row| row.end() > first).unwrap_or(new_rows.len());
        let same = old_rows.iter().zip(new_rows).take_while(|(old, new)| old == new).count();
        let first = row.min(same);
        let rest = old_rows.len().min(new_rows.len()) - first;
        let ends = old_rows.iter().rev().zip(new_rows.iter().rev()).take(rest);
        let tail = ends.take_while(|(old, new)| old == new && new.start() >= last).count();
        Changed { first, tail }
    }

    pub fn show(&self, list: &ListState, count: usize) {
        let kept = self.first..list.item_count() - self.tail;
        match count - self.tail - self.first {
            same if same == kept.len() => list.remeasure_items(kept),
            other => list.splice(kept, other),
        }
    }
}

pub fn live_from(messages: &[Message], working: bool) -> usize {
    match working {
        true => messages.iter().rposition(|message| message.role != Role::Tool).map_or(0, |index| index + 1),
        false => usize::MAX,
    }
}

fn clip(line: &str) -> String {
    match line.char_indices().nth(80) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    }
}

gpui::actions!(chat, [PageUp, PageDown, PreviousPrompt, NextPrompt, Send, SendNow]);

pub fn bindings() -> Vec<gpui::KeyBinding> {
    vec![
        gpui::KeyBinding::new("pageup", PageUp, Some("Chat")),
        gpui::KeyBinding::new("pagedown", PageDown, Some("Chat")),
        gpui::KeyBinding::new(crate::commands::primary!("up"), PreviousPrompt, Some("Chat")),
        gpui::KeyBinding::new(crate::commands::primary!("down"), NextPrompt, Some("Chat")),
        gpui::KeyBinding::new(crate::commands::primary!("enter"), Send, Some("Chat")),
        gpui::KeyBinding::new(crate::commands::primary!("shift-enter"), SendNow, Some("Chat")),
    ]
}

fn step_prompt(session: &mut Session, down: bool, cx: &mut Context<Session>) {
    session.chat.entering.stop_glide();
    let Some(list) = &session.chat.list else { return };
    let top = list.logical_scroll_top();
    let (base, inside) = match session.chat.stepped {
        Some(row) => (row, false),
        None => (top.item_ix, top.offset_in_item > px(0.0)),
    };
    let rows = session.chat.prompt_rows();
    let target = if down {
        rows.into_iter().find(|row| *row > base)
    } else {
        rows.into_iter().rev().find(|row| *row < base || *row == base && inside)
    };
    match target {
        Some(row) => list.scroll_to(gpui::ListOffset { item_ix: row, offset_in_item: px(0.0) }),
        None if down => to_latest(list),
        None => return,
    }
    session.chat.stepped = target;
    cx.notify();
}

fn page(session: &mut Session, down: bool, cx: &mut Context<Session>) {
    session.chat.entering.stop_glide();
    let Some(list) = &session.chat.list else { return };
    let step = list.viewport_bounds().size.height * 0.85;
    let top = -list.scroll_px_offset_for_scrollbar().y;
    let target = if down { top + step } else { (top - step).max(px(0.0)) };
    list.set_offset_from_scrollbar(gpui::point(px(0.0), -target));
    session.chat.stepped = None;
    cx.notify();
}

fn recall_step(
    sent: &[String],
    recall: Option<&(usize, String)>,
    older: bool,
    text: &str,
) -> Option<(Option<(usize, String)>, String)> {
    let shown =
        recall.filter(|(index, _)| text.trim().is_empty() || sent.get(*index).is_some_and(|entry| entry == text));
    match (shown, older) {
        (Some((index, draft)), true) => {
            let index = (*index).min(sent.len()).saturating_sub(1);
            Some((Some((index, draft.clone())), sent.get(index)?.clone()))
        }
        (Some((index, draft)), false) => Some(match sent.get(index + 1) {
            Some(next) => (Some((index + 1, draft.clone())), next.clone()),
            None => (None, draft.clone()),
        }),
        (None, true) if recall.is_none_or(|(_, draft)| draft.trim().is_empty()) => {
            Some((Some((sent.len().checked_sub(1)?, text.to_string())), sent.last()?.clone()))
        }
        _ => None,
    }
}

fn whole(text: String, task: Option<&str>) -> String {
    task.filter(|task| unnoted(task).trim() == text.trim()).map_or(text, String::from)
}

fn restored(rows: &[String], messages: &[Message], task: Option<&str>) -> Option<String> {
    let shown = squash(rows.join(" ").trim_start().trim_start_matches(['>', '❯', '›']));
    let shown = shown.split(&squash(NOTE)).next().unwrap_or_default().to_string();
    let sent = messages.iter().rev().filter(|message| message.role == Role::User && !shown.is_empty());
    let mut sent = sent.map(|message| whole(message.written(), task));
    sent.find(|text| squash(text) == shown || rows.len() > 3 && squash(text).contains(&shown))
}

fn pi_prints(command: &str) -> bool {
    matches!(command.trim(), "/session" | "/hotkeys" | "/name" | "/changelog" | "/export" | "/share")
        || command.starts_with("/export ")
}

fn to_latest(list: &ListState) {
    list.set_offset_from_scrollbar(gpui::point(px(0.0), px(-1.0e9)));
}

fn behind(list: &ListState) -> bool {
    if let Some(end) = list.is_scrolled_to_end() {
        return !end;
    }
    let count = list.item_count();
    if list.logical_scroll_top().item_ix >= count {
        return false;
    }
    list.bounds_for_item(count - 1).is_none_or(|bounds| bounds.bottom() > list.viewport_bounds().bottom() + px(2.0))
}

pub type Edits = Vec<(String, usize, usize)>;

fn in_git(session: &Session, cx: &App) -> impl Fn(&str) -> bool + use<> {
    let changed = crate::store::store(cx).read(cx).changed.get(&session.project).cloned();
    let project = session.project.clone();
    let remote = session.chat.changed.clone().filter(|_| session.remote.is_some());
    move |file| match &remote {
        Some(remote) => remote.contains(file),
        None => changed.as_ref().is_some_and(|changed| changed.contains(&project.join(file))),
    }
}

pub fn kept_edits(session: &Session, cx: &App) -> Vec<String> {
    let keep = in_git(session, cx);
    edited(&session.chat.messages).into_iter().map(|(file, _, _)| file).filter(|file| keep(file)).collect()
}

fn turn_edits(
    messages: &[Message],
    working: bool,
    keep: impl Fn(&str) -> bool,
) -> std::collections::HashMap<usize, Edits> {
    let starts =
        messages.iter().enumerate().filter(|(_, message)| message.role == Role::User && !marker(&message.text));
    let bounds: Vec<usize> =
        std::iter::once(0).chain(starts.map(|(at, _)| at)).chain(std::iter::once(messages.len())).collect();
    bounds
        .windows(2)
        .take(bounds.len() - 1 - usize::from(working))
        .filter_map(|pair| {
            let turn = &messages[pair[0]..pair[1]];
            let reply = turn.iter().rposition(|message| message.role == Role::Assistant)?;
            let files: Edits = edited(turn).into_iter().filter(|(file, _, _)| keep(file)).collect();
            (!files.is_empty()).then_some((pair[0] + reply, files))
        })
        .collect()
}

fn marker(text: &str) -> bool {
    ["[nucli]", "[Request interrupted", "[context compacted"].iter().any(|prefix| text.starts_with(prefix))
}

impl Chat {
    pub(crate) fn task_list_born(&self) -> Option<std::time::Instant> {
        self.entering.born(enter::Part::TaskList)
    }

    pub fn fresh(&self) -> bool {
        self.messages.is_empty() && self.outgoing.is_empty() && self.agent.is_none()
    }

    pub fn markdown(&self, agent: &str) -> String {
        let mut parts = Vec::new();
        let mut speaker = None;
        for row in &self.rows {
            let (role, text) = match *row {
                Row::Message(at) if !marker(&self.messages[at].text) && !self.messages[at].text.is_empty() => {
                    let message = &self.messages[at];
                    (message.role, message_markdown(message))
                }
                Row::Tools(start, end) => {
                    let calls: Vec<&Call> =
                        self.messages[start..end].iter().filter_map(|message| message.call.as_ref()).collect();
                    (Role::Assistant, format!("_{}_", summary(&calls)))
                }
                Row::Message(_) => continue,
            };
            if speaker.as_ref() != Some(&role) {
                parts.push(format!("**{}**", if role == Role::User { "You" } else { agent }));
                speaker = Some(role);
            }
            parts.push(text);
        }
        parts.join("\n\n")
    }

    pub(crate) fn replies(&self) -> impl Iterator<Item = &str> {
        let taken = self.replies.iter().rev().filter_map(|&at| self.messages.get(at));
        self.outgoing.iter().rev().map(|sent| sent.text.as_str()).chain(taken.map(|message| &*message.text))
    }

    pub fn kept_draft(&self) -> Option<String> {
        let draft = Some(self.draft.clone()).filter(|draft| !draft.trim().is_empty())?;
        Some(match &self.assigned {
            Some(line) if assignment(&draft).is_none() => format!("{draft}\n\n{line}"),
            _ => draft,
        })
    }

    fn learn(&mut self, text: &str, attach: bool) -> String {
        let parts = assignment(text);
        self.assigned = parts.as_ref().map(|(_, line)| line.to_string()).or(self.assigned.take());
        let text = parts.as_ref().map_or(text, |(own, _)| own);
        let told = told(text);
        let mut lines: Vec<&str> = text.lines().filter(|line| !is_note(line)).collect();
        if attach {
            lines.retain(|line| !told.iter().any(|(path, _)| shell_word(path) == line.trim()));
            let missing = told.iter().map(|(path, _)| path).filter(|path| !self.attachments.contains(path));
            let missing: Vec<PathBuf> = missing.cloned().collect();
            self.attachments.extend(missing);
        }
        let own = if text.contains(NOTE) { lines.join("\n").trim_end().to_string() } else { text.to_string() };
        self.notes.extend(told);
        own
    }

    pub fn update(&mut self, length: u64, mut messages: Vec<Message>) {
        messages.iter_mut().for_each(Message::lift);
        self.rewound.take_if(|gone| messages.last() != Some(gone));
        if self.rewound.is_some() {
            messages.pop();
        }
        let loaded = self.length.replace(length).is_some();
        let arrived = self.arrived.clone();
        let had = self.messages.len();
        let before = self.outgoing.len();
        let first = self
            .messages
            .iter()
            .zip(&messages)
            .position(|(old, new)| old != new)
            .unwrap_or(self.messages.len().min(messages.len()));
        let users: Vec<(usize, &Message)> =
            messages.iter().enumerate().filter(|(_, message)| message.role == Role::User).collect();
        let taken = &mut self.taken;
        self.noted.retain(|(by, sent)| {
            let waits = !users.iter().any(|(_, user)| sent.taken_by(user));
            if !waits {
                *taken = Some((*by, sent.clone()));
            }
            waits
        });
        let mut used = HashSet::new();
        let sent = std::mem::take(&mut self.outgoing);
        let count = sent.iter().take_while(|sent| sent.codex.is_none()).count();
        let batches = |from: usize| (from + 2..=count).map(|to| Sent::joined(&sent[from..to])).collect::<Vec<_>>();
        let mut batches: std::collections::VecDeque<Vec<Sent>> = (0..sent.len()).map(batches).collect();
        self.outgoing = sent;
        self.outgoing.retain_mut(|sent| {
            let batches = batches.pop_front().unwrap_or_default();
            if sent.codex.is_some() && messages.len() < self.messages.len() {
                sent.after = sent.after.map(|after| after.min(messages.len()));
            }
            let waits = !users.iter().any(|(at, user)| {
                (sent.codex.is_none() || *at >= first)
                    && sent.after.is_none_or(|after| *at >= after)
                    && (sent.taken_by(user) || batches.iter().any(|batch| batch.taken_by(user)))
                    && (sent.codex.is_none() || used.insert(*at))
            });
            if !waits {
                *taken = Some((None, sent.clone()));
            }
            waits
        });
        if *self.messages != messages || before != self.outgoing.len() {
            let old = std::mem::replace(&mut self.messages, std::rc::Rc::new(messages));
            let replied = |message: &Message| message.role == Role::User && crate::idea_view::has_reply(&message.text);
            self.replies = (0..self.messages.len()).filter(|&at| replied(&self.messages[at])).collect();
            let mut rows = rows(&self.messages);
            let reacted = self.place(loaded);
            rows.retain(|row| !matches!(row, Row::Message(at) if self.placed.hidden.contains(at)));
            if self.list.as_ref().is_some_and(behind) && !self.entering.gliding() {
                self.unseen += rows.iter().filter(|row| row.start() >= had).count();
            }
            let changed = Changed::between(&old, &self.messages, &self.rows, &rows);
            if loaded && rows.len() == self.rows.len() && (had + 1..=had + ARRIVING).contains(&self.messages.len()) {
                for index in had..self.messages.len() {
                    self.entering.start(enter::Part::NewCall(index));
                }
            }
            self.rows = rows;
            let quiet = before == self.outgoing.len() && self.listed_outgoing == before;
            match &self.list {
                Some(list) if quiet && changed.tail > 0 => {
                    let tail = changed.tail + before;
                    Changed { tail, ..changed }.show(list, self.rows.len() + before);
                }
                _ => self.relist(changed.first),
            }
            self.remeasure(&reacted);
            if !loaded {
                self.arrived = arrived;
            }
        }
    }

    fn codex_screen(&mut self, screen: Vec<String>) -> (bool, Vec<Sent>) {
        if screen.iter().all(|line| line.trim().is_empty()) {
            return (false, Vec::new());
        }
        let previous = std::mem::replace(&mut self.codex_screen, screen);
        let mut changed = self.follow_codex_queue();
        let mut seen = std::collections::HashMap::new();
        for line in codex::receipt_lines(&previous) {
            *seen.entry(line).or_insert(0) += 1;
        }
        let before = self.outgoing.len();
        let mut rejected = Vec::new();
        for line in codex::receipt_lines(&self.codex_screen) {
            if let Some(count) = seen.get_mut(&line).filter(|count| **count > 0) {
                *count -= 1;
                continue;
            }
            if let Some((index, result)) = self.outgoing.iter().enumerate().find_map(|(index, sent)| {
                sent.codex.as_ref().filter(|codex| codex.dispatch.get() != Dispatch::Failed)?;
                codex::receipt(&sent.text, &line).map(|result| (index, result))
            }) {
                let sent = self.outgoing.remove(index);
                if let Err(error) = result {
                    self.codex_error = Some(error.to_string());
                    rejected.push(sent);
                }
            }
        }
        if self.messages.is_empty()
            && let Some(index) = self.outgoing.iter().position(|sent| {
                sent.text == "/new" && sent.codex.as_ref().is_some_and(|codex| codex.dispatch.get() != Dispatch::Failed)
            })
            && crate::agent_info::codex_screen_prompt(&self.codex_screen.join("\n"))
                .is_some_and(|prompt| prompt.is_empty())
            && !crate::agent_info::codex_screen_prompt(&previous.join("\n")).is_some_and(|prompt| prompt.is_empty())
        {
            self.outgoing.remove(index);
        }
        if crate::strip::codex_plan(&self.codex_screen) {
            self.outgoing.retain(|sent| {
                sent.text.trim() != "/plan"
                    || sent.codex.as_ref().is_none_or(|codex| codex.dispatch.get() != Dispatch::Unconfirmed)
            });
        }
        changed |= before != self.outgoing.len();
        if changed {
            self.relist(self.rows.len());
        }
        (changed, rejected)
    }

    fn follow_codex_queue(&mut self) -> bool {
        let Some(queue) = codex::queue(&self.codex_screen) else { return false };
        let old = std::mem::replace(&mut self.codex_queue, queue);
        let mut changed = false;
        let mut available = std::collections::HashMap::<_, usize>::new();
        for text in &self.codex_queue {
            *available.entry(text.as_str()).or_default() += 1;
        }
        let mut additions = available.clone();
        for text in &old {
            if let Some(count) = additions.get_mut(text.as_str()) {
                *count = count.saturating_sub(1);
            }
        }
        let shown = |sent: &Sent| {
            let text = squash(&sent.typed());
            let starts = |shown: &&String| shown.strip_suffix('…').is_some_and(|start| text.starts_with(start));
            self.codex_queue.iter().find(starts).cloned().unwrap_or(text)
        };
        for sent in self.outgoing.iter_mut().rev() {
            let text = shown(sent);
            if let Some(codex) = sent.codex.as_mut().filter(|codex| codex.queued) {
                if let Some(count) = available.get_mut(text.as_str()).filter(|count| **count > 0) {
                    *count -= 1;
                } else {
                    codex.queued = false;
                    changed = true;
                }
            }
        }
        for sent in &mut self.outgoing {
            let text = shown(sent);
            if let Some(codex) =
                sent.codex.as_mut().filter(|codex| !codex.queued && codex.dispatch.get() != Dispatch::Failed)
                && let Some(count) = additions.get_mut(text.as_str()).filter(|count| **count > 0)
                && let Some(remaining) = available.get_mut(text.as_str()).filter(|count| **count > 0)
            {
                *count -= 1;
                *remaining -= 1;
                codex.queued = true;
                changed = true;
            }
        }
        changed
    }

    fn recover_codex_draft(&mut self, screen: &[String]) -> Option<Sent> {
        let queue = codex::queue(screen)?;
        let draft = codex::draft(screen)?;
        if queue.contains(&draft) {
            return None;
        }
        let index = self
            .outgoing
            .iter()
            .position(|sent| sent.codex.as_ref().is_some_and(|codex| codex.queued) && squash(&sent.typed()) == draft)?;
        Some(self.outgoing.remove(index))
    }

    fn toggle(&mut self, start: usize, row: usize) {
        self.entering.start(enter::Part::Run(start));
        if let Some(agent) = self.agent.as_mut() {
            if !agent.expanded.remove(&start) {
                agent.expanded.insert(start);
            }
            agent.remeasure(row);
            return;
        }
        if !self.expanded.remove(&start) {
            self.expanded.insert(start);
        }
        if let Some(list) = &self.list {
            list.remeasure_items(row..row + 1);
        }
    }

    fn toggle_alone(&mut self, index: usize, start: usize, open: bool, row: usize) {
        let opened = self.agent.as_ref().map_or(&self.opened, |agent| &agent.opened).contains(&index);
        if open == opened {
            self.toggle(start, row);
        }
        self.toggle_call(index, row);
    }

    fn toggle_call(&mut self, index: usize, row: usize) {
        self.entering.start(enter::Part::Call(index));
        if let Some(agent) = self.agent.as_mut() {
            if !agent.opened.remove(&index) {
                agent.opened.insert(index);
            }
            agent.remeasure(row);
            return;
        }
        if !self.opened.remove(&index) {
            self.opened.insert(index);
        }
        if let Some(list) = &self.list {
            list.remeasure_items(row..row + 1);
        }
    }

    fn toggle_message(&mut self, index: usize) {
        let row = match &self.agent {
            Some(agent) => agent.row_of(index),
            None => self.rows.iter().position(|row| row.end() > index),
        };
        let Some(row) = row else {
            return;
        };
        self.toggle_call(index, row);
        self.entering.start(enter::Part::Message(index));
    }

    fn fold_output(&mut self, index: usize) {
        let row = match &self.agent {
            Some(agent) => agent.row_of(index),
            None => self.rows.iter().position(|row| row.end() > index),
        };
        if let Some(row) = row {
            self.toggle(index, row);
        }
    }

    fn prompt_rows(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(row, item)| match item {
                Row::Message(at) if self.messages[*at].role == Role::User && !marker(&self.messages[*at].text) => {
                    Some(row)
                }
                _ => None,
            })
            .collect()
    }

    fn relist(&mut self, first: usize) {
        let count = self.rows.len() + self.outgoing.len();
        let sent = std::mem::replace(&mut self.listed_outgoing, self.outgoing.len());
        match &self.list {
            Some(list) => {
                let old = list.item_count();
                let added = count.saturating_sub(old);
                if (1..=ARRIVING).contains(&added) {
                    let end = if self.outgoing.len() > sent { count } else { self.rows.len() };
                    self.arrived = Some((end.saturating_sub(added)..end, std::time::Instant::now()));
                }
                let first = first.min(old).min(count);
                if count >= old {
                    self.entering.hold(list, first);
                }
                list.splice(first..old, count - first);
            }
            None => self.list = Some(ListState::new(count, ListAlignment::Bottom, px(400.0))),
        }
    }

    fn lay_out(&mut self, options: ChatSettings, size: f32) {
        let Some((before, _)) = self.laid_out.replace((options, size)).filter(|before| *before != (options, size))
        else {
            return;
        };
        if before.tool_runs != options.tool_runs {
            self.expanded.clear();
        }
        if let Some(list) = &self.list {
            list.remeasure();
        }
        if let Some(agent) = &mut self.agent {
            agent.lay_out(before.tool_runs != options.tool_runs);
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        if let Some(composer) = &self.composer {
            let focus = composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }
}

#[cfg(test)]
impl Session {
    pub(crate) fn seen(&self, cx: &App) -> serde_json::Value {
        use serde_json::json;
        let target = |target: &Target| match target {
            Target::Url(url) => url.clone(),
            Target::File(path, line) => format!("file {} {line:?}", path.display()),
            Target::Folder(path) => format!("folder {}", path.display()),
        };
        let picture = |picture: &crate::messages::Picture| {
            json!([picture.width, picture.height, picture.image.format.mime_type(), picture.image.bytes.len()])
        };
        let message = |message: &Message| {
            let call = message.call.as_ref().map(|call| {
                json!([
                    call.name,
                    call.detail,
                    call.done,
                    call.count,
                    call.result,
                    call.failed,
                    call.diff,
                    call.input,
                    call.output,
                    call.acts.len()
                ])
            });
            json!({
                "role": format!("{:?}", message.role),
                "text": message.written(),
                "call": call,
                "pictures": message.images.iter().map(picture).collect::<Vec<_>>(),
                "error": message.error,
                "task": message.task.as_ref().map(|task| json!([task.id, task.label, task.status])),
                "output": *message.output,
                "thought": message.thought.as_deref(),
            })
        };
        let chat = &self.chat;
        let lines = self.terminal.screen_lines();
        let asked = self.asked(&lines).map(|(top, last)| {
            let tabs = (top..=last).find_map(|row| crate::strip::tabs(&lines[row], self.terminal.marked(row)?));
            json!([
                lines[top..=last],
                crate::strip::options(&lines, top, last),
                tabs.map(|tabs| (tabs.current, tabs.labels))
            ])
        });
        let links: BTreeMap<&String, String> = chat.links.iter().map(|(token, to)| (token, target(to))).collect();
        let waits = chat.outgoing.iter().map(|sent| {
            json!([sent.text, sent.images, sent.pictures.iter().map(picture).collect::<Vec<_>>(), sent.pending_label()])
        });
        let kept = |kept: &nucli_core::react::Kept| serde_json::to_value(kept).unwrap()["emoji"].clone();
        let mut changed = kept_edits(self, cx);
        changed.sort();
        json!({
            "shown": chat.shown,
            "asked": asked,
            "messages": chat.messages.iter().map(message).collect::<Vec<_>>(),
            "links": links,
            "waits": waits.collect::<Vec<_>>(),
            "draft": chat.composer.as_ref().map(|composer| composer.read(cx).text.clone()),
            "files": chat.attachments,
            "unsent": chat.unsent,
            "reply": chat.reply,
            "mode": self.read_mode(&lines),
            "modes": self.modes(),
            "choices": chat.completion.as_ref().map(|menu| menu.items.iter().map(|item| item.text.clone()).collect::<Vec<_>>()),
            "changed": changed,
            "reactions": chat.reactions.kept().iter().map(kept).collect::<Vec<_>>(),
            "subagents": self.subagents.iter().map(|agent| agent.description.clone()).collect::<Vec<_>>(),
            "agent": chat.agent.as_ref().map(|agent| agent.messages().iter().map(message).collect::<Vec<_>>()),
            "activity": format!("{:?}", self.activity),
        })
    }
}

fn reply_prefix(reply: &str) -> String {
    reply.lines().map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n") + "\n\n"
}

impl Chat {
    fn switch_codex(&mut self, messages: &[Message], screen: Vec<String>) -> Vec<Sent> {
        let mut outgoing = std::mem::take(&mut self.outgoing);
        let switching = |sent: &Sent| matches!(sent.text.split_whitespace().next(), Some("/new" | "/resume" | "/fork"));
        let later = outgoing.iter().rposition(switching).map(|index| outgoing.split_off(index + 1));
        let mut used = HashSet::new();
        outgoing.retain(|sent| {
            !switching(sent)
                && (later.is_some()
                    || !messages.iter().enumerate().any(|(index, message)| {
                        message.role == Role::User && sent.taken_by(message) && used.insert(index)
                    }))
        });
        self.outgoing = later.unwrap_or_default();
        for sent in &mut self.outgoing {
            sent.after = Some(0);
        }
        self.length = None;
        self.messages = Default::default();
        self.replies.clear();
        self.rows.clear();
        self.codex_screen = screen;
        self.codex_queue.clear();
        self.codex_error = None;
        self.codex_question_opened = false;
        self.agent = None;
        self.tasks = Default::default();
        self.scanned = 0;
        self.checked.clear();
        self.links = Default::default();
        self.opened.clear();
        self.expanded.clear();
        self.selection.clear();
        self.found.clear();
        self.reply = None;
        self.placed = Default::default();
        self.reactions.follow(&[], &self.placed);
        self.unseen = 0;
        self.stepped = None;
        self.dismissed = None;
        self.cache_gate = CacheGate::Closed;
        self.cache_told = false;
        self.cache_focus = None;
        self.relist(0);
        outgoing
    }
}

impl Session {
    pub(crate) fn switch_codex(&mut self, messages: &[Message], cx: &mut Context<Self>) {
        let outgoing = self.chat.switch_codex(messages, self.terminal.screen_lines());
        if !outgoing.is_empty() || self.chat.recall.is_some() {
            self.take_back(outgoing, cx);
        }
    }

    pub fn mark_seen(&mut self, cx: &mut Context<Self>) {
        if !self.attention {
            return;
        }
        self.attention = false;
        if let (Some(list), Some(row)) = (&self.chat.list, self.chat.prompt_rows().last().copied()) {
            list.scroll_to(gpui::ListOffset { item_ix: row, offset_in_item: px(0.0) });
            self.chat.stepped = Some(row);
        }
        cx.notify();
    }

    pub fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chat.capable {
            return;
        }
        self.chat.shown = !self.chat.shown;
        if self.chat.peek != Peek::Off {
            self.chat.peek = Peek::Declined;
        }
        if self.chat.shown {
            self.chat.length = None;
            self.terminal.scroll(alacritty_terminal::grid::Scroll::Bottom);
            self.follow_codex_output(cx);
        }
        self.focus_view(window, cx);
        cx.notify();
    }

    pub fn mention(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chat.capable {
            return;
        }
        self.show_chat(window, cx);
        let composer = self.composer(cx);
        composer.update(cx, |composer, cx| insert_word(composer, text, cx));
        self.focus_view(window, cx);
        cx.notify();
    }

    pub(crate) fn show_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chat.shown {
            self.toggle_chat(window, cx);
        }
    }

    pub fn composing(&self) -> bool {
        self.chat.shown && !self.chat.asking
    }

    pub fn focus_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composing() {
            let composer = self.composer(cx);
            let focus = composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub fn compose(&mut self, text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer(cx);
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            composer.update(cx, |composer, cx| composer.insert(text, cx));
        }
        self.focus_view(window, cx);
    }

    pub fn attach(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (images, files): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.into_iter().map(crate::kept::lasting).partition(|path| crate::editor::is_image(path));
        for path in files {
            if !self.chat.attachments.contains(&path) {
                self.chat.attachments.push(path);
            }
        }
        let composer = self.composer(cx);
        composer.update(cx, |composer, cx| {
            let known: Vec<PathBuf> = image_words(&composer.text).into_iter().map(|(_, path)| path).collect();
            let words: Vec<String> =
                images.iter().filter(|path| !known.contains(path)).map(|path| shell_word(path)).collect();
            if !words.is_empty() {
                insert_word(composer, &words.join(" "), cx);
            }
        });
        cx.notify();
    }

    pub(crate) fn attached(&self, cx: &App) -> Vec<PathBuf> {
        let text = self.chat.composer.as_ref().map(|composer| composer.read(cx).text.clone()).unwrap_or_default();
        self.chat.attachments.iter().cloned().chain(image_words(&text).into_iter().map(|(_, path)| path)).collect()
    }

    pub(crate) fn swap_attachment(&mut self, old: &std::path::Path, made: Made, cx: &mut Context<Self>) {
        self.chat.notes.extend(made.note.map(|note| (made.path.clone(), note)));
        let composer = self.composer(cx);
        let word = image_words(&composer.read(cx).text).into_iter().find(|(_, image)| image == old);
        if let Some((range, _)) = word {
            composer.update(cx, |composer, cx| composer.splice(range, &shell_word(&made.path), cx));
        } else if let Some(attached) = self.chat.attachments.iter_mut().find(|attached| *attached == old) {
            *attached = made.path;
        } else {
            self.attach(vec![made.path], cx);
        }
        cx.notify();
    }

    fn attach_project_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let together = crate::uplink::files::together(self, &path, cx);
        match self.remote {
            Some(_) if together => {
                self.mention(&shell_word(std::path::Path::new(&crate::paths::text(&path))), window, cx)
            }
            None if together => self.attach(vec![path], cx),
            _ => crate::uplink::files::bring(path, cx, |session, file, cx| session.attach(vec![file], cx)),
        }
    }

    pub(crate) fn detach(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.chat.attachments.retain(|attached| attached != path);
        let composer = self.composer(cx);
        composer.update(cx, |composer, cx| {
            if let Some((range, _)) = image_words(&composer.text).into_iter().find(|(_, image)| image == path) {
                let end = if composer.text[range.end..].starts_with(' ') { range.end + 1 } else { range.end };
                composer.splice(range.start..end, "", cx);
            }
        });
        cx.notify();
    }

    fn composer_changed(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.chat.composer.clone() else { return };
        let text = composer.read(cx).text.clone();
        let lines = text.lines().filter(|line| tokens(line).into_iter().any(|(_, token)| shortens(token)));
        let wanted = lines.filter(|line| self.chat.checked.insert(line.to_string())).map(str::to_string).collect();
        self.resolve(wanted, Vec::new(), cx);
        let owner = cx.entity().downgrade();
        let images = image_words(&text);
        let mut atoms: Vec<crate::text_input::Atom> = images
            .iter()
            .enumerate()
            .map(|(index, (range, path))| crate::text_input::Atom {
                range: range.clone(),
                label: crate::chat_text::image_label(index + 1).into(),
                build: crate::chat_preview::on_file(&owner, path.clone(), None, true),
            })
            .collect();
        for (range, token, target) in located(&text, None, &|token| self.chat.links.get(token).cloned()) {
            let inside = images.iter().any(|(image, _)| range.start < image.end && image.start < range.end);
            let done = token.starts_with('@') || text[range.end..].starts_with(char::is_whitespace);
            if let (false, true, true, Target::File(path, line)) = (inside, done, shortens(token), target) {
                let label = crate::chat_text::file_label(token, &path);
                let build = crate::chat_preview::on_file(&owner, path, line, false);
                atoms.push(crate::text_input::Atom { range, label: label.into(), build });
            }
        }
        atoms.sort_by_key(|atom| atom.range.start);
        composer.update(cx, |composer, cx| composer.set_atoms(atoms, cx));
    }

    fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |session, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = session.update(cx, |session, cx| session.attach(paths, cx));
            }
        })
        .detach();
    }

    fn paste_files(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = cx.read_from_clipboard().as_ref().and_then(crate::text_input::copied_files) else { return };
        self.attach(paths, cx);
        cx.stop_propagation();
    }

    fn paste_attachment(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        for entry in item.entries() {
            let gpui::ClipboardEntry::Image(image) = entry else { continue };
            let (name, bytes) = (format!("image.{}", image.format.extension()), image.bytes.clone());
            cx.spawn(async move |session, cx| {
                let written = cx.background_executor().spawn(async move { crate::kept::write(&name, &bytes) }).await;
                if let Ok(file) = written {
                    let _ = session.update(cx, |session, cx| session.attach(vec![file], cx));
                }
            })
            .detach();
        }
    }

    pub(crate) fn send_chat(&mut self, cx: &mut Context<Self>) {
        self.send_typed(false, cx);
    }

    pub(crate) fn asks_cache(&self) -> bool {
        matches!(self.chat.cache_gate, CacheGate::Asking(_))
    }

    fn cache_choices(&self, tokens: u64) -> &'static [CacheChoice] {
        if self.nucleus && self.remote.is_none() && tokens >= crate::nucleus::handoff::LARGE {
            &[CacheChoice::Send, CacheChoice::Fresh, CacheChoice::Cancel]
        } else {
            &[CacheChoice::Send, CacheChoice::Cancel]
        }
    }

    fn send_typed(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let Some(composer) = self.chat.composer.clone() else { return };
        if self.remote.as_ref().is_some_and(|remote| !remote.control) {
            return;
        }
        let typed = composer.read(cx).text.clone();
        let found = image_words(&typed);
        let text = without_images(&typed, &found).trim().to_string();
        let images: Vec<PathBuf> = found.into_iter().map(|(_, path)| path).collect();
        let files = self.chat.attachments.clone();
        let (uploads, files) = if self.remote.is_some() { (files, Vec::new()) } else { (Vec::new(), files) };
        let files: Vec<String> = files.iter().map(|path| shell_word(path)).collect();
        let quote = self.chat.reply.as_deref().map(reply_prefix);
        let text = match (text.is_empty(), files.is_empty()) {
            (true, true) if quote.is_none() && images.is_empty() && uploads.is_empty() => return,
            (_, true) => text,
            (true, false) => listed(&files, &self.chat.notes),
            (false, false) => format!("{text}\n\n{}", listed(&files, &self.chat.notes)),
        };
        if self.subagent.is_some() {
            composer.update(cx, |composer, cx| composer.clear(cx));
            self.chat.attachments.clear();
            let (id, text) = (self.id.clone(), text.trim().to_string());
            cx.defer(move |cx| {
                crate::store::store(cx).update(cx, |store, cx| {
                    store.tell_parent(&id, &text, cx);
                });
            });
            return;
        }
        if !(self.is_running() || self.nucleus && self.exit.is_some()) || self.chat.tasks.busy() {
            return;
        }
        let stale = self.chat_settings(cx).cache_warning
            && self.activity != Activity::Working
            && command(&text).is_none()
            && self
                .agent_info
                .as_ref()
                .and_then(|info| crate::cache::expired(info, SystemTime::now()))
                .is_some_and(|expired| expired.worth_asking(self.chat.cache_told));
        if stale && self.chat.cache_gate == CacheGate::Closed {
            self.chat.cache_gate = CacheGate::Asking(0);
            self.chat.cache_told = true;
            self.chat.cache_focus = Some(cx.focus_handle());
            cx.notify();
            return;
        }
        self.chat.cache_gate = CacheGate::Closed;
        self.chat.cache_focus = None;
        let mention = self.chat.board_mention.as_deref().filter(|_| {
            crate::store::store(cx).read(cx).workspace_of(&self.id).is_some_and(|workspace| {
                workspace.nucleus.shown && workspace.nucleus.tabs.active() == &crate::nucleus_tabs::Tab::Board
            })
        });
        let mut text = quote.unwrap_or_default() + &text;
        if let Some(mention) = mention {
            let prefix = reply_prefix(mention);
            if !text.starts_with(&prefix) {
                text.insert_str(0, &prefix);
            }
        }
        let mut text = text.trim_end().to_string();
        if command(&text).is_none() {
            text = react::write(&self.take_reactions(fresh, cx), &text);
        }
        if !text.starts_with('!') {
            text = noted(&text, &self.chat.notes);
        }
        if command(&text).is_none()
            && let Some(line) = self.chat.assigned.take()
        {
            text = format!("{text}\n\n{line}");
        }
        self.chat.reply = None;
        let draft = self.chat.recall.take().map(|(_, draft)| draft).unwrap_or_default();
        self.chat.unsent = None;
        self.chat.attachments.clear();
        composer.update(cx, |composer, cx| {
            composer.clear(cx);
            composer.insert(&draft, cx);
        });
        let sent = Sent { text, images, ..Sent::new("") };
        if fresh {
            let (tab, typed, messages) = (self.id.clone(), sent.typed(), self.chat.messages.clone());
            let store = crate::store::store(cx);
            cx.defer(move |cx| {
                store.update(cx, |store, cx| store.start_fresh_nucleus(&tab, &typed, &messages, draft, cx));
            });
            return;
        }
        if sent.images.is_empty() && uploads.is_empty() && self.reset_nucleus(&sent.text, cx) {
            return;
        }
        if self.remote.is_some() {
            self.send_remote(sent, uploads, cx);
            return;
        }
        if self.is_running() {
            self.send(sent, cx);
            return;
        }
        let text = sent.typed();
        let store = crate::store::store(cx);
        let Some(workspace) = store.read(cx).workspace_of(&self.id).map(|workspace| workspace.id.clone()) else {
            return;
        };
        cx.defer(move |cx| store.update(cx, |store, cx| store.restart_nucleus(&workspace, false, Some(text), cx)));
    }

    pub fn return_unsent(&mut self, cx: &mut Context<Self>) {
        if self.typing.busy() && !self.chat.outgoing.is_empty() {
            cx.notify();
        }
        let now = crate::terminal::now_ms();
        let quiet = now.saturating_sub(self.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire));
        if self.activity != Activity::Idle
            || self.typing.busy()
            || self.chat.asking
            || self.chat.tasks.busy()
            || !self.is_running()
            || self.is_offline()
            || self.chat.noted.is_empty() && self.chat.outgoing.is_empty()
            || self.covered()
            || self.remote.is_some() && !crate::uplink::chat::arrived(self, now, cx)
        {
            return;
        }
        let heard = |sent: &Sent| self.remote.is_some() || self.heard_since(sent.at);
        let stuck = |sent: &Sent| {
            !sent.held
                && !sent.is_command()
                && now.saturating_sub(sent.at) >= 4000
                && heard(sent)
                && !self.extended(&sent.typed())
                && (sent.codex.is_none() && quiet >= 2000 || self.stands(&sent.typed()))
        };
        let (noted, kept): (Vec<_>, Vec<_>) = self.chat.noted.iter().cloned().partition(|(_, sent)| stuck(sent));
        let (mut unsent, waiting): (Vec<_>, Vec<_>) = self.chat.outgoing.iter().cloned().partition(stuck);
        self.chat.noted = kept;
        let gone = |key: &crate::uplink::wire::Key| !crate::uplink::is_linked(key, cx);
        let left = noted.into_iter().filter(|(by, _)| by.as_ref().is_some_and(gone)).map(|(_, sent)| sent);
        self.chat.outgoing = waiting;
        unsent.extend(left);
        if unsent.is_empty() {
            return;
        }
        self.clear_prompt(&unsent);
        self.chat.unsent = Some("not delivered, it is back in the input");
        self.take_back(unsent, cx);
    }

    pub(crate) fn last_sent(&self) -> Option<u64> {
        let own = self.chat.outgoing.iter().filter(|sent| !sent.held);
        own.chain(self.chat.noted.iter().map(|(_, sent)| sent)).map(|sent| sent.at).max()
    }

    fn still_writing(&self) -> Option<Duration> {
        WRITING.checked_sub(self.chat.touched?.elapsed()).filter(|left| !left.is_zero())
    }

    fn dequeue_key(&self) -> Option<&'static [u8]> {
        self.agent()?.queue_key.map(|key| key(self.terminal.mode().contains(TermMode::APP_CURSOR)))
    }

    fn queue_editable(&self) -> bool {
        self.holds_own()
            || self.activity == Activity::Working
                && !self.typing.busy()
                && self.chat.outgoing.iter().any(|sent| !sent.now && !sent.held)
                && self.dequeue_key().is_some()
    }

    fn edit_queued(&mut self, cx: &mut Context<Self>) {
        if self.holds_own() {
            let (held, sent) = self.chat.outgoing.drain(..).partition(|sent| sent.held);
            self.chat.outgoing = sent;
            self.take_back(held, cx);
        }
        let Some(key) = self.dequeue_key().filter(|_| self.queue_editable() && !self.chat.tasks.busy()) else {
            return;
        };
        self.stop_mirroring();
        self.terminal.write(key);
        let queued = self.take_queued();
        let clear = self.erasing(queued.iter().map(Sent::typed));
        cx.spawn(async move |session, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let _ = session.update(cx, |session, _| session.terminal.write(&clear));
        })
        .detach();
        self.take_back(queued, cx);
    }

    fn choose_cache(&mut self, choice: CacheChoice, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(composer) = &self.chat.composer {
            window.focus(&composer.read(cx).focus_handle(cx), cx);
        }
        self.chat.cache_focus = None;
        match choice {
            CacheChoice::Send => self.send_chat(cx),
            CacheChoice::Fresh => self.send_typed(true, cx),
            CacheChoice::Cancel => self.chat.cache_gate = CacheGate::Closed,
        }
        cx.notify();
    }

    fn cache_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let CacheGate::Asking(selected) = self.chat.cache_gate else { return };
        if event.keystroke.modifiers.modified() {
            return;
        }
        let used = self.agent_info.as_ref().and_then(|info| info.tokens).unwrap_or_default();
        let choices = self.cache_choices(used);
        let count = choices.len();
        let choice = match event.keystroke.key.as_str() {
            "up" => {
                self.chat.cache_gate = CacheGate::Asking((selected + count - 1) % count);
                None
            }
            "down" => {
                self.chat.cache_gate = CacheGate::Asking((selected + 1) % count);
                None
            }
            "enter" => Some(selected),
            "escape" => Some(count - 1),
            key => match key.parse::<usize>() {
                Ok(number) if (1..=count).contains(&number) => Some(number - 1),
                _ => return,
            },
        };
        cx.stop_propagation();
        match choice {
            Some(choice) => self.choose_cache(choices[choice.min(count - 1)], window, cx),
            None => cx.notify(),
        }
    }

    fn take_queued(&mut self) -> Vec<Sent> {
        let (queued, now) = std::mem::take(&mut self.chat.outgoing).into_iter().partition(Sent::queued);
        self.chat.outgoing = now;
        queued
    }

    pub(crate) fn chat_settings(&self, cx: &App) -> ChatSettings {
        let store = crate::store::store(cx).read(cx);
        store
            .shower_of(&self.id)
            .map_or_else(|| crate::settings::get(cx), |workspace| crate::settings::of(cx, &workspace.id))
            .chat
    }

    pub fn can_send_now(&self, cx: &App) -> bool {
        let typed = self.chat.composer.as_ref().is_some_and(|composer| !composer.read(cx).text.trim().is_empty());
        self.activity == Activity::Working
            && self.agent().is_some_and(|agent| agent.send_now.is_some())
            && (typed
                || !self.chat.attachments.is_empty()
                || self.chat.reply.is_some()
                || self.chat.outgoing.iter().any(Sent::queued))
    }

    pub(crate) fn send_now(&mut self, cx: &mut Context<Self>) {
        self.follow_codex_output(cx);
        let blocked = self.chat.tasks.busy() || self.remote.as_ref().is_some_and(|remote| !remote.control);
        let how = self.agent().and_then(|agent| agent.send_now);
        let Some(how) = how.filter(|_| self.can_send_now(cx) && self.is_running() && !blocked) else {
            return self.send_chat(cx);
        };
        match how {
            crate::agent_kind::SendNow::Key(key) => {
                let before = self.chat.outgoing.len();
                self.send_chat(cx);
                let wait = if self.chat.outgoing.len() > before { 400 } else { 0 };
                for sent in self.chat.outgoing.iter_mut().filter(|sent| !sent.held) {
                    sent.now = true;
                }
                cx.spawn(async move |session, cx| {
                    let mut wait = wait;
                    loop {
                        cx.background_executor().timer(std::time::Duration::from_millis(wait)).await;
                        let typed = session.update(cx, |session, _| {
                            let typed = !session.typing.busy();
                            if typed {
                                session.terminal.write(key);
                            }
                            typed
                        });
                        if typed.unwrap_or(true) {
                            break;
                        }
                        wait = 100;
                    }
                })
                .detach();
            }
            crate::agent_kind::SendNow::Interrupt => {
                self.stop_mirroring();
                let queued = self.take_queued();
                let clear = self.erasing(queued.iter().map(Sent::typed));
                self.take_back(queued, cx);
                self.terminal.write(b"\x1b");
                cx.spawn(async move |session, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                    let _ = session.update(cx, |session, cx| {
                        session.terminal.write(&clear);
                        let before = session.chat.outgoing.len();
                        session.send_chat(cx);
                        if session.chat.outgoing.len() > before
                            && let Some(sent) = session.chat.outgoing.last_mut()
                        {
                            sent.now = true;
                        }
                    });
                })
                .detach();
            }
        }
        let count = self.chat.rows.len() + self.chat.outgoing.len();
        self.chat.relist(self.chat.rows.len().min(count));
        cx.notify();
    }

    fn take_back(&mut self, sent: Vec<Sent>, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        let own = |mut sent: Sent| {
            let Some(origin) = sent.origin.take() else { return sent };
            files.extend(origin.1);
            origin.0
        };
        let mut sent: Vec<Sent> = sent.into_iter().map(own).collect();
        for sent in &mut sent {
            let (reactions, text) = lifted(&sent.text);
            sent.text = self.chat.learn(&text, self.remote.is_none());
            self.keep_again(&reactions, cx);
        }
        let aside = self.chat.recall.take().map(|(_, draft)| draft);
        let composer = self.composer(cx);
        composer.update(cx, |composer, cx| {
            let drafts = std::iter::once(composer.text.clone()).chain(aside).map(|text| text.trim().to_string());
            let texts = sent.iter().map(Sent::typed).filter(|text| !text.is_empty());
            let text = texts.chain(drafts.filter(|text| !text.is_empty()));
            let text = text.collect::<Vec<_>>().join("\n\n");
            composer.clear(cx);
            composer.insert(&text, cx);
        });
        self.attach(files, cx);
        let count = self.chat.rows.len() + self.chat.outgoing.len();
        self.chat.relist(count);
        cx.notify();
    }

    pub fn search_chat(&mut self, jump: bool, cx: &mut Context<Self>) {
        let Some(find) = self.view.find.as_mut() else { return };
        let query = find.input.read(cx).text.clone();
        let chat = &mut self.chat;
        chat.found = chat
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Message(index) => Some(*index),
                Row::Tools(..) => None,
            })
            .flat_map(|message| {
                let lines = crate::chat_text::shown(&chat.messages[message], &chat.links);
                let query = query.as_str();
                lines.into_iter().flat_map(move |((line, cell), text, _)| {
                    crate::chat_text::hits(&text, query).into_iter().map(move |offset| crate::chat_text::Spot {
                        message,
                        line,
                        cell,
                        offset,
                    })
                })
            })
            .take(crate::terminal::find::MAX_MATCHES)
            .collect();
        if jump || find.current >= chat.found.len() {
            find.current = chat.found.len().saturating_sub(1);
        }
        if jump {
            self.reveal_chat_match();
        }
        cx.notify();
    }

    pub fn reveal_chat_match(&mut self) {
        self.chat.entering.stop_glide();
        let Some(spot) = self.view.find.as_ref().and_then(|find| self.chat.found.get(find.current)) else { return };
        let row = self.chat.rows.iter().position(|row| matches!(row, Row::Message(at) if *at == spot.message));
        if let (Some(row), Some(list)) = (row, &self.chat.list) {
            if self.chat.expanded.remove(&spot.message) {
                list.remeasure_items(row..row + 1);
            }
            list.scroll_to_reveal_item(row);
        }
    }

    pub fn open_image(&mut self, image: std::sync::Arc<gpui::Image>, cx: &mut Context<Self>) {
        let path =
            crate::paths::cache_dir().join("chat-images").join(format!("{}.{}", image.id, image.format.extension()));
        cx.spawn(async move |session, cx| {
            let target = path.clone();
            let written = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(target.parent()?).ok()?;
                    std::fs::write(&target, &image.bytes).ok()
                })
                .await;
            if written.is_some() {
                let _ = session.update(cx, |_, cx| cx.emit(crate::session::SessionEvent::OpenPath(path, None)));
            }
        })
        .detach();
    }

    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.chat.selection.ordered()?;
        if let Some(failure) = self.failed().filter(|_| self.chat.fresh()) {
            let end = to.offset.min(failure.text.len());
            return failure.text.get(from.offset.min(end)..end).filter(|text| !text.is_empty()).map(str::to_string);
        }
        Some(crate::chat_text::copied(&self.chat.messages, &self.chat.links, from, to)).filter(|text| !text.is_empty())
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.chat.selection.menu = None;
        cx.notify();
    }

    pub fn quote_in_chat(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.capable {
            self.show_chat(window, cx);
            self.quote(text, window, cx);
        }
    }

    pub fn quote(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.reply = Some(text);
        self.chat.selection.clear();
        self.focus_view(window, cx);
        cx.notify();
    }

    fn reply_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            self.quote(text, window, cx);
        }
    }

    pub fn reply_to(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.chat.selection.ordered().filter(|(from, to)| from.message == index && to.message == index);
        let text = match inside {
            Some(_) => self.selected_text(),
            None => self.chat.messages.get(index).map(|message| message.text.clone()),
        };
        if let Some(text) = text {
            self.quote(text, window, cx);
        }
    }

    pub fn scan_links(&mut self, cx: &mut Context<Self>) {
        let from = self.chat.scanned.saturating_sub(1);
        self.chat.scanned = self.chat.messages.len();
        let project = self.project.to_string_lossy().into_owned() + "/";
        let mut texts: Vec<String> = self.chat.outgoing.iter().map(|sent| sent.text.clone()).collect();
        let mut named: Vec<String> = Vec::new();
        for message in self.chat.messages.iter().skip(from) {
            match &message.call {
                Some(call) => {
                    texts.extend([call.detail.clone(), call.detail.replace(&project, "")]);
                    let said = call.acts.iter().filter_map(|act| act.text.as_deref()).flat_map(str::lines);
                    texts.extend(said.map(|line| marks(line).0));
                }
                None => {
                    texts.extend(
                        crate::chat_text::shown(message, &Default::default()).into_iter().map(|(_, text, _)| text),
                    );
                    if message.role != Role::User {
                        named.extend(message.text.lines().flat_map(crate::chat_text::files_named));
                    }
                }
            }
        }
        self.look_up(texts, named, cx);
    }

    fn look_up(&mut self, mut texts: Vec<String>, mut named: Vec<String>, cx: &mut Context<Self>) {
        texts.retain(|text| has_target(text) && self.chat.checked.insert(text.clone()));
        named.retain(|url| self.chat.checked.insert(url.clone()));
        self.resolve(texts, named, cx);
    }

    fn resolve(&mut self, texts: Vec<String>, named: Vec<String>, cx: &mut Context<Self>) {
        if texts.is_empty() && named.is_empty() {
            return;
        }
        if let Some(remote) = self.remote.clone() {
            let root = PathBuf::from(&remote.root);
            let Some(files) = crate::uplink::remote_actions::project_files(remote.key, &root, cx) else {
                for text in texts.iter().chain(&named) {
                    self.chat.checked.remove(text);
                }
                return;
            };
            let cwd = remote.cwd.map_or_else(|| root.clone(), PathBuf::from);
            let kind = |path: &std::path::Path| {
                let kept = || crate::kept::split(&path.to_string_lossy()).map(|_| links::Kind::File);
                links::listed(&root, &files, path).or_else(kept)
            };
            let found = crate::chat_text::known(&texts, &named, &[(cwd, root.clone())], &kind);
            self.know(found, cx);
            return;
        }
        let mut places = vec![(self.working_dir().to_path_buf(), self.project.clone())];
        places.extend(self.chat.roots.iter().map(|root| (root.clone(), root.clone())));
        cx.spawn(async move |session, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let disk = links::Disk::default();
                    crate::chat_text::known(&texts, &named, &places, &|path| disk.kind(path))
                })
                .await;
            let _ = session.update(cx, |session, cx| session.know(found, cx));
        })
        .detach();
    }

    fn know(&mut self, found: Vec<(String, Target)>, cx: &mut Context<Self>) {
        if found.is_empty() {
            return;
        }
        let mut links = (*self.chat.links).clone();
        links.extend(found);
        self.chat.links = std::rc::Rc::new(links);
        self.composer_changed(cx);
        cx.notify();
    }

    fn set_completion(&mut self, completion: Option<crate::chat_complete::Completion>, cx: &mut Context<Self>) {
        let menu = completion.is_some();
        self.chat.completion = completion;
        if let Some(composer) = self.chat.composer.clone() {
            composer.update(cx, |composer, _| composer.menu = menu);
        }
        cx.notify();
    }

    fn input_box(&self, lines: &[String]) -> Option<(usize, usize)> {
        if !self.agent().is_some_and(|agent| agent.input_frame) {
            return crate::strip::input_rows(lines);
        }
        crate::strip::frame(lines).filter(|(top, bottom)| !crate::strip::dialog(lines, *top, *bottom))
    }

    pub fn asked(&self, lines: &[String]) -> Option<(usize, usize)> {
        if crate::strip::limit_wait(lines).is_some() {
            return None;
        }
        if self.is_running()
            && self.is_codex()
            && let Some(top) = lines
                .iter()
                .rposition(|line| codex::status_panel(line) || codex::resume_panel(line) || codex::locked_panel(line))
        {
            return Some((top, lines.iter().rposition(|line| !line.trim().is_empty()).unwrap_or(top)));
        }
        if self.agent().is_some_and(|agent| agent.input_frame) {
            return crate::strip::frame(lines)
                .filter(|(top, bottom)| self.is_running() && crate::strip::dialog(lines, *top, *bottom));
        }
        let cursor = self
            .terminal
            .mode()
            .contains(TermMode::SHOW_CURSOR)
            .then(|| self.terminal.cursor_line().line.0)
            .and_then(|line| usize::try_from(line).ok());
        let found = self.is_running().then(|| crate::strip::strip(lines, cursor)).flatten().filter(|(top, last)| {
            crate::strip::dialog(lines, *top, *last) || self.is_codex() && codex::async_question(&lines[*last])
        });
        match found {
            Some((top, last)) if self.is_codex() => Some((codex::dialog_top(lines, top, last), last)),
            found => found,
        }
    }

    fn settle_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.peek != Peek::Off || !self.agent().is_some_and(|agent| agent.kind == crate::agents::AgentKind::Agy)
        {
            return;
        }
        let now = crate::terminal::now_ms();
        let idle = self.activity == Activity::Idle;
        let done = |sent: &Sent, kind: Command, wait: u64| {
            !sent.held && command(&sent.text) == Some(kind) && now >= sent.at + wait
        };
        let shell = self.chat.outgoing.iter().any(|sent| done(sent, Command::Shell, 1200));
        let before = self.chat.outgoing.len();
        self.chat
            .outgoing
            .retain(|sent| !done(sent, Command::Shell, 1200) && !(idle && done(sent, Command::Slash, 3000)));
        if self.chat.outgoing.len() == before {
            return;
        }
        self.chat.relist(self.chat.rows.len());
        if shell && self.chat.shown {
            self.chat.shown = false;
            cx.defer_in(window, |session, window, cx| session.focus_view(window, cx));
        }
        cx.notify();
    }

    fn settle_pi_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.agent().is_some_and(|agent| agent.kind == crate::agents::AgentKind::Pi) || self.remote.is_some() {
            return;
        }
        let open = self.chat.shown && self.asked(&self.terminal.screen_lines()).is_some();
        if std::mem::replace(&mut self.chat.dialog, open) && !open && self.chat.shown {
            self.take_restored(cx);
        }
    }

    pub fn follow_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle_commands(window, cx);
        self.settle_pi_dialog(cx);
        if std::mem::take(&mut self.chat.printed) && self.chat.shown {
            self.chat.shown = false;
            cx.defer_in(window, |session, window, cx| session.focus_view(window, cx));
            cx.notify();
        }
        let now = crate::terminal::now_ms();
        let slash = self.chat.outgoing.iter().any(|sent| sent.is_slash() && now.saturating_sub(sent.at) < 10000);
        let waiting = self.activity == Activity::Waiting;
        let is_codex = self.is_codex();
        let watch = self.chat.peek != Peek::Off || (self.chat.shown && (slash || waiting || is_codex));
        let screen = self.agent().is_some_and(|agent| agent.screen_menu) || is_codex;
        if !watch || !self.is_running() || !screen {
            return;
        }
        let lines = self.terminal.screen_lines();
        if self.remote.is_some() && lines.iter().all(|line| line.trim().is_empty()) {
            return;
        }
        let peek = self.chat.peek;
        let resume = is_codex && lines.iter().any(|line| codex::resume_panel(line));
        if is_codex && peek == Peek::Off && !resume {
            return;
        }
        if peek == Peek::Off && crate::strip::limit_wait(&lines).is_some() {
            return;
        }
        if (is_codex && !resume) || (!is_codex && self.input_box(&lines).is_some()) {
            if peek == Peek::Off {
                return;
            }
            self.chat.peek = Peek::Off;
            self.chat.outgoing.retain(|sent| sent.held || !sent.is_slash());
            let count = self.chat.rows.len() + self.chat.outgoing.len();
            self.chat.relist(count);
            if peek == Peek::Declined {
                cx.notify();
                return;
            }
            self.chat.shown = true;
            self.take_restored(cx);
        } else if peek == Peek::Off && (resume || slash || self.asked(&lines).is_none()) {
            self.chat.peek = Peek::Terminal;
            self.chat.shown = false;
        } else {
            return;
        }
        cx.defer_in(window, |session, window, cx| session.focus_view(window, cx));
        cx.notify();
    }

    fn take_restored(&mut self, cx: &mut Context<Self>) {
        if self.remote.is_some() {
            return;
        }
        cx.spawn(async move |session, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
            let _ = session.update(cx, |session, cx| {
                let lines = session.terminal.screen_lines();
                let Some((top, bottom)) = session.input_box(&lines).filter(|_| session.chat.mirror.is_none()) else {
                    return;
                };
                let rows = &lines[top + 1..bottom];
                let Some(text) = restored(rows, &session.chat.messages, session.task.as_deref()) else { return };
                let sent = [Sent::new(&text)];
                session.clear_prompt(&sent);
                session.take_back(sent.into(), cx);
            });
        })
        .detach();
    }

    pub fn agent(&self) -> Option<&'static crate::agent_kind::Agent> {
        let running = self.running_agent.as_deref().and_then(crate::agents::AgentKind::from_executable);
        running.or(self.agent).map(crate::agents::AgentKind::agent)
    }

    pub fn codex_asks(&self, lines: &[String]) -> bool {
        self.is_codex()
            && !codex::nudges(lines)
            && (codex::pending_questions(lines).is_some() || codex::confirms(lines) && self.asked(lines).is_some())
    }

    pub fn codex_nudges(&self, lines: &[String]) -> bool {
        self.is_codex() && codex::nudges(lines)
    }

    pub fn agy_asks(&self, lines: &[String]) -> bool {
        self.agent().is_some_and(|agent| agent.kind == crate::agents::AgentKind::Agy) && self.asked(lines).is_some()
    }

    pub fn pi_asks(&self, lines: &[String]) -> bool {
        self.agent().is_some_and(|agent| agent.kind == crate::agents::AgentKind::Pi)
            && self.chat.messages.last().and_then(|last| last.call.as_ref()).is_some_and(|call| call.done < call.count)
            && self.asked(lines).is_some()
    }

    fn is_codex(&self) -> bool {
        self.agent().is_some_and(|agent| agent.format == Some(crate::transcript::Format::Codex))
    }

    pub fn follow_codex_output(&mut self, cx: &mut Context<Self>) {
        if !self.is_codex() {
            return;
        }
        let screen = self.terminal.screen_lines();
        if codex::pending_questions(&screen).is_some() {
            if self.chat.shown && !self.chat.codex_question_opened && self.remote.is_none() {
                self.chat.codex_question_opened = true;
                self.terminal.write(b"\x1b[1;2D");
            }
        } else {
            self.chat.codex_question_opened = screen.iter().any(|line| codex::async_question(line));
        }
        if !self.chat.outgoing.iter().any(|sent| sent.codex.is_some()) {
            return;
        }
        let recovered = self.chat.shown.then(|| self.chat.recover_codex_draft(&screen)).flatten();
        let (changed, mut unsent) = self.chat.codex_screen(screen);
        unsent.extend(recovered);
        if !unsent.is_empty() {
            if let Some(draft) = codex::draft(&self.chat.codex_screen)
                && unsent.iter().any(|sent| squash(&sent.typed()) == draft)
            {
                self.clear_prompt(&unsent);
            }
            self.take_back(unsent, cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub fn finish_codex_delivery(&mut self, code: Option<u32>, cx: &mut Context<Self>) {
        if !self.is_codex() {
            return;
        }
        self.follow_codex_output(cx);
        let path = self.agent_info.as_ref().and_then(|info| info.transcript.clone());
        if path.is_none() && self.chat.outgoing.is_empty() {
            return;
        }
        cx.spawn(async move |session, cx| {
            let transcript = cx
                .background_executor()
                .spawn(async move {
                    let path = path?;
                    let length = std::fs::metadata(&path).ok()?.len();
                    Some((length, crate::messages::read(&path, crate::transcript::Format::Codex)))
                })
                .await;
            let _ = session.update(cx, |session, cx| {
                if let Some((length, messages)) = transcript {
                    session.chat.update(length, messages);
                    session.scan_links(cx);
                }
                let mut unsent = std::mem::take(&mut session.chat.outgoing);
                if code == Some(0)
                    && let Some(index) = unsent.iter().position(|sent| matches!(sent.text.as_str(), "/quit" | "/exit"))
                {
                    unsent.remove(index);
                }
                let (mut kept, unsent): (Vec<_>, Vec<_>) = unsent.into_iter().partition(|sent| {
                    sent.codex.as_ref().is_some_and(|codex| {
                        codex.dispatch.get() != Dispatch::Sending
                            && (!codex.queued || command(&sent.text) == Some(Command::Slash))
                    })
                });
                for codex in kept.iter_mut().filter_map(|sent| sent.codex.as_mut()) {
                    codex.queued = false;
                }
                session.chat.outgoing = kept;
                session.chat.relist(session.chat.rows.len());
                if !unsent.is_empty() {
                    session.take_back(unsent, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn complete(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.chat.composer.clone() else { return };
        let (text, cursor) = {
            let composer = composer.read(cx);
            (composer.text.clone(), composer.cursor_offset())
        };
        let found =
            crate::chat_complete::token(&text, cursor).map(|(start, file, query)| (start, file, query.to_string()));
        if found.as_ref().map(|(start, ..)| *start) != self.chat.dismissed {
            self.chat.dismissed = None;
        }
        let Some((start, file, query)) = found.filter(|(start, ..)| self.chat.dismissed != Some(*start)) else {
            self.mirror_query(None);
            self.chat.files = None;
            if self.chat.completion.is_some() {
                self.set_completion(None, cx);
            }
            return;
        };
        let items = if file {
            match self.chat.files.clone() {
                Some(files) => crate::chat_complete::files(&query, &files),
                None => {
                    self.load_files(cx);
                    Vec::new()
                }
            }
        } else {
            let skills: Vec<(String, String)> = self
                .agent_info
                .iter()
                .flat_map(|info| info.skills.iter().map(|entry| (entry.name.clone(), entry.description.clone())))
                .collect();
            let typed = self.agent().is_some_and(|agent| agent.screen_menu)
                && self.is_running()
                && self.input_box(&self.terminal.screen_lines()).is_some();
            self.mirror_query(typed.then(|| query.clone()));
            let shown = self.chat.menu.as_ref().filter(|(known, _)| *known == query).map(|(_, items)| items.clone());
            crate::chat_complete::commands(&query, self.agent(), &skills, shown.unwrap_or_default())
        };
        let selected = match &self.chat.completion {
            Some(previous) if previous.start == start => previous.selected.min(items.len().saturating_sub(1)),
            _ => 0,
        };
        let completion = (!items.is_empty()).then_some(crate::chat_complete::Completion {
            start,
            end: cursor,
            file,
            items,
            selected,
        });
        self.set_completion(completion, cx);
    }

    pub fn stop_mirroring(&mut self) {
        if self.chat.mirror.take().is_some() {
            self.terminal.write(&[5, 21]);
        }
    }

    fn mirror_query(&mut self, query: Option<String>) {
        if self.chat.mirror == query || self.chat.tasks.busy() || self.typing.busy() {
            return;
        }
        let mut bytes = vec![5, 21];
        if let Some(query) = &query {
            bytes.extend(format!("/{query}").bytes());
        }
        self.terminal.write(&bytes);
        self.chat.mirror = query;
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        if self.chat.loading_files {
            return;
        }
        if let Some(remote) = self.remote.clone() {
            let root = std::path::Path::new(&remote.root);
            if let Some(files) = crate::uplink::remote_actions::project_files(remote.key, root, cx) {
                let mut files: Vec<String> = files.iter().filter(|file| !file.ends_with('/')).cloned().collect();
                files.sort();
                self.chat.files = Some(std::rc::Rc::new(files));
                self.complete(cx);
            }
            return;
        }
        self.chat.loading_files = true;
        let root = self.project.clone();
        cx.spawn(async move |session, cx| {
            let files = cx.background_executor().spawn(async move { crate::palettes::list_files(&root) }).await;
            let _ = session.update(cx, |session, cx| {
                session.chat.loading_files = false;
                session.chat.files = Some(std::rc::Rc::new(files));
                session.complete(cx);
            });
        })
        .detach();
    }

    fn accept_completion(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(completion) = self.chat.completion.clone() else { return };
        let Some(item) = completion.items.get(index) else { return };
        let sigil = if completion.file { '@' } else { '/' };
        let text = format!("{sigil}{} ", item.text);
        self.set_completion(None, cx);
        if let Some(composer) = self.chat.composer.clone() {
            composer.update(cx, |composer, cx| composer.splice(completion.start..completion.end, &text, cx));
        }
    }

    pub fn say(&mut self, text: &str, cx: &mut Context<Self>) {
        let sent = Sent::new(text);
        match &self.remote {
            Some(remote) if !remote.control => {}
            Some(_) => self.send_remote(sent, Vec::new(), cx),
            None => self.send(sent, cx),
        }
    }

    fn send_remote(&mut self, mut sent: Sent, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        sent.after = Some(self.chat.messages.len());
        let stopped = self.nucleus && !self.is_running();
        if sent.images.is_empty() && files.is_empty() && !stopped {
            self.send(sent, cx);
            return;
        }
        let own = cx.entity();
        cx.defer(move |cx| send_files(own, sent, files, cx));
    }

    fn show_upload(&mut self, sent: &Sent, files: &[PathBuf], cx: &mut Context<Self>) {
        let names = sent.images.iter().chain(files).filter_map(|file| file.file_name());
        let names = names.map(|name| name.to_string_lossy());
        let names = names.collect::<Vec<_>>().join(" ");
        let text = [sent.text.as_str(), names.as_str()].into_iter().filter(|part| !part.is_empty());
        let text = text.collect::<Vec<_>>().join("\n\n");
        self.chat.outgoing.push(Sent {
            text,
            images: Vec::new(),
            now: true,
            held: true,
            uploading: true,
            ..sent.clone()
        });
        self.chat.relist(self.chat.rows.len());
        cx.notify();
    }

    fn end_upload(&mut self, at: u64, cx: &mut Context<Self>) {
        self.chat.outgoing.retain(|sent| !sent.uploading || sent.at != at);
        self.chat.relist(self.chat.rows.len());
        cx.notify();
    }

    fn send(&mut self, sent: Sent, cx: &mut Context<Self>) {
        if self.holds_own() && !sent.is_command() {
            self.chat.outgoing.push(Sent { held: true, ..sent });
            self.chat.relist(self.chat.rows.len());
            cx.notify();
        } else {
            self.type_sent(sent, cx);
        }
        self.scan_links(cx);
        cx.defer(|cx| crate::store::store(cx).update(cx, |store, cx| store.schedule_save(cx)));
        crate::uplink::chat::tell_waiting(self, cx);
    }

    fn type_sent(&mut self, mut sent: Sent, cx: &mut Context<Self>) {
        if self.is_codex() {
            self.follow_codex_output(cx);
            self.chat.codex_screen = self.terminal.screen_lines();
            if self.chat.outgoing.is_empty() {
                self.chat.codex_queue = codex::queue(&self.chat.codex_screen).unwrap_or_default();
            }
            self.chat.codex_error = None;
            sent.codex = Some(CodexSubmission::new(self.remote.is_none()));
            sent.at = crate::terminal::now_ms();
            sent.after = Some(self.chat.messages.len());
        }
        self.typed = Some(std::time::Instant::now());
        self.wrote = true;
        if let Some(codex) = &sent.codex {
            let dispatch = codex.dispatch.clone();
            let images: Vec<String> = sent.images.iter().map(|path| shell_word(path)).collect();
            self.type_message_with(
                &images,
                &sent.text,
                move |ok, cx| {
                    dispatch.set(if ok { Dispatch::Unconfirmed } else { Dispatch::Failed });
                    cx.notify();
                },
                cx,
            );
        } else {
            self.type_message(&sent.typed(), cx);
        }
        if !sent.images.is_empty() && sent.pictures.is_empty() {
            let (at, paths) = (sent.at, sent.images.clone());
            cx.spawn(async move |session, cx| {
                let pictures = cx
                    .background_executor()
                    .spawn(async move { paths.iter().filter_map(|path| crate::messages::picture_file(path)).collect() })
                    .await;
                let _ = session.update(cx, |session, cx| {
                    if let Some(sent) = session.chat.outgoing.iter_mut().find(|sent| sent.at == at) {
                        sent.pictures = pictures;
                        let count = session.chat.rows.len() + session.chat.outgoing.len();
                        session.chat.relist(session.chat.rows.len().min(count));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let slash = sent.is_slash();
        let pi = self.agent().is_some_and(|agent| agent.format == Some(crate::transcript::Format::Pi));
        self.chat.outgoing.push(sent);
        let last = self.chat.rows.len() + self.chat.outgoing.len() - 1;
        self.chat.relist(last);
        if let Some(list) = self.chat.list.as_ref().filter(|_| !self.chat.entering.gliding()) {
            self.chat.entering.glide_to_latest(list);
            to_latest(list);
        }
        self.chat.stepped = None;
        cx.notify();
        let printed = pi && pi_prints(&self.chat.outgoing.last().map(Sent::typed).unwrap_or_default());
        if slash && pi {
            cx.spawn(async move |session, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1200)).await;
                let _ = session.update(cx, |session, cx| {
                    let before = session.chat.outgoing.len();
                    session.chat.printed |= printed;
                    session
                        .chat
                        .outgoing
                        .retain(|sent| sent.held || !sent.is_slash() || sent.text.starts_with("/skill:"));
                    if session.chat.outgoing.len() != before {
                        let count = session.chat.rows.len() + session.chat.outgoing.len();
                        session.chat.relist(count);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn recall(&mut self, older: bool, cx: &mut Context<Self>) {
        let sent: Vec<String> = self
            .chat
            .messages
            .iter()
            .filter(|message| message.role == Role::User && !marker(&message.text))
            .map(|message| message.text.clone())
            .chain(self.chat.outgoing.iter().map(|sent| unnoted(&lifted(&sent.text).1)))
            .filter(|text| !text.is_empty())
            .collect();
        let Some(composer) = self.chat.composer.clone() else { return };
        let text = composer.read(cx).text.clone();
        let Some((recall, text)) = recall_step(&sent, self.chat.recall.as_ref(), older, &text) else { return };
        self.chat.recall = recall;
        composer.update(cx, |composer, cx| {
            composer.clear(cx);
            composer.insert(&text, cx);
        });
    }

    pub(crate) fn composer(&mut self, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(composer) = &self.chat.composer {
            return composer.clone();
        }
        let placeholder = if self.nucleus {
            "message the nucleus".to_string()
        } else if self.subagent.is_some() {
            "this goes to the parent agent, which relays it".to_string()
        } else {
            format!("message {}", self.agent_label().unwrap_or("the agent"))
        };
        let draft = self.chat.draft.clone();
        let draft = self.chat.learn(&draft, self.remote.is_none());
        let composer = cx.new(|cx| {
            let mut composer = TextInput::new(&placeholder, cx).multiline();
            composer.insert(&draft, cx);
            composer
        });
        cx.subscribe(&composer, |session, composer, event: &InputEvent, cx| match event {
            InputEvent::Changed => {
                session.chat.touched = Some(std::time::Instant::now());
                let text = composer.read(cx).text.clone();
                let aside = session.chat.recall.as_ref().is_some_and(|(_, draft)| !draft.trim().is_empty());
                if text != session.chat.draft && !aside {
                    if text.is_empty() {
                        session.chat.unsent = None;
                    }
                    session.chat.draft = text;
                    crate::store::store(cx).update(cx, |store, cx| store.schedule_save(cx));
                }
                session.composer_changed(cx);
                session.complete(cx);
                cx.notify();
            }
            InputEvent::Submit | InputEvent::NextField if session.chat.completion.is_some() => {
                let index = session.chat.completion.as_ref().map_or(0, |completion| completion.selected);
                session.accept_completion(index, cx);
            }
            InputEvent::Up | InputEvent::Down if session.chat.completion.is_some() => {
                if let Some(completion) = session.chat.completion.as_mut() {
                    let count = completion.items.len();
                    completion.selected = match event {
                        InputEvent::Up => (completion.selected + count - 1) % count,
                        _ => (completion.selected + 1) % count,
                    };
                }
                cx.notify();
            }
            InputEvent::Cancel if session.chat.completion.is_some() => {
                session.chat.dismissed = session.chat.completion.as_ref().map(|completion| completion.start);
                session.set_completion(None, cx);
            }
            InputEvent::Submit if session.chat_settings(cx).send == ChatSend::ModifierEnter => {
                composer.update(cx, |composer, cx| composer.insert("\n", cx))
            }
            InputEvent::Submit => session.send_chat(cx),
            InputEvent::Cancel if session.activity == Activity::Working && session.chat.limit_wait.is_none() => {
                session.terminal.write(b"\x1b")
            }
            InputEvent::Cancel if session.chat.selection.range.is_some() => {
                session.chat.selection.clear();
                cx.notify();
            }
            InputEvent::Cancel if session.chat.reply.is_some() => {
                session.chat.reply = None;
                cx.notify();
            }
            InputEvent::Up if composer.read(cx).text.trim().is_empty() && session.queue_editable() => {
                session.edit_queued(cx)
            }
            InputEvent::Up => session.recall(true, cx),
            InputEvent::Down => session.recall(false, cx),
            _ => {}
        })
        .detach();
        self.chat.composer = Some(composer.clone());
        self.composer_changed(cx);
        composer
    }
}

pub fn inline(line: &str, theme: &crate::theme::Theme) -> StyledText {
    let (text, spans) = marks(line);
    StyledText::new(text).with_highlights(spans.into_iter().map(|(range, inline)| {
        let style = HighlightStyle {
            font_weight: inline.bold.then_some(FontWeight::BOLD),
            font_style: inline.italic.then_some(gpui::FontStyle::Italic),
            strikethrough: inline
                .strike
                .then_some(gpui::StrikethroughStyle { thickness: px(1.0), color: Some(theme.muted) }),
            color: inline.code.then_some(theme.accent),
            ..Default::default()
        };
        (range, style)
    }))
}

pub use nucli_core::markdown::{alignments, cells};

const CELL_PADDING: f32 = 8.0;
const CELL_WORD: usize = 8;

fn table(rows: &[(usize, Vec<String>)], aligns: &[(bool, bool)], index: usize, paint: &Paint) -> AnyElement {
    let theme = paint.theme;
    let advance = paint.size * 0.6;
    let shown: Vec<Vec<String>> =
        rows.iter().map(|(_, cells)| cells.iter().map(|cell| marks(cell).0).collect()).collect();
    let widest = |column: usize, measure: fn(&str) -> usize| {
        shown.iter().filter_map(|cells| cells.get(column)).map(|text| measure(text)).max().unwrap_or(0).max(1)
    };
    let widths: Vec<(f32, f32)> = (0..aligns.len())
        .map(|column| {
            let natural = widest(column, |text| text.chars().count());
            let word =
                widest(column, |text| text.split_whitespace().map(|word| word.chars().count()).max().unwrap_or(0));
            let pixels = |chars: usize| (chars + 1) as f32 * advance + CELL_PADDING * 2.0;
            (pixels(natural), pixels(word.min(CELL_WORD).min(natural)))
        })
        .collect();
    let body = rows.iter().enumerate().map(|(row, (line, cells))| {
        div()
            .flex()
            .w_full()
            .when(row == 0, |this| this.font_weight(FontWeight::BOLD))
            .when(row > 0, |this| this.border_t_1().border_color(theme.border))
            .children(widths.iter().zip(aligns).enumerate().map(|(column, (&(natural, least), &(left, right)))| {
                let text = cells.get(column).filter(|text| !text.is_empty()).map_or(" ", String::as_str);
                div()
                    .flex_basis(px(natural))
                    .flex_grow(0.0)
                    .flex_shrink(1.0)
                    .min_w(px(least))
                    .px(px(CELL_PADDING))
                    .flex()
                    .when(column > 0, |this| this.border_l_1().border_color(theme.border))
                    .when(left && right, |this| this.justify_center())
                    .when(right && !left, |this| this.justify_end())
                    .child(div().min_w_0().child(run(text, Some((index, *line, column)), true, paint)))
            }))
    });
    div()
        .pt(px(2.0))
        .pb(px(2.0))
        .flex()
        .child(div().flex().flex_col().min_w_0().max_w_full().border_1().border_color(theme.border).children(body))
        .into_any_element()
}

pub(crate) use nucli_core::viz::{assistant_visual, closing_fence, fence};

fn fence_end(lines: &[&str], start: usize, marker: char, length: usize) -> usize {
    lines[start..].iter().position(|line| closing_fence(line, marker, length)).map_or(lines.len(), |end| start + end)
}

fn fence_body<'a>(text: &'a str, lines: &[&str], start: usize, end: usize) -> &'a str {
    let offset = |index: usize| lines.get(index).map_or(text.len(), |line| line.as_ptr().addr() - text.as_ptr().addr());
    &text[offset(start)..offset(end)]
}

fn markdown(text: &str, index: usize, offset: usize, paint: &Paint, visuals: bool, source: Option<bool>) -> gpui::Div {
    let theme = paint.theme;
    let show_source = source.unwrap_or(false) || !paint.query.is_empty();
    let mut column = div().flex().flex_col();
    let lines: Vec<&str> = text.lines().collect();
    let mut at = 0;
    let mut visual_count = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        let key = Some((index, offset + at - 1, 0));
        if line.trim_start().starts_with('|')
            && let Some(aligns) = lines.get(at).and_then(|next| alignments(next))
        {
            let mut rows = vec![(offset + at - 1, cells(line))];
            at += 1;
            while let Some(row) = lines.get(at).filter(|row| row.trim_start().starts_with('|')) {
                rows.push((offset + at, cells(row)));
                at += 1;
            }
            column = column.child(table(&rows, &aligns, index, paint));
            continue;
        }
        if let Some((marker, length, language)) = fence(line) {
            let start = at;
            let indent = line.len() - line.trim_start().len();
            at = fence_end(&lines, start, marker, length);
            let raw_source = (nucli_core::viz::is_visual(line)).then(|| fence_body(text, &lines, start, at));
            let visual = visuals
                .then(|| assistant_visual(line, raw_source.unwrap_or_default(), lines.get(at).copied(), visual_count))
                .flatten();
            visual_count += usize::from(visual.is_some());
            let toggle = (visual.is_some() && source.is_some() && paint.query.is_empty()).then(|| {
                let session = paint.session.clone();
                div()
                    .id(SharedString::from(format!("viz-toggle-{index}-{start}")))
                    .hover(|style| style.text_color(theme.accent))
                    .cursor_pointer()
                    .map(|toggle| match show_source {
                        true => toggle.child("show preview"),
                        false => toggle.child(icons::CODE).tooltip(ui::tooltip("Show source")),
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        let _ = session.update(cx, |session, cx| {
                            session.chat.toggle_message(index);
                            cx.notify();
                        });
                    })
            });
            let has_preview = visual.is_some();
            if !show_source && let Some(visual) = visual {
                let source = raw_source.unwrap_or_default().to_string();
                let group = SharedString::from(format!("viz-group-{index}-{start}"));
                if matches!(visual, nucli_core::viz::Viz::Media { .. }) {
                    column = column.child(viz::render(visual, theme, format!("viz-{index}-{start}"), index, paint));
                    at += 1;
                    continue;
                }
                let buttons = div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .flex()
                    .gap(px(8.))
                    .px(px(6.))
                    .bg(theme.surface)
                    .text_color(theme.muted)
                    .invisible()
                    .group_hover(group.clone(), |style| style.visible())
                    .children(toggle)
                    .child(
                        div()
                            .id(SharedString::from(format!("viz-copy-{index}-{start}")))
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme.accent))
                            .child(icons::COPY)
                            .tooltip(ui::tooltip("Copy source"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(source.clone()))),
                    );
                column = column.child(
                    div()
                        .group(group)
                        .relative()
                        .child(viz::render(visual, theme, format!("viz-{index}-{start}"), index, paint))
                        .child(buttons),
                );
                at += 1;
                continue;
            }
            let rows: Vec<&str> = lines[start..at].iter().map(|line| crate::chat_text::dedent(line, indent)).collect();
            let code: String = raw_source.map_or_else(|| rows.join("\n"), str::to_string);
            let shell = matches!(
                language.trim().to_lowercase().as_str(),
                "bash" | "sh" | "shell" | "zsh" | "fish" | "console" | "powershell" | "pwsh" | "ps1" | "cmd" | "bat"
            );
            let run = shell.then(|| {
                let (session, command) = (paint.session.clone(), code.trim().to_string());
                div()
                    .id(SharedString::from(format!("chat-code-run-{index}-{start}")))
                    .hover(|style| style.text_color(theme.accent))
                    .child(format!("{} run", icons::RUN))
                    .tooltip(ui::tooltip(if command.contains('\n') {
                        "Paste into the project's terminal"
                    } else {
                        "Run in the project's terminal"
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        let _ = session.update(cx, |_, cx| cx.emit(crate::session::SessionEvent::Run(command.clone())));
                    })
            });
            let syntax = crate::chat_text::code_tokens(language, &rows, paint);
            let body = (start..at).map(|row| {
                let tokens = syntax.as_ref().and_then(|syntax| syntax.get(row - start)).map_or(&[][..], Vec::as_slice);
                div().min_h(px(4.0)).child(crate::chat_text::colored(
                    rows[row - start],
                    Some((index, offset + row, 0)),
                    false,
                    tokens,
                    paint,
                ))
            });
            column = column.child(
                div()
                    .my(px(4.0))
                    .ml(px(indent as f32 * 8.0))
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .px(px(8.0))
                            .text_color(theme.faint)
                            .border_b_1()
                            .border_color(theme.border)
                            .gap(px(8.0))
                            .child(
                                if visuals && nucli_core::viz::is_visual(line) {
                                    if has_preview { "viz source" } else { "viz source (preview unavailable)" }
                                } else if language.trim().is_empty() {
                                    "code"
                                } else {
                                    language.trim()
                                }
                                .to_string(),
                            )
                            .child(div().flex_1())
                            .children(run)
                            .children(toggle)
                            .child(
                                div()
                                    .id(SharedString::from(format!("chat-code-{index}-{start}")))
                                    .hover(|style| style.text_color(theme.accent))
                                    .child(format!("{} copy", icons::COPY))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(code.clone()))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .text_color(if syntax.is_some() { theme.text } else { theme.muted })
                            .children(body),
                    ),
            );
            at += 1;
            continue;
        }
        column = column.child(if line.trim().is_empty() {
            div().h(px(6.0))
        } else {
            match crate::chat_text::block(line) {
                crate::chat_text::Block::Heading(heading) => {
                    div().pt(px(4.0)).font_weight(FontWeight::BOLD).child(run(heading, key, true, paint))
                }
                crate::chat_text::Block::Item(depth, marker, item) => div()
                    .flex()
                    .gap(px(6.0))
                    .pl(px(depth as f32 * 8.0))
                    .child(div().flex_none().min_w(px(10.0)).text_color(theme.faint).child(marker.to_string()))
                    .child(div().flex_1().min_w_0().child(run(item, key, true, paint))),
                crate::chat_text::Block::Quote(text) => quote_line(run(text, key, true, paint), theme),
                crate::chat_text::Block::Rule => div().py(px(8.0)).child(div().h(px(1.0)).bg(theme.border)),
                crate::chat_text::Block::Text(text) => div().child(run(text, key, true, paint)),
            }
        });
    }
    column
}

fn quote_line(content: AnyElement, theme: &crate::theme::Theme) -> gpui::Div {
    div()
        .min_h(px(4.0))
        .border_l_2()
        .border_color(theme.accent.opacity(0.5))
        .pl(px(8.0))
        .text_color(theme.muted)
        .child(content)
}

pub struct Look<'a> {
    pub theme: &'a crate::theme::Theme,
    pub project: String,
    pub live: usize,
    pub queue: bool,
    pub pending_label: Option<&'static str>,
    pub last: usize,
    pub opened: &'a HashSet<usize>,
    pub folded: &'a HashSet<usize>,
    pub edits: &'a std::collections::HashMap<usize, Edits>,
    pub subagents: &'a [crate::claude::Subagent],
    pub replies: bool,
    pub(crate) reacts: bool,
    pub(crate) marks: &'a Marks,
    pub(crate) entering: &'a enter::Entering,
    pub(crate) known: &'a act_view::Known,
    pub options: ChatSettings,
    pub paint: Paint<'a>,
}

fn outcome(text: String, color: gpui::Hsla) -> gpui::Div {
    div()
        .flex()
        .gap(act_view::ICON_GAP)
        .text_color(color)
        .child(act_view::Mark("└", color))
        .child(div().flex_1().min_w_0().truncate().child(text))
}

fn subagent_step(call: &Call, look: &Look) -> Option<String> {
    if !matches!(call.name.as_str(), "Agent" | "Task" | "invoke_subagent") {
        return None;
    }
    let subagent = look.subagents.iter().find(|subagent| subagent.description == call.detail)?;
    Some(subagent.latest.as_deref()?.replace(&look.project, ""))
}

const LONG: u64 = 3;

fn running_for(at: Option<std::time::SystemTime>, theme: &crate::theme::Theme) -> Option<gpui::Div> {
    let seconds = at?.elapsed().ok()?.as_secs();
    (seconds >= LONG).then(|| div().flex_none().text_color(theme.faint).child(nucli_core::chips::duration(seconds)))
}

fn counts(added: usize, removed: usize, theme: &crate::theme::Theme) -> Option<gpui::Div> {
    (added + removed > 0).then(|| {
        div()
            .flex_none()
            .flex()
            .gap(px(6.0))
            .child(div().text_color(theme.green).child(format!("+{added}")))
            .child(div().text_color(theme.red).child(format!("-{removed}")))
    })
}

fn call_file(call: &Call, look: &Look) -> Option<(PathBuf, Option<usize>)> {
    match look.paint.links.get(call.detail.as_str()) {
        Some(Target::File(path, line)) => Some((path.clone(), *line)),
        _ => None,
    }
}

fn chevron(open: bool, color: gpui::Hsla) -> gpui::Div {
    div().flex_none().text_color(color).child(if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT })
}

fn title(call: &Call, index: usize, whole: bool, look: &Look) -> gpui::Div {
    let file = call_file(call, look);
    let detail = match &file {
        Some((path, _)) => crate::chat_text::file_label(&call.detail, path),
        None => call.detail.replace(&look.project, ""),
    };
    div().flex().child(div().flex_none().font_weight(FontWeight::BOLD).child(call.name.clone())).when(
        !detail.is_empty(),
        |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("chat-call-detail-{}", call.detail)))
                    .min_w_0()
                    .when(!whole, |this| this.truncate())
                    .text_color(look.theme.muted)
                    .child(format!("({detail})"))
                    .when_some(file.zip(look.paint.hover), |this, ((path, line), card)| {
                        let build = crate::chat_preview::on_file(&look.paint.session, path, line, false);
                        let key = SharedString::from(format!("call-{index}"));
                        this.relative().child(hover_card::area(card, Spot { key, build }))
                    }),
            )
        },
    )
}

const IMAGE_WIDTH: f32 = 240.0;
const IMAGE_HEIGHT: f32 = 160.0;

fn pictures(message: &Message, index: usize, look: &Look) -> Option<gpui::Div> {
    let theme = look.theme;
    (!message.images.is_empty()).then(|| {
        div().flex().flex_wrap().gap(px(6.0)).children(message.images.iter().enumerate().map(|(at, picture)| {
            let (session, image) = (look.paint.session.clone(), picture.image.clone());
            let key = SharedString::from(format!("chat-image-{index}-{at}"));
            let build = crate::chat_preview::on_picture(&session, picture.clone());
            let (width, height) = thumbnail(picture.width, picture.height);
            div()
                .id(key.clone())
                .relative()
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(|style| style.border_color(theme.accent))
                .child(img(thumbs::picture(image.clone(), width, height)).w(px(width)).h(px(height)))
                .children(look.paint.hover.map(|card| hover_card::area(card, Spot { key, build })))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    let _ = session.update(cx, |session, cx| session.open_image(image.clone(), cx));
                })
        }))
    })
}

fn thumbnail(width: u32, height: u32) -> (f32, f32) {
    if width == 0 || height == 0 {
        return (IMAGE_WIDTH, IMAGE_HEIGHT);
    }
    let scale = (IMAGE_WIDTH / width as f32).min(IMAGE_HEIGHT / height as f32).min(1.0);
    ((width as f32 * scale).round(), (height as f32 * scale).round())
}

fn diff_lines(lines: &[String], path: &str, paint: &crate::chat_text::Paint) -> Vec<gpui::Div> {
    let theme = paint.theme;
    let code: Vec<String> = lines.iter().map(|line| line.get(1..).unwrap_or_default().replace('\t', "    ")).collect();
    let rows: Vec<&str> = code.iter().map(String::as_str).collect();
    let syntax = std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .and_then(|extension| crate::chat_text::code_tokens(extension, &rows, paint));
    lines
        .iter()
        .zip(&rows)
        .enumerate()
        .map(|(row, (line, text))| {
            let (marker, color, tint) = match line.chars().next() {
                Some('+') => ("+", theme.green, Some(theme.green.opacity(0.12))),
                Some('-') => ("-", theme.red, Some(theme.red.opacity(0.12))),
                _ => (" ", theme.muted, None),
            };
            let line = div().px(px(6.0)).whitespace_nowrap().truncate().when_some(tint, |this, tint| this.bg(tint));
            match syntax.as_ref().and_then(|syntax| syntax.get(row)) {
                Some(tokens) => line
                    .flex()
                    .text_color(theme.text)
                    .child(div().flex_none().text_color(color).child(marker))
                    .child(crate::chat_text::colored(text, None, false, tokens, paint)),
                None => line.text_color(color).child(format!("{marker}{text}")),
            }
        })
        .collect()
}

fn pane(id: String, label: &'static str, text: Arc<str>, theme: &crate::theme::Theme) -> gpui::Div {
    let copy = plain(&text);
    div()
        .flex()
        .flex_col()
        .mt(px(4.0))
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .text_color(theme.faint)
                .child(label)
                .child(match text.lines().count() {
                    1 => "1 line".into(),
                    count => format!("{count} lines"),
                })
                .child(div().flex_1())
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-copy")))
                        .hover(|style| style.text_color(theme.accent))
                        .child(format!("{} copy", icons::COPY))
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))),
                ),
        )
        .child(
            div()
                .id(SharedString::from(id))
                .max_h(px(360.0))
                .overflow_y_scroll()
                .px(px(8.0))
                .py(px(4.0))
                .bg(theme.background)
                .text_color(theme.muted)
                .child(if text.contains('\x1b') {
                    ansi(&text.replace('\t', "    "), theme)
                } else {
                    div().child(SharedString::from(text.replace('\t', "    "))).into_any_element()
                }),
        )
}

fn cut_short(call: &Call) -> bool {
    let input = &call.input;
    let only = input.lines().count() == 3 && input.ends_with(&format!("\"{}\"\n}}", call.detail));
    !only && (input.contains('\n') || input.chars().count() > call.detail.chars().count() + 2)
}

fn call(message: &Message, index: usize, row: usize, alone: Option<(usize, bool)>, look: &Look) -> AnyElement {
    let theme = look.theme;
    let call = message.call.clone().unwrap_or_default();
    if !call.acts.is_empty() {
        let rows = act_view::rows(&[(index, &call)], look);
        return div().w_full().px(EDGE - TOOL_PAD).children(rows).into_any_element();
    }
    let running = call.done < call.count && index >= look.live;
    let open = look.opened.contains(&index);
    let folded = !open && alone.is_some_and(|(_, unfolded)| !unfolded);
    let (bullet, color) = match () {
        _ if call.failed => ("●", theme.red),
        _ if running => (spinner::MARK, theme.accent),
        _ if call.result.is_some() => ("●", theme.green),
        _ => ("●", theme.faint),
    };
    let file = call_file(&call, look);
    let told_by_diff = !call.diff.is_empty() && !call.failed;
    let files = call.input.matches(" File: ").count();
    let input = if told_by_diff { call.name == "apply_patch" && files > 1 } else { cut_short(&call) };
    let output = !told_by_diff && !call.output.is_empty();
    let more = alone.is_some() || input || output || call.diff.len() > look.options.diff_lines as usize;
    let whole = open || !more;
    let session = look.paint.session.clone();
    let group = SharedString::from(format!("chat-call-group-{index}"));
    let open_file = file.map(|(path, line)| {
        let session = look.paint.session.clone();
        div()
            .id(SharedString::from(format!("chat-call-open-{index}")))
            .flex_none()
            .invisible()
            .group_hover(group.clone(), |style| style.visible())
            .text_color(theme.faint)
            .hover(|style| style.text_color(theme.accent))
            .child(format!("{} open", icons::OPEN))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let _ = session.update(cx, |_, cx| {
                    cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), line));
                });
            })
    });
    let header = div()
        .id(SharedString::from(format!("chat-call-{index}")))
        .group(group)
        .flex()
        .gap(px(8.0))
        .when(alone.is_some(), |this| this.min_w_0().px(TOOL_PAD))
        .when(more, |this| {
            this.hover(|style| style.bg(theme.hover)).on_click(move |_, _, cx| {
                let _ = session.update(cx, |session, cx| {
                    match alone {
                        Some((start, unfolded)) => session.chat.toggle_alone(index, start, unfolded, row),
                        None => session.chat.toggle_call(index, row),
                    }
                    cx.notify();
                });
            })
        })
        .child(
            div()
                .flex()
                .min_w_0()
                .gap(act_view::ICON_GAP)
                .child(act_view::Mark(bullet, color))
                .child(title(&call, index, whole, look).min_w_0().when(!whole, |this| this.truncate())),
        )
        .children(counts(call.added, call.removed, theme))
        .when(more, |this| this.child(chevron(open, if alone.is_some() { theme.muted } else { theme.faint })))
        .children(running.then(|| running_for(message.at, theme)).flatten())
        .children(open_file);
    let step = running.then(|| subagent_step(&call, look)).flatten();
    let told = call.result.clone().filter(|_| !folded && !told_by_diff && (!open || call.output.is_empty()));
    let result = told
        .or(step)
        .or((open && call.result.is_none() && call.diff.is_empty())
            .then(|| if running { "no output yet" } else { "no output" }.into()))
        .map(|result| outcome(result, if call.failed { theme.red } else { theme.faint }));
    let shown = if open { call.diff.len() } else { look.options.diff_lines as usize };
    let diff = (!folded && !call.diff.is_empty()).then(|| {
        let hidden = call.diff.len().saturating_sub(shown);
        div()
            .id(SharedString::from(format!("chat-diff-{index}")))
            .ml(act_view::column(look))
            .mt(px(2.0))
            .bg(theme.surface)
            .when(open, |this| this.max_h(px(360.0)).overflow_y_scroll())
            .children(diff_lines(&call.diff[..shown.min(call.diff.len())], &call.detail, &look.paint))
            .when(hidden > 0, |this| {
                let session = look.paint.session.clone();
                this.child(
                    div()
                        .id(SharedString::from(format!("chat-diff-more-{index}")))
                        .px(px(6.0))
                        .text_color(theme.faint)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.accent))
                        .child(format!("… {hidden} more line{}", if hidden == 1 { "" } else { "s" }))
                        .on_click(move |_, _, cx| {
                            let _ = session.update(cx, |session, cx| {
                                session.chat.toggle_call(index, row);
                                cx.notify();
                            });
                        }),
                )
            })
    });
    let panes = open.then(|| {
        crate::motion::born(div(), look.entering.born(enter::Part::Call(index)), crate::motion::BASE, px(0.0))
            .ml(act_view::column(look))
            .flex()
            .flex_col()
            .when(input, |this| this.child(pane(format!("chat-input-{index}"), "input", call.input.clone(), theme)))
            .when(output, |this| this.child(pane(format!("chat-output-{index}"), "output", call.output.clone(), theme)))
    });
    let body = div()
        .children(result)
        .children(
            (!folded)
                .then(|| pictures(message, index, look))
                .flatten()
                .map(|images| images.ml(act_view::column(look)).mt(px(4.0))),
        )
        .children(diff)
        .children(panes);
    match alone {
        Some(_) => div().child(div().flex().child(header)).child(body.px(TOOL_PAD)).into_any_element(),
        None => div().w_full().px(TOOL_PAD).pt(px(4.0)).child(header).child(body).into_any_element(),
    }
}

fn edits(call: &Call) -> bool {
    nucli_core::tools::edits(&call.name, call.server.as_deref())
}

fn edited(messages: &[Message]) -> Edits {
    let mut files = Edits::new();
    for call in messages.iter().filter_map(|message| message.call.as_ref()) {
        if !edits(call) || call.detail.is_empty() || call.failed {
            continue;
        }
        match files.iter_mut().find(|(file, _, _)| *file == call.detail) {
            Some((_, added, removed)) => {
                *added += call.added;
                *removed += call.removed;
            }
            None => files.push((call.detail.clone(), call.added, call.removed)),
        }
    }
    files
}

fn file_diff(messages: &[Message], file: &str) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| message.call.as_ref())
        .filter(|call| call.detail == file && !call.failed && edits(call))
        .map(|call| call.diff.clone())
        .filter(|diff| !diff.is_empty())
        .collect::<Vec<_>>()
        .join(&" ⋯".to_string())
}

fn diff_card(
    session: &Session,
    file: &str,
    title: String,
    peek: &Entity<HoverCard>,
    window: &Window,
    cx: &mut Context<Session>,
) -> gpui::Div {
    let theme = ui::theme(cx);
    let size = crate::settings::here(cx).ui_font_size();
    let lines = file_diff(&session.chat.messages, file);
    let runs = crate::chat_text::Runs::default();
    let tabs = crate::chat_text::Tabs::default();
    let paint = Paint {
        theme: &theme,
        range: None,
        runs: &runs,
        links: &session.chat.links,
        tabs: &tabs,
        size,
        session: cx.entity().downgrade(),
        query: "",
        current: None,
        code: &session.chat.code,
        images: &[],
        hover: None,
    };
    let (path, peek) = (PathBuf::from(file), peek.clone());
    div()
        .font_family(crate::settings::FONT)
        .text_size(px(size))
        .line_height(px((size * 1.5).round()))
        .flex()
        .flex_col()
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .px(px(6.0))
                .border_b_1()
                .border_color(theme.border)
                .child(div().min_w_0().truncate().text_color(theme.muted).child(title))
                .child(div().flex_1())
                .child(
                    div()
                        .id("chat-diff-open")
                        .flex_none()
                        .text_color(theme.faint)
                        .hover(|style| style.text_color(theme.accent))
                        .child(format!("{} open", icons::OPEN))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            peek.update(cx, |peek, cx| peek.close(cx));
                            cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), None))
                        })),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("chat-diff-{file}")))
                .max_h((window.viewport_size().height * 0.5).min(px(400.0)))
                .overflow_y_scroll()
                .py(px(4.0))
                .when(lines.is_empty(), |this| {
                    this.child(div().px(px(6.0)).text_color(theme.faint).child("no diff recorded"))
                })
                .children(diff_lines(&lines, file, &paint)),
        )
}

fn nucleus_tabs(session: &Session, cx: &App) -> crate::chat_text::Tabs {
    let store = crate::store::store(cx).read(cx);
    let Some(workspace) = store.nucleus_of(&session.id).filter(|_| session.nucleus) else { return Default::default() };
    workspace
        .all_projects()
        .flat_map(|project| &project.tabs)
        .filter_map(|id| {
            let short = crate::control::short(crate::uplink::plain_id(id)).to_string();
            store.session(id).map(|tab| (short, tab.clone()))
        })
        .collect()
}

pub(crate) fn transcript(
    messages: &[Message],
    session: gpui::WeakEntity<Session>,
    code: &crate::chat_text::Code,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let runs = crate::chat_text::Runs::default();
    let (opened, folded, edits, links, tabs) = Default::default();
    let mut messages = messages.to_vec();
    messages.iter_mut().for_each(Message::lift);
    let placed = react::place(&crate::messages::turns(&messages));
    let marks = react_view::marks(&placed);
    let look = Look {
        theme: &theme,
        project: String::new(),
        live: usize::MAX,
        queue: false,
        pending_label: None,
        last: usize::MAX,
        opened: &opened,
        folded: &folded,
        edits: &edits,
        subagents: &[],
        entering: &Default::default(),
        known: &Default::default(),
        replies: false,
        reacts: false,
        marks: &marks,
        options: crate::settings::here(cx).chat,
        paint: Paint {
            theme: &theme,
            range: None,
            runs: &runs,
            links: &links,
            tabs: &tabs,
            size: crate::settings::here(cx).ui_font_size(),
            session,
            query: "",
            current: None,
            code,
            images: &[],
            hover: None,
        },
    };
    let shown = messages.iter().enumerate().filter(|(index, _)| !placed.hidden.contains(index));
    shown.map(|(index, message)| bubble(message, index, false, &look)).collect()
}

pub(crate) fn sample(
    messages: &[Message],
    options: ChatSettings,
    size: f32,
    theme: &crate::theme::Theme,
) -> Vec<AnyElement> {
    let runs = crate::chat_text::Runs::default();
    let (opened, folded, edits, links, tabs, code) = Default::default();
    let marks = Marks::default();
    let session = gpui::WeakEntity::new_invalid();
    let look = Look {
        theme,
        project: String::new(),
        live: usize::MAX,
        queue: false,
        pending_label: None,
        last: usize::MAX,
        opened: &opened,
        folded: &folded,
        edits: &edits,
        subagents: &[],
        entering: &Default::default(),
        known: &Default::default(),
        replies: false,
        reacts: false,
        marks: &marks,
        options,
        paint: Paint {
            theme,
            range: None,
            runs: &runs,
            links: &links,
            tabs: &tabs,
            size,
            session: session.clone(),
            query: "",
            current: None,
            code: &code,
            images: &[],
            hover: None,
        },
    };
    rows(messages)
        .iter()
        .enumerate()
        .map(|(at, row)| match *row {
            Row::Message(index) => bubble(&messages[index], index, false, &look),
            Row::Tools(start, end) => {
                tools(&messages[start..end], start, at, options.run_open(false), &look, session.clone())
            }
        })
        .collect()
}

const PREVIEW_ROWS: usize = 40;

struct ChatPreview {
    session: Entity<Session>,
    open: Act,
    runs: crate::chat_text::Runs,
    scroll: gpui::ScrollHandle,
    count: usize,
    picking: bool,
}

pub fn on_tab(owner: &gpui::WeakEntity<Session>, tab: &Entity<Session>, id: String) -> Build {
    let (owner, tab) = (owner.clone(), tab.clone());
    std::rc::Rc::new(move |close, cx| {
        let (owner, id, shut) = (owner.clone(), id.clone(), close.clone());
        let open: Act = std::rc::Rc::new(move |cx| {
            let _ = owner.update(cx, |_, cx| cx.emit(crate::session::SessionEvent::Watch(id.clone())));
            shut(cx);
        });
        let watched = tab.read(cx).id.clone();
        crate::uplink::watch(&watched, cx);
        let view = cx.new(|cx| ChatPreview::new(tab.clone(), open, close, cx));
        let picked = view.clone();
        Preview { view: view.into(), selected: std::rc::Rc::new(move |cx| picked.read(cx).selected(cx)) }
    })
}

impl ChatPreview {
    fn new(session: Entity<Session>, open: Act, close: Act, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |this, session, cx| {
            let count = session.read(cx).chat.messages.len();
            let left = this.scroll.max_offset().y + this.scroll.offset().y;
            if count != std::mem::replace(&mut this.count, count) && left < px(2.0) {
                this.scroll.scroll_to_bottom();
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&session, move |_, _, event, cx| {
            use crate::session::SessionEvent::{OpenFolder, OpenPath, ShowIdea, Watch};
            if matches!(event, OpenPath(..) | OpenFolder(_) | Watch(_) | ShowIdea(_)) {
                close(cx);
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if this.picking {
                this.session.update(cx, |session, _| session.chat.selection.clear());
            }
        })
        .detach();
        let scroll = gpui::ScrollHandle::new();
        scroll.scroll_to_bottom();
        let count = session.read(cx).chat.messages.len();
        ChatPreview { session, open, runs: Default::default(), scroll, count, picking: false }
    }

    fn selected(&self, cx: &App) -> Option<String> {
        self.session.read(cx).selected_text().filter(|_| self.picking)
    }
}

impl crate::chat_preview::Select for ChatPreview {
    fn select(&mut self, act: impl FnOnce(&mut Selection), cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| {
            let selection = &mut session.chat.selection;
            let before = selection.range;
            std::mem::swap(&mut selection.runs, &mut self.runs);
            act(selection);
            std::mem::swap(&mut selection.runs, &mut self.runs);
            self.picking |= selection.pressed.is_some() || selection.range != before;
            cx.notify();
        });
    }
}

impl gpui::Render for ChatPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let size = crate::settings::here(cx).ui_font_size();
        let entity = self.session.downgrade();
        let session = self.session.read(cx);
        let chat = &session.chat;
        let (glyph, color) = crate::sidebar::tab_glyph(session);
        self.runs.borrow_mut().clear();
        let options = crate::settings::here(cx).chat;
        let (edits, tabs) = (std::collections::HashMap::new(), Default::default());
        let marks = chat.marks();
        let look = Look {
            theme: &theme,
            project: format!("{}/", session.project.display()),
            live: live_from(&chat.messages, session.activity == Activity::Working),
            queue: false,
            pending_label: None,
            last: usize::MAX,
            opened: &chat.opened,
            folded: &chat.expanded,
            edits: &edits,
            subagents: &[],
            entering: &Default::default(),
            known: &act_view::known(session, cx),
            replies: true,
            reacts: false,
            marks: &marks,
            options,
            paint: Paint {
                theme: &theme,
                range: chat.selection.ordered().filter(|_| self.picking),
                runs: &self.runs,
                links: &chat.links,
                tabs: &tabs,
                size,
                session: entity.clone(),
                query: "",
                current: None,
                code: &chat.code,
                images: &[],
                hover: None,
            },
        };
        let rows: Vec<AnyElement> = chat
            .rows
            .iter()
            .enumerate()
            .skip(chat.rows.len().saturating_sub(PREVIEW_ROWS))
            .map(|(at, row)| match *row {
                Row::Message(index) => bubble(&chat.messages[index], index, false, &look),
                Row::Tools(start, end) => {
                    let open = options.run_open(chat.expanded.contains(&start));
                    tools(&chat.messages[start..end], start, at, open, &look, entity.clone())
                }
            })
            .collect();
        let empty = rows.is_empty();
        let body = div()
            .id("chat-preview")
            .min_h_0()
            .max_h(px(400.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pb(px(8.0))
            .when(empty, |this| {
                this.child(div().px(px(6.0)).pt(px(8.0)).text_color(theme.faint).child("no messages yet"))
            })
            .children(rows);
        div()
            .font_family(crate::settings::FONT)
            .text_size(px(size))
            .line_height(px((size * 1.5).round()))
            .w(px(560.0))
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme.elevated)
            .text_color(theme.text)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_none()
                            .text_color(color.map(|color| color.color(theme.dark)).unwrap_or(theme.blue))
                            .child(glyph),
                    )
                    .child(div().min_w_0().truncate().child(session.display_title()))
                    .child(div().flex_none().text_color(theme.muted).child(crate::control::status(session)))
                    .child(div().flex_1())
                    .child(crate::chat_preview::open_button(&self.open, &theme)),
            )
            .child(crate::chat_preview::selectable(body, cx))
    }
}

fn edits_strip(
    session: &Session,
    theme: &crate::theme::Theme,
    window: &mut Window,
    cx: &mut Context<Session>,
) -> Option<AnyElement> {
    let keep = in_git(session, cx);
    let files: Edits = edited(&session.chat.messages).into_iter().filter(|(file, _, _)| keep(file)).collect();
    if files.is_empty() {
        return None;
    }
    let open = session.chat.files_open;
    let (added, removed) = files.iter().fold((0, 0), |(a, r), (_, added, removed)| (a + added, r + removed));
    let project = format!("{}/", session.project.display());
    let id = session.id.clone();
    let header = div()
        .id(SharedString::from(format!("chat-edits-{id}")))
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().text_color(theme.accent).child(icons::CHANGES))
        .child(div().text_color(theme.muted).child(format!(
            "{} {} edited",
            files.len(),
            if files.len() == 1 { "file" } else { "files" }
        )))
        .children(counts(added, removed, theme))
        .child(div().flex_none().text_color(theme.faint).child(if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        }))
        .child(div().flex_1())
        .child(
            div()
                .id(SharedString::from(format!("chat-edits-changes-{id}")))
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child(format!("{} changes", icons::CHANGES))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::commands::ShowChanges), cx)),
        )
        .on_click(cx.listener(|session, _, _, cx| {
            session.chat.files_open = !session.chat.files_open;
            cx.notify();
        }));
    let born = session.chat.entering.born(enter::Part::EditList);
    let key = SharedString::from(format!("chat-edits-peek-{id}"));
    let peek = window.use_keyed_state(key, cx, |window, _| HoverCard::new(window));
    let shown = peek.read(cx).shown().cloned();
    let shown = shown.filter(|file| open && files.iter().any(|(path, _, _)| *path == file.as_ref()));
    if shown.is_none() && peek.read(cx).shown().is_some() {
        peek.update(cx, |peek, cx| peek.close(cx));
    }
    let card = shown.map(|file| {
        let title = file.strip_prefix(&project).unwrap_or(&file).to_string();
        crate::hover_card::card(&peek, diff_card(session, &file, title, &peek, window, cx))
    });
    let rows = open.then(|| {
        let list = crate::motion::born(div(), born, crate::motion::BASE, px(0.0));
        list.id(SharedString::from(format!("chat-edits-list-{id}"))).max_h(px(160.0)).overflow_y_scroll().children(
            files.into_iter().enumerate().map(|(index, (file, added, removed))| {
                let path = PathBuf::from(&file);
                let shown = file.strip_prefix(&project).unwrap_or(&file).to_string();
                let (glyph, color) = icons::file(&shown);
                let (key, peek) = (SharedString::from(file), peek.clone());
                div()
                    .id(SharedString::from(format!("chat-edit-{id}-{index}")))
                    .flex()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .pl(px(24.0))
                    .hover(|style| style.bg(theme.hover))
                    .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
                    .child(div().min_w_0().truncate().child(shown))
                    .children(counts(added, removed, theme))
                    .on_hover(move |inside, _, cx| peek.update(cx, |peek, cx| peek.over_row(key.clone(), *inside, cx)))
                    .on_click(cx.listener(move |_, event: &gpui::ClickEvent, _, cx| {
                        if event.modifiers().secondary(cx) {
                            cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), None))
                        }
                    }))
            }),
        )
    });
    Some(
        div()
            .relative()
            .flex_none()
            .mx(px(10.0))
            .mt(px(4.0))
            .mb(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(header)
            .children(rows)
            .children(card)
            .into_any_element(),
    )
}

fn summary(calls: &[&Call]) -> String {
    use nucli_core::tools::{summary, tally};
    summary(calls.iter().map(|call| (tally(&call.name, call.server.as_deref()), call.count)))
}

fn at_work(messages: &[Message]) -> Vec<usize> {
    let running =
        |message: &Message| message.call.as_ref().is_some_and(|call| call.done < call.count && call.acts.is_empty());
    let latest = messages.iter().rposition(running);
    let long =
        |message: &Message| message.at.and_then(|at| at.elapsed().ok()).is_none_or(|spent| spent.as_secs() >= LONG);
    let shown = messages.iter().enumerate();
    shown.filter(|(at, message)| Some(*at) == latest || running(message) && long(message)).map(|(at, _)| at).collect()
}

pub fn tools(
    messages: &[Message],
    start: usize,
    row: usize,
    open: bool,
    look: &Look,
    session: gpui::WeakEntity<Session>,
) -> AnyElement {
    let theme = look.theme;
    let all = messages.iter().enumerate().filter_map(|(at, message)| Some((start + at, message.call.as_ref()?)));
    let (acting, others): (Vec<_>, Vec<_>) = all.partition(|(_, call)| !call.acts.is_empty());
    let label = act_view::rows(&acting, look);
    if others.is_empty() {
        return div().w_full().px(EDGE - TOOL_PAD).children(label).into_any_element();
    }
    if let [(index, _)] = others[..] {
        let alone = call(&messages[index - start], index, row, Some((start, open)), look);
        let alone = div().max_w(relative(0.85)).child(alone);
        return div().w_full().px(EDGE - TOOL_PAD).pt(TOOL_GAP).child(alone).children(label).into_any_element();
    }
    let calls: Vec<&Call> = others.iter().map(|(_, call)| *call).collect();
    let pending = calls.iter().any(|call| call.done < call.count);
    let live = start >= look.live && pending;
    let line = |bullet, color, line: gpui::Div| {
        let mark = act_view::Mark(bullet, color);
        div().flex().min_w_0().gap(act_view::ICON_GAP).child(mark).child(line.min_w_0().truncate())
    };
    let head = || div().max_w_full().flex().gap(px(8.0));
    let now = if live && !open { at_work(messages) } else { Vec::new() };
    let mut rows: Vec<gpui::Div> = Vec::new();
    for at in now {
        let message = &messages[at];
        let Some(call) = &message.call else { continue };
        let first = rows.is_empty();
        rows.push(
            head()
                .child(line(spinner::MARK, theme.accent, title(call, start + at, false, look)))
                .children(counts(call.added, call.removed, theme))
                .when(first, |this| this.child(chevron(open, theme.muted)))
                .children(running_for(message.at, theme)),
        );
        rows.extend(subagent_step(call, look).map(|step| outcome(step, theme.faint)));
    }
    if rows.is_empty() {
        let (bullet, color) = match () {
            _ if live => (spinner::MARK, theme.accent),
            _ if calls.iter().any(|call| call.failed) => ("●", theme.red),
            _ if !pending => ("●", theme.green),
            _ => ("●", theme.faint),
        };
        let added = calls.iter().map(|call| call.added).sum();
        let removed = calls.iter().map(|call| call.removed).sum();
        rows.push(
            head()
                .child(line(bullet, color, div().text_color(theme.muted).child(summary(&calls))))
                .children(counts(added, removed, theme))
                .child(chevron(open, theme.muted)),
        );
    }
    let header = div()
        .id(SharedString::from(format!("chat-tools-{start}")))
        .max_w_full()
        .px(TOOL_PAD)
        .hover(|style| style.bg(theme.hover))
        .children(rows)
        .on_click(move |_, _, cx| {
            let _ = session.update(cx, |session, cx| {
                session.chat.toggle(start, row);
                cx.notify();
            });
        });
    let body = open.then(|| {
        crate::motion::born(div(), look.entering.born(enter::Part::Run(start)), crate::motion::BASE, px(0.0))
            .w_full()
            .ml(px(10.0))
            .pl(px(8.0))
            .border_l_1()
            .border_color(theme.border)
            .children(others.iter().map(|(index, _)| {
                let born = look.entering.born(enter::Part::NewCall(*index));
                let message = &messages[*index - start];
                crate::motion::born(div(), born, crate::motion::SLOW, px(0.0))
                    .child(call(message, *index, row, None, look))
            }))
    });
    div()
        .w_full()
        .px(EDGE - TOOL_PAD)
        .pt(TOOL_GAP)
        .child(div().flex().flex_col().items_start().max_w(relative(0.85)).child(header).children(body))
        .children(label)
        .into_any_element()
}

pub fn bubble(message: &Message, index: usize, pending: bool, look: &Look) -> AnyElement {
    let theme = look.theme;
    let row = div().w_full().px(EDGE).flex();
    let event = (message.role == Role::User).then(|| crate::chat_text::event(&message.text)).flatten();
    match message.role {
        Role::Tool => call(message, index, index, None, look),
        _ if message.text.starts_with("[Request interrupted by user") && message.call.is_none() => row
            .pt(px(10.0))
            .justify_center()
            .text_color(theme.faint)
            .child(if message.text.contains("for tool use") { "interrupted during a tool call" } else { "interrupted" })
            .into_any_element(),
        Role::Assistant if message.error => {
            let last = look.last == index;
            let session = look.paint.session.clone();
            let limited = message.resets.is_some();
            row.pt(px(10.0))
                .justify_center()
                .gap(px(8.0))
                .text_color(if limited { theme.orange } else { theme.red })
                .child(div().flex_none().child(if limited { icons::LIMITS } else { icons::CROSS }))
                .child(div().min_w_0().child(message.text.clone()))
                .when(last, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("chat-continue-{index}")))
                            .flex_none()
                            .text_color(theme.faint)
                            .hover(|style| style.text_color(theme.accent))
                            .child(format!("{} continue", icons::CONTINUE))
                            .tooltip(ui::tooltip("Send \"continue\" to pick the work up again"))
                            .on_click(move |_, _, cx| {
                                let _ = session.update(cx, |session, cx| session.say("continue", cx));
                            }),
                    )
                })
                .into_any_element()
        }
        Role::User if message.text.starts_with("[context compacted") => row
            .pt(px(10.0))
            .items_center()
            .gap(px(8.0))
            .text_color(theme.faint)
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
            .child(div().flex_none().child(message.text.trim_matches(['[', ']']).to_string()))
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
            .into_any_element(),
        Role::User if let Some(event) = event => event_row(event, message, index, pending, look),
        Role::User if command(&message.text).is_some() => command_row(message, index, pending, look),
        Role::User => own(message, &message.text, 0, true, index, pending, look),
        Role::Assistant => {
            let group = SharedString::from(format!("chat-message-{index}"));
            let source = look.replies.then(|| look.opened.contains(&index));
            let bubble = div()
                .pl(act_view::column(look))
                .pr(px(12.0))
                .py(px(6.0))
                .bg(theme.surface)
                .cursor(gpui::CursorStyle::IBeam)
                .child(markdown(&message.text, index, 0, &look.paint, true, source));
            row.pt(px(12.0))
                .gap(px(6.0))
                .group(group.clone())
                .child(
                    div()
                        .max_w(relative(0.85))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(react_view::corner(bubble, false, index, look))
                        .children(turn_footer(message, index, look)),
                )
                .child(react_view::beside(actions(message, index, true, group, look), false, index, look))
                .nucleus_menu(message_menu(index, look.paint.session.clone()))
                .into_any_element()
        }
    }
}

fn event_row(
    event: crate::chat_text::Event,
    message: &Message,
    index: usize,
    pending: bool,
    look: &Look,
) -> AnyElement {
    let wordless: Vec<crate::acts::Act> = event.acts.iter().filter(|act| act.text.is_none()).cloned().collect();
    let spoken = event.said().count();
    let chip = (!wordless.is_empty()).then(|| {
        act_view::by_user(&wordless, format!("chat-deed-{index}"), index, !pending && spoken == 0, look)
            .into_any_element()
    });
    let said = event.said().enumerate().flat_map(|(at, (first, act, text))| {
        let id = format!("chat-said-{index}-{first}");
        let row = act_view::by_user(std::slice::from_ref(act), id, index, false, look).into_any_element();
        [row, own(message, text, first, at + 1 == spoken, index, pending, look)]
    });
    let acts: Vec<AnyElement> = chip.into_iter().chain(said).collect();
    let reports =
        (!event.reports.is_empty()).then(|| act_view::reports(&event.reports, index, look).into_any_element());
    let reports: Vec<AnyElement> = reports.into_iter().collect();
    let (above, below) = if event.acts_first { (acts, reports) } else { (reports, acts) };
    div().w_full().flex().flex_col().children(above).children(below).into_any_element()
}

fn own(
    message: &Message,
    said: &str,
    first: usize,
    marked: bool,
    index: usize,
    pending: bool,
    look: &Look,
) -> AnyElement {
    let theme = look.theme;
    let group = SharedString::from(format!("chat-message-{index}-{first}-{pending}"));
    let total = said.lines().count();
    let kept = look.options.fold(total);
    let folded = kept.filter(|_| !look.opened.contains(&index));
    let numbered: Vec<(usize, crate::messages::Picture)> = crate::chat_text::image_tags(&message.text)
        .into_iter()
        .map(|(_, number)| number)
        .zip(message.images.iter().cloned())
        .collect();
    let paint = Paint { images: &numbered, ..look.paint.clone() };
    let lines = said.lines().take(folded.unwrap_or(total)).enumerate().map(|(line, text)| {
        let key = (!pending).then_some((index, first + line, 0));
        let shown = match crate::chat_text::quoted(text) {
            Some(quote) => quote_line(run(quote, key, false, &paint), theme),
            None => div().min_h(px(4.0)).child(run(text, key, false, &paint)),
        };
        unfolded(shown, index, line, kept, look)
    });
    let fold = kept.filter(|_| !pending).map(|_| more_lines(index, first, folded, total, look));
    let images = pictures(message, index, look).map(|images| images.justify_end().pb(px(4.0)));
    let bubble = div()
        .min_w_0()
        .px(px(12.0))
        .py(px(6.0))
        .bg(theme.selection)
        .cursor(gpui::CursorStyle::IBeam)
        .when(pending, |this| this.opacity(0.6))
        .children(images)
        .children(lines)
        .children(fold);
    let told = message.text.starts_with("[nucli]");
    let bubble = if pending || !marked { bubble } else { react_view::corner(bubble, true, index, look) };
    let copied = Message { text: said.to_string(), ..Message::new(Role::User, "") };
    div()
        .w_full()
        .px(EDGE)
        .pt(px(12.0))
        .flex()
        .justify_end()
        .gap(px(6.0))
        .group(group.clone())
        .when(!pending && !told, |this| {
            let actions = actions(&copied, index, false, group, look);
            this.child(react_view::beside(actions, true, index, look))
        })
        .when(pending, |this| this.child(waiting(index, look).pt(px(6.0))))
        .child(div().max_w(relative(0.8)).min_w_0().flex().flex_col().items_end().child(bubble))
        .when(!pending && !told, |this| this.nucleus_menu(message_menu(index, look.paint.session.clone())))
        .into_any_element()
}

fn more_lines(
    index: usize,
    first: usize,
    folded: Option<usize>,
    total: usize,
    look: &Look,
) -> gpui::Stateful<gpui::Div> {
    let theme = look.theme;
    let session = look.paint.session.clone();
    div()
        .id(SharedString::from(format!("chat-fold-{index}-{first}")))
        .pt(px(4.0))
        .text_color(theme.faint)
        .hover(|style| style.text_color(theme.accent))
        .cursor_pointer()
        .child(match folded {
            Some(kept) => format!("{} {} more lines", icons::CHEVRON_DOWN, total - kept),
            None => format!("{} show less", icons::CHEVRON_UP),
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let _ = session.update(cx, |session, cx| {
                session.chat.toggle_message(index);
                cx.notify();
            });
        })
}

pub fn message_markdown(message: &Message) -> String {
    match (message.output.is_empty(), command(&message.text)) {
        (true, _) => message.text.clone(),
        (false, Some(Command::Slash)) => format!("{}\n\n{}", message.text, plain(&message.output)),
        (false, _) => format!("{}\n\n```\n{}\n```", message.text, plain(&message.output)),
    }
}

fn message_menu(
    index: usize,
    session: gpui::WeakEntity<Session>,
) -> impl Fn(&crate::window::WorkspaceView, &App) -> Vec<crate::menu::Item> + 'static {
    move |view, cx| {
        session.upgrade().map(|session| crate::nucleus_menu::message(view, &session, index, cx)).unwrap_or_default()
    }
}

fn waiting(index: usize, look: &Look) -> gpui::Div {
    let theme = look.theme;
    let label = look.pending_label.unwrap_or(if look.live == usize::MAX { "sending" } else { "queued" });
    let marks = div().flex().flex_none().items_start().gap(px(6.0)).child(match label {
        "sending" => ui::loading(SharedString::from(format!("chat-sending-{index}")), "Sending", theme),
        label => div().text_color(theme.faint).child(label),
    });
    marks.when(look.queue, |this| {
        let session = look.paint.session.clone();
        this.child(
            div()
                .id(SharedString::from(format!("chat-edit-queued-{index}")))
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child(format!("{} edit", icons::EDIT))
                .tooltip(ui::tooltip(format!("Take the queued messages back into the input {}", icons::KEY_UP)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    let _ = session.update(cx, |session, cx| {
                        session.edit_queued(cx);
                        session.focus_view(window, cx);
                    });
                }),
        )
    })
}

fn command_row(message: &Message, index: usize, pending: bool, look: &Look) -> AnyElement {
    let theme = look.theme;
    let group = SharedString::from(format!("chat-message-{index}-{pending}"));
    let shell = command(&message.text) == Some(Command::Shell);
    let printed = !message.output.is_empty() && !pending;
    let open = printed && !look.folded.contains(&index);
    let lines = bare(&message.text).lines().enumerate().map(|(line, text)| {
        div().min_h(px(4.0)).child(run(text, (!pending).then_some((index, line, 0)), false, &look.paint))
    });
    let state = match () {
        _ if message.error => Some(("failed", theme.red)),
        _ if shell && !printed && !pending && index < look.last => Some(("no output", theme.faint)),
        _ => None,
    };
    let session = look.paint.session.clone();
    let strip = div()
        .id(SharedString::from(format!("chat-command-{index}-{pending}")))
        .flex()
        .gap(px(8.0))
        .max_w_full()
        .px(px(12.0))
        .py(px(2.0))
        .bg(act_view::own_tint(look))
        .text_size(px((look.paint.size * 0.92).round()))
        .text_color(theme.text)
        .when(pending, |this| this.opacity(0.6))
        .when(shell, |this| {
            let color = if message.error { theme.red } else { theme.muted };
            this.child(div().flex_none().text_color(color).child(icons::TERMINAL))
        })
        .child(div().flex_1().min_w_0().cursor(gpui::CursorStyle::IBeam).children(lines))
        .children(state.map(|(state, color)| div().flex_none().text_color(color).child(state)))
        .when(printed, |this| {
            let glyph = if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT };
            this.cursor_pointer()
                .hover(|style| style.bg(theme.selection))
                .child(div().flex_none().text_color(theme.faint).child(glyph))
                .on_click(move |_, _, cx| {
                    let _ = session.update(cx, |session, cx| {
                        if session.chat.selection.ordered().is_none() {
                            session.chat.fold_output(index);
                            cx.notify();
                        }
                    });
                })
        });
    let output = open.then(|| {
        let born = look.entering.born(enter::Part::Run(index));
        let output = command_output(message, index, group.clone(), look);
        crate::motion::born(div(), born, crate::motion::BASE, px(0.0)).child(output)
    });
    let strip = div().relative().max_w_full().self_end().child(strip).when(!pending, |this| {
        let actions = actions(message, index, false, group.clone(), look);
        this.child(div().absolute().top(px(-4.0)).right_full().mr(px(6.0)).whitespace_nowrap().child(actions))
    });
    div()
        .w_full()
        .px(EDGE)
        .pt(px(12.0))
        .flex()
        .justify_end()
        .gap(px(6.0))
        .group(group)
        .when(pending, |this| this.child(waiting(index, look).pt(px(2.0))))
        .child(div().max_w(relative(0.8)).min_w_0().flex().flex_col().child(strip).children(output))
        .when(!pending, |this| this.nucleus_menu(message_menu(index, look.paint.session.clone())))
        .into_any_element()
}

fn command_output(message: &Message, index: usize, group: SharedString, look: &Look) -> gpui::Div {
    let theme = look.theme;
    let first = bare(&message.text).lines().count();
    let total = message.output.lines().count();
    let kept = look.options.fold(total);
    let folded = kept.filter(|_| !look.opened.contains(&index));
    let shown: Vec<&str> = message.output.lines().take(folded.unwrap_or(total)).collect();
    let body = match command(&message.text) {
        Some(Command::Slash) => markdown(&shown.join("\n"), index, first, &look.paint, false, None).into_any_element(),
        _ => div()
            .children(shown.into_iter().enumerate().map(|(line, text)| {
                let shown = div().min_h(px(4.0)).child(if text.contains('\x1b') {
                    ansi(text, theme)
                } else {
                    run(text, Some((index, first + line, 0)), false, &look.paint)
                });
                unfolded(shown, index, line, kept, look)
            }))
            .into_any_element(),
    };
    let fold = kept.map(|_| more_lines(index, first, folded, total, look));
    let text = message.output.clone();
    let block = div().px(px(12.0)).py(px(6.0)).bg(theme.surface).cursor(gpui::CursorStyle::IBeam);
    div().relative().max_w_full().text_color(theme.muted).child(block.child(body).children(fold)).child(
        div()
            .id(SharedString::from(format!("chat-output-copy-{index}")))
            .absolute()
            .top(px(6.0))
            .right_full()
            .mr(px(6.0))
            .whitespace_nowrap()
            .invisible()
            .group_hover(group, |style| style.visible())
            .cursor_pointer()
            .hover(|style| style.text_color(theme.accent))
            .child(icons::COPY)
            .tooltip(ui::tooltip("Copy output"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(plain(&text)))),
    )
}

fn unfolded(element: gpui::Div, index: usize, line: usize, kept: Option<usize>, look: &Look) -> gpui::Div {
    let born = look.entering.born(enter::Part::Message(index)).filter(|_| kept.is_some_and(|kept| line >= kept));
    crate::motion::born(element, born, crate::motion::BASE, px(0.0))
}

fn turn_footer(message: &Message, index: usize, look: &Look) -> Option<gpui::Div> {
    let theme = look.theme;
    let edits = look.edits.get(&index);
    let took = message.took.filter(|took| *took >= 10000);
    if took.is_none() && edits.is_none() {
        return None;
    }
    let worked = took.map(|took| div().child(format!("worked {}", nucli_core::chips::duration(took / 1000))));
    let files = edits.into_iter().flatten().enumerate().map(|(at, (path, added, removed))| {
        let relative = path.strip_prefix(&look.project).unwrap_or(path).to_string();
        let name =
            std::path::Path::new(path).file_name().map_or(relative.clone(), |name| name.to_string_lossy().into_owned());
        let target = std::path::Path::new(&look.project).join(path);
        let session = look.paint.session.clone();
        div()
            .id(SharedString::from(format!("chat-turn-file-{index}-{at}")))
            .flex()
            .gap(px(6.0))
            .cursor_pointer()
            .child(div().text_color(theme.muted).hover(|style| style.text_color(theme.accent)).child(name))
            .children(counts(*added, *removed, theme))
            .tooltip(ui::tooltip(relative))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                let _ = session.update(cx, |_, cx| {
                    cx.emit(crate::session::SessionEvent::OpenPath(target.clone(), None));
                });
            })
    });
    Some(
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(12.0))
            .pt(px(2.0))
            .text_color(theme.faint)
            .children(worked)
            .children(edits.map(|_| div().text_color(theme.accent).child(icons::CHANGES)))
            .children(files),
    )
}

fn actions(message: &Message, index: usize, reply: bool, group: SharedString, look: &Look) -> gpui::Div {
    let theme = look.theme;
    let text = message.text.clone();
    let session = look.paint.session.clone();
    let button = |glyph: &'static str, name: &'static str| {
        div()
            .id(SharedString::from(format!("chat-{name}-{index}")))
            .flex_none()
            .text_color(theme.muted)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .hover(|style| style.text_color(theme.accent))
            .child(glyph)
            .tooltip(ui::tooltip(name))
    };
    let fixed = look.options.times;
    let hidden = |this: gpui::Div| this.invisible().group_hover(group.clone(), |style| style.visible());
    let buttons = div()
        .flex()
        .flex_none()
        .gap(px(8.0))
        .when(fixed, hidden)
        .child(
            button(icons::COPY, "Copy")
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))),
        )
        .when(reply && look.replies, |this| {
            this.child(button(icons::REPLY, "Reply").on_click(move |_, window, cx| {
                let _ = session.update(cx, |session, cx| session.reply_to(index, window, cx));
            }))
        })
        .when(reply && look.reacts, |this| {
            let session = look.paint.session.clone();
            this.child(button(icons::REACT, "React").on_click(move |event, window, cx| {
                react_view::open(&session, index, event.position(), window, cx);
            }))
        });
    let time = message.at.map(|at| {
        let time = if fixed { crate::limit::until(at) } else { crate::history::relative_age(at) };
        div().flex_none().text_color(theme.faint).child(time)
    });
    let line = div().flex().flex_none().items_start().gap(px(8.0)).pt(px(6.0)).when(!fixed, hidden);
    match fixed && reply {
        true => line.children(time).child(buttons),
        false => line.child(buttons).children(time),
    }
}

enum Status {
    Text(String),
    Working(Working),
}

fn working(
    messages: &[Message],
    lines: &[String],
    codex: bool,
    claude: Option<&mut Option<(Option<std::time::SystemTime>, String)>>,
) -> Working {
    let calls = messages.iter().rev().map_while(|message| message.call.as_ref());
    let doing = calls.into_iter().find(|call| call.done < call.count).map(|call| tool_phrase(&call.name, &call.detail));
    let mut working = Working::read(lines, doing, crate::messages::thought(messages), codex);
    let asked = messages.iter().rev().find(|message| message.role == Role::User).and_then(|message| message.at);
    if let Some(held) = claude {
        working.hold(asked, held);
    }
    working.numbers = working.numbers.or_else(|| asked.map(nucli_core::chips::running));
    working
}

fn working_line(
    id: &str,
    working: Working,
    theme: &crate::theme::Theme,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let mut fresh = |part: &str, text: &str| {
        let scope = SharedString::from(format!("chat-working-{part}-{id}"));
        let born = crate::motion::changed(scope, text.to_string(), window, cx);
        crate::motion::born(div(), born, crate::motion::BASE, px(0.0))
    };
    let word = fresh("word", &working.word)
        .min_w_0()
        .child(spinner::lit(div().truncate().child(working.word), theme.background));
    let note = working.note.unwrap_or_default();
    let note = fresh("note", &note).flex_1().min_w_0().truncate().text_color(theme.muted).child(note);
    div()
        .flex()
        .gap(px(8.0))
        .child(div().flex_none().child(spinner::spinner()))
        .child(word)
        .child(note)
        .children(working.numbers.map(|numbers| div().flex_none().text_color(theme.faint).child(numbers)))
}

fn status(
    session: &Session,
    lines: &[String],
    working: Option<Working>,
    continues: bool,
    theme: &crate::theme::Theme,
) -> Option<(Status, gpui::Hsla)> {
    let (text, color) = match (session.exit, session.activity) {
        (Some(_), _) if session.subagent.is_some() => Some(("finished".into(), theme.faint)),
        (Some(_), _) if session.chat.fresh() => None,
        (Some(_), _) if session.failed().is_some() => {
            session.failure_line(false).map(|words| (format!("{} {words}", icons::CROSS), theme.red))
        }
        (Some(_), _) => Some(("exited".into(), theme.red)),
        _ if session.is_offline() => {
            let device = session.remote.as_ref().and_then(|remote| remote.off());
            device.map(|device| (format!("{device} is offline"), theme.faint))
        }
        _ if session.remote.as_ref().is_some_and(|remote| !remote.control) => {
            Some(("view only: this device cannot type here".into(), theme.faint))
        }
        _ if session.chat.limit_wait.is_some() => session
            .chat
            .limit_wait
            .as_ref()
            .map(|wait| (format!("{} usage limit reached · {wait}", icons::LIMITS), theme.orange)),
        _ if session.is_codex() && lines.iter().any(|line| codex::status_panel(line)) => None,
        _ if session.chat.asking => Some(("? the agent asks: answer below".into(), theme.orange)),
        _ if session.chat.codex_error.is_some() => session.chat.codex_error.clone().map(|error| (error, theme.orange)),
        _ if session.chat.switch.refused.is_some() => {
            session.chat.switch.refused.clone().map(|reason| (reason, theme.orange))
        }
        _ if session.chat.unsent.is_some() => session.chat.unsent.map(|reason| (reason.into(), theme.orange)),
        (_, Activity::Idle)
            if session.chat.outgoing.iter().any(|sent| sent.late() && session.extended(&sent.typed())) =>
        {
            Some(("send it in the terminal, text was added".into(), theme.orange))
        }
        (_, Activity::Idle) if session.typing.busy() && session.chat.outgoing.iter().any(Sent::late) => {
            let agent = session.agent_label().unwrap_or("The agent");
            Some((format!("{agent} does not react yet, sending"), theme.orange))
        }
        _ if session.failed().is_some() => {
            session.failure_line(continues).map(|words| (format!("{} {words}", icons::CROSS), theme.red))
        }
        (_, Activity::Waiting) => Some(("? waiting for an answer".into(), theme.orange)),
        (_, Activity::Working) => match session.read_retry(lines) {
            Some(retry) => Some((format!("{} {}", spinner::MARK, retry.text), theme.red)),
            None => return working.map(|working| (Status::Working(working), theme.accent)),
        },
        _ if session.is_starting() && !session.chat.fresh() => {
            Some((format!("{} starting", spinner::MARK), theme.faint))
        }
        _ => None,
    }?;
    Some((Status::Text(text), color))
}

pub(crate) fn profile_glyph(session: &Session, cx: &App) -> (&'static str, crate::theme::ItemColor) {
    let agents = &crate::settings::get(cx).agents;
    let own = session.profile.as_ref().filter(|_| session.remote.is_none());
    match own.and_then(|name| agents.iter().find(|agent| &agent.id == name)) {
        Some(profile) => profile.icon(),
        None => icons::agent(&crate::agents::command_name(session.running_agent.as_deref().unwrap_or_default())),
    }
}

fn caption(silent: Option<Duration>, text: gpui::Div, theme: &crate::theme::Theme) -> gpui::Div {
    match silent {
        Some(age) if age >= PROGRESS_DELAY => ui::loading("chat-starting", "Starting", theme),
        Some(_) => text.invisible(),
        None => text,
    }
}

fn again(session: &Session, theme: &crate::theme::Theme) -> Option<gpui::Stateful<gpui::Div>> {
    let (id, nucleus) = (session.id.clone(), session.nucleus);
    session.starts_again().then(|| {
        exit_action(format!("chat-again-{id}"), (icons::RESTART, "start again"), theme).on_click(
            move |_, window, cx| {
                if nucleus {
                    return window.dispatch_action(Box::new(crate::commands::RestartNucleus), cx);
                }
                let session = crate::store::store(cx).update(cx, |store, cx| store.start_again(&id, cx));
                if let Some(session) = session {
                    session.update(cx, |session, cx| session.focus_view(window, cx));
                }
            },
        )
    })
}

fn exit_action(
    id: String,
    (glyph, label): (&'static str, &'static str),
    theme: &crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.hover;
    div()
        .id(SharedString::from(id))
        .flex_none()
        .px(px(6.0))
        .text_color(theme.accent)
        .hover(move |style| style.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex()
        .gap(px(8.0))
        .child(glyph)
        .child(label)
}

fn exited(session: &Session, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> gpui::Div {
    let failure = session.failed();
    let paint = Paint {
        theme,
        range: session.chat.selection.ordered(),
        runs: &session.chat.selection.runs,
        links: &session.chat.links,
        tabs: &Default::default(),
        size: crate::settings::here(cx).ui_font_size(),
        session: cx.entity().downgrade(),
        query: "",
        current: None,
        code: &session.chat.code,
        images: &[],
        hover: None,
    };
    let reason = failure.map(|failure| crate::chat_text::run(&failure.text, Some((0, 0, 0)), false, &paint));
    let terminal = exit_action(format!("chat-exit-terminal-{}", session.id), (icons::TERMINAL, "terminal"), theme)
        .on_click(cx.listener(|session, _, window, cx| session.toggle_chat(window, cx)));
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .max_w_full()
        .child(div().text_color(if failure.is_some() { theme.red } else { theme.faint }).child(session.exit_title()))
        .children(reason.map(|reason| div().max_w(px(REASON_WIDTH)).child(reason)))
        .child(div().flex().gap(px(10.0)).pt(px(8.0)).children(again(session, theme)).child(terminal))
}

const REASON_WIDTH: f32 = 560.0;

pub(crate) fn invitation(session: &Session) -> String {
    match session.remote.as_ref().and_then(|remote| remote.off()) {
        Some(device) => format!("its messages show when {device} is back"),
        None => "what should it do?".into(),
    }
}

fn empty(session: &Session, theme: &crate::theme::Theme, window: &mut Window, cx: &mut Context<Session>) -> AnyElement {
    let silent = session.silent_for();
    let scope = SharedString::from(format!("chat-caption-{}", session.id));
    let state = match silent {
        _ if !session.is_running() => "exited",
        Some(_) => "starting",
        None => "ready",
    };
    let born = crate::motion::changed(scope, state, window, cx);
    let mut exited = (state == "exited").then(|| exited(session, theme, cx));
    let mut caption = |text| {
        let shown = exited.take().unwrap_or_else(|| caption(silent, text, theme));
        crate::motion::born(shown, born, crate::motion::BASE, px(0.0))
    };
    let column = div().flex().flex_col().items_center().gap(px(4.0)).pb(px(24.0));
    if !session.nucleus {
        let (glyph, color) = profile_glyph(session, cx);
        return column
            .child(div().text_size(px(32.0)).line_height(px(40.0)).text_color(color.color(theme.dark)).child(glyph))
            .child(div().font_weight(FontWeight::BOLD).child(session.display_title()))
            .child(caption(div().text_color(theme.faint).child(invitation(session))))
            .into_any_element();
    }
    let hints: Vec<(String, &str)> =
        [("toggle_nucleus", "tabs"), ("ask_nucleus", "ask from anywhere"), ("next_tab", "watch an agent")]
            .into_iter()
            .map(|(name, text)| (crate::commands::key_for(name, cx), text))
            .filter(|(key, _)| !key.is_empty())
            .collect();
    column
        .child(div().text_size(px(40.0)).line_height(px(48.0)).text_color(theme.accent).child(icons::NUCLEUS))
        .child(div().font_weight(FontWeight::BOLD).child("every agent orbits here"))
        .child(div().pt(px(10.0)).child(caption(div().flex().gap(px(16.0)).text_color(theme.faint).children(
            hints.into_iter().map(|(key, text)| {
                div().flex().gap(px(6.0)).child(div().text_color(theme.accent).child(key)).child(text)
            }),
        ))))
        .into_any_element()
}

fn diff_sign(text: &str) -> Option<char> {
    let rest = text.trim_start().trim_start_matches(|character: char| character.is_ascii_digit()).trim_start();
    rest.chars().next().filter(|sign| (*sign == '+' || *sign == '-') && rest[1..].starts_with(' '))
}

fn question(
    lines: &[String],
    top: usize,
    last: usize,
    (columns, hanging): (usize, bool),
    marked: impl Fn(usize) -> Option<std::ops::Range<usize>>,
    paint: &Paint,
    cx: &mut Context<Session>,
) -> (AnyElement, Vec<String>) {
    let theme = paint.theme;
    let options = crate::strip::options(lines, top, last);
    let (current, rows) = options.clone().unwrap_or((usize::MAX, Vec::new()));
    let first = rows.first().copied().unwrap_or(usize::MAX);
    let end = rows.last().copied().unwrap_or(usize::MAX);
    let footer = |line: &str| {
        let text = line.to_lowercase();
        ["to confirm", "to cancel", "to close", "to select", "to navigate", "ctrl+c cancel"]
            .iter()
            .any(|hint| text.contains(hint))
    };
    let indent = (top..=last)
        .filter(|&row| !lines[row].trim().is_empty() && !crate::strip::is_rule(&lines[row]))
        .filter_map(|row| lines[row].chars().position(|character| !character.is_whitespace()))
        .min()
        .unwrap_or(0);
    let mut card = div()
        .flex()
        .flex_col()
        .mx(px(10.0))
        .mb(px(10.0))
        .px(px(10.0))
        .py(px(6.0))
        .border_1()
        .border_color(theme.orange)
        .bg(theme.surface);
    let mut said = Vec::new();
    let mut prose = |(row, text): (usize, String)| {
        let color = match diff_sign(&text) {
            Some('+') => theme.green,
            Some('-') => theme.red,
            _ if row > first => theme.muted,
            _ => theme.text,
        };
        let line = run(&text, None, false, paint);
        said.push(text);
        div().pl(px(if row > first { 12.0 } else { 0.0 })).text_color(color).child(line)
    };
    let wrapped = |row: usize| {
        let previous = lines[row - 1].trim_end().chars().count();
        let line = crate::strip::barred(&lines[row]).unwrap_or(&lines[row]);
        let word = line.split_whitespace().next().map_or(0, |word| word.chars().count());
        previous + 1 + word > columns.saturating_sub(4)
    };
    let tabs = (top..=last.min(first))
        .find_map(|row| marked(row).and_then(|marked| crate::strip::tabs(&lines[row], marked)).map(|tabs| (row, tabs)));
    let tabbed = tabs.is_some();
    let picker = (top..last).any(|row| crate::strip::pi_picker(lines, row));
    let mut paragraph: Option<(usize, String)> = None;
    let mut gap = true;
    let mut taken = 0;
    for (row, line) in lines.iter().enumerate().take(last + 1).skip(top) {
        if row < taken {
            continue;
        }
        if crate::strip::is_rule(line) || (row > end && footer(line)) {
            card = card.children(paragraph.take().map(&mut prose));
            continue;
        }
        let option = rows.iter().position(|option| *option == row);
        if line.trim().is_empty() || option.is_some() {
            card = card.children(paragraph.take().map(&mut prose));
        }
        if line.trim().is_empty() {
            if !gap {
                card = card.child(div().h(px(6.0)));
            }
            gap = true;
            continue;
        }
        gap = false;
        if let Some((_, tabs)) = tabs.as_ref().filter(|(tab_row, _)| *tab_row == row) {
            card = card.children(paragraph.take().map(&mut prose)).child(question_tabs(tabs, theme, cx));
            continue;
        }
        if let Some(index) = option {
            let selected = row == current;
            let entity = cx.entity();
            let mut label = crate::strip::label(line);
            taken = row + 1;
            while hanging && taken <= last && !rows.contains(&taken) && wrapped(taken) && hangs(line, &lines[taken]) {
                if !(label.ends_with('-') && !label.ends_with(" -")) {
                    label.push(' ');
                }
                label.push_str(lines[taken].trim());
                taken += 1;
            }
            card = card.child(
                div()
                    .id(SharedString::from(format!("chat-option-{row}")))
                    .px(px(6.0))
                    .when(selected, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .when(!selected, |this| this.hover(|style| style.bg(theme.hover)))
                    .child(label)
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let Some(view) = window.root::<crate::window::WorkspaceView>().flatten() else { return };
                        let tab = entity.read(cx).id.clone();
                        view.update(cx, |view, cx| crate::answer::agent(view, &tab, index, window, cx));
                    }),
            );
            continue;
        }
        let bar = crate::strip::barred(line);
        let mut text = bar.map_or_else(|| line.trim_end().chars().skip(indent).collect(), str::to_owned);
        if picker {
            text = squeeze(&text);
        }
        let beside = bar.is_some() && row > 0 && crate::strip::barred(&lines[row - 1]).is_some();
        let joins = !picker && paragraph.is_some() && diff_sign(&text).is_none() && wrapped(row);
        match paragraph.as_mut().filter(|(start, open)| joins && *start < row && diff_sign(open).is_none()) {
            Some((_, open)) if beside => open.push_str(&text),
            Some((_, open)) => {
                open.push(' ');
                open.push_str(text.trim_start());
            }
            None => {
                card = card.children(paragraph.take().map(&mut prose));
                paragraph = Some((row, text));
            }
        }
    }
    card = card.children(paragraph.take().map(&mut prose));
    let (enter, esc, check, close) = (icons::KEY_ENTER, icons::KEY_ESC, icons::CHECK, icons::CLOSE);
    let switch = if tabbed { "←→ tabs  " } else { "" };
    let hint = if options.is_some() {
        format!(
            "{} move  {switch}{check} choose {enter}  {close} cancel {esc}  or click to review an option",
            icons::KEY_UP_DOWN
        )
    } else {
        format!("keys go to the agent  {check} confirm {enter}  {close} cancel {esc}")
    };
    (card.child(div().pt(px(6.0)).text_color(theme.faint).child(hint)).into_any_element(), said)
}

fn hangs(option: &str, line: &str) -> bool {
    let indent = |text: &str| text.chars().take_while(|character| character.is_whitespace()).count();
    !line.trim().is_empty() && indent(line) > indent(option) + 2
}

fn squeeze(line: &str) -> String {
    let (indent, rest) = line.split_at(line.len() - line.trim_start().len());
    let mut rest = rest.to_owned();
    while rest.contains("   ") {
        rest = rest.replace("   ", "  ");
    }
    format!("{indent}{rest}")
}

fn question_tabs(tabs: &crate::strip::Tabs, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> AnyElement {
    let current = tabs.current;
    let labels = tabs.labels.iter().enumerate().map(|(index, label)| {
        let selected = index == current;
        div()
            .id(SharedString::from(format!("chat-question-tab-{index}")))
            .px(px(8.0))
            .cursor_pointer()
            .when(selected, |this| this.bg(theme.accent).text_color(theme.on_accent).font_weight(FontWeight::BOLD))
            .when(!selected, |this| this.text_color(theme.muted).hover(|style| style.bg(theme.hover)))
            .child(label.clone())
            .on_click(cx.listener(move |session, _, _, cx| {
                cx.stop_propagation();
                if !crate::answer::can_answer(session) {
                    return;
                }
                let key = if index > current { '→' } else { '←' };
                let application = session.terminal.mode().contains(TermMode::APP_CURSOR);
                for _ in 0..index.abs_diff(current) {
                    session.input(&crate::strip::arrow(key, application), cx);
                }
            }))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.0))
        .mb(px(6.0))
        .pb(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .children(tabs.title.clone().map(|title| div().pr(px(8.0)).font_weight(FontWeight::BOLD).child(title)))
        .children(labels)
        .into_any_element()
}

fn approval_card(rows: Vec<String>, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> AnyElement {
    let choice = |id: &'static str, label: String| {
        div()
            .id(id)
            .px(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .child(label)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };
    div()
        .flex()
        .flex_col()
        .mx(px(10.0))
        .mb(px(10.0))
        .px(px(10.0))
        .py(px(6.0))
        .border_1()
        .border_color(theme.orange)
        .bg(theme.surface)
        .children(
            rows.into_iter()
                .enumerate()
                .map(|(row, text)| div().text_color(if row == 0 { theme.text } else { theme.muted }).child(text)),
        )
        .child(div().h(px(6.0)))
        .child(
            choice("chat-approve", format!("{} Approve", icons::CHECK))
                .on_click(cx.listener(|session, _, _, cx| session.input(b"\x0b", cx))),
        )
        .child(choice("chat-manage", format!("{} Review in the terminal", icons::TERMINAL)).on_click(cx.listener(
            |session, _, window, cx| {
                session.input(b"\x1bj", cx);
                session.toggle_chat(window, cx);
            },
        )))
        .into_any_element()
}

fn cache_dialog(
    session: &Session,
    expired: &crate::cache::Expired,
    focus: &gpui::FocusHandle,
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let (title, detail) = crate::cache::warning(expired);
    let selected = match session.chat.cache_gate {
        CacheGate::Asking(selected) => selected,
        _ => 0,
    };
    let id = session.id.clone();
    let choices = session.cache_choices(expired.tokens);
    let fresh = choices.contains(&CacheChoice::Fresh);
    let options = choices.iter().enumerate().map(|(index, &choice)| {
        let (glyph, label) = choice.face();
        div()
            .id(SharedString::from(format!("chat-cache-{id}-{index}")))
            .px(px(6.0))
            .when(index == selected, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(index != selected, |this| this.hover(|style| style.bg(theme.hover)))
            .child(format!("{} {glyph} {label}", index + 1))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |session, _, window, cx| session.choose_cache(choice, window, cx)))
    });
    let (enter, esc, check, close) = (icons::KEY_ENTER, icons::KEY_ESC, icons::CHECK, icons::CLOSE);
    div()
        .id(SharedString::from(format!("chat-cache-{}", session.id)))
        .track_focus(focus)
        .key_context("CacheDialog")
        .on_key_down(
            cx.listener(|session, event: &gpui::KeyDownEvent, window, cx| session.cache_key(event, window, cx)),
        )
        .flex()
        .flex_col()
        .mx(px(10.0))
        .mb(px(10.0))
        .px(px(10.0))
        .py(px(6.0))
        .border_1()
        .border_color(theme.orange)
        .bg(theme.surface)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(div().flex_none().text_color(theme.orange).child(icons::CLOCK))
                .child(div().text_color(theme.text).child(title)),
        )
        .child(div().text_color(theme.muted).child(detail))
        .when(fresh, |this| {
            this.child(div().text_color(theme.muted).child(
                "Start fresh sends it in a new chat that knows your open ideas and the last few messages, \
                 and nothing else said here. Nucleus: Previous Conversation brings this chat back.",
            ))
        })
        .child(div().h(px(6.0)))
        .children(options)
        .child(div().pt(px(6.0)).text_color(theme.faint).child(format!(
            "{} move  {check} choose {enter}  {close} don't send {esc}  or click an option",
            icons::KEY_UP_DOWN
        )))
        .into_any_element()
}

fn attachment(
    path: &std::path::Path,
    index: usize,
    label: Option<String>,
    hover: Option<&gpui::WeakEntity<HoverCard>>,
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (glyph, color) =
        if path.is_dir() { (icons::FOLDER, None) } else { (icons::file(&name).0, Some(icons::file(&name).1)) };
    let target = path.to_path_buf();
    let build = crate::chat_preview::on_file(&cx.entity().downgrade(), path.to_path_buf(), None, true);
    let spot = Spot { key: SharedString::from(format!("chat-attached-{index}")), build };
    div()
        .id(SharedString::from(format!("chat-attachment-{index}")))
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(6.0))
        .max_w(px(260.0))
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .map(|this| {
            if crate::markup::open::can_mark(path) {
                let (group, marked) = (SharedString::from(format!("chat-thumbnail-{index}")), path.to_path_buf());
                this.pl_0().child(
                    div()
                        .id(SharedString::from(format!("chat-mark-up-{index}")))
                        .group(group.clone())
                        .relative()
                        .flex_none()
                        .w(px(48.0))
                        .h(px(36.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tooltip(crate::ui::tooltip("Mark up"))
                        .map(|this| match crate::editor::is_image(path) {
                            true => this
                                .child(img(thumbs::file(path, 144.0, 108.0)).size_full().object_fit(ObjectFit::Cover)),
                            false => this
                                .bg(theme.hover)
                                .text_color(color.map_or(theme.muted, |color| color.color(theme.dark)))
                                .child(glyph),
                        })
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(gpui::black().opacity(0.6))
                                .text_color(gpui::white())
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .child(icons::EDIT),
                        )
                        .on_click(cx.listener(move |_, _, window, cx| {
                            cx.stop_propagation();
                            let (session, path) = (cx.entity(), marked.clone());
                            let Some(root) = window.root::<crate::window::WorkspaceView>().flatten() else { return };
                            window.defer(cx, move |window, cx| {
                                root.update(cx, |view, cx| crate::markup::open::open(view, path, session, window, cx))
                            });
                        })),
                )
            } else {
                this.child(
                    div()
                        .flex_none()
                        .text_color(color.map_or(theme.muted, |color| color.color(theme.dark)))
                        .child(glyph),
                )
            }
        })
        .child(
            div()
                .relative()
                .min_w_0()
                .truncate()
                .child(label.unwrap_or(name))
                .children(hover.map(|card| hover_card::area(card, spot))),
        )
        .child(
            div()
                .id(SharedString::from(format!("chat-detach-{index}")))
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.red))
                .child(icons::CROSS)
                .on_click(cx.listener(move |session, _, _, cx| session.detach(&target, cx))),
        )
        .into_any_element()
}

fn completion_list(session: &Session, theme: &crate::theme::Theme, cx: &mut Context<Session>) -> Option<AnyElement> {
    let completion = session.chat.completion.as_ref()?;
    let id = session.id.clone();
    let rows = completion.items.iter().enumerate().map(|(index, item)| {
        let selected = index == completion.selected;
        let (glyph, color) = if completion.file {
            let (glyph, color) = icons::file(&item.text);
            (glyph, color.color(theme.dark))
        } else {
            ("/", theme.accent)
        };
        div()
            .id(SharedString::from(format!("chat-complete-{id}-{index}")))
            .flex()
            .gap(px(8.0))
            .px(px(8.0))
            .when(selected, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(!selected, |this| this.hover(|style| style.bg(theme.hover)))
            .child(div().flex_none().when(!selected, |this| this.text_color(color)).child(glyph))
            .child(div().flex_none().child(item.text.clone()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(!selected, |this| this.text_color(theme.faint))
                    .child(item.detail.clone()),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |session, _, _, cx| session.accept_completion(index, cx)))
    });
    let hint = if completion.file { "files" } else { "commands" };
    Some(
        div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(theme.border)
            .py(px(4.0))
            .children(rows)
            .child(div().px(px(8.0)).pt(px(2.0)).text_color(theme.faint).child(format!(
                "{hint}  {} move  {} insert {} or {}  {} close {}",
                icons::KEY_UP_DOWN,
                icons::CHECK,
                icons::KEY_TAB,
                icons::KEY_ENTER,
                icons::CLOSE,
                icons::KEY_ESC
            )))
            .into_any_element(),
    )
}

pub fn model_menu(info: &crate::agent_info::AgentInfo, session: gpui::WeakEntity<Session>) -> Vec<crate::menu::Item> {
    let mut items: Vec<crate::menu::Item> = info
        .models
        .iter()
        .map(|model| {
            let current = info.model.as_deref() == Some(model.name.as_str());
            let (session, command) = (session.clone(), format!("/model {}", model.name));
            let (name, used) = (model.detail.clone(), info.tokens.filter(|used| *used > 0 && !current));
            crate::menu::Item::Action {
                label: format!("{} {}", if current { "✓" } else { " " }, model.detail).into(),
                key: if model.detail == model.name { String::new() } else { model.name.clone() },
                run: std::rc::Rc::new(move |_, window, cx| {
                    let (session, command) = (session.clone(), command.clone());
                    let Some(used) = used else {
                        let _ = session.update(cx, |session, cx| session.say(&command, cx));
                        return;
                    };
                    let detail = format!(
                        "This conversation holds {} tokens of context. Its cache belongs to the current model, so the next message sends all of it to {name} again at the full price.",
                        nucli_core::chips::tokens(used)
                    );
                    let answer = window.prompt(
                        gpui::PromptLevel::Warning,
                        &format!("Switch to {name}?"),
                        Some(&detail),
                        &["Switch", "Cancel"],
                        cx,
                    );
                    cx.spawn_in(window, async move |_, cx| {
                        if let Ok(0) = answer.await {
                            let _ = session.update(cx, |session, cx| session.say(&command, cx));
                        }
                    })
                    .detach();
                }),
            }
        })
        .collect();
    if !items.is_empty() {
        items.insert(0, crate::menu::Item::Header("Model".into()));
        items.push(crate::menu::Item::Separator);
    }
    let effort = crate::agents::AgentKind::from_executable(&info.agent).and_then(|kind| kind.agent().effort.as_ref());
    if let Some(effort) = effort
        .filter(|effort| !info.efforts.is_empty() && (info.model.is_some() || !effort.command.contains("{model}")))
    {
        items.push(crate::menu::Item::Header("Effort".into()));
        for level in &info.efforts {
            let current = info.effort.as_deref() == Some(level.as_str());
            let model = info.model.as_deref().unwrap_or_default();
            let command = effort.command.replace("{model}", model).replace("{level}", level);
            let session = session.clone();
            items.push(crate::menu::action(
                format!("{} {level}", if current { "✓" } else { " " }),
                move |_, _, cx| {
                    let _ = session.update(cx, |session, cx| session.say(&command, cx));
                },
            ));
        }
        items.push(crate::menu::Item::Separator);
    }
    items.push(crate::menu::action("All Models…", move |_, window, cx| {
        let _ = session.update(cx, |session, cx| {
            session.say("/model", cx);
            if !session.agent().is_some_and(|agent| agent.screen_menu) {
                session.toggle_chat(window, cx);
            }
        });
    }));
    items
}

fn composer_box(
    session: &Session,
    composer: Entity<TextInput>,
    mode: Option<String>,
    compact: bool,
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let entering = |part| session.chat.entering.born(part);
    let (reply_born, attached_born) = (entering(enter::Part::Reply), entering(enter::Part::Attachments));
    let completion_born = entering(enter::Part::Completion);
    let id = session.id.clone();
    let plain = || session.agent().and_then(|agent| agent.modes.first()).map(ToString::to_string);
    let mode = session.chat.switch.target.clone().or(mode).or_else(plain).filter(|_| session.subagent.is_none());
    let images = image_words(&composer.read(cx).text);
    let files = session.chat.attachments.iter().map(|path| (path.clone(), None));
    let images = images.into_iter().enumerate().map(|(index, (_, path))| (path, Some(format!("Image #{}", index + 1))));
    let attachments: Vec<AnyElement> = files
        .chain(images)
        .enumerate()
        .map(|(index, (path, label))| attachment(&path, index, label, session.chat.hover.as_ref(), theme, cx))
        .collect();
    let working = session.activity == Activity::Working;
    let ready = !composer.read(cx).text.trim().is_empty()
        || !session.chat.attachments.is_empty()
        || session.chat.reply.is_some();
    let now = session.can_send_now(cx);
    let row = bar_view::row(session, mode, compact, working, ready, now, theme, cx);
    div()
        .flex_none()
        .flex()
        .flex_col()
        .mx(EDGE)
        .mb(px(10.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .when(compact, |this| this.occlude())
        .capture_action(cx.listener(|session, _: &crate::text_input::Paste, _, cx| session.paste_files(cx)))
        .capture_action(cx.listener(|session, _: &crate::commands::Paste, _, cx| session.paste_files(cx)))
        .on_action(cx.listener(|session, _: &crate::text_input::Paste, _, cx| session.paste_attachment(cx)))
        .on_action(cx.listener(|session, _: &crate::commands::Paste, _, cx| session.paste_attachment(cx)))
        .on_action(cx.listener(|session, _: &Send, _, cx| match session.chat_settings(cx).send {
            ChatSend::Enter => session.send_now(cx),
            ChatSend::ModifierEnter => session.send_chat(cx),
        }))
        .on_action(cx.listener(|session, _: &SendNow, _, cx| session.send_now(cx)))
        .when_some(session.chat.board_mention.as_ref().filter(|_| compact), |this, mention| {
            this.child(div().mx(px(10.0)).mt(px(8.0)).flex().child(
                crate::note_ui::chip(icons::REPLY, mention.clone(), theme.accent).flex_shrink(1.0).min_w_0().truncate(),
            ))
        })
        .when_some(session.chat.reply.clone(), |this, reply| {
            let first = reply.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().to_string();
            let more = reply.lines().count().saturating_sub(1);
            this.child(
                crate::motion::born(div(), reply_born, crate::motion::FAST, px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .mx(px(10.0))
                    .mt(px(8.0))
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(theme.accent)
                    .child(div().flex_none().text_color(theme.accent).child("reply"))
                    .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(first))
                    .when(more > 0, |this| {
                        this.child(div().flex_none().text_color(theme.faint).child(format!("+{more} lines")))
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("chat-unreply-{id}")))
                            .flex_none()
                            .px(px(4.0))
                            .text_color(theme.faint)
                            .hover(|style| style.text_color(theme.red))
                            .child(icons::CROSS)
                            .tooltip(ui::tooltip(format!("Drop the quote {}", icons::KEY_ESC)))
                            .on_click(cx.listener(|session, _, _, cx| {
                                session.chat.reply = None;
                                cx.notify();
                            })),
                    ),
            )
        })
        .when(!attachments.is_empty(), |this| {
            let row = crate::motion::born(div(), attached_born, crate::motion::FAST, px(0.0));
            this.child(row.flex().flex_wrap().gap(px(4.0)).px(px(8.0)).pt(px(8.0)).children(attachments))
        })
        .children(
            completion_list(session, theme, cx)
                .map(|list| crate::motion::born(div(), completion_born, crate::motion::FAST, px(0.0)).child(list)),
        )
        .child(div().px(px(12.0)).pt(px(10.0)).pb(px(12.0)).child(composer))
        .child(div().px(px(7.0)).pb(px(7.0)).text_color(theme.muted).child(row))
        .into_any_element()
}

fn hover_layer(
    session: &mut Session,
    composer: &Entity<TextInput>,
    window: &mut Window,
    cx: &mut Context<Session>,
) -> AnyElement {
    let key = SharedString::from(format!("chat-hover-{}", session.id));
    let card = window.use_keyed_state(key, cx, |window, _| HoverCard::new(window));
    session.chat.hover = Some(card.downgrade());
    composer.update(cx, |composer, _| composer.hover = Some(card.downgrade()));
    hover_card::layer(&card, window, cx)
}

pub(crate) fn board_composer(
    session: &mut Session,
    mention: Option<String>,
    window: &mut Window,
    cx: &mut Context<Session>,
) -> (Entity<TextInput>, AnyElement) {
    session.chat.board_mention = mention;
    let composer = session.composer(cx);
    let hover = hover_layer(session, &composer, window, cx);
    let theme = session.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
    let asking = matches!(session.chat.cache_gate, CacheGate::Asking(_));
    let stale = session
        .agent_info
        .as_ref()
        .filter(|_| asking && session.activity != Activity::Working)
        .and_then(|info| crate::cache::expired(info, SystemTime::now()));
    let held = session.chat.cache_focus.as_ref().is_some_and(|focus| focus.is_focused(window));
    if asking && stale.is_none() {
        session.chat.cache_gate = CacheGate::Closed;
        session.chat.cache_focus = None;
    }
    let input = composer.read(cx).focus_handle(cx);
    let notice = stale.zip(session.chat.cache_focus.clone()).map(|(expired, focus)| {
        if input.is_focused(window) {
            let focus = focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        cache_dialog(session, &expired, &focus, &theme, cx)
    });
    if held && notice.is_none() {
        window.defer(cx, move |window, cx| window.focus(&input, cx));
    }
    let body = div()
        .children(notice)
        .child(composer_box(session, composer.clone(), None, true, &theme, cx))
        .child(hover)
        .into_any_element();
    (composer, body)
}

pub fn render(session: &mut Session, window: &mut Window, cx: &mut Context<Session>) -> AnyElement {
    let theme = session.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
    if session.chat.list.is_none() {
        session.chat.relist(0);
    }
    let settings = crate::settings::here(cx);
    let options = settings.chat;
    let (size, line) = settings.chat_text();
    session.chat.lay_out(options, size);
    session.chat.entering.begin(cx);
    let composer = session.composer(cx);
    composer.update(cx, |composer, _| {
        composer.max_lines = options.input_lines();
        composer.scale = options.scale();
    });
    let hover_layer = hover_layer(session, &composer, window, cx);
    let hover = session.chat.hover.clone();
    let lines = session.terminal.screen_lines();
    if let Some(query) = session.chat.mirror.clone() {
        let items = match (session.agent(), session.input_box(&lines)) {
            (Some(agent), Some(input)) => crate::chat_complete::menu(&lines, input, agent, &query),
            _ => Vec::new(),
        };
        let known = session.chat.menu.as_ref().is_some_and(|(seen, shown)| *seen == query && *shown == items);
        if !items.is_empty() && !known {
            session.chat.menu = Some((query, items));
            session.complete(cx);
        }
    }
    if let Some(mode) = session.read_mode(&lines) {
        session.chat.mode = Some(mode);
    }
    if let Some(tasks) = crate::strip::tasks(&lines) {
        session.chat.tasks.footer = tasks;
    }
    let asked = if session.chat.tasks.busy() { None } else { session.asked(&lines) };
    session.chat.asking = asked.is_some();
    session.chat.limit_wait = crate::strip::limit_wait(&lines);
    let asking_cache = matches!(session.chat.cache_gate, CacheGate::Asking(_));
    let stale = session
        .agent_info
        .as_ref()
        .filter(|_| asking_cache && asked.is_none() && session.activity != Activity::Working)
        .and_then(|info| crate::cache::expired(info, SystemTime::now()));
    let held = session.chat.cache_focus.as_ref().is_some_and(|focus| focus.is_focused(window));
    if asking_cache && stale.is_none() {
        session.chat.cache_gate = CacheGate::Closed;
        session.chat.cache_focus = None;
    }
    let dialog = session.chat.cache_focus.clone().filter(|_| stale.is_some());
    let input = composer.read(cx).focus_handle(cx);
    let writing = asked.and(session.still_writing()).filter(|_| input.is_focused(window));
    if let Some(left) = writing {
        cx.spawn(async move |session, cx| {
            cx.background_executor().timer(left).await;
            let _ = session.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
    let target = match (asked, &dialog) {
        (Some(_), _) if writing.is_some() => None,
        (Some(_), _) if input.is_focused(window) => Some(session.focus.clone()),
        (None, Some(dialog)) if input.is_focused(window) || session.focus.is_focused(window) => Some(dialog.clone()),
        (None, None) if session.focus.is_focused(window) || held => Some(input),
        _ => None,
    };
    if let Some(target) = target {
        window.defer(cx, move |window, cx| window.focus(&target, cx));
    }
    let list_state = session.chat.list.clone().expect("list state");
    if !session.chat.hooked {
        session.chat.hooked = true;
        let weak = cx.entity().downgrade();
        list_state.set_scroll_handler(move |_, _, cx| {
            let _ = weak.update(cx, |session, cx| {
                session.chat.stepped = None;
                session.chat.selection.menu = None;
                session.chat.entering.stop_glide();
                cx.notify();
            });
        });
    }
    session.chat.entering.glide(&list_state, window);
    let top = list_state.logical_scroll_top();
    if session.chat.drawn != Some(top) {
        session.chat.drawn = Some(top);
        window.request_animation_frame();
    }
    let behind = behind(&list_state) && !session.chat.entering.gliding();
    if !behind {
        session.chat.unseen = 0;
    }
    let unseen = session.chat.unseen;
    let jump = list_state.clone();
    let messages = session.chat.messages.clone();
    let outgoing = session.chat.outgoing.clone();
    let item_theme = theme.clone();
    let id = session.id.clone();
    let rows = session.chat.rows.clone();
    let expanded = session.chat.expanded.clone();
    let opened = session.chat.opened.clone();
    let subagents = session.subagents.clone();
    let entity = cx.entity().downgrade();
    let live = live_from(&messages, session.activity == Activity::Working);
    let queue = session.queue_editable();
    let edits_held = session.holds_own();
    let project = format!("{}/", session.project.display());
    let range = session.chat.selection.ordered();
    let runs = session.chat.selection.runs.clone();
    runs.borrow_mut().clear();
    let links = session.chat.links.clone();
    let tabs = std::rc::Rc::new(nucleus_tabs(session, cx));
    let known = std::rc::Rc::new(act_view::known(session, cx));
    let code = session.chat.code.clone();
    let (query, current) = match &session.view.find {
        Some(find) => (find.input.read(cx).text.clone(), session.chat.found.get(find.current).copied()),
        None => (String::new(), None),
    };
    let prompts: Vec<(usize, String)> = session
        .chat
        .prompt_rows()
        .into_iter()
        .filter_map(|row| match rows[row] {
            Row::Message(at) => {
                let text = &messages[at].text;
                let mut lines = text.lines().filter(|line| !line.trim().is_empty());
                let first = lines.clone().find(|line| crate::chat_text::quoted(line).is_none()).or(lines.next());
                Some((row, clip(first.unwrap_or("image"))))
            }
            Row::Tools(..) => None,
        })
        .collect();
    let pinned = (top.item_ix < rows.len())
        .then(|| prompts.iter().rev().find(|(row, _)| *row <= top.item_ix).cloned())
        .flatten()
        .filter(|(row, _)| options.pinned_prompt && *row < top.item_ix);
    let pin_list = list_state.clone();
    let last_message = messages.len().saturating_sub(1);
    let busy = matches!(session.activity, Activity::Working | Activity::Waiting);
    let edits = turn_edits(&messages, busy, in_git(session, cx));
    let codex = session.is_codex();
    let claude = session.agent().is_some_and(|agent| agent.format == Some(crate::transcript::Format::Claude));
    let working = busy.then(|| working(&messages, &lines, codex, claude.then_some(&mut session.chat.word)));
    let thought = working.as_ref().and_then(|working| working.thought.clone());
    let scope = SharedString::from(format!("chat-thought-{id}"));
    let thought_born = crate::motion::changed(scope, thought.clone().unwrap_or_default(), window, cx);
    session.chat.thought.follow(thought, thought_born);
    let thought = session.chat.thought.clone();
    let last_run = match rows.last() {
        Some(&Row::Tools(start, end)) => {
            let now = if start >= live { at_work(&messages[start..end]) } else { Vec::new() };
            Some(format!("{start} {now:?}"))
        }
        _ => None,
    };
    let scope = SharedString::from(format!("chat-run-{id}"));
    let run_born = crate::motion::changed(scope, last_run.clone().unwrap_or_default(), window, cx);
    session.chat.run.follow(last_run, run_born);
    let run = session.chat.run.clone();
    let arrived = session.chat.arrived.clone();
    let entering = std::rc::Rc::new(session.chat.entering.clone());
    let marks = session.chat.marks();
    let reacts = session.can_react();
    let items = list(list_state.clone(), move |index, window, cx| {
        let sent = index.checked_sub(rows.len()).and_then(|at| outgoing.get(at));
        let sending = sent.is_some_and(|sent| sent.now);
        let look = Look {
            theme: &item_theme,
            project: project.clone(),
            live: if sending { usize::MAX } else { live },
            queue: if sent.is_some_and(Sent::is_held) { edits_held } else { queue && !sending },
            pending_label: sent.and_then(Sent::pending_label),
            last: last_message,
            opened: &opened,
            folded: &expanded,
            edits: &edits,
            subagents: &subagents,
            entering: &entering,
            known: &known,
            replies: true,
            reacts,
            marks: &marks,
            options,
            paint: Paint {
                theme: &item_theme,
                range,
                runs: &runs,
                links: &links,
                tabs: &tabs,
                size,
                session: entity.clone(),
                query: &query,
                current,
                code: &code,
                images: &[],
                hover: hover.as_ref(),
            },
        };
        let row = match rows.get(index) {
            Some(Row::Message(at)) => bubble(&messages[*at], *at, false, &look),
            Some(Row::Tools(start, end)) => {
                let open = options.run_open(expanded.contains(start));
                tools(&messages[*start..*end], *start, index, open, &look, entity.clone())
            }
            None => match outgoing.get(index - rows.len()) {
                Some(sent) => {
                    let text = unnoted(&lifted(&sent.text).1);
                    if text.is_empty() && sent.images.is_empty() {
                        return div().into_any_element();
                    }
                    let message = Message { images: sent.pictures.clone(), ..Message::new(Role::User, text) };
                    bubble(&message, index, true, &look)
                }
                None => div().into_any_element(),
            },
        };
        let row = match &arrived {
            Some((range, born)) if range.contains(&index) => {
                crate::motion::since(div(), *born, crate::motion::FAR, window, cx).child(row).into_any_element()
            }
            _ => row,
        };
        let last = index + 1 == rows.len();
        let row = if last && run.follows() { run.settle(row).into_any_element() } else { row };
        match last.then(|| thought.show()).flatten() {
            Some(thought) => {
                let thought = thought.max_w(relative(0.85)).px(EDGE + px(12.0)).pt(px(12.0));
                div().child(row).child(thought.italic().text_color(item_theme.muted)).into_any_element()
            }
            None => row,
        }
    })
    .flex_1()
    .min_h_0()
    .pb(px(8.0));
    let continues = crate::store::store(cx).read(cx).continues(&session.id, cx);
    let status = status(session, &lines, working, continues, &theme);
    let status_born = session.chat.entering.show(enter::Part::Status, status.is_some());
    let latest = behind.then_some(unseen);
    let latest = session.chat.entering.latest.follow(latest.as_ref(), |_, _| true, window, cx);
    let agent = crate::chat_agent::body(session, &theme, cx);
    let agent_born = session.chat.entering.show(enter::Part::Agent, agent.is_some());
    let fresh = session.chat.fresh();
    let body = if let Some(agent) = agent {
        crate::motion::born(div(), agent_born, crate::motion::SLOW, crate::motion::FAR)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(agent)
            .into_any_element()
    } else if fresh {
        empty(session, &theme, window, cx)
    } else {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(items)
            .children(pinned.map(|(row, text)| {
                div()
                    .id(SharedString::from(format!("chat-pinned-{}", session.id)))
                    .absolute()
                    .top_0()
                    .left_0()
                    .right(px(14.0))
                    .flex()
                    .gap(px(6.0))
                    .px(EDGE)
                    .bg(theme.background)
                    .border_b_1()
                    .border_color(theme.border)
                    .text_color(theme.muted)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.hover))
                    .child(div().flex_none().text_color(theme.faint).child("↑"))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |session, _, _, cx| {
                        pin_list.scroll_to(gpui::ListOffset { item_ix: row, offset_in_item: px(0.0) });
                        session.chat.stepped = Some(row);
                        cx.notify();
                    }))
            }))
            .when_some(latest, |this, (unseen, pose)| {
                let button = div()
                    .id(SharedString::from(format!("chat-latest-{}", session.id)))
                    .px(px(8.0))
                    .border_1()
                    .border_color(if unseen > 0 { theme.accent } else { theme.border })
                    .bg(theme.elevated)
                    .text_color(if unseen > 0 { theme.accent } else { theme.muted })
                    .hover(|style| style.bg(theme.hover))
                    .child(if unseen > 0 { format!("↓ {unseen} new") } else { "↓ latest".to_string() })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |session, _, _, cx| {
                        session.chat.entering.glide_to_latest(&jump);
                        to_latest(&jump);
                        session.chat.stepped = None;
                        session.chat.unseen = 0;
                        cx.notify();
                    }));
                this.child(div().absolute().bottom(px(12.0)).right(EDGE).child(pose.show(button, px(0.0))))
            })
            .into_any_element()
    };
    let bar = div()
        .flex_none()
        .flex()
        .gap(px(8.0))
        .px(EDGE)
        .py(px(2.0))
        .children(status.map(|(status, color)| {
            let line = crate::motion::born(div(), status_born, crate::motion::FAST, px(0.0));
            let line = line.flex_1().ml(px(-2.0)).pl(px(2.0)).min_w_0().text_color(color);
            let line = if session.is_running() { line.truncate() } else { line.line_clamp(4) };
            match status {
                Status::Text(text) => line.child(spinner::text(text)),
                Status::Working(working) => line.child(working_line(&id, working, &theme, window, cx)),
            }
        }))
        .children(again(session, &theme).filter(|_| !fresh));
    let listing = session.chat.tasks.open && asked.is_none();
    session.chat.entering.show(enter::Part::TaskList, listing);
    let filing = session.chat.files_open && asked.is_none();
    session.chat.entering.show(enter::Part::EditList, filing);
    let edits = (asked.is_none() && options.edited_files).then(|| edits_strip(session, &theme, window, cx)).flatten();
    let tasks = asked.is_none().then(|| crate::chat_tasks::strip(session, &theme, cx)).flatten();
    let blocked = session.agent().is_some_and(|agent| agent.kind == crate::agents::AgentKind::Agy);
    let approval = blocked.then(|| crate::strip::antigravity_approval(&lines)).flatten();
    let approval = approval.map(|rows| approval_card(rows, &theme, cx));
    let notice = stale.zip(dialog).map(|(expired, focus)| cache_dialog(session, &expired, &focus, &theme, cx));
    let pending_questions =
        (asked.is_none() && session.is_codex()).then(|| codex::pending_questions(&lines)).flatten().map(|label| {
            div()
                .id("codex-questions")
                .mx(px(10.0))
                .mb(px(8.0))
                .px(px(8.0))
                .py(px(6.0))
                .border_1()
                .border_color(theme.orange)
                .text_color(theme.orange)
                .cursor_pointer()
                .hover(|style| style.bg(theme.hover))
                .child(format!("? {label} · answer"))
                .on_click(cx.listener(|session, _, _, cx| session.input(b"\x1b[1;2D", cx)))
        });
    let card = asked.map(|(top, last)| {
        let marked = |row| session.terminal.marked(row);
        let paint = Paint {
            theme: &theme,
            range: None,
            runs: &Default::default(),
            links: &session.chat.links,
            tabs: &Default::default(),
            size,
            session: cx.entity().downgrade(),
            query: "",
            current: None,
            code: &session.chat.code,
            images: &[],
            hover: session.chat.hover.as_ref(),
        };
        let columns = (session.terminal.size().cols, session.is_codex());
        let (card, said) = question(&lines, top, last, columns, marked, &paint, cx);
        session.look_up(said, Vec::new(), cx);
        card
    });
    let entering = &mut session.chat.entering;
    let tasks = entering.enter(enter::Part::Tasks, tasks, crate::motion::BASE, crate::motion::FAR);
    let edits = entering.enter(enter::Part::Edits, edits, crate::motion::BASE, crate::motion::FAR);
    let notice = entering.enter(enter::Part::CacheDialog, notice, crate::motion::BASE, crate::motion::FAR);
    let pending_questions = pending_questions.map(IntoElement::into_any_element);
    let pending_questions =
        entering.enter(enter::Part::PendingQuestions, pending_questions, crate::motion::BASE, crate::motion::FAR);
    let approval = entering.enter(enter::Part::Approval, approval, crate::motion::BASE, crate::motion::FAR);
    let card = entering.enter(enter::Part::Question, card, crate::motion::BASE, crate::motion::FAR);
    let replying = session.chat.reply.is_some();
    let attached = !session.chat.attachments.is_empty() || !image_words(&composer.read(cx).text).is_empty();
    session.chat.entering.show(enter::Part::Reply, replying);
    session.chat.entering.show(enter::Part::Attachments, attached);
    session.chat.entering.show(enter::Part::Completion, session.chat.completion.is_some());
    let selecting = session.chat.selection.menu.filter(|_| session.chat.selection.ordered().is_some());
    let selecting = session.chat.entering.selection.follow(selecting.as_ref(), |old, new| old == new, window, cx);
    let hides = card.is_some() && writing.is_none();
    let input = (!hides).then(|| composer_box(session, composer, session.chat.mode.clone(), false, &theme, cx));
    let header = crate::subagents::header(session, &theme, cx);
    let column = column(fresh, options.width)
        .h_full()
        .text_size(px(size))
        .line_height(px(line))
        .when(fresh, |this| {
            let grown = if session.is_running() { 0.0 } else { line * 2.0 + 16.0 };
            this.justify_center().pb(px((80.0 - grown).max(0.0)))
        })
        .children(header)
        .child(body)
        .child(bar)
        .children(tasks)
        .children(edits)
        .children(notice)
        .children(pending_questions)
        .children(approval)
        .children(card)
        .children(input);
    let loaded = session.chat.length.is_some();
    session.chat.entering.end(loaded, window);
    let tint = theme.hover;
    div()
        .id(SharedString::from(format!("chat-{id}")))
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(theme.background)
        .child(div().absolute().top_0().left_0().size_full().child(session.terminal_area(window, cx)))
        .child(
            div()
                .id(SharedString::from(format!("chat-history-{id}")))
                .occlude()
                .when(session.nucleus, |this| {
                    this.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|_, event: &gpui::MouseDownEvent, _, cx| {
                            cx.emit(crate::session::SessionEvent::CanvasMenu(event.position))
                        }),
                    )
                })
                .when(!fresh && session.chat.agent.is_none(), |this| {
                    this.on_scroll(cx.listener(|session, event: &gpui::ScrollEvent, _, cx| {
                        let Some(list) = &session.chat.list else { return };
                        let bounds = list.viewport_bounds();
                        if bounds.contains(&event.position)
                            || !(bounds.top()..bounds.bottom()).contains(&event.position.y)
                        {
                            return;
                        }
                        let delta = event.delta.pixel_delta(px(20.0));
                        list.set_offset_from_scrollbar(list.scroll_px_offset_for_scrollbar() + delta);
                        session.chat.stepped = None;
                        session.chat.selection.menu = None;
                        session.chat.entering.stop_glide();
                        cx.notify();
                    }))
                })
                .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.bg(tint))
                .drag_over::<crate::file_ops::DraggedPath>(move |style, _, _, _| style.bg(tint))
                .drag_over::<crate::file_view::DraggedFile>(move |style, _, _, _| style.bg(tint))
                .on_drop(
                    cx.listener(|session, paths: &gpui::ExternalPaths, _, cx| {
                        session.attach(paths.paths().to_vec(), cx)
                    }),
                )
                .on_drop(cx.listener(|session, drag: &crate::file_ops::DraggedPath, window, cx| {
                    session.attach_project_file(drag.path.clone(), window, cx)
                }))
                .on_drop(cx.listener(|session, drag: &crate::file_view::DraggedFile, window, cx| {
                    session.attach_project_file(drag.path(), window, cx)
                }))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .bg(theme.background)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |session, event: &gpui::MouseDownEvent, window, cx| {
                        session.focus_view(window, cx);
                        if session.chat.agent.is_some()
                            || session.chat.fresh()
                            || list_state.viewport_bounds().contains(&event.position)
                        {
                            session.chat.selection.press(event.position, event.click_count);
                        } else {
                            session.chat.selection.clear();
                            session.chat.selection.pressed = Some(event.position);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(|session, event: &gpui::MouseMoveEvent, _, cx| {
                    if session.chat.selection.pressed.is_none() {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left) {
                        session.chat.selection.drag(event.position);
                    } else {
                        session.chat.selection.release(event.position);
                    }
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|session, event: &gpui::MouseUpEvent, _, cx| {
                        session.chat.selection.release(event.position);
                        cx.notify();
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|session, event: &gpui::MouseUpEvent, _, cx| {
                        if session.chat.selection.pressed.is_some() {
                            session.chat.selection.release(event.position);
                            cx.notify();
                        }
                    }),
                )
                .on_action(cx.listener(|session, _: &crate::text_input::Copy, _, cx| session.copy_selection(cx)))
                .on_action(cx.listener(|session, _: &crate::commands::Copy, _, cx| session.copy_selection(cx)))
                .child(column)
                .children(selecting.map(|(position, pose)| selection_menu(position, pose, &theme, cx))),
        )
        .children(session.find_bar(window, cx))
        .child(hover_layer)
        .key_context("Chat")
        .on_action(cx.listener(|session, _: &PageUp, _, cx| page(session, false, cx)))
        .on_action(cx.listener(|session, _: &PageDown, _, cx| page(session, true, cx)))
        .on_action(cx.listener(|session, _: &PreviousPrompt, _, cx| step_prompt(session, false, cx)))
        .on_action(cx.listener(|session, _: &NextPrompt, _, cx| step_prompt(session, true, cx)))
        .on_action(cx.listener(|session, _: &crate::commands::Find, window, cx| session.open_find(window, cx)))
        .on_action(cx.listener(|session, _: &crate::commands::FindNext, _, cx| session.find_step(1, cx)))
        .on_action(cx.listener(|session, _: &crate::commands::FindPrevious, _, cx| session.find_step(-1, cx)))
        .into_any_element()
}

fn selection_menu(
    position: gpui::Point<gpui::Pixels>,
    pose: crate::motion::Pose,
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let button = |glyph: &str, name: &'static str| {
        div()
            .id(name)
            .px(px(6.0))
            .text_color(theme.text)
            .hover(|style| style.bg(theme.hover).text_color(theme.accent))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(format!("{glyph} {name}"))
    };
    let menu = div()
        .occlude()
        .flex()
        .gap(px(2.0))
        .p(px(2.0))
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .child(
            button(icons::REPLY, "reply")
                .on_click(cx.listener(|session, _, window, cx| session.reply_selection(window, cx))),
        )
        .child(button(icons::COPY, "copy").on_click(cx.listener(|session, _, _, cx| session.copy_selection(cx))));
    let anchored = gpui::anchored()
        .position(position + gpui::point(px(0.0), px(14.0)))
        .snap_to_window_with_margin(px(8.0))
        .child(div().child(pose.show(menu, -crate::motion::NEAR)));
    gpui::deferred(anchored).with_priority(1).into_any_element()
}

const FRESH_COLUMN: f32 = 720.0;
pub(crate) const ARRIVING: usize = 4;

pub(crate) const EDGE: gpui::Pixels = px(10.0);
const TOOL_PAD: gpui::Pixels = px(6.0);
const TOOL_GAP: gpui::Pixels = px(6.0);

pub fn column(fresh: bool, width: crate::settings::ChatWidth) -> gpui::Div {
    div()
        .w_full()
        .when_some(width.points(), |this, width| this.max_w(px(width)))
        .flex()
        .flex_col()
        .when(fresh, |this| this.max_w(px(FRESH_COLUMN)).px(px(40.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_text::Inline;
    use crate::measured;

    mod visual_replay;

    struct Start(Option<Duration>);

    impl gpui::Render for Start {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let theme = crate::theme::resolve("nucli-dark", true, &[]);
            let text = measured::mark("text", div().child("what should it do?"));
            let line = caption(self.0, text, &theme).into_any_element();
            div().flex().flex_col().items_center().child(measured::mark("line", div().child(line)))
        }
    }

    #[gpui::test]
    fn the_start_of_an_empty_chat_moves_nothing(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Start(None));
        let mut shown = |silent: Option<u64>| {
            measured::clear();
            view.update(cx, |start, cx| {
                start.0 = silent.map(Duration::from_millis);
                cx.notify();
            });
            cx.run_until_parked();
            (measured::size("line").unwrap().height, measured::size("text").is_some())
        };
        let (height, _) = shown(None);
        assert!(height > px(0.0));
        assert_eq!(shown(Some(50)).0, height);
        assert_eq!(shown(Some(300)), (height, false));
        assert_eq!(shown(None), (height, true));
    }

    #[test]
    fn finds_the_prompt_a_rewind_puts_back() {
        let messages = [Message::new(Role::User, "fix the\nlong bug"), Message::new(Role::Assistant, "done")];
        let rows = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(restored(&rows("> fix the\n  long bug"), &messages, None).as_deref(), Some("fix the\nlong bug"));
        assert_eq!(restored(&rows("> "), &messages, None), None);
        assert_eq!(restored(&rows("> done"), &messages, None), None);
        assert_eq!(restored(&rows("> Auto mode: edits auto-approved"), &messages, None), None);
    }

    #[test]
    fn puts_reactions_on_their_messages() {
        let mut chat = Chat::default();
        let mut messages =
            vec![Message::new(Role::User, "Swap beds 1 and 2."), Message::new(Role::Assistant, "[react 👌]\nSwapped.")];
        chat.update(1, messages.clone());
        assert_eq!(chat.messages[1].text, "Swapped.");
        assert_eq!(chat.placed.shown, std::collections::HashMap::from([(0, "👌")]));
        let (kept, on) = chat.reactions.choose(1, "🎉", &crate::messages::turns(&chat.messages), &chat.placed).unwrap();
        assert!(on);
        chat.keep_reactions(vec![kept]);
        assert_eq!(chat.marks().len(), 2);
        messages.push(Message::new(Role::User, "[react 🎉]"));
        chat.update(2, messages);
        assert_eq!(chat.placed.shown, std::collections::HashMap::from([(0, "👌"), (1, "🎉")]));
        assert!(chat.reactions.kept().is_empty());
        assert_eq!(chat.rows.iter().filter(|row| matches!(row, Row::Message(_))).count(), 2);
    }

    #[test]
    fn a_sent_reaction_is_taken_by_the_same_reaction() {
        let now = |text: &str| Message { at: Some(std::time::SystemTime::now()), ..Message::new(Role::User, text) };
        let alone = Sent::new("[react 👍]");
        assert!(alone.taken_by(&now("[react 👍]")));
        assert!(!alone.taken_by(&now("[react 👎]")));
        assert!(!alone.taken_by(&now("Go on.")));
        let told = Sent::new("[react 👍]\nGo on.");
        assert!(told.taken_by(&now("[react 👍]\nGo on.")));
        assert!(!told.taken_by(&now("Go on.")));
        let pictured =
            Sent { images: vec!["/tmp/gate.png".into()], ..Sent::new("[react 👍 \"Sown\"]\n[react 🎉]") };
        let mut both = now("[Image #6] [react 👍 \"Sown\"]\n[react 🎉]");
        assert!(pictured.taken_by(&both));
        both.lift();
        assert!(pictured.taken_by(&both) && both.reactions.len() == 2 && both.text == "[Image #6]");
    }

    #[test]
    fn marks_only_new_rows_as_arriving() {
        let said = |count: usize| (0..count).map(|_| Message::new(Role::Assistant, "hello")).collect::<Vec<_>>();
        let range = |chat: &Chat| chat.arrived.clone().map(|(range, _)| range);
        let mut chat = Chat::default();
        chat.update(1, said(10));
        assert_eq!(range(&chat), None);
        chat.update(2, said(11));
        assert_eq!(range(&chat), Some(10..11));
        chat.update(3, said(30));
        assert_eq!(range(&chat), Some(10..11));
    }

    #[test]
    fn queued_messages_sent_as_one_are_taken_together() {
        let sent = |text: &str| Sent::new(text);
        let mut chat = Chat { outgoing: vec![sent("two"), sent("three"), sent("four")], ..Chat::default() };
        chat.update(1, vec![Message::new(Role::User, "one")]);
        assert_eq!(chat.outgoing.len(), 3);
        chat.update(2, vec![Message::new(Role::User, "one"), Message::new(Role::User, "two\nthree")]);
        assert_eq!(chat.outgoing.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>(), ["four"]);
    }

    #[test]
    fn recalling_sent_messages_keeps_the_draft() {
        let sent = ["first".to_string(), "second".to_string()];
        let browsing = |index: usize, draft: &str| Some((index, draft.to_string()));
        assert_eq!(recall_step(&sent, None, false, "draft"), None);
        assert_eq!(recall_step(&sent, None, true, "draft"), Some((browsing(1, "draft"), "second".into())));
        let at_second = (1, "draft".to_string());
        assert_eq!(recall_step(&sent, Some(&at_second), true, "second"), Some((browsing(0, "draft"), "first".into())));
        assert_eq!(
            recall_step(&sent, Some(&(0, "draft".into())), false, "first"),
            Some((browsing(1, "draft"), "second".into()))
        );
        assert_eq!(recall_step(&sent, Some(&at_second), false, "second"), Some((None, "draft".into())));
        assert_eq!(recall_step(&sent, Some(&at_second), false, ""), Some((None, "draft".into())));
        assert_eq!(recall_step(&sent, Some(&at_second), true, "second, edited"), None);
        assert_eq!(recall_step(&sent, Some(&at_second), false, "second, edited"), None);
        assert_eq!(
            recall_step(&sent, Some(&(1, String::new())), true, "second, edited"),
            Some((browsing(1, "second, edited"), "second".into()))
        );
        assert_eq!(recall_step(&[], None, true, "draft"), None);
        assert_eq!(recall_step(&[], Some(&(3, "draft".into())), false, ""), Some((None, "draft".into())));
    }

    #[test]
    fn matches_sent_messages_with_their_images() {
        let image = PathBuf::from("/tmp/nucli-paste/a/image.png");
        let sent = |text: &str| Sent {
            text: text.to_string(),
            at: crate::terminal::now_ms(),
            images: vec![image.clone()],
            pictures: Vec::new(),
            after: None,
            now: false,
            held: false,
            uploading: false,
            codex: None,
            origin: None,
        };
        let now = |text: &str| Message { at: Some(std::time::SystemTime::now()), ..Message::new(Role::User, text) };
        assert_eq!(sent("look").typed(), "look\n\n/tmp/nucli-paste/a/image.png");
        assert!(sent("look").taken_by(&now("look\n\n[Image #3]")));
        assert!(sent("look  here").taken_by(&now("> quote\n\nlook\nhere [Image #1]")));
        assert!(sent("look").taken_by(&now("look\n\n/tmp/nucli-paste/a/image.png")));
        assert!(sent("").taken_by(&now("[Image #2]")));
        assert!(sent("> [Image #1] look\n\nagain").taken_by(&now("> [Image #1] look\n\nagain")));
        assert!(!sent("").taken_by(&now("something else")));
        let old = Message { at: Some(std::time::UNIX_EPOCH), ..Message::new(Role::User, "[Image #1]") };
        assert!(!sent("").taken_by(&old));
        assert_eq!(untag("a [Image #12] b [Image #x]"), "a   b [Image #x]");
    }

    #[test]
    fn matches_sent_commands_as_claude_code_records_them() {
        let now = |text: &str| Message { at: Some(std::time::SystemTime::now()), ..Message::new(Role::User, text) };
        for typed in ["!gh status", "! gh status", "!   gh status", "  !  gh   status  ", "!\tgh status\n"] {
            assert!(Sent::new(typed).taken_by(&now("!gh status")), "{typed:?}");
            assert!(Sent::new(typed).taken_by(&now("! gh status")), "{typed:?}");
        }
        assert!(Sent::new("! echo a\n  echo b").taken_by(&now("!echo a\necho b")));
        assert!(Sent::new("!echo a\necho b").taken_by(&now("!echo a\n  echo b")));
        assert!(Sent::new("/model opus").taken_by(&now("/model opus")));
        assert!(Sent::new("/model   opus ").taken_by(&now("/model opus")));
        assert!(Sent::new("/clear").taken_by(&now("/clear ")));
        assert!(Sent::new("  look here  ").taken_by(&now("look here")));
        assert!(!Sent::new("! gh status").taken_by(&now("!gh statuses")));
        assert!(!Sent::new("! gh status").taken_by(&now("gh status")));
        let old = Message { at: Some(std::time::UNIX_EPOCH), ..Message::new(Role::User, "!gh status") };
        assert!(!Sent::new("! gh status").taken_by(&old));
    }

    #[test]
    fn tells_commands_from_messages() {
        assert_eq!(command("!ls"), Some(Command::Shell));
        assert_eq!(command("!! pwd"), Some(Command::Shell));
        assert_eq!(command("/model opus"), Some(Command::Slash));
        assert_eq!(command("/plugin:skill x"), Some(Command::Slash));
        assert_eq!(command("/clear"), Some(Command::Slash));
        assert_eq!(command("/tmp/a/image.png"), None);
        assert_eq!(command("/Users/x/a.rs is broken"), None);
        assert_eq!(command("/ model"), None);
        assert_eq!(command("/"), None);
        assert_eq!(command("look at /model"), None);
        assert!(Sent::new("!! pwd").taken_by(&Message::new(Role::User, "!!pwd")));
    }

    #[test]
    fn codex_waits_for_terminal_receipts_and_new_user_records() {
        let fixture = include_str!("fixtures/codex-delivery.jsonl");
        let mut chat = Chat::default();
        let first = fixture.lines().take(5).collect::<Vec<_>>().join("\n") + "\n";
        let path = std::env::temp_dir().join(format!("nucli-codex-pending-{}.jsonl", std::process::id()));
        std::fs::write(&path, &first).unwrap();
        let transcript = || crate::messages::read(&path, crate::transcript::Format::Codex);
        chat.update(first.len() as u64, transcript());
        let pending = |text| {
            let codex = CodexSubmission::new(true);
            codex.dispatch.set(Dispatch::Unconfirmed);
            Sent {
                codex: Some(codex),
                after: Some(2),
                at: crate::usage::parse_time_precise("2026-12-01T10:00:02.500Z")
                    .unwrap()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64,
                ..Sent::new(text)
            }
        };
        chat.outgoing = vec![pending("Check sample B."), pending("Check sample B."), pending("/status")];

        let terminal_size = crate::terminal::GridSize { cols: 80, rows: 24, cell_width: 8.0, cell_height: 16.0 };
        let (mut terminal, _events, _feeds) =
            crate::terminal::Terminal::mirror(terminal_size, Default::default(), Box::new(|_| true));
        let mut screen = |bytes: &[u8]| {
            terminal.feed(b"\x1b[2J\x1b[H");
            terminal.feed(bytes);
            terminal.screen_lines()
        };
        let queued = screen(
            "• Working\r\n\r\n• Queued follow-up inputs\r\n  ↳ Check sample B.\r\n  ↳ Check sample B.\r\n  ↳ /status\r\n\r\n› "
                .as_bytes(),
        );
        assert!(chat.codex_screen(queued.clone()).0);
        assert!(!chat.codex_screen(queued).0);
        assert_eq!(chat.outgoing.len(), 3);
        assert!(chat.outgoing.iter().all(|sent| sent.pending_label() == Some("queued")));

        let status = screen(b"  >_ Session status\r\n\r\n  Overview   Configuration   Session");
        assert!(chat.codex_screen(status.clone()).0);
        assert_eq!(chat.outgoing.len(), 2);
        chat.outgoing.push(pending("/status"));
        assert!(
            !chat
                .codex_screen(screen("│ >_ Session status    │\r\n\r\n  Overview   Configuration   Session".as_bytes()))
                .0
        );
        assert_eq!(chat.outgoing.len(), 3);

        std::fs::write(&path, fixture).unwrap();
        chat.update(fixture.len() as u64, transcript());
        assert_eq!(
            chat.outgoing.iter().map(|sent| sent.text.as_str()).collect::<Vec<_>>(),
            ["Check sample B.", "/status"]
        );
        chat.update(fixture.len() as u64, transcript());
        assert_eq!(chat.outgoing.len(), 2);

        let unknown = "/missing";
        chat.outgoing.push(pending(unknown));
        let rejected = screen(
            "• Unrecognized command '/missing'. Type \"/\" for a list of supported commands.\r\n\r\n› /missing"
                .as_bytes(),
        );
        let (changed, returned) = chat.codex_screen(rejected);
        assert!(changed);
        assert_eq!(returned[0].text, unknown);
        assert!(chat.codex_error.as_deref().unwrap().starts_with("Unrecognized command '/missing'."));
        assert_eq!(chat.outgoing.len(), 2);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn codex_confirms_a_same_second_message_with_attachments_once() {
        let at = |time| crate::usage::parse_time_precise(time).unwrap();
        let mut chat = Chat::default();
        let mut sent = Sent::for_codex("Check screenshots", true);
        sent.at = at("2026-12-20T09:31:43.850Z").duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        sent.after = Some(0);
        sent.images = vec!["/tmp/first.png".into(), "/tmp/image two.png".into()];
        let message = |time| Message { at: Some(at(time)), ..Message::new(Role::User, sent.typed()) };
        let old = message("2026-12-20T09:31:43.100Z");
        let delivered = message("2026-12-20T09:31:43.960Z");
        chat.outgoing = vec![sent.clone(), sent];
        chat.update(1, vec![old.clone()]);
        assert_eq!(chat.outgoing.len(), 2);
        chat.update(2, vec![old.clone(), delivered.clone()]);
        assert_eq!(chat.outgoing.len(), 1);
        chat.update(2, vec![old, delivered]);
        assert_eq!(chat.outgoing.len(), 1);
    }

    #[test]
    fn codex_confirms_model_changes_and_rejects_unavailable_options() {
        let mut chat = Chat {
            outgoing: vec![
                Sent::for_codex("/model gpt-6.2-sol --reasoning=xhigh", true),
                Sent::for_codex("/model gpt-6.3-astra --reasoning=persistent", true),
            ],
            ..Chat::default()
        };
        let screen = |text: &str| text.lines().map(String::from).collect();
        assert!(!chat.codex_screen(screen("• Model changed to gpt-6.2-sol low for this session only")).0);
        assert!(chat.codex_screen(screen("• Model changed to gpt-6.2-sol xhigh for this session only")).0);
        assert_eq!(chat.outgoing.len(), 1);
        assert!(chat.codex_screen(screen("• Model changed to gpt-6.3-astra persistent\nfor this session only")).0);
        assert!(chat.outgoing.is_empty());
        chat.outgoing.push(Sent::for_codex("/model gpt-6.2-sol --reasoning=persistent", true));
        let (changed, rejected) = chat.codex_screen(screen("■ Reasoning level 'persistent' is\nunavailable for gpt-6.2-sol. Available: low,\nmedium, high, xhigh, max, ultra."));
        assert!(changed);
        assert_eq!(rejected.len(), 1);
        chat.outgoing.push(Sent::for_codex("/model not-a-model", true));
        let (_, rejected) =
            chat.codex_screen(screen("■ Model 'not-a-model' is unavailable. Use /model to see available models."));
        assert_eq!(rejected.len(), 1);
        assert!(chat.outgoing.is_empty());
    }

    #[test]
    fn codex_approvals_start_at_their_question() {
        let lines: Vec<String> = [
            "  Would you like to run the following command?",
            "",
            "  Environment: local",
            "",
            "  Reason: allow it?",
            "",
            "  $ touch x",
            "",
            "› 1. Yes, proceed (y)",
            "  2. No, and tell Codex what to do differently (esc)",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(super::codex::dialog_top(&lines, 4, 9), 0);
        assert_eq!(super::codex::dialog_top(&lines, 4, 8), 4);
    }

    #[test]
    fn codex_resumed_after_a_lost_turn_is_not_working() {
        let lost = ["■ Conversation interrupted - use /feedback".to_string(), "› Ask Codex".to_string()];
        assert!(super::codex::abandoned(&lost));
        let again = [lost[0].clone(), "• Working (3s • esc to interrupt)".to_string()];
        assert!(!super::codex::abandoned(&again));
    }

    #[test]
    fn codex_dialogs_wait_for_an_answer() {
        let screen = |text: &str| text.lines().map(String::from).collect::<Vec<String>>();
        let approval = screen(
            "• Ran tests\n\n  Would you like to run the following command?\n\n  $ touch ../outside\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do differently (esc)\n\n  Press enter to confirm or esc to cancel\n",
        );
        let nudge = screen(
            "  Approaching rate limits\n  Switch to model-small for lower credit usage?\n\n› 1. Switch to model-small\n  2. Keep current model\n\n  enter select · esc back\n",
        );
        let working =
            screen("• Working (12s • esc to interrupt)\n\n› Ask Codex to do anything\n\n  model low · ~/demo\n");
        let idle = screen("› Ask Codex to do anything\n\n  model low · ~/demo\n  ← for agents · ? for shortcuts\n");
        assert!(codex::confirms(&approval) && !codex::nudges(&approval));
        assert!(codex::confirms(&nudge) && codex::nudges(&nudge));
        assert!(!codex::confirms(&working) && !codex::confirms(&idle));
        let (top, last) = crate::strip::strip(&approval, None).unwrap();
        assert!(crate::strip::dialog(&approval, top, last));
        let pending = screen(
            "• Queued follow-up inputs\n  ? 2 questions\n    ⇧← to answer\n\n› Ask Codex to do anything\n\n  model low · ~/demo",
        );
        assert_eq!(codex::pending_questions(&pending), Some("2 questions"));
        let form = screen(
            "• Queued follow-up inputs\n\n  Color?\n\n  › 1. Red\n    2. Blue\n\n  enter submit   ⌃] skip   ⇧→ main prompt",
        );
        assert!(codex::confirms(&form));
        assert!(codex::pending_questions(&form).is_none());
        let resume = screen(
            " Resume a previous session\n\n Type to search\n\n  › 2m ago    Scratch conversation\n\n enter resume   ⌃a archive   esc exit\n ⌃o comfy   ⌃t preview   ⌃e exp   ↑/↓ browse",
        );
        assert!(codex::confirms(&resume));
        assert!(codex::locked_panel("  🔒  This conversation is open in another app          r to retry"));
    }

    #[test]
    fn codex_resolves_commands_from_their_own_terminal_output() {
        let mut chat = Chat {
            outgoing: ["/pwd", "/compact", "/model"]
                .map(|text| {
                    let codex = CodexSubmission::new(true);
                    codex.dispatch.set(Dispatch::Unconfirmed);
                    Sent { codex: Some(codex), ..Sent::new(text) }
                })
                .to_vec(),
            ..Chat::default()
        };
        let lines = |lines: &[&str]| lines.iter().map(|text| text.to_string()).collect();
        let output = ["• Current working directory: sample", "• Compacting context", "• Select Model"];
        assert!(chat.codex_screen(lines(&output)).0);
        assert_eq!(chat.outgoing.len(), 2);
        assert!(chat.codex_screen(lines(&[output[1], "  Making room to continue.", "  Select Model"])).0);
        assert!(chat.outgoing.is_empty());
        chat.outgoing.push(Sent::for_codex("/plan", true));
        assert!(chat.codex_screen(lines(&["• Model changed to gpt-6.2-sol medium for Plan mode."])).0);
        assert!(chat.outgoing.is_empty());
        chat.outgoing.push(Sent::for_codex("/plan", true));
        chat.outgoing[0].codex.as_ref().unwrap().dispatch.set(Dispatch::Unconfirmed);
        chat.codex_screen(lines(&[
            "› Ask Codex to do anything",
            "  ← for agents · ? for shortcuts  Plan mode (⇧tab to cycle)",
        ]));
        assert!(chat.outgoing.is_empty());
    }

    #[test]
    fn codex_distinguishes_queue_from_unconfirmed_dispatch() {
        let pending = |text| {
            let codex = CodexSubmission::new(true);
            codex.dispatch.set(Dispatch::Unconfirmed);
            Sent { after: Some(0), codex: Some(codex), ..Sent::new(text) }
        };
        let mut chat = Chat { outgoing: vec![pending("/silent"), pending("Check sample B.")], ..Chat::default() };
        let lines = |lines: &[&str]| lines.iter().map(|text| text.to_string()).collect();
        let screen = [
            "• Working",
            " • Messages to be submitted after next tool call (press esc to interrupt and send",
            "  immediately)",
            "  ↳ Check sample B.",
            "›",
        ];
        assert!(chat.codex_screen(lines(&screen)).0);
        assert_eq!(chat.outgoing[0].pending_label(), Some("sending"));
        assert_eq!(chat.outgoing[1].pending_label(), Some("queued"));
        assert!(!chat.outgoing[0].queued());
        assert!(chat.outgoing[1].queued());
        assert!(!chat.codex_screen(lines(&screen)).0);
        assert!(!chat.codex_screen(lines(&[">_ Session status"])).0);
        assert!(!chat.codex_screen(lines(&screen)).0);
        assert!(chat.codex_screen(lines(&["• Working", "›"])).0);
        assert_eq!(chat.outgoing[1].pending_label(), Some("sending"));
        chat.outgoing[1].at = 0;
        assert_eq!(chat.outgoing[1].pending_label(), Some("not taken yet"));
        chat.update(1, vec![Message::new(Role::User, "Check sample B.")]);
        assert_eq!(chat.outgoing.len(), 1);
        let (changed, rejected) = chat.codex_screen(lines(&["• Unrecognized command '/silent'.", "› /silent"]));
        assert!(changed);
        assert_eq!(rejected[0].text, "/silent");
        assert!(chat.outgoing.is_empty());
    }

    #[test]
    fn codex_recovers_a_wrapped_queue_message_returned_to_the_prompt() {
        let text = "A long follow-up queued while the first turn waits for its local connection to fail";
        let mut chat = Chat { outgoing: vec![Sent::for_codex(text, true)], ..Chat::default() };
        let screen = |text: &str| text.lines().map(String::from).collect::<Vec<_>>();
        let queued = screen(
            "• Queued follow-up inputs\n  ↳ A long follow-up queued while the first turn\n    waits for its local connection to fail\n    ⇧← edit last queued message\n› Ask Codex to do anything\n\n  GPT-6.2-Sol low · /work",
        );
        assert!(chat.codex_screen(queued.clone()).0);
        assert!(chat.recover_codex_draft(&queued).is_none());
        assert!(chat.outgoing[0].queued());
        let returned = screen(
            "■ Conversation interrupted - use /feedback if\nsomething went wrong\n\n› A long follow-up queued while the first turn\n  waits for its local connection to fail\n\n  GPT-6.2-Sol low · /work",
        );
        assert_eq!(chat.recover_codex_draft(&returned).unwrap().text, text);
        assert!(chat.outgoing.is_empty());
        for (text, rows) in [
            ("'/tmp/work/pond walk.mp4'", "'/tmp/work/\n    pond walk.mp4'"),
            ("/tmp/nucli-paste/gate.mp4\nlong note", "/tmp/nucli-\n    paste/gate.mp4\n    …"),
        ] {
            let mut chat = Chat { outgoing: vec![Sent::for_codex(text, true)], ..Chat::default() };
            chat.codex_screen(screen(&format!("• Queued follow-up inputs\n  ↳ {rows}\n› Ask Codex to do anything")));
            assert!(chat.outgoing[0].queued(), "{text}");
        }
    }

    #[test]
    fn codex_switch_resets_the_chat_and_keeps_submissions_after_new() {
        let mut chat = Chat::default();
        chat.update(100, vec![Message::new(Role::User, "Old conversation")]);
        chat.opened.insert(0);
        chat.codex_queue.push("Same prompt".into());
        chat.outgoing = vec![
            Sent::for_codex("Same prompt", true),
            Sent::for_codex("/new", true),
            Sent { after: Some(1), ..Sent::for_codex("Same prompt", true) },
        ];
        let messages = vec![Message::new(Role::User, "Same prompt")];
        let restored = chat.switch_codex(&messages, vec!["› Ask Codex to do anything".into()]);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].text, "Same prompt");
        assert!(chat.messages.is_empty() && chat.opened.is_empty() && chat.codex_queue.is_empty());
        assert_eq!(chat.length, None);
        assert_eq!(chat.outgoing.len(), 1);
        chat.update(100, messages);
        assert!(chat.outgoing.is_empty());
        assert_eq!(chat.messages[0].text, "Same prompt");
    }

    #[test]
    fn delivers_to_another_computer_whatever_its_clock() {
        let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
        let behind = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
        let said = |text: &str, at| Message { at: Some(at), ..Message::new(Role::User, text) };
        let mut chat = Chat::default();
        chat.update(0, vec![said("hi", behind)]);
        chat.outgoing = vec![Sent { after: Some(1), ..Sent::new("hi") }];
        chat.update(0, vec![said("hi", behind), Message::new(Role::Assistant, "hello")]);
        assert_eq!(chat.outgoing.len(), 1);
        chat.update(0, vec![said("hi", behind), Message::new(Role::Assistant, "hello"), said("hi", behind)]);
        assert!(chat.outgoing.is_empty());
        chat.outgoing = vec![Sent { after: Some(3), ..Sent::new("again") }];
        let mut messages = (*chat.messages).clone();
        messages.push(said("again", ahead));
        chat.update(0, messages);
        assert!(chat.outgoing.is_empty());
    }

    #[test]
    fn a_note_follows_the_path_of_its_file() {
        let notes = Notes::from([(PathBuf::from("/b.mp4"), "Marks".to_string())]);
        let list = |files: &[&str]| listed(&files.iter().map(|file| file.to_string()).collect::<Vec<_>>(), &notes);
        assert_eq!(list(&["/a.txt", "/b.txt"]), "/a.txt /b.txt");
        assert_eq!(noted(&list(&["/a.txt", "/b.mp4"]), &notes), "/a.txt\n/b.mp4\nMarks");
    }

    #[test]
    fn finds_image_paths_in_the_input() {
        let root = if cfg!(windows) { "C:" } else { "" };
        let text = &format!(
            "look {root}/tmp/a.png and '{root}/tmp/my shot.PNG' at @src/b.png or /tmp/c.rs\n'{root}/tmp/it'\\''s.jpg'"
        );
        let found = image_words(text);
        let paths: Vec<&str> = found.iter().map(|(_, path)| path.to_str().unwrap()).collect();
        assert_eq!(
            paths,
            [format!("{root}/tmp/a.png"), format!("{root}/tmp/my shot.PNG"), format!("{root}/tmp/it's.jpg")]
        );
        assert_eq!(text[found[1].0.clone()], format!("'{root}/tmp/my shot.PNG'"));
        assert_eq!(without_images(text, &found), "look and at @src/b.png or /tmp/c.rs\n");
        let short = &format!("{root}/tmp/a.png fix it");
        assert_eq!(without_images(short, &image_words(short)), "fix it");
    }

    #[test]
    fn groups_tool_calls_and_sums_them_up() {
        let call = |name: &str, count: usize| Message {
            call: Some(Call { name: name.to_string(), count, done: count, ..Default::default() }),
            ..Message::new(Role::Tool, name)
        };
        let messages = vec![
            Message::new(Role::User, "go"),
            call("Bash", 1),
            call("Bash", 1),
            call("Read", 1),
            call("WebSearch", 2),
            call("TodoWrite", 1),
            Message::new(Role::Assistant, "done"),
        ];
        assert_eq!(rows(&messages), vec![Row::Message(0), Row::Tools(1, 6), Row::Message(6)]);
        let calls: Vec<&Call> = messages[1..6].iter().filter_map(|message| message.call.as_ref()).collect();
        assert_eq!(summary(&calls), "Ran 2 commands, read 1 file, ran 2 web searches, used TodoWrite");
        let mut chat = Chat::default();
        chat.update(
            1,
            [messages.clone(), vec![Message::new(Role::User, "[nucli] note"), Message::new(Role::Assistant, "more")]]
                .concat(),
        );
        assert_eq!(
            chat.markdown("claude"),
            "**You**\n\ngo\n\n**claude**\n\n_Ran 2 commands, read 1 file, ran 2 web searches, used TodoWrite_\n\ndone\n\nmore"
        );
    }

    #[test]
    fn shows_the_calls_that_run_for_a_while_and_the_latest() {
        let call = |done: usize, ago: u64| Message {
            call: Some(Call { name: "Bash".into(), count: 1, done, ..Default::default() }),
            at: SystemTime::now().checked_sub(std::time::Duration::from_secs(ago)),
            ..Message::new(Role::Tool, "Bash")
        };
        assert_eq!(at_work(&[call(1, 60), call(0, 50), call(0, 50), call(1, 40)]), [1, 2]);
        assert_eq!(at_work(&[call(0, 50), call(0, 0), call(0, 0)]), [0, 2]);
        assert!(at_work(&[call(1, 50), call(1, 0)]).is_empty());
    }

    #[test]
    fn shows_the_input_only_when_the_line_cuts_it_short() {
        let short = |detail: &str, input: &str| {
            cut_short(&Call { detail: detail.into(), input: input.into(), ..Default::default() })
        };
        assert!(!short("npm test", "npm test"));
        assert!(!short("/p/a.rs", "{\n  \"file_path\": \"/p/a.rs\"\n}"));
        assert!(short("/p/a.rs", "{\n  \"file_path\": \"/p/a.rs\",\n  \"limit\": 9\n}"));
        assert!(short("Dig", "{\n  \"prompt\": \"Dig\\nand rake\"\n}"));
        assert!(short("cd shed", "cd shed\nls"));
    }

    #[test]
    fn a_single_call_opens_and_folds_with_one_click() {
        for unfolded in [false, true] {
            let mut chat = Chat::default();
            let run_open = |chat: &Chat| unfolded != chat.expanded.contains(&3);
            chat.toggle_alone(3, 3, unfolded, 0);
            assert!(chat.opened.contains(&3) && run_open(&chat));
            chat.toggle_alone(3, 3, true, 0);
            assert!(!chat.opened.contains(&3) && !run_open(&chat));
        }
    }

    #[test]
    fn sums_edits_per_file() {
        let edit = |name: &str, file: &str, added: usize, removed: usize, failed: bool| Message {
            call: Some(Call {
                name: name.to_string(),
                detail: file.to_string(),
                added,
                removed,
                failed,
                count: 1,
                done: 1,
                ..Default::default()
            }),
            ..Message::new(Role::Tool, name)
        };
        let messages = vec![
            edit("Edit", "/p/a.rs", 2, 1, false),
            edit("Read", "/p/b.rs", 0, 0, false),
            edit("Write", "/p/c.rs", 5, 0, false),
            edit("Edit", "/p/a.rs", 3, 3, false),
            edit("Edit", "/p/d.rs", 1, 1, true),
        ];
        assert_eq!(edited(&messages), vec![("/p/a.rs".to_string(), 5, 4), ("/p/c.rs".to_string(), 5, 0)]);
        let turns = vec![
            Message::new(Role::User, "fix it"),
            edit("Edit", "/p/a.rs", 2, 1, false),
            Message::new(Role::Assistant, "fixed"),
            Message::new(Role::User, "[Request interrupted by user]"),
            edit("Edit", "/p/a.rs", 1, 0, false),
            Message::new(Role::Assistant, "and more"),
            Message::new(Role::User, "explain"),
            Message::new(Role::Assistant, "it works"),
        ];
        let first = (5, vec![("/p/a.rs".to_string(), 3, 1)]);
        assert_eq!(turn_edits(&turns, false, |_| true), [first.clone()].into());
        assert_eq!(turn_edits(&turns, true, |_| true), [first].into());
        assert_eq!(turn_edits(&turns[..6], true, |_| true), Default::default());
    }

    #[test]
    fn reads_inline_marks() {
        let (text, spans) = marks("run `cargo test` and **check** it");
        assert_eq!(text, "run cargo test and check it");
        let bold = Inline { bold: true, ..Inline::default() };
        let code = Inline { code: true, ..Inline::default() };
        let italic = Inline { italic: true, ..Inline::default() };
        assert_eq!(spans, vec![(4..14, code), (19..24, bold)]);
        let (text, spans) = marks("`a**b` **");
        assert_eq!(text, "a**b ");
        assert_eq!(spans, vec![(0..4, code)]);
        let (text, spans) = marks("**close [×] `a` ×**");
        assert_eq!(text, "close [×] a ×");
        assert_eq!(
            spans,
            vec![(0..11, bold), (11..12, Inline { bold: true, code: true, ..Inline::default() }), (12..15, bold)]
        );
        let (text, spans) = marks("a *loader* and _twice_ and ~~old~~");
        assert_eq!(text, "a loader and twice and old");
        assert_eq!(
            spans,
            vec![(2..8, italic), (13..18, italic), (23..26, Inline { strike: true, ..Inline::default() })]
        );
        for plain in ["5 * 3 * 2", "my_file_name.rs", "__init__", "a ~~ b", "*", "x_"] {
            assert_eq!(marks(plain), (plain.to_string(), Vec::new()), "{plain}");
        }
    }

    #[test]
    fn older_messages_come_in_above_without_moving_the_chat() {
        let said = |index: usize| Message::new(Role::User, format!("Bed {index}"));
        let known = |from: usize, total: usize| -> Vec<Message> {
            (0..total).map(|index| if index < from { Message::missing() } else { said(index) }).collect()
        };
        let mut chat = Chat::default();
        chat.relist(0);
        chat.update(0, known(90, 100));
        let list = chat.list.clone().unwrap();
        assert_eq!((list.item_count(), list.logical_scroll_top().item_ix), (10, 10));
        list.scroll_to(gpui::ListOffset { item_ix: 4, offset_in_item: px(3.0) });
        chat.update(0, known(50, 100));
        assert_eq!((list.item_count(), list.logical_scroll_top().item_ix, chat.unseen), (50, 44, 0));
        chat.update(0, known(50, 101));
        assert_eq!((list.item_count(), list.logical_scroll_top().item_ix, chat.unseen), (51, 44, 1));
        let mut changed = known(50, 101);
        changed[94] = said(7);
        chat.update(0, changed);
        let top = list.logical_scroll_top();
        assert_eq!((list.item_count(), top.item_ix, top.offset_in_item), (51, 44, px(3.0)));
    }
}
