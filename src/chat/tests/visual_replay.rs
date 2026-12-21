use super::*;
use crate::messages::read;
use crate::transcript::Format;
use nucli_core::viz::{Shape, Viz};
use serde_json::{Value, json};

fn previews(message: &Message) -> Vec<Viz> {
    if message.role != Role::Assistant {
        return vec![];
    }
    let lines: Vec<_> = message.text.lines().collect();
    let mut at = 0;
    let mut result = Vec::new();
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        if let Some((marker, length, _)) = fence(line) {
            let start = at;
            at = fence_end(&lines, start, marker, length);
            if let Some(visual) = assistant_visual(
                line,
                fence_body(&message.text, &lines, start, at),
                lines.get(at).copied(),
                result.len(),
            ) {
                result.push(visual);
            }
            at += 1;
        }
    }
    result
}

fn event(format: Format, role: &str, text: &str, id: usize, parent: Option<usize>) -> Value {
    let content = json!([{"type":"text","text":text}]);
    let parent = parent.map(|id| id.to_string());
    let id = id.to_string();
    match format {
        Format::Claude => json!({"type":role,"uuid":id,"parentUuid":parent,"message":{"role":role,"content":content}}),
        Format::Pi => json!({"type":"message","id":id,"parentId":parent,"message":{"role":role,"content":content}}),
        Format::Codex => json!({"type":"response_item","payload":{"type":"message","role":role,"content":content}}),
        Format::Gemini => json!({"type":if role == "assistant" {"gemini"} else {"user"},"content":text}),
        Format::Antigravity => {
            json!({"step_index":id.parse::<usize>().unwrap(),"type":if role == "assistant" {"PLANNER_RESPONSE"} else {"USER_INPUT"},"content":if role == "assistant" {text.to_string()} else {format!("<USER_REQUEST>{text}</USER_REQUEST>")}})
        }
    }
}

fn reports() -> Vec<&'static str> {
    let source = include_str!("../fixtures/reports.md");
    let first = source.find("## Web request").unwrap();
    let second = source.find("# Monthly overview").unwrap();
    let third = source.find("### Application flow").unwrap();
    let fourth = source.find("# Release report").unwrap();
    vec![&source[..first], &source[first..second], &source[second..third], &source[third..fourth], &source[fourth..]]
}

fn count(messages: &[Message]) -> usize {
    messages.iter().map(|message| previews(message).len()).sum()
}

#[test]
fn visualization_provider_replay() {
    let reports = reports();
    let literal = "````markdown\n```viz\npie\n9 Pass\n1 Fail\n```\n````";
    for agent in crate::agent_kind::AGENTS.into_iter().filter(|agent| agent.format.is_some()) {
        let format = agent.format.unwrap();
        let path = std::env::temp_dir().join(format!("nucli-viz-{}-{}.jsonl", agent.command, uuid::Uuid::new_v4()));
        let restored = path.with_extension("restored.jsonl");
        let mut history = String::new();
        let mut expected = 0;
        for (index, report) in reports.iter().chain(std::iter::once(&literal)).enumerate() {
            let id = index * 2 + 1;
            let user = event(
                format,
                "user",
                "Draw report\n```viz\npie\n1 User example\n```",
                id,
                id.checked_sub(1).filter(|id| *id != 0),
            );
            history.push_str(&format!("{user}\n"));
            let assistant = event(format, "assistant", report, id + 1, Some(id)).to_string();
            let split = assistant.len() / 2;
            std::fs::write(&path, format!("{history}{}", &assistant[..split])).unwrap();
            assert_eq!(count(&read(&path, format)), expected, "{} partial {index}", agent.name);
            history.push_str(&format!("{assistant}\n"));
            std::fs::write(&path, &history).unwrap();
            let messages = read(&path, format);
            let last = messages.last().unwrap();
            assert_eq!(last.text, report.trim(), "{} report {index}", agent.name);
            let actual = previews(last);
            assert_eq!(actual.len(), [5, 5, 5, 5, 6, 0][index], "{} report {index}", agent.name);
            assert_eq!(actual, previews(&Message::new(Role::Assistant, report.trim())));
            assert_eq!(message_markdown(last), report.trim());
            if index == 5 {
                let shown = crate::chat_text::shown(last, &Default::default());
                assert_eq!(
                    shown.iter().map(|(_, text, _)| text.as_str()).collect::<Vec<_>>(),
                    ["```viz", "pie", "9 Pass", "1 Fail", "```"]
                );
            }
            expected += actual.len();
            assert_eq!(count(&messages), expected);
        }
        assert_eq!(expected, 26);
        std::fs::write(&restored, &history).unwrap();
        assert_eq!(read(&restored, format), read(&path, format));
        let rollback = match format {
            Format::Claude | Format::Pi => format!("{}\n", event(format, "user", "Rewind", 13, Some(8))),
            Format::Codex => {
                "{\"type\":\"event_msg\",\"payload\":{\"type\":\"thread_rolled_back\",\"num_turns\":2}}\n".into()
            }
            _ => String::new(),
        };
        if rollback.is_empty() {
            let retained = history.lines().take(8).collect::<Vec<_>>().join("\n") + "\n";
            std::fs::write(&path, retained).unwrap();
        } else {
            std::fs::write(&path, history + &rollback).unwrap();
        }
        assert_eq!(count(&read(&path, format)), 20, "{} rollback", agent.name);
        let source = "```viz\nbar\n42 Tool output\n```";
        let noise = match format {
            Format::Claude => {
                json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":source},{"type":"tool_use","id":"tool","name":"Bash","input":{"command":source}}]}})
            }
            Format::Pi => {
                json!({"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":source},{"type":"toolCall","id":"tool","name":"bash","arguments":{"command":source}}]}})
            }
            Format::Codex => {
                json!({"type":"response_item","payload":{"type":"function_call","name":"shell","call_id":"tool","arguments":json!({"command":source}).to_string()}})
            }
            Format::Gemini => {
                json!({"type":"gemini","thoughts":[{"subject":source,"description":source}],"toolCalls":[{"name":"shell","args":{"command":source},"status":"success","resultDisplay":source}]})
            }
            Format::Antigravity => {
                json!({"type":"PLANNER_RESPONSE","step_index":0,"tool_calls":[{"name":"write_to_file","args":{"TargetFile":"/tmp/example","CodeContent":source}}]})
            }
        };
        std::fs::write(&path, format!("{noise}\n")).unwrap();
        let noise_messages = read(&path, format);
        assert!(noise_messages.iter().any(|message| message.role == Role::Tool), "{} tool fixture", agent.name);
        assert_eq!(count(&noise_messages), 0);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(restored).unwrap();
        println!("{}: 26 previews, literal 0, streaming, restored, rollback passed", agent.name);
    }
}

#[test]
fn visualization_report_semantics_and_limit() {
    let reports = reports();
    let visuals: Vec<_> =
        reports.iter().flat_map(|report| previews(&Message::new(Role::Assistant, report.trim()))).collect();
    assert_eq!(visuals.len(), 26);
    for (index, video, path, caption) in [
        (3, false, "results/Sign in.png", "Sign-in screen"),
        (4, true, "results/Walk through.mp4", "Product walkthrough"),
        (13, false, "results/Sign in.png", "Illustrative sign-in screen"),
        (14, true, "results/Walk through.mp4", "Illustrative product walkthrough"),
    ] {
        assert_eq!(visuals[index], Viz::Media { video, path: path.into(), caption: caption.into() });
    }
    assert_eq!(visuals[0], visuals[10]);
    assert_eq!(visuals[1], visuals[11]);
    assert_eq!(visuals[2], visuals[12]);
    assert_eq!(visuals[5], visuals[15]);
    assert_eq!(visuals[6], visuals[16]);
    assert_eq!(visuals[9], visuals[19]);
    assert!(
        matches!(&visuals[1], Viz::Pie(rows) if rows.iter().map(|r| (r.0.as_str(),r.2)).collect::<Vec<_>>() == [("New leads",2.),("In review",3.),("Won",5.)])
    );
    assert!(
        matches!(&visuals[17], Viz::Ui(360.,224., shapes) if shapes.contains(&Shape::Text(182.,190.,"Cancel".into())) && shapes.contains(&Shape::Text(282.,190.,"Save".into())))
    );
    assert!(
        matches!(&visuals[18], Viz::Ui(360.,180., shapes) if shapes.contains(&Shape::Circle(121.,90.,44.)) && shapes.contains(&Shape::Line(278.,90.,169.,90.,true)))
    );
    assert!(
        matches!(&visuals[20], Viz::Line(rows) if rows[1] == ["Build 1","120"] && rows[2] == ["Build 2","80"] && rows[3] == ["Build 3","95"])
    );
    assert!(
        matches!(&visuals[21], Viz::Pie(rows) if rows.iter().map(|r| (r.0.as_str(),r.2)).collect::<Vec<_>>() == [("Passing",9.),("Failed",1.)])
    );
    assert!(
        matches!(&visuals[22], Viz::Sequence(_, edges) if edges.iter().map(|e| (e.from.as_str(),e.to.as_str(),e.label.as_str())).collect::<Vec<_>>() == [("browser","api","Request"),("api","db","Query"),("db","api","Result"),("api","browser","Response")])
    );
    assert!(
        matches!(&visuals[23], Viz::Ui(320.,144., shapes) if shapes.contains(&Shape::Text(231.,94.,"Publish".into())))
    );
    assert!(matches!(&visuals[0], Viz::Line(rows) if rows[1] == ["Jan", "-12", "4"] && rows[2] == ["Feb", "0", "-2"]));
    assert!(matches!(&visuals[2], Viz::Table(rows) if rows[1] == ["A | B", "Owner A"] && rows[2] == ["Search", ""]));
    assert!(
        matches!(&visuals[5], Viz::Graph(nodes, edges) if nodes.len() == 3 && edges.iter().map(|e| (e.from.as_str(), e.to.as_str(), e.label.as_str())).collect::<Vec<_>>() == [("web","api","Request"),("api","queue","Enqueue"),("queue","api","Retry"),("api","web","Response")])
    );
    assert!(matches!(&visuals[6], Viz::Sequence(_, edges) if edges[1].from == "storage" && edges[2].to == "observer"));
    assert!(matches!(&visuals[7], Viz::Ui(340.,226., shapes) if shapes.len() == 12));
    assert!(
        matches!(&visuals[8], Viz::Ui(320.,180., shapes) if shapes.contains(&Shape::Circle(104.,90.,38.)) && shapes.contains(&Shape::Line(190.,90.,146.,90.,true)))
    );
    assert!(
        matches!(&visuals[9], Viz::Bar(rows) if rows.iter().map(|r| (r.1.as_str(),r.2)).collect::<Vec<_>>() == [("-4",-4.),("3",3.),("0",0.),("12",12.)])
    );
    assert_eq!(
        visuals[24],
        Viz::Media {
            video: false,
            path: "/tmp/example-media/mixed report.png".into(),
            caption: "Release screenshot".into()
        }
    );
    assert_eq!(
        visuals[25],
        Viz::Media {
            video: true,
            path: "/tmp/example-media/clip with spaces.mp4".into(),
            caption: "Release walkthrough".into()
        }
    );
    assert_eq!(previews(&Message::new(Role::Assistant, format!("{}{}", reports[0], reports[1]))).len(), 10);
    let source = "```viz\nbar\n1 A\n```\n".repeat(17);
    assert_eq!(previews(&Message::new(Role::Assistant, &source)).len(), 16);
    assert!(previews(&Message::new(Role::User, &source)).is_empty());
    assert!(previews(&Message::new(Role::Tool, &source)).is_empty());
}

#[test]
fn visualization_complete_record_updates() {
    let partial = "Before\n```viz\nbar\n2 A";
    let suffix = "```\nAfter";
    let full = format!("{partial}\n{suffix}");
    let literal = "Before\n````markdown\n```viz\nbar\n2 A\n```\n````\nAfter";
    for agent in crate::agent_kind::AGENTS.into_iter().filter(|agent| agent.format.is_some()) {
        let format = agent.format.unwrap();
        let path = std::env::temp_dir().join(format!("nucli-viz-update-{}.jsonl", uuid::Uuid::new_v4()));
        let mut history = format!("{}\n", event(format, "user", "Draw", 1, None));
        let mut first = event(format, "assistant", partial, 2, Some(1));
        if format == Format::Codex {
            first["payload"]["id"] = json!("report");
        }
        history.push_str(&format!("{first}\n"));
        std::fs::write(&path, &history).unwrap();
        let messages = read(&path, format);
        let last = messages.last().unwrap();
        assert_eq!(message_markdown(last), partial);
        assert_eq!(count(&messages), 0);
        assert_eq!(
            crate::chat_text::shown(last, &Default::default())
                .iter()
                .map(|(_, text, _)| text.as_str())
                .collect::<Vec<_>>(),
            ["Before", "bar", "2 A"]
        );
        let completed = |text: &str| json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"report","content":[{"text":text}]}}});
        let update =
            if format == Format::Codex { completed(&full) } else { event(format, "assistant", suffix, 3, Some(2)) };
        history.push_str(&format!("{update}\n"));
        std::fs::write(&path, &history).unwrap();
        for _ in 0..3 {
            let messages = read(&path, format);
            assert_eq!(messages.len(), 2, "{}", agent.name);
            let last = messages.last().unwrap();
            assert_eq!(message_markdown(last), full);
            assert_eq!(count(&messages), 1);
            let lines: Vec<_> = last.text.lines().collect();
            assert_eq!(fence_body(&last.text, &lines, 2, 4), "bar\n2 A\n");
            assert_eq!(
                crate::chat_text::shown(last, &Default::default())
                    .iter()
                    .map(|(_, text, _)| text.as_str())
                    .collect::<Vec<_>>(),
                ["Before", "bar", "2 A", "After"]
            );
        }
        if format == Format::Codex {
            history.push_str(&format!("{}\n", completed(literal)));
            std::fs::write(&path, &history).unwrap();
        } else {
            let replacement = event(format, "assistant", literal, 2, Some(1));
            std::fs::write(&path, "").unwrap();
            assert!(read(&path, format).is_empty());
            std::fs::write(&path, format!("{}\n{replacement}\n", event(format, "user", "Draw", 1, None))).unwrap();
        }
        let messages = read(&path, format);
        assert_eq!(messages.len(), 2);
        assert_eq!(count(&messages), 0);
        assert_eq!(message_markdown(messages.last().unwrap()), literal);
        std::fs::write(&path, "").unwrap();
        assert!(read(&path, format).is_empty());
        std::fs::remove_file(path).unwrap();
        println!("{}: partial, completion, repeated read, exact copy, replacement, rollback passed", agent.name);
    }
}
