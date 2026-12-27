use std::path::PathBuf;
use std::rc::Rc;

use gpui::{Context, Div, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{LineKind, RemoteLine};
use nucli_core::uplink::wire::Key;
use serde::{Deserialize, Serialize};

use crate::home::{Home, Screen, Section};
use crate::nucleus::nucleus_of;
use crate::sheet::{Item, Sheet, action, confirm, copy};
use crate::{haptic, prefs, ui};

const QUOTED: usize = 60;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Lines {
    pub from: usize,
    pub to: usize,
    pub removed: bool,
    pub code: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Note {
    pub key: Key,
    pub project: String,
    pub path: String,
    pub commit: Option<String>,
    pub lines: Lines,
    pub text: String,
}

impl Lines {
    pub fn of(lines: &[RemoteLine]) -> Option<Lines> {
        let removed = lines.iter().all(|line| line.kind == LineKind::Removed);
        let number = |line: &RemoteLine| if removed { line.old } else { line.new };
        let mut kept = lines.iter().filter(|line| number(line).is_some());
        let first = kept.next()?;
        let (from, to) = (number(first)?, kept.next_back().and_then(number).or(number(first))?);
        let code = first.text.trim();
        let short: String = code.chars().take(QUOTED).collect();
        let code = if short.len() < code.len() { format!("{short}…") } else { short };
        Some(Lines { from, to, removed, code })
    }

    pub fn ends(&self, line: &RemoteLine) -> bool {
        let removed = line.kind == LineKind::Removed;
        removed == self.removed && if removed { line.old } else { line.new } == Some(self.to)
    }

    pub fn place(&self) -> String {
        if self.from == self.to { self.from.to_string() } else { format!("{}-{}", self.from, self.to) }
    }
}

fn written(notes: &[Note]) -> String {
    let lines = notes.iter().map(|note| {
        let commit = note.commit.as_ref().map(|hash| format!(" in {}", hash.chars().take(7).collect::<String>()));
        let side = if note.lines.removed { ", removed" } else { "" };
        let code = &note.lines.code;
        let code = if code.is_empty() || code.contains('`') { String::new() } else { format!(" (`{code}`)") };
        let place = format!("`{}:{}`{side}{}", note.path, note.lines.place(), commit.unwrap_or_default());
        format!("- {place}{code}: {}", note.text.replace('\n', "\n  "))
    });
    format!("My notes on the code:\n\n{}", lines.collect::<Vec<_>>().join("\n"))
}

fn file() -> PathBuf {
    prefs::dir().join("notes.json")
}

pub fn load() -> Vec<Note> {
    serde_json::from_str(&std::fs::read_to_string(file()).unwrap_or_default()).unwrap_or_default()
}

impl Home {
    fn change_notes(&mut self, change: impl FnOnce(&mut Vec<Note>), cx: &mut Context<Self>) {
        change(&mut self.notes);
        if let Ok(text) = serde_json::to_string(&self.notes) {
            let _ = std::fs::create_dir_all(prefs::dir());
            let _ = std::fs::write(file(), text);
        }
        if let Some(code) = &self.code {
            code.remeasure();
        }
        cx.notify();
    }

    pub fn notes_here(&self) -> Vec<Note> {
        let (key, project, path, commit) = match &self.screen {
            Screen::File { key, project, path } => (key, project, path, &None),
            Screen::Diff { key, project, path, commit } => (key, project, path, commit),
            _ => return Vec::new(),
        };
        let here =
            |note: &&Note| note.key == *key && note.project == *project && note.path == *path && note.commit == *commit;
        self.notes.iter().filter(here).cloned().collect()
    }

    pub fn notes_of(&self, key: Key, project: &str) -> usize {
        self.notes.iter().filter(|note| note.key == key && note.project == project).count()
    }

    pub fn write_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lines) = self.code.as_ref().and_then(|code| code.picked()) else { return };
        let (key, project, path, commit) = match self.screen.clone() {
            Screen::File { key, project, path } => (key, project, path, None),
            Screen::Diff { key, project, path, commit } => (key, project, path, commit),
            _ => return,
        };
        let title = format!("Note on {}:{}", crate::runs::name(&path), lines.place());
        let note = Note { key, project, path, commit, lines, text: String::new() };
        self.ask_note(title, note, None, window, cx);
    }

    fn ask_note(
        &mut self,
        title: String,
        note: Note,
        before: Option<Note>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = note.text.clone();
        let run = Rc::new(move |text: String, home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
            haptic::success();
            let note = Note { text, ..note.clone() };
            if let Some(code) = &mut home.code {
                code.drop_pick();
            }
            let before = before.clone();
            home.change_notes(
                |notes| match notes.iter_mut().find(|held| before.as_ref() == Some(*held)) {
                    Some(held) => *held = note,
                    None => notes.push(note),
                },
                cx,
            );
        });
        self.ask(title, text, run, window, cx);
        self.input.update(cx, |field, _| {
            field.wrap = true;
            field.placeholder = "What should change here?";
        });
    }

    pub fn mark_menu(&mut self, note: &Note, cx: &mut Context<Self>) {
        let title = format!("Note on {}:{}", crate::runs::name(&note.path), note.lines.place());
        let (edited, dropped, heading) = (note.clone(), note.clone(), title.clone());
        let items = vec![
            action("Edit…", move |home, window, cx| {
                home.ask_note(heading.clone(), edited.clone(), Some(edited.clone()), window, cx)
            }),
            copy("Copy", note.text.clone()),
            action("Delete", move |home, _, cx| home.change_notes(|notes| notes.retain(|note| *note != dropped), cx)),
        ];
        self.show(Sheet::Menu { title, items }, cx);
    }

    fn take_notes(&mut self, key: Key, project: &str, cx: &mut Context<Self>) -> String {
        let mut taken = Vec::new();
        self.change_notes(
            |notes| taken = notes.extract_if(.., |note| note.key == key && note.project == project).collect(),
            cx,
        );
        written(&taken)
    }

    pub fn send_notes(&mut self, key: Key, project: &str, cx: &mut Context<Self>) {
        let count = ui::count(self.notes_of(key, project), "note");
        let mut items: Vec<Item> = Vec::new();
        if let Some(review) = self.review_diff.clone() {
            let project = project.to_string();
            items.push(action(format!("{}  Request changes", icons::REVIEW), move |home, window, cx| {
                let reason = home.take_notes(key, &project, cx);
                review.decline(home, reason, cx);
                home.back(window, cx);
            }));
        }
        let mut to = |glyph: &str, title: &str, tab: String, nucleus: bool| {
            let project = project.to_string();
            items.push(action(format!("{glyph}  {title}"), move |home, window, cx| {
                let text = home.take_notes(key, &project, cx);
                home.add_to_draft(key, &tab, &text, cx);
                match nucleus {
                    true => home.home(Section::Nucleus, window, cx),
                    false => home.open(key, tab.clone(), window, cx),
                }
            }));
        };
        let link = self.link.read(cx);
        if let Some(online) = link.online.get(&key) {
            let catalog = &online.catalog;
            for tab in catalog.tabs.iter().filter(|tab| tab.project == project && tab.chat && tab.parent.is_none()) {
                to(icons::AGENT, &tab.title, tab.id.clone(), false);
            }
            let workspace = self.here(cx).filter(|(here, _)| *here == key).map(|(_, workspace)| workspace);
            let nucleus = workspace.and_then(|workspace| nucleus_of(catalog, &workspace)?.tab.clone());
            if let Some(tab) = nucleus {
                to(icons::NUCLEUS, "Nucleus", tab.id, true);
            }
        }
        let notes: Vec<Note> =
            self.notes.iter().filter(|note| note.key == key && note.project == project).cloned().collect();
        items.push(copy("Copy as text", written(&notes)));
        let project = project.to_string();
        items.push(confirm(
            "Delete the notes",
            format!("Delete {count}?"),
            "They were not sent to anyone.",
            "Delete",
            move |home, _, cx| drop(home.take_notes(key, &project, cx)),
        ));
        self.show(Sheet::Menu { title: format!("Send {count} to"), items }, cx);
    }

    pub fn notes_row(&self, key: Key, project: &str, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let count = self.notes_of(key, project);
        let project = project.to_string();
        (count > 0 && self.link.read(cx).control(&key)).then(|| {
            div().child(
                ui::row("notes", theme)
                    .child(ui::mark(icons::NOTE, theme.accent))
                    .child(div().flex_1().min_w_0().truncate().child(SharedString::from(ui::count(count, "note"))))
                    .child(div().flex_none().text_color(theme.accent).child("Send"))
                    .on_click(cx.listener(move |home, _, _, cx| home.send_notes(key, &project, cx))),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_notes_with_their_places() {
        let line = |kind, text: &str, old, new| RemoteLine { kind, text: text.into(), old, new };
        let lines = [
            line(LineKind::Removed, "  let days = 7;", Some(4), None),
            line(LineKind::Added, "  let days = 14;", None, Some(4)),
            line(LineKind::Context, "}", Some(5), Some(5)),
        ];
        let (old, both) = (Lines::of(&lines[..1]).unwrap(), Lines::of(&lines).unwrap());
        assert!(old.ends(&lines[0]) && !old.ends(&lines[2]) && both.ends(&lines[2]));
        let note = |lines, commit: Option<&str>, text: &str| Note {
            key: [0; 32],
            project: "/p".into(),
            path: "src/a.rs".into(),
            commit: commit.map(String::from),
            lines,
            text: text.into(),
        };
        let text = written(&[note(both, None, "Why 14?"), note(old, Some("0123456789"), "Keep\nit.")]);
        assert_eq!(
            text,
            "My notes on the code:\n\n- `src/a.rs:4-5` (`let days = 14;`): Why 14?\n\
             - `src/a.rs:4`, removed in 0123456 (`let days = 7;`): Keep\n  it."
        );
    }
}
