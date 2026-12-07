use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use crate::chat_text::Block;
use crate::persist::Note;
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, nucleus_view, ui};

pub const DONE: &str = "Done";
const GROUPS: [&str; 3] = ["Working", "Has Blockers", "To Do"];

#[derive(Debug, PartialEq)]
pub enum Edit {
    Done(String),
    Add(String, Option<String>),
    Move(String, String),
    Remove(String),
}

pub fn edit(text: &str, edit: &Edit) -> Result<String, String> {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    match edit {
        Edit::Done(query) => {
            let at = find(&lines, query)?;
            lines[at] = check(&lines[at], true)?;
        }
        Edit::Remove(query) => {
            let at = find(&lines, query)?;
            lines.drain(at..at + span(&lines, at));
        }
        Edit::Add(item, group) => {
            if item.trim().is_empty() {
                return Err("Name the item to add.".into());
            }
            let done = group.as_deref().is_some_and(|group| group.eq_ignore_ascii_case(DONE));
            let line = format!("- [{}] {}", if done { 'x' } else { ' ' }, item.trim());
            place(&mut lines, vec![line], group.as_deref().filter(|_| !done));
        }
        Edit::Move(_, group) if group.trim().is_empty() => return Err("--move needs --group <group>.".into()),
        Edit::Move(query, group) if group.eq_ignore_ascii_case(DONE) => {
            let at = find(&lines, query)?;
            lines[at] = check(&lines[at], true)?;
        }
        Edit::Move(query, group) => {
            let at = find(&lines, query)?;
            let moved: Vec<String> = lines.drain(at..at + span(&lines, at)).collect();
            let depth = indent(&moved[0]);
            let mut moved: Vec<String> =
                moved.iter().map(|line| crate::chat_text::dedent(line, depth).to_string()).collect();
            moved[0] = check(&moved[0], false)?;
            place(&mut lines, moved, Some(group));
        }
    }
    Ok(lines.join("\n"))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn blocks(lines: &[String]) -> impl Iterator<Item = (usize, Block<'_>)> {
    let mut code = false;
    lines.iter().enumerate().filter_map(move |(index, line)| {
        let fence = line.trim_start().starts_with("```");
        code ^= fence;
        (!fence && !code).then(|| (index, crate::chat_text::block(line)))
    })
}

fn find(lines: &[String], query: &str) -> Result<usize, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Name the item: its text or a unique prefix of it.".into());
    }
    let items: Vec<(usize, &str)> = blocks(lines)
        .filter_map(|(index, block)| match block {
            Block::Item(_, _, item) => Some((index, item.trim_end())),
            _ => None,
        })
        .collect();
    let exact: Vec<&(usize, &str)> =
        items.iter().filter(|(_, item)| *item == query || linked(item).0 == query).collect();
    let hits = match exact.is_empty() {
        true => items.iter().filter(|(_, item)| item.starts_with(query)).collect(),
        false => exact,
    };
    let list = |hits: Vec<&(usize, &str)>| hits.iter().map(|(_, item)| format!("\n  {item}")).collect::<String>();
    match hits.as_slice() {
        [(index, _)] => Ok(*index),
        [] if items.is_empty() => Err(format!("No item \"{query}\": the note has no items.")),
        [] => Err(format!("No item \"{query}\" in the note. Its items:{}", list(items.iter().collect()))),
        _ => Err(format!("\"{query}\" matches several items; give more of the text:{}", list(hits))),
    }
}

fn span(lines: &[String], at: usize) -> usize {
    let depth = indent(&lines[at]);
    1 + lines[at + 1..].iter().take_while(|line| !line.trim().is_empty() && indent(line) > depth).count()
}

fn check(line: &str, done: bool) -> Result<String, String> {
    let Block::Item(_, marker, item) = crate::chat_text::block(line) else { return Ok(line.to_string()) };
    let head = &line[..line.len() - item.len()];
    let mark = if done { "[x] " } else { "[ ] " };
    match marker {
        "○" | "✓" => Ok(format!("{}{mark}{item}", &head[..head.len() - 4])),
        "•" => Ok(format!("{head}{mark}{item}")),
        _ => Err(format!("\"{}\" is a numbered item, not a checklist item.", item.trim_end())),
    }
}

fn place(lines: &mut Vec<String>, block: Vec<String>, group: Option<&str>) {
    let Some(group) = group.map(str::trim) else {
        let end = lines.iter().rposition(|line| !line.trim().is_empty()).map_or(0, |last| last + 1);
        lines.splice(end..end, block);
        return;
    };
    let headings: Vec<(usize, &str)> = blocks(lines)
        .filter_map(|(index, block)| match block {
            Block::Heading(title) => Some((index, title.trim())),
            _ => None,
        })
        .collect();
    let Some(position) = headings.iter().position(|(_, title)| title.eq_ignore_ascii_case(group)) else {
        if lines.last().is_some_and(|line| !line.trim().is_empty()) {
            lines.push(String::new());
        }
        let title = GROUPS.into_iter().find(|known| known.eq_ignore_ascii_case(group)).unwrap_or(group);
        lines.push(format!("## {title}"));
        lines.extend(block);
        return;
    };
    let start = headings[position].0;
    let end = headings.get(position + 1).map_or(lines.len(), |(index, _)| *index);
    let at = (start..end).rev().find(|index| !lines[*index].trim().is_empty()).unwrap_or(start) + 1;
    lines.splice(at..at, block);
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
            match crate::chat_text::block(line) {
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

pub fn target<'a>(notes: &'a [Note], name: &str) -> Option<&'a Note> {
    notes.iter().find(|note| note.name == name).or_else(|| {
        notes.iter().find(|note| note.tab.as_ref().is_some_and(|tab| !name.is_empty() && tab.starts_with(name)))
    })
}

pub fn color(notes: &[Note], note: &Note) -> Option<crate::theme::ItemColor> {
    let links = |other: &Note| {
        other.text.lines().any(|line| match crate::chat_text::block(line) {
            Block::Item(_, _, item) => {
                linked(item).1.and_then(|name| target(notes, name)).is_some_and(|found| found.name == note.name)
            }
            _ => false,
        })
    };
    note.color
        .or_else(|| notes.iter().filter(|other| other.name != note.name && links(other)).find_map(|other| other.color))
}

pub fn folded(note: &Note, title: &str) -> bool {
    note.groups.get(title).copied().unwrap_or(title == DONE)
}

pub fn status(title: &str, theme: &crate::theme::Theme) -> Option<Hsla> {
    match title.to_lowercase().as_str() {
        "working" => Some(theme.blue),
        "has blockers" => Some(theme.orange),
        "to do" => Some(theme.muted),
        "done" => Some(theme.green.opacity(0.7)),
        _ => None,
    }
}

fn count(lines: &[&str]) -> usize {
    let depths: Vec<usize> = lines
        .iter()
        .filter_map(|line| match crate::chat_text::block(line) {
            Block::Item(depth, ..) => Some(depth),
            _ => None,
        })
        .collect();
    let top = depths.iter().min().copied().unwrap_or(0);
    depths.into_iter().filter(|depth| *depth == top).count()
}

pub fn rows(view: &WorkspaceView, state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut rows = Vec::new();
    let mut index = 0;
    for group in outline(&note.text) {
        let folded = group.title.is_some_and(|title| folded(note, title));
        let color = group.title.and_then(|title| status(title, &theme));
        if let Some(title) = group.title {
            rows.push(heading(note, title, count(&group.lines), folded, color, cx));
        }
        if folded {
            index += group.lines.len();
        } else {
            rows.extend(lines(view, state, note, &group.lines, color, &mut index, cx));
        }
    }
    rows
}

fn heading(
    note: &Note,
    title: &str,
    count: usize,
    folded: bool,
    color: Option<Hsla>,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let theme = ui::theme(cx);
    let (name, key) = (note.name.clone(), title.to_string());
    let chevron = if folded { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    div()
        .id(SharedString::from(format!("note-group-{}-{title}", note.name)))
        .flex()
        .items_center()
        .gap(px(6.0))
        .mt(px(2.0))
        .text_color(color.unwrap_or(theme.muted))
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().min_w(px(10.0)).text_color(theme.faint).child(chevron))
        .child(
            div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(crate::chat::inline(title, &theme)),
        )
        .when(count > 0, |this| this.child(div().flex_none().text_color(theme.faint).child(count.to_string())))
        .on_click(cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            nucleus_view::change_note(view, &name, cx, |note| {
                note.groups.insert(key.clone(), !folded);
            });
        }))
        .into_any_element()
}

fn badge(view: &WorkspaceView, state: &Workspace, target: &Note, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let tint = color(&state.nucleus.notes, target).map_or(theme.faint, |color| color.color(theme.dark));
    let session = target.tab.as_ref().and_then(|tab| view.store(cx).session(tab)).map(|session| session.read(cx));
    let (glyph, color): (SharedString, _) = match session {
        Some(session) => crate::sidebar::status_glyph(session, &theme, view.store(cx).tick_fast)
            .unwrap_or_else(|| (icons::LINK.into(), theme.faint)),
        None => match nucleus_view::progress(&target.text) {
            (_, 0) => (icons::LINK.into(), tint),
            (done, total) => (format!("{done}/{total}").into(), if done == total { theme.green } else { tint }),
        },
    };
    div().flex_none().text_color(color).child(glyph).into_any_element()
}

fn lines(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    lines: &[&str],
    color: Option<Hsla>,
    index: &mut usize,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut code = false;
    let mut rows = Vec::new();
    for line in lines {
        *index += 1;
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            rows.push(div().text_color(theme.muted).child(line.to_string()).into_any_element());
            continue;
        }
        if line.trim().is_empty() {
            rows.push(div().h(px(6.0)).into_any_element());
            continue;
        }
        let row = match crate::chat_text::block(line) {
            Block::Heading(heading) => div().font_weight(FontWeight::BOLD).child(crate::chat::inline(heading, &theme)),
            Block::Item(depth, marker, item) => {
                let (text, link) = linked(item);
                let target = link.and_then(|link| target(&state.nucleus.notes, link));
                let item = if target.is_some() { text } else { item };
                let row = div()
                    .flex()
                    .gap(px(6.0))
                    .pl(px(depth as f32 * 8.0))
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(10.0))
                            .text_color(match marker {
                                "✓" => theme.green,
                                "○" => color.unwrap_or(theme.muted),
                                _ => theme.faint,
                            })
                            .child(marker.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(marker == "✓", |this| this.text_color(theme.faint))
                            .child(crate::chat::inline(item, &theme)),
                    )
                    .children(target.map(|target| badge(view, state, target, cx)));
                if let Some(target) = target {
                    let name = target.name.clone();
                    rows.push(
                        row.id(SharedString::from(format!("note-line-{}-{index}", note.name)))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.hover))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.stop_propagation();
                                nucleus_view::flash(view, name.clone(), cx);
                            }))
                            .into_any_element(),
                    );
                    continue;
                }
                row
            }
            Block::Quote(quote) => div()
                .pl(px(8.0))
                .border_l_2()
                .border_color(theme.accent.opacity(0.5))
                .text_color(theme.muted)
                .child(crate::chat::inline(quote, &theme)),
            Block::Rule => div().py(px(4.0)).child(div().h(px(1.0)).bg(theme.border)),
            Block::Text(text) => div().child(crate::chat::inline(text, &theme)),
        };
        rows.push(row.into_any_element());
    }
    rows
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

    const PLAN: &str = "## Working\n- [ ] Fees · app @fees\n  - tests pass\n- [ ] Search · web @3f2a9c1d\n\n## To Do\n- [ ] Docs\n```\n- [ ] Fake in code\n```\n\n## Notes\nprose";

    fn edited(text: &str, change: Edit) -> String {
        edit(text, &change).unwrap()
    }

    #[test]
    fn checks_an_item_by_its_text_or_a_unique_prefix() {
        let done = edited(PLAN, Edit::Done("Fees".into()));
        assert!(done.contains("- [x] Fees · app @fees\n  - tests pass\n- [ ] Search"));
        assert_eq!(outline(&done)[3], group(Some(DONE), &["- [x] Fees · app @fees", "  - tests pass"]));
        assert_eq!(edited(PLAN, Edit::Done("Fees · app".into())), done);
        assert_eq!(edited(PLAN, Edit::Done("Fees · app @fees".into())), done);
        assert_eq!(edited(&done, Edit::Done("Fees".into())), done);
        assert!(edited("- plain", Edit::Done("plain".into())) == "- [x] plain");
        assert!(edit(PLAN, &Edit::Done("Fake".into())).unwrap_err().contains("No item \"Fake\""));
        assert!(edit(PLAN, &Edit::Done("".into())).is_err());
        assert!(edit("prose", &Edit::Done("x".into())).unwrap_err().contains("no items"));
        assert!(edit("1. first", &Edit::Done("first".into())).unwrap_err().contains("numbered"));
    }

    #[test]
    fn refuses_a_prefix_that_matches_several_items() {
        let text = "- [ ] Fix search\n- [ ] Fix fees";
        let error = edit(text, &Edit::Done("Fix".into())).unwrap_err();
        assert!(error.contains("several") && error.contains("Fix search") && error.contains("Fix fees"));
        let exact = format!("{text}\n- [ ] Fix");
        assert_eq!(edited(&exact, Edit::Done("Fix".into())), "- [ ] Fix search\n- [ ] Fix fees\n- [x] Fix");
    }

    #[test]
    fn adds_an_item_to_a_group() {
        let added = edited(PLAN, Edit::Add("Review".into(), Some("working".into())));
        assert!(added.starts_with(
            "## Working\n- [ ] Fees · app @fees\n  - tests pass\n- [ ] Search · web @3f2a9c1d\n- [ ] Review\n\n## To Do"
        ));
        let blocked = edited(PLAN, Edit::Add("Keys".into(), Some("has blockers".into())));
        assert!(blocked.ends_with("prose\n\n## Has Blockers\n- [ ] Keys"));
        assert_eq!(edited("- [ ] a", Edit::Add("b".into(), None)), "- [ ] a\n- [ ] b");
        assert_eq!(edited("", Edit::Add("b".into(), Some("To Do".into()))), "## To Do\n- [ ] b");
        assert_eq!(edited("- [ ] a\n", Edit::Add("b".into(), Some(DONE.into()))), "- [ ] a\n- [x] b");
        assert!(edit(PLAN, &Edit::Add(" ".into(), None)).is_err());
    }

    #[test]
    fn moves_an_item_with_its_lines() {
        let moved = edited(PLAN, Edit::Move("Fees".into(), "To Do".into()));
        assert!(moved.starts_with("## Working\n- [ ] Search · web @3f2a9c1d\n\n## To Do\n- [ ] Docs\n```\n- [ ] Fake in code\n```\n- [ ] Fees · app @fees\n  - tests pass\n\n## Notes"));
        let done = edited(PLAN, Edit::Done("Search".into()));
        let back = edited(&done, Edit::Move("Search".into(), "Has Blockers".into()));
        assert!(back.ends_with("## Has Blockers\n- [ ] Search · web @3f2a9c1d"));
        assert_eq!(edited(PLAN, Edit::Move("Docs".into(), "done".into())), PLAN.replace("[ ] Docs", "[x] Docs"));
        let nested = edited(PLAN, Edit::Move("tests pass".into(), "To Do".into()));
        assert!(nested.contains("- [ ] Fees · app @fees\n- [ ] Search") && nested.contains("```\n- [ ] tests pass\n"));
        assert!(edit(PLAN, &Edit::Move("Fees".into(), "".into())).unwrap_err().contains("--group"));
    }

    #[test]
    fn removes_an_item_with_its_lines() {
        let removed = edited(PLAN, Edit::Remove("Fees".into()));
        assert!(removed.starts_with("## Working\n- [ ] Search"));
        assert!(!removed.contains("tests pass"));
        assert_eq!(edited("- [ ] a\n- [ ] b", Edit::Remove("b".into())), "- [ ] a");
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
    fn finds_the_linked_note() {
        let notes = vec![
            Note { name: "feature-a".into(), ..Default::default() },
            Note { name: "tests".into(), tab: Some("3f2a9c1d-77".into()), ..Default::default() },
        ];
        assert_eq!(target(&notes, "feature-a").map(|note| note.name.as_str()), Some("feature-a"));
        assert_eq!(target(&notes, "3f2a9c1d").map(|note| note.name.as_str()), Some("tests"));
        assert!(target(&notes, "missing").is_none());
    }

    #[test]
    fn takes_the_color_of_the_note_that_links_it() {
        use crate::theme::ItemColor;
        let notes = vec![
            Note { name: "plan".into(), text: "- [ ] Fees @fees".into(), ..Default::default() },
            Note {
                name: "fees".into(),
                text: "- [ ] Tests @3f2a9c1d".into(),
                color: Some(ItemColor::Teal),
                ..Default::default()
            },
            Note { name: "3f2a9c1d".into(), tab: Some("3f2a9c1d-77".into()), ..Default::default() },
            Note { name: "own".into(), color: Some(ItemColor::Pink), ..Default::default() },
        ];
        assert_eq!(color(&notes, &notes[2]), Some(ItemColor::Teal));
        assert_eq!(color(&notes, &notes[1]), Some(ItemColor::Teal));
        assert_eq!(color(&notes, &notes[3]), Some(ItemColor::Pink));
        assert_eq!(color(&notes, &notes[0]), None);
    }

    #[test]
    fn colors_the_status_groups() {
        let theme = crate::theme::resolve("nucli", true, &[]);
        assert_eq!(status("Working", &theme), Some(theme.blue));
        assert_eq!(status("has blockers", &theme), Some(theme.orange));
        assert_eq!(status("To Do", &theme), Some(theme.muted));
        assert!(status(DONE, &theme).is_some() && status("Notes", &theme).is_none());
    }

    #[test]
    fn starts_with_done_folded() {
        let mut note = Note::default();
        assert!(folded(&note, DONE) && !folded(&note, "Working"));
        note.groups.insert(DONE.into(), false);
        note.groups.insert("Working".into(), true);
        assert!(!folded(&note, DONE) && folded(&note, "Working"));
    }
}
