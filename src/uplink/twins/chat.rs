use std::sync::{Arc, Mutex};

use gpui::{
    ClipboardEntry, ClipboardItem, ExternalPaths, FileDropEvent, MouseButton, Pixels, Point, VisualTestContext, point,
    px,
};

use super::*;
use crate::session::{Activity, Session, SessionEvent};
use crate::terminal::links::Target;
use crate::terminal::still::{self, Agent, Question};

fn png() -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(24, 16).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

struct Talk {
    scene: Scene,
    agent: Arc<Mutex<Agent>>,
    own: String,
    tab: String,
    log: PathBuf,
    heard: Cell<usize>,
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn entry(name: &str) -> nucli_core::chips::Entry {
    nucli_core::chips::Entry { name: name.into(), detail: crate::ui::title(name).to_string(), ..Default::default() }
}

fn line(role: &str, content: Value) -> Value {
    json!({ "type": role, "timestamp": chrono::Utc::now().to_rfc3339(), "message": { "role": role, "content": content } })
}

fn history(folder: &Path) -> Vec<Value> {
    let edit = json!({ "file_path": folder.join("src/lib.rs"), "old_string": "    dig();\n", "new_string": "    dig();\n    dig();\n" });
    let patch = json!([{ "oldStart": 3, "oldLines": 3, "newStart": 3, "newLines": 4, "lines": [" pub fn water() {", "     dig();", "+    dig();", " }"] }]);
    let picture =
        json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": base64(&png()) } });
    let told = format!(
        "Look at docs/plan.md, `src/lib.rs:4`, {}, {} and https://example.com/beds.\n\n- dig\n- water",
        folder.join("README.md").display(),
        folder.join("docs").display(),
    );
    let call =
        |id: &str, name: &str, input: Value| json!([{ "type": "tool_use", "id": id, "name": name, "input": input }]);
    let result = |id: &str, text: &str| json!([{ "type": "tool_result", "tool_use_id": id, "content": text }]);
    let mut edited = line("user", result("edit", "The file was updated."));
    edited["toolUseResult"] = json!({ "filePath": folder.join("src/lib.rs"), "structuredPatch": patch });
    vec![
        line("user", json!([{ "type": "text", "text": "[Image #1] Water the beds twice" }, picture])),
        line("assistant", json!([{ "type": "thinking", "thinking": "Two rounds are enough." }])),
        line("assistant", call("read", "Bash", json!({ "command": "ls docs", "description": "List the plans" }))),
        line("user", result("read", "plan.md")),
        line("assistant", call("edit", "Edit", edit)),
        edited,
        line("assistant", json!([{ "type": "text", "text": told }])),
    ]
}

fn numbered(all: impl Iterator<Item = Value>) -> Value {
    Value::Object(all.enumerate().map(|(at, value)| (at.to_string(), value)).collect())
}

impl Talk {
    fn new(place: Place, nucleus: bool, role: Role, cx: &TestAppContext) -> Talk {
        let scene = Scene::new(place, Shown::Project, role, cx);
        let owner = scene.owner();
        let program = owner.folder.with_file_name(still::PROGRAM).join("claude");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        let program = program.to_string_lossy().into_owned();
        let agent = still::agent(&program);
        let profile =
            AgentProfile { id: "mole".into(), name: "Mole".into(), executable: program, ..Default::default() };
        let (garden, folder) = (owner.garden(), owner.folder.clone());
        owner.cx.update(|cx| {
            use gpui::BorrowAppContext;
            cx.update_global::<Settings, _>(|settings, _| settings.agents.push(profile.clone()));
        });
        let own = match nucleus {
            true => {
                owner.cx.update(|cx| crate::nucleus::switch(&garden, "mole", cx)).unwrap();
                until(&scene.all, "Nucleus", || {
                    owner.store(|store, _| store.workspace(&garden).unwrap().nucleus.tab.clone())
                })
            }
            false => {
                let launcher = Launcher::Agent(profile);
                owner.change(|store, cx| store.open_tab(&garden, &folder, launcher, None, cx)).unwrap()
            }
        };
        let log = owner.folder.with_file_name("talk.jsonl");
        let talk = Talk { scene, agent, tab: own.clone(), own, log, heard: Cell::new(0) };
        talk.owned(|session, _| {
            session.running_agent = Some("claude".into());
            session.trusted = true;
            session.agent_info = Some(crate::agent_info::AgentInfo {
                agent: "claude".into(),
                model: Some("rose".into()),
                models: ["rose", "tulip"].map(entry).to_vec(),
                efforts: vec!["low".into(), "high".into()],
                modes: session.modes(),
                ..Default::default()
            });
        });
        talk.tell(history(&folder));
        let tab = match place {
            Place::Own => talk.own.clone(),
            _ => until(&talk.scene.all, "tab here", || {
                settle(&talk.scene.all);
                talk.scene.home().store(|store, _| {
                    let named = |id: &&String| super::super::plain_id(id) == super::super::plain_id(&talk.own);
                    store.sessions.keys().find(named).cloned()
                })
            }),
        };
        let talk = Talk { tab, ..talk };
        let shown = talk.tab.clone();
        talk.scene.act(|view, window, cx| match nucleus {
            true => crate::nucleus::show(view, window, cx),
            false => view.select_tab(&shown, window, cx),
        });
        talk.here(|session, window, cx| {
            session.show_chat(window, cx);
            session.focus_view(window, cx);
        });
        until(&talk.scene.all, "chat here", || {
            settle(&talk.scene.all);
            let sent = talk.owned(|session, _| session.chat.messages.len());
            let whole = |session: &Session| {
                sent > 2
                    && session.chat.messages.len() == sent
                    && session.chat.messages.iter().all(|message| !message.is_missing())
            };
            let whole_here = talk.read(|session, _| whole(session));
            whole_here.then_some(())
        });
        talk.rest();
        talk
    }

    fn owned<R>(&self, change: impl FnOnce(&mut Session, &mut gpui::Context<Session>) -> R) -> R {
        let owner = self.scene.owner();
        let session = owner.store(|store, _| store.session(&self.own).unwrap().clone());
        owner.cx.update(|cx| session.update(cx, change))
    }

    fn read<R>(&self, read: impl FnOnce(&Session, &gpui::App) -> R) -> R {
        let session = self.scene.home().store(|store, _| store.session(&self.tab).unwrap().clone());
        self.scene.home().cx.read(|cx| read(session.read(cx), cx))
    }

    fn here(&self, run: impl FnOnce(&mut Session, &mut gpui::Window, &mut gpui::Context<Session>)) {
        let session = self.scene.home().store(|store, _| store.session(&self.tab).unwrap().clone());
        self.scene.act(|_, window, cx| session.update(cx, |session, cx| run(session, window, cx)));
    }

    fn tell(&self, lines: Vec<Value>) {
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new().create(true).append(true).open(&self.log).unwrap();
        lines.iter().for_each(|line| writeln!(log, "{line}").unwrap());
        drop(log);
        let messages = crate::messages::read(&self.log, crate::transcript::Format::Claude);
        let length = self.log.metadata().unwrap().len();
        self.owned(|session, cx| {
            session.chat.update(length, messages);
            session.scan_links(cx);
            cx.emit(SessionEvent::Changed);
            cx.notify();
        });
    }

    fn reaches(&self) -> bool {
        self.scene.place == Place::Own || self.scene.home().linked(self.scene.owner())
    }

    fn rest(&self) {
        let bare = |lines: &[String]| lines.concat().split_whitespace().collect::<String>();
        let state = || {
            let shows = bare(&self.agent.lock().unwrap().shows);
            let state = |session: &Session| (bare(&session.terminal.screen_lines()), session.typing.busy());
            (shows, self.read(|session, _| state(session)), self.owned(|session, _| state(session)))
        };
        let calm = |(shows, here, there): &(String, (String, bool), (String, bool))| {
            !self.reaches() || [here, there].iter().all(|(lines, busy)| lines == shows && !busy)
        };
        for _ in 0..3 {
            let started = Instant::now();
            loop {
                self.scene.all[0].cx.executor().advance_clock(PUSH);
                quiet(&self.scene.all);
                let state = state();
                if calm(&state) {
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(60), "the agent does not rest: {state:#?}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn becomes(&self, activity: Activity) {
        self.owned(|session, cx| {
            session.activity = activity;
            cx.emit(SessionEvent::Changed);
            cx.notify();
        });
        self.rest();
    }

    fn answers(&self) {
        let got = self.agent.lock().unwrap().got.clone();
        let fresh = &got[self.heard.replace(got.len())..];
        let heard: Vec<&str> = fresh.iter().filter_map(|word| word.strip_prefix("heard ")).collect();
        if heard.is_empty() {
            return;
        }
        let talk = heard.into_iter().enumerate().flat_map(|(at, text)| {
            let done = format!("Done {}.{at}.", got.len());
            [line("user", json!(text)), line("assistant", json!([{ "type": "text", "text": done }]))]
        });
        self.tell(talk.collect());
        self.rest();
    }

    fn keys(&self) -> VisualTestContext {
        VisualTestContext::from_window(self.scene.window.into(), &self.scene.home().cx)
    }

    fn write(&self, text: &str) {
        self.here(|session, window, cx| session.focus_view(window, cx));
        self.keys().simulate_input(text);
        self.rest();
    }

    fn enter(&self) {
        self.keys().simulate_keystrokes("enter");
        self.rest();
    }

    fn middle(&self) -> Point<Pixels> {
        let size = self.keys().update(|window, _| window.viewport_size());
        point(size.width / 2.0, size.height / 3.0)
    }

    fn downloads(&self, paths: &[&str]) -> ExternalPaths {
        let folder = self.scene.home().folder.parent().unwrap().join("downloads");
        std::fs::create_dir_all(folder.join("seeds")).unwrap();
        let paths = paths.iter().map(|name| folder.join(name)).collect::<Vec<_>>();
        for path in paths.iter().filter(|path| !path.is_dir()) {
            std::fs::write(
                path,
                if path.extension().is_some_and(|end| end == "png") { png() } else { b"Tulips.\n".to_vec() },
            )
            .unwrap();
        }
        ExternalPaths(paths.into())
    }

    fn copies(&self, paths: &[&str]) {
        let entries = vec![ClipboardEntry::ExternalPaths(self.downloads(paths))];
        self.scene.home().cx.write_to_clipboard(ClipboardItem { entries });
    }

    fn drop(&self, paths: &[&str]) {
        let paths = self.downloads(paths);
        let position = self.middle();
        let mut keys = self.keys();
        keys.simulate_event(FileDropEvent::Entered { position, paths });
        keys.simulate_event(FileDropEvent::Pending { position });
        keys.simulate_event(FileDropEvent::Submit { position });
        self.rest();
    }

    fn carry(&self, name: &str) {
        let size = self.keys().update(|window, _| window.viewport_size());
        let mut keys = self.keys();
        let held = |keys: &mut VisualTestContext| keys.update(|_, cx| cx.has_active_drag());
        let mut taken = 0;
        let mut y = 60.0;
        while px(y) < size.height - px(60.0) {
            let from = point(size.width - px(80.0), px(y));
            keys.simulate_mouse_down(from, MouseButton::Left, Default::default());
            keys.simulate_mouse_move(from + point(px(-12.0), px(3.0)), MouseButton::Left, Default::default());
            if held(&mut keys) {
                let to = self.middle();
                keys.simulate_mouse_move(to, MouseButton::Left, Default::default());
                keys.simulate_mouse_up(to, MouseButton::Left, Default::default());
                taken += 1;
                self.rest();
                let draft = self
                    .read(|session, cx| session.seen(cx)["draft"].to_string() + &session.seen(cx)["files"].to_string());
                if draft.contains(name) {
                    return;
                }
                self.empty();
            } else {
                keys.simulate_mouse_up(from + point(px(-12.0), px(3.0)), MouseButton::Left, Default::default());
            }
            y += 10.0;
        }
        println!("nothing named {name} was dragged, {taken} other rows were");
    }

    fn empty(&self) {
        self.here(|session, _, cx| {
            session.attached(cx).into_iter().for_each(|path| session.detach(&path, cx));
            session.composer(cx).update(cx, |composer, cx| composer.clear(cx));
        });
    }

    fn told(&self, text: &str) -> String {
        let owner = self.scene.owner();
        let kept = crate::kept::root();
        let mut text = text.to_string();
        let quoted = ['\'', '"'].into_iter().flat_map(|mark| text.split(mark).skip(1).step_by(2));
        let words: Vec<String> = quoted
            .chain(text.split([' ', '\n']))
            .filter(|word| Path::new(word).is_absolute())
            .map(String::from)
            .collect();
        for word in words {
            let path = Path::new(&word);
            if path.starts_with(&owner.folder) || !path.is_file() {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let there = self.scene.place == Place::Own || path.starts_with(&kept);
            let size = std::fs::read(path).unwrap().len();
            text = text
                .replace(&word, &if there { format!("<sent {name} {size}>") } else { format!("<not there {name}>") });
        }
        for other in self.scene.all.iter().filter(|other| other.name != owner.name) {
            text = text.replace(&*other.folder.to_string_lossy(), "<beds of another computer>");
        }
        self.scene.plain(&text)
    }

    fn chat(&self) -> Value {
        let seen = self.read(|session, cx| session.seen(cx));
        let downloads = self.scene.home().folder.with_file_name("downloads");
        let kept = crate::kept::root().to_string_lossy().into_owned() + std::path::MAIN_SEPARATOR_STR;
        let mut seen = texts(seen, &|text| {
            let mut text = text.replace(&*downloads.to_string_lossy(), "<sent>");
            while let Some(at) = text.find(&kept) {
                text.replace_range(at..at + kept.len() + 32, "<sent>");
            }
            text
        });
        seen["links"].as_object_mut().unwrap().retain(|token, _| !(token.starts_with('@') && token.ends_with('/')));
        for list in ["messages", "waits"] {
            seen[list] = numbered(seen[list].as_array().unwrap().iter().cloned());
        }
        self.scene.tidy(seen)
    }

    fn picture(&self) -> Value {
        let got = numbered(self.agent.lock().unwrap().got.iter().map(|word| self.told(word).into()));
        let mut scene = self.scene.picture();
        scene["there"] = Value::Null;
        json!({ "got": got, "chat": self.chat(), "scene": scene })
    }

    fn effects(&self, step: &Step) -> Vec<Effects> {
        let mut last = self.picture();
        (step.1)(self);
        self.rest();
        self.answers();
        let mut steps = Vec::new();
        loop {
            let now = self.picture();
            steps.push(effects(&last, &now));
            last = now;
            if steps.len() == 3 || !self.scene.follow() {
                break;
            }
            self.rest();
            self.answers();
        }
        self.scene.clear();
        steps
    }
}

type Step = (&'static str, fn(&Talk));

fn same(steps: &[Step], nucleus: bool, places: &[Place], known: &[(&str, &[Place], &str)], cx: &TestAppContext) {
    let run = |place: Place| {
        let talk = Talk::new(place, nucleus, Role::Both, cx);
        let first = talk.chat();
        let done = steps.iter().map(|step| talk.effects(step));
        let done: Vec<_> = done.collect();
        assert_eq!(talk.chat()["waits"], json!({}), "{place:?}");
        (first, done)
    };
    let (first, here) = run(Place::Own);
    let mut found = Vec::new();
    for place in places {
        let (seen, there) = run(*place);
        let start = effects(&first, &seen);
        if !start.is_empty() {
            println!("at the start {place:?}\n    {}", short(&[start]));
            found.push(("at the start", *place));
        }
        for (step, (own, away)) in steps.iter().zip(here.iter().zip(&there)) {
            if own != away {
                println!("{} {place:?}\n    own   {}\n    there {}", step.0, short(own), short(away));
                found.push((step.0, *place));
            }
        }
    }
    for (step, own) in steps.iter().zip(&here) {
        println!("own {}: {}", step.0, short(own));
    }
    let listed: Vec<_> =
        known.iter().flat_map(|(name, places, _)| places.iter().map(move |place| (*name, *place))).collect();
    let fresh: Vec<_> = found.iter().filter(|one| !listed.contains(one)).collect();
    assert!(fresh.is_empty(), "these differ in a chat of another computer: {fresh:#?}");
    let gone: Vec<_> = listed.iter().filter(|one| !found.contains(one)).collect();
    assert!(gone.is_empty(), "these do the same now: {gone:#?}");
}

const SAYING: &[Step] = &[
    ("one line", |talk| {
        talk.write("Water the tulips");
        talk.enter();
    }),
    ("several lines", |talk| {
        talk.here(|session, _, cx| {
            session.composer(cx).update(cx, |composer, cx| composer.insert("One\n\nTwo  three", cx))
        });
        talk.enter();
    }),
    ("other letters", |talk| {
        talk.write("Gieße die Beete 🌷 水");
        talk.enter();
    }),
    ("a command", |talk| {
        talk.write("/compact");
        talk.enter();
        talk.enter();
    }),
    ("a shell line", |talk| {
        talk.write("!ls docs");
        talk.enter();
    }),
    ("the list of commands", |talk| talk.write("/")),
    ("no command", |talk| {
        talk.keys().simulate_keystrokes("escape backspace");
        talk.rest();
    }),
    ("a file by name", |talk| {
        talk.write("See @src/l");
        talk.enter();
        talk.write("now");
        talk.enter();
    }),
    ("a reply", |talk| {
        talk.here(|session, window, cx| session.reply_to(0, window, cx));
        talk.write("Again");
        talk.enter();
    }),
    ("a reaction", |talk| {
        talk.here(|session, _, cx| {
            let last = session.chat.messages.len() - 1;
            session.react(last, "👍", cx);
        });
    }),
    ("the message after a reaction", |talk| {
        talk.write("Good");
        talk.enter();
    }),
    ("the last message again", |talk| {
        talk.keys().simulate_keystrokes("up");
        talk.rest();
        talk.enter();
    }),
    ("while it works", |talk| {
        talk.becomes(Activity::Working);
        talk.write("Then rake");
        talk.enter();
    }),
    ("at rest", |talk| talk.becomes(Activity::Idle)),
];

#[gpui::test]
fn what_the_user_says_reaches_the_agent(cx: &mut TestAppContext) {
    same(SAYING, false, &PLACES, &[], cx);
}

const INLINE: &str = "the path of a file that is there already goes into the words, only files from here are attached";

const SENDING: &[Step] = &[
    ("a dropped picture", |talk| talk.drop(&["tulip.png"])),
    ("a sent picture", |talk| talk.enter()),
    ("a dropped file and words", |talk| {
        talk.drop(&["seeds.txt"]);
        talk.write("Plant these");
        talk.enter();
    }),
    ("two pictures, a file and words", |talk| {
        talk.write("Compare");
        talk.drop(&["one.png", "two.png", "list.txt"]);
        talk.enter();
    }),
    ("a pasted picture", |talk| {
        let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png());
        talk.scene.home().cx.write_to_clipboard(ClipboardItem::new_image(&picture));
        talk.here(|session, window, cx| session.focus_view(window, cx));
        talk.keys().dispatch_action(crate::commands::Paste);
        talk.rest();
        talk.enter();
    }),
    ("pasted files", |talk| {
        talk.copies(&["one.png", "two.png", "list.txt"]);
        talk.write("Sort ");
        talk.keys().dispatch_action(crate::text_input::Paste);
        talk.rest();
        talk.enter();
    }),
    ("a file of the project", |talk| {
        talk.carry("README.md");
        talk.write("Read it");
        talk.enter();
    }),
    ("a changed file", |talk| {
        talk.scene.act(|_, _, cx| crate::docks_view::show(crate::persist::View::Changes, cx));
        talk.carry("notes.txt");
        talk.write("Read this too");
        talk.enter();
    }),
];

#[gpui::test]
fn what_the_user_sends_reaches_the_agent(cx: &mut TestAppContext) {
    let known: &[(&str, &[Place], &str)] =
        &[("a file of the project", &PLACES, INLINE), ("a changed file", &PLACES, INLINE)];
    same(SENDING, false, &PLACES, known, cx);
}

fn ask(talk: &Talk, question: Question) {
    talk.agent.lock().unwrap().ask(Some(question));
    talk.becomes(Activity::Waiting);
}

fn color() -> Question {
    Question { text: vec!["Which color?"], options: vec!["Red", "Green", "Blue"], ..Default::default() }
}

fn answer(talk: &Talk, option: usize) {
    let tab = talk.tab.clone();
    talk.scene.act(|view, window, cx| crate::answer::agent(view, &tab, option, window, cx));
}

fn types(talk: &Talk, text: &str) {
    talk.here(|session, window, cx| session.focus_view(window, cx));
    talk.keys().simulate_input(text);
    talk.rest();
}

const TYPING: &[Step] = &[
    ("the terminal", |talk| {
        talk.here(|session, window, cx| session.toggle_chat(window, cx));
        talk.rest();
    }),
    ("typed words", |talk| {
        types(talk, "Rake the path");
        talk.keys().simulate_keystrokes("enter");
        talk.rest();
    }),
    ("a file dropped into the terminal", |talk| {
        talk.drop(&["seeds.txt"]);
        talk.keys().simulate_keystrokes("enter");
        talk.rest();
    }),
    ("two files dropped into the terminal", |talk| {
        talk.drop(&["one.png", "my list.txt"]);
        talk.keys().simulate_keystrokes("enter");
        talk.rest();
    }),
    ("two files pasted into the terminal", |talk| {
        talk.copies(&["one.png", "my list.txt"]);
        talk.here(|session, window, cx| session.focus_view(window, cx));
        talk.keys().dispatch_action(crate::commands::Paste);
        talk.rest();
        talk.keys().simulate_keystrokes("enter");
        talk.rest();
    }),
    ("a pasted text", |talk| {
        talk.scene.home().cx.write_to_clipboard(ClipboardItem::new_string("One\nTwo".into()));
        talk.here(|session, window, cx| session.focus_view(window, cx));
        talk.keys().dispatch_action(crate::commands::Paste);
        talk.rest();
        talk.keys().simulate_keystrokes("enter");
        talk.rest();
    }),
    ("a mode by key", |talk| {
        talk.keys().simulate_keystrokes("shift-tab");
        talk.rest();
    }),
    ("the chat", |talk| {
        talk.here(|session, window, cx| session.toggle_chat(window, cx));
        talk.rest();
    }),
];

#[gpui::test]
fn a_terminal_takes_words_and_files_the_same(cx: &mut TestAppContext) {
    same(TYPING, false, &PLACES, &[], cx);
}

fn menu(talk: &Talk, name: &'static str, build: impl Fn(&Talk, &gpui::App) -> Vec<Item> + 'static) {
    let items = talk.scene.home().cx.read(|cx| build(talk, cx));
    let item = items.into_iter().find(|item| menu_rows(std::slice::from_ref(item)) == [name]);
    let Some(Item::Action { run, .. }) = item else { return println!("no {name} in the menu") };
    talk.scene.act(|view, window, cx| run(view, window, cx));
    talk.rest();
}

fn session(talk: &Talk, cx: &gpui::App) -> Entity<Session> {
    store::store(cx).read(cx).session(&talk.tab).unwrap().clone()
}

const CHOOSING: &[Step] = &[
    ("plan mode", |talk| menu(talk, "plan", |talk, cx| crate::modes::menu(&session(talk, cx), cx))),
    ("a model", |talk| {
        menu(talk, "Tulip", |talk, cx| {
            let session = session(talk, cx);
            crate::chat::model_menu(session.read(cx).agent_info.as_ref().unwrap(), session.downgrade())
        })
    }),
    ("an effort", |talk| {
        menu(talk, "high", |talk, cx| {
            let session = session(talk, cx);
            crate::chat::model_menu(session.read(cx).agent_info.as_ref().unwrap(), session.downgrade())
        })
    }),
    ("copied text", |talk| {
        talk.scene.act(|view, _, cx| {
            let session = view.store(cx).session(&talk.tab).unwrap().clone();
            let items = crate::nucleus_menu::message(view, &session, 0, cx);
            view.open_menu(Default::default(), items, cx);
        });
    }),
    ("a stop", |talk| {
        talk.becomes(Activity::Working);
        talk.here(|session, window, cx| session.focus_view(window, cx));
        talk.keys().simulate_keystrokes("escape");
        talk.rest();
    }),
    ("words sent at once", |talk| {
        talk.write("Stop digging");
        talk.enter();
        talk.write("Now");
        talk.here(|session, _, cx| session.send_now(cx));
        talk.rest();
    }),
    ("at rest again", |talk| talk.becomes(Activity::Idle)),
    ("a search", |talk| {
        talk.here(|session, window, cx| session.open_find(window, cx));
        talk.keys().simulate_input("dig");
        talk.rest();
        talk.keys().simulate_keystrokes("escape");
        talk.rest();
    }),
];

#[gpui::test]
fn choices_in_a_chat_do_the_same(cx: &mut TestAppContext) {
    same(CHOOSING, false, &PLACES, &[], cx);
}

#[gpui::test]
fn the_chat_of_a_nucleus_elsewhere_works_the_same(cx: &mut TestAppContext) {
    let opening = OPENING.iter().filter(|(name, _)| !name.starts_with("a link to a "));
    let steps: Vec<Step> = SAYING.iter().chain(SENDING).chain(ASKING).chain(opening).copied().collect();
    same(&steps, true, &[Place::Hosted], &[], cx);
}

const ASKING: &[Step] = &[
    ("a question", |talk| ask(talk, color())),
    ("the third option by click", |talk| answer(talk, 2)),
    ("the second option by keys", |talk| {
        ask(talk, color());
        talk.here(|session, window, cx| session.focus_view(window, cx));
        talk.keys().simulate_keystrokes("down");
        talk.rest();
        talk.keys().simulate_keystrokes("enter");
    }),
    ("a question with tabs", |talk| {
        ask(talk, Question { tabs: vec!["Color", "Size"], ..color() });
    }),
    ("the next tab", |talk| {
        talk.keys().simulate_keystrokes("right");
        talk.rest();
    }),
    ("an option on a tab", |talk| answer(talk, 1)),
    ("cancel", |talk| {
        ask(talk, color());
        talk.keys().simulate_keystrokes("escape");
        talk.rest();
        talk.agent.lock().unwrap().ask(None);
        talk.becomes(Activity::Idle);
    }),
    ("words for a question", |talk| {
        ask(talk, color());
        answer(talk, 0);
        talk.keys().simulate_input("White");
        talk.rest();
    }),
];

#[gpui::test]
fn questions_look_and_answer_the_same(cx: &mut TestAppContext) {
    same(ASKING, false, &PLACES, &[], cx);
}

fn open(talk: &Talk, token: &str) {
    let target = talk.read(|session, _| session.chat.links.get(token).cloned());
    assert!(target.is_some(), "{token} is no link");
    talk.here(|_, _, cx| match target {
        Some(Target::File(path, line)) => cx.emit(SessionEvent::OpenPath(path, line)),
        Some(Target::Folder(path)) => cx.emit(SessionEvent::OpenFolder(path)),
        Some(Target::Url(url)) => cx.open_url(&url),
        None => {}
    });
    talk.rest();
}

const OPENING: &[Step] = &[
    ("a picture", |talk| {
        talk.here(|session, _, cx| {
            let picture = session.chat.messages[0].images[0].image.clone();
            session.open_image(picture, cx);
        });
        talk.rest();
    }),
    ("back to the chat", |talk| {
        let tab = talk.tab.clone();
        talk.scene.act(|view, window, cx| view.select_tab(&tab, window, cx));
    }),
    ("a link to a file", |talk| open(talk, "docs/plan.md")),
    ("a link to a line", |talk| open(talk, "src/lib.rs:4")),
    ("a whole path", |talk| {
        let path = talk.scene.owner().folder.join("README.md");
        open(talk, &path.to_string_lossy());
    }),
    ("a folder", |talk| {
        let path = talk.scene.owner().folder.join("docs");
        open(talk, &path.to_string_lossy());
    }),
];

#[gpui::test]
fn links_and_pictures_of_a_chat_open_the_same(cx: &mut TestAppContext) {
    same(OPENING, false, &PLACES, &[], cx);
}

#[gpui::test]
fn a_computer_that_only_watches_says_nothing_to_an_agent(cx: &mut TestAppContext) {
    for place in PLACES {
        let talk = Talk::new(place, false, Role::Watcher, cx);
        let mut told = Vec::new();
        for step in SAYING.iter().chain(SENDING).chain(ASKING).chain(TYPING).chain(CHOOSING) {
            (step.1)(&talk);
            talk.rest();
            while talk.scene.follow() {}
            talk.scene.clear();
            let got = std::mem::take(&mut talk.agent.lock().unwrap().got);
            told.extend(got.into_iter().map(|word| (step.0, word)));
            talk.agent.lock().unwrap().ask(None);
        }
        assert_eq!(told, [], "{place:?}");
    }
}

#[gpui::test]
fn an_agent_that_is_out_of_reach_gets_no_silent_word(cx: &mut TestAppContext) {
    let steps = SAYING.iter().chain(SENDING).chain(ASKING).chain(TYPING).chain(CHOOSING);
    for place in PLACES {
        let talk = Talk::new(place, false, Role::Both, cx);
        talk.scene.turn_owner_off();
        for step in steps.clone() {
            (step.1)(&talk);
            while talk.scene.follow() {}
            talk.scene.clear();
        }
        talk.empty();
        talk.agent.lock().unwrap().ask(None);
        talk.agent.lock().unwrap().got.clear();
        talk.return_owner();
        assert_eq!(talk.agent.lock().unwrap().got, Vec::<String>::new(), "{place:?}");
    }
}

const CUT_OFF: &[Step] = &[
    ("words", |talk| talk.write("Water the tulips")),
    ("a picture and words", |talk| {
        talk.write("Compare");
        talk.drop(&["one.png", "list.txt"]);
    }),
];

impl Talk {
    fn return_owner(&self) {
        let (home, owner) = (self.scene.home(), self.scene.owner());
        owner.switch(true);
        let sees = |one: &Computer| {
            self.scene.all.iter().filter(|other| other.name != one.name).all(|other| one.linked(other))
        };
        until(&self.scene.all, "the computer again", || {
            self.scene.all[0].cx.executor().advance_clock(Duration::from_millis(500));
            self.scene.all.iter().all(sees).then_some(())
        });
        assert!(home.linked(owner));
        self.rest();
    }
}

#[gpui::test]
fn what_is_written_during_an_outage_is_not_lost(cx: &mut TestAppContext) {
    for place in PLACES {
        for (what, write) in CUT_OFF {
            let talk = Talk::new(place, false, Role::Both, cx);
            talk.scene.turn_owner_off();
            write(&talk);
            let before = talk.chat();
            talk.keys().simulate_keystrokes("enter");
            settle(&talk.scene.all);
            let after = talk.chat();
            assert!(talk.read(|session, _| session.is_offline()), "{what} {place:?}");
            assert_eq!(before["draft"], after["draft"], "{what} {place:?}");
            assert_eq!(before["files"], after["files"], "{what} {place:?}");
            talk.return_owner();
            assert_eq!(talk.agent.lock().unwrap().got, Vec::<String>::new(), "{what} {place:?}");
            talk.enter();
            let got = talk.agent.lock().unwrap().got.clone();
            assert_eq!(got.len(), 1, "{what} {place:?} {got:?}");
        }
    }
}

const FOLDERS: &[(&str, &str)] = &[("README.md", "docs"), ("docs", "src")];

fn row(talk: &Talk, name: &str) -> Option<Point<Pixels>> {
    let size = talk.keys().update(|window, _| window.viewport_size());
    let named = name.to_string();
    let rows = talk.scene.home().cx.read(|cx| {
        let view = talk.scene.window.read(cx).unwrap();
        view.panel.files.as_ref().map(|files| files.read(cx).names()).unwrap_or_default()
    });
    let at = rows.iter().position(|row| *row == named)?;
    let mut keys = talk.keys();
    let (mut first, mut y) = (None, 40.0);
    while first.is_none() && px(y) < size.height {
        let from = point(size.width - px(80.0), px(y));
        keys.simulate_mouse_down(from, MouseButton::Left, Default::default());
        keys.simulate_mouse_move(from + point(px(-12.0), px(3.0)), MouseButton::Left, Default::default());
        first = keys.update(|_, cx| cx.has_active_drag()).then_some(y);
        keys.simulate_mouse_move(point(px(2.0), px(2.0)), MouseButton::Left, Default::default());
        keys.simulate_mouse_up(point(px(2.0), px(2.0)), MouseButton::Left, Default::default());
        y += 2.0;
    }
    let line = talk.scene.home().cx.read(|cx| crate::settings::get(cx).ui_line(1.7));
    Some(point(size.width - px(80.0), px(first? + line * (at as f32 + 0.5))))
}

#[gpui::test]
fn rows_move_into_folders_the_same(cx: &mut TestAppContext) {
    let run = |place: Place| {
        let talk = Talk::new(place, false, Role::Both, cx);
        let mut done = Vec::new();
        for (from, to) in FOLDERS {
            let before = talk.scene.picture();
            let (from, to) = (row(&talk, from).unwrap(), row(&talk, to).unwrap());
            let mut keys = talk.keys();
            keys.simulate_mouse_down(from, MouseButton::Left, Default::default());
            keys.simulate_mouse_move(from + point(px(-12.0), px(1.0)), MouseButton::Left, Default::default());
            keys.simulate_mouse_move(to, MouseButton::Left, Default::default());
            keys.simulate_mouse_up(to, MouseButton::Left, Default::default());
            until(&talk.scene.all, "moved row", || (talk.scene.picture()["files"] != before["files"]).then_some(()));
            talk.rest();
            done.push(effects(&before, &talk.scene.picture()));
        }
        done
    };
    let here = run(Place::Own);
    println!("{}", short(&here));
    for place in PLACES {
        assert_eq!(here, run(place), "{place:?}");
    }
}

#[gpui::test]
fn files_from_outside_land_in_the_folder_under_the_mouse(cx: &mut TestAppContext) {
    let run = |place: Place| {
        let talk = Talk::new(place, false, Role::Both, cx);
        let before = talk.scene.picture();
        let outside = talk.scene.home().folder.with_file_name("list.txt");
        std::fs::write(&outside, "Tulips.\n").unwrap();
        let position = row(&talk, "docs").unwrap();
        let mut keys = talk.keys();
        keys.simulate_event(FileDropEvent::Entered { position, paths: ExternalPaths(vec![outside].into()) });
        keys.simulate_event(FileDropEvent::Pending { position });
        keys.simulate_event(FileDropEvent::Submit { position });
        until(&talk.scene.all, "dropped file", || (talk.scene.picture()["files"] != before["files"]).then_some(()));
        talk.rest();
        effects(&before, &talk.scene.picture())
    };
    let here = run(Place::Own);
    println!("{}", short(std::slice::from_ref(&here)));
    for place in PLACES {
        assert_eq!(here, run(place), "{place:?}");
    }
}

#[gpui::test]
fn a_project_file_reaches_an_agent_on_another_computer(cx: &mut TestAppContext) {
    for place in PLACES {
        let talk = Talk::new(place, false, Role::Both, cx);
        let heard = |what: &str| {
            until(&talk.scene.all, what, || {
                talk.rest();
                let drawn = talk.agent.lock().unwrap().shows.concat();
                drawn.contains("seeds.txt").then_some(())
            });
            talk.owned(|session, cx| session.input(b"\r", cx));
            talk.rest();
            let got = std::mem::take(&mut talk.agent.lock().unwrap().got);
            got.into_iter().map(|word| talk.told(&word)).collect::<Vec<_>>()
        };
        let file = talk.scene.home().folder.join("seeds.txt");
        let word = if cfg!(windows) { "heard \"<sent seeds.txt 8>\" " } else { "heard '<sent seeds.txt 8>' " };
        std::fs::write(&file, "Tulips.\n").unwrap();
        talk.here(|session, _, cx| session.type_project_file(&file, cx));
        assert_eq!(heard("a file from here"), [word], "{place:?}");
        let there = crate::uplink::place::path(&talk.scene.home().key, &file.to_string_lossy());
        talk.owned(|session, cx| session.type_project_file(&there, cx));
        if place != Place::Away {
            let told = until(&talk.scene.all, "reason", || talk.scene.owner().cx.pending_prompt());
            assert_eq!(told.0, "seeds.txt was not attached", "{place:?}");
            continue;
        }
        assert_eq!(heard("a file fetched there"), [word], "{place:?}");
    }
}
