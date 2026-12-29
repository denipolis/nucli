use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use gpui::{App, BorrowAppContext, Global};
use serde::{Deserialize, Serialize};

use crate::agent_kind::AgentKind;
use crate::agents::AgentProfile;
use crate::settings;
use crate::transcript::Parsed;
use crate::usage::{Limit, Reading};
pub use nucli_core::chips::{UsageRow as Row, UsageState as State};

const LATE: Duration = Duration::from_secs(600);
const SAVE_EVERY: Duration = Duration::from_secs(60);
const CLOUD: [&str; 3] = ["anthropic", "openai-codex", "github-copilot"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub limits: Vec<Limit>,
    pub seen: Option<SystemTime>,
    pub limited_until: Option<SystemTime>,
    pub model: Option<String>,
    pub provider: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Alert {
    Close { name: String, percent: u64, window: String },
    Limited { name: String, until: SystemTime },
}

pub struct Tab {
    pub profile: String,
    pub limits: Vec<Limit>,
    pub seen: Option<SystemTime>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub limited_until: Option<SystemTime>,
}

#[derive(Default)]
pub struct Board {
    snapshots: BTreeMap<String, Snapshot>,
    failing: HashSet<String>,
    loaded: bool,
    dirty: bool,
    busy: bool,
    saved: Option<Instant>,
}

impl Global for Board {}

pub fn passed(limit: &Limit, now: SystemTime) -> bool {
    limit.resets.is_some_and(|resets| resets <= now)
}

pub fn window_name(limit: &Limit) -> String {
    let window = match limit.minutes {
        10080 => "week".to_string(),
        1440 => "day".to_string(),
        minutes if minutes >= 40320 => "month".to_string(),
        _ => Limit { scope: String::new(), ..limit.clone() }.label(),
    };
    if limit.scope.is_empty() { window } else { format!("{window} {}", limit.scope) }
}

fn hint(profile: &AgentProfile, kind: Option<AgentKind>) -> &'static str {
    match kind {
        Some(AgentKind::Claude) if crate::usage::other_api(&profile.env) => "uses another API",
        _ => "",
    }
}

pub fn row(profile: &AgentProfile, snapshot: Option<&Snapshot>, failing: bool, now: SystemTime) -> Row {
    let kind = profile.kind();
    let empty = Snapshot::default();
    let snapshot = snapshot.unwrap_or(&empty);
    let age = snapshot.seen.and_then(|seen| now.duration_since(seen).ok());
    let local =
        kind == Some(AgentKind::Pi) && snapshot.provider.as_deref().is_some_and(|provider| !CLOUD.contains(&provider));
    let state = if !snapshot.limits.is_empty() {
        if failing || age.is_none_or(|age| age > crate::usage::interval() + LATE) { State::Stale } else { State::Fresh }
    } else if local {
        State::NoLimit
    } else {
        State::NotReported
    };
    Row {
        id: profile.id.clone(),
        name: profile.name.clone(),
        kind: kind.map(|kind| kind.display_name().to_string()).unwrap_or_else(|| profile.executable.clone()),
        command: crate::agents::command_name(&profile.executable),
        color: profile.color,
        state,
        limits: snapshot.limits.clone(),
        seen: snapshot.seen,
        limited_until: snapshot.limited_until.filter(|until| *until > now),
        hint: if state == State::NotReported { hint(profile, kind).into() } else { String::new() },
    }
}

pub fn alert(rows: &[Row], active: &HashSet<String>, high: u64, now: SystemTime) -> Option<Alert> {
    let own = || rows.iter().filter(|row| active.contains(&row.id));
    if let Some(row) = own().filter(|row| row.limited_until.is_some()).min_by_key(|row| row.limited_until) {
        return Some(Alert::Limited { name: row.name.clone(), until: row.limited_until? });
    }
    let mut closest: Option<Alert> = None;
    for row in own().filter(|row| row.state == State::Fresh) {
        for limit in row.limits.iter().filter(|limit| !passed(limit, now) && limit.percent >= high) {
            let higher = match &closest {
                Some(Alert::Close { percent, .. }) => limit.percent > *percent,
                _ => true,
            };
            if higher {
                closest =
                    Some(Alert::Close { name: row.name.clone(), percent: limit.percent, window: window_name(limit) });
            }
        }
    }
    closest
}

pub fn same_account(one: &Row, other: &Row) -> bool {
    let near = |one: SystemTime, other: SystemTime| {
        one.duration_since(other).unwrap_or_else(|error| error.duration()) < Duration::from_secs(120)
    };
    one.command == other.command
        && one.limits.iter().any(|limit| {
            let same = |known: &&Limit| known.minutes == limit.minutes && known.scope == limit.scope;
            other
                .limits
                .iter()
                .filter(same)
                .any(|known| limit.resets.zip(known.resets).is_some_and(|(a, b)| near(a, b)))
        })
}

pub fn text(rows: &[Row], now: SystemTime) -> String {
    let mut lines = Vec::new();
    for row in rows {
        lines.push(format!("{} ({})", row.name, row.kind));
        match row.state {
            State::NoLimit => lines.push("  no limit".to_string()),
            State::NotReported => lines.push("  not reported".to_string()),
            _ => {
                for limit in &row.limits {
                    if passed(limit, now) {
                        lines.push(format!("  {} reset passed", limit.label()));
                    } else {
                        lines.push(format!("  {} {}%", limit.label(), limit.percent));
                    }
                }
            }
        }
    }
    lines.join("\n")
}

pub fn path() -> PathBuf {
    crate::paths::data_dir().join("usage.json")
}

pub fn load_from(path: &Path) -> BTreeMap<String, Snapshot> {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

pub fn save_to(path: &Path, snapshots: &BTreeMap<String, Snapshot>) {
    let Ok(text) = serde_json::to_string_pretty(snapshots) else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("json.tmp");
    if std::fs::write(&temporary, text).is_ok() {
        let _ = std::fs::rename(&temporary, path);
    }
}

type Fetch<'a> = &'a dyn Fn(&AgentProfile, &Snapshot) -> Option<Reading>;

impl Board {
    pub fn rows(&self, profiles: &[AgentProfile], now: SystemTime) -> Vec<Row> {
        profiles
            .iter()
            .filter(|profile| profile.is_launchable())
            .map(|profile| row(profile, self.snapshots.get(&profile.id), self.failing.contains(&profile.id), now))
            .collect()
    }

    pub fn apply(&mut self, profiles: &[AgentProfile], tabs: &[Tab], fetch: Fetch) -> bool {
        let mut changed = false;
        let mut asked: HashSet<(String, PathBuf)> = HashSet::new();
        for profile in profiles.iter().filter(|profile| profile.is_launchable()) {
            let Some(kind) = profile.kind().filter(|kind| kind.agent().limits.is_some()) else { continue };
            let own: Vec<&Tab> = tabs.iter().filter(|tab| tab.profile == profile.id).collect();
            let before = self.snapshots.get(&profile.id).cloned();
            let mut snapshot = before.clone().unwrap_or_default();
            if let Some(tab) = own.iter().find(|tab| tab.model.is_some() || tab.provider.is_some()) {
                snapshot.model = tab.model.clone().or(snapshot.model);
                snapshot.provider = tab.provider.clone().or(snapshot.provider);
            }
            if !own.is_empty() {
                snapshot.limited_until = own.iter().filter_map(|tab| tab.limited_until).max();
            }
            let from_tab = own.iter().filter(|tab| !tab.limits.is_empty()).max_by_key(|tab| tab.seen);
            if let Some(tab) = from_tab {
                if tab.seen >= snapshot.seen {
                    changed |= snapshot.limits != tab.limits;
                    snapshot.limits = tab.limits.clone();
                    snapshot.seen = tab.seen;
                }
                changed |= self.failing.remove(&profile.id);
            } else if !(kind == AgentKind::Claude && crate::usage::other_api(&profile.env)) {
                let key = (profile.id.clone(), profile.data_dir().unwrap_or_default());
                if asked.insert(key)
                    && let Some(reading) = fetch(profile, &snapshot)
                {
                    changed |= if reading.failing {
                        self.failing.insert(profile.id.clone())
                    } else {
                        self.failing.remove(&profile.id)
                    };
                    if !reading.limits.is_empty() && reading.seen > snapshot.seen {
                        snapshot.limits = reading.limits;
                        snapshot.seen = reading.seen;
                        changed = true;
                    }
                }
            }
            changed |= before.as_ref().is_some_and(|before| before.limited_until != snapshot.limited_until);
            if before.as_ref() != Some(&snapshot) && (before.is_some() || snapshot != Snapshot::default()) {
                self.snapshots.insert(profile.id.clone(), snapshot);
                self.dirty = true;
            }
        }
        changed
    }
}

pub fn tabs<'a>(sessions: impl Iterator<Item = &'a crate::session::Session>) -> Vec<Tab> {
    sessions
        .filter(|session| session.exit.is_none() && session.remote.is_none())
        .filter_map(|session| {
            let profile = session.profile.clone()?;
            let info = session.agent_info.as_ref();
            Some(Tab {
                profile,
                limits: info.map(|info| info.limits.clone()).unwrap_or_default(),
                seen: info.and_then(|info| info.limits_seen),
                model: info.and_then(|info| info.model.clone()),
                provider: info.and_then(|info| info.provider.clone()),
                limited_until: session.limited_until(),
            })
        })
        .collect()
}

fn fetch_idle(profile: &AgentProfile, snapshot: &Snapshot) -> Option<Reading> {
    let limits = profile.kind()?.agent().limits?;
    let parsed = Parsed { model: snapshot.model.clone(), provider: snapshot.provider.clone(), ..Default::default() };
    Some(limits(&profile.data_dir()?, &parsed))
}

pub fn refresh(tabs: Vec<Tab>, cx: &mut App) -> bool {
    if !settings::get(cx).usage_limits {
        return false;
    }
    crate::usage::set_interval(settings::get(cx).limits.refresh());
    if !cx.has_global::<Board>() {
        cx.set_global(Board::default());
    }
    let profiles: Vec<AgentProfile> =
        settings::get(cx).offered().filter(|profile| profile.reports_usage()).cloned().collect();
    let (changed, save) = cx.update_global::<Board, _>(|board, _| {
        if !board.loaded {
            board.snapshots = load_from(&path());
            board.loaded = true;
        }
        let mut changed = board.apply(&profiles, &tabs, &fetch_idle);
        let busy = crate::usage::busy();
        changed |= std::mem::replace(&mut board.busy, busy) != busy;
        let due = board.saved.is_none_or(|saved| saved.elapsed() >= SAVE_EVERY);
        if board.dirty && due {
            board.dirty = false;
            board.saved = Some(Instant::now());
            return (changed, Some(board.snapshots.clone()));
        }
        (changed, None)
    });
    if let Some(snapshots) = save {
        cx.background_executor().spawn(async move { save_to(&path(), &snapshots) }).detach();
    }
    changed
}

pub fn board(cx: &App) -> Option<&Board> {
    cx.try_global::<Board>()
}

pub fn rows(cx: &App) -> Vec<Row> {
    if !settings::get(cx).usage_limits {
        return Vec::new();
    }
    let profiles: Vec<_> = settings::get(cx).offered().filter(|profile| profile.reports_usage()).cloned().collect();
    board(cx).map(|board| board.rows(&profiles, SystemTime::now())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nucli_core::chips::HIGH_USE;
    use std::cell::Cell;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn profile(name: &str, executable: &str) -> AgentProfile {
        AgentProfile {
            id: name.into(),
            name: name.into(),
            executable: executable.into(),
            config_dir: format!("/fake/{name}"),
            ..Default::default()
        }
    }

    fn limit(minutes: u64, percent: u64, resets: Option<SystemTime>) -> Limit {
        Limit { minutes, percent, resets, scope: String::new() }
    }

    fn tab(profile: &str, limits: Vec<Limit>) -> Tab {
        Tab { profile: profile.into(), limits, seen: Some(at(10000)), model: None, provider: None, limited_until: None }
    }

    fn nothing(_: &AgentProfile, _: &Snapshot) -> Option<Reading> {
        None
    }

    fn active(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn only_active_profiles_color_the_icon() {
        let now = at(10000);
        let profiles = [profile("a", "claude"), profile("b", "claude"), profile("c", "claude")];
        let mut board = Board::default();
        let tabs = [
            tab("a", vec![limit(300, 34, Some(at(20000))), limit(10080, 79, Some(at(90000)))]),
            tab("b", vec![limit(300, 95, Some(at(20000)))]),
            tab("c", vec![limit(10080, 90, Some(at(90000)))]),
        ];
        board.apply(&profiles, &tabs, &nothing);
        let rows = board.rows(&profiles, now);
        assert_eq!(alert(&rows, &active(&["a"]), HIGH_USE, now), None);
        assert_eq!(alert(&rows, &active(&[]), HIGH_USE, now), None);
        assert_eq!(
            alert(&rows, &active(&["a", "b", "c"]), HIGH_USE, now),
            Some(Alert::Close { name: "b".into(), percent: 95, window: "5h".into() })
        );
        assert_eq!(
            alert(&rows, &active(&["a", "c"]), HIGH_USE, now),
            Some(Alert::Close { name: "c".into(), percent: 90, window: "week".into() })
        );
        assert_eq!(alert(&rows, &active(&["other"]), HIGH_USE, now), None);
    }

    #[test]
    fn the_same_account_on_two_computers_is_told_by_its_resets() {
        let row = |command: &str, limits: Vec<Limit>| Row { command: command.into(), limits, ..Default::default() };
        let here = row("claude", vec![limit(300, 34, Some(at(20000))), limit(10080, 79, Some(at(90000)))]);
        assert!(same_account(&here, &row("claude", vec![limit(300, 36, Some(at(20030)))])));
        assert!(!same_account(&here, &row("claude", vec![limit(300, 34, Some(at(25000)))])));
        assert!(!same_account(&here, &row("codex", vec![limit(300, 34, Some(at(20000)))])));
        assert!(!same_account(&here, &row("claude", vec![limit(300, 34, None)])));
    }

    #[test]
    fn stale_numbers_do_not_color_the_icon() {
        let now = at(10000);
        let profiles = [profile("a", "claude")];
        let mut board = Board::default();
        board.apply(&profiles, &[tab("a", vec![limit(300, 95, None)])], &nothing);
        board.snapshots.get_mut("a").unwrap().seen = Some(at(1000));
        let rows = board.rows(&profiles, now);
        assert_eq!(rows[0].state, State::Stale);
        assert_eq!(alert(&rows, &active(&["a"]), HIGH_USE, now), None);
    }

    #[test]
    fn passed_windows_do_not_count() {
        let now = at(10000);
        let profiles = [profile("a", "claude")];
        let mut board = Board::default();
        board.apply(&profiles, &[tab("a", vec![limit(300, 99, Some(at(9000))), limit(10080, 40, None)])], &nothing);
        let rows = board.rows(&profiles, now);
        assert_eq!(alert(&rows, &active(&["a"]), HIGH_USE, now), None);
        assert!(passed(&rows[0].limits[0], now));
        assert!(text(&rows, now).contains("5h reset passed"));
        assert!(!text(&rows, now).contains("5h 0%"));
    }

    #[test]
    fn limited_wins_and_ends() {
        let now = at(10000);
        let profiles = [profile("a", "claude"), profile("b", "codex")];
        let mut board = Board::default();
        let mut limited = tab("b", vec![limit(300, 100, Some(at(11000)))]);
        limited.limited_until = Some(at(11000));
        board.apply(&profiles, &[tab("a", vec![limit(300, 99, None)]), limited], &nothing);
        let rows = board.rows(&profiles, now);
        assert_eq!(
            alert(&rows, &active(&["a", "b"]), HIGH_USE, now),
            Some(Alert::Limited { name: "b".into(), until: at(11000) })
        );
        assert_eq!(
            alert(&rows, &active(&["a"]), HIGH_USE, now),
            Some(Alert::Close { name: "a".into(), percent: 99, window: "5h".into() })
        );
        let later = at(11001);
        let rows = board.rows(&profiles, later);
        assert_eq!(rows[1].limited_until, None);
        board.apply(&profiles, &[], &nothing);
        assert_eq!(board.snapshots["b"].limited_until, Some(at(11000)));
        board.apply(&profiles, &[tab("b", vec![limit(300, 10, None)])], &nothing);
        assert_eq!(board.snapshots["b"].limited_until, None);
    }

    #[test]
    fn states_without_numbers() {
        let now = at(10000);
        let profiles =
            [profile("local", "pi"), profile("cloud", "pi"), profile("none", "aider"), profile("cx", "codex")];
        let mut board = Board::default();
        let mut local = tab("local", vec![]);
        local.provider = Some("ollama".into());
        let mut cloud = tab("cloud", vec![]);
        cloud.provider = Some("anthropic".into());
        board.apply(&profiles, &[local, cloud], &nothing);
        let rows = board.rows(&profiles, now);
        assert_eq!(rows[0].state, State::NoLimit);
        assert_eq!(rows[1].state, State::NotReported);
        assert_eq!(rows[2].state, State::NotReported);
        assert_eq!((rows[3].state, rows[3].hint.as_str()), (State::NotReported, ""));
        assert_eq!((rows[3].command.as_str(), rows[3].color), ("codex", None));
        assert_eq!(alert(&rows, &active(&["local", "cloud", "none", "cx"]), HIGH_USE, now), None);
    }

    #[test]
    fn idle_profiles_fetch() {
        let now = at(100000);
        let profiles = [profile("a", "claude"), profile("cx", "codex"), profile("g", "agy")];
        let asked = Cell::new(0);
        let fetch = |_: &AgentProfile, _: &Snapshot| {
            asked.set(asked.get() + 1);
            Some(Reading { limits: vec![limit(300, 2, Some(at(110000)))], seen: Some(at(99900)), failing: false })
        };
        let mut board = Board::default();
        board.apply(&profiles, &[tab("cx", vec![limit(300, 40, Some(at(20000)))])], &nothing);
        let before = board.rows(&profiles, now);
        assert_eq!(before[1].state, State::Stale);
        assert!(passed(&before[1].limits[0], now));
        board.apply(&profiles, &[], &fetch);
        assert_eq!(asked.get(), 3);
        let rows = board.rows(&profiles, now);
        assert!(rows.iter().all(|row| row.state == State::Fresh && row.limits[0].percent == 2));
    }

    #[test]
    fn the_newest_tab_counts() {
        let mut board = Board::default();
        let mut idle = tab("cx", vec![limit(300, 40, None)]);
        idle.seen = Some(at(5000));
        board.apply(&[profile("cx", "codex")], &[idle, tab("cx", vec![limit(300, 55, None)])], &nothing);
        assert_eq!(board.snapshots["cx"].limits[0].percent, 55);
    }

    #[test]
    fn failed_fetch_keeps_numbers_stale() {
        let now = at(10000);
        let profiles = [profile("a", "claude")];
        let mut board = Board::default();
        board.snapshots.insert(
            "a".into(),
            Snapshot { limits: vec![limit(10080, 20, None)], seen: Some(at(9990)), ..Default::default() },
        );
        let failing = |_: &AgentProfile, _: &Snapshot| Some(Reading { failing: true, ..Default::default() });
        board.apply(&profiles, &[], &failing);
        let rows = board.rows(&profiles, now);
        assert_eq!(rows[0].state, State::Stale);
        assert_eq!(rows[0].limits.len(), 1);
        let ok = |_: &AgentProfile, _: &Snapshot| {
            Some(Reading { limits: vec![limit(10080, 25, None)], seen: Some(at(10001)), failing: false })
        };
        board.apply(&profiles, &[], &ok);
        assert_eq!(board.rows(&profiles, at(10002))[0].state, State::Fresh);
        assert_eq!(board.snapshots["a"].limits[0].percent, 25);
    }

    #[test]
    fn other_api_profiles_are_not_asked() {
        let mut other = profile("a", "claude");
        other.env.insert("ANTHROPIC_BASE_URL".into(), "https://proxy.example".into());
        let fetch = |_: &AgentProfile, _: &Snapshot| -> Option<Reading> { panic!("asked") };
        let mut board = Board::default();
        board.apply(&[other.clone()], &[], &fetch);
        let rows = board.rows(&[other], at(10));
        assert_eq!((rows[0].state, rows[0].hint.as_str()), (State::NotReported, "uses another API"));
    }

    #[test]
    fn saved_file_has_numbers_only() {
        let folder = std::env::temp_dir().join(format!("nucli-usage-test-{}", std::process::id()));
        let file = folder.join("usage.json");
        let mut board = Board::default();
        let mut tabbed = tab("a", vec![limit(300, 34, Some(at(20000)))]);
        tabbed.model = Some("fake-model".into());
        tabbed.provider = Some("fake-provider".into());
        board.apply(&[profile("a", "claude")], &[tabbed], &nothing);
        save_to(&file, &board.snapshots);
        let text = std::fs::read_to_string(&file).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut keys: Vec<&String> = json["a"].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["limited_until", "limits", "model", "provider", "seen"]);
        let mut limit_keys: Vec<&String> = json["a"]["limits"][0].as_object().unwrap().keys().collect();
        limit_keys.sort();
        assert_eq!(limit_keys, ["minutes", "percent", "resets", "scope"]);
        assert_eq!(load_from(&file), board.snapshots);
        let _ = std::fs::remove_dir_all(&folder);
        assert!(load_from(&file).is_empty());
    }

    #[test]
    fn names_windows() {
        assert_eq!(window_name(&limit(10080, 1, None)), "week");
        assert_eq!(window_name(&limit(300, 1, None)), "5h");
        assert_eq!(window_name(&limit(1440, 1, None)), "day");
        assert_eq!(window_name(&limit(43200, 1, None)), "month");
        assert_eq!(window_name(&Limit { scope: "opus".into(), ..limit(10080, 1, None) }), "week opus");
    }

    #[test]
    fn tab_numbers_keep_the_time_the_agent_read_them() {
        let now = at(10000);
        let profiles = [profile("cx", "codex")];
        let mut board = Board::default();
        let mut old = tab("cx", vec![limit(300, 30, None)]);
        old.seen = Some(at(5000));
        assert!(board.apply(&profiles, &[old], &nothing));
        assert_eq!(board.snapshots["cx"].seen, Some(at(5000)));
        assert_eq!(board.rows(&profiles, now)[0].state, State::Stale);
        let mut unknown = tab("cx", vec![limit(300, 31, None)]);
        unknown.seen = None;
        board.apply(&profiles, &[unknown], &nothing);
        assert_eq!(board.snapshots["cx"].limits[0].percent, 30);
        let mut newer = tab("cx", vec![limit(300, 32, None)]);
        newer.seen = Some(at(9950));
        assert!(board.apply(&profiles, &[newer], &nothing));
        assert_eq!(board.rows(&profiles, now)[0].state, State::Fresh);
        let mut same = tab("cx", vec![limit(300, 32, None)]);
        same.seen = Some(at(9960));
        assert!(!board.apply(&profiles, &[same], &nothing));
        let mut none = Board::default();
        let mut blank = tab("cx", vec![limit(300, 5, None)]);
        blank.seen = None;
        none.apply(&profiles, &[blank], &nothing);
        assert_eq!(none.rows(&profiles, now)[0].state, State::Stale);
    }
}
