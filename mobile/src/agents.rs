use std::time::{Duration, SystemTime};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::chips::duration;
use nucli_core::icons;
use nucli_core::session::{Activity, Kind};
use nucli_core::spinner;
use nucli_core::theme::{ItemColor, Theme};
use nucli_core::uplink::protocol::{Catalog, RemoteTab};
use nucli_core::uplink::wire::{self, Key};

use crate::home::{Home, Screen};
use crate::menus::close_tab;
use crate::projects::in_workspace;
use crate::question::{self, Question};
use crate::{haptic, ui};

const ANSWERED: Duration = Duration::from_secs(6);
const CONTEXT: usize = 5;
const WATCHED: usize = 12;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Group {
    Failed,
    Waiting,
    Done,
    Working,
    Idle,
}

pub const GROUPS: [(Group, &str); 5] = [
    (Group::Waiting, "Needs you"),
    (Group::Failed, "Failed"),
    (Group::Done, "Done"),
    (Group::Working, "Working"),
    (Group::Idle, "Idle"),
];

pub fn group(tab: &RemoteTab) -> Group {
    if tab.stopped().is_some() {
        Group::Failed
    } else if tab.running && tab.activity == Activity::Waiting {
        Group::Waiting
    } else if tab.running && tab.activity == Activity::Working {
        Group::Working
    } else if tab.attention {
        Group::Done
    } else {
        Group::Idle
    }
}

pub fn glyph(tab: &RemoteTab) -> (&'static str, Option<ItemColor>) {
    match (tab.kind, &tab.agent) {
        (Kind::Agent, Some(agent)) => {
            let (glyph, color) = icons::agent(agent);
            (glyph, Some(color))
        }
        (Kind::Agent, None) => (icons::AGENT, tab.color),
        _ => (icons::TERMINAL, tab.color),
    }
}

pub fn status(tab: &RemoteTab, theme: &Theme) -> (SharedString, Hsla) {
    if !tab.running {
        (if tab.failed { "failed" } else { "exited" }.into(), if tab.failed { theme.red } else { theme.faint })
    } else {
        match group(tab) {
            Group::Failed => ("failed".into(), theme.red),
            Group::Waiting | Group::Working | Group::Idle if tab.offline => ("offline".into(), theme.faint),
            Group::Waiting => ("asks you".into(), theme.orange),
            Group::Working if tab.retry().is_some() => (spinner::MARK.into(), theme.red),
            Group::Working => (spinner::MARK.into(), theme.accent),
            _ if tab.limited_until().is_some() => ("limited".into(), theme.orange),
            Group::Done => ("done".into(), theme.green),
            Group::Idle => ("".into(), theme.faint),
        }
    }
}

pub fn project_name(catalog: &Catalog, path: &str) -> String {
    catalog
        .projects
        .iter()
        .find(|project| project.path == path)
        .filter(|project| !project.name.is_empty())
        .map(|project| match &project.computer {
            Some(computer) => format!("{} · {}", project.name, icons::on(computer, project.offline)),
            None => project.name.clone(),
        })
        .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string())
}

pub fn place_name(catalog: &Catalog, tab: &RemoteTab) -> String {
    match (project_name(catalog, &tab.project), &tab.computer) {
        (name, Some(computer)) if name.is_empty() => icons::on(computer, tab.offline),
        (name, _) => name,
    }
}

pub fn agents_in<'a>(catalog: &'a Catalog, workspace: &'a str) -> impl Iterator<Item = &'a RemoteTab> {
    catalog.tabs.iter().filter(move |tab| tab.kind == Kind::Agent && in_workspace(catalog, tab, workspace))
}

pub fn asking(catalog: &Catalog) -> impl Iterator<Item = &RemoteTab> {
    let nuclei = catalog.workspaces.iter().filter_map(|workspace| workspace.nucleus.as_ref()?.tab.as_ref());
    let agents = catalog.tabs.iter().filter(|tab| tab.kind == Kind::Agent).chain(nuclei);
    agents.filter(|tab| catalog.control && group(tab) == Group::Waiting).take(WATCHED)
}

fn ago(since: SystemTime) -> Option<String> {
    let seconds = since.elapsed().ok()?.as_secs();
    let known = since > SystemTime::UNIX_EPOCH;
    (known && seconds >= 60).then(|| duration(seconds))
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

impl Home {
    pub fn tab_row(
        &self,
        key: Key,
        tab: &RemoteTab,
        detail: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, color) = glyph(tab);
        let (state, state_color) = status(tab, theme);
        let detail = [tab.retry().unwrap_or_default(), detail.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let tab_id = tab.id.clone();
        let link = self.link.read(cx);
        let control = link.control(&key);
        let scratch = link.catalog(&key).is_some_and(|catalog| {
            catalog.projects.iter().any(|project| project.path == tab.project && project.name.is_empty())
        });
        let held = tab.clone();
        let idle = tab.idle.filter(|_| group(tab) == Group::Idle && !tab.offline).and_then(ago);
        let id = SharedString::from(format!("tab:{}:{}", wire::encode_key(&key), tab.id));
        let row = ui::row(id.clone(), theme)
            .min_h(px(58.0))
            .child(ui::mark(glyph, color.map_or(theme.muted, |color| color.color(theme.dark))))
            .child(ui::lines(tab.title.clone(), detail, theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_end()
                    .text_size(ui::small())
                    .child(match idle {
                        Some(idle) => div().text_color(theme.faint).child(idle),
                        None => div().text_color(state_color).child(spinner::text(state)),
                    })
                    .children(
                        tab.changes
                            .filter(|stat| stat.added + stat.removed > 0)
                            .map(|stat| ui::diff(stat.added, stat.removed, theme)),
                    ),
            )
            .on_click(cx.listener(move |home, _, window, cx| home.open(key, tab_id.clone(), window, cx)))
            .when(control, |this| {
                this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                    let sheet = home.tab_menu(key, &held, scratch);
                    home.show(sheet, cx)
                })))
            });
        if control {
            self.swipeable(id, row, "Close", close_tab(key, tab), theme, cx).into_any_element()
        } else {
            row.into_any_element()
        }
    }

    pub fn agents_section(
        &self,
        key: Key,
        workspace: &str,
        catalog: &Catalog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut tabs: Vec<&RemoteTab> = agents_in(catalog, workspace).collect();
        tabs.sort_by_cached_key(|tab| (project_name(catalog, &tab.project), tab.title.clone()));
        let mut list = div().flex().flex_col().pb(px(24.0)).children(self.notice_row(theme));
        if tabs.is_empty() {
            list = list.child(ui::empty(icons::AGENT, "No agents yet", "Start one with the plus on top.", theme));
        }
        for (current, title) in GROUPS {
            let rows: Vec<&RemoteTab> = tabs.iter().copied().filter(|tab| group(tab) == current).collect();
            if rows.is_empty() {
                continue;
            }
            list = list.child(group_heading(current, title, rows.len(), theme));
            for tab in rows {
                list = list.child(self.agent_row(key, catalog, tab, theme, cx));
            }
        }
        let elsewhere: Vec<(Key, String, RemoteTab)> = {
            let link = self.link.read(cx);
            link.online
                .iter()
                .flat_map(|(other, online)| {
                    let here = *other == key;
                    let waits = |tab: &&RemoteTab| matches!(group(tab), Group::Waiting | Group::Failed);
                    let tabs = online.catalog.tabs.iter().filter(|tab| tab.kind == Kind::Agent).filter(waits);
                    tabs.filter(move |tab| !(here && in_workspace(&online.catalog, tab, workspace)))
                        .map(|tab| (*other, workspace_of(&online.catalog, tab), tab.clone()))
                })
                .collect()
        };
        if !elsewhere.is_empty() {
            list =
                list.child(ui::group(icons::WINDOW, "In other workspaces", Some(elsewhere.len()), theme.orange, theme));
            for (other, place, tab) in &elsewhere {
                list = list.child(self.tab_row(*other, tab, place.clone(), theme, cx));
            }
        }
        let name = workspace.to_string();
        list = list.child(
            ui::row("earlier", theme)
                .mt(px(18.0))
                .border_t_1()
                .child(ui::mark(icons::HISTORY, theme.muted))
                .child(div().flex_1().child("Earlier conversations"))
                .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
                .on_click(cx.listener(move |home, _, window, cx| {
                    home.go(Screen::History { key, workspace: name.clone() }, window, cx)
                })),
        );
        ui::scroll("agents", &self.scroll).child(list).into_any_element()
    }

    pub fn agent_row(
        &self,
        key: Key,
        catalog: &Catalog,
        tab: &RemoteTab,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project = place_name(catalog, tab);
        if group(tab) == Group::Waiting
            && let Some(card) = self.waiting_card(key, tab, &project, theme, cx)
        {
            return card;
        }
        let notice =
            tab.stopped().map(str::to_string).or_else(|| tab.notice.clone().filter(|_| group(tab) != Group::Working));
        let notice = notice.unwrap_or_default();
        let detail = if notice.is_empty() { project } else { format!("{project} · {notice}") };
        self.tab_row(key, tab, detail, theme, cx)
    }

    fn waiting_card(
        &self,
        key: Key,
        tab: &RemoteTab,
        project: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mirror = self.mirrors.get(&(key, tab.id.clone()))?;
        let question = question::read(&mirror.read(cx).screen())?;
        let (glyph, color) = glyph(tab);
        let id = tab.id.clone();
        let sent = self.answering(key, &tab.id);
        let head = div()
            .id(SharedString::from(format!("asks:{}", tab.id)))
            .flex()
            .gap(px(12.0))
            .px(px(12.0))
            .pt(px(11.0))
            .pb(px(8.0))
            .active(|style| style.bg(theme.hover))
            .child(ui::mark(glyph, color.map_or(theme.muted, |color| color.color(theme.dark))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::BOLD).child(tab.title.clone()))
                    .child(div().truncate().text_size(ui::small()).text_color(theme.muted).child(project.to_string())),
            )
            .child(div().flex_none().text_color(theme.faint).child(match sent {
                true => spinner::spinner().into_any_element(),
                false => icons::CHEVRON_RIGHT.into_any_element(),
            }))
            .on_click(cx.listener(move |home, _, window, cx| home.open(key, id.clone(), window, cx)));
        Some(
            div()
                .mx(px(12.0))
                .mt(px(10.0))
                .border_1()
                .border_color(theme.orange)
                .bg(theme.surface)
                .child(head)
                .child(self.question_view(key, &tab.id, &question, Some(CONTEXT), theme, cx))
                .into_any_element(),
        )
    }

    pub fn answering(&self, key: Key, tab: &str) -> bool {
        self.answered.get(&(key, tab.to_string())).is_some_and(|at| at.elapsed() < ANSWERED)
    }

    pub fn question_view(
        &self,
        key: Key,
        tab: &str,
        question: &Question,
        limit: Option<usize>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let sent = self.answering(key, tab);
        let context: Vec<&String> = question.context.iter().filter(|line| !line.trim().is_empty()).collect();
        let hidden = limit.map_or(0, |limit| context.len().saturating_sub(limit));
        let indent = context.iter().filter_map(|line| line.find(|c: char| !c.is_whitespace())).min().unwrap_or(0);
        let lines = context[hidden..].iter().map(|line| {
            let text = line.get(indent..).unwrap_or(line).to_string();
            let color = match text.trim_start().chars().next() {
                Some('+') => theme.green,
                Some('-') => theme.red,
                _ => theme.muted,
            };
            div().text_color(color).child(text)
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(12.0))
            .pb(px(11.0))
            .when(!context.is_empty(), |this| {
                this.child(div().flex().flex_col().text_size(ui::small()).children(lines))
            })
            .child(div().child(question.text.clone()));
        let control = self.link.read(cx).control(&key);
        let mut view = div().flex().flex_col().child(body);
        if !control {
            return view;
        }
        let answer = |index: usize, cx: &mut Context<Self>| {
            Self::answer_tap(key, tab.to_string(), index, question.choices[index].label.clone(), cx)
        };
        if question.permission() {
            let last = question.choices.len() - 1;
            let button = |index: usize, glyph: &'static str, label: &'static str| {
                div()
                    .id(SharedString::from(format!("answer:{tab}:{index}")))
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(9.0))
                    .h(px(48.0))
                    .active(|style| style.bg(theme.hover))
                    .when(!glyph.is_empty(), |this| this.child(glyph))
                    .child(label)
            };
            let mut row =
                div().flex().border_t_1().border_color(theme.border).when(sent, |this| this.opacity(0.4)).child(
                    button(last, icons::CROSS, "Deny")
                        .text_color(theme.red)
                        .border_r_1()
                        .border_color(theme.border)
                        .on_click(answer(last, cx)),
                );
            if last == 2 {
                row = row.child(button(1, "", "Always").on_click(answer(1, cx)));
            }
            let allow = button(0, icons::CHECK, "Allow")
                .bg(theme.accent)
                .text_color(theme.on_accent)
                .active(|style| style.bg(theme.text))
                .on_click(answer(0, cx));
            return view.child(row.child(allow));
        }
        for (index, choice) in question.choices.iter().enumerate() {
            let on = index == question.current && !sent;
            let quiet = if on { theme.on_accent } else { theme.muted };
            view = view.child(
                div()
                    .id(SharedString::from(format!("answer:{tab}:{index}")))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_h(px(46.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .when(on, |this| this.bg(theme.accent).text_color(theme.on_accent))
                    .when(sent, |this| this.opacity(0.4))
                    .when(!on, |this| this.active(|style| style.bg(theme.hover)))
                    .child(div().flex_none().w(px(16.0)).text_color(quiet).child(match choice.checked {
                        Some(checked) => icons::checkbox(checked).to_string(),
                        None => (index + 1).to_string(),
                    }))
                    .child(
                        div().flex().flex_col().flex_1().min_w_0().child(div().child(choice.label.clone())).when(
                            !choice.detail.is_empty(),
                            |this| {
                                this.child(div().text_size(ui::small()).text_color(quiet).child(choice.detail.clone()))
                            },
                        ),
                    )
                    .on_click(answer(index, cx)),
            );
        }
        view
    }

    fn answer_tap(key: Key, tab: String, index: usize, label: String, cx: &mut Context<Self>) -> Click {
        Box::new(cx.listener(move |home, _, _, cx| {
            home.choose(key, &tab, index, &label, cx);
        }))
    }

    pub fn choose(&mut self, key: Key, tab: &str, index: usize, label: &str, cx: &mut Context<Self>) -> bool {
        let place = (key, tab.to_string());
        let Some(mirror) = self.mirrors.get(&place).cloned() else { return false };
        let bytes = self
            .question_of(key, tab, cx)
            .filter(|(_, question)| question.choices.get(index).is_some_and(|choice| choice.label == label))
            .and_then(|(screen, question)| {
                Some((question.answer(&screen, index)?, question.choices[index].checked.is_none()))
            });
        let Some((bytes, answers)) = bytes else {
            self.say("The question has changed.");
            cx.notify();
            return false;
        };
        haptic::success();
        mirror.update(cx, |mirror, cx| mirror.write(&bytes, cx));
        self.link.read(cx).seen(key, tab);
        if answers {
            self.answered.insert(place, std::time::Instant::now());
        }
        cx.notify();
        true
    }
}

fn workspace_of(catalog: &Catalog, tab: &RemoteTab) -> String {
    let project = catalog.projects.iter().find(|project| project.path == tab.project && !project.name.is_empty());
    project.map_or_else(|| tab.workspace.clone(), |project| project.workspace.clone())
}

fn group_heading(group: Group, title: &'static str, count: usize, theme: &Theme) -> Div {
    let (glyph, color) = match group {
        Group::Waiting => (icons::QUESTION, theme.orange),
        Group::Failed => (icons::CROSS, theme.red),
        Group::Working => (spinner::MARK, theme.accent),
        Group::Done => (icons::CHECK, theme.green),
        Group::Idle => ("", theme.muted),
    };
    ui::group(glyph, title, Some(count), color, theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_agents_by_what_they_need() {
        let tab = |activity, attention, running| RemoteTab { activity, attention, running, ..Default::default() };
        assert_eq!(group(&tab(Activity::Waiting, true, true)), Group::Waiting);
        assert_eq!(group(&tab(Activity::Working, true, true)), Group::Working);
        assert_eq!(group(&tab(Activity::Idle, true, true)), Group::Done);
        assert_eq!(group(&tab(Activity::Waiting, false, false)), Group::Idle);
        assert_eq!(group(&tab(Activity::Idle, false, true)), Group::Idle);
        let failed =
            |activity, running| RemoteTab { error: Some("529 Overloaded".into()), ..tab(activity, true, running) };
        assert_eq!(group(&failed(Activity::Idle, true)), Group::Failed);
        assert_eq!(group(&failed(Activity::Working, true)), Group::Working);
        assert_eq!(group(&failed(Activity::Idle, false)), Group::Done);
        assert_eq!(group(&RemoteTab { failed: true, ..failed(Activity::Idle, false) }), Group::Failed);
    }
}
