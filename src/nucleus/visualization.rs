use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agents::{AgentKind, AgentProfile};
use crate::nucleus::skills::{VISUALIZATION_BODY, VISUALIZATION_CUE};

const SERVER: &str = "nucli_chat_visualization";
pub const STDIO_COMMAND: &str = "visualization-guide-stdio";
pub const GUIDE: &str = "visualization-authoring";
const TOOL: &str = "nucli_visualization_guide";
const TOOL_DESCRIPTION: &str =
    "Load Nucli chat preview syntax for charts, flowcharts, diagrams, tables, mockups, reports, images or videos.";

pub fn arguments(profile: &AgentProfile, cwd: &Path, executable: &Path, cache: &Path) -> Vec<String> {
    match profile.kind() {
        Some(AgentKind::Claude) if !profile.arguments.contains("--append-system-prompt") => {
            vec!["--append-system-prompt".into(), VISUALIZATION_CUE.into()]
        }
        Some(AgentKind::Pi) if !profile.arguments.contains(crate::nucleus::skills::VISUALIZATION) => {
            vec!["--append-system-prompt".into(), VISUALIZATION_CUE.into()]
        }
        Some(AgentKind::Codex) if !codex_configured(profile, cwd) => {
            let command = json!(executable).to_string();
            vec![
                "-c".into(),
                format!("mcp_servers.{SERVER}.command={command}"),
                "-c".into(),
                format!("mcp_servers.{SERVER}.args={}", json!([STDIO_COMMAND])),
            ]
        }
        Some(AgentKind::Gemini) => {
            let root = cache.join("visualization-gemini");
            let path = root.join("GEMINI.md");
            let directory = root.to_string_lossy();
            if directory.contains(',') || profile.arguments.contains(directory.as_ref()) {
                return Vec::new();
            }
            if std::fs::read_to_string(&path).ok().as_deref() != Some(VISUALIZATION_CUE)
                && crate::paths::write_atomic(&path, VISUALIZATION_CUE.as_bytes()).is_err()
                && std::fs::read_to_string(&path).ok().as_deref() != Some(VISUALIZATION_CUE)
            {
                return Vec::new();
            }
            vec!["--include-directories".into(), directory.into_owned()]
        }
        Some(AgentKind::Agy) if !profile.arguments.contains("--remote-agent") => {
            let Some(root) = agy_folder(cwd, cache) else { return Vec::new() };
            if profile.arguments.contains(root.to_string_lossy().as_ref()) {
                return Vec::new();
            }
            vec!["--add-dir".into(), root.to_string_lossy().into_owned()]
        }
        _ => Vec::new(),
    }
}

fn sorts_after(folder: &Path, project: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    real(folder).to_string_lossy() > real(project).to_string_lossy()
}

fn agy_folder(cwd: &Path, cache: &Path) -> Option<PathBuf> {
    let private = if cfg!(target_os = "macos") { Some(std::env::temp_dir()) } else { dirs::runtime_dir() };
    std::iter::once(cache.to_path_buf())
        .chain(private.map(|dir| dir.join(crate::paths::app_name())))
        .map(|dir| dir.join(GUIDE))
        .filter(|root| crate::nucleus::skills::write_visualization(root).is_ok())
        .find(|root| sorts_after(root, cwd))
}

fn codex_configured(profile: &AgentProfile, cwd: &Path) -> bool {
    let configured = |path: PathBuf| std::fs::read_to_string(path).is_ok_and(|text| text.contains(SERVER));
    profile.arguments.contains("mcp_servers")
        || profile.arguments.contains("--remote")
        || profile.arguments.contains("--cloud")
        || profile.arguments.contains(SERVER)
        || configured(PathBuf::from("/etc/codex/config.toml"))
        || profile.data_dir().is_some_and(|dir| {
            configured(dir.join("config.toml"))
                || std::fs::read_dir(dir).is_ok_and(|entries| {
                    entries.flatten().any(|entry| {
                        let path = entry.path();
                        path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".config.toml"))
                            && configured(path)
                    })
                })
        })
        || cwd.ancestors().any(|dir| configured(dir.join(".codex/config.toml")))
}

fn response(request: Value) -> Option<Value> {
    let id = request.get("id")?;
    let method = request.get("method")?.as_str()?;
    let result = match method {
        "initialize" => json!({
            "protocolVersion": request["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": SERVER, "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": [{
            "name": TOOL,
            "description": TOOL_DESCRIPTION,
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
        }]}),
        "tools/call" if request["params"]["name"] == TOOL => {
            json!({"content": [{"type": "text", "text": VISUALIZATION_BODY}]})
        }
        _ => {
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

pub fn serve(input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    for line in input.lines() {
        if let Ok(request) = serde_json::from_str(&line?)
            && let Some(reply) = response(request)
        {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("nucli-authoring-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn profile(kind: &str, root: &Path) -> AgentProfile {
        AgentProfile { executable: kind.into(), config_dir: root.to_string_lossy().into_owned(), ..Default::default() }
    }

    #[test]
    fn launch_options_preserve_existing_profiles_and_project_config() {
        let root = root();
        let project = root.join("project with spaces");
        std::fs::create_dir_all(&project).unwrap();
        let executable = root.join("Nucli Dev");
        let mut codex = profile("codex", &root);
        assert_eq!(
            arguments(&codex, &project, &executable, &root),
            [
                "-c".into(),
                format!("mcp_servers.{SERVER}.command={}", json!(executable)),
                "-c".into(),
                format!("mcp_servers.{SERVER}.args={}", json!([STDIO_COMMAND])),
            ]
        );
        std::fs::write(root.join("config.toml"), format!("[mcp_servers.{SERVER}]\nenabled = false\n")).unwrap();
        assert!(arguments(&codex, &project, &executable, &root).is_empty());
        std::fs::write(root.join("config.toml"), "developer_instructions = 'Keep this'\n").unwrap();
        assert_eq!(arguments(&codex, &project, &executable, &root).len(), 4);
        codex.arguments = "--remote ws://localhost:9000".into();
        assert!(arguments(&codex, &project, &executable, &root).is_empty());
        for kind in ["claude", "pi"] {
            let mut profile = profile(kind, &root);
            assert_eq!(
                arguments(&profile, &project, &executable, &root),
                ["--append-system-prompt", VISUALIZATION_CUE]
            );
            profile.arguments = "--append-system-prompt 'My prompt'".into();
            let args = arguments(&profile, &project, &executable, &root);
            if kind == "pi" {
                assert_eq!(args, ["--append-system-prompt", VISUALIZATION_CUE]);
                profile.arguments.push_str(crate::nucleus::skills::VISUALIZATION);
                assert!(arguments(&profile, &project, &executable, &root).is_empty());
            } else {
                assert!(args.is_empty());
            }
        }
        let agy = profile("agy", &root);
        let args = arguments(&agy, &project, &executable, &root);
        assert_eq!(args[0], "--add-dir");
        let skill = Path::new(&args[1]).join(".agents/skills/nucli-visualization/SKILL.md");
        let contents = std::fs::read_to_string(&skill).unwrap();
        assert!(contents.ends_with(VISUALIZATION_BODY));
        assert_eq!(arguments(&agy, &project, &executable, &root), args);
        assert!(
            sorts_after(Path::new("/x/b"), Path::new("/x/a/c")) && !sorts_after(Path::new("/x/L"), Path::new("/x/S"))
        );
        let late = root.join("zz project");
        std::fs::create_dir_all(&late).unwrap();
        let args = arguments(&agy, &late, &executable, &root);
        assert!(args.is_empty() || sorts_after(Path::new(&args[1]), &late), "{args:?}");
        for kind in ["opencode", "amp", "aider", "cursor-agent", "goose", "crush", "qwen", "copilot", "droid"] {
            assert!(arguments(&profile(kind, &root), &project, &executable, &root).is_empty(), "{kind}");
        }
        assert!(std::fs::read_dir(&project).unwrap().next().is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn gemini_uses_scoped_context() {
        let root = root();
        let mut profile = profile("gemini", &root);
        let executable = root.join("Nucli Dev");
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        profile.env.insert("GEMINI_CLI_SYSTEM_DEFAULTS_PATH".into(), "custom.json".into());
        let args = arguments(&profile, &project, &executable, &root);
        assert_eq!(args[0], "--include-directories");
        assert_eq!(std::fs::read_to_string(Path::new(&args[1]).join("GEMINI.md")).unwrap(), VISUALIZATION_CUE);
        assert!(std::fs::read_dir(&project).unwrap().next().is_none());
        profile.arguments = format!("--include-directories '{}'", args[1]);
        assert!(arguments(&profile, &project, &executable, &root).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn stdio_serves_only_the_embedded_guide_and_stops_at_eof() {
        let requests = [
            json!({"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
            json!({"method": "notifications/initialized"}),
            json!({"id": 2, "method": "tools/list"}),
            json!({"id": 3, "method": "tools/call", "params": {"name": TOOL, "arguments": {}}}),
            json!({"id": 4, "method": "tools/call", "params": {"name": "execute"}}),
        ];
        let input = requests.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let replies: Vec<Value> =
            String::from_utf8(output).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(replies[2]["result"]["content"][0]["text"], VISUALIZATION_BODY);
        assert_eq!(replies[3]["error"]["code"], -32601);
    }
}
