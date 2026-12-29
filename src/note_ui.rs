use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyElement, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, div, px,
};

use crate::icons;
use crate::motion;
use crate::theme::Theme;

pub const PAD: f32 = 14.0;
pub const END: f32 = 6.0;
pub const GAP: f32 = 6.0;
pub const ACTION_GAP: f32 = 10.0;
pub const ROW_GAP: f32 = 4.0;
pub const MARK: f32 = 12.0;
pub const INDENT: f32 = MARK + GAP;
pub const QUOTE: f32 = 10.0;
pub const TRAIL: f32 = 40.0;

pub fn indent(depth: usize) -> Pixels {
    px(depth as f32 * INDENT)
}

pub fn level(open: &mut Vec<usize>, spaces: usize) -> usize {
    while open.last().is_some_and(|&last| last >= spaces) {
        open.pop();
    }
    open.push(spaces);
    open.len() - 1
}

pub fn text_start(depth: usize) -> Pixels {
    indent(depth + 1)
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
    let overlay = div().absolute().top_0().left_0().size_full().flex().items_center().justify_end().gap(px(ACTION_GAP));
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

pub fn fill(done: usize, total: usize, color: Hsla) -> impl IntoElement {
    div().h_full().bg(color).with_spring("fill", motion::glide(done as f32 / total as f32), |bar, at| {
        bar.w(gpui::relative(at.clamp(0.0, 1.0)))
    })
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
        .child(bar.child(self::fill(done, total, fill)))
        .child(trail(count(done, total, theme)))
}

pub fn line(theme: &Theme) -> Div {
    div().flex().gap(px(GAP)).pr(px(END)).hover(|style| style.bg(theme.hover))
}

pub fn row(id: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    let id = id.into();
    line(theme).id(id.clone()).group(id)
}

pub fn agent_head(glyph: &'static str, color: Hsla, title: impl Into<SharedString>, trail: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(GAP))
        .child(mark(glyph, color))
        .child(div().flex_1().min_w_0().truncate().child(title.into()))
        .child(trail)
}

#[allow(clippy::too_many_arguments)]
pub fn agent(
    glyph: &'static str,
    color: Hsla,
    title: impl Into<SharedString>,
    trail: Div,
    place: Option<Div>,
    second: impl Into<SharedString>,
    size: f32,
    theme: &Theme,
) -> Div {
    let head = agent_head(glyph, color, title, trail);
    let small = (size * 0.85).round();
    let second = second.into();
    let second = match place.is_some() && !second.trim().is_empty() {
        true => format!("· {second}").into(),
        false => second,
    };
    div().flex().flex_col().min_w_0().child(head).when(place.is_some() || !second.trim().is_empty(), |agent| {
        agent.child(
            div()
                .pl(text_start(0))
                .text_size(px(small))
                .line_height(px((small * 1.4).round()))
                .text_color(theme.muted)
                .flex()
                .gap(px(GAP))
                .children(place.map(|place| place.flex_shrink(0.).max_w(gpui::relative(0.6))))
                .child(div().min_w_0().truncate().child(second)),
        )
    })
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

pub fn icon_action(
    id: impl Into<SharedString>,
    glyph: &'static str,
    tip: &'static str,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .self_center()
        .text_color(theme.faint)
        .hover(|style| style.text_color(theme.accent))
        .tooltip(crate::ui::tooltip(tip))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(glyph)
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
        .when_some(key, |this, key| {
            this.child(trail(div().w(px(MARK)).text_center().text_color(theme.faint).child(key.to_string())))
        })
}

pub fn confirm(
    view: &mut crate::window::WorkspaceView,
    title: &str,
    placeholder: &str,
    label: &str,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<crate::window::WorkspaceView>,
    submit: crate::menu::Run,
) {
    use crate::palette::{Item, Palette};
    use gpui::AppContext;

    let item = Item::new(label.to_owned(), move |view, window, cx| submit(view, window, cx)).glyph(icons::CHECK, None);
    view.prompt_text.clear();
    let palette = cx.new(|cx| {
        let mut palette = Palette::new(title, placeholder, vec![item], 0, cx);
        palette.confirm_with_text(cx);
        palette
    });
    view.show_palette(palette, window, cx);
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
    fn nested_marks_start_under_parent_text() {
        assert_eq!(indent(0), px(0.0));
        assert_eq!(text_start(0), px(MARK + GAP));
        assert_eq!(indent(1), text_start(0));
        assert_eq!(indent(2), text_start(1));
    }

    #[test]
    fn outline_levels_follow_nesting_not_spaces() {
        let mut open = Vec::new();
        let levels: Vec<_> = [0, 2, 4, 2, 0, 4, 4].into_iter().map(|spaces| level(&mut open, spaces)).collect();
        assert_eq!(levels, [0, 1, 2, 1, 0, 1, 1]);
        let mut open = Vec::new();
        assert_eq!([2, 6].map(|spaces| level(&mut open, spaces)), [0, 1]);
    }
}
