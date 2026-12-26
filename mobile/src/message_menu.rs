use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::prelude::FluentBuilder;
use gpui::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
    uniform_list,
};
use nucli_core::icons;
use nucli_core::react;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::ChatRole;
use nucli_core::uplink::wire::Key;

use crate::home::Home;
use crate::sheet::{self, Item, Sheet};
use crate::{haptic, runs, ui};

const COLUMNS: usize = 7;
const CELL: f32 = 48.0;

pub type React = Rc<dyn Fn(&'static str, &mut Home, &mut Context<Home>)>;

fn emoji(
    theme: &Theme,
    glyph: &'static str,
    on: bool,
    run: &React,
    cx: &mut Context<Home>,
) -> impl IntoElement + use<> {
    let run = run.clone();
    div()
        .id(glyph)
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .h(px(CELL))
        .when(on, |this| this.bg(theme.selection))
        .active(|style| style.bg(theme.hover))
        .child(react::centered(glyph, px(24.0)))
        .on_click(cx.listener(move |home, _, window, cx| {
            haptic::select();
            home.dismiss();
            window.blur(cx);
            run(glyph, home, cx);
            cx.notify();
        }))
}

impl Home {
    pub fn message_menu(&mut self, key: Key, tab: &str, index: usize, cx: &mut Context<Self>) {
        let link = self.link.read(cx);
        let control = link.online.get(&key).is_some_and(|online| online.catalog.control);
        let Some(chat) = link.chats.get(&(key, tab.to_string())) else { return };
        let Some(shown) = chat.shown().get(index) else { return };
        let message = &shown.message;
        let own = chat.agent.is_none() && control;
        let ago = message.at.and_then(|at| {
            SystemTime::now().duration_since(UNIX_EPOCH + Duration::from_millis(at)).ok().map(|ago| ago.as_secs())
        });
        let who = match message.role {
            ChatRole::User => "You",
            ChatRole::Assistant => "Message",
            ChatRole::Tool => "Command",
        };
        let title = match ago {
            Some(0..60) => format!("{who}, just now"),
            Some(ago) => format!("{who}, {} ago", nucli_core::chips::duration(ago / 60 * 60)),
            None => who.to_string(),
        };
        let mut items = Vec::new();
        if let Some(call) = &message.call {
            items.extend((!call.detail.is_empty()).then(|| sheet::copy("Copy command", call.detail.clone())));
            items.extend((!call.output.is_empty()).then(|| sheet::copy("Copy output", call.output.clone())));
            let text = if call.output.is_empty() { call.detail.clone() } else { call.output.clone() };
            items.push(read(text));
        } else {
            let text = shown.text.clone();
            if own && message.role == ChatRole::Assistant && !text.is_empty() {
                let current = self.draft().and_then(|draft| draft.reacting.get(&index).copied());
                items.push(Item::Reactions {
                    current: current.or(chat.placed.shown.get(&index).copied()),
                    run: Rc::new(move |emoji, home, cx| {
                        home.change_draft(|draft| draft.react(index, emoji), cx);
                    }),
                });
            }
            if text.is_empty() {
                return;
            }
            if own {
                let quoted = text.clone();
                items.push(sheet::action(format!("{}  Reply", icons::REPLY), move |home, window, cx| {
                    home.reply_to(quoted.clone(), window, cx)
                }));
            }
            items.push(sheet::copy(&format!("{}  Copy", icons::COPY), text.clone()));
            items.push(read(text));
        }
        self.show(Sheet::Menu { title, items }, cx);
    }

    pub fn reactions_row(
        &self,
        current: Option<&'static str>,
        run: &React,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let more = run.clone();
        div()
            .flex()
            .px(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .children(react::ROW.map(|glyph| emoji(theme, glyph, current == Some(glyph), run, cx)))
            .child(
                div()
                    .id("more-emoji")
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .h(px(CELL))
                    .text_color(theme.muted)
                    .child(icons::CHEVRON_RIGHT)
                    .on_click(cx.listener(move |home, _, _, cx| {
                        home.input.update(cx, |field, cx| {
                            field.placeholder = "Search emoji";
                            field.set("", cx)
                        });
                        home.show(Sheet::Emoji { run: more.clone() }, cx);
                    })),
            )
    }

    pub fn emoji_view(&self, run: &React, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let found: Vec<&'static str> =
            react::search(&self.input.read(cx).value()).into_iter().map(|emoji| emoji.as_str()).collect();
        let none = found.is_empty();
        let (rows, run) = (found.len().div_ceil(COLUMNS), run.clone());
        let list = uniform_list(
            "emoji",
            rows,
            cx.processor(move |_, range: std::ops::Range<usize>, window, cx| {
                let theme = ui::theme(window, cx);
                range
                    .map(|row| {
                        let line = &found[row * COLUMNS..found.len().min((row + 1) * COLUMNS)];
                        let gap = COLUMNS - line.len();
                        div()
                            .w_full()
                            .flex()
                            .h(px(CELL))
                            .children(line.iter().map(|glyph| emoji(&theme, glyph, false, &run, cx)))
                            .children((0..gap).map(|_| div().flex_1()))
                    })
                    .collect::<Vec<_>>()
            }),
        );
        div()
            .flex()
            .flex_col()
            .child(div().px(px(12.0)).py(px(10.0)).child(self.input.clone()))
            .child(list.h(px(CELL * 6.5)).px(px(8.0)))
            .when(none, |this| this.child(ui::hint("No emoji has this name.", theme)))
    }

    pub fn turn_files(&mut self, key: Key, tab: &str, end: usize, window: &mut Window, cx: &mut Context<Self>) {
        let link = self.link.read(cx);
        let Some(chat) = link.chats.get(&(key, tab.to_string())) else { return };
        let Some(online) = link.online.get(&key) else { return };
        let project = online.catalog.tab(tab).map(|tab| tab.project.clone()).unwrap_or_default();
        let edits = runs::edits(chat.shown(), end, &chat.changed);
        let screen = |file: &str| {
            let (project, path) = crate::chat_view::place(&online.catalog.projects, file)
                .or_else(|| {
                    let rest = file.strip_prefix(&project)?.trim_start_matches(['/', '\\']);
                    (!rest.is_empty()).then(|| (project.clone(), rest.to_string()))
                })
                .unwrap_or_else(|| (project.clone(), file.to_string()));
            crate::home::Screen::Diff { key, project, path, commit: None }
        };
        let mut items: Vec<(String, crate::home::Screen)> = edits
            .iter()
            .map(|(file, added, removed)| {
                let counts = [(added, '+'), (removed, '-')].map(|(count, sign)| match count {
                    0 => String::new(),
                    count => format!("  {sign}{count}"),
                });
                (format!("{}{}", runs::name(file), counts.concat()), screen(file))
            })
            .collect();
        if items.len() > 1 {
            let items = items.into_iter().map(|(label, screen)| {
                sheet::action(label, move |home, window, cx| home.go(screen.clone(), window, cx))
            });
            let sheet = Sheet::Menu { title: "Edited files".into(), items: items.collect() };
            return self.show(sheet, cx);
        }
        if let Some((_, screen)) = items.pop() {
            self.go(screen, window, cx);
        }
    }

    pub fn read_view(&self, theme: &Theme) -> Div {
        div().p(px(12.0)).text_color(theme.text).child(self.reader.clone())
    }
}

fn read(text: String) -> Item {
    sheet::action(format!("{}  Select text", icons::MARK_TEXT), move |home, _, cx| {
        home.reader.update(cx, |field, cx| field.set(text.clone(), cx));
        home.show(Sheet::Read, cx);
    })
}
