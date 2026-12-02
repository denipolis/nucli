use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ListAlignment, ListState, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledText,
    Window, div, list, px,
};

use crate::messages::{Message, Role};
use crate::session::{Activity, Session};
use crate::text_input::{InputEvent, TextInput};
use crate::{icons, ui};

#[derive(Default)]
pub struct Chat {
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
        self.chat.shown = !self.chat.shown;
        self.focus_view(window, cx);
        cx.notify();
    }

    pub fn focus_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.shown {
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

fn bubble(message: &Message, pending: bool, theme: &crate::theme::Theme) -> AnyElement {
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
        Role::Assistant => row.pt(px(8.0)).child(markdown(&message.text, theme)).into_any_element(),
    }
}

pub fn render(session: &mut Session, cx: &mut Context<Session>) -> AnyElement {
    let theme = session.view.theme.clone().unwrap_or_else(|| ui::theme(cx));
    let composer = session.composer(cx);
    if session.chat.list.is_none() {
        session.chat.relist(0);
    }
    let list_state = session.chat.list.clone().expect("list state");
    let messages = session.chat.messages.clone();
    let outgoing = session.chat.outgoing.clone();
    let item_theme = theme.clone();
    let items = list(list_state, move |index, _, _| match messages.get(index) {
        Some(message) => bubble(message, false, &item_theme),
        None => match outgoing.get(index - messages.len()) {
            Some(text) => bubble(&Message { role: Role::User, text: text.clone() }, true, &item_theme),
            None => div().into_any_element(),
        },
    })
    .flex_1()
    .min_h_0();
    let tick = crate::store::store(cx).read(cx).tick_fast;
    let status: Option<(String, gpui::Hsla)> = match (session.exit, session.activity) {
        (Some(_), _) => Some(("exited".into(), theme.red)),
        (_, Activity::Working) => {
            Some((format!("{} working  [esc] interrupt", icons::SPINNER[tick % icons::SPINNER.len()]), theme.accent))
        }
        (_, Activity::Waiting) => Some(("? waiting for a decision in the terminal".into(), theme.orange)),
        _ if session.is_starting() => Some(("starting…".into(), theme.faint)),
        _ => None,
    };
    let waiting = session.activity == Activity::Waiting;
    let id = session.id.clone();
    let empty = session.chat.messages.is_empty() && session.chat.outgoing.is_empty();
    let hints: Vec<(String, &str)> =
        [("toggle_nucleus", "tabs"), ("ask_nucleus", "ask from anywhere"), ("select_tab_1", "watch an agent")]
            .into_iter()
            .map(|(name, text)| (crate::commands::key_for(name, cx), text))
            .filter(|(key, _)| !key.is_empty())
            .collect();
    let screen: Vec<String> = if empty {
        let mut rows = session.terminal.screen_lines();
        while rows.last().is_some_and(|row| row.trim().is_empty()) {
            rows.pop();
        }
        let first = rows.iter().position(|row| !row.trim().is_empty()).unwrap_or(rows.len());
        rows.drain(..first.max(rows.len().saturating_sub(12)));
        rows
    } else {
        Vec::new()
    };
    let body = if empty {
        let line = |text: &'static str| div().text_color(theme.muted).child(text);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .child(div().text_size(px(40.0)).line_height(px(48.0)).text_color(theme.accent).child(icons::NUCLEUS))
            .child(div().font_weight(FontWeight::BOLD).child("tell the nucleus what to get done"))
            .child(line("it splits the work into tasks, starts an agent for each one in the right project,"))
            .child(line("follows them, checks their results and brings you the changes to review."))
            .child(div().pt(px(10.0)).flex().gap(px(16.0)).text_color(theme.faint).children(hints.into_iter().map(
                |(key, text)| div().flex().gap(px(6.0)).child(div().text_color(theme.accent).child(key)).child(text),
            )))
            .when(!screen.is_empty(), |this| {
                this.child(
                    div()
                        .mt(px(16.0))
                        .max_w(px(760.0))
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .border_1()
                        .border_color(theme.border)
                        .text_color(theme.faint)
                        .child(div().pb(px(4.0)).child("the agent's screen: answer its questions in [terminal]"))
                        .children(screen.into_iter().map(|row| div().truncate().text_color(theme.muted).child(row))),
                )
            })
            .into_any_element()
    } else {
        div().flex_1().min_h_0().flex().flex_col().pb(px(8.0)).child(items).into_any_element()
    };
    let column = div().h_full().w_full().max_w(px(COLUMN)).flex().flex_col().child(body);
    div()
        .id(SharedString::from(format!("chat-{id}")))
        .track_focus(&session.focus)
        .size_full()
        .flex()
        .justify_center()
        .bg(theme.background)
        .on_mouse_down(MouseButton::Left, cx.listener(|session, _, window, cx| session.chat.focus(window, cx)))
        .child(
            column
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .gap(px(8.0))
                        .px(px(14.0))
                        .py(px(2.0))
                        .children(status.map(|(text, color)| div().text_color(color).child(text)))
                        .when(session.exit.is_some(), |this| {
                            this.child(
                                div()
                                    .id(SharedString::from(format!("chat-restart-{id}")))
                                    .text_color(theme.accent)
                                    .hover(|style| style.bg(theme.hover))
                                    .child("[restart]")
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(crate::commands::RestartNucleus), cx)
                                    }),
                            )
                        })
                        .child(div().flex_1())
                        .children(session.profile.clone().map(|profile| {
                            div()
                                .id(SharedString::from(format!("chat-agent-{id}")))
                                .text_color(theme.faint)
                                .hover(|style| style.text_color(theme.accent))
                                .child(format!("[{profile}]"))
                                .tooltip(ui::tooltip("Switch the agent that runs the Nucleus"))
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(crate::commands::ChooseNucleusAgent), cx)
                                })
                        }))
                        .child(
                            div()
                                .id(SharedString::from(format!("chat-terminal-{id}")))
                                .text_color(if waiting { theme.orange } else { theme.faint })
                                .when(waiting, |this| this.font_weight(FontWeight::BOLD))
                                .hover(|style| style.text_color(theme.accent))
                                .child("[terminal]")
                                .on_click(cx.listener(|session, _, window, cx| session.toggle_chat(window, cx))),
                        ),
                )
                .child(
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
                        .child(div().text_color(theme.faint).child("[enter] send")),
                ),
        )
        .into_any_element()
}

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
