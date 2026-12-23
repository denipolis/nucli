use std::path::{Path, PathBuf};

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, ClickEvent, Context, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use super::row::{Press, Row, Sheet, act, icon};
use super::{offer_undo, search};
use crate::icons;
use crate::palette::{Item, Palette};
use crate::settings::{self, Feature, Isolate, project_scope};
use crate::settings_list::{Page, SETTINGS, Setting};
use crate::store::{self, Project, Store, Workspace};
use crate::ui;
use crate::window::WorkspaceView;
use crate::worktree::{good_prefix, leads_out};

pub struct Spot {
    path: PathBuf,
    name: String,
    within: Option<String>,
    color: Option<crate::theme::ItemColor>,
}

fn home<'a>(store: &'a Store, path: &Path) -> Option<(&'a Workspace, &'a Project)> {
    let workspace = store.workspace_of_project(path)?;
    Some((workspace, workspace.project(path)?))
}

fn place(store: &Store, path: PathBuf) -> Spot {
    match home(store, &path) {
        Some((workspace, project)) => {
            Spot { name: project.display_name(), within: Some(workspace.name.clone()), color: project.color, path }
        }
        None => {
            let name = path.file_name().map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy());
            Spot { name: name.into_owned(), within: None, color: None, path }
        }
    }
}

fn row_id(path: &Path) -> SharedString {
    project_scope(path).into()
}

pub fn spots(scope: Option<&str>, opened: &std::collections::HashSet<SharedString>, cx: &App) -> Vec<Spot> {
    let store = store::store(cx).read(cx);
    let own = settings::get(cx).projects.keys().map(PathBuf::from);
    let fresh = opened.iter().filter_map(|id| id.strip_prefix("project:")).map(PathBuf::from);
    let mut paths: Vec<PathBuf> = own.chain(fresh).collect();
    paths.sort();
    paths.dedup();
    let mut spots: Vec<Spot> = paths
        .into_iter()
        .filter(|path| scope.is_none_or(|scope| home(store, path).is_some_and(|(workspace, _)| workspace.id == scope)))
        .map(|path| place(store, path))
        .collect();
    spots.sort_by_key(|spot| (spot.within.is_none(), spot.name.to_lowercase()));
    spots
}

fn offered() -> impl Iterator<Item = &'static Setting> {
    let last = |setting: &&Setting| setting.key == "env";
    let shown = || SETTINGS.iter().filter(|setting| setting.per_project);
    shown().filter(move |setting| !last(setting)).chain(shown().filter(last))
}

fn open(view: &mut WorkspaceView, path: &Path, cx: &mut Context<WorkspaceView>) {
    if let Some(page) = &mut view.settings {
        page.opened.insert(row_id(path));
    }
    cx.notify();
}

pub fn show_project(view: &mut WorkspaceView, path: &Path, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    super::show(view, None, window, cx);
    let elsewhere =
        view.settings.as_ref().and_then(|page| page.scope.clone()).is_some_and(|scope| {
            view.store(cx).workspace_of_project(path).is_none_or(|workspace| workspace.id != scope)
        });
    if elsewhere {
        super::open_scope(view, None, cx);
    }
    open(view, path, cx);
    search::go(view, Page::Git, Some(row_id(path)), window, cx);
}

fn picker(
    view: &mut WorkspaceView,
    scope: Option<&str>,
    position: gpui::Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let listed: Vec<PathBuf> =
        view.settings.iter().flat_map(|page| spots(None, &page.opened, cx)).map(|spot| spot.path).collect();
    let theme = view.theme(cx);
    let items: Vec<Item> = view
        .store(cx)
        .workspaces
        .iter()
        .filter(|workspace| scope.is_none_or(|scope| scope == workspace.id))
        .flat_map(|workspace| workspace.projects.iter().map(move |project| (workspace, project)))
        .filter(|(_, project)| !listed.contains(&project.path))
        .map(|(workspace, project)| {
            let path = project.path.clone();
            let color = project.color.map_or(theme.muted, |color| color.color(theme.dark));
            Item::new(project.display_name(), move |view, window, cx| show_project(view, &path, window, cx))
                .subtitle(crate::paths::display(&project.path))
                .detail(if scope.is_none() { workspace.name.clone() } else { String::new() })
                .glyph(icons::FOLDER, Some(color))
        })
        .collect();
    let title = if items.is_empty() { "No other project is open" } else { "Settings for a project" };
    let palette = cx.new(|cx| Palette::new(title, "type to filter", items, 0, cx).anchored(position));
    view.show_palette(palette, window, cx);
}

fn remove(view: &mut WorkspaceView, path: &Path, name: &str, cx: &mut Context<WorkspaceView>) {
    let key = path.to_string_lossy().into_owned();
    if let Some(page) = &mut view.settings {
        page.opened.remove(&row_id(path));
    }
    if let Some(layer) = settings::forget_project(&key, cx) {
        let undo = move |cx: &mut App| settings::restore_project(&key, layer.clone(), cx);
        offer_undo(view, format!("{name} uses the settings of its workspace"), undo, cx);
    }
    cx.notify();
}

pub fn projects(view: &mut WorkspaceView, sheet: &mut Sheet, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let theme = sheet.theme.clone();
    if !sheet.searching {
        let scope = sheet.workspace.clone();
        let add = icon("projects-add", icons::ADD, "Give a project its own settings", &theme).on_click(cx.listener(
            move |view, event: &ClickEvent, window, cx| picker(view, scope.as_deref(), event.position(), window, cx),
        ));
        sheet.heading("Projects", vec![add.into_any_element()]);
    }
    let spots = spots(sheet.scope(), &sheet.opened, cx);
    if spots.is_empty() && !sheet.searching {
        sheet.text("Every project uses the settings above. Add one to give it its own.", theme.faint);
    }
    for spot in spots {
        if !sheet.searching || sheet.wants(&spot.name) {
            project(view, sheet, spot, window, cx);
        }
    }
}

pub fn found(query: &str, changed_only: bool, scope: Option<&str>, cx: &App) -> bool {
    let named = |spot: &Spot| crate::settings_list::found(&spot.name, query);
    (changed_only || !query.is_empty()) && spots(scope, &Default::default(), cx).iter().any(named)
}

pub fn count(scope: Option<&str>, cx: &App) -> usize {
    spots(scope, &Default::default(), cx).len()
}

fn project(
    view: &mut WorkspaceView,
    sheet: &mut Sheet,
    spot: Spot,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let theme = sheet.theme.clone();
    let id = row_id(&spot.path);
    let own: Vec<&str> = offered()
        .filter(|setting| settings::is_set(Some(&id), &setting.path(), cx))
        .map(|setting| setting.name)
        .collect();
    let opened = sheet.opened.contains(&id);
    let toggle = {
        let id = id.clone();
        move |press: Press, view: &mut WorkspaceView, cx: &mut Context<WorkspaceView>| {
            let Some(page) = &mut view.settings else { return };
            match press {
                Press::More => _ = page.opened.insert(id.clone()),
                Press::Less => _ = page.opened.remove(&id),
                Press::Open | Press::Toggle => {
                    if !page.opened.remove(&id) {
                        page.opened.insert(id.clone());
                    }
                }
            }
            cx.notify();
        }
    };
    let summary = match own.as_slice() {
        [] => "Nothing of its own yet".to_string(),
        [first, second, third, rest @ ..] if !rest.is_empty() => format!("{first}, {second}, {third} +{}", rest.len()),
        names => names.join(", "),
    };
    let control = div()
        .id("toggle")
        .flex()
        .gap(px(8.0))
        .max_w_full()
        .text_color(if own.is_empty() { theme.faint } else { theme.accent })
        .hover(|style| style.text_color(theme.text))
        .child(div().flex_none().text_color(theme.muted).child(if opened {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        }))
        .child(div().min_w_0().truncate().child(summary))
        .on_click(cx.listener({
            let toggle = toggle.clone();
            move |view, _, _, cx| toggle(Press::Toggle, view, cx)
        }));
    let color = spot.color.map_or(theme.muted, |color| color.color(theme.dark));
    let tip = crate::paths::display(&spot.path);
    let forget = icon("forget", icons::CLOSE, "Use the settings of its workspace", &theme).on_click(cx.listener({
        let (path, name) = (spot.path.clone(), spot.name.clone());
        move |view, _, _, cx| remove(view, &path, &name, cx)
    }));
    let row = Row::new(id.clone(), spot.name.clone(), control)
        .glyph(icons::FOLDER, color)
        .help(tip)
        .act(act(move |press, view, _, cx| toggle(press, view, cx)))
        .when(sheet.workspace.is_none(), |row| match &spot.within {
            Some(workspace) => row.note(workspace.clone()),
            None => row.note("Not open"),
        })
        .icon(forget);
    sheet.push(row, cx);
    if !opened {
        return;
    }
    let indent = 18.0;
    let (scope, grid, query, from) =
        (sheet.workspace.replace(id.to_string()), sheet.grid, std::mem::take(&mut sheet.query), sheet.body.len());
    sheet.grid.name -= indent + 1.0;
    for setting in offered() {
        if setting.key == "env" {
            super::terminal::environment(view, sheet, setting, window, cx);
        } else {
            super::setting_row(view, sheet, setting, window, cx);
        }
    }
    (sheet.workspace, sheet.grid, sheet.query) = (scope, grid, query);
    let rows: Vec<_> = sheet.body.drain(from..).collect();
    let block = div().ml(px(indent)).mb(px(6.0)).border_l_1().border_color(theme.border).children(rows);
    sheet.place(format!("{id}-settings"), block.into_any_element());
}

pub fn note(
    setting: &Setting,
    scope: Option<&str>,
    typed: &str,
    sheet: &Sheet,
    cx: &App,
) -> Option<(String, Option<Hsla>)> {
    let theme = &sheet.theme;
    match setting.key {
        "worktrees.branch_prefix" => {
            let prefix = typed.trim();
            Some(if good_prefix(prefix) {
                (format!("New branches look like {prefix}fix-login"), None)
            } else {
                ("No branch can start like this".into(), Some(theme.red))
            })
        }
        "worktrees.copy" => {
            let entries = crate::search::patterns(typed);
            let out = entries.into_iter().find(|entry| leads_out(entry))?;
            Some((format!("{out} leads out of the project"), Some(theme.red)))
        }
        "worktrees.setup" if !typed.trim().is_empty() && !settings::is_project(scope) => {
            Some(("In every project, new ones too".into(), None))
        }
        "worktrees.isolate" => {
            let value = setting.value(scope, cx);
            let project = scope.filter(|scope| settings::is_project(Some(scope)));
            let workspace = project.map_or_else(|| scope.map(String::from), |scope| settings::parent(scope, cx));
            let nucleus = &workspace.as_deref().map_or_else(|| settings::get(cx), |id| settings::of(cx, id)).nucleus;
            let every = serde_json::to_value(Isolate::Every).is_ok_and(|every| every == value);
            (every && !nucleus.on(Feature::Worktrees)).then(|| ("Off on the Nucleus page".into(), Some(theme.orange)))
        }
        _ => None,
    }
}

pub fn mark(setting: &Setting, sheet: &Sheet, cx: &App) -> Option<gpui::Stateful<gpui::Div>> {
    if !setting.per_project || settings::is_project(sheet.scope()) {
        return None;
    }
    let path = setting.path();
    let own: Vec<Spot> = spots(sheet.scope(), &Default::default(), cx)
        .into_iter()
        .filter(|spot| settings::is_set(Some(&project_scope(&spot.path)), &path, cx))
        .collect();
    let first = own.first()?.path.clone();
    let names: Vec<&str> = own.iter().map(|spot| spot.name.as_str()).collect();
    let tip = format!("Different in {}", names.join(", "));
    let (theme, accent) = (&sheet.theme, sheet.theme.accent);
    Some(
        div()
            .id("own-projects")
            .flex_none()
            .px(px(4.0))
            .text_color(theme.faint)
            .hover(move |style| style.text_color(accent))
            .child(format!("{} {}", icons::FOLDER, own.len()))
            .tooltip(ui::tooltip(tip))
            .on_click(move |_, window, cx| {
                if let Some(Some(view)) = window.root::<WorkspaceView>() {
                    view.update(cx, |view, cx| show_project(view, &first, window, cx));
                }
            }),
    )
}
