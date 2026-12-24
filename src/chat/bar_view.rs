use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, Context, Div, Element, ElementId, Entity, GlobalElementId,
    Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId, ParentElement, Pixels, Point, SharedString,
    Size, Stateful, StatefulInteractiveElement, Style, Styled, TextRun, Window, div, px, relative, size,
};
use nucli_core::chips::{level, level_from, tokens};

use super::bar::{Content, PADDING, Plan, SPACE};
use super::profile_glyph;
use crate::session::{Session, SessionEvent};
use crate::settings::ChatSend;
use crate::statusbar::Chip;
use crate::theme::Theme;
use crate::{icons, spinner, ui};

const LINE_GAP: f32 = 4.0;

struct Tips {
    agent: String,
    model: String,
    mode: String,
    limits: String,
    send: String,
    now: String,
}

#[derive(Clone, Copy)]
struct Colors {
    text: Hsla,
    muted: Hsla,
    accent: Hsla,
    on_accent: Hsla,
    red: Hsla,
    hover: Hsla,
    border: Hsla,
}

struct Look {
    colors: Colors,
    session: Entity<Session>,
    id: String,
    tips: Tips,
    agent_color: Hsla,
    mode_color: Hsla,
    context_color: Hsla,
    limit_colors: Vec<Hsla>,
    compacting: bool,
    stop: bool,
    now: bool,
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
    let agent = session.agent_label().map(String::from).filter(|_| session.nucleus && !compact).map(|profile| {
        let (glyph, color) = profile_glyph(session, cx);
        (glyph, color.color(theme.dark), profile)
    });
    let model =
        info.filter(|_| Chip::Model.shown(cx)).and_then(|info| Some((info.model.clone()?, info.effort.clone())));
    let compacting = info.is_some_and(|info| info.compacting);
    let mut context_color = theme.muted;
    let context = info.filter(|_| Chip::Context.shown(cx)).and_then(|info| {
        let value = match (info.tokens, info.window.filter(|window| *window > 0)) {
            (Some(used), Some(window)) => {
                let percent = used * 100 / window;
                context_color = level(percent, theme);
                Some(format!("{percent}%"))
            }
            (Some(used), None) => Some(tokens(used)),
            (None, _) => None,
        };
        match info.compacting {
            true => Some(
                [Some(format!("{} compacting", spinner::MARK)), value]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            false => value,
        }
    });
    let limits: Vec<(String, u64)> = info
        .filter(|_| Chip::Usage.shown(cx))
        .map(|info| info.limits.iter().map(|limit| (limit.label(), limit.current())).collect())
        .unwrap_or_default();
    let high = crate::settings::get(cx).limits.high();
    let limit_colors = limits.iter().map(|(_, percent)| level_from(*percent, high, theme)).collect();
    let stop = !compact && working && session.chat.limit_wait.is_none() && session.subagent.is_none();
    let primary = if cfg!(target_os = "macos") { icons::KEY_CMD } else { "ctrl " };
    let shift = if cfg!(target_os = "macos") { icons::KEY_SHIFT } else { "shift " };
    let enter = icons::KEY_ENTER;
    let (send_key, now_key) = match session.chat_settings(cx).send {
        ChatSend::Enter => (enter.to_string(), format!("{primary}{enter}")),
        ChatSend::ModifierEnter => (format!("{primary}{enter}"), format!("{primary}{shift}{enter}")),
    };
    let mut buttons = Vec::new();
    if stop {
        buttons.push((icons::STOP, String::new()));
    }
    if now {
        buttons.push((icons::SEND_NOW, "send now".to_string()));
    }
    let send = if working && session.subagent.is_none() { "queue" } else { "send" };
    buttons.push((icons::SEND, send.to_string()));
    let tips = Tips {
        agent: agent
            .as_ref()
            .map(|(_, _, name)| format!("{name} · Switch the agent that runs the Nucleus"))
            .unwrap_or_default(),
        model: model
            .as_ref()
            .map(|(name, effort)| {
                let full = [Some(name.as_str()), effort.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
                format!("{full} · Switch the model or the effort")
            })
            .unwrap_or_default(),
        mode: mode
            .as_ref()
            .map(|mode| format!("{mode} · Next permission mode (shift+tab in the terminal)"))
            .unwrap_or_default(),
        limits: format!(
            "{} · Usage limits",
            limits.iter().map(|(label, percent)| format!("{label} {percent}%")).collect::<Vec<_>>().join(" ")
        ),
        send: match working {
            true => format!("Queue the message for after the agent's turn {send_key}"),
            false => format!("Send the message {send_key}"),
        },
        now: format!("Send now instead of after the agent's turn {now_key}"),
    };
    let mode_color = match mode.as_deref() {
        Some("plan mode") => theme.blue,
        Some("accept edits") => theme.yellow,
        Some("bypass permissions") => theme.red,
        Some("auto mode") => theme.green,
        _ => theme.muted,
    };
    Row {
        look: Look {
            colors: Colors {
                text: theme.text,
                muted: theme.muted,
                accent: theme.accent,
                on_accent: theme.on_accent,
                red: theme.red,
                hover: theme.hover,
                border: theme.border,
            },
            session: cx.entity(),
            id: session.id.clone(),
            tips,
            agent_color: agent.as_ref().map_or(theme.muted, |(_, color, _)| *color),
            mode_color,
            context_color,
            limit_colors,
            compacting,
            stop,
            now,
            ready,
        },
        content: Content {
            attach: !compact,
            mode,
            agent: agent.map(|(glyph, _, name)| (glyph, name)),
            model,
            context,
            limits,
            buttons,
        },
    }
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

impl Look {
    fn chip(&self, name: &str) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!("chat-{name}-{}", self.id)))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SPACE))
            .px(px(PADDING / 2.0))
            .whitespace_nowrap()
    }

    fn menu(&self, name: &str, tip: &str, event: fn(Point<Pixels>) -> SessionEvent) -> Stateful<Div> {
        let session = self.session.clone();
        let hover = self.colors.hover;
        self.chip(name).hover(move |style| style.bg(hover)).tooltip(ui::tooltip(tip.to_string())).on_click(
            move |click: &ClickEvent, _, cx| {
                session.update(cx, |_, cx| cx.emit(event(click.position())));
            },
        )
    }

    fn left(&self, content: &Content, plan: &Plan) -> Vec<AnyElement> {
        let theme = self.colors;
        let (hover, accent) = (theme.hover, theme.accent);
        let session = &self.session;
        let mut left = Vec::new();
        if content.attach {
            let session = session.clone();
            left.push(
                div()
                    .id(SharedString::from(format!("chat-attach-{}", self.id)))
                    .flex_none()
                    .px(px(PADDING / 2.0))
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.text)
                    .hover(move |style| style.bg(hover).text_color(accent))
                    .child("+")
                    .tooltip(ui::tooltip("Attach files or folders (drop or paste them too)"))
                    .on_click(move |_, _, cx| session.update(cx, |session, cx| session.pick_attachments(cx)))
                    .into_any_element(),
            );
        }
        if content.mode.is_some() {
            let session = self.session.clone();
            left.push(
                self.chip("mode")
                    .text_color(self.mode_color)
                    .hover(move |style| style.bg(hover))
                    .child(icons::CHEVRON_RIGHT)
                    .children(plan.mode.clone())
                    .tooltip(ui::tooltip(self.tips.mode.clone()))
                    .on_click(move |_, _, cx| session.update(cx, |session, _| session.terminal.write(b"\x1b[Z")))
                    .into_any_element(),
            );
        }
        if let Some((glyph, _)) = &content.agent {
            left.push(
                self.chip("agent")
                    .text_color(theme.muted)
                    .hover(move |style| style.bg(hover).text_color(accent))
                    .child(div().text_color(self.agent_color).child(*glyph))
                    .children(plan.agent.clone())
                    .tooltip(ui::tooltip(self.tips.agent.clone()))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::commands::ChooseNucleusAgent), cx))
                    .into_any_element(),
            );
        }
        if let Some((_, effort)) = &content.model {
            left.push(
                self.menu("model", &self.tips.model, SessionEvent::ModelMenu)
                    .child(icons::MODEL)
                    .children(plan.model.clone().map(|name| div().text_color(theme.muted).child(name)))
                    .children(effort.clone().filter(|_| plan.model.is_some() && plan.effort))
                    .into_any_element(),
            );
        }
        if let Some(value) = &content.context {
            left.push(
                self.menu("context", "Context details", SessionEvent::ContextMenu)
                    .child(icons::GAUGE)
                    .when(plan.context, |this| {
                        let color = if self.compacting { theme.accent } else { self.context_color };
                        this.child(div().text_color(color).child(spinner::text(value.clone())))
                    })
                    .into_any_element(),
            );
        }
        if !content.limits.is_empty() {
            left.push(
                self.menu("limits", &self.tips.limits, SessionEvent::LimitsMenu)
                    .child(icons::LIMITS)
                    .children(plan.limits.iter().flat_map(|&index| {
                        let (label, percent) = &content.limits[index];
                        [
                            div().text_color(theme.muted).child(label.clone()),
                            div().text_color(self.limit_colors[index]).child(format!("{percent}%")),
                        ]
                    }))
                    .into_any_element(),
            );
        }
        left
    }

    fn buttons(&self, content: &Content, plan: &Plan) -> Vec<AnyElement> {
        let theme = self.colors;
        let hover = theme.hover;
        content
            .buttons
            .iter()
            .zip(&plan.labels)
            .enumerate()
            .map(|(index, ((glyph, label), shown))| {
                let text = match *shown && !label.is_empty() {
                    true => format!("{glyph} {label}"),
                    false => glyph.to_string(),
                };
                let session = self.session.clone();
                if self.stop && index == 0 {
                    self.chip("stop")
                        .text_color(theme.red)
                        .hover(move |style| style.bg(hover))
                        .child(text)
                        .tooltip(ui::tooltip(format!("Interrupt the agent {}", icons::KEY_ESC)))
                        .on_click(move |_, _, cx| session.update(cx, |session, _| session.terminal.write(b"\x1b")))
                } else if self.now && index + 2 == content.buttons.len() {
                    self.chip("send-now")
                        .text_color(theme.accent)
                        .hover(move |style| style.bg(hover))
                        .child(text)
                        .tooltip(ui::tooltip(self.tips.now.clone()))
                        .on_click(move |_, _, cx| session.update(cx, |session, cx| session.send_now(cx)))
                } else {
                    self.chip("send")
                        .when(self.ready, |this| this.bg(theme.accent).text_color(theme.on_accent))
                        .child(text)
                        .tooltip(ui::tooltip(self.tips.send.clone()))
                        .on_click(move |_, _, cx| session.update(cx, |session, cx| session.send_chat(cx)))
                }
                .into_any_element()
            })
            .collect()
    }
}

impl Row {
    fn build(&self, plan: &Plan, width: Pixels, height: Pixels) -> AnyElement {
        let left = self.look.left(&self.content, plan);
        let buttons = self.look.buttons(&self.content, plan);
        let line = || div().flex().items_center().gap_x(px(plan.gap)).gap_y(px(LINE_GAP)).min_h(height);
        match plan.wrapped {
            false => line()
                .w(width)
                .children(left)
                .child(div().ml_auto().flex().gap_x(px(plan.gap)).children(buttons))
                .into_any_element(),
            true => div()
                .w(width)
                .flex()
                .flex_col()
                .gap(px(LINE_GAP))
                .when(!left.is_empty(), |this| this.child(line().flex_wrap().children(left)))
                .child(line().flex_wrap().justify_end().children(buttons))
                .into_any_element(),
        }
    }
}

fn row_height(window: &Window) -> Pixels {
    window.line_height() + px(2.0)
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
        _: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let height = row_height(window);
        let content = self.content.clone();
        let measure = measure(window);
        let layout = window.request_measured_layout(style, move |known, available, _, _| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let lines = width.map_or(1, |width| content.plan(f32::from(width), &measure).lines);
            Size { width: width.unwrap_or_default(), height: height * lines as f32 + px(LINE_GAP) * (lines - 1) as f32 }
        });
        (layout, ())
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
        let plan = self.content.plan(f32::from(bounds.size.width), measure(window));
        let mut element = self.build(&plan, bounds.size.width, row_height(window));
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
