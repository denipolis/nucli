use nucli_core::prompt::shows;
use nucli_core::strip;

use crate::mirror::Grid;

const FOOTERS: [&str; 6] = ["to confirm", "to cancel", "to close", "to select", "to navigate", "ctrl+c cancel"];

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub label: String,
    pub detail: String,
    pub checked: Option<bool>,
    row: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub context: Vec<String>,
    pub text: String,
    pub choices: Vec<Choice>,
    pub current: usize,
    top: usize,
    last: usize,
}

fn asked(grid: &Grid) -> Option<(usize, usize)> {
    let lines = &grid.lines;
    strip::strip(lines, grid.cursor)
        .filter(|(top, last)| strip::dialog(lines, *top, *last))
        .or_else(|| strip::frame(lines).filter(|(top, bottom)| strip::dialog(lines, *top, *bottom)))
}

pub fn covers(grid: &Grid, typed: &str) -> bool {
    asked(grid).is_some_and(|(top, last)| !shows(&grid.lines[top..=last], typed))
}

fn footer(line: &str) -> bool {
    let line = line.to_lowercase();
    FOOTERS.iter().any(|hint| line.contains(hint))
}

fn steps(line: &str) -> bool {
    line.trim_end().trim_end_matches(['→', ' ']).ends_with("Submit")
}

fn choice(line: &str, row: usize) -> Choice {
    let mut label = strip::label(line);
    if let Some((number, rest)) = label.split_once(['.', ')'])
        && !number.is_empty()
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && rest.starts_with(' ')
    {
        label = rest.trim_start().to_string();
    }
    let mut checked = None;
    for (mark, on) in [("[ ]", false), ("[x]", true), ("[✔]", true), ("[✓]", true)] {
        if let Some(rest) = label.strip_prefix(mark) {
            checked = Some(on);
            label = rest.trim_start().to_string();
            break;
        }
    }
    if let Some(end) = label.find("    ") {
        label.truncate(end);
    }
    Choice { label: label.trim_end_matches("(esc)").trim_end().to_string(), detail: String::new(), checked, row }
}

pub fn read(grid: &Grid) -> Option<Question> {
    let (top, last) = asked(grid)?;
    let lines = &grid.lines;
    let (current, rows) = strip::options(lines, top, last).unwrap_or((usize::MAX, Vec::new()));
    let first = rows.first().copied().unwrap_or(last + 1);
    let mut blocks: Vec<Vec<String>> = vec![Vec::new()];
    for line in &lines[top..first] {
        if line.trim().is_empty() || strip::is_rule(line) || steps(line) {
            blocks.push(Vec::new());
        } else if !(rows.is_empty() && footer(line)) {
            blocks.last_mut()?.push(line.trim_end().to_string());
        }
    }
    blocks.retain(|block| !block.is_empty());
    let asks = blocks.iter().rposition(|block| block.iter().any(|line| line.trim_end().ends_with('?')));
    let text = match asks {
        Some(at) => blocks.remove(at),
        None => blocks.pop().unwrap_or_default(),
    };
    let text = text.iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
    let context = blocks.join(&String::new());
    let choices = rows
        .iter()
        .enumerate()
        .map(|(index, &row)| {
            let end = rows.get(index + 1).copied().unwrap_or(last + 1);
            let detail = lines[row + 1..end]
                .iter()
                .take_while(|line| !line.trim().is_empty() && !strip::is_rule(line) && !footer(line))
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join(" ");
            Choice { detail, ..choice(&lines[row], row) }
        })
        .collect();
    Some(Question {
        context,
        text,
        choices,
        current: rows.iter().position(|&row| row == current).unwrap_or(0),
        top,
        last,
    })
}

impl Question {
    pub fn answer(&self, grid: &Grid, index: usize) -> Option<Vec<u8>> {
        let choice = self.choices.get(index)?;
        strip::choose(&grid.lines, self.top, self.last, choice.row, grid.application)
    }

    pub fn permission(&self) -> bool {
        (2..=3).contains(&self.choices.len())
            && self.choices.iter().all(|choice| choice.checked.is_none() && choice.detail.is_empty())
            && self.choices[0].label.starts_with("Yes")
            && self.choices.last().is_some_and(|choice| choice.label.starts_with("No"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(text: &str) -> Grid {
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        lines.resize(30, String::new());
        Grid { lines, cursor: None, application: false }
    }

    #[test]
    fn reads_a_question_with_described_options() {
        let screen = grid(
            "● I need one decision.\n\n────────────────────────────────────────\n ☐ Queue\n\nWhere should the retry queue live?\n\n❯ 1. Postgres, next to the orders\n     One database to back up\n  2. Redis\n     Faster, but one more service\n  3. Type something.\n────────────────────────────────────────\n  4. Chat about this\n\nEnter to select · ↑/↓ to navigate · Esc to cancel",
        );
        let question = read(&screen).unwrap();
        assert_eq!(question.text, "Where should the retry queue live?");
        assert_eq!(question.context, [" ☐ Queue"]);
        let labels: Vec<_> = question.choices.iter().map(|choice| choice.label.as_str()).collect();
        assert_eq!(labels[..3], ["Postgres, next to the orders", "Redis", "Type something."]);
        assert_eq!(question.choices[1].detail, "Faster, but one more service");
        assert_eq!(question.current, 0);
        assert!(!question.permission());
        assert_eq!(question.answer(&screen, 1).unwrap(), b"\x1b[B\r");
        assert_eq!(question.answer(&screen, 9), None);
    }

    #[test]
    fn reads_a_permission() {
        let screen = grid(
            "────────────────────────────────────────\n Bash command\n\n   npm run migrate\n   Run the migration\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for npm run commands\n   3. No, and tell the agent what to do differently (esc)\n\n Esc to cancel",
        );
        let question = read(&screen).unwrap();
        assert_eq!(question.text, "Do you want to proceed?");
        assert_eq!(question.context, [" Bash command", "", "   npm run migrate", "   Run the migration"]);
        assert!(question.permission());
        assert_eq!(question.choices[2].label, "No, and tell the agent what to do differently");
        assert_eq!(question.answer(&screen, 2).unwrap(), b"\x1b[B\x1b[B\r");
    }

    #[test]
    fn reads_boxes_to_tick() {
        let line = choice("❯ 1. [ ] Berths", 4);
        assert_eq!((line.label.as_str(), line.checked), ("Berths", Some(false)));
        assert_eq!(choice("  2. [✔] Tides", 5).checked, Some(true));
    }

    #[test]
    fn sees_no_question_in_a_plain_input() {
        assert_eq!(read(&grid("hello\n────────────────────\n❯ \n────────────────────\n  ? for shortcuts")), None);
    }
}
