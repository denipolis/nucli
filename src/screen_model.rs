use crate::agent_kind::AgentKind;

type Reported = (String, Option<String>);

pub fn read(kind: AgentKind, screen: &str) -> Option<Reported> {
    let lines: Vec<&str> = screen.lines().collect();
    match kind {
        AgentKind::Claude => claude(&lines),
        AgentKind::Pi => pi(&lines),
        AgentKind::Gemini => gemini(&lines),
        _ => None,
    }
}

fn columns(line: &str) -> Vec<&str> {
    line.split("  ").map(str::trim).filter(|column| !column.is_empty()).collect()
}

fn claude(lines: &[&str]) -> Option<Reported> {
    let header = lines.iter().rposition(|line| line.contains("Claude Code v"))?;
    let text = lines[header + 1..].iter().take(12).find_map(|line| {
        let text = line.trim_start_matches(|character: char| !character.is_ascii_alphanumeric());
        text.split_once(" · ").map(|(model, _)| model.trim())
    })?;
    let (name, effort) = match text.rsplit_once(" with ") {
        Some((name, details)) => (name, details.strip_suffix(" effort").map(String::from)),
        None => (text, None),
    };
    Some((name.to_string(), effort))
}

fn pi(lines: &[&str]) -> Option<Reported> {
    let footer = lines.iter().rev().find(|line| line.contains("%/") || line.contains("?/"))?;
    let shown = columns(footer);
    let text = shown.last().filter(|_| shown.len() > 1)?;
    let text = text.strip_prefix('(').and_then(|text| text.split_once(") ")).map_or(*text, |(_, model)| model);
    let (name, level) = text.split_once(" • ").map_or((text, None), |(name, level)| (name, Some(level)));
    let effort = level
        .map(|level| level.trim_start_matches("thinking ").trim())
        .filter(|level| matches!(*level, "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"));
    (name != "no-model").then(|| (name.trim().to_string(), effort.map(String::from)))
}

fn gemini(lines: &[&str]) -> Option<Reported> {
    let header = lines.iter().rposition(|line| columns(line).contains(&"/model"))?;
    let titles = columns(lines[header]);
    let values = columns(lines.get(header + 1)?);
    let index = titles.iter().position(|title| *title == "/model")?;
    values.get(index).filter(|_| values.len() == titles.len()).map(|model| (model.to_string(), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(kind: AgentKind, screen: &str) -> Option<(String, String)> {
        read(kind, screen).map(|(name, effort)| (name, effort.unwrap_or_default()))
    }

    fn some(name: &str, effort: &str) -> Option<(String, String)> {
        Some((name.into(), effort.into()))
    }

    #[test]
    fn reads_the_model_on_a_new_screen() {
        let claude = |model: &str| {
            model_of_claude(&format!(
                " ▐▛███▛█   Claude Code v2.1.354\n▝▜██████▀  {model} · API Usage Billing\n ▝▝   ▝▝   ~/work\n\n❯\n  ⏵⏵ auto mode on (shift+tab to cycle) · ← for agents"
            ))
        };
        assert_eq!(claude("Opus 5.6"), some("Opus 5.6", ""));
        assert_eq!(claude("Opus 5.6 with high effort"), some("Opus 5.6", "high"));
        assert_eq!(
            model_of_claude(
                "╭─── Claude Code v2.1.354 ───────╮\n│                  │ Tips      │\n│     ▐▛███▛█      │ Run /init │\n│ Haiku 5.5 · Claude Max · │     │"
            ),
            some("Haiku 5.5", "")
        );
        assert_eq!(model_of_claude("❯ 1. Yes, I trust this folder"), None);

        let pi =
            |footer: &str| model(AgentKind::Pi, &format!("────\n\n────\n~/work\n{footer}\n Ponytail loaded: full"));
        assert_eq!(pi("0.0%/1.0M (auto)          qwen:UD-Q4_K_M • medium"), some("qwen:UD-Q4_K_M", "medium"));
        assert_eq!(pi("0.0%/1.0M (auto)  qwen • med"), some("qwen", ""));
        assert_eq!(pi("0.0%/1.0k (auto)          (other) plain"), some("plain", ""));
        assert_eq!(pi("↑12k ↓3k $0.10 ?/1.0M (auto)    (other) plain • thinking off"), some("plain", "off"));
        assert_eq!(pi("0.0%/0 (auto)          no-model"), None);

        let gemini = |value: &str| {
            model(
                AgentKind::Gemini,
                &format!(
                    " workspace (/directory)            sandbox                /model\n ~/work                            no sandbox  {value}"
                ),
            )
        };
        assert_eq!(gemini("           Auto"), some("Auto", ""));
        assert_eq!(gemini("gemini-2.5-flash"), some("gemini-2.5-flash", ""));
        assert_eq!(gemini(""), None);
    }

    fn model_of_claude(screen: &str) -> Option<(String, String)> {
        model(AgentKind::Claude, screen)
    }
}
