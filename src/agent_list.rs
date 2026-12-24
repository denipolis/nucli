use gpui::App;
use serde_json::{Map, Value};

use crate::agents::AgentProfile;
use crate::settings;

const KEY: &str = "agents";

fn entries(cx: &mut App) -> Vec<Value> {
    settings::refresh(cx);
    settings::value(None, &[KEY], cx).as_array().cloned().unwrap_or_default()
}

fn save(entries: Vec<Value>, cx: &mut App) -> bool {
    settings::set(None, &[KEY], Value::Array(entries), cx)
}

fn position(entries: &[Value], id: &str) -> Option<usize> {
    entries.iter().position(|entry| entry["id"] == id)
}

pub fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = if base.trim().is_empty() { "agent" } else { base.trim() };
    let spaced = base.contains(|letter: char| letter == ' ' || letter.is_uppercase());
    let separator = if spaced { ' ' } else { '-' };
    let stem = match base.rsplit_once(separator) {
        Some((stem, number)) if !stem.is_empty() && number.parse::<u32>().is_ok() => stem,
        _ => base,
    };
    std::iter::once(base.to_string())
        .chain((2..).map(|number| format!("{stem}{separator}{number}")))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

pub fn name_error(agents: &[AgentProfile], id: &str, name: &str) -> Option<&'static str> {
    let name = name.trim();
    let own = |agent: &AgentProfile| agent.id == id;
    if name.is_empty() {
        Some("A name cannot be empty")
    } else if !agents.iter().any(|agent| own(agent) && agent.name == name)
        && agents.iter().any(|agent| !own(agent) && agent.name == name)
    {
        Some("Another agent has this name")
    } else {
        None
    }
}

pub fn rename(id: &str, to: &str, cx: &mut App) -> bool {
    let to = to.trim();
    let agents = &settings::get(cx).agents;
    let same = agents.iter().any(|agent| agent.id == id && agent.name == to);
    !same && name_error(agents, id, to).is_none() && change(id, "name", to.into(), cx)
}

fn insert(entries: &mut Vec<Value>, mut entry: Map<String, Value>, at: usize) -> String {
    let name = free_name(entry.get("name").and_then(Value::as_str).unwrap_or_default(), |name| {
        entries.iter().any(|entry| entry["name"] == name)
    });
    entry.insert("name".into(), name.into());
    let kept = entry.get("id").and_then(Value::as_str).filter(|id| position(entries, id).is_none());
    let id = kept.map(String::from).unwrap_or_else(crate::agents::new_id);
    entry.insert("id".into(), id.clone().into());
    entries.insert(at.min(entries.len()), Value::Object(entry));
    id
}

fn unnumbered(profile: &AgentProfile) -> Option<Map<String, Value>> {
    let mut entry = serde_json::to_value(profile).ok()?.as_object()?.clone();
    entry.shift_remove("id");
    Some(entry)
}

pub fn add(entry: Map<String, Value>, at: usize, cx: &mut App) -> Option<String> {
    let mut entries = entries(cx);
    let id = insert(&mut entries, entry, at);
    if settings::get(cx).hides(&id) {
        set_hidden(None, &id, false, cx);
    }
    save(entries, cx).then_some(id)
}

pub fn append(profile: &AgentProfile, cx: &mut App) -> Option<String> {
    add(unnumbered(profile)?, usize::MAX, cx)
}

pub fn duplicate(id: &str, cx: &mut App) -> Option<String> {
    let entries = entries(cx);
    let index = position(&entries, id)?;
    let mut copy = entries[index].as_object()?.clone();
    copy.shift_remove("id");
    add(copy, index + 1, cx)
}

pub fn remove(id: &str, cx: &mut App) -> Option<(usize, Map<String, Value>)> {
    let mut entries = entries(cx);
    let index = position(&entries, id)?;
    let entry = entries.remove(index).as_object()?.clone();
    save(entries, cx).then_some((index, entry))
}

pub fn change(id: &str, key: &str, value: Value, cx: &mut App) -> bool {
    let mut entries = entries(cx);
    let entry = position(&entries, id).and_then(|index| entries[index].as_object_mut());
    let Some(entry) = entry else { return false };
    let empty = match &value {
        Value::Null => true,
        Value::String(text) => text.is_empty() && !matches!(key, "executable" | "name"),
        Value::Object(inner) => inner.is_empty(),
        _ => false,
    };
    if empty {
        entry.shift_remove(key);
    } else {
        entry.insert(key.into(), value);
    }
    save(entries, cx)
}

pub fn change_variables(id: &str, change: impl FnOnce(&mut Map<String, Value>), cx: &mut App) -> bool {
    let entries = entries(cx);
    let Some(entry) = position(&entries, id).map(|index| &entries[index]) else { return false };
    let mut variables = entry["env"].as_object().cloned().unwrap_or_default();
    change(&mut variables);
    self::change(id, "env", Value::Object(variables), cx)
}

pub fn shift(id: &str, target: &str, after: bool, cx: &mut App) -> bool {
    let mut entries = entries(cx);
    let Some(from) = position(&entries, id).filter(|_| id != target) else { return false };
    let entry = entries.remove(from);
    let Some(to) = position(&entries, target) else { return false };
    entries.insert(if after { to + 1 } else { to }, entry);
    save(entries, cx)
}

pub fn set_hidden(workspace: Option<&str>, id: &str, hidden: bool, cx: &mut App) {
    settings::refresh(cx);
    let settings = workspace.map_or_else(|| settings::get(cx), |workspace| settings::of(cx, workspace));
    let mut names = settings.hidden_agents.clone();
    names.retain(|known| known != id && settings.agent(known).is_some());
    if hidden {
        names.push(id.into());
    }
    let shared = &settings::get(cx).hidden_agents;
    let same = names.len() == shared.len() && names.iter().all(|name| shared.contains(name));
    let path = ["hidden_agents"];
    if names.is_empty() && workspace.is_none() || same && workspace.is_some() {
        settings::reset(workspace, &path, cx);
    } else {
        settings::set(workspace, &path, Value::from(names), cx);
    }
}

pub fn unknown<'a>(found: &'a [AgentProfile], agents: &'a [AgentProfile]) -> impl Iterator<Item = &'a AgentProfile> {
    found.iter().filter(|profile| !agents.iter().any(|agent| agent.same_account(profile)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, executable: &str, config_dir: &str) -> AgentProfile {
        AgentProfile {
            id: name.into(),
            name: name.into(),
            executable: executable.into(),
            config_dir: config_dir.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_profile_added_again_gets_a_new_id() {
        let detected = agent("claude-personal", "claude", "");
        let mut entries = Vec::new();
        let id = insert(&mut entries, unnumbered(&detected).unwrap(), 0);
        assert_eq!(entries[0]["name"], "claude-personal");
        assert_ne!(id, "claude-personal");
        entries.clear();
        assert_ne!(insert(&mut entries, unnumbered(&detected).unwrap(), 0), id);
    }

    #[test]
    fn picks_free_names() {
        let taken = ["claude", "claude-2", "claude-garden"];
        let name = |base: &str| free_name(base, |name| taken.contains(&name));
        assert_eq!(name("claude"), "claude-3");
        assert_eq!(name("claude-2"), "claude-3");
        assert_eq!(name("claude-garden"), "claude-garden-2");
        assert_eq!(name("codex"), "codex");
        assert_eq!(free_name("Claude Code", |name| name == "Claude Code"), "Claude Code 2");
        assert_eq!(name(" "), "agent");
    }

    #[test]
    fn refuses_empty_and_taken_names() {
        let agents = [agent("a", "claude", ""), agent("b", "codex", "")];
        assert!(name_error(&agents, "a", "  ").is_some());
        assert!(name_error(&agents, "a", " b ").is_some());
        assert!(name_error(&agents, "a", "a").is_none());
        assert!(name_error(&agents, "a", "c").is_none());
    }

    #[test]
    fn offers_only_unknown_accounts() {
        let found = [
            agent("claude", "claude", ""),
            agent("claude-garden", "claude", "~/.claude-garden"),
            agent("codex", "codex", ""),
        ];
        let agents = [agent("main", "/opt/bin/claude", "~/.claude"), agent("claude", "codex", "~/.codex-other")];
        let offered: Vec<&str> = unknown(&found, &agents).map(|profile| profile.name.as_str()).collect();
        assert_eq!(offered, ["claude-garden", "codex"]);
    }
}
