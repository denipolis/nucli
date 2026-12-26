use crate::icons;

pub const PADDING: f32 = 7.0;
pub const SPACE: f32 = 7.0;
pub const GAP: f32 = 4.0;
const SAFETY: f32 = 2.0;
const NAME_CHARS: usize = 12;

#[derive(Clone, PartialEq)]
pub enum Gauge {
    Ring(f32),
    Text(String),
}

#[derive(Clone, Default)]
pub struct Content {
    pub attach: bool,
    pub who: Option<Who>,
    pub mode: Option<String>,
    pub limits: Vec<(String, u64)>,
    pub gauge: Option<Gauge>,
    pub buttons: usize,
}

#[derive(Clone, Default)]
pub struct Who {
    pub glyph: &'static str,
    pub name: String,
    pub effort: Option<String>,
    pub switch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Effort,
    ModeName,
    Limit(usize),
    Name,
    Gauge,
    Mode,
    Who,
    Attach,
}

#[derive(Debug, PartialEq)]
pub struct Plan {
    chars: usize,
    hidden: Vec<Part>,
}

fn cut(text: &str, chars: usize) -> String {
    if chars >= text.chars().count() {
        return text.to_string();
    }
    format!("{}…", text.chars().take(chars).collect::<String>().trim_end())
}

impl Plan {
    pub fn shows(&self, part: Part) -> bool {
        !self.hidden.contains(&part)
    }

    pub fn name(&self, who: &Who) -> Option<String> {
        match self.shows(Part::Name) {
            true => Some(cut(&who.name, self.chars)),
            false => who.switch.then(|| icons::MODEL.to_string()),
        }
    }

    pub fn effort<'a>(&self, who: &'a Who) -> Option<&'a str> {
        who.effort.as_deref().filter(|_| self.shows(Part::Name) && self.shows(Part::Effort))
    }
}

impl Content {
    fn order(&self) -> Vec<Part> {
        let mut limits: Vec<usize> = (0..self.limits.len()).collect();
        limits.sort_by_key(|&index| self.limits[index].1);
        [Part::Effort, Part::ModeName]
            .into_iter()
            .chain(limits.into_iter().map(Part::Limit))
            .chain([Part::Name, Part::Gauge, Part::Mode, Part::Who, Part::Attach])
            .collect()
    }

    fn width(&self, plan: &Plan, square: f32, measure: &impl Fn(&str) -> f32) -> f32 {
        let chip = |texts: &[&str]| {
            let words: f32 = texts.iter().map(|text| measure(text)).sum();
            2.0 * PADDING + words + SPACE * texts.len().saturating_sub(1) as f32
        };
        let mut widths = vec![square; self.buttons];
        if self.attach && plan.shows(Part::Attach) {
            widths.push(square);
        }
        if let Some(who) = self.who.as_ref().filter(|_| plan.shows(Part::Who)) {
            let name = plan.name(who);
            let texts = [Some(who.glyph), name.as_deref(), plan.effort(who)];
            widths.push(chip(&texts.into_iter().flatten().collect::<Vec<_>>()));
        }
        if let Some(mode) = self.mode.as_deref().filter(|_| plan.shows(Part::Mode)) {
            let name = plan.shows(Part::ModeName).then_some(mode);
            widths.push(chip(&[name, Some(icons::CHEVRON_DOWN)].into_iter().flatten().collect::<Vec<_>>()));
        }
        for (index, (label, percent)) in self.limits.iter().enumerate() {
            if plan.shows(Part::Limit(index)) {
                widths.push(chip(&[label, &format!("{percent}%")]));
            }
        }
        if let Some(gauge) = self.gauge.as_ref().filter(|_| plan.shows(Part::Gauge)) {
            widths.push(match gauge {
                Gauge::Ring(_) => square,
                Gauge::Text(text) => chip(&[text]),
            });
        }
        widths.iter().sum::<f32>() + GAP * widths.len().saturating_sub(1) as f32
    }

    pub fn plan(&self, width: f32, square: f32, measure: impl Fn(&str) -> f32) -> Plan {
        let fits = |plan: &Plan| self.width(plan, square, &measure) <= width - SAFETY;
        let full = self.who.as_ref().map_or(0, |who| who.name.chars().count());
        let least = if full <= NAME_CHARS + 1 { full } else { NAME_CHARS };
        let mut plan = Plan { chars: least, hidden: Vec::new() };
        for part in self.order() {
            if fits(&plan) {
                break;
            }
            plan.hidden.push(part);
        }
        for index in (0..plan.hidden.len()).rev() {
            let part = plan.hidden.remove(index);
            if !fits(&plan) {
                plan.hidden.insert(index, part);
            }
        }
        while plan.chars < full {
            let chars = plan.chars;
            plan.chars = if chars + 2 >= full { full } else { chars + 1 };
            if !fits(&plan) {
                plan.chars = chars;
                break;
            }
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: f32 = 26.0;

    fn measure(text: &str) -> f32 {
        text.chars().count() as f32 * 8.0
    }

    fn content(name: &str) -> Content {
        Content {
            attach: true,
            who: Some(Who { glyph: "*", name: name.into(), effort: Some("high".into()), switch: true }),
            mode: Some("accept edits".into()),
            limits: vec![("5h".into(), 85), ("7d".into(), 94)],
            gauge: Some(Gauge::Ring(0.3)),
            buttons: 3,
        }
    }

    fn plan(name: &str, width: usize) -> Plan {
        content(name).plan(width as f32, SQUARE, measure)
    }

    #[test]
    fn a_wide_row_shows_everything() {
        assert_eq!(plan("a-long-provider/model-name", 1000), Plan { chars: 26, hidden: vec![] });
    }

    #[test]
    fn a_row_never_overflows_and_keeps_its_buttons() {
        for name in ["Opus 5.6", "a-long-provider/model-name"] {
            for width in 90..1000 {
                let used = content(name).width(&plan(name, width), SQUARE, &measure);
                assert!(used <= width as f32, "{name} {width}: {used}");
            }
        }
    }

    #[test]
    fn a_long_name_is_cut_before_anything_leaves() {
        let name = "a-long-provider/model-name";
        let last = (0..1000).rev().map(|width| plan(name, width)).take_while(|plan| plan.hidden.is_empty()).last();
        assert_eq!(last.unwrap().name(content(name).who.as_ref().unwrap()).unwrap(), "a-long-provi…");
    }

    #[test]
    fn a_hidden_part_would_not_fit() {
        for width in 90..1000 {
            let plan = plan("Opus 5.6", width);
            for index in 0..plan.hidden.len() {
                let mut hidden = plan.hidden.clone();
                hidden.remove(index);
                let more = Plan { chars: plan.chars, hidden };
                let content = content("Opus 5.6");
                let (more, used) = (content.width(&more, SQUARE, &measure), content.width(&plan, SQUARE, &measure));
                assert!(more > width as f32 - SAFETY || more == used, "{width}: {plan:?}");
            }
        }
    }

    #[test]
    fn the_fuller_limit_stays_longer() {
        let one = (0..1000)
            .rev()
            .map(|width| plan("Opus 5.6", width))
            .find(|plan| !plan.shows(Part::Limit(0)) || !plan.shows(Part::Limit(1)));
        assert!(one.unwrap().shows(Part::Limit(1)));
    }

    #[test]
    fn a_narrow_pane_keeps_its_controls_when_the_limits_do_not_fit() {
        let plan = plan("a-long-provider/model-name", 260);
        assert!(!plan.shows(Part::Limit(0)) && !plan.shows(Part::Limit(1)));
        assert!(plan.shows(Part::Attach) && plan.shows(Part::Who) && plan.shows(Part::Mode));
    }

    #[test]
    fn a_tight_row_keeps_attachment_and_the_agent_icon() {
        let plan = plan("a-long-provider/model-name", 160);
        assert!(!plan.shows(Part::Name));
        assert!(plan.shows(Part::Attach) && plan.shows(Part::Who));
    }

    #[test]
    fn a_narrow_pane_keeps_the_model_name() {
        let plan = plan("Opus 5.6", 320);
        assert!(plan.shows(Part::Name) && plan.shows(Part::Gauge) && plan.shows(Part::Mode));
    }
}
