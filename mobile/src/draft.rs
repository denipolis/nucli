use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use gpui::prelude::FluentBuilder;
use gpui::{Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, Window, div, px};
use nucli_core::icons;
use nucli_core::react::{self, Reaction};
use nucli_core::theme::Theme;
use nucli_core::uplink::wire::Key;
use serde::{Deserialize, Serialize};

use crate::attach::Attached;
use crate::bubbles::command;
use crate::chat_view::joined;
use crate::home::Home;
use crate::{prefs, ui};

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Draft {
    pub text: String,
    pub reply: Option<String>,
    pub files: Vec<Attached>,
    #[serde(skip)]
    pub leaving: bool,
    #[serde(skip)]
    pub reacting: BTreeMap<usize, &'static str>,
}

pub type Drafts = HashMap<(Key, String), Draft>;

impl Draft {
    pub fn bare(&self) -> bool {
        self.reply.is_none() && self.reacting.is_empty()
    }

    pub fn empty(&self) -> bool {
        self.bare() && self.files.is_empty()
    }

    pub fn loading(&self) -> bool {
        self.files.iter().any(|file| file.path.is_empty())
    }

    fn quoted(&self, typed: &str) -> String {
        let quote = self.reply.iter().flat_map(|reply| reply.lines()).map(|line| format!("> {line}\n"));
        let quote: String = quote.collect();
        let gap = if quote.is_empty() { "" } else { "\n" };
        format!("{quote}{gap}{}", typed.trim()).trim_end().to_string()
    }

    pub fn message(&mut self, typed: &str, aim: impl Fn(usize, &'static str) -> Reaction) -> String {
        let text =
            std::mem::take(&mut self.files).iter().fold(self.quoted(typed), |text, file| joined(&text, &file.path));
        (self.reply, self.leaving) = (None, false);
        self.text.clear();
        if command(&text).is_some() {
            return text;
        }
        let reactions: Vec<Reaction> =
            std::mem::take(&mut self.reacting).into_iter().map(|(index, emoji)| aim(index, emoji)).collect();
        react::write(&reactions, &text)
    }

    pub fn react(&mut self, index: usize, emoji: &'static str) {
        if self.reacting.insert(index, emoji) == Some(emoji) {
            self.reacting.remove(&index);
        }
    }
}

fn file() -> PathBuf {
    prefs::dir().join("drafts.json")
}

pub fn load() -> Drafts {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let saved: Vec<(Key, String, Draft)> = serde_json::from_str(&text).unwrap_or_default();
    let whole = |mut draft: Draft| {
        draft.files.retain(|file| !file.path.is_empty());
        draft
    };
    saved.into_iter().map(|(key, tab, draft)| ((key, tab), whole(draft))).collect()
}

fn save(drafts: &Drafts) {
    let kept = drafts.iter().filter(|(_, draft)| !draft.text.trim().is_empty() || !draft.empty());
    let kept: Vec<_> = kept.map(|((key, tab), draft)| (key, tab, draft)).collect();
    if let Ok(text) = serde_json::to_string(&kept) {
        let _ = std::fs::create_dir_all(prefs::dir());
        let _ = std::fs::write(file(), text);
    }
}

impl Home {
    pub fn talk_to(&mut self, key: Key, tab: &str, cx: &mut Context<Self>) {
        if self.talking.as_ref().is_some_and(|(other, open)| *other == key && open == tab) {
            return;
        }
        self.keep_draft(cx);
        self.talking = Some((key, tab.to_string()));
        let text = self.draft().map(|draft| draft.text.clone()).unwrap_or_default();
        self.talk.update(cx, |field, cx| field.set(text, cx));
    }

    pub fn keep_draft(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.talking.clone() else { return };
        let text = self.talk.read(cx).value();
        let draft = self.drafts.entry(place).or_default();
        if draft.text != text {
            draft.text = text;
        }
        save(&self.drafts);
    }

    pub fn add_to_draft(&mut self, key: Key, tab: &str, text: &str, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        let place = (key, tab.to_string());
        let draft = self.drafts.entry(place.clone()).or_default();
        let gap = if draft.text.trim().is_empty() { "" } else { "\n\n" };
        draft.text = format!("{}{gap}{text}", draft.text.trim_end());
        let whole = draft.text.clone();
        save(&self.drafts);
        if self.talking.as_ref() == Some(&place) {
            self.talk.update(cx, |field, cx| field.set(whole, cx));
        }
    }

    pub fn draft(&self) -> Option<&Draft> {
        self.drafts.get(self.talking.as_ref()?)
    }

    pub fn change_draft(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        if let Some(place) = self.talking.clone() {
            change(self.drafts.entry(place).or_default());
            cx.notify();
        }
    }

    pub fn reply_to(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.change_draft(|draft| draft.reply = Some(text), cx);
        let focus = self.talk.read(cx).focus.clone();
        crate::ui::type_into(&focus, window, cx);
    }

    pub fn attached_line(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let draft = self.draft().filter(|draft| !draft.bare())?;
        let line = |id: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pl(px(12.0))
                .min_h(px(36.0))
                .text_size(ui::small())
                .child(div().absolute().left_0().top_0().bottom_0().w(px(2.0)).bg(theme.accent).id(id))
        };
        let cross = |id: &'static str| ui::button(id, icons::CROSS, theme).my(px(-4.0)).text_color(theme.faint);
        let reply = draft.reply.as_ref().map(|reply| {
            let first = reply.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().to_string();
            let more = reply.lines().count().saturating_sub(1);
            line("reply-bar")
                .relative()
                .child(div().flex_none().w(px(16.0)).text_color(theme.accent).child(icons::REPLY))
                .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(first))
                .when(more > 0, |this| {
                    this.child(div().flex_none().text_color(theme.faint).child(format!("+{}", ui::count(more, "line"))))
                })
                .child(
                    cross("unreply")
                        .on_click(cx.listener(|home, _, _, cx| home.change_draft(|draft| draft.reply = None, cx))),
                )
        });
        let reacting = (!draft.reacting.is_empty()).then(|| {
            let glyphs = draft.reacting.values().map(|emoji| react::centered(emoji, px(15.0)));
            line("react-bar")
                .relative()
                .children(glyphs)
                .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child("goes with your next message"))
                .child(
                    cross("unreact")
                        .on_click(cx.listener(|home, _, _, cx| home.change_draft(|draft| draft.reacting.clear(), cx))),
                )
        });
        Some(div().flex().flex_col().gap(px(2.0)).pb(px(6.0)).children(reply).children(reacting))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_reactions_and_the_quote_before_the_words() {
        let aim = |_, emoji| Reaction { emoji, quote: None };
        let mut draft = Draft { reply: Some("Which seeds?\nOr none?".into()), ..Default::default() };
        draft.react(3, "👍");
        assert_eq!(draft.message(" The old ones. ", aim), "[react 👍]\n> Which seeds?\n> Or none?\n\nThe old ones.");
        assert_eq!(draft, Draft::default());
        draft.react(3, "👍");
        assert_eq!(draft.message("/clear", aim), "/clear");
        assert_eq!(draft.reacting.len(), 1);
        assert_eq!(draft.message("", aim), "[react 👍]");
        draft.react(3, "👍");
        draft.react(3, "👍");
        assert_eq!(draft.message("", aim), "");
        draft.files = vec![Attached { path: "'/T/nucli-uplink/a/beds.png'".into(), ..Default::default() }];
        assert!(!draft.empty() && !draft.loading());
        assert_eq!(draft.message("Compare", aim), "Compare '/T/nucli-uplink/a/beds.png'");
        assert!(draft.empty());
    }
}
