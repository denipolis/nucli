use std::time::SystemTime;

use nucli_core::chips::{duration, tokens};

use crate::agent_info::AgentInfo;

const DEFAULT_TTL: u64 = 3600;
const SHORT_TTL: u64 = 300;
const HAIKU_LONG_PROMPT: u64 = 100000;

const PRICES: &[(&str, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 0.025),
    ("claude-mythos-5-2", 8.0, 0.025),
    ("claude-fable-5-1", 10.0, 0.025),
    ("claude-mythos-5-1", 10.0, 0.025),
    ("claude-fable-5", 10.0, 0.1),
    ("claude-mythos-5", 10.0, 0.1),
    ("claude-opus-5-5", 4.0, 0.05),
    ("claude-opus-5", 5.0, 0.1),
    ("claude-opus-4-1", 15.0, 0.1),
    ("claude-opus-4-5", 5.0, 0.1),
    ("claude-opus-4-6", 5.0, 0.1),
    ("claude-opus-4-7", 5.0, 0.1),
    ("claude-opus-4-8", 5.0, 0.1),
    ("claude-opus-4", 15.0, 0.1),
    ("claude-sonnet-5-5", 2.0, 0.05),
    ("claude-sonnet-5", 2.0, 0.1),
    ("claude-sonnet-4", 3.0, 0.1),
    ("claude-haiku-5-5", 0.1, 0.1),
    ("claude-haiku-4-5", 1.0, 0.1),
];

#[derive(Debug, PartialEq)]
pub struct Expired {
    pub ago: u64,
    pub tokens: u64,
    pub cost: Option<(f64, f64)>,
}

pub fn expired(info: &AgentInfo, now: SystemTime) -> Option<Expired> {
    let used = info.tokens.filter(|used| *used > 0)?;
    let ago = now.duration_since(info.replied?).ok()?.as_secs();
    let ttl = info.cache_ttl.unwrap_or(DEFAULT_TTL);
    (ago > ttl).then(|| Expired {
        ago,
        tokens: used,
        cost: info.model.as_deref().and_then(|model| cost(model, used, ttl)),
    })
}

fn cost(model: &str, used: u64, ttl: u64) -> Option<(f64, f64)> {
    let (_, input, hit) = PRICES.iter().find(|(id, _, _)| model.starts_with(id))?;
    let input = if model.starts_with("claude-haiku-5-5") && used > HAIKU_LONG_PROMPT { 0.5 } else { *input };
    let write = if ttl > SHORT_TTL { 2.0 } else { 1.25 };
    let millions = used as f64 / 1000000.0;
    Some((millions * input * write, millions * input * hit))
}

pub fn warning(expired: &Expired) -> String {
    let cost = expired.cost.map(|(full, cached)| format!(" · ~${full:.2}, cached ~${cached:.2}")).unwrap_or_default();
    format!("cache expired {} ago · resends {} tokens{cost}", duration(expired.ago), tokens(expired.tokens))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn warns_once_the_cache_expired() {
        let replied = SystemTime::UNIX_EPOCH + Duration::from_secs(1000000);
        let info = AgentInfo {
            model: Some("claude-opus-5-5".into()),
            tokens: Some(100000),
            replied: Some(replied),
            cache_ttl: Some(3600),
            ..Default::default()
        };
        assert_eq!(expired(&info, replied + Duration::from_secs(3000)), None);
        let late = expired(&info, replied + Duration::from_secs(7200)).unwrap();
        assert_eq!((late.ago, late.tokens), (7200, 100000));
        let (full, cached) = late.cost.unwrap();
        assert!((full - 0.8).abs() < 1e-9 && (cached - 0.02).abs() < 1e-9);
        assert_eq!(cost("claude-opus-4-1-20250805", 1000000, 300), Some((18.75, 1.5)));
        assert_eq!(cost("claude-opus-4-8", 1000000, 300).map(|(full, _)| full), Some(6.25));
        assert_eq!(cost("claude-haiku-5-5", 200000, 3600).map(|(full, _)| full), Some(0.2));
        assert_eq!(cost("gpt-5", 1000, 300), None);
        let short = AgentInfo { cache_ttl: Some(300), ..info };
        assert!(expired(&short, replied + Duration::from_secs(600)).is_some());
        assert_eq!(warning(&late), "cache expired 2h 00m ago · resends 100k tokens · ~$0.80, cached ~$0.02");
    }
}
