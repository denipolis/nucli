use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    SharedString, Stateful, Styled, div, px,
};

use crate::icons;
use crate::theme::Theme;

pub const PAD: f32 = 10.0;
pub const END: f32 = 4.0;
pub const GAP: f32 = 6.0;
pub const MARK: f32 = 12.0;
pub const INDENT: f32 = 8.0;
pub const QUOTE: f32 = 8.0;
pub const TRAIL: f32 = 40.0;

pub fn indent(depth: usize) -> Pixels {
    px(depth as f32 * INDENT)
}

pub fn text_start(depth: usize) -> Pixels {
    indent(depth) + px(MARK + GAP)
}

pub fn inset() -> Pixels {
    px(PAD + END)
}

pub fn mark(glyph: impl IntoElement, color: Hsla) -> Div {
    div().flex_none().w(px(MARK)).text_color(color).child(glyph)
}

pub fn trail(value: impl IntoElement) -> Div {
    div().flex_none().self_stretch().min_w(px(TRAIL)).flex().items_center().justify_end().child(value)
}

pub fn trail_with(group: impl Into<SharedString>, value: Option<AnyElement>, actions: Vec<AnyElement>) -> Div {
    let shown = div().flex().items_center().gap(px(GAP)).children(value);
    if actions.is_empty() {
        return trail(shown);
    }
    let overlay = div().absolute().top_0().left_0().size_full().flex().items_center().justify_end().gap(px(GAP));
    trail(shown.group_hover(group, |style| style.invisible())).relative().child(overlay.children(actions))
}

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
        .gap(px(GAP))
        .child(bar.child(div().h_full().w(gpui::relative(done as f32 / total as f32)).bg(fill)))
        .child(trail(count(done, total, theme)))
}

pub fn line(theme: &Theme) -> Div {
    div().flex().gap(px(GAP)).pr(px(END)).hover(|style| style.bg(theme.hover))
}

pub fn row(id: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    let id = id.into();
    line(theme).id(id.clone()).group(id)
}

pub fn section(
    id: impl Into<SharedString>,
    label: &str,
    count: Option<String>,
    actions: Vec<AnyElement>,
    folded: bool,
    color: Option<Hsla>,
    theme: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let color = color.unwrap_or(theme.faint);
    let chevron = if folded { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    let count = count.map(|count| div().text_color(color).child(count).into_any_element());
    row(id.clone(), theme)
        .items_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted)
        .child(mark(chevron, color))
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
        .when(count.is_some() || !actions.is_empty(), |this| this.child(trail_with(id, count, actions)))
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
        .child(mark(glyph, theme.muted).group_hover(id, move |style| style.text_color(accent)))
        .child(div().flex_1().min_w_0().text_color(theme.text).child(text.into()))
        .when_some(key, |this, key| this.child(trail(div().text_color(theme.faint).child(key.to_string()))))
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
