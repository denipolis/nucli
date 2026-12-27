use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

#[cfg(target_os = "ios")]
mod ios;

#[cfg(target_os = "ios")]
pub use ios::{active, keep, settled};

static PRESSES: OnceLock<Mutex<UnboundedSender<Press>>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq)]
pub struct Press {
    pub id: String,
    pub action: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    Plain,
    Danger,
    Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub id: String,
    pub title: String,
    pub style: Style,
}

pub fn presses() -> UnboundedReceiver<Press> {
    let (sender, receiver) = unbounded();
    let _ = PRESSES.set(Mutex::new(sender));
    #[cfg(target_os = "ios")]
    ios::listen();
    receiver
}

pub fn pressed(press: Press) {
    if let Some(sender) = PRESSES.get().and_then(|sender| sender.lock().ok()) {
        let _ = sender.unbounded_send(press);
    }
}

#[cfg(not(target_os = "ios"))]
pub fn active() -> bool {
    true
}

#[cfg(not(target_os = "ios"))]
pub fn keep(_on: bool) {}

#[cfg(not(target_os = "ios"))]
pub fn settled() {}

pub fn post(title: &str, place: &str, text: &str, id: &str, answers: &[Answer]) {
    if std::env::var_os("NUCLI_CONTROL").is_some() {
        eprintln!("ALERT {id} {title:?} {place:?} {text:?} {answers:?}");
    }
    #[cfg(target_os = "ios")]
    ios::post(title, place, text, id, answers);
}
