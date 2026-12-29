use std::path::PathBuf;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::history::relative_age;
use crate::motion::{self, Appear};
use crate::nucleus_menu::NucleusMenu;
use crate::persist::{Selected, View};
use crate::session::{Activity, Kind, Session};
use crate::settings;
use crate::store::{self, Project, Workspace};
use crate::text_input::TextInput;
use crate::ui;
use crate::uplink::mark::{self, Elsewhere};
use crate::window::{Rename, WorkspaceView};
use crate::{icons, spinner};

#[derive(Clone)]
pub struct DraggedTab {
    pub id: String,
    pub title: String,
}

#[derive(Clone)]
pub struct DraggedProject {
    pub path: PathBuf,
    pub title: String,
}

pub struct DragPreview(pub String);

impl gpui::Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        div()
            .px(px(6.0))
            .bg(theme.accent)
            .text_color(theme.on_accent)
            .font_family(settings::FONT)
            .child(self.0.clone())
            .appear("drag-appear", motion::FAST, px(0.0))
    }
}

pub struct TabInfo {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub glyph: (&'static str, Option<crate::theme::ItemColor>),
    pub color: Option<crate::theme::ItemColor>,
    pub attention: bool,
    pub failed: bool,
    pub running: bool,
    pub status: Option<(SharedString, Hsla)>,
    pub terminal: bool,
    pub gutter: f32,
    pub indent: f32,
    pub watched: bool,
    pub supervised: bool,
    pub parent: Option<(String, String)>,
    pub cache: Option<String>,
    pub place: Option<Elsewhere>,
    pub named: bool,
}

impl TabInfo {
    fn within(state: &Workspace, session: &Session, theme: &crate::theme::Theme, cx: &App) -> TabInfo {
        let led = session.remote.as_ref().is_some_and(|remote| remote.led && state.host.is_some());
        let info = TabInfo::new(session, theme);
        let (place, named) = (mark::of_session(state, session, cx), state.scratch.tabs.contains(&session.id));
        TabInfo { supervised: info.supervised || led, place, named, ..info }
    }

    pub fn new(session: &Session, theme: &crate::theme::Theme) -> TabInfo {
        let title = session.display_title();
        let subtitle = if session.failed().is_some() {
            "failed".to_string()
        } else if let Some(at) = session.limited_until().filter(|_| session.is_running()) {
            crate::limit::status(at)
        } else if session.is_running() {
            session
                .program()
                .filter(|name| !title.contains(name))
                .filter(|name| Some(*name) != session.running_agent.as_deref() || session.kind != Kind::Agent)
                .unwrap_or_default()
                .to_string()
        } else if session.subagent.is_some() {
            String::new()
        } else {
            "exited".to_string()
        };
        TabInfo {
            id: session.id.clone(),
            title,
            subtitle,
            glyph: tab_glyph(session),
            color: session.color,
            attention: session.attention,
            failed: session.failed().is_some(),
            running: session.is_running(),
            status: status_glyph(session, theme),
            terminal: session.kind == Kind::Terminal,
            gutter: 12.0,
            indent: 26.0,
            watched: false,
            supervised: session.led(),
            cache: ui::cache_line(session.agent_info.as_ref()),
            parent: None,
            place: None,
            named: false,
        }
    }
}

pub fn matches(query: &str, texts: &[&str]) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || texts.iter().any(|text| text.to_lowercase().contains(&query))
}

fn tab_texts(session: &Session) -> Vec<String> {
    let mut texts = vec![session.display_title(), session.working_dir().to_string_lossy().into_owned()];
    texts.extend(session.agent_label().map(String::from));
    texts
}

pub fn first_match(view: &WorkspaceView, query: &str, cx: &App) -> Option<Selected> {
    let state = view.state(cx)?;
    let store = view.store(cx);
    for project in state.all_projects() {
        let project_hit =
            !project.is_scratch() && matches(query, &[&project.display_name(), &project.path.to_string_lossy()]);
        if project_hit {
            return Some(Selected::Project(project.path.clone()));
        }
        for id in &project.tabs {
            if let Some(session) = store.session(id)
                && matches(query, &tab_texts(session.read(cx)).iter().map(String::as_str).collect::<Vec<_>>())
            {
                return Some(Selected::Tab(id.clone()));
            }
        }
    }
    None
}

pub fn mark(session: &Session, theme: &crate::theme::Theme) -> Option<Hsla> {
    session.failed().map(|_| theme.red).or(session.attention.then_some(theme.green))
}

pub fn status_glyph(session: &Session, theme: &crate::theme::Theme) -> Option<(SharedString, Hsla)> {
    if let Some(code) = session.exit {
        if code != Some(0) {
            return Some((icons::CROSS.into(), theme.red));
        }
        return None;
    }
    if session.activity == Activity::Waiting {
        return Some((icons::QUESTION.into(), theme.orange));
    }
    if session.activity == Activity::Working {
        let color = if session.retrying().is_some() { theme.red } else { theme.accent };
        return Some((spinner::MARK.into(), color));
    }
    if session.failed().is_some() {
        return Some((icons::CROSS.into(), theme.red));
    }
    if session.limited_until().is_some() {
        return Some((icons::LIMITS.into(), theme.orange));
    }
    if session.attention {
        return Some((icons::CHECK.into(), theme.green));
    }
    None
}

pub fn tab_glyph(session: &Session) -> (&'static str, Option<crate::theme::ItemColor>) {
    let agent = session.running_agent.as_deref().or(session.agent.map(|kind| kind.command()));
    match (agent, session.kind) {
        (Some(name), _) => {
            let (glyph, color) = icons::agent(name);
            let own = session.agent.is_some_and(|kind| kind.command() == name);
            (glyph, Some(session.tint.filter(|_| own).unwrap_or(color)))
        }
        (None, Kind::Agent) => (icons::AGENT, None),
        _ => (icons::TERMINAL, None),
    }
}

fn rename_field(view: &WorkspaceView, matches_target: impl Fn(&Rename) -> bool) -> Option<AnyElement> {
    let (target, input) = view.rename.as_ref()?;
    matches_target(target).then(|| div().flex_1().child(input.clone()).into_any_element())
}

fn hidden_status(view: &WorkspaceView, project: &Project, cx: &App) -> Option<(SharedString, Hsla)> {
    let store = view.store(cx);
    let sessions: Vec<&Session> =
        project.tabs.iter().filter_map(|id| store.session(id)).map(|session| session.read(cx)).collect();
    let session = sessions
        .iter()
        .find(|session| session.failed().is_some())
        .or_else(|| sessions.iter().find(|session| session.activity == Activity::Waiting))
        .or_else(|| sessions.iter().find(|session| session.retrying().is_some()))
        .or_else(|| sessions.iter().find(|session| session.activity == Activity::Working))
        .or_else(|| sessions.iter().find(|session| session.attention))?;
    status_glyph(session, &ui::theme(cx))
}

fn faded(
    key: &SharedString,
    (glyph, color): (SharedString, Hsla),
    selected: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let scope = SharedString::from(format!("status-{key}"));
    let born = motion::changed(scope, format!("{color:?}"), window, cx);
    let shown = if selected { ui::theme(cx).on_accent } else { color };
    motion::born(div().text_color(shown).child(spinner::text(glyph)), born, motion::BASE, px(0.0)).into_any_element()
}

fn project_row(
    view: &WorkspaceView,
    project: &Project,
    selected: bool,
    status: Option<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let tint = project.color.map(|color| color.color(theme.dark)).unwrap_or(theme.accent);
    let path = project.path.clone();
    let stat = view.store(cx).diffstats.get(&project.path).copied();
    let name = project.display_name();
    let renaming = rename_field(view, |target| matches!(target, Rename::Project(p) if *p == path));
    let chevron = if project.collapsed { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    let (text, faint) = if selected { (theme.on_accent, theme.on_accent) } else { (theme.text, theme.faint) };
    let id = SharedString::from(format!("project-{}", project.path.display()));
    let place = view.state(cx).and_then(|state| mark::of_project(state, project, cx));
    let fill = selected.then_some(theme.on_accent);
    let click_path = path.clone();
    let menu_path = path.clone();
    let toggle_path = path.clone();
    let drop_path = path.clone();
    let drop_tab_path = path.clone();
    let dragged = DraggedProject { path: path.clone(), title: name.clone() };
    let (accent, selection) = (theme.accent, theme.selection);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .pl(px(6.0))
        .pr(px(8.0))
        .when(selected, |this| this.bg(theme.accent))
        .when(!selected, |this| this.hover(|style| style.bg(theme.hover)))
        .text_color(text)
        .child(
            div()
                .id(SharedString::from(format!("chevron-{}", path.display())))
                .text_color(faint)
                .child(chevron)
                .on_click(cx.listener(move |view, _, _, cx| {
                    let id = view.workspace.clone();
                    let path = toggle_path.clone();
                    store::store(cx).update(cx, |store, cx| {
                        if let Some(project) = store.workspace_mut(&id).and_then(|state| state.project_mut(&path)) {
                            project.collapsed = !project.collapsed;
                        }
                        store.changed(cx);
                    });
                    cx.stop_propagation();
                })),
        )
        .child(div().text_color(if selected { theme.on_accent } else { tint }).child(icons::FOLDER))
        .child(renaming.unwrap_or_else(|| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .overflow_hidden()
                .child(div().min_w_0().truncate().child(name.clone()))
                .children(place.map(|place| place.label(fill, &theme).flex_1()))
                .into_any_element()
        }))
        .children(status.map(|status| div().flex_none().child(status)))
        .children(stat.filter(|stat| stat.added + stat.removed > 0).map(|stat| {
            div()
                .flex()
                .gap(px(4.0))
                .child(
                    div()
                        .text_color(if selected { theme.on_accent } else { theme.green })
                        .child(format!("+{}", stat.added)),
                )
                .child(
                    div()
                        .text_color(if selected { theme.on_accent } else { theme.red })
                        .child(format!("-{}", stat.removed)),
                )
        }))
        .on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
            if event.click_count() == 2 {
                crate::actions::begin_rename(view, Rename::Project(click_path.clone()), window, cx);
            } else {
                crate::actions::click_project(view, &click_path, window, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                let items = crate::actions::project_menu(view, &menu_path, cx);
                view.open_menu(event.position, items, cx);
            }),
        )
        .on_drag(dragged, |drag: &DraggedProject, _, _, cx| cx.new(|_| DragPreview(drag.title.clone())))
        .drag_over::<DraggedProject>(move |style, _, _, _| style.border_t_1().border_color(accent))
        .on_drop(cx.listener(move |view, drag: &DraggedProject, _, cx| {
            crate::actions::move_project(view, &drag.path, &drop_path, cx);
        }))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(selection))
        .on_drop(cx.listener(move |view, drag: &DraggedTab, window, cx| {
            crate::actions::move_tab(view, &drag.id, &drop_tab_path, None, window, cx);
        }))
        .into_any_element()
}

#[derive(Clone, Copy)]
pub struct Link {
    pub first: bool,
    pub last: bool,
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum SplitAction {
    Join,
    Leave,
}

fn gutter(link: Option<Link>, tick: bool, width: f32, theme: &crate::theme::Theme) -> gpui::Div {
    let x = px(width - 8.0);
    let gutter = div().relative().flex_none().w(px(width));
    let Some(link) = link else { return gutter };
    let color = if link.active { theme.accent } else { theme.faint };
    let half: gpui::Length = gpui::relative(0.5).into();
    let edge: gpui::Length = px(0.0).into();
    gutter
        .child(
            div()
                .absolute()
                .left(x)
                .w(px(2.0))
                .bg(color)
                .top(if link.first && tick { half } else { edge })
                .bottom(if link.last && tick { half } else { edge }),
        )
        .when(tick, |this| {
            this.child(div().absolute().left(x).top(gpui::relative(0.5)).mt(px(-1.0)).w(px(8.0)).h(px(2.0)).bg(color))
        })
}

pub const TINT: f32 = 0.14;
const NEST: f32 = 12.0;
const MAX_NEST: usize = 3;

pub fn stripe(color: Hsla) -> gpui::Div {
    div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(color)
}

fn parent_of(view: &WorkspaceView, id: &str, cx: &mut Context<WorkspaceView>) -> Option<(String, String)> {
    let store = view.store(cx);
    let parent = store.session(id)?.read(cx).subagent.as_ref()?.parent.clone();
    let title = store.session(&parent)?.read(cx).display_title();
    Some((parent, title))
}

fn tab_row(
    view: &WorkspaceView,
    project: &Project,
    info: TabInfo,
    selected: bool,
    link: Option<Link>,
    status: Option<AnyElement>,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let id = info.id.clone();
    let glyph_color = info.glyph.1.or(project.color).map(|color| color.color(theme.dark));
    let tint = info.color.map(|color| color.color(theme.dark));
    let renaming = rename_field(view, |target| matches!(target, Rename::Tab(tab) if *tab == id));
    let title_color = if selected {
        theme.on_accent
    } else if info.failed {
        theme.red
    } else if info.attention {
        theme.green
    } else if info.running {
        theme.text
    } else {
        theme.faint
    };
    let action = if link.is_some() {
        Some(SplitAction::Leave)
    } else {
        crate::splits_view::can_join(view, &id, cx).then_some(SplitAction::Join)
    };
    let (click_id, menu_id, drop_id, drop_project) = (id.clone(), id.clone(), id.clone(), project.path.clone());
    let action_id = id.clone();
    let dragged = DraggedTab { id: id.clone(), title: info.title.clone() };
    let accent = theme.accent;
    let fill = selected.then_some(theme.on_accent);
    let group = SharedString::from(format!("tab-row-{id}"));
    let inner = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(6.0))
        .pl(px(info.indent))
        .pr(px(8.0))
        .relative()
        .when(selected, |this| this.bg(theme.accent))
        .when(!selected, |this| {
            this.when_some(tint, |this, tint| this.bg(tint.opacity(TINT)))
                .group_hover(group.clone(), |style| style.bg(theme.hover))
        })
        .when_some(tint, |this, tint| this.child(stripe(tint)))
        .child(
            div()
                .text_color(if selected { theme.on_accent } else { glyph_color.unwrap_or(theme.muted) })
                .child(info.glyph.0),
        )
        .child(renaming.unwrap_or_else(|| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .overflow_hidden()
                .child(div().min_w_0().truncate().text_color(title_color).child(info.title.clone()))
                .children(info.place.as_ref().map(|place| match info.named {
                    true => place.label(fill, &theme).into_any_element(),
                    false => place.icon(format!("tab-place-{id}"), fill, &theme).into_any_element(),
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if selected { theme.on_accent } else { theme.faint })
                        .child(info.subtitle.clone()),
                )
                .into_any_element()
        }))
        .when(info.supervised, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("tab-nucleus-{id}")))
                    .text_color(if selected { theme.on_accent } else { theme.faint })
                    .child(icons::NUCLEUS)
                    .tooltip(ui::tooltip("Reports to the Nucleus")),
            )
        })
        .when(info.watched, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("tab-watched-{id}")))
                    .text_color(if selected { theme.on_accent } else { theme.accent })
                    .child(icons::EYE)
                    .tooltip(ui::tooltip("Watched over Uplink")),
            )
        })
        .children(info.parent.clone().map(|(parent, name)| {
            div()
                .id(SharedString::from(format!("tab-parent-{id}")))
                .flex_none()
                .max_w(px(72.0))
                .truncate()
                .text_color(if selected { theme.on_accent } else { theme.muted })
                .hover(|style| style.text_color(if selected { theme.on_accent } else { theme.accent }))
                .child(format!("{} {name}", icons::REPLY))
                .tooltip(ui::tooltip(format!("Subagent of {name}")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.select_tab(&parent, window, cx);
                    cx.stop_propagation();
                }))
        }))
        .children(status)
        .when(action.is_none(), |this| this.child(div().flex_none().invisible().child(icons::SPLIT)))
        .children(action.map(|action| {
            let (glyph, tip) = match action {
                SplitAction::Join => (icons::SPLIT, "Split with the shown tab"),
                SplitAction::Leave => (icons::UNSPLIT, "Remove from split"),
            };
            div()
                .id(SharedString::from(format!("tab-split-{id}")))
                .flex_none()
                .text_color(if selected { theme.on_accent } else { theme.muted })
                .invisible()
                .group_hover(group.clone(), |style| style.visible())
                .hover(|style| style.text_color(if selected { theme.on_accent } else { theme.accent }))
                .child(glyph)
                .tooltip(ui::tooltip(format!("{tip} {}", icons::secondary_click())))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, window, cx| {
                    match action {
                        SplitAction::Join => crate::splits_view::toggle(view, &action_id, window, cx),
                        SplitAction::Leave => crate::splits_view::detach(view, &action_id, window, cx),
                    }
                    cx.stop_propagation();
                }))
        }));
    let mut row = div()
        .id(SharedString::from(format!("tab-{id}")))
        .group(group)
        .flex()
        .child(gutter(link, true, info.gutter, &theme))
        .child(inner)
        .when_some(info.cache.clone(), |this, cache| this.tooltip(ui::tooltip(cache)))
        .on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
            if event.modifiers().secondary(cx) {
                crate::splits_view::toggle(view, &click_id, window, cx);
            } else if event.click_count() == 2 {
                crate::actions::begin_rename(view, Rename::Tab(click_id.clone()), window, cx);
            } else {
                view.select_tab(&click_id, window, cx);
            }
        }))
        .map(|row| {
            if crate::nucleus::shown(view, cx) {
                row.nucleus_menu(move |view, cx| {
                    let mut items = crate::nucleus_actions::session_menu(view, &menu_id, true, cx);
                    if !items.is_empty() {
                        items.push(crate::menu::Item::Separator);
                    }
                    items.extend(crate::actions::tab_menu(view, &menu_id, cx));
                    items
                })
            } else {
                row.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                        let items = crate::actions::tab_menu(view, &menu_id, cx);
                        view.open_menu(event.position, items, cx);
                    }),
                )
            }
        })
        .on_drag(dragged, |drag: &DraggedTab, _, _, cx| cx.new(|_| DragPreview(drag.title.clone())))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.border_t_1().border_color(accent))
        .on_drop(cx.listener(move |view, drag: &DraggedTab, window, cx| {
            crate::actions::move_tab(view, &drag.id, &drop_project, Some(drop_id.clone()), window, cx);
        }));
    if info.terminal {
        row = row.opacity(0.8);
    }
    row.into_any_element()
}

type Rows = Vec<(SharedString, AnyElement)>;

fn projects(view: &WorkspaceView, query: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Rows {
    let Some(state) = view.state(cx).cloned() else { return Vec::new() };
    let store = view.store(cx);
    let sessions: Vec<(String, gpui::Entity<Session>)> = state
        .all_projects()
        .flat_map(|project| project.tabs.iter())
        .filter_map(|id| store.session(id).map(|session| (id.clone(), session.clone())))
        .collect();
    let mut rows = Vec::new();
    for project in state.all_projects() {
        let project_hit = matches(query, &[&project.display_name(), &project.path.to_string_lossy()]);
        let tabs: Vec<&String> = project
            .tabs
            .iter()
            .filter(|id| {
                project_hit
                    || sessions.iter().find(|(tab, _)| tab == *id).is_some_and(|(_, session)| {
                        let texts = tab_texts(session.read(cx));
                        matches(query, &texts.iter().map(String::as_str).collect::<Vec<_>>())
                    })
            })
            .collect();
        if !project_hit && tabs.is_empty() {
            continue;
        }
        let loose = project.is_scratch();
        let collapsed = !loose && project.collapsed && query.trim().is_empty();
        if !loose {
            let selected = state.selected == Some(Selected::Project(project.path.clone()));
            let status = if collapsed { hidden_status(view, project, cx) } else { None };
            let key = SharedString::from(format!("project-{}", project.path.display()));
            let status = status.map(|status| faded(&key, status, selected, window, cx));
            rows.push((key, project_row(view, project, selected, status, cx)));
        }
        if collapsed {
            continue;
        }
        let selected_group = state.selected_tab().and_then(|selected| crate::splits::group(&state.layouts, selected));
        let group_of = |id: Option<&(String, usize)>| id.and_then(|(id, _)| crate::splits::group(&state.layouts, id));
        let ids: Vec<String> = tabs.iter().map(|id| (*id).clone()).collect();
        let tabs = crate::subagents::nest(&ids, &crate::subagents::parents(view.store(cx), &ids, cx));
        let width = match loose {
            false => 12.0,
            true if tabs.iter().any(|id| group_of(Some(id)).is_some()) => 10.0,
            true => 0.0,
        };
        let indent = if loose { 6.0 } else { 26.0 };
        for (index, (id, depth)) in tabs.iter().enumerate() {
            let Some((_, session)) = sessions.iter().find(|(tab, _)| tab == id) else { continue };
            let group = group_of(tabs.get(index));
            let link = group.map(|group| Link {
                first: group_of(index.checked_sub(1).and_then(|index| tabs.get(index))) != Some(group),
                last: group_of(tabs.get(index + 1)) != Some(group),
                active: selected_group == Some(group) && !state.file_shown(),
            });
            let selected = state.selected_tab() == Some(id.as_str());
            let theme = ui::theme(cx);
            let mut info = TabInfo::within(&state, session.read(cx), &theme, cx);
            info.gutter = width;
            info.indent = indent + NEST * (*depth).min(MAX_NEST) as f32;
            info.watched = crate::uplink::sidebar::watched(id, cx);
            info.parent = parent_of(view, id, cx).filter(|_| *depth == 0);
            let key = SharedString::from(format!("tab-{id}"));
            let status = info.status.take().map(|status| faded(&key, status, selected, window, cx));
            rows.push((key, tab_row(view, project, info, selected, link, status, cx)));
        }
    }
    rows
}

type BoardGroup = Vec<(String, gpui::Entity<Session>, PathBuf)>;

fn board(view: &WorkspaceView, query: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) -> Rows {
    let Some(state) = view.state(cx).cloned() else { return Vec::new() };
    let theme = ui::theme(cx);
    let store = view.store(cx);
    let mut groups: Vec<(&str, BoardGroup)> = vec![
        ("Failed", Vec::new()),
        ("Waiting", Vec::new()),
        ("Done", Vec::new()),
        ("Working", Vec::new()),
        ("Idle", Vec::new()),
    ];
    for project in state.all_projects() {
        for id in &project.tabs {
            let Some(session) = store.session(id) else { continue };
            let data = session.read(cx);
            let shown = data.is_running() || data.failed().is_some();
            if !shown || (data.kind != Kind::Agent && data.running_agent.is_none()) {
                continue;
            }
            if !matches(query, &[&data.display_title(), &project.display_name()]) {
                continue;
            }
            let index = match (data.activity, data.attention) {
                _ if data.failed().is_some() => 0,
                (Activity::Waiting, _) => 1,
                (_, true) => 2,
                (Activity::Working, _) => 3,
                _ => 4,
            };
            groups[index].1.push((id.clone(), session.clone(), project.path.clone()));
        }
    }
    let shown: Vec<String> = state.ordered_tabs();
    let mut remote: Vec<_> = match &state.host {
        Some(host) => crate::uplink::sidebar::agents(&host.key, &state.name, query, cx)
            .into_iter()
            .map(|(group, key, tab)| {
                let place = mark::of_tab(&tab, None, cx);
                (group, key, tab, place, None)
            })
            .collect(),
        None => crate::uplink::computers::agents(query, cx)
            .into_iter()
            .map(|(group, key, tab, place, project)| (group, key, tab, Some(place), Some(project)))
            .collect(),
    };
    remote.retain(|(_, key, tab, ..)| !shown.contains(&crate::uplink::mirror_id(key, &tab.id)));
    let opened: Vec<String> =
        crate::uplink::uplink(cx).map(|uplink| uplink.read(cx).mirrors.keys().cloned().collect()).unwrap_or_default();
    let mut rows = Vec::new();
    for (index, (title, items)) in groups.into_iter().enumerate() {
        let others: Vec<_> = remote.iter().filter(|(group, ..)| *group == index).collect();
        if items.is_empty() && others.is_empty() {
            continue;
        }
        rows.push((
            SharedString::from(format!("group-{title}")),
            div()
                .px(px(8.0))
                .pt(px(6.0))
                .text_color(theme.faint)
                .child(format!("{title} {}", items.len() + others.len()))
                .into_any_element(),
        ));
        let ids: Vec<String> = items.iter().map(|(id, ..)| id.clone()).collect();
        let order = crate::subagents::nest(&ids, &crate::subagents::parents(view.store(cx), &ids, cx));
        for (id, depth) in order {
            let Some((_, session, path)) = items.iter().find(|(item, ..)| *item == id) else { continue };
            let project = state.project(path).cloned().unwrap_or_default();
            let selected = state.selected_tab() == Some(id.as_str());
            let mut info = TabInfo::within(&state, session.read(cx), &theme, cx);
            info.named = true;
            info.indent += NEST * depth.min(MAX_NEST) as f32;
            let key = SharedString::from(format!("tab-{id}"));
            let status = info.status.take().map(|status| faded(&key, status, selected, window, cx));
            rows.push((key, tab_row(view, &project, info, selected, None, status, cx)));
        }
        for (_, key, tab, place, project) in others {
            let id = crate::uplink::mirror_id(key, &tab.id);
            let selected = state.selected_tab() == Some(id.as_str());
            let opened = opened.contains(&id);
            let row = crate::uplink::sidebar::tab_row(
                *key,
                tab,
                38.0,
                (selected, opened),
                place.as_ref(),
                project.clone(),
                cx,
            );
            rows.push((SharedString::from(format!("tab-{id}")), row));
        }
    }
    if rows.is_empty() {
        let empty = div().p(px(10.0)).text_color(theme.faint).child("no running agents").into_any_element();
        rows.push(("empty".into(), empty));
    }
    rows
}

fn history(view: &WorkspaceView, query: &str, cx: &mut Context<WorkspaceView>) -> Rows {
    if view.state(cx).is_some_and(|state| state.host.is_some()) {
        let rows = crate::uplink::remote_actions::history_rows(view, query, cx);
        return rows.into_iter().enumerate().map(|(index, row)| (index.to_string().into(), row)).collect();
    }
    let theme = ui::theme(cx);
    let Some(list) = view.store(cx).history.clone() else {
        let mark = div().p(px(10.0)).child(ui::loading("history-loading", "Loading", &theme));
        return vec![("loading".into(), mark.into_any_element())];
    };
    let mut elsewhere = crate::uplink::remote_actions::history_elsewhere(view, query, cx);
    elsewhere.sort_by_key(|(_, item, _)| std::cmp::Reverse(item.modified));
    let mut elsewhere = elsewhere.into_iter().peekable();
    let gap = |reason: String| {
        let row = div().px(px(8.0)).py(px(3.0)).text_color(theme.muted).child(reason.clone());
        (SharedString::from(reason), row.into_any_element())
    };
    let mut rows: Rows = crate::uplink::remote_actions::history_gaps(view, cx).into_iter().map(gap).collect();
    let there = |(owner, item, device): (_, crate::uplink::protocol::RemoteConversation, String), cx: &mut _| {
        let key = SharedString::from(format!("{device}-{}", item.id));
        (key, crate::uplink::remote_actions::history_row(view, owner, item, Some(device), cx))
    };
    for (index, conversation) in list.into_iter().enumerate() {
        let modified = conversation.modified.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        while let Some(newer) = elsewhere.next_if(|(_, item, _)| item.modified > modified) {
            rows.push(there(newer, cx));
        }
        let folder = crate::paths::display(&conversation.cwd);
        if !matches(query, &[&conversation.title, &folder]) {
            continue;
        }
        let age = relative_age(conversation.modified);
        let (item, menu_item) = (conversation.clone(), conversation.clone());
        let (glyph, color) = icons::agent(conversation.kind.command());
        let key = SharedString::from(format!("{}-{}", conversation.profile, conversation.id));
        rows.push((
            key,
            div()
                .id(("history", index))
                .flex()
                .flex_col()
                .px(px(8.0))
                .py(px(3.0))
                .hover(|style| style.bg(theme.hover))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(div().text_color(color.color(theme.dark)).child(glyph))
                        .child(div().flex_1().truncate().child(conversation.title.clone())),
                )
                .child(div().pl(px(20.0)).truncate().text_color(theme.faint).child(format!(
                    "{} · {age} · {folder}",
                    crate::settings::get(cx).agent_name(&conversation.profile)
                )))
                .on_click(cx.listener(move |view, _, window, cx| {
                    crate::actions::resume_anywhere(view, item.clone(), window, cx)
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                        view.open_menu(event.position, crate::actions::history_menu(&menu_item), cx);
                    }),
                )
                .into_any_element(),
        ));
    }
    for older in elsewhere {
        rows.push(there(older, cx));
    }
    if rows.is_empty() {
        let empty = div().p(px(10.0)).text_color(theme.faint).child("no conversations").into_any_element();
        rows.push(("no conversations".into(), empty));
    }
    rows
}

fn filter_row(kind: View, filter: Entity<TextInput>, cx: &mut Context<WorkspaceView>) -> impl IntoElement {
    let theme = ui::theme(cx);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(2.0))
        .border_t_1()
        .border_color(theme.border)
        .child(div().text_color(theme.faint).child("/"))
        .child(div().flex_1().min_w_0().child(filter))
        .when(kind == View::Projects, |this| {
            this.child(
                div()
                    .id("projects-add")
                    .px(px(4.0))
                    .text_color(theme.muted)
                    .hover(|style| style.text_color(theme.accent))
                    .child(icons::ADD)
                    .on_click(cx.listener(|view, event: &gpui::ClickEvent, _, cx| {
                        let items = crate::actions::add_menu(cx);
                        view.open_menu(event.position(), items, cx);
                    })),
            )
        })
}

pub fn render(
    view: &mut WorkspaceView,
    kind: View,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let Some(filter) = view.filters.get(&kind).cloned() else { return div().into_any_element() };
    let query = filter.read(cx).text.clone();
    let rows = match kind {
        View::Projects => projects(view, &query, window, cx),
        View::Agents => board(view, &query, window, cx),
        _ => history(view, &query, cx),
    };
    let (keys, rows): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let list = motion::list(SharedString::from(format!("sidebar-{kind:?}-{query}")), keys, window, cx);
    let rows = rows.into_iter().enumerate().map(|(index, row)| list.item(index, px(0.0), row));
    let empty_click = cx.listener(|view, _: &gpui::MouseDownEvent, window, cx| {
        view.select(None, window, cx);
    });
    let selection = theme.selection;
    let empty_menu = cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
        let items = crate::actions::workspace_menu(view, cx);
        view.open_menu(event.position, items, cx);
    });
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .id("sidebar-list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .py(px(4.0))
                .child(div().flex_none().child(list.mark()).children(rows))
                .child(
                    div()
                        .id("sidebar-empty")
                        .min_h(px(80.0))
                        .flex_1()
                        .on_mouse_down(MouseButton::Left, empty_click)
                        .on_mouse_down(MouseButton::Right, empty_menu)
                        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(selection))
                        .on_drop(cx.listener(|view, drag: &DraggedTab, window, cx| {
                            crate::actions::move_tab(view, &drag.id, std::path::Path::new(""), None, window, cx);
                        }))
                        .drag_over::<crate::file_ops::DraggedPath>(move |style, _, _, _| style.bg(selection))
                        .on_drop(cx.listener(|view, drag: &crate::file_ops::DraggedPath, window, cx| {
                            if drag.folder {
                                crate::actions::open_folder(view, drag.path.clone(), window, cx);
                            }
                        })),
                ),
        )
        .child(filter_row(kind, filter, cx))
        .into_any_element()
}
