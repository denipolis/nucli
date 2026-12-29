use std::time::Duration;

use gpui::{App, AsyncApp, Context, Entity, Task, WeakEntity};
use nucli_core::modes::{self, PLAN, SKIP};

use crate::menu::Item;
use crate::session::Session;

pub const NEXT: &[u8] = b"\x1b[Z";
const TICK: Duration = Duration::from_millis(40);
const TICKS: usize = 50;
const SETTLE: Duration = Duration::from_millis(200);
const TOLD: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct Switch {
    pub target: Option<String>,
    pub refused: Option<String>,
    skip: bool,
}

pub fn skips(command: &[String]) -> bool {
    command.iter().any(|argument| {
        argument == "bypassPermissions"
            || argument.starts_with("--")
                && (argument.ends_with("dangerously-skip-permissions") || argument.ends_with("=bypassPermissions"))
    })
}

impl Session {
    pub fn modes(&self) -> Vec<String> {
        if self.remote.is_some() {
            return self.agent_info.as_ref().map(|info| info.modes.clone()).unwrap_or_default();
        }
        let known = self.agent().map(|agent| agent.modes).unwrap_or_default();
        known.iter().filter(|mode| **mode != SKIP || self.chat.switch.skip).map(ToString::to_string).collect()
    }

    pub fn read_mode(&self, lines: &[String]) -> Option<String> {
        crate::strip::mode(lines, self.agent().and_then(|agent| agent.modes.first().copied()))
    }

    pub fn note_skip(&mut self, started: Option<bool>, lines: &[String]) {
        let switch = &mut self.chat.switch;
        switch.skip = started.unwrap_or(switch.skip) || crate::strip::mode(lines, None).as_deref() == Some(SKIP);
    }

    fn mode_now(&self) -> Result<Option<String>, ()> {
        let lines = self.terminal.screen_lines();
        if self.chat.tasks.busy() || self.asked(&lines).is_some() {
            return Err(());
        }
        Ok(self.read_mode(&lines))
    }

    pub fn set_mode(&mut self, mode: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        if !self.modes().iter().any(|known| known == mode) {
            return Task::ready(Err(self.refusal(&format!("does not offer {mode} here"))));
        }
        self.chat.switch.refused = None;
        cx.notify();
        if self.chat.switch.target.replace(mode.to_string()).is_some() {
            return Task::ready(Ok(()));
        }
        cx.spawn(async move |session, cx| {
            let done = reach(&session, cx).await;
            let _ = session.update(cx, |session, cx| {
                session.chat.switch.target = None;
                session.chat.switch.refused = done.clone().err();
                cx.notify();
                if done.is_err() {
                    cx.spawn(async move |session, cx| {
                        cx.background_executor().timer(TOLD).await;
                        let _ = session.update(cx, |session, cx| {
                            session.chat.switch.refused = None;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            });
            done
        })
    }

    fn refusal(&self, what: &str) -> String {
        format!("{} {what}", self.agent().map_or("The agent", |agent| agent.name))
    }
}

async fn shown(session: &WeakEntity<Session>, cx: &mut AsyncApp, before: Option<&str>) -> Option<String> {
    let mut left = TICKS;
    while left > 0 {
        match session.read_with(cx, |session, _| session.mode_now()).ok()? {
            Ok(Some(now)) if before != Some(now.as_str()) => return Some(now),
            Ok(_) => left -= 1,
            Err(()) => {}
        }
        cx.background_executor().timer(TICK).await;
    }
    None
}

async fn reach(session: &WeakEntity<Session>, cx: &mut AsyncApp) -> Result<(), String> {
    let refused = |cx: &mut AsyncApp, what: String| {
        Err(session.read_with(cx, |session, _| session.refusal(&what)).unwrap_or(what))
    };
    let mut route: Option<(String, String)> = None;
    loop {
        let Some(now) = shown(session, cx, None).await else {
            return refused(cx, "shows no mode now".into());
        };
        let wanted = |session: &Session| (session.chat.switch.target.clone().unwrap_or_default(), session.modes());
        let Ok((target, cycle)) = session.read_with(cx, |session, _| wanted(session)) else { return Ok(()) };
        if now == target {
            cx.background_executor().timer(SETTLE).await;
            let kept = |session: &Session| {
                session.mode_now() != Ok(Some(now.clone())) || session.chat.switch.target.as_ref() != Some(&now)
            };
            match session.read_with(cx, |session, _| kept(session)) {
                Ok(true) => continue,
                _ => return Ok(()),
            }
        }
        if modes::crosses(&cycle, &now, &target) {
            return refused(cx, format!("goes from {now} to {target} only through {SKIP}"));
        }
        match &route {
            Some((goal, start)) if *goal == target && *start == now => {
                return refused(cx, format!("does not offer {target} here"));
            }
            Some((goal, _)) if *goal == target => {}
            _ => route = Some((target, now.clone())),
        }
        let pressed = session.update(cx, |session, _| {
            let same = session.mode_now() == Ok(Some(now.clone()));
            if same {
                session.terminal.write(NEXT);
            }
            same
        });
        if !matches!(pressed, Ok(true)) {
            continue;
        }
        let Some(next) = shown(session, cx, Some(&now)).await else {
            return refused(cx, format!("stays in {now} for now"));
        };
        let _ = session.update(cx, |session, _| match next == SKIP {
            true => session.chat.switch.skip = true,
            false if now == PLAN => session.chat.switch.skip = false,
            false => {}
        });
    }
}

pub fn menu(entity: &Entity<Session>, cx: &App) -> Vec<Item> {
    let session = entity.read(cx);
    let cycle = session.modes();
    let now = session.chat.mode.clone().or_else(|| cycle.first().cloned()).unwrap_or_default();
    let mut items = vec![Item::Header("Mode".into())];
    items.extend(modes::choices(&cycle, &now).into_iter().map(|choice| {
        let label = format!("{} {}", if choice.current { "✓" } else { " " }, choice.name);
        if !choice.open {
            return Item::Off { label: label.into(), detail: format!("only after {SKIP}").into() };
        }
        let (session, mode) = (entity.downgrade(), choice.name);
        crate::menu::action(label, move |view, _, cx| {
            let Some(session) = session.upgrade() else { return };
            if session.read(cx).remote.is_some() {
                let (id, mode) = (session.read(cx).id.clone(), mode.clone());
                let action = crate::uplink::protocol::TabAction::Mode { mode };
                crate::uplink::remote_actions::tab_action(&view.workspace, &id, action, cx);
                return;
            }
            session.update(cx, |session, cx| session.set_mode(&mode, cx)).detach();
        })
    }));
    items
}

#[cfg(test)]
mod tests {
    use super::skips;

    #[test]
    fn knows_a_start_that_can_skip_permissions() {
        let command = |words: &str| words.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(skips(&command("claude --dangerously-skip-permissions")));
        assert!(skips(&command("claude --allow-dangerously-skip-permissions --resume x")));
        assert!(skips(&command("claude --permission-mode bypassPermissions")));
        assert!(skips(&command("claude --permission-mode=bypassPermissions")));
        assert!(!skips(&command("claude --permission-mode plan")));
        assert!(!skips(&["claude".into(), "what does dangerously-skip-permissions".into()]));
    }
}
