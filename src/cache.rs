use std::time::SystemTime;

use nucli_core::chips::{duration, tokens};

use crate::agent_info::AgentInfo;

const HOUR: u64 = 3600;

#[derive(Debug, PartialEq)]
pub struct Expired {
    pub ago: u64,
    pub ttl: u64,
    pub tokens: u64,
}

impl Expired {
    pub fn worth_asking(&self, told: bool) -> bool {
        self.ago + self.ttl > HOUR || !told && self.tokens >= crate::nucleus::handoff::LARGE
    }
}

pub fn expired(info: &AgentInfo, now: SystemTime) -> Option<Expired> {
    let used = info.tokens.filter(|used| *used > 0)?;
    let ttl = info.cache_ttl.unwrap_or(HOUR);
    let ago = now
        .duration_since(info.replied?.max(info.kept.unwrap_or(SystemTime::UNIX_EPOCH)))
        .ok()?
        .as_secs()
        .checked_sub(ttl)
        .filter(|ago| *ago > 0)?;
    Some(Expired { ago, ttl, tokens: used })
}

pub fn warning(expired: &Expired) -> (String, String) {
    let cost =
        format!("This message will be expensive: all {} tokens are read without the cache.", tokens(expired.tokens));
    let short = match expired.ttl < HOUR {
        true => format!(
            " The cache of this chat lasts {}. Nucli asks again only after a pause of an hour.",
            duration(expired.ttl)
        ),
        false => String::new(),
    };
    (format!("Cache expired {} ago", duration(expired.ago)), cost + &short)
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
        assert_eq!(late, Expired { ago: 3600, ttl: 3600, tokens: 100000 });
        assert!(late.worth_asking(true));
        assert_eq!(
            warning(&late),
            (
                "Cache expired 1h 00m ago".to_string(),
                "This message will be expensive: all 100k tokens are read without the cache.".to_string()
            )
        );
    }

    #[test]
    fn asks_once_within_an_hour_for_a_large_chat_with_a_short_cache() {
        let replied = SystemTime::UNIX_EPOCH + Duration::from_secs(1000000);
        let after = |seconds: u64, tokens: u64| {
            let info =
                AgentInfo { tokens: Some(tokens), replied: Some(replied), cache_ttl: Some(300), ..Default::default() };
            expired(&info, replied + Duration::from_secs(seconds))
        };
        assert_eq!(after(290, 200000), None);
        let kept = AgentInfo {
            tokens: Some(200000),
            replied: Some(replied),
            kept: Some(replied + Duration::from_secs(1080)),
            cache_ttl: Some(300),
            ..Default::default()
        };
        assert_eq!(expired(&kept, replied + Duration::from_secs(1370)), None);
        assert_eq!(expired(&kept, replied + Duration::from_secs(1440)).map(|late| late.ago), Some(60));
        let small = after(360, 60000).unwrap();
        assert_eq!(small, Expired { ago: 60, ttl: 300, tokens: 60000 });
        assert!(!small.worth_asking(false));
        let large = after(360, 200000).unwrap();
        assert!(large.worth_asking(false) && !large.worth_asking(true));
        assert!(after(3700, 60000).unwrap().worth_asking(true));
        let (title, detail) = warning(&large);
        assert_eq!(title, "Cache expired 1m ago");
        assert!(detail.ends_with("The cache of this chat lasts 5m. Nucli asks again only after a pause of an hour."));
    }
}
