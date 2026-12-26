use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui::Hsla;
use serde::{Deserialize, Serialize, Serializer};

use crate::theme::{ItemColor, Theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub leaf: Option<String>,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentInfo {
    pub agent: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub efforts: Vec<String>,
    pub tokens: Option<u64>,
    pub window: Option<u64>,
    pub skills: Vec<Entry>,
    pub memory: Vec<Entry>,
    pub mcp: Vec<Entry>,
    pub started: Option<SystemTime>,
    #[serde(skip)]
    pub transcript: Option<PathBuf>,
    #[serde(skip)]
    pub branch: Option<Branch>,
    pub conversation: Option<String>,
    pub compactions: usize,
    pub compacting: bool,
    pub limits: Vec<Limit>,
    pub limits_seen: Option<SystemTime>,
    pub provider: Option<String>,
    pub models: Vec<Entry>,
    pub replied: Option<SystemTime>,
    pub cache_ttl: Option<u64>,
    pub kept: Option<SystemTime>,
    pub cache_mode: Option<String>,
    pub modes: Vec<String>,
    #[serde(skip)]
    pub turn: Option<bool>,
    #[serde(skip)]
    pub turns: usize,
    #[serde(skip)]
    pub codex_background: bool,
    #[serde(skip)]
    pub codex_agents: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    #[serde(serialize_with = "lossy")]
    pub path: Option<PathBuf>,
    pub detail: String,
    pub description: String,
    pub used: bool,
}

fn lossy<S: Serializer>(path: &Option<PathBuf>, serializer: S) -> Result<S::Ok, S::Error> {
    path.as_ref().map(|path| path.to_string_lossy()).serialize(serializer)
}

pub const LIMIT_GRACE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Limit {
    pub minutes: u64,
    pub percent: u64,
    pub resets: Option<SystemTime>,
    pub scope: String,
}

impl Limit {
    pub fn label(&self) -> String {
        let window = match self.minutes {
            minutes if minutes >= 40320 => "1mo".to_string(),
            minutes if minutes >= 1440 && minutes.is_multiple_of(1440) => format!("{}d", minutes / 1440),
            minutes if minutes >= 60 && minutes.is_multiple_of(60) => format!("{}h", minutes / 60),
            minutes => format!("{minutes}m"),
        };
        if self.scope.is_empty() { window } else { format!("{window} {}", self.scope) }
    }

    pub fn current(&self) -> u64 {
        if self.resets.is_some_and(|resets| resets <= SystemTime::now()) { 0 } else { self.percent }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageState {
    Fresh,
    Stale,
    NoLimit,
    #[default]
    #[serde(other)]
    NotReported,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub command: String,
    pub color: Option<ItemColor>,
    pub state: UsageState,
    pub limits: Vec<Limit>,
    pub seen: Option<SystemTime>,
    pub limited_until: Option<SystemTime>,
    pub hint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffStat {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

pub fn tokens(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..1000000 => format!("{}k", (count + 500) / 1000),
        _ => {
            let tenths = (count + 50000) / 100000;
            if tenths.is_multiple_of(10) {
                format!("{}M", tenths / 10)
            } else {
                format!("{}.{}M", tenths / 10, tenths % 10)
            }
        }
    }
}

pub fn duration(seconds: u64) -> String {
    let (minutes, hours, days) = (seconds / 60, seconds / 3600, seconds / 86400);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{minutes}m"),
        3600..86400 => format!("{hours}h {:02}m", minutes % 60),
        _ => format!("{days}d {}h", hours % 24),
    }
}

pub fn running(started: SystemTime) -> String {
    duration(SystemTime::now().duration_since(started).unwrap_or_default().as_secs())
}

pub const HIGH_USE: u64 = 80;

pub fn level(percent: u64, theme: &Theme) -> Hsla {
    level_from(percent, HIGH_USE, theme)
}

pub fn level_from(percent: u64, high: u64, theme: &Theme) -> Hsla {
    if percent >= high {
        theme.red
    } else if percent * 8 >= high * 5 {
        theme.orange
    } else {
        theme.green
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_usage_from_the_chosen_percent() {
        let theme = crate::theme::resolve("nucli", true, &[]);
        for (percent, high, color) in [
            (49, 80, theme.green),
            (50, 80, theme.orange),
            (79, 80, theme.orange),
            (80, 80, theme.red),
            (80, 90, theme.orange),
            (100, 100, theme.red),
        ] {
            assert_eq!(level_from(percent, high, &theme), color, "{percent} of {high}");
        }
        assert_eq!(level(80, &theme), theme.red);
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(84400), "84k");
        assert_eq!(tokens(200000), "200k");
        assert_eq!(tokens(1000000), "1M");
        assert_eq!(tokens(1048576), "1M");
        assert_eq!(tokens(1500000), "1.5M");
        assert_eq!(duration(42), "42s");
        assert_eq!(duration(600), "10m");
        assert_eq!(duration(3900), "1h 05m");
        assert_eq!(duration(90000), "1d 1h");
    }

    #[test]
    fn agent_info_crosses_the_wire() {
        let info = AgentInfo {
            agent: "claude".into(),
            model: Some("opus".into()),
            skills: vec![Entry {
                name: "review".into(),
                path: Some("/a/SKILL.md".into()),
                used: true,
                ..Default::default()
            }],
            started: Some(SystemTime::UNIX_EPOCH),
            transcript: Some("/a/t.jsonl".into()),
            limits: vec![Limit { minutes: 10080, percent: 7, resets: None, scope: "sonnet".into() }],
            ..Default::default()
        };
        let back: AgentInfo = serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
        assert_eq!(back, AgentInfo { transcript: None, ..info });
        assert_eq!(back.limits[0].label(), "7d sonnet");
    }
}
