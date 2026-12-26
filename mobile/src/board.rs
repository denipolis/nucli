use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, Hsla, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
    px,
};
use nucli_core::icons;
use nucli_core::session::{Activity, Kind};
use nucli_core::spinner;
use nucli_core::theme::{ItemColor, Theme};
use nucli_core::uplink::protocol::{Catalog, RemoteTab};
use nucli_core::uplink::wire::{self, Key};

use crate::home::Home;
use crate::menus::close_tab;
use crate::ui;
use crate::workspace::in_workspace;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Group {
    Failed,
    Waiting,
    Done,
    Working,
    Idle,
}

pub const GROUPS: [(Group, &str); 5] = [
    (Group::Failed, "failed"),
    (Group::Waiting, "waiting"),
    (Group::Done, "done"),
    (Group::Working, "working"),
    (Group::Idle, "idle"),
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
            Group::Waiting => ("waiting".into(), theme.yellow),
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
        .map(|project| project.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string())
}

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
        let detail = [detail.as_str(), tab.retry().unwrap_or_default()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let detail = detail.join(" · ");
        let tab_id = tab.id.clone();
        let link = self.link.read(cx);
        let control = link.control(&key);
        let scratch = link.online.get(&key).is_some_and(|online| {
            online.catalog.projects.iter().any(|project| project.path == tab.project && project.name.is_empty())
        });
        let held = tab.clone();
        let id = SharedString::from(format!("tab:{}:{}", wire::encode_key(&key), tab.id));
        let row =
            ui::row(id.clone(), theme)
                .child(
                    div()
                        .flex_none()
                        .w(px(18.0))
                        .text_color(color.map_or(theme.muted, |color| color.color(theme.dark)))
                        .child(glyph),
                )
                .child(
                    div().flex().flex_col().flex_1().min_w_0().child(div().truncate().child(tab.title.clone())).when(
                        !detail.is_empty(),
                        |this| {
                            this.child(div().truncate().text_size(px(ui::SMALL)).text_color(theme.faint).child(detail))
                        },
                    ),
                )
                .child(div().flex_none().text_size(px(ui::SMALL)).text_color(state_color).child(spinner::text(state)))
                .on_click(cx.listener(move |home, _, window, cx| home.open(key, tab_id.clone(), window, cx)))
                .when(control, |this| {
                    this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                        let sheet = home.tab_menu(key, &held, scratch);
                        home.show(sheet, cx)
                    })))
                });
        if control {
            self.swipeable(id, row, "close", close_tab(key, tab), theme, cx).into_any_element()
        } else {
            row.into_any_element()
        }
    }

    pub fn agents_of(&self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let link = self.link.read(cx);
        let Some(online) = link.online.get(&key) else {
            return div().child(ui::hint("The computer is offline.", theme).py(px(24.0)));
        };
        let catalog = online.catalog.clone();
        let mut tabs: Vec<RemoteTab> = catalog
            .tabs
            .iter()
            .filter(|tab| tab.kind == Kind::Agent && in_workspace(&catalog, tab, workspace))
            .cloned()
            .collect();
        tabs.sort_by(|a, b| {
            (project_name(&catalog, &a.project), &a.title).cmp(&(project_name(&catalog, &b.project), &b.title))
        });
        let mut list = div().flex().flex_col();
        if tabs.is_empty() {
            return list.child(ui::hint("No agents are running in this workspace.", theme).py(px(24.0)));
        }
        for (current, title) in GROUPS {
            let rows: Vec<&RemoteTab> = tabs.iter().filter(|tab| group(tab) == current).collect();
            if rows.is_empty() {
                continue;
            }
            list = list.child(ui::section(format!("{title} {}", rows.len()), theme));
            for tab in rows {
                list = list.child(self.tab_row(key, tab, project_name(&catalog, &tab.project), theme, cx));
            }
        }
        list
    }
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
