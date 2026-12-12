use std::net::TcpListener;
use std::sync::{Barrier, Mutex};
use std::thread;

use futures::StreamExt;
use serde_json::{Value, json};

use super::super::{Call, Credentials, Reply, Request, serve};
use super::*;
use crate::persist::Note;
use crate::store::Project;

struct Fixture {
    dir: PathBuf,
    workspaces: Vec<Workspace>,
    notices: Mutex<Vec<Notice>>,
}

impl Fixture {
    fn new() -> Self {
        let project = |name, tabs: &[&str]| Project {
            tabs: tabs.iter().map(|tab| (*tab).into()).collect(),
            ..Project::new(PathBuf::from(name))
        };
        let mut main = Workspace::new("Main");
        main.nucleus.tab = Some("nucleus-main".into());
        main.nucleus.notes.push(Note { name: "plan".into(), tab: Some("parent-tab".into()), ..Default::default() });
        main.projects =
            vec![project("one", &["parent-tab", "peer-tab", "child-tab", "shell-tab"]), project("two", &["far-tab"])];
        let mut other = Workspace::new("Other");
        other.nucleus.tab = Some("nucleus-other".into());
        other.projects = vec![project("three", &["other-tab"])];
        Self {
            dir: std::env::temp_dir().join(format!("nucli-ideas-{}", uuid::Uuid::new_v4())),
            workspaces: vec![main, other],
            notices: Mutex::new(Vec::new()),
        }
    }

    fn workspace(&self, index: usize) -> &str {
        &self.workspaces[index].id
    }

    fn send(&self, credentials: &Credentials, tab: Option<&str>, args: &[&str]) -> Reply {
        let token = tab.map_or_else(|| credentials.user.clone(), |tab| credentials.tab_token(tab));
        self.request(credentials, token, tab, args)
    }

    fn request(&self, credentials: &Credentials, token: String, tab: Option<&str>, args: &[&str]) -> Reply {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let args = std::iter::once("idea").chain(args.iter().copied()).map(String::from).collect();
        thread::scope(|scope| {
            let (calls, mut incoming) = futures::channel::mpsc::unbounded::<Call>();
            scope.spawn(move || serve(listener.accept().unwrap().0, credentials, calls));
            scope.spawn(move || {
                if let Some(call) = futures::executor::block_on(incoming.next()) {
                    let result = self.dispatch(call.request);
                    call.reply.send(Box::new(move || result)).unwrap_or_else(|_| panic!("No fixture reply receiver"));
                }
            });
            crate::cli::request(&address, Request { token, tab: tab.map(String::from), args }).unwrap()
        })
    }

    fn dispatch(&self, request: Request) -> Result<String, String> {
        let [command, args @ ..] = request.args.as_slice() else { panic!("Missing fixture command") };
        assert_eq!(command, "idea");
        match prepare(request.tab.as_deref(), args, &self.workspaces, |tab| match tab {
            "parent-tab" | "peer-tab" | "other-tab" => Some(AgentTab { launched_by: None }),
            "child-tab" | "far-tab" => Some(AgentTab { launched_by: Some("parent-tab") }),
            _ => None,
        })? {
            Prepared::Immediate(text) => Ok(text),
            Prepared::Execute { workspace, actor, command } => {
                let result = ideas::execute(&self.dir, &workspace, actor, command)?;
                if let Some(notice) = result.notice {
                    self.notices.lock().unwrap().push(notice);
                }
                Ok(result.text)
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn json_reply(reply: Reply) -> Value {
    assert!(reply.ok, "{}", reply.text);
    serde_json::from_str(&reply.text).unwrap()
}

#[test]
fn tracks_assigned_work_through_loopback() {
    let mut fixture = Fixture::new();
    let auth = Credentials::new();
    let send = |tab, args: &[&str]| fixture.send(&auth, Some(tab), args);
    let main = fixture.workspace(0);
    let other = fixture.workspace(1);
    let workspaces = json_reply(fixture.send(&auth, None, &["workspaces"]));
    assert_eq!(workspaces[0]["id"], main);
    assert_eq!(workspaces[1]["id"], other);
    assert!(!fixture.send(&auth, None, &["list"]).ok);
    assert!(!send("parent-tab", &["--workspace", other, "list"]).ok);
    assert!(!send("nucleus-main", &["assign", "wrong-note", "peer", "plan"]).ok);
    assert!(!send("nucleus-main", &["assign", "foreign", "other"]).ok);
    assert!(!send("nucleus-main", &["assign", "shell", "shell"]).ok);
    assert!(!send("peer-tab", &["assign", "self", "peer"]).ok);

    let assignment = ["assign", "feature", "parent", "plan"];
    let assigned = json_reply(send("nucleus-main", &assignment));
    assert_eq!(assigned["tab"], "parent-tab");
    assert_eq!(assigned["note"], "plan");
    assert_eq!(json_reply(send("nucleus-main", &assignment)), assigned);
    assert!(fixture.send(&auth, None, &["--workspace", other, "assign", "feature", "other"]).ok);
    assert_eq!(json_reply(send("other-tab", &["show", "feature"]))["tab"], "other-tab");

    let step = ["report", "feature", "start", "step", "Read the task"];
    let args = ["show", "feature"];
    assert!(!send("peer-tab", &step).ok);
    assert!(!send("peer-tab", &args).ok);
    for (token, tab) in [
        (auth.tab_token("peer-tab"), Some("parent-tab")),
        (auth.tab_token("parent-tab"), Some("nucleus-main")),
        (auth.tab_token("parent-tab"), None),
        (auth.user.clone(), Some("parent-tab")),
    ] {
        let reply = fixture.request(&auth, token, tab, &step);
        assert!(!reply.ok);
        assert_eq!(reply.text, "Wrong token.");
    }
    let first = json_reply(send("parent-tab", &step));
    assert_eq!(first["sequence"], 1);
    assert_eq!(json_reply(send("parent-tab", &step)), first);
    assert!(!send("parent-tab", &["report", "feature", "start", "step", "Different text"]).ok);
    assert!(!send("parent-tab", &["ask", "feature", "start", "Reuse an activity ID?"]).ok);
    for kind in ["progress", "blocker", "result"] {
        assert!(send("parent-tab", &["report", "feature", kind, kind, "Update"]).ok);
    }

    assert!(!send("parent-tab", &["child", "feature", "unrelated", "peer"]).ok);
    assert!(!send("parent-tab", &["child", "feature", "outside-project", "far"]).ok);
    let link = ["child", "feature", "child", "child-tab"];
    let child = json_reply(send("parent-tab", &link));
    assert_eq!(child["parent"], "feature");
    assert_eq!(json_reply(send("parent-tab", &link)), child);
    assert_eq!(json_reply(send("child-tab", &["show", "child"]))["parent"], "feature");
    assert!(!send("parent-tab", &["show", "child"]).ok);
    assert_eq!(
        json_reply(send("parent-tab", &args))["activity"][4],
        json!({
            "type": "child", "idea": "child", "tab": "child-tab", "by": {"tab": "parent-tab"}, "sequence": 5
        })
    );
    assert_eq!(json_reply(send("other-tab", &args))["activity"], json!([]));
    assert_eq!(fixture.notices.lock().unwrap().len(), 3);

    fixture.workspaces[0].projects[0].tabs.retain(|tab| tab != "child-tab");
    assert_eq!(json_reply(fixture.send(&auth, Some("parent-tab"), &link)), child);
    assert_eq!(fixture.notices.lock().unwrap().len(), 3);
}

#[test]
fn resolves_one_answer_and_recovers_it_after_restart() {
    let fixture = Fixture::new();
    let auth = Credentials::new();
    let main = fixture.workspace(0);
    let other = fixture.workspace(1);
    let agent = |args: &[&str]| fixture.send(&auth, Some("parent-tab"), args);
    assert!(fixture.send(&auth, Some("nucleus-main"), &["assign", "feature", "parent"]).ok);
    let ask = ["ask", "feature", "choice", "Which format?", "Text", "JSON"];
    let asked = json_reply(agent(&ask));
    assert_eq!(asked["options"], json!(["Text", "JSON"]));
    assert_eq!(json_reply(agent(&ask)), asked);
    let read = ["read", "feature", "choice"];
    assert!(json_reply(agent(&read))["answer"].is_null());
    assert_eq!(json_reply(agent(&["list"]))[0]["pending"], json!(["choice"]));
    let answer = |text| ["answer", "feature", "choice", text];
    assert!(!agent(&answer("Text")).ok);
    assert!(!fixture.send(&auth, Some("nucleus-other"), &answer("Text")).ok);
    assert!(fixture.send(&auth, None, &["--workspace", other, "assign", "feature", "other"]).ok);
    assert!(fixture.send(&auth, Some("other-tab"), &ask).ok);

    let user = ["--workspace", main, "answer", "feature", "choice", "Text"];
    let nucleus = answer("JSON");
    let barrier = Barrier::new(2);
    let (a, b) = thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            fixture.send(&auth, None, &user)
        });
        let b = scope.spawn(|| {
            barrier.wait();
            fixture.send(&auth, Some("nucleus-main"), &nucleus)
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.ok, b.ok);
    let (winner, retry, loser) = if a.ok {
        (a, fixture.send(&auth, None, &user), fixture.send(&auth, Some("nucleus-main"), &nucleus))
    } else {
        (b, fixture.send(&auth, Some("nucleus-main"), &nucleus), fixture.send(&auth, None, &user))
    };
    assert!(!loser.ok);
    assert_eq!(loser.text, "That question already has an answer.");
    let winner = json_reply(winner);
    assert_eq!(json_reply(retry), winner);
    assert_eq!(winner["sequence"], 2);
    assert!(json_reply(fixture.send(&auth, Some("other-tab"), &read))["answer"].is_null());

    let restarted = Credentials::new();
    assert!(!fixture.request(&restarted, auth.tab_token("parent-tab"), Some("parent-tab"), &read).ok);
    let recovered = json_reply(fixture.send(&restarted, Some("parent-tab"), &read));
    assert_eq!(recovered, json!({"question": asked, "answer": winner}));
    assert_eq!(json_reply(fixture.send(&restarted, Some("parent-tab"), &["list"]))[0]["pending"], json!([]));
    assert_eq!(
        fixture.notices.lock().unwrap().iter().filter(|notice| matches!(notice, Notice::Answered { .. })).count(),
        1
    );
}
