#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tally {
    Count(&'static str, &'static str),
    Named(&'static str, String),
}

pub fn tally(name: &str, server: Option<&str>) -> Tally {
    if let Some(server) = server {
        return Tally::Named("called", server.into());
    }
    match name {
        "Bash" | "bash" | "shell" | "exec_command" | "local_shell" | "run_shell_command" | "run_command" => {
            Tally::Count("ran", "command")
        }
        "Read" | "read" | "read_file" | "read_many_files" | "view_image" => Tally::Count("read", "file"),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "edit" | "write" | "write_file" | "replace"
        | "apply_patch" | "edit_file" | "write_to_file" => Tally::Count("edited", "file"),
        "Grep" | "Glob" | "grep" | "glob" | "find" | "ls" | "search_file_content" | "list_directory" => {
            Tally::Count("searched for", "pattern")
        }
        "WebSearch" | "web_search" | "google_web_search" | "search_web" => Tally::Count("ran", "web search"),
        "WebFetch" | "web_fetch" => Tally::Count("fetched", "page"),
        "Skill" => Tally::Count("loaded", "skill"),
        "Agent" | "Task" | "invoke_subagent" | "spawn_agent" => Tally::Count("ran", "agent"),
        other => Tally::Named("used", other.to_string()),
    }
}

pub fn edits(name: &str, server: Option<&str>) -> bool {
    matches!(tally(name, server), Tally::Count("edited", _))
}

pub fn summary(calls: impl IntoIterator<Item = (Tally, usize)>) -> String {
    let mut parts: Vec<(Tally, usize)> = Vec::new();
    for (kind, times) in calls {
        match parts.iter_mut().find(|(other, _)| *other == kind) {
            Some((_, count)) => *count += times,
            None => parts.push((kind, times)),
        }
    }
    let text = parts
        .iter()
        .map(|(kind, count)| match kind {
            Tally::Count(verb, noun) => {
                let plural = match () {
                    _ if *count == 1 => "",
                    _ if noun.ends_with("ch") || noun.ends_with("sh") || noun.ends_with('s') => "es",
                    _ => "s",
                };
                format!("{verb} {count} {noun}{plural}")
            }
            Tally::Named(verb, name) if *count == 1 => format!("{verb} {name}"),
            Tally::Named(verb, name) => format!("{verb} {name} {count} times"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_up_a_run_of_calls() {
        let calls = [("Bash", None, 1), ("shell", None, 1), ("Read", None, 1), ("WebSearch", None, 2)];
        let more = [("TodoWrite", None, 1), ("look", Some("maps"), 3)];
        let calls = calls.into_iter().chain(more).map(|(name, server, count)| (tally(name, server), count));
        assert_eq!(
            summary(calls),
            "Ran 2 commands, read 1 file, ran 2 web searches, used TodoWrite, called maps 3 times"
        );
        assert!(edits("Write", None) && !edits("Write", Some("maps")) && !edits("Read", None));
    }
}
