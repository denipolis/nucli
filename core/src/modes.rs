use gpui::Hsla;

use crate::theme::Theme;

pub const MANUAL: &str = "manual";
pub const ACCEPT: &str = "accept edits";
pub const PLAN: &str = "plan";
pub const AUTO: &str = "auto";
pub const DEFAULT: &str = "default";
pub const SKIP: &str = "bypass permissions";

const ORDER: [&str; 5] = [AUTO, MANUAL, DEFAULT, PLAN, ACCEPT];

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: String,
    pub current: bool,
    pub open: bool,
}

pub fn name(shown: &str) -> &str {
    shown.trim_end_matches(" mode")
}

pub fn crosses(cycle: &[String], now: &str, target: &str) -> bool {
    let start = cycle.iter().position(|mode| mode == now).map_or(0, |at| at + 1);
    let ahead = cycle.iter().cycle().skip(start).take(cycle.len());
    ahead.take_while(|mode| *mode != target).any(|mode| mode == SKIP && mode != now)
}

pub fn choices(cycle: &[String], now: &str) -> Vec<Choice> {
    let mut names: Vec<&str> = cycle.iter().map(String::as_str).collect();
    names.sort_by_key(|name| ORDER.iter().position(|known| known == name).unwrap_or(ORDER.len()));
    if !names.contains(&now) {
        names.push(now);
    }
    let choice = |name: &str| {
        let current = name == now;
        Choice { name: name.to_string(), current, open: current || !crosses(cycle, now, name) }
    };
    names.into_iter().map(choice).collect()
}

pub fn color(name: &str, theme: &Theme) -> Hsla {
    match name {
        PLAN => theme.blue,
        ACCEPT => theme.yellow,
        AUTO => theme.green,
        SKIP => theme.red,
        _ => theme.muted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cycle(skip: bool) -> Vec<String> {
        let all = [MANUAL, ACCEPT, PLAN, SKIP, AUTO];
        all.into_iter().filter(|mode| skip || *mode != SKIP).map(String::from).collect()
    }

    fn open(skip: bool, now: &str) -> Vec<String> {
        choices(&cycle(skip), now).into_iter().filter(|choice| choice.open).map(|choice| choice.name).collect()
    }

    #[test]
    fn lists_the_modes_with_the_current_one_marked() {
        let listed = choices(&cycle(false), PLAN);
        assert_eq!(listed.iter().map(|choice| choice.name.as_str()).collect::<Vec<_>>(), [AUTO, MANUAL, PLAN, ACCEPT]);
        assert_eq!(
            listed.iter().filter(|choice| choice.current).map(|choice| &choice.name).collect::<Vec<_>>(),
            [PLAN]
        );
        assert!(listed.iter().all(|choice| choice.open));
        let strange = choices(&cycle(false), "don't ask");
        assert!(strange.last().is_some_and(|choice| choice.current && choice.name == "don't ask"));
        assert!(strange.iter().all(|choice| choice.open));
    }

    #[test]
    fn never_passes_through_the_mode_that_skips_permissions() {
        assert_eq!(open(true, PLAN), [PLAN, SKIP]);
        assert_eq!(open(true, ACCEPT), [PLAN, ACCEPT, SKIP]);
        assert_eq!(open(true, MANUAL), [MANUAL, PLAN, ACCEPT, SKIP]);
        assert_eq!(open(true, AUTO), [AUTO, MANUAL, PLAN, ACCEPT, SKIP]);
        assert_eq!(open(true, SKIP), [AUTO, MANUAL, PLAN, ACCEPT, SKIP]);
        assert_eq!(open(true, "don't ask"), [MANUAL, PLAN, ACCEPT, SKIP, "don't ask"]);
    }
}
