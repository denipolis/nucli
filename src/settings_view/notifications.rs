use std::path::PathBuf;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, ClickEvent, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    point, px,
};
use serde_json::Value;

use super::row::{Row, Sheet, act, icon, switch};
use super::{frame_row, offer_undo, row};
use crate::actions;
use crate::icons;
use crate::notices::Banner;
use crate::palette::{Item, Palette};
use crate::settings::{self, Alert};
use crate::settings_list::Setting;
use crate::store::{self, Store};
use crate::window::WorkspaceView;

#[derive(Clone, PartialEq, Debug)]
enum Place {
    Workspace(String),
    Project(String, PathBuf),
    Tab(String),
}

impl Place {
    fn set(&self, on: Option<bool>, cx: &mut App) {
        match self {
            Place::Workspace(id) => actions::set_workspace_notifications(id, on, cx),
            Place::Project(workspace, path) => actions::set_project_notifications(workspace, path, on, cx),
            Place::Tab(id) => actions::set_tab_notifications(id, on, cx),
        }
    }

    fn key(&self) -> String {
        match self {
            Place::Workspace(id) => format!("quiet-{id}"),
            Place::Project(workspace, path) => format!("quiet-{workspace}-{}", path.display()),
            Place::Tab(id) => format!("quiet-{id}"),
        }
    }

    fn glyph(&self) -> &'static str {
        match self {
            Place::Workspace(_) => icons::WINDOW,
            Place::Project(..) => icons::FOLDER,
            Place::Tab(_) => icons::TERMINAL,
        }
    }

    fn section(&self) -> &'static str {
        match self {
            Place::Workspace(_) => "Workspaces",
            Place::Project(..) => "Projects",
            Place::Tab(_) => "Tabs",
        }
    }
}

struct Spot {
    place: Place,
    name: String,
    within: String,
    own: Option<bool>,
}

fn spots(store: &Store, scope: Option<&str>, cx: &App) -> Vec<Spot> {
    let (mut workspaces, mut projects, mut tabs) = (Vec::new(), Vec::new(), Vec::new());
    for workspace in store.workspaces.iter().filter(|workspace| scope.is_none_or(|id| workspace.id == id)) {
        let id = &workspace.id;
        if scope.is_none() {
            workspaces.push(Spot {
                place: Place::Workspace(id.clone()),
                name: workspace.name.clone(),
                within: "Workspace".into(),
                own: workspace.notifications,
            });
        }
        for project in workspace.all_projects() {
            projects.push(Spot {
                place: Place::Project(id.clone(), project.path.clone()),
                name: if project.is_scratch() { "Tabs without a project".into() } else { project.display_name() },
                within: format!("Project in {}", workspace.name),
                own: project.notifications,
            });
        }
        for (tab, session) in &store.sessions {
            let Some(project) = workspace.project_of(tab) else { continue };
            let session = session.read(cx);
            tabs.push(Spot {
                place: Place::Tab(tab.clone()),
                name: session.display_title(),
                within: format!("Tab in {}, {}", project.display_name(), workspace.name),
                own: session.notifications,
            });
        }
    }
    tabs.sort_by(|one, other| (&one.within, &one.name).cmp(&(&other.within, &other.name)));
    workspaces.into_iter().chain(projects).chain(tabs).collect()
}

fn off(scope: Option<&str>, cx: &App) -> bool {
    let muted = scope.and_then(|id| store::store(cx).read(cx).workspace(id)?.notifications) == Some(false);
    muted || !settings::get(cx).notifications
}

pub fn events_heading(sheet: &mut Sheet) {
    let (theme, grid) = (sheet.theme.clone(), sheet.grid);
    let test = icon("test-notification", icons::BELL, "Send a test notification", &theme).on_click(|_, _, _| {
        let banner = Banner { title: "Nucli", place: "", text: "Notifications look like this", id: "" };
        crate::notify::post(&banner, true);
    });
    let column = |label: &'static str| div().flex_none().w(px(grid.char * 9.0)).child(label);
    sheet.place(
        "events",
        div()
            .flex()
            .items_center()
            .h(px(grid.row()))
            .mt(px(grid.line * 0.7))
            .text_color(theme.faint)
            .child(div().flex_none().w(px(grid.name)).child("Tell me when"))
            .child(column("Banner"))
            .child(column("Sound"))
            .child(div().flex_1().h(px(1.0)).bg(theme.border))
            .child(div().pl(px(10.0)).child(test))
            .into_any_element(),
    );
}

fn alert_value(alert: Alert) -> Value {
    serde_json::to_value(alert).unwrap_or_default()
}

pub fn event(sheet: &mut Sheet, setting: &'static Setting, cx: &Context<WorkspaceView>) {
    let (theme, grid) = (sheet.theme.clone(), sheet.grid);
    let alert: Alert = serde_json::from_value(setting.value(sheet.scope(), cx)).unwrap_or_default();
    let changed = setting.changed(sheet.scope(), cx);
    let cell = |name: &str, on: bool, next: Alert| {
        let workspace = sheet.workspace.clone();
        let control = switch(format!("{}-{name}", setting.key), on, changed, grid, &theme);
        div().flex().flex_none().w(px(grid.char * 9.0)).child(control.on_click(move |_, window, cx| {
            row::change(setting, workspace.as_deref(), alert_value(next), window, cx);
        }))
    };
    let banner = cell("banner", alert != Alert::Off, if alert == Alert::Off { Alert::Sound } else { Alert::Off });
    let sound = cell("sound", alert == Alert::Sound, if alert == Alert::Sound { Alert::Silent } else { Alert::Sound });
    let quiet = off(sheet.scope(), cx);
    let row = Row::new(setting.key, setting.name, div().flex().child(banner).child(sound))
        .note(setting.note)
        .help(setting.help);
    let row = frame_row(setting, row, sheet, cx).when(quiet, |row| row.dim(true));
    sheet.push(row, cx);
}

fn unmute(view: &mut WorkspaceView, place: &Place, name: &str, cx: &mut Context<WorkspaceView>) {
    place.set(None, cx);
    let muted = place.clone();
    offer_undo(view, format!("{name} notifies again"), move |cx| muted.set(Some(false), cx), cx);
}

fn mute_picker(
    view: &mut WorkspaceView,
    scope: Option<&str>,
    at: gpui::Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let items = spots(view.store(cx), scope, cx)
        .into_iter()
        .filter(|spot| spot.own != Some(false))
        .map(|spot| {
            let place = spot.place;
            Item::new(spot.name, {
                let place = place.clone();
                move |_, _, cx| place.set(Some(false), cx)
            })
            .subtitle(spot.within)
            .glyph(place.glyph(), None)
            .section(place.section())
        })
        .collect();
    let width = settings::within(window, cx).ui_font_size() * 30.0;
    let left = (f32::from(at.x) - width).max(8.0);
    let below = point(px(left), at.y + px(14.0));
    let palette = cx.new(|cx| Palette::new("Keep quiet", "type to filter", items, 0, cx).dropdown(below, width));
    view.show_palette(palette, window, cx);
}

pub fn quiet(sheet: &mut Sheet, cx: &Context<WorkspaceView>) {
    let (theme, grid) = (sheet.theme.clone(), sheet.grid);
    let scope = sheet.workspace.clone();
    let add = icon("quiet-add", icons::ADD, "Keep a workspace, project or tab quiet", &theme).on_click(cx.listener({
        let scope = scope.clone();
        move |view, event: &ClickEvent, window, cx| mute_picker(view, scope.as_deref(), event.position(), window, cx)
    }));
    sheet.heading("Quiet", vec![add.into_any_element()]);
    let muted: Vec<Spot> = spots(store::store(cx).read(cx), scope.as_deref(), cx)
        .into_iter()
        .filter(|spot| spot.own == Some(false))
        .collect();
    if muted.is_empty() {
        let text = "Nothing is muted. Add a workspace, project or tab here, or mute it in its own menu.";
        sheet.text(text, theme.faint);
    }
    for Spot { place, name, within, .. } in muted {
        let key = place.key();
        let control = switch(format!("{key}-switch"), false, false, grid, &theme).on_click(cx.listener({
            let (place, name) = (place.clone(), name.clone());
            move |view, _, _, cx| unmute(view, &place, &name, cx)
        }));
        let row = Row::new(key, name.clone(), control)
            .glyph(place.glyph(), theme.muted)
            .note(within)
            .act(act(move |_, view, _, cx| unmute(view, &place, &name, cx)));
        sheet.push(row, cx);
    }
}
