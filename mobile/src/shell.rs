use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, ParentElement, Pixels, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px, rems,
};
use nucli_core::icons;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, RemoteWorkspace};
use nucli_core::uplink::wire::{self, Key};

use crate::agents::{Group, agents_in, group};
use crate::device::age;
use crate::home::{Home, Screen, Section};
use crate::link::State;
use crate::nucleus::nucleus_of;
use crate::sheet::Sheet;
use crate::{board, connect, haptic, prefs, ui};

pub fn workspaces(catalog: &Catalog) -> Vec<RemoteWorkspace> {
    if !catalog.workspaces.is_empty() {
        return catalog.workspaces.clone();
    }
    let mut found: Vec<RemoteWorkspace> = Vec::new();
    for project in &catalog.projects {
        if !found.iter().any(|workspace| workspace.name == project.workspace) {
            found.push(RemoteWorkspace { name: project.workspace.clone(), open: true, ..Default::default() });
        }
    }
    found
}

pub struct Needs {
    pub nucleus: usize,
    pub board: usize,
    pub agents: usize,
    pub asks: usize,
}

impl Needs {
    pub fn of(catalog: &Catalog, workspace: &str) -> Needs {
        let wants = |found: Group| usize::from(matches!(found, Group::Waiting | Group::Failed));
        let nucleus = nucleus_of(catalog, workspace);
        Needs {
            nucleus: nucleus.and_then(|nucleus| nucleus.tab.as_ref()).map_or(0, |tab| wants(group(tab))),
            board: nucleus.map_or(0, |nucleus| nucleus.reviews.len() + board::questions(nucleus)),
            agents: agents_in(catalog, workspace).map(|tab| wants(group(tab))).sum(),
            asks: connect::asks(catalog, workspace).len(),
        }
    }

    pub fn all(&self) -> usize {
        self.nucleus + self.board + self.agents + self.asks
    }

    fn section(&self, section: Section) -> usize {
        match section {
            Section::Nucleus => self.nucleus,
            Section::Board => self.board,
            Section::Agents => self.agents,
            Section::Projects => 0,
        }
    }
}

const SECTIONS: [(Section, &str, &str); 4] = [
    (Section::Nucleus, icons::NUCLEUS, "Nucleus"),
    (Section::Board, icons::PLAN, "Board"),
    (Section::Agents, icons::AGENT, "Agents"),
    (Section::Projects, icons::FOLDER, "Projects"),
];

fn chosen(all: &[RemoteWorkspace], wanted: &str) -> Option<String> {
    let known = all.iter().find(|workspace| workspace.name == wanted);
    known.or_else(|| all.iter().find(|workspace| workspace.open)).map(|workspace| workspace.name.clone())
}

impl Home {
    pub fn here(&self, cx: &Context<Self>) -> Option<(Key, String)> {
        let link = self.link.read(cx);
        let wanted = self.place.clone().filter(|(key, _)| link.device(key).is_some());
        let place = |key: Key, name: &str| chosen(&workspaces(link.catalog(&key)?), name).map(|name| (key, name));
        match wanted {
            Some((key, name)) => Some(place(key, &name).unwrap_or((key, name))),
            None => {
                let keys: Vec<Key> = link.devices.iter().filter_map(|device| device.public()).collect();
                let open = keys.iter().find_map(|key| place(*key, ""));
                open.or_else(|| keys.first().map(|key| (*key, String::new())))
            }
        }
    }

    pub fn shown_section(&self, cx: &Context<Self>) -> Section {
        match self.section {
            Section::Nucleus | Section::Board if !self.has_nucleus(cx) => Section::Agents,
            section => section,
        }
    }

    fn has_nucleus(&self, cx: &Context<Self>) -> bool {
        self.here(cx).is_some_and(|(key, workspace)| {
            self.link.read(cx).catalog(&key).is_some_and(|catalog| nucleus_of(catalog, &workspace).is_some())
        })
    }

    pub fn remember(&mut self, cx: &mut Context<Self>) {
        let (section, place) = (self.section, self.place.clone());
        let same = {
            let prefs = prefs::get(cx);
            let now = place.as_ref().map(|(key, name)| (wire::encode_key(key), name.clone())).unwrap_or_default();
            prefs.section == section && (prefs.computer.clone(), prefs.workspace.clone()) == now
        };
        if !same {
            prefs::update(cx, |prefs| {
                prefs.section = section;
                (prefs.computer, prefs.workspace) =
                    place.map(|(key, name)| (wire::encode_key(&key), name)).unwrap_or_default();
            });
        }
    }

    pub fn visit(&mut self, key: Key, workspace: String, window: &mut Window, cx: &mut Context<Self>) {
        self.place = Some((key, workspace));
        self.section_scrolls = Default::default();
        self.scroll = Default::default();
        self.home(self.section, window, cx);
    }

    pub fn bottom_bar(&self, theme: &Theme, bottom: Pixels, cx: &mut Context<Self>) -> Div {
        let shared = self.has_nucleus(cx);
        let needs = self.here(cx).and_then(|(key, workspace)| {
            self.link.read(cx).catalog(&key).map(|catalog| Needs::of(catalog, &workspace))
        });
        let current = if self.screen == Screen::Main { self.shown_section(cx) } else { Section::Projects };
        let tabs = SECTIONS
            .into_iter()
            .filter(|(section, ..)| shared || matches!(section, Section::Agents | Section::Projects))
            .map(|(section, glyph, label)| {
                let on = section == current;
                let count = needs.as_ref().map_or(0, |needs| needs.section(section));
                ui::focusable(label, theme)
                    .relative()
                    .flex_1()
                    .h(px(46.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .text_color(if on { theme.accent } else { theme.muted })
                    .active(|style| style.bg(theme.hover))
                    .when(on, |this| {
                        let line = div().absolute().top(px(-7.0)).left_0().right_0().h(px(2.0)).bg(theme.accent);
                        this.font_weight(FontWeight::BOLD).child(line)
                    })
                    .child(div().text_size(ui::large()).line_height(rems(1.45)).child(glyph))
                    .child(div().text_size(ui::tiny()).line_height(rems(0.95)).child(label))
                    .when(count > 0, |this| {
                        let badge = ui::badge(count, theme).absolute().top(px(3.0)).left(gpui::relative(0.58));
                        this.child(badge)
                    })
                    .on_click(cx.listener(move |home, _, window, cx| {
                        haptic::select();
                        home.home(section, window, cx)
                    }))
            });
        div()
            .flex_none()
            .flex()
            .h(px(ui::BAR) + bottom)
            .px(px(6.0))
            .pt(px(6.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.background)
            .children(tabs)
    }

    fn header(&self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let link = self.link.read(cx);
        let device = link.device(&key);
        let name = device.map(|device| device.name.clone()).unwrap_or_default();
        let glyph = icons::os(device.map_or("", |device| device.os.as_str()));
        let state = match link.state(&key) {
            State::Offline => link.catalog(&key).is_none().then_some(("offline", theme.orange)),
            State::Connecting => Some(("connecting", theme.muted)),
            State::Online if !link.control(&key) => Some(("view only", theme.muted)),
            State::Online => None,
        };
        let elsewhere: usize = link
            .online
            .iter()
            .flat_map(|(other, online)| {
                workspaces(&online.catalog)
                    .into_iter()
                    .filter(move |item| item.open && (*other != key || item.name != workspace))
                    .map(|item| Needs::of(&online.catalog, &item.name).all())
            })
            .sum();
        let control = link.control(&key);
        let title = if workspace.is_empty() { name.clone() } else { workspace.to_string() };
        ui::bar(theme)
            .pl(px(10.0))
            .child(
                ui::focusable("places", theme)
                    .flex_1()
                    .min_w_0()
                    .h(px(48.0))
                    .px(px(6.0))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .active(|style| style.bg(theme.hover))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(rems(1.13))
                                    .font_weight(FontWeight::BOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(ui::small())
                                    .text_color(theme.muted)
                                    .child(icons::CHEVRON_DOWN),
                            )
                            .when(elsewhere > 0, |this| this.child(ui::badge(elsewhere, theme))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(ui::small())
                            .text_color(theme.muted)
                            .child(div().flex_none().child(glyph))
                            .child(div().min_w_0().truncate().child(name))
                            .children(state.map(|(state, color)| div().flex_none().text_color(color).child(state))),
                    )
                    .on_click(cx.listener(|home, _, _, cx| home.show(Sheet::Places, cx))),
            )
            .child(
                ui::button("find", icons::SEARCH, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.open_find(window, cx))),
            )
            .when(control, |this| {
                this.child(
                    ui::button("create", icons::ADD, theme)
                        .on_click(cx.listener(|home, _, _, cx| home.show_create(None, cx))),
                )
            })
    }

    pub fn main(&mut self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((key, workspace)) = self.here(cx) else { return self.no_computers(theme, cx) };
        let header = self.header(key, &workspace, theme, cx);
        let catalog = self.link.read(cx).catalog(&key).cloned();
        let known = catalog.is_some();
        let section = self.shown_section(cx);
        let ask = catalog.as_ref().and_then(|catalog| self.connect_card(key, &workspace, catalog, theme, cx));
        let body = match catalog {
            None => self.offline(key, theme, cx),
            Some(catalog) => match section {
                Section::Nucleus => self.nucleus_section(key, &workspace, &catalog, theme, window, cx),
                Section::Board => self.board_section(key, &workspace, &catalog, theme, cx),
                Section::Agents => self.agents_section(key, &workspace, &catalog, theme, cx),
                Section::Projects => self.projects_section(key, &workspace, &catalog, theme, cx),
            },
        };
        let body = match known && self.pulls(section) {
            true => self.pullable(key, body, theme, window, cx).into_any_element(),
            false => body,
        };
        let strip = self.away_strip(key, theme, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .children(strip)
            .children(ask)
            .child(body)
            .into_any_element()
    }

    fn offline(&self, key: Key, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let link = self.link.read(cx);
        let Some(device) = link.device(&key) else { return div().into_any_element() };
        let trying = link.is_dialing(&key);
        let error = link.device_error(&key).map(str::to_string);
        let detail = format!("{} was last seen {}.", device.name, age(device.seen));
        ui::empty(icons::DISCONNECT, "The computer is offline", detail, theme)
            .children(error.map(|error| div().text_size(ui::small()).text_color(theme.faint).child(error)))
            .child(
                ui::secondary("retry", "", if trying { "Connecting" } else { "Try again" }, theme)
                    .mt(px(16.0))
                    .w(px(200.0))
                    .when(trying, |this| this.child(spinner::spinner()))
                    .on_click(cx.listener(move |home, _, _, cx| home.link.update(cx, |link, cx| link.retry(&key, cx)))),
            )
            .into_any_element()
    }

    fn no_computers(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header = ui::bar(theme).pl(px(10.0)).child(ui::title("Nucli Uplink")).child(
            ui::button("settings", icons::SETTINGS, theme)
                .on_click(cx.listener(|home, _, window, cx| home.go(Screen::Settings, window, cx))),
        );
        let detail = "Pair a computer that runs Nucli to see its projects and agents here.";
        div()
            .flex_1()
            .flex()
            .flex_col()
            .child(header)
            .child(
                ui::empty(icons::UPLINK, "No computers yet", detail, theme).child(
                    ui::primary("add-computer", icons::QR_SCAN, "Add a computer", theme)
                        .mt(px(16.0))
                        .w(px(240.0))
                        .on_click(cx.listener(|home, _, window, cx| home.go(Screen::Pair, window, cx))),
                ),
            )
            .into_any_element()
    }

    pub fn places_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let here = self.here(cx);
        let link = self.link.read(cx);
        let devices: Vec<_> = link
            .devices
            .iter()
            .filter_map(|device| {
                let key = device.public()?;
                Some((
                    key,
                    device.name.clone(),
                    device.os.clone(),
                    link.state(&key),
                    device.seen,
                    link.catalog(&key).cloned(),
                ))
            })
            .collect();
        let mut list = div().flex().flex_col();
        for (key, name, os, state, seen, catalog) in devices {
            let id = wire::encode_key(&key);
            let (state, color) = match state {
                State::Online => ("online".to_string(), theme.green),
                State::Connecting => ("connecting".to_string(), theme.muted),
                State::Offline => (format!("seen {}", age(seen)), theme.faint),
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .pl(px(16.0))
                    .pr(px(4.0))
                    .h(px(44.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(ui::small())
                    .child(div().flex_none().text_color(theme.muted).child(icons::os(&os)))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).child(name))
                    .child(div().flex_1().flex_none().text_color(color).child(state))
                    .child(div().flex_1())
                    .child(ui::button(SharedString::from(format!("device:{id}")), icons::ELLIPSIS, theme).on_click(
                        cx.listener(move |home, _, window, cx| {
                            home.dismiss();
                            home.go(Screen::Device(key), window, cx)
                        }),
                    )),
            );
            let Some(catalog) = catalog else { continue };
            let mut all = workspaces(&catalog);
            all.sort_by_key(|workspace| !workspace.open);
            for workspace in all {
                let on = here.as_ref().is_some_and(|(here, name)| *here == key && *name == workspace.name);
                list = list.child(self.place_row(key, &id, &catalog, &workspace, on, theme, cx));
            }
        }
        list.child(
            div()
                .flex()
                .gap(px(8.0))
                .p(px(12.0))
                .child(ui::secondary("add-computer", icons::QR_SCAN, "Add a computer", theme).flex_1().on_click(
                    cx.listener(|home, _, window, cx| {
                        home.dismiss();
                        home.go(Screen::Pair, window, cx)
                    }),
                ))
                .child(ui::secondary("settings", icons::SETTINGS, "Settings", theme).flex_1().on_click(cx.listener(
                    |home, _, window, cx| {
                        home.dismiss();
                        home.go(Screen::Settings, window, cx)
                    },
                ))),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn place_row(
        &self,
        key: Key,
        id: &str,
        catalog: &Catalog,
        workspace: &RemoteWorkspace,
        on: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let projects = catalog
            .projects
            .iter()
            .filter(|project| project.workspace == workspace.name && !project.name.is_empty())
            .count();
        let groups: Vec<Group> = agents_in(catalog, &workspace.name).map(group).collect();
        let needs = Needs::of(catalog, &workspace.name).all();
        let (quiet, strong) = if on { (theme.on_accent, theme.on_accent) } else { (theme.muted, theme.orange) };
        let state = div().flex_none().text_size(ui::small());
        let state = if !workspace.open {
            state.text_color(quiet).child("Open")
        } else if needs > 0 {
            state.text_color(strong).child(if needs == 1 { "1 needs you".into() } else { format!("{needs} need you") })
        } else if groups.contains(&Group::Working) && !on {
            state.child(spinner::spinner())
        } else if groups.contains(&Group::Done) {
            state.text_color(if on { theme.on_accent } else { theme.green }).child("done")
        } else {
            state
        };
        let detail = if workspace.open {
            format!("{} · {}", ui::count(projects, "project"), ui::count(groups.len(), "agent"))
        } else {
            "closed".into()
        };
        let (name, held, open) = (workspace.name.clone(), workspace.name.clone(), workspace.open);
        ui::row(SharedString::from(format!("place:{id}:{name}")), theme)
            .when(on, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .child(ui::mark(icons::WINDOW, quiet))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(workspace.name.clone()))
                    .child(div().truncate().text_size(ui::small()).text_color(quiet).child(detail)),
            )
            .child(state)
            .on_click(cx.listener(move |home, _, window, cx| {
                haptic::select();
                if open {
                    home.visit(key, name.clone(), window, cx)
                } else {
                    home.open_workspace(key, &name, window, cx)
                }
            }))
            .when(catalog.control, |this| {
                this.child(ui::hold(cx.listener(move |home, _, _, cx| {
                    let sheet = home.workspace_menu(key, &held, cx);
                    home.show(sheet, cx)
                })))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_chosen_workspace_while_it_exists() {
        let workspace = |name: &str, open| RemoteWorkspace { name: name.into(), open, ..Default::default() };
        let all = [workspace("Taxes", false), workspace("Harbor", true), workspace("Garden", true)];
        assert_eq!(chosen(&all, "Garden").as_deref(), Some("Garden"));
        assert_eq!(chosen(&all, "Taxes").as_deref(), Some("Taxes"));
        assert_eq!(chosen(&all, "Gone").as_deref(), Some("Harbor"));
        assert_eq!(chosen(&all[..1], "").as_deref(), None);
    }
}
