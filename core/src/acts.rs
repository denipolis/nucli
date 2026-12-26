use std::borrow::Cow;
use std::collections::HashMap;

use gpui::Hsla;

use crate::icons;
use crate::ideas::Status;
use crate::theme::Theme;

mod event;
mod shell;

pub use event::{Event, event, headlines};

type Words = Cow<'static, str>;

pub const SENT: &str = "\u{2197}";
pub const MARK: &str = " Its report follows";
pub const WORDS: &str = " Its words follow";
pub const OPENING: &str = "In reply to ";
pub const RESTARTED: &str = "[nucli] Nucli restarted in the middle of your turn, which also stopped the commands it was running. Continue where you stopped.";
pub const CUT: &str = "[nucli] An error of the network or the server cut your turn. Continue where you stopped.";
pub const FAILED: &str = "an error cut its turn before the end";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    None,
    Tab(String),
    Idea(String, Option<String>),
    Named(String),
}

impl Subject {
    fn id(&self) -> Option<&str> {
        match self {
            Subject::Tab(id) | Subject::Idea(id, _) => Some(id),
            _ => None,
        }
    }

    fn unread(&self) -> bool {
        self.id().is_some_and(|id| id.contains(['…', '$']))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Act {
    pub icon: &'static str,
    pub running: Words,
    pub done: Words,
    pub failed: Words,
    pub quiet: bool,
    pub subject: Subject,
    pub text: Option<String>,
    pub about: Option<String>,
    pub title: Option<String>,
}

impl Act {
    fn new(icon: &'static str, running: impl Into<Words>, done: impl Into<Words>, failed: impl Into<Words>) -> Self {
        Act {
            icon,
            running: running.into(),
            done: done.into(),
            failed: failed.into(),
            quiet: false,
            subject: Subject::None,
            text: None,
            about: None,
            title: None,
        }
    }

    fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    fn on(mut self, subject: Subject) -> Self {
        self.subject = subject;
        self
    }

    fn tab(self, id: &str) -> Self {
        self.on(Subject::Tab(id.into()))
    }

    fn idea(self, id: &str) -> Self {
        self.on(Subject::Idea(id.into(), None))
    }

    fn titled(mut self, title: &str) -> Self {
        self.title = Some(title.into());
        self
    }

    fn saying(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into()).filter(|text| !text.trim().is_empty());
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Stopped,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Words(String),
    Name(Subject),
}

fn pieces(words: &str, subject: &Subject) -> Vec<Piece> {
    let Some((before, after)) = words.split_once("{}") else { return vec![Piece::Words(words.into())] };
    let words = |words: &str| (!words.is_empty()).then(|| Piece::Words(words.into()));
    words(before).into_iter().chain([Piece::Name(subject.clone())]).chain(words(after)).collect()
}

pub fn line(acts: &[Act], outcome: Outcome) -> Vec<Piece> {
    let quiet = acts.iter().all(|act| act.quiet);
    let acts: Vec<&Act> = acts.iter().filter(|act| quiet || !act.quiet).collect();
    let Some(first) = acts.first() else { return Vec::new() };
    let same = acts.iter().all(|act| act.done == first.done && act.subject == first.subject);
    match outcome {
        Outcome::Running | Outcome::Stopped if same => pieces(&format!("{}…", first.running), &first.subject),
        Outcome::Running | Outcome::Stopped => vec![Piece::Words(format!("Running {} steps…", acts.len()))],
        Outcome::Failed if same => pieces(&first.failed, &first.subject),
        Outcome::Failed => vec![Piece::Words(format!("Some of {} steps failed", acts.len()))],
        Outcome::Done => pieces(&first.done, &first.subject),
    }
}

const SHORT: usize = 24;

pub fn short(name: &str) -> String {
    let name = name.rsplit_once(" · ").map_or(name, |(name, _)| name).trim();
    if name.chars().count() <= SHORT {
        return name.into();
    }
    if let Some((head, _)) = name.split_once(": ").filter(|(head, _)| (8..=SHORT).contains(&head.chars().count())) {
        return head.into();
    }
    let cut: String = name.chars().take(SHORT).collect();
    let whole = name.chars().nth(SHORT) == Some(' ');
    let end = cut.rfind(' ').filter(|end| !whole && *end >= SHORT / 2).unwrap_or(cut.len());
    format!("{}…", cut[..end].trim_end_matches([' ', ',', ':', '-']))
}

pub fn icon(acts: &[Act]) -> &'static str {
    acts.iter().find(|act| !act.quiet).or(acts.first()).map_or(icons::NUCLEUS, |act| act.icon)
}

pub fn color(icon: &str, theme: &Theme) -> Hsla {
    match icon {
        icons::CHECK => theme.green,
        icons::QUESTION | icons::WARNING | icons::REVIEW => theme.yellow,
        icons::CLOSE | icons::CROSS | icons::TRASH | icons::EYE_CLOSED => theme.muted,
        icons::EYE => theme.faint,
        icons::LIMITS => theme.orange,
        _ => theme.blue,
    }
}

const REFUSED: [&str; 14] = [
    "Not asked: ",
    "Not done: ",
    "nucli: ",
    "The message did not reach ",
    "No tab ",
    "No idea ",
    "No note ",
    "No project ",
    "No agent profile ",
    "Not started: ",
    "Unknown key ",
    "That is your own tab.",
    "The project's working tree has uncommitted changes ",
    "Only the ",
];

const STATES: [&str; 5] =
    ["shows a question", "has exited", "is gone", "has no worktree of its own", "is still working: "];

const SAID: [&str; 7] = ["Exit code ", "Sent to ", "Typed into ", "Started ", "Closed ", "Landed ", "Pressed "];

fn refusal(output: &str) -> Option<&str> {
    let tab = |line: &str| {
        let state = line.strip_prefix("Tab ").and_then(|rest| rest.split_once(' '));
        state.is_some_and(|(_, state)| STATES.iter().any(|known| state.starts_with(known)))
    };
    let conflict = |line: &str| line.contains(" does not rebase cleanly ") || line.contains(" does not merge cleanly ");
    output
        .lines()
        .map(str::trim)
        .find(|line| REFUSED.iter().any(|start| line.starts_with(start)) || tab(line) || conflict(line))
}

pub fn refused(acts: &[Act], output: &str) -> bool {
    acts.iter().any(|act| !act.quiet) && refusal(output).is_some()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    words: String,
    about: Option<Subject>,
}

pub fn reason(output: &str) -> Option<Reason> {
    let lines = || output.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = refusal(output).or_else(|| lines().find(|line| !SAID.iter().any(|start| line.starts_with(start))));
    let Some(line) = line else {
        let code = lines().find_map(|line| line.strip_prefix("Exit code "))?;
        return Some(Reason { words: format!("the command ended with exit code {code}"), about: None });
    };
    let line = line.strip_prefix("nucli: ").unwrap_or(line);
    let starts = ["Not started: ", "Not asked: ", "Not done: "];
    let line = starts.iter().find_map(|start| line.strip_prefix(start)).unwrap_or(line);
    let line = line.split(". ").next().unwrap_or(line).trim_end_matches('.');
    let told = |words: String, about| Some(Reason { words, about });
    if let Some((_, files)) = line.split_once("(conflicts in ") {
        return told(format!("conflicts in {}", files.split(')').next().unwrap_or(files)), None);
    }
    let head = line.split_once(": ").map(|(head, _)| head).filter(|head| head.split(' ').count() > 2).unwrap_or(line);
    let missing = |start: &str| Some(head.strip_prefix(start)?.trim_end_matches(" here"));
    if let Some(id) = missing("No tab ") {
        let kind = if hexadecimal(id) { "id" } else { "name" };
        return told(format!("no open tab has the {kind} {{}}"), Some(Subject::Tab(id.into())));
    }
    if let Some(id) = missing("No idea ") {
        return told("no idea has the id {}".into(), Some(Subject::Idea(id.into(), None)));
    }
    if let Some(rest) = missing("No ") {
        return told(format!("there is no {rest}"), None);
    }
    if let Some((id, state)) = head.strip_prefix("Tab ").and_then(|rest| rest.split_once(' ')) {
        let state = if state.starts_with(STATES[0]) { STATES[0] } else { state };
        return told(format!("{{}} {state}"), Some(Subject::Tab(id.into())));
    }
    if let Some((id, state)) = head.strip_prefix("Idea ").and_then(|rest| rest.split_once(' ')) {
        return told(format!("{{}} {state}"), Some(Subject::Idea(id.into(), None)));
    }
    if let Some(id) = head.strip_prefix("The message did not reach ") {
        return told("the message did not arrive at {} within 5 seconds".into(), Some(Subject::Tab(id.into())));
    }
    if head == "That is your own tab" {
        return told("this is the agent's own tab".into(), None);
    }
    let (first, rest) = head.split_once(' ').unwrap_or((head, ""));
    let word = first.chars().skip(1).all(|letter| letter.is_lowercase() || letter == '\'') && first != "Nucli";
    told(if word { format!("{} {rest}", first.to_lowercase()).trim_end().into() } else { head.into() }, None)
}

pub fn read(input: &str, output: &str) -> Vec<Act> {
    if !input.contains("nucli") {
        return Vec::new();
    }
    let json = input.starts_with('{').then(|| serde_json::from_str::<serde_json::Value>(input).ok()).flatten();
    let command =
        json.as_ref().and_then(|json| ["command", "cmd", "CommandLine"].iter().find_map(|key| json[*key].as_str()));
    let commands = shell::commands(command.unwrap_or(input)).unwrap_or_default();
    let mut acts: Vec<Act> = commands.iter().map(|args| act(args)).collect();
    let lines = |start: &'static str| output.lines().filter_map(move |line| line.trim().strip_prefix(start));
    let started: Vec<&str> = lines("Started ").filter_map(|rest| rest.split_whitespace().next()).collect();
    settle(&mut acts, icons::ADD, "Starting ", &started, |act, id| act.subject = Subject::Tab(id.into()));
    let landed: Vec<&str> =
        lines("Landed ").filter_map(|rest| rest.split_once(" on ")?.1.split([' ', ';']).next()).collect();
    settle(&mut acts, icons::CHECK, "Landing ", &landed, |act, branch| {
        act.done = format!("{{}} is on {branch}").into()
    });
    let reached: Vec<&str> = lines("Sent to ")
        .chain(lines("Typed into "))
        .filter_map(|rest| rest.split([' ', ':', ';', '…']).next())
        .collect();
    settle(&mut acts, SENT, "Sending ", &reached, |act, id| {
        if act.subject.unread() {
            act.subject = Subject::Tab(id.into());
        }
    });
    let place = |rest: &'static str| lines(rest).filter_map(|line| Some(line.split_once(" in talk ")?.0));
    let named = |act: &mut Act, place: &str| act.subject = Subject::Named(place.into());
    settle(&mut acts, SENT, "Asking ", &place("Asked ").collect::<Vec<_>>(), named);
    let told: Vec<&str> = place("Told ").collect();
    let answered: Vec<&str> = place("Answered ").collect();
    settle(&mut acts, icons::REPLY, "Answering ", &answered, named);
    settle(&mut acts, icons::REPLY, "Answering ", &told, |act, place| {
        named(act, place);
        act.done = "Told {} that it takes a while".into();
    });
    if let ([act], Some(Reason { about: Some(about), .. })) = (acts.as_mut_slice(), reason(output))
        && act.subject.unread()
    {
        act.subject = about;
    }
    acts
}

fn settle(acts: &mut [Act], icon: &str, running: &str, found: &[&str], change: impl Fn(&mut Act, &str)) {
    let mine: Vec<&mut Act> =
        acts.iter_mut().filter(|act| act.icon == icon && act.running.starts_with(running)).collect();
    if mine.len() == found.len() {
        mine.into_iter().zip(found).for_each(|(act, value)| change(act, value));
    }
}

fn status(name: &str) -> Words {
    match Status::parse(name) {
        Some(Status::Todo) => "to do".into(),
        Some(Status::Working) => "in progress".into(),
        Some(Status::Blocked) => "blocked".into(),
        Some(Status::Review) => "in review".into(),
        Some(Status::Done) => "done".into(),
        Some(Status::Dropped) => "not needed".into(),
        None => "moved".into(),
    }
}

fn key(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn flag<'a>(words: &[&'a str], names: &[&str]) -> Option<&'a str> {
    words.windows(2).find(|pair| names.contains(&pair[0])).map(|pair| pair[1])
}

fn plain<'a>(words: &[&'a str], takes: &[&str]) -> Vec<&'a str> {
    let mut rest = words.iter();
    let mut found = Vec::new();
    while let Some(word) = rest.next() {
        match word {
            word if takes.contains(word) => drop(rest.next()),
            word if word.starts_with("--") => {}
            word => found.push(*word),
        }
    }
    found
}

fn lines(text: &str) -> String {
    text.replace("\\n", "\n")
}

fn looked(what: &str) -> Act {
    Act::new(icons::EYE, format!("Looking at {what}"), format!("Looked at {what}"), format!("Could not look at {what}"))
        .quiet()
}

fn act(args: &[String]) -> Act {
    let mut words: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Some(at) = words.iter().position(|word| *word == "-w") {
        let place = words.drain(at..(at + 2).min(args.len())).nth(1).unwrap_or_default();
        words.retain(|word| *word != "--direct");
        let act = act_on(&words);
        let there = |words: Words| Words::from(format!("{words} in {place}"));
        return Act { running: there(act.running), done: there(act.done), failed: there(act.failed), ..act };
    }
    act_on(&words)
}

fn act_on(words: &[&str]) -> Act {
    match words {
        ["workspaces", ..] => looked("the connected workspaces"),
        ["tabs", ..] => looked("running agents"),
        ["projects", ..] => looked("the projects"),
        ["agents", ..] => looked("agent profiles"),
        ["notes", ..] => looked("the notes"),
        ["read", tab, ..] => Act::new(icons::EYE, "Reading {}", "Read {}", "Could not read {}").quiet().tab(tab),
        ["screen", tab, ..] => looked("{}").tab(tab),
        ["send", tab, text @ ..] => {
            Act::new(SENT, "Sending to {}", "Sent to {}", "Not sent to {}").tab(tab).saying(text.join(" "))
        }
        ["new", rest @ ..] => started(rest),
        ["talk", place, rest @ ..] => Act::new(SENT, "Asking {}", "Asked {}", "Could not ask {}")
            .on(Subject::Named(place.to_string()))
            .saying(lines(&plain(rest, &["--on"]).join(" "))),
        ["reply", rest @ ..] => {
            let words = plain(rest, &["--idea"]);
            let (talk, text) = words.split_first().unwrap_or((&"", &[]));
            Act::new(icons::REPLY, "Answering {}", "Answered {}", "Could not answer {}")
                .on(Subject::Named(format!("talk {talk}")))
                .saying(lines(&text.join(" ")))
        }
        ["land", tab, ..] => Act::new(icons::CHECK, "Landing {}", "Landed {}", "Could not land {}").tab(tab),
        ["keys", tab, keys @ ..] => {
            let keys = keys.iter().map(|name| key(name)).collect::<Vec<_>>().join(" ");
            let done =
                if keys.chars().count() > 24 { "Pressed keys in {}".into() } else { format!("Pressed {keys} in {{}}") };
            Act::new(icons::KEYBOARD, "Pressing keys in {}", done, "Could not press keys in {}").tab(tab)
        }
        ["close", tab, ..] => Act::new(icons::CLOSE, "Closing {}", "Closed {}", "Could not close {}").tab(tab),
        ["review", rest @ ..] => {
            let note = plain(rest, &["-p", "--project", "--check", "--option"]).first().copied().unwrap_or_default();
            Act::new(icons::REVIEW, "Asking for a review", "Asked for a review", "Could not ask for a review")
                .saying(note)
        }
        ["open", folder, ..] => {
            let name = folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(folder);
            Act::new(icons::FOLDER, "Opening {}", "Opened {}", "Could not open {}").on(Subject::Named(name.into()))
        }
        ["note", rest @ ..] => note(rest),
        ["idea", rest @ ..] => idea(rest),
        _ => looked("the nucli help"),
    }
}

fn started(rest: &[&str]) -> Act {
    const TAKES: [&str; 8] = ["-p", "--project", "--title", "--idea", "--model", "--effort", "--cache", "--summary"];
    let subject = match (flag(rest, &["--title"]), flag(rest, &["--idea"])) {
        (_, Some(idea)) => Subject::Idea(idea.into(), None),
        (Some(title), None) => Subject::Named(title.into()),
        (None, None) => Subject::Tab(String::new()),
    };
    let prompt = match rest {
        [profile, others @ ..] if !profile.starts_with('-') => plain(others, &TAKES),
        _ => plain(rest, &TAKES),
    };
    let act = Act::new(icons::ADD, "Starting {}", "Started {}", "Could not start {}").on(subject);
    let act = act.saying(prompt.join(" "));
    match flag(rest, &["--title"]) {
        Some(title) => act.titled(title),
        None => act,
    }
}

fn note(rest: &[&str]) -> Act {
    let named = |name: &str| Subject::Named(name.into());
    match rest {
        ["rm", "--all"] => {
            Act::new(icons::NOTE, "Removing every note", "Removed every note", "Could not remove the notes")
        }
        ["rm", names @ ..] => {
            let act = Act::new(icons::NOTE, "Removing {}", "Removed {}", "Could not remove {}");
            match names {
                [name] => act.on(named(name)),
                _ => Act::new(icons::NOTE, "Removing notes", "Removed notes", "Could not remove the notes"),
            }
        }
        [name, others @ ..] => {
            const TAKES: [&str; 7] = ["--title", "--changes", "--color", "--done", "--add", "--group", "--move"];
            let title = flag(others, &["--title"]).unwrap_or(name);
            Act::new(icons::NOTE, "Writing the note {}", "Updated the note {}", "Could not update the note {}")
                .on(named(title))
                .saying(lines(&plain(others, &TAKES).join(" ")))
        }
        [] => looked("the notes"),
    }
}

fn idea(rest: &[&str]) -> Act {
    let rest: Vec<&str> = match rest {
        [words @ .., "--summary", _] => words.to_vec(),
        words => words.to_vec(),
    };
    let edited = || Act::new(icons::EDIT, "Updating {}", "Updated {}", "Could not update {}");
    let checked = |done: Words| Act::new(icons::CHECK, "Checking {}", done, "Could not check {}");
    match rest.as_slice() {
        ["list" | "tree", ..] => looked("the ideas"),
        ["show", idea, ..] => Act::new(icons::EYE, "Reading {}", "Read {}", "Could not read {}").quiet().idea(idea),
        ["add", idea, title, flags @ ..] => Act::new(icons::PLAN, "Adding {}", "New idea {}", "Could not add {}")
            .on(Subject::Idea(idea.to_string(), Some(title.to_string())))
            .saying(lines(flag(flags, &["--text"]).unwrap_or_default())),
        ["check", idea] => checked("{} is done".into()).idea(idea),
        ["move", idea, "done"] => checked("{} is done".into()).idea(idea),
        ["move", idea, target] => {
            let status = status(target);
            Act::new(icons::PLAN, "Moving {}", format!("{{}} is {status}"), "Could not move {}").idea(idea)
        }
        ["reject", idea, reason] => Act::new(
            icons::CROSS,
            "Refusing the check of {}",
            "Refused the check of {}",
            "Could not refuse the check of {}",
        )
        .idea(idea)
        .saying(*reason),
        ["reopen", idea] => Act::new(icons::REFRESH, "Reopening {}", "Reopened {}", "Could not reopen {}").idea(idea),
        ["remove", "--all"] => {
            Act::new(icons::TRASH, "Removing every idea", "Removed every idea", "Could not remove the ideas")
        }
        ["remove", ideas @ ..] => {
            let act = Act::new(icons::TRASH, "Removing {}", "Removed {}", "Could not remove {}");
            match ideas {
                [idea] => act.idea(idea),
                _ => {
                    let count = ideas.len();
                    Act::new(
                        icons::TRASH,
                        format!("Removing {count} ideas"),
                        format!("Removed {count} ideas"),
                        format!("Could not remove {count} ideas"),
                    )
                }
            }
        }
        ["text", idea, text] => edited().idea(idea).saying(lines(text)),
        ["title" | "color" | "parent", idea, ..] => edited().idea(idea),
        ["card", idea, "--hide"] => {
            Act::new(icons::EYE_CLOSED, "Hiding the card of {}", "Hid the card of {}", "Could not hide the card of {}")
                .idea(idea)
        }
        ["card", idea] => {
            Act::new(icons::NOTE, "Showing the card of {}", "Showed the card of {}", "Could not show the card of {}")
                .idea(idea)
        }
        ["assign", idea, ..] | ["child", _, idea, ..] => {
            Act::new(icons::AGENT, "Assigning {}", "Assigned {}", "Could not assign {}").idea(idea)
        }
        ["step", idea, _, text] => {
            Act::new(icons::PLAN, "Planning {}", "Planned {}", "Could not plan {}").idea(idea).saying(lines(text))
        }
        ["done", idea, ..] => {
            Act::new(icons::CHECK, "Finishing a step of {}", "Finished a step of {}", "Could not finish a step of {}")
                .idea(idea)
        }
        ["report", idea, text] => Act::new(icons::EDIT, "Reporting on {}", "Reported on {}", "Could not report on {}")
            .idea(idea)
            .saying(lines(text)),
        ["result", idea, text] => Act::new(
            icons::CHECK,
            "Writing the result of {}",
            "Wrote the result of {}",
            "Could not write the result of {}",
        )
        .idea(idea)
        .saying(lines(text)),
        ["block", idea, _, text] => {
            Act::new(icons::WARNING, "Reporting a blocker of {}", "{} is blocked", "Could not report a blocker of {}")
                .idea(idea)
                .saying(lines(text))
        }
        ["unblock", idea, ..] => Act::new(
            icons::CHECK,
            "Clearing a blocker of {}",
            "Cleared a blocker of {}",
            "Could not clear a blocker of {}",
        )
        .idea(idea),
        ["ask", idea, args @ ..] => {
            let (about, args) = match args {
                ["--about", about, args @ ..] => (*about, args),
                _ => (*idea, args),
            };
            let text = match args {
                [_, text, options @ ..] => std::iter::once(lines(text))
                    .chain(options.iter().map(|option| format!("- {option}")))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            Act::new(icons::QUESTION, "Asking you about {}", "Asked you about {}", "Could not ask you about {}")
                .idea(about)
                .saying(text)
        }
        ["answer", idea, _, text] => {
            Act::new(icons::CHECK, "Answering {}", "Answered {}", "Could not answer {}").idea(idea).saying(lines(text))
        }
        _ => looked("the nucli help"),
    }
}

fn brief(text: &str) -> String {
    let text = text.replace("**", "").replace('`', "");
    let short = crate::ideas::preview(&text, "");
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match short.strip_suffix('…') {
        Some(bare) if bare.ends_with(['?', '!']) || flat[bare.len()..].starts_with('.') => bare.into(),
        _ => short,
    }
}

pub fn report(line: &str) -> Act {
    let line = line.strip_prefix("[nucli]").unwrap_or(line).trim();
    let line = line.split(" See it with `nucli ").next().unwrap_or(line);
    let line = line.split_once(MARK).map_or(line, |(head, _)| head);
    let line = unhinted(line);
    if let Some(report) = idea_report(line).or_else(|| talk_report(line)) {
        return report;
    }
    let about_tab = || {
        let (head, rest) = line.strip_prefix("tab ")?.split_once(" (")?;
        let (id, place) = head.split_once(" in ").unwrap_or((head, ""));
        let (title, rest) = rest.split_once("): ")?;
        (!id.contains(' ')).then_some((id, place, title, rest.strip_suffix('.').unwrap_or(rest)))
    };
    let connected = |start: &str| Some(line.strip_prefix(start)?.split_once(": ")?.0);
    let Some((id, place, title, rest)) = about_tab() else {
        return match () {
            _ if let Some(place) = connected("the user connected this workspace with ") => {
                mine(icons::NUCLEUS, format!("Connected with {place}"))
            }
            _ if let Some(place) = connected("the user disconnected ") => {
                mine(icons::NUCLEUS, format!("Disconnected from {place}"))
            }
            _ if line.starts_with("Started ") => mine(icons::ADD, "Started an agent"),
            _ if RESTARTED.ends_with(line) => mine(icons::RESTART, "Continued after a restart of Nucli"),
            _ if CUT.ends_with(line) => mine(icons::RESTART, "Continued after an error"),
            _ => mine(icons::AGENT, brief(line)),
        };
    };
    let failed = rest.strip_prefix(FAILED).map(|error| error.trim_start_matches(": "));
    let did = [" finished", " is waiting"].iter().filter_map(|did| rest.find(did)).min();
    let did = did.filter(|at| failed.is_none() && !rest[..*at].contains(['.', ',']));
    let words = match () {
        _ if let Some(error) = failed => format!("{{}} failed: {}", brief(error)),
        _ if rest.starts_with("the user did not answer in ") => {
            let waited = rest.trim_start_matches("the user did not answer in ").split(',').next().unwrap_or_default();
            format!("{{}}: no answer in {waited}, the Nucleus decides")
        }
        _ => match did {
            Some(at) => format!("{{}}{}", &rest[at..]),
            None => format!("{{}}: {rest}"),
        },
    };
    let icon = match () {
        _ if failed.is_some() => icons::CROSS,
        _ if rest.contains("usage limit") || rest.starts_with("Usage limit") => icons::LIMITS,
        _ if rest.starts_with("a restart cut its turn") => icons::RESTART,
        _ if rest.starts_with("exited") => icons::CLOSE,
        _ if rest.starts_with("the user did not answer") || rest.contains(" is waiting") => icons::QUESTION,
        _ if did.is_some() => icons::CHECK,
        _ => icons::AGENT,
    };
    let words = if place.is_empty() { words } else { words.replacen("{}", &format!("{{}} in {place}"), 1) };
    mine(icon, words).tab(id).titled(title)
}

fn talk_report(line: &str) -> Option<Act> {
    let (_, rest) = line.strip_prefix("talk ")?.split_once(' ')?;
    let known = [
        (" still waits for your answer", icons::QUESTION, "{} still waits for an answer"),
        (" asks again. ", icons::NUCLEUS, "{} asks again"),
        (" asks. ", icons::NUCLEUS, "{} asks"),
        (" answers. ", icons::REPLY, "{} answers"),
        (" works on it. ", icons::REPLY, "{} works on it"),
        (" sends the result. ", icons::CHECK, "{} sends the result"),
    ];
    let named = rest.strip_prefix("the Nucleus of ").or(rest.strip_prefix("from "))?;
    let found = known.into_iter().filter_map(|(mark, icon, words)| Some((named.find(mark)?, icon, words)));
    let (at, icon, words) = found.min_by_key(|(at, ..)| *at)?;
    Some(mine(icon, words).on(Subject::Named(named[..at].into())))
}

fn idea_report(line: &str) -> Option<Act> {
    let rest = line.strip_prefix("idea ")?;
    if let Some((_, asked)) = rest.split_once(": tab ") {
        let (id, asked) = asked.split_once(" (")?;
        let (title, asked) = asked.split_once(") asks")?;
        let (_, question) = asked.split_once(": ")?;
        return Some(mine(icons::QUESTION, format!("{{}} asks: {}", brief(question))).tab(id).titled(title));
    }
    if let Some((id, after)) = rest.split_once(' ')
        && after.starts_with("is assigned to you.")
    {
        return Some(mine(icons::AGENT, "Assigned {}").idea(id));
    }
    let (subject, blocker) = rest.split_once(" is blocked: ")?;
    let (id, title) = match subject.split_once(" (") {
        Some((id, title)) => (id, title.strip_suffix(')').map(String::from)),
        None => (subject, None),
    };
    let act = mine(icons::WARNING, format!("{{}} is blocked: {}", brief(blocker)));
    Some(act.on(Subject::Idea(id.into(), title)))
}

pub fn from_user(text: &str) -> (Vec<Act>, String) {
    let mut acts: Vec<Act> = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    let mut open = false;
    let lines: Vec<&str> = text.lines().collect();
    let mut at = 0;
    while let Some(&line) = lines.get(at) {
        if let Some((act, next)) = reply(&lines, at) {
            open = true;
            acts.push(act);
            at = next;
            continue;
        }
        at += 1;
        match line.strip_prefix("[nucli] ") {
            Some(event) => match user_act(event) {
                Some(act) => {
                    open = act.text.is_some();
                    acts.push(act);
                }
                None => {
                    open = false;
                    rest.push(line);
                }
            },
            None if line.starts_with("Project: ") && line.contains(" · Requested by: ") => {
                open = false;
                rest.push(line);
            }
            None if open && (acts.last().is_some_and(|act| act.about.is_some()) || !line.starts_with("> ")) => {
                if let Some(text) = acts.last_mut().and_then(|act| act.text.as_mut()) {
                    text.push('\n');
                    text.push_str(line);
                }
            }
            None => {
                open = false;
                rest.push(line);
            }
        }
    }
    for text in acts.iter_mut().filter_map(|act| act.text.as_mut()) {
        *text = unhinted(text.trim_end()).to_string();
    }
    (acts, rest.join("\n"))
}

fn reply(lines: &[&str], at: usize) -> Option<(Act, usize)> {
    let item = lines[at].strip_prefix(OPENING)?;
    let end = (at..lines.len())
        .take_while(|&end| end == at || !lines[end].starts_with("[nucli] "))
        .find(|&end| lines[end].contains(" on idea ") && lines.get(end + 1).is_some_and(|next| next.is_empty()))?;
    let (last, idea) = lines[end].rsplit_once(" on idea ")?;
    if idea.is_empty() || idea.contains(' ') {
        return None;
    }
    let about = match end == at {
        true => item.rsplit_once(" on idea ")?.0.to_string(),
        false => [&[item], &lines[at + 1..end], &[last]].concat().join("\n"),
    };
    let first = lines.get(end + 2)?;
    let mut act = mine(icons::REPLY, "Replied on {}").idea(idea).saying(*first);
    act.about = Some(about);
    act.text.is_some().then_some((act, end + 3))
}

pub fn unhinted(text: &str) -> &str {
    match text.rsplit_once(" Skill: nucli-") {
        Some((text, skill)) if skill.ends_with('.') && !skill.contains(char::is_whitespace) => text,
        _ => text,
    }
}

fn mine(icon: &'static str, done: impl Into<Words>) -> Act {
    let done = done.into();
    Act::new(icon, done.clone(), done.clone(), done)
}

fn quoted_idea(text: &str) -> Option<(Subject, &str)> {
    let (title, rest) = text.strip_prefix('"')?.split_once("\" (idea ")?;
    let (id, rest) = rest.split_once(')')?;
    Some((Subject::Idea(id.into(), Some(title.into())), rest))
}

fn quoted_tab(text: &str) -> Option<(&str, &str, &str)> {
    let (id, rest) = text.strip_prefix("tab ")?.split_once(" (")?;
    let (title, rest) = rest.split_once("): ").or_else(|| rest.rsplit_once(')'))?;
    Some((id, title, rest))
}

fn user_act(event: &str) -> Option<Act> {
    if let Some(rest) = event.strip_prefix("idea ") {
        let (id, rest) = rest.split_once(": ")?;
        let answer = rest.strip_prefix("the user answered question ").or(rest.strip_prefix("answer to question "));
        let act = match (answer, rest) {
            (Some(answer), _) => mine(icons::CHECK, "Answered {}").saying(answer.split_once(": ")?.1),
            (_, rest) if rest.starts_with("the user completed step ") => mine(icons::CHECK, "Finished a step of {}"),
            (_, rest) if rest.starts_with("the user cleared blocker ") => mine(icons::CHECK, "Cleared a blocker of {}"),
            _ => return None,
        };
        return Some(act.idea(id));
    }
    if let Some(rest) = event.strip_prefix("handoff ") {
        let (_, rest) = rest.split_once(" from idea ")?;
        let (id, _) = rest.split_once(": ")?;
        return Some(mine(SENT, "Handed over from {}").idea(id));
    }
    if let Some(rest) = event.strip_prefix("review ") {
        let (_, rest) = rest.split_once(' ')?;
        return match rest.strip_prefix("declined by the user: ") {
            Some(reason) => Some(mine(icons::CROSS, "Declined the changes").saying(reason)),
            None => rest.starts_with("approved by the user").then(|| mine(icons::CHECK, "Approved the changes")),
        };
    }
    let (verb, rest) = event.strip_prefix("the user ")?.split_once(' ')?;
    if let Some(rest) = rest.strip_prefix("the note ") {
        let (name, text) = match verb {
            "removed" => (rest.split('.').next()?, ""),
            _ => rest.split_once(": ")?,
        };
        let done = match verb {
            "added" => "Added a note",
            "edited" => "Edited the note {}",
            "removed" => "Removed the note {}",
            _ => return None,
        };
        return Some(mine(icons::NOTE, done).on(Subject::Named(name.into())).saying(text));
    }
    if verb == "assigned" {
        let id = rest.strip_prefix("the idea ")?.split(' ').next()?;
        return Some(mine(icons::AGENT, "Assigned {}").idea(id));
    }
    if let Some((tab, title, rest)) = quoted_tab(rest) {
        let act = match verb {
            "sent" => mine(SENT, "Sent to {}").saying(rest),
            "closed" => mine(icons::CLOSE, "Closed {}"),
            "landed" => mine(icons::CHECK, "Landed {}"),
            _ => return None,
        };
        return Some(act.tab(tab).titled(title));
    }
    if let Some(rest) = rest.strip_prefix("an agent for ") {
        return Some(mine(icons::ADD, "Started an agent for {}").on(quoted_idea(rest)?.0));
    }
    let (subject, rest) = quoted_idea(rest)?;
    let act = match verb {
        "added" => mine(icons::PLAN, "Added {}"),
        "moved" => {
            let target = rest.trim().strip_prefix("to ")?.trim_end_matches('.');
            mine(icons::PLAN, format!("Moved {{}} to {target}"))
        }
        "removed" => mine(icons::TRASH, "Removed {}"),
        "checked" => mine(icons::CHECK, "Checked {}"),
        "unchecked" => mine(icons::REFRESH, "Took back the check of {}"),
        "closed" => mine(icons::CROSS, "Closed {} as not needed"),
        "reopened" => mine(icons::REFRESH, "Reopened {}"),
        _ => return None,
    };
    Some(act.on(subject))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    Tab(String),
    Idea(String),
}

#[derive(Default)]
pub struct Names {
    pub nucleus: Option<String>,
    pub tabs: HashMap<String, String>,
    pub ideas: Vec<(String, String, Option<String>)>,
}

impl Names {
    fn tab_named(&self, id: &str) -> Option<(&str, &str)> {
        if id.is_empty() {
            return None;
        }
        let mut found = self.tabs.iter().filter(|(known, _)| known.starts_with(id));
        found.next().filter(|_| found.next().is_none()).map(|(id, title)| (id.as_str(), title.as_str()))
    }

    pub fn find(&self, subject: &Subject) -> (String, Option<Open>) {
        match subject {
            Subject::None => (String::new(), None),
            Subject::Named(name) => {
                let known = self.ideas.iter().find(|(_, title, _)| title == name);
                (name.clone(), known.map(|(id, _, _)| Open::Idea(id.clone())))
            }
            Subject::Idea(id, told) => match self.ideas.iter().find(|(known, _, _)| known == id) {
                Some((id, title, _)) => (title.to_string(), Some(Open::Idea(id.clone()))),
                None => match told {
                    Some(title) => (title.to_string(), None),
                    None => (id.clone(), None),
                },
            },
            Subject::Tab(id) => {
                let live = self.tab_named(id);
                let open = live.map(|(id, _)| Open::Tab(id.into()));
                if live.is_some_and(|(id, _)| self.nucleus.as_deref() == Some(id)) {
                    return ("the Nucleus".into(), open);
                }
                let own = |(_, _, tab): &&(String, String, Option<String>)| {
                    !id.is_empty() && tab.as_deref().is_some_and(|tab| tab.starts_with(id.as_str()))
                };
                match (self.ideas.iter().find(own), live) {
                    (Some((idea, title, _)), _) => (title.to_string(), open.or_else(|| Some(Open::Idea(idea.clone())))),
                    (None, Some((_, title))) => (title.to_string(), open),
                    (None, None) if id.is_empty() => ("a new agent".into(), None),
                    (None, None) => (id.clone(), None),
                }
            }
        }
    }

    pub fn told(&self, act: &Act) -> Vec<Piece> {
        let mut line = line(std::slice::from_ref(act), Outcome::Done);
        if let Some(title) = &act.title
            && self.find(&act.subject).1.is_none()
        {
            for piece in &mut line {
                if let Piece::Name(subject) = piece {
                    *subject = Subject::Named(title.clone());
                }
            }
        }
        line
    }

    pub fn failure(&self, acts: &[Act], output: &str) -> Option<String> {
        let reason = reason(output)?;
        let loud: Vec<&Act> = acts.iter().filter(|act| !act.quiet).collect();
        let (first, others) = loud.split_first()?;
        let row = others.iter().all(|act| act.subject == first.subject).then_some(&first.subject);
        Some(self.why(&reason, row))
    }

    pub fn why(&self, reason: &Reason, row: Option<&Subject>) -> String {
        let Some(about) = &reason.about else { return reason.words.clone() };
        let same = |row: &Subject| match (row.id(), about.id()) {
            (Some(row), Some(id)) => !row.is_empty() && (row.starts_with(id) || id.starts_with(row)),
            _ => false,
        };
        if row.is_some_and(same) {
            return reason
                .words
                .replace(" at {}", "")
                .replace("the id {}", "this id")
                .replace("the name {}", "this name")
                .replace("{}", "it");
        }
        reason.words.replace("{}", &short(&self.find(about).0))
    }
}

fn hexadecimal(id: &str) -> bool {
    id.chars().all(|letter| letter.is_ascii_hexdigit() || letter == '-')
}
