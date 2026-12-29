use std::path::Path;

use nucli_core::modes::{ACCEPT, AUTO, DEFAULT, MANUAL, PLAN, SKIP};
use serde::{Deserialize, Serialize};

use crate::models::{self, Ask, Source};
use crate::transcript::{Format, Parsed};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Claude,
    Codex,
    Gemini,
    Agy,
    Opencode,
    Pi,
    Amp,
    Aider,
    CursorAgent,
    Goose,
    Crush,
    Qwen,
    Copilot,
    Droid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConversationId {
    Assigned(&'static str),
    LookedUp,
    Reported,
    Untracked,
}

pub struct Agent {
    pub kind: AgentKind,
    pub command: &'static str,
    pub processes: &'static [&'static str],
    pub name: &'static str,
    pub titles: &'static [&'static str],
    pub config: Option<&'static str>,
    pub config_variable: Option<&'static str>,
    pub profile_markers: &'static [&'static str],
    pub conversation: ConversationId,
    pub resume: &'static [&'static str],
    pub nucleus: fn(Option<&str>, &Path, Option<&Path>) -> Vec<String>,
    pub format: Option<Format>,
    pub global_memory: &'static [&'static str],
    pub memory: &'static [&'static str],
    pub to_root: bool,
    pub global_skills: &'static [&'static str],
    pub skills: &'static [&'static str],
    pub mcp: &'static [(&'static str, &'static str)],
    pub limits: Option<fn(&Path, &Parsed) -> crate::usage::Reading>,
    pub history: bool,
    pub commands: &'static [(&'static str, &'static str)],
    pub screen_menu: bool,
    pub input_frame: bool,
    pub skill_command: &'static str,
    pub queue_key: Option<fn(bool) -> &'static [u8]>,
    pub send_now: Option<SendNow>,
    pub compact: Option<&'static str>,
    pub effort: Option<Effort>,
    pub start_effort: Option<Start>,
    pub start_permissions: Option<Start>,
    pub modes: &'static [&'static str],
    pub model_flag: Option<&'static str>,
    pub models: Option<Source>,
    pub prompt_flag: Option<&'static str>,
    pub cache: Option<CacheControl>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SendNow {
    Key(&'static [u8]),
    Interrupt,
}

pub fn is_cache_variable(name: &str) -> bool {
    AGENTS.iter().filter_map(|agent| agent.cache.as_ref()).any(|cache| cache.variable == name)
}

pub struct CacheControl {
    pub variable: &'static str,
    pub settings: &'static str,
    pub chosen: &'static [&'static str],
}

pub struct Effort {
    pub command: &'static str,
    pub levels: &'static [&'static str],
}

pub struct Start {
    pub flags: &'static [&'static str],
    pub arguments: fn(&str) -> Vec<String>,
    pub choices: &'static [(&'static str, &'static str)],
}

const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

const LOW: (&str, &str) = ("low", "Low");
const MEDIUM: (&str, &str) = ("medium", "Medium");
const HIGH: (&str, &str) = ("high", "High");
const XHIGH: (&str, &str) = ("xhigh", "Extra high");
const MAX: (&str, &str) = ("max", "Maximum");

fn flags(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

fn effort_flag(level: &str) -> Vec<String> {
    flags(&["--effort", level])
}

fn codex_effort(level: &str) -> Vec<String> {
    vec!["-c".into(), format!("model_reasoning_effort={level}")]
}

fn codex_permissions(mode: &str) -> Vec<String> {
    match mode {
        "read-only" => flags(&["--sandbox", "read-only", "--ask-for-approval", "on-request"]),
        "workspace" => flags(&["--sandbox", "workspace-write", "--ask-for-approval", "on-request"]),
        "auto" => flags(&["--approve-for-me"]),
        "never-ask" => flags(&["--sandbox", "workspace-write", "--ask-for-approval", "never"]),
        "skip" => flags(&["--dangerously-bypass-approvals-and-sandbox"]),
        _ => Vec::new(),
    }
}

fn approval_mode(mode: &str) -> Vec<String> {
    flags(&["--approval-mode", mode])
}

fn agy_permissions(mode: &str) -> Vec<String> {
    match mode {
        "skip" => flags(&["--dangerously-skip-permissions"]),
        mode => flags(&["--mode", mode]),
    }
}

fn copilot_permissions(mode: &str) -> Vec<String> {
    match mode {
        "skip" => flags(&["--allow-all"]),
        mode => flags(&["--mode", mode]),
    }
}

pub const AGENTS: [&Agent; 14] = [
    &CLAUDE,
    &CODEX,
    &GEMINI,
    &AGY,
    &OPENCODE,
    &PI,
    &AMP,
    &AIDER,
    &CURSOR_AGENT,
    &GOOSE,
    &CRUSH,
    &QWEN,
    &COPILOT,
    &DROID,
];

fn no_arguments(_: Option<&str>, _: &Path, _: Option<&Path>) -> Vec<String> {
    Vec::new()
}

fn claude_nucleus(nucli: Option<&str>, _: &Path, _: Option<&Path>) -> Vec<String> {
    let tools: Vec<String> =
        std::iter::once("Bash(nucli:*)".to_string()).chain(nucli.map(|path| format!("Bash({path}:*)"))).collect();
    vec!["--allowedTools".into(), tools.join(","), "--disallowedTools".into(), "ListAgents".into()]
}

fn codex_nucleus(_: Option<&str>, folder: &Path, _: Option<&Path>) -> Vec<String> {
    let real = folder.canonicalize().ok().filter(|_| cfg!(unix)).unwrap_or_else(|| folder.into());
    let trusted = format!("projects={{{}={{trust_level=\"trusted\"}}}}", serde_json::json!(real.to_string_lossy()));
    vec!["-c".into(), "sandbox_workspace_write.network_access=true".into(), "-c".into(), trusted]
}

fn pi_nucleus(_: Option<&str>, _: &Path, skills: Option<&Path>) -> Vec<String> {
    match skills {
        Some(skills) => vec!["--no-approve".into(), "--skill".into(), skills.to_string_lossy().into_owned()],
        None => Vec::new(),
    }
}

fn up_queue(application: bool) -> &'static [u8] {
    if application { b"\x1bOA" } else { b"\x1b[A" }
}

fn pi_queue(_: bool) -> &'static [u8] {
    if cfg!(windows) { b"\x1bq" } else { b"\x1bp" }
}

const CLAUDE: Agent = Agent {
    kind: AgentKind::Claude,
    command: "claude",
    processes: &[],
    name: "Claude Code",
    titles: &["claude code", "claude"],
    config: Some("~/.claude"),
    config_variable: Some("CLAUDE_CONFIG_DIR"),
    profile_markers: &["projects", "history.jsonl", "settings.json", ".credentials.json"],
    conversation: ConversationId::Assigned("--session-id"),
    resume: &["--resume"],
    nucleus: claude_nucleus,
    format: Some(Format::Claude),
    global_memory: &["{config}/CLAUDE.md", "{config}/rules/"],
    memory: &["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md", ".claude/rules/"],
    to_root: true,
    global_skills: &["{config}/skills"],
    skills: &[".claude/skills"],
    mcp: &[("./.mcp.json", "mcpServers")],
    limits: Some(crate::usage::claude),
    history: true,
    commands: &[],
    screen_menu: true,
    input_frame: false,
    skill_command: "",
    queue_key: Some(up_queue),
    send_now: Some(SendNow::Key(b"\x18\x13")),
    compact: Some("/compact"),
    effort: Some(Effort { command: "/effort {level}", levels: &["low", "medium", "high", "xhigh", "max"] }),
    start_effort: Some(Start {
        flags: &["--effort"],
        arguments: effort_flag,
        choices: &[LOW, MEDIUM, HIGH, XHIGH, MAX],
    }),
    start_permissions: Some(Start {
        flags: &["--permission-mode", "--dangerously-skip-permissions"],
        arguments: |mode| flags(&["--permission-mode", mode]),
        choices: &[
            ("manual", "Ask first"),
            ("acceptEdits", "Accept edits"),
            ("plan", "Plan first"),
            ("auto", "Auto"),
            ("dontAsk", "Deny instead of asking"),
            ("bypassPermissions", "Skip all checks"),
        ],
    }),
    modes: &[MANUAL, ACCEPT, PLAN, SKIP, AUTO],
    model_flag: Some("--model"),
    models: Some(Source {
        ask: Ask::Command {
            arguments: &[
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--settings",
                r#"{"disableAllHooks":true}"#,
            ],
            input: concat!(
                r#"{"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}"#,
                "\n"
            ),
        },
        read: models::claude,
    }),
    prompt_flag: None,
    cache: Some(CacheControl {
        variable: "CLAUDE_CODE_PROMPT_CACHE_TTL",
        settings: "settings.json",
        chosen: &["promptCacheTtl", "PROMPT_CACH"],
    }),
};

const CODEX: Agent = Agent {
    kind: AgentKind::Codex,
    command: "codex",
    processes: &[],
    name: "Codex",
    titles: &["codex"],
    config: Some("~/.codex"),
    config_variable: Some("CODEX_HOME"),
    profile_markers: &["sessions", "config.toml", "auth.json"],
    conversation: ConversationId::LookedUp,
    resume: &["resume"],
    nucleus: codex_nucleus,
    format: Some(Format::Codex),
    global_memory: &["{config}/AGENTS.override.md|{config}/AGENTS.md"],
    memory: &["AGENTS.override.md|AGENTS.md"],
    to_root: false,
    global_skills: &["~/.agents/skills", "{config}/skills", "/etc/codex/skills"],
    skills: &[".agents/skills"],
    mcp: &[("{config}/config.toml", "mcp_servers")],
    limits: Some(crate::usage::codex),
    history: true,
    commands: &[
        ("model", "choose the model and reasoning"),
        ("approvals", "choose what runs without asking"),
        ("review", "review the current changes"),
        ("new", "start a new conversation"),
        ("resume", "resume a previous conversation"),
        ("plan", "switch to plan mode"),
        ("init", "write an AGENTS.md for this project"),
        ("compact", "summarize the conversation to free context"),
        ("diff", "show the git diff"),
        ("mention", "mention a file"),
        ("status", "show the session's settings and usage"),
        ("mcp", "list the MCP tools"),
        ("quit", "quit"),
    ],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: Some(SendNow::Interrupt),
    compact: Some("/compact"),
    effort: Some(Effort { command: "/model {model} --reasoning={level}", levels: &["low", "medium", "high", "xhigh"] }),
    start_effort: Some(Start {
        flags: &["model_reasoning_effort"],
        arguments: codex_effort,
        choices: &[LOW, MEDIUM, HIGH, XHIGH],
    }),
    start_permissions: Some(Start {
        flags: &[
            "--sandbox",
            "-s",
            "--ask-for-approval",
            "-a",
            "--approve-for-me",
            "--full-auto",
            "--dangerously-bypass-approvals-and-sandbox",
            "sandbox_mode",
            "approval_policy",
        ],
        arguments: codex_permissions,
        choices: &[
            ("read-only", "Read only"),
            ("workspace", "Write in the project"),
            ("auto", "Automatic review"),
            ("never-ask", "Write in the project, never ask"),
            ("skip", "Skip all checks"),
        ],
    }),
    modes: &[DEFAULT, PLAN],
    model_flag: Some("--model"),
    models: Some(Source { ask: Ask::Command { arguments: &["debug", "models"], input: "" }, read: models::codex }),
    prompt_flag: None,
    cache: None,
};

const GEMINI: Agent = Agent {
    kind: AgentKind::Gemini,
    command: "gemini",
    processes: &[],
    name: "Gemini CLI",
    titles: &["gemini"],
    config: Some("~/.gemini"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: Some(Format::Gemini),
    global_memory: &["{config}/GEMINI.md"],
    memory: &["GEMINI.md"],
    to_root: false,
    global_skills: &["{config}/skills", "~/.agents/skills"],
    skills: &[".gemini/skills", ".agents/skills"],
    mcp: &[("{config}/settings.json", "mcpServers"), ("./.gemini/settings.json", "mcpServers")],
    limits: Some(crate::usage::gemini),
    history: false,
    commands: &[
        ("help", "list the commands"),
        ("clear", "clear the screen and the context"),
        ("compress", "summarize the conversation to free context"),
        ("chat", "save and resume conversations"),
        ("memory", "manage the memory"),
        ("stats", "show the session's usage"),
        ("tools", "list the tools"),
        ("mcp", "list the MCP servers"),
        ("quit", "quit"),
    ],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/compress"),
    effort: None,
    start_effort: None,
    start_permissions: Some(Start {
        flags: &["--approval-mode", "--yolo", "-y"],
        arguments: approval_mode,
        choices: &[
            ("default", "Ask first"),
            ("auto_edit", "Accept edits"),
            ("plan", "Plan first"),
            ("yolo", "Skip all checks"),
        ],
    }),
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source { ask: Ask::Command { arguments: &["--list-models"], input: "" }, read: models::gemini }),
    prompt_flag: None,
    cache: None,
};

const AGY: Agent = Agent {
    kind: AgentKind::Agy,
    command: "agy",
    processes: &["antigravity"],
    name: "Antigravity CLI",
    titles: &[],
    config: Some("~/.gemini/antigravity-cli"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Reported,
    resume: &["--conversation"],
    nucleus: no_arguments,
    format: Some(Format::Antigravity),
    global_memory: &[
        "~/.gemini/GEMINI.md",
        "~/.gemini/AGENTS.md",
        "~/.gemini/config/GEMINI.md",
        "~/.gemini/config/AGENTS.md",
        "~/.gemini/config/rules/",
    ],
    memory: &["GEMINI.md", "AGENTS.md", ".agents/rules/"],
    to_root: false,
    global_skills: &["~/.gemini/config/skills", "~/.agents/skills"],
    skills: &[".agents/skills"],
    mcp: &[("~/.gemini/config/mcp_config.json", "mcpServers")],
    limits: Some(crate::antigravity::limits),
    history: true,
    commands: &[
        ("model", "choose the model"),
        ("effort", "set the reasoning effort"),
        ("plan", "plan before editing"),
        ("resume", "switch to another conversation"),
        ("rewind", "go back to an earlier prompt"),
        ("fork", "continue in a copy of the conversation"),
        ("clear", "clear the context"),
        ("compact", "summarize the conversation to free context"),
        ("context", "show what fills the context"),
        ("diff", "show the changes"),
        ("btw", "ask a side question"),
        ("usage", "show the quota"),
        ("skills", "list the skills"),
        ("mcp", "manage the MCP servers"),
        ("help", "list the commands"),
    ],
    screen_menu: true,
    input_frame: false,
    skill_command: "",
    queue_key: Some(up_queue),
    send_now: Some(SendNow::Key(b"\x1bm")),
    compact: Some("/compact"),
    effort: None,
    start_effort: Some(Start {
        flags: &["--effort"],
        arguments: effort_flag,
        choices: &[("none", "None"), LOW, MEDIUM, HIGH, XHIGH, MAX],
    }),
    start_permissions: Some(Start {
        flags: &["--mode", "--dangerously-skip-permissions"],
        arguments: agy_permissions,
        choices: &[
            ("accept-edits", "Accept edits"),
            ("plan", "Plan first"),
            ("auto", "Auto"),
            ("skip", "Skip all checks"),
        ],
    }),
    modes: &[MANUAL, ACCEPT, PLAN, AUTO],
    model_flag: Some("--model"),
    models: Some(Source {
        ask: Ask::Command { arguments: &["--log-file", NOWHERE, "models"], input: "" },
        read: models::agy,
    }),
    prompt_flag: Some("--prompt-interactive"),
    cache: None,
};

const OPENCODE: Agent = Agent {
    kind: AgentKind::Opencode,
    command: "opencode",
    processes: &[],
    name: "OpenCode",
    titles: &["opencode"],
    config: Some("~/.config/opencode"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &["{config}/AGENTS.md|~/.claude/CLAUDE.md"],
    memory: &["AGENTS.md|CLAUDE.md"],
    to_root: false,
    global_skills: &["{config}/skills", "~/.claude/skills", "~/.agents/skills"],
    skills: &[".opencode/skills", ".claude/skills", ".agents/skills"],
    mcp: &[("{config}/opencode.json", "mcp"), ("./opencode.json", "mcp")],
    limits: Some(crate::usage::opencode),
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/compact"),
    effort: None,
    start_effort: None,
    start_permissions: None,
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source { ask: Ask::Command { arguments: &["models"], input: "" }, read: models::paths_of }),
    prompt_flag: None,
    cache: None,
};

const PI: Agent = Agent {
    kind: AgentKind::Pi,
    command: "pi",
    processes: &[],
    name: "Pi",
    titles: &["pi"],
    config: Some("~/.pi/agent"),
    config_variable: Some("PI_CODING_AGENT_DIR"),
    profile_markers: &[],
    conversation: ConversationId::Assigned("--session-id"),
    resume: &["--session-id"],
    nucleus: pi_nucleus,
    format: Some(Format::Pi),
    global_memory: &["{config}/AGENTS.override.md|{config}/AGENTS.md|{config}/CLAUDE.md", "{config}/APPEND_SYSTEM.md"],
    memory: &["AGENTS.override.md|AGENTS.md|CLAUDE.md"],
    to_root: true,
    global_skills: &["{config}/skills", "~/.agents/skills"],
    skills: &[".pi/skills", ".agents/skills"],
    mcp: &[("{config}/mcp.json", "mcpServers"), ("./.pi/mcp.json", "mcpServers")],
    limits: Some(crate::usage::pi),
    history: true,
    commands: &[
        ("settings", "open the settings"),
        ("model", "choose the model"),
        ("thinking", "set the thinking level"),
        ("scoped-models", "choose the models ctrl-p cycles through"),
        ("login", "sign in to a provider"),
        ("logout", "sign out of a provider"),
        ("new", "start a new session"),
        ("resume", "resume another session"),
        ("name", "name the session"),
        ("session", "show the session's information and usage"),
        ("tree", "go to another point of the session"),
        ("fork", "continue from an earlier message in a new session"),
        ("clone", "copy the session"),
        ("compact", "summarize the conversation to free context"),
        ("copy", "copy the last reply"),
        ("export", "export the session"),
        ("share", "upload the session and copy its link"),
        ("trust", "save the project's trust decision"),
        ("mcp", "manage the MCP servers"),
        ("reload", "reload extensions, skills, prompts and context files"),
        ("hotkeys", "list the keys"),
        ("quit", "quit"),
    ],
    screen_menu: true,
    input_frame: true,
    skill_command: "skill:",
    queue_key: Some(pi_queue),
    send_now: Some(SendNow::Interrupt),
    compact: Some("/compact"),
    effort: Some(Effort { command: "/thinking {level}", levels: &["off", "minimal", "low", "medium", "high"] }),
    start_effort: Some(Start {
        flags: &["--thinking"],
        arguments: |level| flags(&["--thinking", level]),
        choices: &[("off", "Off"), ("minimal", "Minimal"), LOW, MEDIUM, HIGH, XHIGH, MAX],
    }),
    start_permissions: None,
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source {
        ask: Ask::Command { arguments: &["--offline", "--list-models"], input: "" },
        read: models::pi,
    }),
    prompt_flag: None,
    cache: None,
};

const AMP: Agent = Agent {
    kind: AgentKind::Amp,
    command: "amp",
    processes: &[],
    name: "Amp",
    titles: &[],
    config: Some("~/.config/amp"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &["{config}/AGENTS.md"],
    memory: &["AGENTS.md|AGENT.md|CLAUDE.md"],
    to_root: false,
    global_skills: &["~/.config/agents/skills"],
    skills: &[".agents/skills"],
    mcp: &[("{config}/settings.json", "amp.mcpServers")],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: None,
    effort: None,
    start_effort: None,
    start_permissions: None,
    modes: &[],
    model_flag: None,
    models: None,
    prompt_flag: None,
    cache: None,
};

const AIDER: Agent = Agent {
    kind: AgentKind::Aider,
    command: "aider",
    processes: &[],
    name: "Aider",
    titles: &[],
    config: None,
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &[],
    memory: &[],
    to_root: false,
    global_skills: &[],
    skills: &[],
    mcp: &[],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: None,
    effort: None,
    start_effort: Some(Start {
        flags: &["--reasoning-effort"],
        arguments: |level| flags(&["--reasoning-effort", level]),
        choices: &[LOW, MEDIUM, HIGH],
    }),
    start_permissions: Some(Start {
        flags: &["--yes-always"],
        arguments: |_| flags(&["--yes-always"]),
        choices: &[("skip", "Skip all checks")],
    }),
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source {
        ask: Ask::Command {
            arguments: &[
                "--no-git",
                "--no-check-update",
                "--no-analytics",
                "--chat-history-file",
                NOWHERE,
                "--input-history-file",
                NOWHERE,
                "--list-models",
                "/",
            ],
            input: "",
        },
        read: models::paths_of,
    }),
    prompt_flag: None,
    cache: None,
};

const CURSOR_AGENT: Agent = Agent {
    kind: AgentKind::CursorAgent,
    command: "cursor-agent",
    processes: &[],
    name: "Cursor Agent",
    titles: &[],
    config: Some("~/.cursor"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &[],
    memory: &["AGENTS.md", "CLAUDE.md", ".cursor/rules/"],
    to_root: false,
    global_skills: &["{config}/skills"],
    skills: &[".cursor/skills"],
    mcp: &[("{config}/mcp.json", "mcpServers"), ("./.cursor/mcp.json", "mcpServers")],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/compress"),
    effort: None,
    start_effort: None,
    start_permissions: None,
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source { ask: Ask::Command { arguments: &["--list-models"], input: "" }, read: models::cursor }),
    prompt_flag: None,
    cache: None,
};

const GOOSE: Agent = Agent {
    kind: AgentKind::Goose,
    command: "goose",
    processes: &[],
    name: "Goose",
    titles: &[],
    config: Some("~/.config/goose"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &["{config}/.goosehints"],
    memory: &[".goosehints", "AGENTS.md"],
    to_root: false,
    global_skills: &[],
    skills: &[],
    mcp: &[],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/summarize"),
    effort: None,
    start_effort: None,
    start_permissions: None,
    modes: &[],
    model_flag: None,
    models: None,
    prompt_flag: None,
    cache: None,
};

const CRUSH: Agent = Agent {
    kind: AgentKind::Crush,
    command: "crush",
    processes: &[],
    name: "Crush",
    titles: &[],
    config: Some("~/.config/crush"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &[],
    memory: &["CRUSH.md|crush.md", "AGENTS.md", "CLAUDE.md"],
    to_root: false,
    global_skills: &[],
    skills: &[],
    mcp: &[("{config}/crush.json", "mcp"), ("./crush.json", "mcp"), ("./.crush.json", "mcp")],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: None,
    effort: None,
    start_effort: None,
    start_permissions: None,
    modes: &[],
    model_flag: None,
    models: None,
    prompt_flag: None,
    cache: None,
};

const QWEN: Agent = Agent {
    kind: AgentKind::Qwen,
    command: "qwen",
    processes: &[],
    name: "Qwen Code",
    titles: &[],
    config: Some("~/.qwen"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &["{config}/QWEN.md"],
    memory: &["QWEN.md"],
    to_root: false,
    global_skills: &["{config}/skills"],
    skills: &[".qwen/skills"],
    mcp: &[("{config}/settings.json", "mcpServers"), ("./.qwen/settings.json", "mcpServers")],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/compress"),
    effort: None,
    start_effort: None,
    start_permissions: Some(Start {
        flags: &["--approval-mode", "--yolo", "-y"],
        arguments: approval_mode,
        choices: &[
            ("default", "Ask first"),
            ("auto-edit", "Accept edits"),
            ("plan", "Plan first"),
            ("auto", "Auto"),
            ("yolo", "Skip all checks"),
        ],
    }),
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source { ask: Ask::File("settings.json"), read: models::qwen }),
    prompt_flag: None,
    cache: None,
};

const COPILOT: Agent = Agent {
    kind: AgentKind::Copilot,
    command: "copilot",
    processes: &[],
    name: "Copilot CLI",
    titles: &[],
    config: Some("~/.copilot"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &["{config}/copilot-instructions.md"],
    memory: &["AGENTS.md", ".github/copilot-instructions.md", ".github/instructions/"],
    to_root: false,
    global_skills: &["{config}/skills"],
    skills: &[".github/skills", ".claude/skills"],
    mcp: &[("{config}/mcp-config.json", "mcpServers")],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/compact"),
    effort: None,
    start_effort: Some(Start {
        flags: &["--effort", "--reasoning-effort"],
        arguments: effort_flag,
        choices: &[LOW, MEDIUM, HIGH, XHIGH, MAX],
    }),
    start_permissions: Some(Start {
        flags: &["--mode", "--plan", "--autopilot", "--allow-all", "--allow-all-tools", "--yolo"],
        arguments: copilot_permissions,
        choices: &[
            ("interactive", "Ask first"),
            ("plan", "Plan first"),
            ("autopilot", "Autopilot"),
            ("skip", "Skip all checks"),
        ],
    }),
    modes: &[],
    model_flag: Some("--model"),
    models: Some(Source { ask: Ask::Command { arguments: &["help", "config"], input: "" }, read: models::copilot }),
    prompt_flag: None,
    cache: None,
};

const DROID: Agent = Agent {
    kind: AgentKind::Droid,
    command: "droid",
    processes: &[],
    name: "Droid",
    titles: &[],
    config: Some("~/.factory"),
    config_variable: None,
    profile_markers: &[],
    conversation: ConversationId::Untracked,
    resume: &[],
    nucleus: no_arguments,
    format: None,
    global_memory: &["{config}/AGENTS.md"],
    memory: &["AGENTS.md"],
    to_root: false,
    global_skills: &["{config}/skills"],
    skills: &[".factory/skills"],
    mcp: &[("{config}/mcp.json", "mcpServers"), ("./.factory/mcp.json", "mcpServers")],
    limits: None,
    history: false,
    commands: &[],
    screen_menu: false,
    input_frame: false,
    skill_command: "",
    queue_key: None,
    send_now: None,
    compact: Some("/compress"),
    effort: None,
    start_effort: None,
    start_permissions: None,
    modes: &[],
    model_flag: None,
    models: None,
    prompt_flag: None,
    cache: None,
};

impl AgentKind {
    pub fn from_executable(executable: &str) -> Option<AgentKind> {
        let name = crate::agents::command_name(executable);
        AGENTS
            .iter()
            .find(|agent| agent.command == name || agent.processes.contains(&name.as_str()))
            .map(|agent| agent.kind)
    }

    pub fn agent(self) -> &'static Agent {
        match self {
            AgentKind::Claude => &CLAUDE,
            AgentKind::Codex => &CODEX,
            AgentKind::Gemini => &GEMINI,
            AgentKind::Agy => &AGY,
            AgentKind::Opencode => &OPENCODE,
            AgentKind::Pi => &PI,
            AgentKind::Amp => &AMP,
            AgentKind::Aider => &AIDER,
            AgentKind::CursorAgent => &CURSOR_AGENT,
            AgentKind::Goose => &GOOSE,
            AgentKind::Crush => &CRUSH,
            AgentKind::Qwen => &QWEN,
            AgentKind::Copilot => &COPILOT,
            AgentKind::Droid => &DROID,
        }
    }

    pub fn command(self) -> &'static str {
        self.agent().command
    }

    pub fn display_name(self) -> &'static str {
        self.agent().name
    }

    pub fn assigns_conversation_id(self) -> bool {
        matches!(self.agent().conversation, ConversationId::Assigned(_))
    }

    pub fn reports_status(self) -> bool {
        matches!(self, AgentKind::Claude | AgentKind::Codex | AgentKind::Agy)
    }

    pub fn switches_conversations(self) -> bool {
        self == AgentKind::Pi
            || matches!(self.agent().conversation, ConversationId::Reported | ConversationId::LookedUp)
    }

    pub fn model_flag(self) -> Option<&'static str> {
        self.agent().model_flag
    }

    pub fn new_arguments(self, id: &str) -> Vec<String> {
        match self.agent().conversation {
            ConversationId::Assigned(flag) => vec![flag.into(), id.into()],
            _ => Vec::new(),
        }
    }

    pub fn resume_arguments(self, id: &str) -> Vec<String> {
        let resume = self.agent().resume;
        if resume.is_empty() {
            return Vec::new();
        }
        resume.iter().map(|part| part.to_string()).chain(std::iter::once(id.to_string())).collect()
    }

    pub fn nucleus_arguments(self, nucli: Option<&str>, folder: &Path, skills: Option<&Path>) -> Vec<String> {
        (self.agent().nucleus)(nucli, folder, skills)
    }

    pub fn instruction_file(self) -> Option<&'static str> {
        match self {
            AgentKind::Gemini => Some("GEMINI.md"),
            AgentKind::Qwen => Some("QWEN.md"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_every_agent_once() {
        for (index, agent) in AGENTS.iter().enumerate() {
            assert_eq!(agent.kind.agent().command, agent.command);
            assert!(AGENTS[..index].iter().all(|other| other.kind != agent.kind));
        }
    }

    #[test]
    fn builds_conversation_arguments() {
        assert_eq!(AgentKind::from_executable("/opt/bin/antigravity"), Some(AgentKind::Agy));
        assert_eq!(AgentKind::Agy.resume_arguments("a-1"), ["--conversation", "a-1"]);
        assert!(AgentKind::Agy.new_arguments("a-1").is_empty());
        assert_eq!(AgentKind::Claude.new_arguments("c-1"), ["--session-id", "c-1"]);
        assert_eq!(AgentKind::Codex.resume_arguments("x"), ["resume", "x"]);
        assert!(AgentKind::Gemini.resume_arguments("g").is_empty());
    }
}
