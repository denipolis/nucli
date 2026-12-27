use gpui::{Context, Div, FontWeight, ParentElement, StatefulInteractiveElement, Styled, div, px};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, RemoteAsk, Request};
use nucli_core::uplink::wire::Key;

use crate::home::Home;
use crate::{haptic, ui};

pub fn asks<'a>(catalog: &'a Catalog, workspace: &str) -> &'a [RemoteAsk] {
    let found = catalog.workspaces.iter().find(|found| catalog.control && found.name == workspace);
    found.map_or(&[], |found| &found.asks)
}

impl Home {
    pub fn connect_card(
        &self,
        key: Key,
        workspace: &str,
        catalog: &Catalog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let ask = asks(catalog, workspace).first()?;
        let id = catalog.workspaces.iter().find(|found| found.name == workspace)?.id.clone();
        let answer = |allow: bool| {
            let (workspace, ask) = (id.clone(), ask.id.clone());
            cx.listener(move |home: &mut Home, _: &gpui::ClickEvent, _, cx| {
                haptic::success();
                let request = Request::Connect { workspace: workspace.clone(), ask: ask.clone(), allow };
                home.send_then(key, request, |_, _| {}, cx);
            })
        };
        let title = format!("{} on {} wants to connect with {workspace}", ask.workspace, ask.device);
        let detail = "The Nucleus of each workspace can then read what goes on in the other one and work there.";
        let card = div()
            .border_1()
            .border_color(theme.orange)
            .bg(theme.surface)
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(div().flex_none().text_color(theme.orange).child(icons::NUCLEUS))
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::BOLD).child(title)),
            )
            .child(div().text_size(ui::small()).text_color(theme.muted).child(detail))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        ui::secondary("connect-deny", icons::CROSS, "Deny", theme)
                            .flex_1()
                            .text_color(theme.red)
                            .on_click(answer(false)),
                    )
                    .child(ui::primary("connect-allow", icons::CHECK, "Allow", theme).flex_1().on_click(answer(true))),
            );
        Some(div().flex_none().p(px(12.0)).child(card))
    }
}

#[cfg(test)]
mod tests {
    use nucli_core::uplink::protocol::RemoteWorkspace;

    use super::*;

    #[test]
    fn asks_only_where_the_phone_may_answer() {
        let ask = RemoteAsk { id: "1".into(), workspace: "Shed".into(), device: "cellar".into() };
        let harbor = RemoteWorkspace { name: "Harbor".into(), asks: vec![ask], ..Default::default() };
        let mut catalog = Catalog { control: true, workspaces: vec![harbor], ..Default::default() };
        assert_eq!(asks(&catalog, "Harbor").len(), 1);
        assert!(asks(&catalog, "Garden").is_empty());
        catalog.control = false;
        assert!(asks(&catalog, "Harbor").is_empty());
    }
}
