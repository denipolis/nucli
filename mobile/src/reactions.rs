use gpui::Context;
use nucli_core::react::{self, Kept, Reaction};
use nucli_core::session::Activity;
use nucli_core::uplink::protocol::{REACT_PROTOCOL, Request, Response, TabAction};
use nucli_core::uplink::wire::Key;

use crate::bubbles::command;
use crate::home::Home;
use crate::link::State;

impl Home {
    pub fn react(&mut self, key: Key, tab: &str, index: usize, emoji: &'static str, cx: &mut Context<Self>) {
        let link = self.link.read(cx);
        if link.state(&key) != State::Online {
            return self.say("The computer is offline.");
        }
        let chosen = link.chats.get(&(key, tab.to_string())).and_then(|chat| chat.choose(index, emoji));
        if let Some((kept, on)) = chosen {
            self.change_reaction(key, tab, kept, on, cx);
        }
    }

    fn change_reaction(&mut self, key: Key, tab: &str, kept: Kept, on: bool, cx: &mut Context<Self>) {
        let place = (key, tab.to_string());
        let (before, asked) = self.link.update(cx, |link, cx| {
            let before = link.chats.entry(place.clone()).or_default().change_reaction(kept.clone(), on);
            cx.notify();
            let old = link.online.get(&key).is_some_and(|online| online.hello.protocol < REACT_PROTOCOL);
            let action = TabAction::React { kept: kept.clone(), on };
            (before, (!old).then(|| link.ask(key, Request::Tab { tab: place.1.clone(), action }, cx)))
        });
        let Some(asked) = asked else { return };
        cx.spawn(async move |this, cx| {
            let reason = match asked.await {
                Ok(Response::Done) => return,
                Ok(Response::Failed { reason }) => reason,
                _ => "No answer.".into(),
            };
            let _ = this.update(cx, |home, cx| {
                home.link.update(cx, |link, cx| {
                    let (chosen, on) = (before.clone().unwrap_or(kept.clone()), before.is_some());
                    link.chats.entry(place).or_default().change_reaction(chosen, on);
                    cx.notify();
                });
                if kept.sent.is_none() {
                    home.say(format!("Your reaction did not arrive. {reason}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn keep_again(&mut self, key: Key, tab: &str, reactions: &[Reaction], cx: &mut Context<Self>) {
        for reaction in reactions {
            let chats = &self.link.read(cx).chats;
            let kept = chats.get(&(key, tab.to_string())).and_then(|chat| chat.unsent_reaction(reaction));
            if let Some(kept) = kept {
                self.change_reaction(key, tab, kept, true, cx);
            }
        }
    }

    pub fn with_reactions(&mut self, key: Key, tab: &str, text: &str, cx: &mut Context<Self>) -> String {
        if command(text).is_some() {
            return text.to_string();
        }
        let link = self.link.read(cx);
        let state = link.online.get(&key).and_then(|online| online.catalog.tab(tab));
        let working = state.is_some_and(|tab| tab.activity == Activity::Working);
        let chat = link.chats.get(&(key, tab.to_string()));
        let leaving = chat.map(|chat| chat.leaving(working)).unwrap_or_default();
        let mut reactions = Vec::new();
        for (kept, reaction) in leaving {
            self.change_reaction(key, tab, kept, true, cx);
            reactions.push(reaction);
        }
        react::write(&reactions, text)
    }
}
