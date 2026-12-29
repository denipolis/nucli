use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::devices::Device;
use super::mark::{self, Elsewhere};
use super::protocol::RemoteTab;
use super::wire::Key;
use super::{Uplink, mirror_id};
use crate::menu::{self, Item};
use crate::session::{Activity, Kind};
use crate::sidebar::{TINT, matches, stripe};
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;
use crate::{icons, spinner};

pub fn status_glyph(tab: &RemoteTab, theme: &Theme) -> Option<(SharedString, Hsla)> {
    if !tab.running {
        return tab.failed.then(|| (icons::CROSS.into(), theme.red));
    }
    match tab.activity {
        Activity::Waiting => Some((icons::QUESTION.into(), theme.orange)),
        Activity::Working if tab.retry().is_some() => Some((spinner::MARK.into(), theme.red)),
        Activity::Working => Some((spinner::MARK.into(), theme.accent)),
        Activity::Idle if tab.stopped().is_some() => Some((icons::CROSS.into(), theme.red)),
        Activity::Idle if tab.limited_until().is_some() => Some((icons::LIMITS.into(), theme.orange)),
        Activity::Idle => tab.attention.then(|| (icons::CHECK.into(), theme.green)),
    }
}

fn tab_glyph(tab: &RemoteTab) -> (&'static str, Option<crate::theme::ItemColor>) {
    match (&tab.agent, tab.kind) {
        (Some(agent), _) => {
            let (glyph, color) = icons::agent(agent);
            (glyph, Some(color))
        }
        (None, Kind::Agent) => (icons::AGENT, None),
        _ => (icons::TERMINAL, None),
    }
}

pub fn seen(device: &Device) -> String {
    if device.seen == 0 {
        return "never connected".into();
    }
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(device.seen);
    format!("seen {}", crate::history::relative_age(time))
}

pub fn tab_row(
    key: Key,
    tab: &RemoteTab,
    indent: f32,
    (selected, opened): (bool, bool),
    place: Option<&Elsewhere>,
    project: Option<String>,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let (glyph, glyph_color) = tab_glyph(tab);
    let tint = tab.color.map(|color| color.color(theme.dark));
    let title_color = if selected {
        theme.on_accent
    } else if tab.stopped().is_some() {
        theme.red
    } else if tab.attention {
        theme.green
    } else if tab.running {
        theme.text
    } else {
        theme.faint
    };
    let subtitle = match project {
        Some(project) => project,
        None if tab.stopped().is_some() => "failed".into(),
        None if !tab.running => "exited".into(),
        None => match tab.limited_until() {
            Some(at) => crate::limit::status(at),
            None => tab.program.clone().filter(|program| !tab.title.contains(program.as_str())).unwrap_or_default(),
        },
    };
    let (open_id, menu_id) = (tab.id.clone(), tab.id.clone());
    let title = tab.title.clone();
    div()
        .id(SharedString::from(format!("uplink-tab-{}", mirror_id(&key, &tab.id))))
        .relative()
        .flex()
        .items_center()
        .gap(px(6.0))
        .pl(px(indent))
        .pr(px(8.0))
        .when(selected, |this| this.bg(theme.accent))
        .when(!selected, |this| {
            this.when_some(tint, |this, tint| this.bg(tint.opacity(TINT))).hover(|style| style.bg(theme.hover))
        })
        .when_some(tint, |this, tint| this.child(stripe(tint)))
        .child(
            div()
                .text_color(if selected {
                    theme.on_accent
                } else {
                    glyph_color.map(|color| color.color(theme.dark)).unwrap_or(theme.muted)
                })
                .child(glyph),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .overflow_hidden()
                .child(div().min_w_0().truncate().text_color(title_color).child(tab.title.clone()))
                .children(place.map(|place| place.label(selected.then_some(theme.on_accent), &theme)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(if selected { theme.on_accent } else { theme.faint })
                        .child(subtitle),
                ),
        )
        .when(opened && !selected, |this| this.child(div().text_color(theme.accent).child(icons::EYE)))
        .children(status_glyph(tab, &theme).map(|(glyph, color)| {
            div().text_color(if selected { theme.on_accent } else { color }).child(spinner::text(glyph))
        }))
        .on_click(cx.listener(move |view, _, _, cx| {
            let workspace = view.workspace.clone();
            if let Some(uplink) = super::uplink(cx) {
                uplink.update(cx, |uplink, cx| uplink.open_mirror(key, &open_id, &workspace, cx));
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                let open = menu_id.clone();
                let mut items = vec![menu::action("Open", move |view, _, cx| {
                    let workspace = view.workspace.clone();
                    if let Some(uplink) = super::uplink(cx) {
                        uplink.update(cx, |uplink, cx| uplink.open_mirror(key, &open, &workspace, cx));
                    }
                })];
                items.push(Item::Separator);
                items.push(menu::copy("Copy Title", title.clone()));
                view.open_menu(event.position, items, cx);
            }),
        )
        .into_any_element()
}

pub fn agents(host: &str, workspace: &str, query: &str, cx: &App) -> Vec<(usize, Key, RemoteTab)> {
    let Some(entity) = super::uplink(cx).filter(|_| Uplink::enabled(cx)) else { return Vec::new() };
    let uplink = entity.read(cx);
    let Some((key, catalog)) = uplink
        .links
        .iter()
        .find(|(key, _)| super::wire::encode_key(key) == host)
        .and_then(|(key, link)| Some((*key, link.catalog.as_ref()?)))
    else {
        return Vec::new();
    };
    let mut agents = Vec::new();
    for tab in catalog.tabs.iter().filter(|tab| tab.workspace == workspace) {
        let shown = tab.running || tab.stopped().is_some();
        if !shown || (tab.kind != Kind::Agent && tab.agent.is_none()) {
            continue;
        }
        let project = catalog
            .projects
            .iter()
            .find(|project| project.path == tab.project)
            .map(|project| project.name.as_str())
            .unwrap_or_default();
        if !matches(query, &[&tab.title, project]) {
            continue;
        }
        let group = match (tab.activity, tab.attention) {
            _ if tab.stopped().is_some() => 0,
            (Activity::Waiting, _) => 1,
            (_, true) => 2,
            (Activity::Working, _) => 3,
            _ => 4,
        };
        agents.push((group, key, tab.clone()));
    }
    agents.sort_by(|a, b| a.2.title.cmp(&b.2.title));
    agents
}

pub fn watched(id: &str, cx: &App) -> bool {
    super::uplink(cx).is_some_and(|uplink| !uplink.read(cx).watchers_of(id).is_empty())
}

pub fn palette_items(theme: &Theme, cx: &App) -> Vec<crate::palette::Item> {
    let Some(entity) = super::uplink(cx).filter(|_| Uplink::enabled(cx)) else { return Vec::new() };
    let uplink = entity.read(cx);
    let mut items = Vec::new();
    for (key, link) in &uplink.links {
        let Some(catalog) = &link.catalog else { continue };
        let device = uplink.device_name(key);
        for tab in &catalog.tabs {
            let project = catalog
                .projects
                .iter()
                .find(|project| project.path == tab.project)
                .map(|project| project.name.clone())
                .filter(|name| !name.is_empty());
            let (glyph, color) = tab_glyph(tab);
            let pick = format!("tab:{}", mirror_id(key, &tab.id));
            let (key, id) = (*key, tab.id.clone());
            items.push(
                crate::palette::Item::new(tab.title.clone(), move |view, _, cx| {
                    let workspace = view.workspace.clone();
                    if let Some(uplink) = super::uplink(cx) {
                        uplink.update(cx, |uplink, cx| uplink.open_mirror(key, &id, &workspace, cx));
                    }
                })
                .subtitle(project.unwrap_or_default())
                .place(mark::of_tab(tab, Some(&device), cx))
                .keywords(vec![device.clone()])
                .glyph(glyph, color.map(|color| color.color(theme.dark)))
                .kind(crate::palette::Kind::Tab, pick)
                .rank(7),
            );
        }
    }
    items.extend(workspace_items(cx));
    items
}

pub fn workspace_items(cx: &App) -> Vec<crate::palette::Item> {
    let Some(entity) = super::uplink(cx).filter(|_| Uplink::enabled(cx)) else { return Vec::new() };
    let uplink = entity.read(cx);
    let mut items = Vec::new();
    for (key, link) in &uplink.links {
        let Some(catalog) = &link.catalog else { continue };
        let device = uplink.device_name(key);
        for workspace in &catalog.workspaces {
            let tabs = catalog.tabs.iter().filter(|tab| tab.workspace == workspace.name).count();
            let pick = format!("workspace:{}", mirror_id(key, &workspace.name));
            let (key, name) = (*key, workspace.name.clone());
            items.push(
                crate::palette::Item::new(format!("{device} › {}", workspace.name), move |_, _, cx| {
                    open_workspace(key, name.clone(), cx)
                })
                .subtitle(format!(
                    "{tabs} shared {}{}",
                    if tabs == 1 { "tab" } else { "tabs" },
                    if workspace.open { "" } else { ", closed there" }
                ))
                .glyph(icons::UPLINK, None)
                .kind(crate::palette::Kind::Workspace, pick)
                .rank(6),
            );
        }
    }
    items
}

pub fn workspace_menu_items(view: &WorkspaceView, cx: &App) -> Vec<Item> {
    let Some(entity) = super::uplink(cx).filter(|_| Uplink::enabled(cx)) else { return Vec::new() };
    let uplink = entity.read(cx);
    let current = view.state(cx).and_then(|state| Some((state.host.as_ref()?.key.clone(), state.name.clone())));
    let mut devices: Vec<_> = uplink
        .links
        .iter()
        .filter_map(|(key, link)| Some((uplink.device_name(key), *key, link.catalog.as_ref()?)))
        .filter(|(_, _, catalog)| !catalog.workspaces.is_empty())
        .collect();
    devices.sort_by(|a, b| a.0.cmp(&b.0));
    let mut items = Vec::new();
    for (device, key, catalog) in devices {
        let encoded = super::wire::encode_key(&key);
        items.push(Item::Header(device.into()));
        for workspace in &catalog.workspaces {
            let here = current.as_ref().is_some_and(|(host, name)| *host == encoded && *name == workspace.name);
            let label = if here {
                format!("● {}", workspace.name)
            } else if workspace.open {
                format!("  {}", workspace.name)
            } else {
                format!("  {} (closed)", workspace.name)
            };
            let name = workspace.name.clone();
            items.push(menu::action(label, move |_, _, cx| open_workspace(key, name.clone(), cx)));
        }
    }
    items
}

pub fn open_workspace(key: Key, name: String, cx: &mut App) {
    cx.defer(move |cx| {
        let Some(uplink) = super::uplink(cx) else { return };
        if key == *uplink.read(cx).identity() {
            let own = crate::store::store(cx).read(cx).workspaces.iter().find(|state| state.name == name);
            if let Some(id) = own.map(|state| state.id.clone()) {
                crate::window::open(&id, cx);
            }
            return;
        }
        let catalog = uplink.read(cx).links.get(&key).and_then(|link| link.catalog.as_ref());
        let closed = catalog.is_some_and(|catalog| {
            catalog.control && catalog.workspaces.iter().any(|state| state.name == name && !state.open)
        });
        let id = uplink.update(cx, |uplink, cx| uplink.open_remote(key, &name, cx));
        crate::window::open(&id, cx);
        if closed {
            super::remote_actions::open_there(id, key, name, cx).detach();
        }
    });
}
