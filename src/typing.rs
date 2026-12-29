use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use gpui::{AsyncApp, Context, Task, WeakEntity};
use nucli_core::prompt::shows;

use crate::agents::AgentKind;
use crate::chat::Sent;
use crate::messages::Role;
use crate::session::{Activity, Session};
use crate::terminal::{keys, now_ms};
use crate::transcript::Format;

const STEP: Duration = Duration::from_millis(150);
const ECHO: u64 = 5000;
const AGAIN: u64 = 2000;
const SILENT: u64 = 30000;
const TRIES: usize = 3;
const RETYPED: usize = 7;

#[derive(Default)]
pub struct Typing {
    turns: Arc<()>,
    last: Option<Task<()>>,
}

impl Typing {
    fn turn(&self) -> Arc<()> {
        self.turns.clone()
    }

    pub fn busy(&self) -> bool {
        Arc::strong_count(&self.turns) > 1
    }

    pub fn watch(&self) -> Weak<()> {
        Arc::downgrade(&self.turns)
    }
}

struct Paste {
    ok: bool,
    answers: bool,
    at: u64,
    before: Option<String>,
}

enum Entered {
    Gone,
    Wait,
    Stands(Option<(PathBuf, Format)>),
}

impl Session {
    pub fn type_message(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.reset_nucleus(text, cx) {
            return;
        }
        self.type_message_with(&[], text, |_, _| {}, cx);
    }

    pub fn type_answer(&mut self, text: &str, cx: &mut Context<Self>) {
        let answers = self.asked(&self.terminal.screen_lines()).is_some();
        self.type_text(&[], text, answers, |_, _| {}, cx);
    }

    pub fn type_message_with(
        &mut self,
        images: &[String],
        text: &str,
        dispatched: impl FnOnce(bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.type_text(images, text, false, dispatched, cx);
    }

    fn type_text(
        &mut self,
        images: &[String],
        text: &str,
        answers: bool,
        dispatched: impl FnOnce(bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let mirrored = self.chat.mirror.take().is_some();
        if mirrored {
            self.terminal.write(&[5, 21]);
        }
        let empty = self.draft().is_none();
        let ready = !self.is_offline() && !self.typing.busy() && !self.holds_enter() && self.takes_text();
        let free = answers || ready && empty && !self.covered(text);
        let paste = free.then(|| Paste { answers, ..self.paste_message(images, text) });
        let (images, text) = (images.to_vec(), text.to_owned());
        let earlier = if answers { None } else { self.typing.last.take() };
        let turn = self.typing.turn();
        let task = cx.spawn(async move |this, cx| {
            if let Some(earlier) = earlier {
                earlier.await;
            }
            deliver(&this, cx, paste, mirrored, &images, &text, dispatched).await;
            drop(turn);
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        match answers {
            true => task.detach(),
            false => self.typing.last = Some(task),
        }
    }

    fn paste_message(&mut self, images: &[String], text: &str) -> Paste {
        let mode = self.terminal.mode();
        let antigravity = self.agent().is_some_and(|agent| agent.kind == AgentKind::Agy);
        let own = match text.strip_prefix('!').filter(|_| antigravity) {
            Some(command) => [b"!".to_vec(), keys::paste(command.trim_start(), mode)].concat(),
            None => keys::paste(text, mode),
        };
        let bytes: Vec<u8> = images.iter().flat_map(|image| keys::paste(image, mode)).chain(own).collect();
        let before = self.prompt();
        Paste { at: now_ms(), ok: self.terminal.dispatch(&bytes), answers: false, before }
    }

    fn enter(&mut self) -> (bool, u64) {
        (self.terminal.dispatch(b"\r"), now_ms())
    }

    pub fn heard_since(&self, at: u64) -> bool {
        self.terminal.activity.last_output.load(Ordering::Acquire) > at
    }

    fn asks_over(&self, typed: &str) -> bool {
        let lines = self.terminal.screen_lines();
        self.asked(&lines).is_some_and(|(top, last)| !shows(&lines[top..=last], typed))
    }

    pub(crate) fn covered(&self, text: &str) -> bool {
        let own = self.chat.own_texts();
        self.running_agent.is_some() && self.asks_over(text) && own.iter().all(|own| self.asks_over(own))
    }

    fn may_enter(&self, text: &str, paste: &Paste) -> bool {
        if self.asks_over(text) {
            return false;
        }
        let now = self.prompt();
        let waited = now_ms().saturating_sub(paste.at);
        now.is_none()
            || !self.is_running()
            || now != paste.before
            || waited >= ECHO && (self.remote.is_some() || self.heard_since(paste.at))
            || waited >= SILENT
    }

    fn entered(&self, typed: &str, at: u64, shown: bool) -> Entered {
        let waited = now_ms().saturating_sub(at);
        let redraws = !self.heard_since(at) || self.heard_since(now_ms().saturating_sub(AGAIN));
        let unseen = !shown && self.activity == Activity::Idle && self.prompt().is_some() && redraws && waited < SILENT;
        if self.remote.is_some() || !self.is_running() || !self.stands(typed) && !unseen {
            Entered::Gone
        } else if unseen && !self.stands(typed)
            || self.holds_enter()
            || waited < AGAIN
            || !self.heard_since(at) && waited < SILENT
        {
            Entered::Wait
        } else {
            let info = self.agent_info.as_ref();
            Entered::Stands(
                info.and_then(|info| Some((info.transcript.clone()?, crate::agent_info::format(&info.agent)?))),
            )
        }
    }
}

async fn deliver(
    this: &WeakEntity<Session>,
    cx: &mut AsyncApp,
    paste: Option<Paste>,
    mirrored: bool,
    images: &[String],
    text: &str,
    dispatched: impl FnOnce(bool, &mut Context<Session>) + 'static,
) -> Option<()> {
    let since = now_ms();
    let mut aside = mirrored.then_some((since, None));
    let typed = Sent::typed_as(images, text).typed();
    let mut paste = match paste {
        Some(paste) => paste,
        None => loop {
            let free = this.update(cx, |session, cx| {
                let ready = session.takes_text() || now_ms().saturating_sub(since) >= SILENT;
                if !ready || session.is_offline() || session.holds_enter() || session.covered(&typed) {
                    return None;
                }
                let (at, _) = aside.get_or_insert_with(|| (now_ms(), session.set_aside(&typed, cx)));
                let stale = now_ms().saturating_sub(*at) < AGAIN && session.draft().is_some();
                (!stale).then(|| session.paste_message(images, text))
            });
            if let Some(paste) = free.ok()? {
                break paste;
            }
            cx.background_executor().timer(STEP).await;
        },
    };
    let answers = paste.answers;
    let mut covered = false;
    loop {
        cx.background_executor().timer(STEP).await;
        let ready = this.update(cx, |session, _| {
            if answers {
                return true;
            }
            let over = session.asks_over(text);
            if over || session.is_offline() {
                paste.at = now_ms();
            }
            covered |= over;
            if over || session.is_offline() {
                return false;
            }
            let empty = session.prompt().is_some_and(|now| Some(now) == paste.before);
            if covered && empty && session.is_running() {
                if now_ms().saturating_sub(paste.at) >= AGAIN && session.heard_since(paste.at) {
                    paste = session.paste_message(images, text);
                    covered = false;
                }
                return false;
            }
            session.may_enter(text, &paste)
        });
        if ready.ok()? {
            break;
        }
    }
    let ok = paste.ok;
    let (at, shown) = this
        .update(cx, |session, cx| {
            let shown = session.prompt() != paste.before;
            let (entered, at) = session.enter();
            dispatched(ok && entered, cx);
            (at, shown)
        })
        .ok()?;
    if answers {
        return None;
    }
    settle(this, cx, &typed, paste.at, at, shown).await;
    let draft = aside.and_then(|(_, draft)| draft)?;
    this.update(cx, |session, cx| session.put_back(draft, &typed, cx)).ok()?;
    for _ in 0..RETYPED {
        cx.background_executor().timer(STEP).await;
        if this.update(cx, |session, _| session.draft().is_some()).ok()? {
            break;
        }
    }
    None
}

async fn settle(
    this: &WeakEntity<Session>,
    cx: &mut AsyncApp,
    typed: &str,
    since: u64,
    mut at: u64,
    mut shown: bool,
) -> Option<()> {
    for tries in 1..=TRIES {
        let source = loop {
            cx.background_executor().timer(STEP).await;
            match this.update(cx, |session, _| session.entered(typed, at, shown)).ok()? {
                Entered::Gone => return None,
                Entered::Wait => {}
                Entered::Stands(source) => break source,
            }
        };
        shown = true;
        let own = typed.to_string();
        let taken = cx.background_executor().spawn(async move {
            source.is_some_and(|(path, format)| {
                let mut own = Sent::typed_as(&[], &own);
                own.at = since;
                let messages = crate::messages::read(&path, format);
                messages.iter().any(|message| message.role == Role::User && own.taken_by(message))
            })
        });
        if taken.await || tries == TRIES {
            return None;
        }
        at = this.update(cx, |session, _| session.stands(typed).then(|| session.enter().1)).ok()??;
    }
    None
}
