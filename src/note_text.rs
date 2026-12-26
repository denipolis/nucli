use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::chat_text::Block;
use crate::motion;
use crate::persist::Note;
use crate::store::Workspace;
use crate::uplink::protocol::{NotePick, NucleusAction};
use crate::window::WorkspaceView;
use crate::{icons, note_ui, nucleus_view, ui};
use nucli_core::notes::count;
pub use nucli_core::notes::{DONE, closed, linked, outline, plain, status};

const GROUPS: [&str; 3] = ["Working", "Has Blockers", "To Do"];

#[derive(Debug, PartialEq)]
pub enum Edit {
    Done(String),
    Add(String, Option<String>),
    Move(String, String),
    Remove(String),
    Reopen(String),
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
            move_to(&mut lines, at, group)?;
        }
        Edit::Reopen(query) => {
            let at = find(&lines, query)?;
            lines[at] = strike(&lines[at], false);
            let grouped = blocks(&lines).any(|(_, block)| matches!(block, Block::Heading(_)));
            match grouped && indent(&lines[at]) == 0 {
                true => move_to(&mut lines, at, "To Do")?,
                false => lines[at] = check(&lines[at], false)?,
            }
        }
    }
    Ok(lines.join("\n"))
}

fn move_to(lines: &mut Vec<String>, at: usize, group: &str) -> Result<(), String> {
    let moved: Vec<String> = lines.drain(at..at + span(lines, at)).collect();
    let depth = indent(&moved[0]);
    let mut moved: Vec<String> = moved.iter().map(|line| crate::chat_text::dedent(line, depth).to_string()).collect();
    moved[0] = check(&strike(&moved[0], false), false)?;
    place(lines, moved, Some(group));
    Ok(())
}

fn strike(line: &str, on: bool) -> String {
    let Block::Item(_, _, item) = crate::chat_text::block(line) else { return line.to_string() };
    let head = &line[..line.len() - item.len()];
    let (text, link) = linked(item);
    let text = if on { format!("~~{}~~", plain(text)) } else { plain(text).to_string() };
    format!("{head}{text}{}", link.map(|link| format!(" @{link}")).unwrap_or_default())
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn blocks(lines: &[String]) -> impl Iterator<Item = (usize, Block<'_>)> {
    parsed_lines(lines.iter().map(String::as_str))
}

fn parsed_lines<'a>(lines: impl Iterator<Item = &'a str>) -> impl Iterator<Item = (usize, Block<'a>)> {
    let mut code = false;
    lines.enumerate().filter_map(move |(index, line)| {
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
        items.iter().filter(|(_, item)| *item == query || plain(linked(item).0) == query).collect();
    let prefix =
        |item: &str| item.starts_with(query) || item.strip_prefix("~~").is_some_and(|rest| rest.starts_with(query));
    let hits = match exact.is_empty() {
        true => items.iter().filter(|(_, item)| prefix(item)).collect(),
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

pub fn target<'a>(notes: &'a [Note], name: &str) -> Option<&'a Note> {
    notes.iter().find(|note| note.name == name).or_else(|| {
        notes.iter().find(|note| {
            note.tab.as_ref().is_some_and(|tab| !name.is_empty() && crate::uplink::plain_id(tab).starts_with(name))
        })
    })
}

pub fn folded(note: &Note, title: &str) -> bool {
    note.groups.get(title).copied().unwrap_or(title == DONE)
}

pub fn rows(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut rows = Vec::new();
    let mut index = 0;
    let mut marks = Vec::new();
    for group in outline(&note.text) {
        let folded = group.title.is_some_and(|title| folded(note, title));
        let color = group.title.and_then(|title| status(title, &theme));
        if let Some(title) = group.title {
            marks.push((rows.len(), format!("## {title}")));
            rows.push(heading(note, title, count(&group.lines), None, folded, color, cx).into_any_element());
        }
        if folded {
            index += group.lines.len();
        } else {
            let from = rows.len();
            let mut own = Vec::new();
            rows.extend(lines(view, state, note, &group.lines, color, &mut index, &mut own, cx));
            marks.extend(own.into_iter().map(|(at, key)| (from + at, key)));
        }
    }
    let scope = SharedString::from(format!("note-lines-{}", note.name));
    motion::blocks(scope, &mut rows, marks, px(note_ui::ROW_GAP), window, cx);
    rows
}

pub(crate) fn heading(
    note: &Note,
    title: &str,
    count: usize,
    add: Option<AnyElement>,
    folded: bool,
    color: Option<Hsla>,
    cx: &mut Context<WorkspaceView>,
) -> Stateful<Div> {
    let theme = ui::theme(cx);
    let (name, key) = (note.name.clone(), title.to_string());
    let id = SharedString::from(format!("note-group-{}-{title}", note.name));
    let done = (title == DONE).then(|| format!("{count} done"));
    let count = (count > 0 && done.is_none()).then(|| count.to_string());
    let label = done.as_deref().unwrap_or(title);
    note_ui::section(id, label, count, add.into_iter().collect(), folded, color, &theme).mt(px(6.0)).on_click(
        cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            nucleus_view::change_note(view, &name, cx, |note| {
                note.groups.insert(key.clone(), !folded);
            });
        }),
    )
}

fn mention(note: &Note, key: String, text: &str, cx: &Context<WorkspaceView>) -> Stateful<Div> {
    let theme = ui::theme(cx);
    let quote = crate::nucleus::quoted(&note.name, &note.title, plain(linked(text).0));
    nucleus_view::hover_action(format!("mention-{key}"), key, icons::REPLY, "Mention in the chat", &theme)
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, window, cx| {
            cx.stop_propagation();
            crate::nucleus::attach(view, quote.clone(), window, cx);
        }))
}

#[allow(clippy::too_many_arguments)]
fn lines(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    lines: &[&str],
    color: Option<Hsla>,
    index: &mut usize,
    marks: &mut Vec<(usize, String)>,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut code = false;
    let mut rows = Vec::new();
    let mut open = Vec::new();
    for line in lines {
        *index += 1;
        marks.push((rows.len(), line.to_string()));
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            rows.push(div().pr(px(note_ui::END)).text_color(theme.muted).child(line.to_string()).into_any_element());
            continue;
        }
        if line.trim().is_empty() {
            rows.push(div().h(px(6.0)).into_any_element());
            continue;
        }
        let key = format!("note-text-{}-{index}", note.name);
        let inline = |text: &str| crate::idea_view::content::inline(view, note.tab.as_deref(), key.clone(), text, cx);
        let row = match crate::chat_text::block(line) {
            Block::Heading(heading) => div().font_weight(FontWeight::BOLD).child(inline(heading)),
            Block::Item(depth, marker, item) => {
                let level = note_ui::level(&mut open, depth);
                rows.extend(item_rows(view, state, note, (level, marker, item), color, *index, cx));
                continue;
            }
            Block::Quote(quote) => div()
                .pl(px(note_ui::QUOTE))
                .border_l_2()
                .border_color(theme.accent.opacity(0.5))
                .text_color(theme.muted)
                .child(inline(quote)),
            Block::Rule => div().py(px(4.0)).child(div().h(px(1.0)).bg(theme.border)),
            Block::Text(text) => div().child(inline(text)),
        };
        rows.push(row.pr(px(note_ui::END)).into_any_element());
    }
    rows
}

pub(crate) fn item_mark(
    view: &WorkspaceView,
    note: &Note,
    key: &str,
    marker: &str,
    color: Option<Hsla>,
    id: SharedString,
    cx: &Context<WorkspaceView>,
) -> Stateful<Div> {
    let theme = ui::theme(cx);
    let (glyph, tint) = match marker {
        "✓" => (marker, theme.green),
        "○" => (marker, color.unwrap_or(theme.muted)),
        _ => (marker, theme.faint),
    };
    let done = marker == "○";
    let (name, key) = (note.name.clone(), key.to_owned());
    note_ui::mark(glyph.to_string(), tint).id(id).when(
        matches!(marker, "○" | "✓") && !crate::nucleus::watch_only(view, cx),
        |this| {
            this.cursor_pointer()
                .hover(|style| style.text_color(theme.accent))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    toggle(view, &name, &key, done, cx);
                }))
        },
    )
}

fn item_rows(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    (depth, marker, item): (usize, &str, &str),
    color: Option<Hsla>,
    index: usize,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let key = item.trim_end().to_string();
    let id = SharedString::from(format!("note-line-{}-{index}", note.name));
    let mark = item_mark(view, note, &key, marker, color, format!("note-mark-{}-{index}", note.name).into(), cx);
    let board = state.nucleus.tabs.active() == &crate::nucleus_tabs::Tab::Board;
    let mut actions = Vec::new();
    if !board && matches!(marker, "○" | "✓") {
        actions.push(mention(note, id.to_string(), item, cx).into_any_element());
    }
    let row = note_ui::row(id.clone(), &theme)
        .pl(note_ui::indent(depth))
        .child(mark)
        .child(div().flex_1().min_w_0().text_color(if marker == "✓" { theme.faint } else { theme.text }).child(
            crate::idea_view::content::inline(
                view,
                note.tab.as_deref(),
                format!("note-text-{}-{index}", note.name),
                item,
                cx,
            ),
        ))
        .child(note_ui::trail_with(id.clone(), None, actions));
    vec![row.into_any_element()]
}

pub fn toggle(view: &mut WorkspaceView, name: &str, item: &str, done: bool, cx: &mut Context<WorkspaceView>) {
    if view.state(cx).is_some_and(|state| state.host.is_some()) {
        let pick = if done { NotePick::Check } else { NotePick::Reopen };
        let action = NucleusAction::Pick { note: name.to_string(), item: item.to_string(), pick };
        crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
        return;
    }
    toggle_item(&view.workspace, name, item, done, cx);
}

pub fn toggle_item(workspace: &str, name: &str, item: &str, done: bool, cx: &mut App) {
    let change = if done { Edit::Done(item.to_string()) } else { Edit::Reopen(item.to_string()) };
    nucleus_view::edit_note(workspace, name, cx, |note| {
        if let Ok(text) = edit(&note.text, &change) {
            note.text = text;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nucli_core::notes::Group;

    fn group<'a>(title: Option<&'a str>, lines: &[&'a str]) -> Group<'a> {
        Group { title, lines: lines.to_vec() }
    }

    const PLAN: &str = "## Working\n- [ ] Theme · app @theme\n  - tests pass\n- [ ] Search · web @3f2a9c1d\n\n## To Do\n- [ ] Docs\n```\n- [ ] Fake in code\n```\n\n## Notes\nprose";

    fn edited(text: &str, change: Edit) -> String {
        edit(text, &change).unwrap()
    }

    #[test]
    fn checks_an_item_by_its_text_or_a_unique_prefix() {
        let done = edited(PLAN, Edit::Done("Theme".into()));
        assert!(done.contains("- [x] Theme · app @theme\n  - tests pass\n- [ ] Search"));
        assert_eq!(outline(&done)[3], group(Some(DONE), &["- [x] Theme · app @theme", "  - tests pass"]));
        assert_eq!(edited(PLAN, Edit::Done("Theme · app".into())), done);
        assert_eq!(edited(PLAN, Edit::Done("Theme · app @theme".into())), done);
        assert_eq!(edited(&done, Edit::Done("Theme".into())), done);
        assert!(edited("- plain", Edit::Done("plain".into())) == "- [x] plain");
        assert!(edit(PLAN, &Edit::Done("Fake".into())).unwrap_err().contains("No item \"Fake\""));
        assert!(edit(PLAN, &Edit::Done("".into())).is_err());
        assert!(edit("prose", &Edit::Done("x".into())).unwrap_err().contains("no items"));
        assert!(edit("1. first", &Edit::Done("first".into())).unwrap_err().contains("numbered"));
    }

    #[test]
    fn refuses_a_prefix_that_matches_several_items() {
        let text = "- [ ] Fix search\n- [ ] Fix theme";
        let error = edit(text, &Edit::Done("Fix".into())).unwrap_err();
        assert!(error.contains("several") && error.contains("Fix search") && error.contains("Fix theme"));
        let exact = format!("{text}\n- [ ] Fix");
        assert_eq!(edited(&exact, Edit::Done("Fix".into())), "- [ ] Fix search\n- [ ] Fix theme\n- [x] Fix");
    }

    #[test]
    fn adds_an_item_to_a_group() {
        let added = edited(PLAN, Edit::Add("Review".into(), Some("working".into())));
        assert!(added.starts_with(
            "## Working\n- [ ] Theme · app @theme\n  - tests pass\n- [ ] Search · web @3f2a9c1d\n- [ ] Review\n\n## To Do"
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
        let moved = edited(PLAN, Edit::Move("Theme".into(), "To Do".into()));
        assert!(moved.starts_with("## Working\n- [ ] Search · web @3f2a9c1d\n\n## To Do\n- [ ] Docs\n```\n- [ ] Fake in code\n```\n- [ ] Theme · app @theme\n  - tests pass\n\n## Notes"));
        let done = edited(PLAN, Edit::Done("Search".into()));
        let back = edited(&done, Edit::Move("Search".into(), "Has Blockers".into()));
        assert!(back.ends_with("## Has Blockers\n- [ ] Search · web @3f2a9c1d"));
        assert_eq!(edited(PLAN, Edit::Move("Docs".into(), "done".into())), PLAN.replace("[ ] Docs", "[x] Docs"));
        let nested = edited(PLAN, Edit::Move("tests pass".into(), "To Do".into()));
        assert!(
            nested.contains("- [ ] Theme · app @theme\n- [ ] Search") && nested.contains("```\n- [ ] tests pass\n")
        );
        assert!(edit(PLAN, &Edit::Move("Theme".into(), "".into())).unwrap_err().contains("--group"));
    }

    #[test]
    fn removes_an_item_with_its_lines() {
        let removed = edited(PLAN, Edit::Remove("Theme".into()));
        assert!(removed.starts_with("## Working\n- [ ] Search"));
        assert!(!removed.contains("tests pass"));
        assert_eq!(edited("- [ ] a\n- [ ] b", Edit::Remove("b".into())), "- [ ] a");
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
    fn starts_with_done_folded() {
        let mut note = Note::default();
        assert!(folded(&note, DONE) && !folded(&note, "Working"));
        note.groups.insert(DONE.into(), false);
        note.groups.insert("Working".into(), true);
        assert!(!folded(&note, DONE) && folded(&note, "Working"));
    }
}
