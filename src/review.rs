use gpui::prelude::FluentBuilder;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use nucli_core::notice::Event;

use crate::backend::{Backend, Query};
use crate::git::{Change, Status};
use crate::menu::{self, Item};
use crate::motion::{Pose, Trail};
use crate::nucleus_menu::NucleusMenu;
use crate::palette::{self, Palette};
use crate::store::{self, Store};
use crate::uplink::protocol::{Action, NucleusAction};
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub struct Review {
    pub id: u64,
    pub workspace: String,
    pub project: PathBuf,
    pub requester: Option<String>,
    pub note: String,
    pub checks: Vec<String>,
    pub options: Vec<String>,
    pub wanted: Vec<String>,
    pub files: Option<Vec<Change>>,
}

pub fn changes(dir: &Path, wanted: &[String]) -> Vec<Change> {
    merge(crate::git::status(dir), wanted)
}

fn merge(status: Option<Status>, wanted: &[String]) -> Vec<Change> {
    let mut merged: Vec<Change> = Vec::new();
    for change in status.map(|status| status.changes).unwrap_or_default() {
        if !wanted.is_empty()
            && !wanted.iter().any(|path| change.path == *path || change.path.starts_with(&format!("{path}/")))
        {
            continue;
        }
        match merged.iter_mut().find(|known| known.path == change.path) {
            Some(known) => {
                known.added += change.added;
                known.removed += change.removed;
            }
            None => merged.push(change),
        }
    }
    merged
}

fn replace(reviews: &mut Vec<Review>, review: Review) {
    reviews.retain(|open| open.project != review.project);
    reviews.push(review);
}

fn take(reviews: &mut Vec<Review>, workspace: &str, id: u64, needs_files: bool) -> Result<Review, String> {
    let index = reviews
        .iter()
        .position(|review| review.id == id && review.workspace == workspace)
        .ok_or("This review is no longer open.")?;
    if needs_files && reviews[index].files.is_none() {
        return Err("The review is still reading changes.".into());
    }
    Ok(reviews.remove(index))
}

fn set_files(reviews: &mut [Review], id: u64, files: Vec<Change>) -> bool {
    let Some(review) = reviews.iter_mut().find(|review| review.id == id) else { return false };
    review.files = Some(files);
    true
}

impl Store {
    pub fn request_review(&mut self, mut review: Review, cx: &mut Context<Self>) -> u64 {
        self.next_review += 1;
        let id = self.next_review;
        review.id = id;
        let (project, requester, note) = (review.project.clone(), review.requester.clone(), review.note.clone());
        replace(&mut self.reviews, review);
        self.refresh_reviews(&[project], cx);
        if let Some(requester) = requester {
            self.mark_attention(&requester, Some(Event::Review), format!("Review: {note}"), cx);
        }
        cx.notify();
        id
    }

    pub fn refresh_reviews(&mut self, projects: &[PathBuf], cx: &mut Context<Self>) {
        for review in self.reviews.iter().filter(|review| projects.contains(&review.project)) {
            let (id, dir, wanted) = (review.id, review.project.clone(), review.wanted.clone());
            let revision = self.revision(&dir);
            let root = dir.clone();
            let away = Backend::within(self, &review.workspace, &dir);
            let away = away.is_remote().then(|| away.ask::<Option<Status>>(Query::Status, cx));
            cx.spawn(async move |this, cx| {
                let files = match away {
                    Some(status) => merge(status.await.flatten(), &wanted),
                    None => cx.background_executor().spawn(async move { changes(&dir, &wanted) }).await,
                };
                let _ = this.update(cx, |store, cx| {
                    if store.revision(&root) == revision && set_files(&mut store.reviews, id, files) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn answer_review(&mut self, review: Review, text: String, cx: &mut Context<Self>) {
        let id = review.id;
        let line = format!("[nucli] review {id} {text}");
        let workspace = self.workspace(&review.workspace);
        let nucleus = workspace.and_then(|workspace| workspace.nucleus.tab.clone());
        let nucleus = nucleus.as_ref();
        let project = workspace.and_then(|workspace| workspace.project(&review.project));
        let project = project.map(|project| project.display_name()).unwrap_or_default();
        let for_nucleus = format!("{line}{}", crate::nucleus::skills::hint(crate::nucleus::skills::REVIEW));
        let sent = if nucleus == review.requester.as_ref() { for_nucleus.clone() } else { line.clone() };
        if let Some(tab) = &review.requester {
            self.push_line(tab, sent, cx);
        }
        if nucleus != review.requester.as_ref() {
            let requester = review.requester.as_deref().map(crate::control::short).unwrap_or("user");
            self.tell_nucleus(
                &review.workspace,
                format!("{for_nucleus}\nProject: {project} · Requested by: {requester}\nReview note: {}", review.note),
                cx,
            );
        }
        cx.notify();
    }
}

pub fn requester(review: &Review, store: &Store, cx: &App) -> String {
    let Some(tab) = review.requester.as_deref() else { return String::new() };
    let session = store.session(tab).map(|session| match session.read(cx).nucleus {
        true => "the nucleus".to_string(),
        false => session.read(cx).display_title(),
    });
    session.unwrap_or_default()
}

fn approved(staged: Option<(usize, Result<(), String>)>, said: &str) -> String {
    let text = match staged {
        None => "approved by the user without staging.".into(),
        Some((count, Ok(()))) => format!("approved by the user: {count} files staged."),
        Some((_, Err(error))) => {
            format!("approved by the user, but staging failed: {}.", error.trim().trim_end_matches('.'))
        }
    };
    match said.trim() {
        "" => text,
        said => format!("{text} {said}"),
    }
}

fn approval(review: &Review, stage: bool, said: &str) -> String {
    let staged = stage.then(|| {
        let paths: Vec<String> = review.files.iter().flatten().map(|change| change.path.clone()).collect();
        (paths.len(), crate::git::stage(&review.project, &paths))
    });
    approved(staged, said)
}

fn feedback(reason: &str) -> Result<String, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Describe what needs to change.".into());
    }
    Ok(format!("declined by the user: {reason}"))
}

#[derive(Clone)]
struct Shown {
    id: u64,
    project: PathBuf,
    from: String,
    note: String,
    scope: Option<Vec<String>>,
    checks: Vec<String>,
    options: Vec<String>,
    files: Option<Vec<Change>>,
}

fn hosted(view: &WorkspaceView, cx: &App) -> bool {
    view.state(cx).is_some_and(|state| state.host.is_some())
}

fn shown(view: &WorkspaceView, cx: &App) -> Vec<Shown> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    if state.host.is_some() {
        return state
            .nucleus
            .reviews
            .iter()
            .map(|review| Shown {
                id: review.id,
                project: PathBuf::from(&review.project),
                from: review.from.clone(),
                note: review.note.clone(),
                scope: review.scope.clone(),
                checks: review.checks.clone(),
                options: review.options.clone(),
                files: review.files.as_ref().map(|files| {
                    files
                        .iter()
                        .map(|change| Change {
                            path: change.path.clone(),
                            status: change.status.chars().next().unwrap_or('M'),
                            staged: change.staged,
                            added: change.added,
                            removed: change.removed,
                        })
                        .collect()
                }),
            })
            .collect();
    }
    let store = view.store(cx);
    store
        .reviews
        .iter()
        .filter(|review| review.workspace == view.workspace)
        .map(|review| Shown {
            id: review.id,
            project: review.project.clone(),
            from: requester(review, store, cx),
            note: review.note.clone(),
            scope: Some(review.wanted.clone()),
            checks: review.checks.clone(),
            options: review.options.clone(),
            files: review.files.clone(),
        })
        .collect()
}

pub fn count(view: &WorkspaceView, cx: &App) -> usize {
    shown(view, cx).len()
}

pub struct Dialog {
    project: PathBuf,
    id: u64,
    approving: bool,
}

pub fn current_id(view: &WorkspaceView, project: &Path, cx: &App) -> Option<u64> {
    let state = view.state(cx)?;
    if state.host.is_some() {
        return state
            .nucleus
            .reviews
            .iter()
            .find(|review| Path::new(&review.project) == project)
            .map(|review| review.id);
    }
    view.store(cx)
        .reviews
        .iter()
        .find(|review| review.workspace == view.workspace && review.project == project)
        .map(|review| review.id)
}

pub(crate) fn for_agent(view: &WorkspaceView, state: &crate::store::Workspace, tab: &str, cx: &App) -> Option<u64> {
    let project = state.project_of(tab);
    if state.host.is_some() {
        return current_id(view, &project?.path, cx);
    }
    view.store(cx)
        .reviews
        .iter()
        .find(|review| {
            review.workspace == state.id
                && (review.requester.as_deref() == Some(tab)
                    || ((review.requester.is_none() || review.requester == state.nucleus.tab)
                        && project.is_some_and(|project| project.path == review.project)))
        })
        .map(|review| review.id)
}

pub fn sync(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(dialog) = view.review_dialog.take().filter(|_| view.palette.is_some()) else { return };
    match current_id(view, &dialog.project, cx) {
        Some(id) if id == dialog.id => view.review_dialog = Some(dialog),
        latest => {
            view.dismiss_palette(window, cx);
            if let Some(id) = latest {
                if dialog.approving {
                    approve_dialog(view, id, window, cx);
                } else {
                    decline(view, id, window, cx);
                }
            }
        }
    }
}

pub(crate) fn approve_dialog(view: &mut WorkspaceView, id: u64, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::nucleus::watch_only(view, cx) {
        return;
    }
    let Some(review) = shown(view, cx).into_iter().find(|review| review.id == id) else { return };
    let project = review.project.clone();
    let choose = move |stage, view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
        if current_id(view, &project, cx) == Some(id) {
            next_action(view, id, stage, window, cx);
        }
    };
    let mut items = Vec::new();
    if review.scope.is_some() {
        let choose = choose.clone();
        items.push(palette::Item::new("Approve without staging", move |view, window, cx| {
            choose(false, view, window, cx);
        }));
    }
    items.push(palette::Item::new("Stage review files and approve", move |view, window, cx| {
        choose(true, view, window, cx);
    }));
    let palette = cx.new(|cx| Palette::new("Approve review", "Choose how to approve", items, 0, cx));
    view.show_palette(palette, window, cx);
    view.review_dialog = Some(Dialog { project: review.project, id, approving: true });
}

fn next_action(view: &mut WorkspaceView, id: u64, stage: bool, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(review) = shown(view, cx).into_iter().find(|review| review.id == id) else { return };
    let project = review.project.clone();
    let explicit_staging = stage && review.scope.is_some();
    let finish = move |said: String, view: &mut WorkspaceView, _: &mut Window, cx: &mut Context<WorkspaceView>| {
        if current_id(view, &project, cx) != Some(id) {
            return;
        }
        match hosted(view, cx) {
            true => {
                let action = match explicit_staging {
                    true => NucleusAction::StageAndApprove { review: id, said },
                    false => NucleusAction::Approve { review: id, said },
                };
                crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
            }
            false => {
                if let Err(error) = approve(&view.workspace, id, said, stage, cx) {
                    crate::actions::alert(&view.workspace, "Review decision", error, cx);
                }
            }
        }
    };
    let theme = view.theme(cx);
    let confirm = finish.clone();
    let first = palette::Item::new("Confirm without a next action", move |view, window, cx| {
        confirm(view.prompt_text.trim().to_string(), view, window, cx)
    })
    .glyph(icons::CHECK, Some(theme.green));
    let options = review.options.into_iter().map(|option| {
        let finish = finish.clone();
        palette::Item::new(option.clone(), move |view, window, cx| finish(option.clone(), view, window, cx))
            .glyph(icons::REPLY, None)
    });
    let items: Vec<palette::Item> = std::iter::once(first).chain(options).collect();
    view.prompt_text.clear();
    let title = if stage { "Stage and approve · next action" } else { "Approve without staging · next action" };
    let palette = cx.new(|cx| {
        let mut palette = Palette::new(title, "Type a custom next action", items, 0, cx);
        palette.set_prompt(cx);
        palette.choices = palette::Choices::Immediate;
        palette
    });
    view.show_palette(palette, window, cx);
    view.review_dialog = Some(Dialog { project: review.project, id, approving: true });
}

pub fn approve(workspace: &str, id: u64, said: String, stage: bool, cx: &mut App) -> Result<(), String> {
    let store = store::store(cx);
    let review = store.update(cx, |store, cx| {
        let review = take(&mut store.reviews, workspace, id, stage)?;
        cx.notify();
        Ok::<_, String>(review)
    })?;
    if !stage {
        let text = approval(&review, false, &said);
        store.update(cx, |store, cx| store.answer_review(review, text, cx));
        return Ok(());
    }
    let away = Backend::of(workspace, &review.project, cx);
    if away.is_remote() {
        let paths: Vec<String> = review.files.iter().flatten().map(|change| change.path.clone()).collect();
        let count = paths.len();
        let staged = away.act(Action::Stage { paths }, cx);
        cx.spawn(async move |cx| {
            let text = approved(Some((count, staged.await)), &said);
            store.update(cx, |store, cx| store.answer_review(review, text, cx));
        })
        .detach();
        return Ok(());
    }
    cx.spawn(async move |cx| {
        let (review, text) = cx
            .background_executor()
            .spawn(async move {
                let text = approval(&review, true, &said);
                (review, text)
            })
            .await;
        store.update(cx, |store, cx| store.answer_review(review, text, cx));
    })
    .detach();
    Ok(())
}

fn decline(view: &mut WorkspaceView, id: u64, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    decline_then(view, id, window, cx, |_, _| {});
}

pub(crate) fn decline_then(
    view: &mut WorkspaceView,
    id: u64,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    then: impl Fn(&str, &mut App) + 'static,
) {
    if crate::nucleus::watch_only(view, cx) {
        return;
    }
    let Some(review) = shown(view, cx).into_iter().find(|review| review.id == id) else { return };
    let (project, then) = (review.project.clone(), std::rc::Rc::new(then));
    crate::note_ui::confirm(
        view,
        "Request changes",
        "Describe what needs to change",
        "Request changes",
        window,
        cx,
        std::rc::Rc::new(move |view, _, cx| {
            let reason = view.prompt_text.trim().to_owned();
            if reason.is_empty() || current_id(view, &project, cx) != Some(id) {
                return;
            }
            match hosted(view, cx) {
                true => {
                    let action = NucleusAction::Decline { review: id, reason };
                    let accepted = crate::uplink::remote_actions::nucleus_accepted(&view.workspace, action, cx);
                    let (workspace, then) = (view.workspace.clone(), then.clone());
                    cx.spawn(async move |_, cx| {
                        if accepted.await {
                            cx.update(|cx| then(&workspace, cx));
                        }
                    })
                    .detach();
                }
                false => match decline_with(&view.workspace, id, &reason, cx) {
                    Ok(()) => then(&view.workspace, cx),
                    Err(error) => crate::actions::alert(&view.workspace, "Review decision", error, cx),
                },
            }
        }),
    );
    view.review_dialog = Some(Dialog { project: review.project, id, approving: false });
}

pub fn decline_with(workspace: &str, id: u64, reason: &str, cx: &mut App) -> Result<(), String> {
    let text = feedback(reason)?;
    let store = store::store(cx);
    store.update(cx, |store, cx| {
        let review = take(&mut store.reviews, workspace, id, false)?;
        store.answer_review(review, text, cx);
        Ok(())
    })
}

fn button(
    id: SharedString,
    label: String,
    color: gpui::Hsla,
    cx: &Context<WorkspaceView>,
) -> gpui::Stateful<gpui::Div> {
    let theme = ui::theme(cx);
    div().id(id).flex_none().text_color(color).hover(|style| style.bg(theme.hover)).child(label)
}

fn project_changes(
    view: &mut WorkspaceView,
    project: &Path,
    id: u64,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    if current_id(view, project, cx) == Some(id) {
        let tab = crate::nucleus_tabs::Tab::View(crate::persist::View::Changes, project.to_path_buf());
        crate::nucleus::select_tab(view, tab, window, cx);
    }
}

fn card_menu(view: &WorkspaceView, project: &Path, id: u64, cx: &App) -> Vec<Item> {
    let mut items = Vec::new();
    if !crate::nucleus::watch_only(view, cx) {
        items.push(menu::action("Approve…", move |view, window, cx| approve_dialog(view, id, window, cx)));
        items.push(menu::action("Request Changes…", move |view, window, cx| decline(view, id, window, cx)));
        items.push(Item::Separator);
    }
    let root = project.to_path_buf();
    items.push(menu::action("Project Changes", move |view, window, cx| project_changes(view, &root, id, window, cx)));
    items.extend(crate::nucleus_menu::project(view, project, cx));
    items
}

pub fn cards(
    view: &WorkspaceView,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Vec<(SharedString, AnyElement, Option<Pose>)> {
    let shown = shown(view, cx);
    let trail = window.use_keyed_state("reviews-trail", cx, |_, _| Trail::<Shown>::default());
    let shown = trail.update(cx, |trail, cx| trail.follow(&shown, |a, b| a.id == b.id, window, cx));
    let Some(state) = view.state(cx) else { return Vec::new() };
    let theme = ui::theme(cx);
    shown
        .into_iter()
        .map(|(review, pose)| {
            let id = review.id;
            let root = review.project.clone();
            let project = review.project.clone();
            let files: Vec<AnyElement> = match &review.files {
                None => vec![
                    ui::loading(SharedString::from(format!("review-{id}-reading")), "Reading changes", &theme)
                        .into_any_element(),
                ],
                Some(files) if files.is_empty() => {
                    vec![div().text_color(theme.faint).child("no uncommitted changes").into_any_element()]
                }
                Some(files) => files
                    .iter()
                    .enumerate()
                    .map(|(index, change)| {
                        let open = crate::nucleus_view::shows_file(view, &root, &change.path, cx);
                        let row = div()
                            .id(SharedString::from(format!("review-{id}-file-{index}")))
                            .flex()
                            .gap(px(6.0))
                            .when(open, |this| this.bg(theme.selection))
                            .hover(|style| style.bg(theme.hover))
                            .child(div().text_color(theme.muted).child(change.status.to_string()))
                            .child(div().flex_1().min_w_0().truncate().child(change.path.clone()))
                            .child(div().text_color(theme.green).child(format!("+{}", change.added)))
                            .child(div().text_color(theme.red).child(format!("-{}", change.removed)));
                        crate::nucleus_menu::changed_file(
                            row,
                            root.clone(),
                            change.path.clone(),
                            Some((id, change.status)),
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect(),
            };
            let from = match review.from.is_empty() {
                true => String::new(),
                false => format!(" · from {}", review.from),
            };
            let project_name = state.project(&review.project).map(|project| project.display_name()).unwrap_or_default();
            let scope = match &review.scope {
                None => "See changed files".into(),
                Some(paths) if paths.is_empty() => "All uncommitted changes".into(),
                Some(paths) => paths.join(", "),
            };
            let checks = if review.checks.is_empty() { vec!["None reported".into()] } else { review.checks };
            let files_label = match &review.files {
                Some(files) => format!("Changed files ({})", files.len()),
                None => "Changed files".into(),
            };
            let frame = SharedString::from(format!("review-{id}"));
            let card = crate::nucleus_view::frame(frame.clone(), theme.orange, false, &theme)
                .nucleus_menu(move |view, cx| card_menu(view, &root, id, cx))
                .child(crate::nucleus_view::title_bar(
                    crate::note_ui::mark(icons::REVIEW, theme.orange),
                    format!("review · {project_name}{from}"),
                    theme.orange,
                    false,
                    &theme,
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .px(px(crate::note_ui::PAD))
                        .py(px(4.0))
                        .child(review.note)
                        .child(div().text_color(theme.muted).child("Scope"))
                        .child(scope)
                        .child(div().text_color(theme.muted).child("Reported checks"))
                        .children(checks.into_iter().map(|check| div().child(check)))
                        .child(div().text_color(theme.muted).child(files_label))
                        .child(
                            div()
                                .id(SharedString::from(format!("review-{id}-files")))
                                .flex()
                                .flex_col()
                                .max_h(px(200.0))
                                .overflow_y_scroll()
                                .children(files),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .flex_wrap()
                                .child(
                                    button(
                                        SharedString::from(format!("review-{id}-changes")),
                                        format!("{} Project changes", icons::CHANGES),
                                        theme.muted,
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, window, cx| project_changes(view, &project, id, window, cx),
                                    )),
                                )
                                .child(
                                    button(
                                        SharedString::from(format!("review-{id}-approve")),
                                        format!("{} Approve", icons::CHECK),
                                        theme.green,
                                        cx,
                                    )
                                    .on_click(
                                        cx.listener(move |view, _, window, cx| approve_dialog(view, id, window, cx)),
                                    ),
                                )
                                .child(
                                    button(
                                        SharedString::from(format!("review-{id}-decline")),
                                        format!("{} Request changes", icons::CROSS),
                                        theme.red,
                                        cx,
                                    )
                                    .on_click(cx.listener(move |view, _, window, cx| decline(view, id, window, cx))),
                                ),
                        ),
                )
                .into_any_element();
            (frame, card, pose)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_request_can_receive_files_or_a_decision() {
        let request = |id, project: &str, note: &str| Review {
            id,
            workspace: "workspace".into(),
            project: project.into(),
            requester: None,
            note: note.into(),
            checks: vec![note.into()],
            options: vec![note.into()],
            wanted: vec![note.into()],
            files: None,
        };
        let mut reviews = vec![request(1, "alpha", "old"), request(2, "beta", "independent")];
        assert!(set_files(&mut reviews, 1, Vec::new()));
        replace(&mut reviews, request(3, "alpha", "new"));
        assert!(!set_files(&mut reviews, 1, Vec::new()));
        assert!(take(&mut reviews, "workspace", 1, true).is_err());
        assert!(take(&mut reviews, "workspace", 1, false).is_err());
        assert!(take(&mut reviews, "workspace", 3, true).is_err());
        assert!(set_files(&mut reviews, 3, Vec::new()));
        assert!(take(&mut reviews, "other", 3, true).is_err());
        let approved = take(&mut reviews, "workspace", 3, true).unwrap();
        assert_eq!(approved.note, "new");
        assert_eq!(approved.options, ["new"]);
        assert_eq!(approved.checks, ["new"]);
        assert_eq!(approved.wanted, ["new"]);
        assert!(take(&mut reviews, "workspace", 3, true).is_err());
        assert_eq!(take(&mut reviews, "workspace", 2, false).unwrap().note, "independent");
        assert!(reviews.is_empty());
    }

    #[test]
    fn adds_what_the_user_said_to_the_approval() {
        assert_eq!(approved(None, " continue "), "approved by the user without staging. continue");
        assert_eq!(approved(Some((2, Ok(()))), ""), "approved by the user: 2 files staged.");
        assert_eq!(approved(Some((2, Ok(()))), " commit it "), "approved by the user: 2 files staged. commit it");
        assert_eq!(
            approved(Some((0, Err("fatal: x\n".into()))), "push"),
            "approved by the user, but staging failed: fatal: x. push"
        );
    }

    #[test]
    fn lists_reviewed_changes_and_only_stages_with_consent() {
        let dir = std::env::temp_dir().join(format!("nucli-review-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let git = |args: &[&str]| crate::git::run_checked(&dir, args).unwrap();
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);
        std::fs::write(dir.join("a.txt"), "a\nb\n").unwrap();
        std::fs::write(dir.join("src/new.rs"), "x\ny\n").unwrap();
        let all: Vec<(String, usize)> =
            changes(&dir, &[]).into_iter().map(|change| (change.path, change.added)).collect();
        assert_eq!(all, vec![("a.txt".to_string(), 1), ("src/new.rs".to_string(), 2)]);
        let some: Vec<String> = changes(&dir, &["src".into()]).into_iter().map(|change| change.path).collect();
        assert_eq!(some, vec!["src/new.rs".to_string()]);
        let review = Review {
            id: 1,
            workspace: "workspace".into(),
            project: dir.clone(),
            requester: None,
            note: "Add source file".into(),
            checks: Vec::new(),
            options: Vec::new(),
            wanted: vec!["src".into()],
            files: Some(changes(&dir, &["src".into()])),
        };
        assert!(feedback(" ").is_err());
        assert_eq!(feedback(" add a test ").unwrap(), "declined by the user: add a test");
        assert!(git(&["diff", "--cached", "--name-only"]).is_empty());
        assert_eq!(approval(&review, false, "continue"), "approved by the user without staging. continue");
        assert!(git(&["diff", "--cached", "--name-only"]).is_empty());
        assert_eq!(approval(&review, true, ""), "approved by the user: 1 files staged.");
        assert_eq!(git(&["diff", "--cached", "--name-only"]).trim(), "src/new.rs");
        crate::git::unstage(&dir, &some).unwrap();
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        std::fs::remove_file(dir.join("src/new.rs")).unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        let later: Vec<(String, char)> =
            changes(&dir, &[]).into_iter().map(|change| (change.path, change.status)).collect();
        assert_eq!(later, vec![("a.txt".to_string(), 'D'), ("b.txt".to_string(), 'U')]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
