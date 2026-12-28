use std::time::Duration;

use gpui::{AsyncApp, Context, WeakEntity, Window};
use nucli_core::session::Activity;
use nucli_core::uplink::protocol::ChatRole;
use nucli_core::uplink::wire::{self, Key};

use crate::alerts::{self, Answer, Press, Style};
use crate::home::Home;
use crate::mirror::Grid;
use crate::question::{self, Question};

const STEP: Duration = Duration::from_millis(250);
const READING: usize = 8;
const SENDING: usize = 80;
const LEAVING: Duration = Duration::from_secs(2);
const OPTIONS: usize = 6;
const CONTEXT: usize = 4;
const ANSWER: usize = 220;

#[derive(Debug, Clone, Default)]
pub struct Post {
    pub key: Key,
    pub tab: String,
    pub title: String,
    pub place: String,
    pub text: String,
    pub finished: bool,
}

enum Outcome {
    Sent,
    Later,
    Failed(&'static str),
}

fn answers(question: &Question) -> Vec<Answer> {
    if question.choices.iter().any(|choice| choice.checked.is_some()) {
        return Vec::new();
    }
    let last = question.choices.len().saturating_sub(1);
    let choices = question.choices.iter().enumerate();
    let typed = |label: &str| label.starts_with("Type ") || label.starts_with("Chat about");
    let answer = |(index, choice): (usize, &question::Choice)| {
        let (title, style) = match question.permission() {
            true if index == 0 => ("Allow", Style::Plain),
            true if index == last => ("Deny", Style::Danger),
            true => ("Always", Style::Plain),
            false => (choice.label.as_str(), Style::Plain),
        };
        Answer { id: format!("choose {index} {}", choice.label), title: title.to_string(), style }
    };
    choices.filter(|(_, choice)| !typed(&choice.label)).take(OPTIONS).map(answer).collect()
}

fn start_of(answer: &str) -> String {
    let mut code = false;
    let prose = answer.lines().filter(|line| {
        let fence = line.trim_start().starts_with("```");
        code ^= fence;
        !code && !fence
    });
    let prose = prose.map(|line| line.trim_start().trim_start_matches('#')).collect::<Vec<_>>().join(" ");
    let prose = prose.replace("**", "").replace('`', "");
    let mut start = String::new();
    for word in prose.split_whitespace() {
        if start.chars().count() + word.chars().count() > ANSWER {
            return start + "…";
        }
        if !start.is_empty() {
            start.push(' ');
        }
        start.push_str(word);
    }
    start
}

fn words(question: &Question) -> String {
    let lines: Vec<&str> = question
        .context
        .iter()
        .map(|line| line.trim())
        .filter(|line| line.chars().any(char::is_alphanumeric))
        .collect();
    let shown = lines.len().saturating_sub(CONTEXT);
    let asked = Some(question.text.as_str()).filter(|text| !text.is_empty());
    lines[shown..].iter().copied().chain(asked).collect::<Vec<_>>().join("\n")
}

impl Post {
    fn send(&self, text: &str, answers: &[Answer]) {
        let id = format!("{} {}", wire::encode_key(&self.key), self.tab);
        alerts::post(&self.title, &self.place, text, &id, answers);
    }
}

async fn attempt(
    home: &WeakEntity<Home>,
    key: Key,
    tab: &str,
    action: &str,
    text: &str,
    cx: &mut AsyncApp,
) -> Result<(), &'static str> {
    let mut problem = "The computer could not be reached.";
    for _ in 0..SENDING {
        match home.update(cx, |home, cx| home.carry_out(key, tab, action, text, cx)) {
            Ok(Outcome::Sent) => return Ok(()),
            Ok(Outcome::Failed(reason)) => {
                problem = reason;
                break;
            }
            Ok(Outcome::Later) => cx.background_executor().timer(STEP).await,
            Err(_) => break,
        }
    }
    let _ = home.update(cx, |home, _| home.telling.remove(&(key, tab.to_string())));
    Err(problem)
}

impl Home {
    pub fn question_of(&self, key: Key, tab: &str, cx: &Context<Self>) -> Option<(Grid, Question)> {
        let screen = self.mirrors.get(&(key, tab.to_string()))?.read(cx).screen();
        let question = question::read(&screen)?;
        Some((screen, question))
    }

    fn waiting(&self, key: Key, tab: &str, cx: &Context<Self>) -> Option<bool> {
        let online = self.link.read(cx).online.get(&key)?;
        let tab = online.catalog.tab(tab)?;
        Some(tab.running && tab.activity == Activity::Waiting)
    }

    fn last_answer(&self, place: &(Key, String), cx: &Context<Self>) -> Option<String> {
        let chat = self.link.read(cx).chats.get(place).filter(|chat| chat.synced)?;
        let last = &chat.messages.last()?.message;
        (last.role == ChatRole::Assistant).then(|| start_of(&last.text)).filter(|text| !text.is_empty())
    }

    pub fn notify(&mut self, post: Post, cx: &mut Context<Self>) {
        let control = self.link.read(cx).control(&post.key);
        if !control || self.waiting(post.key, &post.tab, cx) != Some(true) {
            let reply = Answer { id: "reply".into(), title: "Reply".into(), style: Style::Text };
            let talks = self.link.read(cx).chat_capable(&post.key, &post.tab);
            let answers = if control && talks { vec![reply] } else { Vec::new() };
            if !talks || !post.finished {
                return post.send(&post.text, &answers);
            }
            cx.spawn(async move |this, cx| {
                let place = (post.key, post.tab.clone());
                let _ = this.update(cx, |home, cx| {
                    home.telling.insert(place.clone());
                    home.follow(cx);
                    home.link.update(cx, |link, _| link.read_chat(place.0, place.1.clone()));
                });
                let mut said = None;
                for _ in 0..READING {
                    cx.background_executor().timer(STEP).await;
                    said = this.update(cx, |home, cx| home.last_answer(&place, cx)).ok().flatten();
                    if said.is_some() {
                        break;
                    }
                }
                post.send(said.as_deref().unwrap_or(&post.text), &answers);
                let _ = this.update(cx, |home, cx| {
                    home.telling.remove(&place);
                    home.follow(cx);
                });
            })
            .detach();
            return;
        }
        cx.spawn(async move |this, cx| {
            for _ in 0..READING {
                cx.background_executor().timer(STEP).await;
                let Ok(found) = this.update(cx, |home, cx| home.question_of(post.key, &post.tab, cx)) else { return };
                if let Some((_, question)) = found {
                    return post.send(&words(&question), &answers(&question));
                }
            }
            post.send(&post.text, &[]);
        })
        .detach();
    }

    pub fn pressed(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, tab)) = press.id.split_once(' ') else { return alerts::settled() };
        let Some(key) = wire::decode_key(key) else { return alerts::settled() };
        let tab = tab.to_string();
        let Some(action) = press.action else { return self.open(key, tab, window, cx) };
        cx.spawn(async move |this, cx| {
            let Err(problem) = attempt(&this, key, &tab, &action, &press.text, cx).await else {
                return alerts::settled();
            };
            let _ = this.update(cx, |home, cx| {
                let title = home
                    .link
                    .read(cx)
                    .online
                    .get(&key)
                    .and_then(|online| Some(online.catalog.tab(&tab)?.title.clone()));
                let place = "Your answer was not sent".to_string();
                let title = title.unwrap_or_else(|| "Nucli".into());
                let post = Post { key, tab, title, place, text: problem.into(), finished: false };
                post.send(&post.text, &[]);
            });
            alerts::settled();
        })
        .detach();
    }

    pub fn deliver(&mut self, key: Key, tab: String, text: String, done: &'static str, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let sent = attempt(&this, key, &tab, "reply", &text, cx).await;
            let _ = this.update(cx, |home, cx| {
                if sent.is_err() {
                    home.add_to_draft(key, &tab, &text, cx);
                }
                match sent {
                    Ok(()) => home.say(done),
                    Err(problem) => home.say(format!("{problem} The text waits in the message field.")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn carry_out(&mut self, key: Key, tab: &str, action: &str, text: &str, cx: &mut Context<Self>) -> Outcome {
        let Some(waiting) = self.waiting(key, tab, cx) else { return Outcome::Later };
        if !self.link.read(cx).control(&key) {
            return Outcome::Failed("This phone may only view this computer.");
        }
        if action == "reply" {
            if waiting {
                return Outcome::Failed("The agent asks something now.");
            }
            return match text.trim() {
                "" => Outcome::Sent,
                text => self.tell(key, tab, text, cx),
            };
        }
        let chosen = action.strip_prefix("choose ").and_then(|rest| rest.split_once(' '));
        let Some((index, label)) = chosen.and_then(|(index, label)| Some((index.parse::<usize>().ok()?, label))) else {
            return Outcome::Failed("The question has changed.");
        };
        match self.question_of(key, tab, cx) {
            Some(_) if self.choose(key, tab, index, label, cx) => Outcome::Sent,
            None if waiting => Outcome::Later,
            _ => Outcome::Failed("The question has changed."),
        }
    }

    fn tell(&mut self, key: Key, tab: &str, text: &str, cx: &mut Context<Self>) -> Outcome {
        let place = (key, tab.to_string());
        if self.telling.insert(place.clone()) {
            self.follow(cx);
        }
        let Some(mirror) = self.mirrors.get(&place).filter(|mirror| mirror.read(cx).takes_text()) else {
            return Outcome::Later;
        };
        let mirror = mirror.clone();
        let text = self.with_reactions(key, tab, text, cx);
        if let Some(rest) = self.say_to(&mirror, &text, cx) {
            self.add_to_draft(key, tab, &rest, cx);
        }
        self.link.read(cx).seen(key, tab);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVING).await;
            let _ = this.update(cx, |home, cx| {
                home.telling.remove(&place);
                home.follow(cx);
            });
        })
        .detach();
        Outcome::Sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Question {
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        lines.resize(30, String::new());
        question::read(&Grid { lines, cursor: None, application: false }).unwrap()
    }

    #[test]
    fn shows_the_start_of_an_answer_without_its_marks() {
        let answer = "## Done\n\nThe **tiles** stay in `cache.ts`:\n\n```ts\nconst days = 14\n```\n\nTests pass.";
        assert_eq!(start_of(answer), "Done The tiles stay in cache.ts: Tests pass.");
        let long = start_of(&"harbor ".repeat(60));
        assert!(long.ends_with("harbor…") && long.chars().count() <= ANSWER + 1);
    }

    #[test]
    fn puts_the_options_of_a_question_on_buttons() {
        let rule = "─".repeat(40);
        let asked = read(&format!(
            "{rule}\n ☐ Queue\n\nWhere should the queue live?\n\n❯ 1. Postgres\n  2. Redis\n     One more service\n  3. Type something.\n{rule}\n  4. Chat about this\n\nEnter to select · Esc to cancel"
        ));
        let shown: Vec<_> = answers(&asked).into_iter().map(|answer| (answer.id, answer.title)).collect();
        let pair = |id: &str, title: &str| (id.to_string(), title.to_string());
        assert_eq!(shown, [pair("choose 0 Postgres", "Postgres"), pair("choose 1 Redis", "Redis")]);
        assert_eq!(words(&asked), "☐ Queue\nWhere should the queue live?");
    }
}
