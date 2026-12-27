use std::collections::HashMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AppContext, Entity, TestAppContext};

use super::net::{self, NetEvent, Shared};
use super::protocol::{
    self, Catalog, Frame, Hello, Message, NucleusAction, PROTOCOL, RemoteConnection, RemoteNucleus, RemoteTab,
    RemoteWorkspace, Request, Response,
};
use super::wire::{self, Identity, Key, Mode};
use super::{Link, Uplink, UplinkHandle};
use crate::connections::{self, Connection};
use crate::session::{Kind, Session};
use crate::settings::Settings;
use crate::store;

#[derive(Debug, PartialEq)]
enum Heard {
    File(String, Vec<u8>),
    Prompt(String),
    Typed(String, String),
    Asked(Request),
}

#[derive(Clone, Copy, PartialEq)]
enum Refuses {
    Nothing,
    Files,
    Restart,
}

struct Pair {
    folder: PathBuf,
    key: Key,
    uplink: Entity<Uplink>,
    nucleus: Entity<Session>,
    events: UnboundedReceiver<NetEvent>,
    heard: Receiver<Heard>,
}

fn catalog(tab: &str, running: bool) -> Catalog {
    let tab = RemoteTab {
        id: tab.into(),
        kind: Kind::Agent,
        running,
        failed: !running,
        chat: true,
        nucleus: true,
        ..Default::default()
    };
    let nucleus = RemoteNucleus { tab: Some(tab), ..Default::default() };
    let workspace = RemoteWorkspace {
        id: "garden".into(),
        name: "Garden".into(),
        open: true,
        nucleus: Some(nucleus),
        ..Default::default()
    };
    Catalog { workspaces: vec![workspace], control: true, ..Default::default() }
}

fn other_computer(listener: TcpListener, identity: Identity, refuses: Refuses) -> Receiver<Heard> {
    let (tell, heard) = channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mode = wire::read_preamble(&mut stream).unwrap();
        assert!(mode == Mode::Session);
        let (mut reader, mut writer) = wire::accept(stream, &identity, mode, |_| true).unwrap().split().unwrap();
        let mut write = |message: Message| writer.write(&protocol::message(&message)).unwrap();
        write(Message::Hello(Hello { name: "shed".into(), protocol: PROTOCOL, ..Default::default() }));
        let mut files: HashMap<u64, (String, Vec<u8>)> = HashMap::new();
        while let Ok(bytes) = reader.read() {
            match protocol::decode(&bytes) {
                Some(Frame::Input(tab, data)) => {
                    let _ = tell.send(Heard::Typed(tab, String::from_utf8(data).unwrap()));
                }
                Some(Frame::Chunk(id, data)) => files.get_mut(&id).unwrap().1.extend(data),
                Some(Frame::Message(Message::Request { id, request: Request::Attach { name, .. } })) => {
                    files.insert(id, (name, Vec::new()));
                }
                Some(Frame::Message(Message::Sent { id })) => {
                    let (name, data) = files.remove(&id).unwrap();
                    let response = match refuses == Refuses::Files && name.ends_with(".mp4") {
                        true => Response::Failed { reason: "The disk is full.".into() },
                        false => Response::Attached { text: format!("'/there/{name}'") },
                    };
                    write(Message::Response { id, response });
                    let _ = tell.send(Heard::File(name, data));
                }
                Some(Frame::Message(Message::Request { id, request: Request::Nucleus { workspace, action } })) => {
                    assert_eq!(workspace, "Garden");
                    let NucleusAction::Restart { fresh: false, prompt: Some(prompt) } = action else {
                        panic!("{action:?}")
                    };
                    let response = match refuses {
                        Refuses::Restart => Response::Failed { reason: "It has no agent.".into() },
                        _ => Response::Done,
                    };
                    write(Message::Response { id, response });
                    let _ = tell.send(Heard::Prompt(prompt));
                }
                Some(Frame::Message(Message::Request { id, request })) => {
                    let response = match &request {
                        Request::News { .. } => Response::Done,
                        _ => Response::Answer { value: "no project".into() },
                    };
                    write(Message::Response { id, response });
                    let _ = tell.send(Heard::Asked(request));
                }
                _ => {}
            }
        }
    });
    heard
}

fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(found) = ready() {
            return found;
        }
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Pair {
    fn new(refuses: Refuses, cx: &mut TestAppContext) -> Pair {
        cx.executor().allow_parking();
        let folder = std::env::temp_dir().join("nucli-tests").join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("beds.png"), b"picture").unwrap();
        std::fs::write(folder.join("tour.mp4"), vec![7; 300000]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let there = Identity::generate();
        let key = there.public;
        let heard = other_computer(listener, there, refuses);
        let (tell, mut events) = futures::channel::mpsc::unbounded();
        let shared = Shared::new(Identity::generate(), Hello { protocol: PROTOCOL, ..Default::default() }, tell);
        assert!(net::dial(key, vec![address.to_string()], address.port(), &shared));
        let connection = wait("connection", || match events.try_recv() {
            Ok(NetEvent::Connected(connection)) => Some(connection),
            _ => None,
        });
        let uplink = cx.update(|cx| {
            let mut settings = Settings::default();
            settings.uplink.enabled = true;
            cx.set_global(settings);
            store::init(cx);
            crate::ui::refresh_theme(cx);
            let uplink = cx.new(|_| Uplink::new(shared, Vec::new(), None, folder.join("uplink.json")));
            cx.set_global(UplinkHandle(uplink.clone()));
            uplink
        });
        let nucleus = uplink.update(cx, |uplink, cx| {
            let link = Link {
                conn: connection.id,
                hello: connection.hello,
                address,
                initiator: true,
                outbox: connection.outbox,
                routes: connection.routes,
                catalog: Some(catalog("nucleus", false).into()),
                sent: None,
            };
            uplink.outboxes.lock().unwrap().insert(key, link.outbox.clone());
            uplink.links.insert(key, link);
            let workspace = uplink.open_remote(key, "Garden", cx);
            let store = store::store(cx).read(cx);
            let tab = store.workspace(&workspace).unwrap().nucleus.tab.clone().unwrap();
            store.session(&tab).unwrap().clone()
        });
        Pair { folder, key, uplink, nucleus, events, heard }
    }

    fn send(&mut self, text: &str, cx: &mut TestAppContext) {
        let files = vec![self.folder.join("tour.mp4"), self.folder.join("beds.png")];
        self.nucleus.update(cx, |session, cx| {
            session.composer(cx).update(cx, |composer, cx| composer.insert(text, cx));
            session.attach(files, cx);
            session.send_chat(cx);
        });
    }

    fn hear(&mut self, cx: &mut TestAppContext) -> Vec<Heard> {
        let mut all = Vec::new();
        while !matches!(all.last(), Some(Heard::Prompt(_) | Heard::Typed(..))) {
            let next = wait("word from the other computer", || {
                self.pump(cx);
                self.heard.try_recv().ok()
            });
            all.push(next);
        }
        all
    }

    fn pump(&mut self, cx: &mut TestAppContext) {
        while let Ok(event) = self.events.try_recv() {
            self.uplink.update(cx, |uplink, cx| uplink.handle(event, cx));
        }
        cx.run_until_parked();
    }

    fn is_back(&mut self, text: &str, cx: &mut TestAppContext) {
        let (tour, beds) = (self.folder.join("tour.mp4"), self.folder.join("beds.png"));
        let text = format!("{text}\n\n{}", beds.display());
        wait("message in the input", || {
            self.pump(cx);
            self.nucleus.update(cx, |session, cx| {
                let back = session.composer(cx).read(cx).text == text;
                (back && session.attached(cx) == [tour.clone(), beds.clone()]).then_some(())
            })
        });
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[gpui::test]
fn a_picture_and_a_video_reach_a_stopped_nucleus_of_a_paired_computer(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.send("Compare the beds", cx);
    let heard = pair.hear(cx);
    assert_eq!(heard.last(), Some(&Heard::Prompt("Compare the beds\n\n'/there/tour.mp4'\n\n/there/beds.png".into())));
    assert!(heard.contains(&Heard::File("beds.png".into(), b"picture".to_vec())));
    assert!(heard.contains(&Heard::File("tour.mp4".into(), vec![7; 300000])));
    pair.nucleus.update(cx, |session, cx| {
        assert_eq!(session.composer(cx).read(cx).text, "");
        assert!(session.attached(cx).is_empty());
    });
}

#[gpui::test]
fn files_reach_a_nucleus_that_starts_again_while_they_are_on_their_way(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.send("Compare the beds", cx);
    let key = pair.key;
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("next", true), cx));
    let heard = pair.hear(cx);
    let Some(Heard::Typed(tab, text)) = heard.last() else { panic!("{heard:?}") };
    assert_eq!(tab, "next");
    assert!(text.contains("Compare the beds") && text.contains("/there/tour.mp4") && text.contains("/there/beds.png"));
}

#[gpui::test]
fn a_message_comes_back_whole_when_the_other_computer_refuses_a_file(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Files, cx);
    pair.send("Compare the beds", cx);
    pair.is_back("Compare the beds", cx);
    assert!(pair.heard.try_iter().all(|heard| matches!(heard, Heard::File(..))));
}

#[gpui::test]
fn a_message_comes_back_whole_when_the_other_computer_cannot_start_its_nucleus(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Restart, cx);
    pair.send("Compare the beds", cx);
    pair.is_back("Compare the beds", cx);
}

#[gpui::test]
fn a_running_agent_gets_a_message_with_all_its_files_or_not_at_all(cx: &mut TestAppContext) {
    for refuses in [Refuses::Nothing, Refuses::Files] {
        let mut pair = Pair::new(refuses, cx);
        let key = pair.key;
        pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
        pair.send("Compare the beds", cx);
        if refuses == Refuses::Files {
            pair.is_back("Compare the beds", cx);
            assert!(pair.heard.try_iter().all(|heard| matches!(heard, Heard::File(..))));
            continue;
        }
        let heard = pair.hear(cx);
        let Some(Heard::Typed(tab, text)) = heard.last() else { panic!("{heard:?}") };
        assert_eq!(tab, "nucleus");
        assert!(text.contains("'/there/tour.mp4'\r\r/there/beds.png"), "{text:?}");
    }
}

#[gpui::test]
fn a_remote_nucleus_chat_opens_media_of_every_project(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let found = |path: &str, cx: &mut TestAppContext| {
        pair.nucleus.read_with(cx, |session, cx| crate::chat::media::there(session, 0, path, cx))
    };
    let film = "/home/sam/film/trailer.mp4";
    assert_eq!(found(film, cx), Ok(PathBuf::from(film)));
    assert!(found("cut/trailer.mp4", cx).is_err());
    pair.nucleus.update(cx, |session, _| {
        let target = crate::terminal::links::Target::File(PathBuf::from(film), None);
        session.chat.links = std::rc::Rc::new(HashMap::from([("cut/trailer.mp4".to_string(), target)]));
    });
    assert_eq!(found("cut/trailer.mp4", cx), Ok(PathBuf::from(film)));
    let key = pair.key;
    pair.uplink.update(cx, |uplink, _| {
        let catalog = uplink.links.get_mut(&key).unwrap().catalog.as_mut().unwrap();
        std::sync::Arc::make_mut(catalog).control = false;
    });
    assert_eq!(found(film, cx), Err(super::files::OUTSIDE.to_string()));
}

#[gpui::test]
fn a_message_from_a_paired_computer_waits_for_a_nucleus_that_starts_or_runs(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let wake = |text: &str| NucleusAction::Restart { fresh: false, prompt: Some(text.into()) };
    cx.update(|cx| {
        let store = store::store(cx);
        let nucleus = pair.nucleus.read(cx).id.clone();
        let (id, name) = store.update(cx, |store, _| {
            let workspace = &mut store.workspaces[0];
            workspace.uplink = Some(true);
            (workspace.id.clone(), workspace.name.clone())
        });
        assert!(super::nucleus::act(&name, wake("Nobody runs it"), cx).is_err());

        store.update(cx, |store, _| store.workspace_mut(&id).unwrap().nucleus.starting = true);
        super::nucleus::act(&name, wake("Compare the beds"), cx).unwrap();
        super::nucleus::act(&name, wake("And the paths"), cx).unwrap();
        let saved = store.read(cx).workspace(&id).unwrap().nucleus.saved.clone().unwrap();
        let texts: Vec<&str> = saved.waiting.iter().map(|waiting| waiting.text.as_str()).collect();
        assert_eq!(texts, ["Compare the beds", "And the paths"]);

        store.update(cx, |store, _| {
            let state = &mut store.workspace_mut(&id).unwrap().nucleus;
            (state.starting, state.tab) = (false, Some(nucleus.clone()));
        });
        pair.nucleus.update(cx, |session, _| session.exit = None);
        super::nucleus::act(&name, wake("Water them"), cx).unwrap();
        assert_eq!(store.read(cx).workspace(&id).unwrap().nucleus.tab, Some(nucleus));
        assert_eq!(pair.nucleus.read(cx).chat.held_texts(), ["Water them"]);
    });
    pair.pump(cx);
    assert!(pair.heard.try_recv().is_err());
}

impl Pair {
    fn home(&self, cx: &mut TestAppContext) -> String {
        let nucleus = self.nucleus.read_with(cx, |session, _| session.id.clone());
        cx.update(|cx| {
            store::store(cx).update(cx, |store, _| {
                let home = &mut store.workspaces[0];
                home.name = "Personal".into();
                home.nucleus.tab = Some(nucleus);
                home.id.clone()
            })
        })
    }

    fn receive(&self, wish: Option<RemoteConnection>, cx: &mut TestAppContext) {
        let mut catalog = catalog("nucleus", true);
        catalog.workspaces[0].connections = wish.into_iter().collect();
        self.uplink.update(cx, |uplink, cx| uplink.receive_catalog(self.key, catalog, cx));
    }

    fn mark(&self, home: &str, cx: &mut TestAppContext) -> Option<bool> {
        let computer = wire::encode_key(&self.key);
        cx.update(|cx| store::store(cx).read(cx).connection(home, Some(&computer), "garden").map(|mark| mark.agreed))
    }

    fn connect(&self, home: &str, agreed: bool, cx: &mut TestAppContext) {
        let mark = Connection {
            workspace: home.into(),
            computer: Some(wire::encode_key(&self.key)),
            other: "garden".into(),
            name: "Garden".into(),
            agreed,
        };
        cx.update(|cx| store::store(cx).update(cx, |store, cx| store.connect(mark, "shed", cx)));
    }

    fn told(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.nucleus.update(cx, |session, _| std::mem::take(&mut session.inbox))
    }

    fn run(&mut self, words: &str, cx: &mut TestAppContext) -> Option<Result<String, String>> {
        let nucleus = self.nucleus.read_with(cx, |session, _| session.id.clone());
        let words: Vec<String> = words.split_whitespace().map(String::from).collect();
        let answer = cx.update(|cx| crate::control::route(&nucleus, &words, cx))?;
        let (tell, told) = channel();
        std::thread::spawn(move || tell.send(answer()));
        Some(wait("answer", || {
            self.pump(cx);
            told.try_recv().ok()
        }))
    }
}

fn wish(workspace: &str, agreed: bool) -> Option<RemoteConnection> {
    Some(RemoteConnection { workspace: workspace.into(), agreed })
}

#[gpui::test]
fn a_connection_needs_both_sides_and_ends_when_one_side_removes_it(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    pair.connect(&home, false, cx);
    pair.receive(None, cx);
    assert_eq!(pair.mark(&home, cx), Some(false));
    assert!(pair.told(cx).is_empty());

    pair.receive(wish(&home, true), cx);
    assert_eq!(pair.mark(&home, cx), Some(true));
    let told = pair.told(cx);
    assert!(told.len() == 1 && told[0].contains("connected this workspace with Garden on "), "{told:?}");

    pair.receive(None, cx);
    assert_eq!(pair.mark(&home, cx), None);
    assert!(pair.told(cx)[0].contains("disconnected"));

    pair.connect(&home, true, cx);
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(pair.key, Catalog::default(), cx));
    assert_eq!(pair.mark(&home, cx), Some(true));
}

#[gpui::test]
fn a_question_waits_for_a_yes_and_a_no_goes_back(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    pair.receive(wish(&home, true), cx);
    assert!(pair.uplink.read_with(cx, |uplink, cx| uplink.asks(cx)).is_empty());
    pair.receive(wish(&home, false), cx);
    let asks = pair.uplink.read_with(cx, |uplink, cx| uplink.asks(cx));
    assert_eq!(asks.iter().map(|ask| ask.name.as_str()).collect::<Vec<_>>(), ["Garden"]);
    assert!(pair.told(cx).is_empty());

    let id = asks[0].id();
    cx.update(|cx| connections::answer(&home, &id, false, cx)).unwrap();
    let heard = wait("refusal", || {
        pair.pump(cx);
        pair.heard.try_recv().ok()
    });
    assert_eq!(heard, Heard::Asked(Request::Refused { workspace: "garden".into(), by: home.clone() }));
    assert_eq!(pair.mark(&home, cx), None);

    cx.update(|cx| connections::answer(&home, &id, true, cx)).unwrap();
    assert_eq!(pair.mark(&home, cx), Some(true));
    assert!(cx.update(|cx| connections::answer(&home, &id, true, cx)).is_none());
}

#[gpui::test]
fn a_nucleus_reads_in_a_connected_workspace_of_a_paired_computer(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    assert!(pair.run("workspaces", cx).is_none() && pair.run("tabs -w garden", cx).is_none());
    pair.connect(&home, false, cx);
    assert!(pair.run("workspaces", cx).is_none() && pair.run("tabs -w garden", cx).is_none());

    pair.connect(&home, true, cx);
    let computer = pair.uplink.read_with(cx, |uplink, _| connections::slug(&uplink.device_name(&pair.key)));
    assert_eq!(pair.run("tabs -w garden", cx), Some(Ok(format!("{computer}/garden:\nno project"))));
    let command = Request::Command { workspace: "garden".into(), from: home.clone(), args: vec!["tabs".into()] };
    assert_eq!(pair.heard.try_recv(), Ok(Heard::Asked(command)));
    assert!(pair.run("workspaces", cx).unwrap().unwrap().contains(" · online · "));
    assert!(pair.run("close abc -w garden", cx).unwrap().is_ok());
    let Ok(Heard::Asked(Request::Command { args, .. })) = pair.heard.try_recv() else { panic!() };
    assert_eq!(args, ["close", "abc"]);
    assert!(pair.run("tabs -w barn", cx).unwrap().unwrap_err().contains("nucli workspaces"));
    assert!(pair.run("tabs", cx).is_none());
    assert!(pair.heard.try_recv().is_err());

    let conn = pair.uplink.read_with(cx, |uplink, _| uplink.links[&pair.key].conn);
    pair.uplink.update(cx, |uplink, cx| uplink.closed(conn, cx));
    assert!(pair.run("workspaces", cx).unwrap().unwrap().contains("offline since"));
    assert!(pair.run("projects -w garden", cx).unwrap().unwrap().contains("this is from then"));
    assert!(pair.run("send abc hi -w garden", cx).unwrap().unwrap_err().contains("nothing was done"));
    pair.told(cx);
    pair.receive(wish(&home, true), cx);
    cx.run_until_parked();
    assert!(pair.told(cx).iter().any(|line| line.contains("is online again")));
}

#[gpui::test]
fn an_agent_led_from_a_paired_computer_reports_there_once(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    pair.connect(&home, true, cx);
    pair.told(cx);
    let garden = connections::End { computer: Some(wire::encode_key(&pair.key)), id: "garden".into() };
    let agent = pair.nucleus.update(cx, |session, _| {
        session.guest = Some(garden.clone());
        session.id.clone()
    });
    let conn = pair.uplink.read_with(cx, |uplink, _| uplink.links[&pair.key].conn);
    let link = pair.uplink.update(cx, |uplink, _| uplink.links.remove(&pair.key).unwrap());
    let report = |text: &str, cx: &mut TestAppContext| {
        cx.update(|cx| store::store(cx).update(cx, |store, cx| store.report(&agent, text, cx)));
        cx.run_until_parked();
    };
    report("Claude finished", cx);
    let letters = |cx: &mut TestAppContext| cx.update(|cx| store::store(cx).read(cx).letters.len());
    assert_eq!(letters(cx), 1);
    assert!(pair.told(cx).is_empty() && pair.heard.try_recv().is_err());

    assert_eq!(link.conn, conn);
    pair.uplink.update(cx, |uplink, _| uplink.links.insert(pair.key, link));
    pair.receive(wish(&home, true), cx);
    wait("arrival", || {
        pair.pump(cx);
        (letters(cx) == 0).then_some(())
    });
    let Ok(Heard::Asked(Request::News { id, workspace, from, news })) = pair.heard.try_recv() else { panic!() };
    assert_eq!((workspace.as_str(), &from, news.text.as_str()), ("garden", &home, "Claude finished"));
    assert!(pair.heard.try_recv().is_err());

    for _ in 0..2 {
        let (id, garden, news) = (id.clone(), garden.clone(), news.clone());
        pair.uplink.update(cx, |uplink, cx| uplink.hear(id, home.clone(), garden, news, cx));
        cx.run_until_parked();
    }
    let told = pair.told(cx);
    assert!(told.len() == 1 && told[0].contains("/garden`"), "{told:?}");

    pair.receive(None, cx);
    assert_eq!(pair.nucleus.read_with(cx, |session, _| session.guest.clone()), None);
}

#[gpui::test]
fn a_guest_works_within_the_rules_of_the_other_workspace(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    pair.nucleus.update(cx, |session, _| session.exit = None);
    cx.update(|cx| {
        let ask = |words: &[&str], cx: &mut gpui::App| {
            let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
            crate::control::guest(&home, Some("key"), "garden", &words, cx)()
        };
        assert!(ask(&["new", "Water the beds"], cx).unwrap_err().contains("--direct"));
        assert!(ask(&["new", "--direct", "Water the beds"], cx).unwrap_err().contains("agent profile"));
        assert!(ask(&["idea", "add", "beds", "Beds"], cx).is_ok());
        let ideas = &store::store(cx).read(cx).workspace(&home).unwrap().nucleus.ideas;
        assert!(ideas.iter().any(|idea| idea.id == "beds"));

        let hidden =
            crate::persist::Note { name: "barn".into(), workspace: Some("/barn".into()), ..Default::default() };
        store::store(cx).update(cx, |store, cx| store.set_note(&home, hidden, cx));
        assert!(!ask(&["notes"], cx).unwrap().contains("barn"));
    });
}

#[gpui::test]
fn a_talk_waits_for_its_answer_and_ends_after_three_rounds(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    pair.connect(&home, true, cx);
    pair.receive(wish(&home, true), cx);
    pair.told(cx);
    let garden = connections::End { computer: Some(wire::encode_key(&pair.key)), id: "garden".into() };
    let hears = |pair: &Pair, id: &str, later: bool, cx: &mut TestAppContext| {
        let news = protocol::News { talk: Some(id.into()), later, report: Some("Dry.".into()), ..Default::default() };
        let (letter, from, home) = (uuid::Uuid::new_v4().to_string(), garden.clone(), home.clone());
        pair.uplink.update(cx, |uplink, cx| uplink.hear(letter, home, from, news, cx));
        cx.run_until_parked();
        pair.told(cx)
    };

    assert!(pair.run("talk garden how is the soil", cx).unwrap().unwrap().starts_with("Asked Garden on "));
    let Ok(Heard::Asked(Request::Command { args, .. })) = pair.heard.try_recv() else { panic!() };
    let [command, id, text] = args.as_slice() else { panic!("{args:?}") };
    assert_eq!((command.as_str(), text.as_str()), ("talk", "how is the soil"));
    assert!(pair.run("talk garden and now", cx).unwrap().unwrap_err().contains("waits for its answer"));

    assert!(hears(&pair, "other", false, cx).is_empty());
    let works = hears(&pair, id, true, cx);
    assert!(works.len() == 1 && works[0].contains("works on it"), "{works:?}");
    assert!(pair.run("talk garden and now", cx).unwrap().unwrap_err().contains(&format!("--on {id}")));
    assert!(hears(&pair, id, false, cx)[0].contains("> Dry."));
    assert!(hears(&pair, id, false, cx).is_empty());

    for _ in 0..2 {
        assert!(pair.run(&format!("talk garden --on {id} sure"), cx).unwrap().is_ok());
        assert_eq!(hears(&pair, id, false, cx).len(), 1);
    }
    for words in [format!("talk garden --on {id} sure"), "talk garden another".into()] {
        assert!(pair.run(&words, cx).unwrap().unwrap_err().contains("3 times"), "{words}");
    }
    pair.nucleus.update(cx, |session, _| session.wrote = true);
    assert!(pair.run("talk garden another", cx).unwrap().is_ok());
}

#[gpui::test]
fn a_turn_started_by_another_workspace_waits_for_the_user_with_what_matters(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    pair.connect(&home, true, cx);
    pair.receive(wish(&home, true), cx);
    pair.told(cx);
    let computer = wire::encode_key(&pair.key);
    let asks = |id: &str, text: &str, cx: &mut TestAppContext| {
        let words = ["talk", id, text].map(String::from);
        cx.update(|cx| crate::control::guest(&home, Some(&computer), "garden", &words, cx)())
    };
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    let refuses = |pair: &mut Pair, words: &str, cx: &mut TestAppContext| matches!(pair.run(words, cx), Some(Err(error)) if error.contains("Garden on ") && error.contains("Not done"));
    let types = |pair: &Pair, cx: &mut TestAppContext| {
        let lines = pair.told(cx);
        cx.update(|cx| store::store(cx).update(cx, |store, cx| store.talks_typed(&nucleus, &lines, cx)));
        lines
    };
    let arrives = |pair: &mut Pair, cx: &mut TestAppContext| {
        wait("letter", || {
            pair.pump(cx);
            pair.heard.try_iter().find_map(|heard| match heard {
                Heard::Asked(Request::News { news, .. }) => Some(news),
                _ => None,
            })
        })
    };
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..2 {
            cx.update(|cx| connections::talks::settle(Duration::ZERO, cx));
        }
    };

    pair.nucleus.update(cx, |session, _| session.exit = Some(None));
    assert!(asks("a1", "Land it", cx).unwrap_err().contains("No Nucleus runs there"));
    pair.nucleus.update(cx, |session, _| session.exit = None);
    assert!(asks("a 1", "Land it", cx).is_err());
    assert!(asks("a1", "Land it", cx).is_ok());
    let held =
        ["land ab", "open /work", "keys ab y", "idea answer a b c", "idea remove a", "talk garden hi", "new -w garden"];
    assert!(!refuses(&mut pair, held[0], cx));
    assert!(types(&pair, cx)[0].ends_with("\n> Land it"));
    for words in held {
        assert!(refuses(&mut pair, words, cx), "{words}");
    }
    for words in ["tabs", "idea add beds Beds", "review Done", "send ab go"] {
        assert_eq!(pair.run(words, cx), None, "{words}");
    }

    settle(cx);
    assert!(types(&pair, cx)[0].contains("still waits for your answer"));
    settle(cx);
    assert!(pair.told(cx).is_empty());

    assert!(pair.run("reply a1 --later soon", cx).unwrap().unwrap_err().contains("Nobody works on it"));
    cx.update(|cx| {
        let words = ["idea", "add", "beds", "Beds"].map(String::from);
        crate::control::as_nucleus(&nucleus, &words, cx).unwrap();
    });
    let step = |idea: &mut crate::ideas::Idea| {
        let event =
            crate::ideas::Event::Blocker { id: "seeds".into(), text: "No seeds".into(), summary: String::new() };
        idea.log.push(crate::ideas::Entry { at: 9, time: 9, by: crate::ideas::Actor::Nucleus, event });
    };
    let beds = |change: &dyn Fn(&mut crate::ideas::Idea), cx: &mut TestAppContext| {
        cx.update(|cx| {
            crate::ideas::change(&home, cx, |nucleus| {
                let idea = nucleus.ideas.iter_mut().find(|idea| idea.id == "beds").unwrap();
                assert_eq!(idea.talk.as_deref(), Some("a1"));
                change(idea);
                Ok(())
            })
            .unwrap()
        })
    };
    beds(&step, cx);
    let told = pair.run("reply a1 it grows", cx).unwrap().unwrap();
    assert!(told.contains("did not count as the last word"), "{told}");
    let sent = arrives(&mut pair, cx);
    assert!(sent.later && sent.report.as_deref() == Some("it grows"), "{sent:?}");
    settle(cx);
    assert!(pair.told(cx).is_empty());

    beds(&|idea| crate::ideas::set_status(idea, crate::ideas::Status::Done), cx);
    settle(cx);
    let sent = arrives(&mut pair, cx);
    assert!(sent.handled && !sent.later, "{sent:?}");
    assert!(pair.run("reply a1 done", cx).unwrap().unwrap_err().contains("is answered"));

    assert!(refuses(&mut pair, "land ab", cx));
    pair.nucleus.update(cx, |session, _| session.wrote = true);
    assert_eq!(pair.run("land ab", cx), None);

    assert!(asks("a1", "Sure?", cx).is_ok());
    assert!(types(&pair, cx)[0].contains("asks again"));
    assert!(pair.run("reply a1 yes", cx).unwrap().is_ok());
    assert!(refuses(&mut pair, "land ab", cx));
    let answered = "[nucli] idea beds: the user answered question land: Yes".to_string();
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.talks_typed(&nucleus, &[answered], cx)));
    assert_eq!(pair.run("land ab", cx), None);
}

#[gpui::test]
fn a_paired_computer_reads_only_what_is_connected_and_shared(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let computer = wire::encode_key(&pair.key);
    let project =
        |name: &str, uplink| store::Project { uplink, ..store::Project::new(PathBuf::from("/work").join(name)) };
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            store.workspaces[0].projects = vec![project("beds", None), project("diary", Some(false))];
        });
        assert!(!connections::admits(&home, &computer, "garden", cx));
    });
    pair.connect(&home, false, cx);
    assert!(!cx.update(|cx| connections::admits(&home, &computer, "garden", cx)));
    pair.connect(&home, true, cx);
    cx.update(|cx| {
        assert!(connections::admits(&home, &computer, "garden", cx));
        assert!(!connections::admits(&home, &computer, "barn", cx));
        for from in [Some(computer.as_str()), None] {
            let ask = |words: &str, cx: &mut gpui::App| {
                let words: Vec<String> = words.split(' ').map(String::from).collect();
                crate::control::guest(&home, from, "garden", &words, cx)()
            };
            let seen = ask("projects", cx).unwrap();
            assert!(seen.contains("beds") && !seen.contains("diary"), "{seen}");
            assert!(!ask("tabs", cx).unwrap().contains("diary"));
            assert!(ask("notes", cx).is_ok() && ask("idea tree", cx).is_ok());
            assert!(ask("workspaces", cx).is_err() && ask("launch", cx).is_err());
        }
        store::store(cx).update(cx, |store, _| store.workspaces[0].uplink = Some(false));
        assert!(!connections::admits(&home, &computer, "garden", cx));
    });
}

#[gpui::test]
fn enter_waits_while_the_other_computer_is_away(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let key = pair.key;
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
    let online = |online: bool, cx: &mut TestAppContext| {
        pair.nucleus.update(cx, |session, _| session.remote.as_mut().unwrap().online = online);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    };
    let typed = |what: &str| {
        wait(what, || match pair.heard.try_recv() {
            Ok(Heard::Typed(_, text)) => Some(text),
            _ => None,
        })
    };
    pair.nucleus.update(cx, |session, cx| session.type_message("Water the beds", cx));
    assert!(typed("text").contains("Water the beds"));
    online(false, cx);
    pair.nucleus.update(cx, |session, cx| session.type_message("Then rest", cx));
    online(false, cx);
    std::thread::sleep(Duration::from_millis(100));
    assert!(pair.heard.try_recv().is_err());
    online(true, cx);
    assert_eq!(typed("enter"), "\r");
    assert!(typed("next text").contains("Then rest"));
}

#[gpui::test]
fn a_file_of_the_other_computer_goes_into_its_terminal_by_path(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let key = pair.key;
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
    let plan = PathBuf::from("/home/sam/garden/my plan.md");
    pair.nucleus.update(cx, |session, cx| session.type_project_file(&plan, cx));
    assert_eq!(pair.hear(cx), [Heard::Typed("nucleus".into(), "'/home/sam/garden/my plan.md' ".into())]);
}
