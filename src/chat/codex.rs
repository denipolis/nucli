use crate::messages::{Command, command};

pub(crate) fn status_panel(line: &str) -> bool {
    screen_text(line).strip_prefix(">_ Session status").is_some_and(|suffix| {
        suffix.is_empty() || suffix.starts_with(char::is_whitespace) && suffix.trim().starts_with('v')
    })
}

pub(super) fn resume_panel(line: &str) -> bool {
    screen_text(line) == "Resume a previous session"
}

pub(super) fn locked_panel(line: &str) -> bool {
    screen_text(line).contains("This conversation is open in another app")
}

pub(super) fn nudges(lines: &[String]) -> bool {
    lines.iter().any(|line| screen_text(line) == "Approaching rate limits")
}

pub(super) fn confirms(lines: &[String]) -> bool {
    lines.iter().any(|line| resume_panel(line))
        || lines.iter().rev().find(|line| !line.trim().is_empty()).is_some_and(|line| {
            let text = screen_text(line).to_lowercase();
            (text.contains("enter") && text.contains("esc") && !text.contains("interrupt")) || async_question(line)
        })
}

pub(super) fn dialog_top(lines: &[String], top: usize, last: usize) -> usize {
    if !lines[top..=last].iter().any(|line| line.contains("tell Codex what to do differently")) {
        return top;
    }
    let title = |line: &String| line.trim_start().starts_with("Would you like to ");
    lines[..=last].iter().rposition(title).map_or(top, |row| row.min(top))
}

pub(crate) fn abandoned(lines: &[String]) -> bool {
    lines.iter().any(|line| line.trim_start().starts_with("■ Conversation interrupted"))
        && !lines.iter().any(|line| line.contains("to interrupt)"))
}

pub(super) fn async_question(line: &str) -> bool {
    line.contains("enter submit") && line.contains("main prompt")
}

pub(super) fn plan_mode(lines: &[String]) -> bool {
    lines.iter().rev().take(3).any(|line| {
        line.contains("? for shortcuts") && line.contains("Plan mode")
            || line.trim().starts_with("Plan mode (⇧tab to cycle)")
    })
}

pub(super) fn pending_questions(lines: &[String]) -> Option<&str> {
    let prompt = lines.iter().rposition(|line| line.trim_start().starts_with('›'))?;
    let queue = lines[..prompt].iter().rposition(|line| line.trim() == "• Queued follow-up inputs")?;
    lines[queue + 1..prompt].windows(2).find_map(|pair| {
        let label = pair[0].trim().strip_prefix("? ")?;
        (pair[1].trim() == "⇧← to answer"
            && label.split_once(' ').is_some_and(|(count, noun)| {
                count.parse::<usize>().is_ok() && matches!(noun, "question" | "questions")
            }))
        .then_some(label)
    })
}

pub(crate) fn screen_text(line: &str) -> &str {
    line.trim().trim_matches('│').trim()
}

pub(super) fn receipt_lines(lines: &[String]) -> Vec<String> {
    let mut receipts: Vec<String> = Vec::new();
    for line in lines {
        let text = screen_text(line);
        if let Some(last) = receipts.last_mut().filter(|last| {
            let output = last.trim_start_matches(['•', '✗', '⚠', '■', ' ']);
            output.starts_with("Model changed to ")
                && !output.ends_with(" for this session only")
                && !output.ends_with(" for Plan mode.")
                || output.starts_with("Model '") && !output.contains("' is unavailable")
                || output.starts_with("Reasoning level '")
                    && !output
                        .split_once(" is unavailable for ")
                        .is_some_and(|(_, rest)| rest.contains(". ") || rest.ends_with('.'))
        }) && !text.is_empty()
            && !text.starts_with(['•', '✗', '⚠', '■', '›', '╭', '╰'])
        {
            last.push(' ');
            last.push_str(text);
        } else {
            receipts.push(text.to_string());
        }
    }
    receipts
}

pub(super) fn queue(lines: &[String]) -> Option<Vec<String>> {
    if confirms(lines) || lines.iter().any(|line| status_panel(line)) {
        return None;
    }
    let prompt = lines.iter().rposition(|line| line.trim_start().starts_with('›'))?;
    let mut entries: Vec<String> = Vec::new();
    let mut section = false;
    for line in &lines[..prompt] {
        match line.trim_start() {
            text if text == "• Queued follow-up inputs" || text.starts_with("• Messages to be submitted ") => {
                section = true
            }
            _ if section => {
                if let Some(text) = line.trim_start().strip_prefix("↳ ") {
                    entries.push(super::words(text));
                } else if let Some(text) = line.strip_prefix("    ")
                    && !text.ends_with(" edit last queued message")
                    && let Some(entry) = entries.last_mut()
                {
                    entry.push(' ');
                    entry.push_str(&super::words(text));
                } else if !line.trim().is_empty() && !(entries.is_empty() && line.starts_with(char::is_whitespace)) {
                    section = false;
                }
            }
            _ => {}
        }
    }
    Some(entries)
}

pub(super) fn draft(lines: &[String]) -> Option<String> {
    let prompt = lines.iter().rposition(|line| line.trim_start().starts_with('›'))?;
    let first = lines[prompt].trim_start().strip_prefix('›')?.trim();
    if first.is_empty() || first == "Ask Codex to do anything" {
        return None;
    }
    let continued = lines[prompt + 1..].iter().take_while(|line| {
        line.starts_with(char::is_whitespace) && !line.trim().is_empty() && !crate::strip::is_rule(line)
    });
    let draft = std::iter::once(first).chain(continued.map(|line| line.trim())).collect::<Vec<_>>().join(" ");
    Some(super::words(&draft))
}

pub(super) fn receipt<'a>(sent: &str, line: &'a str) -> Option<Result<(), &'a str>> {
    if command(sent) != Some(Command::Slash) {
        return None;
    }
    let name = sent.split_whitespace().next()?;
    let text = screen_text(line);
    let output = text.trim_start_matches(['•', '✗', '⚠', '■', ' ']);
    let mut arguments = sent.split_whitespace().skip(1);
    let model = (name == "/model").then(|| arguments.next()).flatten();
    let reasoning = arguments.find_map(|arg| arg.strip_prefix("--reasoning="));
    let rejected_model = model.is_some_and(|model| {
        output
            .strip_prefix("Model '")
            .is_some_and(|rest| rest.strip_prefix(model).is_some_and(|rest| rest.starts_with("' is unavailable")))
            || reasoning.is_some_and(|level| {
                output
                    .strip_prefix("Reasoning level '")
                    .is_some_and(|rest| rest.starts_with(&format!("{level}' is unavailable for {model}.")))
            })
    });
    let rejected = rejected_model
        || output
            .strip_prefix("Unrecognized command '")
            .is_some_and(|text| text.strip_prefix(name).is_some_and(|rest| rest.starts_with("'.")))
        || output
            .strip_prefix('\'')
            .and_then(|text| text.strip_prefix(name))
            .is_some_and(|text| text.starts_with("' is disabled ") || text.starts_with("' is unavailable "))
        || output.strip_prefix("Usage: ").is_some_and(|text| text.split_whitespace().next() == Some(name));
    if rejected {
        return Some(Err(output));
    }
    let accepted = match name {
        "/status" => status_panel(line),
        "/resume" => resume_panel(line),
        "/model" => match model {
            None => matches!(text, "Select Model" | "Select Model and Effort"),
            Some(model) => output
                .strip_prefix("Model changed to ")
                .and_then(|rest| rest.strip_suffix(" for this session only"))
                .is_some_and(|rest| {
                    let mut parts = rest.split_whitespace();
                    parts.next() == Some(model) && reasoning.is_none_or(|level| parts.next() == Some(level))
                }),
        },
        "/approvals" | "/permissions" => text == "Update Model Permissions",
        "/review" => text == "Select a review preset",
        "/compact" => output == "Making room to continue.",
        "/plan" => output.starts_with("Model changed to ") && output.ends_with(" for Plan mode."),
        "/pwd" => output.starts_with("Current working directory: "),
        "/diff" => text == "D I F F" || output == "No changes detected.",
        "/mcp" => text == "MCP Servers" || output.starts_with("No MCP servers configured"),
        _ => false,
    };
    accepted.then_some(Ok(()))
}
