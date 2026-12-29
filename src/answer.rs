use alacritty_terminal::term::TermMode;
use gpui::{AppContext, Context, Window};

use crate::ideas::Event;
use crate::kept::{Attached, view::chosen};
use crate::palette::{Item, Palette};
use crate::session::{Activity, Session};
use crate::store::Workspace;
use crate::window::WorkspaceView;
use crate::{icons, nucleus, nucleus_view, strip};

pub struct Reply {
    pub text: String,
    option: Option<usize>,
}

fn reply(typed: &str, choice: Option<(usize, &str)>) -> Option<Reply> {
    let typed = typed.trim();
    if !typed.is_empty() {
        return Some(Reply { text: typed.to_owned(), option: None });
    }
    choice.map(|(index, text)| Reply { text: text.to_owned(), option: Some(index) })
}

pub fn dialog(
    view: &mut WorkspaceView,
    title: &str,
    (options, files): (&[String], &[Attached]),
    initial: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    submit: impl Fn(&WorkspaceView, Reply, &mut Context<WorkspaceView>) + 'static,
) {
    let submit = std::rc::Rc::new(submit);
    let owner = crate::uplink::remote_actions::host(&view.workspace, cx);
    let item = |choice: Option<(usize, String)>| {
        let label = choice.as_ref().map_or("Answer", |(_, label)| label).to_owned();
        let submit = submit.clone();
        let pictures = chosen(files, choice.as_ref().map_or(usize::MAX, |(index, _)| *index));
        Item::new(label, move |view, _, cx| {
            let option = choice.as_ref().map(|(index, text)| (*index, text.as_str()));
            if let Some(reply) = reply(&view.prompt_text, option) {
                submit(view, reply, cx);
            }
        })
        .glyph(icons::REPLY, None)
        .pictures(pictures.into_iter().map(|file| (file, owner)).collect())
    };
    let items = if options.is_empty() {
        vec![item(None)]
    } else {
        options.iter().cloned().enumerate().map(|choice| item(Some(choice))).collect()
    };
    view.prompt_text.clear();
    let palette = cx.new(|cx| Palette::answer(title, items, initial, cx));
    view.show_palette(palette, window, cx);
}

#[derive(Debug, PartialEq)]
pub struct Question {
    pub text: String,
    pub(crate) options: Vec<String>,
    rows: Vec<usize>,
}

fn screen(lines: &[String], top: usize, last: usize) -> Question {
    let rows = strip::options(lines, top, last).map(|(_, rows)| rows).unwrap_or_default();
    let end = rows.first().copied().unwrap_or(last + 1);
    let text = lines[top..end]
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty() && !strip::is_rule(line))
        .collect::<Vec<_>>()
        .join(" ");
    let options = rows.iter().map(|&row| unnumbered(strip::label(&lines[row]))).collect();
    Question { text, options, rows }
}

fn unnumbered(label: String) -> String {
    match label.split_once(". ") {
        Some((number, rest)) if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) => {
            rest.to_owned()
        }
        _ => label,
    }
}

fn fallback(state: &Workspace, tab: &str, latest: Option<String>) -> Question {
    for idea in state.nucleus.ideas.iter().filter(|idea| idea.tab.as_deref() == Some(tab)) {
        if let Some(Event::Question { text, options, .. }) = idea.pending().first().map(|entry| &entry.event) {
            let mut title = text.clone();
            if let Some(line) = latest.as_ref().filter(|line| line.contains('?')) {
                if !line.contains(text) && (options.is_empty() || !options.iter().all(|option| line.contains(option))) {
                    continue;
                }
                title = line.clone();
            }
            return Question { text: title, options: options.clone(), rows: Vec::new() };
        }
    }
    Question { text: latest.unwrap_or_else(|| "Waiting for a decision".into()), options: Vec::new(), rows: Vec::new() }
}

pub fn question(state: &Workspace, session: &Session) -> Option<Question> {
    question_on_screen(state, session, &session.terminal.screen_lines())
}

pub(crate) fn question_on_screen(state: &Workspace, session: &Session, lines: &[String]) -> Option<Question> {
    if session.exit.is_some() {
        return None;
    }
    if let Some((top, last)) = session.asked(lines) {
        let mut question = screen(lines, top, last);
        if question.text.is_empty() {
            question.text = nucleus_view::latest(session).unwrap_or_else(|| "Choose an option".into());
        }
        return Some(question);
    }
    if session.activity != Activity::Waiting {
        return None;
    }
    let hosted = state
        .nucleus
        .notes
        .iter()
        .find(|note| note.tab.as_ref() == Some(&session.id))
        .and_then(|note| note.hosted.as_ref());
    let latest = hosted.map_or_else(|| nucleus_view::latest(session), |hosted| hosted.latest.clone());
    Some(fallback(state, &session.id, latest))
}

pub(crate) fn can_answer(session: &Session) -> bool {
    session.is_running() && session.remote.as_ref().is_none_or(|remote| remote.control && remote.online)
}

pub fn agent(
    view: &mut WorkspaceView,
    tab: &str,
    initial: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    agent_then(view, tab, initial, window, cx, |_, _| {});
}

pub(crate) fn agent_then(
    view: &mut WorkspaceView,
    tab: &str,
    initial: usize,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
    then: impl Fn(&WorkspaceView, &mut Context<WorkspaceView>) + 'static,
) {
    if nucleus::watch_only(view, cx) {
        return;
    }
    crate::uplink::watch(tab, cx);
    let Some(state) = view.state(cx) else { return };
    let Some(entity) = view.store(cx).session(tab) else { return };
    let session = entity.read(cx);
    if !can_answer(session) {
        return;
    }
    let Some(prompt) = question(state, session) else { return };
    let place = crate::uplink::mark::of_session(state, session, cx).map(|place| format!(" · {}", place.text()));
    let title = format!("{}{} · {}", session.display_title(), place.unwrap_or_default(), prompt.text);
    let (tab, id) = (tab.to_owned(), entity.entity_id());
    let options = prompt.options.clone();
    dialog(view, &title, (&options, &[]), initial, window, cx, move |view, reply, cx| {
        if nucleus::watch_only(view, cx) {
            return;
        }
        let Some(entity) = view.store(cx).session(&tab).filter(|entity| entity.entity_id() == id).cloned() else {
            return;
        };
        let session = entity.read(cx);
        if !can_answer(session) || view.state(cx).and_then(|state| question(state, session)).as_ref() != Some(&prompt) {
            crate::actions::alert(&view.workspace, "Not answered", "The agent's question changed.".into(), cx);
            return;
        }
        let sent = entity.update(cx, |session, cx| {
            if let Some(&row) = reply.option.and_then(|index| prompt.rows.get(index)) {
                let lines = session.terminal.screen_lines();
                let application = session.terminal.mode().contains(TermMode::APP_CURSOR);
                if let Some((top, last)) = session.asked(&lines)
                    && let Some(bytes) = strip::choose(&lines, top, last, row, application)
                {
                    session.input(&bytes, cx);
                    return true;
                }
                false
            } else {
                session.typed = Some(std::time::Instant::now());
                session.wrote = true;
                let text = session.with_reactions(&reply.text, cx);
                session.type_message(&text, cx);
                true
            }
        });
        if sent {
            then(view, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ideas::{Actor, Idea, record};

    #[test]
    fn reads_the_live_question_and_selects_the_requested_terminal_row() {
        let lines = ["history", "What color?", "  Red", "❯ Green", "  Blue", "Enter to confirm"].map(String::from);
        let prompt = screen(&lines, 1, 5);
        assert_eq!(prompt.text, "What color?");
        assert_eq!(prompt.options, ["Red", "Green", "Blue"]);
        assert_eq!(strip::choose(&lines, 1, 5, prompt.rows[2], false).unwrap(), b"\x1b[B\r");
    }

    #[test]
    fn drops_the_menu_numbers_the_palette_adds_itself() {
        assert_eq!(unnumbered("2. Yes, always".into()), "Yes, always");
        assert_eq!(unnumbered("Use v1. then stop".into()), "Use v1. then stop");
    }

    #[test]
    fn waiting_questions_are_scoped_to_the_agent() {
        let mut state = Workspace::new("Test");
        state.nucleus.ideas.push(Idea { id: "banner".into(), tab: Some("web".into()), ..Default::default() });
        let event = Event::Question {
            files: Vec::new(),
            summary: String::new(),
            about: None,
            id: "tone".into(),
            text: "Tone?".into(),
            options: vec!["Firm".into(), "Friendly".into()],
        };
        record(&mut state.nucleus.ideas, "banner", Actor::Tab("web".into()), event).unwrap();
        let prompt = fallback(&state, "web", Some("ok".into()));
        assert_eq!(prompt.text, "Tone?");
        assert_eq!(prompt.options, ["Firm", "Friendly"]);
        let matching = fallback(&state, "web", Some("Firm or Friendly?".into()));
        assert_eq!(matching.options, prompt.options);
        let live = fallback(&state, "web", Some("Continue?".into()));
        assert_eq!(live.text, "Continue?");
        assert!(live.options.is_empty());
        let other = fallback(&state, "api", Some("Ready?".into()));
        assert_eq!(other.text, "Ready?");
        assert!(other.options.is_empty());
    }

    #[test]
    fn typed_replies_keep_line_breaks_and_never_select_a_menu_row() {
        let answer = reply("first\nsecond", Some((0, "Red"))).unwrap();
        assert_eq!(answer.text, "first\nsecond");
        assert_eq!(answer.option, None);
        assert!(reply("  ", None).is_none());
    }
}
