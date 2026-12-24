use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, relative,
};
use serde_json::Value;

use super::{Slot, environment, pick_path};
use crate::agent_kind::Start;
use crate::agents::{AgentProfile, CacheTime, Part, StartField, command_name};
use crate::palette::{Item, Palette};
use crate::settings::Feature;
use crate::settings_list::Page;
use crate::settings_view::models::{self, Picker};
use crate::settings_view::row::{self, Grid, Line, Press, Row, Sheet, act, icon, link, segments, switch};
use crate::settings_view::{Blank, edit_field, field, nucleus, open_page};
use crate::theme::ItemColor;
use crate::window::WorkspaceView;
use crate::{agent_list, icons, limit, paths, programs, settings, ui, usage_board};

const UNCHECKED: [&str; 3] = ["bypassPermissions", "skip", "yolo"];

fn short_cache(cx: &App) -> Option<bool> {
    settings::get(cx).nucleus.features.get(&Feature::ShortCache).copied()
}

struct Details<'a> {
    agent: &'a AgentProfile,
    slot: &'a Slot,
}

fn write(slot: &Slot, key: &str, value: Value, cx: &mut App) {
    agent_list::change(&slot.name(), key, value, cx);
}

pub fn details(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    (agent, slot): (&AgentProfile, &Slot),
    width: f32,
    narrow: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let char = sheet.grid.char;
    let margin = if narrow { 10.0 } else { 16.0 };
    let inner = (width - margin * 2.0).min(char * 110.0);
    let columns = inner / char;
    let name = (columns * 0.3).clamp(14.0, 20.0);
    sheet.grid = Grid { name: char * name, field: char * (columns - name - 10.0).clamp(16.0, 44.0), ..sheet.grid };
    sheet.grid.notes = false;
    let header = header(view, sheet, agent, slot, narrow, window, cx);
    let page = Details { agent, slot };
    page.start(view, sheet, window, cx);
    page.account(view, sheet, window, cx);
    environment::rows(view, sheet, agent, slot, window, cx);
    page.look(view, sheet, cx);
    page.nucleus(view, sheet, cx);
    let body = std::mem::take(&mut sheet.body);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(div().flex_none().px(px(margin)).pt(px(8.0)).child(header))
        .child(div().id("agent-details").flex_1().min_h_0().overflow_y_scroll().track_scroll(&sheet.scroll).child(
            div().flex().flex_col().w(px(inner)).mx(px(margin)).pb(px(20.0)).child(sheet.lane.mark()).children(body),
        ))
        .child(footer(sheet, agent, margin))
        .into_any_element()
}

fn header(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    agent: &AgentProfile,
    slot: &Slot,
    narrow: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = sheet.theme.clone();
    let grid = sheet.grid;
    let row = SharedString::from(super::FIRST);
    let selected = sheet.selected.as_ref() == Some(&row);
    let id = slot.field("name");
    let blank = Blank { row: &row, id: id.clone(), text: agent.name.clone(), placeholder: "Name", multiline: false };
    let save = {
        let slot = slot.clone();
        move |text: String, cx: &mut App| {
            let from = slot.name();
            if agent_list::rename(&from, &text, cx) {
                *slot.name.borrow_mut() = text.trim().into();
            }
        }
    };
    let input = field(view, sheet, blank, save, window, cx);
    let typed = input.as_ref().map(|input| input.read(cx).text.clone()).unwrap_or_default();
    let error = agent_list::name_error(&settings::get(cx).agents, &agent.name, &typed);
    sheet.lines.push(Line {
        id: row,
        act: act(move |press, view, window, cx| {
            if press == Press::Open {
                edit_field(view, None, &id, window, cx);
            }
        }),
        reset: None,
    });
    let (glyph, color) = agent.icon();
    let program = programs::of(&agent.executable, cx);
    let kind = agent.kind().map_or_else(|| command_name(&agent.executable), |kind| kind.display_name().to_string());
    let version = program.and_then(|program| program.version.clone()).unwrap_or_default();
    let state = match program.map(|program| program.path.is_some()) {
        Some(true) => Some((icons::CHECK, theme.green)),
        Some(false) => Some((icons::WARNING, theme.orange)),
        None => None,
    };
    let hidden = settings::get(cx).hides(&agent.name);
    let default = super::is_default(&agent.name, cx) && !hidden;
    type Run = fn(&mut WorkspaceView, &str, &mut Window, &mut Context<WorkspaceView>);
    let button = |id: &'static str, glyph: &'static str, tip: &'static str, on: bool, run: Run| {
        let name = agent.name.clone();
        icon(id, glyph, tip, &theme)
            .px(px(if narrow { 5.0 } else { 7.0 }))
            .when(on, |this| this.text_color(theme.accent))
            .on_click(cx.listener(move |view, _, window, cx| {
                run(view, &name, window, cx);
                cx.notify();
            }))
    };
    let star = if default { "New agent starts this one. Click to use the last used agent" } else { "Make default" };
    let off = if hidden { "Turn on: offer it in pickers again" } else { "Turn off: keep it, but out of pickers" };
    let line = div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(grid.row() + 6.0))
        .when(selected, |this| this.bg(theme.selection))
        .when(narrow, |this| {
            this.child(icon("agents-back", icons::ARROW_LEFT, "All agents", &theme).on_click(cx.listener(
                |view, _, window, cx| {
                    if let Some(page) = &mut view.settings {
                        page.agents.open = false;
                        page.selected = None;
                        super::focus(page, window, cx);
                    }
                    cx.notify();
                },
            )))
        })
        .child(
            div()
                .flex_none()
                .when(!narrow, |this| this.pl(px(12.0)))
                .text_size(px(grid.line))
                .line_height(px(grid.line * 1.3))
                .text_color(color.color(theme.dark))
                .child(glyph),
        )
        .children(input.map(|input| {
            row::field(&input, grid.char * if narrow { 18.0 } else { 24.0 }, false, &theme)
                .flex_shrink(1.0)
                .when(error.is_some(), |this| this.border_color(theme.red))
        }))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.0))
                .text_color(theme.muted)
                .child(div().min_w_0().truncate().child(format!("{kind} {version}")))
                .children(state.map(|(glyph, color)| div().flex_none().text_color(color).child(glyph))),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .when(!hidden, |this| {
                    let glyph = if default { icons::STAR } else { icons::STAR_OUTLINE };
                    this.child(button("agent-start", icons::PLAY, "Start a tab with it", false, super::start)).child(
                        button("agent-default", glyph, star, default, |_, name, _, cx| super::toggle_default(name, cx)),
                    )
                })
                .child(button("agent-copy", icons::COPY, "Duplicate, for another account", false, super::duplicate))
                .child(button("agent-off", icons::OFF, off, hidden, |_, name, _, cx| super::toggle_offered(name, cx)))
                .child(button("agent-remove", icons::TRASH, "Remove", false, super::remove)),
        );
    let note = match (error, hidden) {
        (Some(error), _) => Some((error, theme.red)),
        (None, true) => Some(("Off: not offered in pickers. Its open and saved tabs stay", theme.faint)),
        _ => None,
    };
    div()
        .child(line)
        .children(note.map(|(note, color)| div().pl(px(12.0)).text_color(color).child(note)))
        .into_any_element()
}

fn footer(sheet: &Sheet, agent: &AgentProfile, margin: f32) -> AnyElement {
    let theme = &sheet.theme;
    let parts = agent.shown_command();
    let secret = parts.iter().any(|(part, _)| *part == Part::Secret);
    let copied = agent.copied_command();
    let tip = if secret { "Copy without the hidden values" } else { "Copy" };
    let words = parts.into_iter().flat_map(|(part, text)| {
        let color = match part {
            Part::Program => theme.text,
            Part::More => theme.muted,
            Part::Variable | Part::Secret => theme.faint,
        };
        text.split_inclusive(' ')
            .map(|word| div().text_color(color).child(word.trim_end().to_string()))
            .collect::<Vec<_>>()
    });
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(10.0))
        .px(px(margin + 12.0))
        .py(px(7.0))
        .bg(theme.surface)
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .id("agent-command")
                .flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap_x(px(sheet.grid.char))
                .max_h(px(sheet.grid.line * 5.0))
                .overflow_y_scroll()
                .child(div().text_color(theme.accent).child(icons::CHEVRON_RIGHT))
                .children(words)
                .tooltip(ui::tooltip(
                    "What a new tab runs. Nucli adds the conversation and what its chat and the Nucleus need at the end",
                )),
        )
        .child(
            icon("agent-command-copy", icons::COPY, tip, theme)
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
        )
        .into_any_element()
}

fn remark(row: Row, text: impl Into<SharedString>, color: Hsla, grid: Grid) -> Row {
    row.block(div().mt(px(-4.0)).pl(px(grid.name - 12.0)).text_color(color).child(text.into()))
}

fn opens(picker: Picker) -> Option<row::Act> {
    let open = picker.opener();
    act(move |press, view, window, cx| {
        if press == Press::Open {
            open(view, window, cx);
        }
    })
}

type Choice = (String, Value);

fn choose(
    view: &mut WorkspaceView,
    (row, title, notes): (&'static str, &str, &[&'static str]),
    choices: &[Choice],
    current: &Value,
    store: impl Fn(Value, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let initial = choices.iter().position(|(_, value)| value == current).unwrap_or(0);
    let items = choices
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, (label, value))| {
            let store = store.clone();
            let mut item = Item::new(label, move |_, _, cx| store(value.clone(), cx));
            item.subtitle = notes.get(index).copied().unwrap_or_default().into();
            item.glyph(if index == initial { icons::CHECK } else { "" }, None)
        })
        .collect();
    let spot = view.settings.as_ref().and_then(|page| page.spots.borrow().get(row).copied()).unwrap_or_default();
    let below = point(spot.left(), spot.bottom() + px(2.0));
    let columns = if notes.is_empty() { 26.0 } else { 36.0 };
    let width = f32::from(spot.size.width).max(settings::within(window, cx).ui_font_size() * columns);
    let palette = cx.new(|cx| Palette::new(title, "type to filter", items, initial, cx).dropdown(below, width));
    view.show_palette(palette, window, cx);
}

impl Details<'_> {
    fn text(
        &self,
        view: &mut WorkspaceView,
        sheet: &mut Sheet,
        (row, key, name): (&'static str, &'static str, &'static str),
        (text, placeholder, beside): (&str, &str, Option<AnyElement>),
        window: &mut Window,
        cx: &mut Context<WorkspaceView>,
    ) -> Row {
        let theme = sheet.theme.clone();
        let id = self.slot.field(key);
        let row_id = SharedString::from(row);
        let blank = Blank { row: &row_id, id: id.clone(), text: text.into(), placeholder, multiline: false };
        let save = {
            let slot = self.slot.clone();
            move |text: String, cx: &mut App| write(&slot, key, text.trim().into(), cx)
        };
        let control = field(view, sheet, blank, save, window, cx).map(|input| {
            row::frame(sheet.grid.field, &theme)
                .flex()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(input))
                .children(beside)
        });
        Row::new(row, name, div().children(control)).act(act(move |press, view, window, cx| {
            if press == Press::Open {
                edit_field(view, None, &id, window, cx);
            }
        }))
    }

    fn clearable(&self, row: Row, key: &'static str, set: bool) -> Row {
        let slot = self.slot.clone();
        row.when(set, |row| row.clear("Use the CLI's own choice", move |_, _, cx| write(&slot, key, Value::Null, cx)))
    }

    fn select(
        &self,
        view: &WorkspaceView,
        sheet: &Sheet,
        (row, key, name): (&'static str, &'static str, &'static str),
        choices: Vec<Choice>,
        (current, notes): (&str, Vec<&'static str>),
        cx: &Context<WorkspaceView>,
    ) -> Row {
        let theme = sheet.theme.clone();
        let current = Value::from(current);
        let shown = choices.iter().find(|(_, value)| *value == current).map(|(label, _)| label.clone());
        let shown = shown.unwrap_or_else(|| current.as_str().unwrap_or_default().into());
        let set = current != "";
        let slot = self.slot.clone();
        let store = move |value: Value, cx: &mut App| write(&slot, key, value, cx);
        let open = Rc::new({
            let (choices, current, store) = (choices.clone(), current.clone(), store.clone());
            move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
                choose(view, (row, name, &notes), &choices, &current, store.clone(), window, cx)
            }
        });
        let spots = view.settings.as_ref().map(|page| page.spots.clone()).unwrap_or_default();
        let control = row::frame(sheet.grid.field, &theme)
            .id(SharedString::from(format!("{row}-select")))
            .relative()
            .flex()
            .gap(px(8.0))
            .hover(|style| style.border_color(theme.muted))
            .child(div().flex_1().min_w_0().truncate().when(!set, |this| this.text_color(theme.faint)).child(shown))
            .child(div().flex_none().text_color(theme.muted).child(icons::CHEVRON_DOWN))
            .child(
                canvas(move |bounds, _, _| _ = spots.borrow_mut().insert(row.into(), bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_click(cx.listener({
                let open = open.clone();
                move |view, _, window, cx| open(view, window, cx)
            }));
        Row::new(row, name, control).act(act(move |press, view, window, cx| {
            let at = choices.iter().position(|(_, value)| *value == current).unwrap_or(0);
            let next = match press {
                Press::Less => at.checked_sub(1),
                Press::More => Some(at + 1),
                Press::Open | Press::Toggle => return open(view, window, cx),
            };
            if let Some((_, value)) = next.and_then(|next| choices.get(next)) {
                store(value.clone(), cx);
            }
        }))
    }

    fn start_row(&self, row: Row, field: StartField, sheet: &Sheet) -> Row {
        row.when(self.agent.has_flag(field), |row| {
            let text = "Not used: More arguments sets it too";
            remark(row, text, sheet.theme.orange, sheet.grid)
        })
    }

    fn start(&self, view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
        let theme = sheet.theme.clone();
        let agent = self.agent;
        sheet.heading("Start", Vec::new());
        let program = programs::of(&agent.executable, cx).cloned();
        let place = program.as_ref().and_then(|program| program.path.as_ref()?.parent().map(paths::display));
        let place = place.filter(|_| !agent.executable.contains(['/', '\\']));
        let missing = program.as_ref().is_some_and(|program| program.path.is_none());
        let slot = self.slot.clone();
        let pick = icon("agents-program-pick", icons::FOLDER_OPEN, "Choose a file", &theme).on_click(cx.listener(
            move |_, _, window, cx| {
                let slot = slot.clone();
                pick_path(true, window, cx, move |path, cx| {
                    write(&slot, "executable", paths::display(path).into(), cx)
                });
            },
        ));
        let place = div()
            .flex()
            .flex_none()
            .max_w(relative(0.6))
            .children(place.map(|place| div().min_w_0().truncate().text_color(theme.faint).child(place)))
            .child(pick)
            .into_any_element();
        let labels = ("agents.executable", "executable", "Program");
        let row = self.text(view, sheet, labels, (&agent.executable, "Name or path", Some(place)), window, cx);
        let row = match (missing, agent.is_launchable()) {
            (_, false) => remark(row, "Type the name or path of a program", theme.orange, sheet.grid),
            (true, true) => remark(row, "Not found. Install it or give the full path", theme.orange, sheet.grid),
            _ => row,
        };
        sheet.push(row, cx);
        let kind = agent.kind().map(|kind| kind.agent());
        if kind.is_some_and(|kind| kind.model_flag.is_some()) {
            crate::models::ensure(crate::models::FRESH, cx);
            let slot = self.slot.clone();
            let model = agent.model.trim().to_string();
            let picker = Picker {
                row: "agents.model".into(),
                agents: vec![agent.clone()],
                within: Vec::new(),
                none: "The CLI's choice",
                many: false,
                chosen: Rc::new(move |_| Some(model.clone()).filter(|model| !model.is_empty()).into_iter().collect()),
                store: Rc::new(move |ids, cx| {
                    let model = ids.first().map_or(Value::Null, |id| Value::from(id.as_str()));
                    write(&slot, "model", model, cx);
                }),
            };
            let field = picker.field(view, sheet, sheet.grid.field, false, cx);
            let row = Row::new("agents.model", "Model", field).act(opens(picker));
            let row = row.help("A model chosen for one task wins over this one");
            let row = self.clearable(row, "model", !agent.model.is_empty());
            sheet.push(self.start_row(row, StartField::Model, sheet), cx);
        }
        let choices = |start: &Start| {
            std::iter::once(("The CLI's choice".to_string(), Value::from("")))
                .chain(start.choices.iter().map(|(key, label)| (label.to_string(), Value::from(*key))))
                .collect::<Vec<_>>()
        };
        if let Some(start) = kind.and_then(|kind| kind.start_effort.as_ref()) {
            let labels = ("agents.effort", "effort", "Effort");
            let row = self.select(view, sheet, labels, choices(start), (&agent.effort, Vec::new()), cx);
            let row = self.clearable(row, "effort", !agent.effort.is_empty());
            sheet.push(self.start_row(row, StartField::Effort, sheet), cx);
        }
        if let Some(start) = kind.and_then(|kind| kind.start_permissions.as_ref()) {
            let labels = ("agents.permissions", "permissions", "Permissions");
            let row = self.select(view, sheet, labels, choices(start), (&agent.permissions, Vec::new()), cx);
            let row = self.clearable(row, "permissions", !agent.permissions.is_empty()).when(
                UNCHECKED.contains(&agent.permissions.as_str()),
                |row| {
                    let text = "Never asks before it runs or changes things";
                    remark(row, text, theme.orange, sheet.grid)
                },
            );
            sheet.push(self.start_row(row, StartField::Permissions, sheet), cx);
        }
        let labels = ("agents.arguments", "arguments", "More arguments");
        let row = self.text(view, sheet, labels, (&agent.arguments, "None", None), window, cx);
        sheet.push(self.clearable(row, "arguments", !agent.arguments.is_empty()), cx);
        if agent.has_cache_choice() {
            let choice = agent.cache_choice(short_cache(cx));
            let choices = CacheTime::ALL.map(|choice| (choice.label().to_string(), Value::from(choice.key())));
            let notes = CacheTime::ALL.map(CacheTime::note);
            let labels = ("agents.cache", "cache", "Cache time");
            let row = self.select(view, sheet, labels, choices.to_vec(), (choice.key(), notes.to_vec()), cx);
            let row = row.help("For agents the Nucleus starts. Your own tabs and the Nucleus keep the CLI's time, the Nucleus chat has its own switch on the Nucleus page");
            let slot = self.slot.clone();
            let row = row.when(!agent.cache.is_empty(), |row| {
                row.clear("Use the default", move |_, _, cx| write(&slot, "cache", Value::Null, cx))
            });
            sheet.push(remark(row, choice.note(), theme.faint, sheet.grid), cx);
        }
        if crate::agent_info::format(&command_name(&agent.executable)).is_some() {
            let own = !agent.view.is_empty();
            let chat = if own { agent.view == "chat" } else { settings::get(cx).agent_chat };
            let slot = self.slot.clone();
            let store =
                move |chat: bool, cx: &mut App| write(&slot, "view", if chat { "chat" } else { "terminal" }.into(), cx);
            let control = segments(
                "agents.view",
                [("Chat".into(), chat), ("Terminal".into(), !chat)],
                own,
                {
                    let store = store.clone();
                    move |index, _, cx| store(index == 0, cx)
                },
                &theme,
            );
            let row = Row::new("agents.view", "Opens as", control).act(act(move |press, _, _, cx| match press {
                Press::Less => store(true, cx),
                Press::More => store(false, cx),
                Press::Open | Press::Toggle => store(!chat, cx),
            }));
            let slot = self.slot.clone();
            let row = row.when(own, |row| {
                row.clear("Same as on the Chat page", move |_, _, cx| write(&slot, "view", Value::Null, cx))
            });
            sheet.push(row, cx);
        }
    }

    fn account(
        &self,
        view: &mut WorkspaceView,
        sheet: &mut Sheet,
        window: &mut Window,
        cx: &mut Context<WorkspaceView>,
    ) {
        let theme = sheet.theme.clone();
        let agent = self.agent;
        let Some(kind) = agent.kind().map(|kind| kind.agent()) else { return };
        let Some(folder) = kind.config else { return };
        sheet.heading("Account", Vec::new());
        let twin = settings::get(cx).agents.iter().find(|other| other.name != agent.name && other.same_account(agent));
        let twin = twin.map(|other| format!("Same account as {}", other.name));
        let fresh = agent.data_dir().is_some_and(|dir| programs::has_folder(&dir, cx) == Some(false));
        let fresh = fresh.then(|| "New folder: sign in when it starts".to_string());
        let row = if super::has_own_folder(agent) {
            let slot = self.slot.clone();
            let labels = ("agents.config_dir", "config_dir", "Config folder");
            let from_variable = kind.config_variable.and_then(|variable| agent.env.get(variable));
            let placeholder = from_variable.map_or(folder, String::as_str);
            let pick = icon("agents-folder-pick", icons::FOLDER_OPEN, "Choose a folder", &theme).on_click(cx.listener(
                move |_, _, window, cx| {
                    let slot = slot.clone();
                    pick_path(false, window, cx, move |path, cx| {
                        write(&slot, "config_dir", paths::display(path).into(), cx)
                    });
                },
            ));
            let texts = (agent.config_dir.as_str(), placeholder, Some(pick.into_any_element()));
            let row = self.text(view, sheet, labels, texts, window, cx);
            let row = row.help("Each folder holds its own sign-in, settings and conversations");
            self.clearable(row, "config_dir", !agent.config_dir.is_empty())
        } else {
            Row::new("agents.config_dir", "Config folder", div().text_color(theme.muted).child(folder))
                .help("This CLI keeps one account")
        };
        let row = match twin.or(fresh) {
            Some(note) => remark(row, note, theme.faint, sheet.grid),
            None => row,
        };
        sheet.push(row, cx);
        if kind.limits.is_some() {
            self.usage(sheet, cx);
        }
    }

    fn usage(&self, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
        let theme = sheet.theme.clone();
        let agent = self.agent;
        if !settings::get(cx).usage_limits {
            let control = link("agents-usage-link", "Off for all agents", &theme)
                .on_click(cx.listener(|view, _, _, cx| open_page(view, Page::Limits, cx)));
            let row = Row::new("agents.usage", "Usage limits", control)
                .act(act(|_, view, _, cx| open_page(view, Page::Limits, cx)));
            return sheet.push(row, cx);
        }
        let on = agent.reports_usage();
        let slot = self.slot.clone();
        let store =
            move |on: bool, cx: &mut App| write(&slot, "usage", if on { Value::Null } else { Value::Bool(false) }, cx);
        let now = std::time::SystemTime::now();
        let rows = usage_board::board(cx).map(|board| board.rows(std::slice::from_ref(agent), now));
        let limits = rows.and_then(|rows| rows.into_iter().next()).filter(|_| on);
        let known = limits.as_ref().is_some_and(|row| !row.limits.is_empty());
        let high = settings::get(cx).limits.high();
        let shown = limits.into_iter().flat_map(|row| row.limits).map(|limit| {
            let passed = usage_board::passed(&limit, now);
            let color = if passed { theme.faint } else { nucli_core::chips::level_from(limit.percent, high, &theme) };
            let tip = limit.resets.map(|resets| format!("Resets {}", limit::until(resets))).unwrap_or_default();
            div()
                .id(SharedString::from(format!("usage-{}", limit.label())))
                .flex()
                .gap(px(6.0))
                .child(div().text_color(theme.muted).child(limit.label()))
                .child(div().text_color(color).child(if passed {
                    "reset".into()
                } else {
                    format!("{}%", limit.percent)
                }))
                .when(!tip.is_empty(), |this| this.tooltip(ui::tooltip(tip)))
        });
        let toggle = switch("agents-usage", on, !on, sheet.grid, &theme).on_click({
            let store = store.clone();
            move |_, _, cx| store(!on, cx)
        });
        let control = div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(toggle)
            .children(shown)
            .when(on && !known, |this| this.child(div().text_color(theme.faint).child("No numbers yet")));
        let row = Row::new("agents.usage", "Usage limits", control)
            .help("Off never asks for the limits of this account")
            .act(act(move |press, _, _, cx| match press {
                Press::Less => store(false, cx),
                Press::More => store(true, cx),
                Press::Open | Press::Toggle => store(!on, cx),
            }));
        sheet.push(row, cx);
    }

    fn look(&self, view: &WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
        let theme = sheet.theme.clone();
        let agent = self.agent;
        sheet.heading("Look", Vec::new());
        let (_, shown) = agent.icon();
        let own = agent.color.is_some();
        let slot = self.slot.clone();
        let store = move |color: ItemColor, cx: &mut App| {
            write(&slot, "color", serde_json::to_value(color).unwrap_or_default(), cx)
        };
        let size = sheet.grid.line * 0.9;
        let swatches = ItemColor::ALL.into_iter().map(|color| {
            let store = store.clone();
            let active = color == shown;
            div()
                .id(color.title())
                .p(px(1.0))
                .border_1()
                .border_color(match (active, own) {
                    (true, true) => theme.text,
                    (true, false) => theme.muted,
                    _ => theme.background,
                })
                .hover(|style| style.border_color(theme.muted))
                .child(div().w(px(size * 0.8)).h(px(size)).bg(color.color(theme.dark)))
                .tooltip(ui::tooltip(color.title()))
                .on_click(move |_, _, cx| store(color, cx))
        });
        let row = Row::new("agents.color", "Icon color", div().flex().gap(px(3.0)).children(swatches)).act(act({
            let store = store.clone();
            move |press, _, _, cx| {
                let count = ItemColor::ALL.len();
                let at = ItemColor::ALL.iter().position(|color| *color == shown).unwrap_or(0);
                let next = if press == Press::Less { at + count - 1 } else { at + 1 } % count;
                store(ItemColor::ALL[next], cx);
            }
        }));
        let slot = self.slot.clone();
        let row = row
            .when(own, |row| row.clear("The CLI's own color", move |_, _, cx| write(&slot, "color", Value::Null, cx)));
        sheet.push(row, cx);
        let themes = crate::theme::all(crate::theme::custom(cx));
        let choices = std::iter::once(("Same as the app".to_string(), Value::from("")))
            .chain(themes.into_iter().map(|(id, name)| (name.to_string(), Value::from(id.as_ref()))))
            .collect();
        let row = self.select(
            view,
            sheet,
            ("agents.theme", "theme", "Terminal theme"),
            choices,
            (&agent.theme, Vec::new()),
            cx,
        );
        let slot = self.slot.clone();
        let row = row.when(!agent.theme.is_empty(), |row| {
            row.clear("Same as the app", move |_, _, cx| write(&slot, "theme", Value::Null, cx))
        });
        sheet.push(row, cx);
    }

    fn nucleus(&self, view: &WorkspaceView, sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
        let theme = sheet.theme.clone();
        let agent = self.agent;
        if !agent.is_launchable() {
            return;
        }
        sheet.heading("Nucleus", Vec::new());
        let allowed = nucleus::names(&settings::value(None, &["nucleus", "agents"], cx), &nucleus::all_names(cx));
        let on = allowed.contains(&agent.name);
        let slot = self.slot.clone();
        let store = move |on: bool, cx: &mut App| nucleus::allow(None, &slot.name(), on, cx);
        let toggle = switch("agents-nucleus", on, !on, sheet.grid, &theme).on_click({
            let store = store.clone();
            move |_, _, cx| store(!on, cx)
        });
        let row = Row::new("agents.nucleus", "May start it", toggle).act(act(move |press, _, _, cx| match press {
            Press::Less => store(false, cx),
            Press::More => store(true, cx),
            Press::Open | Press::Toggle => store(!on, cx),
        }));
        let row = row.when(settings::get(cx).hides(&agent.name), |row| {
            remark(row, "Not while the agent is off", theme.faint, sheet.grid)
        });
        sheet.push(row, cx);
        if !on || agent.kind().and_then(|kind| kind.model_flag()).is_none() {
            return;
        }
        let picker = models::allowed(None, agent, "agents.models".into());
        let field = picker.field(view, sheet, sheet.grid.field, false, cx);
        sheet.push(Row::new("agents.models", "Models it may use", field).act(opens(picker)), cx);
    }
}
