use gpui::prelude::FluentBuilder;
use gpui::{
    Div, ElementId, FontWeight, Hsla, InteractiveElement, MouseButton, ParentElement, SharedString, Stateful, Styled,
    div, px, relative,
};

use crate::icons;
use crate::theme::Theme;

const BUTTON_GROUP: &str = "note-button";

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

fn fill(done: usize, total: usize) -> Option<f32> {
    (total != 0).then(|| done as f32 / total as f32)
}

pub fn meter(done: usize, total: usize, tint: Hsla, theme: &Theme) -> Div {
    let Some(fraction) = fill(done, total) else { return div() };
    let (bar, text) = if done == total { (theme.green, theme.green) } else { (tint, theme.faint) };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_color(text)
        .child(
            div()
                .flex_none()
                .w(px(40.0))
                .h(px(4.0))
                .bg(theme.border)
                .child(div().h_full().w(relative(fraction)).bg(bar)),
        )
        .child(format!("{done}/{total}"))
}

pub fn section(
    id: impl Into<ElementId>,
    label: &str,
    count: Option<usize>,
    folded: bool,
    color: Option<Hsla>,
    theme: &Theme,
) -> Stateful<Div> {
    let color = color.unwrap_or(theme.faint);
    let chevron = if folded { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted)
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().w(px(10.0)).text_color(color).child(chevron))
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
        .when_some(count, |this, count| this.child(div().flex_none().text_color(color).child(count.to_string())))
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .group(BUTTON_GROUP)
        .flex()
        .flex_row_reverse()
        .items_center()
        .px(px(6.0))
        .border_1()
        .border_color(theme.border)
        .text_color(theme.text)
        .hover(|style| style.bg(theme.accent).text_color(theme.on_accent).border_color(theme.accent))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label.into())
}

pub fn key_hint(n: usize, theme: &Theme) -> Div {
    div()
        .flex_none()
        .text_color(theme.faint)
        .group_hover(BUTTON_GROUP, |style| style.text_color(theme.on_accent))
        .child(format!("{n} "))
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

    #[test]
    fn meter_fraction() {
        assert_eq!(fill(0, 0), None);
        assert_eq!(fill(0, 5), Some(0.0));
        assert_eq!(fill(3, 5), Some(0.6));
        assert_eq!(fill(5, 5), Some(1.0));

        let theme = crate::theme::resolve("nucli-dark", true, &[]);
        assert_eq!(meter(3, 5, theme.accent, &theme).text_style().color, Some(theme.faint));
        assert_eq!(meter(5, 5, theme.accent, &theme).text_style().color, Some(theme.green));
    }
}
