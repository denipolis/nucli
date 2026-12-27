use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};

use super::{pairing, uplink};
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub fn strip(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let link = uplink(cx)?;
    let text = link.read(cx).roster.lost.as_ref()?.text.clone();
    let theme = ui::theme_of(Some(&view.workspace), cx);
    let again =
        pairing::primary("uplink-add-again", "Add again", &theme).on_click(cx.listener(|view, _, window, cx| {
            pairing::show(view, window, cx);
            let Some(uplink) = uplink(cx) else { return };
            uplink.update(cx, |uplink, cx| {
                if let [(key, _)] = uplink.lost_computers()[..] {
                    uplink.add_again(key, cx);
                }
            });
        }));
    let close = div()
        .id("uplink-lost-close")
        .px(px(6.0))
        .text_color(theme.muted)
        .hover(|style| style.text_color(theme.text))
        .tooltip(ui::tooltip("Dismiss"))
        .child(icons::CLOSE)
        .on_click(move |_, _, cx| link.update(cx, |uplink, cx| uplink.dismiss_lost(cx)));
    Some(
        div()
            .id("uplink-lost")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(div().flex_none().text_color(theme.orange).child(icons::WARNING))
            .child(div().flex_1().min_w_0().child(text))
            .child(again)
            .child(close)
            .into_any_element(),
    )
}
