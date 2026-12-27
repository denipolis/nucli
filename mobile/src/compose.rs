use std::rc::Rc;

use gpui::{Context, Window};
use nucli_core::uplink::protocol::{NucleusAction, RemoteNote};
use nucli_core::uplink::wire::Key;

use crate::home::Home;
use crate::nucleus::nucleus_of;

impl Home {
    fn write(
        &mut self,
        title: &str,
        value: &str,
        hint: &'static str,
        done: impl Fn(String, &mut Home, &mut Context<Home>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = Rc::new(move |text: String, home: &mut Home, _: &mut Window, cx: &mut Context<Home>| {
            done(text, home, cx);
        });
        self.ask(title.into(), value.into(), run, window, cx);
        self.input.update(cx, |field, _| (field.wrap, field.placeholder) = (true, hint));
    }

    pub fn tell_nucleus(&mut self, key: Key, workspace: &str, text: String, cx: &mut Context<Self>) {
        let catalog = self.link.read(cx).catalog(&key);
        let tab = catalog.and_then(|catalog| nucleus_of(catalog, workspace)?.tab.clone());
        let Some(tab) = tab else { return self.say("The Nucleus was not started yet.") };
        if !tab.running {
            let action = NucleusAction::Restart { fresh: false, prompt: Some(text) };
            return self.nucleus_act(key, workspace, action, cx);
        }
        self.deliver(key, tab.id, text, "Sent to the Nucleus.", cx);
    }

    pub fn new_task(&mut self, key: Key, workspace: &str, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = workspace.to_string();
        let done = move |text: String, home: &mut Home, cx: &mut Context<Home>| {
            home.tell_nucleus(key, &workspace, format!("New task: {text}"), cx);
        };
        self.write("New task for the Nucleus", "", "What should be done?", done, window, cx);
    }

    pub fn start_task(&mut self, key: Key, workspace: &str, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = workspace.to_string();
        let words = format!("Start an agent for the task \"{title}\".");
        let done = move |text: String, home: &mut Home, cx: &mut Context<Home>| {
            home.tell_nucleus(key, &workspace, text, cx);
        };
        self.write("Ask the Nucleus", &words, "", done, window, cx);
    }

    pub fn new_note(&mut self, key: Key, workspace: &str, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = workspace.to_string();
        let done = move |text: String, home: &mut Home, cx: &mut Context<Home>| {
            home.nucleus_act(key, &workspace, NucleusAction::New { text, position: None, left: false }, cx);
        };
        self.write("New note", "", "The Nucleus reads it too", done, window, cx);
    }

    pub fn edit_note(
        &mut self,
        key: Key,
        workspace: &str,
        note: &RemoteNote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (workspace, name) = (workspace.to_string(), note.name.clone());
        let done = move |text: String, home: &mut Home, cx: &mut Context<Home>| {
            home.nucleus_act(key, &workspace, NucleusAction::Text { note: name.clone(), text }, cx);
        };
        self.write("Edit note", &note.text, "", done, window, cx);
    }
}
