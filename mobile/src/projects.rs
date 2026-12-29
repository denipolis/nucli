use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px,
};
use nucli_core::icons;
use nucli_core::session::Kind;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, RemoteProject, RemoteTab, Request, Response};
use nucli_core::uplink::wire::Key;

use crate::agents::{Group, group, project_name};
use crate::device::age;
use crate::home::{Home, Screen};
use crate::menus::close_project;
use crate::ui;

fn scratch(catalog: &Catalog, tab: &RemoteTab) -> bool {
    catalog.projects.iter().any(|project| project.path == tab.project && project.name.is_empty())
}

pub fn in_workspace(catalog: &Catalog, tab: &RemoteTab, name: &str) -> bool {
    tab.workspace == name
        || catalog
            .projects
            .iter()
            .any(|project| project.path == tab.project && project.workspace == name && !project.name.is_empty())
}

impl Home {
    fn summary(&self, tabs: &[&RemoteTab], theme: &Theme) -> (String, Option<Div>) {
        let agents = tabs.iter().filter(|tab| tab.kind == Kind::Agent).count();
        let count = |wanted: Group| tabs.iter().filter(|tab| group(tab) == wanted).count();
        let mut parts = Vec::new();
        if agents > 0 {
            parts.push(ui::count(agents, "agent"));
        }
        if tabs.len() > agents {
            parts.push(ui::count(tabs.len() - agents, "shell"));
        }
        if parts.is_empty() {
            parts.push("nothing running".to_string());
        }
        let state = div().flex_none().text_size(ui::small());
        let (waiting, failed) = (count(Group::Waiting), count(Group::Failed));
        let state = if waiting > 0 {
            Some(state.child(ui::badge(waiting, theme)))
        } else if failed > 0 {
            Some(state.text_color(theme.red).child(format!("{failed} failed")))
        } else if count(Group::Working) > 0 {
            Some(state.child(spinner::spinner()))
        } else {
            None
        };
        (parts.join(" · "), state)
    }

    pub fn open_workspace(&mut self, key: Key, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.visit(key, name.to_string(), window, cx);
        self.busy = Some("Opening");
        self.fetch(
            key,
            Request::OpenWorkspace { workspace: name.to_string() },
            |home, response| {
                home.busy = None;
                home.notice = match response {
                    Response::Failed { reason } => Some(reason),
                    _ => None,
                };
            },
            cx,
        );
    }

    pub fn projects_section(
        &self,
        key: Key,
        name: &str,
        catalog: &Catalog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = div().flex().flex_col().pb(px(24.0)).children(self.notice_row(theme));
        let projects: Vec<&RemoteProject> =
            catalog.projects.iter().filter(|project| project.workspace == name && !project.name.is_empty()).collect();
        if projects.is_empty() {
            list = list.child(ui::empty(icons::FOLDER, "No projects yet", "Add a folder of this computer.", theme));
        }
        for project in projects {
            list = list.child(self.project_row(key, project, catalog, catalog.control, theme, cx));
        }
        if catalog.control {
            let name = name.to_string();
            list = list.child(
                ui::row("add-project", theme)
                    .text_color(theme.accent)
                    .child(ui::mark(icons::ADD, theme.accent))
                    .child("Add a project")
                    .on_click(cx.listener(move |home, _, window, cx| {
                        home.go(Screen::Folders { key, workspace: name.clone() }, window, cx)
                    })),
            );
        }
        let loose: Vec<&RemoteTab> =
            catalog.tabs.iter().filter(|tab| tab.workspace == name && scratch(catalog, tab)).collect();
        if !loose.is_empty() {
            list = list.child(ui::group(icons::HOME, "Without a project", Some(loose.len()), theme.muted, theme));
            for tab in loose {
                list = list.child(self.tab_row(key, tab, tab.notice.clone().unwrap_or_default(), theme, cx));
            }
        }
        ui::scroll("projects", &self.scroll).child(list).into_any_element()
    }

    fn project_row(
        &self,
        key: Key,
        project: &RemoteProject,
        catalog: &Catalog,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs: Vec<&RemoteTab> = catalog.tabs.iter().filter(|tab| tab.project == project.path).collect();
        let (detail, state) = self.summary(&tabs, theme);
        let detail = match (&project.computer, project.offline) {
            (Some(computer), true) => format!("{}, offline", icons::on(computer, true)),
            (Some(computer), _) if project.closed => format!("{}, closed", icons::on(computer, false)),
            (Some(computer), false) => format!("{} · {detail}", icons::on(computer, false)),
            (None, _) => detail.to_string(),
        };
        let (path, held) = (project.path.clone(), project.path.clone());
        let color = project.color.map_or(theme.accent, |color| color.color(theme.dark));
        let id = SharedString::from(format!("project:{}", project.path));
        let row = ui::row(id.clone(), theme)
            .min_h(px(58.0))
            .child(ui::mark(icons::FOLDER, color))
            .child(ui::lines(project.name.clone(), detail, theme))
            .children(state)
            .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
            .on_click(cx.listener(move |home, _, window, cx| {
                home.go(Screen::Project { key, project: path.clone() }, window, cx)
            }))
            .when(control, |this| {
                this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                    let sheet = home.project_menu(key, &held, cx);
                    home.show(sheet, cx)
                })))
            });
        if control {
            let close = close_project(key, project);
            self.swipeable(id, row, if project.computer.is_some() { "Take out" } else { "Close" }, close, theme, cx)
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    pub fn back_bar(&self, title: impl Into<SharedString>, theme: &Theme, cx: &mut Context<Self>) -> Div {
        ui::bar(theme)
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(ui::title(title))
            .children(
                self.busy
                    .map(|word| div().flex_none().px(px(10.0)).text_color(theme.accent).child(spinner::loading(word))),
            )
    }

    pub fn loading(&self, theme: &Theme) -> Div {
        div().px(px(16.0)).py(px(24.0)).text_color(theme.accent).child(spinner::loading("Loading"))
    }

    pub fn conversations_screen(&self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = self.back_bar("Earlier conversations", theme, cx);
        let list = self.history_of(key, workspace, theme, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(ui::scroll("history", &self.scroll).child(list))
            .into_any_element()
    }

    pub fn history_of(&self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let control = self.link.read(cx).control(&key);
        let catalog = self.link.read(cx).catalog(&key).cloned().unwrap_or_default();
        let conversations = match &self.conversations {
            None => return self.loading(theme),
            Some(Response::Failed { reason }) => return div().child(ui::hint(reason.clone(), theme).py(px(24.0))),
            Some(Response::History { conversations }) => conversations
                .iter()
                .filter(|item| {
                    catalog
                        .projects
                        .iter()
                        .any(|project| project.path == item.project && project.workspace == workspace)
                })
                .cloned()
                .collect(),
            Some(_) => Vec::new(),
        };
        let mut list = div().flex().flex_col();
        if conversations.is_empty() {
            return list.child(ui::hint("No conversations in this workspace.", theme).py(px(24.0)));
        }
        if let Some(notice) = &self.notice {
            list = list.child(ui::hint(notice.clone(), theme).text_color(theme.yellow));
        }
        for item in conversations {
            let (glyph, color) = icons::agent(&item.agent);
            let project = project_name(&catalog, &item.project);
            let detail = if item.profile.is_empty() {
                format!("{project} · {}", age(item.modified))
            } else {
                format!("{project} · {} · {}", item.profile, age(item.modified))
            };
            let (id, path) = (item.id.clone(), item.project.clone());
            let held = item.clone();
            list = list.child(
                ui::row(SharedString::from(format!("conversation:{}", item.id)), theme)
                    .child(ui::mark(glyph, color.color(theme.dark)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(if item.title.is_empty() {
                                "Untitled".to_string()
                            } else {
                                item.title.clone()
                            }))
                            .child(div().truncate().text_size(ui::small()).text_color(theme.faint).child(detail)),
                    )
                    .when(control, |this| {
                        this.child(div().flex_none().text_size(ui::small()).text_color(theme.accent).child("Resume"))
                            .on_click(cx.listener(move |home, _, window, cx| {
                                home.resume(key, id.clone(), path.clone(), window, cx)
                            }))
                    })
                    .child(ui::hold(cx.listener(move |home, _, _, cx| {
                        let sheet = home.conversation_menu(key, &held, control);
                        home.show(sheet, cx)
                    }))),
            );
        }
        list
    }
}
