use crate::icons;

pub const PADDING: f32 = 12.0;
pub const SPACE: f32 = 6.0;
pub const GAP: f32 = 12.0;
const MIN_GAP: f32 = 2.0;
const SAFETY: f32 = 2.0;
const NAME_CHARS: usize = 8;
const MODE_CHARS: usize = 6;

#[derive(Clone, Default)]
pub struct Content {
    pub attach: bool,
    pub mode: Option<String>,
    pub agent: Option<(&'static str, String)>,
    pub model: Option<(String, Option<String>)>,
    pub context: Option<String>,
    pub limits: Vec<(String, u64)>,
    pub buttons: Vec<(&'static str, String)>,
}

#[derive(Debug, PartialEq)]
pub struct Plan {
    pub gap: f32,
    pub mode: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub effort: bool,
    pub context: bool,
    pub limits: Vec<usize>,
    pub labels: Vec<bool>,
    pub wrapped: bool,
    pub lines: usize,
}

#[derive(Clone, Copy)]
struct State {
    agent: Option<usize>,
    model: Option<usize>,
    mode: Option<usize>,
    effort: bool,
    context: bool,
    limits: usize,
}

fn length(text: Option<&str>) -> usize {
    text.map_or(0, |text| text.chars().count())
}

fn least(length: usize, chars: usize) -> usize {
    if length <= chars + 1 { length } else { chars }
}

fn cut(text: &str, chars: usize) -> String {
    if chars >= text.chars().count() {
        return text.to_string();
    }
    format!("{}…", text.chars().take(chars).collect::<String>().trim_end())
}

impl Content {
    fn agent_name(&self) -> Option<&str> {
        self.agent.as_ref().map(|(_, name)| name.as_str())
    }

    fn model_name(&self) -> Option<&str> {
        self.model.as_ref().map(|(name, _)| name.as_str())
    }

    fn fullest(&self, count: usize) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.limits.len()).collect();
        order.sort_by_key(|&index| std::cmp::Reverse(self.limits[index].1));
        order.truncate(count);
        order.sort_unstable();
        order
    }

    fn left(&self, state: State, measure: &impl Fn(&str) -> f32) -> Vec<f32> {
        let chip = |glyph: &str, texts: &[&str]| {
            PADDING + measure(glyph) + texts.iter().map(|text| SPACE + measure(text)).sum::<f32>()
        };
        let mut widths = Vec::new();
        if self.attach {
            widths.push(PADDING + 2.0 + measure("+"));
        }
        if let Some(mode) = &self.mode {
            let shown = state.mode.map(|chars| cut(mode, chars));
            widths.push(chip(icons::CHEVRON_RIGHT, &shown.iter().map(String::as_str).collect::<Vec<_>>()));
        }
        if let Some((glyph, name)) = &self.agent {
            let shown = state.agent.map(|chars| cut(name, chars));
            widths.push(chip(glyph, &shown.iter().map(String::as_str).collect::<Vec<_>>()));
        }
        if let Some((name, effort)) = &self.model {
            let shown = state.model.map(|chars| cut(name, chars));
            let effort = effort.as_deref().filter(|_| shown.is_some() && state.effort);
            widths.push(chip(icons::MODEL, &shown.as_deref().into_iter().chain(effort).collect::<Vec<_>>()));
        }
        if let Some(value) = &self.context {
            let shown = state.context.then_some(value.as_str());
            widths.push(chip(icons::GAUGE, shown.as_slice()));
        }
        if !self.limits.is_empty() {
            let shown: Vec<String> = self
                .fullest(state.limits)
                .into_iter()
                .flat_map(|index| [self.limits[index].0.clone(), format!("{}%", self.limits[index].1)])
                .collect();
            widths.push(chip(icons::LIMITS, &shown.iter().map(String::as_str).collect::<Vec<_>>()));
        }
        widths
    }

    fn buttons(&self, labels: &[bool], measure: &impl Fn(&str) -> f32) -> Vec<f32> {
        self.buttons
            .iter()
            .zip(labels)
            .map(|((glyph, label), shown)| {
                let text = match *shown && !label.is_empty() {
                    true => format!("{glyph} {label}"),
                    false => glyph.to_string(),
                };
                PADDING + measure(&text)
            })
            .collect()
    }

    fn fit(&self, width: f32, buttons: &[f32], measure: &impl Fn(&str) -> f32) -> Option<(State, f32)> {
        let total = |state: State| {
            let widths = [self.left(state, measure), buttons.to_vec()].concat();
            let gaps = widths.len().saturating_sub(1) as f32;
            (widths.iter().sum::<f32>(), gaps)
        };
        let fits = |state: State| {
            let (sum, gaps) = total(state);
            sum + gaps * MIN_GAP <= width
        };
        let agent = length(self.agent_name());
        let model = length(self.model_name());
        let mode = length(self.mode.as_deref());
        let start = State {
            agent: Some(least(agent, NAME_CHARS)),
            model: Some(least(model, NAME_CHARS)),
            mode: Some(mode),
            effort: true,
            context: true,
            limits: self.limits.len(),
        };
        let steps: [fn(&mut State, usize); 8] = [
            |state, _| state.agent = None,
            |state, _| state.effort = false,
            |state, _| state.model = None,
            |state, _| state.limits = state.limits.min(1),
            |state, _| state.limits = 0,
            |state, mode| state.mode = Some(least(mode, MODE_CHARS)),
            |state, _| state.mode = None,
            |state, _| state.context = false,
        ];
        let mut state = start;
        let mut steps = steps.iter();
        while !fits(state) {
            steps.next()?(&mut state, mode);
        }
        let mut give = |change: &dyn Fn(&mut State)| {
            let mut next = state;
            change(&mut next);
            if fits(next) {
                state = next;
            }
        };
        give(&|state| state.context = true);
        give(&|state| state.mode = state.mode.or(Some(least(mode, MODE_CHARS))));
        for count in 1..=self.limits.len() {
            give(&|state| state.limits = state.limits.max(count));
        }
        give(&|state| state.model = state.model.or(start.model));
        give(&|state| state.agent = state.agent.or(start.agent));
        give(&|state| state.effort = true);
        let full = [agent, model, mode];
        let mut stuck = [false; 3];
        while let Some((index, chars)) = [state.agent, state.model, state.mode]
            .into_iter()
            .enumerate()
            .filter_map(|(index, chars)| Some((index, chars?)))
            .filter(|&(index, chars)| !stuck[index] && chars < full[index])
            .min_by_key(|&(_, chars)| chars)
        {
            let mut next = state;
            let more = Some(if chars + 2 >= full[index] { full[index] } else { chars + 1 });
            match index {
                0 => next.agent = more,
                1 => next.model = more,
                _ => next.mode = more,
            }
            if fits(next) {
                state = next;
            } else {
                stuck[index] = true;
            }
        }
        let (sum, gaps) = total(state);
        let gap = if gaps > 0.0 { ((width - sum) / gaps).clamp(MIN_GAP, GAP) } else { GAP };
        Some((state, gap))
    }

    pub fn plan(&self, width: f32, measure: impl Fn(&str) -> f32) -> Plan {
        let width = width - SAFETY;
        let mut labels = vec![true; self.buttons.len()];
        for (index, button) in self.buttons(&labels, &measure).into_iter().enumerate() {
            labels[index] = button <= width;
        }
        let buttons = self.buttons(&labels, &measure);
        let (state, gap, wrapped, lines) = match self.fit(width, &buttons, &measure) {
            Some((state, gap)) => (state, gap, false, 1),
            None => {
                let bare = State { agent: None, model: None, mode: None, effort: false, context: false, limits: 0 };
                let (state, gap) = self.fit(width, &[], &measure).unwrap_or((bare, MIN_GAP));
                let lines = packed(&self.left(state, &measure), width, gap) + packed(&buttons, width, gap);
                (state, gap, true, lines)
            }
        };
        Plan {
            gap,
            mode: self.mode.as_deref().zip(state.mode).map(|(mode, chars)| cut(mode, chars)),
            agent: self.agent_name().zip(state.agent).map(|(name, chars)| cut(name, chars)),
            model: self.model_name().zip(state.model).map(|(name, chars)| cut(name, chars)),
            effort: state.effort,
            context: state.context,
            limits: self.fullest(state.limits),
            labels,
            wrapped,
            lines,
        }
    }
}

fn packed(widths: &[f32], width: f32, gap: f32) -> usize {
    let mut lines = 0;
    let mut used = 0.0;
    for &item in widths {
        if lines == 0 || used + gap + item > width {
            lines += 1;
            used = item;
        } else {
            used += gap + item;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(text: &str) -> f32 {
        text.chars().count() as f32 * 8.0
    }

    fn content() -> Content {
        Content {
            attach: true,
            mode: Some("auto mode".into()),
            agent: Some(("*", "claude-personal".into())),
            model: Some(("claude-opus-5-6".into(), Some("high".into()))),
            context: Some("36%".into()),
            limits: vec![("5h".into(), 25), ("7d".into(), 88)],
            buttons: vec![("s", String::new()), ("n", "send now".into()), ("q", "queue".into())],
        }
    }

    fn plan(width: f32) -> Plan {
        content().plan(width, measure)
    }

    fn rank(plan: &Plan) -> [bool; 4] {
        [plan.agent.is_some(), plan.model.is_some(), !plan.limits.is_empty(), plan.mode.is_some()]
    }

    fn first(matches: impl Fn(&Plan) -> bool) -> Plan {
        (0..1200).rev().map(|width| plan(width as f32)).find(|plan| matches(plan)).unwrap()
    }

    #[test]
    fn a_wide_row_shows_everything_with_full_gaps() {
        let plan = plan(1200.0);
        assert_eq!(plan.gap, GAP);
        assert_eq!(plan.agent.as_deref(), Some("claude-personal"));
        assert_eq!(plan.model.as_deref(), Some("claude-opus-5-6"));
        assert_eq!(plan.limits, [0, 1]);
        assert!(!plan.wrapped);
    }

    #[test]
    fn gaps_shrink_before_names_are_cut() {
        let plan = first(|plan| plan.gap < GAP);
        assert_eq!(plan.agent.as_deref(), Some("claude-personal"));
        assert_eq!(plan.model.as_deref(), Some("claude-opus-5-6"));
    }

    #[test]
    fn names_are_cut_evenly_and_keep_seven_letters() {
        let cut = first(|plan| plan.model.as_ref().is_some_and(|model| model.ends_with('…')));
        assert_eq!(cut.limits, [0, 1]);
        let shortest = first(|plan| plan.agent.is_none());
        assert!(length(shortest.model.as_deref()) >= NAME_CHARS);
    }

    #[test]
    fn the_fuller_limit_stays() {
        assert_eq!(first(|plan| plan.limits.len() == 1).limits, [1]);
    }

    #[test]
    fn the_mode_is_readable_or_only_its_glyph() {
        for width in 0..1200 {
            let mode = plan(width as f32).mode;
            assert!(mode.is_none_or(|mode| mode.chars().filter(|c| *c != '…').count() >= MODE_CHARS - 1));
        }
    }

    #[test]
    fn a_line_never_overflows() {
        for width in 200..1200 {
            let plan = plan(width as f32);
            if !plan.wrapped {
                let content = content();
                let chars = |text: &String| text.chars().filter(|&c| c != '…').count();
                let state = State {
                    agent: plan.agent.as_ref().map(chars),
                    model: plan.model.as_ref().map(chars),
                    mode: plan.mode.as_ref().map(chars),
                    effort: plan.effort,
                    context: plan.context,
                    limits: plan.limits.len(),
                };
                let widths = [content.left(state, &measure), content.buttons(&plan.labels, &measure)].concat();
                let used = widths.iter().sum::<f32>() + plan.gap * (widths.len() - 1) as f32;
                assert!(used <= width as f32, "{width}: {used}");
            }
        }
    }

    #[test]
    fn what_shrank_comes_back_when_the_buttons_take_their_own_line() {
        let plan = first(|plan| plan.wrapped);
        assert!(!plan.limits.is_empty() && plan.mode.is_some() && plan.context);
        assert_eq!(plan.lines, 2);
    }

    #[test]
    fn a_dropped_item_leaves_no_room_that_a_name_could_use() {
        for width in 200..1200 {
            let plan = plan(width as f32);
            if !plan.wrapped && plan.model.is_none() {
                let content = content();
                let widths = content.buttons(&plan.labels, &measure);
                let left = content.left(
                    State {
                        agent: None,
                        model: Some(NAME_CHARS),
                        mode: plan.mode.as_ref().map(|mode| mode.chars().filter(|&c| c != '…').count()),
                        effort: false,
                        context: plan.context,
                        limits: plan.limits.len(),
                    },
                    &measure,
                );
                let all = [left, widths].concat();
                assert!(all.iter().sum::<f32>() + MIN_GAP * (all.len() - 1) as f32 > width as f32 - SAFETY, "{width}");
            }
        }
    }

    #[test]
    fn buttons_wrap_only_after_everything_else_shrank() {
        let narrow = (0..1200).rev().map(|width| plan(width as f32)).take_while(|plan| !plan.wrapped).last().unwrap();
        assert_eq!(rank(&narrow), [false; 4]);
    }
}
