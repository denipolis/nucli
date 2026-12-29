use std::collections::HashMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AppContext, BorrowAppContext, Entity, TestAppContext};
use serde_json::{Value, json};

use super::devices::{self, Device};
use super::history;
use super::net::{self, NetEvent, Outbox, Server, Shared};
use super::network::{Member, Met, Network, Role, Signer};
use super::protocol::{
    self, Action, Catalog, ChatMessage, ChatRole, Frame, Hello, Message, NucleusAction, PROTOCOL, RemoteChat,
    RemoteConversation, RemoteLauncher, RemoteNucleus, RemoteProject, RemoteTab, RemoteWorkspace, Request, Response,
    Step, TabAction,
};
use super::roster::Roster;
use super::wire::{self, Identity, Key, Mode};
use super::{Link, Uplink, UplinkHandle};
use crate::persist::View;
use crate::session::{Kind, Session};
use crate::settings::{Settings, SettingsError};
use crate::store;

#[derive(Debug, PartialEq)]
enum Heard {
    File(String, Vec<u8>),
    Prompt(String),
    Typed(String, String),
    Asked(Request),
    Answered(Response),
    Sending(u64),
    Opened(String),
    Piece(Vec<u8>),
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

fn planted(project: &str) -> RemoteConversation {
    let title = format!("Plan {project}");
    RemoteConversation { id: project.into(), title, project: project.into(), cwd: project.into(), ..Default::default() }
}

fn other_computer(listener: TcpListener, identity: Identity, refuses: Refuses) -> Receiver<Heard> {
    let (tell, heard) = channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mode = wire::read_preamble(&mut stream).unwrap();
        assert!(mode == Mode::Session);
        let (mut reader, mut writer) = wire::accept(stream, &identity, mode, |_| true).unwrap().split().unwrap();
        let mut send = |frame: Vec<u8>| writer.write(&frame).unwrap();
        send(protocol::message(&Message::Hello(Hello {
            name: "shed".into(),
            protocol: PROTOCOL,
            ..Default::default()
        })));
        let mut files: HashMap<u64, (String, Vec<u8>)> = HashMap::new();
        while let Ok(bytes) = reader.read() {
            match protocol::decode(&bytes) {
                Some(Frame::Input(tab, data)) => {
                    let _ = tell.send(Heard::Typed(tab, String::from_utf8(data).unwrap()));
                }
                Some(Frame::Chunk(id, data)) => match files.get_mut(&id) {
                    Some(file) => file.1.extend(data),
                    None => drop(tell.send(Heard::Piece(data))),
                },
                Some(Frame::Message(Message::Opened { tab })) => {
                    let _ = tell.send(Heard::Opened(tab));
                }
                Some(Frame::Message(Message::Sending { size, .. })) => {
                    let _ = tell.send(Heard::Sending(size));
                }
                Some(Frame::Message(Message::Request {
                    id,
                    request: Request::Attach { name, .. } | Request::Upload { name, .. },
                })) => {
                    files.insert(id, (name, Vec::new()));
                }
                Some(Frame::Message(Message::Sent { id })) => {
                    let (name, data) = files.remove(&id).unwrap();
                    let response = match refuses == Refuses::Files && name.ends_with(".mp4") {
                        true => Response::Failed { reason: "The disk is full.".into() },
                        false => Response::Attached { text: format!("'/there/{name}'") },
                    };
                    let _ = tell.send(Heard::File(name, data));
                    send(protocol::message(&Message::Response { id, response }));
                }
                Some(Frame::Message(Message::Request { id, request: Request::Nucleus { workspace, action } }))
                    if !matches!(action, NucleusAction::Board { .. }) =>
                {
                    assert_eq!(workspace, "Garden");
                    let NucleusAction::Restart { fresh: false, prompt: Some(prompt) } = action else {
                        panic!("{action:?}")
                    };
                    let response = match refuses {
                        Refuses::Restart => Response::Failed { reason: "It has no agent.".into() },
                        _ => Response::Done,
                    };
                    let _ = tell.send(Heard::Prompt(prompt));
                    send(protocol::message(&Message::Response { id, response }));
                }
                Some(Frame::Message(Message::Request { id, request })) => {
                    let _ = tell.send(Heard::Asked(request.clone()));
                    let response = match &request {
                        Request::Tab { action: TabAction::React { .. }, .. } => match refuses {
                            Refuses::Nothing => Response::Done,
                            _ => Response::Failed { reason: "This message takes no reaction.".into() },
                        },
                        Request::Post { .. } | Request::Act { .. } => Response::Done,
                        Request::History => {
                            Response::History { conversations: ["/work/beds", "/work/pond"].map(planted).to_vec() }
                        }
                        Request::Download { part: Some((from, count)), .. } => {
                            send(protocol::chunk(id, &vec![*from as u8; *count as usize]));
                            Response::Done
                        }
                        Request::Download { project, .. } if project == crate::kept::FOLDER => {
                            send(protocol::chunk(id, b"picture"));
                            Response::Done
                        }
                        Request::Step { step: Step::Task { .. } } => Response::Answer {
                            value: json!({ "manifest": { "name": "beds" }, "root": "a".repeat(40), "project": "/work/beds" }),
                        },
                        Request::Step { step: Step::Look { path, .. } } if path.ends_with("shop") => {
                            Response::Answer { value: json!({ "path": path, "name": "shop", "folder": true }) }
                        }
                        Request::Step { step: Step::Box { path } } => {
                            let packed = format!("{path}.tar");
                            crate::pack::archive(path.as_ref(), packed.as_ref()).unwrap();
                            Response::Answer { value: packed.into() }
                        }
                        Request::Fetch { path } => {
                            send(protocol::chunk(id, &std::fs::read(path).unwrap()));
                            Response::Done
                        }
                        Request::Step { step: Step::Look { .. } } => Response::Answer {
                            value: json!({ "path": "/there/a", "name": ".profile", "folder": false }),
                        },
                        _ => Response::Answer { value: "no project".into() },
                    };
                    send(protocol::message(&Message::Response { id, response }));
                }
                Some(Frame::Message(Message::Response { response, .. })) => {
                    let _ = tell.send(Heard::Answered(response));
                }
                _ => {}
            }
        }
    });
    heard
}

fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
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
        let roster = Roster::new(Signer::new(&shared.identity), "macos");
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
            let uplink = cx.new(|_| Uplink::new(shared, roster, folder.join("uplink.json")));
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
    cx.run_until_parked();
    pair.nucleus.update(cx, |session, _| {
        let shown: Vec<_> =
            session.chat.outgoing.iter().map(|sent| (sent.text.as_str(), sent.pending_label())).collect();
        assert_eq!(shown, [("Compare the beds\n\nbeds.png tour.mp4", Some("sending"))]);
    });
    let heard = pair.hear(cx);
    assert!(pair.nucleus.read_with(cx, |session, _| session.chat.outgoing.is_empty()));
    assert_eq!(heard.last(), Some(&Heard::Prompt("Compare the beds\n\n/there/tour.mp4\n\n/there/beds.png".into())));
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
fn a_message_on_a_slow_line_is_not_called_lost_before_the_other_computer_had_it(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let key = pair.key;
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
    let looks = |pair: &Pair, cx: &mut TestAppContext| {
        pair.nucleus.update(cx, |session, cx| {
            session.return_unsent(cx);
            (session.chat.outgoing.len(), session.composer(cx).read(cx).text.clone())
        })
    };
    let waits = (1, String::new());
    pair.nucleus.update(cx, |session, _| {
        let mut sent = crate::chat::Sent::new("Rake the beds");
        sent.at = 1;
        session.chat.outgoing = vec![sent];
    });
    assert_eq!(looks(&pair, cx), waits);
    let asked = Heard::Asked(Request::Tab { tab: "nucleus".into(), action: TabAction::Unknown });
    let answered = |pair: &mut Pair, cx: &mut TestAppContext| {
        wait("answer", || {
            pair.pump(cx);
            pair.nucleus.read_with(cx, |session, _| session.chat.reached.filter(|reached| reached.1.is_some()))
        })
    };
    answered(&mut pair, cx);
    assert!(pair.heard.try_iter().any(|heard| heard == asked));
    assert_eq!(looks(&pair, cx), waits);
    pair.nucleus.update(cx, |session, _| session.chat.reached = Some((2, Some(3))));
    assert_eq!(looks(&pair, cx), (0, "Rake the beds".into()));
    cx.run_until_parked();
    assert!(pair.nucleus.read_with(cx, |session, _| session.chat.unsent.is_some()));
    pair.nucleus.update(cx, |session, cx| session.composer(cx).update(cx, |composer, cx| composer.clear(cx)));
    cx.run_until_parked();
    assert!(pair.nucleus.read_with(cx, |session, _| session.chat.unsent.is_none()));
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
        assert!(text.contains("/there/tour.mp4\r\r/there/beds.png"), "{text:?}");
        wait("message typed", || {
            pair.pump(cx);
            cx.executor().advance_clock(Duration::from_secs(1));
            pair.nucleus.update(cx, |session, cx| {
                session.chat.outgoing.iter_mut().for_each(|sent| sent.at = 1);
                session.chat.reached = Some((2, Some(3)));
                session.return_unsent(cx);
                session.chat.outgoing.is_empty().then_some(())
            })
        });
        pair.is_back("Compare the beds", cx);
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

struct Pictures(Entity<Session>);

impl gpui::Render for Pictures {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled, div, px};
        let picture = |line: usize, path: &str| {
            div().h(px(40.0)).child(crate::chat::media::Media {
                index: 0,
                path: path.into(),
                caption: "Garden".into(),
                id: format!("viz-0-{line}"),
                session: self.0.downgrade(),
                hover: None,
            })
        };
        div().child(picture(1, "/home/sam/beds.png")).child(picture(5, "/home/sam/shed.png"))
    }
}

#[gpui::test]
fn every_picture_of_a_message_from_another_computer_opens(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    cx.update(|cx| {
        cx.subscribe(&pair.nucleus, move |_, event, _| {
            if let crate::session::SessionEvent::OpenPath(path, _) = event {
                seen.borrow_mut().push(path.clone());
            }
        })
        .detach();
    });
    let (_, cx) = cx.add_window_view(|_, _| Pictures(pair.nucleus.clone()));
    for y in [8.0, 48.0, 8.0] {
        cx.simulate_click(gpui::point(gpui::px(8.0), gpui::px(y)), Default::default());
    }
    let (beds, shed) = (PathBuf::from("/home/sam/beds.png"), PathBuf::from("/home/sam/shed.png"));
    assert_eq!(*opened.borrow(), [beds.clone(), shed, beds]);
}

fn part(start: usize, count: usize, total: usize) -> RemoteChat {
    let message = |index| ChatMessage {
        role: ChatRole::User,
        text: format!("Bed {index}"),
        mark: index as u64 + 1,
        ..Default::default()
    };
    let messages = (start..start + count).map(message).collect();
    RemoteChat { start, total: Some(total), messages: Some(messages), ..Default::default() }
}

#[gpui::test]
fn a_long_chat_of_another_computer_fills_from_its_end_and_stays(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let tab = pair.nucleus.read_with(cx, |session, _| session.remote.clone().unwrap().tab);
    let receive = |chat: RemoteChat, cx: &mut TestAppContext| {
        pair.uplink.update(cx, |uplink, cx| uplink.receive_chat(pair.key, &tab, chat, cx));
        pair.nucleus.read_with(cx, |session, _| {
            let there = |message: &crate::messages::Message| !message.is_missing();
            let messages = &session.chat.messages;
            assert_eq!(messages.len(), session.chat.marks.len());
            (messages.iter().position(there), messages.last().unwrap().text.clone(), messages.len())
        })
    };
    assert_eq!(receive(part(90, 10, 100), cx), (Some(90), "Bed 99".into(), 100));
    assert_eq!(receive(part(40, 50, 100), cx), (Some(40), "Bed 99".into(), 100));
    let held = pair.nucleus.read_with(cx, |session, _| history::held(&session.chat.marks));
    assert_eq!(held.iter().map(|held| held.1).sum::<usize>(), 60);
    let back = RemoteChat { kept: Some(60), ..part(100, 2, 102) };
    assert_eq!(receive(back, cx), (Some(60), "Bed 101".into(), 102));
    let nothing_new = RemoteChat { kept: Some(60), total: Some(102), ..Default::default() };
    assert_eq!(receive(nothing_new, cx), (Some(60), "Bed 101".into(), 102));
    assert_eq!(receive(RemoteChat { total: None, ..part(0, 3, 3) }, cx), (Some(0), "Bed 2".into(), 3));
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

#[gpui::test]
fn a_nucleus_that_is_turned_off_stops_and_only_its_switch_starts_it_again(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    cx.update(|cx| {
        let store = store::store(cx);
        let nucleus = pair.nucleus.read(cx).id.clone();
        store.update(cx, |store, cx| {
            store.workspaces[0].uplink = Some(true);
            store.follow_nucleus_switch(cx);
            assert_eq!(store.workspace(&home).unwrap().nucleus.tab, Some(nucleus.clone()));
        });
        pair.nucleus.update(cx, |session, _| session.chat.draft = "Water the".into());

        cx.global_mut::<Settings>().nucleus.enabled = false;
        store.update(cx, |store, cx| store.follow_nucleus_switch(cx));
        let state = store.read(cx).workspace(&home).unwrap();
        assert_eq!(state.nucleus.tab, None);
        assert!(!state.nucleus.starting && store.read(cx).session(&nucleus).is_none());
        assert_eq!(state.nucleus.saved.as_ref().unwrap().draft.as_deref(), Some("Water the"));

        let shared = super::nucleus::share(state, store.read(cx), cx);
        assert!(shared.off && shared.tab.is_none());
        for action in [
            NucleusAction::Restart { fresh: false, prompt: Some("Water them".into()) },
            NucleusAction::Restart { fresh: true, prompt: None },
            NucleusAction::Start { profile: "Claude".into() },
        ] {
            let refused = super::nucleus::act("Personal", action, cx).unwrap_err();
            assert!(refused.contains("turned off"), "{refused}");
        }
        store.update(cx, |store, cx| {
            assert!(!store.wake_nucleus(&home, "Water them".into(), cx));
            store.restore_nucleus(&home, cx);
            assert!(!store.workspace(&home).unwrap().nucleus.starting);
            assert!(store.tell_nucleus(&home, "[nucli] the beds are done".into(), cx));
            let saved = store.workspace(&home).unwrap().nucleus.saved.as_ref().unwrap();
            assert_eq!(saved.replies, ["[nucli] the beds are done"]);
        });

        cx.global_mut::<Settings>().nucleus.enabled = true;
        store.update(cx, |store, cx| {
            store.follow_nucleus_switch(cx);
            let nucleus = &store.workspace(&home).unwrap().nucleus;
            assert!(!nucleus.off);
            assert_eq!(nucleus.saved.as_ref().unwrap().draft.as_deref(), Some("Water the"));
        });

        cx.global_mut::<Settings>().agents = vec![crate::agents::AgentProfile {
            id: "rake".into(),
            name: "Rake".into(),
            executable: "true".into(),
            ..Default::default()
        }];
        store.update(cx, |store, cx| {
            let state = store.workspace_mut(&home).unwrap();
            state.closed = true;
            state.nucleus.off = true;
            state.nucleus.profile = Some("rake".into());
            store.follow_nucleus_switch(cx);
            let nucleus = &store.workspace(&home).unwrap().nucleus;
            assert!(!nucleus.off && !nucleus.starting);
        });
    });
}

#[gpui::test]
fn the_nucleus_stays_as_it_is_until_the_user_answers(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    window(&home, cx);
    let changed = json!({ "workspaces": { &home: { "nucleus": { "enabled": false } } } });
    for _ in 0..2 {
        let mut document = changed.as_object().unwrap().clone();
        assert!(cx.update(|cx| crate::settings::hold(&mut document, cx)));
        assert!(document.get("workspaces").is_none(), "{document:?}");
        cx.run_until_parked();
    }
    let (title, detail) = cx.pending_prompt().unwrap();
    assert!(title.contains("Nucleus") && detail.contains("Personal: off"), "{title} {detail}");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt() && cx.update(|cx| crate::nucleus::enabled(&home, cx)));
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

    fn told(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.nucleus.update(cx, |session, _| std::mem::take(&mut session.inbox))
    }

    fn run(&mut self, words: &str, cx: &mut TestAppContext) -> Option<Result<String, String>> {
        let nucleus = self.nucleus.read_with(cx, |session, _| session.id.clone());
        let words: Vec<String> = words.split_whitespace().map(String::from).collect();
        let answer = cx.update(|cx| crate::control::as_routed(&nucleus, &words, cx))?;
        let (tell, told) = channel();
        std::thread::spawn(move || tell.send(answer()));
        Some(wait("answer", || {
            self.pump(cx);
            told.try_recv().ok()
        }))
    }
}

fn shed(cx: &mut TestAppContext, pair: &Pair) -> String {
    let away = super::mirror_id(&pair.key, "rake0001");
    let mut known = catalog("nucleus", true);
    known.projects = vec![RemoteProject { path: "/work/beds".into(), name: "beds".into(), ..Default::default() }];
    known.launchers = vec![RemoteLauncher { name: "claude".into(), agent: true, command: "claude".into() }];
    known.tabs = vec![RemoteTab {
        id: "rake0001".into(),
        kind: Kind::Agent,
        running: true,
        project: "/work/beds".into(),
        ..Default::default()
    }];
    pair.uplink.update(cx, |uplink, cx| {
        let device = Device {
            key: wire::encode_key(&pair.key),
            name: "Shed".into(),
            access: super::Access::Control,
            member: true,
            ..Default::default()
        };
        uplink.roster.devices = vec![device];
        uplink.receive_catalog(pair.key, known, cx);
    });
    away
}

#[gpui::test]
fn commands_reach_a_tab_of_another_computer_by_its_id(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    assert_eq!(pair.run("read rake", cx).unwrap().unwrap(), "no project");
    let asked = |pair: &Pair| match pair.heard.try_recv() {
        Ok(Heard::Asked(Request::Command { from, led, args })) => (from, led, args.join(" ")),
        other => panic!("{other:?}"),
    };
    assert_eq!(asked(&pair), (home.clone(), false, "read rake0001".into()));
    pair.run("send rake water the beds", cx).unwrap().unwrap();
    assert_eq!(asked(&pair), (home.clone(), true, "send rake0001 water the beds".into()));
    let mirror = super::mirror_id(&pair.key, "rake0001");
    cx.update(|cx| assert_eq!(store::store(cx).read(cx).home_of(&mirror), Some(home.as_str())));
    assert!(pair.run("projects shed", cx).unwrap().is_ok());
    assert!(pair.run("projects barn", cx).unwrap().unwrap_err().contains("nucli computers"));
    let listed = pair.run("computers", cx).unwrap().unwrap();
    assert!(listed.contains("shed") && listed.contains("projects beds"), "{listed}");
    assert!(pair.run("tabs", cx).is_none() && pair.run("read zzzz", cx).is_none());
}

fn entry(key: &str, sign: &str, name: &str, role: Role) -> Member {
    Member { key: key.into(), sign: sign.into(), name: name.into(), os: "macos".into(), role }
}

fn joins(uplink: &mut Uplink, host: &Signer, home: &Network, cx: &mut gpui::Context<Uplink>) -> Key {
    uplink.roster.devices = vec![Device { key: host.key.clone(), name: "studio".into(), ..Default::default() }];
    uplink.roster.joining = Some(host.key.clone());
    let key = wire::decode_key(&host.key).unwrap();
    uplink.hear_network(0, key, home.gossip(), cx);
    assert!(uplink.roster.network.is_some() && uplink.roster.joining.is_none());
    key
}

#[gpui::test]
fn a_computer_decides_for_itself_whether_others_work_on_it(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let studio = Signer::new(&Identity::generate());
    let mut home = Network::found(&studio, "studio", "macos");
    pair.uplink.update(cx, |uplink, cx| {
        let (me, sign) = (uplink.me().to_string(), uplink.roster.signer.sign.clone());
        home.add(&studio, entry(&me, &sign, "shed", Role::Both));
        let key = joins(uplink, &studio, &home, cx);
        let state = |uplink: &Uplink| (uplink.role(), uplink.device(&key).unwrap().access);
        assert_eq!(state(uplink), (Role::Both, super::Access::Control));

        uplink.set_role(&me, Role::Controller, cx).unwrap();
        assert!(uplink.roster.gossip().unwrap().closed);
        assert_eq!(state(uplink), (Role::Controller, super::Access::None));
        home.add(&studio, entry(&me, &sign, "shed", Role::Both));
        uplink.hear_network(0, key, home.gossip(), cx);
        assert_eq!(state(uplink), (Role::Controller, super::Access::None));
        assert!(!devices::load(&uplink.path, "macos").1.open);
        uplink.set_role(&me, Role::Both, cx).unwrap();
        assert_eq!(state(uplink), (Role::Both, super::Access::Control));
        home.set_role(&studio, &me, Role::Controller, &Met::new());
        uplink.hear_network(0, key, home.gossip(), cx);
        assert_eq!(state(uplink), (Role::Controller, super::Access::None));
    });
}

#[gpui::test]
fn a_removed_computer_says_who_did_it_and_is_added_again(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let (studio, laptop) = (Signer::new(&Identity::generate()), Signer::new(&Identity::generate()));
    pair.uplink.update(cx, |uplink, cx| {
        let (me, sign) = (uplink.me().to_string(), uplink.roster.signer.sign.clone());
        let mut home = Network::found(&studio, "studio", "macos");
        home.add(&studio, entry(&laptop.key, &laptop.sign, "laptop", Role::Both));
        home.add(&studio, entry(&me, &sign, "macbook", Role::Both));
        let key = joins(uplink, &studio, &home, cx);
        assert!(uplink.roster.lost.is_none() && uplink.roster.devices.len() == 2);

        home.remove(&laptop, &me, &Met::new());
        uplink.hear_network(0, key, home.farewell(), cx);
        let kept = devices::load(&uplink.path, "macos").1;
        assert_eq!(kept.lost.as_ref().unwrap().text, "laptop removed this computer from the network.");
        assert!(uplink.roster.lost == kept.lost && kept.left.is_some() && kept.former.len() == 2);
        assert!(uplink.roster.network.is_none() && uplink.roster.devices.is_empty() && !uplink.roster.open);
        assert!(uplink.lost_computers().is_empty());

        home.add(&studio, entry(&me, &sign, "macbook", Role::Both));
        joins(uplink, &studio, &home, cx);
        assert!(uplink.roster.lost.is_none() && uplink.role() == Role::Both);

        home.remove(&laptop, &studio.key, &Met::from([(me.clone(), sign.clone())]));
        uplink.roster.met.insert(laptop.key.clone(), laptop.sign.clone());
        let laptop = wire::decode_key(&laptop.key).unwrap();
        uplink.hear_network(0, laptop, home.gossip(), cx);
        assert_eq!(uplink.note.as_deref(), Some("laptop removed studio from the network."));
        assert!(uplink.roster.lost.is_none());
        uplink.leave(cx);
        assert!(uplink.roster.devices.is_empty() && uplink.roster.network.is_none());
    });
}

#[gpui::test]
fn what_went_out_with_a_removed_device_is_named_and_added_again(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let (laptop, server) = (Signer::new(&Identity::generate()), Signer::new(&Identity::generate()));
    pair.uplink.update(cx, |uplink, cx| {
        let me = Signer::new(&uplink.shared.identity);
        let mut home = Network::found(&me, "macbook", "macos");
        home.add(&me, entry(&laptop.key, &laptop.sign, "laptop", Role::Both));
        (uplink.roster.network, uplink.roster.open) = (Some(home.clone()), true);
        let key = wire::decode_key(&laptop.key).unwrap();
        home.add(&laptop, entry(&server.key, &server.sign, "server", Role::Both));
        uplink.hear_network(0, key, home.gossip(), cx);
        assert_eq!(uplink.roster.devices.len(), 2);
        uplink.remove_member(&key, cx).unwrap();
        let text = "server is out with laptop, which had added it. Add them again if they are yours.";
        assert!(uplink.note.as_deref() == Some(text) && uplink.roster.lost.as_ref().unwrap().text == text);
        let names: Vec<String> = uplink.lost_computers().into_iter().map(|(_, name)| name).collect();
        assert!(names == ["server"] && uplink.role() == Role::Both && uplink.roster.devices.is_empty());
        uplink.dismiss_lost(cx);
        assert!(devices::load(&uplink.path, "macos").1.lost.is_none());
    });
}

#[gpui::test]
fn a_removal_that_does_not_count_says_so(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let studio = Signer::new(&Identity::generate());
    pair.uplink.update(cx, |uplink, cx| {
        let mut home = Network::found(&studio, "studio", "macos");
        home.add(&studio, entry(uplink.me(), &uplink.roster.signer.sign, "shed", Role::Watcher));
        let key = joins(uplink, &studio, &home, cx);
        assert!(uplink.remove_member(&key, cx).unwrap_err().contains("controls the network"));
        assert!(uplink.roster.network.as_ref().unwrap().member(&studio.key).is_some());
    });
}

fn listen(shared: &std::sync::Arc<Shared>) -> Server {
    let free = || TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    (0..20).find_map(|_| net::listen(free(), shared).ok()).unwrap()
}

struct Peer {
    name: &'static str,
    shared: std::sync::Arc<Shared>,
    roster: Roster,
    events: UnboundedReceiver<NetEvent>,
    open: HashMap<u64, (String, Outbox)>,
    server: Option<Server>,
    met: Vec<String>,
}

impl Peer {
    fn new(name: &'static str, listens: bool) -> Peer {
        let (tell, events) = futures::channel::mpsc::unbounded();
        let hello = Hello { name: name.into(), os: "macos".into(), protocol: PROTOCOL, ..Default::default() };
        let shared = Shared::new(Identity::generate(), hello, tell);
        let roster = Roster::new(Signer::new(&shared.identity), "macos");
        let server = listens.then(|| listen(&shared));
        Peer { name, shared, roster, events, open: HashMap::new(), server, met: Vec::new() }
    }

    fn card(&self) -> Member {
        entry(&self.roster.signer.key, &self.roster.signer.sign, self.name, Role::Both)
    }

    fn holds(&mut self, network: &Network, met: &[Member]) {
        self.roster.network = Some(Network::restore(network.gossip(), self.roster.me()));
        self.roster.met = met.iter().map(|member| (member.key.clone(), member.sign.clone())).collect();
        let me = self.roster.me().to_string();
        self.roster.set_role(&me, Role::Both).unwrap();
        self.trust();
    }

    fn trust(&mut self) {
        self.roster.describe(&mut self.shared.hello.lock().unwrap());
        *self.shared.trusted.lock().unwrap() = self.roster.trusted().into_iter().collect();
    }

    fn dial(&self, key: Key, port: u16) {
        assert!(net::dial(key, vec![format!("127.0.0.1:{port}")], port, &self.shared));
    }

    fn pump(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                NetEvent::Connected(connection) => {
                    let key = wire::encode_key(&connection.key);
                    for words in self.roster.arrive(&key, &connection.hello, None) {
                        connection.outbox.send(&Message::Network(words));
                    }
                    self.met.push(connection.hello.name.clone());
                    self.open.insert(connection.id, (key, connection.outbox));
                }
                NetEvent::Message(id, Message::Network(gossip)) => {
                    let Some((key, outbox)) = self.open.get(&id) else { continue };
                    let turn = self.roster.hear(key, gossip);
                    if let Some(answer) = turn.answer {
                        outbox.send(&Message::Network(answer));
                    }
                    self.trust();
                }
                NetEvent::Closed(id) => _ = self.open.remove(&id),
                _ => {}
            }
        }
    }

    fn has(&self, other: &Member) -> bool {
        self.roster.network.as_ref().is_some_and(|network| network.member(&other.key).is_some())
    }
}

fn in_network(uplink: &Uplink, member: &Member) -> bool {
    uplink.roster.network.as_ref().is_some_and(|network| network.member(&member.key).is_some())
}

fn until(
    what: &str,
    pair: &mut Pair,
    peers: &mut [&mut Peer],
    cx: &mut TestAppContext,
    ready: impl Fn(&Uplink, &[&mut Peer]) -> bool,
) {
    wait(what, || {
        pair.pump(cx);
        peers.iter_mut().for_each(|peer| peer.pump());
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        pair.uplink.update(cx, |uplink, _| ready(uplink, peers).then_some(()))
    });
}

struct Four {
    pair: Pair,
    port: u16,
    listening: Server,
    server: Member,
    macbook: Peer,
    laptop: Peer,
    phone: Peer,
}

fn four(knows: bool, cx: &mut TestAppContext) -> Four {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let (mut macbook, mut laptop, mut phone) =
        (Peer::new("macbook", true), Peer::new("laptop", false), Peer::new("phone", false));
    let shared = pair.uplink.update(cx, |uplink, _| uplink.shared.clone());
    let listening = listen(&shared);
    shared.hello.lock().unwrap().name = "server".into();
    let me = Signer::new(&shared.identity);
    let server = entry(&me.key, &me.sign, "server", Role::Both);
    let mut home = Network::found(&me, "server", "macos");
    assert!(home.add(&me, laptop.card()) && home.add(&me, phone.card()));
    let before = home.clone();
    assert!(home.add(&me, macbook.card()));
    let all = [server.clone(), macbook.card(), laptop.card(), phone.card()];
    macbook.holds(&home, &all);
    let home = if knows { home } else { before };
    laptop.holds(&home, &all);
    phone.holds(&home, &all);
    pair.uplink.update(cx, |uplink, cx| {
        uplink.roster.network = Some(home);
        uplink.roster.met = all.iter().map(|member| (member.key.clone(), member.sign.clone())).collect();
        uplink.set_role(&me.key, Role::Both, cx).unwrap();
        uplink.save(cx);
    });
    let port = listening.port;
    laptop.dial(shared.identity.public, port);
    until("laptop", &mut pair, &mut [&mut laptop], cx, |uplink, peers| {
        uplink.links.contains_key(&peers[0].shared.identity.public)
    });
    Four { pair, port, listening, server, macbook, laptop, phone }
}

#[gpui::test]
fn a_computer_that_is_out_hands_over_a_removal_when_it_connects(cx: &mut TestAppContext) {
    let Four { listening: _listening, mut pair, port, server, mut macbook, mut laptop, mut phone, .. } = four(true, cx);
    let (key, gone) = (wire::decode_key(&server.key).unwrap(), laptop.card());
    let out = macbook.card();
    laptop.roster.remove(&out.key).unwrap();
    let words = laptop.roster.gossip().unwrap();
    laptop.open.values().for_each(|(_, outbox)| _ = outbox.send(&Message::Network(words.clone())));
    until("removal", &mut pair, &mut [&mut laptop], cx, |uplink, _| !in_network(uplink, &out));

    phone.roster.remove(&gone.key).unwrap();
    macbook.roster.hear(phone.roster.me(), phone.roster.gossip().unwrap());
    macbook.dial(key, port);
    until("news", &mut pair, &mut [&mut macbook, &mut laptop], cx, |uplink, peers| {
        !in_network(uplink, &gone)
            && !uplink.links.contains_key(&peers[1].shared.identity.public)
            && peers[0].roster.network.is_none()
            && peers[1].open.is_empty()
    });
    pair.uplink.update(cx, |uplink, _| {
        assert!(!uplink.shared.trusted.lock().unwrap().contains(&laptop.shared.identity.public));
        assert!(in_network(uplink, &phone.card()));
    });
    assert_eq!(macbook.roster.lost.unwrap().text, "laptop removed this computer from the network.");
}

#[gpui::test]
fn a_computer_that_is_out_hands_over_a_removal_when_it_is_called(cx: &mut TestAppContext) {
    let Four { listening: _listening, mut pair, server, mut macbook, mut laptop, mut phone, .. } = four(true, cx);
    let (gone, out) = (laptop.card(), macbook.card());
    laptop.roster.remove(&out.key).unwrap();
    let words = laptop.roster.gossip().unwrap();
    laptop.open.values().for_each(|(_, outbox)| _ = outbox.send(&Message::Network(words.clone())));
    phone.roster.remove(&gone.key).unwrap();
    macbook.roster.hear(phone.roster.me(), phone.roster.gossip().unwrap());
    let port = macbook.server.as_ref().unwrap().port;
    pair.uplink.update(cx, |uplink, _| {
        let device = uplink.roster.devices.iter_mut().find(|device| device.key == out.key).unwrap();
        device.addresses = vec![format!("127.0.0.1:{port}")];
    });
    until("news", &mut pair, &mut [&mut macbook, &mut laptop], cx, |uplink, peers| {
        let told = !in_network(uplink, &gone) && !in_network(uplink, &out);
        told && peers[0].roster.network.is_none() && peers[1].open.is_empty()
    });
    assert!(macbook.met == ["server"] && !macbook.has(&server));
}

#[gpui::test]
fn a_computer_that_is_out_tells_a_device_it_still_lists(cx: &mut TestAppContext) {
    let Four { listening: _listening, mut pair, port, server, mut macbook, laptop, mut phone, .. } = four(true, cx);
    let (gone, known) = (laptop.card(), macbook.card());
    let by = phone.shared.identity.public;
    phone.roster.remove(&server.key).unwrap();
    macbook.roster.hear(phone.roster.me(), phone.roster.gossip().unwrap());
    macbook.roster.former.clear();
    macbook.trust();
    let farewell = |phone: &Peer| phone.roster.network.as_ref().unwrap().farewell();
    pair.uplink.update(cx, |uplink, cx| uplink.hear_network(0, by, farewell(&phone), cx));
    phone.roster.remove(&gone.key).unwrap();
    pair.uplink.update(cx, |uplink, cx| {
        uplink.hear_network(0, by, farewell(&phone), cx);
        assert!(uplink.roster.network.is_none());
        uplink.roster.former.clear();
        uplink.roster.devices = vec![Device { key: known.key.clone(), ..Default::default() }];
        uplink.save(cx);
    });
    assert!(macbook.has(&gone) && !macbook.has(&server));
    macbook.dial(wire::decode_key(&server.key).unwrap(), port);
    until("news", &mut pair, &mut [&mut macbook], cx, |_, peers| !peers[0].has(&gone));
}

#[gpui::test]
fn a_device_the_computer_never_heard_of_shows_how_it_came_in(cx: &mut TestAppContext) {
    let Four { listening: _listening, mut pair, port, server, mut macbook, mut laptop, .. } = four(false, cx);
    let key = wire::decode_key(&server.key).unwrap();
    let (gone, came) = (laptop.card(), macbook.card());
    assert!(!pair.uplink.update(cx, |uplink, _| in_network(uplink, &came)));
    macbook.roster.remove(&gone.key).unwrap();
    macbook.trust();
    macbook.dial(key, port);
    until("the new member", &mut pair, &mut [&mut macbook, &mut laptop], cx, |uplink, peers| {
        in_network(uplink, &came) && !in_network(uplink, &gone) && peers[0].open.is_empty() && peers[1].open.is_empty()
    });
    macbook.dial(key, port);
    until("the link", &mut pair, &mut [&mut macbook], cx, |uplink, peers| {
        uplink.links.contains_key(&peers[0].shared.identity.public)
    });

    let stranger = Peer::new("stranger", false);
    stranger.dial(key, port);
    let mut other = Peer::new("other", false);
    other.shared.hello.lock().unwrap().network =
        pair.uplink.update(cx, |uplink, _| uplink.roster.network.as_ref().unwrap().id().into());
    other.dial(key, port);
    until("the visitor", &mut pair, &mut [&mut other], cx, |uplink, peers| {
        uplink.visitors.len() == 1 && !peers[0].open.is_empty()
    });
    cx.executor().advance_clock(Duration::from_secs(11));
    until("the end of the visit", &mut pair, &mut [&mut other], cx, |uplink, peers| {
        uplink.visitors.is_empty() && peers[0].open.is_empty()
    });
    assert!(other.roster.network.is_none() && other.roster.left.is_none());
}

#[gpui::test]
fn a_copy_takes_only_the_file_that_was_asked_for(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    let copied = pair.run(&format!("copy shed:notes.txt {}/", pair.folder.display()), cx).unwrap();
    let error = copied.unwrap_err();
    assert!(error.contains("nothing was copied"), "{error}");
    let asked: Vec<Heard> = pair.heard.try_iter().collect();
    assert!(matches!(&asked[..], [Heard::Asked(Request::Step { step: Step::Look { .. } })]), "{asked:?}");
}

#[gpui::test]
fn an_agent_starts_on_another_computer_and_its_work_stays_at_home(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    let words = ["claude", "-p", "shed/beds", "--title", "Rake", "rake them"].map(String::from);
    let answer = cx.update(|cx| crate::control::as_caller(&nucleus, "new", &words, cx));
    let (tell, told) = channel();
    std::thread::spawn(move || tell.send(answer()));
    let text = wait("answer", || {
        pair.pump(cx);
        told.try_recv().ok()
    })
    .unwrap();
    assert!(text.contains("It works on the idea") && text.contains("runs on shed"), "{text}");
    let Ok(Heard::Asked(Request::Command { led: true, args, .. })) = pair.heard.try_recv() else { panic!() };
    let id = args[args.iter().position(|arg| arg == "--id").unwrap() + 1].clone();
    assert!(args.last().unwrap().starts_with("rake them\n\n[nucli] idea "), "{args:?}");
    let mirror = super::mirror_id(&pair.key, &id);
    cx.update(|cx| {
        let store = store::store(cx).read(cx);
        let state = store.workspace(&home).unwrap();
        let idea = state.nucleus.ideas.iter().find(|idea| idea.tab.as_ref() == Some(&mirror)).unwrap();
        assert_eq!(idea.title(), "Rake");
        assert!(state.project(&super::place::path(&pair.key, "/work/beds")).is_some());
    });
    let turn = protocol::Turn { text: "Raked all beds.".into(), summary: "Raked.".into(), ..Default::default() };
    let news = protocol::News {
        subject: format!("tab {}", crate::control::short(&id)),
        title: "something else".into(),
        text: "Claude finished".into(),
        tab: Some(id.clone()),
        report: Some("Raked all beds.".into()),
        turn: Some(turn),
        ..Default::default()
    };
    let post = |tab: &str, workspace: &str, letter: &str, cx: &mut TestAppContext| {
        let news = protocol::News { tab: Some(tab.into()), ..news.clone() };
        let post = protocol::Post::News { workspace: workspace.into(), news: news.into() };
        let answer = pair.uplink.update(cx, |uplink, cx| uplink.hear_post(pair.key, letter.into(), post, cx));
        cx.run_until_parked();
        answer
    };
    assert_eq!(post(&id, &home, "a", cx), Response::Done);
    assert_eq!(post(&id, &home, "a", cx), Response::Done);
    assert!(matches!(post("nucleus", &home, "b", cx), Response::Failed { .. }));
    assert!(matches!(post(&id, "other", "c", cx), Response::Failed { .. }));
    let told = pair.told(cx);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(" on Shed (Rake): Claude finished.") && told[0].contains("> Raked all beds."), "{told:?}");
    let asks = ["idea", "ask", "", "tool", "Which rake?", "Big", "Small"].map(String::from);
    let task = crate::control::short(&id).to_string();
    let asks: Vec<String> = asks.into_iter().map(|word| if word.is_empty() { task.clone() } else { word }).collect();
    cx.update(|cx| {
        assert!(crate::control::from_guest(&mirror, &["tabs".into()], cx)().is_err());
        let stranger = super::mirror_id(&pair.key, "nucleus");
        assert!(crate::control::from_guest(&stranger, &asks, cx)().is_err());
        assert!(crate::control::from_guest(&mirror, &["idea".into(), "remove".into(), task.clone()], cx)().is_err());
        crate::control::from_guest(&mirror, &asks, cx)().unwrap();
        let store = store::store(cx).read(cx);
        let idea = store.workspace(&home).unwrap().nucleus.ideas.iter().find(|idea| idea.id == task).unwrap();
        assert_eq!((idea.results(), idea.pending().len()), (vec!["Raked all beds."], 1));
    });
    assert!(pair.told(cx)[0].contains("asks: Which rake?"));
    let answer = ["answer", &task, "tool", "Big"].map(String::from);
    cx.update(|cx| crate::control::as_caller(&nucleus, "idea", &answer, cx)()).unwrap();
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.deliver(cx)));
    let line = wait("the answer", || {
        pair.pump(cx);
        match pair.heard.try_recv() {
            Ok(Heard::Asked(Request::Post { post: protocol::Post::Tell { tab, line, home }, .. })) => {
                assert_eq!((tab, home.is_some()), (id.clone(), true));
                Some(line)
            }
            _ => None,
        }
    });
    assert!(line.contains("answer to question tool: Big"), "{line}");
}

#[gpui::test]
fn an_agent_led_from_another_computer_reports_there_and_not_here(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    let computer = wire::encode_key(&pair.key);
    let agent = pair.nucleus.update(cx, |session, _| {
        session.guest = Some(crate::posts::End { computer: computer.clone(), id: "garden".into() });
        session.nucleus = false;
        session.id.clone()
    });
    let link = pair.uplink.update(cx, |uplink, _| uplink.links.remove(&pair.key).unwrap());
    let kept = |cx: &mut TestAppContext| cx.update(|cx| store::store(cx).read(cx).posts.len());
    cx.update(|cx| {
        for (on, count) in [(false, 0), (true, 1)] {
            store::store(cx).update(cx, |store, cx| {
                store.remotes.iter_mut().chain(&mut store.workspaces).for_each(|state| state.nucleus.tab = None);
                store.workspaces[0].scratch.tabs = vec![agent.clone()];
                store.workspaces[0].scratch.uplink = Some(on);
                store.report(&agent, "Claude finished", cx)
            });
            let asks = crate::control::homeward(&agent, "idea", &["list".into()], cx).unwrap()().unwrap_err();
            assert_eq!(asks.contains("does not share this project"), !on, "{asks}");
            assert_eq!(store::store(cx).read(cx).posts.len(), count);
        }
    });
    assert!(pair.told(cx).is_empty() && pair.heard.try_recv().is_err());
    pair.uplink.update(cx, |uplink, cx| {
        uplink.links.insert(pair.key, link);
        uplink.back_online(&pair.key, cx);
    });
    wait("an empty queue", || {
        pair.pump(cx);
        (kept(cx) == 0).then_some(())
    });
    let Ok(Heard::Asked(Request::Post { post: protocol::Post::News { workspace, news }, .. })) = pair.heard.try_recv()
    else {
        panic!()
    };
    assert_eq!((workspace.as_str(), news.tab, news.text.as_str()), ("garden", Some(agent), "Claude finished"));
    pair.uplink.update(cx, |uplink, cx| uplink.forget(&pair.key, cx));
    assert_eq!(pair.nucleus.read_with(cx, |session, _| session.guest.clone()), None);
}

#[gpui::test]
fn a_guest_reaches_what_is_shared_and_only_works_where_it_may(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    let project =
        |name: &str, uplink| store::Project { uplink, ..store::Project::new(PathBuf::from("/work").join(name)) };
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            store.workspaces[0].projects = vec![project("beds", None), project("diary", Some(false))];
        });
        cx.update_global(|settings: &mut Settings, _| {
            let name = String::from("claude");
            settings.agents = vec![crate::agents::AgentProfile {
                id: name.clone(),
                name: name.clone(),
                executable: name,
                ..Default::default()
            }];
        });
        let home = crate::posts::End { computer: wire::encode_key(&pair.key), id: "garden".into() };
        let ask = |words: &str, cx: &mut gpui::App| {
            let words: Vec<String> = words.split(' ').map(String::from).collect();
            let guest = crate::control::Guest { home: home.clone(), led: true };
            crate::control::guest(guest, &words, cx)()
        };
        let seen = ask("projects", cx).unwrap();
        assert!(seen.contains("beds") && !seen.contains("diary"), "{seen}");
        assert!(!ask("tabs", cx).unwrap().contains("diary"));
        assert!(ask("new claude -p diary hello", cx).unwrap_err().contains("No project"));
        for refused in ["notes", "idea tree", "launch", "review x", "open /work", "computers", "run shed ls", "help"] {
            assert!(ask(refused, cx).is_err(), "{refused}");
        }
        cx.update_global(|settings: &mut Settings, _| settings.uplink.agents = false);
        assert!(ask("projects", cx).is_err());
        assert!(crate::control::run_here("", "true", cx)().is_err());
    });
}

fn ask(pair: &mut Pair, request: serde_json::Value, cx: &mut TestAppContext) -> Response {
    let request: Request = serde_json::from_value(request).unwrap();
    pair.uplink.update(cx, |uplink, cx| uplink.host_request(pair.key, 1, request, cx));
    wait("answer", || {
        pair.pump(cx);
        match pair.heard.try_recv() {
            Ok(Heard::Answered(response)) => Some(response),
            _ => None,
        }
    })
}

fn refused(response: Response) -> bool {
    matches!(response, Response::Failed { .. })
}

fn offered(pair: &Pair, cx: &mut TestAppContext) -> Catalog {
    pair.uplink.update(cx, |uplink, cx| super::catalog(&uplink.device(&pair.key).unwrap().clone(), &[], cx))
}

fn knows(pair: &Pair, cx: &mut TestAppContext) {
    pair.uplink.update(cx, |uplink, _| {
        uplink.roster.devices = vec![Device {
            key: wire::encode_key(&pair.key),
            name: "Shed".into(),
            access: super::Access::Control,
            ..Default::default()
        }];
    });
}

#[gpui::test]
fn only_open_and_shared_projects_open_on_another_computer(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let base = pair.folder.clone();
    let text = |path: &str| base.join(path).to_string_lossy().into_owned();
    for path in ["beds", "shed", "gate", "pond", "later"] {
        std::fs::create_dir_all(base.join(path)).unwrap();
    }
    let project = |path: &str, uplink| store::Project { uplink, ..store::Project::new(base.join(path)) };
    let places = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            store.workspaces.iter().map(|state| (state.closed, state.projects.len())).collect::<Vec<_>>()
        })
    };
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            store.workspaces.truncate(1);
            store.workspaces[0].projects = vec![project("beds", None), project("shed", Some(false))];
            let (mut office, mut pool) = (store::Workspace::new("Office"), store::Workspace::new("Pool"));
            (office.uplink, office.projects) = (Some(false), vec![project("gate", Some(true))]);
            (pool.closed, pool.projects) = (true, vec![project("pond", None)]);
            store.workspaces.extend([office, pool]);
        })
    });
    knows(&pair, cx);
    let seen = offered(&pair, cx);
    let paths: Vec<_> = seen.projects.iter().filter(|item| !item.name.is_empty()).map(|item| &item.path).collect();
    let names: Vec<_> = seen.workspaces.iter().map(|state| state.name.as_str()).collect();
    assert_eq!((paths, names), (vec![&text("beds")], vec!["Personal", "Pool"]));
    assert!(seen.whole && seen.offers(&text("beds")) && !seen.offers(&text("pond")));
    assert_eq!((seen.shelf_of(&text("pond")), seen.shelf_of(&text("shed"))), (Some("Pool"), None));

    let before = places(cx);
    for path in ["shed", "gate", "pond", "later", "beds/deep", "nothing"] {
        assert!(refused(ask(&mut pair, json!({ "kind": "add_project", "path": text(path) }), cx)), "{path}");
        assert!(refused(ask(&mut pair, json!({ "kind": "files", "project": text(path), "folder": "" }), cx)), "{path}");
        let run = json!({ "kind": "run", "project": text(path), "command": "ls" });
        assert!(refused(ask(&mut pair, run, cx)), "{path}");
    }
    for path in ["", &text(""), &text("beds")] {
        assert!(refused(ask(&mut pair, json!({ "kind": "folders", "path": path }), cx)), "{path}");
    }
    assert!(refused(ask(&mut pair, json!({ "kind": "open_workspace", "workspace": "Office" }), cx)));
    let added = ask(&mut pair, json!({ "kind": "add_project", "path": text("beds"), "workspace": "Office" }), cx);
    assert!(matches!(added, Response::Answer { .. }), "{added:?}");
    assert_eq!(places(cx), before);
    cx.update(|cx| {
        let words = ["new", "claude", "-p", "shed", "hello"].map(String::from);
        let guest = crate::control::Guest {
            home: crate::posts::End { computer: wire::encode_key(&pair.key), id: "garden".into() },
            led: true,
        };
        assert!(crate::control::guest(guest, &words, cx)().is_err());
        assert_eq!(crate::control::target_project(Some("guest:KEY//garden"), None, cx).unwrap().0, home);
        cx.set_global(SettingsError { unreadable: Some("broken".into()), faults: Vec::new() });
    });
    assert_eq!(offered(&pair, cx), Catalog { control: true, ..offered(&pair, cx) });
    let seen = offered(&pair, cx);
    assert!(!seen.whole && seen.projects.is_empty() && seen.workspaces.is_empty());
}

#[gpui::test]
fn a_project_that_is_off_stays_off_when_it_comes_back(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let path = pair.folder.join("shed");
    std::fs::create_dir_all(&path).unwrap();
    let open = |cx: &mut gpui::App| store::store(cx).update(cx, |store, cx| store.add_project(&home, path.clone(), cx));
    cx.update(|cx| {
        open(cx);
        assert!(super::project_shared(&path, cx));
        crate::actions::set_project_shared(&home, &path, false, cx);
        for _ in 0..2 {
            crate::actions::remove_project(&home, &path, cx);
            assert!(super::sharing::withheld(&path, cx));
            open(cx);
            assert!(!super::project_shared(&path, cx) && super::sharing::withheld(&path, cx));
        }
        crate::actions::set_project_shared(&home, &path, true, cx);
        crate::actions::remove_project(&home, &path, cx);
        assert!(!super::sharing::withheld(&path, cx));
    });
}

#[gpui::test]
fn the_work_on_a_project_that_is_off_stays_here(cx: &mut TestAppContext) {
    use crate::ideas::{Idea, PLAN};
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let (beds, shed) = (pair.folder.join("beds"), pair.folder.join("shed"));
    let idea = |id: &str, parent: Option<&str>, project: Option<&PathBuf>| Idea {
        id: id.into(),
        title: id.into(),
        parent: parent.map(String::from),
        project: project.cloned(),
        note: Some(format!("{id}-card")),
        ..Default::default()
    };
    let note = |name: &str, changes: Option<&PathBuf>| crate::persist::Note {
        name: name.into(),
        changes: changes.cloned(),
        ..Default::default()
    };
    let review = |id, project: &PathBuf| crate::review::Review {
        id,
        workspace: home.clone(),
        project: project.clone(),
        requester: None,
        note: String::new(),
        checks: Vec::new(),
        options: Vec::new(),
        wanted: Vec::new(),
        files: None,
    };
    let notice = |idea: &str| protocol::RemoteNotice {
        id: format!("idea:{idea}"),
        idea: Some(idea.into()),
        event: Some(nucli_core::notice::Event::Review),
        ..Default::default()
    };
    knows(&pair, cx);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let off = store::Project { uplink: Some(false), ..store::Project::new(shed.clone()) };
            store.workspaces.truncate(1);
            store.workspaces[0].projects = vec![store::Project::new(beds.clone()), off];
            store.workspaces[0].nucleus.ideas = vec![
                idea(PLAN, None, None),
                idea("rake", Some(PLAN), Some(&beds)),
                idea("paint", Some(PLAN), Some(&shed)),
                idea("sweep", Some("paint"), Some(&beds)),
            ];
            let notes = [("rake-card", None), ("paint-card", None), ("diff", Some(&shed)), ("list", None)];
            store.workspaces[0].nucleus.notes = notes.map(|(name, changes)| note(name, changes)).into();
            store.reviews = vec![review(1, &beds), review(2, &shed)];
            let id = store.workspaces[0].id.clone();
            let now = Instant::now();
            store.notices.recent = ["rake", "paint"].map(|idea| (now, id.clone(), notice(idea))).into();
        })
    });
    let seen = offered(&pair, cx);
    let nucleus = seen.workspaces[0].nucleus.clone().unwrap();
    let ideas: Vec<_> = nucleus.ideas.iter().flatten().map(|idea| (idea.id.as_str(), idea.parent.as_deref())).collect();
    assert_eq!(ideas, [(PLAN, None), ("rake", Some(PLAN)), ("sweep", Some(PLAN))]);
    assert_eq!(nucleus.notes.iter().map(|note| note.name.as_str()).collect::<Vec<_>>(), ["rake-card", "list"]);
    assert_eq!(nucleus.reviews.iter().map(|review| review.id).collect::<Vec<_>>(), [1]);
    assert_eq!(seen.notices.unwrap().iter().filter_map(|item| item.idea.as_deref()).collect::<Vec<_>>(), ["rake"]);
    assert!(!serde_json::to_string(&(nucleus.ideas, nucleus.notes, nucleus.reviews)).unwrap().contains("paint"));
    let name = seen.workspaces[0].name.clone();
    for action in [
        json!({ "do": "decline", "review": 2, "reason": "no" }),
        json!({ "do": "finish", "idea": "paint" }),
        json!({ "do": "remove", "note": "paint-card" }),
        json!({ "do": "remove", "note": "diff" }),
        json!({ "do": "title", "note": "paint-card", "title": "x" }),
    ] {
        let request = json!({ "kind": "nucleus", "workspace": name, "action": action });
        assert!(refused(ask(&mut pair, request, cx)), "{action}");
    }
    let kept = cx.update(|cx| {
        let store = store::store(cx).read(cx);
        (store.workspaces[0].nucleus.notes.len(), store.reviews.len())
    });
    assert_eq!(kept, (4, 2));
}

#[gpui::test]
fn a_folder_opens_from_another_computer_only_as_it_is_brought(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    knows(&pair, cx);
    let base = pair.folder.clone();
    std::fs::create_dir_all(base.join("from/shop")).unwrap();
    std::fs::write(base.join("from/shop/plan.md"), "Plan").unwrap();
    std::fs::create_dir_all(base.join("there/own")).unwrap();
    let put = |name: &str, folder: bool, path: &str| {
        let from = crate::handover::passing("folder.tar");
        std::fs::create_dir_all(from.parent().unwrap()).unwrap();
        crate::pack::archive(&base.join("from/shop"), &from).unwrap();
        let path = base.join(path).to_string_lossy().into_owned();
        let step = json!({ "do": "put", "from": from, "name": name, "folder": folder, "path": path, "base": "", "open": true });
        json!({ "kind": "step", "step": step })
    };
    let projects = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            store::store(cx).read(cx).workspaces[0].projects.iter().map(|item| item.path.clone()).collect::<Vec<_>>()
        })
    };
    assert!(refused(ask(&mut pair, put("plan.md", false, "there/plan.md"), cx)));
    assert!(refused(ask(&mut pair, put("own", true, "there/"), cx)));
    pair.uplink.update(cx, |uplink, _| uplink.device_mut(&pair.key).unwrap().access = super::Access::View);
    assert!(refused(ask(&mut pair, put("shop", true, "there/"), cx)));
    pair.uplink.update(cx, |uplink, _| uplink.device_mut(&pair.key).unwrap().access = super::Access::Control);
    cx.update_global(|settings: &mut Settings, _| settings.uplink.agents = false);
    assert!(refused(ask(&mut pair, put("shop", true, "there/"), cx)));
    cx.update_global(|settings: &mut Settings, _| settings.uplink.agents = true);
    assert_eq!((projects(cx), base.join("there/shop").exists()), (Vec::new(), false));

    let answer = ask(&mut pair, put("shop", true, "there/"), cx);
    assert!(matches!(answer, Response::Answer { .. }), "{answer:?}");
    assert_eq!(projects(cx), [base.join("there/shop")]);
    assert!(base.join("there/shop/plan.md").is_file());
    let news = pair.uplink.read_with(cx, |uplink, _| uplink.news.clone());
    assert!(news.len() == 1 && news[0].1.starts_with("Shed brought the project shop here"), "{news:?}");
    assert!(refused(ask(&mut pair, put("shop", true, "there/"), cx)));
}

#[gpui::test]
fn only_a_computer_that_controls_this_one_opens_a_folder_here(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    let base = pair.folder.clone();
    std::fs::create_dir_all(base.join("from/shop")).unwrap();
    std::fs::write(base.join("from/shop/plan.md"), "Plan").unwrap();
    let copy = format!("copy shed:{} {}/", base.join("from/shop").display(), base.join("there").display());
    let projects = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let projects = &store::store(cx).read(cx).workspaces[0].projects;
            projects.iter().map(|item| item.path.clone()).collect::<Vec<_>>()
        })
    };
    let before = projects(cx);
    for access in [super::Access::View, super::Access::None] {
        pair.uplink.update(cx, |uplink, _| uplink.device_mut(&pair.key).unwrap().access = access);
        let error = pair.run(&format!("{copy} --open"), cx).unwrap().unwrap_err();
        assert!(error.contains("shed may not control this computer"), "{error}");
        assert!(pair.heard.try_recv().is_err() && !base.join("there").exists());
        assert_eq!(projects(cx), before);
    }
    let answer = pair.run(&copy, cx).unwrap().unwrap();
    assert!(answer.starts_with("Copied") && base.join("there/shop/plan.md").is_file(), "{answer}");
    assert_eq!(projects(cx), before);
    std::fs::remove_dir_all(base.join("there")).unwrap();
    pair.uplink.update(cx, |uplink, _| uplink.device_mut(&pair.key).unwrap().access = super::Access::Control);
    let answer = pair.run(&format!("{copy} --open"), cx).unwrap().unwrap();
    assert!(answer.contains("It is open there as a project"), "{answer}");
    assert_eq!(projects(cx).last(), Some(&base.join("there/shop")));
}

#[gpui::test]
fn an_agent_is_asked_to_move_only_to_a_known_computer(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    pair.uplink.update(cx, |uplink, _| uplink.device_mut(&pair.key).unwrap().name = "Studio;{touch,x}".into());
    cx.update(|cx| {
        let text = crate::handover::asking("rake0001", "studio;{touch,x}", cx).unwrap();
        assert!(text.contains("`nucli move rake0001 'studio;{touch,x}'`"), "{text}");
        assert!(!text.split('\'').step_by(2).any(|outside| outside.contains("touch")), "{text}");
        assert!(crate::handover::asking("rake0001", "attic", cx).unwrap_err().contains("No computer attic"));
    });
}

#[gpui::test]
fn a_task_does_not_move_to_a_computer_without_its_project(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let here = cx.update(|cx| crate::control::slug(&crate::settings::get(cx).uplink.device_name()));
    let words = ["move", "rake", &here].map(String::from).to_vec();
    let mut moved = Box::pin(cx.update(|cx| crate::control::user(&home, words, cx)));
    let error = wait("answer", || {
        pair.pump(cx);
        futures::FutureExt::now_or_never(&mut moved)
    })
    .unwrap_err();
    assert!(error.contains(protocol::ABSENT) && error.contains("beds is not open on"), "{error}");
    assert!(!error.contains("nucli copy"), "{error}");
    let error = pair.run(&format!("move rake {here}"), cx).unwrap().unwrap_err();
    let steps = [
        format!("`nucli copy shed:/work/beds {here}:~/Projects/ --open`"),
        format!("`nucli new -p {here}/beds "),
        format!("`nucli move rake0001 {here}/beds`"),
    ];
    assert!(steps.iter().all(|step| error.contains(step)), "{error}");
    let asked: Vec<Heard> = pair.heard.try_iter().collect();
    let looks = |heard: &Heard| matches!(heard, Heard::Asked(Request::Step { step: Step::Task { .. } }));
    assert!(asked.len() == 2 && asked.iter().all(looks), "{asked:?}");
    assert!(pair.run("open shed:/work/other", cx).unwrap().unwrap_err().contains("not open on Shed"));
    assert!(pair.run("open shed:beds", cx).unwrap().is_ok());
}

#[gpui::test]
fn a_project_of_a_third_computer_comes_and_goes_without_closing_there(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let path = super::place::path(&pair.key, "/work/beds");
    let stranger = super::place::path(&[9; 32], "/work/beds");
    let ask = |request: Request, cx: &mut TestAppContext| {
        pair.uplink.update(cx, |uplink, cx| uplink.host_request(pair.key, 1, request, cx));
        cx.run_until_parked();
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            let projects = &store.workspace(&home).unwrap().projects;
            projects.iter().map(|project| (project.path.clone(), project.tabs.len())).collect::<Vec<_>>()
        })
    };
    let name = cx.update(|cx| store::store(cx).read(cx).workspace(&home).unwrap().name.clone());
    let add = |path: &std::path::Path| Request::AddProject {
        path: path.to_string_lossy().into_owned(),
        workspace: Some(name.clone()),
    };
    let shut = super::place::path(&pair.key, "/work/shut");
    assert_eq!((ask(add(&stranger), cx), ask(add(&shut), cx)), (Vec::new(), Vec::new()));
    assert_eq!(ask(add(&path), cx), [(path.clone(), 1)]);
    let close = Request::Act { project: path.to_string_lossy().into_owned(), action: Action::CloseProject };
    assert_eq!(ask(close, cx), []);
    assert!(pair.heard.try_iter().all(|heard| matches!(heard, Heard::Answered(_))));
}

#[gpui::test]
fn a_phone_gets_the_part_of_a_video_it_asks_for(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    let film: Vec<u8> = (0..700000u32).map(|index| (index % 251) as u8).collect();
    let path = pair.folder.join("long tour.mp4");
    std::fs::write(&path, &film).unwrap();
    let project = pair.folder.to_string_lossy().into_owned();
    pair.uplink.update(cx, |uplink, _| {
        uplink.roster.devices.push(Device { key: wire::encode_key(&pair.key), ..Default::default() });
    });
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            store.workspaces[0].projects.push(store::Project::new(pair.folder.clone()));
        });
    });
    let shed = super::place::path(&pair.key, "/there");
    let mut ask = |project: &str, path: &str, part: Option<(u64, u64)>, cx: &mut TestAppContext| {
        let request = Request::Download { project: project.into(), path: path.into(), part };
        pair.uplink.update(cx, |uplink, cx| uplink.host_request(pair.key, 1, request, cx));
        let (mut size, mut bytes) = (0, Vec::new());
        wait("answer", || {
            pair.pump(cx);
            match pair.heard.try_recv().ok()? {
                Heard::Sending(count) => size = count,
                Heard::Piece(data) => bytes.extend(data),
                Heard::Answered(response) => return Some((response, size, std::mem::take(&mut bytes))),
                _ => {}
            }
            None
        })
    };
    let part = |from: usize, count: usize| (Response::Done, count as u64, film[from..from + count].to_vec());
    let outside = path.to_string_lossy().into_owned();
    for (project, path) in [(project.as_str(), "long tour.mp4"), ("", outside.as_str())] {
        assert_eq!(ask(project, path, Some((0, 2)), cx), part(0, 2));
        assert_eq!(ask(project, path, Some((300001, 300000)), cx), part(300001, 300000));
        assert_eq!(ask(project, path, Some((699990, 100)), cx), part(699990, 10));
        assert_eq!(ask(project, path, None, cx), part(0, film.len()));
    }
    let gone = ask("", &format!("{outside}.gone"), Some((0, 2)), cx).0;
    assert!(matches!(gone, Response::Failed { .. }));

    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| store.workspaces[0].projects.push(store::Project::new(shed.clone())));
    });
    let relayed = ask(&shed.to_string_lossy(), "tour.mp4", Some((7, 5)), cx);
    assert_eq!(relayed, (Response::Done, 5, vec![7; 5]));
}

fn own_agent(pair: &Pair, id: &str, cx: &mut TestAppContext) {
    cx.update(|cx| {
        let remote = pair.nucleus.read(cx).remote.clone().unwrap();
        let tab = RemoteTab { kind: Kind::Agent, running: true, ..Default::default() };
        let (session, _) = Session::mirror(id.into(), remote, &tab, Box::new(|_| true), cx);
        session.update(cx, |session, _| session.remote = None);
        store::store(cx).update(cx, |store, _| store.sessions.insert(id.into(), session));
    });
}

#[gpui::test]
fn a_path_is_typed_for_the_shell_of_the_tab(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    own_agent(&pair, "rake0009", cx);
    cx.update(|cx| {
        let session = store::store(cx).read(cx).session("rake0009").unwrap().clone();
        let typed = |kind: Kind, program: Option<&str>, shell: &str, cx: &mut gpui::App| {
            session.update(cx, |session, _| {
                (session.kind, session.shell) = (kind, Some(shell.into()));
                session.foreground = program.map(String::from);
                session.typed("C:\\beds & $(rake).md")
            })
        };
        let (single, double) = ("'C:\\beds & $(rake).md'", "\"C:\\beds & $(rake).md\"");
        assert_eq!(typed(Kind::Terminal, None, "C:\\Windows\\System32\\cmd.exe", cx), double);
        assert_eq!(typed(Kind::Terminal, Some("ping"), "C:\\tools\\pwsh.exe", cx), single);
        assert_eq!(typed(Kind::Terminal, Some("powershell"), "cmd.exe", cx), single);
        assert_eq!(typed(Kind::Terminal, Some("cmd"), "pwsh.exe", cx), double);
        assert_eq!(typed(Kind::Agent, Some("claude"), "cmd.exe", cx), single);
    });
}

fn tags(name: &str) -> Vec<String> {
    let sources = [
        include_str!("../../core/src/uplink/protocol.rs"),
        include_str!("../../core/src/ideas.rs"),
        include_str!("../backend.rs"),
    ];
    let start = format!("pub enum {name} {{");
    let body = sources.iter().flat_map(|source| source.lines()).skip_while(|line| *line != start).skip(1);
    let variants = body.take_while(|line| *line != "}").filter_map(|line| line.strip_prefix("    "));
    let variants = variants.filter(|line| line.starts_with(char::is_uppercase));
    let names = variants.map(|line| line.split(|letter: char| !letter.is_alphanumeric()).next().unwrap());
    let tags: Vec<String> = names
        .filter(|name| *name != "Unknown")
        .map(|name| {
            let split = |letter: char| if letter.is_uppercase() { format!("_{letter}") } else { letter.to_string() };
            name.chars().map(split).collect::<String>().trim_start_matches('_').to_lowercase()
        })
        .collect();
    assert!(!tags.is_empty(), "no enum {name}");
    tags
}

pub(super) fn every(name: &str, tag: &str, samples: &[Value]) {
    for wanted in tags(name) {
        assert!(samples.iter().any(|sample| sample[tag] == wanted), "{name}: no sample of {wanted}");
    }
}

fn filled(tag: &str, kinds: &[&str], fields: Value) -> Vec<Value> {
    let with = |kind: &&str| {
        let mut sample = fields.clone();
        sample[tag] = json!(kind);
        sample
    };
    kinds.iter().map(with).collect()
}

struct Yard {
    home: String,
    here: String,
    away: String,
    far: String,
    tabs: Vec<String>,
}

fn messages_of_others(yard: &Yard) -> Vec<Value> {
    let Yard { home, here, away, far, tabs } = yard;
    let events = filled(
        "type",
        &["step", "done", "action", "blocker", "unblocked", "result", "question", "answer", "child", "message"],
        json!({
            "id": "new", "text": "Big", "step": "dig", "blocker": "key", "options": [], "question": "tool", "idea": "far",
            "tab": "rake0002", "to": "user"
        }),
    );
    every("Event", "type", &events);
    let mut nucleus = vec![json!({ "do": "later" })];
    for profile in ["Rake", "Nobody"] {
        nucleus.push(json!({ "do": "start", "profile": profile }));
    }
    for (fresh, prompt) in [(false, None), (false, Some("Water the beds")), (true, None), (false, Some("/clear"))] {
        nucleus.push(json!({ "do": "restart", "fresh": fresh, "prompt": prompt }));
    }
    for place in [json!(null), json!([10.0, 20.0])] {
        nucleus.push(json!({ "do": "new", "text": "Buy seeds", "position": place, "left": true }));
    }
    for idea in ["here", "shown", "far", "closed", "nucleus", "missing"] {
        nucleus.extend(filled(
            "do",
            &["fold", "group", "color", "title", "text", "place", "dock", "remove"],
            json!({
                "note": idea, "folded": true, "group": "Beds", "color": "red", "title": "Beds", "text": "- [ ] Dig",
                "position": [10.0, 20.0], "left": true
            }),
        ));
        for pick in ["check", "withdraw", "close", "reopen", "later"] {
            nucleus.push(json!({ "do": "pick", "note": idea, "item": idea, "pick": pick }));
        }
        nucleus.push(json!({ "do": "finish", "idea": idea }));
        nucleus.extend(events.iter().map(|event| json!({ "do": "idea_event", "idea": idea, "event": event })));
    }
    for review in 0..5 {
        let fields = json!({ "review": review, "said": "Good", "reason": "Too short" });
        nucleus.extend(filled("do", &["approve", "stage_and_approve", "decline"], fields));
    }
    for on in [false, true] {
        nucleus.push(json!({ "do": "turn_on", "on": on }));
    }
    let mut deeds = Vec::new();
    for (idea, tab) in ["here", "shown", "far", "closed", "nucleus", "missing"].iter().zip(tabs) {
        for project in [here.as_str(), away, far, "/elsewhere"] {
            let fields = json!({ "idea": idea, "project": project, "profile": "Rake", "instructions": "Dig" });
            deeds.extend(filled("do", &["start"], fields));
        }
        let fields = json!({
            "card": idea, "idea": idea, "title": "Dig", "status": "blocked", "shown": false, "tab": tab, "note": "Dig",
            "text": "Dig"
        });
        let kinds = ["add", "move", "card", "assign", "send", "close", "land", "remove", "later"];
        deeds.extend(filled("do", &kinds, fields));
    }
    every("Deed", "do", &deeds);
    nucleus.extend(deeds.iter().map(|deed| json!({ "do": "board", "deed": deed })));
    every("NucleusAction", "do", &nucleus);
    let told = |action: &Value| json!({ "kind": "nucleus", "workspace": "Personal", "action": action });
    let mut requests: Vec<Value> = nucleus.iter().map(told).collect();
    requests.push(json!({ "kind": "nucleus", "workspace": "Elsewhere", "action": nucleus[0] }));
    let mut acts = Vec::new();
    for project in [here.as_str(), away, far, "/elsewhere", ""] {
        requests.extend(filled(
            "kind",
            &["files", "file", "changes", "diff", "log", "commit", "branches", "tree", "download", "upload", "query"],
            json!({
                "project": project, "folder": "", "path": "beds.png", "hash": "abc", "name": "a", "size": 1,
                "query": { "query": "status" }
            }),
        ));
        requests.push(json!({ "kind": "run", "project": project, "command": "true" }));
        let actions = filled(
            "do",
            &[
                "create",
                "rename",
                "duplicate",
                "delete",
                "paste",
                "open",
                "reveal",
                "stage",
                "unstage",
                "discard",
                "commit",
                "switch",
                "track",
                "detach",
                "branch",
                "tag",
                "cherry_pick",
                "revert",
                "reset",
                "delete_branch",
                "delete_tag",
                "restore",
                "rename_project",
                "color_project",
                "move_project",
                "mute_project",
                "close_project",
                "write",
                "replace",
                "later",
            ],
            json!({
                "path": "gone.md", "from": "gone.md", "to": "b.md", "source": project, "folder": "", "cut": true,
                "paths": ["gone.md"], "message": "Dig", "branch": "beds", "remote": "origin/beds", "hash": "abc",
                "name": "beds", "at": "abc", "mode": "soft", "workspace": "Garden", "muted": true, "text": "a",
                "request": {}, "hits": [], "color": "red"
            }),
        );
        for mut action in actions {
            if action["do"] == "create" {
                action["folder"] = json!(true);
            }
            requests.push(json!({ "kind": "act", "project": project, "action": action }));
            acts.push(action);
        }
        for workspace in ["Personal", "Elsewhere"] {
            requests.push(json!({ "kind": "add_project", "path": project, "workspace": workspace }));
        }
    }
    every("Action", "do", &acts);
    let (mut turns, mut steps, mut posts) = (Vec::new(), Vec::new(), Vec::new());
    for tab in tabs {
        let fields = json!({
            "tab": tab, "title": "Rake", "color": "red", "muted": true, "mode": "plan", "computer": "shed",
            "kept": { "emoji": "👍" }, "on": true, "known": [], "halts": false, "path": format!("{here}/gone"), "base": "", "root": "abc",
            "from": format!("{here}/gone"), "name": "a", "folder": true, "open": true, "line": "Rest", "args": ["idea", "list"],
            "workspace": home, "news": { "tab": tab, "decides": true, "turn": {} }, "home": "garden", "ask": true
        });
        let kinds =
            ["rename", "color", "move_out", "hand_over", "mute", "mode", "react", "stop_subagent", "close", "later"];
        for action in filled("do", &kinds, fields.clone()) {
            requests.push(json!({ "kind": "tab", "tab": tab, "action": action }));
            turns.push(action);
        }
        for step in filled("do", &["look", "box", "put", "task", "repository", "pack", "later"], fields.clone()) {
            requests.push(json!({ "kind": "step", "step": step }));
            steps.push(step);
        }
        for post in filled("do", &["news", "tell", "idea", "stop", "later"], fields) {
            requests.push(json!({ "kind": "post", "id": format!("{tab}{}", post["do"]), "post": post }));
            posts.push(post);
        }
        let commands = [
            "help",
            "tabs",
            "projects",
            "agents",
            "read",
            "screen",
            "send",
            "keys",
            "new",
            "land",
            "close",
            "review",
            "open",
            "note",
            "notes",
            "computers",
            "run",
            "copy",
            "move",
            "idea",
        ];
        for led in [true, false] {
            for command in commands {
                let args = [command, tab, "enter"];
                requests.push(json!({ "kind": "command", "from": "garden", "led": led, "args": args }));
            }
        }
        for words in [["list", "far"], ["show", "far"], ["report", "far"], ["remove", "far"]] {
            let args = ["idea", words[0], words[1], "Dug"];
            let file = json!({ "id": "0123456789abcdef0123456789abcdef", "name": "beds.png", "size": 1 });
            requests.push(json!({ "kind": "idea", "tab": tab, "args": args, "files": [file] }));
        }
        requests.push(json!({ "kind": "attach", "tab": tab, "name": "a", "size": 1 }));
        requests.push(json!({ "kind": "resume", "conversation": tab }));
    }
    every("TabAction", "do", &turns);
    every("Step", "do", &steps);
    every("Post", "do", &posts);
    for workspace in ["Personal", "Elsewhere"] {
        let fields = json!({ "workspace": workspace, "name": "Home", "muted": true });
        requests.extend(filled("kind", &["open_workspace", "rename_workspace", "mute_workspace"], fields));
    }
    for enabled in [true, false] {
        requests.push(json!({ "kind": "set_keep_awake", "enabled": enabled }));
    }
    let fields = json!({ "path": format!("{here}/beds.png"), "name": "a", "size": 1 });
    requests.extend(filled("kind", &["history", "own_history", "folders", "fetch", "put", "later"], fields));
    every("Request", "kind", &requests);
    let mut messages: Vec<Value> =
        requests.into_iter().map(|request| json!({ "type": "request", "id": 1, "request": request })).collect();
    for tab in tabs {
        for reason in ["behind", "not_shared", "closed"] {
            messages.push(json!({ "type": "stop", "tab": tab, "reason": reason }));
        }
        messages.extend(filled(
            "type",
            &[
                "watch",
                "resize",
                "clear",
                "seen",
                "read",
                "waiting",
                "chat_watch",
                "chat",
                "hide",
                "unwatch",
                "opened",
                "not_opened",
                "sending",
                "sent",
                "approved",
                "ping",
                "later",
            ],
            json!({
                "id": 1, "size": 1, "bytes": 1, "tab": tab, "reason": "Gone", "cols": 80, "rows": 24, "used": true, "texts": ["Dig"],
                "chat": { "start": 0, "messages": [], "total": 0, "waiting": ["Dig"], "reactions": [] }
            }),
        ));
    }
    for project in [here.as_str(), away, far, "/elsewhere"] {
        for (launcher, panel) in [("Rake", false), ("Hoe", false), ("Nobody", false), ("", true)] {
            messages.push(json!({ "type": "open", "project": project, "launcher": launcher, "panel": panel }));
        }
    }
    let hello = json!({ "type": "hello", "name": "Old shed", "protocol": PROTOCOL });
    messages.extend([
        serde_json::to_value(Message::Response { id: 1, response: Response::Done }).unwrap(),
        serde_json::to_value(Message::Catalog(catalog("nucleus", true))).unwrap(),
        serde_json::to_value(Message::Catalog(Catalog::default())).unwrap(),
        hello,
        json!({ "type": "network", "records": [], "closed": true }),
        json!({ "type": "unpair" }),
    ]);
    every("Message", "type", &messages);
    messages
}

fn asks(cx: &mut TestAppContext, pair: &Pair, home: &str, barn: &Key) -> [(&'static str, Option<String>); 5] {
    use crate::ideas::{Actor, Event, Idea, record};
    let (near, far) = (super::mirror_id(&pair.key, "rake0001"), super::mirror_id(barn, "hoe00001"));
    let askers = [
        ("here", Some("rake0002".to_string())),
        ("shown", Some(near)),
        ("far", Some(far)),
        ("closed", Some("spade001".into())),
        ("nucleus", None),
    ];
    let word = |id: &str, text: &str| (id.to_string(), text.to_string(), String::new());
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            for (_, tab) in &askers[1..3] {
                store.lead(tab.as_ref().unwrap(), home, cx);
            }
            let nucleus = &mut store.workspace_mut(home).unwrap().nucleus;
            for (idea, tab) in &askers {
                let by = tab.clone().map_or(Actor::Nucleus, Actor::Tab);
                nucleus.ideas.push(Idea { id: idea.to_string(), tab: tab.clone(), ..Default::default() });
                let (id, text, summary) = word("tool", "Which rake?");
                let options = vec!["Big".into(), "Small".into()];
                let question = Event::Question { id, text, summary, options, about: None, files: Vec::new() };
                let (id, text, summary) = word("key", "The shed is locked.");
                let blocker = Event::Blocker { id, text, summary };
                let (id, text, summary) = word("dig", "Dig the beds.");
                for event in [question, blocker, Event::Step { id, text, summary }] {
                    record(&mut nucleus.ideas, idea, by.clone(), event).unwrap();
                }
            }
            crate::ideas::sync_notes(&mut nucleus.notes, &mut nucleus.ideas);
        })
    });
    askers
}

fn third_computer(pair: &Pair, cx: &mut TestAppContext) -> Key {
    let barn = Identity::generate().public;
    let device = Device { key: wire::encode_key(&barn), name: "Barn".into(), ..Default::default() };
    pair.uplink.update(cx, |uplink, _| uplink.roster.devices.push(device));
    barn
}

#[gpui::test]
fn nothing_another_computer_sends_stops_this_one(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    let program = if cfg!(windows) { "cmd" } else { "/usr/bin/true" };
    cx.update(|cx| {
        cx.update_global::<Settings, _>(|settings, _| {
            settings.agents = vec![crate::agents::AgentProfile {
                id: "rake".into(),
                name: "Rake".into(),
                executable: program.into(),
                ..Default::default()
            }];
            settings.shells = vec![crate::agents::ShellProfile {
                name: "Hoe".into(),
                path: program.into(),
                arguments: None,
                env: Default::default(),
                other: Default::default(),
            }];
        });
        cx.observe(&store::store(cx), |store, cx| {
            store.update(cx, |store, _| {
                let starting = store.workspaces.iter_mut().filter(|state| state.nucleus.starting);
                starting.for_each(|state| state.id = "started".into());
            });
        })
        .detach();
    });
    shed(cx, &pair);
    let barn = third_computer(&pair, cx);
    let device = pair.uplink.read_with(cx, |uplink, _| uplink.device(&barn).unwrap().clone());
    let (away, far) = (super::place::path(&pair.key, "/work/beds"), super::place::path(&barn, "/work/fence"));
    let askers = asks(cx, &pair, &home, &barn);
    let saved = cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let state = store.workspace_mut(&home).unwrap();
            state.nucleus.profile = Some("rake".into());
            for path in [&pair.folder, &away, &far] {
                state.projects.push(store::Project::new(path.clone()));
            }
            state.projects[0].tabs.push("rake0002".into());
            store.workspaces.clone()
        })
    });
    cx.update(|cx| crate::window::open(&home, cx)).unwrap();
    let settings = cx.update(|cx| cx.global::<Settings>().clone());
    let settle = |pair: &mut Pair, access: super::Access, cx: &mut TestAppContext| {
        cx.update(|cx| cx.set_global(settings.clone()));
        if cx.update(|cx| store::store(cx).read(cx).session("rake0002").is_none()) {
            own_agent(pair, "rake0002", cx);
        }
        cx.update(|cx| {
            store::store(cx).update(cx, |store, _| {
                store.workspaces.clone_from(&saved);
                store.sessions.insert(nucleus.clone(), pair.nucleus.clone());
                store.posts.clear();
                let projects = [&pair.folder, &pair.folder, &away, &far, &far];
                store.reviews = askers
                    .iter()
                    .zip(projects)
                    .enumerate()
                    .map(|(id, ((_, tab), project))| crate::review::Review {
                        id: id as u64,
                        workspace: home.clone(),
                        project: project.clone(),
                        requester: tab.clone(),
                        note: "Dug the beds.".into(),
                        checks: Vec::new(),
                        options: Vec::new(),
                        wanted: Vec::new(),
                        files: Some(vec![crate::git::Change {
                            path: "beds.png".into(),
                            status: 'M',
                            staged: false,
                            added: 1,
                            removed: 0,
                        }]),
                    })
                    .collect();
            })
        });
        shed(cx, pair);
        pair.uplink.update(cx, |uplink, _| {
            uplink.roster.devices.push(device.clone());
            uplink.device_mut(&pair.key).unwrap().access = access;
        });
        cx.run_until_parked();
    };
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let mut tabs: Vec<String> = askers.iter().filter_map(|(_, tab)| tab.clone()).collect();
    tabs.extend([nucleus.clone(), "rake0001".into(), "nucleus".into()]);
    let yard = Yard { home: home.clone(), here: text(&pair.folder), away: text(&away), far: text(&far), tabs };
    let mut id = 1000000;
    let mut waiting = 0;
    for access in [super::Access::Control, super::Access::View] {
        for sample in messages_of_others(&yard) {
            println!("{access:?} {sample}");
            settle(&mut pair, access, cx);
            let mut message: Message = serde_json::from_value(sample).unwrap();
            id += 1;
            if let Message::Request { id: own, .. } = &mut message {
                *own = id;
                waiting += 1;
            }
            let conn = pair.uplink.read_with(cx, |uplink, _| uplink.links[&pair.key].conn);
            let told = [
                NetEvent::Message(conn, message),
                NetEvent::Chunk(conn, id, vec![1]),
                NetEvent::Message(conn, Message::Sent { id }),
            ];
            for event in told {
                pair.uplink.update(cx, |uplink, cx| uplink.handle(event, cx));
            }
            pair.pump(cx);
            while let Ok(heard) = pair.heard.try_recv() {
                waiting -= usize::from(matches!(heard, Heard::Answered(_)));
            }
        }
    }
    wait("answer to every request", || {
        pair.pump(cx);
        while let Ok(heard) = pair.heard.try_recv() {
            waiting -= usize::from(matches!(heard, Heard::Answered(_)));
        }
        (waiting == 0).then_some(())
    });
    settle(&mut pair, super::Access::Control, cx);
    let conn = pair.uplink.update(cx, |uplink, _| {
        uplink.device_mut(&pair.key).unwrap().member = false;
        uplink.links[&pair.key].conn
    });
    for event in [NetEvent::Message(conn, Message::Unpair), NetEvent::Closed(conn)] {
        pair.uplink.update(cx, |uplink, cx| uplink.handle(event, cx));
        cx.run_until_parked();
    }
    assert!(pair.folder.join("beds.png").is_file());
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
fn a_file_arrives_whole_or_not_at_all_while_a_question_of_the_same_number_waits(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let key = pair.key;
    for (sent, arrives) in [(&b"tulips"[..], true), (&b"tul"[..], false)] {
        let received = pair.uplink.update(cx, |uplink, cx| {
            drop(uplink.ask(key, Request::Folders { path: String::new() }));
            let id = uplink.transfers.last();
            let received = uplink.accept_file(key, id, "seeds.txt".into(), 6, cx);
            uplink.chunk(key, id, sent.to_vec());
            uplink.sent(key, id);
            received
        });
        let file = cx.foreground_executor().block_test(received);
        assert_eq!(file.is_ok_and(|file| std::fs::read(file).unwrap() == sent), arrives);
    }
}

#[gpui::test]
fn the_nucleus_of_another_computer_is_reached_by_the_name_of_its_workspace(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    shed(cx, &pair);
    pair.run("send shed:garden water the beds", cx).unwrap().unwrap();
    let args = match pair.heard.try_recv() {
        Ok(Heard::Asked(Request::Command { args, .. })) => args.join(" "),
        other => panic!("{other:?}"),
    };
    assert_eq!(args, "send nucleus water the beds");
    let refused = |words: &str, pair: &mut Pair, cx: &mut TestAppContext| pair.run(words, cx).unwrap().unwrap_err();
    let text = "No open workspace \"pond\" on Shed. Open there: Garden.";
    assert_eq!(refused("send shed:pond water", &mut pair, cx), text);
    pair.learns(|known| known.workspaces[0].nucleus.as_mut().unwrap().tab = None, cx);
    let text = "The Nucleus of Garden on Shed is not running.";
    assert_eq!(refused("send shed:garden water", &mut pair, cx), text);
    assert!(pair.run("send barn:garden water", cx).is_none());
}

#[gpui::test]
fn a_message_waits_for_a_panel_of_the_agent_and_only_an_answer_goes_into_it(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let key = pair.key;
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
    let rule = "\u{2500}".repeat(60);
    let input =
        |text: &str| format!("\x1b[?2004h\x1b[2J\x1b[H{rule}\r\n\u{276f} {text}\r\n{rule}\r\n  ? for shortcuts");
    let panel = format!(
        "\x1b[2J\x1b[H{rule}\r\n Teach auto mode about your environment?\r\n\r\n \u{276f} 1. Yes, set it up\r\n   2. Not now\r\n\r\n Enter to confirm"
    );
    let draws = |screen: &str, cx: &mut TestAppContext| {
        pair.nucleus.update(cx, |session, _| {
            session.terminal.feed(screen.as_bytes());
            session
                .terminal
                .activity
                .last_output
                .store(crate::terminal::now_ms(), std::sync::atomic::Ordering::Release);
        });
    };
    let passes = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
        pair.uplink.update(cx, |uplink, _| drop(uplink.ask(key, Request::History)));
        let mut typed = String::new();
        wait("the end of the typing", || match pair.heard.try_recv() {
            Ok(Heard::Typed(_, text)) => {
                typed += &text;
                None
            }
            Ok(Heard::Asked(Request::History)) => Some(()),
            _ => None,
        });
        typed
    };
    pair.nucleus.update(cx, |session, _| {
        session.agent = Some(crate::agents::AgentKind::Claude);
        session.running_agent = Some("claude".into());
    });
    draws(&panel, cx);
    pair.nucleus.update(cx, |session, cx| session.type_message("Water the beds", cx));
    assert_eq!(passes(cx), "");
    pair.nucleus.update(cx, |session, cx| session.type_answer("Not now", cx));
    assert!(passes(cx).contains("Not now"));
    draws(&input(""), cx);
    assert!(passes(cx).contains("Water the beds"));
    draws(&panel, cx);
    assert_eq!(passes(cx), "");
    draws(&input(""), cx);
    let again = wait("the message once more", || Some(passes(cx)).filter(|typed| !typed.is_empty()));
    assert!(again.contains("Water the beds") && !again.contains('\r'), "{again:?}");
    draws(&input("Water the beds"), cx);
    assert_eq!(passes(cx), "\r");
    draws(&panel, cx);
    let quote = "It asked: Teach auto mode about your environment? 1. Yes, set it up 2. Not now. Enter to confirm";
    pair.nucleus.update(cx, |session, cx| session.type_message(quote, cx));
    assert_eq!(passes(cx), "");
    draws(&input(""), cx);
    assert!(wait("the quote", || Some(passes(cx)).filter(|typed| !typed.is_empty())).contains("It asked"));
}

#[gpui::test]
fn a_file_of_the_other_computer_goes_into_its_terminal_by_path(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let key = pair.key;
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
    let plan = super::place::path(&key, "/home/sam/garden/my plan.md");
    pair.nucleus.update(cx, |session, cx| session.type_project_file(&plan, cx));
    assert_eq!(pair.hear(cx), [Heard::Typed("nucleus".into(), "'/home/sam/garden/my plan.md' ".into())]);
}

impl Pair {
    fn asks(&mut self, cx: &mut TestAppContext) {
        let key = self.key;
        self.uplink.update(cx, |uplink, cx| uplink.receive_catalog(key, catalog("nucleus", true), cx));
        let question = ChatMessage { text: "Shall I water bed 1?".into(), at: Some(1000), ..Default::default() };
        let chat = RemoteChat { total: Some(1), messages: Some(vec![question]), ..Default::default() };
        self.uplink.update(cx, |uplink, cx| uplink.receive_chat(key, "nucleus", chat, cx));
        self.nucleus.update(cx, |session, _| session.chat.capable = true);
    }

    fn says(&mut self, text: &str, cx: &mut TestAppContext) {
        self.nucleus.update(cx, |session, cx| {
            session.composer(cx).update(cx, |composer, cx| composer.insert(text, cx));
            session.send_chat(cx);
        });
    }

    fn seat(&self, cx: &mut TestAppContext) -> Option<(&'static str, bool)> {
        self.nucleus.read_with(cx, |session, _| session.chat.reactions.seat(0).map(|seat| (seat.emoji, seat.sent)))
    }

    fn reacted(&mut self, cx: &mut TestAppContext) -> (nucli_core::react::Kept, bool) {
        wait("reaction", || {
            self.pump(cx);
            match self.heard.try_recv() {
                Ok(Heard::Asked(Request::Tab { action: TabAction::React { kept, on }, .. })) => Some((kept, on)),
                Ok(other) => panic!("{other:?}"),
                Err(_) => None,
            }
        })
    }
}

#[gpui::test]
fn a_reaction_waits_on_the_computer_of_the_agent_and_leaves_with_the_next_message(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.asks(cx);
    pair.nucleus.update(cx, |session, cx| session.react(0, "👍", cx));
    let (kept, on) = pair.reacted(cx);
    assert_eq!((kept.emoji.as_str(), kept.at, kept.sent, on), ("👍", Some(1000), None, true));
    assert_eq!(pair.seat(cx), Some(("👍", false)));
    pair.nucleus.update(cx, |session, cx| session.send_chat(cx));
    std::thread::sleep(Duration::from_millis(100));
    pair.pump(cx);
    assert!(pair.heard.try_recv().is_err());

    pair.says("Bed 2 too", cx);
    let heard = pair.hear(cx);
    let Some(Heard::Typed(_, text)) = heard.last() else { panic!("{heard:?}") };
    assert!(text.contains("[react 👍]") && text.contains("Bed 2 too"), "{text:?}");
    let (kept, on) = pair.reacted(cx);
    assert_eq!((kept.sent.as_deref(), on), (Some("[react 👍]"), true));
    assert_eq!(pair.seat(cx), Some(("👍", true)));

    let there = RemoteChat { reactions: Some(Vec::new()), ..Default::default() };
    pair.uplink.update(cx, |uplink, cx| uplink.receive_chat(pair.key, "nucleus", there, cx));
    assert_eq!(pair.seat(cx), None);
}

#[gpui::test]
fn a_refused_reaction_goes_away_and_an_older_computer_gets_it_with_the_message(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Files, cx);
    pair.asks(cx);
    pair.nucleus.update(cx, |session, cx| session.react(0, "👍", cx));
    pair.reacted(cx);
    wait("refusal", || {
        pair.pump(cx);
        pair.seat(cx).is_none().then_some(())
    });
    let key = pair.key;
    pair.uplink.update(cx, |uplink, _| {
        uplink.links.get_mut(&key).unwrap().hello.protocol = protocol::REACT_PROTOCOL - 1;
    });
    pair.nucleus.update(cx, |session, cx| session.react(0, "🎉", cx));
    pair.says("Go on", cx);
    let heard = pair.hear(cx);
    let [Heard::Typed(_, text)] = heard.as_slice() else { panic!("{heard:?}") };
    assert!(text.contains("[react 🎉]") && text.contains("Go on"));
    pair.nucleus.update(cx, |session, _| session.remote.as_mut().unwrap().online = false);
    assert!(!pair.nucleus.read_with(cx, |session, _| session.can_react_to(0)));
}

#[gpui::test]
fn a_reaction_of_another_device_leaves_with_what_the_agent_gets_next(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    let session = cx.update(|cx| {
        let remote = pair.nucleus.read(cx).remote.clone().unwrap();
        let tab = RemoteTab { kind: Kind::Agent, running: true, ..Default::default() };
        let (session, _) = Session::mirror("rake0002".into(), remote, &tab, Box::new(|_| true), cx);
        session.update(cx, |session, _| {
            session.remote = None;
            let question = crate::messages::Message::new(crate::messages::Role::Assistant, "Shall I water bed 1?");
            session.chat.update(1, vec![question]);
            session.chat.capable = true;
        });
        store::store(cx).update(cx, |store, _| {
            store.sessions.insert("rake0002".into(), session.clone());
            let mut project = store::Project::new(pair.folder.clone());
            project.tabs.push("rake0002".into());
            store.workspaces[0].projects.push(project);
        });
        session
    });
    let react = |emoji: &str, on: bool, cx: &mut TestAppContext| {
        let kept =
            nucli_core::react::Kept { emoji: emoji.into(), quote: "Shall I water bed 1?".into(), ..Default::default() };
        let request = Request::Tab { tab: "rake0002".into(), action: TabAction::React { kept, on } };
        pair.uplink.update(cx, |uplink, cx| uplink.host_request(pair.key, 1, request, cx));
        cx.run_until_parked();
        session.read_with(cx, |session, _| session.saved_tab().reactions.len())
    };
    let allow = |access, cx: &mut TestAppContext| {
        pair.uplink.update(cx, |uplink, _| uplink.device_mut(&pair.key).unwrap().access = access);
    };
    allow(super::Access::View, cx);
    assert_eq!(react("👍", true, cx), 0);
    allow(super::Access::Control, cx);
    assert_eq!(react("nonsense", true, cx), 0);
    session.update(cx, |session, _| session.chat.capable = false);
    assert_eq!(react("👍", true, cx), 0);
    session.update(cx, |session, _| session.chat.capable = true);
    assert_eq!(react("👍", true, cx), 1);
    assert_eq!(react("👍", false, cx), 0);
    assert_eq!(react("🎉", true, cx), 1);
    let line = "[nucli] tab ab: finished";
    session.update(cx, |session, cx| {
        assert_eq!(session.with_reactions("/compact", cx), "/compact");
        let text = session.with_reactions(line, cx);
        assert_eq!(text, format!("[react 🎉]\n{line}"));
        assert_eq!(session.chat.reactions.seat(0).map(|seat| seat.sent), Some(true));
        let mut messages = session.chat.messages.to_vec();
        messages.push(crate::messages::Message::new(crate::messages::Role::User, &text));
        session.chat.update(2, messages);
        assert!(session.saved_tab().reactions.is_empty() && session.chat.marks().contains_key(&0));
        assert_eq!(session.chat.messages[1].text, line);
        assert_eq!(session.with_reactions(line, cx), line);
    });
}

#[gpui::test]
fn a_tab_of_another_computer_keeps_the_choice_between_chat_and_terminal(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let shown = |cx: &mut TestAppContext| pair.nucleus.read_with(cx, |session, _| session.chat.shown);
    let news = |running: bool, chat: bool, cx: &mut TestAppContext| {
        let mut news = catalog("nucleus", running);
        let nucleus = news.workspaces[0].nucleus.as_mut().unwrap();
        nucleus.tab.as_mut().unwrap().chat = chat;
        pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(pair.key, news, cx));
    };
    let (_, window) = cx.add_window_view(|_, _| gpui::Empty);
    let switch = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| pair.nucleus.update(cx, |session, cx| session.toggle_chat(window, cx)));
    };
    assert!(shown(window));
    switch(window);
    assert!(!shown(window));
    for running in [true, false, true] {
        news(running, true, window);
        assert!(!shown(window));
    }
    switch(window);
    news(false, true, window);
    assert!(shown(window));
    pair.uplink.update(window, |uplink, _| uplink.links.get_mut(&pair.key).unwrap().catalog = None);
    switch(window);
    assert!(!shown(window));
    news(true, false, window);
    switch(window);
    assert!(!shown(window));
    news(true, true, window);
    assert!(shown(window));
}

#[gpui::test]
fn an_empty_chat_of_an_offline_computer_says_that_it_is_offline(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let asks = |online: bool, cx: &mut TestAppContext| {
        pair.nucleus.update(cx, |session, _| {
            session.remote.as_mut().unwrap().online = online;
            crate::chat::invitation(session)
        })
    };
    assert_eq!(asks(true, cx), "what should it do?");
    let device = pair.nucleus.read_with(cx, |session, _| session.remote.as_ref().unwrap().device.clone());
    assert_eq!(asks(false, cx), format!("its messages show when {device} is back"));
}

#[gpui::test]
fn a_tab_of_another_computer_opens_as_the_settings_here_say(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let opens = |chat: bool, nucleus: bool, cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.update_global::<Settings, _>(|settings, _| settings.agent_chat = chat);
            let remote = pair.nucleus.read(cx).remote.clone().unwrap();
            let tab = RemoteTab { kind: Kind::Agent, running: true, chat: true, nucleus, ..Default::default() };
            let (session, _) = Session::mirror("rake0002".into(), remote, &tab, Box::new(|_| true), cx);
            session.read(cx).chat.shown
        })
    };
    assert!(opens(true, false, cx));
    assert!(!opens(false, false, cx));
    assert!(opens(false, true, cx));
}

#[gpui::test]
fn a_command_that_cannot_reach_another_computer_says_why(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    shed(cx, &pair);
    let garden = cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let far = store.remotes.iter_mut().find(|state| state.host.is_some()).unwrap();
            far.nucleus.shown = true;
            far.id.clone()
        })
    });
    let home = cx.update(|cx| store::store(cx).read(cx).workspaces[0].id.clone());
    let view = |workspace: String, cx: &mut TestAppContext| {
        let (view, _) = cx.add_window_view(|window, cx| crate::window::WorkspaceView::new(workspace, window, cx));
        view
    };
    let (far, near) = (view(garden, cx), view(home, cx));
    let reasons = |view: &Entity<crate::window::WorkspaceView>, cx: &mut TestAppContext| {
        view.read_with(cx, |view, cx| {
            let command = |command: &crate::commands::Command| {
                Some((command.name, super::blocked::reason(view, command.name, cx)?))
            };
            crate::commands::COMMANDS.iter().filter_map(command).collect::<HashMap<_, _>>()
        })
    };
    let control = |control: Option<bool>, cx: &mut TestAppContext| {
        pair.uplink.update(cx, |uplink, _| {
            let link = uplink.links.get_mut(&pair.key).unwrap();
            link.catalog = control.map(|control| Catalog { control, ..catalog("nucleus", true) }.into());
        })
    };
    assert_eq!(reasons(&near, cx), HashMap::new());
    control(Some(true), cx);
    let own = reasons(&far, cx);
    assert_eq!(own["delete_workspace"], "only in Nucli on Shed");
    assert_eq!(own["toggle_keep_awake"], "Shed does not offer it");
    assert!(!own.contains_key("new_shell") && !own.contains_key("restart_nucleus") && !own.contains_key("rename_tab"));
    control(Some(false), cx);
    let watches = reasons(&far, cx);
    for command in ["new_shell", "new_agent", "restart_nucleus", "rename_tab", "clear", "rename_workspace"] {
        assert_eq!(watches[command], "this computer only watches Shed", "{command}");
    }
    assert!(!watches.contains_key("toggle_chat") && !watches.contains_key("find"));
    control(None, cx);
    assert_eq!(reasons(&far, cx)["new_agent"], "Shed is offline");
    assert_eq!(reasons(&near, cx), HashMap::new());
}

#[gpui::test]
fn a_task_is_picked_from_another_computer_by_its_card(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let idea = |id: &str, title: &str, parent: Option<&str>, note: Option<&str>| crate::ideas::Idea {
                id: id.into(),
                title: title.into(),
                parent: parent.map(String::from),
                note: note.map(String::from),
                ..Default::default()
            };
            store.workspace_mut(&home).unwrap().nucleus.ideas = vec![
                idea("beds", "Water the beds", None, Some("beds")),
                idea("rose", "Water the roses", Some("beds"), None),
            ];
        })
    });
    let mut pick = |item: &str, pick: &str, cx: &mut TestAppContext| {
        let action = json!({ "do": "pick", "note": "beds", "item": item, "pick": pick });
        let request = json!({ "kind": "nucleus", "workspace": "Personal", "action": action });
        assert_eq!(ask(&mut pair, request, cx), Response::Done);
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            store.workspace(&home).unwrap().nucleus.ideas.iter().map(|idea| idea.status).collect::<Vec<_>>()
        })
    };
    use crate::ideas::Status::{Dropped, Todo};
    assert_eq!(pick("Water the roses", "close", cx), [Todo, Dropped]);
    assert_eq!(pick("Water the beds", "close", cx), [Dropped, Dropped]);
    assert_eq!(pick("Water the beds", "reopen", cx), [Todo, Dropped]);
}

#[gpui::test]
fn a_tab_in_two_windows_answers_in_the_one_used_last(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let away = shed(cx, &pair);
    let shower = |last: Option<&str>, cx: &mut TestAppContext| {
        cx.update(|cx| {
            store::store(cx).update(cx, |store, _| {
                store.last_workspace = last.map(String::from);
                store.shower_of(&away).map(|workspace| workspace.id.clone())
            })
        })
    };
    let (home, garden) = cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let mut project = store::Project::new(super::place::path(&pair.key, "/work/beds"));
            project.tabs = vec![away.clone()];
            store.workspaces[0].projects = vec![project.clone()];
            let garden = store.remotes.iter_mut().find(|state| state.host.is_some()).unwrap();
            garden.projects = vec![project];
            let garden = garden.id.clone();
            (store.workspaces[0].id.clone(), garden)
        })
    });
    assert_eq!(shower(None, cx), Some(home.clone()));
    assert_eq!(shower(Some(&garden), cx), Some(garden));
    assert_eq!(shower(Some(&home), cx), Some(home.clone()));
    assert_eq!(shower(Some("elsewhere"), cx), Some(home));
}

impl Pair {
    fn idea(&self, words: &[&str], cx: &mut TestAppContext) -> Result<String, String> {
        let nucleus = self.nucleus.read_with(cx, |session, _| session.id.clone());
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        cx.update(|cx| crate::control::as_caller(&nucleus, "idea", &words, cx)())
    }

    fn asks_home(&self, mirror: &str, words: &[&str], cx: &mut TestAppContext) -> Result<String, String> {
        let words: Vec<String> = std::iter::once("idea").chain(words.iter().copied()).map(String::from).collect();
        cx.update(|cx| crate::control::from_guest(mirror, &words, cx)())
    }

    fn garden(&self, cx: &mut TestAppContext) -> String {
        let key = wire::encode_key(&self.key);
        cx.update(|cx| {
            let remotes = &store::store(cx).read(cx).remotes;
            let ours = |remote: &&store::Workspace| remote.host.as_ref().is_some_and(|host| host.key == key);
            remotes.iter().find(ours).unwrap().id.clone()
        })
    }

    fn learns(&self, change: impl FnOnce(&mut Catalog), cx: &mut TestAppContext) {
        self.uplink.update(cx, |uplink, cx| {
            let mut known = (**uplink.links[&self.key].catalog.as_ref().unwrap()).clone();
            change(&mut known);
            uplink.receive_catalog(self.key, known, cx);
        });
        cx.run_until_parked();
    }

    fn place(&self, home: &str, tab: &str, cx: &mut TestAppContext) -> Option<PathBuf> {
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            store.session(tab)?;
            Some(store.workspace(home)?.project_of(tab)?.path.clone())
        })
    }

    fn tells(&mut self, cx: &mut TestAppContext) -> (String, String) {
        cx.update(|cx| store::store(cx).update(cx, |store, cx| store.deliver(cx)));
        wait("a line for the agent", || {
            self.pump(cx);
            match self.heard.try_recv() {
                Ok(Heard::Asked(Request::Post { post: protocol::Post::Tell { tab, line, home }, .. })) => {
                    assert!(home.is_some());
                    Some((tab, line))
                }
                _ => None,
            }
        })
    }
}

fn worker(id: &str, project: &str) -> RemoteTab {
    RemoteTab {
        id: id.into(),
        title: "Rake".into(),
        kind: Kind::Agent,
        agent: Some("claude".into()),
        running: true,
        chat: true,
        project: project.into(),
        ..Default::default()
    }
}

#[gpui::test]
fn an_agent_that_already_runs_on_another_computer_goes_on_an_idea_here(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    let shell = RemoteTab { kind: Kind::Shell, agent: None, ..worker("spade001", "/work/beds") };
    pair.learns(|known| known.tabs.extend([worker("hoe00001", "/work/beds"), shell]), cx);
    assert_eq!(pair.idea(&["add", "beds", "Rake the beds", "--tab", "rake0001"], cx).unwrap(), "Added idea beds.");
    assert_eq!(pair.place(&home, &rake, cx), Some(super::place::path(&pair.key, "/work/beds")));
    let (tab, line) = pair.tells(cx);
    assert!(tab == "rake0001" && line.starts_with("[nucli] idea beds is assigned to you."), "{line}");
    let asks = ["ask", "beds", "tool", "Which rake?", "Big", "Small"];
    pair.asks_home(&rake, &asks, cx).unwrap();
    assert!(pair.told(cx)[0].contains("asks: Which rake?"));
    assert!(pair.asks_home(&rake, &["child", "beds", "edge", "hoe00001"], cx).unwrap().contains("hoe00001"));
    let hoe = super::mirror_id(&pair.key, "hoe00001");
    pair.asks_home(&hoe, &["report", "edge", "Cut the edge."], cx).unwrap();
    cx.update(|cx| {
        let store = store::store(cx).read(cx);
        let ideas = &store.workspace(&home).unwrap().nucleus.ideas;
        let known = |id: &str| ideas.iter().find(|idea| idea.id == id).unwrap();
        assert_eq!((known("beds").tab.as_ref(), known("edge").parent.as_deref()), (Some(&rake), Some("beds")));
        assert_eq!(known("beds").project, Some(super::place::path(&pair.key, "/work/beds")));
        assert!(store.session(&rake).unwrap().read(cx).supervised && store.home_of(&hoe) == Some(home.as_str()));
    });
    pair.idea(&["add", "fence", "Paint the fence"], cx).unwrap();
    assert!(pair.idea(&["assign", "fence", "hoe00001"], cx).unwrap().contains("hoe00001"));
    for (tab, reason) in [("spade001", "not an agent"), ("nucleus", "is a Nucleus"), ("nothing1", "No tab nothing1")] {
        let refused = pair.idea(&["assign", "fence", tab], cx).unwrap_err();
        assert!(refused.contains(reason), "{refused}");
    }
    pair.learns(|known| known.control = false, cx);
    assert!(pair.idea(&["assign", "fence", "rake0001"], cx).unwrap_err().contains("only watch"));
}

#[gpui::test]
fn what_runs_on_another_computer_is_marked_and_counted(cx: &mut TestAppContext) {
    use super::mark::{self, Elsewhere, Reach};
    use crate::session::Activity;
    use crate::titlebar::{Status, agents};
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    shed(cx, &pair);
    let own = cx.update(|cx| crate::settings::get(cx).uplink.device_name());
    let me = pair.uplink.read_with(cx, |uplink, _| *uplink.identity());
    pair.learns(
        |known| {
            let garden = |tab: RemoteTab| RemoteTab { workspace: "Garden".into(), ..tab };
            let path = |key: &Key, raw: &str| super::place::path(key, raw).to_string_lossy().into_owned();
            let (pond, hut) = (path(&[9; 32], "/work/pond"), path(&me, "/work/hut"));
            let project = |path: &str, name: &str, computer: Option<&str>| RemoteProject {
                path: path.into(),
                name: name.into(),
                workspace: "Garden".into(),
                computer: computer.map(String::from),
                ..Default::default()
            };
            known.projects = vec![
                project("/work/beds", "beds", None),
                project(&pond, "pond", Some("tower")),
                project(&hut, "hut", Some(&own)),
            ];
            let busy = |id: &str, project: &str, computer: Option<&str>| {
                let computer = computer.map(String::from);
                garden(RemoteTab { activity: Activity::Working, computer, ..worker(id, project) })
            };
            known.tabs = vec![
                busy("rake0001", "/work/beds", None),
                busy("hoe00001", &pond, Some("tower")),
                busy("saw00001", &hut, Some(&own)),
                RemoteTab { offline: true, cut: true, ..busy("axe00001", &pond, Some("tower")) },
            ];
        },
        cx,
    );
    let mirror = |tab: &str| super::mirror_id(&pair.key, tab);
    let shed = wire::encode_key(&pair.key);
    fn hosted<'a>(store: &'a store::Store, key: &str) -> Option<&'a store::Workspace> {
        store.remotes.iter().find(|state| state.host.as_ref().is_some_and(|host| host.key == key))
    }
    let place = |garden: bool, tab: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            let state = if garden { hosted(store, &shed) } else { store.workspace(&home) }.unwrap();
            let marked = mark::of_session(state, store.session(&mirror(tab)).unwrap().read(cx), cx);
            marked.map(|place| (place.name, place.reach))
        })
    };
    let on = |name: &str, reach: Reach| Some((name.to_string(), reach));
    assert_eq!(place(true, "rake0001", cx), None);
    assert_eq!(place(true, "saw00001", cx), None);
    assert_eq!(place(true, "hoe00001", cx), on("tower", Reach::Online));
    assert_eq!(place(true, "axe00001", cx), on("tower", Reach::Offline));
    assert_eq!(place(false, "rake0001", cx), on("Shed", Reach::Online));
    assert_eq!(place(false, "hoe00001", cx), on("tower", Reach::Online));

    let counted = |garden: bool, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            let state = if garden { hosted(store, &shed) } else { store.workspace(&home) }.unwrap();
            let rows = agents(state, store, cx).into_iter().filter(|row| row.listed && row.title != "Nucleus");
            let mut rows: Vec<Status> = rows.map(|row| row.status).collect();
            rows.sort();
            rows
        })
    };
    assert_eq!(counted(true, cx), [Status::Working, Status::Working, Status::Working, Status::Offline]);
    assert_eq!(counted(false, cx), []);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            store.started_from(&mirror("rake0001"), &nucleus, cx);
            store.lead(&mirror("hoe00001"), &home, cx);
        })
    });
    pair.learns(|_| (), cx);
    assert_eq!(counted(false, cx), [Status::Working, Status::Working]);

    let conn = pair.uplink.read_with(cx, |uplink, _| uplink.links[&pair.key].conn);
    pair.uplink.update(cx, |uplink, cx| uplink.closed(conn, cx));
    assert_eq!(counted(false, cx), [Status::Offline, Status::Offline]);
    assert_eq!(place(false, "rake0001", cx), on("Shed", Reach::Offline));
    let words = Elsewhere { name: "Shed".into(), reach: Reach::Offline };
    assert_eq!(words.text(), format!("{} Shed, offline", crate::icons::DISCONNECT));
}

#[gpui::test]
fn old_pairs_join_only_after_a_question_and_never_through_a_watcher(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    shed(cx, &pair);
    pair.uplink.update(cx, |uplink, cx| {
        let there = Identity::generate();
        let (key, sign) = (there.public, Signer::new(&there).sign);
        let link = uplink.links.remove(&pair.key).unwrap();
        uplink.links.insert(key, link);
        let device = |name: &str, key: Key, access| Device {
            key: wire::encode_key(&key),
            sign: sign.clone(),
            name: name.into(),
            os: "linux".into(),
            access,
            ..Default::default()
        };
        uplink.roster.devices =
            vec![device("Shed", key, super::Access::View), device("Tower", [9; 32], super::Access::Control)];
        let shed = uplink.roster.devices[0].key.clone();
        let tower = uplink.roster.devices[1].key.clone();
        let set = |uplink: &mut Uplink, control: bool| {
            let catalog = uplink.links[&key].catalog.as_deref().unwrap().clone();
            let link = uplink.links.get_mut(&key).unwrap();
            link.catalog = Some(std::sync::Arc::new(Catalog { control, ..catalog }));
        };

        set(uplink, false);
        uplink.plan_join(cx);
        assert_eq!(uplink.plan, Some(vec![(shed.clone(), None), (tower.clone(), None)]));
        uplink.plan_role(&shed, Some(Role::Both), cx);
        uplink.join_planned(cx);
        assert!(uplink.note.take().unwrap().contains("Shed lets this computer only watch"));
        assert!(uplink.roster.network.is_none() && uplink.roster.devices.iter().all(|device| device.invited.is_none()));
        uplink.roster.devices[0].invited = Some(Role::Both);
        uplink.greet_member(key, cx);
        assert!(uplink.roster.network.is_none());
        uplink.roster.devices[0].invited = None;

        set(uplink, true);
        assert!(uplink.roster.network.is_none());
        uplink.plan_join(cx);
        assert_eq!(uplink.plan, Some(vec![(shed.clone(), Some(Role::Controlled)), (tower, None)]));
        uplink.plan_role(&shed, None, cx);
        uplink.join_planned(cx);
        assert!(uplink.roster.network.is_none() && uplink.plan.is_none());
        uplink.plan_join(cx);
        uplink.join_planned(cx);
        let network = uplink.roster.network.as_ref().unwrap();
        assert_eq!(network.members().count(), 2);
        assert_eq!(network.member(&shed).unwrap().role, Role::Controlled);
        assert_eq!(uplink.outside().count(), 1);
    });
}

#[gpui::test]
fn only_the_file_that_was_named_is_kept(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let path = pair.folder.join("pond.png");
    std::fs::write(&path, b"picture").unwrap();
    let sent = crate::kept::keep_all(vec![(None, path)]).unwrap().remove(0);
    let kept = crate::kept::place(&sent);
    let mut fetch = |file: crate::kept::Attached, cx: &mut TestAppContext| {
        std::fs::remove_dir_all(kept.parent().unwrap()).unwrap();
        let (key, done) = (pair.key, std::rc::Rc::new(std::cell::RefCell::new(None)));
        let told = done.clone();
        cx.spawn(async move |mut cx| {
            let brought = crate::kept::bring(file, Some(key), &mut cx).await;
            *told.borrow_mut() = Some(brought);
        })
        .detach();
        wait("the file", || {
            pair.pump(cx);
            done.borrow_mut().take()
        })
    };
    assert_eq!(fetch(sent.clone(), cx).as_ref(), Ok(&kept));
    let other = crate::kept::Attached { id: "a".repeat(32), ..sent.clone() };
    assert!(fetch(other, cx).unwrap_err().contains("a different file"));
    assert!(!kept.exists());
}

#[gpui::test]
fn questions_with_more_files_than_fit_are_refused(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    pair.idea(&["add", "beds", "Rake the beds", "--tab", "rake0001"], cx).unwrap();
    let (tab, _) = pair.tells(cx);
    let mut asks = |question: usize, count: usize| {
        let file = |index| json!({ "id": format!("{question:016x}{index:016x}"), "name": "a.md", "size": 100 << 20 });
        let files: Vec<Value> = (0..count).map(file).collect();
        let args = ["idea", "ask", "beds", &format!("tool{question}"), "Which rake?"];
        ask(&mut pair, json!({ "kind": "idea", "tab": tab, "args": args, "files": files }), cx)
    };
    assert!(matches!(asks(1, 12), Response::Answer { .. }));
    let full = asks(2, 12);
    assert!(matches!(&full, Response::Failed { reason } if reason.contains("2 GB")), "{full:?}");
    assert!(matches!(asks(1, 12), Response::Answer { .. }));
    assert!(matches!(asks(2, 0), Response::Answer { .. }));
}

#[gpui::test]
fn the_files_of_a_question_come_along_from_the_computer_of_the_agent(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    pair.idea(&["add", "beds", "Rake the beds", "--tab", "rake0001"], cx).unwrap();
    let (tab, _) = pair.tells(cx);
    let near = crate::kept::keep_all(vec![(Some(1), pair.folder.join("beds.png"))]).unwrap().remove(0);
    let kept = crate::kept::place(&near);
    std::fs::remove_file(&kept).unwrap();
    let args = ["idea", "ask", "beds", "tool", "Which rake?", "Big", "Small"];
    let file = serde_json::to_value(&near).unwrap();
    let asked = json!({ "kind": "idea", "tab": tab, "args": args, "files": [file] });
    assert!(matches!(ask(&mut pair, asked.clone(), cx), Response::Answer { .. }));
    let files = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let state = store::store(cx).read(cx).workspace(&home).unwrap();
            let idea = state.nucleus.ideas.iter().find(|idea| idea.id == "beds").unwrap();
            idea.pending()[0].event.files().to_vec()
        })
    };
    let from = Some(wire::encode_key(&pair.key));
    assert_eq!(files(cx), [crate::kept::Attached { from, ..near.clone() }]);
    wait("the file", || {
        pair.pump(cx);
        kept.is_file().then_some(())
    });
    assert_eq!(std::fs::read(&kept).unwrap(), b"picture");
    assert!(pair.told(cx)[0].contains("(option 2)"));

    let place = near.place();
    std::fs::remove_file(&kept).unwrap();
    pair.heard.try_iter().for_each(drop);
    let load = json!({ "kind": "download", "project": "nucli-uplink", "path": place });
    let request: Request = serde_json::from_value(load).unwrap();
    pair.uplink.update(cx, |uplink, cx| uplink.host_request(pair.key, 1, request, cx));
    let mut bytes = Vec::new();
    let response = wait("the file on the way through", || {
        pair.pump(cx);
        match pair.heard.try_recv().ok()? {
            Heard::Piece(data) => bytes.extend(data),
            Heard::Answered(response) => return Some(response),
            _ => {}
        }
        None
    });
    assert_eq!((response, bytes.as_slice()), (Response::Done, b"picture".as_slice()));
    for request in [
        json!({ "kind": "files", "project": "nucli-uplink", "folder": "" }),
        json!({ "kind": "tree", "project": "nucli-uplink" }),
        json!({ "kind": "download", "project": "nucli-uplink", "path": "../uplink.json" }),
    ] {
        assert!(refused(ask(&mut pair, request, cx)));
    }
}

#[gpui::test]
fn an_agent_of_another_computer_has_a_place_here_without_an_open_project(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    pair.learns(|known| known.tabs.extend([worker("hoe00001", ""), worker("fork0001", "")]), cx);
    let (hoe, fork) = (super::mirror_id(&pair.key, "hoe00001"), super::mirror_id(&pair.key, "fork0001"));
    let beds = super::place::path(&pair.key, "/work/beds");
    pair.idea(&["add", "edge", "Cut the edge", "--tab", "hoe00001"], cx).unwrap();
    assert_eq!((pair.place(&home, &hoe, cx), pair.place(&home, &fork, cx)), (Some(PathBuf::new()), None));
    pair.idea(&["add", "beds", "Rake the beds", "--tab", "rake0001"], cx).unwrap();
    assert_eq!(pair.place(&home, &rake, cx), Some(beds.clone()));
    cx.update(|cx| crate::actions::remove_project(&home, &beds, cx));
    cx.run_until_parked();
    assert_eq!(pair.place(&home, &rake, cx), Some(PathBuf::new()));
    let shared = offered(&pair, cx);
    let shared = shared.tabs.iter().find(|tab| tab.id == "hoe00001").unwrap();
    assert_eq!((shared.project.as_str(), shared.computer.is_some()), ("", true));
    pair.asks_home(&hoe, &["result", "edge", "The edge is cut"], cx).unwrap();
    let shared = offered(&pair, cx).workspaces[0].nucleus.clone().unwrap();
    let edge = shared.ideas.iter().flatten().find(|idea| idea.id == "edge").unwrap();
    assert_eq!(edge.tab.as_deref(), Some("hoe00001"));
    assert_eq!(edge.log.last().unwrap().by, crate::ideas::Actor::Tab("hoe00001".into()));
    pair.run("send fork0001 turn the soil", cx).unwrap().unwrap();
    pair.learns(|_| (), cx);
    assert_eq!(pair.place(&home, &fork, cx), Some(PathBuf::new()));

    let conn = pair.uplink.update(cx, |uplink, _| uplink.links[&pair.key].conn);
    pair.uplink.update(cx, |uplink, cx| uplink.closed(conn, cx));
    let refused = pair.idea(&["assign", "edge", "rake0001"], cx).unwrap_err();
    assert!(refused.contains("Shed is not online"), "{refused}");
    let tree = pair.idea(&["tree"], cx).unwrap();
    assert!(tree.contains("tab hoe00001 offline"), "{tree}");
    let saved = cx.update(|cx| store::store(cx).read(cx).snapshot(false, cx));
    assert!(saved.workspaces.iter().all(|state| state.scratch.tabs.is_empty()));
    let led = serde_json::to_string(&saved.led).unwrap();
    pair.uplink.update(cx, |uplink, cx| {
        for tab in [&hoe, &rake, &fork] {
            uplink.close_mirror(tab, cx);
        }
        let store = store::store(cx);
        store.update(cx, |store, _| {
            store.workspaces[0].scratch.tabs.clear();
            store.led = serde_json::from_str(&led).unwrap();
        });
        uplink.recall_led(cx);
    });
    assert_eq!(pair.place(&home, &hoe, cx), Some(PathBuf::new()));
    cx.update(|cx| {
        let session = store::store(cx).read(cx).session(&hoe).unwrap().read(cx);
        assert!(session.is_offline() && session.supervised && session.kind == Kind::Agent);
        assert_eq!((session.display_title(), crate::control::status(session)), ("Rake".into(), "offline".into()));
    });
}

#[gpui::test]
fn an_agent_with_an_idea_here_still_works_on_one_of_another_computer(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    let computer = wire::encode_key(&pair.key);
    let agent = pair.nucleus.update(cx, |session, _| {
        session.guest = Some(crate::posts::End { computer, id: "garden".into() });
        session.nucleus = false;
        session.id.clone()
    });
    let mut goes = |words: &[&str], cx: &mut TestAppContext| {
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let answer = cx.update(|cx| {
            store::store(cx).update(cx, |store, _| {
                store.remotes.iter_mut().chain(&mut store.workspaces).for_each(|state| state.nucleus.tab = None);
                let own = &mut store.workspaces[0];
                (own.uplink, own.scratch.tabs) = (Some(true), vec![agent.clone()]);
                let idea = crate::ideas::Idea { id: "old".into(), tab: Some(agent.clone()), ..Default::default() };
                own.nucleus.ideas = vec![idea];
            });
            crate::control::homeward(&agent, "idea", &words, cx)
        });
        let Some(answer) = answer else { return false };
        let (tell, told) = channel();
        std::thread::spawn(move || tell.send(answer()));
        wait("answer", || {
            pair.pump(cx);
            told.try_recv().ok()
        })
        .unwrap();
        true
    };
    assert!(!goes(&["report", "old", "Swept."], cx));
    assert!(goes(&["report", "beds", "Raked."], cx));
    assert!(!goes(&["list"], cx));
}

#[gpui::test]
fn the_window_starts_an_agent_of_another_computer_by_its_kind(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    cx.update(|cx| {
        let own = crate::agents::AgentProfile {
            id: "7f".into(),
            name: "Claude Code".into(),
            executable: "claude".into(),
            ..Default::default()
        };
        cx.update_global::<Settings, _>(|settings, _| settings.agents = vec![own]);
    });
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    let words = ["id:7f", "-p", "shed/beds", "rake them"].map(String::from);
    let answer = cx.update(|cx| crate::control::as_caller(&nucleus, "new", &words, cx));
    let (tell, told) = channel();
    std::thread::spawn(move || tell.send(answer()));
    wait("answer", || {
        pair.pump(cx);
        told.try_recv().ok()
    })
    .unwrap();
    let Ok(Heard::Asked(Request::Command { args, .. })) = pair.heard.try_recv() else { panic!() };
    assert_eq!(args[..2], ["new", "claude"]);
}

#[gpui::test]
fn a_review_of_a_project_of_this_computer_opens_and_follows_its_files(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    let root = pair.folder.join("orchard");
    std::fs::create_dir_all(&root).unwrap();
    crate::git::run_checked(&root, &["init", "-q"]).unwrap();
    std::fs::write(root.join("trees.md"), "apple\n").unwrap();
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    cx.update(|cx| {
        let project = store::Project::new(root.clone());
        store::store(cx).update(cx, |store, _| store.workspaces[0].projects.push(project));
        let words = ["-p", "orchard", "look"].map(String::from);
        crate::control::as_caller(&nucleus, "review", &words, cx)().unwrap();
    });
    let files = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update(|cx| store::store(cx).read(cx).reviews[0].files.as_ref().map_or(0, Vec::len))
    };
    assert_eq!(files(cx), 1);
    std::fs::write(root.join("beds.md"), "six rows\n").unwrap();
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.refresh_reviews(&[root], cx)));
    assert_eq!(files(cx), 2);
}

#[gpui::test]
fn commits_of_another_computer_are_read_again_only_after_a_git_change_in_sight(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let path = super::place::path(&pair.key, "/work/beds");
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let state = store.workspace_mut(&home).unwrap();
            state.projects = vec![store::Project::new(path.clone())];
            state.selected = Some(crate::persist::Selected::Project(path.clone()));
        });
        crate::docks_view::show(View::Commits, cx);
    });
    cx.add_window_view(|window, cx| crate::window::WorkspaceView::new(home.clone(), window, cx));
    let mut reads = |revision: u64, commits: Option<u64>, cx: &mut TestAppContext| {
        pair.uplink.update(cx, |uplink, cx| {
            let mut known = Catalog::clone(uplink.links[&pair.key].catalog.as_ref().unwrap());
            (known.projects[0].revision, known.projects[0].commits) = (revision, commits);
            uplink.receive_catalog(pair.key, known, cx);
        });
        let until = Instant::now() + Duration::from_millis(300);
        let mut count = 0;
        while Instant::now() < until {
            pair.pump(cx);
            cx.update(|cx| assert!(store::store(cx).read(cx).progress.is_empty()));
            let log =
                |heard: &Heard| matches!(heard, Heard::Asked(Request::Query { query, .. }) if query["query"] == "log");
            count += pair.heard.try_iter().filter(log).count();
            std::thread::sleep(Duration::from_millis(5));
        }
        count
    };
    assert!(reads(1, Some(1), cx) > 0);
    assert_eq!(reads(2, Some(1), cx), 0);
    assert_eq!(reads(3, Some(2), cx), 1);
    cx.update(|cx| crate::docks_view::show(View::Files, cx));
    assert_eq!((reads(4, Some(3), cx), reads(5, Some(4), cx)), (0, 0));
    cx.update(|cx| crate::docks_view::show(View::Commits, cx));
    assert_eq!((reads(5, Some(4), cx), reads(6, Some(4), cx)), (1, 0));
    assert_eq!((reads(6, None, cx), reads(7, None, cx)), (1, 1));
    let seen = offered(&pair, cx);
    let held = cx.update(|cx| store::store(cx).read(cx).commit_revision(&path));
    assert_eq!(seen.projects.iter().find(|project| project.computer.is_some()).unwrap().commits, Some(held));
}

#[gpui::test]
fn the_switch_of_a_project_counts_for_an_agent_outside_of_it(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    pair.idea(&["add", "beds", "Rake the beds", "--tab", "rake0001"], cx).unwrap();
    let seen = |cx: &mut TestAppContext| {
        let known = offered(&pair, cx);
        let ideas = known.workspaces[0].nucleus.as_ref().unwrap().ideas.clone().unwrap();
        let shared = cx.update(|cx| super::shared(&rake, cx));
        (known.tabs.iter().any(|tab| tab.id == "rake0001"), ideas.iter().any(|idea| idea.id == "beds"), shared)
    };
    assert_eq!(seen(cx), (true, true, true));
    for on in [false, true] {
        cx.update(|cx| {
            store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx));
            crate::actions::set_project_shared(&home, &beds, on, cx);
        });
        cx.run_until_parked();
        assert_eq!(seen(cx), (on, on, on));
        cx.update(|cx| crate::actions::remove_project(&home, &beds, cx));
        cx.run_until_parked();
        assert_eq!(pair.place(&home, &rake, cx), Some(PathBuf::new()));
        assert_eq!(seen(cx), (on, on, on));
    }
}

#[gpui::test]
fn an_agent_of_another_computer_links_a_child_and_changes_nothing_else(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    pair.learns(
        |known| {
            let path = "/work/pond".to_string();
            known.projects.push(RemoteProject { path, name: "pond".into(), ..Default::default() });
            known.tabs.extend([worker("hoe00001", "/work/pond"), worker("fork0001", ""), worker("sieve001", "")]);
        },
        cx,
    );
    pair.idea(&["add", "beds", "Rake the beds", "--tab", "rake0001"], cx).unwrap();
    pair.idea(&["add", "path", "Sweep the path"], cx).unwrap();
    let [hoe, fork, sieve] = ["hoe00001", "fork0001", "sieve001"].map(|tab| super::mirror_id(&pair.key, tab));
    let projects = |cx: &mut TestAppContext| cx.update(|cx| store::store(cx).read(cx).workspaces[0].projects.len());
    let open = projects(cx);
    pair.asks_home(&rake, &["child", "beds", "edge", "hoe00001"], cx).unwrap();
    assert_eq!((projects(cx), pair.place(&home, &hoe, cx)), (open, Some(PathBuf::new())));

    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.lead(&fork, "garden", cx)));
    let refused = pair.asks_home(&rake, &["child", "beds", "soil", "fork0001"], cx).unwrap_err();
    assert!(refused.contains("another workspace"), "{refused}");
    let refused = pair.asks_home(&rake, &["child", "beds", "path", "sieve001"], cx).unwrap_err();
    assert!(refused.contains("already assigned"), "{refused}");
    cx.update(|cx| {
        let store = store::store(cx).read(cx);
        assert_eq!(store.home_of(&fork), Some("garden"));
        assert_eq!(store.home_of(&sieve), None);
        assert!(!store.workspace(&home).unwrap().nucleus.ideas.iter().any(|idea| idea.id == "soil"));
    });
}

#[gpui::test]
fn a_message_of_a_third_device_in_a_chat_shown_here_is_looked_after(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let third = Identity::generate().public;
    pair.nucleus.update(cx, |session, _| {
        use crate::messages::{Message, Role};
        session.remote.as_mut().unwrap().control = true;
        session.chat.note_all(third, vec!["Rake the beds".into()]);
        session.chat.update(1, vec![Message::new(Role::User, "Rake the beds")]);
        session.chat.told = vec!["Water the beds".into()];
        (session.chat.capable, session.chat.shown) = (true, true);
        session.exit = None;
        assert!(session.chat.awaits() && session.activity == crate::session::Activity::Idle);
    });
    pair.uplink.update(cx, |uplink, cx| uplink.tick_chats(cx));
    cx.run_until_parked();
    assert!(pair.nucleus.read_with(cx, |session, _| session.chat.told.is_empty()));
}

#[gpui::test]
fn a_nucleus_starts_from_another_computer(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    cx.update(|cx| {
        let rake = crate::agents::AgentProfile {
            id: "rake".into(),
            name: "Rake".into(),
            executable: "true".into(),
            ..Default::default()
        };
        cx.update_global::<Settings, _>(|settings, _| settings.agents = vec![rake]);
        store::store(cx).update(cx, |store, _| store.workspace_mut(&home).unwrap().nucleus.tab = None);
        cx.observe(&store::store(cx), |store, cx| {
            store.update(cx, |store, _| {
                let starting = store.workspaces.iter_mut().filter(|state| state.nucleus.starting);
                starting.for_each(|state| state.id = "started".into());
            });
        })
        .detach();
    });
    let start = json!({ "kind": "nucleus", "workspace": "Personal", "action": { "do": "start", "profile": "Rake" } });
    assert_eq!(ask(&mut pair, start, cx), Response::Done);
    assert!(cx.update(|cx| store::store(cx).read(cx).workspace("started").is_some()));
}

#[gpui::test]
fn an_answer_from_another_computer_reaches_whoever_asked(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let near = shed(cx, &pair);
    let barn = third_computer(&pair, cx);
    own_agent(&pair, "rake0002", cx);
    let askers = asks(cx, &pair, &home, &barn);
    pair.learns(|_| {}, cx);
    pair.told(cx);
    for (idea, _) in askers {
        let event = json!({ "type": "answer", "question": "tool", "text": "Big" });
        let action = json!({ "do": "idea_event", "idea": idea, "event": event });
        let request = json!({ "kind": "nucleus", "workspace": "Personal", "action": action });
        assert_eq!(ask(&mut pair, request, cx), Response::Done, "{idea}");
        assert_eq!(pair.told(cx), [format!("[nucli] idea {idea}: the user answered question tool: Big")]);
        cx.update(|cx| {
            let ideas = &store::store(cx).read(cx).workspace(&home).unwrap().nucleus.ideas;
            assert!(ideas.iter().find(|known| known.id == idea).unwrap().closed("tool").is_some(), "{idea}");
        });
    }
    let line = |idea: &str| format!("[nucli] idea {idea}: answer to question tool: Big");
    cx.update(|cx| {
        let store = store::store(cx).read(cx);
        let inbox = |tab: &str| store.session(tab).unwrap().read(cx).inbox.clone();
        assert_eq!((inbox("rake0002"), inbox(&near)), (vec![line("here")], vec![line("shown")]));
        let [waiting] = &store.posts[..] else { panic!("{:?}", store.posts) };
        let tell = protocol::Post::Tell { tab: "hoe00001".into(), line: line("far"), home: Some(home.clone()) };
        assert_eq!((&waiting.computer, &waiting.post), (&wire::encode_key(&barn), &tell));
    });
}

#[gpui::test]
fn what_another_computer_sends_happens_in_the_order_it_came(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    pair.home(cx);
    shed(cx, &pair);
    own_agent(&pair, "rake0002", cx);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, _| {
            let mut project = store::Project::new(pair.folder.clone());
            project.tabs.push("rake0002".into());
            store.workspaces[0].projects.push(project);
        })
    });
    let conn = pair.uplink.read_with(cx, |uplink, _| uplink.links[&pair.key].conn);
    let folder = pair.folder.to_string_lossy();
    for request in [
        json!({ "kind": "tab", "tab": "rake0002", "action": { "do": "rename", "title": "Rake" } }),
        json!({ "kind": "act", "project": folder, "action": { "do": "rename_project", "name": "Beds" } }),
        json!({ "kind": "nucleus", "workspace": "Personal", "action": { "do": "new", "text": "Buy seeds", "left": true } }),
    ] {
        let message = Message::Request { id: 1, request: serde_json::from_value(request).unwrap() };
        pair.uplink.update(cx, |uplink, cx| uplink.handle(NetEvent::Message(conn, message), cx));
    }
    cx.update(|cx| {
        let store = store::store(cx).read(cx);
        let state = &store.workspaces[0];
        assert_eq!(store.session("rake0002").unwrap().read(cx).name.as_deref(), Some("Rake"));
        assert_eq!(state.projects[0].name.as_deref(), Some("Beds"));
        assert!(state.nucleus.notes.iter().any(|note| note.text == "Buy seeds"));
    });
}

#[gpui::test]
fn a_file_goes_to_an_agent_of_another_computer_as_a_file(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let rake = shed(cx, &pair);
    let home = pair.home(cx);
    let beds = super::place::path(&pair.key, "/work/beds");
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx)));
    pair.learns(|_| (), cx);
    let there = |path: &std::path::Path, tab: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let session = store::store(cx).read(cx).session(tab).cloned().unwrap();
            super::files::together(session.read(cx), path, cx)
        })
    };
    let local = pair.folder.join("beds.md");
    assert!(!there(&local, &rake, cx) && there(&beds.join("beds.md"), &rake, cx));
    pair.learns(
        |known| {
            let third = super::place::path(&[9; 32], "/work/pond").to_string_lossy().into_owned();
            known.projects.push(RemoteProject { path: third.clone(), name: "pond".into(), ..Default::default() });
            known.tabs.push(RemoteTab { computer: Some("tower".into()), ..worker("hoe00001", &third) });
            known.tabs[0].project = "/work/beds".into();
        },
        cx,
    );
    let pond = super::place::path(&pair.key, &super::place::path(&[9; 32], "/work/pond").to_string_lossy());
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, pond.clone(), cx)));
    pair.learns(|_| (), cx);
    let hoe = super::mirror_id(&pair.key, "hoe00001");
    assert!(there(&pond.join("a.md"), &hoe, cx) && there(&super::place::path(&[9; 32], "/b.md"), &hoe, cx));
    assert!(!there(&beds.join("beds.md"), &hoe, cx) && !there(&local, &hoe, cx));
}

#[gpui::test]
fn unsent_words_for_an_agent_of_another_computer_survive_a_restart(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let rake = shed(cx, &pair);
    pair.learns(|known| known.workspaces[0].name = "Garden".into(), cx);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            let home = store.workspaces[0].id.clone();
            store.add_away(&home, super::place::path(&pair.key, "/work/beds"), cx)
        });
    });
    pair.learns(|_| (), cx);
    let written = |cx: &mut TestAppContext| {
        let session = cx.update(|cx| store::store(cx).read(cx).session(&rake).cloned());
        session.map(|session| session.update(cx, |session, cx| session.composer(cx).read(cx).text.clone()))
    };
    let session = cx.update(|cx| store::store(cx).read(cx).session(&rake).cloned().unwrap());
    session.update(cx, |session, cx| {
        session.composer(cx).update(cx, |composer, cx| composer.insert("Rake the long bed", cx))
    });
    let tabs = |known: &mut Catalog| known.tabs.clone();
    let mut kept = Vec::new();
    pair.learns(|known| kept = tabs(known), cx);
    pair.learns(|known| known.tabs.clear(), cx);
    assert_eq!(written(cx), None);
    let saved = cx.update(|cx| store::store(cx).read(cx).snapshot(false, cx));
    assert_eq!(saved.drafts, [(rake.clone(), "Rake the long bed".to_string())]);
    let read: crate::persist::StateFile = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    cx.update(|cx| store::store(cx).update(cx, |store, _| store.drafts = read.drafts));
    pair.learns(|known| known.tabs = kept, cx);
    assert_eq!(written(cx).as_deref(), Some("Rake the long bed"));
    let saved = |cx: &mut TestAppContext| cx.update(|cx| store::store(cx).read(cx).snapshot(false, cx).drafts);
    assert_eq!(saved(cx).len(), 1);
    let session = cx.update(|cx| store::store(cx).read(cx).session(&rake).cloned().unwrap());
    session.update(cx, |session, cx| session.composer(cx).update(cx, |composer, cx| composer.clear(cx)));
    assert!(saved(cx).is_empty());
}

#[gpui::test]
fn a_computer_that_closed_itself_says_so_in_place_of_its_project(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx)));
    pair.learns(|_| (), cx);
    let absent = |cx: &mut TestAppContext| cx.update(|cx| super::computers::absent(&home, &beds, cx));
    assert_eq!(absent(cx), None);
    let mut before = Catalog::default();
    pair.learns(|known| before = std::mem::take(known), cx);
    assert!(absent(cx).unwrap().starts_with("Shed is not open to other computers"));
    let refused = pair.run("projects shed", cx).unwrap().unwrap_err();
    assert!(refused.contains("not open to other computers"), "{refused}");
    let project =
        |cx: &mut TestAppContext| offered(&pair, cx).projects.into_iter().find(|project| project.name == "beds");
    assert!(project(cx).unwrap().shut);
    pair.learns(|known| *known = before, cx);
    assert!(absent(cx).is_none() && !project(cx).unwrap().shut);
    let conn = pair.uplink.update(cx, |uplink, _| uplink.links[&pair.key].conn);
    pair.uplink.update(cx, |uplink, cx| uplink.closed(conn, cx));
    assert_eq!(absent(cx).as_deref(), Some("Shed is offline"));
}

#[gpui::test]
fn the_board_is_worked_on_from_another_computer(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    pair.idea(&["add", "beds", "Rake the beds"], cx).unwrap();
    pair.told(cx);
    let deed = |deed: serde_json::Value| json!({ "kind": "nucleus", "workspace": "Personal", "action": { "do": "board", "deed": deed } });
    let idea = |id: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let ideas = &store::store(cx).read(cx).workspace(&home).unwrap().nucleus.ideas;
            ideas.iter().find(|idea| idea.id == id || idea.title() == id).cloned()
        })
    };
    let add = json!({ "do": "add", "card": "beds", "title": "Buy a rake", "status": "todo" });
    assert_eq!(ask(&mut pair, deed(add.clone()), cx), Response::Done);
    assert_eq!(idea("Buy a rake", cx).unwrap().parent.as_deref(), Some("beds"));
    let moves = deed(json!({ "do": "move", "idea": "beds", "status": "blocked" }));
    assert_eq!(ask(&mut pair, moves.clone(), cx), Response::Done);
    assert_eq!(idea("beds", cx).unwrap().status, crate::ideas::Status::Blocked);
    let told = pair.told(cx);
    assert!(told.iter().any(|line| line.contains("the user moved \"Rake the beds\"")), "{told:?}");
    let hide = deed(json!({ "do": "card", "idea": "beds", "shown": false }));
    assert_eq!(ask(&mut pair, hide, cx), Response::Done);
    assert!(idea("beds", cx).unwrap().hidden);
    let nucleus = pair.nucleus.read_with(cx, |session, _| session.id.clone());
    for wrong in [
        json!({ "do": "move", "idea": "gone", "status": "todo" }),
        json!({ "do": "close", "tab": nucleus }),
        json!({ "do": "send", "tab": "nobody", "text": "go" }),
        json!({ "do": "start", "idea": "beds", "project": "/elsewhere", "profile": "Rake", "instructions": "" }),
        json!({ "do": "later" }),
    ] {
        assert!(refused(ask(&mut pair, deed(wrong.clone()), cx)), "{wrong}");
    }
    pair.uplink.update(cx, |uplink, _| uplink.roster.devices[0].access = super::Access::View);
    let again = deed(json!({ "do": "move", "idea": "beds", "status": "todo" }));
    assert!(refused(ask(&mut pair, again, cx)));
    pair.uplink.update(cx, |uplink, _| uplink.roster.devices[0].access = super::Access::Control);
    assert_eq!(ask(&mut pair, deed(json!({ "do": "remove", "idea": "beds" })), cx), Response::Done);
    assert!(idea("beds", cx).is_none() && idea("Buy a rake", cx).is_none());
}

#[gpui::test]
fn a_board_of_another_computer_sends_what_the_user_does_there(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    shed(cx, &pair);
    let garden = pair.garden(cx);
    let tab = super::mirror_id(&pair.key, "rake0001");
    let idea = crate::ideas::Idea { id: "beds".into(), title: "Rake".into(), ..Default::default() };
    cx.update(|cx| {
        crate::nucleus_actions::land_then(&garden, &tab, cx, |_| {});
        crate::nucleus_actions::start_with_prompt(
            &garden,
            &idea,
            super::place::path(&pair.key, "/work/beds").to_string_lossy().into_owned(),
            "claude".into(),
            "",
            cx,
        );
    });
    let mut sent = Vec::new();
    while sent.len() < 2 {
        let heard = wait("a request", || {
            pair.pump(cx);
            pair.heard.try_recv().ok()
        });
        if let Heard::Asked(Request::Nucleus { workspace, action: NucleusAction::Board { deed } }) = heard {
            assert_eq!(workspace, "Garden");
            sent.push(deed);
        }
    }
    assert_eq!(sent[0], protocol::Deed::Land { tab: "rake0001".into() });
    let protocol::Deed::Start { project, profile, .. } = &sent[1] else { panic!("{sent:?}") };
    assert_eq!((project.as_str(), profile.as_str()), ("/work/beds", "claude"));
    pair.uplink.update(cx, |uplink, _| uplink.links.get_mut(&pair.key).unwrap().hello.protocol = 12);
    let old = cx.update(|cx| super::remote_actions::board(&garden, protocol::Deed::Land { tab: tab.clone() }, cx));
    let refused = futures::executor::block_on(old).unwrap_err();
    assert!(refused.contains("Update Nucli"), "{refused}");
}

fn window(workspace: &str, cx: &mut TestAppContext) -> Entity<crate::window::WorkspaceView> {
    let name = workspace.to_string();
    let (view, shown) = cx.add_window_view(|window, cx| crate::window::WorkspaceView::new(name.clone(), window, cx));
    shown.update(|window, cx| {
        let handle = window.window_handle().downcast::<crate::window::WorkspaceView>().unwrap();
        store::store(cx).update(cx, |store, _| store.windows.insert(workspace.to_string(), handle));
    });
    view
}

fn labels(items: Vec<crate::menu::Item>) -> Vec<String> {
    let label = |item| match item {
        crate::menu::Item::Action { label, .. } => Some(label.to_string()),
        crate::menu::Item::Off { label, .. } => Some(format!("{label}, off")),
        _ => None,
    };
    items.into_iter().filter_map(label).collect()
}

#[gpui::test]
fn a_project_that_leaves_is_named_even_when_another_one_is_called_the_same(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let barn = third_computer(&pair, cx);
    let beds = super::place::path(&pair.key, "/work/beds");
    pair.learns(
        |known| {
            known.whole = true;
            let twin = RemoteProject { path: "/old/beds".into(), name: "beds".into(), ..Default::default() };
            known.projects.push(twin);
        },
        cx,
    );
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            let twins = [super::place::path(&barn, "/work/beds"), super::place::path(&pair.key, "/old/beds")];
            [vec![beds.clone()], twins.to_vec()].concat().into_iter().for_each(|path| {
                store.add_away(&home, path, cx);
            })
        })
    });
    let news = |cx: &mut TestAppContext| pair.uplink.read_with(cx, |uplink, _| uplink.news.clone());
    let mut kept = Vec::new();
    pair.learns(|known| kept = std::mem::take(&mut known.projects), cx);
    assert_eq!(news(cx).len(), 2);
    pair.learns(|known| known.projects = kept[1..].to_vec(), cx);
    let told = news(cx);
    assert!(told.iter().any(|(_, text, path)| text.contains("beds") && path.as_ref() == Some(&beds)), "{told:?}");
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx)));
    pair.learns(|known| known.projects = kept, cx);
    assert!(news(cx).iter().all(|(_, _, path)| path.as_ref() != Some(&beds)));
}

#[gpui::test]
fn an_agent_elsewhere_stays_quiet_when_the_user_says_so_here(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx)));
    pair.learns(|_| (), cx);
    let notifies = |cx: &mut TestAppContext| cx.update(|cx| store::store(cx).read(cx).notifies(&rake, cx));
    assert!(notifies(cx));
    cx.update(|cx| crate::actions::set_project_notifications(&home, &beds, false, cx));
    assert!(!notifies(cx));
    cx.update(|cx| crate::actions::set_project_notifications(&home, &beds, None, cx));
    cx.update(|cx| crate::actions::set_tab_notifications(&rake, false, cx));
    let mut kept = Vec::new();
    pair.learns(|known| kept = std::mem::take(&mut known.tabs), cx);
    let saved = cx.update(|cx| store::store(cx).read(cx).snapshot(false, cx));
    assert_eq!(saved.remote_notifications, [(rake.clone(), false)]);
    pair.learns(|known| known.tabs = kept, cx);
    assert!(!notifies(cx));
    cx.update(|cx| crate::actions::set_tab_notifications(&rake, None, cx));
    assert!(notifies(cx) && cx.update(|cx| store::store(cx).read(cx).remote_notifications.is_empty()));
}

#[gpui::test]
fn menus_of_another_computer_offer_what_belongs_here(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    let orchard = cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            store.workspaces.push(store::Workspace::new("Orchard"));
            store.add_away(&home, beds.clone(), cx);
            store.workspaces[1].id.clone()
        })
    });
    pair.learns(
        |known| {
            known.projects[0].workspace = "Garden".into();
            known.tabs[0].workspace = "Garden".into();
        },
        cx,
    );
    let near = window(&home, cx);
    let holds = |state: &&store::Workspace| state.project(&beds).is_some();
    let far = cx.update(|cx| store::store(cx).read(cx).remotes.iter().find(holds).unwrap().id.clone());
    let far = window(&far, cx);
    let shown = |view: &Entity<crate::window::WorkspaceView>, cx: &mut TestAppContext| {
        view.read_with(cx, |view, cx| {
            let project = super::remote_actions::project_menu(view, &beds, cx);
            let tab = super::remote_actions::tab_menu(view, &rake, cx);
            let file = super::remote_actions::file_menu(view, &beds, "docs/plan.md", false, cx);
            (labels(project), labels(tab), labels(file))
        })
    };
    let (project, tab, file) = shown(&near, cx);
    let has = |list: &[String], word: &str| list.iter().any(|label| label.contains(word));
    for word in ["New Terminal", "Orchard", "New Workspace", "Notifications"] {
        assert!(has(&project, word), "{word}: {project:?}");
    }
    assert!(has(&tab, "Notifications") && !has(&file, "Paste"));
    for word in ["Cut", "Copy", "Move"] {
        assert!(has(&file, word), "{word}: {file:?}");
    }
    let (project, tab, _) = shown(&far, cx);
    assert!(
        has(&project, "Notifications") && has(&tab, "Notifications") && !has(&project, "Orchard"),
        "{project:?} {tab:?}"
    );

    window(&orchard, cx);
    let (elsewhere, workspace) = (beds.clone(), orchard.clone());
    cx.update(|cx| {
        crate::actions::in_window(&home, cx, move |view, window, cx| {
            crate::actions::move_project_to_workspace(view, &elsewhere, Some(workspace), window, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let store = store::store(cx).read(cx);
        assert!(store.workspace(&home).unwrap().project(&beds).is_none());
        assert_eq!(store.workspace(&orchard).unwrap().project(&beds).unwrap().tabs, std::slice::from_ref(&rake));
    });
}

#[gpui::test]
fn a_window_of_another_computer_keeps_its_mode_over_a_restart(cx: &mut TestAppContext) {
    let _pair = Pair::new(Refuses::Nothing, cx);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            for shown in [true, false] {
                store.remotes[0].nucleus.shown = shown;
                let again = store::Store::from_file(store.snapshot(false, cx));
                assert_eq!(again.remotes[0].nucleus.shown, shown);
            }
        })
    });
}

#[gpui::test]
fn output_after_a_turn_is_no_work_where_the_agent_tells_its_status(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    own_agent(&pair, "rake", cx);
    cx.update(|cx| {
        let rake = store::store(cx).read(cx).sessions["rake"].clone();
        rake.update(cx, |session, _| {
            let now = crate::terminal::now_ms();
            session.terminal.activity.last_output.store(now, std::sync::atomic::Ordering::Release);
            session.exit = None;
            assert!(session.working());
            session.agent = Some(crate::agents::AgentKind::Claude);
            assert!(!session.working());
        });
    });
}

#[gpui::test]
fn a_conversation_opened_from_another_computer_leaves_the_view_here(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let root = pair.folder.clone();
    for id in ["read", "asked"] {
        own_agent(&pair, id, cx);
    }
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            store.add_project(&home, root.clone(), cx);
            store.workspace_mut(&home).unwrap().project_mut(&root).unwrap().tabs = vec!["read".into(), "asked".into()];
            let asked = store.sessions["asked"].clone();
            asked.update(cx, |session, _| session.conversation = Some("plan".into()));
        })
    });
    let found = crate::history::Conversation {
        id: "plan".into(),
        title: "Plan the beds".into(),
        modified: std::time::SystemTime::now(),
        kind: crate::agents::AgentKind::Claude,
        profile: "Claude".into(),
        cwd: root.clone(),
    };
    assert!(refused(cx.update(|cx| super::host::resume(found.clone(), &root, cx))));
    let view = window(&home, cx);
    let chosen = Some(crate::persist::Selected::Tab("read".into()));
    cx.update(|cx| {
        let chosen = chosen.clone();
        crate::actions::in_window(&home, cx, move |view, window, cx| view.select(chosen, window, cx))
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| super::host::resume(found, &root, cx)), Response::Done);
    cx.run_until_parked();
    let shown = view.read_with(cx, |view, cx| view.state(cx).unwrap().selected_tab().map(String::from));
    assert_eq!(shown.as_deref(), Some("read"));
}

#[gpui::test]
fn files_of_another_computer_are_copied_and_moved_like_own_ones(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    let pond = super::place::path(&pair.key, "/work/pond");
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx)));
    pair.learns(|_| (), cx);
    let view = window(&home, cx);
    let folder = pair.folder.clone();
    let mut paste = |source: &PathBuf, from: &str, root: &PathBuf, cut: bool, cx: &mut TestAppContext| {
        view.update(cx, |view, cx| super::remote_actions::paste(view, (source, from), root, "docs", cut, cx));
        wait("request", || {
            pair.pump(cx);
            pair.heard.try_iter().find(|heard| matches!(heard, Heard::Asked(_) | Heard::File(..)))
        })
    };
    let act = |project: &str, action: Action| Heard::Asked(Request::Act { project: project.into(), action });
    let pasted = |source: &str, cut: bool| Action::Paste {
        source: source.into(),
        from: "plan.md".into(),
        folder: "docs".into(),
        cut,
    };
    assert_eq!(paste(&beds, "plan.md", &beds, false, cx), act("/work/beds", pasted("/work/beds", false)));
    let moved = Action::Rename { from: "plan.md".into(), to: "docs/plan.md".into() };
    assert_eq!(paste(&beds, "plan.md", &beds, true, cx), act("/work/beds", moved));
    assert_eq!(paste(&beds, "plan.md", &pond, true, cx), act("/work/pond", pasted("/work/beds", true)));
    assert_eq!(paste(&folder, "beds.png", &beds, false, cx), Heard::File("beds.png".into(), b"picture".to_vec()));
    let Heard::Asked(Request::Download { project, path, .. }) = paste(&beds, "docs/plan.md", &folder, false, cx) else {
        panic!("no download")
    };
    assert_eq!((project.as_str(), path.as_str()), ("/work/beds", "docs/plan.md"));
}

#[gpui::test]
async fn a_file_with_control_characters_in_its_name_is_not_fetched(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let fetched = cx
        .update(|cx| {
            super::files::fetch(pair.key, std::path::Path::new("/work/beds"), "docs/beds\nrake.md", u64::MAX, cx)
        })
        .await;
    assert!(fetched.unwrap_err().contains("control character"));
}

#[gpui::test]
fn the_history_shows_conversations_of_every_computer_in_the_workspace(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    let barn = third_computer(&pair, cx);
    cx.update(|cx| {
        store::store(cx).update(cx, |store, cx| {
            store.add_away(&home, beds.clone(), cx);
            store.add_away(&home, super::place::path(&barn, "/work/pond"), cx);
        })
    });
    let view = window(&home, cx);
    let found = wait("history", || {
        pair.pump(cx);
        let found = view.update(cx, |view, cx| super::remote_actions::history_elsewhere(view, "plan", cx));
        (!found.is_empty()).then_some(found)
    });
    let found: Vec<_> = found.into_iter().map(|(key, item, device)| (key, item.title, device)).collect();
    assert_eq!(found, [(pair.key, "Plan /work/beds".to_string(), "Shed".to_string())]);
    assert!(view.update(cx, |view, cx| super::remote_actions::history_elsewhere(view, "roses", cx)).is_empty());
    let gaps = view.update(cx, |view, cx| super::remote_actions::history_gaps(view, cx));
    assert!(matches!(gaps.as_slice(), [gap] if gap.ends_with("is offline")), "{gaps:?}");
}

#[gpui::test]
fn commands_know_this_computer_by_its_name(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    let own = pair.folder.join("roses");
    std::fs::create_dir_all(&own).unwrap();
    cx.update(|cx| {
        cx.update_global(|settings: &mut Settings, _| settings.uplink.name = "Green House".into());
        store::store(cx).update(cx, |store, cx| {
            store.workspace_mut(&home).unwrap().projects = vec![store::Project::new(own.clone())];
            store.add_away(&home, super::place::path(&pair.key, "/work/beds"), cx)
        });
    });
    pair.learns(|_| (), cx);
    assert!(pair.run("projects green-house", cx).unwrap().unwrap().contains("roses"));
    assert!(pair.run("tabs green-house", cx).unwrap().is_ok());
    let known = pair.run("open green-house:roses", cx).unwrap().unwrap();
    assert!(known.contains("use -p roses"), "{known}");
    let target = |wanted: &str, cx: &mut TestAppContext| {
        cx.update(|cx| crate::control::target_project(None, Some(wanted), cx).map(|(_, path)| path))
    };
    assert_eq!(target("green-house/roses", cx), Ok(own.clone()));
    assert_eq!(target("green-house", cx), Ok(PathBuf::new()));
    assert!(target("green-house/beds", cx).is_err() && target("shed/beds", cx).is_ok());
    #[cfg(unix)]
    assert!(pair.run("run green-house/roses pwd", cx).unwrap().unwrap().contains("roses"));

    let session = cx.update(|cx| store::store(cx).read(cx).session(&rake).cloned().unwrap());
    let said = crate::messages::Message::new(crate::messages::Role::Assistant, "The long bed is raked.");
    session.update(cx, |session, _| session.chat.messages = std::rc::Rc::new(vec![said]));
    let conn = pair.uplink.update(cx, |uplink, _| uplink.links[&pair.key].conn);
    pair.uplink.update(cx, |uplink, cx| uplink.closed(conn, cx));
    let read = pair.run("read rake0001", cx).unwrap().unwrap();
    assert!(read.contains("The long bed is raked.") && read.contains("copy was kept here"), "{read}");
    let refused = pair.run("screen rake0001", cx).unwrap().unwrap_err();
    assert!(refused.contains("A [nucli] line tells you when it is back."), "{refused}");
}

#[gpui::test]
fn a_tab_opened_on_a_third_computer_is_shown_where_it_was_asked_for(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let barn = third_computer(&pair, cx);
    pair.uplink.update(cx, |uplink, cx| {
        uplink.expect_opened(barn, pair.key);
        uplink.pass_opened([3; 32], "stray001".into(), cx);
        uplink.pass_opened(barn, "hoe00001".into(), cx);
        uplink.pass_opened(barn, "hoe00002".into(), cx);
    });
    let opened = wait("opened tab", || {
        pair.pump(cx);
        pair.heard.try_iter().find(|heard| matches!(heard, Heard::Opened(_)))
    });
    assert_eq!(opened, Heard::Opened("hoe00001".into()));
    assert!(!pair.heard.try_iter().any(|heard| matches!(heard, Heard::Opened(_))));
}

#[gpui::test]
fn an_agent_elsewhere_closes_as_the_settings_here_say_and_its_file_saves_itself(cx: &mut TestAppContext) {
    let mut pair = Pair::new(Refuses::Nothing, cx);
    let home = pair.home(cx);
    let rake = shed(cx, &pair);
    let beds = super::place::path(&pair.key, "/work/beds");
    cx.update(|cx| store::store(cx).update(cx, |store, cx| store.add_away(&home, beds.clone(), cx)));
    pair.learns(|_| (), cx);
    let view = window(&home, cx);
    let mut asked = |cx: &mut TestAppContext, wanted: fn(&Request) -> bool| {
        wait("request", || {
            pair.pump(cx);
            let asked = |heard| match heard {
                Heard::Asked(request) => Some(request),
                _ => None,
            };
            pair.heard.try_iter().filter_map(asked).find(wanted)
        })
    };
    cx.update(|cx| {
        cx.update_global(|settings: &mut Settings, _| {
            settings.tabs.confirm_close = crate::settings::ConfirmClose::Never;
            settings.editor.autosave = true;
        })
    });
    let editor = view.update(cx, |view, cx| crate::file_view::editor_for(view, &beds, "plan.md", cx));
    cx.run_until_parked();
    let text = editor.update(cx, |editor, cx| editor.write_for_test("Rake twice", cx));
    editor.update(cx, |editor, cx| editor.leave(cx));
    let saved = asked(cx, |request| matches!(request, Request::Act { action: Action::Write { .. }, .. }));
    let action = Action::Write { path: "plan.md".into(), text };
    assert_eq!(saved, Request::Act { project: "/work/beds".into(), action });

    let tab = rake.clone();
    cx.update(|cx| {
        crate::actions::in_window(&home, cx, move |view, window, cx| crate::actions::close_tab(view, &tab, window, cx))
    });
    let closed = asked(cx, |request| matches!(request, Request::Tab { .. }));
    assert_eq!(closed, Request::Tab { tab: "rake0001".into(), action: TabAction::Close });
}

#[gpui::test]
fn the_window_of_a_workspace_that_was_closed_there_says_so_and_opens_it_again(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    shed(cx, &pair);
    let garden = pair.garden(cx);
    let missing = |cx: &mut TestAppContext| cx.update(|cx| super::computers::missing(&garden, cx));
    pair.learns(|_| (), cx);
    assert_eq!(missing(cx), None);
    pair.learns(|known| known.workspaces[0].open = false, cx);
    let (reason, open) = missing(cx).unwrap();
    assert_eq!(reason, "Garden is closed on Shed");
    assert_eq!(open, Some((pair.key, "Garden".into())));
    pair.learns(|known| known.control = false, cx);
    assert_eq!(missing(cx).unwrap().1, None);
    pair.learns(|known| (known.workspaces[0].open, known.workspaces[0].name) = (true, "Orchard".into()), cx);
    assert_eq!(missing(cx), None);
    assert_eq!(cx.update(|cx| store::store(cx).read(cx).workspace(&garden).unwrap().name.clone()), "Orchard");
    pair.learns(|known| known.workspaces.clear(), cx);
    assert!(missing(cx).unwrap().0.starts_with("Orchard is gone from"));
}

#[gpui::test]
fn unsent_words_for_a_nucleus_survive_its_restart(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    pair.nucleus.update(cx, |session, cx| session.composer(cx).update(cx, |composer, cx| composer.insert("Rake", cx)));
    let garden = pair.garden(cx);
    let nucleus = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let store = store::store(cx).read(cx);
            store.session(store.workspace(&garden)?.nucleus.tab.as_ref()?).cloned()
        })
    };
    pair.uplink.update(cx, |uplink, cx| {
        let mut starting = catalog("later", true);
        starting.workspaces[0].nucleus.as_mut().unwrap().tab = None;
        uplink.receive_catalog(pair.key, starting, cx);
    });
    assert!(nucleus(cx).is_none());
    let saved = cx.update(|cx| store::store(cx).read(cx).snapshot(false, cx).drafts);
    assert!(saved.contains(&(format!("nucleus:{garden}"), "Rake".into())));
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(pair.key, catalog("later", true), cx));
    let session = nucleus(cx).unwrap();
    assert!(session.read_with(cx, |session, _| session.id.ends_with("later")));
    assert_eq!(session.update(cx, |session, cx| session.composer(cx).read(cx).text.clone()), "Rake");
}

#[gpui::test]
fn a_message_cut_off_by_an_outage_comes_back_when_the_nucleus_started_again_meanwhile(cx: &mut TestAppContext) {
    let pair = Pair::new(Refuses::Nothing, cx);
    let garden = pair.garden(cx);
    pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(pair.key, catalog("nucleus", true), cx));
    let input = |cx: &mut TestAppContext| {
        let session = cx.update(|cx| {
            let store = store::store(cx).read(cx);
            store.session(store.workspace(&garden).unwrap().nucleus.tab.as_ref().unwrap()).unwrap().clone()
        });
        session.update(cx, |session, cx| session.composer(cx).read(cx).text.clone())
    };
    let restarts = |tab: &str, sent: &str, cut: u64, cx: &mut TestAppContext| {
        let tab_now = cx.update(|cx| {
            let store = store::store(cx).read(cx);
            store.session(store.workspace(&garden).unwrap().nucleus.tab.as_ref().unwrap()).unwrap().clone()
        });
        tab_now.update(cx, |session, _| {
            session.chat.outgoing = vec![crate::chat::Sent::new(sent)];
            session.chat.cut = cut;
        });
        pair.uplink.update(cx, |uplink, cx| uplink.receive_catalog(pair.key, catalog(tab, true), cx));
    };
    restarts("second", "Rake the beds", 0, cx);
    assert_eq!(input(cx), "");
    restarts("third", "Rake the paths", u64::MAX, cx);
    assert_eq!(input(cx), "Rake the paths");
}

#[cfg(unix)]
mod slow {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    use super::super::protocol::Stop;
    use super::*;
    use crate::agents::ShellProfile;
    use crate::terminal::{GridSize, Terminal};

    fn slow_line(port: u16, speed: usize) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let own = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (viewer, _) = listener.accept().unwrap();
            let host = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let pass = |mut from: TcpStream, mut to: TcpStream, pause: Duration| {
                let mut buffer = [0; 8192];
                while let Ok(count @ 1..) = from.read(&mut buffer) {
                    std::thread::sleep(pause.mul_f64(count as f64 / buffer.len() as f64));
                    if to.write_all(&buffer[..count]).is_err() {
                        break;
                    }
                }
            };
            let (back, forth) = (viewer.try_clone().unwrap(), host.try_clone().unwrap());
            std::thread::spawn(move || pass(back, forth, Duration::ZERO));
            pass(host, viewer, Duration::from_secs_f64(8192.0 / speed as f64));
        });
        own
    }

    #[gpui::test]
    fn a_flooding_terminal_stops_at_once_on_a_slow_line_and_keeps_its_history(cx: &mut TestAppContext) {
        let mut pair = Pair::new(Refuses::Nothing, cx);
        let (project, home) = (pair.folder.clone(), pair.home(cx));
        let tab = cx.update(|cx| {
            store::store(cx).update(cx, |store, cx| {
                store.add_project(&home, project.clone(), cx);
                let shell = ShellProfile { name: "sh".into(), path: "/bin/sh".into(), ..Default::default() };
                store.open_tab(&home, &project, store::Launcher::Shell(shell), None, cx).unwrap()
            })
        });
        let (tell, mut events) = futures::channel::mpsc::unbounded();
        let hello = Hello { name: "desk".into(), protocol: PROTOCOL, ..Default::default() };
        let desk = Shared::new(Identity::generate(), hello, tell);
        let (server, host) = pair.uplink.update(cx, |uplink, _| {
            let access = super::super::Access::Control;
            uplink.roster.devices =
                vec![Device { key: wire::encode_key(&desk.identity.public), access, ..Default::default() }];
            uplink.shared.trusted.lock().unwrap().insert(desk.identity.public);
            (listen(&uplink.shared), uplink.shared.identity.public)
        });
        let port = slow_line(server.port, 200000);
        assert!(net::dial(host, vec![format!("127.0.0.1:{port}")], port, &desk));
        let link = wait("connection", || {
            pair.pump(cx);
            match events.try_recv() {
                Ok(NetEvent::Connected(connection)) => Some(connection),
                _ => None,
            }
        });
        let size = GridSize { cols: 80, rows: 24, cell_width: 8.0, cell_height: 16.0 };
        let (mirror, _mirror_events, feeds) = Terminal::mirror(size, Default::default(), Box::new(|_| true));
        let follow = |stop: Stop| {
            if stop == Stop::Behind {
                link.outbox.send(&Message::Watch { tab: tab.clone() });
            }
        };
        link.routes.lock().unwrap().insert(tab.clone(), feeds);
        follow(Stop::Behind);
        let mut until = |time: Duration, pair: &mut Pair, cx: &mut TestAppContext, done: &dyn Fn(&str) -> bool| {
            let start = Instant::now();
            while start.elapsed() < time && !done(&mirror.text(10000)) {
                pair.pump(cx);
                while let Ok(event) = events.try_recv() {
                    if let NetEvent::Message(_, Message::Stop { reason, .. }) = event {
                        follow(reason);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            start.elapsed()
        };
        let flood = "seq 1 200 | sed 's/^/early /'; seq -f 'flood line %.0f of the test' 1 1000000000\r";
        link.outbox.input(&tab, flood.as_bytes());
        until(Duration::from_secs(3), &mut pair, cx, &|_| false);
        link.outbox.input(&tab, b"\x03");
        link.outbox.input(&tab, b"echo calm $((40 + 2))\r");
        let took = until(Duration::from_secs(30), &mut pair, cx, &|text| text.contains("calm 42"));
        let session = cx.update(|cx| store::store(cx).read(cx).session(&tab).unwrap().clone());
        let shown = [mirror.text(5), session.read_with(cx, |session, _| session.terminal.text(5))];
        assert!(took < Duration::from_secs(10), "{took:?} {shown:#?}");
        let whole = session.read_with(cx, |session, _| session.terminal.text(10000));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.executor().advance_clock(Duration::from_secs(1));
        until(Duration::from_secs(10), &mut pair, cx, &|text| text.len() > 5 * super::super::SCREEN);
        let copied = mirror.text(10000);
        assert!(whole.ends_with(&copied) && copied.len() > 5 * super::super::SCREEN, "{}", copied.len());
        session.update(cx, |session, _| session.terminal.kill());
        link.outbox.close();
    }
}
