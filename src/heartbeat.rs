use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use gpui::{Context, Task};
use serde_json::Value;

use crate::agent_info::AgentInfo;
use crate::agents::{AgentKind, CacheTime};
use crate::session::{self, Activity, Session, Spec};
use crate::store::Store;
use crate::terminal::Launch;

const MOST: u32 = 4;
const MARGIN: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(60);
const PROMPT: &str = "Reply with one word: ok. Do not use tools.";

pub struct Heartbeat {
    spec: Spec,
    env: Vec<(String, String)>,
    visuals: bool,
    every: Duration,
    ttl: Duration,
    replied: Option<SystemTime>,
    touched: SystemTime,
    sent: u32,
    off: bool,
    pub kept: Option<SystemTime>,
    running: Option<Task<()>>,
}

impl Heartbeat {
    pub fn new(spec: &Spec, env: Vec<(String, String)>, visuals: bool) -> Option<Heartbeat> {
        let choice = spec.cache?;
        let profile = spec.profile.as_ref()?;
        profile.cache_variable(choice)?;
        Some(Heartbeat {
            spec: spec.clone(),
            env,
            visuals,
            every: choice.every()?,
            ttl: choice.ttl(),
            replied: None,
            touched: SystemTime::UNIX_EPOCH,
            sent: 0,
            off: false,
            kept: None,
            running: None,
        })
    }

    fn due(&mut self, replied: SystemTime, now: SystemTime) -> bool {
        if self.replied != Some(replied) {
            self.replied = Some(replied);
            self.touched = replied;
            self.sent = 0;
        }
        let idle = now.duration_since(self.touched).unwrap_or_default();
        !self.off && self.sent < MOST && idle >= self.every && idle + MARGIN < self.ttl
    }

    fn command(&self, conversation: String, model: String, effort: Option<String>) -> Option<Launch> {
        let settings = crate::paths::cache_dir().join("heartbeat.json");
        crate::paths::write_atomic(&settings, br#"{"disableAllHooks":true}"#).ok()?;
        let mut spec = self.spec.clone();
        let configured = spec.model.take().or_else(|| spec.profile.as_ref().map(|profile| profile.model.clone()));
        spec.model = Some(configured.filter(|own| own.starts_with(&model)).unwrap_or(model));
        spec.conversation = Some(conversation);
        spec.resume = true;
        spec.prompt = None;
        let settings = settings.to_string_lossy().into_owned();
        let more = [
            "-p",
            "--fork-session",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--settings",
            &settings,
            "--permission-prompts",
            "none",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
        ];
        let effort = effort.into_iter().flat_map(|effort| ["--effort".to_string(), effort]);
        let prompt = ["--", PROMPT].map(String::from);
        let more: Vec<String> = more.map(String::from).into_iter().chain(effort).chain(prompt).collect();
        let (program, args, env) = session::command(&spec, self.visuals, &more);
        let env = self.env.iter().cloned().chain(env).collect();
        Some(session::environment(program, args, env, spec.cwd))
    }
}

fn read_tokens(line: &str) -> Option<u64> {
    let json: Value = serde_json::from_str(line).ok()?;
    let event = &json["event"];
    (event["type"] == "message_start").then(|| event["message"]["usage"]["cache_read_input_tokens"].as_u64())?
}

fn stop(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGTERM);
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).output();
    }
    let _ = child.wait();
}

fn send(launch: Launch) -> Option<u64> {
    let mut command = Command::new(&launch.program);
    command.args(&launch.args).current_dir(&launch.cwd);
    if launch.clear_env {
        command.env_clear();
    }
    for key in &launch.remove_env {
        command.env_remove(key);
    }
    command.envs(launch.env.iter().map(|(key, value)| (key, value)));
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().ok()?;
    let output = child.stdout.take()?;
    let (answer, answered) = mpsc::channel();
    std::thread::spawn(move || {
        let read = BufReader::new(output).lines().map_while(Result::ok).find_map(|line| read_tokens(&line));
        let _ = answer.send(read);
    });
    let read = answered.recv_timeout(ANSWER).ok().flatten();
    stop(&mut child);
    read
}

impl Session {
    fn heartbeat(&mut self, now: SystemTime, cx: &mut Context<Self>) {
        let waits = self.activity != Activity::Idle || self.background;
        if !waits || !self.is_running() || self.limit.is_some() {
            return;
        }
        let Some(info) = self.agent_info.as_ref() else { return };
        let conversation = info.transcript.as_ref().and_then(|path| path.file_stem());
        let (Some(conversation), Some(model), Some(replied), Some(tokens)) =
            (conversation, info.model.clone(), info.replied, info.tokens)
        else {
            return;
        };
        let conversation = conversation.to_string_lossy().into_owned();
        let effort = info.effort.clone();
        let Some(heartbeat) = self.heartbeat.as_mut() else { return };
        if !heartbeat.due(replied, now) {
            return;
        }
        heartbeat.sent += 1;
        heartbeat.touched = now;
        let Some(launch) = heartbeat.command(conversation, model, effort) else { return };
        let answer = cx.background_executor().spawn(async move { send(launch) });
        heartbeat.running = Some(cx.spawn(async move |this, cx| {
            let read = answer.await;
            let _ = this.update(cx, |session, cx| {
                let Some(heartbeat) = session.heartbeat.as_mut() else { return };
                match read {
                    Some(read) if read * 5 >= tokens * 4 => heartbeat.kept = Some(now),
                    Some(_) => heartbeat.off = true,
                    None => heartbeat.sent = MOST,
                }
                if let Some(info) = session.agent_info.as_mut() {
                    info.kept = heartbeat.kept;
                }
                cx.notify();
            });
        }));
    }
}

impl Session {
    pub fn cache_mode(&self, info: &AgentInfo, now: SystemTime) -> Option<String> {
        AgentKind::from_executable(&info.agent)?.agent().cache.as_ref()?;
        let Some(choice) = self.cache else {
            let short = info.cache_ttl? < 3600;
            let choice = if short { CacheTime::Short } else { CacheTime::Long };
            return Some(choice.label().into());
        };
        let alive = info.kept.is_some_and(|kept| {
            info.replied.is_none_or(|replied| replied < kept)
                && now.duration_since(kept).is_ok_and(|age| age < choice.ttl())
        });
        let alive = if alive { ", kept alive" } else { "" };
        Some(format!("{}{alive}", choice.label()))
    }
}

impl Store {
    pub fn heartbeat(&mut self, cx: &mut Context<Self>) {
        let now = SystemTime::now();
        let sessions: Vec<_> =
            self.sessions.values().filter(|session| session.read(cx).heartbeat.is_some()).cloned().collect();
        for session in sessions {
            session.update(cx, |session, cx| session.heartbeat(now, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentProfile;

    fn heartbeat(choice: CacheTime) -> Option<Heartbeat> {
        let profile = AgentProfile { executable: "claude".into(), config_dir: "/nowhere".into(), ..Default::default() };
        let mut spec = crate::store::spec(crate::session::Kind::Agent, Some(profile), None, None, false, "/".into());
        spec.cache = Some(choice);
        Heartbeat::new(&spec, Vec::new(), false)
    }

    #[test]
    fn beats_four_times_while_the_cache_lives() {
        assert!(heartbeat(CacheTime::Short).is_none() && heartbeat(CacheTime::Long).is_none());
        let mut beat = heartbeat(CacheTime::ShortKept).unwrap();
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1000000);
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        assert!(!beat.due(start, at(269)));
        for n in 1..=4 {
            assert!(beat.due(start, at(270 * n)));
            (beat.sent, beat.touched) = (beat.sent + 1, at(270 * n));
        }
        assert!(!beat.due(start, at(270 * 5)));
        assert!(beat.due(at(2000), at(2270)));
        assert!(!beat.due(at(3000), at(3000 + 600)));
        beat.off = true;
        assert!(!beat.due(at(4000), at(4270)));
    }

    #[test]
    fn a_heartbeat_resumes_a_copy_that_is_not_saved_and_runs_nothing() {
        let beat = heartbeat(CacheTime::LongKept).unwrap();
        let launch = beat.command("c-1".into(), "claude-opus-5-5".into(), Some("low".into())).unwrap();
        let command = launch.args.join(" ");
        for part in ["--resume", "c-1", "--fork-session", "--no-session-persistence", "--strict-mcp-config", "--effort"]
        {
            assert!(command.contains(part), "{part} in {command}");
        }
        assert!(launch.env.iter().any(|(name, value)| name == "CLAUDE_CODE_PROMPT_CACHE_TTL" && value == "1h"));
    }

    #[test]
    fn reads_the_cache_tokens_of_the_first_event() {
        let line = r#"{"type":"stream_event","event":{"type":"message_start","message":{"usage":{"cache_read_input_tokens":87873}}}}"#;
        assert_eq!(read_tokens(line), Some(87873));
        assert_eq!(read_tokens(r#"{"type":"system","subtype":"init"}"#), None);
    }
}
