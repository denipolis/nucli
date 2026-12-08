use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use nucli_core::icons;
use nucli_core::theme::Theme;
use nucli_core::uplink::protocol::{Catalog, NucleusAction, RemoteReview};
use nucli_core::uplink::wire::Key;

use crate::board;
use crate::home::{Home, Screen};
use crate::sheet::{Sheet, action, ask};
use crate::ui;

impl Home {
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
        let from = if review.from.is_empty() { String::new() } else { format!(" · from {}", review.from) };
        let title = format!("review · {}{from}", board::project_name(catalog, &review.project));
        let files: Vec<AnyElement> = match &review.files {
            None => vec![ui::hint("reading changes…", theme).px(px(0.0)).into_any_element()],
            Some(files) if files.is_empty() => {
                vec![ui::hint("no uncommitted changes", theme).px(px(0.0)).into_any_element()]
            }
            Some(files) => files
                .iter()
                .enumerate()
                .map(|(index, change)| {
                    let screen =
                        Screen::Diff { key, project: review.project.clone(), path: change.path.clone(), commit: None };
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
                        .on_click(cx.listener(move |home, _, window, cx| home.go(screen.clone(), window, cx)))
                        .into_any_element()
                })
                .collect(),
        };
        let (approve, decline) = (workspace.to_string(), workspace.to_string());
        let options = review.options.clone();
        let buttons = div()
            .flex()
            .gap(px(8.0))
            .child(
                ui::secondary(
                    SharedString::from(format!("review-{id}-approve")),
                    format!("{} approve", icons::CHECK),
                    theme,
                )
                .flex_1()
                .text_color(theme.green)
                .on_click(cx.listener(move |home, _, _, cx| {
                    let sheet = approve_menu(key, &approve, id, &options);
                    home.show(sheet, cx)
                })),
            )
            .child(
                ui::secondary(
                    SharedString::from(format!("review-{id}-decline")),
                    format!("{} decline", icons::CROSS),
                    theme,
                )
                .flex_1()
                .text_color(theme.red)
                .on_click(cx.listener(move |home, _, window, cx| {
                    let workspace = decline.clone();
                    let run =
                        Rc::new(move |reason: String, home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
                            home.nucleus_act(key, &workspace, NucleusAction::Decline { review: id, reason }, cx)
                        });
                    home.ask("why decline? (sent to the nucleus)".into(), String::new(), run, window, cx)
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
                    .when(control, |this| this.child(buttons))
                    .child(div().flex().flex_col().text_size(px(ui::SMALL)).children(files)),
            )
            .into_any_element()
    }
}

fn approve_menu(key: Key, workspace: &str, id: u64, options: &[String]) -> Sheet {
    let approve = |said: String| {
        let workspace = workspace.to_string();
        move |home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
            home.nucleus_act(key, &workspace, NucleusAction::Approve { review: id, said: said.clone() }, cx)
        }
    };
    let mut items = vec![action(format!("{} approve", icons::CHECK), approve(String::new()))];
    items.extend(options.iter().map(|option| action(format!("{} {option}", icons::REPLY), approve(option.clone()))));
    let workspace = workspace.to_string();
    items.push(ask("approve with a note", "anything to add? (sent to the nucleus)", "", move |said, home, _, cx| {
        home.nucleus_act(key, &workspace, NucleusAction::Approve { review: id, said }, cx)
    }));
    Sheet::Menu { title: "approve".into(), items }
}
