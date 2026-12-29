use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::transcript::Parsed;

pub use nucli_core::chips::Limit;

const SHORTEST: Duration = Duration::from_secs(60);
const ANTHROPIC_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";
const CHATGPT_USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODE_ASSIST: &str = "https://cloudcode-pa.googleapis.com/v1internal";

pub type Cache<T> = HashMap<String, (Option<Instant>, T)>;

const BACKOFF_STEPS: u32 = 6;
const BACKOFF_CAP: Duration = Duration::from_secs(3600);
const UNUSED: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub limits: Vec<Limit>,
    pub seen: Option<SystemTime>,
    pub failing: bool,
}

impl Reading {
    pub fn now(limits: Vec<Limit>) -> Self {
        Reading { limits, seen: Some(SystemTime::now()), failing: false }
    }
}

#[derive(Default)]
struct Online {
    reading: Reading,
    checked: Option<Instant>,
    used: Option<Instant>,
    failures: u32,
    running: bool,
    asked: bool,
}

static ONLINE: Mutex<Option<HashMap<String, Online>>> = Mutex::new(None);
static INTERVAL: AtomicU64 = AtomicU64::new(300);

pub fn interval() -> Duration {
    Duration::from_secs(INTERVAL.load(Ordering::Relaxed))
}

pub fn set_interval(interval: Duration) {
    INTERVAL.store(interval.max(SHORTEST).as_secs(), Ordering::Relaxed);
}

fn backoff(interval: Duration, failures: u32) -> Duration {
    (interval * 2u32.pow(failures.min(BACKOFF_STEPS))).min(BACKOFF_CAP).max(interval)
}

fn due(entry: &Online, interval: Duration, now: Instant) -> bool {
    let wait = if entry.asked { SHORTEST } else { backoff(interval, entry.failures) };
    !entry.running && entry.checked.is_none_or(|checked| now.duration_since(checked) >= wait)
}

fn awaited(entry: &Online, now: Instant) -> bool {
    entry.running || entry.asked && entry.used.is_some_and(|used| now.duration_since(used) < UNUSED)
}

pub fn ask() {
    let mut guard = ONLINE.lock().unwrap_or_else(PoisonError::into_inner);
    guard.iter_mut().flat_map(HashMap::values_mut).for_each(|entry| entry.asked = true);
}

pub fn busy() -> bool {
    let guard = ONLINE.lock().unwrap_or_else(PoisonError::into_inner);
    guard.iter().flat_map(HashMap::values).any(|entry| awaited(entry, Instant::now()))
}

pub fn other_api(env: &std::collections::BTreeMap<String, String>) -> bool {
    env.contains_key("ANTHROPIC_API_KEY")
        || env.contains_key("ANTHROPIC_AUTH_TOKEN")
        || env.get("ANTHROPIC_BASE_URL").is_some_and(|url| !url.contains("anthropic.com"))
}

pub fn online(key: String, fetch: impl FnOnce() -> Option<Vec<Limit>> + Send + 'static) -> Reading {
    let mut guard = ONLINE.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = guard.get_or_insert_with(HashMap::new).entry(key.clone()).or_default();
    let now = Instant::now();
    entry.used = Some(now);
    if due(entry, interval(), now) {
        entry.running = true;
        entry.asked = false;
        entry.checked = Some(now);
        std::thread::spawn(move || {
            let fetched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(fetch)).ok().flatten();
            let mut guard = ONLINE.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(entry) = guard.get_or_insert_with(HashMap::new).get_mut(&key) else { return };
            entry.running = false;
            match fetched {
                Some(limits) => {
                    entry.reading = Reading::now(limits);
                    entry.failures = 0;
                }
                None => entry.failures += 1,
            }
        });
    }
    Reading { failing: entry.failures > 0, ..entry.reading.clone() }
}

pub fn fetched<T: Clone + Default + Send + 'static>(
    cache: &'static Mutex<Option<Cache<T>>>,
    key: String,
    interval: Duration,
    fetch: impl FnOnce() -> Option<T> + Send + 'static,
) -> T {
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = guard.get_or_insert_with(HashMap::new).entry(key.clone()).or_default();
    if entry.0.is_none_or(|checked| checked.elapsed() >= interval) {
        entry.0 = Some(Instant::now());
        std::thread::spawn(move || {
            let Some(value) = fetch() else { return };
            let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = guard.get_or_insert_with(HashMap::new).get_mut(&key) {
                entry.1 = value;
            }
        });
    }
    entry.1.clone()
}

pub fn claude(config: &Path, _: &Parsed) -> Reading {
    let config = config.to_path_buf();
    online(format!("claude {}", config.display()), move || anthropic(&claude_token(&config)?))
}

pub fn codex(config: &Path, parsed: &Parsed) -> Reading {
    let own = Reading { limits: parsed.limits.clone(), seen: parsed.limits_at, failing: false };
    if current(&own, interval(), SystemTime::now()) {
        return own;
    }
    let path = config.join("auth.json");
    let asked = online(format!("codex {}", path.display()), move || {
        let json = read_json(&path)?;
        let tokens = &json["tokens"];
        let token = tokens["access_token"].as_str()?;
        let expires = claims(token).and_then(|claims| claims["exp"].as_u64()).map(|seconds| seconds * 1000);
        if expired(&Value::from(expires)) {
            return None;
        }
        chatgpt(token, tokens["account_id"].as_str())
    });
    newer(own, asked)
}

fn current(reading: &Reading, interval: Duration, now: SystemTime) -> bool {
    !reading.limits.is_empty()
        && !reading.limits.iter().any(|limit| crate::usage_board::passed(limit, now))
        && reading.seen.is_some_and(|seen| now.duration_since(seen).unwrap_or_default() < interval)
}

fn newer(own: Reading, asked: Reading) -> Reading {
    if own.limits.is_empty() || !asked.limits.is_empty() && asked.seen > own.seen {
        asked
    } else {
        Reading { failing: asked.failing, ..own }
    }
}

pub fn gemini(config: &Path, parsed: &Parsed) -> Reading {
    let model = parsed.model.clone();
    let path = config.join("oauth_creds.json");
    online(format!("gemini {} {model:?}", path.display()), move || {
        let json = read_json(&path)?;
        if expired(&json["expiry_date"]) {
            return None;
        }
        google(json["access_token"].as_str()?, None, model.as_deref())
    })
}

pub fn pi(config: &Path, parsed: &Parsed) -> Reading {
    let provider = parsed.provider.clone();
    let known = ["anthropic", "openai-codex", "github-copilot"];
    let Some(provider) = provider.filter(|provider| known.contains(&provider.as_str())) else {
        return Reading::default();
    };
    let path = config.join("auth.json");
    online(format!("pi {} {provider}", path.display()), move || {
        let json = read_json(&path)?;
        let credential = &json[&provider];
        let copilot_sign_in = provider == "github-copilot";
        if credential["type"] != "oauth" || (!copilot_sign_in && expired(&credential["expires"])) {
            return None;
        }
        let token = credential["access"].as_str()?;
        match provider.as_str() {
            "anthropic" => anthropic(token),
            "openai-codex" => chatgpt(token, chatgpt_account(token).as_deref()),
            _ => copilot(credential["refresh"].as_str()?, credential["enterpriseUrl"].as_str()),
        }
    })
}

pub fn opencode(_: &Path, _: &Parsed) -> Reading {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let path = data.unwrap_or_else(|| crate::paths::home().join(".local/share")).join("opencode").join("auth.json");
    online(format!("opencode {}", path.display()), move || {
        let json = read_json(&path)?;
        let signed_in = |provider: &str| {
            Some(&json[provider]).filter(|credential| credential["type"] == "oauth" && !expired(&credential["expires"]))
        };
        if let Some(credential) = signed_in("anthropic") {
            return anthropic(credential["access"].as_str()?);
        }
        let credential = signed_in("openai")?;
        let token = credential["access"].as_str()?;
        let account = credential["accountId"].as_str().map(String::from).or_else(|| chatgpt_account(token));
        chatgpt(token, account.as_deref())
    })
}

fn claims(token: &str) -> Option<Value> {
    use base64::Engine;
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice(&payload).ok()
}

fn chatgpt_account(token: &str) -> Option<String> {
    claims(token)?["https://api.openai.com/auth"]["chatgpt_account_id"].as_str().map(String::from)
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn expired(milliseconds: &Value) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    milliseconds.as_u64().is_some_and(|expires| expires <= now)
}

fn claude_token(config: &Path) -> Option<String> {
    let text = keychain(config).or_else(|| std::fs::read_to_string(config.join(".credentials.json")).ok())?;
    let json: Value = serde_json::from_str(&text).ok()?;
    let oauth = &json["claudeAiOauth"];
    if expired(&oauth["expiresAt"]) {
        return None;
    }
    oauth["accessToken"].as_str().map(String::from)
}

#[cfg(target_os = "macos")]
fn keychain(config: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(config.to_string_lossy().as_bytes());
    let suffix: String = hash.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    let hashed = format!("Claude Code-credentials-{suffix}");
    let services = if config == crate::paths::expand("~/.claude") {
        vec!["Claude Code-credentials".to_string(), hashed]
    } else {
        vec![hashed]
    };
    services.iter().find_map(|service| {
        let output = Command::new("security")
            .args(["find-generic-password", "-s", service, "-w"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    })
}

#[cfg(not(target_os = "macos"))]
fn keychain(_: &Path) -> Option<String> {
    None
}

#[cfg(windows)]
pub fn hidden(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new(program);
    command.creation_flags(0x08000000);
    command
}

#[cfg(not(windows))]
pub fn hidden(program: &str) -> Command {
    Command::new(program)
}

pub fn request(url: &str, headers: &[String], body: Option<&str>) -> Option<Value> {
    let mut command = hidden("curl");
    command.args(["-sSf", "--no-location", "-m", "10", "-H", "@-"]);
    if let Some(body) = body {
        command.args(["-H", "Content-Type: application/json", "--data-binary", body]);
    }
    command.arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let text: String = headers.iter().map(|header| format!("{header}\n")).collect();
    let written = child.stdin.take().is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    let output = child.wait_with_output().ok()?;
    if !written || !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn anthropic(token: &str) -> Option<Vec<Limit>> {
    let headers = [format!("Authorization: Bearer {token}"), "anthropic-beta: oauth-2025-04-20".to_string()];
    Some(claude_limits(&request(ANTHROPIC_USAGE, &headers, None)?))
}

fn chatgpt(token: &str, account: Option<&str>) -> Option<Vec<Limit>> {
    let mut headers = vec![format!("Authorization: Bearer {token}")];
    headers.extend(account.map(|account| format!("ChatGPT-Account-Id: {account}")));
    Some(chatgpt_limits(&request(CHATGPT_USAGE, &headers, None)?, SystemTime::now()))
}

fn claude_limits(json: &Value) -> Vec<Limit> {
    [
        ("five_hour", 300, ""),
        ("seven_day", 10080, ""),
        ("seven_day_opus", 10080, "opus"),
        ("seven_day_sonnet", 10080, "sonnet"),
    ]
    .into_iter()
    .filter_map(|(key, minutes, scope)| {
        let window = &json[key];
        Some(Limit {
            minutes,
            percent: window["utilization"].as_f64()?.round() as u64,
            resets: window["resets_at"].as_str().and_then(parse_time),
            scope: scope.into(),
        })
    })
    .collect()
}

fn google(token: &str, project: Option<&str>, model: Option<&str>) -> Option<Vec<Limit>> {
    let headers = [format!("Authorization: Bearer {token}")];
    let project = match project {
        Some(project) => project.to_string(),
        None => {
            let body =
                r#"{"metadata":{"ideType":"IDE_UNSPECIFIED","platform":"PLATFORM_UNSPECIFIED","pluginType":"GEMINI"}}"#;
            let loaded = request(&format!("{CODE_ASSIST}:loadCodeAssist"), &headers, Some(body))?;
            let project = &loaded["cloudaicompanionProject"];
            project.as_str().or_else(|| project["id"].as_str())?.to_string()
        }
    };
    let body = serde_json::json!({ "project": project }).to_string();
    Some(gemini_limits(&request(&format!("{CODE_ASSIST}:retrieveUserQuota"), &headers, Some(&body))?, model))
}

fn gemini_limits(json: &Value, model: Option<&str>) -> Vec<Limit> {
    let buckets: Vec<(&Value, f64)> = json["buckets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|bucket| Some((bucket, bucket["remainingFraction"].as_f64()?)))
        .collect();
    let chosen = buckets
        .iter()
        .find(|(bucket, _)| model.is_some() && bucket["modelId"].as_str() == model)
        .or_else(|| buckets.iter().min_by(|a, b| a.1.total_cmp(&b.1)));
    chosen
        .map(|(bucket, remaining)| Limit {
            minutes: 1440,
            percent: ((1.0 - remaining) * 100.0).round().clamp(0.0, 100.0) as u64,
            resets: bucket["resetTime"].as_str().and_then(parse_time),
            scope: String::new(),
        })
        .into_iter()
        .collect()
}

fn copilot(github_token: &str, enterprise: Option<&str>) -> Option<Vec<Limit>> {
    let host = enterprise.filter(|host| !host.is_empty()).unwrap_or("github.com");
    let host = host.trim_start_matches("https://").trim_end_matches('/');
    let url = format!("https://api.{host}/copilot_internal/user");
    Some(copilot_limits(&request(&url, &[format!("Authorization: token {github_token}")], None)?))
}

fn copilot_limits(json: &Value) -> Vec<Limit> {
    let premium = &json["quota_snapshots"]["premium_interactions"];
    let Some(remaining) = premium["percent_remaining"].as_f64().filter(|_| premium["unlimited"] != true) else {
        return Vec::new();
    };
    let reset = json["quota_reset_date_utc"].as_str().or_else(|| json["quota_reset_date"].as_str());
    let resets = reset.and_then(|date| parse_time(date).or_else(|| parse_time(&format!("{date}T00:00:00Z"))));
    vec![Limit {
        minutes: 43200,
        percent: (100.0 - remaining).round().clamp(0.0, 100.0) as u64,
        resets,
        scope: String::new(),
    }]
}

fn chatgpt_limits(json: &Value, now: SystemTime) -> Vec<Limit> {
    ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| {
            let window = &json["rate_limit"][key];
            let resets = window["reset_at"]
                .as_u64()
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds))
                .or_else(|| Some(now + Duration::from_secs(window["reset_after_seconds"].as_u64()?)));
            Some(Limit {
                minutes: window["limit_window_seconds"].as_u64()? / 60,
                percent: window["used_percent"].as_f64()?.round() as u64,
                resets,
                scope: String::new(),
            })
        })
        .collect()
}

pub fn rollout(json: &Value, at: Option<SystemTime>) -> Vec<Limit> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| {
            let window = &json[key];
            let resets = window["resets_at"]
                .as_u64()
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds))
                .or_else(|| Some(at? + Duration::from_secs(window["resets_in_seconds"].as_u64()?)));
            Some(Limit {
                minutes: window["window_minutes"].as_u64()?,
                percent: window["used_percent"].as_f64()?.round() as u64,
                resets,
                scope: String::new(),
            })
        })
        .collect()
}

pub fn parse_time(text: &str) -> Option<SystemTime> {
    parse_time_precise(text)
        .map(|time| UNIX_EPOCH + Duration::from_secs(time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()))
}

pub fn parse_time_precise(text: &str) -> Option<SystemTime> {
    let number = |start: usize, end: usize| text.get(start..end)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let mut zone = text.get(19..)?;
    let mut nanos = 0;
    if let Some(fraction) = zone.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        let precision = digits.min(9);
        nanos = fraction.get(..precision)?.parse::<u32>().ok()? * 10u32.pow(9 - precision as u32);
        zone = &fraction[digits..];
    }
    let offset = match zone.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let minutes = zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?;
            if sign == '-' { -minutes * 60 } else { minutes * 60 }
        }
        _ => 0,
    };
    let seconds = days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second - offset;
    Some(UNIX_EPOCH + Duration::new(u64::try_from(seconds).ok()?, nanos))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, yoe) = (year.div_euclid(400), year.rem_euclid(400));
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> Option<SystemTime> {
        Some(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    #[test]
    fn spots_other_apis() {
        let env =
            |pairs: &[(&str, &str)]| pairs.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
        assert!(!other_api(&env(&[])));
        assert!(!other_api(&env(&[("ANTHROPIC_BASE_URL", "https://api.anthropic.com")])));
        assert!(other_api(&env(&[("ANTHROPIC_BASE_URL", "https://api.z.ai/api/anthropic")])));
        assert!(other_api(&env(&[("ANTHROPIC_AUTH_TOKEN", "x")])));
    }

    #[test]
    fn reads_chatgpt_account() {
        use base64::Engine;
        let claims = r#"{"https://api.openai.com/auth":{"chatgpt_account_id":"account-1"}}"#;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims);
        assert_eq!(chatgpt_account(&format!("header.{payload}.signature")).as_deref(), Some("account-1"));
        assert_eq!(chatgpt_account("not a token"), None);
    }

    #[test]
    fn codex_asks_once_its_own_numbers_are_old_or_reset() {
        let now = at(100000).unwrap();
        let reading = |percent, seen, resets| Reading {
            limits: vec![Limit { minutes: 300, percent, resets: at(resets), scope: String::new() }],
            seen: at(seen),
            failing: false,
        };
        let interval = Duration::from_secs(300);
        assert!(current(&reading(40, 99900, 110000), interval, now));
        assert!(!current(&reading(40, 99700, 110000), interval, now), "older than the interval");
        assert!(!current(&reading(40, 99900, 99950), interval, now), "a window has reset since");
        assert!(!current(&Reading::default(), interval, now));

        let own = reading(40, 42400, 60000);
        assert_eq!(newer(own.clone(), reading(2, 99990, 110000)), reading(2, 99990, 110000));
        assert_eq!(newer(own.clone(), reading(2, 42000, 60000)), own);
        assert_eq!(
            newer(own.clone(), Reading { failing: true, ..Default::default() }),
            Reading { failing: true, ..own }
        );
    }

    #[test]
    fn parses_times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), at(0));
        assert_eq!(parse_time("2001-09-09T01:46:40.5Z"), at(1000000000));
        assert_eq!(
            parse_time_precise("2001-09-09T01:46:40.5Z"),
            at(1000000000).map(|time| time + Duration::from_millis(500))
        );
        assert_eq!(
            parse_time_precise("2001-09-09T03:46:40.106477+02:00"),
            at(1000000000).map(|time| time + Duration::from_micros(106477))
        );
        assert_eq!(parse_time("2001-09-08T20:16:40-05:30"), at(1000000000));
        assert_eq!(parse_time("2024-02-29T00:00:00+00:00"), at(1709164800));
        assert_eq!(parse_time("soon"), None);
    }

    #[test]
    fn reads_limits() {
        let claude: Value = serde_json::from_str(
            r#"{"five_hour":{"utilization":24.4,"resets_at":"2001-09-09T01:46:40+00:00"},"seven_day":{"utilization":45.0,"resets_at":null},"seven_day_opus":null,"seven_day_sonnet":{"utilization":7.0,"resets_at":null}}"#,
        )
        .unwrap();
        let limits = claude_limits(&claude);
        assert_eq!(
            limits,
            vec![
                Limit { minutes: 300, percent: 24, resets: at(1000000000), scope: String::new() },
                Limit { minutes: 10080, percent: 45, resets: None, scope: String::new() },
                Limit { minutes: 10080, percent: 7, resets: None, scope: "sonnet".into() },
            ]
        );
        let labels: Vec<String> = limits.iter().map(Limit::label).collect();
        assert_eq!(labels, ["5h", "7d", "7d sonnet"]);
        assert_eq!((limits[0].current(), limits[1].current()), (0, 45));
        let codex: Value = serde_json::from_str(
            r#"{"primary":{"used_percent":12.5,"window_minutes":300,"resets_in_seconds":60},"secondary":{"used_percent":3.0,"window_minutes":10080,"resets_at":1000000000}}"#,
        )
        .unwrap();
        assert_eq!(
            rollout(&codex, at(100)),
            vec![
                Limit { minutes: 300, percent: 13, resets: at(160), scope: String::new() },
                Limit { minutes: 10080, percent: 3, resets: at(1000000000), scope: String::new() },
            ]
        );
        let chatgpt: Value = serde_json::from_str(
            r#"{"plan_type":"plus","rate_limit":{"allowed":true,"primary_window":{"used_percent":41,"limit_window_seconds":18000,"reset_after_seconds":30,"reset_at":null},"secondary_window":{"used_percent":9,"limit_window_seconds":604800,"reset_at":1000000000}}}"#,
        )
        .unwrap();
        let quota: Value = serde_json::from_str(
            r#"{"buckets":[{"modelId":"gemini-2.5-pro","remainingFraction":0.75,"resetTime":"2001-09-09T01:46:40Z","tokenType":"REQUESTS"},{"modelId":"gemini-2.5-flash","remainingFraction":0.5},{"modelId":"other"}]}"#,
        )
        .unwrap();
        let daily = |percent, resets| vec![Limit { minutes: 1440, percent, resets, scope: String::new() }];
        assert_eq!(gemini_limits(&quota, Some("gemini-2.5-pro")), daily(25, at(1000000000)));
        assert_eq!(gemini_limits(&quota, Some("unknown")), daily(50, None));
        assert_eq!(gemini_limits(&quota, None)[0].label(), "1d");
        assert_eq!(gemini_limits(&Value::Null, None), vec![]);
        let copilot: Value = serde_json::from_str(
            r#"{"quota_reset_date":"2001-09-09","quota_snapshots":{"chat":{"unlimited":true},"premium_interactions":{"entitlement":300,"remaining":129,"percent_remaining":43.2,"unlimited":false}}}"#,
        )
        .unwrap();
        let monthly = copilot_limits(&copilot);
        assert_eq!(monthly, vec![Limit { minutes: 43200, percent: 57, resets: at(999993600), scope: String::new() }]);
        assert_eq!(monthly[0].label(), "1mo");
        let unlimited: Value = serde_json::from_str(
            r#"{"quota_snapshots":{"premium_interactions":{"percent_remaining":100,"unlimited":true}}}"#,
        )
        .unwrap();
        assert_eq!(copilot_limits(&unlimited), vec![]);
        let limits = chatgpt_limits(&chatgpt, at(100).unwrap());
        assert_eq!(
            limits,
            vec![
                Limit { minutes: 300, percent: 41, resets: at(130), scope: String::new() },
                Limit { minutes: 10080, percent: 9, resets: at(1000000000), scope: String::new() },
            ]
        );
    }

    #[test]
    fn backs_off_after_failures() {
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        let waits = |interval| [0, 1, 2, 3, 4, 40].map(|failures| backoff(minutes(interval), failures).as_secs() / 60);
        assert_eq!(waits(5), [5, 10, 20, 40, 60, 60]);
        assert_eq!(waits(1), [1, 2, 4, 8, 16, 60]);
        assert_eq!(waits(90), [90; 6]);
        let start = Instant::now();
        let mut entry = Online::default();
        assert!(due(&entry, minutes(5), start));
        entry.checked = Some(start);
        assert!(!due(&entry, minutes(5), start + Duration::from_secs(299)));
        assert!(due(&entry, minutes(5), start + minutes(5)));
        assert!(due(&entry, minutes(1), start + minutes(1)));
        entry.failures = 2;
        assert!(!due(&entry, minutes(5), start + Duration::from_secs(1199)));
        assert!(due(&entry, minutes(5), start + minutes(20)));
        entry.running = true;
        assert!(!due(&entry, minutes(5), start + Duration::from_secs(100000)));
    }

    #[test]
    fn asking_skips_the_wait_but_not_the_shortest_one() {
        let start = Instant::now();
        let later = |seconds| start + Duration::from_secs(seconds);
        let mut entry = Online { checked: Some(start), used: Some(later(58)), failures: 3, ..Default::default() };
        assert!(!awaited(&entry, later(59)));
        entry.asked = true;
        assert!(awaited(&entry, later(59)));
        assert!(!awaited(&entry, later(70)), "nothing reads this account any more");
        assert!(!due(&entry, Duration::from_secs(300), later(59)));
        assert!(due(&entry, Duration::from_secs(300), later(60)));
        entry.running = true;
        assert!(awaited(&entry, later(70)) && !due(&entry, Duration::from_secs(300), later(70)));
    }

    #[test]
    fn one_request_at_a_time_and_failures_keep_numbers() {
        use std::sync::mpsc;
        let key = "test one at a time".to_string();
        let (release, wait) = mpsc::channel::<()>();
        let first = online(key.clone(), move || {
            wait.recv().ok();
            Some(vec![Limit { minutes: 300, percent: 7, resets: None, scope: String::new() }])
        });
        assert!(first.limits.is_empty() && first.seen.is_none());
        let second = online(key.clone(), || panic!("second request while one runs"));
        assert!(second.limits.is_empty());
        release.send(()).unwrap();
        let reading = loop {
            let reading = online(key.clone(), || None);
            if reading.seen.is_some() {
                break reading;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(reading.limits[0].percent, 7);
        assert!(!reading.failing);
        {
            let mut guard = ONLINE.lock().unwrap();
            let entry = guard.as_mut().unwrap().get_mut(&key).unwrap();
            entry.checked = None;
        }
        online(key.clone(), || None);
        let failed = loop {
            let reading = online(key.clone(), || None);
            if reading.failing {
                break reading;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(failed.limits[0].percent, 7);
        assert!(failed.seen.is_some());
    }
}
