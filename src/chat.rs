use alacritty_terminal::term::TermMode;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Window, div, list, px,
};

use crate::messages::{Message, Role};
use crate::session::{Activity, Session};
use crate::text_input::{InputEvent, TextInput};
use crate::{icons, ui};

#[derive(Default)]
pub struct Chat {
    pub capable: bool,
    pub shown: bool,
    pub length: Option<u64>,
    pub messages: Vec<Message>,
    pub outgoing: Vec<String>,
    list: Option<ListState>,
    composer: Option<Entity<TextInput>>,
}

impl Chat {
    pub fn update(&mut self, length: u64, messages: Vec<Message>) {
        self.length = Some(length);
        let before = self.outgoing.len();
        let users: Vec<&str> =
            messages.iter().filter(|message| message.role == Role::User).map(|message| message.text.as_str()).collect();
        self.outgoing.retain(|text| !users.contains(&text.trim()));
        if self.messages != messages || before != self.outgoing.len() {
            let first = self
                .messages
                .iter()
                .zip(&messages)
                .position(|(old, new)| old != new)
                .unwrap_or(self.messages.len().min(messages.len()));
            self.messages = messages;
            self.relist(first);
        }
    }

    fn relist(&mut self, first: usize) {
        let count = self.messages.len() + self.outgoing.len();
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
        self.view.option = None;
        self.focus_view(window, cx);
        cx.notify();
    }

    pub fn composing(&self) -> bool {
        self.chat.shown && self.nucleus && self.exit.is_some()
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

    fn send_chat(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = self.chat.composer.clone() else { return };
        let text = composer.read(cx).text.trim().to_string();
        if text.is_empty() || !(self.is_running() || self.nucleus && self.exit.is_some()) {
            return;
        }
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

    pub fn say(&mut self, text: &str, cx: &mut Context<Self>) {
        self.type_message(text, cx);
        self.chat.outgoing.push(text.to_string());
        let last = self.chat.messages.len() + self.chat.outgoing.len() - 1;
        self.chat.relist(last);
        cx.notify();
    }

    fn composer(&mut self, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(composer) = &self.chat.composer {
            return composer.clone();
        }
        let composer = cx.new(|cx| TextInput::new("message the nucleus", cx));
        cx.subscribe(&composer, |session, _, event: &InputEvent, cx| match event {
            InputEvent::Submit => session.send_chat(cx),
            InputEvent::Cancel if session.activity == Activity::Working => session.terminal.write(b"\x1b"),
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

fn marks(line: &str) -> (String, Vec<(std::ops::Range<usize>, Mark)>) {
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
    spans.sort_by_key(|(range, _)| range.start);
    (text, spans)
}

fn inline(line: &str, theme: &crate::theme::Theme) -> StyledText {
    let (text, spans) = marks(line);
    StyledText::new(text).with_highlights(spans.into_iter().map(|(range, mark)| {
        let style = match mark {
            Mark::Bold => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
            Mark::Code => HighlightStyle::color(theme.accent),
        };
        (range, style)
    }))
}

fn markdown(text: &str, theme: &crate::theme::Theme) -> gpui::Div {
    let mut column = div().flex().flex_col();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            column = column.child(div().px(px(8.0)).bg(theme.surface).text_color(theme.muted).child(line.to_string()));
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

fn bubble(message: &Message, index: usize, pending: bool, theme: &crate::theme::Theme) -> AnyElement {
    let nucli = message.role == Role::User && message.text.starts_with("[nucli]");
    let row = div().w_full().px(px(14.0));
    match message.role {
        Role::Tool => row
            .flex()
            .gap(px(6.0))
            .text_color(theme.faint)
            .child(div().flex_none().child("$"))
            .child(div().flex_1().min_w_0().truncate().child(message.text.clone()))
            .into_any_element(),
        Role::User if nucli => row
            .pt(px(8.0))
            .flex()
            .gap(px(6.0))
            .text_color(theme.muted)
            .child(div().flex_none().text_color(theme.accent).child(icons::NUCLEUS))
            .child(div().flex_1().min_w_0().child(message.text.trim_start_matches("[nucli]").trim().to_string()))
            .into_any_element(),
        Role::User => row
            .pt(px(12.0))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(theme.accent)
                    .when(pending, |this| this.opacity(0.6))
                    .child(div().flex_1().min_w_0().child(message.text.clone())),
            )
            .into_any_element(),
        Role::Assistant => {
            let text = message.text.clone();
            let group = SharedString::from(format!("chat-message-{index}"));
            row.pt(px(8.0))
                .relative()
                .group(group.clone())
                .child(markdown(&message.text, theme))
                .child(
                    div()
                        .id(SharedString::from(format!("chat-copy-{index}")))
                        .absolute()
                        .top(px(8.0))
                        .right(px(14.0))
                        .px(px(4.0))
                        .invisible()
                        .group_hover(group, |style| style.visible())
                        .bg(theme.background)
                        .text_color(theme.faint)
                        .hover(|style| style.text_color(theme.accent))
                        .child("[copy]")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))),
                )
                .into_any_element()
        }
    }
}

fn status(session: &Session, theme: &crate::theme::Theme, asking: bool, cx: &App) -> Option<(String, gpui::Hsla)> {
    let tick = crate::store::store(cx).read(cx).tick_fast;
    match (session.exit, session.activity) {
        (Some(_), _) => Some(("exited".into(), theme.red)),
        _ if asking => Some(("? answer below: click an option or use ↑ ↓ enter".into(), theme.orange)),
        (_, Activity::Waiting) => Some(("? answer below".into(), theme.orange)),
        (_, Activity::Working) => {
            Some((format!("{} working  [esc] interrupt", icons::SPINNER[tick % icons::SPINNER.len()]), theme.accent))
        }
        _ if session.is_starting() => Some(("starting…".into(), theme.faint)),
        _ => None,
    }
}

fn empty(session: &Session, theme: &crate::theme::Theme, cx: &App) -> AnyElement {
    let column = div().flex_1().min_h_0().flex().flex_col().items_center().justify_center().gap(px(4.0));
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
            .child(div().text_color(theme.faint).child("type to the agent below"))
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

pub fn render(session: &mut Session, window: &mut Window, cx: &mut Context<Session>) -> AnyElement {
    let theme = session.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
    if session.chat.list.is_none() {
        session.chat.relist(0);
    }
    let composing = session.composing();
    let lines = session.terminal.screen_lines();
    let mode = session.terminal.mode();
    let cursor = mode
        .contains(TermMode::SHOW_CURSOR)
        .then(|| session.terminal.cursor_line().line.0)
        .and_then(|line| usize::try_from(line).ok());
    let strip = if composing { None } else { crate::strip::strip(&lines, cursor) };
    session.view.strip = strip;
    let asking = strip.is_some_and(|(top, last)| crate::strip::dialog(&lines, top, last));
    let (_, cell) = crate::terminal::view::cell_size(window, cx);
    let window_height = strip.map_or(px(0.0), |(top, last)| cell.height * (last + 1 - top) as f32 + px(PADDING));
    let hovered = session
        .view
        .option
        .zip(strip)
        .filter(|(row, (top, last))| row >= top && row <= last)
        .map(|(row, (_, last))| cell.height * (last - row) as f32 + px(PADDING));
    let list_state = session.chat.list.clone().expect("list state");
    let messages = session.chat.messages.clone();
    let outgoing = session.chat.outgoing.clone();
    let item_theme = theme.clone();
    let id = session.id.clone();
    let items = list(list_state, move |index, _, _| match messages.get(index) {
        Some(message) => bubble(message, index, false, &item_theme),
        None => match outgoing.get(index - messages.len()) {
            Some(text) => bubble(&Message { role: Role::User, text: text.clone() }, index, true, &item_theme),
            None => div().into_any_element(),
        },
    })
    .flex_1()
    .min_h_0();
    let status = status(session, &theme, asking, cx);
    let body = if session.chat.messages.is_empty() && session.chat.outgoing.is_empty() {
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
        .children(status.map(|(text, color)| div().text_color(color).child(text)))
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
                    .text_color(theme.faint)
                    .hover(|style| style.text_color(theme.accent))
                    .child(format!("[{profile}]"))
                    .tooltip(ui::tooltip("Switch the agent that runs the Nucleus"))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::commands::ChooseNucleusAgent), cx)
                    }),
            )
        })
        .child(
            div()
                .id(SharedString::from(format!("chat-terminal-{id}")))
                .text_color(theme.faint)
                .hover(|style| style.text_color(theme.accent))
                .child("[terminal]")
                .on_click(cx.listener(|session, _, window, cx| session.toggle_chat(window, cx))),
        );
    let composer = composing.then(|| {
        let composer = session.composer(cx);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .mx(px(10.0))
            .mb(px(8.0))
            .px(px(8.0))
            .py(px(4.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(div().text_color(theme.accent).child("›"))
            .child(div().flex_1().min_w_0().child(composer))
            .child(div().text_color(theme.faint).child("[enter] send"))
    });
    let column = div().h_full().w_full().max_w(px(COLUMN)).flex().flex_col().child(body).child(bar).children(composer);
    let terminal = (!composing).then(|| {
        div().absolute().top_0().left_0().size_full().child(session.terminal_area(
            strip.map(|(_, last)| last),
            window,
            cx,
        ))
    });
    div()
        .id(SharedString::from(format!("chat-{id}")))
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(theme.background)
        .children(terminal)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("chat-history-{id}")))
                        .occlude()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .justify_center()
                        .bg(theme.background)
                        .when(strip.is_some(), |this| {
                            this.border_b_1().border_color(if asking { theme.orange } else { theme.border })
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|session, _, window, cx| session.focus_view(window, cx)),
                        )
                        .child(column),
                )
                .child(div().flex_none().relative().h(window_height).children(hovered.map(|offset| {
                    div().absolute().left_0().bottom(offset).w(px(3.0)).h(cell.height).bg(theme.accent)
                }))),
        )
        .into_any_element()
}

const PADDING: f32 = 6.0;
const COLUMN: f32 = 920.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_inline_marks() {
        let (text, spans) = marks("run `cargo test` and **check** it");
        assert_eq!(text, "run cargo test and check it");
        assert_eq!(spans, vec![(4..14, Mark::Code), (19..24, Mark::Bold)]);
        let (text, spans) = marks("`a**b` **");
        assert_eq!(text, "a**b ");
        assert_eq!(spans, vec![(0..4, Mark::Code)]);
    }
}
