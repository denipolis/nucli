use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use crate::chat_text::Block;
use crate::persist::Note;
use crate::window::WorkspaceView;
use crate::{icons, nucleus_view, ui};

pub const DONE: &str = "Done";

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

pub fn folded(note: &Note, title: &str) -> bool {
    note.groups.get(title).copied().unwrap_or(title == DONE)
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

pub fn rows(note: &Note, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    for group in outline(&note.text) {
        let folded = group.title.is_some_and(|title| folded(note, title));
        if let Some(title) = group.title {
            rows.push(heading(note, title, count(&group.lines), folded, cx));
        }
        if !folded {
            rows.extend(lines(&group.lines, cx));
        }
    }
    rows
}

fn heading(note: &Note, title: &str, count: usize, folded: bool, cx: &mut Context<WorkspaceView>) -> AnyElement {
    let theme = ui::theme(cx);
    let (name, key) = (note.name.clone(), title.to_string());
    let chevron = if folded { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
    div()
        .id(SharedString::from(format!("note-group-{}-{title}", note.name)))
        .flex()
        .items_center()
        .gap(px(6.0))
        .mt(px(2.0))
        .text_color(theme.muted)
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

fn lines(lines: &[&str], cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let theme = ui::theme(cx);
    let mut code = false;
    let mut rows = Vec::new();
    for line in lines {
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
            Block::Item(depth, marker, item) => div()
                .flex()
                .gap(px(6.0))
                .pl(px(depth as f32 * 8.0))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(10.0))
                        .text_color(match marker {
                            "✓" => theme.green,
                            "○" => theme.muted,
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
                ),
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

    #[test]
    fn counts_the_items_of_a_group() {
        assert_eq!(count(&["- [ ] a", "  - [ ] a1", "- [ ] b", "text"]), 2);
        assert_eq!(count(&["text"]), 0);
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
