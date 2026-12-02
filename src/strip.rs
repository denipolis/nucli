const RULE: &str = "─━═╌╍┄┅┈┉-";
const CORNERS: &[char] = &['╭', '╮', '╰', '╯', '┌', '┐', '└', '┘', '├', '┤'];
const MARKERS: &[char] = &['❯', '›', '▶', '>'];
const PROMPTS: [&str; 9] = [
    "enter to confirm",
    "esc to cancel",
    "esc to close",
    "press enter",
    "do you want to",
    "would you like to",
    "(y/n)",
    "[y/n]",
    "enter to select",
];

pub fn is_rule(line: &str) -> bool {
    let text = line.trim().trim_matches(CORNERS);
    let count = text.chars().count();
    count >= 10
        && text.chars().next().is_some_and(|first| RULE.contains(first))
        && text.chars().filter(|character| RULE.contains(*character)).count() * 10 >= count * 8
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn numbered(line: &str) -> bool {
    let text = line.trim_start().trim_start_matches(MARKERS).trim_start();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && text[digits..].starts_with(". ")
}

pub fn dialog(lines: &[String], top: usize, last: usize) -> bool {
    let region = &lines[top.min(last)..=last];
    region.iter().filter(|line| numbered(line)).count() >= 2
        || region.iter().any(|line| {
            let text = line.to_lowercase();
            PROMPTS.iter().any(|prompt| text.contains(prompt))
        })
}

fn block_start(lines: &[String], mut row: usize) -> usize {
    while row > 0 && !blank(&lines[row - 1]) {
        row -= 1;
    }
    row
}

pub fn strip(lines: &[String], cursor: Option<usize>) -> Option<(usize, usize)> {
    let last = lines.iter().rposition(|line| !blank(line))?;
    let most = (lines.len() * 7 / 10).max(3);
    let floor = (last + 1).saturating_sub(most);
    let rules: Vec<usize> = (floor..=last).filter(|&row| is_rule(&lines[row])).collect();
    let mut top = match rules.last() {
        Some(&rule) if dialog(lines, rule, last) => {
            let mut top = rule;
            for &above in rules.iter().rev().skip(1) {
                if top - above > 25 {
                    break;
                }
                top = above;
            }
            top
        }
        Some(&rule) => match rules.iter().rev().nth(1) {
            Some(&above) if rule - above <= 12 => above,
            _ => rule,
        },
        None => {
            let anchor = cursor.filter(|&row| row >= floor && row <= last).unwrap_or(last);
            let mut top = block_start(lines, anchor);
            if dialog(lines, (last + 1).saturating_sub(25).max(floor), last) {
                while top > floor + 1
                    && !lines[top..=last].iter().any(|line| line.trim_end().ends_with('?'))
                    && blank(&lines[top - 1])
                    && last - top < 16
                {
                    top = block_start(lines, top - 2);
                }
            }
            top
        }
    };
    if let Some(row) = cursor.filter(|&row| row >= floor && row < top) {
        top = row;
    }
    Some((top.max(floor), last))
}

fn indent(line: &str) -> Option<usize> {
    let position = line.chars().position(|character| !character.is_whitespace())?;
    Some(position)
}

fn selected(line: &str) -> Option<usize> {
    let lead = line.chars().take_while(|character| character.is_whitespace()).count();
    let mut chars = line.chars().skip(lead);
    if !chars.next().is_some_and(|marker| MARKERS.contains(&marker)) {
        return None;
    }
    let gap = chars.clone().take_while(|character| *character == ' ').count();
    (gap > 0 && chars.nth(gap).is_some()).then_some(lead + 1 + gap)
}

pub fn options(lines: &[String], top: usize, last: usize) -> Option<(usize, Vec<usize>)> {
    if !dialog(lines, top, last) {
        return None;
    }
    (top..=last).rev().find_map(|current| around(lines, top, last, current))
}

fn around(lines: &[String], top: usize, last: usize, current: usize) -> Option<(usize, Vec<usize>)> {
    let column = selected(&lines[current])?;
    let walk = |rows: &mut dyn Iterator<Item = usize>| {
        let mut found = Vec::new();
        for row in rows {
            match indent(&lines[row]) {
                Some(depth) if depth == column => found.push(row),
                Some(depth) if depth > column => {}
                _ => break,
            }
        }
        found
    };
    let mut rows = walk(&mut (top..current).rev());
    rows.reverse();
    rows.push(current);
    rows.extend(walk(&mut (current + 1..=last)));
    (rows.len() >= 2).then_some((current, rows))
}

pub fn choose(lines: &[String], top: usize, last: usize, row: usize, application: bool) -> Option<Vec<u8>> {
    let (current, rows) = options(lines, top, last)?;
    let from = rows.iter().position(|&option| option == current)? as isize;
    let to = rows.iter().position(|&option| option == row)? as isize;
    let key: &[u8] = match (to > from, application) {
        (true, true) => b"\x1bOB",
        (true, false) => b"\x1b[B",
        (false, true) => b"\x1bOA",
        (false, false) => b"\x1b[A",
    };
    let mut bytes = key.repeat((to - from).unsigned_abs());
    bytes.push(b'\r');
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(text: &str, rows: usize) -> Vec<String> {
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        lines.resize(rows, String::new());
        lines
    }

    const RULE_LINE: &str = "────────────────────────────────────────";

    #[test]
    fn keeps_claude_input_box() {
        let text = format!(
            "⏺ Done with the readme.\n\n✻ Brewing…\n\n{RULE_LINE}\n> fix the tests\n{RULE_LINE}\n  ⏵⏵ accept edits on\n"
        );
        let lines = screen(&text, 30);
        assert_eq!(strip(&lines, None), Some((4, 7)));
    }

    #[test]
    fn opens_a_dialog_from_its_top_rule() {
        let text = format!(
            "⏺ Earlier answer\n\n{RULE_LINE}\n Autocompact now defaults to 400k tokens\n\n Auto will now compact.\n\n ❯ Apply (all models)\n   Apply (Opus 5.5 only)\n   Keep 1M\n\n Enter to confirm · Esc to close\n"
        );
        let lines = screen(&text, 30);
        assert_eq!(strip(&lines, None), Some((2, 11)));
        assert_eq!(options(&lines, 2, 11), Some((7, vec![7, 8, 9])));
        assert_eq!(choose(&lines, 2, 11, 9, false), Some(b"\x1b[B\x1b[B\r".to_vec()));
        assert_eq!(choose(&lines, 2, 11, 7, false), Some(b"\r".to_vec()));
        assert_eq!(choose(&lines, 2, 11, 3, false), None);
    }

    #[test]
    fn ignores_the_echoed_prompt_above_a_dialog() {
        let text = format!(
            "{RULE_LINE}\n> please ask me first\n{RULE_LINE}\n Do you want to make this edit?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel\n"
        );
        let lines = screen(&text, 20);
        assert_eq!(options(&lines, 0, 7), Some((4, vec![4, 5])));
    }

    #[test]
    fn closes_a_dialog_once_a_new_input_box_follows() {
        let text = format!(
            "{RULE_LINE}\n Do you want to make this edit?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel\nYou chose option 2.\n\n{RULE_LINE}\n> \n{RULE_LINE}\n  ? for shortcuts\n"
        );
        let lines = screen(&text, 30);
        assert_eq!(strip(&lines, None), Some((8, 11)));
        assert!(!dialog(&lines, 8, 11));
    }

    #[test]
    fn skips_option_descriptions() {
        let text = format!(
            "{RULE_LINE}\n Do you want to proceed?\n › 1. Yes\n   2. Yes, and don't ask again\n       for ls in /tmp\n   3. No (esc)\n\n Press enter to confirm\n"
        );
        let lines = screen(&text, 20);
        assert_eq!(options(&lines, 0, 7), Some((2, vec![2, 3, 5])));
        assert_eq!(choose(&lines, 0, 7, 5, true), Some(b"\x1bOB\x1bOB\r".to_vec()));
    }

    #[test]
    fn finds_codex_style_dialogs_without_rules() {
        let text = "• Ran tests\n\n  Would you like to run the following command?\n\n  $ ls -la\n\n› 1. Yes, proceed\n  2. No, and tell Codex what to do\n\n  Press enter to confirm or esc to cancel\n";
        let lines = screen(text, 30);
        assert_eq!(strip(&lines, None), Some((2, 9)));
    }

    #[test]
    fn follows_the_cursor_without_rules() {
        let text = "• Answer one\n\n• Answer two\n\n› write the docs\n\n  ⏎ send   ⌃J newline\n";
        let lines = screen(text, 30);
        assert_eq!(strip(&lines, Some(4)), Some((4, 6)));
        assert_eq!(options(&lines, 4, 6), None);
    }

    #[test]
    fn reads_box_borders_as_rules() {
        assert!(is_rule("╭──────────────────────────────╮"));
        assert!(is_rule("  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌"));
        assert!(!is_rule("--- a/file.rs"));
        assert!(!is_rule("│ > hello │"));
    }
}
