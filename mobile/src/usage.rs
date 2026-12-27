use std::time::{Duration, SystemTime};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Div, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px, relative,
};
use nucli_core::chips::{Limit, UsageRow, UsageState, duration, level};
use nucli_core::icons;
use nucli_core::session::Kind;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::Catalog;
use nucli_core::uplink::wire::Key;

use crate::home::Home;
use crate::nucleus::nucleus_of;
use crate::sheet::Sheet;
use crate::ui;

const OLD: Duration = Duration::from_secs(1200);
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

#[derive(Clone, Copy, PartialEq, Debug)]
struct Clock {
    month: usize,
    day: i32,
    hour: i32,
    minute: i32,
}

#[cfg(unix)]
fn clock(at: SystemTime) -> Option<Clock> {
    let seconds = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    let mut found = std::mem::MaybeUninit::<libc::tm>::zeroed();
    let found = unsafe { libc::localtime_r(&seconds, found.as_mut_ptr()).as_ref()? };
    Some(Clock { month: found.tm_mon as usize, day: found.tm_mday, hour: found.tm_hour, minute: found.tm_min })
}

#[cfg(not(unix))]
fn clock(_: SystemTime) -> Option<Clock> {
    None
}

fn time(at: Clock, today: Clock) -> String {
    let hours = format!("{}:{:02}", at.hour, at.minute);
    match (at.month, at.day) == (today.month, today.day) {
        true => hours,
        false => format!("{} {} {hours}", MONTHS[at.month.min(11)], at.day),
    }
}

fn resets(at: SystemTime, now: SystemTime) -> String {
    let left = at.duration_since(now).unwrap_or_default().as_secs();
    match clock(at).zip(clock(now)) {
        Some((at, today)) => time(at, today),
        None => format!("in {}", duration(left)),
    }
}

fn age(seen: Option<SystemTime>, now: SystemTime) -> (String, bool) {
    let Some(since) = seen.and_then(|seen| now.duration_since(seen).ok()) else { return Default::default() };
    let text = if since.as_secs() < 60 { "now".into() } else { format!("{} ago", duration(since.as_secs())) };
    (text, since > OLD)
}

fn passed(limit: &Limit, now: SystemTime) -> bool {
    limit.resets.is_some_and(|at| at <= now)
}

fn highest(rows: &[UsageRow], used: &[&str], now: SystemTime) -> Option<u64> {
    let numbers = |row: &UsageRow| {
        let limited = row.limited_until.is_some_and(|until| until > now);
        let open = row.limits.iter().filter(|limit| !passed(limit, now)).map(|limit| limit.percent).max();
        if limited { Some(100) } else { open }
    };
    let own = rows.iter().filter(|row| used.contains(&row.name.as_str())).filter_map(numbers).max();
    own.or_else(|| rows.iter().filter_map(numbers).max())
}

fn used<'a>(catalog: &'a Catalog, workspace: &str) -> Vec<&'a str> {
    let nucleus = nucleus_of(catalog, workspace).and_then(|nucleus| nucleus.tab.as_ref());
    let agents = catalog.tabs.iter().filter(|tab| tab.kind == Kind::Agent && tab.running);
    nucleus.into_iter().chain(agents).filter_map(|tab| tab.profile.as_deref()).collect()
}

impl Home {
    pub fn usage_button(&self, key: Key, workspace: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let catalog = self.link.read(cx).catalog(&key).filter(|catalog| !catalog.usage.is_empty())?;
        let percent = highest(&catalog.usage, &used(catalog, workspace), SystemTime::now());
        let color = percent.map_or(theme.muted, |percent| level(percent, theme));
        let button = ui::button("usage", icons::GAUGE, theme)
            .w_auto()
            .px(px(8.0))
            .gap(px(9.0))
            .text_color(color)
            .children(percent.map(|percent| div().text_size(ui::small()).child(format!("{percent}%"))))
            .on_click(cx.listener(|home, _, _, cx| home.show(Sheet::Usage, cx)));
        Some(button.into_any_element())
    }

    pub fn usage_view(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let view = div().flex().flex_col();
        let Some((key, _)) = self.here(cx) else { return view };
        let Some(catalog) = self.link.read(cx).catalog(&key).cloned() else { return view };
        let now = SystemTime::now();
        let shown = catalog.usage.iter().map(|row| profile(row, now, theme));
        view.children(shown)
    }
}

fn profile(row: &UsageRow, now: SystemTime, theme: &Theme) -> Div {
    let (glyph, color) = icons::agent(&row.command);
    let color = row.color.unwrap_or(color).color(theme.dark);
    let (age, old) = age(row.seen, now);
    let (badge, tone) = match row.limited_until.filter(|until| *until > now) {
        Some(until) => (format!("limited until {}", resets(until, now)), theme.red),
        None => (age, if old { theme.orange } else { theme.faint }),
    };
    let body = match row.state {
        UsageState::NoLimit => vec![note("A local model without limits", theme)],
        UsageState::NotReported if row.hint.is_empty() => vec![note("No numbers yet", theme)],
        UsageState::NotReported => vec![note(&format!("No numbers: {}", row.hint), theme)],
        UsageState::Fresh | UsageState::Stale => row.limits.iter().map(|limit| bar(limit, now, theme)).collect(),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(div().flex_none().text_color(color).child(glyph))
                .child(div().min_w_0().truncate().child(row.name.clone()))
                .child(div().flex_1())
                .child(div().flex_none().text_size(ui::small()).text_color(tone).child(badge)),
        )
        .children(body)
}

fn note(text: &str, theme: &Theme) -> Div {
    div().text_size(ui::small()).text_color(theme.faint).child(text.to_string())
}

fn bar(limit: &Limit, now: SystemTime, theme: &Theme) -> Div {
    let over = passed(limit, now);
    let percent = if over { 0 } else { limit.percent };
    let color = if over { theme.faint } else { level(percent, theme) };
    let reset = match limit.resets {
        Some(_) if over => "was reset".to_string(),
        Some(at) => format!("resets {}", resets(at, now)),
        None => String::new(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(ui::small())
        .child(div().flex_none().min_w(px(22.0)).text_color(theme.muted).child(limit.label()))
        .child(
            div()
                .flex_1()
                .min_w(px(40.0))
                .h(px(10.0))
                .bg(theme.border)
                .child(div().h_full().w(relative(percent.min(100) as f32 / 100.0)).bg(color)),
        )
        .child(div().flex_none().w(px(36.0)).flex().justify_end().text_color(color).child(format!("{percent}%")))
        .when(!reset.is_empty(), |this| {
            this.child(div().flex_none().w(px(136.0)).flex().justify_end().text_color(theme.faint).child(reset))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, percents: &[u64], resets: Option<SystemTime>) -> UsageRow {
        let limits = percents.iter().map(|&percent| Limit { minutes: 300, percent, resets, ..Default::default() });
        UsageRow { name: name.into(), limits: limits.collect(), state: UsageState::Fresh, ..Default::default() }
    }

    #[test]
    fn shows_the_highest_number_of_the_profiles_in_use() {
        let now = SystemTime::now();
        let later = Some(now + Duration::from_secs(600));
        let mut rows = [row("Garden", &[71, 24], later), row("Orchard", &[95], later)];
        assert_eq!(highest(&rows, &["Garden"], now), Some(71));
        assert_eq!(highest(&rows, &[], now), Some(95));
        rows[0].limits[0].resets = Some(now - Duration::from_secs(1));
        assert_eq!(highest(&rows, &["Garden"], now), Some(24));
        rows[0].limited_until = later;
        assert_eq!(highest(&rows, &["Garden"], now), Some(100));
        assert_eq!(highest(&[], &[], now), None);
    }

    #[test]
    fn only_numbers_of_long_ago_stand_out() {
        let now = SystemTime::now();
        let since = |seconds| age(Some(now - Duration::from_secs(seconds)), now);
        assert_eq!([since(5), since(70)], [("now".into(), false), ("1m ago".into(), false)]);
        assert_eq!(since(5000), ("1h 23m ago".into(), true));
        assert_eq!(age(None, now), (String::new(), false));
    }

    #[test]
    fn names_the_day_of_a_reset_that_is_not_today() {
        let at = |day, hour, minute| Clock { month: 11, day, hour, minute };
        assert_eq!(time(at(27, 23, 5), at(27, 9, 0)), "23:05");
        assert_eq!(time(at(28, 0, 30), at(27, 23, 0)), "Dec 28 0:30");
        if cfg!(unix) {
            assert!(clock(SystemTime::now()).is_some_and(|now| now.month < 12 && (1..=31).contains(&now.day)));
        }
    }
}
