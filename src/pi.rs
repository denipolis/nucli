use std::path::PathBuf;
use std::time::SystemTime;

use crate::agents::{AgentKind, AgentProfile};

fn reports() -> PathBuf {
    crate::paths::cache_dir().join("pi-sessions")
}

fn extension(reports: &str) -> String {
    format!(
        r#"import {{ mkdirSync, writeFileSync }} from "node:fs";

export default function (pi) {{
  pi.on("session_start", (_event, context) => {{
    const manager = context.sessionManager;
    mkdirSync({reports}, {{ recursive: true }});
    writeFileSync(`${{{reports}}}/${{process.pid}}.json`, JSON.stringify({{ id: manager.getSessionId(), file: manager.getSessionFile() }}));
  }});
}}
"#
    )
}

pub fn arguments(profile: &AgentProfile) -> Vec<String> {
    if profile.kind() != Some(AgentKind::Pi) {
        return Vec::new();
    }
    let path = crate::paths::cache_dir().join("nucli-pi-session.ts");
    let source = extension(&serde_json::json!(reports()).to_string());
    if std::fs::read_to_string(&path).ok().as_deref() != Some(&source)
        && crate::paths::write_atomic(&path, source.as_bytes()).is_err()
    {
        return Vec::new();
    }
    vec!["--extension".into(), path.to_string_lossy().into_owned()]
}

pub struct Reported {
    pub id: String,
    pub file: Option<PathBuf>,
}

pub fn reported(pid: u32, since: SystemTime) -> Option<Reported> {
    let path = reports().join(format!("{pid}.json"));
    if std::fs::metadata(&path).ok()?.modified().ok()? < since {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(Reported { id: json["id"].as_str()?.to_string(), file: json["file"].as_str().map(PathBuf::from) })
}
