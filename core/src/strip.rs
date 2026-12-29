use std::ops::Range;

use crate::modes;

const RULE: &str = "─━═╌╍┄┅┈┉-";
const CORNERS: &[char] = &['╭', '╮', '╰', '╯', '┌', '┐', '└', '┘', '├', '┤'];
const MARKERS: &[char] = &['❯', '›', '▶', '→'];
const MENU_MARKERS: &[char] = &['❯', '▶', '→'];
const ARROWS: &[char] = &['←', '→', '↑', '↓'];
const CLAUDE_SPINNER: &[char] = &['·', '✢', '✳', '∗', '*', '✶', '✻', '✽'];
const CODEX_SPINNER: &[char] = &['•', '◦'];
const BRANCHES: &[char] = &['⎿', '└'];
const PROMPTS: [&str; 11] = [
    "enter to confirm",
    "esc to cancel",
    "esc to close",
    "press enter",
    "do you want to",
    "would you like to",
    "(y/n)",
    "[y/n]",
    "enter to select",
    "ctrl+c cancel",
    "ctrl+c to cancel",
];

pub fn is_rule(line: &str) -> bool {
    let text = line.trim().trim_matches(CORNERS);
    let count = text.chars().count();
    let lead = text.chars().take_while(|character| RULE.contains(*character)).count();
    lead >= 10
        || (lead > 0
            && count >= 10
            && text.chars().filter(|character| RULE.contains(*character)).count() * 10 >= count * 8)
}

pub fn barred(line: &str) -> Option<&str> {
    let text = line.trim().strip_prefix('│').filter(|text| !text.contains('│'))?;
    Some(text.strip_prefix(' ').unwrap_or(text))
}

pub fn prose(lines: &[String], rows: Range<usize>) -> String {
    let width = lines.iter().map(|line| line.chars().count()).max().unwrap_or(0);
    let mut text = String::new();
    let mut before: Option<usize> = None;
    for line in lines[rows].iter().filter(|line| !line.trim().is_empty() && !is_rule(line)) {
        let bar = barred(line);
        let word = line.trim().trim_start_matches('│').split_whitespace().next().map_or(0, |word| word.chars().count());
        let wrapped = bar.is_some() && before.is_some_and(|before| before + word + 2 >= width);
        if !wrapped && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(if wrapped { bar.unwrap_or_default() } else { bar.unwrap_or(line).trim() });
        before = bar.map(|_| line.trim_end().chars().count());
    }
    text
}

pub fn input_rows(lines: &[String]) -> Option<(usize, usize)> {
    if antigravity_panel(lines) {
        return None;
    }
    let rules: Vec<usize> = (0..lines.len()).filter(|&row| is_rule(&lines[row])).collect();
    rules
        .windows(2)
        .rev()
        .find(|pair| pair[1] - pair[0] <= 12 && lines[pair[0] + 1].trim_start().starts_with(['>', '❯', '›']))
        .map(|pair| (pair[0], pair[1]))
}

fn border(line: &str) -> bool {
    let text = line.trim();
    is_rule(line) || (text.starts_with("──") && text.ends_with("──"))
}

const PI_PICKERS: [(&str, &str); 3] =
    [("Session Tree", "↑/↓ move"), ("Fork from Message", "Select a user message"), ("Resume Session (", "")];

pub fn pi_picker(lines: &[String], row: usize) -> bool {
    PI_PICKERS.iter().any(|(title, next)| {
        lines[row].trim_start().starts_with(title)
            && lines.get(row + 1).is_some_and(|line| line.trim_start().starts_with(next))
    })
}

pub fn frame(lines: &[String]) -> Option<(usize, usize)> {
    if let Some(top) = (0..lines.len()).rev().find(|&row| pi_picker(lines, row)) {
        let bottom = (top..lines.len()).rev().find(|&row| border(&lines[row]))?;
        return Some((top, bottom));
    }
    let mut rules = (0..lines.len()).rev().filter(|&row| border(&lines[row]));
    let bottom = rules.next()?;
    let top = rules.next()?;
    if lines[top..bottom].iter().any(|line| pi_editor_hint(line)) {
        return Some((rules.nth(1)?, bottom));
    }
    Some((top, bottom))
}

fn pi_editor_hint(line: &str) -> bool {
    line.trim_start().starts_with("enter submit") && line.contains("ctrl+j newline")
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn numbered(line: &str) -> bool {
    let text = line.trim_start().trim_start_matches(MARKERS).trim_start();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && text[digits..].starts_with(". ")
}

fn asks(lines: &[String], top: usize, last: usize) -> bool {
    let region = &lines[top.min(last)..=last];
    region.iter().filter(|line| numbered(line)).count() >= 2
        || region.iter().any(|line| {
            let text = line.trim_start().to_lowercase();
            !text.starts_with("esc to cancel  ") && PROMPTS.iter().any(|prompt| text.contains(prompt))
        })
}

pub fn limit_wait(lines: &[String]) -> Option<String> {
    let last = lines.iter().rposition(|line| !blank(line))?;
    let start = last.saturating_sub(12);
    (start..=last).rev().find_map(|row| {
        let near = lines[row.saturating_sub(1).max(start)..=row].join(" ").to_lowercase();
        if !near.contains("usage limit") && !near.contains("/usage-credits") {
            return None;
        }
        let part = lines[row].split(['·', '•']).map(str::trim).find(|part| {
            let text = part.to_lowercase();
            text.contains("continu") && text.contains("automatically")
        })?;
        let mut chars = part.chars();
        chars.next().map(|first| first.to_lowercase().chain(chars).collect())
    })
}

fn navigates(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("↑/↓ Navigate · ") && !line.contains("tab Complete")
        || line == "enter Submit"
        || line.starts_with("enter Submit · ")
}

fn navigated(lines: &[String]) -> Option<(usize, usize)> {
    let hint = lines.iter().rposition(|line| navigates(line))?;
    if lines[hint + 1..].iter().filter(|line| !blank(line)).count() > 1 {
        return None;
    }
    let floor = hint.saturating_sub(30);
    let near = |wanted: &dyn Fn(&str) -> bool| (floor..hint).rev().find(|&row| wanted(&lines[row]));
    let top = near(&is_rule)
        .map(|row| row + 1)
        .or_else(|| near(&|line| line.trim_end().ends_with('?')))
        .unwrap_or_else(|| block_start(lines, hint.saturating_sub(2)));
    Some((top, hint))
}

pub fn dialog(lines: &[String], top: usize, last: usize) -> bool {
    (top..last).any(|row| pi_picker(lines, row) || pi_editor_hint(&lines[row]))
        || navigates(&lines[last])
        || asks(lines, top, last)
        || options(lines, top, last).is_some()
}

fn block_start(lines: &[String], mut row: usize) -> usize {
    while row > 0 && !blank(&lines[row - 1]) {
        row -= 1;
    }
    row
}

fn question_top(lines: &[String], floor: usize, last: usize, mut top: usize) -> usize {
    while top > floor + 1
        && !lines[top..=last].iter().any(|line| line.trim_end().ends_with('?'))
        && blank(&lines[top - 1])
        && last - top < 16
    {
        top = block_start(lines, top - 2);
    }
    top
}

fn chain(rules: &[usize], below: usize) -> Option<usize> {
    let mut top = None;
    let mut edge = below;
    for &rule in rules.iter().rev().filter(|&&rule| rule < below) {
        if edge - rule > 25 {
            break;
        }
        top = Some(rule);
        edge = rule;
    }
    top
}

pub fn strip(lines: &[String], cursor: Option<usize>) -> Option<(usize, usize)> {
    if let Some(menu) = navigated(lines) {
        return Some(menu);
    }
    let last = lines.iter().rposition(|line| !blank(line))?;
    let most = (lines.len() * 7 / 10).max(3);
    let floor = (last + 1).saturating_sub(most);
    let rules: Vec<usize> = (floor..=last).filter(|&row| is_rule(&lines[row])).collect();
    let input = rules
        .windows(2)
        .rev()
        .find(|pair| pair[1] - pair[0] <= 12 && lines[pair[0] + 1].trim_start().starts_with(['>', '❯', '›']))
        .map(|pair| pair[1]);
    let menu = options(lines, input.unwrap_or(floor), last).map(|(_, rows)| rows[0]);
    let mut top = match (menu, rules.last()) {
        (Some(first), _) => chain(&rules, first).unwrap_or_else(|| {
            let above =
                |start: usize| (start > floor + 1 && blank(&lines[start - 1])).then(|| block_start(lines, start - 2));
            let start = block_start(lines, first);
            let title = above(start).unwrap_or(start);
            let asked = |from: usize| lines[from..first].iter().any(|line| line.trim_end().ends_with('?'));
            match above(title) {
                Some(question) if !asked(title) && asked(question) => question,
                _ => title,
            }
        }),
        (None, Some(&rule)) if asks(lines, rule, last) => chain(&rules, rule).unwrap_or(rule),
        (None, Some(&rule)) => match rules.iter().rev().nth(1) {
            Some(&above) if rule - above <= 12 => above,
            _ => rule,
        },
        (None, None) => {
            let anchor = cursor.filter(|&row| row >= floor && row <= last).unwrap_or(last);
            let top = block_start(lines, anchor);
            if asks(lines, (last + 1).saturating_sub(25).max(floor), last) {
                question_top(lines, floor, last, top)
            } else {
                top
            }
        }
    };
    if let Some(row) = cursor.filter(|&row| row >= floor && row < top) {
        top = row;
    }
    Some((top.max(floor), last))
}

fn indent(line: &str) -> Option<usize> {
    line.chars().position(|character| !character.is_whitespace())
}

fn selected(line: &str, angle: bool) -> Option<(usize, Option<usize>)> {
    let lead = line.chars().take_while(|character| character.is_whitespace()).count();
    let mut chars = line.chars().skip(lead);
    let marker = chars.next().filter(|marker| MARKERS.contains(marker) || (angle && *marker == '>'))?;
    let gap = chars.clone().take_while(|character| *character == ' ').count();
    let text = chars.nth(gap)?;
    let menu = marker == '>' || MENU_MARKERS.contains(&marker) || (text.is_ascii_digit() && numbered(line));
    let column = lead + 1 + gap;
    let mark = (!text.is_alphanumeric() && chars.next() == Some(' ')).then_some(column + 2);
    (gap > 0 && menu).then_some((column, mark))
}

pub fn options(lines: &[String], top: usize, last: usize) -> Option<(usize, Vec<usize>)> {
    (top..=last).rev().find_map(|current| around(lines, top, last, current))
}

fn around(lines: &[String], top: usize, last: usize, current: usize) -> Option<(usize, Vec<usize>)> {
    let (column, mark) = selected(&lines[current], navigates(&lines[last]))?;
    let deepest = mark.unwrap_or(column);
    let walk = |rows: &mut dyn Iterator<Item = usize>| {
        let mut found = Vec::new();
        for row in rows {
            match indent(&lines[row]) {
                Some(depth) if depth == column || Some(depth) == mark => found.push(row),
                Some(depth) if depth > deepest => {}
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

pub fn label(line: &str) -> String {
    line.trim_start().trim_start_matches(MARKERS).trim_start_matches('>').trim().to_string()
}

pub struct Tabs {
    pub title: Option<String>,
    pub current: usize,
    pub labels: Vec<String>,
}

pub fn tabs(line: &str, marked: Range<usize>) -> Option<Tabs> {
    let characters: Vec<char> = line.chars().collect();
    let mut parts: Vec<(usize, String)> = Vec::new();
    let mut gap = 2;
    for (column, &character) in characters.iter().enumerate() {
        if character.is_whitespace() || ARROWS.contains(&character) {
            gap += 1;
            continue;
        }
        match parts.last_mut() {
            Some((_, part)) if gap < 2 => {
                part.extend(std::iter::repeat_n(' ', gap));
                part.push(character);
            }
            _ => parts.push((column, character.to_string())),
        }
        gap = 0;
    }
    if !parts.last()?.1.ends_with("Submit") {
        return None;
    }
    let mut current =
        parts.iter().position(|(start, part)| *start < marked.end && marked.start < start + part.chars().count())?;
    let title = (current > 0 && parts[0].1 == "Ask").then(|| parts.remove(0).1);
    current -= usize::from(title.is_some());
    Some(Tabs { title, current, labels: parts.into_iter().map(|(_, part)| part).collect() })
}

fn activity_line(lines: &[String]) -> Option<String> {
    let lines = input_rows(lines).map_or(lines, |(top, _)| &lines[..=top]);
    let last = lines.iter().rposition(|line| !blank(line))?;
    let first = last.saturating_sub(15);
    let recent = || lines[first..=last].iter().rev();
    (first..=last)
        .rev()
        .find_map(|row| retry_line(&lines[row..=last]))
        .or_else(|| recent().find(|line| working_line(line)).cloned())
        .or_else(|| recent().find(|line| border(line) && line.chars().any(braille)).cloned())
}

pub fn claude_spins(lines: &[String]) -> bool {
    activity_line(lines).filter(|line| !retrying(line)).is_some_and(|line| {
        spun(&line).is_some_and(|(glyph, text)| CLAUDE_SPINNER.contains(&glyph) && text.contains('…'))
    })
}

pub fn activity(lines: &[String]) -> Option<String> {
    let line = activity_line(lines)?;
    let text = line
        .trim_start_matches(|character: char| !character.is_alphanumeric())
        .trim_end_matches(|character: char| RULE.contains(character) || character == ' ');
    let text = [
        "escape to interrupt",
        "esc to interrupt · ",
        " · esc to interrupt",
        " • esc to interrupt",
        "esc to interrupt",
    ]
    .iter()
    .fold(text.to_string(), |text, hint| text.replace(hint, ""));
    Some(text.replace("()", "").trim().to_string())
}

fn braille(character: char) -> bool {
    ('\u{2801}'..='\u{28ff}').contains(&character)
}

fn spun(line: &str) -> Option<(char, &str)> {
    let mut chars = line.strip_prefix(' ').unwrap_or(line).chars();
    let glyph = chars.next()?;
    let text = chars.as_str().strip_prefix(' ')?.trim_start();
    (braille(glyph) || CLAUDE_SPINNER.contains(&glyph) || CODEX_SPINNER.contains(&glyph)).then_some((glyph, text))
}

fn working_line(line: &str) -> bool {
    let Some((glyph, text)) = spun(line) else { return false };
    let interrupts = text.contains("to interrupt");
    if CLAUDE_SPINNER.contains(&glyph) {
        interrupts || text.contains('…')
    } else if CODEX_SPINNER.contains(&glyph) {
        interrupts || timed(text)
    } else {
        text.starts_with(char::is_alphanumeric)
    }
}

fn timed(text: &str) -> bool {
    text.split('(').skip(1).any(elapsed)
}

pub fn elapsed(text: &str) -> bool {
    let unit = text.trim_start_matches(|character: char| character.is_ascii_digit());
    unit.len() < text.len() && unit.starts_with(['h', 'm', 's'])
}

fn retry_line(lines: &[String]) -> Option<String> {
    let line = lines.first()?;
    let text = line.trim_start();
    let status = match spun(line) {
        Some((glyph, _)) if CODEX_SPINNER.contains(&glyph) => working_line(line),
        Some(_) => true,
        None => {
            text.starts_with("Retrying")
                || text.strip_prefix('⎿').is_some_and(|text| text.trim_start().starts_with("API Error"))
        }
    };
    let rest = lines[1..].iter().take(2).map_while(|line| {
        let text = line.strip_prefix("  ")?.trim_end();
        text.starts_with(|character: char| !character.is_whitespace() && !BRANCHES.contains(&character)).then_some(text)
    });
    let line = std::iter::once(line.trim_end()).chain(rest).collect::<Vec<_>>().join(" ");
    (status && retrying(&line)).then_some(line)
}

pub fn retrying(line: &str) -> bool {
    let line = line.to_lowercase();
    ["retrying", "reconnecting", "will retry", "next try"].iter().any(|word| {
        line.match_indices(word).any(|(at, _)| {
            let before = line[..at].trim_end();
            let after = line[at + word.len()..].trim_start_matches(|character: char| !character.is_alphanumeric());
            let number = |text: &str| text.starts_with(|character: char| character.is_ascii_digit());
            (before.ends_with(['·', ',']) || !before.contains(char::is_alphanumeric))
                && (after.strip_prefix("in ").is_some_and(wait)
                    || after.strip_prefix("attempt ").is_some_and(number)
                    || after.starts_with("once, waiting")
                    || tries(after.split([' ', ')']).next().unwrap_or_default()).is_some())
        })
    })
}

fn wait(text: &str) -> bool {
    let unit = text.trim_start_matches(|character: char| character.is_ascii_digit());
    elapsed(text) || (unit.len() < text.len() && unit.starts_with(" sec"))
}

pub fn tries(word: &str) -> Option<&str> {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    word.split_once('/').filter(|(tried, all)| number(tried) && number(all)).map(|_| word)
}

pub fn reason(lines: &[String]) -> Option<&str> {
    let row = lines.iter().rposition(|line| working_line(line) && retrying(line))?;
    let text = lines.get(row + 1)?.trim_start().strip_prefix('└')?.trim();
    (!text.starts_with("Tip: ")).then_some(text)
}

pub fn pi_failed(lines: &[String]) -> bool {
    let Some((top, _)) = frame(lines).filter(|(top, _)| lines[*top].chars().any(braille)) else { return false };
    let Some(last) = lines[..top].iter().rposition(|line| !blank(line)) else { return false };
    lines[..=last].iter().rev().take_while(|line| !blank(line)).any(|line| line.starts_with(" Error: "))
}

fn antigravity_footer(line: &str) -> Option<&str> {
    let (left, right) = line.trim_end().rsplit_once("  ")?;
    let known = left.len() > 8
        && ["", "? for shortcuts", "esc to cancel", "Press up to edit queued messages"].contains(&left.trim());
    (known && right.contains(" · ")).then_some(right)
}

fn antigravity_panel(lines: &[String]) -> bool {
    let mut rows = lines.iter().rev().filter(|line| !blank(line));
    rows.next().is_some_and(|line| antigravity_footer(line).is_some())
        && rows
            .take(2)
            .map(|line| line.trim())
            .any(|line| navigates(line) || line.starts_with("Keyboard: ") || line.starts_with("↑/↓ Scroll · "))
}

pub fn antigravity_approval(lines: &[String]) -> Option<Vec<String>> {
    let quoted = |line: &String| line.trim_start().strip_prefix('┃').map(|text| text.trim().to_string());
    let hint = lines.iter().rposition(|line| quoted(line).is_some_and(|text| text.starts_with("ctrl+k approve")))?;
    let mut rows: Vec<String> = lines[..hint].iter().rev().map_while(quoted).collect();
    rows.retain(|text| !text.is_empty() && !is_rule(text));
    rows.reverse();
    Some(rows)
}

pub fn antigravity_working(lines: &[String]) -> Option<bool> {
    let spins = |line: &String| {
        let mut chars = line.chars();
        chars.next().is_some_and(|glyph| !glyph.is_alphanumeric() && !glyph.is_whitespace())
            && chars.as_str().starts_with("  ")
            && ["...", "…"].iter().any(|dots| line.trim_end().ends_with(dots) || line.contains(&format!("{dots} ")))
    };
    let top = input_rows(lines).map_or(lines.len(), |(top, _)| top);
    if (top.saturating_sub(8)..top).any(|row| spins(&lines[row]) || retry_line(&lines[row..top]).is_some()) {
        return Some(true);
    }
    (!antigravity_panel(lines)).then_some(false)
}

pub fn codex_plan(lines: &[String]) -> bool {
    lines.iter().rev().filter(|line| !blank(line)).take(3).any(|line| {
        line.contains("? for shortcuts") && line.contains("Plan mode")
            || line.trim().starts_with("Plan mode (⇧tab to cycle)")
            || line.contains("  Plan mode (⇧tab to cycle)")
            || line.starts_with("        ") && line.trim() == "Plan mode"
    })
}

pub fn mode(lines: &[String], plain: Option<&str>) -> Option<String> {
    let last = lines.iter().rposition(|line| !blank(line))?;
    if let Some(footer) = antigravity_footer(&lines[last]) {
        return match footer.split(" · ").next()? {
            "auto" => Some(modes::AUTO.into()),
            "plan" => Some(modes::PLAN.into()),
            "accept-edits" => Some(modes::ACCEPT.into()),
            _ => plain.map(String::from),
        };
    }
    if codex_plan(lines) {
        return Some(modes::PLAN.into());
    }
    let named = lines[last.saturating_sub(15)..=last].iter().rev().find_map(|line| {
        let rest = line.trim_start().strip_prefix(['⏵', '⏸'])?.trim_start_matches(['⏵', '⏸']);
        let name = match [" on (", " on ·"].iter().find_map(|end| rest.split_once(end)) {
            Some((name, _)) => name,
            None => rest.trim_end().strip_suffix(" on")?,
        };
        let name = name.trim();
        let word = |character: char| character.is_alphabetic() || matches!(character, ' ' | '\'');
        (!name.is_empty() && name.chars().all(word)).then(|| modes::name(name).to_string())
    });
    let below = lines.iter().rposition(|line| is_rule(line)).map_or(0, |rule| rule + 1);
    let footer = |line: &String| line.contains("? for shortcuts") || line.contains("← for agents");
    let unnamed = || lines[below..].iter().any(footer);
    named.or_else(|| plain.filter(|_| unnamed()).map(String::from))
}

pub fn tasks(lines: &[String]) -> Option<Vec<(char, String)>> {
    let (_, bottom) = input_rows(lines)?;
    let task = |part: &str| {
        let text = part.trim();
        let key = text.chars().next().filter(|key| ARROWS.contains(key));
        let text = text.trim_start_matches(ARROWS).trim_start();
        let (count, noun) = text.split_once(' ')?;
        let plural = if count == "1" { "" } else { "s" };
        match noun {
            "task(s)" => return Some(('↓', format!("{count} shell{plural}"))),
            "subagent(s)" => return Some(('↓', format!("{count} agent{plural}"))),
            _ => {}
        }
        let words = noun.chars().all(|character| character.is_alphabetic() || character == ' ');
        (count.parse::<usize>().is_ok() && words).then(|| (key.unwrap_or('↓'), text.to_string()))
    };
    let last = lines.iter().rposition(|line| !blank(line)).unwrap_or(bottom);
    let below = match antigravity_footer(&lines[last]).filter(|_| last > bottom) {
        Some(_) => &lines[last..=last],
        None => &lines[bottom + 1..lines.len().min(bottom + 4)],
    };
    Some(below.iter().flat_map(|line| line.split(" · ")).flat_map(|part| part.split(", ")).filter_map(task).collect())
}

pub fn background(lines: &[String], agents: bool) -> Option<bool> {
    let tasks = tasks(lines)?;
    Some(tasks.iter().any(|(key, task)| {
        let noun = task.split_once(' ').map_or("", |(_, noun)| noun);
        match key {
            '←' => agents,
            _ => ["shell", "monitor", "agent", "background task"].iter().any(|kind| noun.starts_with(kind)),
        }
    }))
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TaskDialog {
    List { current: Option<usize>, rows: Vec<(usize, String)>, stops: bool },
    Detail { title: String },
}

pub fn task_dialog(lines: &[String]) -> Option<TaskDialog> {
    let footer = lines.iter().rposition(|line| !blank(line))?;
    let hint = &lines[footer];
    let list = ["to navigate", "to go back", "Enter to show"];
    if !hint.contains("Esc to close") || !list.iter().any(|words| hint.contains(words)) {
        return None;
    }
    let top = lines[..footer].iter().rposition(|line| line.starts_with('─') && is_rule(line)).map_or(0, |row| row + 1);
    if hint.contains("to go back") {
        let title = lines[top..footer].iter().find(|line| !blank(line))?.trim().to_string();
        return Some(TaskDialog::Detail { title });
    }
    let rows = (top..footer)
        .filter_map(|row| {
            let text = lines[row].trim_start().trim_start_matches(MARKERS).trim_start();
            let label = text.strip_prefix('⏺')?.trim();
            Some((row, label.split("  ").next().unwrap_or(label).trim().to_string()))
        })
        .collect();
    let current = (top..footer).find(|&row| lines[row].trim_start().starts_with(MENU_MARKERS));
    Some(TaskDialog::List { current, rows, stops: hint.contains("to stop") })
}

pub fn agent_list(lines: &[String]) -> Option<(Option<usize>, Vec<String>)> {
    let bottom = lines.iter().rposition(|line| line.starts_with('─') && is_rule(line))?;
    let rows: Vec<&String> = lines.get(bottom + 2..)?.iter().filter(|line| !blank(line)).collect();
    let text = |line: &str| line.trim_start().trim_start_matches(MENU_MARKERS).trim().to_string();
    if !rows.first().is_some_and(|line| text(line).ends_with(" main")) {
        return None;
    }
    let current = rows.iter().position(|line| line.trim_start().starts_with(MENU_MARKERS));
    Some((current, rows.iter().map(|line| text(line)).collect()))
}

pub fn arrow(key: char, application: bool) -> Vec<u8> {
    let code = match key {
        '↑' => 'A',
        '→' => 'C',
        '←' => 'D',
        _ => 'B',
    };
    format!("\x1b{}{code}", if application { 'O' } else { '[' }).into_bytes()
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
    let toggles = lines[last].contains("space Toggle") && ["[ ]", "[x]"].iter().any(|mark| lines[row].contains(mark));
    bytes.push(if toggles { b' ' } else { b'\r' });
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
    fn sees_the_input_box_only_when_the_agent_shows_it() {
        let prompt = format!("hello\n{RULE_LINE}\n❯ \n{RULE_LINE}\n  ? for shortcuts");
        assert_eq!(input_rows(&screen(&prompt, 20)), Some((1, 3)));
        let panel = format!(
            "{RULE_LINE}\n\n  Settings  Status  Config\n\n  ╭{RULE_LINE}╮\n  │ ⌕ Search settings…\n  ╰{RULE_LINE}╯\n\n  ❯ Auto-compact   on\n    Show tips      on\n\n  Esc to go back"
        );
        assert_eq!(input_rows(&screen(&panel, 20)), None);
    }

    #[test]
    fn reads_the_marked_question_tab() {
        let found = tabs("  Ask  Scope ✔  Symlink   Deps check   Submit", 16..25).unwrap();
        assert_eq!(found.title.as_deref(), Some("Ask"));
        assert_eq!(found.labels, ["Scope ✔", "Symlink", "Deps check", "Submit"]);
        assert_eq!(found.current, 1);
        let found = tabs("← ☐ Scope  ✔ Submit  →", 2..9).unwrap();
        assert_eq!((found.current, found.labels.len()), (0, 2));
        assert!(tabs("  12 + let ready = true;", 0..20).is_none());
    }

    #[test]
    fn reads_antigravity_menus() {
        let footer = "esc to cancel                         auto · Gemini Helium · high";
        let ask = |rows: &str, hint: &str| {
            screen(
                &format!(
                    "> earlier prompt\n\n  answer\n\nQuestion\n{RULE_LINE}\n\nQuestion 1/2: Which?\n\n{rows}\n\n  ↑/↓ Navigate · {hint}\n{footer}"
                ),
                30,
            )
        };
        let one = ask("  1. Red\n> 2. Green\n  3. Write-in...", "→ Next · enter Select · esc Skip");
        let (top, last) = strip(&one, None).unwrap();
        assert_eq!((top, last), (6, 13));
        assert_eq!(options(&one, top, last), Some((10, vec![9, 10, 11])));
        assert_eq!(label(&one[10]), "2. Green");
        assert_eq!(choose(&one, top, last, 9, false), Some(b"\x1b[A\r".to_vec()));
        let many = ask("> 1. [x] Cheese\n  2. [ ] Ham\n  3. Write-in...", "space Toggle · enter Submit All · esc Skip");
        assert_eq!(choose(&many, 6, 13, 10, false), Some(b"\x1b[B ".to_vec()));
        assert_eq!(choose(&many, 6, 13, 11, false), Some(b"\x1b[B\x1b[B\r".to_vec()));
        let trust = screen(
            &format!(
                "Accessing workspace:\n\n/work\n\nDo you trust the contents of this project?\n\nIt needs permission.\n\n> Yes, I trust this folder\n  No, exit\n\n  ↑/↓ Navigate · enter Confirm\n{footer}"
            ),
            30,
        );
        assert_eq!(strip(&trust, None), Some((4, 11)));
        assert!(dialog(&trust, 4, 11));
        assert_eq!(options(&trust, 4, 11), Some((8, vec![8, 9])));
        let done = screen(&format!("  ↑/↓ Navigate · enter Select\n{RULE_LINE}\n> \n{RULE_LINE}\n{footer}"), 30);
        assert!(!strip(&done, None).is_some_and(|(top, last)| dialog(&done, top, last)));
        let amend = screen(
            &format!(
                "> earlier\n\nCommand\n{RULE_LINE}\n\nRun this command?\n> 1. Yes, and tell Antigravity CLI what to do next\n    >\n  2. No, cancel\n\n  enter Submit\n{footer}"
            ),
            30,
        );
        assert_eq!(strip(&amend, None), Some((4, 10)));
        assert!(dialog(&amend, 4, 10));
        let menu = screen(
            &format!(
                "{RULE_LINE}\n> /mo\n{RULE_LINE}\n> /model  Choose\n  /mode   Mode\n\n  ↑/↓ Navigate · enter Select · tab Complete\n{footer}"
            ),
            30,
        );
        assert_eq!(input_rows(&menu), Some((0, 2)));
        let panel = screen(
            &format!(
                "{RULE_LINE}\n> hi\n{RULE_LINE}\n> \n{RULE_LINE}\nMCP Servers\n\nKeyboard: ↑/↓ Navigate  esc Exit\n{footer}"
            ),
            30,
        );
        assert_eq!((input_rows(&panel), antigravity_working(&panel)), (None, None));
        let wrapped = screen(
            &format!(
                "{RULE_LINE}\nKeyboard: ↑/↓ Navigate  enter Select  f4 Delete\n  tab Switch Tab  esc Go back\n{footer}"
            ),
            30,
        );
        assert_eq!((input_rows(&wrapped), antigravity_working(&wrapped)), (None, None));
        let blocked = screen(
            &format!(
                " ┃ Upgrade\n\n ┃ self needs approval for Bash\n ┃ {RULE_LINE}\n ┃\n ┃ ● Bash(sleep 20)\n ┃\n ┃ ctrl+k approve · alt+j manage\n{RULE_LINE}\n> \n{RULE_LINE}\n{footer}"
            ),
            30,
        );
        assert_eq!(antigravity_approval(&blocked).unwrap(), ["self needs approval for Bash", "● Bash(sleep 20)"]);
        assert_eq!(antigravity_approval(&wrapped), None);
        let compacting = screen(
            &format!("⣯  Compacting conversation… (3s · esc to cancel)\n{RULE_LINE}\n> \n{RULE_LINE}\n{footer}"),
            30,
        );
        assert_eq!(antigravity_working(&compacting), Some(true));
        assert!(!strip(&menu, None).is_some_and(|(top, last)| dialog(&menu, top, last)));
        assert_eq!((antigravity_working(&menu), antigravity_working(&one)), (Some(false), None));
    }

    #[test]
    fn reads_the_antigravity_footer() {
        let footer = |left: &str, right: &str| {
            let list =
                "  ● [01:05:15] sleep 45 running\n  ● [01:05:16] sleep 46 running\n  ● Agent(research: Counter)\n";
            let spinner = if left.starts_with("esc") { "⣾  Generating...\n└ Tip: Use /diff.\n" } else { "" };
            screen(
                &format!("  answer\n{spinner}{RULE_LINE}\n> \n{RULE_LINE}\n{list}{RULE_LINE}\n{left:<40}{right}"),
                30,
            )
        };
        let busy = footer("esc to cancel", "auto · Gemini Helium · high · 2 task(s) · 1 subagent(s) · /tasks");
        assert_eq!(antigravity_working(&busy), Some(true));
        assert_eq!(mode(&busy, None).as_deref(), Some("auto"));
        assert_eq!(tasks(&busy), Some(vec![('↓', "2 shells".to_string()), ('↓', "1 agent".to_string())]));
        assert_eq!(background(&busy, false), Some(true));
        let queued = screen(
            &format!(
                "⣷  Running command... 1s\n\n▸ next (alt+m to send immediately)\n{RULE_LINE}\n> \n{RULE_LINE}\n  Press up to edit queued messages      auto · Gemini Helium · high"
            ),
            30,
        );
        assert_eq!((antigravity_working(&queued), mode(&queued, None).as_deref()), (Some(true), Some("auto")));
        let idle = footer("? for shortcuts", "Gemini Helium · high");
        assert_eq!(antigravity_working(&idle), Some(false));
        assert_eq!((mode(&idle, Some("manual")).as_deref(), tasks(&idle)), (Some("manual"), Some(Vec::new())));
        assert_eq!(mode(&footer("", "accept-edits · Gemini Helium · high"), None).as_deref(), Some("accept edits"));
        assert_eq!(mode(&footer("? for shortcuts", "plan · Gemini Helium · high"), None).as_deref(), Some("plan"));
    }

    #[test]
    fn reads_the_permission_mode() {
        let lines = |last: &str| vec!["❯ ".to_string(), last.to_string()];
        assert_eq!(
            mode(&lines("  ⏵⏵ auto mode on (shift+tab to cycle) · esc to interrupt"), None).as_deref(),
            Some("auto")
        );
        assert_eq!(mode(&lines("  ⏸ plan mode on (shift+tab to cycle)"), None).as_deref(), Some("plan"));
        assert_eq!(mode(&lines("  ? for shortcuts"), None), None);
        assert_eq!(mode(&lines("  ? for shortcuts"), Some("manual")).as_deref(), Some("manual"));
        assert_eq!(
            mode(&lines("  ⏸ manual mode on · ? for shortcuts · ← for agents"), None).as_deref(),
            Some("manual")
        );
        assert_eq!(mode(&lines("  ⏵⏵ don't ask on (shift+tab to cycle)"), None).as_deref(), Some("don't ask"));
        assert_eq!(
            mode(&lines("  ⏵⏵ bypass permissions on (shift+tab to cycle)"), None).as_deref(),
            Some("bypass permissions")
        );
        assert_eq!(mode(&lines("  gpt-5 medium · ~/work"), Some("default")), None);
        assert_eq!(
            mode(&lines("  ← for agents · ? for shortcuts      Plan mode (⇧tab to cycle)"), None).as_deref(),
            Some("plan")
        );
        assert_eq!(mode(&lines("                                      Plan mode"), None).as_deref(), Some("plan"));
        let warned = lines("  ← for agents        Plan mode (⇧tab to cycle) · ⚠ 1 warning · f2 to view");
        assert_eq!(mode(&warned, Some("default")).as_deref(), Some("plan"));
        let plain = lines("  ← for agents                          ⚠ 1 warning · f2 to view");
        assert_eq!(mode(&plain, Some("default")).as_deref(), Some("default"));
        let told = format!("press ? for shortcuts\n{RULE_LINE}\n› hello\n{RULE_LINE}\n  gpt-5 default · ~/work\n");
        assert_eq!(mode(&screen(&told, 12), Some("default")), None);
        assert_eq!(mode(&lines(r#"222 +    let tall = lines("  ⏸ plan mode on (shift+tab to cycle)");"#), None), None);
        assert_eq!(mode(&lines("  ⏵⏵ x = 1 on (shift+tab to cycle)"), None), None);
        assert_eq!(
            mode(&lines("  ⏵⏵ auto mode on · 1 shell · ← 1 agent · ↓ to manage"), None).as_deref(),
            Some("auto")
        );
        assert_eq!(mode(&lines("  ⏵⏵ accept edits on"), None).as_deref(), Some("accept edits"));
        let mut tall = lines("  ⏸ plan mode on (shift+tab to cycle)");
        tall.extend(std::iter::repeat_n(String::new(), 30));
        assert_eq!(mode(&tall, None).as_deref(), Some("plan"));
    }

    #[test]
    fn reads_the_usage_limit_wait_apart_from_questions() {
        let wait = "  Usage limit reached · limit resets 9:40am\n  Continuing automatically at 9:40am · Esc to cancel · /usage-credits to continue now";
        let below = format!("⏺ You've hit your 5-hour limit · resets 9:40am\n\n{RULE_LINE}\n❯ \n{RULE_LINE}\n{wait}\n");
        let instead = format!("⏺ You've hit your 5-hour limit · resets 9:40am\n\n{RULE_LINE}\n{wait}\n{RULE_LINE}\n");
        for text in [below, instead] {
            assert_eq!(limit_wait(&screen(&text, 30)).as_deref(), Some("continuing automatically at 9:40am"));
        }
        let paused = "⏺ Goal paused · usage limit reached · continues automatically when it resets";
        assert_eq!(limit_wait(&screen(paused, 30)).as_deref(), Some("continues automatically when it resets"));
        let question =
            format!("{RULE_LINE}\n Continue automatically after the update?\n\n Enter to confirm · Esc to cancel\n");
        assert_eq!(limit_wait(&screen(&question, 30)), None);
        let quoted = format!("⏺ It said usage limit reached.\n\n{}\n{RULE_LINE}\n❯ \n{RULE_LINE}\n", "\n".repeat(14));
        assert_eq!(limit_wait(&screen(&quoted, 40)), None);
    }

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
    fn sees_a_setup_dialog() {
        let text = format!(
            "⏺ Earlier answer\n\n{RULE_LINE}\n Teach auto mode about your environment?\n\n Auto mode works better when it knows your tools.\n\n ❯ 1. Yes, set it up\n   2. Not now\n\n Enter to confirm · Esc to cancel\n"
        );
        let lines = screen(&text, 30);
        let (top, last) = strip(&lines, None).unwrap();
        assert!(dialog(&lines, top, last));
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
    fn opens_an_unnumbered_menu_with_its_title() {
        let dashed = "╌".repeat(60);
        let text = format!(
            "Welcome to Claude Code\n\n Let's get started.\n\n Choose the text style that looks best with your terminal\n To change this later, run /theme\n\n ❯ ✔ Auto (match terminal)\n     Dark mode\n     Light mode\n\n {dashed}\n  1  function greet() {{\n {dashed}\n  Syntax theme: Monokai Extended\n"
        );
        let lines = screen(&text, 40);
        assert_eq!(strip(&lines, None), Some((4, 14)));
        assert!(dialog(&lines, 4, 14));
        assert_eq!(choose(&lines, 4, 14, 9, false), Some(b"\x1b[B\x1b[B\r".to_vec()));
    }

    #[test]
    fn joins_the_rows_beside_a_bar_as_they_were_before_the_wrap() {
        let rule = "─".repeat(40);
        let rows = [
            rule.as_str(),
            " Trust this folder?",
            " │ /home/mira/work/a/long/path/to/orchar",
            " │ d",
            " │ git log --oneline --all --decorate",
            " │  --graph",
            " │ ls",
            " │ pwd",
            " Proceed?",
        ];
        let rows = rows.map(String::from);
        assert_eq!(prose(&rows, 1..4), "Trust this folder? /home/mira/work/a/long/path/to/orchard");
        assert_eq!(prose(&rows, 4..9), "git log --oneline --all --decorate --graph ls pwd Proceed?");
        assert_eq!(barred("│ Name │ Size │"), None);
    }

    #[test]
    fn leaves_numbered_prompts_in_the_history_alone() {
        let text = format!(
            "> 1. fix the tests\n  2. update the docs\n⏺ Done.\n\n{RULE_LINE}\n> \n{RULE_LINE}\n  ? for shortcuts\n"
        );
        let lines = screen(&text, 30);
        assert_eq!(strip(&lines, None), Some((4, 7)));
        assert_eq!(options(&lines, 0, 7), None);
    }

    #[test]
    fn reads_the_working_line_and_option_labels() {
        let text =
            format!("⏺ Reading files\n\n✻ Cogitating… (5s · esc to interrupt)\n\n{RULE_LINE}\n> \n{RULE_LINE}\n");
        let lines = screen(&text, 20);
        assert_eq!(activity(&lines).as_deref(), Some("Cogitating… (5s)"));
        for (line, shown) in [
            ("✻ Building… (esc to interrupt)", "Building…"),
            ("• Working (12s • esc to interrupt)", "Working (12s)"),
            ("✻ Thinking… (esc to interrupt · ctrl+t to show todos)", "Thinking… (ctrl+t to show todos)"),
        ] {
            assert_eq!(activity(&screen(&format!("{line}\n"), 4)).as_deref(), Some(shown));
        }
        let text = format!(
            "● Calling chrome 3 times…\n\n✶ Pondering… (12s · ↓ 300 tokens)\n{RULE_LINE}\n❯ \n{RULE_LINE}\n  ⏵⏵ auto mode on (shift+tab to cycle) · esc to interrupt\n"
        );
        let lines = screen(&text, 20);
        assert_eq!(activity(&lines).as_deref(), Some("Pondering… (12s · ↓ 300 tokens)"));
        let text = format!(
            "❯ slow two\n· Transfiguring…\n  ⎿  Tip: Send a message mid-task to steer Claude\n{RULE_LINE}\n❯ \n{RULE_LINE}\n  ⏸ manual mode on · esc to interrupt\n"
        );
        assert_eq!(activity(&screen(&text, 20)).as_deref(), Some("Transfiguring…"));
        let text = format!(
            "✻ Thinking… (esc to interrupt)\n* Connection refused (ECONNREFUSED) · retrying in 1s · attempt 4/10\n{RULE_LINE}\n❯ \n{RULE_LINE}\n"
        );
        assert_eq!(
            activity(&screen(&text, 20)).as_deref(),
            Some("Connection refused (ECONNREFUSED) · retrying in 1s · attempt 4/10")
        );
        assert_eq!(label(" ❯ ✔ Auto (match terminal)"), "✔ Auto (match terminal)");
        assert_eq!(label("   2. No"), "2. No");
    }

    #[test]
    fn leaves_notices_out_of_the_working_line() {
        let claude = |above: &str, footer: &str| {
            let text = format!("⏺ Done.\n\n{above}\n{RULE_LINE}\n❯ \n{RULE_LINE}\n{footer}\n");
            activity(&screen(&text, 20))
        };
        for notice in [
            "  You've used 50% of your weekly limit · resets Jan 1 at 9am (Etc/U… · ✔ Update installed · Restart to update",
            "  ✔ Update installed · Restart to apply…",
            "  1 MCP server failed · /mcp for info…",
            "  Context left until auto-compact: 8% · /compact to free spa…",
            "  Tip: press ctrl+g to edit the prompt in your editor…",
            "  Press esc again to interrupt…",
            "  Plugin demo is retrying in 5s",
            "  You've used 50% of your\n  weekly limit · resets Jan…",
        ] {
            assert_eq!(claude("", notice), None, "{notice}");
            assert_eq!(claude(notice, ""), None, "{notice}");
            assert_eq!(claude("✶ Pondering… (3s)", notice).as_deref(), Some("Pondering… (3s)"), "{notice}");
        }
        assert_eq!(claude("✻ Cooked for 2m 3s\n  · a list item and so on…", ""), None);
        assert_eq!(claude("• Ran cargo build in the demo app…", ""), None);
        assert_eq!(claude("✽ Reticulating spli…", "").as_deref(), Some("Reticulating spli…"));
        assert_eq!(
            claude("  ⎿  API Error (529) · Retrying in 5 seconds… (attempt 1/10)", "").as_deref(),
            Some("API Error (529) · Retrying in 5 seconds… (attempt 1/10)")
        );
        let codex = "• Explored the demo app…\n\n◦ Reading files (1m 02s • esc to…\n\n› Ask Codex to do anything\n\n  ⚠ weekly limit: 9% left · /sta…\n";
        assert_eq!(activity(&screen(codex, 20)).as_deref(), Some("Reading files (1m 02s • esc to…"));
        let antigravity = format!(
            "⣾  Generating...\n└ Tip: Use /diff.\n{RULE_LINE}\n> \n{RULE_LINE}\n  Update available, restart to apply…\n"
        );
        assert_eq!(activity(&screen(&antigravity, 20)).as_deref(), Some("Generating..."));
        let pi =
            format!("Update available. Run pi update…\n ⠙ Reading the demo\n{RULE_LINE}\n\n{RULE_LINE}\n/work/app");
        assert_eq!(activity(&screen(&pi, 10)).as_deref(), Some("Reading the demo"));
    }

    #[test]
    fn reads_box_borders_as_rules() {
        assert!(is_rule("╭──────────────────────────────╮"));
        assert!(is_rule("  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌"));
        assert!(!is_rule("--- a/file.rs"));
        assert!(!is_rule("│ > hello │"));
        assert!(is_rule("────────────────────── Auto-pick canned responses ─"));
    }

    #[test]
    fn keeps_an_input_box_titled_with_the_session_name() {
        let text = "⏺ Done.\n\n❯ /rename Auto-pick canned responses\n  ⎿  Session renamed to: Auto-pick canned responses\n\n──────────────────────── Auto-pick canned responses ─\n❯ \n────────────────────────────────────────────────────\n  ⏵⏵ auto mode on (shift+tab to cycle) · ← 2 agents\n";
        let lines = screen(text, 30);
        assert_eq!(input_rows(&lines), Some((5, 7)));
        let (top, last) = strip(&lines, Some(6)).unwrap();
        assert!(!dialog(&lines, top, last));
    }

    #[test]
    fn reads_the_pi_frame() {
        let footer = "/work/app\n0.0%/1.0M (auto)            qwen • medium";
        let editor = screen(
            &format!(
                "  Ponytail loaded: full\n\n{RULE_LINE}\n/co\n{RULE_LINE}\n→ copy     Copy last agent message\n  compact  Manually compact the session context\n{footer}"
            ),
            20,
        );
        let (top, bottom) = frame(&editor).unwrap();
        assert_eq!((top, bottom), (2, 4));
        assert!(!dialog(&editor, top, bottom));
        let select = screen(
            &format!(
                "  Ponytail loaded: full\n\n{RULE_LINE}\n\n Which database should we use?\n\n → Postgres\n   SQLite\n   MySQL\n\n ↑↓ navigate  enter select  escape/ctrl+c cancel\n\n{RULE_LINE}\n{footer}"
            ),
            20,
        );
        let (top, bottom) = frame(&select).unwrap();
        assert!(dialog(&select, top, bottom));
        assert_eq!(options(&select, top, bottom), Some((6, vec![6, 7, 8])));
        assert_eq!(choose(&select, top, bottom, 7, false), Some(b"\x1b[B\r".to_vec()));
        let thinking = screen(
            &format!(
                "{RULE_LINE}\nThinking Level\n\n>\n\n    off       No reasoning\n→ ✓ medium    Moderate reasoning · default\n    high      Deep reasoning\n\n  Enter to select · Ctrl+S to set as default · Escape/Ctrl+C to cancel\n{RULE_LINE}\n{footer}"
            ),
            20,
        );
        let (top, bottom) = frame(&thinking).unwrap();
        assert_eq!(options(&thinking, top, bottom), Some((6, vec![5, 6, 7])));
        let input = screen(
            &format!(
                "{RULE_LINE}\n Branch name\n\n feature\n\n enter submit  escape/ctrl+c cancel\n{RULE_LINE}\n{footer}"
            ),
            20,
        );
        assert!(dialog(&input, 0, 6));
        assert_eq!(frame(&screen("one rule\n─────────────────────", 5)), None);
        let working = screen(&format!("read README.md\n── ⠧ Working ───────\n/co\n{RULE_LINE}\n{footer}"), 10);
        assert_eq!(frame(&working), Some((1, 3)));
    }

    #[test]
    fn reads_the_pi_session_pickers() {
        let text = format!(
            "answer\n{RULE_LINE}\n   Session Tree\n  ↑/↓ move · ←/→ page\n  Type to search:\n{RULE_LINE}\n\n  • user: hi\n› • assistant: yo\n  (2/2)\n\n{RULE_LINE}\n/work\n0.0%/1.0M (auto)   qwen"
        );
        let lines = screen(&text, 20);
        let (top, bottom) = frame(&lines).unwrap();
        assert_eq!((top, bottom), (2, 11));
        assert!(dialog(&lines, top, bottom));
        let editor = screen(
            &format!(
                "answer\n{RULE_LINE}\n Edit the message\n{RULE_LINE}\nfirst\n{RULE_LINE}\n enter submit  shift+enter/ctrl+j newline\n{RULE_LINE}\n/work"
            ),
            20,
        );
        let (top, bottom) = frame(&editor).unwrap();
        assert_eq!((top, bottom), (1, 7));
        assert!(dialog(&editor, top, bottom));
    }

    #[test]
    fn reads_pi_activity() {
        let lines = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(activity(&lines("⠋ Working... (escape to interrupt)")).as_deref(), Some("Working..."));
        let framed = format!("read README.md\n── ⠧ Working ───────\n\n{RULE_LINE}\n/work/app");
        assert_eq!(activity(&lines(&framed)).as_deref(), Some("Working"));
        assert_eq!(activity(&lines(&format!("{RULE_LINE}\n\n{RULE_LINE}"))), None);
        assert!(retrying("Retrying (1/3) in 5s... (escape to cancel)"));
    }

    #[test]
    fn reads_background_tasks_under_the_input_box() {
        let text = format!(
            "⏺ 2 shells started\n{RULE_LINE}\n❯ \n{RULE_LINE}\n  ⏵⏵ auto mode on · 1 shell · ← 1 agent · ↓ to manage\n"
        );
        assert_eq!(tasks(&screen(&text, 20)), Some(vec![('↓', "1 shell".to_string()), ('←', "1 agent".to_string())]));
        let mixed = format!("{RULE_LINE}\n❯ \n{RULE_LINE}\n  ⏵⏵ auto mode on · 2 shells, 1 monitor · ↓ to manage\n");
        assert_eq!(
            tasks(&screen(&mixed, 20)),
            Some(vec![('↓', "2 shells".to_string()), ('↓', "1 monitor".to_string())])
        );
        let idle = format!("{RULE_LINE}\n❯ \n{RULE_LINE}\n  ? for shortcuts\n");
        assert_eq!(tasks(&screen(&idle, 20)), Some(Vec::new()));
        assert_eq!(tasks(&screen("Do you want to proceed?\n❯ 1. Yes\n  2. No\n", 20)), None);
        assert_eq!(arrow('←', false), b"\x1b[D".to_vec());
        let list = format!(
            "⏺ done\n{RULE_LINE}\n  Background\n  3 background tasks\n\n    Shells\n  ❯ ⏺ for i in $(seq 1 600); do echo tick $i; sleep 1; …   running\n    ⏺ npm run dev   running\n\n    Background agents\n    ⏺ Tick loop agent      running · Opus 5.5\n\n      Earlier in this session (1)\n\n  ↑/↓ to navigate · x to stop · Enter to view · Esc to close\n"
        );
        assert_eq!(
            task_dialog(&screen(&list, 20)),
            Some(TaskDialog::List {
                current: Some(6),
                rows: vec![
                    (6, "for i in $(seq 1 600); do echo tick $i; sleep 1; …".into()),
                    (7, "npm run dev".into()),
                    (10, "Tick loop agent".into())
                ],
                stops: true
            })
        );
        let detail = format!(
            "{RULE_LINE}\n  npm run dev\n  shell\n\n  Status:   running\n  Output\n  ╭{RULE_LINE}╮\n  │ ready │\n  ╰{RULE_LINE}╯\n\n  ← to go back · x to stop · Enter/Space to close · Esc to close\n"
        );
        assert_eq!(task_dialog(&screen(&detail, 20)), Some(TaskDialog::Detail { title: "npm run dev".into() }));
        assert_eq!(task_dialog(&screen(&text, 20)), None);
        let empty = format!(
            "{RULE_LINE}\n  Background\n\n  No tasks currently running\n\n  ❯ Earlier in this session (7)\n\n  Enter to show · Esc to close\n"
        );
        assert_eq!(
            task_dialog(&screen(&empty, 20)),
            Some(TaskDialog::List { current: Some(5), rows: vec![], stops: false })
        );
        assert_eq!(arrow('↓', true), b"\x1bOB".to_vec());
        let agents = format!(
            "{RULE_LINE}\n❯ \n{RULE_LINE}\n  enter to view · x to stop\n\n  ⏺ main\n❯ ◯ general-purpose  waiting on 1 shell · Tick loop agent · since 1:19 AM\n"
        );
        assert_eq!(
            agent_list(&screen(&agents, 20)),
            Some((
                Some(1),
                vec![
                    "⏺ main".to_string(),
                    "◯ general-purpose  waiting on 1 shell · Tick loop agent · since 1:19 AM".to_string()
                ]
            ))
        );
        assert_eq!(agent_list(&screen(&text, 20)), None);
    }
}
