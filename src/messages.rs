use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

use crate::transcript::Format;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

pub fn read(path: &Path, format: Format, tail: u64) -> Vec<Message> {
    let Ok(mut file) = std::fs::File::open(path) else { return Vec::new() };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let start = len.saturating_sub(tail);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines = text.lines().skip(usize::from(start > 0));
    parse(format, lines)
}

pub fn parse<'a>(format: Format, lines: impl Iterator<Item = &'a str>) -> Vec<Message> {
    let mut messages: Vec<Message> = Vec::new();
    for line in lines {
        if !wanted(format, line) {
            continue;
        }
        let Ok(json) = serde_json::from_str::<Value>(line) else { continue };
        for message in match format {
            Format::Claude => claude(&json),
            Format::Codex => codex(&json),
            Format::Pi => pi(&json),
            Format::Gemini => gemini(&json),
        } {
            push(&mut messages, message);
        }
    }
    messages
}

fn wanted(format: Format, line: &str) -> bool {
    match format {
        Format::Claude => {
            (line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\""))
                && !line.contains("\"type\":\"api-request")
        }
        Format::Codex => line.contains("\"response_item\""),
        Format::Pi | Format::Gemini => true,
    }
}

fn push(messages: &mut Vec<Message>, message: Message) {
    let text = message.text.trim();
    if text.is_empty() || (message.role == Role::User && text.starts_with('<')) {
        return;
    }
    match messages.last_mut() {
        Some(last) if last.role == message.role && message.role != Role::User => {
            last.text.push('\n');
            last.text.push_str(text);
        }
        _ => messages.push(Message { role: message.role, text: text.to_string() }),
    }
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| {
                matches!(block["type"].as_str(), Some("text" | "input_text" | "output_text")) || block["type"].is_null()
            })
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn tool(name: &str, input: &Value) -> Message {
    let input = match input {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::String(text.clone())),
        other => other.clone(),
    };
    let detail = ["command", "cmd", "description", "file_path", "path", "pattern", "prompt", "query", "url"]
        .iter()
        .find_map(|key| match &input[*key] {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
            _ => None,
        })
        .or_else(|| input.as_str().map(String::from))
        .unwrap_or_default();
    let detail = detail.lines().next().unwrap_or_default();
    Message { role: Role::Tool, text: format!("{name} {detail}").trim().to_string() }
}

fn claude(json: &Value) -> Vec<Message> {
    if json["isSidechain"] == true || json["isMeta"] == true || json["isCompactSummary"] == true {
        return Vec::new();
    }
    let content = &json["message"]["content"];
    match json["type"].as_str() {
        Some("user") if content.is_string() => vec![Message { role: Role::User, text: text_of(content) }],
        Some("user") => {
            let text = content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            vec![Message { role: Role::User, text }]
        }
        Some("assistant") => content
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => Some(Message { role: Role::Assistant, text: block["text"].as_str()?.to_string() }),
                Some("tool_use") => Some(tool(block["name"].as_str()?, &block["input"])),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn codex(json: &Value) -> Vec<Message> {
    let payload = &json["payload"];
    if json["type"] != "response_item" {
        return Vec::new();
    }
    match (payload["type"].as_str(), payload["role"].as_str()) {
        (Some("message"), Some("user")) => vec![Message { role: Role::User, text: text_of(&payload["content"]) }],
        (Some("message"), Some("assistant")) => {
            vec![Message { role: Role::Assistant, text: text_of(&payload["content"]) }]
        }
        (Some("function_call" | "custom_tool_call"), _) => {
            let input = if payload["arguments"].is_null() { &payload["input"] } else { &payload["arguments"] };
            vec![tool(payload["name"].as_str().unwrap_or("tool"), input)]
        }
        _ => Vec::new(),
    }
}

fn pi(json: &Value) -> Vec<Message> {
    let message = &json["message"];
    if json["type"] != "message" {
        return Vec::new();
    }
    let content = &message["content"];
    match message["role"].as_str() {
        Some("user") => vec![Message { role: Role::User, text: text_of(content) }],
        Some("assistant") => content
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => Some(Message { role: Role::Assistant, text: block["text"].as_str()?.to_string() }),
                Some("toolCall") => Some(tool(block["name"].as_str()?, &block["arguments"])),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn gemini(json: &Value) -> Vec<Message> {
    let role = match json["type"].as_str() {
        Some("user") => Role::User,
        Some("gemini") => Role::Assistant,
        _ => return Vec::new(),
    };
    let mut messages = vec![Message { role, text: text_of(&json["content"]) }];
    for call in json["toolCalls"].as_array().into_iter().flatten() {
        if let Some(name) = call["name"].as_str() {
            messages.push(tool(name, &call["args"]));
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(messages: &[Message]) -> Vec<(Role, &str)> {
        messages.iter().map(|message| (message.role, message.text.as_str())).collect()
    }

    #[test]
    fn reads_claude_turns() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"fix the bug"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"Caveat"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hm"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test\nmore","description":"Run tests"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Fixed."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"All green."}]}}"#,
            r#"{"type":"api-request-blob","message":{"role":"user","content":[{"type":"text","text":"x"}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"sub"}]}}"#,
            r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued"}}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Claude, lines.into_iter())),
            vec![(Role::User, "fix the bug"), (Role::Tool, "Bash cargo test"), (Role::Assistant, "Fixed.\nAll green."),]
        );
    }

    #[test]
    fn reads_codex_pi_and_gemini() {
        let codex = [
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"add tests"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"ls\"]}"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Codex, codex.into_iter())),
            vec![(Role::User, "add tests"), (Role::Tool, "shell bash -lc ls"), (Role::Assistant, "Done")]
        );
        let pi = [
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}"#,
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"toolCall","name":"read","arguments":{"path":"/a"}},{"type":"text","text":"read it"}]}}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Pi, pi.into_iter())),
            vec![(Role::User, "hi"), (Role::Tool, "read /a"), (Role::Assistant, "read it")]
        );
        let gemini = [r#"{"type":"user","content":"hi"}"#, r#"{"type":"gemini","content":"hello"}"#];
        assert_eq!(
            roles(&parse(Format::Gemini, gemini.into_iter())),
            vec![(Role::User, "hi"), (Role::Assistant, "hello")]
        );
    }
}
