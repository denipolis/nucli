use std::collections::HashSet;

use super::{Idea, PLAN, Status, children, ensure_plan, fresh_id, shown};
use crate::chat_text::Block;
use crate::note_text::{linked, plain, target};
use crate::persist::Note;

struct Parser<'a> {
    source: Vec<Note>,
    ideas: &'a mut Vec<Idea>,
    tabs: &'a [String],
    used: HashSet<String>,
    queue: Vec<(String, String)>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn append(ideas: &mut [Idea], id: &str, line: &str) {
    if let Some(idea) = ideas.iter_mut().find(|idea| idea.id == id) {
        if !idea.text.is_empty() {
            idea.text.push('\n');
        }
        idea.text.push_str(line);
    }
}

impl Parser<'_> {
    fn tab(&self, link: &str) -> Option<String> {
        self.tabs.iter().find(|tab| crate::uplink::plain_id(tab).starts_with(link)).cloned()
    }

    fn parse(&mut self, text: &str, parent: &str) {
        let (mut group, mut custom, mut code) = (Status::Todo, None::<String>, false);
        let mut stack: Vec<(usize, String)> = Vec::new();
        let mut owner = parent.to_string();
        for line in text.lines() {
            let fence = line.trim_start().starts_with("```");
            let block = if code || fence { Block::Text(line) } else { crate::chat_text::block(line) };
            code ^= fence;
            match block {
                Block::Heading(title) => {
                    stack.clear();
                    match Status::parse(title).or_else(|| Status::saved(title)) {
                        Some(status) => (group, custom) = (status, None),
                        None => {
                            let id = self.add(Idea { title: title.trim().into(), ..Default::default() }, parent);
                            (group, custom) = (Status::Todo, Some(id.clone()));
                            owner = id;
                        }
                    }
                }
                Block::Item(depth, marker @ ("○" | "✓"), item) => {
                    while stack.last().is_some_and(|(at, _)| *at >= depth) {
                        stack.pop();
                    }
                    let above = stack.last().map(|(_, id)| id.clone()).or_else(|| custom.clone());
                    let status = match (marker, stack.is_empty()) {
                        ("✓", _) if crate::note_text::closed(item) => Status::Dropped,
                        ("✓", _) => Status::Done,
                        (_, true) => group,
                        _ => Status::Todo,
                    };
                    let id = self.item(item.trim_end(), status, above.as_deref().unwrap_or(parent));
                    stack.push((depth, id.clone()));
                    owner = id;
                }
                _ if line.trim().is_empty() => append(self.ideas, &owner, ""),
                _ => {
                    while !code && !fence && stack.last().is_some_and(|(at, _)| *at >= indent(line)) {
                        stack.pop();
                    }
                    owner = stack.last().map(|(_, id)| id.clone()).or_else(|| custom.clone()).unwrap_or(parent.into());
                    let cut = stack.last().map_or(0, |(at, _)| at + 2).min(indent(line));
                    append(self.ideas, &owner, &line[cut..]);
                }
            }
        }
        self.flush();
    }

    fn flush(&mut self) {
        let later = std::mem::take(&mut self.queue);
        for (text, id) in later {
            self.parse(&text, &id);
        }
    }

    fn add(&mut self, mut idea: Idea, parent: &str) -> String {
        idea.id = fresh_id(self.ideas, idea.title());
        idea.parent = Some(parent.to_string());
        let id = idea.id.clone();
        self.ideas.push(idea);
        id
    }

    fn item(&mut self, item: &str, status: Status, parent: &str) -> String {
        let (text, link) = linked(item);
        let found = link.and_then(|name| target(&self.source, name)).cloned();
        let title = match (&found, link) {
            (None, Some(name)) if self.tab(name).is_none() => plain(item).to_string(),
            _ => plain(text).to_string(),
        };
        let check = self.source.iter().find_map(|note| note.checks.get(item)).cloned();
        let tab = match &found {
            Some(note) => note.tab.clone(),
            None => link.and_then(|name| self.tab(name)),
        };
        let known = match &found {
            Some(note) if note.tab.is_none() => self.ideas.iter().position(|idea| idea.note == Some(note.name.clone())),
            _ => tab.as_ref().and_then(|tab| {
                self.ideas
                    .iter()
                    .position(|idea| idea.tab.as_ref() == Some(tab) && idea.parent.as_deref() == Some(parent))
            }),
        };
        let id = match known {
            Some(at) => {
                let id = self.ideas[at].id.clone();
                super::set_parent(self.ideas, &id, Some(parent)).ok();
                let idea = self.ideas.iter_mut().find(|idea| idea.id == id).unwrap();
                (idea.title, idea.status) = (title, status);
                id
            }
            None => {
                let mut idea = Idea { title, status, ..Default::default() };
                match &found {
                    Some(note) if note.tab.is_none() => idea.note = Some(note.name.clone()),
                    _ => idea.tab = tab,
                }
                self.add(idea, parent)
            }
        };
        let idea = self.ideas.iter_mut().find(|idea| idea.id == id).unwrap();
        idea.check = check.filter(|_| status.open());
        if let Some(note) = found {
            idea.color = idea.color.or(note.color);
            if self.used.insert(note.name.clone()) {
                self.queue.push((note.text.clone(), id.clone()));
            }
        }
        id
    }
}

fn settle(notes: &[Note], ideas: &mut Vec<Idea>) {
    loop {
        let alive: HashSet<String> = ideas.iter().map(|idea| idea.id.clone()).collect();
        let before = ideas.len();
        ideas.retain(|idea| match &idea.parent {
            Some(parent) => alive.contains(parent),
            None => idea.note.as_ref().is_some_and(|name| notes.iter().any(|note| note.name == *name)),
        });
        if ideas.len() == before {
            break;
        }
    }
}

pub fn migrate(notes: &mut Vec<Note>, ideas: &mut Vec<Idea>, tabs: &[String]) {
    let plan = notes.iter().find(|note| note.name == PLAN).cloned();
    let tasks: Vec<Note> = notes.iter().filter(|note| note.tab.is_some()).cloned().collect();
    if plan.as_ref().is_some_and(|plan| !plan.text.trim().is_empty()) || !tasks.is_empty() {
        ensure_plan(notes, ideas);
        if let Some(idea) = ideas.iter_mut().find(|idea| idea.id == PLAN) {
            idea.title = plan
                .as_ref()
                .map(|plan| plan.title.clone())
                .filter(|title| !title.is_empty())
                .unwrap_or(idea.title.clone());
        }
    }
    let mut parser =
        Parser { source: notes.clone(), ideas, tabs, used: HashSet::from([PLAN.to_string()]), queue: Vec::new() };
    if let Some(plan) = &plan {
        parser.parse(&plan.text, PLAN);
    }
    for task in &tasks {
        if !parser.used.contains(&task.name) {
            let title = if task.title.is_empty() { task.name.clone() } else { task.title.clone() };
            let item = format!("{title} @{}", task.name);
            parser.item(&item, Status::Todo, PLAN);
        }
    }
    parser.flush();
    let used = parser.used;
    notes.retain(|note| note.tab.is_none());
    for note in notes.iter_mut().filter(|note| used.contains(&note.name)) {
        note.text.clear();
        note.checks.clear();
    }
    for idea in ideas.iter_mut() {
        idea.text = idea.text.trim_end().to_string();
    }
    settle(notes, ideas);
}

fn link(idea: &Idea) -> String {
    match (&idea.note, &idea.tab) {
        (Some(note), _) => format!(" @{note}"),
        (None, Some(tab)) => format!(" @{}", crate::control::short(crate::uplink::plain_id(tab))),
        _ => String::new(),
    }
}

fn lines(ideas: &[Idea], idea: &Idea, depth: usize, out: &mut Vec<String>) {
    let pad = " ".repeat(depth);
    let line = match idea.status {
        Status::Dropped => format!("{pad}- [x] ~~{}~~{}", idea.title(), link(idea)),
        Status::Done => format!("{pad}- [x] {}{}", idea.title(), link(idea)),
        _ => format!("{pad}- [ ] {}{}", idea.title(), link(idea)),
    };
    out.push(line);
    out.extend(idea.text.lines().map(|text| format!("{pad}  {text}").trim_end().to_string()));
    if idea.note.is_none() {
        for child in children(ideas, &idea.id) {
            lines(ideas, child, depth + 2, out);
        }
    }
}

pub fn project(ideas: &[Idea], card: &Idea) -> String {
    let mut out: Vec<String> = card.text.lines().map(String::from).collect();
    let items = shown(ideas, &card.id);
    for status in Status::GROUPS {
        let members: Vec<&&Idea> = items.iter().filter(|item| item.status.group() == status).collect();
        if members.is_empty() {
            continue;
        }
        if status != Status::Done {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(format!("## {}", status.title()));
        }
        for item in members {
            lines(ideas, item, 0, &mut out);
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &str, text: &str) -> Note {
        Note { name: name.into(), text: text.into(), ..Default::default() }
    }

    const PLAN_TEXT: &str = "Ship the theme work this week.\n\n## Working\n- [ ] Dark theme · api @theme\n  - keep the old colors\n- [ ] Search · web @3f2a9c1d\n## Has Blockers\n- [ ] Decide the cap\n## Phase 2\n- [ ] Export\n## To Do\n- [ ] Docs\n```\n- [ ] Example\n```\n- [x] ~~Skip~~\n- [x] Read the spec";

    fn migrated() -> (Vec<Note>, Vec<Idea>) {
        let mut notes = vec![
            note("plan", PLAN_TEXT),
            Note {
                color: Some(crate::theme::ItemColor::Teal),
                ..note("theme", "- [x] Read\n- [ ] Test @tests\n> waits for colors")
            },
            Note {
                tab: Some("abcdef12-tests".into()),
                title: "Theme tests".into(),
                ..note("tests", "- [ ] Edge cases")
            },
            Note { tab: Some("77aa".into()), title: "Loose task".into(), ..note("77aa", "") },
            note("user-1", "- [ ] my own list"),
        ];
        let mut ideas = vec![Idea {
            id: "dark".into(),
            note: Some("theme".into()),
            tab: Some("lead".into()),
            ..Default::default()
        }];
        let tabs = ["3f2a9c1d-0000".to_string(), "abcdef12-tests".to_string(), "77aa".to_string()];
        migrate(&mut notes, &mut ideas, &tabs);
        (notes, ideas)
    }

    fn find<'a>(ideas: &'a [Idea], title: &str) -> &'a Idea {
        ideas.iter().find(|idea| idea.title() == title).unwrap_or_else(|| panic!("no idea {title}"))
    }

    #[test]
    fn migration_keeps_every_line() {
        let (notes, ideas) = migrated();
        let kept: Vec<String> = ideas.iter().flat_map(|idea| [idea.title().to_string(), idea.text.clone()]).collect();
        let kept = kept.join("\n");
        for line in PLAN_TEXT.lines().chain(["- [x] Read", "> waits for colors", "- [ ] Edge cases"]) {
            let block = crate::chat_text::block(line);
            let text = match block {
                Block::Heading(title) if Status::parse(title).is_some() => continue,
                Block::Item(_, "○" | "✓", item) => plain(linked(item).0).to_string(),
                Block::Heading(title) => title.to_string(),
                _ => line.trim().to_string(),
            };
            assert!(kept.contains(&text), "lost {line:?}");
        }
        let plan = find(&ideas, "Plan");
        assert_eq!(plan.text, "Ship the theme work this week.");
        let theme = find(&ideas, "Dark theme · api");
        assert_eq!((theme.id.as_str(), theme.tab.as_deref(), theme.status), ("dark", Some("lead"), Status::Working));
        assert_eq!(theme.parent.as_deref(), Some(PLAN));
        assert_eq!(theme.text, "- keep the old colors\n> waits for colors");
        assert_eq!(theme.color, Some(crate::theme::ItemColor::Teal));
        assert_eq!(find(&ideas, "Read").status, Status::Done);
        let tests = find(&ideas, "Test");
        assert_eq!((tests.tab.as_deref(), tests.parent.as_deref()), (Some("abcdef12-tests"), Some("dark")));
        assert_eq!(find(&ideas, "Edge cases").parent.as_deref(), Some(tests.id.as_str()));
        assert_eq!(find(&ideas, "Search · web").tab.as_deref(), Some("3f2a9c1d-0000"));
        assert_eq!(find(&ideas, "Decide the cap").status, Status::Blocked);
        let phase = find(&ideas, "Phase 2");
        assert_eq!(find(&ideas, "Export").parent.as_deref(), Some(phase.id.as_str()));
        assert_eq!(find(&ideas, "Docs").text, "```\n- [ ] Example\n```");
        assert_eq!(find(&ideas, "Skip").status, Status::Dropped);
        assert_eq!(find(&ideas, "Read the spec").status, Status::Done);
        let loose = find(&ideas, "Loose task");
        assert_eq!((loose.tab.as_deref(), loose.parent.as_deref()), (Some("77aa"), Some(PLAN)));
        let names: Vec<&str> = notes.iter().map(|note| note.name.as_str()).collect();
        assert_eq!(names, ["plan", "theme", "user-1"]);
        assert!(notes[0].text.is_empty() && notes[1].text.is_empty());
        assert_eq!(notes[2].text, "- [ ] my own list");
        let (mut again, mut same) = (notes.clone(), ideas.clone());
        migrate(&mut again, &mut same, &[]);
        assert_eq!((again, same), (notes, ideas));
    }

    #[test]
    fn drops_ideas_whose_card_was_removed() {
        let mut notes = vec![note("kept", "")];
        let mut ideas = vec![
            Idea { id: "kept".into(), note: Some("kept".into()), ..Default::default() },
            Idea { id: "gone".into(), note: Some("gone".into()), ..Default::default() },
            Idea { id: "child".into(), parent: Some("gone".into()), ..Default::default() },
        ];
        migrate(&mut notes, &mut ideas, &[]);
        assert_eq!(ideas.iter().map(|idea| idea.id.as_str()).collect::<Vec<_>>(), ["kept"]);
    }

    #[test]
    fn a_projection_migrates_back_to_the_same_work() {
        let (notes, ideas) = migrated();
        let mut shared: Vec<Note> = notes
            .iter()
            .map(|note| match super::super::of_note(&ideas, &note.name) {
                Some(card) => Note { text: project(&ideas, card), ..note.clone() },
                None => note.clone(),
            })
            .collect();
        let mut mirrored = Vec::new();
        let tabs = ["3f2a9c1d-0000".to_string(), "abcdef12-tests".to_string(), "77aa".to_string()];
        migrate(&mut shared, &mut mirrored, &tabs);
        let work = |ideas: &[Idea]| -> Vec<(String, Status, Option<String>)> {
            let mut work: Vec<_> = super::super::work(ideas)
                .iter()
                .map(|idea| (idea.title().to_string(), idea.status, idea.tab.clone()))
                .collect();
            work.sort_by_key(|(_, status, _)| Status::GROUPS.iter().position(|group| *group == status.group()));
            work
        };
        let mut expected = work(&ideas);
        expected[0].2 = None;
        assert_eq!(work(&mirrored), expected);
        assert_eq!(find(&mirrored, "Test").tab.as_deref(), Some("abcdef12-tests"));
    }
}
