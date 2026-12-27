use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::wire::Key;

use crate::agents::{glyph, project_name, status};
use crate::home::Home;
use crate::link::State;
use crate::mirror::Mirror;
use crate::{haptic, ui};

const KEYS: [(&str, &str); 11] = [
    ("escape", "esc"),
    ("tab", "tab"),
    ("shift-tab", "⇧tab"),
    ("up", "↑"),
    ("down", "↓"),
    ("left", "←"),
    ("right", "→"),
    ("home", "home"),
    ("end", "end"),
    ("pageup", "pgup"),
    ("pagedown", "pgdn"),
];

const SYMBOLS: [&str; 6] = ["/", "|", "~", "-", "`", "\\"];

impl Home {
    pub fn tab_header(&self, key: Key, tab: &str, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let link = self.link.read(cx);
        let device = link.device(&key).map(|device| device.name.clone()).unwrap_or_default();
        let catalog = link.catalog(&key);
        let remote = catalog.and_then(|catalog| catalog.tab(tab)).cloned();
        let project = catalog.zip(remote.as_ref()).map(|(catalog, tab)| project_name(catalog, &tab.project));
        let control = link.control(&key);
        let (state, color) = if link.state(&key) == State::Offline {
            (SharedString::from("offline"), theme.yellow)
        } else if link.state(&key) == State::Connecting {
            ("connecting".into(), theme.faint)
        } else if !link.is_watched(key, tab) {
            ("closed".into(), theme.yellow)
        } else if !control {
            ("view only".into(), theme.faint)
        } else {
            remote.as_ref().map_or(("".into(), theme.faint), |remote| status(remote, theme))
        };
        let (glyph, glyph_color) = remote.as_ref().map_or((icons::TERMINAL, None), glyph);
        let detail =
            match project.filter(|project| !project.is_empty() && remote.as_ref().is_some_and(|tab| !tab.nucleus)) {
                Some(project) => format!("{device} · {project}"),
                None => device,
            };
        let place = (key, tab.to_string());
        let raw = self.raw.contains(&place);
        let switch = link.chat_capable(&key, tab).then(|| {
            ui::button("switch", if raw { icons::CHAT } else { icons::TERMINAL }, theme).on_click(cx.listener(
                move |home, _, window, cx| {
                    haptic::select();
                    window.blur(cx);
                    if !home.raw.remove(&place) {
                        home.raw.insert(place.clone());
                    }
                    cx.notify();
                },
            ))
        });
        let scratch = catalog.is_some_and(|catalog| {
            let own = |project: &nucli_core::uplink::protocol::RemoteProject| {
                remote.as_ref().is_some_and(|tab| tab.project == project.path) && project.name.is_empty()
            };
            catalog.projects.iter().any(own)
        });
        let title = remote.as_ref().map(|remote| remote.title.clone()).unwrap_or_default();
        let detail = div()
            .flex()
            .gap(px(8.0))
            .child(div().min_w_0().truncate().child(detail))
            .child(div().flex_none().text_color(color).child(spinner::text(state)));
        let menu = remote.filter(|tab| control && !tab.nucleus).map(|tab| {
            ui::button("more", icons::ELLIPSIS, theme).on_click(cx.listener(move |home, _, _, cx| {
                let sheet = home.tab_menu(key, &tab, scratch);
                home.show(sheet, cx)
            }))
        });
        ui::bar(theme)
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(ui::mark(glyph, glyph_color.map_or(theme.muted, |color| color.color(theme.dark))))
            .child(ui::headline(title, detail, theme))
            .children(switch)
            .children(menu)
    }

    pub fn terminal(
        &mut self,
        mirror: Entity<Mirror>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, tab, ctrl, focused) = {
            let mirror = mirror.read(cx);
            (mirror.key, mirror.tab.clone(), mirror.ctrl, mirror.focused(window) && ui::keyboard_open(window))
        };
        let header = self.tab_header(key, &tab, theme, cx);
        let link = self.link.read(cx);
        let remote = link.catalog(&key).and_then(|catalog| catalog.tab(&tab)).cloned();
        let control = link.control(&key);
        let online = link.online.contains_key(&key);
        let mut keys = div().id("keys").flex().flex_1().min_w_0().items_center().overflow_x_scroll();
        let on_mirror = |action: fn(&mut Mirror, &mut Window, &mut Context<Mirror>)| {
            cx.listener(move |home: &mut Home, _, window, cx| {
                if let Some(mirror) = home.mirror(cx) {
                    mirror.update(cx, |mirror, cx| action(mirror, window, cx));
                }
            })
        };
        keys = keys.child(
            ui::key("ctrl", "ctrl", theme)
                .when(ctrl, |button| button.bg(theme.accent).text_color(theme.on_accent))
                .on_click(on_mirror(|mirror, _, cx| {
                    mirror.ctrl = !mirror.ctrl;
                    cx.notify();
                })),
        );
        for (name, label) in KEYS {
            keys = keys.child(ui::key(name, label, theme).on_click(cx.listener(move |home, _, _, cx| {
                if let Some(mirror) = home.mirror(cx) {
                    mirror.update(cx, |mirror, cx| mirror.press(name, cx));
                }
            })));
        }
        for symbol in SYMBOLS {
            keys = keys.child(ui::key(symbol, symbol, theme).on_click(cx.listener(move |home, _, _, cx| {
                if let Some(mirror) = home.mirror(cx) {
                    mirror.update(cx, |mirror, cx| mirror.type_text(symbol, cx));
                }
            })));
        }
        keys = keys.child(ui::key("paste", icons::PASTE, theme).on_click(on_mirror(|mirror, _, cx| mirror.paste(cx))));
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .px(px(4.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .child(keys)
            .child(div().flex_none().w(px(1.0)).h(px(24.0)).bg(theme.border))
            .child(ui::key("enter", icons::SEND, theme).on_click(cx.listener(|home, _, _, cx| {
                if let Some(mirror) = home.mirror(cx) {
                    mirror.update(cx, |mirror, cx| mirror.press("enter", cx));
                }
            })))
            .child(
                ui::key("keyboard", icons::KEYBOARD, theme)
                    .when(focused, |button| button.bg(theme.accent).text_color(theme.on_accent))
                    .on_click(on_mirror(|mirror, window, cx| {
                        mirror.toggle_keyboard(window, cx);
                        cx.notify();
                    })),
            );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(mirror))
            .children(remote.as_ref().filter(|_| online).and_then(|remote| crate::chips::row(remote, theme)))
            .when(control && online, |this| this.child(footer))
            .into_any_element()
    }
}
