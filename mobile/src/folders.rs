use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::place;
use nucli_core::uplink::protocol::{NETWORK_PROTOCOL, Response};
use nucli_core::uplink::wire::Key;

use crate::home::Home;
use crate::ui;

fn parent(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let (parent, _) = trimmed.rsplit_once(['/', '\\'])?;
    Some(match parent {
        "" => "/".to_string(),
        drive if drive.ends_with(':') => format!("{drive}\\"),
        parent => parent.to_string(),
    })
}

fn join(path: &str, name: &str) -> String {
    let separator = if path.contains('\\') && !path.contains('/') { '\\' } else { '/' };
    format!("{}{separator}{name}", path.trim_end_matches(['/', '\\']))
}

impl Home {
    fn projects_elsewhere(&self, key: Key, workspace: &str, cx: &Context<Self>) -> Vec<(String, String, String)> {
        let link = self.link.read(cx);
        let Some(host) = link.online.get(&key).filter(|online| online.hello.protocol >= NETWORK_PROTOCOL) else {
            return Vec::new();
        };
        let held = |path: &String| {
            host.catalog.projects.iter().any(|project| project.workspace == workspace && project.path == *path)
        };
        let mut found = Vec::new();
        for device in link.computers().filter(|device| device.public() != Some(key)) {
            let Some((owner, online)) = device.public().and_then(|owner| Some((owner, link.online.get(&owner)?)))
            else {
                continue;
            };
            let own = online.catalog.projects.iter().filter(|item| !item.name.is_empty() && item.computer.is_none());
            for project in own {
                let path = place::path(&owner, &project.path).to_string_lossy().into_owned();
                if !held(&path) {
                    found.push((project.name.clone(), device.name.clone(), path));
                }
            }
        }
        found
    }

    pub fn folders_screen(&mut self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = self.back_bar("Add a project", theme, cx);
        let (path, folders) = match &self.folders {
            Some(Response::Folders { path, folders }) => (Some(path.clone()), folders.clone()),
            _ => (None, Vec::new()),
        };
        let mut list = div().flex().flex_col();
        let elsewhere = if self.first_folder { self.projects_elsewhere(key, workspace, cx) } else { Vec::new() };
        if !elsewhere.is_empty() {
            list = list.child(ui::section("Projects of other computers", theme));
            for (name, computer, path) in elsewhere {
                let workspace = workspace.to_string();
                list = list.child(
                    ui::row(SharedString::from(format!("elsewhere:{path}")), theme)
                        .min_h(px(58.0))
                        .child(ui::mark(icons::FOLDER, theme.accent))
                        .child(ui::lines(name, computer, theme))
                        .child(div().flex_none().text_color(theme.accent).child(icons::ADD))
                        .on_click(cx.listener(move |home, _, window, cx| {
                            home.add_project(key, &workspace, path.clone(), window, cx)
                        })),
                );
            }
            let host = self.link.read(cx).device(&key).map(|device| device.name.clone()).unwrap_or_default();
            list = list.child(ui::section(format!("Folders of {host}"), theme));
        }
        match &self.folders {
            None => list = list.child(self.loading(theme)),
            Some(Response::Failed { reason }) => list = list.child(ui::hint(reason.clone(), theme).py(px(24.0))),
            _ => {}
        }
        if let Some(path) = path.clone() {
            list = list.child(ui::hint(path.clone(), theme).text_color(theme.faint));
            if let Some(up) = parent(&path) {
                list = list.child(
                    ui::row("folder-up", theme)
                        .child(ui::mark(icons::CHEVRON_UP, theme.muted))
                        .child(div().text_color(theme.muted).child(".."))
                        .on_click(cx.listener(move |home, _, _, cx| home.browse(key, up.clone(), cx))),
                );
            }
            if folders.is_empty() {
                list = list.child(ui::hint("No folders here.", theme));
            }
            for name in folders {
                let target = join(&path, &name);
                list = list.child(
                    ui::row(SharedString::from(format!("folder:{name}")), theme)
                        .child(ui::mark(icons::FOLDER, theme.accent))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
                        .on_click(cx.listener(move |home, _, _, cx| home.browse(key, target.clone(), cx))),
                );
            }
        }
        let mut footer = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.border);
        if let Some(notice) = &self.notice {
            footer = footer.child(div().text_size(ui::small()).text_color(theme.yellow).child(notice.clone()));
        }
        if let Some(path) = path {
            let name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
            let workspace = workspace.to_string();
            footer = footer.child(ui::primary("add-folder", icons::ADD, format!("Add {name}"), theme).on_click(
                cx.listener(move |home, _, window, cx| home.add_project(key, &workspace, path.clone(), window, cx)),
            ));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(ui::scroll("folders", &self.scroll).child(list))
            .child(footer)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_folders_up_and_down() {
        assert_eq!(parent("/Users/me/code").as_deref(), Some("/Users/me"));
        assert_eq!(parent("/Users").as_deref(), Some("/"));
        assert_eq!(parent("/"), None);
        assert_eq!(parent("C:\\Users\\me").as_deref(), Some("C:\\Users"));
        assert_eq!(parent("C:\\Users").as_deref(), Some("C:\\"));
        assert_eq!(parent("C:\\"), None);
        assert_eq!(join("/Users/me", "code"), "/Users/me/code");
        assert_eq!(join("/", "Users"), "/Users");
        assert_eq!(join("C:\\Users", "me"), "C:\\Users\\me");
    }
}
