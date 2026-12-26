use super::*;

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
    assert_eq!(say("nucli send 12345678 hi"), "Sent to an agent");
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

#[test]
fn says_why_a_command_was_refused() {
    let output =
        "Exit code 1\nTab 3f9c2ab1 shows a question, menu or dialog, which would take the message as keys. Look.";
    assert_eq!(names().clear(&reason(output).unwrap()), "Raised beds shows a question, menu or dialog");
    let acts = read("nucli send 3f9c2ab1 hi | tail -1", "");
    assert!(refused(&acts, output));
    assert!(!refused(&acts, "Sent to 3f9c2ab1: the message is in its conversation."));
    assert!(!refused(&read("nucli read 3f9c2ab1", ""), "No idea why it is dry"));
    assert_eq!(reason("Exit code 2\nnucli: unknown command \"x\". Run it."), Some("unknown command \"x\"".into()));
    assert_eq!(reason("Exit code 1"), None);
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
        Piece::Name(_) => report.title.clone().unwrap_or_default(),
    };
    pieces.into_iter().map(word).collect()
}
