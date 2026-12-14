use std::collections::HashSet;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, px,
};

use crate::chat_text::Block;
use crate::ideas::Idea;
use crate::nucleus_menu::NucleusMenu;
use crate::persist::{Check, Note};
use crate::store::Workspace;
use crate::theme::Theme;
use crate::uplink::protocol::{NotePick, NucleusAction};
use crate::window::WorkspaceView;
use crate::{icons, idea_view, note_ui, nucleus_view, ui};
use nucli_core::notes::count;
pub use nucli_core::notes::{DONE, closed, linked, outline, plain, status};

const GROUPS: [&str; 3] = ["Working", "Has Blockers", "To Do"];
pub const REJECTED_FOR: std::time::Duration = std::time::Duration::from_secs(300);

#[derive(Debug, PartialEq)]
pub enum Edit {
    Done(String),
    Add(String, Option<String>),
    Move(String, String),
    Remove(String),
    Close(String),
    Reopen(String),
    Link(String, String),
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
        Edit::Close(query) => {
            let at = find(&lines, query)?;
            lines[at] = check(&strike(&lines[at], true), true)?;
        }
        Edit::Link(query, name) => {
            let at = find(&lines, query)?;
            let Block::Item(_, _, item) = crate::chat_text::block(&lines[at]) else {
                return Err("Not an item.".into());
            };
            let head = lines[at][..lines[at].len() - item.len()].to_string();
            lines[at] = format!("{head}{} @{name}", linked(item).0);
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

pub fn drop_notes(notes: &mut Vec<Note>, keep: impl Fn(&Note) -> bool) {
    let gone: Vec<Note> = notes.iter().filter(|note| !keep(note)).cloned().collect();
    if gone.is_empty() {
        return;
    }
    notes.retain(|note| keep(note));
    let dead = |name: &str| target(&gone, name).is_some() && target(notes, name).is_none();
    let texts: Vec<Option<String>> = notes.iter().map(|note| unlink(&note.text, &dead)).collect();
    for (note, text) in notes.iter_mut().zip(texts) {
        if let Some(text) = text {
            note.text = text;
        }
    }
}

fn unlink(text: &str, dead: &impl Fn(&str) -> bool) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let stale: Vec<usize> = blocks(&lines)
        .filter_map(|(at, block)| match block {
            Block::Item(_, _, item) => linked(item).1.is_some_and(dead).then_some(at),
            _ => None,
        })
        .collect();
    for &at in &stale {
        let Block::Item(_, _, item) = crate::chat_text::block(&lines[at]) else { continue };
        let head = &lines[at][..lines[at].len() - item.len()];
        lines[at] = format!("{head}{}", linked(item).0);
    }
    (!stale.is_empty()).then(|| lines.join("\n"))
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Check,
    Withdraw,
    Close,
    Reopen,
}

const VERIFY: &str = ": verify it, then confirm or reject it.";

pub fn pick(note: &mut Note, item: &str, pick: Pick) -> Result<String, String> {
    match pick {
        Pick::Check => _ = note.checks.insert(item.to_string(), Check::Pending),
        Pick::Withdraw => _ = note.checks.remove(item),
        Pick::Close => note.text = edit(&note.text, &Edit::Close(item.to_string()))?,
        Pick::Reopen => note.text = edit(&note.text, &Edit::Reopen(item.to_string()))?,
    }
    prune(note);
    let about = about(item, &note.name);
    Ok(match pick {
        Pick::Check => format!("[nucli] the user checked {about}{VERIFY}"),
        Pick::Withdraw => format!("[nucli] the user unchecked {about} before you confirmed it: leave it open."),
        Pick::Close => format!("[nucli] the user closed {about} as not needed: stop the work on it."),
        Pick::Reopen => format!("[nucli] the user reopened {about}."),
    })
}

pub fn about(item: &str, note: &str) -> String {
    let (text, link) = linked(item);
    let link = link.map(|link| format!(" (linked to @{link})")).unwrap_or_default();
    format!("\"{}\"{link} in the note {note}", plain(text))
}

pub struct Listed {
    pub group: Option<String>,
    pub open: bool,
    pub key: String,
}

pub fn items(note: &Note) -> Vec<Listed> {
    let mut items = Vec::new();
    for group in outline(&note.text) {
        let mut code = false;
        for line in &group.lines {
            code ^= line.trim_start().starts_with("```");
            if let (false, Block::Item(_, marker @ ("○" | "✓"), item)) = (code, crate::chat_text::block(line)) {
                let group = group.title.map(String::from);
                items.push(Listed { group, open: marker == "○", key: item.trim_end().to_string() });
            }
        }
    }
    items
}

pub fn reject(note: &mut Note, query: &str, reason: &str) -> Result<(), String> {
    if reason.trim().is_empty() {
        return Err("--reject needs the item and a short reason.".into());
    }
    let lines: Vec<String> = note.text.lines().map(String::from).collect();
    let at = find(&lines, query)?;
    let Block::Item(_, "○", item) = crate::chat_text::block(&lines[at]) else {
        return Err(format!("\"{}\" is not an open checklist item.", query.trim()));
    };
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    note.checks.insert(item.trim_end().to_string(), Check::Rejected(reason, std::time::Instant::now()));
    Ok(())
}

pub fn listed(note: &Note) -> Vec<String> {
    note.text
        .lines()
        .map(|line| match crate::chat_text::block(line) {
            Block::Item(_, "○", item) if note.checks.get(item.trim_end()) == Some(&Check::Pending) => {
                format!("{} (checking)", line.trim_end())
            }
            _ => line.to_string(),
        })
        .collect()
}

pub fn prune(note: &mut Note) {
    let open: Vec<&str> = note
        .text
        .lines()
        .filter_map(|line| match crate::chat_text::block(line) {
            Block::Item(_, "○", item) => Some(item.trim_end()),
            _ => None,
        })
        .collect();
    note.checks.retain(|item, check| {
        open.contains(&item.as_str()) && !matches!(check, Check::Rejected(_, at) if at.elapsed() >= REJECTED_FOR)
    });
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

pub fn link_tab(state: &Workspace, item: &str) -> Option<String> {
    let link = linked(item).1?;
    match target(&state.nucleus.notes, link) {
        Some(note) => note.tab.clone(),
        None => state.all_projects().flat_map(|project| project.tabs.iter()).find(|tab| tab.starts_with(link)).cloned(),
    }
}

pub(crate) fn tab_links<'a>(state: &'a Workspace, note: &'a Note) -> impl Iterator<Item = (String, bool)> + 'a {
    parsed_lines(note.text.lines()).filter_map(move |(_, block)| match block {
        Block::Item(_, marker, item) => Some((link_tab(state, item)?, marker != "✓")),
        _ => None,
    })
}

pub fn linked_tabs(state: &Workspace, note: &Note, cx: &App) -> Vec<String> {
    let store = crate::store::store(cx).read(cx);
    let mut tabs = Vec::new();
    for (tab, _) in tab_links(state, note) {
        if store.session(&tab).is_some() && !tabs.contains(&tab) {
            tabs.push(tab);
        }
    }
    tabs
}

pub fn target<'a>(notes: &'a [Note], name: &str) -> Option<&'a Note> {
    notes.iter().find(|note| note.name == name).or_else(|| {
        notes.iter().find(|note| {
            note.tab.as_ref().is_some_and(|tab| !name.is_empty() && crate::uplink::plain_id(tab).starts_with(name))
        })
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

pub fn rows(view: &WorkspaceView, state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut rows = Vec::new();
    let mut index = 0;
    for group in outline(&note.text) {
        let folded = group.title.is_some_and(|title| folded(note, title));
        let color = group.title.and_then(|title| status(title, &theme));
        if let Some(title) = group.title {
            let add = (state.host.is_none() && title != DONE).then(|| add_action(note, title, cx));
            rows.push(heading(note, title, count(&group.lines), add, folded, color, cx).into_any_element());
        }
        if folded {
            index += group.lines.len();
        } else {
            rows.extend(lines(view, state, note, &group.lines, (group.title, color), &mut index, cx));
        }
    }
    rows
}

fn heading(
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

fn add_action(note: &Note, title: &str, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let id = SharedString::from(format!("note-group-{}-{title}", note.name));
    let (name, group) = (note.name.clone(), title.to_string());
    nucleus_view::hover_action(
        format!("note-add-{}-{title}", note.name),
        id,
        icons::ADD,
        "Add an item to this group",
        &theme,
    )
    .on_click(cx.listener(move |view, _, window, cx| {
        cx.stop_propagation();
        crate::nucleus_actions::prompt_item(view, name.clone(), Some(group.clone()), window, cx)
    }))
    .into_any_element()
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

struct IdeaBadge {
    progress: (usize, usize),
    asks: usize,
    blocked: bool,
}

impl IdeaBadge {
    fn new(state: &Workspace, idea: &Idea) -> Self {
        let family = idea_view::family(state, idea);
        Self {
            progress: idea_view::family_progress(&family),
            asks: family.iter().map(|member| member.pending().len()).sum(),
            blocked: family.iter().any(|member| !member.blockers().is_empty()),
        }
    }

    fn finished(&self) -> bool {
        let (done, total) = self.progress;
        total > 0 && done == total && self.asks == 0 && !self.blocked
    }

    fn render(&self, theme: &Theme) -> AnyElement {
        let (done, total) = self.progress;
        note_ui::count(done, total, theme).into_any_element()
    }
}

fn note_tint(state: &Workspace, note: &Note, theme: &Theme) -> Hsla {
    color(&state.nucleus.notes, note).map_or(theme.yellow, |color| color.color(theme.dark))
}

fn badge(view: &WorkspaceView, state: &Workspace, target: &Note, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let tint = note_tint(state, target, &theme);
    if let Some(idea) = idea_view::of_note(state, target) {
        return IdeaBadge::new(state, idea).render(&theme);
    }
    let session = target.tab.as_ref().and_then(|tab| view.store(cx).session(tab)).map(|session| session.read(cx));
    let (glyph, color) = match session {
        Some(session) => crate::sidebar::status_glyph(session, &theme, view.store(cx).tick_fast)
            .unwrap_or_else(|| (icons::LINK.into(), theme.faint)),
        None => match nucleus_view::progress(&target.text) {
            (_, 0) => (icons::LINK.into(), tint),
            (done, total) => return note_ui::count(done, total, &theme).into_any_element(),
        },
    };
    div().flex_none().self_center().text_color(color).child(glyph).into_any_element()
}

fn unlinked_ideas<'a>(state: &'a Workspace, plan: &Note) -> Vec<&'a Idea> {
    let links: HashSet<_> = parsed_lines(plan.text.lines())
        .filter_map(|(_, block)| match block {
            Block::Item(_, _, item) => target(&state.nucleus.notes, linked(item).1?).map(|note| note.name.as_str()),
            _ => None,
        })
        .collect();
    state
        .nucleus
        .ideas
        .iter()
        .filter(|idea| idea.parent.is_none() && idea.note.as_deref().is_none_or(|name| !links.contains(name)))
        .collect()
}

pub fn idea_rows(state: &Workspace, note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    if note.name != "plan" || state.nucleus.ideas.is_empty() {
        return Vec::new();
    }
    let ideas = unlinked_ideas(state, note);
    if ideas.is_empty() {
        return Vec::new();
    }
    let folded = folded(note, "Ideas");
    let mut rows = vec![heading(note, "Ideas", ideas.len(), None, folded, None, cx).into_any_element()];
    if folded {
        return rows;
    }
    let theme = ui::theme(cx);
    for idea in ideas {
        let linked = idea.note.as_ref().and_then(|name| state.nucleus.notes.iter().find(|note| note.name == *name));
        let title = match linked {
            Some(note) if note.title.is_empty() => &note.name,
            Some(note) => &note.title,
            None => &idea.id,
        };
        let badge = IdeaBadge::new(state, idea);
        let finished = badge.finished();
        let id = SharedString::from(format!("plan-idea-{}", idea.id));
        let actions = vec![mention(note, id.to_string(), title, cx).into_any_element()];
        let row = note_ui::row(id.clone(), &theme)
            .child(note_ui::mark(if finished { "✓" } else { "○" }, if finished { theme.green } else { theme.muted }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(if finished { theme.faint } else { theme.text })
                    .child(title.clone()),
            )
            .child(note_ui::trail_with(id.clone(), Some(badge.render(&theme)), actions))
            .when_some(linked, |row, note| {
                let name = note.name.clone();
                row.cursor_pointer().on_click(cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    nucleus_view::flash(view, name.clone(), cx);
                }))
            });
        rows.push(row.into_any_element());
    }
    rows
}

fn item_lines<'a>(plan: &'a Note, key: &str) -> Vec<&'a str> {
    let mut lines = plan.text.lines();
    let mut code = false;
    while let Some(line) = lines.next() {
        code ^= line.trim_start().starts_with("```");
        if !code
            && let Block::Item(depth, "○" | "✓", item) = crate::chat_text::block(line)
            && item.trim_end() == key
        {
            return std::iter::once(line)
                .chain(lines.take_while(|line| !line.trim().is_empty() && indent(line) > depth))
                .collect();
        }
    }
    Vec::new()
}

pub(crate) fn plan_item_rows(
    view: &WorkspaceView,
    state: &Workspace,
    item: &Listed,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let Some(plan) = state.nucleus.notes.iter().find(|note| note.name == "plan") else { return Vec::new() };
    let block = item_lines(plan, &item.key);
    let group = item.group.as_deref();
    let color = group.and_then(|title| status(title, &ui::theme(cx)));
    lines(view, state, plan, &block, (group, color), &mut 0, cx)
}

fn lines(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    lines: &[&str],
    (group, color): (Option<&str>, Option<Hsla>),
    index: &mut usize,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut code = false;
    let mut rows = Vec::new();
    let mut open = Vec::new();
    for line in lines {
        *index += 1;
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
        let row = match crate::chat_text::block(line) {
            Block::Heading(heading) => div().font_weight(FontWeight::BOLD).child(crate::chat::inline(heading, &theme)),
            Block::Item(depth, marker, item) => {
                let level = note_ui::level(&mut open, depth);
                rows.extend(item_rows(view, state, note, (level, marker, item), (group, color), *index, cx));
                continue;
            }
            Block::Quote(quote) => div()
                .pl(px(note_ui::QUOTE))
                .border_l_2()
                .border_color(theme.accent.opacity(0.5))
                .text_color(theme.muted)
                .child(crate::chat::inline(quote, &theme)),
            Block::Rule => div().py(px(4.0)).child(div().h(px(1.0)).bg(theme.border)),
            Block::Text(text) => div().child(crate::chat::inline(text, &theme)),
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
    let pending = marker == "○" && note.checks.get(key) == Some(&Check::Pending);
    let (glyph, tint) = match marker {
        "○" if pending => (icons::CLOCK, theme.accent),
        "✓" if closed(key) => ("×", theme.faint),
        "✓" => (marker, theme.green),
        "○" => (marker, color.unwrap_or(theme.muted)),
        _ => (marker, theme.faint),
    };
    let choice = match marker {
        "○" if pending => Some((Pick::Withdraw, "Take the check back")),
        "○" => Some((Pick::Check, "Done? The Nucleus checks it")),
        "✓" => Some((Pick::Reopen, "Reopen")),
        _ => None,
    };
    let (name, picked_key) = (note.name.clone(), key.to_owned());
    note_ui::mark(glyph.to_string(), tint).id(id).when_some(
        choice.filter(|_| !crate::nucleus::watch_only(view, cx)),
        |this, (choice, tip)| {
            this.cursor_pointer()
                .hover(|style| style.text_color(theme.accent))
                .tooltip(ui::tooltip(tip))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    picked(view, &name, &picked_key, choice, cx);
                }))
        },
    )
}

fn item_rows(
    view: &WorkspaceView,
    state: &Workspace,
    note: &Note,
    (depth, marker, item): (usize, &str, &str),
    (group, color): (Option<&str>, Option<Hsla>),
    index: usize,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let key = item.trim_end().to_string();
    let (text, link) = linked(item);
    let target = link.and_then(|link| target(&state.nucleus.notes, link));
    let shown = if target.is_some() { text } else { item };
    let check = note.checks.get(&key).filter(|_| marker == "○");
    let pending = check == Some(&Check::Pending);
    let reason = match check {
        Some(Check::Rejected(reason, at)) if at.elapsed() < REJECTED_FOR => Some(reason.clone()),
        _ => None,
    };
    let id = SharedString::from(format!("note-line-{}-{index}", note.name));
    let mark = item_mark(view, note, &key, marker, color, format!("note-mark-{}-{index}", note.name).into(), cx);
    let board = state.nucleus.tabs.active() == &crate::nucleus_tabs::Tab::Board;
    let (name, closed_key) = (note.name.clone(), key.clone());
    let checking = pending.then(|| div().text_color(theme.faint).child("checking"));
    let value = div()
        .flex()
        .gap(px(note_ui::GAP))
        .children(checking)
        .children(target.map(|target| badge(view, state, target, cx)));
    let mut actions = Vec::new();
    if !board && matches!(marker, "○" | "✓") {
        actions.push(mention(note, id.to_string(), shown, cx).into_any_element());
    }
    if marker == "○" && !crate::nucleus::watch_only(view, cx) {
        let close = nucleus_view::hover_action(
            format!("note-close-{}-{index}", note.name),
            id.clone(),
            icons::CLOSE,
            "Not needed: close it",
            &theme,
        )
        .on_click(cx.listener(move |view, _, _, cx| {
            cx.stop_propagation();
            picked(view, &name, &closed_key, Pick::Close, cx);
        }));
        actions.push(close.into_any_element());
    }
    let row = note_ui::row(id.clone(), &theme)
        .pl(note_ui::indent(depth))
        .child(mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme.text)
                .when(marker == "✓", |this| this.text_color(theme.faint))
                .when(pending, |this| this.text_color(theme.muted))
                .child(crate::chat::inline(shown, &theme)),
        )
        .child(note_ui::trail_with(id.clone(), Some(value.into_any_element()), actions));
    let agent = crate::nucleus_actions::linked_tab(state, &key, cx);
    let row = match target.filter(|_| !board || agent.is_some()) {
        Some(target) => {
            let (name, task) = (target.name.clone(), target.tab.is_some());
            row.cursor_pointer().on_click(cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                cx.stop_propagation();
                match (&agent, event.click_count()) {
                    (Some(tab), count) if count == 2 || task => {
                        crate::nucleus::watch(view, Some(tab.clone()), window, cx)
                    }
                    _ => nucleus_view::flash(view, name.clone(), cx),
                }
            }))
        }
        None => row,
    };
    let open = match marker {
        "○" => Some(true),
        "✓" => Some(false),
        _ => None,
    };
    let (menu_note, menu_group) = (note.name.clone(), group.map(String::from));
    let row = row.nucleus_menu(move |view, cx| {
        let Some(state) = view.state(cx) else { return Vec::new() };
        let Some(note) = state.nucleus.notes.iter().find(|note| note.name == menu_note) else { return Vec::new() };
        crate::nucleus_actions::item_menu(state, note, menu_group.as_deref(), open, &key, cx)
    });
    let reason = reason.map(|reason| {
        div()
            .pl(note_ui::text_start(depth))
            .pr(px(note_ui::END))
            .text_color(theme.orange)
            .child(crate::chat::inline(&reason, &theme))
            .into_any_element()
    });
    std::iter::once(row.into_any_element()).chain(reason).collect()
}

pub fn picked(view: &mut WorkspaceView, name: &str, item: &str, choice: Pick, cx: &mut Context<WorkspaceView>) {
    if view.state(cx).is_none_or(|state| state.host.is_none()) {
        pick_item(&view.workspace, name, item, choice, cx);
        return;
    }
    let pick = match choice {
        Pick::Check => NotePick::Check,
        Pick::Withdraw => NotePick::Withdraw,
        Pick::Close => NotePick::Close,
        Pick::Reopen => NotePick::Reopen,
    };
    let action = NucleusAction::Pick { note: name.to_string(), item: item.to_string(), pick };
    crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
}

pub fn pick_item(workspace: &str, name: &str, item: &str, choice: Pick, cx: &mut App) {
    let verify = crate::settings::of(cx, workspace).nucleus.on(crate::settings::Feature::VerifyChecks);
    let mut told = None;
    nucleus_view::edit_note(workspace, name, cx, |note| told = pick(note, item, choice).ok());
    let Some(line) = told else { return };
    let line = if verify { line } else { line.replace(VERIFY, "; it counts as done.") };
    let heard = crate::store::store(cx).update(cx, |store, cx| store.tell_nucleus(workspace, line, cx));
    if (!heard || !verify) && choice == Pick::Check {
        nucleus_view::edit_note(workspace, name, cx, |note| {
            if let Ok(text) = edit(&note.text, &Edit::Done(item.to_string())) {
                note.text = text;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{Actor, Event, record};
    use nucli_core::notes::Group;

    fn idea_plan() -> (Workspace, Note) {
        let mut state = Workspace::new("Test");
        let plan =
            Note { name: "plan".into(), text: "## Working\n- [ ] Late fees · api @fees".into(), ..Default::default() };
        state.nucleus.notes = vec![
            Note {
                name: "fees".into(),
                title: "Late fees".into(),
                text: "- [x] Read\n- [ ] Test".into(),
                ..Default::default()
            },
            Note { name: "banner".into(), title: "Banner".into(), ..Default::default() },
        ];
        let idea = |id: &str, note: Option<&str>, parent: Option<&str>| Idea {
            id: id.into(),
            tab: id.into(),
            note: note.map(String::from),
            parent: parent.map(String::from),
            log: Vec::new(),
        };
        state.nucleus.ideas = vec![
            idea("late-fees", Some("fees"), None),
            idea("fees-tests", None, Some("late-fees")),
            idea("banner", Some("banner"), None),
        ];
        (state, plan)
    }

    #[test]
    fn plan_badge_counts_the_linked_idea_and_its_children() {
        let (mut state, plan) = idea_plan();
        let mut add = |idea: &str, event| {
            record(&mut state.nucleus.ideas, idea, Actor::Tab(idea.into()), event).unwrap();
        };
        for (idea, total) in [("late-fees", 4), ("fees-tests", 2)] {
            for step in 0..total {
                let id = step.to_string();
                add(idea, Event::Step { id: id.clone(), text: format!("Step {step}") });
                if step < total / 2 {
                    add(idea, Event::Done { step: id });
                }
            }
            add(idea, Event::Question { id: "cap".into(), text: "Cap?".into(), options: Vec::new() });
        }
        add("late-fees", Event::Blocker { id: "rates".into(), text: "Missing rates".into() });
        let item = &items(&plan)[0].key;
        let fees = target(&state.nucleus.notes, linked(item).1.unwrap()).unwrap();
        let badge = IdeaBadge::new(&state, idea_view::of_note(&state, fees).unwrap());
        assert_eq!(badge.progress, (3, 6));
        assert_eq!(badge.asks, 2);
        assert!(badge.blocked);
    }

    #[test]
    fn lists_only_root_ideas_without_a_plan_link() {
        let (state, mut plan) = idea_plan();
        plan.text.push_str("\nMention @banner\n```\n- [ ] Example @banner\n```");
        plan.groups.insert("Working".into(), true);
        assert_eq!(unlinked_ideas(&state, &plan), [&state.nucleus.ideas[2]]);
        plan.text.push_str("\n- [ ] Banner · web @banner");
        assert!(unlinked_ideas(&state, &plan).is_empty());
        plan.text = edited(&plan.text, Edit::Done("Banner".into()));
        assert!(unlinked_ideas(&state, &plan).is_empty());
    }

    fn group<'a>(title: Option<&'a str>, lines: &[&'a str]) -> Group<'a> {
        Group { title, lines: lines.to_vec() }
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
    fn links_an_item_to_a_tab() {
        assert_eq!(
            edited("## To Do\n  - [ ] Logout", Edit::Link("Logout".into(), "3f2a".into())),
            "## To Do\n  - [ ] Logout @3f2a"
        );
        assert_eq!(edited("- [ ] Docs @docs", Edit::Link("Docs".into(), "3f2a".into())), "- [ ] Docs @3f2a");
    }

    #[test]
    fn drops_the_links_to_removed_notes() {
        let note = |name: &str, tab: Option<&str>, text: &str| Note {
            name: name.into(),
            tab: tab.map(String::from),
            text: text.into(),
            ..Default::default()
        };
        let mut notes = vec![
            note("plan", None, "## Working\n- [ ] Form @2b01\n- [ ] Docs @docs\n```\n- [ ] x @2b01\n```"),
            note("2b019cf8", Some("2b019cf8-aaaa"), "task"),
            note("docs", None, "- [ ] Write"),
        ];
        drop_notes(&mut notes, |note| note.tab.is_none());
        let names: Vec<&str> = notes.iter().map(|note| note.name.as_str()).collect();
        assert_eq!(names, ["plan", "docs"]);
        assert_eq!(notes[0].text, "## Working\n- [ ] Form\n- [ ] Docs @docs\n```\n- [ ] x @2b01\n```");
    }

    #[test]
    fn board_detail_includes_only_the_selected_plan_item_and_its_indented_lines() {
        let plan = Note {
            text: "```\n- [ ] Ship @release\n```\n- [ ] Ship @release\n  - Notes\n  - [x] Test\n- [ ] Other".into(),
            ..Default::default()
        };
        assert_eq!(item_lines(&plan, "Ship @release"), ["- [ ] Ship @release", "  - Notes", "  - [x] Test"]);
        assert!(item_lines(&plan, "Ship").is_empty());
    }

    #[test]
    fn lists_the_items_with_their_group() {
        let note = Note {
            text: "## Working\n- [ ] a @x\n```\n- [ ] code\n```\n## To Do\n- [x] b\n- c".into(),
            ..Default::default()
        };
        let listed: Vec<(Option<String>, bool, String)> =
            items(&note).into_iter().map(|item| (item.group, item.open, item.key)).collect();
        assert_eq!(
            listed,
            vec![(Some("Working".into()), true, "a @x".into()), (Some("Done".into()), false, "b".into())]
        );
    }

    #[test]
    fn closes_and_reopens_an_item() {
        let closed = edited(PLAN, Edit::Close("Fees".into()));
        assert!(closed.starts_with("## Working\n- [x] ~~Fees · app~~ @fees\n  - tests pass\n- [ ] Search"));
        assert!(super::closed("~~Fees · app~~ @fees") && !super::closed("Fees · app @fees"));
        assert_eq!(outline(&closed)[3], group(Some(DONE), &["- [x] ~~Fees · app~~ @fees", "  - tests pass"]));
        assert_eq!(edited(&closed, Edit::Done("Fees · app".into())), closed);
        assert_eq!(edited(&closed, Edit::Done("Fe".into())), closed);
        let reopened = edited(&closed, Edit::Reopen("Fees".into()));
        assert!(reopened.starts_with("## Working\n- [ ] Search · web @3f2a9c1d\n\n## To Do\n- [ ] Docs"));
        assert!(reopened.contains("```\n- [ ] Fees · app @fees\n  - tests pass\n\n## Notes"));
        assert_eq!(edited("- [ ] a\n- [x] ~~b~~", Edit::Reopen("b".into())), "- [ ] a\n- [ ] b");
        assert_eq!(edited("- [ ] a\n- [x] b", Edit::Reopen("b".into())), "- [ ] a\n- [ ] b");
        assert_eq!(edited("- [ ] b", Edit::Close("b".into())), "- [x] ~~b~~");
        assert_eq!(edited("- [x] ~~b~~ @t", Edit::Move("b".into(), "To Do".into())), "## To Do\n- [ ] b @t");
        let nested = edited("## To Do\n- [ ] a\n  - [x] ~~b~~", Edit::Reopen("b".into()));
        assert_eq!(nested, "## To Do\n- [ ] a\n  - [ ] b");
    }

    fn plan() -> Note {
        Note { name: "late-fees".into(), text: PLAN.into(), ..Default::default() }
    }

    #[test]
    fn a_check_waits_for_the_nucleus() {
        let mut note = plan();
        let line = pick(&mut note, "Search · web @3f2a9c1d", Pick::Check).unwrap();
        assert_eq!(
            line,
            "[nucli] the user checked \"Search · web\" (linked to @3f2a9c1d) in the note late-fees: verify it, then confirm or reject it."
        );
        assert_eq!(note.text, PLAN);
        assert_eq!(note.checks.get("Search · web @3f2a9c1d"), Some(&Check::Pending));
        let line = pick(&mut note, "Search · web @3f2a9c1d", Pick::Withdraw).unwrap();
        assert!(line.contains("unchecked \"Search · web\"") && note.checks.is_empty());
        pick(&mut note, "Search · web @3f2a9c1d", Pick::Check).unwrap();
        let lines = listed(&note);
        assert_eq!(lines[3], "- [ ] Search · web @3f2a9c1d (checking)");
        assert_eq!(lines.iter().filter(|line| line.ends_with("(checking)")).count(), 1);
        note.text = edit(&note.text, &Edit::Done("Search".into())).unwrap();
        assert!(!listed(&note).concat().contains("(checking)"));
        prune(&mut note);
        assert!(note.checks.is_empty());
    }

    #[test]
    fn a_rejected_check_shows_its_reason() {
        let mut note = plan();
        pick(&mut note, "Docs", Pick::Check).unwrap();
        reject(&mut note, "Do", "  the deploy\n is still running ").unwrap();
        assert!(
            matches!(note.checks.get("Docs"), Some(Check::Rejected(reason, _)) if reason == "the deploy is still running")
        );
        assert_eq!(note.text, PLAN);
        prune(&mut note);
        assert_eq!(note.checks.len(), 1);
        note.checks.insert("Docs".into(), Check::Rejected("old".into(), std::time::Instant::now() - REJECTED_FOR));
        prune(&mut note);
        assert!(note.checks.is_empty());
        assert!(reject(&mut note, "Docs", " ").is_err());
        assert!(reject(&mut note, "Nothing", "no").unwrap_err().contains("No item"));
        let mut done = Note { text: "- [x] a".into(), ..Default::default() };
        assert!(reject(&mut done, "a", "no").unwrap_err().contains("not an open"));
    }

    #[test]
    fn closing_or_reopening_tells_the_nucleus() {
        let mut note = plan();
        pick(&mut note, "Docs", Pick::Check).unwrap();
        let line = pick(&mut note, "Docs", Pick::Close).unwrap();
        assert_eq!(line, "[nucli] the user closed \"Docs\" in the note late-fees as not needed: stop the work on it.");
        assert!(note.text.contains("- [x] ~~Docs~~") && note.checks.is_empty());
        let line = pick(&mut note, "~~Docs~~", Pick::Reopen).unwrap();
        assert_eq!(line, "[nucli] the user reopened \"Docs\" in the note late-fees.");
        assert_eq!(
            note.text,
            PLAN.replace("- [ ] Docs\n```\n- [ ] Fake in code\n```", "```\n- [ ] Fake in code\n```\n- [ ] Docs")
        );
        assert!(pick(&mut note, "Missing", Pick::Close).is_err());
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
    fn starts_with_done_folded() {
        let mut note = Note::default();
        assert!(folded(&note, DONE) && !folded(&note, "Working"));
        note.groups.insert(DONE.into(), false);
        note.groups.insert("Working".into(), true);
        assert!(!folded(&note, DONE) && folded(&note, "Working"));
    }
}
