use gpui::App;

use super::{Answer, done, find, guest, later, text_argument};
use crate::connections::{self, Reach, talks};
use crate::store;

const TALK: &str = "Run `nucli talk <workspace> [--on <talk>] '<message>'`.";
const REPLY: &str = "Run `nucli reply <talk> [--later] [--idea <idea>] '<answer>'`.";

fn option(args: &mut Vec<String>, flag: &str) -> Option<String> {
    let at = args.iter().take(4).position(|arg| arg == flag)?;
    let taken: Vec<String> = args.drain(at..(at + 2).min(args.len())).collect();
    taken.into_iter().nth(1)
}

pub fn held(caller: Option<&str>, cx: &mut App) -> Option<talks::Talk> {
    let workspace = store::store(cx).read(cx).nucleus_of(caller?)?.id.clone();
    talks::held(&workspace, cx)
}

pub fn refusal(workspace: &str, caller: &str, args: &[String], away: bool, cx: &mut App) -> Option<String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let what = match words.as_slice() {
        _ if away && !guest::reads(args) => "work in another workspace",
        _ if away => return None,
        ["land", ..] => "landing a branch",
        ["open", ..] => "adding a project",
        ["keys", ..] => "pressing keys in a tab",
        ["talk", ..] => "asking another workspace",
        ["idea", "answer", ..] => "answering a question of an agent",
        ["idea", "remove", ..] => "removing ideas",
        ["close", tab, ..] => {
            let entity = find(Some(caller), Some(&tab.to_string()), cx).ok()?;
            entity.read(cx).launched_by.is_none().then_some("closing an agent of your user")?
        }
        _ => return None,
    };
    let talk = talks::held(workspace, cx)?;
    Some(format!(
        "Not done: {what} waits for your user, because the Nucleus of {} started this turn. Ask them: it works once they wrote or answered here.",
        talks::place(&talk.with, cx)
    ))
}

pub fn talk(workspace: &str, all: Vec<Reach>, args: &[String], cx: &mut App) -> Answer {
    start(workspace, all, args, cx).unwrap_or_else(|error| done(Err(error)))
}

fn start(workspace: &str, all: Vec<Reach>, args: &[String], cx: &mut App) -> Result<Answer, String> {
    let mut args = args.to_vec();
    let on = option(&mut args, "--on");
    let (wanted, text) = args.split_first().ok_or(TALK)?;
    let reach = connections::pick(all, wanted)?;
    let text = super::unescape(&text_argument(text).map_err(|_| TALK)?);
    let talk = talks::opening(workspace, &reach, on.as_deref(), &text, cx)?;
    let words = vec!["talk".to_string(), talk.id.clone(), text];
    let link = match reach.end.key() {
        Some(key) => match guest::reachable(key, &reach, workspace, &words, cx) {
            Ok(uplink) => Some((key, uplink)),
            Err(answer) => return Ok(answer),
        },
        None => None,
    };
    let store = store::store(cx);
    let (id, own, place) = (talk.id.clone(), workspace.to_string(), reach.place());
    let before = store.read(cx).talks.iter().find(|known| known.workspace == own && known.id == id).cloned();
    store.update(cx, |store, cx| store.put_talk(&own, &id, Some(talk), cx));
    let settle = move |result: Result<String, String>, cx: &mut App| match result {
        Ok(_) => Ok(format!(
            "Asked {place} in talk {id}. The answer comes by itself as a [nucli] line: do not wait for it and do not ask again."
        )),
        Err(error) => {
            store::store(cx).update(cx, |store, cx| store.put_talk(&own, &id, before, cx));
            Err(format!("Not asked: {error}"))
        }
    };
    let Some((key, uplink)) = link else {
        let result = guest::answer(&reach.end.id, None, workspace, &words, cx)();
        return Ok(done(settle(result, cx)));
    };
    let from = workspace.to_string();
    Ok(later(
        async move |cx| {
            let result = guest::command(uplink, key, &reach, from, words, cx).await;
            cx.update(|cx| settle(result, cx))
        },
        cx,
    ))
}

pub fn reply(workspace: &str, args: &[String], cx: &mut App) -> Result<String, String> {
    let mut args = args.to_vec();
    let idea = option(&mut args, "--idea");
    let later = args.iter().take(2).position(|arg| arg == "--later").map(|at| args.remove(at)).is_some();
    let last = args.len() > 2 && args.last().is_some_and(|arg| arg == "--later");
    if last {
        args.pop();
    }
    let (id, text) = args.split_first().ok_or(REPLY)?;
    let text = super::unescape(&text_argument(text).map_err(|_| REPLY)?);
    talks::reply(workspace, id, later || last, idea.as_deref(), &text, cx)
}
