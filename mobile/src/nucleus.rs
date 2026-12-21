use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::ideas::{Actor, Event, Status, preview};
use nucli_core::markdown::{Block, block};
use nucli_core::notes::{DONE, closed, count, linked, outline, status};
use nucli_core::session::Activity;
use nucli_core::theme::{ItemColor, Theme};
use nucli_core::uplink::protocol::{
    Catalog, ChatLink, NotePick, NucleusAction, RemoteIdea, RemoteNote, RemoteNucleus, RemoteTab, Request,
};
use nucli_core::uplink::wire::Key;

use crate::board;
use crate::bubbles::{self, Open};
use crate::home::{Home, Screen};
use crate::sheet::{Item, Sheet, action, confirm};
use crate::ui;
use crate::workspace::in_workspace;

const TABS: [(&str, &str); 2] = [(icons::NUCLEUS, "chat"), (icons::NOTE, "notes")];

pub fn nucleus_of<'a>(catalog: &'a Catalog, workspace: &str) -> Option<&'a RemoteNucleus> {
    catalog.workspaces.iter().find(|item| item.name == workspace)?.nucleus.as_ref()
}

pub fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

pub fn progress(text: &str) -> (usize, usize) {
    text.lines().fold((0, 0), |(done, total), line| match block(line) {
        Block::Item(_, "✓", _) => (done + 1, total + 1),
        Block::Item(_, "○", _) => (done, total + 1),
        _ => (done, total),
    })
}

fn folded(note: &RemoteNote, title: &str) -> bool {
    note.groups.get(title).copied().unwrap_or(title == DONE)
}

fn target<'a>(notes: &'a [RemoteNote], name: &str) -> Option<&'a RemoteNote> {
    notes.iter().find(|note| note.name == name).or_else(|| {
        notes.iter().find(|note| note.tab.as_ref().is_some_and(|tab| !name.is_empty() && tab.starts_with(name)))
    })
}

fn color(notes: &[RemoteNote], note: &RemoteNote) -> Option<ItemColor> {
    let links = |other: &RemoteNote| {
        other.text.lines().any(|line| match block(line) {
            Block::Item(_, _, item) => {
                linked(item).1.and_then(|name| target(notes, name)).is_some_and(|found| found.name == note.name)
            }
            _ => false,
        })
    };
    note.color
        .or_else(|| notes.iter().filter(|other| other.name != note.name && links(other)).find_map(|other| other.color))
}

fn left(decides: u64, since: std::time::Instant) -> String {
    let left = decides.saturating_sub(since.elapsed().as_secs());
    format!("decides in {}:{:02}", left / 60, left % 60)
}

fn tab_state(tab: &RemoteTab, time: u128, theme: &Theme) -> (String, Hsla) {
    let (text, color) = board::status(tab, time, theme);
    match text.as_ref() {
        "" => ("idle".into(), theme.faint),
        _ if tab.running && tab.activity == Activity::Working => (format!("{text} working"), color),
        _ => (text.to_string(), color),
    }
}

struct Card<'a> {
    key: Key,
    workspace: &'a str,
    catalog: &'a Catalog,
    nucleus: &'a RemoteNucleus,
    control: bool,
    open: Open,
    since: std::time::Instant,
}

impl Home {
    pub fn nucleus_row(&self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let link = self.link.read(cx);
        let nucleus = nucleus_of(&link.online.get(&key)?.catalog, workspace)?;
        let time = self.shown.elapsed().as_millis();
        let (state, color) = match &nucleus.tab {
            Some(tab) => tab_state(tab, time, theme),
            None if nucleus.starting => (format!("{} starting", ui::spinner(time)), theme.accent),
            None => ("not running".into(), theme.faint),
        };
        let mut detail = vec![ui::count(nucleus.notes.len(), "note")];
        if !nucleus.reviews.is_empty() {
            detail.push(ui::count(nucleus.reviews.len(), "review"));
        }
        let name = workspace.to_string();
        Some(
            ui::row("nucleus", theme)
                .child(div().flex_none().w(px(18.0)).text_color(theme.accent).child(icons::NUCLEUS))
                .child(
                    div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child("nucleus")).child(
                        div().truncate().text_size(px(ui::SMALL)).text_color(theme.faint).child(detail.join(" · ")),
                    ),
                )
                .child(div().flex_none().text_size(px(ui::SMALL)).text_color(color).child(state))
                .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
                .on_click(cx.listener(move |home, _, window, cx| {
                    home.go(Screen::Nucleus { key, workspace: name.clone() }, window, cx)
                }))
                .into_any_element(),
        )
    }

    pub fn nucleus_live(&self, cx: &Context<Self>) -> bool {
        let Screen::Nucleus { key, workspace } = &self.screen else { return false };
        let link = self.link.read(cx);
        link.online.get(key).and_then(|online| nucleus_of(&online.catalog, workspace)).is_some_and(|nucleus| {
            nucleus.starting
                || nucleus.tab.as_ref().is_some_and(|tab| tab.running && tab.activity == Activity::Working)
                || nucleus.notes.iter().any(|note| note.decides.is_some())
        })
    }

    pub fn follow_nucleus(&mut self, cx: &mut Context<Self>) {
        let Screen::Nucleus { key, workspace } = self.screen.clone() else { return };
        let tab = self
            .link
            .read(cx)
            .online
            .get(&key)
            .and_then(|online| nucleus_of(&online.catalog, &workspace))
            .and_then(|nucleus| nucleus.tab.as_ref())
            .map(|tab| (key, tab.id.clone()));
        self.mirror_tab(tab, cx);
    }

    pub fn nucleus_act(&mut self, key: Key, workspace: &str, action: NucleusAction, cx: &mut Context<Self>) {
        self.send_then(key, Request::Nucleus { workspace: workspace.to_string(), action }, |_, _| {}, cx);
    }

    pub fn nucleus_screen(
        &mut self,
        key: Key,
        workspace: &str,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (catalog, control) = {
            let link = self.link.read(cx);
            (link.online.get(&key).map(|online| online.catalog.clone()), link.control(&key))
        };
        let nucleus = catalog.as_ref().and_then(|catalog| nucleus_of(catalog, workspace)).cloned();
        let header = self.nucleus_header(key, workspace, nucleus.as_ref(), control, theme, cx);
        let count = nucleus.as_ref().map_or(0, |nucleus| nucleus.notes.len() + nucleus.reviews.len());
        let [chat, notes] = ui::tabs(TABS, usize::from(self.notes), theme);
        let tabs = div()
            .flex()
            .flex_none()
            .gap(px(2.0))
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(theme.border)
            .child(chat.on_click(cx.listener(|home, _, _, cx| {
                home.notes = false;
                cx.notify();
            })))
            .child(notes.when(count > 0, |this| this.child(count.to_string())).on_click(cx.listener(
                |home, _, _, cx| {
                    home.notes = true;
                    cx.notify();
                },
            )));
        let body = match (catalog.as_ref(), nucleus.as_ref()) {
            (Some(catalog), Some(nucleus)) if self.notes => {
                let list = self.notes_list(key, workspace, catalog, nucleus, control, theme, cx);
                ui::scroll("notes", &self.scroll).child(list).into_any_element()
            }
            (Some(catalog), Some(nucleus)) => match (nucleus.tab.as_ref(), self.mirror.clone()) {
                (Some(tab), Some(mirror)) if mirror.read(cx).tab == tab.id => {
                    self.link_tabs(key, workspace, catalog, &tab.id, cx);
                    self.chat_body(mirror, theme, window, cx).into_any_element()
                }
                _ => self.nucleus_welcome(key, workspace, catalog, nucleus, control, theme, cx),
            },
            (None, _) => ui::hint("The computer is offline.", theme).py(px(24.0)).into_any_element(),
            (_, None) => ui::hint("This workspace shares no Nucleus.", theme).py(px(24.0)).into_any_element(),
        };
        div().flex_1().min_h_0().flex().flex_col().child(header).child(tabs).child(body).into_any_element()
    }

    fn nucleus_header(
        &self,
        key: Key,
        workspace: &str,
        nucleus: Option<&RemoteNucleus>,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let time = self.shown.elapsed().as_millis();
        let device = self.link.read(cx).device(&key).map(|device| device.name.clone()).unwrap_or_default();
        let (state, color) = match nucleus {
            None => ("offline".into(), theme.yellow),
            Some(_) if !control => ("view only".into(), theme.faint),
            Some(nucleus) => match &nucleus.tab {
                Some(tab) => tab_state(tab, time, theme),
                None if nucleus.starting => (format!("{} starting", ui::spinner(time)), theme.accent),
                None => ("not running".into(), theme.faint),
            },
        };
        ui::bar(theme)
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(div().flex_none().text_color(theme.accent).child(icons::NUCLEUS))
            .child(
                div().flex().flex_col().flex_1().min_w_0().px(px(6.0)).child(div().truncate().child("nucleus")).child(
                    div()
                        .truncate()
                        .text_size(px(ui::SMALL))
                        .text_color(theme.faint)
                        .child(format!("{device} · {workspace}")),
                ),
            )
            .child(div().flex_none().pr(px(10.0)).text_size(px(ui::SMALL)).text_color(color).child(state))
    }

    #[allow(clippy::too_many_arguments)]
    fn nucleus_welcome(
        &self,
        key: Key,
        workspace: &str,
        catalog: &Catalog,
        nucleus: &RemoteNucleus,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let time = self.shown.elapsed().as_millis();
        let line = |text: String, color: Hsla| div().text_size(px(ui::SMALL)).text_color(color).child(text);
        let mut body = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(24.0))
            .child(div().text_size(px(40.0)).line_height(px(48.0)).text_color(theme.accent).child(icons::NUCLEUS))
            .child(div().font_weight(FontWeight::BOLD).child("NUCLEUS"))
            .child(line("one agent that runs this whole workspace".into(), theme.muted))
            .child(div().h(px(12.0)));
        let profile = nucleus.profile.clone().unwrap_or_else(|| "the nucleus".into());
        if nucleus.starting || nucleus.tab.is_some() {
            return body
                .child(line(format!("{} starting {profile}…", ui::spinner(time)), theme.accent))
                .into_any_element();
        }
        if !control {
            return body.child(line("not running; this phone can only watch".into(), theme.faint)).into_any_element();
        }
        let mut agents: Vec<String> =
            catalog.launchers.iter().filter(|launcher| launcher.agent).map(|launcher| launcher.name.clone()).collect();
        if let Some(at) = agents.iter().position(|name| Some(name) == nucleus.profile.as_ref()) {
            let remembered = agents.remove(at);
            agents.insert(0, remembered);
        }
        if agents.is_empty() {
            return body.child(line("this computer has no agent profiles".into(), theme.faint)).into_any_element();
        }
        for (index, name) in agents.into_iter().enumerate() {
            let workspace = workspace.to_string();
            let (id, label) =
                (SharedString::from(format!("start-{name}")), format!("{} start with {name}", icons::RUN));
            let button = if index == 0 { ui::primary(id, label, theme) } else { ui::secondary(id, label, theme) };
            body = body.child(button.w_full().on_click(cx.listener(move |home, _, _, cx| {
                home.nucleus_act(key, &workspace, NucleusAction::Start { profile: name.clone() }, cx)
            })));
        }
        body.into_any_element()
    }

    fn link_tabs(&mut self, key: Key, workspace: &str, catalog: &Catalog, tab: &str, cx: &mut Context<Self>) {
        let ids: Vec<String> = catalog
            .tabs
            .iter()
            .filter(|item| in_workspace(catalog, item, workspace))
            .map(|item| short(&item.id).to_string())
            .collect();
        self.link.update(cx, |link, _| {
            let chat = link.chats.entry((key, tab.to_string())).or_default();
            for id in ids {
                chat.links.entry(id.clone()).or_insert(ChatLink { token: id, ..Default::default() });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn notes_list(
        &self,
        key: Key,
        workspace: &str,
        catalog: &Catalog,
        nucleus: &RemoteNucleus,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let weak = cx.entity().downgrade();
        let open: Open = Rc::new(move |target, window, cx| {
            let _ = weak.update(cx, |home, cx| home.open_link(key, "", target, window, cx));
        });
        let since = self.link.read(cx).online.get(&key).map_or_else(std::time::Instant::now, |online| online.since);
        let card = Card { key, workspace, catalog, nucleus, control, open, since };
        let mut list = div().flex().flex_col().gap(px(10.0)).px(px(10.0)).py(px(10.0));
        for review in &nucleus.reviews {
            list = list.child(self.review_card(key, workspace, catalog, review, control, theme, cx));
        }
        if nucleus.notes.is_empty() && nucleus.reviews.is_empty() {
            list = list.child(ui::hint("The Nucleus shows no notes yet.", theme));
        }
        let ordered =
            nucleus.notes.iter().filter(|note| note.left).chain(nucleus.notes.iter().filter(|note| !note.left));
        for note in ordered {
            list = list.child(self.note_card(&card, note, theme, cx));
        }
        list
    }

    fn note_card(&self, card: &Card, note: &RemoteNote, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let time = self.shown.elapsed().as_millis();
        let (key, workspace) = (card.key, card.workspace.to_string());
        let tab = note.tab.as_ref().and_then(|id| card.catalog.tab(id)).cloned();
        let (glyph, tint, title): (&str, Hsla, String) = match (&tab, &note.changes) {
            (Some(tab), _) => {
                let (glyph, color) = board::glyph(tab);
                (glyph, color.map_or(theme.blue, |color| color.color(theme.dark)), tab.title.clone())
            }
            (None, _) if note.tab.is_some() => (icons::AGENT, theme.faint, "closed tab".into()),
            (None, Some(path)) => {
                (icons::CHANGES, theme.cyan, format!("changes · {}", board::project_name(card.catalog, path)))
            }
            (None, None) if note.name == "plan" => (icons::PLAN, theme.accent, "plan".into()),
            (None, None) => (icons::NOTE, theme.yellow, note.name.clone()),
        };
        let waiting = tab.as_ref().is_some_and(|tab| tab.running && tab.activity == Activity::Waiting);
        let tint = match color(&card.nucleus.notes, note) {
            _ if waiting => theme.orange,
            Some(color) => color.color(theme.dark),
            None => tint,
        };
        let title = if note.title.is_empty() { title } else { note.title.clone() };
        let (done, total) = progress(&note.text);
        let (name, folded) = (note.name.clone(), note.folded);
        let (held, menu_note) = (workspace.clone(), note.clone());
        let bar = div()
            .id(SharedString::from(format!("note-bar-{}", note.name)))
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(40.0))
            .px(px(10.0))
            .bg(theme.surface)
            .active(|style| style.bg(theme.hover))
            .child(div().flex_none().text_color(tint).child(glyph))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(title))
            .when(total > 0, |this| {
                let color = if done == total { theme.green } else { tint };
                this.child(
                    div().flex_none().text_size(px(ui::SMALL)).text_color(color).child(format!("{done}/{total}")),
                )
            })
            .child(div().flex_none().text_color(theme.faint).child(if folded {
                icons::CHEVRON_RIGHT
            } else {
                icons::CHEVRON_DOWN
            }))
            .when(card.control, |this| {
                this.on_click(cx.listener(move |home, _, _, cx| {
                    home.nucleus_act(key, &workspace, NucleusAction::Fold { note: name.clone(), folded: !folded }, cx)
                }))
                .child(ui::hold(cx.listener(move |home, _, _, cx| {
                    let sheet = home.note_menu(key, &held, &menu_note, cx);
                    home.show(sheet, cx)
                })))
            });
        let mut lines: Vec<AnyElement> = Vec::new();
        if !note.folded {
            if let Some(tab) = &tab {
                lines.extend(self.task_lines(card, note, tab, time, theme, cx));
            }
            if note.changes.is_some() {
                lines.extend(self.change_lines(card.key, note, theme, cx));
            }
            if let Some(ideas) = &card.nucleus.ideas
                && let Some(root) = ideas.iter().find(|idea| idea.note.as_ref() == Some(&note.name))
            {
                lines.extend(self.idea_rows(card, note, ideas, root, theme, cx));
            } else {
                lines.extend(self.note_rows(card, note, theme, cx));
            }
        }
        div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(tint)
            .child(bar)
            .when(!lines.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .children(lines),
                )
            })
            .into_any_element()
    }

    fn change_lines(&self, key: Key, note: &RemoteNote, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if note.files.is_empty() {
            return vec![small_line("no uncommitted changes", theme.faint)];
        }
        let total = div()
            .flex()
            .gap(px(6.0))
            .text_size(px(ui::SMALL))
            .text_color(theme.faint)
            .child(ui::count(note.files.len(), "file"))
            .child(div().text_color(theme.green).child(format!("+{}", note.added)))
            .child(div().text_color(theme.red).child(format!("-{}", note.removed)));
        let project = note.changes.clone().unwrap_or_default();
        let rows = note.files.iter().enumerate().map(|(index, file)| {
            let (glyph, color) = icons::file(file);
            let screen = Screen::Diff { key, project: project.clone(), path: file.clone(), commit: None };
            div()
                .id(SharedString::from(format!("note-{}-file-{index}", note.name)))
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_h(px(32.0))
                .child(div().flex_none().text_color(color.color(theme.dark)).child(glyph))
                .child(div().flex_1().min_w_0().truncate().child(file.clone()))
                .on_click(cx.listener(move |home, _, window, cx| home.go(screen.clone(), window, cx)))
                .into_any_element()
        });
        std::iter::once(total.into_any_element()).chain(rows).collect()
    }

    fn task_lines(
        &self,
        card: &Card,
        note: &RemoteNote,
        tab: &RemoteTab,
        time: u128,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (word, color) = tab_state(tab, time, theme);
        let waiting = tab.running && tab.activity == Activity::Waiting;
        let project = board::project_name(card.catalog, &tab.project);
        let (key, id) = (card.key, tab.id.clone());
        let line = div()
            .id(SharedString::from(format!("note-task-{}", note.name)))
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(32.0))
            .text_size(px(ui::SMALL))
            .active(|style| style.bg(theme.hover))
            .child(div().flex_none().text_color(color).child(word))
            .children(
                note.decides
                    .filter(|_| waiting)
                    .map(|decides| div().flex_none().text_color(theme.orange).child(left(decides, card.since))),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(theme.faint).child(project))
            .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
            .on_click(cx.listener(move |home, _, window, cx| home.open(key, id.clone(), window, cx)));
        let latest = note.latest.clone().map(|text| {
            div().truncate().text_size(px(ui::SMALL)).text_color(theme.faint).child(text).into_any_element()
        });
        std::iter::once(line.into_any_element()).chain(latest).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn idea_rows(
        &self,
        card: &Card,
        note: &RemoteNote,
        ideas: &[RemoteIdea],
        root: &RemoteIdea,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if !root.text.is_empty() || !root.summary.is_empty() {
            rows.push(self.idea_content(card, root, None, theme, cx));
        }
        let children: Vec<_> = ideas
            .iter()
            .filter(|idea| {
                if root.id == "plan" {
                    idea.id != "plan" && idea.parent.as_deref().is_none_or(|parent| parent == "plan")
                } else {
                    idea.parent.as_ref() == Some(&root.id)
                }
            })
            .collect();
        let mut index = 0;
        for status in Status::GROUPS {
            let group: Vec<_> = children.iter().copied().filter(|idea| idea.status.group() == status).collect();
            if group.is_empty() {
                continue;
            }
            let title = status.title();
            let shut = folded(note, title);
            rows.push(self.group_heading(
                card,
                note,
                title,
                group.len(),
                shut,
                nucli_core::notes::status(title, theme),
                theme,
                cx,
            ));
            if shut {
                continue;
            }
            for child in group {
                self.idea_child(card, note, ideas, child, 0, &mut index, &mut rows, theme, cx);
            }
        }
        let mut family = vec![root];
        let mut at = 0;
        while at < family.len() {
            let parent = &family[at].id;
            family.extend(ideas.iter().filter(|idea| {
                idea.parent.as_ref() == Some(parent) && (root.id == "plan" || idea.note.is_none() || idea.hidden)
            }));
            at += 1;
        }
        for (title, tint) in
            [("Needs you", theme.orange), ("Steps", theme.muted), ("Results", theme.green), ("Activity", theme.muted)]
        {
            if root.id == "plan" && title != "Needs you" {
                continue;
            }
            let mut entries = Vec::new();
            for idea in &family {
                for entry in &idea.log {
                    let closed = |id: &str| idea.log.iter().any(|entry| entry.event.closes() == Some(id));
                    let section = match &entry.event {
                        Event::Question { id, .. } | Event::Blocker { id, .. } if !closed(id) => "Needs you",
                        Event::Step { .. } => "Steps",
                        Event::Result { .. } => "Results",
                        Event::Action { .. } | Event::Question { .. } | Event::Blocker { .. } => "Activity",
                        _ => continue,
                    };
                    if section == title {
                        entries.push((*idea, entry));
                    }
                }
            }
            if entries.is_empty() {
                continue;
            }
            let shut = note.groups.get(title).copied().unwrap_or(title == "Activity");
            rows.push(self.group_heading(card, note, title, entries.len(), shut, Some(tint), theme, cx));
            if shut {
                continue;
            }
            for (idea, entry) in entries {
                let glyph = match &entry.event {
                    Event::Question { .. } => icons::QUESTION,
                    Event::Blocker { .. } => icons::CROSS,
                    Event::Step { id, .. } if !idea.log.iter().any(|entry| entry.event.closes() == Some(id)) => "○",
                    Event::Action { .. } => icons::DOT,
                    _ => icons::CHECK,
                };
                let action = match &entry.event {
                    Event::Step { id, .. } if glyph == "○" => Some(Event::Done { step: id.clone() }),
                    Event::Blocker { id, .. } if title == "Needs you" => Some(Event::Unblocked { blocker: id.clone() }),
                    _ => None,
                };
                let send = |event: Event| {
                    let (key, workspace, idea) = (card.key, card.workspace.to_string(), idea.id.clone());
                    cx.listener(move |home, _, _, cx| {
                        home.nucleus_act(
                            key,
                            &workspace,
                            NucleusAction::IdeaEvent { idea: idea.clone(), event: event.clone() },
                            cx,
                        );
                    })
                };
                let mut row = div()
                    .flex()
                    .gap(px(6.0))
                    .items_start()
                    .child(div().flex_none().text_color(tint).child(glyph))
                    .child(div().flex_1().min_w_0().child(self.idea_content(card, idea, Some(entry), theme, cx)));
                if let Some(event) = action.filter(|_| card.control) {
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("resolve-{}-{}", idea.id, entry.at)))
                            .flex_none()
                            .text_color(theme.faint)
                            .active(|style| style.text_color(theme.accent))
                            .child(icons::CHECK)
                            .on_click(send(event)),
                    );
                }
                rows.push(row.into_any_element());
                if card.control
                    && title == "Needs you"
                    && let Event::Question { id, options, .. } = &entry.event
                {
                    for (at, option) in options.iter().enumerate() {
                        rows.push(
                            ui::row(SharedString::from(format!("idea-answer-{}-{}-{at}", idea.id, entry.at)), theme)
                                .pl(px(24.0))
                                .child(option.clone())
                                .on_click(send(Event::Answer { question: id.clone(), text: option.clone() }))
                                .into_any_element(),
                        );
                    }
                    let (key, workspace, idea, question) =
                        (card.key, card.workspace.to_string(), idea.id.clone(), id.clone());
                    let label = entry.event.summary();
                    rows.push(
                        ui::row(SharedString::from(format!("idea-other-{idea}-{question}")), theme)
                            .pl(px(24.0))
                            .child(icons::EDIT)
                            .child("Other…")
                            .on_click(cx.listener(move |home, _, window, cx| {
                                let (workspace, idea, question) = (workspace.clone(), idea.clone(), question.clone());
                                home.ask(
                                    label.clone(),
                                    String::new(),
                                    Rc::new(move |text, home, _, cx| {
                                        home.nucleus_act(
                                            key,
                                            &workspace,
                                            NucleusAction::IdeaEvent {
                                                idea: idea.clone(),
                                                event: Event::Answer { question: question.clone(), text },
                                            },
                                            cx,
                                        );
                                    }),
                                    window,
                                    cx,
                                );
                            }))
                            .into_any_element(),
                    );
                }
            }
        }
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn idea_child(
        &self,
        card: &Card,
        note: &RemoteNote,
        ideas: &[RemoteIdea],
        idea: &RemoteIdea,
        depth: usize,
        index: &mut usize,
        rows: &mut Vec<AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) {
        *index += 1;
        let title = if idea.title.is_empty() { &idea.id } else { &idea.title };
        let title = if idea.status == Status::Dropped { format!("~~{title}~~") } else { title.clone() };
        let item = match (&idea.note, &idea.tab) {
            (Some(note), _) => format!("{title} @{note}"),
            (_, Some(tab)) => format!("{title} @{}", short(tab)),
            _ => title,
        };
        rows.extend(self.item_rows(
            card,
            note,
            (depth, if idea.status.open() { "○" } else { "✓" }, &item),
            nucli_core::notes::status(idea.status.group().title(), theme),
            *index,
            theme,
            cx,
        ));
        if !idea.text.is_empty() || !idea.summary.is_empty() {
            rows.push(
                div()
                    .pl(px(depth as f32 * 12.0 + 32.0))
                    .child(self.idea_content(card, idea, None, theme, cx))
                    .into_any_element(),
            );
        }
        if idea.note.is_none() || idea.hidden {
            for child in ideas.iter().filter(|child| child.parent.as_ref() == Some(&idea.id)) {
                self.idea_child(card, note, ideas, child, depth + 1, index, rows, theme, cx);
            }
        }
    }

    fn idea_content(
        &self,
        card: &Card,
        idea: &RemoteIdea,
        entry: Option<&nucli_core::ideas::Entry>,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (text, summary) = entry.and_then(|entry| entry.event.content()).unwrap_or((&idea.text, &idea.summary));
        let summary = preview(text, summary);
        let id = format!("{:?}-{}-{}-{}", card.key, card.workspace, idea.id, entry.map_or(0, |entry| entry.at));
        let open = self.idea_details.contains(&id);
        let tab = entry
            .and_then(|entry| match &entry.by {
                Actor::Tab(tab) => Some(tab.as_str()),
                _ => None,
            })
            .or(idea.tab.as_deref())
            .and_then(|tab| card.catalog.tab(tab));
        let project = tab.map(|tab| tab.cwd.as_deref().unwrap_or(&tab.project)).or_else(|| {
            let mut projects = card.catalog.projects.iter().filter(|project| project.workspace == card.workspace);
            let first = projects.next()?;
            projects.next().is_none().then_some(first.path.as_str())
        });
        let render = |line: &str, key: String| {
            let mut links = HashMap::new();
            let (plain, _, _) = nucli_core::markdown::marked(line);
            for word in plain.split_whitespace() {
                let token = bubbles::link_word(word);
                let target = if token.starts_with("https://") || token.starts_with("http://") {
                    ChatLink { token: token.to_string(), url: Some(token.to_string()), ..Default::default() }
                } else {
                    let file = nucli_core::markdown::file_link(token).or_else(|| {
                        let root = project?;
                        if !token.contains('/')
                            && !token.contains('\\')
                            && !token.rsplit_once('.').is_some_and(|(stem, ext)| {
                                !stem.is_empty() && ext.chars().any(|ch| ch.is_ascii_alphabetic()) && ext.len() <= 10
                            })
                        {
                            return None;
                        }
                        nucli_core::markdown::file_link(&format!("{root}/{token}"))
                    });
                    let Some((path, line)) = file else {
                        continue;
                    };
                    ChatLink { token: token.to_string(), path: Some(path), line, ..Default::default() }
                };
                links.insert(token.to_string(), target);
            }
            bubbles::inline(key.into(), line, &links, theme, &card.open)
        };
        let expandable = summary != text || summary.chars().count() > 60;
        let key = id.clone();
        let head = div()
            .flex()
            .gap(px(4.0))
            .items_start()
            .child(div().flex_1().min_w_0().line_clamp(3).child(render(&summary, format!("{id}-summary"))))
            .when(expandable, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("details-{id}")))
                        .flex_none()
                        .text_color(theme.faint)
                        .active(|style| style.text_color(theme.accent))
                        .child(if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT })
                        .on_click(cx.listener(move |home, _, _, cx| {
                            if !home.idea_details.remove(&key) {
                                home.idea_details.insert(key.clone());
                            }
                            cx.notify();
                        })),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(head)
            .when(expandable && open, |row| {
                row.children(text.lines().enumerate().map(|(index, line)| {
                    let id = format!("{id}-{index}");
                    match block(line) {
                        Block::Heading(line) => div().font_weight(FontWeight::BOLD).child(render(line, id)),
                        Block::Item(_, mark, line) => div()
                            .flex()
                            .gap(px(4.0))
                            .child(mark.to_owned())
                            .child(div().flex_1().min_w_0().child(render(line, id))),
                        Block::Quote(line) | Block::Text(line) => div().child(render(line, id)),
                        Block::Rule => div().h(px(1.0)).bg(theme.border),
                    }
                }))
            })
            .into_any_element()
    }

    fn note_rows(&self, card: &Card, note: &RemoteNote, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let mut index = 0;
        for group in outline(&note.text) {
            let shut = group.title.is_some_and(|title| folded(note, title));
            let color = group.title.and_then(|title| status(title, theme));
            if let Some(title) = group.title {
                rows.push(self.group_heading(card, note, title, count(&group.lines), shut, color, theme, cx));
            }
            if shut {
                index += group.lines.len();
                continue;
            }
            let mut code = false;
            for line in &group.lines {
                index += 1;
                if line.trim_start().starts_with("```") {
                    code = !code;
                    continue;
                }
                if code {
                    rows.push(small_line(line, theme.muted));
                    continue;
                }
                if line.trim().is_empty() {
                    rows.push(div().h(px(4.0)).into_any_element());
                    continue;
                }
                let id = SharedString::from(format!("note-{}-{index}", note.name));
                let row = match block(line) {
                    Block::Item(depth, marker, item) => {
                        rows.extend(self.item_rows(card, note, (depth, marker, item), color, index, theme, cx));
                        continue;
                    }
                    Block::Heading(text) => div().font_weight(FontWeight::BOLD).child(bubbles::inline(
                        id,
                        text,
                        &HashMap::new(),
                        theme,
                        &card.open,
                    )),
                    Block::Quote(text) => div()
                        .pl(px(8.0))
                        .border_l_2()
                        .border_color(theme.accent.opacity(0.5))
                        .text_color(theme.muted)
                        .child(bubbles::inline(id, text, &HashMap::new(), theme, &card.open)),
                    Block::Rule => div().py(px(4.0)).child(div().h(px(1.0)).bg(theme.border)),
                    Block::Text(text) => div().child(bubbles::inline(id, text, &HashMap::new(), theme, &card.open)),
                };
                rows.push(row.into_any_element());
            }
        }
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn group_heading(
        &self,
        card: &Card,
        note: &RemoteNote,
        title: &str,
        count: usize,
        shut: bool,
        color: Option<Hsla>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, workspace, name, group) =
            (card.key, card.workspace.to_string(), note.name.clone(), title.to_string());
        div()
            .id(SharedString::from(format!("note-group-{}-{title}", note.name)))
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(32.0))
            .text_color(color.unwrap_or(theme.muted))
            .active(|style| style.bg(theme.hover))
            .child(div().flex_none().w(px(14.0)).text_color(theme.faint).child(if shut {
                icons::CHEVRON_RIGHT
            } else {
                icons::CHEVRON_DOWN
            }))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(title.to_string()))
            .when(count > 0, |this| this.child(div().flex_none().text_color(theme.faint).child(count.to_string())))
            .when(card.control, |this| {
                this.on_click(cx.listener(move |home, _, _, cx| {
                    let action = NucleusAction::Group { note: name.clone(), group: group.clone(), folded: !shut };
                    home.nucleus_act(key, &workspace, action, cx)
                }))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn item_rows(
        &self,
        card: &Card,
        note: &RemoteNote,
        (depth, marker, item): (usize, &str, &str),
        color: Option<Hsla>,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let item_key = item.trim_end().to_string();
        let (text, link) = linked(item);
        let found = link.and_then(|link| target(&card.nucleus.notes, link));
        let shown = if found.is_some() { text } else { item };
        let checked = check(note, &item_key).filter(|_| marker == "○");
        let pending = checked.as_ref().is_some_and(Option::is_none);
        let reason = checked.flatten();
        let (glyph, tint) = match marker {
            "○" if pending => (icons::CLOCK, theme.accent),
            "✓" if closed(&item_key) => ("×", theme.faint),
            "✓" => (marker, theme.green),
            "○" => (marker, color.unwrap_or(theme.muted)),
            _ => (marker, theme.faint),
        };
        let pick = match marker {
            "○" if pending => Some(NotePick::Withdraw),
            "○" => Some(NotePick::Check),
            "✓" => Some(NotePick::Reopen),
            _ => None,
        };
        let picker = |pick: NotePick, item: String| {
            let (key, workspace, note) = (card.key, card.workspace.to_string(), note.name.clone());
            cx.listener(move |home: &mut Home, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Home>| {
                let action = NucleusAction::Pick { note: note.clone(), item: item.clone(), pick };
                home.nucleus_act(key, &workspace, action, cx)
            })
        };
        let mark = div()
            .id(SharedString::from(format!("note-mark-{}-{index}", note.name)))
            .flex_none()
            .w(px(28.0))
            .min_h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .text_color(tint)
            .active(|style| style.bg(theme.hover))
            .child(glyph.to_string())
            .when_some(pick.filter(|_| card.control), |this, pick| this.on_click(picker(pick, item_key.clone())));
        let badge = found.map(|found| {
            let tab = found.tab.as_ref().and_then(|id| card.catalog.tab(id));
            let (text, color) = match tab {
                Some(tab) => board::status(tab, self.shown.elapsed().as_millis(), theme),
                None => match progress(&found.text) {
                    (_, 0) => (icons::LINK.into(), theme.faint),
                    (done, total) => {
                        (format!("{done}/{total}").into(), if done == total { theme.green } else { theme.faint })
                    }
                },
            };
            div().flex_none().text_size(px(ui::SMALL)).text_color(color).child(text)
        });
        let row = div()
            .flex()
            .items_start()
            .gap(px(4.0))
            .pl(px(depth as f32 * 12.0))
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(4.0))
                    .when(marker == "✓", |this| this.text_color(theme.faint))
                    .when(pending, |this| this.text_color(theme.muted))
                    .child(bubbles::inline(
                        SharedString::from(format!("note-item-{}-{index}", note.name)),
                        shown,
                        &HashMap::new(),
                        theme,
                        &card.open,
                    )),
            )
            .when(pending, |this| {
                this.child(
                    div().flex_none().py(px(4.0)).text_size(px(ui::SMALL)).text_color(theme.faint).child("checking"),
                )
            })
            .children(badge.map(|badge| badge.py(px(4.0))))
            .when(marker == "○" && card.control, |this| {
                this.child(
                    div()
                        .id(SharedString::from(format!("note-close-{}-{index}", note.name)))
                        .flex_none()
                        .w(px(28.0))
                        .min_h(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme.faint)
                        .active(|style| style.bg(theme.hover))
                        .child(icons::CLOSE)
                        .on_click(picker(NotePick::Close, item_key.clone())),
                )
            });
        let reason = reason.map(|reason| {
            div()
                .pl(px(depth as f32 * 12.0 + 32.0))
                .text_size(px(ui::SMALL))
                .text_color(theme.orange)
                .child(reason)
                .into_any_element()
        });
        std::iter::once(row.into_any_element()).chain(reason).collect()
    }

    fn note_menu(&self, key: Key, workspace: &str, note: &RemoteNote, cx: &Context<Self>) -> Sheet {
        let mut items = Vec::new();
        if let Some(tab) = note
            .tab
            .clone()
            .filter(|id| self.link.read(cx).online.get(&key).is_some_and(|online| online.catalog.tab(id).is_some()))
        {
            items.push(action("open tab", move |home, window, cx| home.open(key, tab.clone(), window, cx)));
        }
        let (workspace, name, folded) = (workspace.to_string(), note.name.clone(), note.folded);
        let act = move |action: NucleusAction| {
            let workspace = workspace.clone();
            move |home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
                home.nucleus_act(key, &workspace, action.clone(), cx)
            }
        };
        items.push(action(
            if folded { "unfold" } else { "fold" },
            act(NucleusAction::Fold { note: name.clone(), folded: !folded }),
        ));
        let paint = {
            let (name, act) = (name.clone(), act.clone());
            Rc::new(move |color: Option<ItemColor>, home: &mut Home, window: &mut Window, cx: &mut Context<Home>| {
                act(NucleusAction::Color { note: name.clone(), color })(home, window, cx)
            })
        };
        items.push(Item::Colors { current: note.color, run: paint });
        items.push(confirm(
            "remove note",
            "Remove this note?",
            "The Nucleus is told, and it may add the note again.",
            "remove",
            act(NucleusAction::Remove { note: name }),
        ));
        let title = if note.title.is_empty() { note.name.clone() } else { note.title.clone() };
        Sheet::Menu { title, items }
    }
}

fn check(note: &RemoteNote, item: &str) -> Option<Option<String>> {
    note.checks.iter().find(|check| check.item == item).map(|check| check.reason.clone())
}

fn small_line(text: &str, color: Hsla) -> AnyElement {
    div().text_size(px(ui::SMALL)).text_color(color).child(text.to_string()).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &str, text: &str) -> RemoteNote {
        RemoteNote { name: name.into(), text: text.into(), ..Default::default() }
    }

    #[test]
    fn reads_notes_like_the_desktop() {
        assert_eq!(progress("- [x] a\n- [ ] b\n- c\n"), (1, 2));
        let plan = RemoteNote { color: Some(ItemColor::Red), ..note("plan", "- [ ] fix it @task-1\n") };
        let task = RemoteNote { tab: Some("abcdef0123".into()), ..note("task-1", "") };
        let notes = [plan, task];
        assert_eq!(target(&notes, "abcdef01").map(|found| found.name.as_str()), Some("task-1"));
        assert_eq!(color(&notes, &notes[1]), Some(ItemColor::Red));
        assert!(folded(&notes[0], DONE) && !folded(&notes[0], "Working"));
        assert_eq!(short("abcdef0123"), "abcdef01");
        assert_eq!(left(75, std::time::Instant::now()), "decides in 1:15");
    }
}
