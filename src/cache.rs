use std::time::SystemTime;

use nucli_core::chips::{duration, tokens};

use crate::agent_info::AgentInfo;

const DEFAULT_TTL: u64 = 3600;

#[derive(Debug, PartialEq)]
pub struct Expired {
    pub ago: u64,
    pub tokens: u64,
}

pub fn expired(info: &AgentInfo, now: SystemTime) -> Option<Expired> {
    let used = info.tokens.filter(|used| *used > 0)?;
    let ago = now.duration_since(info.replied?).ok()?.as_secs();
    let ttl = info.cache_ttl.unwrap_or(DEFAULT_TTL);
    (ago > ttl).then_some(Expired { ago, tokens: used })
}

pub fn warning(expired: &Expired) -> (String, String) {
    (
        format!("Cache expired {} ago", duration(expired.ago)),
        format!("This message will be expensive: all {} tokens are read without the cache.", tokens(expired.tokens)),
    )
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
        assert_eq!(late, Expired { ago: 7200, tokens: 100000 });
        let short = AgentInfo { cache_ttl: Some(300), ..info };
        assert!(expired(&short, replied + Duration::from_secs(600)).is_some());
        assert_eq!(
            warning(&late),
            (
                "Cache expired 2h 00m ago".to_string(),
                "This message will be expensive: all 100k tokens are read without the cache.".to_string()
            )
        );
    }
}
