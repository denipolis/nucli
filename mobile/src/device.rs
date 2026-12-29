use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::Response;
use nucli_core::uplink::wire::{self, Key};

use crate::home::Home;
use crate::ui;

pub fn seen(seconds: u64) -> String {
    if seconds == 0 { "never connected".into() } else { format!("seen {}", age(seconds)) }
}

pub fn age(seconds: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let elapsed = now.saturating_sub(seconds);
    match elapsed {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", elapsed / 60),
        3600..86400 => format!("{} h ago", elapsed / 3600),
        _ => format!("{} days ago", elapsed / 86400),
    }
}

fn system(os: &str) -> &str {
    match os {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        "ios" => "iOS",
        "android" => "Android",
        "" => "unknown",
        other => other,
    }
}

impl Home {
    pub fn device(&mut self, key: Key, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let link = self.link.read(cx);
        let Some(device) = link.device(&key).cloned() else {
            return div().into_any_element();
        };
        let address = link.address(&key);
        let (state, color) = match &address {
            Some(address) => (format!("Online · {address}"), theme.green),
            None => (format!("{} · {}", link.device_error(&key).unwrap_or("offline"), seen(device.seen)), theme.faint),
        };
        let online = address.is_some();
        let tabs = link.online.get(&key).map_or(0, |online| online.catalog.tabs.len());
        let mismatch = link.online.get(&key).and_then(|online| online.hello.mismatch());
        let (member, open, controls) =
            (device.member, link.is_open(&device), link.role().is_some_and(|role| role.controls()));
        let (label, about) = match member {
            true => (
                "Remove from the network",
                "Every computer drops it at once. Use this when a device is lost or stolen, it works while the device is off too.",
            ),
            false => (
                "Forget this computer",
                "Forgetting removes the pairing on both sides when the computer is online. Pair again to reconnect.",
            ),
        };
        let forgetting = self.forgetting == Some(key);
        let along = || self.link.read(cx).roster.takes_along(&device.key, None);
        let along = Some(()).filter(|_| forgetting && member).and_then(|_| along());
        let about = along.map_or_else(|| about.to_string(), |along| format!("{about} {along}"));
        let header = ui::bar(theme)
            .child(
                ui::button("back", icons::CHEVRON_LEFT, theme)
                    .on_click(cx.listener(|home, _, window, cx| home.back(window, cx))),
            )
            .child(div().flex_none().text_color(theme.accent).child(icons::os(&device.os)))
            .child(ui::title(device.name.clone()));
        let body = div()
            .flex()
            .flex_col()
            .child(ui::section("Status", theme))
            .child(ui::label_value("State", div().text_color(color).child(state), theme))
            .when_some(mismatch, |this, mismatch| {
                this.child(ui::label_value("Version", div().text_color(theme.orange).child(mismatch), theme))
            })
            .child(ui::label_value("Shared tabs", div().child(format!("{tabs}")), theme))
            .child(ui::label_value("System", div().child(system(&device.os).to_string()), theme))
            .child(ui::label_value("Fingerprint", div().child(wire::fingerprint(&key)), theme))
            .when(device.paired > 0, |this| {
                this.child(ui::label_value("Paired", div().child(age(device.paired)), theme))
            })
            .when(open, |this| this.child(self.keep_awake(key, theme, cx)))
            .when(member, |this| {
                this.child(ui::section("In the network", theme)).child(self.role_row(
                    device.key.clone(),
                    device.os.clone(),
                    device.name.clone(),
                    theme,
                    cx,
                ))
            })
            .child(ui::section("Also reach it at", theme))
            .child(div().px(px(16.0)).pt(px(12.0)).child(self.reach.clone()))
            .child(ui::hint(
                "For networks where the phone does not find it by itself, such as a VPN. Nucli also remembers the addresses that worked.",
                theme,
            ))
            .when(!device.addresses.is_empty(), |this| {
                this.child(ui::hint(format!("Worked before: {}", device.addresses.join(", ")), theme))
            })
            .when(!member || controls, |this| this.child(ui::section(if member { "Lost or not needed" } else { "This computer" }, theme)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .pt(px(12.0))
                    .pb(px(24.0))
                    .when(online, |this| {
                        this.child(ui::secondary("disconnect", icons::DISCONNECT, "Disconnect", theme).on_click(cx.listener(
                            move |home, _, _, cx| home.link.update(cx, |link, cx| link.disconnect(&key, cx)),
                        )))
                    })
                    .when(!member || controls, |this| this.child(
                        div()
                            .id("forget")
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(ui::ROW))
                            .border_1()
                            .border_color(theme.red)
                            .text_color(if forgetting { theme.background } else { theme.red })
                            .when(forgetting, |this| this.bg(theme.red))
                            .child(format!("{} {}", icons::TRASH, if forgetting { "Tap again to do it" } else { label }))
                            .on_click(cx.listener(move |home, _, window, cx| {
                                if home.forgetting == Some(key) {
                                    match home.link.update(cx, |link, cx| link.throw_out(&key, cx)) {
                                        Ok(()) => home.back(window, cx),
                                        Err(reason) => home.say(reason),
                                    }
                                } else {
                                    home.forgetting = Some(key);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().text_size(ui::small()).text_color(theme.faint).child(about))),
            );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(ui::scroll("device", &self.scroll).child(body))
            .into_any_element()
    }

    pub fn keep_awake(&self, key: Key, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let online = self.link.read(cx).online.get(&key).filter(|online| !online.outbox.is_closed());
        let on = online.and_then(|online| online.catalog.keep_awake);
        let request = online.and_then(|online| online.catalog.keep_awake_request());
        let state = match (online.is_some(), on, request.is_some()) {
            (_, Some(true), true) => "On",
            (_, Some(false), true) => "Off",
            (_, Some(true), false) => "On · View only",
            (_, Some(false), false) => "Off · View only",
            (true, None, _) => "Unavailable",
            (false, None, _) => "Offline",
        };
        ui::row("keep-awake", theme)
            .child(match on {
                Some(true) => ui::mark(icons::COFFEE, theme.accent),
                _ => ui::mark(icons::COFFEE_OUTLINE, theme.faint),
            })
            .child(div().flex_1().child("Keep awake"))
            .child(state)
            .when_some(request, |this, request| {
                this.on_click(cx.listener(move |home, _, _, cx| {
                    if home.link.read(cx).online.get(&key).is_none_or(|online| {
                        online.outbox.is_closed() || online.catalog.keep_awake_request().as_ref() != Some(&request)
                    }) {
                        return;
                    }
                    home.notice = None;
                    home.fetch(
                        key,
                        request.clone(),
                        move |home, response| {
                            if let Response::Failed { reason } = response {
                                home.notice = Some(reason);
                            }
                        },
                        cx,
                    );
                }))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_never_connected_has_no_age() {
        assert_eq!(seen(0), "never connected");
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(seen(now - 7200), "seen 2 h ago");
    }
}
