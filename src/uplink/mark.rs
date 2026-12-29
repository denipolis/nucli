use gpui::{
    App, Div, Hsla, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    px,
};

use super::protocol::RemoteTab;
use super::{place, wire};
use crate::session::Session;
use crate::store::{Project, Workspace};
use crate::theme::Theme;
use crate::{icons, ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Online,
    Offline,
    Shut,
    Closed,
}

impl Reach {
    fn of(project: &Project) -> Reach {
        match (project.offline, project.shut, project.closed) {
            (true, ..) => Reach::Offline,
            (_, true, _) => Reach::Shut,
            (.., true) => Reach::Closed,
            _ => Reach::Online,
        }
    }

    fn words(self) -> Option<&'static str> {
        match self {
            Reach::Online => None,
            Reach::Offline => Some("offline"),
            Reach::Shut => Some("not open"),
            Reach::Closed => Some("closed"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    pub name: String,
    pub reach: Reach,
}

impl Elsewhere {
    pub fn online(name: &str) -> Elsewhere {
        Elsewhere { name: name.into(), reach: Reach::Online }
    }

    pub fn cut_off(&self) -> bool {
        matches!(self.reach, Reach::Offline | Reach::Shut)
    }

    pub fn glyph(&self) -> &'static str {
        icons::elsewhere(self.cut_off())
    }

    pub fn words(&self) -> String {
        match self.reach.words() {
            Some(reach) => format!("{}, {reach}", self.name),
            None => self.name.clone(),
        }
    }

    pub fn text(&self) -> String {
        icons::on(&self.words(), self.cut_off())
    }

    pub fn color(&self, theme: &Theme) -> Hsla {
        if self.cut_off() { theme.faint } else { theme.blue }
    }

    pub fn icon(&self, id: impl Into<SharedString>, fill: Option<Hsla>, theme: &Theme) -> Stateful<Div> {
        div()
            .id(id.into())
            .flex_none()
            .text_color(fill.unwrap_or(self.color(theme)))
            .child(self.glyph())
            .tooltip(ui::tooltip(format!("On {}", self.words())))
    }

    pub fn label(&self, fill: Option<Hsla>, theme: &Theme) -> Div {
        div()
            .flex()
            .min_w_0()
            .gap(px(7.0))
            .child(div().flex_none().text_color(fill.unwrap_or(self.color(theme))).child(self.glyph()))
            .child(div().min_w_0().truncate().text_color(fill.unwrap_or(theme.muted)).child(self.words()))
    }
}

fn is_own(path: &std::path::Path, name: &str, cx: &App) -> bool {
    match place::owner(path) {
        Some(owner) => super::uplink(cx).is_some_and(|uplink| *uplink.read(cx).identity() == owner),
        None => crate::settings::get(cx).uplink.device_name() == name,
    }
}

pub fn of_session(state: &Workspace, session: &Session, cx: &App) -> Option<Elsewhere> {
    let remote = session.remote.as_ref()?;
    let project = state.project_of(&session.id).filter(|project| !project.is_scratch());
    let relayed = remote.computer.clone().or_else(|| project?.computer.clone());
    let direct = state.host.is_none().then(|| remote.device.clone());
    let name = relayed.or(direct).filter(|name| !is_own(&remote.home(), name, cx))?;
    let project = project.map_or(Reach::Online, Reach::of);
    let reach = if session.out_of_reach() { Reach::Offline } else { project };
    Some(Elsewhere { name, reach })
}

pub fn of_tab(tab: &RemoteTab, device: Option<&str>, cx: &App) -> Option<Elsewhere> {
    let name = tab.computer.as_deref().or(device)?;
    let path = std::path::Path::new(&tab.project);
    let reach = if tab.offline { Reach::Offline } else { Reach::Online };
    (tab.computer.is_none() || !is_own(path, name, cx)).then(|| Elsewhere { name: name.into(), reach })
}

pub fn of_project(state: &Workspace, project: &Project, cx: &App) -> Option<Elsewhere> {
    let name = match &state.host {
        Some(_) => project.computer.clone()?,
        None => {
            let (uplink, away) = (super::uplink(cx)?.read(cx), project.away()?);
            let owner = place::owner(&project.path).filter(|key| uplink.device(key).is_some());
            uplink.device_name(&owner.unwrap_or(away))
        }
    };
    if is_own(&project.path, &name, cx) {
        return None;
    }
    Some(Elsewhere { name, reach: Reach::of(project) })
}

pub fn of_path(state: &Workspace, path: &std::path::Path, cx: &App) -> Option<Elsewhere> {
    of_project(state, state.project(path).filter(|project| !project.is_scratch())?, cx)
}

pub fn of_name(state: &Workspace, name: &str, cx: &App) -> Option<Elsewhere> {
    let named = state.projects.iter().filter(|project| project.display_name() == name);
    let mut places = named.map(|project| of_project(state, project, cx)).collect::<Vec<_>>();
    places.pop().flatten().filter(|_| places.is_empty())
}

pub fn of_window(state: &Workspace, cx: &App) -> Option<Elsewhere> {
    let host = state.host.as_ref()?;
    let linked = wire::decode_key(&host.key).is_some_and(|key| super::is_linked(&key, cx));
    Some(Elsewhere { name: host.device.clone(), reach: if linked { Reach::Online } else { Reach::Offline } })
}
