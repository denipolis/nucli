use std::sync::Arc;

use gpui::{
    AnyElement, Context, Focusable, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, RemoteTab};
use nucli_core::uplink::wire::{self, Key};

use crate::agents::project_name;
use crate::home::{Home, Screen};
use crate::shell::workspaces;
use crate::ui;

const SHOWN: usize = 60;

fn found(text: &str, words: &[String]) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|word| text.contains(word.as_str()))
}

fn tabs(catalog: &Catalog) -> impl Iterator<Item = &RemoteTab> {
    catalog.tabs.iter().filter(|tab| !tab.panel)
}

impl Home {
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.update(cx, |field, cx| field.set("", cx));
        self.go(Screen::Find, window, cx);
        ui::type_into(&self.find.focus_handle(cx), window, cx);
    }

    pub fn find_screen(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let words: Vec<String> =
            self.find.read(cx).value().to_lowercase().split_whitespace().map(String::from).collect();
        let link = self.link.read(cx);
        let computers: Vec<(Key, String, Arc<Catalog>)> = link
            .computers()
            .filter_map(|device| {
                let key = device.public()?;
                Some((key, device.name.clone(), link.catalog(&key)?.clone()))
            })
            .collect();
        let several = computers.len() > 1;
        let (mut agents, mut projects, mut places) = (Vec::new(), Vec::new(), Vec::new());
        for (key, name, catalog) in &computers {
            let id = wire::encode_key(key);
            let on = if several { format!(" · {name}") } else { String::new() };
            for tab in tabs(catalog).filter(|tab| tab.computer.is_none()) {
                let project = project_name(catalog, &tab.project);
                if found(&format!("{} {project} {name}", tab.title), &words) {
                    agents.push(self.tab_row(*key, tab, format!("{project}{on}"), theme, cx));
                }
            }
            for project in
                catalog.projects.iter().filter(|project| !project.name.is_empty() && project.computer.is_none())
            {
                if !found(&format!("{} {} {name}", project.name, project.workspace), &words) {
                    continue;
                }
                let color = project.color.map_or(theme.accent, |color| color.color(theme.dark));
                let (key, path) = (*key, project.path.clone());
                projects.push(
                    ui::row(SharedString::from(format!("found:{id}:{path}")), theme)
                        .child(ui::mark(icons::FOLDER, color))
                        .child(ui::lines(project.name.clone(), format!("{}{on}", project.workspace), theme))
                        .on_click(cx.listener(move |home, _, window, cx| {
                            home.go(Screen::Project { key, project: path.clone() }, window, cx)
                        }))
                        .into_any_element(),
                );
            }
            for workspace in workspaces(catalog).into_iter().filter(|workspace| workspace.open) {
                if !found(&format!("{} {name}", workspace.name), &words) {
                    continue;
                }
                let (key, target) = (*key, workspace.name.clone());
                places.push(
                    ui::row(SharedString::from(format!("found:{id}:workspace:{target}")), theme)
                        .child(ui::mark(icons::WINDOW, theme.muted))
                        .child(ui::lines(workspace.name, name.clone(), theme))
                        .on_click(cx.listener(move |home, _, window, cx| home.visit(key, target.clone(), window, cx)))
                        .into_any_element(),
                );
            }
        }
        let mut list = div().flex().flex_col().pb(px(24.0));
        if agents.is_empty() && projects.is_empty() && places.is_empty() {
            list = list.child(ui::empty(icons::SEARCH, "Nothing found", "Try another word.", theme));
        }
        for (title, rows) in [("Tabs", agents), ("Projects", projects), ("Workspaces", places)] {
            if !rows.is_empty() {
                list = list
                    .child(ui::group("", title, Some(rows.len()), theme.muted, theme))
                    .children(rows.into_iter().take(SHOWN));
            }
        }
        let header = ui::bar(theme)
            .h(px(ui::HEADER + 6.0))
            .pr(px(12.0))
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(div().flex_1().min_w_0().child(self.find.clone()));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(ui::scroll("find", &self.scroll).child(list))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_word_in_any_order() {
        let words = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(found("Payment retries ferry-api", &words("ferry pay")));
        assert!(!found("Payment retries ferry-api", &words("ferry map")));
        assert!(found("Anything", &[]));
    }
}
