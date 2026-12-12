use crate::messages::{Command, command};

pub(super) fn status_panel(line: &str) -> bool {
    screen_text(line) == ">_ Session status"
}

pub(super) fn screen_text(line: &str) -> &str {
    line.trim().trim_matches('│').trim()
}

pub(super) fn receipt<'a>(sent: &str, line: &'a str) -> Option<Result<(), &'a str>> {
    if command(sent) != Some(Command::Slash) {
        return None;
    }
    let name = sent.split_whitespace().next()?;
    let text = screen_text(line);
    let output = text.trim_start_matches(['•', '✗', '⚠', ' ']);
    let rejected = output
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
        "/model" => matches!(text, "Select Model" | "Select Model and Effort"),
        "/approvals" | "/permissions" => text == "Update Model Permissions",
        "/review" => text == "Select a review preset",
        "/compact" => output == "Making room to continue.",
        "/pwd" => output.starts_with("Current working directory: "),
        "/diff" => text == "D I F F" || output == "No changes detected.",
        "/mcp" => text == "MCP Servers" || output.starts_with("No MCP servers configured"),
        _ => false,
    };
    accepted.then_some(Ok(()))
}
