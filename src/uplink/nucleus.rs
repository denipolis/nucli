use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, Task};

use super::mirror_id;
use super::protocol::{
    Deed, NotePick, NucleusAction, RemoteChange, RemoteCheck, RemoteIdea, RemoteNote, RemoteNucleus, RemoteReview,
};
use super::sharing::withheld;
use super::wire::Key;
use crate::ideas::{Actor, Event, Idea, Pick};
use crate::persist::{Check, Hosted, Note, Side};
use crate::store::{self, Store, Workspace};

fn place(tab: Option<&String>, workspace: &Workspace, cx: &App) -> Option<PathBuf> {
    match workspace.project_of(tab?) {
        Some(project) if !project.is_scratch() => Some(project.path.clone()),
        _ => store::store(cx).read(cx).session(tab?)?.read(cx).remote.as_ref().map(|remote| remote.home()),
    }
}

fn withheld_idea(idea: &Idea, workspace: &Workspace, cx: &App) -> bool {
    let project = place(idea.tab.as_ref(), workspace, cx).or_else(|| idea.project.clone());
    project.is_some_and(|project| withheld(&project, cx))
}

fn withheld_note(note: &Note, workspace: &Workspace, cx: &App) -> bool {
    let card = crate::ideas::of_note(&workspace.nucleus.ideas, &note.name);
    card.is_some_and(|idea| withheld_idea(idea, workspace, cx))
        || note.changes.as_ref().is_some_and(|project| withheld(project, cx))
        || place(note.tab.as_ref(), workspace, cx).is_some_and(|project| withheld(&project, cx))
}

pub fn withheld_task(workspace: &Workspace, idea: &str, cx: &App) -> bool {
    let idea = workspace.nucleus.ideas.iter().find(|known| known.id == idea);
    idea.is_some_and(|idea| withheld_idea(idea, workspace, cx))
}

fn open_ideas(workspace: &Workspace, cx: &App) -> Vec<Idea> {
    let ideas = &workspace.nucleus.ideas;
    let hidden: Vec<&str> =
        ideas.iter().filter(|idea| withheld_idea(idea, workspace, cx)).map(|idea| idea.id.as_str()).collect();
    let mut open: Vec<Idea> = ideas.iter().filter(|idea| !hidden.contains(&idea.id.as_str())).cloned().collect();
    if hidden.is_empty() {
        return open;
    }
    for idea in &mut open {
        let above = ideas.iter().find(|known| known.id == idea.id).into_iter();
        let above = above.flat_map(|known| crate::ideas::ancestors(ideas, known));
        idea.parent = above.map(|known| &known.id).find(|id| !hidden.contains(&id.as_str())).cloned();
        idea.log.retain(|entry| match &entry.event {
            Event::Child { idea, .. } => !hidden.contains(&idea.as_str()),
            Event::Message { to: Actor::Tab(tab), .. } => {
                !place(Some(tab), workspace, cx).is_some_and(|project| withheld(&project, cx))
            }
            _ => true,
        });
    }
    open
}

pub fn share(workspace: &Workspace, store: &Store, cx: &App) -> RemoteNucleus {
    let nucleus = &workspace.nucleus;
    let ideas = open_ideas(workspace, cx);
    let tab = nucleus
        .tab
        .as_ref()
        .and_then(|id| store.session(id))
        .map(|session| super::remote_tab(store, session.read(cx), &super::shared_name(store, &workspace.id), cx));
    RemoteNucleus {
        tab,
        profile: nucleus.profile.as_deref().map(|id| crate::settings::get(cx).agent_name(id).into()),
        starting: nucleus.starting,
        off: crate::nucleus::is_off(workspace, cx),
        ideas: Some(ideas.iter().map(idea_out).collect()),
        notes: nucleus
            .notes
            .iter()
            .filter(|note| !withheld_note(note, workspace, cx))
            .map(|note| note_out(note, &ideas, workspace, store, cx))
            .collect(),
        hidden: ideas
            .iter()
            .filter(|idea| idea.hidden)
            .map(|idea| {
                let name = idea.note.clone().unwrap_or_else(|| idea.id.clone());
                let note = idea.parked_note.clone().unwrap_or_else(|| Note { name, ..Default::default() });
                note_out(&note, &ideas, workspace, store, cx)
            })
            .collect(),
        reviews: store
            .reviews
            .iter()
            .filter(|review| review.workspace == workspace.id && !withheld(&review.project, cx))
            .map(|review| review_out(review, store, cx))
            .collect(),
    }
}

fn name_tabs(log: &mut [crate::ideas::Entry], name: impl Fn(&str) -> String) {
    let actor = |actor: &mut Actor| {
        if let Actor::Tab(tab) = actor {
            *tab = name(tab);
        }
    };
    for entry in log {
        actor(&mut entry.by);
        match &mut entry.event {
            Event::Message { to, .. } => actor(to),
            Event::Child { tab, .. } => *tab = name(tab),
            _ => {}
        }
    }
}

fn idea_out(idea: &Idea) -> RemoteIdea {
    let mut log = idea.log.clone();
    name_tabs(&mut log, |tab| super::plain_id(tab).to_string());
    let check = match &idea.check {
        Some(Check::Pending) => Some(RemoteCheck { item: idea.title().to_string(), reason: None }),
        _ => idea
            .rejected()
            .map(|reason| RemoteCheck { item: idea.title().to_string(), reason: Some(reason.to_string()) }),
    };
    RemoteIdea {
        id: idea.id.clone(),
        title: idea.title.clone(),
        text: idea.text.clone(),
        summary: idea.summary.clone(),
        tab: idea.tab.as_deref().map(|tab| super::plain_id(tab).to_string()),
        status: idea.status,
        color: idea.color,
        note: idea.note.clone(),
        hidden: idea.hidden,
        parked: idea.parked,
        parent: idea.parent.clone(),
        log,
        check,
        same: false,
    }
}

pub(crate) fn idea_in(idea: &RemoteIdea, key: &Key) -> Idea {
    let mut log = idea.log.clone();
    name_tabs(&mut log, |tab| mirror_id(key, tab));
    Idea {
        id: idea.id.clone(),
        title: idea.title.clone(),
        text: idea.text.clone(),
        summary: idea.summary.clone(),
        tab: idea.tab.as_ref().map(|tab| mirror_id(key, tab)),
        status: idea.status,
        color: idea.color,
        note: idea.note.clone(),
        hidden: idea.hidden,
        parked: idea.parked,
        parent: idea.parent.clone(),
        log,
        check: idea.check.as_ref().map(|check| match &check.reason {
            Some(reason) => Check::Rejected(reason.clone(), Instant::now()),
            None => Check::Pending,
        }),
        ..Default::default()
    }
}

fn note_out(note: &Note, ideas: &[Idea], workspace: &Workspace, store: &Store, cx: &App) -> RemoteNote {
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
        tab: note.tab.as_deref().map(|tab| super::plain_id(tab).to_string()),
        changes: note.changes.as_ref().map(|path| path.to_string_lossy().into_owned()),
        left: note.side == Side::Left,
        pinned: note.pinned,
        color: note.color,
        folded: note.folded,
        groups: note.groups.clone(),
        position: note.position,
        checks,
        latest: session.and_then(crate::nucleus_view::latest),
        decides: session
            .and_then(|session| crate::nucleus::decides_in(session, &workspace.id, cx))
            .map(|left| left.as_secs()),
        files,
        added,
        removed,
        same: false,
    }
}

fn review_out(review: &crate::review::Review, store: &Store, cx: &App) -> RemoteReview {
    let from = crate::review::requester(review, store, cx);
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

fn beyond(action: &NucleusAction, workspace: &Workspace, store: &Store, cx: &App) -> bool {
    let nucleus = &workspace.nucleus;
    match action {
        NucleusAction::Approve { review, .. }
        | NucleusAction::StageAndApprove { review, .. }
        | NucleusAction::Decline { review, .. } => {
            let review = store.reviews.iter().find(|known| known.id == *review && known.workspace == workspace.id);
            review.is_some_and(|review| withheld(&review.project, cx))
        }
        NucleusAction::Finish { idea } | NucleusAction::IdeaEvent { idea, .. } => withheld_task(workspace, idea, cx),
        NucleusAction::Fold { note, .. }
        | NucleusAction::Group { note, .. }
        | NucleusAction::Color { note, .. }
        | NucleusAction::Title { note, .. }
        | NucleusAction::Text { note, .. }
        | NucleusAction::Place { note, .. }
        | NucleusAction::Dock { note, .. }
        | NucleusAction::Remove { note } => hidden_note(nucleus, note, workspace, cx),
        NucleusAction::Pick { note, item, .. } => {
            let card = crate::ideas::of_note(&nucleus.ideas, note);
            let members = card.map(|card| crate::ideas::family(&nucleus.ideas, card)).unwrap_or_default();
            let picked = members.into_iter().skip(1).find(|idea| idea.title() == item);
            hidden_note(nucleus, note, workspace, cx) || picked.is_some_and(|idea| withheld_idea(idea, workspace, cx))
        }
        NucleusAction::TurnOn { .. }
        | NucleusAction::Start { .. }
        | NucleusAction::Board { .. }
        | NucleusAction::Restart { .. }
        | NucleusAction::New { .. }
        | NucleusAction::Unknown => false,
    }
}

fn hidden_note(nucleus: &crate::nucleus::Nucleus, name: &str, workspace: &Workspace, cx: &App) -> bool {
    let note = nucleus.notes.iter().find(|note| note.name == name);
    note.is_some_and(|note| withheld_note(note, workspace, cx))
        || crate::ideas::of_note(&nucleus.ideas, name).is_some_and(|idea| withheld_idea(idea, workspace, cx))
}

fn open_here<'a>(workspace: &str, store: &'a Store, cx: &App) -> Result<&'a Workspace, String> {
    let shown = |item: &&Workspace| !item.closed && super::workspace_shared(item, cx);
    super::named(store, workspace).filter(shown).ok_or_else(|| "This workspace is not shared.".to_string())
}

fn allowed(workspace: &str, mut deed: Deed, cx: &App) -> Result<(String, Deed), String> {
    let store = store::store(cx).read(cx);
    let state = open_here(workspace, store, cx)?;
    let idea = match &deed {
        Deed::Add { card: idea, .. }
        | Deed::Move { idea, .. }
        | Deed::Remove { idea }
        | Deed::Card { idea, .. }
        | Deed::Assign { idea, .. }
        | Deed::Start { idea, .. } => Some(idea),
        _ => None,
    };
    if idea.is_some_and(|idea| withheld_task(state, idea, cx)) {
        return Err("This belongs to a project that is not shared.".into());
    }
    if deed.tab().is_some_and(|tab| !super::shared(tab, cx)) {
        return Err("This tab is not shared.".into());
    }
    if let Deed::Close { tab } | Deed::Land { tab } = &deed
        && store.nucleus_of(tab).is_some()
    {
        return Err("A Nucleus is not closed from its Board.".into());
    }
    if let Deed::Start { project, .. } = &mut deed {
        let mut shared = state.projects.iter().filter(|project| super::project_shared(&project.path, cx));
        let found = shared.find(|known| super::project_key(&known.path) == *project).ok_or(super::sharing::GONE)?;
        *project = found.path.to_string_lossy().into_owned();
    }
    Ok((state.id.clone(), deed))
}

pub fn deed(workspace: &str, deed: Deed, cx: &mut App) -> Task<Result<(), String>> {
    match allowed(workspace, deed, cx) {
        Ok((id, deed)) => crate::nucleus_actions::perform(&id, deed, cx),
        Err(reason) => Task::ready(Err(reason)),
    }
}

pub fn act(workspace: &str, action: NucleusAction, cx: &mut App) -> Result<(), String> {
    let id = {
        let store = store::store(cx).read(cx);
        let state = open_here(workspace, store, cx)?;
        if beyond(&action, state, store, cx) {
            return Err("This belongs to a project that is not shared.".into());
        }
        state.id.clone()
    };
    let edit =
        |note: &str, cx: &mut App, change: &dyn Fn(&mut Note)| crate::nucleus_view::edit_note(&id, note, cx, change);
    let off =
        |cx: &App| store::store(cx).read(cx).workspace(&id).is_some_and(|state| crate::nucleus::is_off(state, cx));
    match action {
        NucleusAction::TurnOn { on } => return crate::nucleus::turn_on(&id, on, cx),
        NucleusAction::Start { .. } | NucleusAction::Restart { .. } if off(cx) => {
            return Err("Its Nucleus is turned off. Turn it on first.".into());
        }
        NucleusAction::Start { profile } => return crate::nucleus::switch(&id, &profile, cx),
        NucleusAction::Restart { fresh: false, prompt: Some(text) } => {
            if !store::store(cx).update(cx, |store, cx| store.wake_nucleus(&id, text, cx)) {
                return Err("Choose an agent for its Nucleus first.".into());
            }
        }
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
        NucleusAction::Finish { idea } => return finish(&id, &idea, cx),
        NucleusAction::IdeaEvent { idea, event } => {
            if !matches!(event, Event::Done { .. } | Event::Unblocked { .. } | Event::Answer { .. }) {
                return Err("Unsupported idea action.".into());
            }
            crate::ideas::record_in(&id, &idea, Actor::User, event, cx)?;
        }
        NucleusAction::New { text, position, left } => crate::nucleus::add_note(&id, text, position, side(left), cx),
        NucleusAction::Approve { review, said } => return crate::review::approve(&id, review, said, false, cx),
        NucleusAction::StageAndApprove { review, said } => {
            return crate::review::approve(&id, review, said, true, cx);
        }
        NucleusAction::Decline { review, reason } => return crate::review::decline_with(&id, review, &reason, cx),
        NucleusAction::Board { .. } | NucleusAction::Unknown => return Err("Unsupported action.".into()),
    }
    Ok(())
}

fn finish(workspace: &str, idea: &str, cx: &mut App) -> Result<(), String> {
    let store = store::store(cx).read(cx);
    let state = store.workspace(workspace).ok_or("The workspace is closed.")?;
    let idea = state.nucleus.ideas.iter().find(|known| known.id == idea).cloned().ok_or("The idea is gone.")?;
    let branch = idea
        .tab
        .as_deref()
        .and_then(|tab| store.session(tab))
        .is_some_and(|session| session.read(cx).own_branch().is_some());
    if branch {
        return Err("Its branch has not landed.".into());
    }
    crate::nucleus_actions::move_item(workspace, &idea, crate::ideas::Status::Done, cx);
    Ok(())
}

fn pick_item(workspace: &str, note: &str, item: &str, pick: Pick, cx: &mut App) {
    let found = store::store(cx).read(cx).workspace(workspace).and_then(|state| {
        let ideas = &state.nucleus.ideas;
        let card = crate::ideas::of_note(ideas, note)?;
        let members = crate::ideas::family(ideas, card);
        let named = |idea: &&crate::ideas::Idea| idea.title() == item;
        members.into_iter().skip(1).find(named).or(Some(card).filter(named)).map(|idea| idea.id.clone())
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
    nucleus.off = shared.off;
    nucleus.notes = shared.notes.iter().chain(&shared.hidden).map(|note| note_in(note, key)).collect();
    nucleus.reviews = shared.reviews.clone();
    nucleus.ideas.clear();
    let tabs: Vec<String> = remote.all_projects().flat_map(|project| project.tabs.clone()).collect();
    let nucleus = &mut remote.nucleus;
    if let Some(ideas) = &shared.ideas {
        nucleus.ideas = ideas.iter().map(|idea| idea_in(idea, key)).collect();
        for note in &mut nucleus.notes {
            if nucleus.ideas.iter().any(|idea| idea.note.as_ref() == Some(&note.name)) {
                note.text.clear();
                note.checks.clear();
            }
        }
    } else {
        crate::ideas::migrate(&mut nucleus.notes, &mut nucleus.ideas, &tabs);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_ideas_keep_details_and_mirror_their_agents() {
        use crate::ideas::{Actor, Entry, Event, Idea};
        let key = [7; 32];
        let idea = Idea {
            id: "sample".into(),
            text: "Full task description.".into(),
            summary: "Review sample".into(),
            tab: Some("worker".into()),
            log: vec![Entry {
                at: 1,
                time: 0,
                by: Actor::Tab("worker".into()),
                event: Event::Result { text: "Full result with evidence.".into(), summary: "Ready".into() },
            }],
            ..Default::default()
        };
        let shared = RemoteNucleus { ideas: Some(vec![idea_out(&idea)]), ..Default::default() };
        let shared: RemoteNucleus = serde_json::from_str(&serde_json::to_string(&shared).unwrap()).unwrap();
        let remote = idea_in(&shared.ideas.unwrap()[0], &key);
        assert_eq!(remote.text, idea.text);
        assert_eq!(remote.summary, idea.summary);
        assert_eq!(remote.tab.as_deref(), Some(mirror_id(&key, "worker").as_str()));
        assert_eq!(remote.log[0].by, Actor::Tab(mirror_id(&key, "worker")));
        assert_eq!(remote.log[0].event, idea.log[0].event);
    }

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
