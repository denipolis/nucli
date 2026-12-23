use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::agents::{AgentKind, AgentProfile};
use crate::{history, store};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Scope {
    kind: AgentKind,
    dir: PathBuf,
}

impl Scope {
    fn of(profile: &AgentProfile) -> Option<Self> {
        let kind = profile.kind()?;
        (!kind.agent().resume.is_empty()).then_some(Self { kind, dir: profile.data_dir()? })
    }

    fn transcript(&self, cwd: &Path, id: Option<&str>, since: Option<SystemTime>) -> Option<(String, SystemTime)> {
        if id.is_some_and(|id| id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')) {
            return None;
        }
        history::nucleus_transcript(self.kind, &self.dir, cwd, id, since)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Native {
    scope: Scope,
    id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Run {
    scope: Scope,
    id: Option<String>,
    since: SystemTime,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Continuity {
    native: Vec<Native>,
    run: Option<Run>,
}

pub(super) struct Launch {
    pub conversation: Option<String>,
    pub resume: bool,
    pub handoff: bool,
}

impl Continuity {
    pub fn is_empty(&self) -> bool {
        self.native.is_empty() && self.run.is_none()
    }

    pub(super) fn parked(self) -> Self {
        Self { run: None, ..self }
    }

    pub(super) fn begin(&mut self, profile: &AgentProfile, id: Option<String>, since: SystemTime) {
        self.run = Scope::of(profile).map(|scope| Run { scope, id, since });
    }

    pub(super) fn scope(&self) -> Option<(AgentKind, &Path)> {
        self.run.as_ref().map(|run| (run.scope.kind, run.scope.dir.as_path()))
    }

    pub(super) fn observe(&mut self, kind: AgentKind, id: String, observed: SystemTime) -> bool {
        let Some(run) = &mut self.run else { return false };
        if run.scope.kind != kind || observed < run.since {
            return false;
        }
        if run.id.as_ref().is_some_and(|old| *old != id) {
            self.native.clear();
            run.since = observed;
        }
        run.id = Some(id.clone());
        let next = Native { scope: run.scope.clone(), id };
        if self.native.contains(&next) {
            return false;
        }
        self.native.retain(|entry| entry.scope != next.scope);
        self.native.push(next);
        true
    }

    pub(super) fn plan(&mut self, profile: &AgentProfile, cwd: &Path, legacy: Option<(&AgentProfile, &str)>) -> Launch {
        if let Some(run) = &self.run {
            let recent = run.scope.transcript(cwd, None, Some(run.since));
            let exact = || run.scope.transcript(cwd, run.id.as_deref(), None);
            if let Some((id, _)) = recent.or_else(|| run.id.as_ref().and_then(|_| exact())) {
                self.observe(run.scope.kind, id, SystemTime::now());
            }
        } else if self.native.is_empty()
            && let Some((profile, id)) = legacy
            && let Some(scope) = Scope::of(profile)
            && scope.transcript(cwd, Some(id), None).is_some()
        {
            self.native.push(Native { scope, id: id.into() });
        }
        let target = Scope::of(profile);
        let available = self
            .native
            .iter()
            .filter_map(|entry| {
                let (_, modified) = entry.scope.transcript(cwd, Some(&entry.id), None)?;
                Some((entry, modified))
            })
            .collect::<Vec<_>>();
        let compatible = |scope: &Scope| target.as_ref() == Some(scope);
        let resume = available.iter().find(|(entry, _)| compatible(&entry.scope));
        let handoff =
            available.iter().max_by_key(|(_, modified)| *modified).is_some_and(|(entry, _)| !compatible(&entry.scope));
        let (conversation, resume) = match resume {
            Some((entry, _)) => (Some(entry.id.clone()), true),
            None => store::resume_target(profile, cwd, None),
        };
        Launch { conversation, resume, handoff }
    }
}

pub(super) fn resets(text: &str) -> bool {
    matches!(text.trim(), "/clear" | "/new")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::NucleusFile;
    use std::fs;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("nucleus-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn profile(&self, command: &str, name: &str) -> AgentProfile {
            AgentProfile {
                name: name.into(),
                executable: command.into(),
                config_dir: self.0.join(name).to_str().unwrap().into(),
                ..Default::default()
            }
        }

        fn transcript(&self, profile: &AgentProfile, cwd: &Path, id: &str) -> PathBuf {
            let dir = profile.data_dir().unwrap();
            let time = chrono::Utc::now().to_rfc3339();
            let (path, body) = match profile.kind().unwrap() {
                AgentKind::Claude => (
                    history::claude_project_dir(&dir, cwd).join(format!("{id}.jsonl")),
                    serde_json::json!({"cwd": cwd, "sessionId": id, "timestamp": time}),
                ),
                AgentKind::Codex => (
                    dir.join("sessions/2020/01/01").join(format!("rollout-{id}.jsonl")),
                    serde_json::json!({"type": "session_meta", "payload": {"cwd": cwd, "id": id, "timestamp": time}}),
                ),
                _ => unreachable!(),
            };
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format!("{body}\n")).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn reload(continuity: Continuity) -> Continuity {
        let state = NucleusFile { continuity, ..Default::default() };
        let persisted = serde_json::to_string(&state).unwrap();
        serde_json::from_str::<NucleusFile>(&persisted).unwrap().continuity
    }

    #[test]
    fn restores_discovered_conversation_after_restart() {
        let fixture = Fixture::new();
        let profile = fixture.profile("codex", "work");
        let cwd = fixture.0.join("workspace");
        let mut continuity = Continuity::default();
        fixture.transcript(&profile, &cwd, "old-session");
        continuity.begin(&profile, None, SystemTime::now());
        fixture.transcript(&profile, &cwd, "current-session");
        let launch = reload(continuity).plan(&profile, &cwd, None);
        assert!(launch.resume);
        assert_eq!(launch.conversation.as_deref(), Some("current-session"));
    }

    #[test]
    fn finds_a_new_transcript_stamped_by_a_coarse_clock() {
        let fixture = Fixture::new();
        let profile = fixture.profile("codex", "work");
        let cwd = fixture.0.join("workspace");
        let mut continuity = Continuity::default();
        let since = SystemTime::now();
        continuity.begin(&profile, None, since);
        let path = fixture.transcript(&profile, &cwd, "current-session");
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(since - std::time::Duration::from_secs(1)).unwrap();
        let launch = continuity.plan(&profile, &cwd, None);
        assert!(launch.resume);
        assert_eq!(launch.conversation.as_deref(), Some("current-session"));
    }

    #[test]
    fn switching_uses_only_compatible_native_ids() {
        let fixture = Fixture::new();
        let first = fixture.profile("claude", "first");
        let second = fixture.profile("codex", "second");
        let cwd = fixture.0.join("workspace");
        let mut continuity = Continuity::default();
        fixture.transcript(&first, &cwd, "first-session");
        let other_provider = AgentProfile { config_dir: first.config_dir.clone(), ..second.clone() };
        let launch = continuity.plan(&other_provider, &cwd, Some((&first, "first-session")));
        assert!(!launch.resume && launch.handoff);
        assert_eq!(launch.conversation, None);
        let launch = continuity.plan(&second, &cwd, None);
        assert!(!launch.resume && launch.handoff);
        assert_eq!(launch.conversation, None);
        continuity.begin(&second, launch.conversation, SystemTime::now());
        fixture.transcript(&second, &cwd, "second-session");
        let mut continuity = reload(continuity);
        let launch = continuity.plan(&first, &cwd, None);
        assert!(launch.resume);
        assert_eq!(launch.conversation.as_deref(), Some("first-session"));
        let launch = continuity.plan(&second, &cwd, None);
        assert_eq!(launch.conversation.as_deref(), Some("second-session"));
        let changed_storage = fixture.profile("claude", "new-storage");
        assert!(!continuity.plan(&changed_storage, &cwd, None).resume);
        let renamed = AgentProfile { name: "renamed".into(), ..first };
        assert_eq!(continuity.plan(&renamed, &cwd, None).conversation.as_deref(), Some("first-session"));
    }

    #[test]
    fn fresh_sessions_do_not_recover_previous_history() {
        let fixture = Fixture::new();
        let first = fixture.profile("claude", "first");
        let second = fixture.profile("codex", "second");
        let cwd = fixture.0.join("workspace");
        let mut continuity = Continuity::default();
        fixture.transcript(&first, &cwd, "first-session");
        continuity.plan(&first, &cwd, Some((&first, "first-session")));
        continuity.begin(&second, None, SystemTime::now());
        fixture.transcript(&second, &cwd, "second-session");
        assert!(continuity.plan(&second, &cwd, None).resume);
        assert!(resets("/clear") && resets("/new"));
        assert!(!resets("/clear more"));
        let mut fresh = reload(Continuity::default());
        let launch = fresh.plan(&first, &cwd, None);
        assert!(!launch.resume && !launch.handoff);
        fresh.begin(&first, launch.conversation, SystemTime::now());
        let launch = reload(fresh).plan(&second, &cwd, None);
        assert!(!launch.resume && !launch.handoff);
        assert_eq!(launch.conversation, None);

        fixture.transcript(&second, &cwd, "clear-session");
        let mut continuity = reload(continuity);
        let launch = continuity.plan(&second, &cwd, None);
        assert!(launch.resume);
        assert_eq!(launch.conversation.as_deref(), Some("clear-session"));
        assert!(!continuity.plan(&first, &cwd, None).resume);

        assert!(continuity.observe(AgentKind::Codex, "empty-session".into(), SystemTime::now()));
        let launch = reload(continuity).plan(&second, &cwd, None);
        assert!(!launch.resume && !launch.handoff);
    }

    #[test]
    fn rejects_other_workspaces_and_missing_sessions() {
        let fixture = Fixture::new();
        let profile = fixture.profile("claude", "work");
        let cwd = fixture.0.join("one-workspace");
        let other = fixture.0.join("one/workspace");
        let transcript = fixture.transcript(&profile, &cwd, "owned-session");
        assert_eq!(
            history::claude_project_dir(&profile.data_dir().unwrap(), &cwd),
            history::claude_project_dir(&profile.data_dir().unwrap(), &other)
        );
        let mut continuity = Continuity::default();
        assert!(continuity.plan(&profile, &cwd, Some((&profile, "owned-session"))).resume);
        let mut isolated = reload(continuity.clone());
        let launch = isolated.plan(&profile, &other, None);
        assert!(!launch.resume && !launch.handoff);
        fs::remove_file(transcript).unwrap();
        let launch = reload(continuity).plan(&profile, &cwd, None);
        assert!(!launch.resume && !launch.handoff);
        assert_ne!(launch.conversation.as_deref(), Some("owned-session"));
    }
}
