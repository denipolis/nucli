use std::cell::Cell;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, Context, Div, Element, ElementId, Entity, GlobalElementId,
    Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId, ParentElement, PathBuilder, Pixels,
    SharedString, Stateful, StatefulInteractiveElement, Style, StyleRefinement, Styled, TextRun, Window, canvas, div,
    point, px, relative, size,
};
use nucli_core::chips::{AgentInfo, level, level_from, tokens};
use nucli_core::modes;

use super::bar::{Content, GAP, Gauge, PADDING, Part, Plan, SPACE, Who};
use super::profile_glyph;
use crate::session::{Session, SessionEvent};
use crate::settings::ChatSend;
use crate::statusbar::Chip;
use crate::theme::Theme;
use crate::{icons, spinner, ui};

const ICON: f32 = 1.15;

#[derive(Clone, Copy)]
struct Colors {
    text: Hsla,
    muted: Hsla,
    faint: Hsla,
    accent: Hsla,
    on_accent: Hsla,
    red: Hsla,
    hover: Hsla,
    track: Hsla,
}

struct Look {
    colors: Colors,
    session: Entity<Session>,
    id: String,
    who_tip: String,
    model_tip: Option<String>,
    mode_tip: String,
    gauge_tip: String,
    limits_tip: String,
    limit_colors: Vec<Hsla>,
    who_color: Hsla,
    mode_color: Hsla,
    switching: bool,
    gauge_color: Hsla,
    buttons: Vec<Button>,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Stop,
    SendNow,
    Send,
}

struct Button {
    action: Action,
    glyph: &'static str,
    tip: String,
    ready: bool,
}

pub struct Row {
    content: Content,
    look: Look,
}

#[allow(clippy::too_many_arguments)]
pub fn row(
    session: &Session,
    mode: Option<String>,
    compact: bool,
    working: bool,
    ready: bool,
    now: bool,
    theme: &Theme,
    cx: &mut Context<Session>,
) -> Row {
    let info = session.agent_info.as_ref().filter(|_| !compact);
    let mode = mode.filter(|_| !compact);
    let (glyph, who_color) = profile_glyph(session, cx);
    let profile = session.agent_label().filter(|_| session.nucleus && !compact);
    let model = info.filter(|_| Chip::Model.shown(cx)).and_then(|info| Some((info, info.model.as_deref()?)));
    let who = match (model, profile) {
        (Some((info, model)), _) => {
            Some(Who { glyph, name: shown_name(info, model), effort: info.effort.clone(), switch: profile.is_some() })
        }
        (None, Some(profile)) => Some(Who { glyph, name: profile.to_string(), ..Default::default() }),
        (None, None) => None,
    };
    let model_tip = model.map(|(info, model)| {
        let full = [Some(model), info.effort.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        format!("{full} · Switch the model or the effort")
    });
    let who_tip = profile.map(|name| format!("{name} · Switch the agent that runs the Nucleus")).unwrap_or_default();
    let high = crate::settings::get(cx).limits.high();
    let limits: Vec<(String, u64)> = info
        .filter(|_| session.remote.is_some() || Chip::Usage.shown(cx))
        .map(|info| info.limits.iter().map(|limit| (limit.label(), limit.current())).collect())
        .unwrap_or_default();
    let usage_text: Vec<String> = limits.iter().map(|(label, percent)| format!("{label} {percent}%")).collect();
    let limit_colors = limits.iter().map(|(_, percent)| level_from(*percent, high, theme)).collect();
    let context = info.filter(|_| Chip::Context.shown(cx));
    let mut gauge_color = theme.muted;
    let gauge = context.and_then(|info| match (info.tokens, info.window.filter(|window| *window > 0)) {
        _ if info.compacting => {
            gauge_color = theme.accent;
            Some(Gauge::Text(spinner::MARK.to_string()))
        }
        (Some(used), Some(window)) => {
            gauge_color = level(used * 100 / window, theme);
            Some(Gauge::Ring((used as f32 / window as f32).min(1.0)))
        }
        (Some(used), None) => Some(Gauge::Text(tokens(used))),
        (None, _) => None,
    });
    let context_text = context.and_then(|info| {
        let used = info.tokens?;
        Some(match info.window.filter(|window| *window > 0) {
            Some(window) => format!("Context {}% · {} of {}", used * 100 / window, tokens(used), tokens(window)),
            None => format!("Context {}", tokens(used)),
        })
    });
    let gauge_tip = context
        .filter(|info| info.compacting)
        .map(|_| "Compacting the conversation".to_string())
        .into_iter()
        .chain(context_text)
        .collect::<Vec<_>>()
        .join(" · ");
    let primary = if cfg!(target_os = "macos") { icons::KEY_CMD } else { "ctrl " };
    let shift = if cfg!(target_os = "macos") { icons::KEY_SHIFT } else { "shift " };
    let enter = icons::KEY_ENTER;
    let (send_key, now_key) = match session.chat_settings(cx).send {
        ChatSend::Enter => (enter.to_string(), format!("{primary}{enter}")),
        ChatSend::ModifierEnter => (format!("{primary}{enter}"), format!("{primary}{shift}{enter}")),
    };
    let mut buttons = Vec::new();
    if !compact && working && session.chat.limit_wait.is_none() && session.subagent.is_none() {
        buttons.push(Button {
            action: Action::Stop,
            glyph: icons::STOP,
            tip: format!("Interrupt the agent {}", icons::KEY_ESC),
            ready,
        });
    }
    if now {
        buttons.push(Button {
            action: Action::SendNow,
            glyph: icons::SEND_NOW,
            tip: format!("Send now instead of after the agent's turn {now_key}"),
            ready,
        });
    }
    buttons.push(Button {
        action: Action::Send,
        glyph: if working && session.subagent.is_none() { icons::QUEUE } else { icons::SEND },
        tip: match working {
            true => format!("Queue the message for after the agent's turn {send_key}"),
            false => format!("Send the message {send_key}"),
        },
        ready,
    });
    let count = buttons.len();
    Row {
        look: Look {
            colors: Colors {
                text: theme.text,
                muted: theme.muted,
                faint: theme.faint,
                accent: theme.accent,
                on_accent: theme.on_accent,
                red: theme.red,
                hover: theme.hover,
                track: theme.border,
            },
            session: cx.entity(),
            id: session.id.clone(),
            who_tip,
            model_tip,
            mode_tip: mode
                .as_ref()
                .map(|mode| format!("{mode} · Choose the permission mode (shift+tab in the terminal goes to the next)"))
                .unwrap_or_default(),
            gauge_tip,
            limits_tip: format!("{} · Usage limits", usage_text.join(" · ")),
            limit_colors,
            who_color: who_color.color(theme.dark),
            mode_color: modes::color(mode.as_deref().unwrap_or_default(), theme),
            switching: session.chat.switch.target.is_some(),
            gauge_color,
            buttons,
        },
        content: Content { attach: !compact, who, mode, limits, gauge, buttons: count },
    }
}

fn shown_name(info: &AgentInfo, model: &str) -> String {
    let entry = info.models.iter().find(|entry| entry.name == model && !entry.detail.is_empty());
    entry.map_or(model, |entry| &entry.detail).to_string()
}

fn ring(part: f32, color: Hsla, track: Hsla, side: Pixels) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let line = f32::from(side) / 7.0;
            let radius = (f32::from(side) - line) / 2.0;
            let center = bounds.center();
            for (part, color) in [(1.0, track), (part, color)] {
                let steps = (part * 48.0).ceil() as usize;
                let mut path = PathBuilder::stroke(px(line));
                for step in 0..=steps {
                    let angle = part * TAU * step as f32 / steps.max(1) as f32 - FRAC_PI_2;
                    let at = point(center.x + px(radius * angle.cos()), center.y + px(radius * angle.sin()));
                    if step == 0 { path.move_to(at) } else { path.line_to(at) }
                }
                if let Some(path) = (steps > 0).then(|| path.build().ok()).flatten() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(side)
}

fn measure(window: &Window) -> impl Fn(&str) -> f32 + use<> {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let font = style.font();
    let text_system = window.text_system().clone();
    move |text| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        f32::from(text_system.shape_line(SharedString::from(text.to_string()), font_size, &[run], None).width).ceil()
    }
}

fn square(window: &Window) -> Pixels {
    (window.line_height() + px(6.0)).round()
}

impl Look {
    fn cell(&self, name: &str, side: Pixels) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!("chat-{name}-{}", self.id)))
            .flex_none()
            .h(side)
            .flex()
            .items_center()
            .whitespace_nowrap()
    }

    fn chip(&self, name: &str, side: Pixels) -> Stateful<Div> {
        let hover = self.colors.hover;
        self.cell(name, side).gap(px(SPACE)).px(px(PADDING)).hover(move |style| style.bg(hover))
    }

    fn icon(&self, name: &str, glyph: &'static str, side: Pixels, size: Pixels) -> Stateful<Div> {
        self.cell(name, side).w(side).justify_center().child(div().text_size(size).child(glyph))
    }

    fn opens(&self, chip: Stateful<Div>, indent: f32, event: fn(Bounds<Pixels>) -> SessionEvent) -> Stateful<Div> {
        let (session, field) = (self.session.clone(), Rc::new(Cell::new(Bounds::default())));
        let seen = field.clone();
        let mark = canvas(move |bounds, _, _| seen.set(bounds), |_, _, _, _| {});
        chip.relative()
            .child(mark.absolute().top_0().bottom_0().right_0().left(px(indent)))
            .on_click(move |_, _, cx| session.update(cx, |_, cx| cx.emit(event(field.get()))))
    }

    fn who(&self, who: &Who, plan: &Plan, side: Pixels) -> AnyElement {
        let theme = self.colors;
        let glyph = div().text_color(self.who_color).child(who.glyph);
        let choose = |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            window.dispatch_action(Box::new(crate::commands::ChooseNucleusAgent), cx)
        };
        let words = |chip: Stateful<Div>| {
            chip.children(plan.name(who).map(|name| div().text_color(theme.text).child(name)))
                .children(plan.effort(who).map(|effort| div().text_color(theme.faint).child(effort.to_string())))
        };
        match &self.model_tip {
            Some(tip) if who.switch => div()
                .flex_none()
                .flex()
                .child(
                    self.chip("agent", side)
                        .pr(px(SPACE / 2.0))
                        .child(glyph)
                        .tooltip(ui::tooltip(self.who_tip.clone()))
                        .on_click(choose),
                )
                .child(
                    self.opens(
                        words(self.chip("model", side).pl(px(SPACE / 2.0))),
                        SPACE / 2.0,
                        SessionEvent::ModelMenu,
                    )
                    .tooltip(ui::tooltip(tip.clone())),
                )
                .into_any_element(),
            Some(tip) => self
                .opens(words(self.chip("model", side).child(glyph)), PADDING, SessionEvent::ModelMenu)
                .tooltip(ui::tooltip(tip.clone()))
                .into_any_element(),
            None => words(self.chip("agent", side).child(glyph))
                .tooltip(ui::tooltip(self.who_tip.clone()))
                .on_click(choose)
                .into_any_element(),
        }
    }

    fn left(&self, content: &Content, plan: &Plan, side: Pixels, size: Pixels) -> Vec<AnyElement> {
        let theme = self.colors;
        let mut left = Vec::new();
        if content.attach && plan.shows(Part::Attach) {
            let session = self.session.clone();
            left.push(
                self.icon("attach", icons::ADD, side, size)
                    .text_color(theme.muted)
                    .hover(move |style| style.bg(theme.hover).text_color(theme.accent))
                    .tooltip(ui::tooltip("Attach files or folders (drop or paste them too)"))
                    .on_click(move |_, _, cx| session.update(cx, |session, cx| session.pick_attachments(cx)))
                    .into_any_element(),
            );
        }
        if let Some(who) = content.who.as_ref().filter(|_| plan.shows(Part::Who)) {
            left.push(self.who(who, plan, side));
        }
        if let Some(mode) = content.mode.as_ref().filter(|_| plan.shows(Part::Mode)) {
            let chip = self
                .chip("mode", side)
                .text_color(self.mode_color)
                .children(plan.shows(Part::ModeName).then(|| mode.clone()))
                .child(match self.switching {
                    true => spinner::spinner().into_any_element(),
                    false => icons::CHEVRON_DOWN.into_any_element(),
                })
                .tooltip(ui::tooltip(self.mode_tip.clone()));
            left.push(self.opens(chip, PADDING, SessionEvent::ModeMenu).into_any_element());
        }
        left
    }

    fn right(&self, content: &Content, plan: &Plan, side: Pixels, size: Pixels) -> Vec<AnyElement> {
        let theme = self.colors;
        let mut right = Vec::new();
        let limits: Vec<Div> = content
            .limits
            .iter()
            .enumerate()
            .filter(|(index, _)| plan.shows(Part::Limit(*index)))
            .map(|(index, (label, percent))| {
                div()
                    .flex()
                    .gap(px(SPACE))
                    .child(div().text_color(theme.muted).child(label.clone()))
                    .child(div().text_color(self.limit_colors[index]).child(format!("{percent}%")))
            })
            .collect();
        if !limits.is_empty() {
            let chip = self
                .chip("limits", side)
                .gap(px(2.0 * PADDING + GAP))
                .children(limits)
                .tooltip(ui::tooltip(self.limits_tip.clone()));
            right.push(self.opens(chip, PADDING, SessionEvent::LimitsMenu).into_any_element());
        }
        if let Some(gauge) = content.gauge.as_ref().filter(|_| plan.shows(Part::Gauge)) {
            let chip = match gauge {
                Gauge::Ring(part) => self
                    .cell("context", side)
                    .w(side)
                    .justify_center()
                    .hover(move |style| style.bg(theme.hover))
                    .child(ring(*part, self.gauge_color, theme.track, (side * 0.54).round())),
                Gauge::Text(text) => {
                    self.chip("context", side).text_color(self.gauge_color).child(spinner::text(text.clone()))
                }
            };
            let chip = chip.tooltip(ui::tooltip(self.gauge_tip.clone()));
            right.push(self.opens(chip, PADDING, SessionEvent::ContextMenu).into_any_element());
        }
        right.extend(self.buttons.iter().map(|button| self.button(button, side, size)));
        right
    }

    fn button(&self, button: &Button, side: Pixels, size: Pixels) -> AnyElement {
        let theme = self.colors;
        let session = self.session.clone();
        let hover = move |style: StyleRefinement| style.bg(theme.hover);
        let cell = |name| self.icon(name, button.glyph, side, size).tooltip(ui::tooltip(button.tip.clone()));
        match button.action {
            Action::Stop => cell("stop")
                .text_color(theme.red)
                .hover(hover)
                .on_click(move |_, _, cx| session.update(cx, |session, _| session.terminal.write(b"\x1b"))),
            Action::SendNow => cell("send-now")
                .text_color(theme.accent)
                .hover(hover)
                .on_click(move |_, _, cx| session.update(cx, |session, cx| session.send_now(cx))),
            Action::Send => cell("send")
                .map(|this| match button.ready {
                    true => this.bg(theme.accent).text_color(theme.on_accent),
                    false => this.bg(theme.hover).text_color(theme.faint),
                })
                .on_click(move |_, _, cx| session.update(cx, |session, cx| session.send_chat(cx))),
        }
        .into_any_element()
    }
}

impl Row {
    fn build(&self, width: Pixels, window: &Window) -> AnyElement {
        let count = self.content.buttons.max(1) as f32;
        let side = square(window).min((width - px(GAP * (count - 1.0))) / count);
        let size = window.text_style().font_size.to_pixels(window.rem_size()) * ICON;
        let plan = self.content.plan(f32::from(width), f32::from(side), measure(window));
        div()
            .w(width)
            .h(side)
            .flex()
            .items_center()
            .gap(px(GAP))
            .children(self.look.left(&self.content, &plan, side, size))
            .child(div().ml_auto().flex().gap(px(GAP)).children(self.look.right(&self.content, &plan, side, size)))
            .into_any_element()
    }
}

impl IntoElement for Row {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Row {
    type RequestLayoutState = ();
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = square(window).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut element = self.build(bounds.size.width, window);
        let available = size(AvailableSpace::Definite(bounds.size.width), AvailableSpace::MinContent);
        element.layout_as_root(available, window, cx);
        element.prepaint_at(bounds.origin, window, cx);
        element
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}
