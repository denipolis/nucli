use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, px,
};
use serde_json::Value;

use super::{nucleus, row, row_id};
use crate::agents::AgentProfile;
use crate::models::{self, State};
use crate::palette::{Item, Palette, Typed};
use crate::settings_list::Setting;
use crate::window::WorkspaceView;
use crate::{icons, settings, ui};

type Chosen = Rc<dyn Fn(&App) -> Vec<String>>;
type Store = Rc<dyn Fn(Vec<String>, &mut App)>;
pub type Open = Rc<dyn Fn(&mut WorkspaceView, &mut Window, &mut Context<WorkspaceView>)>;

#[derive(Clone)]
pub struct Picker {
    pub row: SharedString,
    pub agents: Vec<AgentProfile>,
    pub within: Vec<String>,
    pub none: &'static str,
    pub many: bool,
    pub chosen: Chosen,
    pub store: Store,
}

struct Offer {
    id: String,
    about: String,
    section: String,
}

pub fn takes_model(agent: &AgentProfile) -> bool {
    agent.is_launchable() && agent.kind().is_some_and(|kind| kind.model_flag().is_some())
}

pub fn text_of(value: &Value) -> Vec<String> {
    nucleus::names(value, &[])
}

fn toggled(mut chosen: Vec<String>, id: &str) -> Vec<String> {
    match chosen.iter().position(|known| known == id) {
        Some(at) => _ = chosen.remove(at),
        None => chosen.extend(id.split(',').map(str::trim).filter(|id| !id.is_empty()).map(String::from)),
    }
    let mut known = std::collections::HashSet::new();
    chosen.retain(|id| known.insert(id.clone()));
    chosen
}

fn first(mut chosen: Vec<String>, id: &str) -> Vec<String> {
    chosen.retain(|known| known != id);
    chosen.insert(0, id.into());
    chosen
}

impl Picker {
    fn offers(&self, cx: &App) -> Vec<Offer> {
        let mut offers: Vec<Offer> = Vec::new();
        for agent in &self.agents {
            for model in models::of(agent, cx) {
                let allowed = self.within.is_empty() || self.within.contains(&model.id);
                if !allowed || offers.iter().any(|offer| offer.id == model.id) {
                    continue;
                }
                let name = Some(&model.name).filter(|name| !name.is_empty() && **name != model.id);
                let about = Some(&model.about).filter(|about| !about.is_empty());
                offers.push(Offer {
                    id: model.id.clone(),
                    about: name.into_iter().chain(about).cloned().collect::<Vec<_>>().join(" · "),
                    section: if self.agents.len() > 1 { agent.name.clone() } else { model.group.clone() },
                });
            }
        }
        let unlisted = self.within.iter().filter(|id| !offers.iter().any(|offer| offer.id == **id));
        let unlisted: Vec<Offer> =
            unlisted.map(|id| Offer { id: id.clone(), about: String::new(), section: String::new() }).collect();
        unlisted.into_iter().chain(offers).collect()
    }

    fn note(&self, cx: &App) -> String {
        let named = |wanted: State| {
            let agents = self.agents.iter().filter(|agent| models::state(agent, cx) == wanted);
            agents.map(|agent| agent.name.as_str()).collect::<Vec<_>>().join(", ")
        };
        let (asking, silent, unused) = (named(State::Asking), named(State::Silent), named(State::Unused));
        if !asking.is_empty() {
            format!("{} Asking {asking} for the models", crate::spinner::MARK)
        } else if !silent.is_empty() && self.agents.len() == 1 {
            format!("No list from {silent}. Type a name")
        } else if !unused.is_empty() && self.agents.len() == 1 {
            format!("Start {unused} once for its list, or type a name")
        } else if self.many {
            let default = if cfg!(target_os = "macos") { icons::KEY_CMD } else { "ctrl" };
            let enter = icons::KEY_ENTER;
            format!("{} choose {enter}  {} default {default} {enter}", icons::CHECK, icons::STAR)
        } else {
            String::new()
        }
    }

    fn item(&self, id: &str, about: &str, chosen: &[String]) -> Item {
        let picked = chosen.iter().any(|known| known == id);
        let change = |next: fn(Vec<String>, &str) -> Vec<String>| {
            let (picker, id) = (self.clone(), id.to_string());
            move |_: &mut WorkspaceView, _: &mut Window, cx: &mut Context<WorkspaceView>| {
                let next = next((picker.chosen)(cx), &id);
                (picker.store)(next, cx);
            }
        };
        let mut item = match self.many {
            true => Item::new(id.to_string(), change(toggled)),
            false => Item::new(id.to_string(), change(|_, id| vec![id.into()])),
        };
        if self.many {
            item.alternate = Some(Rc::new(change(first)));
            item.star = picked.then(|| chosen.first().is_some_and(|known| known == id));
            item.stays = true;
        }
        item.id(about.to_string()).glyph(if picked { icons::CHECK } else { "" }, None)
    }

    fn items(&self, own: &RefCell<Vec<String>>, cx: &App) -> Vec<Item> {
        let chosen = (self.chosen)(cx);
        let offers = self.offers(cx);
        let mut own = own.borrow_mut();
        for id in &chosen {
            if !own.contains(id) {
                own.push(id.clone());
            }
        }
        let store = self.store.clone();
        let none = Item::new(self.none, move |_, _, cx| store(Vec::new(), cx))
            .glyph(if chosen.is_empty() { icons::CHECK } else { "" }, None);
        let missing = if self.within.is_empty() { "Not in the list" } else { "The Nucleus may not use it" };
        let unlisted = own.iter().filter(|id| !offers.iter().any(|offer| offer.id == **id));
        std::iter::once(none)
            .chain(unlisted.map(|id| self.item(id, "", &chosen).section(missing)))
            .chain(offers.iter().map(|offer| {
                let section = if offer.section.is_empty() { "Models" } else { &offer.section };
                self.item(&offer.id, &offer.about, &chosen).section(section.to_string())
            }))
            .collect()
    }

    pub fn open(&self, view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
        models::ensure(models::FRESH, cx);
        let live = {
            let (picker, own) = (self.clone(), RefCell::new(Vec::new()));
            Rc::new(move |cx: &App| (picker.items(&own, cx), picker.note(cx).into()))
        };
        let typed = self.within.is_empty().then(|| {
            let picker = self.clone();
            Rc::new(move |text: &str| picker.item(text, "Use this name", &[]).glyph(icons::EDIT, None)) as Typed
        });
        let spots = view.settings.as_ref().map(|page| page.spots.clone()).unwrap_or_default();
        let spot = spots.borrow().get(&self.row).copied().unwrap_or_default();
        let room = f32::from(window.viewport_size().width) - 16.0;
        let width = f32::from(spot.size.width).max(settings::within(window, cx).ui_font_size() * 44.0).min(room);
        let below = point(spot.left(), spot.bottom() + px(2.0));
        let title = if self.many { "Models" } else { "Model" };
        let palette = cx.new(|cx| Palette::picker(title, live, typed, cx).dropdown(below, width));
        view.show_palette(palette, window, cx);
    }

    pub fn opener(self) -> Open {
        Rc::new(move |view, window, cx| {
            if let Some(page) = &mut view.settings {
                page.selected = Some(self.row.clone());
            }
            self.open(view, window, cx)
        })
    }

    pub fn field(
        &self,
        view: &WorkspaceView,
        sheet: &row::Sheet,
        width: f32,
        changed: bool,
        cx: &Context<WorkspaceView>,
    ) -> AnyElement {
        let theme = &sheet.theme;
        let chosen = (self.chosen)(cx);
        let known = self.agents.iter().flat_map(|agent| models::of(agent, cx));
        let name = match &chosen[..] {
            [id] => known.into_iter().find(|model| model.id == *id && model.name != *id).map(|model| &model.name),
            _ => None,
        };
        let spots = view.settings.as_ref().map(|page| page.spots.clone()).unwrap_or_default();
        let (spot, open) = (self.row.clone(), self.clone().opener());
        let shown = if chosen.is_empty() { self.none.to_string() } else { chosen.join(", ") };
        row::frame(width, theme)
            .id(SharedString::from(format!("{}-models", self.row)))
            .relative()
            .flex()
            .flex_shrink(1.0)
            .gap(px(8.0))
            .hover(|style| style.border_color(theme.muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(name.is_none(), |this| this.flex_1())
                    .when(changed, |this| this.text_color(theme.accent))
                    .when(chosen.is_empty(), |this| this.text_color(theme.faint))
                    .child(shown),
            )
            .children(name.map(|name| div().flex_1().min_w_0().truncate().text_color(theme.faint).child(name.clone())))
            .child(div().flex_none().text_color(theme.muted).child(icons::CHEVRON_DOWN))
            .child(
                canvas(move |bounds, _, _| _ = spots.borrow_mut().insert(spot.clone(), bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .when(chosen.len() > 1, |this| {
                let list = format!("{}. {} is the default", chosen.join(", "), chosen[0]);
                this.tooltip(ui::tooltip(list))
            })
            .on_click(cx.listener(move |view, _, window, cx| {
                open(view, window, cx);
                cx.notify();
            }))
            .into_any_element()
    }
}

pub fn open_setting(
    view: &mut WorkspaceView,
    setting: &'static Setting,
    none: &'static str,
    workspace: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let scope = workspace.as_deref();
    let named = |key: &str| {
        let value = settings::value(scope, &["nucleus", key], cx);
        value.as_str().map(str::trim).filter(|name| !name.is_empty()).map(String::from)
    };
    let forks = setting.key == "nucleus.fork_model";
    let name = match forks {
        true => named("fork_profile").or_else(|| named("default_agent")).or_else(|| named("profile")),
        false => named("profile"),
    };
    let all = settings::get(cx).agents.iter().filter(|agent| takes_model(agent)).cloned().collect::<Vec<_>>();
    let only: Vec<_> = all.iter().filter(|agent| Some(&agent.id) == name.as_ref()).cloned().collect();
    let within = match &only[..] {
        [agent] if forks => text_of(&settings::value(scope, &["nucleus", "models", &agent.id], cx)),
        _ => Vec::new(),
    };
    let picker = Picker {
        row: row_id(setting, scope),
        agents: if only.is_empty() { all } else { only },
        within,
        none,
        many: false,
        chosen: {
            let workspace = workspace.clone();
            Rc::new(move |cx| {
                let value = setting.value(workspace.as_deref(), cx);
                value.as_str().map(str::trim).filter(|id| !id.is_empty()).map(String::from).into_iter().collect()
            })
        },
        store: Rc::new(move |ids, cx| {
            if let Some(value) = row::typed(setting, ids.first().map_or("", String::as_str)) {
                settings::set(workspace.as_deref(), &setting.path(), value, cx);
            }
        }),
    };
    picker.opener()(view, window, cx);
}

pub fn allowed(workspace: Option<String>, agent: &AgentProfile, row: SharedString) -> Picker {
    let name = agent.id.clone();
    Picker {
        row,
        agents: vec![agent.clone()],
        within: Vec::new(),
        none: "Any model",
        many: true,
        chosen: {
            let (workspace, name) = (workspace.clone(), name.clone());
            Rc::new(move |cx| text_of(&settings::value(workspace.as_deref(), &["nucleus", "models", &name], cx)))
        },
        store: Rc::new(move |ids, cx| {
            let path = ["nucleus", "models", name.as_str()];
            match workspace.as_deref() {
                None if ids.is_empty() => settings::reset(None, &path, cx),
                scope => settings::set(scope, &path, Value::from(ids), cx),
            };
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_order_of_chosen_models() {
        let chosen = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(toggled(chosen(&["a"]), "b"), ["a", "b"]);
        assert_eq!(toggled(chosen(&["a", "b"]), "a"), ["b"]);
        assert_eq!(toggled(chosen(&["a"]), "c, a, d"), ["a", "c", "d"]);
        assert_eq!(first(chosen(&["a", "b"]), "b"), ["b", "a"]);
        assert_eq!(first(chosen(&["a"]), "c"), ["c", "a"]);
    }
}
