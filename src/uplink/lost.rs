use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, px,
};

use super::{outside, pairing, uplink};
use crate::settings_view::button as settings_button;
use crate::theme::Theme;
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub(super) fn line(
    id: String,
    text: String,
    buttons: Vec<AnyElement>,
    close: Stateful<Div>,
    theme: &Theme,
) -> AnyElement {
    let close = close
        .px(px(6.0))
        .text_color(theme.muted)
        .hover(|style| style.text_color(theme.text))
        .tooltip(ui::tooltip("Dismiss"))
        .child(icons::CLOSE);
    div()
        .id(SharedString::from(id))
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
        .children(buttons)
        .child(close)
        .into_any_element()
}

pub fn strips(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let Some(link) = uplink(cx) else { return Vec::new() };
    let theme = ui::theme_of(Some(&view.workspace), cx);
    let news = link.read(cx).news.clone();
    let own = news.into_iter().enumerate().filter(|(_, (workspace, ..))| *workspace == view.workspace);
    let own = own.map(|(index, (_, text, path))| {
        let (link, told) = (link.clone(), text.clone());
        let unsaved = path.map(|path| crate::file_view::unsaved_in(view, &path, cx)).unwrap_or_default();
        let text = match unsaved.is_empty() {
            true => text,
            false => format!("{text} Open it again to save {}, before Nucli quits.", unsaved.join(", ")),
        };
        let close = div().id(("uplink-news-close", index)).on_click(move |_, _, cx| {
            link.update(cx, |uplink, cx| {
                uplink.news.retain(|(_, text, _)| *text != told);
                cx.notify();
            })
        });
        line(format!("uplink-news-{index}"), text, Vec::new(), close, &theme)
    });
    let own: Vec<AnyElement> = own.collect();
    strip(view, cx).into_iter().chain(outside::strip(view, cx)).chain(own).collect()
}

fn strip(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let link = uplink(cx)?;
    let roster = &link.read(cx).roster;
    let lost = roster.lost.as_ref()?;
    let (text, doubts) = (roster.line()?, roster.doubt().is_some());
    let offers = roster.network.is_none() || !lost.devices.is_empty();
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
    let ends = link.clone();
    let remove = settings_button("uplink-remove-for-good", "Remove", &theme)
        .on_click(move |_, _, cx| ends.update(cx, |uplink, cx| uplink.remove_for_good(cx)));
    let close =
        div().id("uplink-lost-close").on_click(move |_, _, cx| link.update(cx, |uplink, cx| uplink.dismiss_lost(cx)));
    let buttons = doubts.then_some(remove.into_any_element()).into_iter();
    let buttons = buttons.chain(offers.then_some(again.into_any_element())).collect();
    Some(line("uplink-lost".into(), text, buttons, close, &theme))
}
