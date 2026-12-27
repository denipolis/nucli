use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClipboardEntry, Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, list, px,
};
use nucli_core::acts;
use nucli_core::icons;
use nucli_core::modes;
use nucli_core::prompt::{self, Aside};
use nucli_core::react;
use nucli_core::retry;
use nucli_core::session::Activity;
use nucli_core::spinner;
use nucli_core::strip;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{
    ChatLink, ChatRole, NucleusAction, RemoteNucleus, RemoteProject, RemoteTab, Response, TabAction,
};
use nucli_core::uplink::wire::Key;
use nucli_core::working::{Working, tool_phrase};

use crate::bubbles::{self, Look};
use crate::chat::{Shown, turn};
use crate::draft::Draft;
use crate::home::{Home, Screen};
use crate::link::State;
use crate::mirror::Mirror;
use crate::question::{self, Question};
use crate::sheet::{self, Item, Sheet};
use crate::swipe::REPLY;
use crate::{runs, ui};

const CARD_KEYS: [(&str, &str); 6] =
    [("up", "↑"), ("down", "↓"), ("space", "space"), ("tab", "tab"), ("enter", icons::KEY_ENTER), ("escape", "esc")];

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
    Sheet::Menu { title: "Permission mode".into(), items: modes::choices(cycle, now).into_iter().map(item).collect() }
}

fn replying(
    index: usize,
    bubble: Div,
    text: String,
    weak: &WeakEntity<Home>,
    slides: &Option<WeakEntity<Home>>,
    theme: &Theme,
    cx: &App,
) -> Div {
    let id = format!("reply-{index}");
    let offset = slides.as_ref().and_then(|home| home.read_with(cx, |home, _| home.slid_by(&id)).ok()).unwrap_or(0.0);
    let weak = weak.clone();
    div()
        .relative()
        .on_scroll(move |event, window, cx| {
            let _ = weak.update(cx, |home, cx| {
                if home.nudged(&id, event, cx) {
                    home.reply_to(text.clone(), window, cx);
                }
            });
        })
        .when(offset < 0.0, |this| {
            let color = if offset <= -REPLY { theme.accent } else { theme.faint };
            let glyph = div().text_color(color).opacity((-offset / REPLY).min(1.0)).child(icons::REPLY);
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(REPLY))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph),
            )
        })
        .child(bubble.left(px(offset)))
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

    pub fn chat_body(
        &mut self,
        mirror: Entity<Mirror>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (key, tab) = {
            let mirror = mirror.read(cx);
            (mirror.key, mirror.tab.clone())
        };
        let grid = mirror.read(cx).screen();
        let writes = self.link.read(cx).writes(&key);
        let (remote, control) = {
            let link = self.link.read(cx);
            (link.catalog(&key).and_then(|catalog| catalog.tab(&tab)).cloned(), link.control(&key))
        };
        let running = remote.as_ref().is_some_and(|remote| remote.running);
        let question = question::read(&grid).filter(|_| running);
        let idle = remote.as_ref().is_some_and(|remote| remote.activity == Activity::Idle) && question.is_none();
        let (state, unsent) = self.link.update(cx, |link, _| {
            let chat = link.chats.entry((key, tab.clone())).or_default();
            let back = chat.stuck(idle).map(|text| (text, "Not delivered"));
            let back = back.or_else(|| Some((chat.stopped(idle, &grid.lines)?, "Stopped before an answer")));
            (chat.list(), back)
        });
        self.link.update(cx, |link, _| link.tell_waiting(key, &tab));
        self.talk_to(key, &tab, cx);
        if let Some((text, why)) = unsent {
            mirror.update(cx, |mirror, cx| mirror.erase(&text, cx));
            self.talk.update(cx, |field, cx| {
                let rest = field.value();
                field.set(joined(&text, &rest), cx)
            });
            self.say(format!("{why}. The message is back in the input."));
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
        let empty = state.item_count() == 0 && self.link.read(cx).state(&key) == State::Offline;
        let messages = match empty {
            true => div()
                .flex_1()
                .min_h_0()
                .child(ui::empty(
                    icons::DISCONNECT,
                    "This chat is not on the phone",
                    "Chats you have opened here can be read offline.",
                    theme,
                ))
                .into_any_element(),
            false => self.messages(key, &tab, state, working, thought, control, window, cx),
        };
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
                .text_size(ui::small())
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
                .text_size(ui::small())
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
                    this.child(ui::key("stop", icons::STOP, theme).my(px(-6.0)).text_color(theme.red).on_click(
                        cx.listener(|home, _, _, cx| {
                            if let Some(mirror) = home.mirror(cx) {
                                mirror.update(cx, |mirror, cx| mirror.write(b"\x1b", cx));
                            }
                        }),
                    ))
                })
        });
        let subagent_rows = subagents.into_iter().map(|subagent| {
            let (id, tab) = (subagent.id.clone(), tab.clone());
            ui::row(SharedString::from(format!("subagent-{}", subagent.id)), theme)
                .min_h(px(32.0))
                .py(px(4.0))
                .gap(px(8.0))
                .text_size(ui::small())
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
            .children(question.map(|question| self.asks(key, &tab, &question, control, theme, cx)))
            .when(writes && remote.is_some(), |this| this.child(self.composer(key, &tab, remote.as_ref(), theme, cx)))
    }

    #[allow(clippy::too_many_arguments)]
    fn messages(
        &self,
        key: Key,
        tab: &str,
        state: gpui::ListState,
        working: bool,
        thought: Option<String>,
        control: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = (key, tab.to_string());
        let weak = cx.entity().downgrade();
        let link = self.link.clone();
        let tab = tab.to_string();
        let open: bubbles::Open = {
            let (weak, tab) = (weak.clone(), tab.clone());
            Rc::new(move |target, window, cx| {
                let _ = weak.update(cx, |home, cx| home.open_link(key, &tab, target, window, cx));
            })
        };
        let toggle = |run: bool| -> bubbles::Tap {
            let (link, tab) = (link.clone(), tab.clone());
            Rc::new(move |index, _, cx| {
                link.update(cx, |link, cx| {
                    if let Some(chat) = link.chats.get_mut(&(key, tab.clone())) {
                        chat.toggle(index, run);
                    }
                    cx.notify();
                })
            })
        };
        let (expand, unfold) = (toggle(false), toggle(true));
        let files: bubbles::Tap = {
            let (weak, tab) = (weak.clone(), tab.clone());
            Rc::new(move |index, window, cx| {
                let _ = weak.update(cx, |home, cx| home.turn_files(key, &tab, index, window, cx));
            })
        };
        let hold: bubbles::Tap = {
            let (weak, tab) = (weak.clone(), tab.clone());
            Rc::new(move |index, _, cx| {
                let _ = weak.update(cx, |home, cx| home.message_menu(key, &tab, index, cx));
            })
        };
        let (workspace, names) = self.names(key, &tab, cx);
        let follow: bubbles::Follow = {
            let weak = weak.clone();
            Rc::new(move |target, window, cx| {
                let _ = weak.update(cx, |home, cx| match target {
                    acts::Open::Tab(tab) => home.open(key, tab, window, cx),
                    acts::Open::Idea(idea) => {
                        home.go(Screen::Idea { key, workspace: workspace.clone(), idea }, window, cx)
                    }
                });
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
        let reacting = self.draft().map(|draft| draft.reacting.clone()).unwrap_or_default();
        let slides = self.slide.is_some().then(|| cx.entity().downgrade());
        let replies = control && self.link.read(cx).chats.get(&place).is_some_and(|chat| chat.agent.is_none());
        let bottom = state.clone();
        let list = list(state, move |index, window, cx| {
            let theme = ui::theme(window, cx);
            let link = link.read(cx);
            let Some(chat) = link.chats.get(&(key, tab.clone())) else { return div().into_any_element() };
            let shown = chat.shown();
            let item = shown.get(index);
            let preview = crate::viz_media::Preview {
                link: &link_entity,
                origin: item.and_then(|item| item.origin.clone()),
                media: &chat.media,
                accent: theme.accent,
            };
            let media = |video, path, caption, id| preview.render(video, path, caption, id);
            let waiting = reacting.get(&index).copied();
            let look = Look {
                theme: &theme,
                links: &chat.links,
                open: open.clone(),
                media: &media,
                visual_scale: (crate::prefs::get(cx).ui_font_size / 13.).max(1.),
                expand: expand.clone(),
                unfold: unfold.clone(),
                files: files.clone(),
                hold: hold.clone(),
                follow: follow.clone(),
                agent: agent.clone(),
                expanded: &chat.expanded,
                unfolded: &chat.unfolded,
                names: &names,
                reaction: waiting.or(chat.placed.shown.get(&index).copied()),
                waiting: waiting.is_some(),
                working,
            };
            let mut last = index;
            let rows = item.is_some_and(|item| item.message.call.is_some() || item.event.is_some());
            let content = match item {
                Some(_) if chat.placed.hidden.contains(&index) => return div().into_any_element(),
                Some(item) if item.message.call.is_some() => {
                    let run = runs::around(shown, index);
                    last = run.end - 1;
                    let start = run.start;
                    match runs::run(shown, run, &look).filter(|_| start == index) {
                        Some(run) => run,
                        None => return div().into_any_element(),
                    }
                }
                Some(item) => {
                    let bubble = bubbles::bubble(index, item, &look);
                    let said = item.message.task.is_none() && item.event.is_none();
                    let footer = runs::turn_end(shown, index, working).then(|| {
                        let edits = runs::edits(shown, index, &chat.changed);
                        runs::footer(index, item.message.took, &edits, &look)
                    });
                    let held = hold.clone();
                    let bubble = div()
                        .relative()
                        .child(bubble)
                        .when(said, |this| this.child(ui::hold(move |_, window, cx| held(index, window, cx))));
                    let bubble = match said && replies {
                        true => replying(index, bubble, item.text.clone(), &weak, &slides, &theme, cx),
                        false => bubble,
                    };
                    div().child(bubble).children(footer.flatten()).into_any_element()
                }
                None => match chat.unsent(index - shown.len()) {
                    Some(text) => {
                        let sending = !working && index - shown.len() >= chat.waiting.len();
                        bubbles::pending(index, text, sending, &look)
                    }
                    None => div().into_any_element(),
                },
            };
            let thought = thought.clone().filter(|_| chat.agent.is_none() && last + 1 == shown.len());
            div()
                .when(index == 0, |this| this.pt(px(12.0)))
                .pb(px(if rows { 2.0 } else { 10.0 }))
                .child(content)
                .children(
                    thought.map(|text| div().px(px(12.0)).pt(px(10.0)).italic().text_color(theme.muted).child(text)),
                )
                .into_any_element()
        })
        .size_full();
        let theme = ui::theme(window, cx);
        let away = bottom.is_scrolled_to_end() == Some(false);
        let unseen = self.link.update(cx, |link, _| {
            let chat = link.chats.entry(place.clone()).or_default();
            if !away {
                chat.unseen = 0;
            }
            chat.unseen
        });
        let latest = away.then(|| {
            div()
                .id("latest")
                .absolute()
                .right(px(12.0))
                .bottom(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(40.0))
                .px(px(13.0))
                .bg(theme.elevated)
                .border_1()
                .border_color(if unseen > 0 { theme.accent } else { theme.border })
                .occlude()
                .when(unseen > 0, |this| {
                    this.child(div().text_size(ui::small()).child(ui::count(unseen, "new message")))
                })
                .child(div().text_color(theme.accent).child(icons::CHEVRON_DOWN))
                .on_click(cx.listener(move |home, _, _, cx| {
                    home.link.update(cx, |link, _| link.chats.entry(place.clone()).or_default().latest());
                    cx.notify();
                }))
        });
        div().relative().flex_1().min_h_0().child(list).children(latest).into_any_element()
    }

    fn names(&self, key: Key, tab: &str, cx: &Context<Self>) -> (String, acts::Names) {
        let Some(catalog) = self.link.read(cx).catalog(&key) else { return Default::default() };
        let has = |nucleus: &RemoteNucleus| nucleus.tab.as_ref().is_some_and(|main| main.id == tab);
        let own = catalog.workspaces.iter().find(|space| space.nucleus.as_ref().is_some_and(has));
        let space = own.or_else(|| {
            let place = &catalog.tab(tab)?.workspace;
            catalog.workspaces.iter().find(|space| space.name == *place)
        });
        let nucleus = space.and_then(|space| space.nucleus.as_ref());
        let ideas = nucleus.and_then(|nucleus| nucleus.ideas.as_ref()).into_iter().flatten();
        let names = acts::Names {
            nucleus: nucleus.and_then(|nucleus| nucleus.tab.as_ref()).map(|main| main.id.clone()),
            tabs: catalog.tabs.iter().map(|tab| (tab.id.clone(), tab.title.clone())).collect(),
            ideas: ideas.map(|idea| (idea.id.clone(), idea.title.clone(), idea.tab.clone())).collect(),
        };
        (space.map(|space| space.name.clone()).unwrap_or_default(), names)
    }

    fn asks(
        &self,
        key: Key,
        tab: &str,
        question: &Question,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let bare = question.choices.is_empty() || question.choices.iter().any(|choice| choice.checked.is_some());
        let view = self.question_view(key, tab, question, None, theme, cx).pt(px(11.0));
        let keys = CARD_KEYS.into_iter().map(|(name, label)| {
            ui::key(SharedString::from(format!("card-{name}")), label, theme).flex_1().on_click(cx.listener(
                move |home, _, _, cx| {
                    if let Some(mirror) = home.mirror(cx) {
                        mirror.update(cx, |mirror, cx| mirror.press(name, cx));
                    }
                },
            ))
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .max_h(gpui::relative(0.6))
            .border_t_1()
            .border_color(theme.orange)
            .bg(theme.surface)
            .child(div().id("asks").min_h_0().overflow_y_scroll().child(view))
            .when(control && bare, |this| {
                this.child(div().flex().flex_none().border_t_1().border_color(theme.border).children(keys))
            })
    }

    fn composer(&self, key: Key, tab: &str, remote: Option<&RemoteTab>, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let attach_tab = tab.to_string();
        let running = remote.is_some_and(|remote| remote.running);
        let mode = remote.filter(|_| running).and_then(|remote| self.mode_chip(key, remote, theme, cx));
        let bare = self.draft().is_none_or(Draft::bare);
        let ready = !bare || !self.talk.read(cx).value().trim().is_empty();
        let attached = self.attached_line(theme, cx);
        let row = div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(4.0))
            .when(running, |this| {
                this.child(
                    ui::button("attach", icons::ADD, theme)
                        .on_click(cx.listener(move |home, _, _, cx| home.attach_menu(key, &attach_tab, cx))),
                )
            })
            .child(div().flex_1().min_w_0().child(self.talk.clone()))
            .child(
                ui::button("send", icons::SEND, theme)
                    .when(ready, |this| this.bg(theme.accent).text_color(theme.on_accent))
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
            .children(attached)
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
            .text_size(ui::small())
            .text_color(modes::color(&now, theme))
            .on_click(cx.listener(move |home, _, _, cx| home.show(mode_menu(key, &tab, &cycle, &now), cx)));
        Some(div().flex().child(chip))
    }

    pub fn send_chat(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(mirror) = self.mirror(cx) else { return };
        let (key, tab) = {
            let mirror = mirror.read(cx);
            (mirror.key, mirror.tab.clone())
        };
        let typed = self.talk.read(cx).value().trim().to_string();
        let mut draft = self.draft().cloned().unwrap_or_default();
        let link = self.link.read(cx);
        let online = link.online.get(&key).filter(|_| link.state(&key) == State::Online);
        let state = online.and_then(|online| online.catalog.tab(&tab));
        let running = state.map(|tab| tab.running);
        let working = state.is_some_and(|tab| tab.activity == Activity::Working);
        let turns: Vec<_> =
            link.chats.get(&(key, tab.clone())).into_iter().flat_map(|chat| &chat.messages).map(turn).collect();
        let text = draft.message(&typed, |index, emoji| react::aim(&turns, index, emoji, working));
        drop(turns);
        if text.is_empty() {
            return;
        }
        if let (Screen::Main, Some((_, workspace)), Some(false)) = (&self.screen, self.here(cx), running) {
            let action = NucleusAction::Restart { fresh: false, prompt: Some(text) };
            self.nucleus_act(key, &workspace, action, cx);
            return self.sent(draft, cx);
        }
        match running {
            Some(true) => {}
            Some(false) => return self.say("The tab has exited."),
            None => return self.say("The computer is offline."),
        }
        let rest = self.say_to(&mirror, &text, cx);
        self.link.update(cx, |link, cx| {
            link.chats.entry((key, tab.clone())).or_default().send(&text);
            link.tell_waiting(key, &tab);
            cx.notify();
        });
        draft.text = rest.unwrap_or_default();
        self.sent(draft, cx);
    }

    pub fn say_to(&self, mirror: &Entity<Mirror>, text: &str, cx: &mut Context<Self>) -> Option<String> {
        let place = (mirror.read(cx).key, mirror.read(cx).tab.clone());
        let link = self.link.read(cx);
        let tab = link.online.get(&place.0).and_then(|online| online.catalog.tab(&place.1));
        let agent = tab.and_then(|tab| tab.agent.clone()).unwrap_or_default();
        let pending = link.chats.get(&place).is_some_and(|chat| !chat.sent.is_empty());
        mirror.update(cx, |mirror, cx| {
            let free = !pending && crate::question::read(&mirror.screen()).is_none();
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
            mirror.say(text, cx);
            rest
        })
    }

    fn sent(&mut self, left: Draft, cx: &mut Context<Self>) {
        self.talk.update(cx, |field, cx| field.set(left.text.clone(), cx));
        self.change_draft(|draft| *draft = left, cx);
        self.keep_draft(cx);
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
            Some((project, path)) => self.go_line(key, project, path, target.line, window, cx),
            None => self.say("This file is outside the shared projects."),
        }
    }

    fn attach_menu(&mut self, key: Key, tab: &str, cx: &mut Context<Self>) {
        let (photos, files, paste) = (tab.to_string(), tab.to_string(), tab.to_string());
        let items = vec![
            sheet::action("Photo library", move |home, _, cx| home.pick_attachments(key, &photos, true, cx)),
            sheet::action("Files", move |home, _, cx| home.pick_attachments(key, &files, false, cx)),
            sheet::action("Paste", move |home, _, cx| home.paste_into_chat(key, &paste, cx)),
        ];
        self.show(Sheet::Menu { title: "Attach".into(), items }, cx);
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
