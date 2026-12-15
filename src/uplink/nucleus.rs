use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{App, Task};

use super::mirror_id;
use super::protocol::{
    NotePick, NucleusAction, RemoteChange, RemoteCheck, RemoteNote, RemoteNucleus, RemoteReview, Request, Response,
};
use super::wire::Key;
use crate::git::{DiffLine, LineKind};
use crate::ideas::Pick;
use crate::persist::{Check, Hosted, Note, Side};
use crate::store::{self, Store, Workspace};

pub fn share(workspace: &Workspace, store: &Store, cx: &App) -> RemoteNucleus {
    let nucleus = &workspace.nucleus;
    let tab = nucleus
        .tab
        .as_ref()
        .and_then(|id| store.session(id))
        .map(|session| super::remote_tab(store, session.read(cx), &workspace.name, cx));
    RemoteNucleus {
        tab,
        profile: nucleus.profile.clone(),
        starting: nucleus.starting,
        notes: nucleus.notes.iter().map(|note| note_out(note, &nucleus.ideas, store, cx)).collect(),
        hidden: nucleus
            .ideas
            .iter()
            .filter(|idea| idea.hidden)
            .map(|idea| {
                let name = idea.note.clone().unwrap_or_else(|| idea.id.clone());
                let note = idea.parked_note.clone().unwrap_or_else(|| Note { name, ..Default::default() });
                note_out(&note, &nucleus.ideas, store, cx)
            })
            .collect(),
        reviews: store
            .reviews
            .iter()
            .filter(|review| review.workspace == workspace.id)
            .map(|review| review_out(review, store, cx))
            .collect(),
    }
}

fn note_out(note: &Note, ideas: &[crate::ideas::Idea], store: &Store, cx: &App) -> RemoteNote {
    let card = crate::ideas::of_note(ideas, &note.name);
    let session = note.tab.as_ref().and_then(|tab| store.session(tab)).map(|session| session.read(cx));
    let (files, added, removed) = match &note.changes {
        Some(path) => {
            let mut files: Vec<String> = store
                .changed
                .get(path)
                .into_iter()
                .flatten()
                .map(|file| file.strip_prefix(path).unwrap_or(file).to_string_lossy().into_owned())
                .collect();
            files.sort();
            let stat = store.diffstats.get(path).copied().unwrap_or_default();
            (files, stat.added, stat.removed)
        }
        None => (Vec::new(), 0, 0),
    };
    let checks = card
        .map(|card| crate::ideas::family(ideas, card))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|idea| match &idea.check {
            Some(Check::Pending) => Some(RemoteCheck { item: idea.title().to_string(), reason: None }),
            Some(Check::Rejected(..)) => idea
                .rejected()
                .map(|reason| RemoteCheck { item: idea.title().to_string(), reason: Some(reason.to_string()) }),
            None => None,
        })
        .collect();
    let text = match card {
        Some(card) => crate::ideas::project(ideas, card),
        None => note.text.clone(),
    };
    RemoteNote {
        name: note.name.clone(),
        title: match card {
            Some(idea) if note.title.is_empty() && idea.id != crate::ideas::PLAN => idea.title().to_string(),
            _ => note.title.clone(),
        },
        text,
        tab: note.tab.clone(),
        changes: note.changes.as_ref().map(|path| path.to_string_lossy().into_owned()),
        left: note.side == Side::Left,
        pinned: note.pinned,
        color: note.color,
        folded: note.folded,
        groups: note.groups.clone(),
        position: note.position,
        checks,
        latest: session.and_then(crate::nucleus_view::latest),
        decides: session.and_then(crate::nucleus::decides_in).map(|left| left.as_secs()),
        files,
        added,
        removed,
    }
}

fn review_out(review: &crate::review::Review, store: &Store, cx: &App) -> RemoteReview {
    let from = review
        .requester
        .as_ref()
        .and_then(|tab| store.session(tab))
        .map(|session| match session.read(cx).nucleus {
            true => "the nucleus".to_string(),
            false => session.read(cx).display_title(),
        })
        .unwrap_or_default();
    RemoteReview {
        id: review.id,
        project: review.project.to_string_lossy().into_owned(),
        from,
        note: review.note.clone(),
        scope: Some(review.wanted.clone()),
        checks: review.checks.clone(),
        options: review.options.clone(),
        files: review.files.as_ref().map(|files| {
            files
                .iter()
                .map(|change| RemoteChange {
                    path: change.path.clone(),
                    status: change.status.to_string(),
                    staged: change.staged,
                    added: change.added,
                    removed: change.removed,
                })
                .collect()
        }),
    }
}

fn side(left: bool) -> Side {
    if left { Side::Left } else { Side::Right }
}

pub fn act(workspace: &str, action: NucleusAction, cx: &mut App) -> Result<(), String> {
    let id = {
        let store = store::store(cx).read(cx);
        store
            .workspaces
            .iter()
            .find(|item| item.name == workspace && !item.closed && super::workspace_shared(item, cx))
            .map(|item| item.id.clone())
            .ok_or_else(|| "This workspace is not shared.".to_string())?
    };
    let edit =
        |note: &str, cx: &mut App, change: &dyn Fn(&mut Note)| crate::nucleus_view::edit_note(&id, note, cx, change);
    match action {
        NucleusAction::Start { profile } => return crate::nucleus::switch(&id, &profile, cx),
        NucleusAction::Restart { fresh, prompt } => {
            store::store(cx).update(cx, |store, cx| store.restart_nucleus(&id, fresh, prompt, cx))
        }
        NucleusAction::Fold { note, folded } => edit(&note, cx, &|note| note.folded = folded),
        NucleusAction::Group { note, group, folded } => edit(&note, cx, &|note| {
            note.groups.insert(group.clone(), folded);
        }),
        NucleusAction::Color { note, color } => edit(&note, cx, &|note| note.color = color),
        NucleusAction::Title { note, title } => edit(&note, cx, &|note| note.title = title.clone()),
        NucleusAction::Text { note, text } => crate::nucleus_view::edit_text(&id, &note, text, cx),
        NucleusAction::Place { note, position, left } => {
            store::store(cx).update(cx, |store, cx| store.place_note(&id, &note, position, side(left), cx))
        }
        NucleusAction::Dock { note, left } => edit(&note, cx, &|note| {
            note.side = side(left);
            note.pinned = true;
            note.position = None;
        }),
        NucleusAction::Remove { note } => crate::nucleus_view::remove(&id, &note, cx),
        NucleusAction::Pick { note, item, pick } => {
            let pick = match pick {
                NotePick::Check => Pick::Check,
                NotePick::Withdraw => Pick::Withdraw,
                NotePick::Close => Pick::Close,
                NotePick::Reopen => Pick::Reopen,
                NotePick::Unknown => return Err("Unsupported action.".into()),
            };
            pick_item(&id, &note, &item, pick, cx)
        }
        NucleusAction::New { text, position, left } => crate::nucleus::add_note(&id, text, position, side(left), cx),
        NucleusAction::Approve { review, said } => return crate::review::approve(&id, review, said, false, cx),
        NucleusAction::StageAndApprove { review, said } => {
            return crate::review::approve(&id, review, said, true, cx);
        }
        NucleusAction::Decline { review, reason } => return crate::review::decline_with(&id, review, &reason, cx),
        NucleusAction::Unknown => return Err("Unsupported action.".into()),
    }
    Ok(())
}

fn pick_item(workspace: &str, note: &str, item: &str, pick: Pick, cx: &mut App) {
    let found = store::store(cx).read(cx).workspace(workspace).and_then(|state| {
        let ideas = &state.nucleus.ideas;
        let card = crate::ideas::of_note(ideas, note)?;
        let members = crate::ideas::family(ideas, card);
        members.into_iter().skip(1).find(|idea| idea.title() == item).map(|idea| idea.id.clone())
    });
    match found {
        Some(idea) => crate::nucleus_actions::pick_idea_in(workspace, &idea, pick, cx),
        None => crate::note_text::toggle_item(workspace, note, item, matches!(pick, Pick::Check), cx),
    }
}

pub fn apply(remote: &mut Workspace, shared: Option<&RemoteNucleus>, key: &Key) {
    let nucleus = &mut remote.nucleus;
    nucleus.hosted = shared.is_some();
    let Some(shared) = shared else {
        nucleus.shown = false;
        nucleus.tab = None;
        nucleus.notes.clear();
        nucleus.reviews.clear();
        nucleus.tabs = Default::default();
        nucleus.terminal_project = None;
        return;
    };
    nucleus.tab = shared.tab.as_ref().map(|tab| mirror_id(key, &tab.id));
    nucleus.profile = shared.profile.clone();
    nucleus.starting = shared.starting;
    nucleus.notes = shared.notes.iter().chain(&shared.hidden).map(|note| note_in(note, key)).collect();
    nucleus.reviews = shared.reviews.clone();
    nucleus.ideas.clear();
    let tabs: Vec<String> = remote.all_projects().flat_map(|project| project.tabs.clone()).collect();
    let nucleus = &mut remote.nucleus;
    crate::ideas::migrate(&mut nucleus.notes, &mut nucleus.ideas, &tabs);
    let hidden: Vec<&str> = shared.hidden.iter().map(|note| note.name.as_str()).collect();
    for idea in nucleus.ideas.iter_mut().filter(|idea| idea.note.as_deref().is_some_and(|name| hidden.contains(&name)))
    {
        idea.hidden = true;
    }
    nucleus.notes.retain(|note| !hidden.contains(&note.name.as_str()));
}

fn note_in(note: &RemoteNote, key: &Key) -> Note {
    let checks = note
        .checks
        .iter()
        .map(|check| {
            let state = match &check.reason {
                Some(reason) => Check::Rejected(reason.clone(), Instant::now()),
                None => Check::Pending,
            };
            (check.item.clone(), state)
        })
        .collect();
    Note {
        name: note.name.clone(),
        title: note.title.clone(),
        text: note.text.clone(),
        tab: note.tab.as_ref().map(|tab| mirror_id(key, tab)),
        changes: note.changes.as_ref().map(PathBuf::from),
        side: side(note.left),
        pinned: note.pinned,
        color: note.color,
        folded: note.folded,
        groups: note.groups.clone(),
        position: note.position,
        checks,
        automatic: false,
        hosted: Some(Hosted {
            latest: note.latest.clone(),
            decides: note.decides.map(Duration::from_secs),
            files: note.files.clone(),
            added: note.added,
            removed: note.removed,
        }),
    }
}

pub fn note_changes(before: &Note, after: &Note) -> Vec<NucleusAction> {
    let note = || after.name.clone();
    let mut actions = Vec::new();
    if before.title != after.title {
        actions.push(NucleusAction::Title { note: note(), title: after.title.clone() });
    }
    if before.text != after.text {
        actions.push(NucleusAction::Text { note: note(), text: after.text.clone() });
    }
    if before.color != after.color {
        actions.push(NucleusAction::Color { note: note(), color: after.color });
    }
    if before.folded != after.folded {
        actions.push(NucleusAction::Fold { note: note(), folded: after.folded });
    }
    for (group, folded) in &after.groups {
        if before.groups.get(group) != Some(folded) {
            actions.push(NucleusAction::Group { note: note(), group: group.clone(), folded: *folded });
        }
    }
    let left = after.side == Side::Left;
    match after.position {
        Some(position) if before.position != after.position || before.side != after.side => {
            actions.push(NucleusAction::Place { note: note(), position, left })
        }
        None if before.position.is_some() || before.side != after.side => {
            actions.push(NucleusAction::Dock { note: note(), left })
        }
        _ => {}
    }
    actions
}

pub(crate) fn file(key: Key, project: &Path, path: &str, cx: &mut App) -> Task<crate::nucleus_view::FileContent> {
    use crate::nucleus_view::FileContent;

    let unreadable = FileContent::Message("could not read file");
    if crate::editor::is_image(Path::new(path)) {
        let fetched = super::files::download_image(key, project, path, cx);
        return cx
            .background_executor()
            .spawn(async move { fetched.await.map(crate::nucleus_view::preview).unwrap_or(unreadable) });
    }

    let Some(uplink) = super::uplink(cx) else { return Task::ready(unreadable) };
    let request = Request::File { project: project.to_string_lossy().into_owned(), path: path.to_string() };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
    cx.background_executor().spawn(async move {
        match answered.await {
            Ok(Response::File { binary: true, .. }) => FileContent::Message("binary preview unavailable"),
            Ok(Response::File { truncated: true, .. }) => FileContent::Message("file is too large to preview"),
            Ok(Response::File { text, .. }) => FileContent::Lines(crate::git::text_lines(&text)),
            _ => unreadable,
        }
    })
}

pub fn diff(key: Key, project: &Path, file: &str, cx: &mut App) -> Task<Option<Vec<DiffLine>>> {
    let Some(uplink) = super::uplink(cx) else { return Task::ready(None) };
    let (project, path) = (project.to_string_lossy().into_owned(), file.to_string());
    let request = Request::Diff { project: project.clone(), path: path.clone(), commit: None };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, request));
    cx.spawn(async move |cx| {
        let Ok(Response::Diff { lines }) = answered.await else {
            let whole = cx.update(|cx| uplink.update(cx, |uplink, _| uplink.ask(key, Request::File { project, path })));
            let Ok(Response::File { text, binary: false, .. }) = whole.await else { return None };
            return Some(crate::git::text_lines(&text));
        };
        Some(
            lines
                .into_iter()
                .map(|line| DiffLine {
                    kind: match line.kind {
                        super::protocol::LineKind::Added => LineKind::Added,
                        super::protocol::LineKind::Removed => LineKind::Removed,
                        super::protocol::LineKind::Context => LineKind::Context,
                    },
                    text: line.text,
                    old: line.old,
                    new: line.new,
                })
                .collect(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_only_what_the_user_changed_on_a_note() {
        let before = Note { name: "plan".into(), text: "- [ ] a".into(), ..Default::default() };
        let mut after = before.clone();
        after.folded = true;
        after.groups.insert("Done".into(), false);
        assert_eq!(
            note_changes(&before, &after),
            vec![
                NucleusAction::Fold { note: "plan".into(), folded: true },
                NucleusAction::Group { note: "plan".into(), group: "Done".into(), folded: false },
            ]
        );
        let placed = Note { position: Some([10.0, 20.0]), side: Side::Left, ..before.clone() };
        assert_eq!(
            note_changes(&before, &placed),
            vec![NucleusAction::Place { note: "plan".into(), position: [10.0, 20.0], left: true }]
        );
        assert_eq!(
            note_changes(&placed, &Note { position: None, side: Side::Right, ..placed.clone() }),
            vec![NucleusAction::Dock { note: "plan".into(), left: false }]
        );
        assert!(note_changes(&before, &before).is_empty());
    }

    #[test]
    fn mirrors_notes_with_the_tabs_of_this_device() {
        let key = [3; 32];
        let note = RemoteNote {
            name: "3f2a9c1d".into(),
            tab: Some("3f2a9c1d-aaaa".into()),
            checks: vec![
                RemoteCheck { item: "ship".into(), reason: None },
                RemoteCheck { item: "docs".into(), reason: Some("not yet".into()) },
            ],
            decides: Some(90),
            ..Default::default()
        };
        let mirrored = note_in(&note, &key);
        assert_eq!(mirrored.tab, Some(mirror_id(&key, "3f2a9c1d-aaaa")));
        assert_eq!(mirrored.checks.get("ship"), Some(&Check::Pending));
        assert!(matches!(mirrored.checks.get("docs"), Some(Check::Rejected(reason, _)) if reason == "not yet"));
        assert_eq!(mirrored.hosted.and_then(|hosted| hosted.decides), Some(Duration::from_secs(90)));
        let notes = vec![note_in(&note, &key)];
        assert!(crate::note_text::target(&notes, "3f2a9c1d").is_some());
    }

    #[test]
    fn mirrors_hidden_tasks_without_showing_their_cards() {
        use crate::ideas::{Idea, sync_notes};
        let mut notes = Vec::new();
        let mut ideas = Vec::new();
        crate::ideas::ensure_plan(&mut notes, &mut ideas);
        let work = Idea {
            id: "work".into(),
            title: "Build login".into(),
            parent: Some("plan".into()),
            tab: Some("agent".into()),
            ..Default::default()
        };
        ideas.push(work);
        sync_notes(&mut notes, &mut ideas);
        crate::ideas::hide(&mut notes, &mut ideas, "work");
        let out = |name: &str, ideas: &[Idea]| {
            let card = crate::ideas::of_note(ideas, name).unwrap();
            RemoteNote { name: name.into(), text: crate::ideas::project(ideas, card), ..Default::default() }
        };
        let shared =
            RemoteNucleus { notes: vec![out("plan", &ideas)], hidden: vec![out("work", &ideas)], ..Default::default() };
        let mut remote = Workspace::new("Remote");
        apply(&mut remote, Some(&shared), &[1; 32]);
        let found = remote.nucleus.ideas.iter().find(|idea| idea.title() == "Build login").unwrap();
        assert!(found.hidden);
        assert!(crate::ideas::card_shown(&remote.nucleus.notes, &remote.nucleus.ideas[0]));
        assert!(!crate::ideas::card_shown(&remote.nucleus.notes, found));
        let old = RemoteNucleus { notes: shared.notes.clone(), ..Default::default() };
        apply(&mut remote, Some(&old), &[1; 32]);
        assert!(remote.nucleus.ideas.iter().all(|idea| !idea.hidden));
        let wire = serde_json::to_string(&old).unwrap();
        let without: serde_json::Value = {
            let mut value: serde_json::Value = serde_json::from_str(&wire).unwrap();
            value.as_object_mut().unwrap().remove("hidden");
            value
        };
        let read: RemoteNucleus = serde_json::from_value(without).unwrap();
        assert!(read.hidden.is_empty());
    }

    #[test]
    fn older_peers_group_moved_out_work_under_the_old_heading_as_todo() {
        let text = "- [ ] Active\n\n## Postponed\n\n- [ ] Waiting task";
        let shared = RemoteNucleus {
            notes: vec![RemoteNote { name: "plan".into(), text: text.into(), ..Default::default() }],
            ..Default::default()
        };
        let mut remote = Workspace::new("Remote");
        apply(&mut remote, Some(&shared), &[1; 32]);
        let task = remote.nucleus.ideas.iter().find(|idea| idea.title() == "Waiting task").unwrap();
        assert_eq!(task.status, crate::ideas::Status::Todo);
        assert!(task.status.open());
    }
}
