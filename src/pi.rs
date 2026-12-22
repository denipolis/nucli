use std::path::PathBuf;
use std::time::SystemTime;

use nucli_core::chips::Branch;

use crate::agents::{AgentKind, AgentProfile};

fn reports() -> PathBuf {
    crate::paths::cache_dir().join("pi-sessions")
}

fn extension(reports: &str) -> String {
    format!(
        r#"import {{ existsSync, mkdirSync, statSync, writeFileSync }} from "node:fs";

export default function (pi) {{
  const report = (context, branch) => {{
    const manager = context.sessionManager;
    mkdirSync({reports}, {{ recursive: true }});
    writeFileSync(`${{{reports}}}/${{process.pid}}.json`, JSON.stringify({{ id: manager.getSessionId(), file: manager.getSessionFile(), ...branch }}));
  }};
  pi.on("session_start", (_event, context) => report(context));
  pi.on("session_tree", (event, context) => {{
    const file = context.sessionManager.getSessionFile();
    report(context, {{ leaf: event.newLeafId, size: existsSync(file) ? statSync(file).size : 0 }});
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
    pub branch: Option<Branch>,
}

pub fn reported(pid: u32, since: SystemTime) -> Option<Reported> {
    let path = reports().join(format!("{pid}.json"));
    if std::fs::metadata(&path).ok()?.modified().ok()? < since {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let branch = json["size"].as_u64().map(|size| Branch { leaf: json["leaf"].as_str().map(String::from), size });
    Some(Reported { id: json["id"].as_str()?.to_string(), file: json["file"].as_str().map(PathBuf::from), branch })
}
