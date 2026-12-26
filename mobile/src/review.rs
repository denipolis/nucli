use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::spinner;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, NucleusAction, RemoteReview};
use nucli_core::uplink::wire::Key;

use crate::board;
use crate::home::{Home, Screen};
use crate::sheet::{Sheet, action};
use crate::ui;

#[derive(Clone)]
pub struct Target {
    key: Key,
    workspace: String,
    id: u64,
}

impl Target {
    fn current(&self, home: &Home, cx: &Context<Home>) -> bool {
        home.link
            .read(cx)
            .online
            .get(&self.key)
            .and_then(|online| crate::nucleus::nucleus_of(&online.catalog, &self.workspace))
            .is_some_and(|nucleus| nucleus.reviews.iter().any(|review| review.id == self.id))
    }

    fn send(&self, home: &mut Home, action: NucleusAction, cx: &mut Context<Home>) {
        if self.current(home, cx) {
            home.nucleus_act(self.key, &self.workspace, action, cx);
        }
    }
}

impl Home {
    pub fn sync_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review_sheet.as_ref().is_some_and(|target| !target.current(self, cx)) {
            self.review_sheet = None;
            if self.sheet.take().is_some() {
                window.blur(cx);
            }
        }
        if self.review_diff.as_ref().is_some_and(|(target, _)| !target.current(self, cx)) {
            self.back(window, cx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn review_card(
        &self,
        key: Key,
        workspace: &str,
        catalog: &Catalog,
        review: &RemoteReview,
        control: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = review.id;
        let target = Target { key, workspace: workspace.to_string(), id };
        let from = if review.from.is_empty() { String::new() } else { format!(" · from {}", review.from) };
        let title = format!("review · {}{from}", board::project_name(catalog, &review.project));
        let files: Vec<AnyElement> = match &review.files {
            None => {
                let mark = div().py(px(8.0)).text_size(px(ui::SMALL)).text_color(theme.accent);
                vec![mark.child(spinner::loading("Reading changes")).into_any_element()]
            }
            Some(files) if files.is_empty() => {
                vec![ui::hint("no uncommitted changes", theme).px(px(0.0)).into_any_element()]
            }
            Some(files) => files
                .iter()
                .enumerate()
                .map(|(index, change)| {
                    let screen =
                        Screen::Diff { key, project: review.project.clone(), path: change.path.clone(), commit: None };
                    let target = target.clone();
                    let untracked = change.status == "U";
                    div()
                        .id(SharedString::from(format!("review-{id}-file-{index}")))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_h(px(32.0))
                        .child(div().flex_none().text_color(theme.muted).child(change.status.clone()))
                        .child(div().flex_1().min_w_0().truncate().child(change.path.clone()))
                        .child(div().flex_none().text_color(theme.green).child(format!("+{}", change.added)))
                        .child(div().flex_none().text_color(theme.red).child(format!("-{}", change.removed)))
                        .on_click(cx.listener(move |home, _, window, cx| {
                            if target.current(home, cx) {
                                home.go(screen.clone(), window, cx);
                                home.review_diff = Some((target.clone(), untracked));
                            }
                        }))
                        .into_any_element()
                })
                .collect(),
        };
        let approve = target.clone();
        let options = review.options.clone();
        let modern = review.scope.is_some();
        let scope = match &review.scope {
            None => "See changed files".into(),
            Some(paths) if paths.is_empty() => "All uncommitted changes".into(),
            Some(paths) => paths.join(", "),
        };
        let checks = if review.checks.is_empty() { vec!["None reported".into()] } else { review.checks.clone() };
        let files_label = match &review.files {
            Some(files) => format!("Changed files ({})", files.len()),
            None => "Changed files".into(),
        };
        let buttons = div()
            .flex()
            .gap(px(8.0))
            .child(
                ui::secondary(
                    SharedString::from(format!("review-{id}-approve")),
                    format!("{} Approve", icons::CHECK),
                    theme,
                )
                .flex_1()
                .text_color(theme.green)
                .on_click(cx.listener(move |home, _, _, cx| {
                    if approve.current(home, cx) {
                        home.show(approve_menu(&approve, &options, modern), cx);
                        home.review_sheet = Some(approve.clone());
                    }
                })),
            )
            .child(
                ui::secondary(
                    SharedString::from(format!("review-{id}-decline")),
                    format!("{} Request changes", icons::CROSS),
                    theme,
                )
                .flex_1()
                .text_color(theme.red)
                .on_click(cx.listener(move |home, _, window, cx| {
                    if target.current(home, cx) {
                        let answer = target.clone();
                        let run =
                            Rc::new(move |reason: String, home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
                                answer.send(home, NucleusAction::Decline { review: id, reason }, cx);
                            });
                        home.ask("Request changes · describe what to fix".into(), String::new(), run, window, cx);
                        home.review_sheet = Some(target.clone());
                    }
                })),
            );
        div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.orange)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_h(px(40.0))
                    .px(px(10.0))
                    .bg(theme.surface)
                    .child(div().flex_none().text_color(theme.orange).child(icons::REVIEW))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(title)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(review.note.clone())
                    .child(div().text_color(theme.muted).child("Scope"))
                    .child(scope)
                    .child(div().text_color(theme.muted).child("Reported checks"))
                    .children(checks.into_iter().map(|check| div().child(check)))
                    .child(div().text_color(theme.muted).child(files_label))
                    .child(div().flex().flex_col().text_size(px(ui::SMALL)).children(files))
                    .when(control, |this| this.child(buttons)),
            )
            .into_any_element()
    }
}

fn approve_menu(target: &Target, options: &[String], modern: bool) -> Sheet {
    let choice = |label, stage| {
        let target = target.clone();
        let options = options.to_vec();
        action(label, move |home, _, cx| {
            if target.current(home, cx) {
                home.show(next_menu(&target, &options, stage, modern), cx);
                home.review_sheet = Some(target.clone());
            }
        })
    };
    let mut items = Vec::new();
    if modern {
        items.push(choice("Approve without staging", false));
    }
    items.push(choice("Stage review files and approve", true));
    Sheet::Menu { title: "Approve review".into(), items }
}

fn next_menu(target: &Target, options: &[String], stage: bool, modern: bool) -> Sheet {
    let id = target.id;
    let decision = move |said| match stage && modern {
        true => NucleusAction::StageAndApprove { review: id, said },
        false => NucleusAction::Approve { review: id, said },
    };
    let approve = |said: String| {
        let target = target.clone();
        move |home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
            target.send(home, decision(said.clone()), cx);
        }
    };
    let mut items = vec![action("Confirm without a next action", approve(String::new()))];
    items.extend(options.iter().map(|option| action(format!("{} {option}", icons::REPLY), approve(option.clone()))));
    let target = target.clone();
    items.push(action("Type a custom next action…", move |home, window, cx| {
        if target.current(home, cx) {
            let answer = target.clone();
            let run = Rc::new(move |said, home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
                answer.send(home, decision(said), cx);
            });
            let title = if stage {
                "Stage and approve · custom next action"
            } else {
                "Approve without staging · custom next action"
            };
            home.ask(title.into(), String::new(), run, window, cx);
            home.review_sheet = Some(target.clone());
        }
    }));
    let title = if stage { "Stage and approve · next action" } else { "Approve without staging · next action" };
    Sheet::Menu { title: title.into(), items }
}
