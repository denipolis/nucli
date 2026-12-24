mod details;
mod environment;

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::{Map, Value};

use super::row::{Line, Press, Row, Sheet, act, icon, revealer, switch};
use super::{commit_all, focus, offer_undo};
use crate::agent_kind::AGENTS;
use crate::agents::{AgentKind, AgentProfile};
use crate::menu;
use crate::motion::{self, Appear, Pose};
use crate::palette::{Item, Palette};
use crate::sidebar::DragPreview;
use crate::store::{self, Launcher};
use crate::window::WorkspaceView;
use crate::{agent_list, icons, paths, programs, settings, spinner, ui};

const LIST: f32 = 36.0;
const DETAILS: f32 = 62.0;
const FIRST: &str = "agents.name";
const DEFAULT: [&str; 2] = ["tabs", "default_agent"];

#[derive(Clone)]
struct Slot {
    id: usize,
    name: Rc<RefCell<String>>,
}

impl Slot {
    fn name(&self) -> String {
        self.name.borrow().clone()
    }

    fn field(&self, key: &str) -> SharedString {
        format!("agents.{}.{key}", self.id).into()
    }
}

#[derive(Default)]
pub struct State {
    chosen: Option<Slot>,
    removed: Option<Slot>,
    open: bool,
    slots: Vec<(usize, Slot)>,
    adding: Option<Slot>,
    draft: Rc<RefCell<String>>,
    revealed: HashSet<usize>,
    list: ScrollHandle,
    details: ScrollHandle,
    trail: motion::Trail<Entry>,
}

#[derive(Clone)]
struct Entry {
    agent: AgentProfile,
    index: usize,
    off: bool,
}

impl State {
    fn new_slot(&mut self, owner: usize, name: &str) -> Slot {
        let slot = Slot { id: self.slots.len() + 1, name: Rc::new(RefCell::new(name.into())) };
        self.slots.push((owner, slot.clone()));
        slot
    }

    fn slot(&mut self, owner: usize, name: &str) -> Slot {
        let known = self.slots.iter().find(|(known, slot)| *known == owner && *slot.name.borrow() == name);
        match known.map(|(_, slot)| slot.clone()) {
            Some(slot) => slot,
            None => self.new_slot(owner, name),
        }
    }

    fn choose(&mut self, name: &str) -> Slot {
        let slot = self.slot(0, name);
        if self.chosen.as_ref().is_none_or(|chosen| chosen.id != slot.id) {
            self.details.set_offset(Default::default());
            self.revealed.clear();
            self.adding = None;
        }
        self.chosen = Some(slot.clone());
        slot
    }
}

#[derive(Clone)]
struct DraggedAgent {
    id: String,
    name: String,
    index: usize,
}

pub fn row(name: &str) -> SharedString {
    format!("agent:{name}").into()
}

pub fn open(view: &mut WorkspaceView, name: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    commit_all(view, cx);
    let Some(page) = &mut view.settings else { return };
    page.agents.choose(name);
    page.agents.open = true;
    page.selected = None;
    focus(page, window, cx);
    cx.notify();
}

fn open_new(
    view: &mut WorkspaceView,
    name: Option<String>,
    field: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(name) = name else { return };
    open(view, &name, window, cx);
    if let Some(page) = &mut view.settings {
        page.fresh = page.agents.chosen.as_ref().map(|slot| slot.field(field));
    }
}

fn account(profile: &AgentProfile) -> String {
    match profile.data_dir() {
        Some(dir) => paths::display(&dir),
        None => profile.executable.clone(),
    }
}

fn has_own_folder(profile: &AgentProfile) -> bool {
    profile.kind().is_some_and(|kind| kind.agent().config_variable.is_some())
}

fn add_known(view: &mut WorkspaceView, kind: AgentKind, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let command = kind.command();
    let found = programs::get(cx).and_then(|programs| programs.found.iter().find(|found| found.kind() == Some(kind)));
    let executable = found.map_or_else(|| command.to_string(), |found| found.executable.clone());
    let agents = settings::get(cx).agents.clone();
    let name = agent_list::free_name(kind.display_name(), |name| agents.iter().any(|agent| agent.name == name));
    let mut profile = AgentProfile { name: name.clone(), executable, ..Default::default() };
    let taken = agents.iter().any(|agent| agent.same_account(&profile));
    if taken
        && has_own_folder(&profile)
        && let Some(folder) = kind.agent().config
    {
        let number = name.strip_prefix(kind.display_name()).map(str::trim).filter(|number| !number.is_empty());
        profile.config_dir = format!("{folder}-{}", number.unwrap_or("2"));
    }
    let field = if taken && has_own_folder(&profile) { "config_dir" } else { "name" };
    let id = agent_list::append(&profile, cx);
    open_new(view, id, field, window, cx);
}

fn add_found(view: &mut WorkspaceView, profile: &AgentProfile, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if let Some(name) = agent_list::append(profile, cx) {
        open(view, &name, window, cx);
    }
}

fn add_menu(view: &mut WorkspaceView, at: Point<Pixels>, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let dark = view.theme(cx).dark;
    let installed = programs::get(cx).map(|programs| programs.installed.clone()).unwrap_or_default();
    let item = |kind: AgentKind, subtitle: String, section: &'static str| {
        let (glyph, color) = icons::agent(kind.command());
        Item::new(kind.display_name(), move |view, window, cx| add_known(view, kind, window, cx))
            .subtitle(subtitle)
            .glyph(glyph, Some(color.color(dark)))
            .section(section)
    };
    let here = AGENTS.iter().filter_map(|agent| Some((agent.kind, installed.get(&agent.kind)?)));
    let mut items: Vec<Item> = here.map(|(kind, file)| item(kind, paths::display(file), "On this computer")).collect();
    let elsewhere = AGENTS.iter().filter(|agent| !installed.contains_key(&agent.kind));
    items.extend(elsewhere.map(|agent| item(agent.kind, agent.command.into(), "Not found")));
    items.push(
        Item::new("Another program", |view, window, cx| {
            let name = agent_list::append(&AgentProfile { name: "agent".into(), ..Default::default() }, cx);
            open_new(view, name, "executable", window, cx);
        })
        .glyph(icons::TERMINAL, None)
        .section("Anything else"),
    );
    let width = settings::within(window, cx).ui_font_size() * 34.0;
    let palette = cx.new(|cx| Palette::new("add an agent", "Agent or program", items, 0, cx).dropdown(at, width));
    view.show_palette(palette, window, cx);
}

fn start(view: &mut WorkspaceView, name: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    commit_all(view, cx);
    let Some(profile) = settings::get(cx).agents.iter().find(|agent| agent.id == name).cloned() else { return };
    super::close(view, window, cx);
    let target = crate::actions::current_target(view, cx);
    crate::actions::launch(view, &target, Launcher::Agent(profile), window, cx);
}

fn is_default(name: &str, cx: &App) -> bool {
    settings::get(cx).tabs.default_agent.as_deref() == Some(name)
}

fn toggle_default(name: &str, cx: &mut App) {
    if is_default(name, cx) {
        settings::reset(None, &DEFAULT, cx);
    } else {
        settings::set(None, &DEFAULT, name.into(), cx);
    }
}

fn toggle_offered(name: &str, cx: &mut App) {
    let hidden = settings::get(cx).hides(name);
    agent_list::set_hidden(None, name, !hidden, cx);
}

fn duplicate(view: &mut WorkspaceView, name: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let own_folder = settings::get(cx).agents.iter().any(|agent| agent.id == name && has_own_folder(agent));
    let copy = agent_list::duplicate(name, cx);
    open_new(view, copy, if own_folder { "config_dir" } else { "name" }, window, cx);
}

fn remove(view: &mut WorkspaceView, name: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let hidden = settings::get(cx).hides(name);
    let shown = settings::get(cx).agent_name(name).to_string();
    let sessions = store::store(cx).read(cx).sessions.values();
    let own = |session: &crate::session::Session| {
        session.is_running() && session.remote.is_none() && session.profile.as_deref() == Some(name)
    };
    let running = sessions.filter(|session| own(session.read(cx))).count();
    let Some((index, entry)) = agent_list::remove(name, cx) else { return };
    let agents = &settings::get(cx).agents;
    let next = agents.get(index).or(agents.last()).map(|agent| agent.id.clone());
    if let Some(page) = &mut view.settings {
        page.selected = None;
        page.agents.removed = page.agents.chosen.take();
        page.agents.open = false;
        if let Some(next) = next {
            page.agents.choose(&next);
        }
        focus(page, window, cx);
    }
    let tabs = match running {
        0 => String::new(),
        1 => ". Its open tab runs until Nucli restarts".into(),
        count => format!(". Its {count} open tabs run until Nucli restarts"),
    };
    let undo = move |cx: &mut App| {
        if let Some(name) = agent_list::add(entry.clone(), index, cx).filter(|_| hidden) {
            agent_list::set_hidden(None, &name, true, cx);
        }
    };
    offer_undo(view, format!("Removed {shown}{tabs}"), undo, cx);
}

fn shift(name: &str, up: bool, cx: &mut App) {
    let settings = settings::get(cx);
    let hidden = settings.hides(name);
    let group: Vec<&AgentProfile> =
        settings.agents.iter().filter(|agent| settings.hides(&agent.id) == hidden).collect();
    let Some(index) = group.iter().position(|agent| agent.id == name) else { return };
    let target = if up { index.checked_sub(1) } else { Some(index + 1) };
    if let Some(target) = target.and_then(|target| group.get(target)).map(|agent| agent.id.clone()) {
        agent_list::shift(name, &target, !up, cx);
    }
}

pub fn shift_selected(view: &WorkspaceView, up: bool, cx: &mut Context<WorkspaceView>) -> bool {
    let selected = view.settings.as_ref().and_then(|page| page.selected.as_ref());
    let Some(name) = selected.and_then(|row| row.strip_prefix("agent:")) else { return false };
    shift(name, up, cx);
    cx.notify();
    true
}

fn items(name: &str, cx: &App) -> Vec<menu::Item> {
    let settings = settings::get(cx);
    let item =
        |glyph: &str, label: &str, run: fn(&mut WorkspaceView, &str, &mut Window, &mut Context<WorkspaceView>)| {
            let name = name.to_string();
            menu::action(format!("{glyph} {label}"), move |view, window, cx| {
                run(view, &name, window, cx);
                cx.notify();
            })
        };
    let hidden = settings.hides(name);
    let mut items = Vec::new();
    if !hidden {
        items.push(item(icons::PLAY, "Start a tab", start));
        let label = if is_default(name, cx) { "Use the last used agent" } else { "Make default" };
        items.push(item(icons::STAR, label, |_, name, _, cx| toggle_default(name, cx)));
    }
    let (glyph, label) = if hidden { (icons::CHECK, "Turn on") } else { (icons::OFF, "Turn off") };
    items.extend([
        item(glyph, label, |_, name, _, cx| toggle_offered(name, cx)),
        item(icons::COPY, "Duplicate", duplicate),
        menu::Item::Separator,
        item(icons::ARROW_UP, "Move up", |_, name, _, cx| shift(name, true, cx)),
        item(icons::ARROW_DOWN, "Move down", |_, name, _, cx| shift(name, false, cx)),
        menu::Item::Separator,
        item(icons::TRASH, "Remove", remove),
    ]);
    items
}

pub fn page(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    width: f32,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    programs::ensure(cx);
    let agents = settings::get(cx).agents.clone();
    let theme = sheet.theme.clone();
    let char = sheet.grid.char;
    let narrow = width < char * (LIST + DETAILS);
    let Some(page) = &mut view.settings else { return div().into_any_element() };
    let selected = page.selected.clone().unwrap_or_default();
    let state = &mut page.agents;
    if let Some(name) = selected.strip_prefix("agent:").filter(|name| agents.iter().any(|agent| agent.id == *name)) {
        state.choose(name);
        state.open = false;
    }
    if let Some(back) = state.removed.take_if(|slot| agents.iter().any(|agent| agent.id == slot.name())) {
        state.choose(&back.name());
    }
    let chosen = state.chosen.as_ref().map(Slot::name);
    let chosen = agents.iter().find(|agent| Some(&agent.id) == chosen.as_ref()).or(agents.first()).cloned();
    let slot = chosen.as_ref().map(|agent| state.choose(&agent.id));
    let in_details = selected.starts_with("agents.");
    state.open |= in_details;
    let details_open = state.open && chosen.is_some();
    let entry = |(index, agent): (usize, &AgentProfile)| {
        let off = settings::get(cx).hides(&agent.id);
        Entry { agent: agent.clone(), index, off }
    };
    let (off, mut entries): (Vec<_>, Vec<_>) = agents.iter().enumerate().map(entry).partition(|entry| entry.off);
    entries.extend(off);
    let entries = state.trail.follow(&entries, |a, b| a.agent.id == b.agent.id, window, cx);
    let (list_scroll, details_scroll) = (state.list.clone(), state.details.clone());
    let mut panes = div().flex().size_full();
    if !narrow || !details_open {
        sheet.scroll = list_scroll;
        let shown = chosen.as_ref().map(|agent| agent.id.as_str());
        let list = list(sheet, &agents, entries, shown.filter(|_| !narrow), cx);
        panes = panes.child(
            list.map(|this| if narrow { this.flex_1() } else { this.flex_none().w(px(char * LIST)).border_r_1() }),
        );
    }
    if in_details {
        sheet.lines.retain(|line| Some(line.id.clone()) == chosen.as_ref().map(|agent| row(&agent.id)));
        if let Some(agent) = chosen.as_ref().filter(|_| sheet.lines.is_empty()) {
            sheet.lines.push(Line { id: row(&agent.id), act: None, reset: None });
        }
    }
    let list_lines = std::mem::take(&mut sheet.lines);
    if !narrow || details_open {
        let width = if narrow { width } else { width - char * LIST };
        sheet.scroll = details_scroll;
        panes = panes.child(match chosen.zip(slot) {
            Some((agent, slot)) => {
                let id = SharedString::from(format!("agent-details-{}", agent.name));
                sheet.lane = motion::lane(SharedString::from(format!("{id}-rows")), false, window, cx);
                let details = details::details(view, sheet, (&agent, &slot), width, narrow, window, cx);
                div().flex().flex_1().min_w_0().child(details).appear(id, motion::BASE, motion::NEAR).into_any_element()
            }
            None => div()
                .flex_1()
                .p(px(22.0))
                .text_color(theme.muted)
                .child("An agent is a command line tool that Nucli starts in a tab. Add one from the list")
                .into_any_element(),
        });
    }
    let details_lines = std::mem::take(&mut sheet.lines);
    sheet.lines = if in_details { list_lines.into_iter().chain(details_lines).collect() } else { list_lines };
    panes.into_any_element()
}

fn list(
    sheet: &mut Sheet,
    agents: &[AgentProfile],
    entries: Vec<(Entry, Option<Pose>)>,
    chosen: Option<&str>,
    cx: &mut Context<WorkspaceView>,
) -> gpui::Div {
    let theme = sheet.theme.clone();
    let grid = sheet.grid;
    let state = programs::get(cx);
    let loading = state.is_none_or(|programs| programs.loading);
    let found: Vec<AgentProfile> =
        state.map(|programs| agent_list::unknown(&programs.found, agents).cloned().collect()).unwrap_or_default();
    let count = match agents.len() {
        0 => "No agents yet".to_string(),
        1 => "1 agent".to_string(),
        count => format!("{count} agents"),
    };
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(grid.row() + 10.0))
        .pl(px(14.0))
        .pr(px(8.0))
        .text_color(theme.faint)
        .child(div().flex_1().child(count))
        .child(
            icon(
                "agents-refresh",
                if loading { spinner::MARK } else { icons::REFRESH },
                "Look at this computer again",
                &theme,
            )
            .on_click(|_, _, cx| programs::refresh(cx)),
        )
        .child(icon("agents-add", icons::ADD, "Add an agent", &theme).on_click(
            cx.listener(|view, event: &gpui::ClickEvent, window, cx| add_menu(view, event.position(), window, cx)),
        ));
    let mut body = div()
        .id("agents-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&sheet.scroll)
        .pb(px(14.0))
        .child(sheet.lane.mark());
    if let Some(fault) = settings::fault(None, &["agents"], cx) {
        body = body.child(
            div()
                .px(px(14.0))
                .py(px(4.0))
                .text_color(theme.red)
                .child(
                    "The agents in settings.json have a wrong value and are not used. Fix the file to change them here",
                )
                .child(div().text_color(theme.muted).child(fault)),
        );
    }
    let title = |title: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(grid.row()))
            .mt(px(grid.line * 0.6))
            .px(px(14.0))
            .child(div().flex_none().text_color(theme.faint).child(title))
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
    };
    let mut headed = false;
    for (known, leaving) in entries {
        let name = &known.agent.id;
        if known.off && leaving.is_none() && !std::mem::replace(&mut headed, true) {
            body = body.child(sheet.lane.item("off", title("Off")));
        }
        let lines = sheet.lines.len();
        let line = entry(sheet, &known.agent, known.index, chosen == Some(name), known.off, cx);
        body = match leaving {
            Some(pose) => {
                sheet.lines.truncate(lines);
                body.child(pose.over(line))
            }
            None => body.child(sheet.lane.item(row(name), line)),
        };
    }
    if !found.is_empty() {
        body = body.child(sheet.lane.item("found", title("Found on this computer")));
        for (index, profile) in found.into_iter().enumerate() {
            let id = SharedString::from(format!("found:{index}"));
            let selected = sheet.selected.as_ref() == Some(&id);
            let (glyph, color) = profile.icon();
            let line = cells(sheet, glyph, color.color(theme.dark), &profile.name, account(&profile))
                .id(id.clone())
                .text_color(theme.muted)
                .when(selected, |this| this.bg(theme.selection).child(revealer(sheet)))
                .hover(|style| style.bg(theme.hover).text_color(theme.text))
                .child(div().flex_none().text_color(theme.accent).child(icons::ADD))
                .tooltip(ui::tooltip("Add this agent"));
            let key = format!("found-{} {}", profile.name, account(&profile));
            let add = Rc::new(move |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
                add_found(view, &profile, window, cx)
            });
            sheet.lines.push(Line {
                id,
                act: act({
                    let add = add.clone();
                    move |press, view, window, cx| {
                        if press == Press::Open {
                            add(view, window, cx);
                        }
                    }
                }),
                reset: None,
            });
            let line = line.on_click(cx.listener(move |view, _, window, cx| add(view, window, cx)));
            body = body.child(sheet.lane.item(key, line));
        }
    }
    div().flex().flex_col().h_full().min_w_0().border_color(theme.border).child(head).child(body)
}

fn cells(sheet: &Sheet, glyph: &'static str, color: gpui::Hsla, name: &str, detail: String) -> gpui::Div {
    div()
        .relative()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(sheet.grid.row()))
        .pl(px(14.0))
        .pr(px(12.0))
        .child(div().flex_none().w(px(sheet.grid.char * 2.0)).text_color(color).child(glyph))
        .child(div().flex_shrink_0().max_w(px(sheet.grid.char * 18.0)).truncate().child(name.to_string()))
        .child(div().flex_1().min_w_0().truncate().opacity(0.6).child(detail))
}

fn entry(
    sheet: &mut Sheet,
    agent: &AgentProfile,
    index: usize,
    active: bool,
    off: bool,
    cx: &Context<WorkspaceView>,
) -> AnyElement {
    let theme = sheet.theme.clone();
    let id = row(&agent.id);
    let selected = sheet.selected.as_ref() == Some(&id);
    let (glyph, color) = agent.icon();
    let color = match (active, off) {
        (true, _) => theme.on_accent,
        (false, true) => theme.faint,
        _ => color.color(theme.dark),
    };
    let missing = programs::missing(&agent.executable, cx);
    let star = is_default(&agent.id, cx) && !off;
    let dragged = DraggedAgent { id: agent.id.clone(), name: agent.name.clone(), index };
    let name = agent.id.clone();
    let accent = theme.accent;
    let line = cells(sheet, glyph, color, &agent.name, account(agent))
        .id(id.clone())
        .map(|this| match (active, selected) {
            (true, _) => this.bg(theme.accent).text_color(theme.on_accent),
            (false, true) => this.bg(theme.selection),
            _ => this.hover(|style| style.bg(theme.hover)).when(off, |this| this.text_color(theme.faint)),
        })
        .when(selected, |this| this.child(revealer(sheet)))
        .when(missing, |this| {
            let tip = if agent.is_launchable() {
                format!("{} was not found on this computer", agent.executable)
            } else {
                "No program yet".into()
            };
            this.child(
                div()
                    .id("missing")
                    .flex_none()
                    .when(!active, |this| this.text_color(theme.orange))
                    .child(icons::WARNING)
                    .tooltip(ui::tooltip(tip)),
            )
        })
        .when(star, |this| {
            this.child(
                div()
                    .id("star")
                    .flex_none()
                    .when(!active, |this| this.text_color(theme.accent))
                    .child(icons::STAR)
                    .tooltip(ui::tooltip("New agent starts this one")),
            )
        })
        .on_drag(dragged, |drag: &DraggedAgent, _, _, cx| cx.new(|_| DragPreview(drag.name.clone())))
        .drag_over::<DraggedAgent>(move |style, drag, _, _| {
            let style = style.border_color(accent);
            if drag.index < index { style.border_b_1() } else { style.border_t_1() }
        })
        .on_drop(cx.listener({
            let name = name.clone();
            move |_, drag: &DraggedAgent, _, cx| {
                agent_list::shift(&drag.id, &name, drag.index < index, cx);
                agent_list::set_hidden(None, &drag.id, off, cx);
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener({
                let name = name.clone();
                move |view, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let items = items(&name, cx);
                    view.open_menu(event.position, items, cx);
                }
            }),
        )
        .on_click(cx.listener({
            let name = name.clone();
            move |view, _, window, cx| open(view, &name, window, cx)
        }));
    sheet.lines.push(Line {
        id,
        act: act(move |press, view, window, cx| match press {
            Press::Open | Press::More => {
                if let Some(page) = &mut view.settings {
                    page.agents.open = true;
                    page.selected = Some(FIRST.into());
                    page.reveal.set(true);
                }
            }
            Press::Toggle => toggle_offered(&name, cx),
            Press::Less => _ = window,
        }),
        reset: None,
    });
    line.into_any_element()
}

pub fn offered(sheet: &mut Sheet, cx: &mut Context<WorkspaceView>) {
    programs::ensure(cx);
    sheet.heading("Agents in this workspace", Vec::new());
    let theme = sheet.theme.clone();
    let agents = settings::get(cx).agents.clone();
    if agents.is_empty() {
        sheet.text("Add an agent for all workspaces first", theme.muted);
    }
    for agent in agents {
        let workspace = sheet.workspace.clone();
        let own = workspace.as_deref().map_or_else(|| settings::get(cx), |id| settings::of(cx, id));
        let on = !own.hides(&agent.id);
        let differs = workspace.is_some() && on == settings::get(cx).hides(&agent.id);
        let id = SharedString::from(format!("hidden_agents.{}", agent.id));
        let set = {
            let (workspace, name) = (workspace.clone(), agent.id.clone());
            Rc::new(move |on: bool, cx: &mut App| agent_list::set_hidden(workspace.as_deref(), &name, !on, cx))
        };
        let toggle = switch(format!("{id}-switch"), on, differs, sheet.grid, &theme).on_click({
            let set = set.clone();
            move |_, _, cx| set(!on, cx)
        });
        let (glyph, color) = agent.icon();
        let row = Row::new(id, agent.name.clone(), toggle).glyph(glyph, color.color(theme.dark)).act(act({
            let set = set.clone();
            move |press, _, _, cx| match press {
                Press::Less => set(false, cx),
                Press::More => set(true, cx),
                Press::Open | Press::Toggle => set(!on, cx),
            }
        }));
        let row = if programs::missing(&agent.executable, cx) {
            row.warn("Not found on this computer", theme.orange)
        } else {
            row.note(account(&agent))
        };
        let row = if differs { row.changed("Same as all workspaces", move |_, _, cx| set(!on, cx)) } else { row };
        sheet.push(row, cx);
    }
}

fn pick_path(
    files: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    done: impl FnOnce(&Path, &mut App) + 'static,
) {
    let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
        files,
        directories: !files,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn_in(window, async move |view, cx| {
        if let Ok(Ok(Some(chosen))) = receiver.await
            && let Some(path) = chosen.into_iter().next()
        {
            let _ = view.update(cx, |_, cx| {
                done(&path, cx);
                cx.notify();
            });
        }
    })
    .detach();
}

type Variables = Map<String, Value>;
