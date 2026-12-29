use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use nucli_core::react::{self, Reaction, Speaker, Turn};
use serde_json::Value;

use crate::acts::Act;
use crate::transcript::Format;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Call {
    pub name: String,
    pub detail: String,
    pub server: Option<String>,
    pub count: usize,
    pub done: usize,
    pub result: Option<String>,
    pub failed: bool,
    pub added: usize,
    pub removed: usize,
    pub diff: Vec<String>,
    pub input: Arc<str>,
    pub output: Arc<str>,
    pub acts: Arc<[Act]>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskKind {
    Shell,
    Agent,
    Monitor,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Task {
    pub id: String,
    pub kind: TaskKind,
    pub label: String,
    pub detail: String,
    pub output: PathBuf,
    pub status: Option<String>,
    pub at: Option<std::time::SystemTime>,
    pub owner: Option<String>,
}

const DIFF_LINES: usize = 400;
const OUTPUT_LINES: usize = 2000;
const OUTPUT_BYTES: usize = 64000;

fn capped(text: &str) -> Arc<str> {
    let mut end = text.len().min(OUTPUT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[..end];
    let end = text.match_indices('\n').nth(OUTPUT_LINES - 1).map_or(text.len(), |(index, _)| index);
    Arc::from(text[..end].trim_end())
}

fn full_input(input: &Value) -> String {
    let input = match input {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::String(text.clone())),
        other => other.clone(),
    };
    match &input {
        Value::String(text) => text.clone(),
        Value::Object(map) if map.len() <= 2 && input["command"].is_string() => {
            input["command"].as_str().unwrap_or_default().to_string()
        }
        Value::Object(map) if map.is_empty() => String::new(),
        _ => serde_json::to_string_pretty(&input).unwrap_or_default(),
    }
}

impl Call {
    pub fn read_acts(&mut self) {
        if self.server.is_none() {
            self.acts = crate::acts::read(&self.input, &self.output).into();
        }
    }

    fn patch<'a>(&mut self, lines: impl Iterator<Item = &'a str>) {
        for line in lines {
            match line.chars().next() {
                Some('+') => self.added += 1,
                Some('-') => self.removed += 1,
                _ => {}
            }
            if self.diff.len() < DIFF_LINES {
                self.diff.push(line.to_string());
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Picture {
    pub image: Arc<gpui::Image>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    Shell,
    Slash,
}

pub const NOTE: &str = "[nucli] Marked video, ";

pub fn command(text: &str) -> Option<Command> {
    if text.starts_with('!') {
        return Some(Command::Shell);
    }
    let name = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
    (!name.is_empty() && !name.contains('/')).then_some(Command::Slash)
}

pub fn bare(text: &str) -> &str {
    match command(text) {
        Some(Command::Shell) => text.trim_start_matches('!').trim_start(),
        _ => text,
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Message {
    pub role: Role,
    pub text: String,
    pub call: Option<Call>,
    pub at: Option<std::time::SystemTime>,
    pub took: Option<u64>,
    pub images: Vec<Picture>,
    pub error: bool,
    pub passes: bool,
    pub task: Option<Task>,
    pub resets: Option<std::time::SystemTime>,
    pub output: Arc<str>,
    pub thought: Option<Arc<str>>,
    pub reactions: Vec<Reaction>,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Message {
            role,
            text: text.into(),
            call: None,
            at: None,
            took: None,
            images: Vec::new(),
            error: false,
            passes: false,
            task: None,
            resets: None,
            output: Arc::from(""),
            thought: None,
            reactions: Vec::new(),
        }
    }

    pub fn missing() -> Self {
        Message::new(Role::Tool, "")
    }

    pub fn is_missing(&self) -> bool {
        self.role == Role::Tool && self.call.is_none() && self.text.is_empty()
    }

    pub fn lift(&mut self) {
        if self.role != Role::Tool
            && self.reactions.is_empty()
            && let Some((reactions, text)) = react::take(&self.text)
        {
            (self.reactions, self.text) = (reactions, text);
        }
    }

    pub fn is_aside(&self) -> bool {
        self.images.is_empty() && self.text.starts_with('[')
    }

    pub fn written(&self) -> String {
        react::write(&self.reactions, &self.text)
    }
}

pub fn turns(messages: &[Message]) -> Vec<Turn<'_>> {
    let speaker = |message: &Message| match message.role {
        Role::Tool => Speaker::Other,
        _ if message.error || message.task.is_some() => Speaker::Other,
        Role::User if marker(&message.text) => Speaker::Event,
        Role::User if message.text.starts_with("[nucli]") && crate::acts::from_user(&message.text).0.is_empty() => {
            Speaker::Event
        }
        Role::User => Speaker::User,
        Role::Assistant => Speaker::Agent,
    };
    messages
        .iter()
        .map(|message| Turn {
            speaker: speaker(message),
            text: &message.text,
            pictures: !message.images.is_empty(),
            reactions: &message.reactions,
            at: message.at.and_then(|at| Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64)),
        })
        .collect()
}

pub fn thought(messages: &[Message]) -> Option<&str> {
    let end = messages.iter().rposition(|message| message.role != Role::Tool).unwrap_or(0);
    messages[end..].iter().rev().find_map(|message| message.thought.as_deref())
}

#[derive(Default)]
struct Tail {
    offset: u64,
    log: Log,
    tree: Tree,
    notices: HashMap<String, Option<std::time::SystemTime>>,
    agents: AgentCalls,
}

#[derive(Default)]
pub struct AgentCalls {
    open: HashMap<String, String>,
    pub done: HashMap<String, Option<std::time::SystemTime>>,
}

impl AgentCalls {
    fn note(&mut self, line: &str) {
        if !line.contains("\"assistant\"") && !line.contains("\"user\"") {
            return;
        }
        let Ok(json) = serde_json::from_str::<Value>(line) else { return };
        if json["isSidechain"] == true {
            return;
        }
        let assistant = json["type"] == "assistant";
        let user = json["type"] == "user";
        let prompt = user
            && json["message"]["content"].is_string()
            && json["isMeta"] != true
            && !json["message"]["content"].as_str().unwrap_or_default().contains("<task-notification>");
        let at = json["timestamp"].as_str().and_then(crate::usage::parse_time);
        let content = json["message"]["content"].as_array();
        let message = json["message"]["id"].as_str().unwrap_or_default().to_string();
        if assistant {
            let moved: Vec<String> =
                self.open.iter().filter(|(_, at)| **at != message).map(|(id, _)| id.clone()).collect();
            for id in moved {
                self.open.remove(&id);
                self.done.insert(id, at);
            }
        }
        for block in content.into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") if matches!(block["name"].as_str(), Some("Agent" | "Task")) => {
                    if let Some(id) = block["id"].as_str() {
                        self.open.insert(id.to_string(), message.clone());
                    }
                }
                Some("tool_result") => {
                    let Some(id) = block["tool_use_id"].as_str() else { continue };
                    if self.open.remove(id).is_none() {
                        continue;
                    }
                    if json["toolUseResult"]["isAsync"] != true {
                        self.done.insert(id.to_string(), at);
                    }
                }
                _ => {}
            }
        }
        if prompt {
            for id in std::mem::take(&mut self.open).into_keys() {
                self.done.insert(id, at);
            }
        }
    }
}

#[derive(Default)]
struct Tree {
    nodes: HashMap<String, Node>,
    tip: Option<String>,
    lines: Vec<Line>,
}

struct Node {
    parent: Option<String>,
    depth: usize,
    message: bool,
    prompt: bool,
}

struct Line {
    range: std::ops::Range<u64>,
    id: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    #[serde(rename = "type")]
    kind: Option<Value>,
    uuid: Option<Value>,
    parent_uuid: Option<Value>,
    logical_parent_uuid: Option<Value>,
    is_sidechain: Option<Value>,
    id: Option<Value>,
    parent_id: Option<Value>,
}

fn link(format: Format, line: &str) -> Option<(String, Node)> {
    let link: Link = serde_json::from_str(line).ok()?;
    let text = |value: &Option<Value>| value.as_ref().and_then(Value::as_str).map(String::from);
    let kind = link.kind.as_ref().and_then(Value::as_str);
    let node = |parent, message, prompt| Node { parent, depth: 0, message, prompt };
    match format {
        Format::Claude if link.is_sidechain != Some(Value::Bool(true)) => Some((
            text(&link.uuid)?,
            node(
                text(&link.parent_uuid).or_else(|| text(&link.logical_parent_uuid)),
                matches!(kind, Some("user" | "assistant")),
                kind == Some("user") && !line.contains(r#""type":"tool_result""#),
            ),
        )),
        Format::Pi if kind != Some("session") => Some((text(&link.id)?, node(text(&link.parent_id), true, true))),
        _ => None,
    }
}

impl Tree {
    fn add(&mut self, format: Format, line: &str, range: std::ops::Range<u64>) -> bool {
        if !matches!(format, Format::Claude | Format::Pi) {
            return false;
        }
        let link = link(format, line);
        if wanted(format, line) {
            self.lines.push(Line { range, id: link.as_ref().map(|(id, _)| id.clone()) });
        }
        let Some((id, mut node)) = link.filter(|(id, _)| !self.nodes.contains_key(id)) else { return false };
        node.parent = match node.parent {
            Some(parent) if self.nodes.contains_key(&parent) => Some(parent),
            Some(_) => self.tip.clone(),
            None => None,
        };
        let parent = node.parent.clone();
        node.depth = parent.as_ref().and_then(|parent| self.nodes.get(parent)).map_or(0, |node| node.depth + 1);
        let message = node.message;
        self.nodes.insert(id.clone(), node);
        if !message {
            return false;
        }
        match self.tip.replace(id.clone()) {
            Some(old) if parent.as_ref() != Some(&old) => self.abandons(&old, &id),
            _ => false,
        }
    }

    fn parent(&self, id: &str) -> Option<&str> {
        self.nodes.get(id).and_then(|node| node.parent.as_deref())
    }

    fn abandons(&self, from: &str, to: &str) -> bool {
        let depth = |id: &str| self.nodes.get(id).map_or(0, |node| node.depth);
        let (mut from, mut to) = (Some(from), Some(to));
        while let Some(old) = from {
            if Some(old) == to {
                return false;
            }
            match to {
                Some(new) if depth(new) > depth(old) => to = self.parent(new),
                _ if self.nodes.get(old).is_some_and(|node| node.prompt) => return true,
                _ => from = self.parent(old),
            }
        }
        false
    }

    fn path(&self) -> HashSet<&str> {
        std::iter::successors(self.tip.as_deref(), |id| self.parent(id)).collect()
    }

    fn keeps(&self, path: &HashSet<&str>, id: &str) -> bool {
        path.contains(id)
            || self
                .nodes
                .get(id)
                .is_some_and(|node| !node.prompt && node.parent.as_deref().is_none_or(|parent| path.contains(parent)))
    }

    fn replay(&self, mut file: &std::fs::File, format: Format, sidechain: bool) -> Log {
        let path = self.path();
        let mut log = Log { sidechain, ..Log::default() };
        let mut bytes = Vec::new();
        for line in &self.lines {
            if line.id.as_deref().is_some_and(|id| !self.keeps(&path, id)) {
                continue;
            }
            bytes.clear();
            if file.seek(SeekFrom::Start(line.range.start)).is_ok()
                && file.take(line.range.end - line.range.start).read_to_end(&mut bytes).is_ok()
            {
                log.line(format, String::from_utf8_lossy(&bytes).trim_end_matches('\r'));
            }
        }
        log
    }
}

fn codex_parent(path: &Path, before: u64, log: &mut Log) {
    let Some(sessions) = path.ancestors().nth(4) else { return };
    let Some((parent, inherited)) = crate::history::codex_fork(path) else { return };
    let files = crate::history::newest(sessions, usize::MAX, usize::MAX);
    let Some((parent, _)) = files
        .into_iter()
        .find(|(file, _)| file.file_stem().is_some_and(|stem| stem.to_string_lossy().ends_with(&parent)))
    else {
        return;
    };
    let before = before.min(inherited);
    codex_parent(&parent, before, log);
    let Ok(text) = std::fs::read_to_string(&parent) else { return };
    for line in text.lines() {
        let ordinal = serde_json::from_str::<Value>(line).ok().and_then(|json| json["ordinal"].as_u64());
        if ordinal.is_some_and(|ordinal| ordinal < before) {
            log.line(Format::Codex, line);
        }
    }
}

static TAILS: Mutex<Option<HashMap<PathBuf, Tail>>> = Mutex::new(None);

pub fn read(path: &Path, format: Format) -> Vec<Message> {
    with_tail(path, format, |tail, _| tail.log.messages.clone()).unwrap_or_default()
}

fn with_tail<T>(path: &Path, format: Format, take: impl FnOnce(&mut Tail, &std::fs::File) -> T) -> Option<T> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let mut guard = TAILS.lock().unwrap_or_else(PoisonError::into_inner);
    let tails = guard.get_or_insert_with(HashMap::new);
    if tails.len() >= 64 && !tails.contains_key(path) {
        tails.clear();
    }
    let tail = tails.entry(path.to_path_buf()).or_default();
    if len < tail.offset || tail.offset == 0 {
        *tail = Tail::default();
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        tail.log.sidechain = real.parent().is_some_and(|folder| folder.ends_with("subagents"));
        if format == Format::Codex {
            codex_parent(path, u64::MAX, &mut tail.log);
        }
    }
    let mut bytes = Vec::new();
    if len > tail.offset
        && (&file).seek(SeekFrom::Start(tail.offset)).is_ok()
        && (&file).take(len - tail.offset).read_to_end(&mut bytes).is_ok()
        && let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n')
    {
        let mut forked = false;
        let mut at = tail.offset;
        for raw in bytes[..end].split(|byte| *byte == b'\n') {
            let range = at..at + raw.len() as u64;
            at = range.end + 1;
            let line = String::from_utf8_lossy(raw);
            let line = line.strip_suffix('\r').unwrap_or(&line);
            if line.contains("<task-notification>") {
                note_notices(line, &mut tail.notices);
            }
            tail.agents.note(line);
            forked |= tail.tree.add(format, line, range);
            tail.log.line(format, line);
        }
        tail.offset += end as u64 + 1;
        if forked {
            tail.log = tail.tree.replay(&file, format, tail.log.sidechain);
        }
    }
    Some(take(tail, &file))
}

pub fn branch(path: &Path, branch: &nucli_core::chips::Branch) -> bool {
    with_tail(path, Format::Pi, |tail, file| {
        if tail.tree.tip == branch.leaf || file.metadata().map(|meta| meta.len()).ok() != Some(branch.size) {
            return false;
        }
        tail.tree.tip = branch.leaf.clone();
        tail.log = tail.tree.replay(file, Format::Pi, tail.log.sidechain);
        true
    })
    .unwrap_or_default()
}

fn note_notices(line: &str, notices: &mut HashMap<String, Option<std::time::SystemTime>>) {
    let at = serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|json| json["timestamp"].as_str().and_then(crate::usage::parse_time));
    let line = line.replace("\\n", "\n").replace("\\/", "/");
    for block in line.split("<task-notification>").skip(1) {
        let tag = |name: &str| -> Option<String> {
            let (_, rest) = block.split_once(&format!("<{name}>"))?;
            Some(rest.split_once(&format!("</{name}>"))?.0.trim().to_string())
        };
        if tag("status").is_some() {
            for name in ["task-id", "tool-use-id"] {
                if let Some(id) = tag(name) {
                    let known = notices.entry(id).or_insert(at);
                    *known = match (*known, at) {
                        (Some(old), Some(new)) => Some(old.max(new)),
                        _ => None,
                    };
                }
            }
        }
    }
}

pub fn agent_calls(path: &Path) -> HashMap<String, Option<std::time::SystemTime>> {
    with_tail(path, Format::Claude, |tail, _| tail.agents.done.clone()).unwrap_or_default()
}

pub fn notices(path: &Path) -> HashMap<String, Option<std::time::SystemTime>> {
    with_tail(path, Format::Claude, |tail, _| tail.notices.clone()).unwrap_or_default()
}

fn wanted(format: Format, line: &str) -> bool {
    match format {
        Format::Claude => {
            (line.contains("\"type\":\"user\"")
                || line.contains("\"type\":\"assistant\"")
                || line.contains("\"subtype\":\"compact_boundary\"")
                || line.contains("\"subtype\":\"turn_duration\"")
                || line.contains("\"queued_command\"")
                || (line.contains("\"type\":\"queue-operation\"") && line.contains("<task-notification>")))
                && !line.contains("\"type\":\"api-request")
        }
        Format::Codex => {
            line.contains("\"response_item\"")
                || line.contains("\"type\":\"compacted\"")
                || (line.contains("\"event_msg\"")
                    && [
                        "\"item_completed\"",
                        "\"agent_message\"",
                        "\"user_message\"",
                        "\"task_started\"",
                        "\"turn_started\"",
                        "\"task_complete\"",
                        "\"turn_complete\"",
                        "\"turn_aborted\"",
                        "\"thread_rolled_back\"",
                    ]
                    .iter()
                    .any(|kind| line.contains(kind)))
        }
        Format::Pi | Format::Gemini | Format::Antigravity => true,
    }
}

#[derive(Default)]
struct Log {
    notified: bool,
    sidechain: bool,
    messages: Vec<Message>,
    time: Option<std::time::SystemTime>,
    calls: HashMap<String, usize>,
    questions: std::collections::HashSet<String>,
    prompts: Vec<(u64, usize)>,
    pictures: std::collections::VecDeque<usize>,
    codex_ids: HashMap<String, usize>,
    codex_previous: Option<(usize, CodexSource, bool)>,
    codex_exec: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CodexSource {
    Response,
    Completed,
    Legacy,
}

const TOOL_PICTURES: usize = 20;

fn questions(input: &Value) -> String {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|question| {
            let options = question["options"].as_array().into_iter().flatten().map(|option| {
                let label = option.as_str().or(option["label"].as_str()).unwrap_or_default();
                match option["description"].as_str().filter(|text| !text.is_empty()) {
                    Some(description) => format!("- **{label}**: {description}"),
                    None => format!("- **{label}**"),
                }
            });
            std::iter::once(format!("**{}**", question["question"].as_str().unwrap_or_default()))
                .chain(options)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn plan<'a>(steps: impl Iterator<Item = (Option<&'a str>, &'a str)>) -> String {
    let steps: Vec<String> = steps
        .map(|(status, title)| {
            let mark = match status {
                Some("completed" | "done") => "✓",
                Some("in_progress") => "▸",
                _ => "○",
            };
            format!("{mark} {title}")
        })
        .collect();
    if steps.is_empty() { String::new() } else { format!("**Plan**\n\n{}", steps.join("\n")) }
}

fn replaced(old: &str, new: &str) -> Vec<String> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = |pairs: &mut dyn Iterator<Item = (&&str, &&str)>| pairs.take_while(|(old, new)| old == new).count();
    let head = same(&mut old.iter().zip(&new));
    let tail = same(&mut old[head..].iter().rev().zip(new[head..].iter().rev()));
    let signed = |sign: char, lines: &[&str]| lines.iter().map(|line| format!("{sign}{line}")).collect::<Vec<_>>();
    [
        signed(' ', &old[..head]),
        signed('-', &old[head..old.len() - tail]),
        signed('+', &new[head..new.len() - tail]),
        signed(' ', &old[old.len() - tail..]),
    ]
    .concat()
}

fn answers(input: &Value) -> String {
    let Some(answers) = input["answers"].as_object() else { return String::new() };
    let many = answers.len() > 1;
    let header = |question: &str| {
        input["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|asked| asked["question"] == question)
            .and_then(|asked| asked["header"].as_str())
            .unwrap_or(question)
            .to_string()
    };
    answers
        .iter()
        .map(|(question, answer)| {
            let answer = answer.as_str().unwrap_or_default();
            if many { format!("{}: {answer}", header(question)) } else { answer.to_string() }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl Log {
    fn line(&mut self, format: Format, line: &str) {
        if !wanted(format, line) {
            return;
        }
        let Ok(json) = serde_json::from_str::<Value>(line) else { return };
        let parse_time = if matches!(format, Format::Codex | Format::Pi) {
            crate::usage::parse_time_precise
        } else {
            crate::usage::parse_time
        };
        self.time = json["timestamp"].as_str().or(json["created_at"].as_str()).and_then(parse_time);
        match format {
            Format::Claude => claude(&json, self),
            Format::Codex => codex(&json, self),
            Format::Pi => pi(&json, self),
            Format::Gemini => gemini(&json, self),
            Format::Antigravity => antigravity(&json, self),
        }
    }

    fn say(&mut self, role: Role, text: &str) {
        let text = match role {
            Role::User => user_text(text),
            _ => Some(text.trim().to_string()).filter(|text| !text.is_empty()),
        };
        let Some(text) = text else { return };
        match self.messages.last_mut() {
            Some(last) if last.role == role && role == Role::Assistant && !last.error && !marker(&last.text) => {
                last.text.push('\n');
                last.text.push_str(&text);
                last.thought = None;
            }
            _ => self.messages.push(Message { at: self.time, ..Message::new(role, text) }),
        }
    }

    fn think(&mut self, text: &str) {
        if let Some((last, thought)) = self.messages.last_mut().zip(nucli_core::working::gist(text)) {
            last.thought = Some(thought.into());
        }
    }

    fn paragraph(&mut self, text: &str) {
        if let Some(last) = self.messages.last_mut().filter(|last| last.role == Role::Assistant && !text.is_empty()) {
            last.text.push('\n');
        }
        self.say(Role::Assistant, text);
    }

    fn attach(&mut self, kind: Command, output: &str) -> bool {
        let Some(last) = self.messages.last_mut() else { return false };
        if last.role != Role::User || command(&last.text) != Some(kind) || !last.output.is_empty() {
            return false;
        }
        let output = output.replace('\t', "    ");
        last.output = capped(output.trim_end().trim_start_matches(['\n', '\r']));
        true
    }

    fn shell_failed(&mut self, failed: bool) {
        if let Some(last) = self.messages.last_mut().filter(|last| last.role == Role::User) {
            last.error = failed;
        }
    }

    fn user(&mut self, text: &str, images: Vec<Picture>) {
        let count = self.messages.len();
        self.say(Role::User, text);
        if images.is_empty() {
            return;
        }
        if self.messages.len() == count {
            self.messages.push(Message { at: self.time, ..Message::new(Role::User, "") });
        }
        if let Some(last) = self.messages.last_mut() {
            last.images = images;
        }
    }

    fn call(&mut self, id: Option<&str>, name: &str, input: &Value) -> Option<&mut Call> {
        let detail = detail(input);
        let line = format!("{name} {detail}").trim().to_string();
        let server = crate::transcript::mcp_server(name).map(String::from);
        let shown = match &server {
            Some(server) => format!("{server} · {}", name.rsplit("__").next().unwrap_or(name)),
            None => name.to_string(),
        };
        let call = Call { name: shown, detail, server, input: capped(&full_input(input)), ..Default::default() };
        self.messages.push(Message { call: Some(call), at: self.time, ..Message::new(Role::Tool, line) });
        let index = self.messages.len() - 1;
        if let Some(id) = id {
            self.calls.insert(id.to_string(), index);
        }
        let call = self.messages[index].call.as_mut()?;
        call.count += 1;
        call.read_acts();
        Some(call)
    }

    fn picture(&mut self, index: usize, pictures: Vec<Picture>) {
        let Some(message) = self.messages.get_mut(index) else { return };
        message.images.extend(pictures);
        if self.pictures.back() != Some(&index) {
            self.pictures.push_back(index);
        }
        while self.pictures.len() > TOOL_PICTURES {
            if let Some(old) = self.pictures.pop_front().and_then(|old| self.messages.get_mut(old)) {
                old.images.clear();
            }
        }
    }

    fn roll_back(&mut self, turns: usize) {
        let Some(back) = turns.checked_sub(1) else { return };
        let users = self.messages.iter().enumerate().filter(|(_, message)| message.role == Role::User);
        self.cut(users.map(|(index, _)| index).rev().nth(back).unwrap_or(0));
    }

    fn cut(&mut self, cut: usize) {
        self.messages.truncate(cut);
        self.calls.retain(|_, index| *index < cut);
        self.pictures.retain(|index| *index < cut);
        self.codex_ids.retain(|_, index| *index < cut);
        self.codex_previous = None;
    }

    fn settle_late(&mut self, id: &str) {
        let Some(&new) = self.calls.get(id) else { return };
        let Some(detail) = self.messages[new].call.as_ref().map(|call| call.detail.clone()) else { return };
        let Some(old) = self.messages[..new].iter().position(|message| {
            message.call.as_ref().is_some_and(|call| call.name == "exec" && call.done == 0 && call.detail == detail)
        }) else {
            return;
        };
        if new + 1 == self.messages.len()
            && let Some(mut message) = self.messages.pop()
        {
            message.at = self.messages[old].at;
            self.messages[old] = message;
            self.calls.insert(id.to_string(), old);
        }
    }

    fn result(&mut self, id: &str, text: String, output: &str, failed: bool) -> Option<&mut Call> {
        let index = *self.calls.get(id)?;
        let call = self.messages.get_mut(index).and_then(|message| message.call.as_mut())?;
        call.done += 1;
        call.result = Some(text);
        call.output = capped(output);
        call.failed |= failed;
        call.read_acts();
        Some(call)
    }
}

pub(crate) fn text_of(content: &Value) -> String {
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

pub(crate) fn detail(input: &Value) -> String {
    let input = match input {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::String(text.clone())),
        other => other.clone(),
    };
    let keys = [
        "command",
        "cmd",
        "CommandLine",
        "skill",
        "description",
        "file_path",
        "TargetFile",
        "path",
        "Path",
        "pattern",
        "prompt",
        "query",
        "url",
        "Role",
        "Message",
        "Prompt",
        "Action",
    ];
    let detail = keys
        .iter()
        .find_map(|key| match &input[*key] {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
            _ => None,
        })
        .or_else(|| input.as_str().map(String::from))
        .unwrap_or_default();
    detail.lines().next().unwrap_or_default().to_string()
}

fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

fn summary(text: &str) -> String {
    let text = text.replace("<tool_use_error>", "").replace("</tool_use_error>", "");
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    match lines.as_slice() {
        [] => "(no output)".to_string(),
        [line] => line.to_string(),
        [line, rest @ ..] => format!("{line}  +{}", plural(rest.len(), "line")),
    }
}

fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    raw_tag(text, name).map(str::trim)
}

fn raw_tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(&format!("<{name}>"))? + name.len() + 2;
    let end = text[start..].find(&format!("</{name}>"))? + start;
    Some(&text[start..end])
}

pub fn user_text(text: &str) -> Option<String> {
    let text = text.trim();
    if text.starts_with('<') && !text.starts_with("<pasted_content id=\"") {
        return None;
    }
    Some(unnoted(&unpasted(text)).trim().to_string()).filter(|text| !text.is_empty())
}

pub fn is_note(line: &str) -> bool {
    line.trim_start().starts_with(NOTE)
}

pub fn assignment(text: &str) -> Option<(String, &str)> {
    let start = text.rfind("\n\n[nucli] idea ")?;
    let line = text[start + 2..].lines().next()?;
    let (_, told) = line.strip_prefix("[nucli] idea ")?.split_once(' ')?;
    let own = format!("{}{}", &text[..start], &text[start + 2 + line.len()..]);
    (told.starts_with("is assigned to you.") && !own.trim().is_empty()).then_some((own, line))
}

pub fn unnoted(text: &str) -> String {
    let text = assignment(text).map_or_else(|| text.to_string(), |(own, _)| own);
    match text.contains(NOTE) {
        true => text.lines().filter(|line| !is_note(line)).collect::<Vec<_>>().join("\n").trim_end().to_string(),
        false => text,
    }
}

fn unpasted(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<pasted_content id=\"") {
        let after = &rest[start..];
        let Some(open) = after.find("\">").map(|end| &after[..end + 2]) else { break };
        let close = format!("\n</{}", &open[1..]);
        let body = &after[open.len()..];
        let Some(end) = body.find(&close) else { break };
        out.push_str(&rest[..start]);
        out.push_str(body[..end].strip_prefix('\n').unwrap_or(&body[..end]));
        rest = &body[end + close.len()..];
    }
    out + rest
}

pub(crate) fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut escape = false;
    for character in text.chars() {
        match (escape, character) {
            (false, '\x1b') => escape = true,
            (true, character) if character.is_ascii_alphabetic() => escape = false,
            (true, _) => {}
            (false, character) => out.push(character),
        }
    }
    out
}

fn notified(log: &mut Log, text: &str) -> bool {
    let tag = |name: &str| -> Option<String> {
        let (_, rest) = text.split_once(&format!("<{name}>"))?;
        Some(rest.split_once(&format!("</{name}>"))?.0.trim().to_string())
    };
    let text = text.trim_start();
    if !text.starts_with("<task-notification>")
        && !(text.starts_with("[SYSTEM NOTIFICATION") && text.contains("<task-notification>"))
    {
        return false;
    }
    if let (Some(id), Some(status)) = (tag("task-id"), tag("status")) {
        let mut tasks = log.messages.iter_mut().rev().filter_map(|message| message.task.as_mut());
        if let Some(task) = tasks.find(|task| task.id == id) {
            task.status = Some(status);
        }
    }
    true
}

fn backgrounded(text: &str) -> Option<(String, PathBuf)> {
    let (_, rest) = text.split_once("backgrounded by user with ID: ")?;
    let (id, rest) = rest.split_once('.')?;
    let (_, path) = rest.split_once("Output is being written to: ")?;
    Some((id.trim().to_string(), PathBuf::from(path.trim().trim_end_matches('.'))))
}

fn background(name: &str, result: &Value, output: &str) -> Option<(String, PathBuf)> {
    if name == "Monitor" {
        return result["taskId"].as_str().map(|id| (id.to_string(), PathBuf::new()));
    }
    let id = result["backgroundTaskId"].as_str().or(result["agentId"].as_str().filter(|_| result["isAsync"] == true));
    let path = result["backgroundOutputPath"].as_str().or(result["outputFile"].as_str());
    match (id, path) {
        (Some(id), Some(path)) => Some((id.to_string(), PathBuf::from(path))),
        _ => backgrounded(output),
    }
}

fn task_kind(name: &str) -> TaskKind {
    match name {
        "Agent" | "Task" => TaskKind::Agent,
        "Monitor" => TaskKind::Monitor,
        _ => TaskKind::Shell,
    }
}

fn claude_command(log: &mut Log, text: &str) -> bool {
    if let Some(name) = tag(text, "command-name") {
        log.say(Role::User, &format!("{name} {}", tag(text, "command-args").unwrap_or_default()));
    } else if let Some(input) = tag(text, "bash-input") {
        log.say(Role::User, &format!("!{input}"));
    } else if let Some(output) = raw_tag(text, "local-command-stdout") {
        if !log.attach(Command::Slash, output) {
            log.say(Role::Assistant, &plain(output.trim()));
        }
    } else if let Some(output) = raw_tag(text, "bash-stdout") {
        let task = backgrounded(output);
        let output = [output.trim_end(), raw_tag(text, "bash-stderr").unwrap_or_default()].join("\n");
        if !output.trim().is_empty() && !log.attach(Command::Shell, &output) {
            log.say(Role::Assistant, &format!("```\n{}\n```", plain(output.trim())));
        }
        let command = log.messages.iter().rev().find(|message| message.role == Role::User).map(|message| {
            let command = message.text.strip_prefix('!').unwrap_or(&message.text);
            command.lines().next().unwrap_or_default().to_string()
        });
        if let (Some((id, path)), Some(command)) = (task, command) {
            let at = log.time;
            if let Some(last) = log.messages.last_mut() {
                last.task = Some(Task {
                    id,
                    kind: TaskKind::Shell,
                    label: command.clone(),
                    detail: command,
                    output: path,
                    status: None,
                    at,
                    owner: None,
                });
            }
        }
    } else {
        return false;
    }
    true
}

fn claude_result(name: &str, block: &Value, result: &Value) -> String {
    let patch = || {
        let lines: Vec<&str> = result["structuredPatch"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|hunk| hunk["lines"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        let count = |sign: char| lines.iter().filter(|line| line.starts_with(sign)).count();
        format!("{} and {}", plural(count('+'), "addition"), plural(count('-'), "removal"))
    };
    match name {
        _ if block["is_error"] == true => summary(&text_of(&block["content"])),
        "Read" if result["type"] == "image" => "Read image".to_string(),
        "Read" => match result["file"]["numLines"].as_u64() {
            Some(lines) => format!("Read {}", plural(lines as usize, "line")),
            None => "Read".to_string(),
        },
        "Write" if result["type"] == "create" => {
            format!("Wrote {}", plural(result["content"].as_str().unwrap_or_default().lines().count(), "line"))
        }
        "Edit" | "MultiEdit" | "Write" if result["structuredPatch"].is_array() => patch(),
        "Skill" => "Loaded skill".to_string(),
        "Agent" | "Task" if result["isAsync"] == true => "Backgrounded agent".to_string(),
        "Agent" | "Task" => "Done".to_string(),
        _ => summary(&text_of(&block["content"])),
    }
}

fn image(source: &Value) -> Option<Picture> {
    use base64::Engine;
    let format = gpui::ImageFormat::from_mime_type(source["media_type"].as_str()?)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(source["data"].as_str()?).ok()?;
    Some(picture(format, bytes))
}

pub fn picture_file(path: &Path) -> Option<Picture> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    let format = gpui::ImageFormat::from_mime_type(&format!("image/{}", extension.replace("jpg", "jpeg")))?;
    Some(picture(format, std::fs::read(path).ok()?))
}

fn picture(format: gpui::ImageFormat, bytes: Vec<u8>) -> Picture {
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok())
        .unwrap_or((0, 0));
    Picture { image: Arc::new(gpui::Image::from_bytes(format, bytes)), width, height }
}

fn relayed(json: &Value) -> bool {
    matches!(json["origin"]["kind"].as_str(), Some("coordinator" | "human"))
}

fn relayed_text(text: &str) -> &str {
    let Some((_, message)) = text.split_once(" while you were working:\n") else { return text };
    match message.rsplit_once("\n\n") {
        Some((body, note)) if note.starts_with("Address this") || note.starts_with("This is how") => body,
        _ => message,
    }
}

fn claude(json: &Value, log: &mut Log) {
    if (json["isSidechain"] == true && !log.sidechain) || json["isCompactSummary"] == true {
        return;
    }
    if json["isMeta"] == true {
        if json["type"] == "user" && relayed(json) {
            log.say(Role::User, relayed_text(&text_of(&json["message"]["content"])));
        }
        return;
    }
    let content = &json["message"]["content"];
    match json["type"].as_str() {
        Some("system") if json["subtype"] == "compact_boundary" => {
            let how = if json["compactMetadata"]["trigger"] == "auto" { " automatically" } else { "" };
            log.say(Role::User, &format!("[context compacted{how}]"));
        }
        Some("system") if json["subtype"] == "turn_duration" => {
            if let Some(last) = log.messages.last_mut().filter(|message| message.role == Role::Assistant) {
                last.took = json["durationMs"].as_u64();
            }
        }
        Some("user") if content.is_string() => {
            let text = text_of(content);
            if !notified(log, &text) && !claude_command(log, &text) {
                log.say(Role::User, &text);
            }
        }
        Some("user") => {
            let mut texts = Vec::new();
            let mut answered: Vec<String> = Vec::new();
            let mut images = Vec::new();
            for block in content.as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => texts.extend(block["text"].as_str()),
                    Some("image") => images.extend(image(&block["source"])),
                    Some("tool_result")
                        if log.questions.contains(block["tool_use_id"].as_str().unwrap_or_default()) =>
                    {
                        answered.push(answers(&json["toolUseResult"]));
                    }
                    Some("tool_result") => {
                        let id = block["tool_use_id"].as_str().unwrap_or_default();
                        let name = log
                            .calls
                            .get(id)
                            .and_then(|&index| log.messages.get(index))
                            .map(|message| message.text.split(' ').next().unwrap_or_default().to_string())
                            .unwrap_or_default();
                        let result = &json["toolUseResult"];
                        let text = claude_result(&name, block, result);
                        let output = text_of(&block["content"]);
                        let pictures: Vec<Picture> = block["content"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|part| part["type"] == "image")
                            .filter_map(|part| image(&part["source"]))
                            .collect();
                        if !pictures.is_empty()
                            && let Some(&index) = log.calls.get(id)
                        {
                            log.picture(index, pictures);
                        }
                        let index = log.calls.get(id).copied();
                        let at = log.time;
                        if let Some(call) = log.result(id, text, &output, block["is_error"] == true) {
                            let task = background(&name, result, &output).map(|(task, path)| {
                                let kind = task_kind(&name);
                                let input = serde_json::from_str::<Value>(&call.input).unwrap_or_default();
                                let field = |key: &str| input[key].as_str().map(String::from);
                                Task {
                                    id: task,
                                    kind,
                                    label: match kind {
                                        TaskKind::Monitor => {
                                            field("description").unwrap_or_else(|| call.detail.clone())
                                        }
                                        _ => call.detail.clone(),
                                    },
                                    detail: match kind {
                                        TaskKind::Agent => result["prompt"].as_str().unwrap_or_default().to_string(),
                                        _ => field("command").unwrap_or_else(|| call.input.to_string()),
                                    },
                                    output: path,
                                    status: None,
                                    at,
                                    owner: None,
                                }
                            });
                            let hunks = result["structuredPatch"].as_array().into_iter().flatten();
                            call.patch(
                                hunks
                                    .flat_map(|hunk| hunk["lines"].as_array().into_iter().flatten())
                                    .filter_map(Value::as_str),
                            );
                            if result["type"] == "create" {
                                let content = result["content"].as_str().unwrap_or_default();
                                call.patch(
                                    content
                                        .lines()
                                        .map(|line| format!("+{line}"))
                                        .collect::<Vec<_>>()
                                        .iter()
                                        .map(String::as_str),
                                );
                            }
                            if let (Some(task), Some(message)) = (task, index.and_then(|at| log.messages.get_mut(at))) {
                                message.task = Some(task);
                            }
                        }
                    }
                    _ => {}
                }
            }
            texts.extend(answered.iter().map(String::as_str));
            log.user(&texts.join("\n"), images);
        }
        Some("attachment")
            if json["attachment"]["type"] == "queued_command"
                && json["attachment"]["commandMode"] == "task-notification" =>
        {
            notified(log, &text_of(&json["attachment"]["prompt"]));
        }
        Some("queue-operation") if json["operation"] == "enqueue" => {
            notified(log, json["content"].as_str().unwrap_or_default());
        }
        Some("attachment")
            if json["attachment"]["type"] == "queued_command"
                && (json["attachment"]["commandMode"] == "prompt" || relayed(&json["attachment"])) =>
        {
            let prompt = &json["attachment"]["prompt"];
            let blocks = prompt.as_array().into_iter().flatten();
            let images = blocks.filter(|block| block["type"] == "image").filter_map(|block| image(&block["source"]));
            log.user(&text_of(prompt), images.collect());
        }
        Some("assistant") if json["message"]["model"] == "<synthetic>" && json["isApiErrorMessage"] != true => {}
        Some("assistant") if json["isApiErrorMessage"] == true => {
            let text = text_of(content);
            let noted = |message: &Message| message.role == Role::User && message.text.starts_with('[');
            let last = log.messages.iter().rposition(|message| !noted(message));
            if let Some(index) = last.filter(|&index| {
                let last = &log.messages[index];
                last.role == Role::Assistant && last.error && last.text == text.trim()
            }) {
                log.messages.remove(index);
            }
            if !text.trim().is_empty() {
                let resets = json["apiErrorParams"]["rate_limit_info"]["resetsAt"]
                    .as_u64()
                    .filter(|_| json["apiError"] == "usage_limit_reached")
                    .map(|seconds| std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
                    .or_else(|| crate::limit::parse(text.trim(), log.time.unwrap_or_else(std::time::SystemTime::now)));
                log.messages.push(Message {
                    at: log.time,
                    error: true,
                    passes: json["error"] == "server_error",
                    resets,
                    ..Message::new(Role::Assistant, text.trim())
                });
            }
        }
        Some("assistant") => {
            for block in content.as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => log.say(Role::Assistant, block["text"].as_str().unwrap_or_default()),
                    Some("thinking") => log.think(block["thinking"].as_str().unwrap_or_default()),
                    Some("tool_use") if block["name"] == "ToolSearch" => {}
                    Some("tool_use") if block["name"] == "SubagentHandback" => {
                        log.say(Role::Assistant, block["input"]["message"].as_str().unwrap_or_default());
                    }
                    Some("tool_use")
                        if block["name"] == "AskUserQuestion" && block["input"]["questions"].is_array() =>
                    {
                        log.questions.extend(block["id"].as_str().map(String::from));
                        log.say(Role::Assistant, &questions(&block["input"]));
                    }
                    Some("tool_use") if block["name"] == "ExitPlanMode" && block["input"]["plan"].is_string() => {
                        log.say(
                            Role::Assistant,
                            &format!("**Plan**\n\n{}", block["input"]["plan"].as_str().unwrap_or_default()),
                        );
                    }
                    Some("tool_use") => {
                        log.call(block["id"].as_str(), block["name"].as_str().unwrap_or("tool"), &block["input"]);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn codex_reply(text: &str) -> String {
    text.replace("<proposed_plan>", "**Proposed plan**\n").replace("</proposed_plan>", "").trim().to_string()
}

fn codex_message(log: &mut Log, role: Role, text: &str, id: Option<&str>, source: CodexSource) {
    let text = if role == Role::User { codex_user_text(text) } else { Some(codex_reply(text)) };
    let Some(text) = text.filter(|text| !text.is_empty()) else { return };
    let id = id.filter(|id| !id.is_empty());
    if let Some(index) = id.and_then(|id| log.codex_ids.get(id)).copied() {
        if source == CodexSource::Completed {
            log.messages[index].text = text;
        }
        log.codex_previous = None;
        return;
    }
    let index = log.messages.len();
    if let Some((previous, origin, identified)) = log.codex_previous.take()
        && previous + 1 == index
        && origin != source
        && (!identified
            || id.is_none()
            || role == Role::User && origin == CodexSource::Response && source == CodexSource::Completed)
        && log.messages[previous].role == role
        && log.messages[previous].text == text
    {
        if let Some(id) = id {
            log.codex_ids.insert(id.to_string(), previous);
        }
        return;
    }
    if let Some(id) = id {
        log.codex_ids.insert(id.to_string(), index);
    }
    log.messages.push(Message { at: log.time, ..Message::new(role, text) });
    log.codex_previous = Some((index, source, id.is_some()));
}

pub(crate) fn codex_user_text(text: &str) -> Option<String> {
    if text.trim_start().starts_with("<send_user_message_question_reply>") {
        let replies: Vec<Value> = serde_json::from_str(tag(text, "send_user_message_question_reply")?).ok()?;
        let text = replies
            .iter()
            .filter_map(|reply| Some(format!("Re: {}\n\n{}", reply["question"].as_str()?, reply["answer"].as_str()?)))
            .collect::<Vec<_>>()
            .join("\n\n");
        return (!text.is_empty()).then_some(text);
    }
    let text = user_text(text)?;
    (!text.starts_with("# AGENTS.md instructions for ")
        && !text.starts_with("# AGENTS.md instructions\n\n<INSTRUCTIONS>"))
    .then_some(text)
}

pub(crate) fn codex_shell_command(text: &str) -> Option<(&str, &str, bool)> {
    let record = tag(text, "user_shell_command").filter(|_| text.trim_start().starts_with("<user_shell_command>"))?;
    let command = tag(record, "command").unwrap_or_default();
    let result = tag(record, "result").unwrap_or_default();
    let (head, output) = result.split_once("Output:").unwrap_or((result, ""));
    let code = head.lines().find_map(|line| line.trim().strip_prefix("Exit code:"));
    Some((command, output, code.is_some_and(|code| code.trim() != "0")))
}

fn codex_event(payload: &Value, log: &mut Log) {
    match payload["type"].as_str() {
        Some("item_completed") => {
            let item = &payload["item"];
            let (role, text) = match item["type"].as_str() {
                Some("UserMessage") => (Role::User, text_of(&item["content"])),
                Some("AgentMessage")
                    if !matches!(item["moderation"]["display"]["mode"].as_str(), Some("hide" | "block")) =>
                {
                    let text = item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|block| block["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    (Role::Assistant, text)
                }
                _ => return codex_item(item, log),
            };
            codex_message(log, role, &text, item["id"].as_str(), CodexSource::Completed);
        }
        Some("agent_message" | "user_message") => {
            let role = if payload["type"] == "agent_message" { Role::Assistant } else { Role::User };
            if let Some(text) = payload["message"].as_str() {
                codex_message(log, role, text, None, CodexSource::Legacy);
            }
        }
        Some("task_started" | "turn_started") => log.codex_previous = None,
        Some("task_complete" | "turn_complete" | "turn_aborted") => {
            log.codex_previous = None;
            let error = payload["error"]["message"].as_str().filter(|text| !text.is_empty());
            let interrupted = payload["type"] == "turn_aborted" && payload["reason"] == "interrupted";
            let Some(text) = error.or_else(|| interrupted.then_some("[Request interrupted by user]")) else { return };
            let index = log.messages.len();
            if let Some(id) = payload["turn_id"].as_str() {
                let id = format!("turn-end:{id}");
                if log.codex_ids.contains_key(&id) {
                    return;
                }
                log.codex_ids.insert(id, index);
            }
            let resets = error
                .filter(|_| payload["error"]["codex_error_info"] == "usage_limit_exceeded")
                .and_then(|text| crate::limit::parse(text, log.time.unwrap_or_else(std::time::SystemTime::now)));
            log.messages.push(Message {
                at: log.time,
                error: error.is_some(),
                passes: codex_passes(&payload["error"]),
                resets,
                ..Message::new(Role::Assistant, text)
            });
        }
        Some("thread_rolled_back") => log.roll_back(payload["num_turns"].as_u64().unwrap_or_default() as usize),
        _ => {}
    }
}

fn codex_passes(error: &Value) -> bool {
    let (kind, status) = match &error["codex_error_info"] {
        Value::Object(info) => {
            info.iter().next().map_or(("", None), |(kind, info)| (kind.as_str(), info["http_status_code"].as_u64()))
        }
        info => (info.as_str().unwrap_or_default(), None),
    };
    match kind {
        "server_overloaded" | "internal_server_error" => true,
        "http_connection_failed"
        | "response_stream_connection_failed"
        | "response_stream_disconnected"
        | "response_too_many_failed_attempts" => status.is_none_or(|status| status >= 500),
        _ => crate::failure::is_outage(error["message"].as_str().unwrap_or_default()),
    }
}

fn exec_command(script: &str) -> Option<String> {
    let start = script.find("cmd:").or_else(|| script.find("\"cmd\":"))?;
    let rest = script[start..].split_once(':')?.1.trim_start();
    serde_json::Deserializer::from_str(rest).into_iter::<String>().next()?.ok()
}

fn script_patch(script: &str) -> Option<String> {
    let start = script.find("*** Begin Patch")?.checked_sub(1)?;
    serde_json::Deserializer::from_str(script.get(start..)?).into_iter::<String>().next()?.ok()
}

fn patched(call: &mut Call, patch: &str) {
    let file = patch.lines().find_map(|line| {
        ["*** Update File: ", "*** Add File: ", "*** Delete File: "].iter().find_map(|prefix| line.strip_prefix(prefix))
    });
    if let Some(file) = file {
        call.detail = file.to_string();
    }
    call.patch(patch.lines().filter(|line| {
        (line.starts_with('+') || line.starts_with('-')) && !line.starts_with("+++") && !line.starts_with("---")
    }));
}

fn codex_item(item: &Value, log: &mut Log) {
    let Some(id) = item["id"].as_str() else { return };
    let (name, input) = match item["type"].as_str() {
        Some("CommandExecution") if item["source"] == "user_shell" => return,
        Some("CommandExecution") => {
            let parts: Vec<&str> = item["command"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let command = match parts.as_slice() {
                [_, flag, script] if flag.starts_with('-') && flag.ends_with('c') => script.to_string(),
                _ => parts.join(" "),
            };
            ("exec_command", serde_json::json!({ "command": command }))
        }
        Some("FileChange") => ("apply_patch", Value::Null),
        Some("ImageView") => {
            let path = item["path"].as_str().unwrap_or_default();
            ("view_image", serde_json::json!({ "path": path.strip_prefix("file://").unwrap_or(path) }))
        }
        Some("Extension") if item["kind"] == "web.search" => {
            ("web_search", serde_json::json!({ "query": item["query"] }))
        }
        _ => return,
    };
    let mut replaced = false;
    if let Some(exec) = log.codex_exec.take()
        && let Some(&index) = log.calls.get(&exec)
        && index + 1 == log.messages.len()
        && log.messages[index].call.as_ref().is_some_and(|call| call.done == 0)
    {
        log.messages.pop();
        log.calls.remove(&exec);
        replaced = true;
    }
    let Some(call) = log.call(Some(id), name, &input) else { return };
    if let Some(changes) = item["changes"].as_object() {
        call.detail = changes.keys().next().cloned().unwrap_or_default();
        for change in changes.values() {
            let diff = change["unified_diff"].as_str().unwrap_or_default();
            call.patch(diff.lines().filter(|line| {
                (line.starts_with('+') || line.starts_with('-')) && !line.starts_with("+++") && !line.starts_with("---")
            }));
        }
    }
    let output = item["aggregated_output"].as_str().or(item["stdout"].as_str()).unwrap_or_default().to_string();
    let failed = matches!(item["status"].as_str(), Some("failed" | "declined"))
        || item["exit_code"].as_i64().is_some_and(|code| code != 0);
    let text = if output.trim().is_empty() && !failed { "Done".to_string() } else { summary(&output) };
    log.result(id, text, &output, failed);
    if !replaced {
        log.settle_late(id);
    }
}

fn codex_prompt(content: &Value) -> String {
    let mut content = content.clone();
    if let Some(blocks) = content.as_array_mut() {
        blocks.retain(|block| {
            !block["text"].as_str().is_some_and(|text| text.starts_with("<image ") || text == "</image>")
        });
    }
    text_of(&content)
}

fn codex_images(content: &Value) -> Vec<Picture> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["image_url"].as_str()?.strip_prefix("data:")?.split_once(";base64,"))
        .filter_map(|(media_type, data)| image(&serde_json::json!({ "media_type": media_type, "data": data })))
        .collect()
}

fn codex(json: &Value, log: &mut Log) {
    let payload = &json["payload"];
    match json["type"].as_str() {
        Some("event_msg") => return codex_event(payload, log),
        Some("compacted") => return log.say(Role::User, "[context compacted]"),
        Some("response_item") if json["metadata"]["compaction_output"] != true => {}
        _ => return,
    }
    let id = payload["id"].as_str();
    match (payload["type"].as_str(), payload["role"].as_str()) {
        (Some("message"), Some("user")) => {
            let text = codex_prompt(&payload["content"]);
            match codex_shell_command(&text) {
                Some((command, output, failed)) => {
                    log.say(Role::User, &format!("!{command}"));
                    log.attach(Command::Shell, output);
                    log.shell_failed(failed);
                }
                None => {
                    codex_message(log, Role::User, &text, id, CodexSource::Response);
                    let pictures = codex_images(&payload["content"]);
                    let message = log.messages.last_mut().filter(|message| message.role == Role::User);
                    if let Some(message) = message.filter(|_| !pictures.is_empty()) {
                        message.images = pictures;
                    }
                }
            }
        }
        (Some("message"), Some("assistant")) => {
            codex_message(log, Role::Assistant, &text_of(&payload["content"]), id, CodexSource::Response);
        }
        (Some("reasoning"), _) => {
            let parts = payload["summary"].as_array().into_iter().flatten();
            log.think(&parts.filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n\n"));
        }
        (Some("function_call"), _) if payload["name"] == "update_plan" => {
            let arguments: Value =
                payload["arguments"].as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
            let steps = arguments["plan"].as_array().into_iter().flatten();
            let steps = steps.map(|step| (step["status"].as_str(), step["step"].as_str().unwrap_or_default()));
            log.say(Role::Assistant, &plan(steps));
        }
        (Some("function_call"), _) if payload["name"] == "wait" => {}
        (Some("function_call" | "custom_tool_call"), _) => {
            let input = if payload["arguments"].is_null() { &payload["input"] } else { &payload["arguments"] };
            let name = payload["name"].as_str().unwrap_or("tool");
            if name == "exec" && payload["type"] == "custom_tool_call" {
                log.codex_exec = payload["call_id"].as_str().map(String::from);
                let script = input.as_str().unwrap_or_default();
                let id = payload["call_id"].as_str();
                if script.contains("tools.apply_patch(")
                    && let Some(patch) = script_patch(script)
                {
                    if let Some(call) = log.call(id, "apply_patch", &Value::Null) {
                        patched(call, &patch);
                    }
                    return;
                }
                let command = exec_command(script)
                    .or_else(|| script.split('`').nth(1).filter(|_| script.contains('`')).map(String::from))
                    .unwrap_or_else(|| script.to_string());
                let shown = serde_json::json!({ "command": command });
                if let Some(call) = log.call(id, name, &shown).filter(|call| call.acts.is_empty()) {
                    call.input = capped(script);
                }
                return;
            }
            let mut call = log.call(payload["call_id"].as_str(), name, input);
            let task = (name == "spawn_agent")
                .then(|| input.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()))
                .flatten();
            if let (Some(call), Some(task)) =
                (call.as_deref_mut(), task.as_ref().and_then(|input| input["task_name"].as_str()))
            {
                call.detail = task.to_string();
            }
            if let (Some(call), Some(patch)) = (call, input.as_str().filter(|_| name == "apply_patch")) {
                patched(call, patch);
            }
        }
        (Some("function_call_output" | "custom_tool_call_output"), _) => {
            let raw = text_of(&payload["output"]);
            let parsed = serde_json::from_str::<Value>(&raw).ok();
            let output = parsed.as_ref().and_then(|value| value["output"].as_str()).unwrap_or(&raw);
            let failed = output.starts_with("Script failed")
                || output.starts_with("aborted by user")
                || parsed
                    .as_ref()
                    .and_then(|value| value["metadata"]["exit_code"].as_i64())
                    .is_some_and(|code| code != 0);
            let id = payload["call_id"].as_str().unwrap_or_default();
            let running = !failed
                && log
                    .calls
                    .get(id)
                    .and_then(|&index| log.messages.get(index)?.call.as_ref())
                    .is_some_and(|call| call.name == "exec" && call.input.contains("tools.exec_command("));
            if !running {
                log.result(id, summary(output), output, failed);
            }
        }
        _ => {}
    }
}

fn pi(json: &Value, log: &mut Log) {
    let message = &json["message"];
    match json["type"].as_str() {
        Some("message") => {}
        Some("compaction") => return log.say(Role::User, "[context compacted]"),
        Some("custom_message") if json["display"] == true => return log.paragraph(&text_of(&json["content"])),
        _ => return,
    }
    let content = &message["content"];
    match message["role"].as_str() {
        Some("user") => pi_user(&text_of(content), pi_images(content), log),
        Some("bashExecution") => {
            let bang = if message["excludeFromContext"] == true { "!!" } else { "!" };
            log.say(Role::User, &format!("{bang}{}", message["command"].as_str().unwrap_or_default().trim()));
            log.attach(Command::Shell, message["output"].as_str().unwrap_or_default());
            log.shell_failed(message["exitCode"].as_i64().is_some_and(|code| code != 0));
        }
        Some("assistant") => {
            for block in content.as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => log.say(Role::Assistant, block["text"].as_str().unwrap_or_default()),
                    Some("thinking") => log.think(block["thinking"].as_str().unwrap_or_default()),
                    Some("toolCall") => {
                        let arguments = &block["arguments"];
                        let call = log.call(block["id"].as_str(), block["name"].as_str().unwrap_or("tool"), arguments);
                        if let Some(call) = call {
                            let edits =
                                arguments["edits"].as_array().map_or(std::slice::from_ref(arguments), |list| list);
                            for edit in edits {
                                let (Some(old), Some(new)) = (edit["oldText"].as_str(), edit["newText"].as_str())
                                else {
                                    continue;
                                };
                                let removed = old.lines().map(|line| format!("-{line}"));
                                let lines: Vec<String> =
                                    removed.chain(new.lines().map(|line| format!("+{line}"))).collect();
                                call.patch(lines.iter().map(String::as_str));
                            }
                        }
                    }
                    _ => {}
                }
            }
            match message["stopReason"].as_str() {
                Some("aborted") => {
                    let text = "[Request interrupted by user]";
                    log.messages.push(Message { at: log.time, ..Message::new(Role::Assistant, text) });
                }
                Some("error") => pi_error(message["errorMessage"].as_str().unwrap_or("Error"), log),
                _ => {}
            }
        }
        Some("toolResult") => {
            let id = message["toolCallId"].as_str().unwrap_or_default();
            let output = text_of(content);
            log.result(id, summary(&output), &output, message["isError"] == true);
            let pictures = pi_images(content);
            if let Some(&index) = log.calls.get(id).filter(|_| !pictures.is_empty()) {
                log.picture(index, pictures);
            }
        }
        _ => {}
    }
}

pub(crate) fn pi_prompt(text: &str) -> String {
    let skill = text.strip_prefix("<skill name=\"").and_then(|rest| {
        let (name, rest) = rest.split_once('"')?;
        let (_, arguments) = rest.split_once("\n</skill>")?;
        Some(format!("/skill:{name} {}", arguments.trim()))
    });
    unpasted(skill.as_deref().unwrap_or(text).trim()).trim().to_string()
}

fn pi_user(text: &str, images: Vec<Picture>, log: &mut Log) {
    let text = pi_prompt(text);
    if !text.is_empty() || !images.is_empty() {
        log.messages.push(Message { at: log.time, images, ..Message::new(Role::User, text) });
    }
}

fn pi_images(content: &Value) -> Vec<Picture> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "image")
        .filter_map(|block| image(&serde_json::json!({ "media_type": block["mimeType"], "data": block["data"] })))
        .collect()
}

pub(crate) fn marker(text: &str) -> bool {
    text.starts_with("[Request interrupted")
}

fn pi_error(text: &str, log: &mut Log) {
    let text = text.trim();
    log.messages.push(Message {
        at: log.time,
        error: true,
        passes: crate::failure::is_outage(text),
        resets: crate::limit::parse(text, log.time.unwrap_or_else(std::time::SystemTime::now)),
        ..Message::new(Role::Assistant, text)
    });
}

fn gemini(json: &Value, log: &mut Log) {
    let role = match json["type"].as_str() {
        Some("user") => Role::User,
        Some("gemini") => Role::Assistant,
        _ => return,
    };
    if let Some(thought) = json["thoughts"].as_array().and_then(|thoughts| thoughts.last()) {
        log.think(thought["subject"].as_str().or(thought["description"].as_str()).unwrap_or_default());
    }
    log.say(role, &text_of(&json["content"]));
    for call in json["toolCalls"].as_array().into_iter().flatten() {
        let Some(name) = call["name"].as_str() else { continue };
        let status = call["status"].as_str().map(String::from);
        let display = call["resultDisplay"].as_str().map(summary);
        if let Some(entry) = log.call(None, name, &call["args"])
            && let Some(status) = status
        {
            entry.done += 1;
            entry.failed = status == "error";
            entry.output = capped(call["resultDisplay"].as_str().unwrap_or_default());
            entry.result = Some(display.unwrap_or(status));
        }
    }
}

fn antigravity(json: &Value, log: &mut Log) {
    let step = json["step_index"].as_u64().unwrap_or_default();
    let content = json["content"].as_str().unwrap_or_default();
    match json["type"].as_str() {
        Some("USER_INPUT") => {
            let kept = log.prompts.iter().take_while(|(known, _)| *known < step).count();
            if let Some(&(_, start)) = log.prompts.get(kept) {
                log.prompts.truncate(kept);
                log.cut(start);
            }
            log.prompts.push((step, log.messages.len()));
            log.say(Role::User, tag(content, "USER_REQUEST").unwrap_or_default());
        }
        Some("PLANNER_RESPONSE") => {
            log.think(json["thinking"].as_str().unwrap_or_default());
            let last = log.messages.last().and_then(|last| last.text.lines().last());
            let notified = !content.is_empty() && std::mem::take(&mut log.notified);
            match notified || last.is_some_and(|line| line.starts_with(['✓', '▸', '○'])) {
                true => log.paragraph(content),
                false => log.say(Role::Assistant, content),
            }
            for (offset, call) in json["tool_calls"].as_array().into_iter().flatten().enumerate() {
                let id = (step + 1 + offset as u64).to_string();
                antigravity_call(log, id, call["name"].as_str().unwrap_or("tool"), &call["args"]);
            }
        }
        Some("ERROR_MESSAGE") => {
            let error = json["error"].as_str().or(json["error"]["message"].as_str()).unwrap_or(content).trim();
            let text = if error.is_empty() { "The model stopped with an error" } else { error };
            log.messages.push(Message { at: log.time, error: true, ..Message::new(Role::Assistant, text) });
        }
        Some("SYSTEM_MESSAGE") => {
            log.notified = true;
            antigravity_notice(log, content);
        }
        Some("GENERIC") => {
            let id = step.to_string();
            antigravity_result(log, &id, content, json["status"].as_str());
            let media = json["media"].as_array().into_iter().flatten().filter_map(|media| media["uri"].as_str());
            let pictures: Vec<Picture> =
                media.filter_map(|uri| picture_file(Path::new(&crate::folder_from_url(uri)?))).collect();
            if let Some(&index) = log.calls.get(&id).filter(|_| !pictures.is_empty()) {
                log.picture(index, pictures);
            }
        }
        _ => {}
    }
}

fn antigravity_task<'a>(log: &'a mut Log, id: &str) -> Option<&'a mut Task> {
    log.messages.iter_mut().rev().filter_map(|message| message.task.as_mut()).find(|task| task.id == id)
}

fn antigravity_call(log: &mut Log, id: String, name: &str, arguments: &Value) {
    let text = |key: &str| arguments[key].as_str().unwrap_or_default();
    match name {
        "ask_question" if arguments["questions"].is_array() => {
            log.questions.insert(id);
            return log.paragraph(&questions(arguments));
        }
        "update_steps" if arguments["steps"].is_array() => {
            let steps = arguments["steps"].as_array().into_iter().flatten();
            let steps = steps.map(|step| (step["status"].as_str(), step["title"].as_str().unwrap_or_default()));
            return log.paragraph(&plan(steps));
        }
        "send_message" => match antigravity_task(log, text("Recipient")) {
            Some(task) => task.status = None,
            None => return log.paragraph(text("Message")),
        },
        "call_mcp_tool" => {
            let name = format!("mcp__{}__{}", text("ServerName"), text("ToolName"));
            log.call(Some(&id), &name, &arguments["Arguments"]);
            return;
        }
        _ => {}
    }
    let Some(entry) = log.call(Some(&id), name, arguments) else { return };
    let mut lines = replaced(text("Target"), text("Replacement"));
    for chunk in arguments["ReplacementChunks"].as_array().into_iter().flatten() {
        let side = |key: &str| chunk[key].as_str().unwrap_or_default();
        lines.extend(replaced(side("TargetContent"), side("ReplacementContent")));
    }
    if name.starts_with("write") {
        lines.extend(replaced("", text("CodeContent")));
        lines.extend(replaced("", text("Content")));
    }
    entry.patch(lines.iter().map(String::as_str));
}

fn antigravity_notice(log: &mut Log, content: &str) {
    let Some((_, notice)) = content.rsplit_once("<SYSTEM_MESSAGE>\n") else { return };
    let notice = notice.trim_end().trim_end_matches("</SYSTEM_MESSAGE>").trim_end();
    let Some((head, text)) = notice.split_once(" content=") else { return };
    let sender = head.split_whitespace().find_map(|part| part.strip_prefix("sender=")).unwrap_or_default();
    if sender == "system" {
        if text.contains("subagents and background tasks have been stopped") {
            let tasks = log.messages.iter_mut().filter_map(|message| message.task.as_mut());
            tasks.filter(|task| task.status.is_none()).for_each(|task| task.status = Some("stopped".into()));
        }
        return;
    }
    match antigravity_task(log, sender) {
        Some(task) => task.status = Some("completed".into()),
        None if !sender.contains('/') => log.say(Role::User, text),
        None => {}
    }
}

fn antigravity_result(log: &mut Log, id: &str, content: &str, status: Option<&str>) {
    let exit = "Command exited with code ";
    let failed = status == Some("ERROR")
        || content.lines().any(|line| line.starts_with(exit) && line != "Command exited with code 0.");
    let field = |name: &str| content.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
    if log.questions.remove(id) {
        let mut answers: Vec<String> = Vec::new();
        for line in content.lines() {
            let answer = line.split_once(": ").filter(|(key, _)| {
                key.strip_prefix('A').is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_numeric()))
            });
            match (answer, answers.last_mut()) {
                (Some((_, "User Skipped")), _) => answers.push("skipped".into()),
                (Some((_, answer)), _) => answers.push(answer.to_string()),
                (None, Some(last)) => *last = format!("{last}\n{line}"),
                _ => {}
            }
        }
        return log.say(Role::User, &answers.join("\n"));
    }
    let (index, at) = (log.calls.get(id).copied(), log.time);
    if status == Some("RUNNING")
        && let Some(task) = field("Tool is running as a background task with task id: ")
    {
        let output = content.split_once("Log output:").map_or("", |(_, output)| output);
        let Some(call) = log.result(id, "running in the background".into(), output.trim(), false) else { return };
        let command = field("Task Description: ").unwrap_or(&call.detail).to_string();
        let path = field("Task logs are available at: ").and_then(crate::folder_from_url).unwrap_or_default();
        let task = Task {
            id: task.to_string(),
            kind: TaskKind::Shell,
            label: call.detail.clone(),
            detail: command,
            output: path,
            status: None,
            at,
            owner: None,
        };
        if let Some(message) = index.and_then(|index| log.messages.get_mut(index)) {
            message.task = Some(task);
        }
        return;
    }
    let output: Vec<&str> = content
        .lines()
        .filter(|line| {
            !["Created At: ", "Completed At: ", exit, "Command output:"].iter().any(|start| line.starts_with(start))
        })
        .collect();
    let output = output.join("\n");
    let Some(call) = log.result(id, summary(&output), output.trim(), failed) else { return };
    let child = content
        .strip_suffix("There is no need to poll for its response.")
        .and_then(|text| text.split_once("Created the following subagent:"))
        .and_then(|(_, text)| serde_json::Deserializer::from_str(text).into_iter::<Value>().next()?.ok());
    let Some(child) = child.filter(|_| call.name == "invoke_subagent") else { return };
    let Some(name) = child["conversationId"].as_str() else { return };
    let input = serde_json::from_str::<Value>(&call.input).unwrap_or_default();
    call.result = Some("running in the background".into());
    let task = Task {
        id: name.to_string(),
        kind: TaskKind::Agent,
        label: call.detail.clone(),
        detail: input["Prompt"].as_str().unwrap_or_default().to_string(),
        output: child["logAbsoluteUri"]
            .as_str()
            .and_then(crate::folder_from_url)
            .map(|path| path.with_file_name("transcript_full.jsonl"))
            .unwrap_or_default(),
        status: None,
        at,
        owner: None,
    };
    if let Some(message) = index.and_then(|index| log.messages.get_mut(index)) {
        message.task = Some(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse<'a>(format: Format, lines: impl Iterator<Item = &'a str>) -> Vec<Message> {
        let mut log = Log::default();
        for line in lines {
            log.line(format, line);
        }
        log.messages
    }

    #[test]
    fn keeps_the_last_thought_until_the_agent_speaks() {
        let after = |format, lines: &[&str]| {
            let mut log = Log::default();
            log.messages.push(Message::new(Role::User, "water the beds"));
            lines.iter().for_each(|line| log.line(format, line));
            thought(&log.messages).map(String::from)
        };
        let claude = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Beds first."}]}}"#;
        let empty = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]}}"#;
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"ls"}}]}}"#;
        let text = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done."}]}}"#;
        assert_eq!(after(Format::Claude, &[claude, call, empty]).as_deref(), Some("Beds first."));
        assert_eq!(after(Format::Claude, &[claude, call, text]), None);
        assert_eq!(after(Format::Claude, &[text, claude, text]), None);
        let codex = r#"{"type":"response_item","payload":{"type":"reasoning","summary":[{"type":"summary_text","text":"**Counting beds**\n\nThree."}]}}"#;
        assert_eq!(after(Format::Codex, &[codex]).as_deref(), Some("Counting beds\nThree."));
        let pi = r#"{"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":"Dry soil."},{"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls"}}]}}"#;
        assert_eq!(after(Format::Pi, &[pi]).as_deref(), Some("Dry soil."));
        let gemini = r#"{"type":"gemini","content":"","thoughts":[{"subject":"Soil","description":"Dry."}]}"#;
        assert_eq!(after(Format::Gemini, &[gemini]).as_deref(), Some("Soil"));
        let antigravity = r#"{"type":"PLANNER_RESPONSE","step_index":1,"thinking":"Rain soon.","content":""}"#;
        assert_eq!(after(Format::Antigravity, &[antigravity]).as_deref(), Some("Rain soon."));
    }

    #[test]
    fn starts_a_paragraph_after_an_antigravity_notice() {
        let lines = [
            r#"{"step_index":0,"type":"PLANNER_RESPONSE","content":"ban"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","content":"ana"}"#,
            r#"{"step_index":2,"type":"SYSTEM_MESSAGE","content":""}"#,
            r#"{"step_index":3,"type":"PLANNER_RESPONSE","content":"ok"}"#,
        ];
        let messages = parse(Format::Antigravity, lines.into_iter());
        assert_eq!(roles(&messages), vec![(Role::Assistant, "ban\nana\n\nok")]);
    }

    #[test]
    fn shows_a_codex_proposed_plan_without_its_tags() {
        let line = r##"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"<proposed_plan>\n# Fake plan\n</proposed_plan>"}]}}"##;
        let messages = parse(Format::Codex, [line].into_iter());
        assert_eq!(messages[0].text, "**Proposed plan**\n\n# Fake plan");
    }

    #[test]
    fn reads_the_history_a_codex_fork_inherits() {
        let folder = std::env::temp_dir().join(format!("nucli-codex-fork-{}/sessions/2026/01/01", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let say = |ordinal: u64, text: &str| {
            format!(
                "{{\"ordinal\":{ordinal},\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}}}\n"
            )
        };
        std::fs::write(folder.join("rollout-a-parent.jsonl"), say(1, "shared") + &say(2, "after the fork")).unwrap();
        let fork = folder.join("rollout-b-child.jsonl");
        let meta = "{\"ordinal\":2,\"type\":\"session_meta\",\"payload\":{\"forked_from_id\":\"parent\",\"forked_from_ordinal_exclusive\":2}}\n";
        std::fs::write(&fork, meta.to_string() + &say(3, "forked")).unwrap();
        let texts: Vec<String> = read(&fork, Format::Codex).into_iter().map(|message| message.text).collect();
        assert_eq!(texts, ["shared", "forked"]);
    }

    #[test]
    fn leaves_a_background_codex_command_unfinished_and_names_a_code_mode_patch() {
        let lines = [
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"e1","input":"await tools.exec_command({cmd:\"sleep 30\"})"}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"e1","output":"Script completed"}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"e2","input":"await tools.apply_patch(\"*** Begin Patch\\n*** Add File: /tmp/a.txt\\n+alpha\\n*** End Patch\")"}}"#,
        ];
        let messages = parse(Format::Codex, lines.iter().copied());
        assert_eq!(roles(&messages), vec![(Role::Tool, "exec sleep 30"), (Role::Tool, "apply_patch")]);
        let background = messages[0].call.as_ref().unwrap();
        assert_eq!((background.done, background.result.is_some()), (0, false));
        let patch = messages[1].call.as_ref().unwrap();
        assert_eq!((patch.detail.as_str(), patch.diff.as_slice()), ("/tmp/a.txt", ["+alpha".to_string()].as_slice()));
    }

    #[test]
    fn keeps_a_codex_command_in_its_own_row_when_an_older_script_never_reported_one() {
        let call = |id: &str| {
            format!(
                r#"{{"type":"response_item","payload":{{"type":"custom_tool_call","name":"exec","call_id":"{id}","input":"await tools.exec_command({{cmd:\"ls\"}})"}}}}"#
            )
        };
        let lines = [
            call("e1"),
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"again"}]}}"#.to_string(),
            call("e2"),
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"x2","command":["/bin/zsh","-lc","ls"],"status":"completed","aggregated_output":"","exit_code":0}}}"#.to_string(),
        ];
        let messages = parse(Format::Codex, lines.iter().map(String::as_str));
        assert_eq!(
            roles(&messages),
            vec![(Role::Tool, "exec ls"), (Role::Assistant, "again"), (Role::Tool, "exec_command ls")]
        );
    }

    #[test]
    fn marks_a_codex_compaction_and_hides_its_summary() {
        let lines = [
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"summary"}]},"metadata":{"compaction_output":true}}"#,
            r#"{"type":"compacted","payload":{"message":"summary"}}"#,
        ];
        let messages = parse(Format::Codex, lines.into_iter());
        assert_eq!(roles(&messages), vec![(Role::User, "[context compacted]")]);
    }

    #[test]
    fn keeps_one_row_for_a_codex_command_that_outlives_its_script() {
        let lines = [
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"e1","input":"await tools.exec_command({cmd:\"sleep 30\"})"}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"e1","output":"Script completed"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"x1","command":["/bin/zsh","-lc","sleep 30"],"status":"completed","aggregated_output":"","exit_code":0}}}"#,
        ];
        let messages = parse(Format::Codex, lines.into_iter());
        assert_eq!(roles(&messages), vec![(Role::Tool, "exec_command sleep 30"), (Role::Assistant, "done")]);
    }

    #[test]
    fn keeps_the_picture_of_a_codex_prompt() {
        let lines = [
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<image name=[Image #1] path=\"/tmp/a.png\">"},{"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ"},{"type":"input_text","text":"</image>"},{"type":"input_text","text":"[Image #1] look"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"[Image #1] look"}]}}}"#,
        ];
        let messages = parse(Format::Codex, lines.into_iter());
        assert_eq!((messages.len(), messages[0].images.len()), (1, 1));
    }

    #[test]
    fn follows_the_branch_pi_navigated_to() {
        let path = std::env::temp_dir().join(format!("nucli-pi-branch-{}.jsonl", std::process::id()));
        let line = |id: &str, parent: &str, text: &str| {
            format!(
                "{{\"type\":\"message\",\"id\":\"{id}\",\"parentId\":{parent},\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n"
            )
        };
        let text = line("a", "null", "one") + &line("b", "\"a\"", "two");
        std::fs::write(&path, &text).unwrap();
        let to =
            |leaf: Option<&str>| nucli_core::chips::Branch { leaf: leaf.map(String::from), size: text.len() as u64 };
        let shown = || read(&path, Format::Pi).into_iter().map(|message| message.text).collect::<Vec<_>>();
        assert!(branch(&path, &to(Some("a"))));
        assert_eq!(shown(), ["one"]);
        assert!(!branch(&path, &to(Some("a"))));
        assert!(branch(&path, &to(None)));
        assert!(shown().is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn shows_what_pi_says_outside_its_replies() {
        let lines = [
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"<skill name=\"tidy\" location=\"/s/SKILL.md\">\nBody.\n</skill>\n\nthe docs"}]}}"#,
            r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"<div> what is this"}]}}"#,
            r#"{"type":"message","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"400: bad"}}"#,
            r#"{"type":"message","message":{"role":"assistant","content":[],"stopReason":"aborted"}}"#,
            r#"{"type":"compaction","summary":"long"}"#,
        ];
        let messages = parse(Format::Pi, lines.into_iter());
        assert_eq!(
            messages.iter().map(|message| (message.text.as_str(), message.error)).collect::<Vec<_>>(),
            [
                ("/skill:tidy the docs", false),
                ("<div> what is this", false),
                ("400: bad", true),
                ("[Request interrupted by user]", false),
                ("[context compacted]", false),
            ]
        );
    }

    #[test]
    fn counts_the_lines_pi_edits() {
        let line = r#"{"type":"message","message":{"role":"assistant","content":[{"type":"toolCall","id":"e","name":"edit","arguments":{"path":"/a","edits":[{"oldText":"one","newText":"two\nthree"},{"oldText":"four","newText":""}]}}]}}"#;
        let messages = parse(Format::Pi, [line].into_iter());
        let call = messages[0].call.as_ref().unwrap();
        assert_eq!((call.added, call.removed), (2, 2));
    }

    #[test]
    fn reads_antigravity_rewinds_pictures_and_mcp_tools() {
        let path = std::env::temp_dir().join(format!("nucli-messages-agy-rewind-{}.jsonl", std::process::id()));
        let image = path.with_extension("png");
        std::fs::write(&image, b"png").unwrap();
        let line = |step: u64, kind: &str, content: &str| {
            serde_json::json!({"step_index": step, "type": kind, "status": "DONE", "content": content}).to_string()
        };
        let user =
            |step: u64, text: &str| line(step, "USER_INPUT", &format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>"));
        let lines = [
            user(0, "one"),
            line(1, "PLANNER_RESPONSE", "1"),
            user(2, "two"),
            line(3, "PLANNER_RESPONSE", "2"),
            user(4, "three"),
            user(2, "again"),
            line(3, "PLANNER_RESPONSE", "2b"),
            serde_json::json!({"step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "read_file", "args": {"Path": "/a.png"}}]}).to_string(),
            serde_json::json!({"step_index": 6, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "call_mcp_tool", "args": {"Arguments": {"a": 20}, "ServerName": "tiny", "ToolName": "add_numbers"}}]}).to_string(),
            serde_json::json!({"step_index": 5, "type": "GENERIC", "status": "DONE", "content": "Showing binary file", "media": [{"mime_type": "image/png", "uri": format!("file://{}", image.display())}]}).to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let messages = read(&path, Format::Antigravity);
        let texts: Vec<_> = messages.iter().map(|message| message.text.as_str()).collect();
        assert_eq!(texts[..4], ["one", "1", "again", "2b"]);
        assert_eq!((messages.len(), messages[4].images.len()), (6, 1));
        let call = messages[5].call.as_ref().unwrap();
        assert_eq!((call.name.as_str(), call.server.as_deref()), ("tiny · add_numbers", Some("tiny")));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(image).unwrap();
    }

    #[test]
    fn reads_antigravity_questions_steps_and_background_work() {
        let step = |index: u64, kind: &str, rest: Value| {
            let mut line = serde_json::json!({"step_index": index, "type": kind, "status": "DONE"});
            line.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            line.to_string()
        };
        let call = |index: u64, name: &str, args: Value| {
            step(index, "PLANNER_RESPONSE", serde_json::json!({"tool_calls": [{"name": name, "args": args}]}))
        };
        let notice = |index: u64, sender: &str, text: &str| {
            let content = format!(
                "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=1 sender={sender} priority=HIGH content={text}\n</SYSTEM_MESSAGE>"
            );
            step(index, "SYSTEM_MESSAGE", serde_json::json!({ "content": content }))
        };
        let result = |index: u64, content: &str| step(index, "GENERIC", serde_json::json!({ "content": content }));
        let questions = serde_json::json!({"questions": [
            {"question": "Which?", "options": ["Red", "Green"]}, {"question": "What?", "options": ["Cheese"], "is_multi_select": true}
        ]});
        let running = step(
            7,
            "GENERIC",
            serde_json::json!({"status": "RUNNING", "content": "Created At: 1\nTool is running as a background task with task id: c-1/task-7\nTask Description: sleep 9\nTask logs are available at: file:///b/my%20task.log\nLog output:\nhi"}),
        );
        let child = "Created At: 1\nCreated the following subagent:\n{\"conversationId\": \"c-2\", \"logAbsoluteUri\": \"file:///b/c-2/transcript.jsonl\"}\nThe subagent will send you a message. There is no need to poll for its response.";
        let mut lines = vec![
            call(0, "ask_question", questions),
            result(1, "Created At: 1\nDuration: 18s\nA1: Green\nA2: Cheese"),
            call(
                2,
                "update_steps",
                serde_json::json!({"steps": [{"status": "done", "title": "One"}, {"status": "in_progress", "title": "Two"}]}),
            ),
            result(3, "OK"),
            call(4, "edit_file", serde_json::json!({"Path": "/a", "Target": "a\nb\nc", "Replacement": "a\nx\nc"})),
            result(5, "Edited."),
            call(6, "run_command", serde_json::json!({"CommandLine": "sleep 9"})),
            running,
            call(8, "invoke_subagent", serde_json::json!({"Prompt": "Count", "Role": "Counter"})),
            result(9, child),
        ];
        let read = |lines: &[String]| parse(Format::Antigravity, lines.iter().map(String::as_str));
        let messages = read(&lines);
        assert_eq!(messages[0].text, "**Which?**\n- **Red**\n- **Green**\n\n**What?**\n- **Cheese**");
        assert_eq!((messages[1].role, messages[1].text.as_str()), (Role::User, "Green\nCheese"));
        assert_eq!(messages[2].text, "**Plan**\n\n✓ One\n▸ Two");
        let edit = messages[3].call.as_ref().unwrap();
        assert_eq!((edit.added, edit.removed, edit.diff.join("|")), (1, 1, " a|-b|+x| c".to_string()));
        let shell = messages[4].task.as_ref().unwrap();
        assert_eq!((shell.kind, shell.detail.as_str(), shell.status.as_deref()), (TaskKind::Shell, "sleep 9", None));
        assert_eq!(shell.output, Path::new("/b/my task.log"));
        let agent = messages[5].task.as_ref().unwrap();
        assert_eq!((agent.kind, agent.label.as_str(), agent.detail.as_str()), (TaskKind::Agent, "Counter", "Count"));
        assert_eq!(agent.output, Path::new("/b/c-2/transcript_full.jsonl"));
        let states = |lines: &[String]| -> Vec<Option<String>> {
            read(lines).into_iter().filter_map(|message| message.task).map(|task| task.status).collect()
        };
        let done = Some("completed".to_string());
        lines.push(notice(10, "c-1/task-7", "Task id \"c-1/task-7\" finished with result:\ndone"));
        assert_eq!(states(&lines), [done.clone(), None]);
        lines.push(notice(11, "c-2", "Four"));
        assert_eq!(states(&lines), [done.clone(), done.clone()]);
        assert_eq!(read(&lines).len(), messages.len());
        lines.push(call(12, "send_message", serde_json::json!({"Recipient": "c-2", "Message": "again"})));
        assert_eq!(states(&lines), [done.clone(), None]);
        lines.push(notice(
            14,
            "system",
            "[Notice] All your subagents and background tasks have been stopped due to server restart.",
        ));
        assert_eq!(states(&lines), [done, Some("stopped".to_string())]);
        let inside = [
            notice(0, "c-1", "Count"),
            call(1, "send_message", serde_json::json!({"Recipient": "c-1", "Message": "Four"})),
            result(2, "Message sent."),
        ];
        assert_eq!(roles(&read(&inside)), [(Role::User, "Count"), (Role::Assistant, "Four")]);
    }

    #[test]
    fn keeps_full_tool_input_and_output() {
        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Bash","input":{"command":"for i in 1 2\ndo echo $i\ndone","description":"Loop"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":"1\n2"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"g","name":"Grep","input":{"pattern":"x","path":"src"}}]}}"#,
        ];
        let messages = parse(Format::Claude, lines.into_iter());
        let bash = messages[0].call.as_ref().unwrap();
        assert_eq!(&*bash.input, "for i in 1 2\ndo echo $i\ndone");
        assert_eq!(&*bash.output, "1\n2");
        assert_eq!(bash.result.as_deref(), Some("1  +1 line"));
        let grep = messages[1].call.as_ref().unwrap();
        assert!(grep.input.contains("\"pattern\": \"x\""));
        let long: String = (0..3000).map(|line| format!("{line}\n")).collect();
        assert_eq!(capped(&long).lines().count(), OUTPUT_LINES);
        assert!(capped(&"é".repeat(OUTPUT_BYTES)).len() <= OUTPUT_BYTES);
    }

    fn roles(messages: &[Message]) -> Vec<(Role, &str)> {
        messages.iter().map(|message| (message.role, message.text.as_str())).collect()
    }

    #[test]
    fn keeps_pasted_images() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        let block =
            format!(r#"{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{png}"}}}}"#);
        let lines = [
            format!(
                r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"text","text":"[Image #1] look"}},{block}]}}}}"#
            ),
            format!(r#"{{"type":"user","message":{{"role":"user","content":[{block},{block}]}}}}"#),
        ];
        let messages = parse(Format::Claude, lines.iter().map(String::as_str));
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].text, "[Image #1] look");
        assert_eq!(messages[0].images.len(), 1);
        assert_eq!(messages[0].images[0].image.format, gpui::ImageFormat::Png);
        assert_eq!((messages[0].images[0].width, messages[0].images[0].height), (1, 1));
        assert_eq!((messages[1].text.as_str(), messages[1].images.len()), ("", 2));
        let mut reads = Vec::new();
        for at in 0..=TOOL_PICTURES {
            reads.push(format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"r{at}","name":"Read","input":{{"file_path":"/p/{at}.png"}}}}]}}}}"#
            ));
            reads.push(format!(
                r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"r{at}","content":[{block}]}}]}},"toolUseResult":{{"type":"image"}}}}"#
            ));
        }
        let messages = parse(Format::Claude, reads.iter().map(String::as_str));
        assert_eq!(messages[1].call.as_ref().and_then(|call| call.result.as_deref()), Some("Read image"));
        assert_eq!(messages.iter().map(|message| message.images.len()).collect::<Vec<_>>()[..2], [0, 1]);
        assert_eq!(messages.iter().map(|message| message.images.len()).sum::<usize>(), TOOL_PICTURES);
    }

    #[test]
    fn reads_claude_turns() {
        let lines = [
            r#"{"type":"user","timestamp":"2026-12-01T20:55:07.080Z","message":{"role":"user","content":"fix the bug"}}"#,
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
            r#"{"type":"system","subtype":"turn_duration","durationMs":95000}"#,
            r#"{"type":"system","subtype":"compact_boundary","compactMetadata":{"trigger":"auto"}}"#,
        ];
        let messages = parse(Format::Claude, lines.into_iter());
        assert_eq!(messages[0].at, crate::usage::parse_time("2026-12-01T20:55:07Z"));
        assert_eq!(messages[3].took, Some(95000));
        assert_eq!(
            roles(&messages),
            vec![
                (Role::User, "fix the bug"),
                (Role::User, "/clear"),
                (Role::Tool, "Bash cargo test"),
                (Role::Assistant, "Fixed.\nAll green."),
                (Role::User, "[context compacted automatically]")
            ]
        );
    }

    #[test]
    fn shows_a_subagent_handback_as_its_reply() {
        let lines = [
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"tool_use","id":"h","name":"SubagentHandback","input":{"message":"waiting"}}]}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"content":[{"type":"tool_result","tool_use_id":"h","content":"ok"}]}}"#,
        ];
        let wrapped = "[SYSTEM NOTIFICATION - NOT USER INPUT]\\nAn automated event.\\n\\n<task-notification>\\n<task-id>b9</task-id>\\n<status>stopped</status>\\n</task-notification>";
        let lines = [
            lines[0].to_string(),
            lines[1].to_string(),
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"tool_use","id":"s","name":"Bash","input":{"command":"loop"}}]}}"#.to_string(),
            r#"{"type":"user","isSidechain":true,"message":{"content":[{"type":"tool_result","tool_use_id":"s","content":"started"}]},"toolUseResult":{"backgroundTaskId":"b9","backgroundOutputPath":"/tmp/b9"}}"#.to_string(),
            format!(r#"{{"type":"user","isSidechain":true,"message":{{"content":"{wrapped}"}}}}"#),
        ];
        let mut log = Log { sidechain: true, ..Log::default() };
        for line in &lines {
            log.line(Format::Claude, line);
        }
        assert_eq!((log.messages[0].role, log.messages[0].text.as_str()), (Role::Assistant, "waiting"));
        let task = log.messages.iter().find_map(|message| message.task.as_ref()).unwrap();
        assert_eq!((task.id.as_str(), task.status.as_deref()), ("b9", Some("stopped")));
        assert!(!log.messages.iter().any(|message| message.text.contains("SYSTEM NOTIFICATION")));
        assert!(parse(Format::Claude, lines.iter().map(String::as_str)).is_empty());
    }

    #[test]
    fn shows_what_the_parent_sends_a_subagent() {
        let lines = [
            r#"{"type":"user","isSidechain":true,"message":{"content":"Do nothing"}}"#,
            r#"{"type":"user","isSidechain":true,"isMeta":true,"message":{"content":"<system-reminder>\nhand back</system-reminder>"}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"done"}]}}"#,
            r#"{"type":"user","isSidechain":true,"isMeta":true,"origin":{"kind":"coordinator"},"message":{"content":"The coordinator sent a message while you were working:\nPick cats or dogs.\n\nKeep it short.\n\nAddress this before completing your current task."}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"cats"}]}}"#,
            r#"{"type":"attachment","isSidechain":true,"attachment":{"type":"queued_command","prompt":"Status check","origin":{"kind":"coordinator"},"isMeta":true}}"#,
            r#"{"type":"user","isSidechain":true,"isMeta":true,"origin":{"kind":"human"},"message":{"content":"The user sent a new message while you were working:\ngo on\n\nThis is how Claude Code surfaces messages."}}"#,
        ];
        let mut log = Log { sidechain: true, ..Log::default() };
        for line in lines {
            log.line(Format::Claude, line);
        }
        let shown: Vec<_> = log.messages.iter().map(|message| (message.role, message.text.as_str())).collect();
        assert_eq!(
            shown,
            [
                (Role::User, "Do nothing"),
                (Role::Assistant, "done"),
                (Role::User, "Pick cats or dogs.\n\nKeep it short."),
                (Role::Assistant, "cats"),
                (Role::User, "Status check"),
                (Role::User, "go on"),
            ]
        );
    }

    #[test]
    fn follows_background_tasks_until_they_finish() {
        let notice = |id: &str, status: &str| {
            format!("<task-notification>\\n<task-id>{id}</task-id>\\n<status>{status}</status>\\n</task-notification>")
        };
        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"npm run dev","description":"dev","run_in_background":true}}]}}"#.to_string(),
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"started"}]},"toolUseResult":{"backgroundTaskId":"b1","backgroundOutputPath":"/tmp/b1.output"}}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"c","name":"Bash","input":{"command":"sleep 9","run_in_background":true}}]}}"#.to_string(),
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c","content":"started"}]},"toolUseResult":{"backgroundTaskId":"b2","backgroundOutputPath":"/tmp/b2.output"}}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"g","name":"Agent","input":{"description":"Tick loop","prompt":"loop","run_in_background":true}}]}}"#.to_string(),
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"g","content":"Async agent launched"}]},"toolUseResult":{"isAsync":true,"status":"async_launched","agentId":"a7","description":"Tick loop","prompt":"loop","outputFile":"/tmp/a7.output"}}"#.to_string(),
            r#"{"type":"user","message":{"role":"user","content":"<bash-input>tail -f log</bash-input>"}}"#.to_string(),
            r#"{"type":"user","message":{"role":"user","content":"<bash-stdout>Command was manually backgrounded by user with ID: b3. Output is being written to: /tmp/x.y/b3.output.</bash-stdout><bash-stderr></bash-stderr>"}}"#.to_string(),
            format!(r#"{{"type":"attachment","attachment":{{"type":"queued_command","prompt":"{}","commandMode":"task-notification"}}}}"#, notice("b2", "completed")),
            format!(r#"{{"type":"user","message":{{"role":"user","content":"{}"}}}}"#, notice("b1", "completed")),
            format!(r#"{{"type":"queue-operation","operation":"enqueue","content":"{}"}}"#, notice("a7", "killed")),
            format!(r#"{{"type":"queue-operation","operation":"enqueue","content":"{}"}}"#, notice("b3", "killed")),
        ];
        let tasks = |count: usize| {
            parse(Format::Claude, lines.iter().take(count).map(String::as_str))
                .into_iter()
                .filter_map(|message| message.task)
                .map(|task| (task.id, task.kind, task.label, task.detail, task.output, task.status))
                .collect::<Vec<_>>()
        };
        let running = tasks(8);
        assert_eq!(
            running,
            vec![
                (
                    "b1".into(),
                    TaskKind::Shell,
                    "npm run dev".into(),
                    "npm run dev".into(),
                    "/tmp/b1.output".into(),
                    None
                ),
                ("b2".into(), TaskKind::Shell, "sleep 9".into(), "sleep 9".into(), "/tmp/b2.output".into(), None),
                ("a7".into(), TaskKind::Agent, "Tick loop".into(), "loop".into(), "/tmp/a7.output".into(), None),
                (
                    "b3".into(),
                    TaskKind::Shell,
                    "tail -f log".into(),
                    "tail -f log".into(),
                    "/tmp/x.y/b3.output".into(),
                    None
                ),
            ]
        );
        let messages = parse(Format::Claude, lines.iter().take(6).map(String::as_str));
        assert_eq!(messages[2].call.as_ref().and_then(|call| call.result.as_deref()), Some("Backgrounded agent"));
        let done: Vec<Option<String>> = tasks(lines.len()).into_iter().map(|task| task.5).collect();
        assert_eq!(
            done,
            ["completed", "completed", "killed", "killed"].map(|status| Some(status.to_string())).to_vec()
        );
        let all = parse(Format::Claude, lines.iter().map(String::as_str));
        assert_eq!(all.len(), 4);
        assert_eq!((all[3].text.as_str(), all[3].task.is_some()), ("!tail -f log", true));
        assert!(all[3].output.starts_with("Command was manually backgrounded"));
    }

    #[test]
    fn unwraps_pasted_text() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"hi"}}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"First."}]}}"#.to_string(),
            r#"{"type":"user","message":{"role":"user","content":"\n\n<pasted_content id=\"3fa1\">\n<b>long</b> paste\nnext line\n</pasted_content id=\"3fa1\">\n"}}"#.to_string(),
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Second."}]}}"#.to_string(),
            format!(
                r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"text","text":"[Image #1] see\n\n<pasted_content id=\"3fa1\">\nfirst\n</pasted_content id=\"3fa1\">\n\nthen\n\n<pasted_content id=\"9b0c\">\nsecond\n</pasted_content id=\"9b0c\">\n"}},{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{png}"}}}}]}}}}"#
            ),
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"\n\n<pasted_content id=\"c2d4\">\nqueued paste\n</pasted_content id=\"c2d4\">\n","commandMode":"prompt"}}"#.to_string(),
            r#"{"type":"user","message":{"role":"user","content":"<pasted_content id=\"5e6f\">\n</pasted_content id=\"5e6f\">"}}"#.to_string(),
            r#"{"type":"user","message":{"role":"user","content":"keep <pasted_content> as typed"}}"#.to_string(),
        ];
        let messages = parse(Format::Claude, lines.iter().map(String::as_str));
        assert_eq!(
            roles(&messages),
            vec![
                (Role::User, "hi"),
                (Role::Assistant, "First."),
                (Role::User, "<b>long</b> paste\nnext line"),
                (Role::Assistant, "Second."),
                (Role::User, "[Image #1] see\n\nfirst\n\nthen\n\nsecond"),
                (Role::User, "queued paste"),
                (Role::User, "keep <pasted_content> as typed"),
            ]
        );
        assert_eq!(messages[4].images.len(), 1);
    }

    #[test]
    fn shows_messages_queued_during_a_turn() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"look into it"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Bash","input":{"command":"ls"}}]}}"#,
            r#"{"type":"queue-operation","operation":"enqueue","content":"also check the logs"}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"b","content":"ok"}]}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"also check the logs","commandMode":"prompt"}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"<task-notification>x</task-notification>","commandMode":"task-notification"}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":[{"type":"text","text":"[Image #2] and this"}],"commandMode":"prompt"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Checking."}]}}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Claude, lines.into_iter())),
            vec![
                (Role::User, "look into it"),
                (Role::Tool, "Bash ls"),
                (Role::User, "also check the logs"),
                (Role::User, "[Image #2] and this"),
                (Role::Assistant, "Checking.")
            ]
        );
    }

    #[test]
    fn follows_claude_tool_calls_and_commands() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>opus</command-args>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Set model to \u001b[1mOpus\u001b[22m</local-command-stdout>"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Skill","input":{"skill":"claude-in-chrome"}},{"type":"tool_use","id":"t2","name":"ToolSearch","input":{"query":"x"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"Launching skill"}]},"toolUseResult":{"success":true}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"m1","name":"mcp__chrome__navigate","input":{"url":"https://a.b"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"m2","name":"mcp__chrome__read_page","input":{}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"m1","content":"ok"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"e1","name":"Edit","input":{"file_path":"/w/a.rs"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"e1","content":"updated"}]},"toolUseResult":{"structuredPatch":[{"lines":[" a","-b","+c","+d"]}]}}"#,
            r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"No response requested."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b1","name":"Bash","input":{"command":"false"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"b1","is_error":true,"content":"<tool_use_error>Exit code 1\nmore</tool_use_error>"}]}}"#,
        ];
        let messages = parse(Format::Claude, lines.into_iter());
        assert_eq!(
            roles(&messages),
            vec![
                (Role::User, "/model opus"),
                (Role::Tool, "Skill claude-in-chrome"),
                (Role::Tool, "mcp__chrome__navigate https://a.b"),
                (Role::Tool, "mcp__chrome__read_page"),
                (Role::Tool, "Edit /w/a.rs"),
                (Role::Tool, "Bash false"),
            ]
        );
        assert_eq!(&*messages[0].output, "Set model to \u{1b}[1mOpus\u{1b}[22m");
        assert_eq!(plain(&messages[0].output), "Set model to Opus");
        let calls: Vec<_> = messages.iter().filter_map(|message| message.call.clone()).collect();
        assert_eq!(calls[0].result.as_deref(), Some("Loaded skill"));
        assert_eq!((calls[1].name.as_str(), &*calls[1].output), ("chrome · navigate", "ok"));
        assert_eq!((calls[2].name.as_str(), calls[2].count, calls[2].done), ("chrome · read_page", 1, 0));
        assert_eq!(calls[3].result.as_deref(), Some("2 additions and 1 removal"));
        assert_eq!((calls[3].added, calls[3].removed, calls[3].diff.len()), (2, 1, 4));
        assert_eq!((calls[4].result.as_deref(), calls[4].failed), (Some("Exit code 1  +1 line"), true));
    }

    #[test]
    fn reads_whole_transcripts_as_they_grow() {
        let path = std::env::temp_dir().join(format!("nucli-messages-tail-{}.jsonl", std::process::id()));
        let user = |text: &str| format!(r#"{{"type":"user","message":{{"role":"user","content":"{text}"}}}}"#);
        let big = format!(
            r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"x","content":"{}"}}]}}}}"#,
            "a".repeat(2 << 20)
        );
        std::fs::write(&path, format!("{}\n{big}\n{}", user("first"), &user("second")[..10])).unwrap();
        assert_eq!(roles(&read(&path, Format::Claude)), vec![(Role::User, "first")]);
        std::fs::write(&path, format!("{}\n{big}\n{}\n", user("first"), user("second"))).unwrap();
        assert_eq!(roles(&read(&path, Format::Claude)), vec![(Role::User, "first"), (Role::User, "second")]);
        std::fs::write(&path, format!("{}\n", user("again"))).unwrap();
        assert_eq!(roles(&read(&path, Format::Claude)), vec![(Role::User, "again")]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn shows_the_branch_a_rewind_continues() {
        let path = std::env::temp_dir().join(format!("nucli-messages-rewind-{}.jsonl", std::process::id()));
        let entry = |id: &str, parent: &str, kind: &str, text: &str| {
            let parent = if parent.is_empty() { "null".to_string() } else { format!("\"{parent}\"") };
            let content = match kind {
                "user" => format!("\"{text}\""),
                _ => format!(r#"[{{"type":"text","text":"{text}"}}]"#),
            };
            format!(
                r#"{{"parentUuid":{parent},"type":"{kind}","uuid":"{id}","message":{{"role":"{kind}","content":{content}}}}}"#
            )
        };
        let took = |id: &str, parent: &str| {
            format!(
                r#"{{"parentUuid":"{parent}","type":"system","subtype":"turn_duration","durationMs":42000,"uuid":"{id}"}}"#
            )
        };
        let call = |id: &str, parent: &str, tool: &str| {
            format!(
                r#"{{"parentUuid":"{parent}","type":"assistant","uuid":"{id}","message":{{"role":"assistant","content":[{{"type":"tool_use","id":"{tool}","name":"Bash","input":{{"command":"ls {tool}"}}}}]}}}}"#
            )
        };
        let result = |id: &str, parent: &str, tool: &str| {
            format!(
                r#"{{"parentUuid":"{parent}","type":"user","uuid":"{id}","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"{tool}","content":"done"}}]}}}}"#
            )
        };
        let compacted =
            r#"{"parentUuid":null,"logicalParentUuid":"a1","type":"system","subtype":"compact_boundary","uuid":"c1"}"#;
        let mut lines = vec![
            entry("u1", "", "user", "first"),
            call("ka", "u1", "tool-a"),
            call("kb", "ka", "tool-b"),
            result("ra", "ka", "tool-a"),
            result("rb", "kb", "tool-b"),
            entry("a1", "rb", "assistant", "one"),
            took("t1", "a1"),
            compacted.to_string(),
            entry("u2", "c1", "user", "second"),
            entry("a2", "u2", "assistant", "two"),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let before = read(&path, Format::Claude);
        assert_eq!(roles(&before)[before.len() - 2..], [(Role::User, "second"), (Role::Assistant, "two")]);
        lines.extend([entry("u3", "c1", "user", "instead"), entry("a3", "u3", "assistant", "three")]);
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let shown = read(&path, Format::Claude);
        let text: Vec<(Role, &str)> = roles(&shown).into_iter().filter(|(role, _)| *role != Role::Tool).collect();
        assert_eq!(
            text,
            vec![
                (Role::User, "first"),
                (Role::Assistant, "one"),
                (Role::User, "[context compacted]"),
                (Role::User, "instead"),
                (Role::Assistant, "three")
            ]
        );
        let calls = |messages: &[Message]| -> Vec<Option<String>> {
            messages.iter().filter_map(|message| message.call.as_ref().map(|call| call.result.clone())).collect()
        };
        assert_eq!(calls(&shown), calls(&before[..before.len() - 2]));
        assert!(calls(&shown).iter().all(Option::is_some));
        assert_eq!(shown.iter().find(|message| message.text == "one").and_then(|message| message.took), Some(42000));
        lines.extend([entry("u4", "", "user", "from the start"), entry("a4", "u4", "assistant", "four")]);
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        assert_eq!(
            roles(&read(&path, Format::Claude)),
            vec![(Role::User, "from the start"), (Role::Assistant, "four")]
        );
        let pi = |id: &str, parent: &str, role: &str, text: &str| {
            let content =
                if role == "user" { format!("\"{text}\"") } else { format!(r#"[{{"type":"text","text":"{text}"}}]"#) };
            format!(
                r#"{{"type":"message","id":"{id}","parentId":{parent},"message":{{"role":"{role}","content":{content}}}}}"#,
                parent = if parent.is_empty() { "null".to_string() } else { format!("\"{parent}\"") }
            )
        };
        let mut lines = vec![
            r#"{"type":"session","version":3,"id":"s1","cwd":"/tmp"}"#.to_string(),
            pi("e1", "", "user", "first"),
            pi("e2", "e1", "assistant", "one"),
            pi("e3", "e2", "user", "second"),
            pi("e4", "e3", "assistant", "two"),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        assert_eq!(read(&path, Format::Pi).len(), 4);
        lines.extend([pi("e5", "e2", "user", "other way"), pi("e6", "e5", "assistant", "three")]);
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        assert_eq!(
            roles(&read(&path, Format::Pi)),
            vec![
                (Role::User, "first"),
                (Role::Assistant, "one"),
                (Role::User, "other way"),
                (Role::Assistant, "three")
            ]
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn drops_the_turns_a_codex_rollback_removed() {
        let item = |role: &str, text: &str| {
            format!(
                r#"{{"type":"response_item","payload":{{"type":"message","role":"{role}","content":[{{"type":"input_text","text":"{text}"}}]}}}}"#
            )
        };
        let lines = [
            item("user", "first"),
            item("assistant", "one"),
            item("user", "second"),
            item("assistant", "two"),
            r#"{"type":"event_msg","payload":{"type":"thread_rolled_back","num_turns":1}}"#.to_string(),
            item("user", "instead"),
        ];
        assert_eq!(
            roles(&parse(Format::Codex, lines.iter().map(String::as_str))),
            vec![(Role::User, "first"), (Role::Assistant, "one"), (Role::User, "instead")]
        );
    }

    #[test]
    fn codex_replays_async_messages_during_a_turn() {
        let fixture = include_str!("fixtures/codex-delivery.jsonl");
        let path = std::env::temp_dir().join(format!("nucli-codex-delivery-{}.jsonl", std::process::id()));
        let split = fixture.find("{\"timestamp\":\"2026-12-01T10:00:04.000Z\"").unwrap();
        let (live, rest) = fixture.split_at(split);
        std::fs::write(&path, live).unwrap();
        let messages = read(&path, Format::Codex);
        assert_eq!(
            roles(&messages),
            [
                (Role::User, "Check the sample."),
                (Role::Assistant, "I started the check."),
                (Role::Assistant, "The sample passed."),
                (Role::Assistant, "Which sample should I check next?\n- A\n- B\n\nAny other input?"),
            ]
        );
        std::io::Write::write_all(&mut std::fs::OpenOptions::new().append(true).open(&path).unwrap(), rest.as_bytes())
            .unwrap();
        let messages = read(&path, Format::Codex);
        assert_eq!(messages, parse(Format::Codex, fixture.lines()));
        assert_eq!(messages, read(&path, Format::Codex));
        assert_eq!(messages[4].text, "Check sample B.");
        assert!(messages[5].error);
        assert_eq!(messages[5].text, "The sample service is unavailable.");
        assert_eq!(messages.last().unwrap().text, "[Request interrupted by user]");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn codex_keeps_distinct_legacy_messages_with_equal_text() {
        let response = r#"{"type":"response_item","payload":{"type":"message","id":"step","role":"assistant","content":[{"type":"output_text","text":"Still running."}]}}"#;
        let event = r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Still running."}}"#;
        let messages = parse(Format::Codex, [response, event, event].into_iter());
        assert_eq!(roles(&messages), [(Role::Assistant, "Still running."), (Role::Assistant, "Still running.")]);
    }

    #[test]
    fn codex_reads_async_question_replies_once() {
        let text = "<send_user_message_question_reply>\n[{\"question\":\"Color?\",\"answer\":\"Blue\"}]\n</send_user_message_question_reply>";
        let response = serde_json::json!({"type":"response_item","payload":{"type":"message","id":"reply","role":"user","content":[{"type":"input_text","text":text}]}}).to_string();
        let completed = serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"input","content":[{"type":"text","text":text}]}}}).to_string();
        let messages = parse(Format::Codex, [response.as_str(), completed.as_str()].into_iter());
        assert_eq!(roles(&messages), [(Role::User, "Re: Color?\n\nBlue")]);
    }

    #[test]
    fn keeps_api_errors_apart() {
        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Working on it."}]}}"#,
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your 5-hour limit"}]}}"#,
            r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"No response requested."}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"[nucli] tab 1 finished"}}"#,
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your 5-hour limit"}]}}"#,
        ];
        let messages = parse(Format::Claude, lines.into_iter());
        let messages: Vec<Message> = messages.into_iter().filter(|message| !message.text.starts_with('[')).collect();
        assert_eq!(
            roles(&messages),
            vec![(Role::Assistant, "Working on it."), (Role::Assistant, "You've hit your 5-hour limit")]
        );
        assert_eq!((messages[0].error, messages[1].error), (false, true));
    }

    #[test]
    fn tells_errors_that_pass_from_refusals() {
        let claude = |kind: &str| {
            r#"{"type":"assistant","isApiErrorMessage":true,"error":"KIND","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: KIND"}]}}"#.replace("KIND", kind)
        };
        let codex = |info: &str| {
            r#"{"type":"event_msg","payload":{"type":"task_complete","error":{"message":"stopped","codex_error_info":INFO}}}"#.replace("INFO", info)
        };
        let pi = |text: &str| {
            r#"{"type":"message","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"TEXT"}}"#.replace("TEXT", text)
        };
        let agy = r#"{"step_index":4,"type":"ERROR_MESSAGE","status":"DONE","error":"UNAVAILABLE (code 503)"}"#;
        for (format, line, passes) in [
            (Format::Claude, claude("server_error"), true),
            (Format::Claude, claude("authentication_failed"), false),
            (Format::Claude, claude("invalid_request"), false),
            (Format::Codex, codex(r#""internal_server_error""#), true),
            (Format::Codex, codex(r#"{"http_connection_failed":{"http_status_code":529}}"#), true),
            (Format::Codex, codex(r#"{"http_connection_failed":{"http_status_code":401}}"#), false),
            (Format::Codex, codex(r#"{"response_too_many_failed_attempts":{"http_status_code":429}}"#), false),
            (Format::Codex, codex(r#""other""#), false),
            (Format::Pi, pi("500: broken"), true),
            (Format::Pi, pi("401: no key"), false),
            (Format::Antigravity, agy.to_string(), false),
        ] {
            let messages = parse(format, [line.as_str()].into_iter());
            let last = messages.last().unwrap();
            assert_eq!((last.error, last.passes), (true, passes), "{line}");
            assert!(crate::failure::failed(&messages).is_some(), "{line}");
        }
    }

    #[test]
    fn a_repeated_error_after_new_work_shows_again() {
        let error = |second: u8| {
            r#"{"type":"assistant","timestamp":"2026-12-07T05:20:0SECOND.000Z","isApiErrorMessage":true,"error":"server_error","message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: Overloaded"}]}}"#.replace("SECOND", &second.to_string())
        };
        let note = r#"{"type":"user","message":{"role":"user","content":"[nucli] tab 1 finished"}}"#.to_string();
        let work = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Raking."}]}}"#.to_string();
        let read = |lines: &[String]| parse(Format::Claude, lines.iter().map(String::as_str));
        let count = |messages: &[Message]| messages.iter().filter(|message| message.error).count();
        let noted = read(&[error(1), note.clone(), error(2)]);
        assert_eq!(count(&noted), 1);
        assert_eq!(noted.last().unwrap().at, crate::usage::parse_time("2026-12-07T05:20:02.000Z"));
        let worked = read(&[error(1), note, work, error(2)]);
        assert_eq!(count(&worked), 2);
        assert!(crate::failure::failed(&worked).is_some());
    }

    #[test]
    fn reads_when_a_usage_limit_resets() {
        let lines = [
            r#"{"type":"assistant","timestamp":"2026-12-07T05:20:00.846Z","isApiErrorMessage":true,"apiError":"usage_limit_reached","apiErrorParams":{"rate_limit_info":{"status":"rejected","resetsAt":1796630400}},"message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your 5-hour limit · resets 9am (Europe/Berlin)"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"continue"}}"#,
            r#"{"type":"assistant","timestamp":"2026-12-07T05:21:00.000Z","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"Claude AI usage limit reached|1796634000"}]}}"#,
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: 529 Overloaded"}]}}"#,
        ];
        let messages = parse(Format::Claude, lines.into_iter());
        let resets: Vec<Option<u64>> = messages
            .iter()
            .filter(|message| message.error)
            .map(|message| message.resets.map(|at| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()))
            .collect();
        assert_eq!(resets, vec![Some(1796630400), Some(1796634000), None]);
    }

    #[test]
    fn shows_questions_and_answers_as_messages() {
        let claude = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"q","name":"AskUserQuestion","input":{"questions":[{"question":"Which one?","header":"Pick","options":[{"label":"A","description":"first"},{"label":"B","description":""}]}]}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"q","content":"The user answered"}]},"toolUseResult":{"questions":[{"question":"Which one?","header":"Pick"}],"answers":{"Which one?":"B"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"r","name":"AskUserQuestion","input":{"questions":[{"question":"Again?","header":"Again","options":[]}]}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"r","content":"rejected","is_error":true}]},"toolUseResult":"User rejected tool use"}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Claude, claude.into_iter())),
            vec![
                (Role::Assistant, "**Which one?**\n- **A**: first\n- **B**"),
                (Role::User, "B"),
                (Role::Assistant, "**Again?**")
            ]
        );
    }

    #[test]
    fn shows_plans_as_messages() {
        let claude = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"p","name":"ExitPlanMode","input":{"plan":"1. Read\n2. Fix"}}]}}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Claude, claude.into_iter())),
            vec![(Role::Assistant, "**Plan**\n\n1. Read\n2. Fix")]
        );
        let codex = [
            r#"{"type":"response_item","payload":{"type":"function_call","name":"update_plan","call_id":"c","arguments":"{\"plan\":[{\"step\":\"Read\",\"status\":\"completed\"},{\"step\":\"Fix\",\"status\":\"in_progress\"},{\"step\":\"Test\",\"status\":\"pending\"}]}"}}"#,
        ];
        assert_eq!(
            roles(&parse(Format::Codex, codex.into_iter())),
            vec![(Role::Assistant, "**Plan**\n\n✓ Read\n▸ Fix\n○ Test")]
        );
    }

    #[test]
    fn keeps_command_output_with_the_command() {
        let claude = [
            r#"{"type":"user","message":{"role":"user","content":"<bash-input>gh status</bash-input>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<bash-stdout>\n M a.rs\n M b.rs\tok\n</bash-stdout><bash-stderr>warn</bash-stderr>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<bash-input>echo a\necho b</bash-input>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<bash-stdout></bash-stdout><bash-stderr></bash-stderr>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-args>opus</command-args>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Set model</local-command-stdout>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Later</local-command-stdout>"}}"#,
        ];
        let pi = [
            r#"{"type":"message","message":{"role":"bashExecution","command":"ls","output":"a\nb\n","exitCode":0,"excludeFromContext":false}}"#,
            r#"{"type":"message","message":{"role":"bashExecution","command":"pwd","output":"/w","exitCode":1,"excludeFromContext":true}}"#,
        ];
        let codex = [
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"shell-1","command":["/bin/zsh","-lc","git status"],"source":"user_shell","status":"completed","aggregated_output":" M a.rs\n","exit_code":0}}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<user_shell_command>\n<command>\ngit status\n</command>\n<result>\nExit code: 0\nDuration: 0.0123 seconds\nOutput:\n M a.rs\n</result>\n</user_shell_command>"}]}}"#,
        ];
        let shown = |messages: &[Message]| {
            messages
                .iter()
                .map(|message| (message.role, message.text.clone(), message.output.to_string()))
                .collect::<Vec<_>>()
        };
        let claude = parse(Format::Claude, claude.into_iter());
        assert_eq!(
            shown(&claude),
            vec![
                (Role::User, "!gh status".to_string(), " M a.rs\n M b.rs    ok\nwarn".to_string()),
                (Role::User, "!echo a\necho b".to_string(), String::new()),
                (Role::User, "/model opus".to_string(), "Set model".to_string()),
                (Role::Assistant, "Later".to_string(), String::new()),
            ]
        );
        let pi = parse(Format::Pi, pi.into_iter());
        assert_eq!(pi.iter().map(|message| message.error).collect::<Vec<_>>(), [false, true]);
        assert_eq!(
            shown(&pi),
            vec![
                (Role::User, "!ls".to_string(), "a\nb".to_string()),
                (Role::User, "!!pwd".to_string(), "/w".to_string()),
            ]
        );
        let codex = parse(Format::Codex, codex.into_iter());
        assert_eq!(shown(&codex), vec![(Role::User, "!git status".to_string(), " M a.rs".to_string())]);
        let taken = |typed: &str, message: &Message| crate::chat::Sent::new(typed).taken_by(message);
        assert!(taken("! gh status", &claude[0]));
        assert!(taken("! echo a\necho b", &claude[1]));
        assert!(taken("/model opus", &claude[2]));
        assert!(taken("! ls", &pi[0]));
        assert!(taken("!! pwd", &pi[1]));
        assert!(taken("!git status", &codex[0]));
    }

    #[test]
    fn shows_codex_code_mode_actions_as_calls() {
        let item =
            |item: &str| format!(r#"{{"type":"event_msg","payload":{{"type":"item_completed","item":{item}}}}}"#);
        let exec = |id: &str, script: &str| {
            format!(
                r#"{{"type":"response_item","payload":{{"type":"custom_tool_call","name":"exec","call_id":"{id}","input":{script:?}}}}}"#
            )
        };
        let output = |id: &str| {
            format!(
                r#"{{"type":"response_item","payload":{{"type":"custom_tool_call_output","call_id":"{id}","output":"Script completed"}}}}"#
            )
        };
        let lines = [
            r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /work\n\nBe brief."}]}}"##.to_string(),
            r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions\n\n<INSTRUCTIONS>\nBe brief.\n</INSTRUCTIONS>"}]}}"##.to_string(),
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix it"}]}}"#.to_string(),
            exec("e1", "await run(`ls -la`)"),
            item(r#"{"type":"CommandExecution","id":"x1","command":["/bin/zsh","-lc","ls -la"],"status":"completed","aggregated_output":"a.rs\nb.rs\n","exit_code":0}"#),
            item(r#"{"type":"CommandExecution","id":"x2","command":["/bin/zsh","-lc","false"],"status":"failed","aggregated_output":"","exit_code":1}"#),
            output("e1"),
            exec("e2", "await patch()"),
            item(r#"{"type":"FileChange","id":"x3","changes":{"/work/a.rs":{"type":"update","unified_diff":"@@ -1 +1 @@\n-old\n+new\n+more"}},"status":"completed","stdout":"Success. Updated the following files:\nM a.rs\n"}"#),
            item(r#"{"type":"ImageView","id":"x4","path":"file:///work/shot.png"}"#),
            item(r#"{"type":"Extension","kind":"web.search","id":"x5","query":"rust enums"}"#),
            output("e2"),
            exec("e3", "text(await tools.write_stdin({session_id:1}))"),
            output("e3"),
            exec("e4", r#"text(await tools.exec_command({cmd:"touch a.txt",sandbox_permissions:"require_escalated"}))"#),
        ];
        let messages = parse(Format::Codex, lines.iter().map(String::as_str));
        assert_eq!(
            roles(&messages),
            vec![
                (Role::User, "fix it"),
                (Role::Tool, "exec_command ls -la"),
                (Role::Tool, "exec_command false"),
                (Role::Tool, "apply_patch"),
                (Role::Tool, "view_image /work/shot.png"),
                (Role::Tool, "web_search rust enums"),
                (Role::Tool, "exec text(await tools.write_stdin({session_id:1}))"),
                (Role::Tool, "exec touch a.txt"),
            ]
        );
        let calls: Vec<&Call> = messages.iter().filter_map(|message| message.call.as_ref()).collect();
        assert_eq!(
            (calls[0].result.as_deref(), calls[0].failed, &*calls[0].output),
            (Some("a.rs  +1 line"), false, "a.rs\nb.rs")
        );
        assert!(calls[1].failed);
        assert_eq!((calls[2].detail.as_str(), calls[2].added, calls[2].removed), ("/work/a.rs", 2, 1));
        assert_eq!(calls[5].result.as_deref(), Some("Script completed"));
    }

    #[test]
    fn replaces_a_codex_script_that_yielded_before_its_command_ended() {
        let lines = [
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"e1","input":"await tools.exec_command({cmd:\"sleep 60\"})"}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"e1","output":"Script running with cell ID 1"}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call","name":"wait","call_id":"w1","arguments":"{\"cell_id\":\"1\"}"}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","id":"x1","command":["/bin/zsh","-lc","sleep 60"],"status":"completed","aggregated_output":"","exit_code":0}}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"w1","output":"Script completed"}}"#,
        ];
        let messages = parse(Format::Codex, lines.into_iter());
        assert_eq!(roles(&messages), vec![(Role::Tool, "exec_command sleep 60")]);

        let late = [
            lines[0],
            lines[1],
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"waiting"}]}}"#,
            lines[3],
        ];
        let messages = parse(Format::Codex, late.into_iter());
        assert_eq!(roles(&messages), vec![(Role::Tool, "exec_command sleep 60"), (Role::Assistant, "waiting")]);
    }

    #[test]
    fn marks_a_failed_codex_script() {
        let lines = [
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"e1","input":"nope("}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"e1","output":[{"type":"input_text","text":"Script failed\n"},{"type":"input_text","text":"SyntaxError"}]}}"#,
        ];
        let messages = parse(Format::Codex, lines.into_iter());
        assert!(messages[0].call.as_ref().unwrap().failed);
        let declined = [
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"e1","input":"nope("}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"e1","output":"aborted by user after 13.2s"}}"#,
        ];
        assert!(parse(Format::Codex, declined.into_iter())[0].call.as_ref().unwrap().failed);
    }

    #[test]
    fn reads_when_a_codex_usage_limit_resets() {
        let lines = [
            r#"{"type":"event_msg","timestamp":"2026-12-07T05:20:00.000Z","payload":{"type":"task_complete","turn_id":"t1","error":{"message":"You've hit your usage limit. Upgrade to Pro or try again at Dec 9th, 2026 6:24 AM.","codex_error_info":"usage_limit_exceeded"}}}"#,
            r#"{"type":"event_msg","payload":{"type":"task_complete","turn_id":"t2","error":{"message":"stream disconnected","codex_error_info":"other"}}}"#,
        ];
        let messages = parse(Format::Codex, lines.into_iter());
        assert!(messages.iter().all(|message| message.error));
        assert!(messages[0].resets.is_some());
        assert_eq!(messages[1].resets, None);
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
        let antigravity = [
            r#"{"step_index": 0, "type": "USER_INPUT", "content": "<USER_REQUEST>\nlist files\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nx\n</ADDITIONAL_METADATA>"}"#,
            r#"{"step_index": 1, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "run_command", "args": {"CommandLine": "ls", "toolSummary": "List"}}, {"name": "read_file", "args": {"Path": "/a"}}]}"#,
            r#"{"step_index": 2, "type": "GENERIC", "status": "DONE", "content": "Created At: 1\nCompleted At: 2\nCommand exited with code 0.\n\nCommand output:\na\nb"}"#,
            r#"{"step_index": 3, "type": "GENERIC", "status": "DONE", "content": "Command exited with code 1.\n\nCommand output:\nmissing"}"#,
            r#"{"step_index": 4, "type": "PLANNER_RESPONSE", "content": "Two files"}"#,
            r#"{"step_index": 5, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "edit_file", "args": {"TargetFile": "/a.rs", "ReplacementChunks": [{"TargetContent": "old", "ReplacementContent": "new\nmore"}]}}, {"name": "write_to_file", "args": {"TargetFile": "/b.rs", "CodeContent": "x"}}]}"#,
        ];
        let messages = parse(Format::Antigravity, antigravity.into_iter());
        assert_eq!(
            roles(&messages),
            vec![
                (Role::User, "list files"),
                (Role::Tool, "run_command ls"),
                (Role::Tool, "read_file /a"),
                (Role::Assistant, "Two files"),
                (Role::Tool, "edit_file /a.rs"),
                (Role::Tool, "write_to_file /b.rs")
            ]
        );
        let edit = messages[4].call.as_ref().unwrap();
        assert_eq!(
            (edit.added, edit.removed, edit.diff.clone()),
            (2, 1, vec!["-old".into(), "+new".into(), "+more".into()])
        );
        assert_eq!(messages[5].call.as_ref().unwrap().added, 1);
        let real = r#"{"step_index": 3, "type": "PLANNER_RESPONSE", "tool_calls": [{"name": "edit_file", "args": {"Path": "/a.py", "Target": "a - b", "Replacement": "a + b"}}]}"#;
        let edited = parse(Format::Antigravity, std::iter::once(real));
        assert_eq!(edited[0].call.as_ref().unwrap().diff, vec!["-a - b".to_string(), "+a + b".into()]);
        let command = messages[1].call.as_ref().unwrap();
        assert_eq!((&*command.output, command.failed), ("a\nb", false));
        assert!(messages[2].call.as_ref().unwrap().failed);
    }

    #[test]
    fn keeps_what_it_read_while_other_threads_fill_the_cache() {
        let folder = std::env::temp_dir().join(format!("nucli-messages-cache-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("parent.jsonl");
        let lines = [
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"call","name":"Agent","input":{}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"done"}]}}"#,
            r#"{"type":"user","message":{"content":"<task-notification><task-id>task</task-id><status>completed</status></task-notification>"}}"#,
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let others: Vec<PathBuf> = (0..200).map(|index| folder.join(format!("{index}.jsonl"))).collect();
        others.iter().for_each(|other| std::fs::write(other, "{}\n").unwrap());
        let stop = std::sync::atomic::AtomicBool::new(false);
        let lost = std::thread::scope(|scope| {
            for others in others.chunks(50) {
                let stop = &stop;
                scope.spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        others.iter().for_each(|other| drop(read(other, Format::Claude)));
                    }
                });
            }
            let lost = (0..500)
                .filter(|_| !agent_calls(&path).contains_key("call") || !notices(&path).contains_key("task"))
                .count();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            lost
        });
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(lost, 0);
    }
}
