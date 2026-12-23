use gpui::prelude::FluentBuilder;
use gpui::{
    AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Render, ScrollStrategy,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, deferred, div, px, relative,
    uniform_list,
};

use crate::icons;
use crate::motion::{self, Fade};
use crate::settings::{self, FONT};
use crate::text_input::{InputEvent, TextInput};
use crate::ui;

const VISIBLE_ROWS: usize = 10;
const SAME: &str = "As terminal";

pub struct FontPicker {
    pub workspace: Option<String>,
    editor: bool,
    input: Entity<TextInput>,
    fonts: Vec<String>,
    matches: Vec<usize>,
    open: bool,
    fade: Fade,
    previous: Option<gpui::FocusHandle>,
    highlighted: usize,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl FontPicker {
    pub fn new(editor: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("search fonts", cx));
        let subscription = cx.subscribe_in(&input, window, |picker, _, event, window, cx| match event {
            InputEvent::Changed => picker.filter(cx),
            InputEvent::Up => picker.step(-1, cx),
            InputEvent::Down => picker.step(1, cx),
            InputEvent::Submit => {
                if let Some(&index) = picker.matches.get(picker.highlighted) {
                    picker.pick(index, window, cx);
                }
            }
            InputEvent::Cancel => picker.close(window, cx),
            InputEvent::NextField => {}
        });
        let mut names = cx.text_system().all_font_names();
        names.retain(|name| !name.starts_with('.') && name != FONT);
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        let same = editor.then(|| SAME.to_string());
        let fonts: Vec<String> = same.into_iter().chain([FONT.to_string()]).chain(names).collect();
        FontPicker {
            workspace: None,
            editor,
            input,
            matches: (0..fonts.len()).collect(),
            fonts,
            open: false,
            fade: Fade::new(motion::FAST),
            previous: None,
            highlighted: 0,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        }
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text.trim().to_lowercase();
        self.matches =
            (0..self.fonts.len()).filter(|&index| self.fonts[index].to_lowercase().contains(&query)).collect();
        self.highlighted = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        self.highlighted = (self.highlighted as isize + delta).rem_euclid(self.matches.len() as isize) as usize;
        self.scroll.scroll_to_item(self.highlighted, ScrollStrategy::Center);
        cx.notify();
    }

    fn path(&self) -> &'static [&'static str] {
        if self.editor { &["editor", "font"] } else { &["font"] }
    }

    fn current(&self, cx: &gpui::App) -> String {
        let value = settings::value(self.workspace.as_deref(), self.path(), cx);
        value.as_str().unwrap_or(if self.editor { SAME } else { FONT }).into()
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.previous = window.focused(cx);
        self.input.update(cx, |input, cx| input.clear(cx));
        self.filter(cx);
        let current = self.current(cx);
        self.highlighted = self.matches.iter().position(|&index| self.fonts[index] == current).unwrap_or(0);
        self.scroll.scroll_to_item(self.highlighted, ScrollStrategy::Center);
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn hide(&mut self) {
        self.open = false;
        self.previous = None;
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        match self.previous.take() {
            Some(focus) => window.focus(&focus, cx),
            None => window.blur(cx),
        }
        cx.notify();
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let family = self.fonts[index].clone();
        let value = if self.editor && family == SAME { serde_json::Value::Null } else { family.into() };
        settings::set(self.workspace.as_deref(), self.path(), value, cx);
        self.close(window, cx);
    }
}

impl Render for FontPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        let current = self.current(cx);
        let line = px(settings::here(cx).ui_line(1.5) + 4.0);
        let field = div()
            .id("font-field")
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .bg(theme.background)
            .border_1()
            .border_color(if self.open { theme.accent } else { theme.border })
            .hover(|style| style.border_color(theme.muted))
            .child(if self.open {
                div().flex_1().min_w_0().child(self.input.clone())
            } else {
                div().flex_1().min_w_0().truncate().child(current.clone())
            })
            .child(div().flex_none().text_color(theme.muted).child(icons::CHEVRON_DOWN))
            .capture_any_mouse_down(cx.listener(|picker, _, window, cx| {
                if picker.open {
                    picker.close(window, cx);
                } else {
                    picker.show(window, cx);
                }
                cx.stop_propagation();
            }));
        let count = self.matches.len();
        let list = uniform_list(
            "font-list",
            count,
            cx.processor(move |picker: &mut FontPicker, range: std::ops::Range<usize>, _, cx| {
                let theme = ui::theme(cx);
                let current = picker.current(cx);
                range
                    .map(|row| {
                        let index = picker.matches[row];
                        let name = picker.fonts[index].clone();
                        let active = row == picker.highlighted;
                        div()
                            .id(("font-row", row))
                            .h(line)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .px(px(8.0))
                            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
                            .when(!active, |this| this.hover(|style| style.bg(theme.hover)))
                            .child(div().flex_none().w(px(14.0)).when(name == current, |this| this.child(icons::CHECK)))
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(if name == SAME { settings::here(cx).font.clone() } else { name })
                                    .text_color(if active { theme.on_accent } else { theme.muted })
                                    .child("Aa 0O1lI {}"),
                            )
                            .on_click(cx.listener(move |picker, _, window, cx| picker.pick(index, window, cx)))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .h(line * count.clamp(1, VISIBLE_ROWS) as f32);
        let root = div().relative().w_full().child(field);
        let Some(pose) = self.fade.follow(self.open, window, cx) else { return root };
        let dropdown = div()
            .id("font-dropdown")
            .occlude()
            .bg(theme.elevated)
            .border_1()
            .border_color(theme.border)
            .when(pose.open, |this| {
                this.on_mouse_down_out(cx.listener(|picker, _, window, cx| picker.close(window, cx)))
            })
            .when(count == 0, |this| this.child(div().px(px(8.0)).text_color(theme.faint).child("no fonts match")))
            .when(count > 0, |this| this.child(list));
        let dropdown =
            div().absolute().top(relative(1.0)).left_0().w_full().mt(px(2.0)).child(pose.show(dropdown, -motion::NEAR));
        root.child(deferred(dropdown).with_priority(2))
    }
}
