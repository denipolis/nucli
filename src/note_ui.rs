use gpui::prelude::FluentBuilder;
use gpui::{
    Div, FontWeight, Hsla, InteractiveElement, MouseButton, ParentElement, SharedString, Stateful, Styled, div, px,
};

use crate::icons;
use crate::theme::Theme;

fn chip_label(glyph: &str, text: SharedString) -> SharedString {
    if glyph.is_empty() {
        text
    } else if text.is_empty() {
        glyph.to_owned().into()
    } else {
        format!("{glyph} {text}").into()
    }
}

pub fn chip(glyph: &str, text: impl Into<SharedString>, color: Hsla) -> Div {
    div().flex_none().px(px(4.0)).bg(color.opacity(0.16)).text_color(color).child(chip_label(glyph, text.into()))
}

pub fn count(done: usize, total: usize, theme: &Theme) -> Div {
    div()
        .flex_none()
        .self_center()
        .text_color(theme.faint)
        .when(total > 0, |this| this.child(format!("{done}/{total}")))
}

pub fn meter(done: usize, total: usize, tint: Hsla, theme: &Theme) -> Div {
    if total == 0 {
        return div();
    }
    let fill = if done == total { theme.green } else { tint };
    let bar = div().flex_none().w(px(40.0)).h(px(4.0)).bg(theme.border);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(bar.child(div().h_full().w(gpui::relative(done as f32 / total as f32)).bg(fill)))
        .child(count(done, total, theme))
}

pub fn row(id: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    let id = id.into();
    div().id(id.clone()).group(id).flex().gap(px(6.0)).pr(px(4.0)).hover(|style| style.bg(theme.hover))
}

pub fn section(
    id: impl Into<SharedString>,
    label: &str,
    count: Option<usize>,
    folded: bool,
    color: Option<Hsla>,
    theme: &Theme,
) -> Stateful<Div> {
    let color = color.unwrap_or(theme.faint);
    let chevron = if folded { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    row(id, theme)
        .items_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted)
        .child(div().flex_none().w(px(10.0)).text_color(color).child(chevron))
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
        .when_some(count, |this, count| this.child(div().flex_none().text_color(color).child(count.to_string())))
}

pub fn option(
    id: impl Into<SharedString>,
    glyph: &'static str,
    text: impl Into<SharedString>,
    key: Option<usize>,
    theme: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let accent = theme.accent;
    row(id.clone(), theme)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex_none()
                .w(px(12.0))
                .text_color(theme.muted)
                .group_hover(id, move |style| style.text_color(accent))
                .child(glyph),
        )
        .child(div().flex_1().min_w_0().text_color(theme.text).child(text.into()))
        .when_some(key, |this, key| {
            this.child(div().flex_none().self_center().text_color(theme.faint).child(key.to_string()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_spacing() {
        assert_eq!(chip_label("?", "2".into()), "? 2");
        assert_eq!(chip_label("?", "".into()), "?");
        assert_eq!(chip_label("", "agent".into()), "agent");
    }
}
