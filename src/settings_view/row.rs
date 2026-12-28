use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyElement, App, ClickEvent, Context, Div, Entity, HighlightStyle, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledText,
    Window, canvas, div, px,
};
use serde_json::Value;

use crate::font_picker::FontPicker;
use crate::icons;
use crate::menu::{self, Run};
use crate::motion::{self, Appear, Lane};
use crate::settings;
use crate::settings_list::{Control, Page, Setting, found, number_text, spot, terms};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;

#[derive(Clone, Copy)]
pub struct Grid {
    pub width: f32,
    pub char: f32,
    pub line: f32,
    pub name: f32,
    pub field: f32,
    pub notes: bool,
}

impl Grid {
    pub fn new(settings: &settings::Settings, width: f32) -> Grid {
        let char = settings.ui_font_size() * 0.6;
        let columns = width / char;
        Grid {
            width,
            char,
            line: settings.ui_line(1.5),
            name: char * (columns * 0.4).clamp(16.0, 30.0),
            field: char * (columns * 0.45).clamp(18.0, 32.0),
            notes: columns >= 92.0,
        }
    }

    pub fn row(self) -> f32 {
        self.line + 8.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Open,
    Toggle,
    Less,
    More,
}

pub type Act = Rc<dyn Fn(Press, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>)>;
pub type Items = Rc<dyn Fn(&App) -> Vec<menu::Item>>;

pub fn act(run: impl Fn(Press, &mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static) -> Option<Act> {
    Some(Rc::new(run))
}

pub struct Line {
    pub id: SharedString,
    pub act: Option<Act>,
    pub reset: Option<Run>,
}

pub struct Sheet {
    pub theme: Rc<Theme>,
    pub grid: Grid,
    pub workspace: Option<String>,
    pub names: Vec<(String, String)>,
    pub query: String,
    pub searching: bool,
    pub changed_only: bool,
    pub heads: Vec<(usize, Page)>,
    pub locked: bool,
    pub selected: Option<SharedString>,
    pub reveal: Rc<Cell<bool>>,
    pub scroll: gpui::ScrollHandle,
    pub lines: Vec<Line>,
    pub fields: Vec<SharedString>,
    pub opened: std::collections::HashSet<SharedString>,
    pub body: Vec<AnyElement>,
    pub lane: Lane,
}

impl Sheet {
    pub fn scope(&self) -> Option<&str> {
        self.workspace.as_deref()
    }

    pub fn wants(&self, text: &str) -> bool {
        found(text, &self.query)
    }

    fn marked(&self, name: SharedString) -> AnyElement {
        marked(name, &self.query, &self.theme)
    }

    pub fn heading(&mut self, title: impl Into<SharedString>, icons: Vec<AnyElement>) {
        let first = self.body.is_empty();
        let theme = &self.theme;
        let title = title.into();
        let line = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(self.grid.row()))
            .when(!first, |this| this.mt(px(self.grid.line * 0.7)))
            .child(div().flex_none().text_color(theme.faint).child(title.clone()))
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
            .children(icons);
        self.place(format!("heading-{title}"), line);
    }

    pub fn text(&mut self, text: impl Into<SharedString>, color: Hsla) {
        let text = text.into();
        let line =
            div().pl(px(12.0)).py(px(4.0)).max_w(px(self.grid.char * 90.0)).text_color(color).child(text.clone());
        self.place(text, line);
    }

    pub fn place(&mut self, key: impl Into<SharedString>, element: impl IntoElement) {
        let element = self.lane.item(key, element);
        self.body.push(element.into_any_element());
    }

    pub fn push(&mut self, row: Row, cx: &Context<WorkspaceView>) {
        let key = SharedString::from(format!("row-{}", row.id));
        let element = row.render(self, cx);
        self.place(key, element);
    }
}

pub fn marked(text: SharedString, query: &str, theme: &Theme) -> AnyElement {
    let every = |term: String| {
        let (text, mut from) = (&text, 0);
        std::iter::from_fn(move || {
            let found = spot(&text[from..], &term)?;
            let found = from + found.start..from + found.end;
            from = found.end;
            Some(found)
        })
    };
    let mut spots: Vec<_> = terms(query).into_iter().flat_map(every).collect();
    spots.sort_by_key(|spot| (spot.start, spot.end));
    spots.dedup_by(|next, kept| next.start < kept.end);
    let style = HighlightStyle { background_color: Some(theme.yellow.opacity(0.35)), ..Default::default() };
    StyledText::new(text).with_highlights(spots.into_iter().map(|spot| (spot, style))).into_any_element()
}

pub struct Row {
    id: SharedString,
    name: SharedString,
    glyph: Option<(&'static str, Hsla)>,
    inset: bool,
    note: SharedString,
    note_color: Option<Hsla>,
    help: SharedString,
    control: AnyElement,
    line: Option<(SharedString, &'static str)>,
    block: Option<AnyElement>,
    icons: Vec<AnyElement>,
    changed: bool,
    dim: bool,
    act: Option<Act>,
    reset: Option<(SharedString, Run)>,
    menu: Option<Items>,
}

impl FluentBuilder for Row {}

impl Row {
    pub fn new(id: impl Into<SharedString>, name: impl Into<SharedString>, control: impl IntoElement) -> Row {
        Row {
            id: id.into(),
            name: name.into(),
            glyph: None,
            inset: false,
            note: SharedString::default(),
            note_color: None,
            help: SharedString::default(),
            control: control.into_any_element(),
            line: None,
            block: None,
            icons: Vec::new(),
            changed: false,
            dim: false,
            act: None,
            reset: None,
            menu: None,
        }
    }

    pub fn glyph(mut self, glyph: &'static str, color: Hsla) -> Row {
        self.glyph = Some((glyph, color));
        self
    }

    pub fn inset(mut self, inset: bool) -> Row {
        self.inset = inset;
        self
    }

    pub fn note(mut self, note: impl Into<SharedString>) -> Row {
        self.note = note.into();
        self
    }

    pub fn warn(mut self, note: impl Into<SharedString>, color: Hsla) -> Row {
        self.note = note.into();
        self.note_color = Some(color);
        self
    }

    pub fn help(mut self, help: impl Into<SharedString>) -> Row {
        self.help = help.into();
        self
    }

    pub fn block(mut self, block: impl IntoElement) -> Row {
        self.block = Some(block.into_any_element());
        self
    }

    pub fn opens(mut self, line: impl Into<SharedString>, mark: &'static str) -> Row {
        self.line = Some((line.into(), mark));
        self
    }

    pub fn icon(mut self, icon: impl IntoElement) -> Row {
        self.icons.push(icon.into_any_element());
        self
    }

    pub fn dim(mut self, dim: bool) -> Row {
        self.dim = dim;
        self
    }

    pub fn act(mut self, act: Option<Act>) -> Row {
        self.act = act;
        self
    }

    pub fn changed(
        mut self,
        tip: impl Into<SharedString>,
        reset: impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
    ) -> Row {
        self.changed = true;
        self.reset = Some((tip.into(), Rc::new(reset)));
        self
    }

    pub fn clear(
        mut self,
        tip: impl Into<SharedString>,
        reset: impl Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>) + 'static,
    ) -> Row {
        self.reset = Some((tip.into(), Rc::new(reset)));
        self
    }

    pub fn menu(mut self, items: impl Fn(&App) -> Vec<menu::Item> + 'static) -> Row {
        self.menu = Some(Rc::new(items));
        self
    }

    fn render(self, sheet: &mut Sheet, cx: &Context<WorkspaceView>) -> Div {
        let (theme, grid) = (sheet.theme.clone(), sheet.grid);
        let selected = sheet.selected.as_ref() == Some(&self.id);
        let locked = sheet.locked;
        let group = SharedString::from(format!("row-{}", self.id));
        let shows = selected || self.changed;
        let warned = self.note_color.is_some();
        let tip = match (self.note.is_empty() || grid.notes, self.help.is_empty()) {
            (true, _) => self.help.clone(),
            (false, true) => self.note.clone(),
            (false, false) => format!("{}. {}", self.note, self.help).into(),
        };
        let menu = self.menu.clone();
        let hidden = |icon: Stateful<Div>, shown: bool| {
            let group = group.clone();
            icon.when(!shown, |this| this.invisible().group_hover(group, |style| style.visible()))
        };
        let line = div()
            .id(self.id.clone())
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .h(px(grid.row()))
            .pr(px(4.0))
            .when(selected, |this| this.bg(theme.selection))
            .when(!selected, |this| this.hover(|style| style.bg(theme.surface)))
            .when(self.changed, |this| {
                this.child(div().absolute().left_0().top_0().w(px(2.0)).h_full().bg(theme.accent))
            })
            .child(
                div()
                    .id("name")
                    .flex()
                    .flex_none()
                    .gap(px(8.0))
                    .w(px(grid.name))
                    .pl(px(12.0) + if self.inset { px(grid.char * 2.0) } else { px(0.0) })
                    .pr(px(8.0))
                    .when_some(self.glyph, |this, (glyph, color)| {
                        this.child(div().flex_none().w(px(grid.char * 2.0)).text_color(color).child(glyph))
                    })
                    .child(div().min_w_0().truncate().child(sheet.marked(self.name)))
                    .when(!tip.is_empty(), |this| this.tooltip(ui::tooltip(tip))),
            )
            .map(|this| match &self.line {
                Some((line, _)) => {
                    let line = sheet.marked(line.clone());
                    this.child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(line))
                }
                None => this
                    .child(div().flex().flex_none().max_w_full().items_center().child(self.control))
                    .child(div().when(grid.notes || warned, |this| this.w(px(16.0)).flex_none()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(self.note_color.unwrap_or(theme.faint))
                            .when(grid.notes || warned, |this| this.child(self.note)),
                    ),
            })
            .children(self.icons)
            .when_some(self.reset.clone().filter(|_| !locked), |this, (tip, reset)| {
                this.child(hidden(icon("reset", icons::DISCARD, tip, &theme), shows).on_click(cx.listener(
                    move |view, _, window, cx| {
                        cx.stop_propagation();
                        reset(view, window, cx);
                    },
                )))
            })
            .when_some(menu.clone(), |this, items| {
                this.child(hidden(icon("menu", icons::ELLIPSIS, "More", &theme), shows).on_click(cx.listener(
                    move |view, event: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let items = items(cx);
                        view.open_menu(event.position(), items, cx);
                    },
                )))
            })
            .when(menu.is_none(), |this| {
                let mark = self.line.as_ref().map(|(_, mark)| *mark).unwrap_or_default();
                let place = div().flex().flex_none().justify_end().w(px(grid.char * 2.0 + 8.0)).px(px(4.0));
                this.child(place.text_color(theme.muted).child(mark))
            })
            .when_some(self.act.clone().filter(|_| self.line.is_some()), |this, open| {
                this.on_click(cx.listener(move |view, _, window, cx| open(Press::Open, view, window, cx)))
            })
            .when_some(menu, |this, items| {
                this.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let items = items(cx);
                        view.open_menu(event.position, items, cx);
                    }),
                )
            })
            .when(selected, |this| this.child(revealer(sheet)));
        sheet.lines.push(Line {
            id: self.id,
            act: self.act.filter(|_| !locked),
            reset: self.reset.filter(|_| !locked).map(|(_, reset)| reset),
        });
        let block_id = SharedString::from(format!("{group}-block"));
        div()
            .flex()
            .flex_col()
            .when(self.dim && !selected, |this| this.opacity(0.6).hover(|style| style.opacity(1.0)))
            .child(line)
            .children(self.block.map(|block| {
                div().pl(px(12.0)).pt(px(4.0)).pb(px(8.0)).child(block).appear(block_id, motion::BASE, px(0.0))
            }))
    }
}

pub fn revealer(sheet: &Sheet) -> impl IntoElement {
    let (reveal, scroll, margin) = (sheet.reveal.clone(), sheet.scroll.clone(), px(sheet.grid.row() * 1.5));
    canvas(
        move |bounds, window, _| {
            if !reveal.take() {
                return;
            }
            let (view, mut offset) = (scroll.bounds(), scroll.offset());
            if bounds.top() < view.top() + margin {
                offset.y += view.top() + margin - bounds.top();
            } else if bounds.bottom() > view.bottom() - margin {
                offset.y -= bounds.bottom() - view.bottom() + margin;
            } else {
                return;
            }
            offset.y = offset.y.max(-scroll.max_offset().y).min(px(0.0));
            scroll.set_offset(offset);
            window.request_animation_frame();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub fn icon(
    id: impl Into<SharedString>,
    glyph: &'static str,
    tip: impl Into<SharedString> + 'static,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(4.0))
        .text_color(theme.muted)
        .hover(|style| style.text_color(theme.accent))
        .child(crate::spinner::text(glyph))
        .tooltip(ui::tooltip(tip))
}

pub fn link(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .gap(px(6.0))
        .text_color(theme.muted)
        .hover(|style| style.text_color(theme.accent))
        .child(label.into())
        .child(icons::CHEVRON_RIGHT)
}

pub fn switch(id: impl Into<SharedString>, on: bool, changed: bool, grid: Grid, theme: &Theme) -> Stateful<Div> {
    let height = (grid.line * 0.8).round();
    let knob = height - 6.0;
    let width = (height * 1.9).round();
    let thumb = (knob * 1.2).round();
    let travel = width - thumb - 6.0;
    let id: SharedString = id.into();
    let edge = if changed { theme.accent } else { theme.muted };
    let fill = match (on, changed) {
        (true, true) => theme.accent,
        (true, false) => theme.text,
        _ => theme.faint,
    };
    div()
        .id(id.clone())
        .flex()
        .flex_none()
        .items_center()
        .w(px(width))
        .h(px(height))
        .px(px(2.0))
        .border_1()
        .border_color(edge)
        .hover(|style| style.border_color(theme.text))
        .child(div().w(px(thumb)).h(px(knob)).bg(fill).with_spring(
            SharedString::from(format!("{id}-knob")),
            motion::glide(if on { 1.0 } else { 0.0 }),
            move |this, at| this.ml(px(travel * at)),
        ))
}

pub fn segments(
    id: &str,
    labels: impl IntoIterator<Item = (SharedString, bool)>,
    changed: bool,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    theme: &Theme,
) -> Div {
    let pick = Rc::new(pick);
    div().flex().flex_none().border_1().border_color(theme.border).children(labels.into_iter().enumerate().map(
        |(index, (label, active))| {
            let pick = pick.clone();
            div()
                .id(SharedString::from(format!("{id}-{index}")))
                .px(px(9.0))
                .when(index > 0, |this| this.border_l_1().border_color(theme.border))
                .when(active && changed, |this| this.bg(theme.accent).text_color(theme.on_accent))
                .when(active && !changed, |this| this.bg(theme.selection))
                .when(!active, |this| this.text_color(theme.muted).hover(|style| style.text_color(theme.text)))
                .child(label)
                .on_click(move |_, window, cx| pick(index, window, cx))
        },
    ))
}

pub fn stepper(
    id: &str,
    value: impl IntoElement,
    changed: bool,
    step: impl Fn(f64, &mut Window, &mut App) + 'static,
    theme: &Theme,
) -> Div {
    let step = Rc::new(step);
    let side = |name: &str, glyph: &'static str, sign: f64| {
        let step = step.clone();
        div()
            .id(SharedString::from(format!("{id}-{name}")))
            .px(px(7.0))
            .text_color(theme.muted)
            .hover(|style| style.bg(theme.hover).text_color(theme.text))
            .child(glyph)
            .on_click(move |_, window, cx| step(sign, window, cx))
    };
    div()
        .flex()
        .flex_none()
        .border_1()
        .border_color(theme.border)
        .child(side("less", icons::REMOVE, -1.0))
        .child(
            div()
                .flex()
                .justify_center()
                .px(px(6.0))
                .border_l_1()
                .border_r_1()
                .border_color(theme.border)
                .when(changed, |this| this.text_color(theme.accent))
                .child(value),
        )
        .child(side("more", icons::ADD, 1.0))
}

pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .px(px(8.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.elevated)
        .text_color(theme.text)
        .hover(|style| style.bg(theme.hover).border_color(theme.muted))
        .child(label.into())
}

pub fn group(theme: &Theme) -> Div {
    div().flex().flex_col().bg(theme.surface).border_1().border_color(theme.border)
}

pub fn frame(width: f32, theme: &Theme) -> Div {
    div().w(px(width)).px(px(8.0)).bg(theme.surface).border_1().border_color(theme.border)
}

pub fn field(input: &Entity<TextInput>, width: f32, changed: bool, theme: &Theme) -> Div {
    frame(width, theme).when(changed, |this| this.text_color(theme.accent)).child(input.clone())
}

pub fn change(setting: &'static Setting, workspace: Option<&str>, value: Value, window: &mut Window, cx: &mut App) {
    if setting.key == "usage_limits" && value == Value::Bool(true) {
        crate::statusbar::ask_usage(window, cx);
        return;
    }
    settings::set(workspace, &setting.path(), value, cx);
}

pub fn stepped(setting: &Setting, value: &Value, sign: f64) -> Option<Value> {
    let Control::Number { min, max, step } = setting.control else { return None };
    Some(number(((value.as_f64()? / step).round() + sign) * step, min, max))
}

pub fn number(value: f64, min: f64, max: f64) -> Value {
    let value = (value.clamp(min, max) * 1000.0).round() / 1000.0;
    if value.fract() == 0.0 { Value::from(value as i64) } else { Value::from(value) }
}

const NUMBER_TEXT: usize = 12;

pub struct Parts<'a> {
    pub input: Option<&'a Entity<TextInput>>,
    pub words: Option<AnyElement>,
    pub fonts: Option<&'a Entity<FontPicker>>,
}

pub fn control(
    setting: &'static Setting,
    workspace: Option<&str>,
    parts: Parts,
    grid: Grid,
    theme: &Theme,
    cx: &App,
) -> AnyElement {
    let value = setting.value(workspace, cx);
    let changed = setting.changed(workspace, cx);
    let own = workspace.map(String::from);
    match setting.control {
        Control::Switch => {
            let on = value.as_bool().unwrap_or_default();
            switch(format!("{}-switch", setting.key), on, changed, grid, theme)
                .on_click(move |_, window, cx| change(setting, own.as_deref(), Value::Bool(!on), window, cx))
                .into_any_element()
        }
        Control::Choice(choices) => segments(
            setting.key,
            choices.iter().map(|(label, known)| (SharedString::from(*label), value == *known)),
            changed,
            move |index, window, cx| change(setting, own.as_deref(), Value::from(choices[index].1), window, cx),
            theme,
        )
        .into_any_element(),
        Control::Number { .. } => {
            let shown = parts.input.map_or_else(|| setting.show(&value, cx), |input| input.read(cx).text.clone());
            let width = grid.char * (NUMBER_TEXT + 1) as f32;
            let center = div().min_w(px(width)).flex().justify_center().child(match (parts.words, parts.input) {
                (Some(words), _) => words,
                (None, Some(input)) => {
                    let width = grid.char * shown.chars().count().max(1) as f32 + 2.0;
                    div().w(px(width)).child(input.clone()).into_any_element()
                }
                (None, None) => shown.into_any_element(),
            });
            let step = move |sign, window: &mut Window, cx: &mut App| {
                if let Some(next) = stepped(setting, &setting.value(own.as_deref(), cx), sign) {
                    change(setting, own.as_deref(), next, window, cx);
                }
            };
            stepper(setting.key, center, changed, step, theme).into_any_element()
        }
        Control::Text(_) | Control::List(_) => match parts.input {
            Some(input) => {
                let width = if setting.key == "limits.message" { grid.field * 1.8 } else { grid.field };
                field(input, width, changed, theme).flex_shrink(1.0).into_any_element()
            }
            None => div().into_any_element(),
        },
        Control::Select(_) | Control::Model(_) => {
            let shown = setting.show(&value, cx);
            let empty = matches!(setting.control, Control::Model(_)) && value.as_str().unwrap_or_default().is_empty();
            frame(grid.field, theme)
                .flex()
                .gap(px(8.0))
                .hover(|style| style.border_color(theme.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(changed, |this| this.text_color(theme.accent))
                        .when(empty, |this| this.text_color(theme.faint))
                        .child(shown),
                )
                .child(div().flex_none().text_color(theme.muted).child(icons::CHEVRON_DOWN))
                .into_any_element()
        }
        Control::Font => match parts.fonts {
            Some(fonts) => div().w(px(grid.field)).child(fonts.clone()).into_any_element(),
            None => div().into_any_element(),
        },
        Control::Custom => div().into_any_element(),
    }
}

pub fn typed(setting: &Setting, text: &str) -> Option<Value> {
    let text = text.trim();
    match setting.control {
        Control::List(_) => Some(Value::from(crate::search::patterns(text))),
        Control::Number { min, max, .. } => text
            .replace(',', ".")
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| number(value, min, max)),
        _ if text.is_empty() && settings::default_value(&setting.path()).is_null() => Some(Value::Null),
        _ => Some(Value::from(text)),
    }
}

pub fn text_of(setting: &Setting, value: &Value) -> String {
    match value {
        Value::Number(value) => number_text(value.as_f64().unwrap_or_default()),
        Value::Array(items) if matches!(setting.control, Control::List(_)) => crate::settings_list::list_text(items),
        _ if matches!(setting.control, Control::Text(_)) => value.as_str().unwrap_or_default().into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::settings_list::{SETTINGS, find};

    #[test]
    fn steps_and_reads_numbers() {
        let height = find("line_height").unwrap();
        assert_eq!(stepped(height, &json!(1.3), 1.0), Some(json!(1.35)));
        assert_eq!(stepped(height, &json!(1.95), 1.0), Some(json!(2)));
        assert_eq!(stepped(height, &json!(1.0), -1.0), Some(json!(1)));
        assert_eq!(typed(height, " 1,25 "), Some(json!(1.25)));
        assert_eq!(typed(height, "wide"), None);
        assert_eq!(typed(find("uplink.port").unwrap(), "80"), Some(json!(1024)));
        assert_eq!(typed(find("nucleus.fork_model").unwrap(), " "), Some(Value::Null));
        assert_eq!(typed(find("nucleus.model").unwrap(), " "), Some(json!("")));
    }

    #[test]
    fn every_number_fits_the_one_width() {
        for setting in SETTINGS {
            let Control::Number { min, max, step } = setting.control else { continue };
            let texts = [min, max, max - step].map(|value| format!("{} {}", number_text(value), setting.unit));
            let longest = texts.iter().map(|text| text.trim().len()).chain([setting.zero.len()]).max();
            assert!(longest <= Some(NUMBER_TEXT), "{}", setting.key);
            assert!(setting.note.len() <= 38, "{}", setting.key);
        }
    }
}
