use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

const LIMIT: usize = 500;
const QUERIES: usize = 5;
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Pick {
    pub count: u32,
    pub last: u64,
    pub queries: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(transparent)]
pub struct Picks(BTreeMap<String, Pick>);

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs())
}

fn frecency(pick: &Pick, now: u64) -> i32 {
    let age = now.saturating_sub(pick.last);
    let recency = if age < HOUR {
        40
    } else if age < DAY {
        30
    } else if age < 7 * DAY {
        18
    } else if age < 30 * DAY {
        8
    } else {
        2
    };
    recency + pick.count.min(30) as i32
}

impl Picks {
    pub fn record(&mut self, key: &str, query: &str, now: u64) {
        let pick = self.0.entry(key.to_string()).or_default();
        pick.count = pick.count.saturating_add(1);
        pick.last = now;
        let query = query.trim().to_lowercase();
        if !query.is_empty() {
            pick.queries.retain(|known| *known != query);
            pick.queries.insert(0, query);
            pick.queries.truncate(QUERIES);
        }
        while self.0.len() > LIMIT {
            let Some(stale) = self
                .0
                .iter()
                .filter(|(known, _)| known.as_str() != key)
                .min_by_key(|(_, pick)| (frecency(pick, now), pick.last))
                .map(|(known, _)| known.clone())
            else {
                break;
            };
            self.0.remove(&stale);
        }
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        if let Some(pick) = self.0.remove(from) {
            self.0.insert(to.into(), pick);
        }
    }

    pub fn boost(&self, key: &str, now: u64) -> i32 {
        self.0.get(key).map_or(0, |pick| frecency(pick, now))
    }

    pub fn learned(&self, key: &str, lower: &str) -> bool {
        !lower.is_empty() && self.0.get(key).is_some_and(|pick| pick.queries.iter().any(|query| query == lower))
    }

    pub fn recent(&self, now: u64) -> Vec<&str> {
        let mut keys: Vec<(&String, &Pick)> = self.0.iter().collect();
        keys.sort_by_key(|(_, pick)| (std::cmp::Reverse(frecency(pick, now)), std::cmp::Reverse(pick.last)));
        keys.into_iter().map(|(key, _)| key.as_str()).collect()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1000000000;

    #[test]
    fn recent_and_frequent_rank_first() {
        let mut picks = Picks::default();
        picks.record("command:old", "", NOW - 40 * DAY);
        for _ in 0..5 {
            picks.record("command:often", "", NOW - 3 * DAY);
        }
        picks.record("command:once", "", NOW - 3 * DAY);
        picks.record("command:now", "", NOW - 60);
        assert_eq!(picks.recent(NOW), vec!["command:now", "command:often", "command:once", "command:old"]);
        assert!(picks.boost("command:often", NOW) > picks.boost("command:once", NOW));
        assert_eq!(picks.boost("command:never", NOW), 0);
    }

    #[test]
    fn learns_queries() {
        let mut picks = Picks::default();
        picks.record("command:toggle_chat", " Term  ", NOW);
        assert!(picks.learned("command:toggle_chat", "term"));
        assert!(!picks.learned("command:toggle_chat", "ter"));
        assert!(!picks.learned("command:toggle_chat", ""));
        for query in ["a", "b", "c", "d", "e", "f"] {
            picks.record("command:toggle_chat", query, NOW);
        }
        assert!(!picks.learned("command:toggle_chat", "term"));
        assert!(picks.learned("command:toggle_chat", "f"));
    }

    #[test]
    fn keeps_a_bounded_history() {
        let mut picks = Picks::default();
        for index in 0..LIMIT as u64 + 10 {
            picks.record(&format!("file:{index}"), "", NOW - DAY * 40 + index);
        }
        assert_eq!(picks.0.len(), LIMIT);
        assert!(!picks.contains("file:0"));
        assert!(picks.contains(&format!("file:{}", LIMIT + 9)));
        let json = serde_json::to_string(&picks).unwrap();
        assert_eq!(serde_json::from_str::<Picks>(&json).unwrap(), picks);
    }
}
