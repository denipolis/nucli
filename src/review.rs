use gpui::prelude::FluentBuilder;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::git::Change;
use crate::palette::{self, Palette};
use crate::store::{self, Store};
use crate::uplink::protocol::NucleusAction;
use crate::window::WorkspaceView;
use crate::{icons, ui};

pub struct Review {
    pub id: u64,
    pub workspace: String,
    pub project: PathBuf,
    pub requester: Option<String>,
    pub note: String,
    pub options: Vec<String>,
    pub wanted: Vec<String>,
    pub files: Option<Vec<Change>>,
}

pub fn changes(dir: &Path, wanted: &[String]) -> Vec<Change> {
    let mut merged: Vec<Change> = Vec::new();
    for change in crate::git::status(dir).map(|status| status.changes).unwrap_or_default() {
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

impl Store {
    pub fn request_review(&mut self, mut review: Review, cx: &mut Context<Self>) -> u64 {
        self.next_review += 1;
        let id = self.next_review;
        review.id = id;
        let (project, requester, note) = (review.project.clone(), review.requester.clone(), review.note.clone());
        self.reviews.push(review);
        self.refresh_reviews(&[project], cx);
        if let Some(requester) = requester {
            self.mark_attention(&requester, Some(format!("Review: {note}")), cx);
        }
        self.changed(cx);
        id
    }

    pub fn refresh_reviews(&mut self, projects: &[PathBuf], cx: &mut Context<Self>) {
        for review in self.reviews.iter().filter(|review| projects.contains(&review.project)) {
            let (id, dir, wanted) = (review.id, review.project.clone(), review.wanted.clone());
            cx.spawn(async move |this, cx| {
                let files = cx.background_executor().spawn(async move { changes(&dir, &wanted) }).await;
                let _ = this.update(cx, |store, cx| {
                    if let Some(review) = store.reviews.iter_mut().find(|review| review.id == id) {
                        review.files = Some(files);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn answer_review(&mut self, id: u64, text: String, cx: &mut Context<Self>) {
        let Some(index) = self.reviews.iter().position(|review| review.id == id) else { return };
        let review = self.reviews.remove(index);
        if let Some(session) = review.requester.as_ref().and_then(|tab| self.sessions.get(tab)).cloned() {
            session.update(cx, |session, _| session.inbox.push(format!("[nucli] review {id} {text}")));
        }
        cx.notify();
    }
}

fn approved(count: usize, staged: Result<(), String>, said: &str) -> String {
    let text = match staged {
        Ok(()) => format!("approved by the user: {count} files staged."),
        Err(error) => format!("approved by the user, but staging failed: {}.", error.trim().trim_end_matches('.')),
    };
    match said.trim() {
        "" => text,
        said => format!("{text} {said}"),
    }
}

struct Shown {
    id: u64,
    project: PathBuf,
    from: String,
    note: String,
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
            from: review
                .requester
                .as_ref()
                .and_then(|tab| store.session(tab))
                .map(|session| match session.read(cx).nucleus {
                    true => "the nucleus".to_string(),
                    false => session.read(cx).display_title(),
                })
                .unwrap_or_default(),
            note: review.note.clone(),
            options: review.options.clone(),
            files: review.files.clone(),
        })
        .collect()
}

pub fn count(view: &WorkspaceView, cx: &App) -> usize {
    shown(view, cx).len()
}

fn approve_dialog(view: &mut WorkspaceView, id: u64, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::nucleus::watch_only(view, cx) {
        return;
    }
    let Some(review) = shown(view, cx).into_iter().find(|review| review.id == id) else { return };
    let finish = move |said: String, view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
        if view.diff.is_some() {
            crate::nucleus::watch(view, None, window, cx);
        }
        match hosted(view, cx) {
            true => {
                let action = NucleusAction::Approve { review: id, said };
                crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
            }
            false => _ = approve(&view.workspace, id, said, cx),
        }
    };
    let theme = ui::theme(cx);
    let first = palette::Item::new("approve", move |view, window, cx| {
        finish(view.prompt_text.trim().to_string(), view, window, cx)
    })
    .glyph(icons::CHECK, Some(theme.green));
    let options = review.options.clone().into_iter().map(|option| {
        palette::Item::new(option.clone(), move |view, window, cx| finish(option.clone(), view, window, cx))
            .glyph(icons::REPLY, None)
    });
    let items: Vec<palette::Item> = std::iter::once(first).chain(options).collect();
    view.prompt_text.clear();
    let palette = cx.new(|cx| {
        let mut palette = Palette::new("approve · anything to add?", "type your own", items, 0, cx);
        palette.prompt = true;
        palette.choices = true;
        palette
    });
    view.show_palette(palette, window, cx);
}

pub fn approve(workspace: &str, id: u64, said: String, cx: &mut App) -> Result<(), String> {
    let store = store::store(cx);
    let Some(review) = store.read(cx).reviews.iter().find(|review| review.id == id && review.workspace == workspace)
    else {
        return Err("This review is no longer open.".into());
    };
    let (dir, paths): (PathBuf, Vec<String>) =
        (review.project.clone(), review.files.iter().flatten().map(|change| change.path.clone()).collect());
    cx.spawn(async move |cx| {
        let count = paths.len();
        let result = cx
            .background_executor()
            .spawn(async move { if paths.is_empty() { Ok(()) } else { crate::git::stage(&dir, &paths) } })
            .await;
        let text = approved(count, result, &said);
        store.update(cx, |store, cx| store.answer_review(id, text, cx));
    })
    .detach();
    Ok(())
}

fn decline(view: &mut WorkspaceView, id: u64, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    if crate::nucleus::watch_only(view, cx) {
        return;
    }
    crate::actions::prompt(view, "why decline? (sent to the nucleus)", "", window, cx, move |reason, view, _, cx| {
        match hosted(view, cx) {
            true => {
                let action = NucleusAction::Decline { review: id, reason };
                crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
            }
            false => _ = decline_with(&view.workspace, id, &reason, cx),
        }
    });
}

pub fn decline_with(workspace: &str, id: u64, reason: &str, cx: &mut App) -> Result<(), String> {
    let store = store::store(cx);
    if !store.read(cx).reviews.iter().any(|review| review.id == id && review.workspace == workspace) {
        return Err("This review is no longer open.".into());
    }
    let text = match reason.is_empty() {
        true => "declined by the user.".to_string(),
        false => format!("declined by the user: {reason}"),
    };
    store.update(cx, |store, cx| store.answer_review(id, text, cx));
    Ok(())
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

pub fn cards(view: &WorkspaceView, cx: &mut Context<WorkspaceView>) -> Vec<AnyElement> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let shown = shown(view, cx);
    let theme = ui::theme(cx);
    shown
        .into_iter()
        .map(|review| {
            let id = review.id;
            let root = review.project.clone();
            let project = review.project.clone();
            let files: Vec<AnyElement> = match &review.files {
                None => vec![div().text_color(theme.faint).child("reading changes…").into_any_element()],
                Some(files) if files.is_empty() => {
                    vec![div().text_color(theme.faint).child("no uncommitted changes").into_any_element()]
                }
                Some(files) => files
                    .iter()
                    .enumerate()
                    .map(|(index, change)| {
                        let file = change.path.clone();
                        let project = root.clone();
                        let open =
                            view.diff.as_ref().is_some_and(|diff| diff.project == root && diff.file == change.path);
                        div()
                            .id(SharedString::from(format!("review-{id}-file-{index}")))
                            .flex()
                            .gap(px(6.0))
                            .when(open, |this| this.bg(theme.selection))
                            .hover(|style| style.bg(theme.hover))
                            .child(div().text_color(theme.muted).child(change.status.to_string()))
                            .child(div().flex_1().min_w_0().truncate().child(change.path.clone()))
                            .child(div().text_color(theme.green).child(format!("+{}", change.added)))
                            .child(div().text_color(theme.red).child(format!("-{}", change.removed)))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                crate::nucleus_view::open_diff(view, project.clone(), file.clone(), None, cx)
                            }))
                            .into_any_element()
                    })
                    .collect(),
            };
            let from = match review.from.is_empty() {
                true => String::new(),
                false => format!(" · from {}", review.from),
            };
            let project_name = state.project(&review.project).map(|project| project.display_name()).unwrap_or_default();
            let frame = SharedString::from(format!("review-{id}"));
            crate::nucleus_view::frame(frame, theme.orange, false, &theme)
                .child(crate::nucleus_view::title_bar(
                    icons::REVIEW,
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
                        .px(px(8.0))
                        .py(px(4.0))
                        .child(review.note.clone())
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(
                                    button(
                                        SharedString::from(format!("review-{id}-changes")),
                                        format!("{} changes", icons::CHANGES),
                                        theme.muted,
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, window, cx| {
                                            crate::actions::show_project(view, &project, window, cx);
                                            window.dispatch_action(Box::new(crate::commands::ShowChanges), cx);
                                        },
                                    )),
                                )
                                .child(
                                    button(
                                        SharedString::from(format!("review-{id}-approve")),
                                        format!("{} approve", icons::CHECK),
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
                                        format!("{} decline", icons::CROSS),
                                        theme.red,
                                        cx,
                                    )
                                    .on_click(cx.listener(move |view, _, window, cx| decline(view, id, window, cx))),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("review-{id}-files")))
                                .flex()
                                .flex_col()
                                .max_h(px(200.0))
                                .overflow_y_scroll()
                                .children(files),
                        ),
                )
                .into_any_element()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_what_the_user_said_to_the_approval() {
        assert_eq!(approved(2, Ok(()), ""), "approved by the user: 2 files staged.");
        assert_eq!(approved(2, Ok(()), " commit it "), "approved by the user: 2 files staged. commit it");
        assert_eq!(
            approved(0, Err("fatal: x\n".into()), "push"),
            "approved by the user, but staging failed: fatal: x. push"
        );
    }

    #[test]
    fn lists_the_reviewed_changes() {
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
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        std::fs::remove_file(dir.join("src/new.rs")).unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        let later: Vec<(String, char)> =
            changes(&dir, &[]).into_iter().map(|change| (change.path, change.status)).collect();
        assert_eq!(later, vec![("a.txt".to_string(), 'D'), ("b.txt".to_string(), 'U')]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
