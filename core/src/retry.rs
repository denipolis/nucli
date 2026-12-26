use crate::strip;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retry {
    pub text: String,
    pub short: String,
}

const CAUSES: [(&str, &[&str]); 5] = [
    ("sign-in failed", &["401", "403", "authenticat", "bearer token", "api key", "credential", "sign in", "log in"]),
    ("too many requests", &["429", "too many requests", "rate limit"]),
    ("overloaded", &["529", "503", "overloaded", "high demand", "at capacity"]),
    ("server error", &["500", "502", "504", "server error", "bad gateway"]),
    (
        "no connection",
        &[
            "reach",
            "connect",
            "network",
            "internet",
            "dns",
            "fetch failed",
            "timed out",
            "timeout",
            "econn",
            "enotfound",
        ],
    ),
];

pub fn read(lines: &[String], error: Option<&str>) -> Option<Retry> {
    let line = strip::activity(lines).filter(|line| strip::retrying(line));
    let reason = strip::reason(lines).filter(|_| line.is_some());
    let text = match &line {
        Some(line) => [Some(line.as_str()), reason].into_iter().flatten().collect::<Vec<_>>().join(" · "),
        None => error.filter(|_| strip::pi_failed(lines)).map(|_| "Retrying…".to_string())?,
    };
    let cause = cause(&text.replace("econnecting", "")).or_else(|| cause(error?));
    let tries = text.split([' ', '(', ')', '…']).find_map(strip::tries);
    let short = ["retrying"].into_iter().chain(tries).collect::<Vec<_>>().join(" ");
    let text = if line.is_some() { text } else { cause.map_or(text, |cause| format!("Retrying… · {cause}")) };
    Some(Retry { text, short: cause.map_or(short.clone(), |cause| format!("{short}: {cause}")) })
}

fn cause(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    CAUSES.iter().find(|(_, words)| words.iter().any(|word| text.contains(word))).map(|(cause, _)| *cause)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "────────────────────────────────────────";

    fn claude(line: &str) -> Vec<String> {
        format!("❯ water the beds\n\n{line}\n\n{RULE}\n❯ \n{RULE}\n  ⏵⏵ auto mode on · esc to interrupt")
            .lines()
            .map(String::from)
            .collect()
    }

    fn short(lines: &[String]) -> Option<String> {
        read(lines, None).map(|retry| retry.short)
    }

    #[test]
    fn stays_a_retry_while_the_attempt_runs() {
        let offline = "Can't reach the API server — check your internet or DNS (ENOTFOUND)";
        for state in ["retrying in 29s", "retrying in 1m 5s", "retrying…"] {
            let text = format!("{offline} · {state} · attempt 8/10");
            let retry = read(&claude(&format!("✻ {text}")), None).unwrap();
            assert_eq!((retry.text, retry.short.as_str()), (text, "retrying 8/10: no connection"));
        }
        for (line, expected) in [
            ("✻ API error · retrying… · attempt 1/10", "retrying 1/10"),
            ("✶ 500 Internal server error · retrying… · attempt 3/10", "retrying 3/10: server error"),
            ("* 529 Overloaded · retrying in 3s · attempt 3/10", "retrying 3/10: overloaded"),
            ("· 429 Too many requests · retrying… · attempt 6/10", "retrying 6/10: too many requests"),
            ("✻ 401 Invalid bearer token · retrying in 5s · attempt 6/10", "retrying 6/10: sign-in failed"),
            ("✻ Waiting for API response · will retry in 4m 15s · check your network", "retrying: no connection"),
            ("✻ Waiting for API response · retrying once, waiting up to 2m", "retrying"),
            (
                "✻ Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED) · retrying… · attempt 5/10",
                "retrying 5/10: no connection",
            ),
        ] {
            assert_eq!(short(&claude(line)).as_deref(), Some(expected), "{line}");
        }
    }

    #[test]
    fn joins_a_retry_wrapped_in_a_narrow_window() {
        for line in [
            "✻ Can't reach the API server — check your internet or DNS\n  (ENOTFOUND) · retrying in 12s · attempt 6/10",
            "✻ Can't reach the API server — check your internet or DNS\n  (ENOTFOUND) · retrying… · attempt 6/10",
            "✻ Can't reach the API\n  server — check your internet or DNS (ENOTFOUND) ·\n  retrying… · attempt 6/10",
            "✻ Can't reach the API server (ENOTFOUND) · retrying… ·\n  attempt 6/10",
        ] {
            assert_eq!(short(&claude(line)).as_deref(), Some("retrying 6/10: no connection"), "{line}");
        }
    }

    #[test]
    fn leaves_normal_work_alone() {
        for line in [
            "✻ Fixing the error… (12s · ↓ 300 tokens)",
            "✻ Handling the API error… (12s)",
            "✻ Retrying the failed upload… (12s)",
            "✻ Testing the client while retrying in 5s steps… (12s)",
            "✻ Reconnecting the hose… (3s)",
            "✻ Checking what will retry in the queue… (3s)",
            "✶ Pondering… (3s)\n  Plugin demo is retrying in 5s",
            "✶ Pondering… (3s)\n  ⎿  ✻ API error · retrying… · attempt 1/10",
            "⏺ Bash(cat log)\n  ⎿  ✻ API error · retrying… · attempt 1/10\n\n✶ Pondering… (3s)",
            "",
        ] {
            assert_eq!(read(&claude(line), None), None, "{line}");
            assert_eq!(read(&claude(line), Some("500 Internal server error")), None, "{line}");
        }
    }

    #[test]
    fn reads_the_reconnecting_line_of_codex() {
        let codex = |line: &str| {
            format!("› hello\n\n{line}\n\n{RULE}\n› Ask Codex to do anything\n{RULE}\n  gpt-5 default")
                .lines()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let demand = "We’re currently experiencing high demand, which may cause temporary errors.";
        let line = format!("◦ Reconnecting... 3/5 (30s • esc to interrupt)\n  └ {demand}\n  └ Tip: Use /fork.");
        assert_eq!(
            read(&codex(&line), None),
            Some(Retry {
                text: format!("Reconnecting... 3/5 (30s) · {demand}"),
                short: "retrying 3/5: overloaded".into()
            })
        );
        let bare = "• Reconnecting... 1/5 (8s • esc to interrupt)\n  └ Tip: Use /fork.";
        assert_eq!(read(&codex(bare), None).map(|retry| retry.text).as_deref(), Some("Reconnecting... 1/5 (8s)"));
        assert_eq!(short(&codex(bare)).as_deref(), Some("retrying 1/5"));
        assert_eq!(read(&codex("• Reconnecting... 1/5 is what the client shows."), None), None);
        assert_eq!(read(&codex("• Working (8s • esc to interrupt)"), None), None);
    }

    #[test]
    fn keeps_a_retry_of_pi_until_new_output_comes() {
        let pi = |above: &str, status: &str| {
            format!(" hello\n\n{above}\n\n── ⠙ {status} ──────────\n\n{RULE}\n/work/app\n1.4%/100k (auto)")
                .lines()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let error = Some("500: {\"type\":\"api_error\",\"message\":\"Internal server error\"}");
        let failed = " Error: 500: {\"type\":\"api_error\",\n \"message\":\"Internal server error\"}";
        let waits = read(&pi(failed, "Retrying (1/3) in 2s... (escape to cancel)"), error).unwrap();
        assert_eq!(waits.short, "retrying 1/3: server error");
        let tries = read(&pi(failed, "Working"), error).unwrap();
        assert_eq!((tries.text.as_str(), tries.short.as_str()), ("Retrying… · server error", "retrying: server error"));
        assert_eq!(read(&pi(failed, "Working"), None), None);
        assert_eq!(read(&pi(&format!("{failed}\n\n Six rows are"), "Working"), error), None);
    }

    #[test]
    fn reads_the_retry_of_antigravity() {
        let agy = |line: &str| {
            format!("> hello\n\n{line}\n{RULE}\n> \n{RULE}\n? for shortcuts          auto · fast")
                .lines()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let lines = agy("⣾  Servers are overloaded, retrying in 5s");
        assert_eq!(short(&lines).as_deref(), Some("retrying: overloaded"));
        assert_eq!(strip::antigravity_working(&lines), Some(true));
        assert_eq!(short(&agy("⣾  Reconnecting (2/5)")).as_deref(), Some("retrying 2/5"));
        assert_eq!(short(&agy("⣾  Generating...")), None);
    }
}
