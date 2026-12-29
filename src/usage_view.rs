use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use gpui::prelude::FluentBuilder;
use gpui::{
    Anchor, AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px, relative,
};

use crate::icons;
use crate::limit;
use crate::menu;
use crate::motion::{self, Pose};
use crate::settings;
use crate::theme::Theme;
use crate::ui;
use crate::usage;
use crate::usage_board::{self, Alert, Row, State};
use crate::window::WorkspaceView;

const PANEL_WIDTH: f32 = 500.0;
const PANEL_MARGIN: f32 = 16.0;
const RESET_WIDTH: f32 = 164.0;
const PERCENT_WIDTH: f32 = 40.0;
const GAP: f32 = 8.0;

fn collect(view: &WorkspaceView, cx: &Context<WorkspaceView>) -> Vec<Row> {
    let Some(host) = view.state(cx).and_then(|state| state.host.as_ref()) else {
        let own = usage_board::rows(cx);
        let there = elsewhere(view, &own, cx);
        return own.into_iter().chain(there).collect();
    };
    let link = crate::uplink::wire::decode_key(&host.key)
        .and_then(|key| crate::uplink::uplink(cx)?.read(cx).links.get(&key)?.catalog.clone());
    let mut rows = link.map(|catalog| catalog.usage.clone()).unwrap_or_default();
    for row in &mut rows {
        row.id = row.name.clone();
    }
    rows
}

fn elsewhere(view: &WorkspaceView, own: &[Row], cx: &Context<WorkspaceView>) -> Vec<Row> {
    let Some(uplink) = crate::uplink::uplink(cx).filter(|_| settings::get(cx).usage_limits) else { return Vec::new() };
    let uplink = uplink.read(cx);
    let store = view.store(cx);
    let tabs = view.state(cx).into_iter().flat_map(|state| state.all_projects()).flat_map(|project| &project.tabs);
    let tabs = tabs.filter_map(|tab| store.session(tab)?.read(cx).remote.as_ref()).map(|remote| remote.key);
    let mut keys: Vec<_> = tabs.collect();
    keys.sort();
    keys.dedup();
    let mut found: Vec<Row> = Vec::new();
    for key in keys {
        let Some(catalog) = uplink.links.get(&key).and_then(|link| link.catalog.as_ref()) else { continue };
        let device = uplink.device_name(&key);
        for row in catalog.usage.iter().filter(|row| !row.limits.is_empty()) {
            if own.iter().chain(&found).any(|known| usage_board::same_account(known, row)) {
                continue;
            }
            let (id, name) = (crate::uplink::mirror_id(&key, &row.name), format!("{} · {device}", row.name));
            found.push(Row { id, name, ..row.clone() });
        }
    }
    found
}

fn active_profiles(view: &WorkspaceView, cx: &Context<WorkspaceView>) -> HashSet<String> {
    let store = view.store(cx);
    let mut sessions: Vec<_> = view
        .state(cx)
        .into_iter()
        .flat_map(|state| state.all_projects())
        .flat_map(|project| project.tabs.iter().chain(&project.terminals))
        .filter_map(|id| store.session(id).cloned())
        .collect();
    sessions.extend(crate::nucleus::session(view, cx));
    let own = view.state(cx).is_some_and(|state| state.host.is_none());
    sessions
        .iter()
        .map(|session| session.read(cx))
        .filter(|session| session.is_running())
        .filter_map(|session| match &session.remote {
            Some(remote) if own => Some(crate::uplink::mirror_id(&remote.key, session.profile.as_ref()?)),
            _ => session.profile.clone(),
        })
        .collect()
}

fn age(seen: Option<SystemTime>) -> String {
    match seen.map(crate::history::relative_age) {
        Some(age) if age == "now" => age,
        Some(age) => format!("{age} ago"),
        None => String::new(),
    }
}

fn stale(seen: Option<SystemTime>) -> String {
    match seen {
        Some(_) => format!("stale · {}", age(seen)),
        None => "stale".to_string(),
    }
}

fn every(interval: Duration) -> String {
    match (interval.as_secs_f32() / 6.0).round() / 10.0 {
        1.0 => "refreshed every minute".into(),
        minutes => format!("refreshed every {minutes} minutes"),
    }
}

fn refresh(theme: &Theme, cx: &mut Context<WorkspaceView>) -> Div {
    let control = if usage::busy() {
        ui::loading("usage-refreshing", "Refreshing", theme).into_any_element()
    } else {
        div()
            .id("usage-refresh")
            .text_color(theme.muted)
            .hover(|style| style.text_color(theme.text))
            .child(icons::REFRESH)
            .tooltip(ui::tooltip("Refresh now, at most once a minute"))
            .on_click(cx.listener(|_, _, _, cx| {
                usage::ask();
                cx.notify();
            }))
            .into_any_element()
    };
    div().flex().gap(px(8.0)).child(every(usage::interval())).child(control)
}

pub fn button(view: &WorkspaceView, window: &Window, cx: &mut Context<WorkspaceView>) -> Option<AnyElement> {
    let rows = collect(view, cx);
    if rows.is_empty() {
        return None;
    }
    let theme = ui::theme(cx);
    let now = SystemTime::now();
    let (color, tip) = match usage_board::alert(&rows, &active_profiles(view, cx), settings::get(cx).limits.high(), now)
    {
        Some(Alert::Limited { name, until }) => (theme.red, format!("{name} {}", limit::status(until))),
        Some(Alert::Close { name, percent, window }) => {
            (theme.orange, format!("{name} used {percent}% of its {window} limit"))
        }
        None => (theme.muted, "Usage limits: no active agent is near its limit".to_string()),
    };
    let open = view.usage_open;
    let mut element = div()
        .id("usage")
        .occlude()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h_full()
        .px(px(8.0))
        .when(open, |this| this.bg(theme.hover))
        .hover(|style| style.bg(theme.hover))
        .child(div().text_color(color).child(icons::GAUGE))
        .tooltip(ui::tooltip(tip))
        .capture_any_mouse_down(cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
            if event.button == MouseButton::Left {
                view.usage_open = !view.usage_open;
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                let items = vec![
                    menu::copy("Copy Usage", usage_board::text(&collect(view, cx), SystemTime::now())),
                    menu::command("Settings…", "open_settings", cx),
                ];
                cx.stop_propagation();
                view.usage_open = false;
                view.open_menu(event.position, items, cx);
            }),
        );
    if let Some(pose) = view.usage_fade.pose() {
        let _layer = ui::within(ui::Layer::Popup);
        let width = (f32::from(window.viewport_size().width) - PANEL_MARGIN).min(PANEL_WIDTH);
        let own = view.state(cx).is_none_or(|state| state.host.is_none());
        let refresh = own.then(|| refresh(&theme, cx));
        element =
            element.child(div().absolute().right_0().bottom_0().child(panel(&rows, refresh, pose, width, now, cx)));
    }
    Some(element.into_any_element())
}

fn panel(
    rows: &[Row],
    refresh: Option<Div>,
    pose: Pose,
    width: f32,
    now: SystemTime,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let high = settings::get(cx).limits.high();
    let label_width = rows
        .iter()
        .filter(|row| matches!(row.state, State::Fresh | State::Stale))
        .flat_map(|row| row.limits.iter().map(|limit| limit.label().chars().count()))
        .max()
        .unwrap_or(2);
    let mark = settings::here(cx).ui_font_size() * 0.6 * 2.0;
    let mut list = div()
        .id("usage-list")
        .occlude()
        .w(px(width))
        .max_h(px(560.0))
        .overflow_y_scroll()
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        .when(pose.open, |this| {
            this.on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.usage_open = false;
                cx.notify();
            }))
        })
        .child(
            div()
                .flex()
                .justify_between()
                .px(px(10.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(theme.border)
                .text_color(theme.faint)
                .child("Usage limits")
                .children(refresh),
        );
    for (index, row) in rows.iter().enumerate() {
        list = list.child(profile(index, row, label_width, mark, high, now, &theme));
    }
    deferred(
        anchored()
            .anchor(Anchor::TopRight)
            .offset(point(px(0.0), px(1.0)))
            .snap_to_window_with_margin(px(8.0))
            .child(div().child(pose.show(list, -motion::NEAR))),
    )
    .with_priority(2)
    .into_any_element()
}

fn profile(
    index: usize,
    row: &Row,
    label_width: usize,
    mark: f32,
    high: u64,
    now: SystemTime,
    theme: &Theme,
) -> AnyElement {
    let (glyph, color) = icons::agent(&row.command);
    let color = row.color.unwrap_or(color).color(theme.dark);
    let below = |line: AnyElement| div().pl(px(mark + GAP)).child(line);
    let (badge, tone) = match (row.limited_until, row.state) {
        (Some(until), _) => (limit::status(until), theme.red),
        (None, State::Stale) => (stale(row.seen), theme.orange),
        (None, State::Fresh) => (age(row.seen), theme.faint),
        _ => (String::new(), theme.faint),
    };
    let mut block = div()
        .id(("usage-profile", index))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .px(px(10.0))
        .py(px(4.0))
        .border_b_1()
        .border_color(theme.border)
        .hover(|style| style.bg(theme.hover))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .gap(px(GAP))
                        .min_w_0()
                        .child(div().flex_none().w(px(mark)).text_color(color).child(glyph))
                        .child(div().text_color(theme.text).truncate().child(row.name.clone()))
                        .child(div().flex_none().text_color(theme.faint).child(row.kind.clone())),
                )
                .child(div().flex_none().text_color(tone).child(badge)),
        );
    match row.state {
        State::NoLimit => {
            block = block.child(below(line("local model", "∞ no limit", theme.green, theme)));
        }
        State::NotReported => {
            block = block.child(below(line("not reported", &row.hint, theme.faint, theme)));
        }
        State::Fresh | State::Stale => {
            for limit in &row.limits {
                block = block.child(limit_line(limit, label_width, row.state == State::Stale, high, now, theme));
            }
        }
    }
    block.into_any_element()
}

fn line(left: &str, right: &str, tone: Hsla, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .justify_between()
        .gap(px(12.0))
        .child(div().text_color(theme.faint).child(left.to_string()))
        .child(div().text_color(tone).child(right.to_string()))
        .into_any_element()
}

fn limit_line(
    limit: &crate::usage::Limit,
    label_width: usize,
    stale: bool,
    high: u64,
    now: SystemTime,
    theme: &Theme,
) -> AnyElement {
    let label = div().flex_none().text_color(theme.muted).child(format!("{:<label_width$}", limit.label()));
    if usage_board::passed(limit, now) {
        return div()
            .flex()
            .gap(px(GAP))
            .child(label)
            .child(div().text_color(theme.faint).child("reset passed"))
            .into_any_element();
    }
    let color = nucli_core::chips::level_from(limit.percent, high, theme);
    let reset = limit.resets.map(|resets| format!("resets {}", limit::until(resets))).unwrap_or_default();
    div()
        .flex()
        .items_center()
        .gap(px(GAP))
        .when(stale, |this| this.opacity(0.55))
        .child(label)
        .child(
            div()
                .flex_1()
                .min_w(px(40.0))
                .h(px(10.0))
                .bg(theme.border)
                .child(div().h_full().w(relative(limit.percent.min(100) as f32 / 100.0)).bg(color)),
        )
        .child(
            div()
                .flex_none()
                .w(px(PERCENT_WIDTH))
                .flex()
                .justify_end()
                .text_color(color)
                .child(format!("{}%", limit.percent)),
        )
        .child(div().flex_none().w(px(RESET_WIDTH)).flex().justify_end().text_color(theme.faint).child(reset))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_often_numbers_come() {
        let said = [60, 90, 300].map(|seconds| every(Duration::from_secs(seconds)));
        assert_eq!(said, ["refreshed every minute", "refreshed every 1.5 minutes", "refreshed every 5 minutes"]);
    }
}
