use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, ClipboardEntry, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, list, px,
};
use nucli_core::icons;
use nucli_core::modes;
use nucli_core::prompt::{self, Aside};
use nucli_core::retry;
use nucli_core::session::Activity;
use nucli_core::spinner;
use nucli_core::strip;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{ChatLink, ChatRole, NucleusAction, RemoteProject, RemoteTab, Response, TabAction};
use nucli_core::uplink::wire::Key;
use nucli_core::working::{Working, tool_phrase};

use crate::bubbles::{self, Look};
use crate::chat::Shown;
use crate::home::{Home, Screen};
use crate::mirror::{Grid, Mirror};
use crate::sheet::{self, Item, Sheet};
use crate::ui;

const FOOTERS: [&str; 6] = ["to confirm", "to cancel", "to close", "to select", "to navigate", "ctrl+c cancel"];
const CARD_KEYS: [(&str, &str); 4] = [("up", "↑"), ("down", "↓"), ("enter", icons::KEY_ENTER), ("escape", "esc")];

pub fn asked(grid: &Grid) -> Option<(usize, usize)> {
    let lines = &grid.lines;
    strip::strip(lines, grid.cursor)
        .filter(|(top, last)| strip::dialog(lines, *top, *last))
        .or_else(|| strip::frame(lines).filter(|(top, bottom)| strip::dialog(lines, *top, *bottom)))
}

pub fn place(projects: &[RemoteProject], path: &str) -> Option<(String, String)> {
    projects
        .iter()
        .filter(|project| !project.path.is_empty())
        .filter_map(|project| {
            let rest = path.strip_prefix(project.path.as_str())?.strip_prefix(['/', '\\'])?;
            (!rest.is_empty()).then(|| (project.path.clone(), rest.replace('\\', "/")))
        })
        .max_by_key(|(project, _)| project.len())
}

pub fn upload(path: &str) -> Option<(String, String)> {
    let (dir, name) = split_last(path)?;
    let (root, folder) = split_last(dir)?;
    (std::path::Path::new(root).file_name().is_some_and(|name| name == "nucli-uplink"))
        .then(|| (root.to_string(), format!("{folder}/{name}")))
}

fn split_last(path: &str) -> Option<(&str, &str)> {
    let index = path.rfind(['/', '\\'])?;
    Some((&path[..index], &path[index + 1..]))
}

fn joined(text: &str, more: &str) -> String {
    match text.trim_end() {
        "" => more.to_string(),
        text => format!("{text} {more}"),
    }
}

fn doing(
    lines: &[String],
    shown: &[Shown],
    codex: bool,
    claude: Option<&mut Option<(Option<u64>, String)>>,
) -> Working {
    let calls = shown.iter().rev().map_while(|shown| shown.message.call.as_ref());
    let doing = calls.into_iter().find(|call| call.done < call.count).map(|call| tool_phrase(&call.name, &call.detail));
    let end = shown.iter().rposition(|shown| shown.message.role != ChatRole::Tool).unwrap_or(0);
    let thought = shown[end..].iter().rev().find_map(|shown| shown.message.thought.as_deref());
    let mut working = Working::read(lines, doing, thought, codex);
    if let Some(held) = claude {
        let asked = shown.iter().rev().find(|shown| shown.message.role == ChatRole::User);
        working.hold(asked.and_then(|shown| shown.message.at), held);
    }
    working
}

fn mode_menu(key: Key, tab: &str, cycle: &[String], now: &str) -> Sheet {
    let item = |choice: modes::Choice| {
        if !choice.open {
            return Item::Header(format!("{} (only after {})", choice.name, modes::SKIP));
        }
        let (tab, mode) = (tab.to_string(), choice.name);
        sheet::action(format!("{} {mode}", if choice.current { icons::CHECK } else { " " }), move |home, _, cx| {
            home.tab_act(key, &tab, TabAction::Mode { mode: mode.clone() }, cx)
        })
    };
    Sheet::Menu { title: "mode".into(), items: modes::choices(cycle, now).into_iter().map(item).collect() }
}

impl Home {
    pub fn chat_screen(
        &mut self,
        mirror: Entity<Mirror>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, tab) = {
            let mirror = mirror.read(cx);
            (mirror.key, mirror.tab.clone())
        };
        let header = self.tab_header(key, &tab, theme, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(self.chat_body(mirror, theme, window, cx))
            .into_any_element()
    }

    pub fn chat_body(&mut self, mirror: Entity<Mirror>, theme: &Theme, _: &mut Window, cx: &mut Context<Self>) -> Div {
        let (key, tab) = {
            let mirror = mirror.read(cx);
            (mirror.key, mirror.tab.clone())
        };
        let grid = mirror.read(cx).screen();
        let (remote, control) = {
            let online = self.link.read(cx).online.get(&key);
            (
                online.and_then(|online| online.catalog.tab(&tab)).cloned(),
                online.is_some_and(|online| online.catalog.control),
            )
        };
        let running = remote.as_ref().is_some_and(|remote| remote.running);
        let card = asked(&grid).filter(|_| running);
        let idle = remote.as_ref().is_some_and(|remote| remote.activity == Activity::Idle) && card.is_none();
        let (state, unsent) = self.link.update(cx, |link, _| {
            let chat = link.chats.entry((key, tab.clone())).or_default();
            let back = chat.stuck(idle).map(|text| (text, "not delivered"));
            let back = back.or_else(|| Some((chat.stopped(idle, &grid.lines)?, "stopped unanswered")));
            (chat.list(), back)
        });
        self.link.update(cx, |link, _| link.tell_waiting(key, &tab));
        if let Some((text, why)) = unsent {
            mirror.update(cx, |mirror, cx| mirror.erase(&text, cx));
            self.talk.update(cx, |field, cx| {
                let rest = field.value();
                field.set(joined(&text, &rest), cx)
            });
            self.say(format!("{why}: back in the input"));
        }
        let working = remote.as_ref().is_some_and(|remote| remote.running && remote.activity == Activity::Working);
        let agent = remote.as_ref().and_then(|remote| remote.agent.as_deref());
        let cycle = remote.as_ref().and_then(|remote| remote.info.as_ref()).map(|info| info.modes.as_slice());
        let plain = cycle.and_then(|cycle| cycle.first()).map(String::as_str);
        let doing = self.link.update(cx, |link, _| {
            let chat = link.chats.entry((key, tab.clone())).or_default();
            chat.mode = strip::mode(&grid.lines, plain).or(chat.mode.take());
            let claude = (agent == Some("claude")).then_some(&mut chat.word);
            doing(&grid.lines, &chat.messages, agent == Some("codex"), claude)
        });
        let active = remote.as_ref().is_some_and(|remote| remote.running && remote.activity != Activity::Idle);
        let thought = doing.thought.clone().filter(|_| active);
        let messages = self.messages(key, &tab, state, working, thought, cx);
        let chat = self.link.read(cx).chats.get(&(key, tab.clone()));
        let agent = chat.and_then(|chat| chat.agent.clone());
        let subagents = chat.filter(|chat| chat.agent.is_none()).map(|chat| chat.subagents.clone()).unwrap_or_default();
        let agent_bar = agent.map(|id| {
            let label = chat
                .and_then(|chat| chat.subagents.iter().find(|subagent| subagent.id == id))
                .map(|subagent| subagent.description.clone())
                .or_else(|| {
                    chat?
                        .messages
                        .iter()
                        .filter_map(|shown| shown.message.task.as_ref())
                        .find(|task| task.id == id)
                        .map(|task| task.label.clone())
                })
                .unwrap_or_else(|| "subagent".into());
            let tab = tab.clone();
            ui::row("main-chat", theme)
                .min_h(px(36.0))
                .py(px(4.0))
                .text_size(px(ui::SMALL))
                .child(div().flex_none().text_color(theme.accent).child(icons::CHEVRON_LEFT))
                .child(div().flex_none().text_color(theme.faint).child(icons::AGENT))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .on_click(cx.listener(move |home, _, _, cx| {
                    home.link.update(cx, |link, cx| {
                        link.show_agent(key, &tab, None);
                        cx.notify();
                    })
                }))
        });
        let working_line = working.then(|| {
            let error = chat.and_then(|chat| chat.messages.last()).map(|shown| &shown.message);
            let error = error.filter(|message| message.error && message.resets.is_none());
            let retry = retry::read(&grid.lines, error.map(|message| message.text.as_str()));
            let color = if retry.is_some() { theme.red } else { theme.accent };
            let line = doing;
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(4.0))
                .text_size(px(ui::SMALL))
                .text_color(theme.muted)
                .child(div().flex_none().text_color(color).child(spinner::spinner()))
                .map(|this| match retry {
                    Some(retry) => this.child(div().flex_1().min_w_0().truncate().text_color(color).child(retry.text)),
                    None => this
                        .child(
                            div()
                                .min_w_0()
                                .text_color(theme.accent)
                                .child(spinner::lit(div().truncate().child(line.word), theme.background)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(line.note.unwrap_or_default()))
                        .children(line.numbers.map(|numbers| div().flex_none().text_color(theme.faint).child(numbers))),
                })
                .when(control, |this| {
                    this.child(ui::key("stop", icons::STOP, theme).text_color(theme.red).on_click(cx.listener(
                        |home, _, _, cx| {
                            if let Some(mirror) = &home.mirror {
                                mirror.update(cx, |mirror, cx| mirror.write(b"\x1b", cx));
                            }
                        },
                    )))
                })
        });
        let subagent_rows = subagents.into_iter().map(|subagent| {
            let (id, tab) = (subagent.id.clone(), tab.clone());
            ui::row(SharedString::from(format!("subagent-{}", subagent.id)), theme)
                .min_h(px(32.0))
                .py(px(4.0))
                .gap(px(8.0))
                .text_size(px(ui::SMALL))
                .child(div().flex_none().text_color(theme.accent).child(spinner::spinner()))
                .child(div().flex_none().child(subagent.description.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.faint)
                        .child(subagent.latest.clone().unwrap_or_default()),
                )
                .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
                .on_click(cx.listener(move |home, _, _, cx| {
                    home.link.update(cx, |link, cx| {
                        link.show_agent(key, &tab, Some(id.clone()));
                        cx.notify();
                    })
                }))
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(agent_bar)
            .child(messages)
            .children(subagent_rows)
            .children(working_line)
            .children(card.map(|(top, last)| self.card(&grid, top, last, control, theme, cx)))
            .when(control && remote.is_some(), |this| this.child(self.composer(key, &tab, remote.as_ref(), theme, cx)))
    }

    fn messages(
        &self,
        key: Key,
        tab: &str,
        state: gpui::ListState,
        working: bool,
        thought: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.entity().downgrade();
        let link = self.link.clone();
        let tab = tab.to_string();
        let open: bubbles::Open = {
            let tab = tab.clone();
            Rc::new(move |target, window, cx| {
                let _ = weak.update(cx, |home, cx| home.open_link(key, &tab, target, window, cx));
            })
        };
        let expand: bubbles::Tap = {
            let (link, tab) = (link.clone(), tab.clone());
            Rc::new(move |index, _, cx| {
                link.update(cx, |link, cx| {
                    if let Some(chat) = link.chats.get_mut(&(key, tab.clone())) {
                        if !chat.expanded.remove(&index) {
                            chat.expanded.insert(index);
                        }
                        chat.remeasure(index);
                    }
                    cx.notify();
                })
            })
        };
        let agent: bubbles::Pick = {
            let (link, tab) = (link.clone(), tab.clone());
            Rc::new(move |id, _, cx| {
                link.update(cx, |link, cx| {
                    link.show_agent(key, &tab, Some(id));
                    cx.notify();
                })
            })
        };
        let link_entity = link.clone();
        list(state, move |index, window, cx| {
            let theme = ui::theme(window, cx);
            let link = link.read(cx);
            let Some(chat) = link.chats.get(&(key, tab.clone())) else { return div().into_any_element() };
            let shown = chat.shown();
            let content = match shown.get(index) {
                Some(_) if chat.placed.hidden.contains(&index) => return div().into_any_element(),
                Some(item) => {
                    let preview = crate::viz_media::Preview {
                        link: &link_entity,
                        origin: item.origin.clone(),
                        media: &chat.media,
                        accent: theme.accent,
                    };
                    let media = |video, path, caption, id| preview.render(video, path, caption, id);
                    let look = Look {
                        theme: &theme,
                        links: &chat.links,
                        open: open.clone(),
                        media: &media,
                        visual_scale: (crate::prefs::get(cx).ui_font_size / 13.).max(1.),
                        expand: expand.clone(),
                        agent: agent.clone(),
                        expanded: &chat.expanded,
                        reaction: chat.placed.shown.get(&index).copied(),
                        working,
                    };
                    let latest = shown[index..].iter().all(|item| item.message.call.is_some());
                    bubbles::bubble(index, item, latest, &look)
                }
                None => match chat.unsent(index - shown.len()) {
                    Some(text) => {
                        let sending = !working && index - shown.len() >= chat.waiting.len();
                        bubbles::pending(text, sending, &theme)
                    }
                    None => div().into_any_element(),
                },
            };
            let thought = thought.clone().filter(|_| chat.agent.is_none() && index + 1 == shown.len());
            div()
                .when(index == 0, |this| this.pt(px(12.0)))
                .pb(px(10.0))
                .child(content)
                .children(
                    thought.map(|text| div().px(px(12.0)).pt(px(10.0)).italic().text_color(theme.muted).child(text)),
                )
                .into_any_element()
        })
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    fn card(&self, grid: &Grid, top: usize, last: usize, control: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let lines = &grid.lines;
        let options = strip::options(lines, top, last);
        let (current, rows) = options.unwrap_or((usize::MAX, Vec::new()));
        let end = rows.last().copied().unwrap_or(usize::MAX);
        let indent = (top..=last)
            .filter(|&row| !lines[row].trim().is_empty() && !strip::is_rule(&lines[row]))
            .filter_map(|row| lines[row].chars().position(|character| !character.is_whitespace()))
            .min()
            .unwrap_or(0);
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .mx(px(10.0))
            .mb(px(8.0))
            .px(px(10.0))
            .py(px(8.0))
            .border_1()
            .border_color(theme.orange)
            .bg(theme.surface);
        let mut gap = true;
        for row in top..=last {
            let line = &lines[row];
            let footer = row > end && FOOTERS.iter().any(|hint| line.to_lowercase().contains(hint));
            if strip::is_rule(line) || footer {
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
                let application = grid.application;
                card = card.child(
                    div()
                        .id(SharedString::from(format!("card-option-{row}")))
                        .px(px(8.0))
                        .py(px(6.0))
                        .when(selected, |this| this.bg(theme.accent).text_color(theme.on_accent))
                        .active(|style| style.bg(theme.hover))
                        .child(strip::label(line))
                        .when(control, |this| {
                            this.on_click(cx.listener(move |home, _, _, cx| {
                                let Some(mirror) = home.mirror.clone() else { return };
                                let lines = mirror.read(cx).screen().lines;
                                if let Some(bytes) = strip::choose(&lines, top, last, row, application) {
                                    mirror.update(cx, |mirror, cx| mirror.write(&bytes, cx));
                                }
                            }))
                        }),
                );
                continue;
            }
            let text: String = line.trim_end().chars().skip(indent).collect();
            let color = match text.trim_start().chars().next() {
                Some('+') => theme.green,
                Some('-') => theme.red,
                _ if rows.first().is_some_and(|first| row > *first) => theme.muted,
                _ => theme.text,
            };
            card = card.child(div().text_color(color).child(text));
        }
        let keys = CARD_KEYS.into_iter().map(|(name, label)| {
            ui::key(SharedString::from(format!("card-{name}")), label, theme).on_click(cx.listener(
                move |home, _, _, cx| {
                    if let Some(mirror) = &home.mirror {
                        mirror.update(cx, |mirror, cx| mirror.press(name, cx));
                    }
                },
            ))
        });
        card.when(control, |this| {
            this.child(div().flex().gap(px(4.0)).pt(px(4.0)).border_t_1().border_color(theme.border).children(keys))
        })
    }

    fn composer(&self, key: Key, tab: &str, remote: Option<&RemoteTab>, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (attach_tab, paste_tab) = (tab.to_string(), tab.to_string());
        let running = remote.is_some_and(|remote| remote.running);
        let mode = remote.filter(|_| running).and_then(|remote| self.mode_chip(key, remote, theme, cx));
        let row = div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(6.0))
            .when(running, |this| {
                this.child(
                    ui::key("attach", icons::ADD, theme)
                        .on_click(cx.listener(move |home, _, _, cx| home.attach_menu(key, &attach_tab, cx))),
                )
                .child(
                    ui::key("paste", icons::PASTE, theme)
                        .on_click(cx.listener(move |home, _, _, cx| home.paste_into_chat(key, &paste_tab, cx))),
                )
            })
            .child(div().flex_1().min_w_0().child(self.talk.clone()))
            .child(
                ui::key("send", icons::SEND, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.send_chat(window, cx))),
            );
        div()
            .flex_none()
            .px(px(8.0))
            .py(px(6.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(row)
            .children(mode)
    }

    fn mode_chip(&self, key: Key, remote: &RemoteTab, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let cycle = remote.info.as_ref().map(|info| info.modes.clone()).filter(|cycle| !cycle.is_empty())?;
        let chat = self.link.read(cx).chats.get(&(key, remote.id.clone()));
        let now = chat.and_then(|chat| chat.mode.clone()).unwrap_or_else(|| cycle[0].clone());
        let tab = remote.id.clone();
        let chip = ui::key("mode", format!("{now} {}", icons::CHEVRON_DOWN), theme)
            .h(px(32.0))
            .text_size(px(ui::SMALL))
            .text_color(modes::color(&now, theme))
            .on_click(cx.listener(move |home, _, _, cx| home.show(mode_menu(key, &tab, &cycle, &now), cx)));
        Some(div().flex().child(chip))
    }

    pub fn send_chat(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(mirror) = self.mirror.clone() else { return };
        let (key, tab) = {
            let mirror = mirror.read(cx);
            (mirror.key, mirror.tab.clone())
        };
        let text = self.talk.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let link = self.link.read(cx);
        let remote = link.online.get(&key).and_then(|online| online.catalog.tab(&tab));
        let agent = remote.and_then(|remote| remote.agent.clone()).unwrap_or_default();
        let running = remote.map(|remote| remote.running);
        let pending = link.chats.get(&(key, tab.clone())).is_some_and(|chat| !chat.sent.is_empty());
        if let (Screen::Nucleus { workspace, .. }, Some(false)) = (self.screen.clone(), running) {
            let action = NucleusAction::Restart { fresh: false, prompt: Some(text) };
            self.nucleus_act(key, &workspace, action, cx);
            self.talk.update(cx, |field, cx| field.set("", cx));
            return;
        }
        match running {
            Some(true) => {}
            Some(false) => return self.say("The tab has exited."),
            None => return self.say("The computer is offline."),
        }
        let rest = mirror.update(cx, |mirror, cx| {
            let free = !pending && asked(&mirror.screen()).is_none();
            let draft = mirror.draft(&agent).filter(|_| free);
            let rest = match (draft, prompt::aside(&agent)) {
                (Some(_), Some(Aside::Key(key))) => {
                    mirror.write(key, cx);
                    None
                }
                (Some(draft), _) => {
                    mirror.erase(&draft, cx);
                    Some(draft)
                }
                _ => None,
            };
            mirror.say(&text, cx);
            rest
        });
        self.link.update(cx, |link, cx| {
            link.chats.entry((key, tab.clone())).or_default().send(&text);
            link.tell_waiting(key, &tab);
            cx.notify();
        });
        self.talk.update(cx, |field, cx| field.set(rest.unwrap_or_default(), cx));
    }

    pub fn open_link(&mut self, key: Key, tab: &str, target: ChatLink, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = target.url {
            cx.open_url(&url);
            return;
        }
        let link = self.link.read(cx);
        let Some(online) = link.online.get(&key) else { return };
        let Some(path) = target.path else {
            let found =
                online.catalog.tabs.iter().find(|item| item.id.starts_with(&target.token)).map(|item| item.id.clone());
            if let Some(found) = found.filter(|_| !target.token.is_empty()) {
                self.open(key, found, window, cx);
            }
            return;
        };
        let found = place(&online.catalog.projects, &path)
            .or_else(|| {
                let project = online.catalog.tab(tab).map(|tab| tab.project.clone()).unwrap_or_default();
                let project = RemoteProject { path: project, ..Default::default() };
                place(&[project], &path)
            })
            .or_else(|| upload(&path));
        match found {
            Some((project, path)) => self.go(Screen::File { key, project, path }, window, cx),
            None => self.say("This file is outside the shared projects."),
        }
    }

    fn attach_menu(&mut self, key: Key, tab: &str, cx: &mut Context<Self>) {
        #[cfg(target_os = "ios")]
        {
            let (key, tab) = (key, tab.to_string());
            self.sheet = Some(Sheet::Menu {
                title: "attach".into(),
                items: vec![
                    sheet::action("photo library", {
                        let (key, tab) = (key.clone(), tab.clone());
                        move |home, _, cx| home.pick_attachments(key, &tab, true, cx)
                    }),
                    sheet::action("files", move |home, _, cx| home.pick_attachments(key, &tab, false, cx)),
                ],
            });
            cx.notify();
        }
        #[cfg(not(target_os = "ios"))]
        self.pick_attachments(key, tab, false, cx);
    }

    fn pick_attachments(&mut self, key: Key, tab: &str, gallery: bool, cx: &mut Context<Self>) {
        let picked = if gallery { crate::picker::pick_gallery(cx) } else { crate::picker::pick(cx) };
        let tab = tab.to_string();
        cx.spawn(async move |this, cx| {
            let files = picked.await.unwrap_or_default();
            let _ = this.update(cx, |home, cx| home.attach(key, &tab, files, cx));
        })
        .detach();
    }

    fn paste_into_chat(&mut self, key: Key, tab: &str, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let image = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.clone()),
            _ => None,
        });
        let Some(image) = image else {
            if let Some(text) = item.text() {
                self.talk.update(cx, |field, cx| {
                    let typed = field.value();
                    field.set(joined(&typed, &text), cx)
                });
            }
            return;
        };
        let folder = std::env::temp_dir().join("nucli-uplink-paste").join(format!("{}", image.id));
        let file = folder.join(format!("image.{}", image.format.extension()));
        let tab = tab.to_string();
        cx.spawn(async move |this, cx| {
            let written = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&file, &image.bytes)).map(|_| file)
                })
                .await;
            let _ = this.update(cx, |home, cx| match written {
                Ok(file) => home.attach(key, &tab, vec![file], cx),
                Err(error) => home.say(format!("The picture was not saved: {error}")),
            });
        })
        .detach();
    }

    pub fn attach(&mut self, key: Key, tab: &str, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        for file in files {
            let done = self.link.update(cx, |link, cx| link.attach(key, tab, file, cx));
            cx.spawn(async move |this, cx| {
                let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
                let _ = this.update(cx, |home, cx| {
                    match outcome {
                        Ok(Response::Attached { text }) => home.talk.update(cx, |field, cx| {
                            let typed = field.value();
                            field.set(format!("{} ", joined(&typed, &text)), cx)
                        }),
                        Ok(_) => {}
                        Err(reason) => home.say(reason),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_project_of_a_linked_file() {
        let project = |path: &str| RemoteProject { path: path.into(), ..Default::default() };
        let projects = [project("/p"), project("/p/inner"), project("C:\\w")];
        assert_eq!(place(&projects, "/p/inner/a.rs"), Some(("/p/inner".into(), "a.rs".into())));
        assert_eq!(place(&projects, "/p/src/b.rs"), Some(("/p".into(), "src/b.rs".into())));
        assert_eq!(place(&projects, "C:\\w\\src\\c.rs"), Some(("C:\\w".into(), "src/c.rs".into())));
        assert_eq!(place(&projects, "/pq/a.rs"), None);
        assert_eq!(joined("hi ", "x"), "hi x");
    }

    #[test]
    fn finds_the_phone_upload_folder() {
        assert_eq!(upload("/T/nucli-uplink/abc/p.jpg"), Some(("/T/nucli-uplink".into(), "abc/p.jpg".into())));
        assert_eq!(upload("/T/nucli-uplink/abc"), None);
        assert_eq!(upload("/p/inner/a.rs"), None);
    }
}
