use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyView, App, AppContext, Context, Div, ElementId, Global, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Stateful, Styled, Window, div, px,
};

use crate::settings::{self, Appearance, FONT, Settings};
use crate::theme::{self, Theme};

pub struct ActiveTheme(pub Rc<Theme>);

impl Global for ActiveTheme {}

pub fn init(cx: &mut App) {
    refresh_theme(cx);
    cx.observe_global::<Settings>(refresh_theme).detach();
    cx.observe_global::<theme::Themes>(|cx| {
        refresh_theme(cx);
        cx.refresh_windows();
    })
    .detach();
}

pub fn system_dark(cx: &App) -> bool {
    match settings::get(cx).appearance {
        Appearance::Dark => true,
        Appearance::Light => false,
        Appearance::System => {
            matches!(cx.window_appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
        }
    }
}

pub fn refresh_theme(cx: &mut App) {
    let settings = settings::get(cx);
    let theme = theme::resolve(&settings.theme, system_dark(cx), theme::custom(cx));
    let changed = cx.try_global::<ActiveTheme>().is_none_or(|active| *active.0 != theme);
    if changed {
        cx.set_global(ActiveTheme(Rc::new(theme)));
        cx.refresh_windows();
    }
}

pub fn theme(cx: &App) -> Rc<Theme> {
    cx.global::<ActiveTheme>().0.clone()
}

pub fn watch_appearance<T: 'static>(window: &mut Window, cx: &mut gpui::Context<T>) {
    cx.observe_window_appearance(window, |_, _, cx| refresh_theme(cx)).detach();
}

pub fn title(text: &str) -> SharedString {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>().into(),
        None => SharedString::default(),
    }
}

struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let size = settings::get(cx).ui_font_size();
        div()
            .font_family(FONT)
            .text_size(px(size))
            .line_height(px((size * 1.5).round()))
            .px(px(6.0))
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .child(self.0.clone())
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

pub fn tab_strip(id: &'static str, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .min_h(px((settings::get(cx).ui_font_size() * 1.5).round()))
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.surface)
}

pub fn tab(
    id: impl Into<ElementId>,
    (glyph, color): (&'static str, Hsla),
    label: impl IntoElement,
    selected: bool,
    focused: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (fill, text) = match (selected, focused) {
        (true, true) => (Some(theme.accent), theme.on_accent),
        (true, false) => (Some(theme.selection), theme.text),
        _ => (None, theme.muted),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .border_l_1()
        .border_color(theme.border)
        .text_color(text)
        .when_some(fill, |this, fill| this.bg(fill))
        .when(fill.is_none(), |this| this.hover(|style| style.bg(theme.hover)))
        .child(div().text_color(if selected && focused { theme.on_accent } else { color }).child(glyph))
        .child(label)
}

pub fn tab_close(id: impl Into<ElementId>, active: bool, dirty: bool, theme: &Theme) -> Stateful<Div> {
    div().id(id).text_color(if active { theme.on_accent } else { theme.faint }).child(if dirty {
        crate::icons::DOT
    } else {
        crate::icons::CLOSE
    })
}
