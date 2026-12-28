use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::place;
use nucli_core::uplink::protocol::NETWORK_PROTOCOL;
use nucli_core::uplink::wire::Key;

use crate::home::Home;
use crate::ui;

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
        let mut list = div().flex().flex_col();
        let elsewhere = self.projects_elsewhere(key, workspace, cx);
        if elsewhere.is_empty() {
            list = list.child(
                ui::hint(
                    "No other project is open on your computers. Open it on its computer first, then it shows here.",
                    theme,
                )
                .py(px(24.0)),
            );
        } else {
            list = list.child(ui::section("Open on your other computers", theme));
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
        }
        if let Some(notice) = &self.notice {
            list = list.child(ui::hint(notice.clone(), theme).text_color(theme.yellow));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(ui::scroll("folders", &self.scroll).child(list))
            .into_any_element()
    }
}
