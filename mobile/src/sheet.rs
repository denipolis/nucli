use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnimationExt, AnyElement, ClipboardItem, Context, Div, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, ScrollEvent, ScrollSource, SharedString, StatefulInteractiveElement, Styled, TouchPhase,
    Window, canvas, div, px, relative,
};
use nucli_core::icons;
use nucli_core::spinner;
use nucli_core::theme::{ItemColor, Theme};
use nucli_core::uplink::protocol::RemoteLauncher;

use crate::home::{Home, Screen};
use crate::message_menu::React;
use crate::{haptic, prefs, ui};

const CLOSING: Duration = Duration::from_millis(200);
const PULL: f32 = 90.0;
const FLICKED: f32 = 12.0;
const FLICK: f32 = 8.0;
const DIM: f32 = 0.7;

thread_local! {
    static HEIGHT: Cell<Pixels> = const { Cell::new(px(0.0)) };
}

pub type Run = Rc<dyn Fn(&mut Home, &mut Window, &mut Context<Home>)>;
pub type Answer = Rc<dyn Fn(String, &mut Home, &mut Window, &mut Context<Home>)>;
pub type Paint = Rc<dyn Fn(Option<ItemColor>, &mut Home, &mut Window, &mut Context<Home>)>;

pub enum Item {
    Action { label: String, danger: bool, run: Run },
    Header(String),
    Note(String),
    Colors { current: Option<ItemColor>, run: Paint },
    Reactions { current: Option<&'static str>, run: React },
}

pub enum Sheet {
    Menu { title: String, items: Vec<Item> },
    Confirm { title: String, detail: String, button: String, safe: bool, run: Run },
    Ask { title: String, run: Answer },
    Emoji { run: React },
    Read,
    Places,
    Usage,
    Create,
}

pub struct Gone {
    sheet: Sheet,
    from: f32,
    start: Instant,
}

pub fn action(label: impl Into<String>, run: impl Fn(&mut Home, &mut Window, &mut Context<Home>) + 'static) -> Item {
    Item::Action { label: label.into(), danger: false, run: Rc::new(run) }
}

pub fn copy(label: &str, text: impl Into<String>) -> Item {
    let text = text.into();
    action(label, move |home, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        home.say("Copied");
    })
}

pub fn ask(
    label: &str,
    title: impl Into<String>,
    value: impl Into<String>,
    run: impl Fn(String, &mut Home, &mut Window, &mut Context<Home>) + 'static,
) -> Item {
    let (title, value, run): (String, String, Answer) = (title.into(), value.into(), Rc::new(run));
    action(format!("{label}…"), move |home, window, cx| {
        home.ask(title.clone(), value.clone(), run.clone(), window, cx)
    })
}

pub fn confirm(
    label: &str,
    title: impl Into<String>,
    detail: impl Into<String>,
    button: &str,
    run: impl Fn(&mut Home, &mut Window, &mut Context<Home>) + 'static,
) -> Item {
    Item::Action { label: format!("{label}…"), danger: true, run: ask_first(title, detail, button, run) }
}

pub fn ask_first(
    title: impl Into<String>,
    detail: impl Into<String>,
    button: &str,
    run: impl Fn(&mut Home, &mut Window, &mut Context<Home>) + 'static,
) -> Run {
    let (title, detail, button, run): (String, String, String, Run) =
        (title.into(), detail.into(), button.into(), Rc::new(run));
    Rc::new(move |home, _, cx| {
        let (title, detail, button, run) = (title.clone(), detail.clone(), button.clone(), run.clone());
        home.show(Sheet::Confirm { title, detail, button, safe: false, run }, cx);
    })
}

impl Home {
    pub fn show(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.present(sheet);
        cx.notify();
    }

    pub fn present(&mut self, sheet: Sheet) {
        haptic::press();
        self.review_sheet = None;
        self.gone = None;
        self.pulled = 0.0;
        self.let_go = None;
        self.moves += 1;
        self.sheet = Some(sheet);
    }

    pub fn dismiss(&mut self) {
        let Some(sheet) = self.sheet.take() else { return };
        self.review_sheet = None;
        self.gone = (!ui::reduced_motion()).then(|| Gone { sheet, from: self.pulled, start: Instant::now() });
        self.pulled = 0.0;
    }

    pub fn show_create(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        let current = match &self.screen {
            Screen::Project { project, .. } => Some(project.clone()),
            _ => None,
        };
        self.start_in = project.or(current).or(self.start_in.take());
        self.show(Sheet::Create, cx);
    }

    pub fn ask(&mut self, title: String, value: String, run: Answer, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |field, cx| {
            field.wrap = false;
            field.placeholder = "";
            field.set(value, cx)
        });
        self.show(Sheet::Ask { title, run }, cx);
        ui::type_into(&self.input.focus_handle(cx), window, cx);
    }

    pub fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Sheet::Ask { run, .. }) = &self.sheet else { return };
        let run = run.clone();
        self.dismiss();
        let text = self.input.read(cx).value().trim().to_string();
        window.blur(cx);
        if !text.is_empty() {
            run(text, self, window, cx);
        }
        cx.notify();
    }

    fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss();
        window.blur(cx);
        cx.notify();
    }

    fn pull(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.source != ScrollSource::Touch {
            return;
        }
        let by = f32::from(event.delta.pixel_delta(px(1.0)).y);
        self.let_go = None;
        self.pulled = (self.pulled + by).max(0.0);
        if event.touch_phase == TouchPhase::Moved {
            self.pull_speed = by;
        }
        if matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) && self.pulled > 0.0 {
            ui::end_scroll();
            let flicked = self.pulled > FLICKED && self.pull_speed > FLICK;
            if event.touch_phase == TouchPhase::Ended && (self.pulled > PULL || flicked) {
                return self.close_sheet(window, cx);
            }
            self.let_go = Some((std::mem::take(&mut self.pulled), Instant::now()));
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn sheet_layer(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.gone.as_ref().is_some_and(|gone| gone.start.elapsed() >= CLOSING) {
            self.gone = None;
        }
        let dim = theme.background;
        let bottom = window.insets().effective().bottom;
        if let Some(gone) = &self.gone {
            window.request_animation_frame();
            let time = gpui::ease_in_out(gone.start.elapsed().as_secs_f32() / CLOSING.as_secs_f32());
            let top = px(gone.from) + (HEIGHT.get() - px(gone.from)) * time;
            let panel = self.panel(&gone.sheet, bottom, theme, cx).relative().top(top);
            let layer = div().absolute().inset_0().flex().flex_col().justify_end().overflow_hidden();
            return Some(layer.bg(dim.opacity(DIM * (1.0 - time))).child(panel).into_any_element());
        }
        let sheet = self.sheet.as_ref()?;
        let gliding = self.let_go.filter(|(_, since)| since.elapsed() < CLOSING);
        let pulled = gliding.map_or(self.pulled, |(from, since)| {
            window.request_animation_frame();
            from * (1.0 - gpui::ease_in_out(since.elapsed().as_secs_f32() / CLOSING.as_secs_f32()))
        });
        let pulled = px(pulled);
        let far = window.viewport_size().height;
        let panel = self.panel(sheet, bottom, theme, cx).occlude().track_focus(&self.sheet_focus);
        let panel = panel.on_scroll(cx.listener(|home, event, window, cx| home.pull(event, window, cx)));
        let panel = panel.with_animation(("sheet", self.moves), ui::motion(), move |this, delta| {
            let height = if delta == 0.0 { far } else { HEIGHT.get() };
            this.relative().top(height * (1.0 - delta) + pulled)
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .occlude()
                .overflow_hidden()
                .on_scroll(cx.listener(|home, event, window, cx| home.pull(event, window, cx)))
                .child(spinner::cover())
                .child(
                    div()
                        .id("sheet-backdrop")
                        .absolute()
                        .inset_0()
                        .on_click(cx.listener(|home, _, window, cx| home.close_sheet(window, cx)))
                        .with_animation(("sheet-dim", self.moves), ui::motion(), move |this, delta| {
                            this.bg(dim.opacity(DIM * delta))
                        }),
                )
                .child(div().flex_1().min_h(px(48.0)))
                .child(panel)
                .into_any_element(),
        )
    }

    fn panel(&self, sheet: &Sheet, bottom: Pixels, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (title, body) = match sheet {
            Sheet::Menu { title, items } => (title.clone(), self.items(items, theme, cx)),
            Sheet::Places => ("Workspaces".into(), self.places_view(theme, cx)),
            Sheet::Usage => ("Usage limits".into(), self.usage_view(theme, cx)),
            Sheet::Create => ("New tab".into(), self.create_view(theme, cx)),
            Sheet::Emoji { run } => ("React".into(), self.emoji_view(run, theme, cx)),
            Sheet::Read => ("Select text".into(), self.read_view(theme)),
            Sheet::Confirm { title, detail, button, safe, run } => {
                let run = run.clone();
                let sure = ui::primary("sheet-confirm", "", button.clone(), theme)
                    .flex_1()
                    .when(!safe, |button| button.bg(theme.red).text_color(theme.background))
                    .on_click(cx.listener(move |home, _, window, cx| {
                        home.dismiss();
                        run(home, window, cx);
                        cx.notify();
                    }));
                let cancel = ui::secondary("sheet-cancel", "", "Cancel", theme)
                    .flex_1()
                    .on_click(cx.listener(|home, _, window, cx| home.close_sheet(window, cx)));
                let buttons = div().flex().gap(px(8.0)).p(px(12.0)).child(cancel).child(sure);
                let detail = div().px(px(16.0)).py(px(8.0)).text_color(theme.muted).child(detail.clone());
                (title.clone(), div().flex().flex_col().child(detail).child(buttons))
            }
            Sheet::Ask { title, .. } => {
                let done = ui::primary("sheet-ok", icons::CHECK, "Done", theme)
                    .on_click(cx.listener(|home, _, window, cx| home.answer(window, cx)));
                let field = div().px(px(4.0)).child(self.input.clone());
                (title.clone(), div().flex().flex_col().gap(px(12.0)).p(px(12.0)).child(field).child(done))
            }
        };
        div()
            .flex()
            .flex_col()
            .max_h(relative(0.86))
            .bg(theme.background)
            .border_t_1()
            .border_color(theme.border)
            .pb(bottom)
            .child(canvas(|bounds, _, _| HEIGHT.set(bounds.size.height), |_, _, _, _| {}).absolute().inset_0())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().mt(px(8.0)).w(px(36.0)).h(px(4.0)).bg(theme.border))
                    .child(
                        div()
                            .w_full()
                            .px(px(16.0))
                            .pt(px(8.0))
                            .pb(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .line_clamp(3)
                            .child(title),
                    ),
            )
            .child(div().id("sheet").min_h_0().overflow_y_scroll().child(body))
    }

    fn create_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut view = div().flex().flex_col();
        let place = match &self.screen {
            Screen::Project { key, project } => {
                let online = self.link.read(cx).online.get(key);
                let found = online.and_then(|online| online.catalog.projects.iter().find(|item| item.path == *project));
                found.map(|project| (*key, project.workspace.clone()))
            }
            _ => self.here(cx),
        };
        let Some((key, workspace)) = place else { return view };
        let Some(online) = self.link.read(cx).online.get(&key) else { return view };
        let catalog = online.catalog.clone();
        let projects: Vec<_> = catalog
            .projects
            .iter()
            .filter(|project| project.workspace == workspace && !project.name.is_empty())
            .cloned()
            .collect();
        let known = |path: &String| path.is_empty() || projects.iter().any(|project| project.path == *path);
        let first = || projects.first().map(|project| project.path.clone());
        let chosen = self.start_in.clone().filter(known).or_else(first).unwrap_or_default();
        let mut chips =
            div().id("start-in").flex().flex_none().gap(px(2.0)).px(px(8.0)).py(px(7.0)).overflow_x_scroll();
        let places = projects.iter().map(|project| (project.path.clone(), project.name.clone()));
        for (path, name) in places.chain([(String::new(), "No project".to_string())]) {
            let on = path == chosen;
            chips = chips.child(ui::segment(SharedString::from(format!("in:{path}")), name, 0, on, theme).on_click(
                cx.listener(move |home, _, _, cx| {
                    haptic::select();
                    home.start_in = Some(path.clone());
                    cx.notify();
                }),
            ));
        }
        view = view.child(chips.border_b_1().border_color(theme.border));
        let prefs = prefs::get(cx);
        let last = [prefs.agent.clone(), prefs.shell.clone()];
        let mut launchers: Vec<RemoteLauncher> = catalog.launchers(&workspace).cloned().collect();
        launchers.sort_by_key(|launcher| (!launcher.agent, !last.contains(&launcher.name)));
        for launcher in launchers {
            let (glyph, color) = if launcher.agent {
                let (glyph, color) = icons::agent(&launcher.command);
                (glyph, color.color(theme.dark))
            } else {
                (icons::TERMINAL, theme.muted)
            };
            let (project, space, name) = (chosen.clone(), workspace.clone(), launcher.name.clone());
            let agent = launcher.agent;
            view = view.child(
                ui::row(SharedString::from(format!("launch:{name}")), theme)
                    .child(ui::mark(glyph, color))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .when(last.contains(&name), |this| {
                        this.child(div().flex_none().text_size(ui::small()).text_color(theme.faint).child("last used"))
                    })
                    .on_click(cx.listener(move |home, _, _, cx| {
                        home.dismiss();
                        home.launch(key, &project, &space, &name, agent, cx);
                        cx.notify();
                    })),
            );
        }
        view
    }

    fn items(&self, items: &[Item], theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col();
        for (index, item) in items.iter().enumerate() {
            list = match item {
                Item::Header(text) => list.child(ui::section(text.clone(), theme)),
                Item::Note(text) => list.child(
                    div().px(px(16.0)).pt(px(10.0)).text_size(ui::small()).text_color(theme.muted).child(text.clone()),
                ),
                Item::Reactions { current, run } => list.child(self.reactions_row(*current, run, theme, cx)),
                Item::Action { label, danger, run } => {
                    let run = run.clone();
                    list.child(
                        ui::row(SharedString::from(format!("sheet-item-{index}")), theme)
                            .when(*danger, |this| this.text_color(theme.red))
                            .child(label.clone())
                            .on_click(cx.listener(move |home, _, window, cx| {
                                home.dismiss();
                                window.blur(cx);
                                run(home, window, cx);
                                cx.notify();
                            })),
                    )
                }
                Item::Colors { current, run } => {
                    let mut row = div().flex().flex_wrap().gap(px(8.0)).px(px(16.0)).py(px(12.0));
                    let choices = std::iter::once(None).chain(ItemColor::ALL.into_iter().map(Some));
                    for (choice, color) in choices.enumerate() {
                        let run = run.clone();
                        let on = *current == color;
                        row = row.child(
                            div()
                                .id(SharedString::from(format!("sheet-color-{choice}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(40.0))
                                .border_1()
                                .border_color(if on { theme.text } else { theme.border })
                                .when_some(color, |this, color| this.bg(color.color(theme.dark)))
                                .when(color.is_none(), |this| this.text_color(theme.faint).child("×"))
                                .on_click(cx.listener(move |home, _, window, cx| {
                                    home.dismiss();
                                    run(color, home, window, cx);
                                    cx.notify();
                                })),
                        );
                    }
                    list.child(row.border_b_1().border_color(theme.border))
                }
            };
        }
        list
    }
}
