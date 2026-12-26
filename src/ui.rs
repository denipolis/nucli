use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyView, App, AppContext, Context, Div, ElementId, Entity, Global, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::motion::{self, Appear};
use crate::settings::{self, FONT, Settings};
use crate::theme::{self, Theme};

#[derive(PartialEq)]
pub struct ActiveTheme {
    general: Rc<Theme>,
    own: HashMap<String, Rc<Theme>>,
}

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

fn resolve(settings: &Settings, cx: &App) -> Theme {
    settings.resolve_theme(settings.is_dark(cx), theme::custom(cx))
}

pub fn refresh_theme(cx: &mut App) {
    let settings = settings::get(cx);
    let general = Rc::new(resolve(settings, cx));
    let own = settings
        .workspaces
        .keys()
        .map(|id| (id.clone(), Rc::new(resolve(settings::of(cx, id), cx))))
        .filter(|(_, theme)| *theme != general)
        .collect();
    let next = ActiveTheme { general, own };
    if cx.try_global::<ActiveTheme>() != Some(&next) {
        cx.set_global(next);
        cx.refresh_windows();
    }
}

pub fn theme(cx: &App) -> Rc<Theme> {
    theme_of(settings::drawn().as_deref(), cx)
}

pub fn theme_of(workspace: Option<&str>, cx: &App) -> Rc<Theme> {
    let active = cx.global::<ActiveTheme>();
    workspace.and_then(|workspace| active.own.get(workspace)).unwrap_or(&active.general).clone()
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

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub enum Layer {
    Window,
    Dialog,
    Popup,
}

thread_local! {
    static LAYER: Cell<Layer> = const { Cell::new(Layer::Window) };
    static TOP: Cell<Layer> = const { Cell::new(Layer::Window) };
}

pub struct Within(Layer);

impl Drop for Within {
    fn drop(&mut self) {
        LAYER.set(self.0);
    }
}

#[must_use]
pub fn within(layer: Layer) -> Within {
    Within(LAYER.replace(layer))
}

pub fn begin_draw(top: Layer, cx: &mut App) {
    TOP.set(top);
    cx.defer(|_| TOP.set(Layer::Window));
}

pub fn covered(layer: Layer) -> bool {
    layer < TOP.get()
}

struct Tooltip(SharedString, Layer);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if covered(self.1) {
            return div().into_any_element();
        }
        let theme = theme(cx);
        let size = settings::here(cx).ui_font_size();
        let tip = div()
            .font_family(FONT)
            .text_size(px(size))
            .line_height(px(settings::here(cx).ui_line(1.5)))
            .px(px(6.0))
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.text)
            .child(self.0.clone())
            .child(crate::spinner::cover());
        #[cfg(test)]
        let tip = crate::measured::mark("tooltip", tip);
        tip.appear("tooltip-appear", motion::FAST, px(0.0)).into_any_element()
    }
}

pub fn cache_line(info: Option<&crate::agent_info::AgentInfo>) -> Option<String> {
    info?.cache_mode.as_ref().map(|mode| format!("Cache: {mode}"))
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let (text, layer) = (text.into(), LAYER.get());
    move |window, cx| {
        let tip = cx.new(|_| Tooltip(text.clone(), layer));
        cx.new(|_| BelowBar(tip, window.mouse_position().y + px(1.0))).into()
    }
}

struct BelowBar(Entity<Tooltip>, Pixels);

impl Render for BelowBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().pt((crate::titlebar::height(cx) - self.1).max(px(0.0))).child(self.0.clone())
    }
}

pub fn loading(id: impl Into<ElementId>, word: &'static str, theme: &Theme) -> Div {
    let mark = div().id(id).flex_none().text_color(theme.accent).child(crate::spinner::loading(word));
    div().flex().child(mark.tooltip(tooltip(word)))
}

pub fn tab_strip(id: &'static str, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .min_h(px(settings::here(cx).ui_line(1.5)))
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

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    use super::*;

    struct Page {
        open: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            begin_draw(if self.open { Layer::Popup } else { Layer::Window }, cx);
            let button = |id: &'static str| div().id(id).size(px(40.0)).tooltip(tooltip(id));
            let list = self.open.then(|| {
                let _layer = within(Layer::Popup);
                button("row")
            });
            let press = cx.listener(|page, _: &gpui::MouseDownEvent, _, cx| {
                page.open = !page.open;
                cx.stop_propagation();
                cx.notify();
            });
            div().child(button("button").capture_any_mouse_down(press)).children(list)
        }
    }

    fn rest(y: f32, cx: &mut VisualTestContext) -> bool {
        cx.simulate_mouse_move(point(px(20.0), px(y)), None, Modifiers::default());
        shown(cx)
    }

    fn shown(cx: &mut VisualTestContext) -> bool {
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        crate::measured::clear();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        crate::measured::size("tooltip").is_some()
    }

    #[gpui::test]
    fn hides_the_tooltip_of_a_button_while_its_list_is_open(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Settings::default());
            cx.set_global(theme::Themes::default());
            refresh_theme(cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Page { open: false });
        let button = point(px(20.0), px(20.0));
        assert!(rest(20.0, cx));
        cx.simulate_click(button, Modifiers::default());
        assert!(!shown(cx));
        assert!(!rest(22.0, cx));
        assert!(rest(60.0, cx));
        assert!(!rest(20.0, cx));
        cx.simulate_click(button, Modifiers::default());
        assert!(rest(21.0, cx));
        assert!(!rest(200.0, cx));
        cx.simulate_mouse_move(button, None, Modifiers::default());
        cx.simulate_click(button, Modifiers::default());
        assert!(!shown(cx));
    }
}
