use alacritty_terminal::term::TermMode;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Window, div, list, px, relative,
};

use std::collections::HashSet;
use std::path::PathBuf;

use crate::messages::{Call, Message, Role};
use crate::session::{Activity, Session};
use crate::text_input::{InputEvent, TextInput};
use crate::{icons, ui};

#[derive(Default)]
pub struct Chat {
    pub capable: bool,
    pub shown: bool,
    pub length: Option<u64>,
    pub messages: Vec<Message>,
    pub outgoing: Vec<(String, u64)>,
    pub asking: bool,
    pub attachments: Vec<PathBuf>,
    pub unsent: bool,
    rows: Vec<Row>,
    expanded: HashSet<usize>,
    recall: Option<usize>,
    list: Option<ListState>,
    composer: Option<Entity<TextInput>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Message(usize),
    Tools(usize, usize),
}

impl Row {
    fn end(self) -> usize {
        match self {
            Row::Message(index) => index + 1,
            Row::Tools(_, end) => end,
        }
    }
}

fn rows(messages: &[Message]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        let start = index;
        while index < messages.len() && messages[index].role == Role::Tool {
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

impl Chat {
    pub fn update(&mut self, length: u64, messages: Vec<Message>) {
        self.length = Some(length);
        let before = self.outgoing.len();
        let users: Vec<&str> =
            messages.iter().filter(|message| message.role == Role::User).map(|message| message.text.as_str()).collect();
        self.outgoing.retain(|(text, _)| !users.iter().any(|user| user.ends_with(text.trim())));
        if self.messages != messages || before != self.outgoing.len() {
            let first = self
                .messages
                .iter()
                .zip(&messages)
                .position(|(old, new)| old != new)
                .unwrap_or(self.messages.len().min(messages.len()));
            self.messages = messages;
            let rows = rows(&self.messages);
            let row = rows.iter().position(|row| row.end() > first).unwrap_or(rows.len());
            let changed = self
                .rows
                .iter()
                .zip(&rows)
                .position(|(old, new)| old != new)
                .unwrap_or(self.rows.len().min(rows.len()));
            self.rows = rows;
            self.relist(row.min(changed));
        }
    }

    fn toggle(&mut self, start: usize, row: usize) {
        if !self.expanded.remove(&start) {
            self.expanded.insert(start);
        }
        if let Some(list) = &self.list {
            list.splice(row..row + 1, 1);
        }
    }

    fn relist(&mut self, first: usize) {
        let count = self.rows.len() + self.outgoing.len();
        match &self.list {
            Some(list) => {
                let old = list.item_count();
                let first = first.min(old).min(count);
                list.splice(first..old, count - first);
            }
            None => self.list = Some(ListState::new(count, ListAlignment::Bottom, px(400.0))),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        if let Some(composer) = &self.composer {
            let focus = composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }
}

impl Session {
    pub fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chat.capable {
            return;
        }
        self.chat.shown = !self.chat.shown;
        if self.chat.shown {
            self.chat.length = None;
            self.terminal.scroll(alacritty_terminal::grid::Scroll::Bottom);
        }
        self.focus_view(window, cx);
        cx.notify();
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
        for path in paths {
            if !self.chat.attachments.contains(&path) {
                self.chat.attachments.push(path);
            }
        }
        cx.notify();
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

    fn paste_attachment(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::ExternalPaths(paths) => self.attach(paths.paths().to_vec(), cx),
                gpui::ClipboardEntry::Image(image) => {
                    let folder = std::env::temp_dir().join("nucli-paste").join(uuid::Uuid::new_v4().to_string());
                    let file = folder.join(format!("image.{}", image.format.extension()));
                    let bytes = image.bytes.clone();
                    cx.spawn(async move |session, cx| {
                        let written = cx
                            .background_executor()
                            .spawn(async move {
                                std::fs::create_dir_all(&folder)
                                    .and_then(|_| std::fs::write(&file, bytes))
                                    .map(|_| file)
                            })
                            .await;
                        if let Ok(file) = written {
                            let _ = session.update(cx, |session, cx| session.attach(vec![file], cx));
                        }
                    })
                    .detach();
                }
                _ => {}
            }
        }
    }

    fn send_chat(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.chat.composer.clone() else { return };
        let text = composer.read(cx).text.trim().to_string();
        let paths: Vec<String> = self
            .chat
            .attachments
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .map(|path| if path.contains(char::is_whitespace) { crate::agents::quote(&path) } else { path })
            .collect();
        let text = match (text.is_empty(), paths.is_empty()) {
            (true, true) => return,
            (_, true) => text,
            (true, false) => paths.join(" "),
            (false, false) => format!("{text}\n\n{}", paths.join(" ")),
        };
        if !(self.is_running() || self.nucleus && self.exit.is_some()) {
            return;
        }
        self.chat.recall = None;
        self.chat.unsent = false;
        self.chat.attachments.clear();
        composer.update(cx, |composer, cx| composer.clear(cx));
        if self.is_running() {
            self.say(&text, cx);
            return;
        }
        let store = crate::store::store(cx);
        let Some(workspace) = store.read(cx).workspace_of(&self.id).map(|workspace| workspace.id.clone()) else {
            return;
        };
        cx.defer(move |cx| store.update(cx, |store, cx| store.restart_nucleus(&workspace, false, Some(text), cx)));
    }

    pub fn return_unsent(&mut self, cx: &mut Context<Self>) {
        let now = crate::terminal::now_ms();
        let quiet = now.saturating_sub(self.terminal.activity.last_output.load(std::sync::atomic::Ordering::Acquire));
        if self.activity != Activity::Idle || self.chat.asking || quiet < 2000 || !self.is_running() {
            return;
        }
        let stuck = |(text, at): &(String, u64)| now.saturating_sub(*at) >= 4000 && !text.starts_with(['/', '!']);
        if !self.chat.outgoing.iter().any(stuck) {
            return;
        }
        let (unsent, kept): (Vec<_>, Vec<_>) = self.chat.outgoing.drain(..).partition(stuck);
        self.chat.outgoing = kept;
        let lines: usize = unsent.iter().map(|(text, _)| text.lines().count() + 1).sum();
        let clear: Vec<u8> = std::iter::once(5).chain(std::iter::repeat_n(21, lines * 2 + 2)).collect();
        self.terminal.write(&clear);
        let composer = self.composer(cx);
        composer.update(cx, |composer, cx| {
            let draft = composer.text.trim().to_string();
            let text = unsent.into_iter().map(|(text, _)| text).chain((!draft.is_empty()).then_some(draft));
            let text = text.collect::<Vec<_>>().join("\n\n");
            composer.clear(cx);
            composer.insert(&text, cx);
        });
        self.chat.unsent = true;
        let count = self.chat.rows.len() + self.chat.outgoing.len();
        self.chat.relist(count);
        cx.notify();
    }

    pub fn say(&mut self, text: &str, cx: &mut Context<Self>) {
        self.type_message(text, cx);
        self.chat.outgoing.push((text.to_string(), crate::terminal::now_ms()));
        let last = self.chat.rows.len() + self.chat.outgoing.len() - 1;
        self.chat.relist(last);
        cx.notify();
    }

    fn recall(&mut self, older: bool, cx: &mut Context<Self>) {
        let sent: Vec<String> = self
            .chat
            .messages
            .iter()
            .filter(|message| {
                message.role == Role::User
                    && !["[nucli]", "[Request interrupted"].iter().any(|prefix| message.text.starts_with(prefix))
            })
            .map(|message| message.text.clone())
            .chain(self.chat.outgoing.iter().map(|(text, _)| text.clone()))
            .collect();
        let Some(composer) = self.chat.composer.clone() else { return };
        if sent.is_empty() {
            return;
        }
        let index = match (self.chat.recall, older) {
            (None, true) => Some(sent.len() - 1),
            (None, false) => None,
            (Some(index), true) => Some(index.saturating_sub(1)),
            (Some(index), false) => (index + 1 < sent.len()).then_some(index + 1),
        };
        self.chat.recall = index;
        let text = index.map(|index| sent[index].clone()).unwrap_or_default();
        composer.update(cx, |composer, cx| {
            composer.clear(cx);
            composer.insert(&text, cx);
        });
    }

    fn composer(&mut self, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(composer) = &self.chat.composer {
            return composer.clone();
        }
        let placeholder = if self.nucleus {
            "message the nucleus".to_string()
        } else {
            format!("message {}", self.profile.as_deref().unwrap_or("the agent"))
        };
        let composer = cx.new(|cx| TextInput::new(&placeholder, cx).multiline());
        cx.subscribe(&composer, |session, _, event: &InputEvent, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Submit => session.send_chat(cx),
            InputEvent::Cancel if session.activity == Activity::Working => session.terminal.write(b"\x1b"),
            InputEvent::Up => session.recall(true, cx),
            InputEvent::Down => session.recall(false, cx),
            _ => {}
        })
        .detach();
        self.chat.composer = Some(composer.clone());
        composer
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Bold,
    Code,
}

fn marks(line: &str) -> (String, Vec<(std::ops::Range<usize>, bool, bool)>) {
    let mut text = String::new();
    let mut spans = Vec::new();
    let (mut bold, mut code): (Option<usize>, Option<usize>) = (None, None);
    let mut index = 0;
    while let Some(rest) = line.get(index..).filter(|rest| !rest.is_empty()) {
        if code.is_none() && rest.starts_with("**") {
            match bold.take() {
                Some(start) => spans.push((start..text.len(), Mark::Bold)),
                None => bold = Some(text.len()),
            }
            index += 2;
            continue;
        }
        if rest.starts_with('`') {
            match code.take() {
                Some(start) => spans.push((start..text.len(), Mark::Code)),
                None => code = Some(text.len()),
            }
            index += 1;
            continue;
        }
        let character = rest.chars().next().unwrap_or(' ');
        text.push(character);
        index += character.len_utf8();
    }
    spans.retain(|(range, _)| !range.is_empty());
    let mut points: Vec<usize> = spans.iter().flat_map(|(range, _)| [range.start, range.end]).collect();
    points.sort();
    points.dedup();
    let flat = points
        .windows(2)
        .filter_map(|pair| {
            let range = pair[0]..pair[1];
            let covers = |mark: Mark| {
                spans.iter().any(|(span, kind)| *kind == mark && span.start <= range.start && range.end <= span.end)
            };
            let (bold, code) = (covers(Mark::Bold), covers(Mark::Code));
            (bold || code).then_some((range, bold, code))
        })
        .collect();
    (text, flat)
}

fn inline(line: &str, theme: &crate::theme::Theme) -> StyledText {
    let (text, spans) = marks(line);
    StyledText::new(text).with_highlights(spans.into_iter().map(|(range, bold, code)| {
        let style = HighlightStyle {
            font_weight: bold.then_some(FontWeight::BOLD),
            color: code.then_some(theme.accent),
            ..Default::default()
        };
        (range, style)
    }))
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.replace("\\|", "\u{0}").split('|').map(|cell| cell.trim().replace('\u{0}', "|")).collect()
}

fn alignments(line: &str) -> Option<Vec<(bool, bool)>> {
    let cells = cells(line);
    cells
        .iter()
        .all(|cell| cell.contains('-') && cell.chars().all(|character| character == '-' || character == ':'))
        .then(|| cells.iter().map(|cell| (cell.starts_with(':'), cell.ends_with(':'))).collect())
}

fn table(rows: &[Vec<String>], aligns: &[(bool, bool)], id: String, theme: &crate::theme::Theme) -> AnyElement {
    let columns = aligns.iter().enumerate().map(|(column, &(left, right))| {
        let cells = rows.iter().enumerate().map(move |(row, cells)| {
            let text = cells.get(column).filter(|text| !text.is_empty()).map_or(" ", String::as_str);
            div()
                .w_full()
                .flex()
                .px(px(8.0))
                .whitespace_nowrap()
                .when(right && left, |this| this.justify_center())
                .when(right && !left, |this| this.justify_end())
                .when(row == 0, |this| this.font_weight(FontWeight::BOLD).border_b_1().border_color(theme.border))
                .child(inline(text, theme))
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .when(column > 0, |this| this.border_l_1().border_color(theme.border))
            .children(cells)
    });
    div()
        .pt(px(2.0))
        .pb(px(2.0))
        .child(
            div()
                .id(SharedString::from(id))
                .flex()
                .max_w_full()
                .overflow_x_scroll()
                .border_1()
                .border_color(theme.border)
                .children(columns),
        )
        .into_any_element()
}

fn markdown(text: &str, index: usize, theme: &crate::theme::Theme) -> gpui::Div {
    let mut column = div().flex().flex_col();
    let mut fenced = false;
    let lines: Vec<&str> = text.lines().collect();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        if !fenced
            && line.trim_start().starts_with('|')
            && let Some(aligns) = lines.get(at).and_then(|next| alignments(next))
        {
            let mut rows = vec![cells(line)];
            at += 1;
            while let Some(row) = lines.get(at).filter(|row| row.trim_start().starts_with('|')) {
                rows.push(cells(row));
                at += 1;
            }
            column = column.child(table(&rows, &aligns, format!("chat-table-{index}-{at}"), theme));
            continue;
        }
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            column =
                column.child(div().px(px(8.0)).bg(theme.background).text_color(theme.muted).child(line.to_string()));
            continue;
        }
        let trimmed = line.trim_start();
        column = column.child(if trimmed.is_empty() {
            div().h(px(6.0))
        } else if let Some(heading) =
            trimmed.strip_prefix("### ").or(trimmed.strip_prefix("## ")).or(trimmed.strip_prefix("# "))
        {
            div().pt(px(4.0)).font_weight(FontWeight::BOLD).child(inline(heading, theme))
        } else if let Some(item) = trimmed.strip_prefix("- ").or(trimmed.strip_prefix("* ")) {
            let depth = (line.len() - trimmed.len()) as f32;
            div()
                .flex()
                .pl(px(depth * 4.0))
                .child(div().flex_none().w(px(16.0)).text_color(theme.faint).child("•"))
                .child(div().flex_1().min_w_0().child(inline(item, theme)))
        } else {
            div().child(inline(line, theme))
        });
    }
    column
}

struct Look<'a> {
    theme: &'a crate::theme::Theme,
    project: String,
    live: usize,
    spinner: &'static str,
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

fn title(call: &Call, look: &Look) -> gpui::Div {
    let detail = call.detail.replace(&look.project, "");
    div()
        .flex()
        .child(div().flex_none().font_weight(FontWeight::BOLD).child(call.name.clone()))
        .when(!detail.is_empty(), |this| {
            this.child(div().min_w_0().truncate().text_color(look.theme.muted).child(format!("({detail})")))
        })
}

fn call(message: &Message, index: usize, look: &Look) -> AnyElement {
    let theme = look.theme;
    let call = message.call.clone().unwrap_or_default();
    let running = call.done < call.count && index >= look.live;
    let (bullet, color) = match () {
        _ if call.failed => ("●", theme.red),
        _ if running => (look.spinner, theme.accent),
        _ if call.result.is_some() => ("●", theme.green),
        _ => ("●", theme.faint),
    };
    let line = match &call.server {
        Some(server) if call.count > 1 => {
            let (verb, end) = if running { ("Calling", "…") } else { ("Called", "") };
            let text = format!("{verb} {server} {} times{end}", call.count);
            let bold = verb.len() + 1..verb.len() + 1 + server.len();
            let style =
                HighlightStyle { font_weight: Some(FontWeight::BOLD), color: Some(theme.text), ..Default::default() };
            div().text_color(theme.muted).child(StyledText::new(text).with_highlights([(bold, style)]))
        }
        _ => title(&call, look),
    };
    let header = div()
        .flex()
        .gap(px(8.0))
        .child(div().flex_none().text_color(color).child(bullet))
        .child(line.min_w_0().truncate())
        .children(counts(call.added, call.removed, theme));
    let result = call.result.clone().filter(|_| call.count == 1).map(|result| {
        div()
            .flex()
            .gap(px(8.0))
            .pl(px(4.0))
            .text_color(if call.failed { theme.red } else { theme.faint })
            .child(div().flex_none().child("⎿"))
            .child(div().flex_1().min_w_0().truncate().child(result))
    });
    let diff = (!call.diff.is_empty()).then(|| {
        div().ml(px(20.0)).mt(px(2.0)).px(px(6.0)).bg(theme.surface).children(call.diff.iter().map(|line| {
            let color = match line.chars().next() {
                Some('+') => theme.green,
                Some('-') => theme.red,
                _ => theme.muted,
            };
            div().whitespace_nowrap().truncate().text_color(color).child(line.replace('\t', "    "))
        }))
    });
    div().w_full().px(px(6.0)).pt(px(4.0)).child(header).children(result).children(diff).into_any_element()
}

enum Tally {
    Count(&'static str, &'static str),
    Named(&'static str, String),
}

fn tally(call: &Call) -> Tally {
    if let Some(server) = &call.server {
        return Tally::Named("called", server.clone());
    }
    match call.name.as_str() {
        "Bash" | "bash" | "shell" | "exec_command" | "local_shell" | "run_shell_command" => {
            Tally::Count("ran", "command")
        }
        "Read" | "read" | "read_file" | "read_many_files" => Tally::Count("read", "file"),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "edit" | "write" | "write_file" | "replace"
        | "apply_patch" => Tally::Count("edited", "file"),
        "Grep" | "Glob" | "grep" | "glob" | "find" | "ls" | "search_file_content" | "list_directory" => {
            Tally::Count("searched for", "pattern")
        }
        "WebSearch" | "web_search" | "google_web_search" => Tally::Count("ran", "web search"),
        "WebFetch" | "web_fetch" => Tally::Count("fetched", "page"),
        "Skill" => Tally::Count("loaded", "skill"),
        "Agent" | "Task" => Tally::Count("ran", "agent"),
        other => Tally::Named("used", other.to_string()),
    }
}

fn summary(calls: &[&Call]) -> String {
    let mut parts: Vec<(Tally, usize)> = Vec::new();
    for call in calls {
        let kind = tally(call);
        let same = |other: &Tally| match (other, &kind) {
            (Tally::Count(a, b), Tally::Count(c, d)) => a == c && b == d,
            (Tally::Named(a, b), Tally::Named(c, d)) => a == c && b == d,
            _ => false,
        };
        match parts.iter_mut().find(|(other, _)| same(other)) {
            Some((_, count)) => *count += call.count,
            None => parts.push((kind, call.count)),
        }
    }
    let text = parts
        .iter()
        .map(|(kind, count)| match kind {
            Tally::Count(verb, noun) => {
                let plural = match () {
                    _ if *count == 1 => String::new(),
                    _ if noun.ends_with("ch") || noun.ends_with("sh") || noun.ends_with('s') => "es".into(),
                    _ => "s".into(),
                };
                format!("{verb} {count} {noun}{plural}")
            }
            Tally::Named(verb, name) if *count == 1 => format!("{verb} {name}"),
            Tally::Named(verb, name) => format!("{verb} {name} {count} times"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn tools(
    messages: &[Message],
    start: usize,
    row: usize,
    open: bool,
    look: &Look,
    session: gpui::WeakEntity<Session>,
) -> AnyElement {
    let theme = look.theme;
    let calls: Vec<&Call> = messages.iter().filter_map(|message| message.call.as_ref()).collect();
    let pending = calls.iter().any(|call| call.done < call.count);
    let live = start >= look.live && pending;
    let (bullet, color) = match () {
        _ if live => (look.spinner, theme.accent),
        _ if calls.iter().any(|call| call.failed) => ("●", theme.red),
        _ if !pending => ("●", theme.green),
        _ => ("●", theme.faint),
    };
    let single = calls.len() == 1 && calls[0].count == 1 && calls[0].server.is_none();
    let line = match calls.last() {
        Some(call) if live || single => title(call, look),
        _ => div().text_color(theme.muted).child(summary(&calls)),
    };
    let added = calls.iter().map(|call| call.added).sum();
    let removed = calls.iter().map(|call| call.removed).sum();
    let header = div()
        .id(SharedString::from(format!("chat-tools-{start}")))
        .flex()
        .gap(px(8.0))
        .px(px(6.0))
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().text_color(color).child(bullet))
        .max_w_full()
        .child(line.min_w_0().truncate())
        .children(counts(added, removed, theme))
        .child(div().flex_none().text_color(theme.muted).child(if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        }))
        .on_click(move |_, _, cx| {
            let _ = session.update(cx, |session, cx| {
                session.chat.toggle(start, row);
                cx.notify();
            });
        });
    let body = open.then(|| {
        div()
            .w_full()
            .ml(px(10.0))
            .pl(px(4.0))
            .border_l_1()
            .border_color(theme.border)
            .children(messages.iter().enumerate().map(|(offset, message)| call(message, start + offset, look)))
    });
    div()
        .w_full()
        .px(px(8.0))
        .pt(px(6.0))
        .child(div().flex().flex_col().items_start().max_w(relative(0.85)).child(header).children(body))
        .into_any_element()
}

fn bubble(message: &Message, index: usize, pending: bool, look: &Look) -> AnyElement {
    let theme = look.theme;
    let row = div().w_full().px(px(14.0)).flex();
    match message.role {
        Role::Tool => call(message, index, look),
        Role::User if message.text.starts_with("[Request interrupted by user") => row
            .pt(px(10.0))
            .justify_center()
            .text_color(theme.faint)
            .child(if message.text.contains("for tool use") { "interrupted during a tool call" } else { "interrupted" })
            .into_any_element(),
        Role::User if message.text.starts_with("[nucli]") => row
            .pt(px(10.0))
            .justify_center()
            .gap(px(6.0))
            .text_color(theme.faint)
            .child(div().flex_none().text_color(theme.accent).child(icons::NUCLEUS))
            .child(div().min_w_0().child(message.text.trim_start_matches("[nucli]").trim().to_string()))
            .into_any_element(),
        Role::User => row
            .pt(px(12.0))
            .justify_end()
            .child(
                div()
                    .max_w(relative(0.8))
                    .px(px(12.0))
                    .py(px(6.0))
                    .bg(theme.selection)
                    .when(pending, |this| this.opacity(0.6))
                    .child(message.text.clone()),
            )
            .into_any_element(),
        Role::Assistant => {
            let text = message.text.clone();
            let group = SharedString::from(format!("chat-message-{index}"));
            row.pt(px(12.0))
                .gap(px(6.0))
                .group(group.clone())
                .child(div().max_w(relative(0.85)).px(px(12.0)).py(px(6.0)).bg(theme.surface).child(markdown(
                    &message.text,
                    index,
                    theme,
                )))
                .child(
                    div()
                        .id(SharedString::from(format!("chat-copy-{index}")))
                        .flex_none()
                        .invisible()
                        .group_hover(group, |style| style.visible())
                        .text_color(theme.faint)
                        .hover(|style| style.text_color(theme.accent))
                        .child("[copy]")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))),
                )
                .into_any_element()
        }
    }
}

fn status(session: &Session, lines: &[String], theme: &crate::theme::Theme, cx: &App) -> Option<(String, gpui::Hsla)> {
    let tick = crate::store::store(cx).read(cx).tick_fast;
    let spinner = icons::SPINNER[tick % icons::SPINNER.len()];
    match (session.exit, session.activity) {
        (Some(_), _) => Some(("exited".into(), theme.red)),
        _ if session.chat.asking => Some(("? the agent asks: answer below".into(), theme.orange)),
        _ if session.chat.unsent => Some(("not delivered, it is back in the input".into(), theme.orange)),
        (_, Activity::Waiting) => Some(("? waiting for an answer".into(), theme.orange)),
        (_, Activity::Working) => Some(match crate::strip::activity(lines) {
            Some(text) => (format!("{spinner} {text}"), theme.accent),
            None => (format!("{spinner} working  [esc] interrupt"), theme.accent),
        }),
        _ if session.is_starting() => Some(("starting…".into(), theme.faint)),
        _ => None,
    }
}

fn empty(session: &Session, theme: &crate::theme::Theme, cx: &App) -> AnyElement {
    let column = div().flex().flex_col().items_center().gap(px(4.0)).pb(px(24.0));
    if !session.nucleus {
        let executable = session.profile.as_ref().and_then(|name| {
            crate::settings::get(cx)
                .agents
                .iter()
                .find(|agent| &agent.name == name)
                .map(|agent| agent.executable.clone())
        });
        let (glyph, color) = icons::agent(&crate::agents::command_name(&executable.unwrap_or_default()));
        return column
            .child(div().text_size(px(32.0)).line_height(px(40.0)).text_color(color.color(theme.dark)).child(glyph))
            .child(div().font_weight(FontWeight::BOLD).child(session.display_title()))
            .child(div().text_color(theme.faint).child("what should it do?"))
            .into_any_element();
    }
    let hints: Vec<(String, &str)> =
        [("toggle_nucleus", "tabs"), ("ask_nucleus", "ask from anywhere"), ("select_tab_1", "watch an agent")]
            .into_iter()
            .map(|(name, text)| (crate::commands::key_for(name, cx), text))
            .filter(|(key, _)| !key.is_empty())
            .collect();
    let line = |text: &'static str| div().text_color(theme.muted).child(text);
    column
        .child(div().text_size(px(40.0)).line_height(px(48.0)).text_color(theme.accent).child(icons::NUCLEUS))
        .child(div().font_weight(FontWeight::BOLD).child("tell the nucleus what to get done"))
        .child(line("it splits the work into tasks, starts an agent for each one in the right project,"))
        .child(line("follows them, checks their results and brings you the changes to review."))
        .child(div().pt(px(10.0)).flex().gap(px(16.0)).text_color(theme.faint).children(
            hints.into_iter().map(|(key, text)| {
                div().flex().gap(px(6.0)).child(div().text_color(theme.accent).child(key)).child(text)
            }),
        ))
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
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let options = crate::strip::options(lines, top, last);
    let (current, rows) = options.clone().unwrap_or((usize::MAX, Vec::new()));
    let first = rows.first().copied().unwrap_or(usize::MAX);
    let end = rows.last().copied().unwrap_or(usize::MAX);
    let footer = |line: &str| {
        let text = line.to_lowercase();
        ["to confirm", "to cancel", "to close", "to select", "to navigate"].iter().any(|hint| text.contains(hint))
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
    let mut gap = true;
    for row in top..=last {
        let line = &lines[row];
        if crate::strip::is_rule(line) || (row > end && footer(line)) {
            continue;
        }
        if line.trim().is_empty() {
            if !gap {
                card = card.child(div().h(px(6.0)));
            }
            gap = true;
            continue;
        }
        gap = false;
        if rows.contains(&row) {
            let selected = row == current;
            card = card.child(
                div()
                    .id(SharedString::from(format!("chat-option-{row}")))
                    .px(px(6.0))
                    .when(selected, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .when(!selected, |this| this.hover(|style| style.bg(theme.hover)))
                    .child(crate::strip::label(line))
                    .on_click(cx.listener(move |session, _, _, cx| {
                        let lines = session.terminal.screen_lines();
                        let application = session.terminal.mode().contains(TermMode::APP_CURSOR);
                        if let Some(bytes) = crate::strip::choose(&lines, top, last, row, application) {
                            session.input(&bytes, cx);
                        }
                    })),
            );
            continue;
        }
        let text: String = line.trim_end().chars().skip(indent).collect();
        let color = match diff_sign(&text) {
            Some('+') => theme.green,
            Some('-') => theme.red,
            _ if row > first => theme.muted,
            _ => theme.text,
        };
        card = card.child(div().pl(px(if row > first { 12.0 } else { 0.0 })).text_color(color).child(text));
    }
    let hint = if options.is_some() {
        "[↑ ↓] move  [enter] choose  [esc] cancel  or click an option"
    } else {
        "keys go to the agent  [enter] confirm  [esc] cancel"
    };
    card.child(div().pt(px(6.0)).text_color(theme.faint).child(hint)).into_any_element()
}

fn attachment(
    path: &std::path::Path,
    index: usize,
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (glyph, color) =
        if path.is_dir() { (icons::FOLDER, None) } else { (icons::file(&name).0, Some(icons::file(&name).1)) };
    let target = path.to_path_buf();
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(6.0))
        .max_w(px(260.0))
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .child(div().flex_none().text_color(color.map_or(theme.muted, |color| color.color(theme.dark))).child(glyph))
        .child(div().min_w_0().truncate().child(name))
        .child(
            div()
                .id(SharedString::from(format!("chat-detach-{index}")))
                .flex_none()
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.red))
                .child(icons::CROSS)
                .on_click(cx.listener(move |session, _, _, cx| {
                    session.chat.attachments.retain(|path| *path != target);
                    cx.notify();
                })),
        )
        .into_any_element()
}

fn composer_box(
    session: &Session,
    composer: Entity<TextInput>,
    theme: &crate::theme::Theme,
    cx: &mut Context<Session>,
) -> AnyElement {
    let id = session.id.clone();
    let attachments: Vec<AnyElement> =
        session.chat.attachments.iter().enumerate().map(|(index, path)| attachment(path, index, theme, cx)).collect();
    let ready = !composer.read(cx).text.trim().is_empty() || !session.chat.attachments.is_empty();
    div()
        .flex_none()
        .flex()
        .flex_col()
        .mx(px(10.0))
        .mb(px(10.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .on_action(cx.listener(|session, _: &crate::text_input::Paste, _, cx| session.paste_attachment(cx)))
        .on_drop(cx.listener(|session, paths: &gpui::ExternalPaths, _, cx| session.attach(paths.paths().to_vec(), cx)))
        .on_drop(cx.listener(|session, drag: &crate::file_ops::DraggedPath, _, cx| {
            session.attach(vec![drag.path.clone()], cx)
        }))
        .on_drop(cx.listener(|session, drag: &crate::file_view::DraggedFile, _, cx| {
            let path = session.project.join(crate::file_view::spec_parts(&drag.file).0);
            session.attach(vec![path], cx)
        }))
        .when(!attachments.is_empty(), |this| {
            this.child(div().flex().flex_wrap().gap(px(4.0)).px(px(8.0)).pt(px(8.0)).children(attachments))
        })
        .child(div().px(px(12.0)).pt(px(10.0)).pb(px(12.0)).child(composer))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(10.0))
                .pb(px(10.0))
                .text_color(theme.faint)
                .child(
                    div()
                        .id(SharedString::from(format!("chat-attach-{id}")))
                        .px(px(6.0))
                        .border_1()
                        .border_color(theme.border)
                        .text_color(theme.text)
                        .hover(|style| style.bg(theme.hover).text_color(theme.accent))
                        .child("+")
                        .tooltip(ui::tooltip("Attach files or folders (drop or paste them too)"))
                        .on_click(cx.listener(|session, _, _, cx| session.pick_attachments(cx))),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .id(SharedString::from(format!("chat-send-{id}")))
                        .px(px(6.0))
                        .when(ready, |this| this.bg(theme.accent).text_color(theme.on_accent))
                        .when(!ready, |this| this.text_color(theme.faint))
                        .child("[enter] send")
                        .on_click(cx.listener(|session, _, _, cx| session.send_chat(cx))),
                ),
        )
        .into_any_element()
}

pub fn render(session: &mut Session, window: &mut Window, cx: &mut Context<Session>) -> AnyElement {
    let theme = session.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
    if session.chat.list.is_none() {
        session.chat.relist(0);
    }
    let composer = session.composer(cx);
    let lines = session.terminal.screen_lines();
    let cursor = session
        .terminal
        .mode()
        .contains(TermMode::SHOW_CURSOR)
        .then(|| session.terminal.cursor_line().line.0)
        .and_then(|line| usize::try_from(line).ok());
    let asked = session
        .is_running()
        .then(|| crate::strip::strip(&lines, cursor))
        .flatten()
        .filter(|(top, last)| crate::strip::dialog(&lines, *top, *last));
    session.chat.asking = asked.is_some();
    let input = composer.read(cx).focus_handle(cx);
    let target = match asked {
        Some(_) if input.is_focused(window) => Some(session.focus.clone()),
        None if session.focus.is_focused(window) => Some(input),
        _ => None,
    };
    if let Some(target) = target {
        window.defer(cx, move |window, cx| window.focus(&target, cx));
    }
    let list_state = session.chat.list.clone().expect("list state");
    let messages = session.chat.messages.clone();
    let outgoing = session.chat.outgoing.clone();
    let item_theme = theme.clone();
    let id = session.id.clone();
    let rows = session.chat.rows.clone();
    let expanded = session.chat.expanded.clone();
    let entity = cx.entity().downgrade();
    let live = match session.activity {
        Activity::Working => {
            messages.iter().rposition(|message| message.role != Role::Tool).map_or(0, |index| index + 1)
        }
        _ => usize::MAX,
    };
    let project = format!("{}/", session.project.display());
    let tick = crate::store::store(cx).read(cx).tick_fast;
    let items = list(list_state, move |index, _, _| {
        let look = Look {
            theme: &item_theme,
            project: project.clone(),
            live,
            spinner: icons::SPINNER[tick % icons::SPINNER.len()],
        };
        match rows.get(index) {
            Some(Row::Message(at)) => bubble(&messages[*at], *at, false, &look),
            Some(Row::Tools(start, end)) => {
                tools(&messages[*start..*end], *start, index, expanded.contains(start), &look, entity.clone())
            }
            None => match outgoing.get(index - rows.len()) {
                Some((text, _)) => bubble(&Message::new(Role::User, text.clone()), index, true, &look),
                None => div().into_any_element(),
            },
        }
    })
    .flex_1()
    .min_h_0();
    let status = status(session, &lines, &theme, cx);
    let fresh = session.chat.messages.is_empty() && session.chat.outgoing.is_empty();
    let body = if fresh {
        empty(session, &theme, cx)
    } else {
        div().flex_1().min_h_0().flex().flex_col().pb(px(8.0)).child(items).into_any_element()
    };
    let nucleus = session.nucleus;
    let bar = div()
        .flex_none()
        .flex()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(2.0))
        .children(status.map(|(text, color)| div().flex_1().min_w_0().truncate().text_color(color).child(text)))
        .when(nucleus && session.exit.is_some(), |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("chat-restart-{id}")))
                    .text_color(theme.accent)
                    .hover(|style| style.bg(theme.hover))
                    .child("[restart]")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::commands::RestartNucleus), cx)),
            )
        })
        .child(div().flex_1())
        .when_some(session.profile.clone().filter(|_| nucleus), |this, profile| {
            this.child(
                div()
                    .id(SharedString::from(format!("chat-agent-{id}")))
                    .flex_none()
                    .text_color(theme.faint)
                    .hover(|style| style.text_color(theme.accent))
                    .child(format!("[{profile}]"))
                    .tooltip(ui::tooltip("Switch the agent that runs the Nucleus"))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::commands::ChooseNucleusAgent), cx)
                    }),
            )
        })
        .when(nucleus, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("chat-terminal-{id}")))
                    .flex_none()
                    .text_color(theme.faint)
                    .hover(|style| style.text_color(theme.accent))
                    .child("[terminal]")
                    .on_click(cx.listener(|session, _, window, cx| session.toggle_chat(window, cx))),
            )
        });
    let input = match asked {
        Some((top, last)) => question(&lines, top, last, &theme, cx),
        None => composer_box(session, composer, &theme, cx),
    };
    let column = div()
        .h_full()
        .w_full()
        .max_w(px(COLUMN))
        .flex()
        .flex_col()
        .when(fresh, |this| this.max_w(px(FRESH_COLUMN)).px(px(40.0)).justify_center().pb(px(80.0)))
        .child(body)
        .child(bar)
        .child(input);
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
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .bg(theme.background)
                .on_mouse_down(MouseButton::Left, cx.listener(|session, _, window, cx| session.focus_view(window, cx)))
                .child(column),
        )
        .into_any_element()
}

pub const COLUMN: f32 = 1040.0;
const FRESH_COLUMN: f32 = 720.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_tool_calls_and_sums_them_up() {
        let call = |name: &str, count: usize| Message {
            role: Role::Tool,
            text: name.to_string(),
            call: Some(Call { name: name.to_string(), count, done: count, ..Default::default() }),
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
    }

    #[test]
    fn reads_table_rows() {
        assert_eq!(cells("| Day | High \\| Low |  |"), ["Day", "High | Low", ""]);
        assert_eq!(alignments("|---|:---:|--:|"), Some(vec![(false, false), (true, true), (false, true)]));
        assert_eq!(alignments("| a | b |"), None);
    }

    #[test]
    fn reads_inline_marks() {
        let (text, spans) = marks("run `cargo test` and **check** it");
        assert_eq!(text, "run cargo test and check it");
        assert_eq!(spans, vec![(4..14, false, true), (19..24, true, false)]);
        let (text, spans) = marks("`a**b` **");
        assert_eq!(text, "a**b ");
        assert_eq!(spans, vec![(0..4, false, true)]);
        let (text, spans) = marks("**close [×] `a` ×**");
        assert_eq!(text, "close [×] a ×");
        assert_eq!(spans, vec![(0..11, true, false), (11..12, true, true), (12..15, true, false)]);
    }
}
