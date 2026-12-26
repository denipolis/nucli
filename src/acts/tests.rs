use super::*;
use crate::icons;
use crate::ideas::Status;

fn told(acts: &[Act]) -> String {
    let loud = acts.iter().any(|act| !act.quiet);
    let lines = acts.iter().filter(|act| !loud || !act.quiet);
    let lines: Vec<String> = lines.map(|act| text(&line(std::slice::from_ref(act), Outcome::Done))).collect();
    lines.join(", ")
}

fn say(script: &str) -> String {
    told(&read(script, ""))
}

fn names() -> Names {
    Names {
        nucleus: Some("99999999-boss".into()),
        tabs: [("3f9c2ab1-a", "garden plan"), ("7d10e5c4-b", "Fix the pump"), ("99999999-boss", "Nucleus")]
            .map(|(id, title)| (id.to_string(), title.to_string()))
            .into(),
        ideas: vec![
            ("beds".into(), "Raised beds".into(), Some("3f9c2ab1-a".into())),
            ("soil".into(), "Soil test".into(), Some("1a2b3c4d-gone".into())),
        ],
    }
}

fn text(line: &[Piece]) -> String {
    line.iter()
        .map(|piece| match piece {
            Piece::Words(words) => words.clone(),
            Piece::Name(subject) => names().find(subject).0,
        })
        .collect()
}

#[test]
fn words_a_message_by_the_name_of_its_agent() {
    let acts = read("nucli send 3f9c2ab1 'Water the beds.\nIt'\\''s dry (very).'", "");
    assert_eq!(text(&line(&acts, Outcome::Running)), "Sending to Raised beds…");
    assert_eq!(text(&line(&acts, Outcome::Stopped)), "Sending to Raised beds…");
    assert_eq!(text(&line(&acts, Outcome::Done)), "Sent to Raised beds");
    assert_eq!(text(&line(&acts, Outcome::Failed)), "Not sent to Raised beds");
    assert_eq!(acts[0].text.as_deref(), Some("Water the beds.\nIt's dry (very)."));
    assert_eq!(names().find(&acts[0].subject).1, Some(Open::Tab("3f9c2ab1-a".into())));
    assert_eq!(names().find(&Subject::Tab("1a2b3c4d".into())).1, Some(Open::Idea("soil".into())));
    assert_eq!(say("nucli send 99999999 hi"), "Sent to the Nucleus");
    assert_eq!(say("nucli send 12345678 hi"), "Sent to 12345678");
}

#[test]
fn lists_a_run_and_leaves_looking_around_out() {
    let script = "nucli tabs\nnucli read 7d10e5c4 | tail -5\nnucli idea check beds && nucli idea check soil && nucli idea check beds\nnucli send 3f9c2ab1 go";
    assert_eq!(say(script), "Raised beds is done, Soil test is done, Raised beds is done, Sent to Raised beds");
    assert_eq!(say("nucli tabs; nucli read 7d10e5c4"), "Looked at running agents, Read Fix the pump");
    assert_eq!(say("nucli idea check soil"), "Soil test is done");
    assert_eq!(say("nucli idea move soil review"), "Soil test is in review");
    let acts = read(script, "");
    assert_eq!(text(&line(&acts, Outcome::Failed)), "Some of 4 steps failed");
}

#[test]
fn expands_loops_variables_and_heredocs() {
    assert_eq!(say("for i in a b c; do nucli idea check $i; done"), "a is done, b is done, c is done");
    assert_eq!(say("T=7d10e5c4\ncd /tmp && nucli read \"$T\" 2>&1 | head -40"), "Read Fix the pump");
    let sent = |script: &str| read(script, "").first().and_then(|act| act.text.clone());
    let body = Some("1) dig\n2) it's \"done\"".to_string());
    assert_eq!(sent("nucli send ab - <<'EOF'\n1) dig\n2) it's \"done\"\nEOF"), body);
    assert_eq!(sent("cat <<'EOF' | nucli send ab -\n1) dig\n2) it's \"done\"\nEOF\n"), body);
    assert_eq!(sent("nucli send ab \"$(cat <<'EOF'\n1) dig\n2) it's \"done\"\nEOF\n)\""), body);
    assert_eq!(sent("/opt/Nucli/nucli send ab \"$(cat /tmp/note)\""), Some("…".into()));
}

#[test]
fn keeps_bash_for_anything_it_does_not_know() {
    for script in [
        "nucli tabs && rm -rf beds",
        "echo nucli tabs",
        "grep nucli README.md",
        "nucli send ab 'open",
        "nucli send ab \"$(git log)\"",
        "if true; then nucli tabs; fi",
        "(nucli tabs)",
        "nucli tabs | xargs kill",
    ] {
        assert_eq!(read(script, ""), [], "{script}");
    }
}

#[test]
fn reads_the_command_from_the_arguments_of_a_tool() {
    let input = r#"{"command":"nucli tabs","timeout":9,"description":"Look"}"#;
    assert_eq!(text(&line(&read(input, ""), Outcome::Done)), "Looked at running agents");
    assert_eq!(text(&line(&read(r#"{"cmd":"nucli tabs"}"#, ""), Outcome::Done)), "Looked at running agents");
}

#[test]
fn learns_the_agent_and_the_branch_from_the_reply() {
    let script = "nucli new claude --title 'Fix the pump' --worktree --model big --effort high 'Look at the pump'";
    let acts = read(script, "");
    assert_eq!(text(&line(&acts, Outcome::Running)), "Starting Fix the pump…");
    assert_eq!(acts[0].text.as_deref(), Some("Look at the pump"));
    let acts = read(script, "Started 7d10e5c4 (Claude, model big, effort high) in garden.");
    assert_eq!(names().find(&acts[0].subject).1, Some(Open::Tab("7d10e5c4-b".into())));
    assert_eq!(text(&line(&read("nucli land 1a2b", ""), Outcome::Done)), "Landed Soil test");
    let acts = read("nucli land 1a2b", "Landed soil on main (2 commits); removed the worktree.");
    assert_eq!(text(&line(&acts, Outcome::Done)), "Soil test is on main");
}

fn failed(script: &str, output: &str) -> String {
    let acts = read(script, output);
    let row = acts.iter().all(|act| act.subject == acts[0].subject).then_some(&acts[0].subject);
    let why = reason(output).map(|reason| names().why(&reason, row)).unwrap_or_default();
    format!("{}: {why}", text(&line(&acts, Outcome::Failed)))
}

#[test]
fn says_why_a_command_was_refused() {
    let asks =
        "Exit code 1\nTab 3f9c2ab1 shows a question, menu or dialog, which would take the message as keys. Look.";
    let acts = read("nucli send 3f9c2ab1 hi | tail -1", "");
    assert!(refused(&acts, asks));
    assert!(refused(&acts, "Tab 3f9c2ab1 has exited."));
    assert!(!refused(&acts, "Sent to 3f9c2ab1: the message is in its conversation."));
    assert!(!refused(&read("nucli read 3f9c2ab1", ""), "No idea why it is dry"));
    for (script, output, row) in [
        ("nucli send 3f9c2ab1 hi", asks, "Not sent to Raised beds: it shows a question"),
        ("nucli send 3f9c2ab1 hi", "Tab 3f9c2ab1 has exited.", "Not sent to Raised beds: it has exited"),
        (
            "nucli send 3f9c2ab1 hi",
            "The message did not reach 3f9c2ab1: it is not in its conversation after 5 seconds. Look.",
            "Not sent to Raised beds: the message did not arrive within 5 seconds",
        ),
        ("nucli send 99999999 hi", "That is your own tab.", "Not sent to the Nucleus: this is the agent's own tab"),
        (
            "nucli land 1a2b3c4d",
            "Exit code 1\nsoil does not rebase cleanly onto main (conflicts in docs/SPEC.md, a.rs). Nothing changed: undone.",
            "Could not land Soil test: conflicts in docs/SPEC.md, a.rs",
        ),
        (
            "nucli land 1a2b3c4d",
            "Tab 1a2b3c4d is still working: land it once it finished.",
            "Could not land Soil test: it is still working",
        ),
        (
            "nucli land 1a2b3c4d",
            "The project's working tree has uncommitted changes (a.rs): commit or stash them first; Nucli waits.",
            "Could not land Soil test: the project's working tree has uncommitted changes (a.rs)",
        ),
        (
            "nucli new claude hi",
            "Not started: the user lets the Nucleus run 2 agents at the same time (Settings) and 2 agents are open: x",
            "Could not start a new agent: the user lets the Nucleus run 2 agents at the same time (Settings) and 2 agents are open",
        ),
        (
            "nucli new -p shed hi",
            "nucli: No project \"shed\" here. Run `nucli projects`.",
            "Could not start a new agent: there is no project \"shed\"",
        ),
        ("nucli keys 7d10e5c4 up", "Unknown key \"up\".", "Could not press keys in Fix the pump: unknown key \"up\""),
        ("nucli close 7d10e5c4", "Exit code 1", "Could not close Fix the pump: the command ended with exit code 1"),
        (
            "nucli close 7d10e5c4",
            "Exit code 127\nzsh: command not found: nucli",
            "Could not close Fix the pump: zsh: command not found: nucli",
        ),
        ("nucli idea answer beds q yes", "Nucli did not answer.", "Could not answer Raised beds: Nucli did not answer"),
        (
            "nucli idea assign beds 7d10e5c4",
            "Tab 7d10e5c4 is gone.",
            "Could not assign Raised beds: Fix the pump is gone",
        ),
        (
            "nucli idea check beds; nucli send ffffffff go",
            "Idea beds is done.\nNo tab ffffffff here. Run `nucli tabs`.",
            "Some of 2 steps failed: no open tab has the id ffffffff",
        ),
        (
            "nucli close 7d10e5c4; nucli send 3f9c2ab1 go",
            "Closed 7d10e5c4.\nTab 3f9c2ab1 has exited.",
            "Some of 2 steps failed: Raised beds has exited",
        ),
    ] {
        assert_eq!(failed(script, output), row);
    }
    assert_eq!(reason(""), None);
}

#[test]
fn names_what_a_refused_command_did_not_find() {
    for (script, output, row) in [
        (
            "nucli send ffffffff hi",
            "nucli: No tab ffffffff here. Run it.",
            "Not sent to ffffffff: no open tab has this id",
        ),
        ("nucli send 1a2b3c4d hi", "No tab 1a2b3c4d here. Run it.", "Not sent to Soil test: no open tab has this id"),
        (
            "nucli send 'Old shed' hi",
            "No tab Old shed here. Run it.",
            "Not sent to Old shed: no open tab has this name",
        ),
        ("nucli send \"$ID\" hi", "No tab ffffffff here. Run it.", "Not sent to ffffffff: no open tab has this id"),
        ("nucli idea check pond", "No idea pond here. Run it.", "Could not check pond: no idea has this id"),
    ] {
        assert_eq!(failed(script, output), row);
    }
}

#[test]
fn learns_a_tab_the_script_kept_in_a_variable() {
    let script = "nucli send \"$ID\" hi";
    assert_eq!(say(script), "Sent to $ID");
    let sent = |output: &str| told(&read(script, output));
    assert_eq!(sent("Sent to 7d10e5c4: the message is in its conversation."), "Sent to Fix the pump");
    assert_eq!(sent("Typed into 7d10e5c4; its conversation is unknown."), "Sent to Fix the pump");
}

fn user(event: &str) -> (String, Option<String>) {
    let (acts, rest) = from_user(event);
    assert_eq!(rest, "", "{event}");
    (told(&acts), acts[0].text.clone())
}

#[test]
fn reads_what_the_user_did_from_its_own_lines() {
    use crate::nucleus_actions as told;
    let tab = "7d10e5c4-b";
    let plain = |event: String| user(&event).0;
    assert_eq!(plain(told::added("Soil (old)", "x1", Status::Todo)), "Added Soil (old)");
    assert_eq!(plain(told::moved("Soil test", "soil", Status::Review)), "Moved Soil test to Review");
    assert_eq!(plain(told::removed("Pond", "pond")), "Removed Pond");
    assert_eq!(plain(told::started("Pond", "pond", "Started 7d10e5c4 (x).")), "Started an agent for Pond");
    assert_eq!(plain(told::closed(tab, "Pump (old)", "Closed 7d10e5c4.")), "Closed Fix the pump");
    assert_eq!(plain(told::landed(tab, "Pump", "Landed pump on main.")), "Landed Fix the pump");
    assert_eq!(plain(told::assigned("soil", tab, "Pump")), "Assigned Soil test");
    assert_eq!(user(&told::sent(tab, "Pump", "fix: it")), ("Sent to Fix the pump".into(), Some("fix: it".into())));
    let mut idea = crate::ideas::Idea { id: "soil".into(), title: "Soil test".into(), ..Default::default() };
    use crate::ideas::Pick;
    let mut pick = |pick, verify| plain(crate::ideas::pick(&mut idea, pick, verify));
    assert_eq!(pick(Pick::Check, true), "Checked Soil test");
    assert_eq!(pick(Pick::Withdraw, true), "Took back the check of Soil test");
    assert_eq!(pick(Pick::Check, false), "Checked Soil test");
    assert_eq!(pick(Pick::Reopen, true), "Reopened Soil test");
    assert_eq!(pick(Pick::Close, true), "Closed Soil test as not needed");
}

#[test]
fn keeps_the_words_the_user_wrote_behind_the_line() {
    let hint = " Skill: nucli-review.";
    let answer = "[nucli] idea soil: the user answered question bed: The north one\nand the pond";
    assert_eq!(user(answer), ("Answered Soil test".into(), Some("The north one\nand the pond".into())));
    assert_eq!(user("[nucli] idea soil: answer to question bed: North").0, "Answered Soil test");
    assert_eq!(user("[nucli] idea soil: the user completed step dig").0, "Finished a step of Soil test");
    let declined = format!("[nucli] review 3 declined by the user: Too deep{hint}");
    assert_eq!(user(&declined), ("Declined the changes".into(), Some("Too deep".into())));
    let approved = format!("[nucli] review 3 approved by the user: 2 files staged.{hint}");
    assert_eq!(user(&approved).0, "Approved the changes");
    let edited = "[nucli] the user edited the note shed: Paint it Skill: nucli-notes.";
    assert_eq!(user(edited), ("Edited the note shed".into(), Some("Paint it".into())));
    assert_eq!(user("[nucli] the user removed the note shed. Skill: nucli-notes.").0, "Removed the note shed");
}

#[test]
fn leaves_the_lines_of_agents_in_the_middle() {
    let mixed = "[nucli] tab ab (Pump): Claude finished.\n[nucli] the user removed \"Pond\" (idea pond).\n[nucli] tab cd (Shed): the user did not answer in 5 minutes, decide now.";
    let (acts, rest) = from_user(mixed);
    assert_eq!(told(&acts), "Removed Pond");
    assert_eq!(rest.lines().count(), 2);
    let assigned = "[nucli] idea soil is assigned to you.\nmore words";
    assert_eq!(from_user(assigned), (vec![], assigned.to_string()));
    let said = "[nucli] the user removed \"Pond\" (idea pond).\nand now dig";
    assert_eq!(from_user(said).1, "and now dig");
}

#[test]
fn names_a_subject_once_and_keeps_names_short() {
    assert_eq!(
        say("nucli idea check beds; nucli send 3f9c2ab1 go; nucli close 7d10e5c4"),
        "Raised beds is done, Sent to Raised beds, Closed Fix the pump"
    );
    assert_eq!(short("Autumn beds: soil, seeds, water"), "Autumn beds");
    assert_eq!(short("Seal the last big cold frame · greenhouse"), "Seal the last big cold…");
    assert_eq!(short("Rake the leaves · garden"), "Rake the leaves");
    assert_eq!(short("fix: the gate that never closes well"), "fix: the gate that never…");
    assert_eq!(short("Gewächshausheizungsreparaturplan"), "Gewächshausheizungsrepar…");
}

#[test]
fn reads_a_reply_on_a_card() {
    let reply = "In reply to idea text: Dig\nand rake on idea soil\n\nyes\n> but not today\n[nucli] idea beds: answer to question q: No";
    let (acts, rest) = from_user(reply);
    assert_eq!(rest, "");
    assert_eq!(told(&acts), "Replied on Soil test, Answered Raised beds");
    assert_eq!(acts[0].about.as_deref(), Some("idea text: Dig\nand rake"));
    assert_eq!(acts[0].text.as_deref(), Some("yes\n> but not today"));
    for typed in ["In reply to you", "In reply to a on idea b", "In reply to a on idea b c\n\nd"] {
        assert_eq!(from_user(typed), (vec![], typed.to_string()));
    }
}

pub(crate) fn read_out(report: &Act) -> String {
    let pieces = line(std::slice::from_ref(report), Outcome::Done);
    let word = |piece| match piece {
        Piece::Words(words) => words,
        Piece::Name(Subject::Idea(id, title)) => title.unwrap_or(id),
        Piece::Name(Subject::Named(name)) => name,
        Piece::Name(_) => report.title.clone().unwrap_or_default(),
    };
    pieces.into_iter().map(word).collect()
}

#[test]
fn an_error_that_cut_a_turn_is_told_as_one() {
    let line = "[nucli] tab 7d10e5c4 (Pump): an error cut its turn before the end: API Error: the job finished. 529, usage limit. Nucli tells it to continue in 1m, and again after longer pauses. See it with `nucli read 7d10e5c4`.";
    let act = report(line);
    assert_eq!(act.icon, icons::CROSS);
    assert_eq!(told(&[act]), "Fix the pump failed: API Error: the job finished");
    assert_eq!(told(&[report(crate::failure::MESSAGE)]), "Continued after an error");
}

#[test]
fn names_the_workspace_of_work_done_elsewhere() {
    assert_eq!(
        say("nucli new -w shed --direct --title 'Water the beds' go; nucli send 1a2b3c4d hi -w shed"),
        "Started Water the beds in shed, Sent to Soil test in shed"
    );
    assert_eq!(say("nucli workspaces"), "Looked at the connected workspaces");
    let row = |line: &str| told(&[report(line)]);
    let act = report(
        "[nucli] tab 5e6f in mill/shed (Fix the roof): Claude finished. See it with `nucli read 5e6f -w mill/shed`.",
    );
    assert_eq!((act.done.as_ref(), act.title.as_deref()), ("{} in mill/shed finished", Some("Fix the roof")));
    assert_eq!(
        row("[nucli] the user connected this workspace with Shed on mill: `nucli workspaces` lists them."),
        "Connected with Shed on mill"
    );
    assert_eq!(
        row("[nucli] the user disconnected Shed on mill: it is out of reach."),
        "Disconnected from Shed on mill"
    );
    assert_eq!(row("[nucli] mill is online again. What was refused did not happen."), "mill is online again");
}

#[test]
fn a_talk_names_the_other_workspace() {
    let said = |command: &str, output: &str| told(&read(command, output));
    assert_eq!(said("nucli talk shed 'Is it dry?'", ""), "Asked shed");
    assert_eq!(
        said("nucli talk shed --on a1 'Is it dry?'", "Asked Shed on mill in talk a1. The"),
        "Asked Shed on mill"
    );
    assert_eq!(said("nucli reply a1 'Dry.'", "Answered Shed on mill in talk a1. Nothing"), "Answered Shed on mill");
    let later =
        said("nucli reply a1 --later 'An agent looks.'", "Told Shed on mill in talk a1 that it takes a while. Nucli");
    assert_eq!(later, "Told Shed on mill that it takes a while");
    let text = |command: &str| read(command, "").remove(0).text;
    assert_eq!(text("nucli talk shed --on a1 'Is it dry?'").as_deref(), Some("Is it dry?"));
    assert_eq!(text("nucli reply a1 --idea beds 'Dry.'").as_deref(), Some("Dry."));
    assert_eq!(
        told(&[report("[nucli] talk a1 from Shed on mill still waits for your answer: `nucli reply a1`.")]),
        "Shed on mill still waits for an answer"
    );
    let refused = "Not done: landing a branch waits for your user, because the Nucleus of Shed on mill started this turn. Ask them.";
    let why = names().why(&reason(refused).unwrap(), None);
    assert_eq!(why, "landing a branch waits for your user, because the Nucleus of Shed on mill started this turn");
}
