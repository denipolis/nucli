use std::ops::Range;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

use crate::strip;

const MARKERS: [char; 3] = ['>', '❯', '›'];
pub const TAGS: [&str; 4] = ["[Image#", "[Pastedtext#", "[PastedContent", "[paste#"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Aside {
    Key(&'static [u8]),
    Retype,
}

pub fn aside(agent: &str) -> Option<Aside> {
    match agent {
        "claude" => Some(Aside::Key(b"\x13")),
        "codex" | "pi" => Some(Aside::Retype),
        _ => None,
    }
}

pub fn squash(text: &str) -> String {
    text.split_whitespace().collect()
}

pub fn shown(rows: &[String]) -> (String, bool) {
    (squash(rows.join(" ").trim_start().trim_start_matches(MARKERS)), rows.len() > 3)
}

pub fn rows(typed: &str, columns: usize) -> usize {
    let half = (columns / 2).max(8);
    typed.lines().map(|line| line.len() / half + 2).sum()
}

pub fn erase(typed: impl IntoIterator<Item = impl AsRef<str>>, columns: usize) -> Vec<u8> {
    typed.into_iter().fold(vec![5, 21, 21], |keys, text| [keys, vec![21; rows(text.as_ref(), columns)]].concat())
}

pub fn holds(shown: &str, typed: &str, cut: bool, pictures: bool) -> bool {
    let long = typed.lines().count() > 2 || typed.chars().count() > 200 || pictures;
    let typed = squash(typed);
    let (mut rest, mut left, mut tagged) = (shown, typed.as_str(), false);
    loop {
        let tag = TAGS.iter().filter_map(|tag| rest.find(tag)).min().filter(|_| long);
        let piece = &rest[..tag.unwrap_or(rest.len())];
        match left.find(piece) {
            Some(at) if tagged || cut || tag.is_some() || at == 0 => left = &left[at + piece.len()..],
            _ => return false,
        }
        let Some(tag) = tag else { break };
        tagged = true;
        rest = rest[tag..].split_once(']').map_or("", |(_, rest)| rest);
    }
    !shown.is_empty() && (tagged || cut || left.is_empty())
}

pub fn lines<T>(term: &Term<T>) -> Vec<String> {
    let text = |line| (0..term.columns()).map(|column| term.grid()[Line(line)][Column(column)].c).collect::<String>();
    (0..term.screen_lines() as i32).map(|line| text(line).trim_end().to_string()).collect()
}

pub fn draft<T>(term: &Term<T>, agent: &str) -> Option<String> {
    let lines = lines(term);
    let rows = input(term, agent, &lines)?;
    let columns = term.columns();
    let indent = if agent == "pi" { 0 } else { 2 };
    let cells = |row: usize| {
        let cells = &term.grid()[Line(row as i32)];
        let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        (indent..columns).map(move |column| &cells[Column(column)]).filter(move |cell| !cell.flags.intersects(spacers))
    };
    let placeholder = Flags::DIM | Flags::INVERSE;
    let typed = |row| cells(row).any(|cell| !cell.c.is_whitespace() && !cell.flags.intersects(placeholder));
    if !rows.clone().any(typed) {
        return None;
    }
    let text = |row| cells(row).map(|cell| cell.c).collect::<String>().trim_end().to_string();
    Some(unwrapped(&rows.map(text).collect::<Vec<_>>(), columns - indent).trim().to_string())
}

fn input<T>(term: &Term<T>, agent: &str, lines: &[String]) -> Option<Range<usize>> {
    if agent == "pi" {
        let (top, bottom) = strip::frame(lines)?;
        let cut = [top, bottom].into_iter().any(|row| lines[row].contains(" more "));
        return (!cut).then_some(top + 1..bottom);
    }
    if let Some((top, bottom)) = strip::input_rows(lines) {
        return Some(top + 1..bottom);
    }
    let shade = |row: usize| term.grid()[Line(row as i32)][Column(0)].bg;
    let top = lines.iter().rposition(|line| line.starts_with('›')).filter(|_| agent == "codex")?;
    let end = (top..lines.len()).find(|&row| shade(row) != shade(top)).unwrap_or(lines.len());
    (shade(top) != Color::Named(NamedColor::Background)).then_some(top..end)
}

fn unwrapped(lines: &[String], width: usize) -> String {
    let mut out = String::new();
    let mut before = "";
    for (index, line) in lines.iter().enumerate() {
        let first = line.split(' ').next().unwrap_or_default().chars().count();
        let last = before.rsplit(' ').next().unwrap_or_default().chars().count();
        out.push_str(match () {
            _ if index == 0 => "",
            _ if first == 0 || before.is_empty() => "\n",
            _ if last + first >= width - 1 => "",
            _ if before.chars().count() + 1 + first >= width => " ",
            _ => "\n",
        });
        out.push_str(line);
        before = line;
    }
    out
}

pub fn shows(lines: &[String], typed: &str) -> bool {
    let squash = |text: &str| text.chars().filter(|character| character.is_alphanumeric()).collect::<String>();
    let typed = squash(typed);
    let (own, other): (Vec<_>, Vec<_>) = lines
        .iter()
        .map(|line| squash(line))
        .filter(|line| line.chars().count() >= 4)
        .partition(|line| typed.contains(line.as_str()));
    !own.is_empty() && own.len() >= other.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn read(agent: &str, screen: &str) -> Option<String> {
        let mut term = Term::new(Config::default(), &TermSize::new(40, 8), VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut term, screen.as_bytes());
        draft(&term, agent)
    }

    #[test]
    fn reads_a_draft_typed_by_hand_and_no_placeholder() {
        let rule = "─".repeat(40);
        let claude = |text: &str| read("claude", &format!("{rule}❯\u{a0}{text}\r\n{rule}"));
        assert_eq!(claude("pick the pears\x1b[7m \x1b[0m").as_deref(), Some("pick the pears"));
        assert_eq!(claude("\x1b[7mT\x1b[27m\x1b[2mry \"water the beds\"\x1b[0m"), None);
        assert_eq!(claude("\x1b[7m \x1b[0m"), None);
        let shaded = |rows: [&str; 4]| {
            let rows = rows.map(|row| format!("\x1b[48;2;53;54;64m{row}\x1b[K\x1b[0m\r\n")).concat();
            read("codex", &format!("• Planned.\r\n{rows}  gpt-5 default"))
        };
        assert_eq!(
            shaded(["", "› pick the pears", "", "  and the plums"]).as_deref(),
            Some("pick the pears\n\nand the plums")
        );
        assert_eq!(shaded(["", "› \x1b[2mAsk Codex to do anything\x1b[22m", "", ""]), None);
        assert_eq!(read("codex", "› pick the pears\r\n\r\n  gpt-5 default"), None);
        let pi = |top: &str| read("pi", &format!("{top}\r\npick the pears\r\n> and the plums\r\n{rule}~/orchard"));
        assert_eq!(pi("──────────").as_deref(), Some("pick the pears\n> and the plums"));
        assert_eq!(pi("──── ↑ 9 more ────"), None);
    }

    #[test]
    fn joins_the_rows_a_draft_wraps_to() {
        let lines = |rows: &[&str]| rows.iter().map(|row| row.to_string()).collect::<Vec<_>>();
        let rows = lines(&["the early pears hang low and the late", "ones need two more weeks", "", "and the plums"]);
        assert_eq!(
            unwrapped(&rows, 38),
            "the early pears hang low and the late ones need two more weeks\n\nand the plums"
        );
        let link = format!("https://example.com/{}", "a".repeat(40));
        let cut = lines(&[&link[..37], &link[37..]]);
        assert_eq!(unwrapped(&cut, 38), link);
    }

    #[test]
    fn erases_every_row_a_narrow_input_wraps_to() {
        let line = "the north gate opens at nine and the young trees need water before that ".repeat(3);
        let lines = ["the north gate opens at nine and the young trees need water before noon"; 3].join("\n");
        for (typed, columns, needed) in [(&line, 42, 6), (&lines, 42, 8), (&line, 100, 3), (&lines, 100, 5)] {
            assert!((needed..needed * 3).contains(&rows(typed.trim(), columns)), "{columns} {typed}");
        }
        assert_eq!(erase(["a"], 80), [5, 21, 21, 21, 21]);
    }

    #[test]
    fn tells_a_dialog_from_the_text_just_typed() {
        let screen = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect::<Vec<_>>();
        let typed = "In reply to step a: Pick on idea b\n\n1. Keep the old name\n2. Press enter to confirm";
        assert!(shows(&screen(&["❯ In reply to step a: Pick on", "  idea b", "  1. Keep the old name"]), typed));
        let dialog = screen(&["Bash command", "rm notes.txt", "Do you want to proceed?", "❯ 1. Yes", "Esc to cancel"]);
        assert!(!shows(&dialog, typed));
        assert!(!shows(&dialog, "In reply to step a: Pick on idea b\n\nRun rm notes.txt"));
    }
}
