use gpui::Hsla;

use crate::markdown::{Block, block};
use crate::theme::Theme;

pub const DONE: &str = "Done";

pub fn plain(text: &str) -> &str {
    text.strip_prefix("~~").and_then(|text| text.strip_suffix("~~")).unwrap_or(text)
}

pub fn closed(item: &str) -> bool {
    plain(linked(item).0) != linked(item).0
}

#[derive(Debug, Default, PartialEq)]
pub struct Group<'a> {
    pub title: Option<&'a str>,
    pub lines: Vec<&'a str>,
}

pub fn outline(text: &str) -> Vec<Group<'_>> {
    let mut groups = vec![Group::default()];
    let mut done = Group { title: Some(DONE), lines: Vec::new() };
    let (mut code, mut checked) = (false, None);
    for line in text.lines() {
        let depth = line.len() - line.trim_start().len();
        if checked.is_some_and(|at| depth > at && !line.trim().is_empty()) {
            done.lines.push(line);
            continue;
        }
        checked = None;
        let fence = line.trim_start().starts_with("```");
        if !code && !fence {
            match block(line) {
                Block::Heading(title) => {
                    groups.push(Group { title: Some(title.trim()), lines: Vec::new() });
                    continue;
                }
                Block::Item(depth, "✓", _) => {
                    checked = Some(depth);
                    done.lines.push(line);
                    continue;
                }
                _ => {}
            }
        }
        code ^= fence;
        if let Some(group) = groups.last_mut() {
            group.lines.push(line);
        }
    }
    groups.push(done);
    for group in &mut groups {
        while group.lines.last().is_some_and(|line| line.trim().is_empty()) {
            group.lines.pop();
        }
    }
    groups.retain(|group| !group.lines.is_empty());
    groups
}

pub fn linked(item: &str) -> (&str, Option<&str>) {
    let item = item.trim_end();
    let (text, last) = item.rsplit_once(' ').unwrap_or(("", item));
    match last.strip_prefix('@') {
        Some(name)
            if !name.is_empty()
                && name.chars().all(|character| character.is_alphanumeric() || matches!(character, '-' | '_')) =>
        {
            (text.trim_end(), Some(name))
        }
        _ => (item, None),
    }
}

pub fn status(title: &str, theme: &Theme) -> Option<Hsla> {
    match title.to_lowercase().as_str() {
        "working" => Some(theme.blue),
        "has blockers" => Some(theme.orange),
        "to do" => Some(theme.muted),
        "done" => Some(theme.green.opacity(0.7)),
        _ => None,
    }
}

pub fn count(lines: &[&str]) -> usize {
    let depths: Vec<usize> = lines
        .iter()
        .filter_map(|line| match block(line) {
            Block::Item(depth, ..) => Some(depth),
            _ => None,
        })
        .collect();
    let top = depths.iter().min().copied().unwrap_or(0);
    depths.into_iter().filter(|depth| *depth == top).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group<'a>(title: Option<&'a str>, lines: &[&'a str]) -> Group<'a> {
        Group { title, lines: lines.to_vec() }
    }

    #[test]
    fn folds_checked_items_into_done() {
        let text = "intro\n## Working\n- [ ] a · app @feature-a\n- [x] b\n  - detail of b\n- [ ] c\n\n## To Do\n- [x] d\n\n## Has Blockers\n- [ ] e\n```\n- [x] code\n```";
        assert_eq!(
            outline(text),
            vec![
                group(None, &["intro"]),
                group(Some("Working"), &["- [ ] a · app @feature-a", "- [ ] c"]),
                group(Some("Has Blockers"), &["- [ ] e", "```", "- [x] code", "```"]),
                group(Some(DONE), &["- [x] b", "  - detail of b", "- [x] d"]),
            ]
        );
        assert_eq!(outline("## Done\n- [x] a\n- [X] b").len(), 1);
        assert_eq!(outline("## Notes\nprose").len(), 1);
        assert!(outline("").is_empty());
    }

    #[test]
    fn counts_the_items_of_a_group() {
        assert_eq!(count(&["- [ ] a", "  - [ ] a1", "- [ ] b", "text"]), 2);
        assert_eq!(count(&["text"]), 0);
    }

    #[test]
    fn reads_the_link_at_the_end_of_an_item() {
        assert_eq!(linked("Build feature A · app @feature-a"), ("Build feature A · app", Some("feature-a")));
        assert_eq!(linked("Test it @3f2a9c1d "), ("Test it", Some("3f2a9c1d")));
        assert_eq!(linked("@plan"), ("", Some("plan")));
        assert_eq!(linked("mail me@host.dev"), ("mail me@host.dev", None));
        assert_eq!(linked("see @plan."), ("see @plan.", None));
        assert_eq!(linked("a @ b"), ("a @ b", None));
        assert_eq!(linked("plain"), ("plain", None));
    }

    #[test]
    fn colors_the_status_groups() {
        let theme = crate::theme::resolve("nucli", true, &[]);
        assert_eq!(status("Working", &theme), Some(theme.blue));
        assert_eq!(status("has blockers", &theme), Some(theme.orange));
        assert_eq!(status("To Do", &theme), Some(theme.muted));
        assert!(status(DONE, &theme).is_some() && status("Notes", &theme).is_none());
    }
}
