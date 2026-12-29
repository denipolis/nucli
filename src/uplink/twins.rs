mod chat;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, WindowHandle};
use serde_json::{Value, json};

use super::devices::Device;
use super::network::{Member, Network, Role, Signer};
use super::protocol::{Deed, Request, Response};
use super::roster::Roster;
use super::wire::{Identity, Key};
use super::{Uplink, place};
use crate::agents::{AgentProfile, ShellProfile};
use crate::backend::{Backend, Query};
use crate::commands;
use crate::git::{Change, Commit, GitRef};
use crate::ideas::Status;
use crate::menu::Item;
use crate::persist::Selected;
use crate::settings::Settings;
use crate::store::{self, Launcher, Store};
use crate::window::WorkspaceView;

const PUSH: Duration = Duration::from_millis(160);

struct Computer {
    cx: TestAppContext,
    name: &'static str,
    folder: PathBuf,
    key: Key,
    uplink: Entity<Uplink>,
}

fn git(folder: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=Mira", "-c", "user.email=mira@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "maintenance.auto=false"])
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
}

fn real(folder: &Path) -> PathBuf {
    let folder = folder.canonicalize().unwrap();
    folder.to_str().and_then(|text| text.strip_prefix(r"\\?\")).map(PathBuf::from).unwrap_or(folder)
}

fn hidden(text: &str, path: &Path, name: &str) -> String {
    let (short, path) = (crate::paths::display(path), path.to_string_lossy());
    text.replace(&path.replace('\\', r"\\"), name).replace(&*path, name).replace(&short, name)
}

fn texts(value: Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => change(&text).into(),
        Value::Array(all) => all.into_iter().map(|value| texts(value, change)).collect(),
        Value::Object(mut all) => {
            all.remove("modified");
            all.into_iter().map(|(name, value)| (change(&name), texts(value, change))).collect()
        }
        value => value,
    }
}

fn plant(folder: &Path) {
    let write = |path: &str, text: &str| {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("README.md", "# Beds\n\nSee [the plan](docs/plan.md).\n");
    write("docs/plan.md", "# Plan\n\n- dig\n- water\n");
    write("src/lib.rs", "pub fn dig() {}\n\npub fn water() {\n    dig();\n}\n");
    git(folder, &["init", "-q", "-b", "main"]);
    git(folder, &["config", "user.name", "Mira"]);
    git(folder, &["config", "user.email", "mira@example.com"]);
    git(folder, &["config", "commit.gpgsign", "false"]);
    git(folder, &["config", "core.autocrlf", "false"]);
    git(folder, &["add", "."]);
    git(folder, &["commit", "-q", "-m", "Plan the beds"]);
    write("src/lib.rs", "pub fn dig() {}\n\npub fn water() {\n    dig();\n    dig();\n}\n");
    write("notes.txt", "Buy seeds.\n");
}

fn garden_folder(to: &Path) {
    static PLANTED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let planted = PLANTED.get_or_init(|| {
        let folder = std::env::temp_dir().join("nucli-tests").join(format!("beds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        plant(&folder);
        folder
    });
    crate::file_ops::copy_all(planted, to).unwrap();
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn network(names: &[&'static str], role: Role, cx: &TestAppContext) -> Vec<Computer> {
    let base = std::env::temp_dir().join("nucli-tests").join(uuid::Uuid::new_v4().to_string());
    let made: Vec<(Identity, Signer, u16)> = names
        .iter()
        .map(|_| {
            let identity = Identity::generate();
            let signer = Signer::new(&identity);
            (identity, signer, free_port())
        })
        .collect();
    let card = |index: usize| Member {
        key: made[index].1.key.clone(),
        sign: made[index].1.sign.clone(),
        name: names[index].into(),
        os: "macos".into(),
        role: if index == 0 { role } else { Role::Both },
    };
    let last = names.len() - 1;
    let mut list = Network::found(&made[last].1, names[last], "macos");
    for index in 0..last {
        assert!(list.add(&made[last].1, card(index)));
    }
    let ports: Vec<u16> = made.iter().map(|(_, _, port)| *port).collect();
    let cards: Vec<Member> = (0..names.len()).map(card).collect();
    let computers: Vec<Computer> = made
        .into_iter()
        .zip(names)
        .map(|((identity, signer, port), name)| {
            let cx = cx.new_app();
            cx.executor().allow_parking();
            let own = base.join(name);
            let folder = own.join("beds");
            std::fs::create_dir_all(&own).unwrap();
            garden_folder(&folder);
            let folder = real(&folder);
            let key = identity.public;
            let me = signer.key.clone();
            let mut roster = Roster::new(signer, "macos");
            roster.network = Some(Network::restore(list.gossip(), &me));
            roster.met = cards.iter().map(|card| (card.key.clone(), card.sign.clone())).collect();
            roster.open = true;
            roster.devices = cards
                .iter()
                .zip(&ports)
                .filter(|(card, _)| card.key != me)
                .map(|(card, port)| Device {
                    key: card.key.clone(),
                    sign: card.sign.clone(),
                    name: card.name.clone(),
                    os: card.os.clone(),
                    access: card.role.access(),
                    member: true,
                    addresses: vec![format!("127.0.0.1:{port}")],
                    ..Default::default()
                })
                .collect();
            let still = real(&base).join(crate::terminal::still::PROGRAM);
            std::fs::write(&still, "").unwrap();
            let still = still.to_string_lossy().into_owned();
            let uplink = cx.update(|cx| {
                let mut settings = Settings::default();
                settings.uplink.enabled = true;
                settings.uplink.name = name.to_string();
                settings.uplink.port = port;
                settings.notifications = false;
                settings.reduce_motion = true;
                settings.agents = vec![AgentProfile {
                    id: "rake".into(),
                    name: "Rake".into(),
                    executable: still.clone(),
                    ..Default::default()
                }];
                settings.shells = vec![ShellProfile {
                    name: "hoe".into(),
                    path: still,
                    arguments: Some(String::new()),
                    ..Default::default()
                }];
                cx.set_global(settings);
                store::init(cx).update(cx, |store, _| {
                    *store = Store::from_file(Default::default());
                    store.workspaces[0].name = format!("Garden of {name}");
                });
                crate::ui::refresh_theme(cx);
                crate::motion::init(cx);
                crate::apply_keys(cx);
                super::start(identity, roster, own.join("uplink.json"), cx)
            });
            Computer { cx, name, folder, key, uplink }
        })
        .collect();
    computers
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.switch(false);
        self.cx.update(|cx| {
            store::store(cx).update(cx, |store, cx| {
                store.windows.clear();
                store.watchers = Default::default();
                store.sessions.drain().for_each(|(_, session)| session.update(cx, |session, _| session.kill()));
            });
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
        });
        self.cx.run_until_parked();
        std::mem::forget(self.cx.clone());
        let _ = std::fs::remove_dir_all(self.folder.parent().unwrap());
    }
}

impl Computer {
    fn store<R>(&self, read: impl FnOnce(&Store, &gpui::App) -> R) -> R {
        self.cx.read(|cx| read(store::store(cx).read(cx), cx))
    }

    fn change<R>(&self, change: impl FnOnce(&mut Store, &mut gpui::Context<Store>) -> R) -> R {
        self.cx.update(|cx| store::store(cx).update(cx, change))
    }

    fn switch(&self, on: bool) {
        self.cx.update(|cx| {
            let mut settings = cx.global::<Settings>().clone();
            settings.uplink.enabled = on;
            cx.set_global(settings);
        });
    }

    fn garden(&self) -> String {
        self.store(|store, _| store.workspaces[0].id.clone())
    }

    fn linked(&self, other: &Computer) -> bool {
        self.uplink
            .read_with(&self.cx, |uplink, _| uplink.links.get(&other.key).is_some_and(|link| link.catalog.is_some()))
    }

    fn echo(&self, other: Key) -> futures::channel::oneshot::Receiver<Response> {
        let request = Request::Folders { path: String::new() };
        self.cx.update(|cx| self.uplink.update(cx, |uplink, _| uplink.ask(other, request)))
    }

    fn answer<T: 'static>(&self, asked: gpui::Task<T>) -> T {
        let answer = self.cx.foreground_executor().spawn(asked);
        self.cx.foreground_executor().block_test(answer)
    }

    fn waits(&self) -> bool {
        self.uplink.read_with(&self.cx, |uplink, _| uplink.is_waiting())
    }
}

fn until<T>(all: &[Computer], what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        all[0].cx.run_until_parked();
        if let Some(found) = ready() {
            return found;
        }
        assert!(Instant::now() < deadline, "no {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn quiet(all: &[Computer]) {
    let linked = |one: &Computer, other: &&Computer| {
        one.uplink.read_with(&one.cx, |uplink, _| uplink.links.contains_key(&other.key))
    };
    let mut echoes: Vec<_> = all
        .iter()
        .flat_map(|one| all.iter().filter(|other| linked(one, other)).map(|other| one.echo(other.key)))
        .collect();
    let mut tries = 0;
    until(all, "quiet network", || {
        tries += 1;
        if tries > 40 {
            all[0].cx.executor().advance_clock(PUSH);
        }
        echoes.retain_mut(|echo| matches!(echo.try_recv(), Ok(None)));
        (echoes.is_empty() && !all.iter().any(Computer::waits)).then_some(())
    });
}

fn settle(all: &[Computer]) {
    quiet(all);
    for _ in 0..all.len() {
        all[0].cx.executor().advance_clock(PUSH);
        quiet(all);
    }
}

fn connected(names: &[&'static str], role: Role, cx: &TestAppContext) -> Vec<Computer> {
    let all = network(names, role, cx);
    until(&all, "connection of all computers", || {
        all[0].cx.executor().advance_clock(PUSH);
        all.iter()
            .all(|one| all.iter().filter(|other| other.name != one.name).all(|other| one.linked(other)))
            .then_some(())
    });
    settle(&all);
    all
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Own,
    Away,
    Hosted,
    Third,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Agent,
    Shell,
    File,
    Project,
    Panel,
}

struct Scene {
    all: Vec<Computer>,
    place: Place,
    window: WindowHandle<WorkspaceView>,
    workspace: String,
    project: PathBuf,
    tabs: (Vec<String>, Vec<String>),
    disk: RefCell<Option<Disk>>,
}

type Disk = (Vec<(String, Vec<u8>)>, Value, Value);

impl Scene {
    fn name(&self, id: &str) -> String {
        let at = |list: &[String]| list.iter().position(|tab| super::plain_id(tab) == super::plain_id(id));
        let known = at(&self.tabs.0).map(|index| format!("tab {index}"));
        known.or_else(|| Some(format!("terminal {}", at(&self.tabs.1)?))).unwrap_or_else(|| "new".into())
    }

    fn board(&self, state: &store::Workspace) -> Value {
        let row = |idea: &crate::ideas::Idea| {
            let tab = idea.tab.as_ref().map(|tab| self.name(tab));
            json!([idea.id, idea.title, idea.status, idea.parent, tab, idea.hidden])
        };
        state.nucleus.ideas.iter().map(row).collect()
    }

    fn names<'a>(&self, ids: impl IntoIterator<Item = &'a String>) -> Vec<String> {
        ids.into_iter().map(|id| self.name(id)).collect()
    }
}

impl Scene {
    fn new(place: Place, shown: Shown, role: Role, cx: &TestAppContext) -> Scene {
        let names = ["home", "shed", "barn"];
        let count = match place {
            Place::Own => 1,
            Place::Away | Place::Hosted => 2,
            Place::Third => 3,
        };
        let all = connected(&names[..count], role, cx);
        let owner = match place {
            Place::Own => &all[0],
            _ => &all[1],
        };
        let garden = owner.garden();
        let folder = owner.folder.clone();
        owner.change(|store, cx| store.add_project(&garden, folder.clone(), cx));
        owner.change(|store, _| store.workspaces[0].nucleus.profile = Some("rake".into()));
        owner.cx.update(|cx| crate::window::open(&garden, cx)).unwrap();
        for launcher in [
            Launcher::Agent(owner.cx.read(|cx| crate::settings::get(cx).agents[0].clone())),
            Launcher::Shell(owner.cx.read(|cx| crate::settings::get(cx).shells[0].clone())),
            Launcher::Terminal,
        ] {
            let tab = owner.change(|store, cx| store.open_tab(&garden, &folder, launcher, None, cx)).unwrap();
            let session = owner.store(|store, _| store.session(&tab).unwrap().clone());
            owner.cx.update(|cx| session.update(cx, |session, _| session.terminal.write(b"dig\r")));
        }
        settle(&all);
        let raw = folder.to_string_lossy().into_owned();
        let (workspace, project) = match place {
            Place::Own => (garden, folder),
            Place::Away => {
                let (own, path) = (all[0].garden(), place::path(&all[1].key, &raw));
                all[0].change(|store, cx| store.add_away(&own, path.clone(), cx));
                (own, path)
            }
            Place::Hosted | Place::Third => {
                let host = all.last().unwrap();
                if place == Place::Third {
                    let (own, path) = (host.garden(), place::path(&all[1].key, &raw));
                    host.change(|store, cx| store.add_away(&own, path.clone(), cx));
                    host.cx.update(|cx| crate::window::open(&own, cx)).unwrap();
                    let key = all[1].key;
                    host.cx.update(|cx| host.uplink.update(cx, |uplink, cx| uplink.sync_remotes(&key, cx)));
                    settle(&all);
                }
                let name = host.store(|store, _| store.workspaces[0].name.clone());
                let key = host.key;
                let id =
                    all[0].cx.update(|cx| all[0].uplink.update(cx, |uplink, cx| uplink.open_remote(key, &name, cx)));
                let path = match place {
                    Place::Third => place::path(&all[1].key, &raw).to_string_lossy().into_owned(),
                    _ => raw,
                };
                (id, place::path(&key, &path))
            }
        };
        let window = all[0].cx.update(|cx| crate::window::open(&workspace, cx)).unwrap();
        if place == Place::Away {
            let key = all[1].key;
            all[0].cx.update(|cx| all[0].uplink.update(cx, |uplink, cx| uplink.sync_remotes(&key, cx)));
        }
        settle(&all);
        let mut scene =
            Scene { all, place, window, workspace, project, tabs: Default::default(), disk: Default::default() };
        scene.tabs = scene.tabs();
        scene.home().change(|store, _| {
            let state = store.workspace_mut(&scene.workspace).unwrap();
            state.project_mut(&scene.project).unwrap().terminal_shown = true;
            store.last_launcher = Some("hoe".into());
        });
        scene.show(shown);
        scene
    }

    fn turn_owner_off(&self) {
        let (home, owner) = (self.home(), self.owner());
        owner.switch(false);
        until(&self.all, "end of the connection", || (!home.linked(owner)).then_some(()));
        settle(&self.all);
    }

    fn home(&self) -> &Computer {
        &self.all[0]
    }

    fn owner(&self) -> &Computer {
        match self.place {
            Place::Own => &self.all[0],
            _ => &self.all[1],
        }
    }

    fn act(&self, run: impl FnOnce(&mut WorkspaceView, &mut gpui::Window, &mut gpui::Context<WorkspaceView>)) {
        self.home().cx.update(|cx| self.window.update(cx, run)).unwrap();
        settle(&self.all);
    }

    fn tabs(&self) -> (Vec<String>, Vec<String>) {
        self.home().store(|store, _| {
            let state = store.workspace(&self.workspace).unwrap();
            let project = state.project(&self.project).cloned().unwrap_or_default();
            (project.tabs, project.terminals)
        })
    }

    fn clear(&self) {
        self.act(|view, window, cx| {
            view.dismiss_palette(window, cx);
            (view.menu, view.rename, view.switcher) = (None, None, None);
        });
    }

    fn show(&self, shown: Shown) {
        let (tabs, terminals) = self.tabs();
        if (tabs.len(), terminals.len()) != (2, 1) {
            return;
        }
        let path = self.project.clone();
        self.act(|view, window, cx| match shown {
            Shown::Agent => view.select_tab(&tabs[0], window, cx),
            Shown::Shell => view.select_tab(&tabs[1], window, cx),
            Shown::Project => view.select(Some(Selected::Project(path)), window, cx),
            Shown::File => crate::file_view::open_file(view, &path, "src/lib.rs", Some(4), window, cx),
            Shown::Panel => {
                view.select(Some(Selected::Project(path.clone())), window, cx);
                crate::panel::select_terminal(view, &path, &terminals[0], window, cx);
            }
        });
    }

    fn head(&self) -> String {
        crate::git::run(&self.owner().folder, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
    }

    fn plain(&self, text: &str) -> String {
        let mut text = text.to_string();
        for computer in self.all.iter().rev() {
            text = text.replace(&*place::path(&computer.key, "").to_string_lossy(), "");
        }
        for computer in &self.all {
            text = hidden(&text, &computer.folder, "<beds>")
                .replace(&format!("Garden of {}", computer.name), "<garden>")
                .replace(&format!(" It runs on {}.", computer.name), "");
        }
        let base = self.home().folder.parent().and_then(Path::parent).unwrap();
        text = hidden(&text, base, "<base>").replace(base.to_string_lossy().trim_start_matches("/private"), "<base>");
        let id = |word: &&str| word.len() == 8 && word.chars().all(|letter| letter.is_ascii_hexdigit());
        let ids: Vec<String> =
            text.split(|letter: char| !letter.is_alphanumeric()).filter(id).map(String::from).collect();
        ids.iter().fold(text, |text, id| text.replace(id, "<id>"))
    }

    fn disk(&self) -> (Value, Value) {
        let folder = &self.owner().folder;
        let mut found = Vec::new();
        let mut folders = vec![folder.clone()];
        while let Some(at) = folders.pop() {
            for entry in std::fs::read_dir(&at).unwrap().flatten() {
                let path = entry.path();
                let name = path.strip_prefix(folder).unwrap().to_string_lossy().replace('\\', "/");
                let kept = [".git", ".git/HEAD", ".git/index", ".git/packed-refs"].contains(&name.as_str());
                if name.starts_with(".git") && !kept && !name.starts_with(".git/refs") {
                    continue;
                }
                match path.is_dir() {
                    true => folders.push(path),
                    false => found.push((name, std::fs::read(&path).unwrap_or_default())),
                }
            }
        }
        found.sort();
        let mut last = self.disk.borrow_mut();
        if last.as_ref().is_none_or(|(before, ..)| *before != found) {
            let own = found.iter().filter(|(name, _)| !name.starts_with(".git/"));
            let files: serde_json::Map<_, _> =
                own.map(|(name, bytes)| (name.clone(), String::from_utf8_lossy(bytes).into())).collect();
            let told = |args: &[&str]| crate::git::run(folder, args).unwrap_or_default();
            let log = told(&["log", "--all", "--format=%s%d", "-8"]);
            let git = json!([log, told(&["--no-optional-locks", "status", "--porcelain=v1", "-b"])]);
            *last = Some((found, files.into(), git));
        }
        let (_, files, git) = last.as_ref().unwrap();
        (files.clone(), git.clone())
    }

    fn picture(&self) -> Value {
        let owner = self.owner();
        let (garden, folder) = (owner.garden(), owner.folder.clone());
        let there = owner.store(|store, cx| {
            let state = store.workspace(&garden);
            let project = state.and_then(|state| state.project(&folder));
            let tab = |id: &String| {
                let session = store.session(id).unwrap().read(cx);
                json!([session.kind, session.display_title(), session.color, session.notifications])
            };
            let list = |project: &store::Project| {
                json!({
                    "name": project.display_name(), "color": project.color, "muted": project.notifications,
                    "tabs": project.tabs.iter().map(tab).collect::<Vec<_>>(),
                    "terminals": project.terminals.iter().map(tab).collect::<Vec<_>>(),
                })
            };
            json!({
                "workspaces": store.workspaces.iter().map(|state| state.name.clone()).collect::<Vec<_>>(),
                "project": project.map(list),
                "loose": state.map(|state| list(&state.scratch)),
                "ideas": state.map(|state| self.board(state)),
                "nucleus": state.map(nucleus),
            })
        });
        let (files, git) = self.disk();
        let here = self.home().cx.update(|cx| {
            let state = store::store(cx).read(cx).workspace(&self.workspace).cloned();
            self.window.update(cx, |view, _, cx| self.look(view, state.as_ref(), cx)).ok()
        });
        let prompt = self.home().cx.pending_prompt().map(|(title, _)| title);
        let picture = json!({
            "there": there,
            "files": files,
            "git": git,
            "here": here,
            "prompt": prompt,
            "copied": self.home().cx.read_from_clipboard().and_then(|item| item.text()),
            "url": self.home().cx.opened_url(),
        });
        self.tidy(picture)
    }

    fn tidy(&self, value: Value) -> Value {
        texts(value, &|text| self.plain(text))
    }

    fn look(&self, view: &WorkspaceView, state: Option<&store::Workspace>, cx: &gpui::App) -> Value {
        let menu = view.menu.as_ref().map(|menu| menu_rows(&menu.items));
        let palette = view.palette.as_ref().map(|palette| {
            let palette = palette.read(cx);
            let rows: Vec<String> = palette.items.iter().map(|item| item.title.to_string()).collect();
            match palette.prompt {
                true => json!(["asks", palette.input.read(cx).text]),
                false => json!([palette.title.to_string(), palette.input.read(cx).text, rows]),
            }
        });
        let editor = crate::file_view::shown_editor(view, cx).map(|(_, editor)| {
            let editor = editor.read(cx);
            let rows: Vec<&str> = editor.rows.iter().map(|row| row.text.as_str()).collect();
            json!([
                editor.path,
                editor.commit,
                editor.plain,
                editor.dirty,
                rows,
                editor.spot(),
                editor.selection().map(|(from, to)| [from.row, from.col, to.row, to.col]),
                editor.find.is_some()
            ])
        });
        let project = state.and_then(|state| state.project(&self.project));
        let selected = state.and_then(|state| state.selected.clone()).map(|selected| match selected {
            Selected::Tab(id) => json!({ "tab": self.name(&id) }),
            Selected::Project(path) => json!({ "project": path.to_string_lossy() }),
        });
        let layouts = state.map(|state| {
            state.layouts.iter().map(|layout| self.names(&crate::splits::tabs(layout))).collect::<Vec<_>>()
        });
        json!({
            "menu": menu,
            "palette": palette,
            "editor": editor,
            "selected": selected,
            "layouts": layouts,
            "files": project.map(|project| project.groups.iter().map(|group| group.files.clone()).collect::<Vec<_>>()),
            "panel": project.map(|project| (project.terminal_shown, self.names(&project.active_terminal))),
            "language": project.map(|project| project.languages.clone()),
            "nucleus": state.map(|state| (state.nucleus.shown, nucleus(state))),
            "ideas": state.map(|state| self.board(state)),
            "rename": view.rename.as_ref().map(|(_, input)| input.read(cx).text.clone()),
            "settings": view.settings.is_some(),
            "memory": view.memory.is_open(),
            "markup": view.markup.is_some(),
            "switcher": view.switcher.is_some(),
            "search": view.store(cx).ui.docks.shown(crate::persist::View::Search),
            "docks": crate::persist::View::ALL.into_iter().filter(|kind| view.store(cx).ui.docks.shown(*kind)).map(|kind| format!("{kind:?}")).collect::<Vec<_>>(),
        })
    }
}

fn nucleus(state: &store::Workspace) -> Value {
    let notes: Vec<&String> = state.nucleus.notes.iter().map(|note| &note.text).collect();
    json!([state.nucleus.tab.is_some(), notes])
}

fn menu_rows(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Action { label, .. } | Item::Header(label) | Item::Meter { label, .. } => {
                let label = label.replace(crate::actions::reveal_label(), "Reveal");
                Some(label.trim_start_matches(|letter: char| !letter.is_ascii()).trim().to_string())
            }
            Item::Off { label, detail } => Some(format!("{label} ({detail})")),
            Item::Colors { .. } => Some("colors".into()),
            Item::React { .. } => Some("reactions".into()),
            Item::Separator => None,
        })
        .collect()
}

fn effect(before: &Value, after: &Value, at: &str, found: &mut Vec<(String, Value)>) {
    if before == after {
        return;
    }
    match (before, after) {
        (Value::Object(old), Value::Object(new)) => {
            for name in old.keys().chain(new.keys().filter(|name| !old.contains_key(*name))) {
                let (old, new) = (old.get(name).unwrap_or(&Value::Null), new.get(name).unwrap_or(&Value::Null));
                effect(old, new, &format!("{at}/{name}"), found);
            }
        }
        _ => found.push((at.to_string(), after.clone())),
    }
}

fn effects(before: &Value, after: &Value) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    effect(before, after, "", &mut found);
    found.sort_by(|one, other| one.0.cmp(&other.0));
    found
}
const OWN: [&str; 51] = [
    "open_project",
    "toggle_notifications",
    "about",
    "answer_idea_question",
    "attach_note",
    "check_for_updates",
    "command_palette",
    "configure_status_chips",
    "delete_workspace",
    "detect_agents",
    "detect_shells",
    "filter_list",
    "font_bigger",
    "font_reset",
    "font_smaller",
    "hide",
    "hide_others",
    "import_theme",
    "minimize",
    "new_workspace",
    "nucleus_agent_actions",
    "nucleus_memory",
    "open_keybindings",
    "open_keybindings_file",
    "open_settings",
    "open_settings_file",
    "open_themes_folder",
    "pair_device",
    "previous_nucleus_conversation",
    "quit",
    "reset_layout",
    "select_theme",
    "show_all",
    "show_agents",
    "show_changes",
    "show_commands",
    "show_commits",
    "show_files",
    "show_history",
    "show_idea",
    "show_projects",
    "toggle_bottom_dock",
    "toggle_full_screen",
    "toggle_keep_awake",
    "toggle_left_dock",
    "toggle_right_dock",
    "toggle_top_dock",
    "toggle_uplink",
    "turn_nucleus_on_or_off",
    "zoom",
    "new_tab_in_folder",
];

const OF_A_WORKSPACE: [&str; 9] = [
    "ask_nucleus",
    "choose_nucleus_agent",
    "new_nucleus_conversation",
    "new_nucleus_note",
    "nucleus_item_actions",
    "rename_workspace",
    "new_tab_without_project",
    "restart_nucleus",
    "toggle_nucleus",
];

type Effects = Vec<(String, Value)>;

fn first_answer(title: &str) -> &'static str {
    match title {
        _ if title.contains("not possible here") || title.starts_with("The other computer") => "OK",
        _ if title == "Close <beds>?" || title == "Close beds?" => "Close Project",
        _ if title.starts_with("Close ") => "Close",
        _ if title.starts_with("Discard") => "Discard",
        _ if title.starts_with("Delete") => "Delete",
        _ if title.starts_with("Reset") => "Reset",
        _ if title.starts_with("Restore") => "Restore",
        _ => "OK",
    }
}

impl Scene {
    fn press(&self, command: &commands::Command) {
        let action = (command.action)();
        self.act(|view, window, cx| {
            let _ = view;
            window.dispatch_action(action, cx);
        });
    }

    fn follow(&self) -> bool {
        let home = self.home();
        if let Some((title, _)) = home.cx.pending_prompt() {
            home.cx.simulate_prompt_answer(first_answer(&title));
            settle(&self.all);
            return true;
        }
        let prompt = home.cx.read(|cx| {
            let palette = self.window.read(cx).unwrap().palette.clone();
            palette.map(|palette| palette.read(cx).prompt)
        });
        let renames = home.cx.read(|cx| self.window.read(cx).unwrap().rename.is_some());
        let Some(prompt) = prompt.or(renames.then_some(true)) else { return false };
        let mut keys = home.cx.clone();
        if prompt {
            keys.simulate_input(self.window.into(), "3");
        }
        keys.simulate_keystrokes(self.window.into(), "enter");
        settle(&self.all);
        true
    }

    fn effects(&self, run: impl FnOnce(&Scene)) -> Vec<Effects> {
        let mut last = self.picture();
        run(self);
        let mut steps = Vec::new();
        loop {
            let now = self.picture();
            steps.push(effects(&last, &now));
            last = now;
            if steps.len() == 3 || !self.follow() {
                return steps;
            }
        }
    }
}

struct Stage<'a> {
    place: Place,
    shown: Shown,
    role: Role,
    off: bool,
    scene: Option<(Scene, Value)>,
    cx: &'a TestAppContext,
}

impl<'a> Stage<'a> {
    fn new(place: Place, shown: Shown, cx: &'a TestAppContext) -> Stage<'a> {
        Stage { place, shown, role: Role::Both, off: false, scene: None, cx }
    }

    fn run(&mut self, run: impl FnOnce(&Scene)) -> Vec<Effects> {
        let (scene, before) = self.scene.take().unwrap_or_else(|| {
            let scene = Scene::new(self.place, self.shown, self.role, self.cx);
            if self.off {
                scene.turn_owner_off();
            }
            let before = scene.picture();
            (scene, before)
        });
        let found = scene.effects(run);
        let unchanged = found.iter().all(Vec::is_empty);
        if !unchanged {
            scene.clear();
            scene.show(self.shown);
        }
        if unchanged || scene.picture() == before {
            self.scene = Some((scene, before));
        }
        found
    }
}

const PLACES: [Place; 3] = [Place::Away, Place::Hosted, Place::Third];
const OWN_LIST: &[Place] = &[Place::Away, Place::Third];
const VIEWS: &[Shown] = &[Shown::Agent, Shown::Shell, Shown::File, Shown::Project, Shown::Panel];

type Known = (&'static [Shown], &'static str, &'static [Place], &'static str);

const KNOWN: &[Known] = &[
    (&[Shown::Agent, Shown::Shell], "move_out_of_project", OWN_LIST, HOME),
    (&[Shown::Shell], "tab menu: Move Out of Project", OWN_LIST, HOME),
    (VIEWS, "close_project", OWN_LIST, "the project leaves this workspace and stays open on its computer"),
    (VIEWS, "project_settings", &PLACES, "refused with the reason, the settings are a page of that computer"),
    (&[Shown::File], "browse_folder", &PLACES, "refused with the reason, no folders are browsed from afar"),
    (&[Shown::Shell], "ask_nucleus", &[Place::Hosted], LOOK),
    (&[Shown::Shell], "toggle_nucleus", &[Place::Hosted], LOOK),
    (&[Shown::Shell], "tab menu: Notifications", OWN_LIST, HERE),
    (&[Shown::Shell], "terminal menu: Notifications", OWN_LIST, HERE),
    (&[Shown::Project], "project menu: Notifications", OWN_LIST, HERE),
    (&[Shown::Project], "project menu: Rename…", OWN_LIST, HERE),
    (&[Shown::Project], "project menu: colors", OWN_LIST, HERE),
    (&[Shown::Project], "project menu: New Workspace…", OWN_LIST, HERE),
    (&[Shown::Project], "project menu lacks New Tab…", &PLACES, "New Agent… and New Shell… stand there"),
    (&[Shown::Project], "project menu lacks Project Settings…", &PLACES, "a page of that computer"),
    (&[Shown::Project], "project menu lacks Close Project", OWN_LIST, "Take Out of This Workspace stands there"),
    (&[Shown::Project], "folder menu lacks Open as Project", &PLACES, "only projects open there are opened from afar"),
    (VIEWS, "* lacks Share over Uplink", &PLACES, "only its own computer decides what it shares"),
    (VIEWS, "* lacks Reveal", &PLACES, "Reveal on That Computer stands in the menu of files"),
    (VIEWS, "* lacks Open in Default App", &PLACES, "Open on That Computer stands in the menu of files"),
    (VIEWS, "* lacks Open With…", &PLACES, "programs of this computer cannot open a file there"),
];
const HOME: &str = "the tab goes to the home folder of its computer, which this workspace does not show";
const LOOK: &str = "looking at the Nucleus of another computer does not start it";
const HERE: &str = "a choice of this workspace, its computer keeps its own";

struct Trial<'a> {
    shown: Shown,
    own: Stage<'a>,
    others: Vec<Stage<'a>>,
    found: Vec<(String, Place)>,
}

impl<'a> Trial<'a> {
    fn new(shown: Shown, places: &[Place], cx: &'a TestAppContext) -> Trial<'a> {
        let others = places.iter().map(|place| Stage::new(*place, shown, cx)).collect();
        Trial { shown, own: Stage::new(Place::Own, shown, cx), others, found: Vec::new() }
    }

    fn run(&mut self, what: &str, run: impl Fn(&Scene)) {
        let started = Instant::now();
        let here = self.own.run(&run);
        for index in 0..self.others.len() {
            let there = self.others[index].run(&run);
            if there != here {
                self.differs(what.into(), self.others[index].place);
                println!("{:?} {what} {:?}", self.shown, self.others[index].place);
                println!("    own   {}\n    there {}", short(&here), short(&there));
            }
        }
        println!("{:?} {what} {:?}", self.shown, started.elapsed());
    }

    fn menu(&mut self, what: &str, build: impl Fn(&mut Opened) -> Vec<Item>) {
        let rows = |stage: &mut Stage| {
            let mut rows = Vec::new();
            stage.run(|scene| rows = menu_rows(&scene.menu(&build)));
            rows
        };
        let here = rows(&mut self.own);
        let mut both = here.clone();
        for index in 0..self.others.len() {
            let there = rows(&mut self.others[index]);
            both.retain(|row| there.contains(row));
            for row in here.iter().filter(|row| !there.contains(row)) {
                self.differs(format!("{what} lacks {row}"), self.others[index].place);
            }
        }
        for row in both {
            self.run(&format!("{what}: {row}"), |scene| {
                let items = scene.menu(&build);
                let item = items.into_iter().find(|item| menu_rows(std::slice::from_ref(item)) == [row.clone()]);
                scene.act(|view, window, cx| match item {
                    Some(Item::Action { run, .. }) => run(view, window, cx),
                    Some(Item::Colors { run, .. }) => run(Some(crate::theme::ItemColor::Red), view, window, cx),
                    _ => {}
                });
            });
        }
    }

    fn differs(&mut self, what: String, place: Place) {
        self.found.push((what, place));
    }

    fn done(self, covers: impl Fn(&str) -> bool) {
        let known = |what: &str, place: Place| {
            KNOWN.iter().any(|(shown, name, places, _)| {
                let same = name.strip_prefix('*').map_or(*name == what, |end| what.ends_with(end));
                same && shown.contains(&self.shown) && places.contains(&place)
            })
        };
        let fresh: Vec<_> = self.found.iter().filter(|(what, place)| !known(what, *place)).collect();
        assert!(fresh.is_empty(), "these do something else on another computer than here: {fresh:#?}");
        let listed = KNOWN.iter().filter(|(shown, name, ..)| shown.contains(&self.shown) && covers(name));
        let gone: Vec<_> = listed
            .flat_map(|(_, name, places, _)| places.iter().map(move |place| (name.to_string(), *place)))
            .filter(|found| !self.found.contains(found))
            .collect();
        assert!(gone.is_empty(), "these do the same now, take them out of KNOWN: {gone:#?}");
    }
}

struct Opened<'a, 'b, 'c> {
    scene: &'a Scene,
    view: &'a mut WorkspaceView,
    window: &'a mut gpui::Window,
    cx: &'b mut gpui::Context<'c, WorkspaceView>,
}

impl Scene {
    fn menu(&self, build: impl Fn(&mut Opened) -> Vec<Item>) -> Vec<Item> {
        let mut items = Vec::new();
        self.act(|view, window, cx| items = build(&mut Opened { scene: self, view, window, cx }));
        items
    }
}

fn commands_of(shown: Shown, cx: &TestAppContext) {
    let mut trial = Trial::new(shown, &PLACES, cx);
    for command in offered() {
        trial.run(command.name, |scene| scene.press(command));
    }
    trial.done(|name| offered().any(|command| command.name == name));
}

fn short(steps: &[Effects]) -> String {
    let one = |(path, value): &(String, Value)| {
        let text = value.to_string();
        format!("{path}={}", text.chars().rev().take(260).collect::<Vec<_>>().into_iter().rev().collect::<String>())
    };
    let step = |step: &Effects| step.iter().map(one).collect::<Vec<_>>().join(" ");
    steps.iter().map(step).collect::<Vec<_>>().join(" | ")
}

#[gpui::test]
fn commands_of_a_workspace_do_the_same_in_its_window_elsewhere(cx: &mut TestAppContext) {
    let mut trial = Trial::new(Shown::Shell, &[Place::Hosted], cx);
    for name in OF_A_WORKSPACE {
        trial.run(name, |scene| scene.press(commands::find(name).unwrap()));
    }
    trial.done(|name| OF_A_WORKSPACE.contains(&name));
}

#[gpui::test]
fn commands_on_an_agent_do_the_same(cx: &mut TestAppContext) {
    commands_of(Shown::Agent, cx);
}

#[gpui::test]
fn commands_on_a_shell_do_the_same(cx: &mut TestAppContext) {
    commands_of(Shown::Shell, cx);
}

#[gpui::test]
fn commands_on_a_file_do_the_same(cx: &mut TestAppContext) {
    commands_of(Shown::File, cx);
}

#[gpui::test]
fn commands_on_a_project_do_the_same(cx: &mut TestAppContext) {
    commands_of(Shown::Project, cx);
}

#[gpui::test]
fn commands_on_a_panel_do_the_same(cx: &mut TestAppContext) {
    commands_of(Shown::Panel, cx);
}

type Build = Box<dyn Fn(&mut Opened) -> Vec<Item>>;

fn menus(shown: Shown) -> Vec<(&'static str, Build)> {
    match shown {
        Shown::Shell => vec![
            ("tab menu", Box::new(|open| crate::actions::tab_menu(open.view, &open.scene.tabs.0[1], open.cx))),
            (
                "terminal menu",
                Box::new(|open| crate::actions::terminal_menu(open.view, &open.scene.tabs.1[0], None, open.cx)),
            ),
        ],
        Shown::Project => vec![
            ("project menu", Box::new(|open| crate::actions::project_menu(open.view, &open.scene.project, open.cx))),
            ("file menu", file_menu("docs/plan.md", false)),
            ("folder menu", file_menu("docs", true)),
            ("root menu", file_menu("", true)),
            ("change menu", change_menu('M', "src/lib.rs")),
            ("new file menu", change_menu('U', "notes.txt")),
            ("commit menu", Box::new(commit_menu)),
            ("commit file menu", Box::new(commit_file_menu)),
        ],
        Shown::File => vec![
            (
                "file tab menu",
                Box::new(|open| {
                    let files = ["src/lib.rs".to_string()];
                    crate::file_view::tab_menu(open.view, &open.scene.project, &files, 0, open.cx)
                }),
            ),
            (
                "editor menu",
                Box::new(|open| {
                    let (_, editor) = crate::file_view::shown_editor(open.view, open.cx).unwrap();
                    crate::file_view::editor_menu(open.view, &editor, open.cx)
                }),
            ),
        ],
        Shown::Agent | Shown::Panel => Vec::new(),
    }
}

fn file_menu(path: &'static str, folder: bool) -> Build {
    Box::new(move |open| crate::files::file_menu(open.view, &open.scene.project, path, folder, open.cx))
}

fn edited(status: char, path: &str) -> Change {
    Change { path: path.into(), status, staged: false, added: 1, removed: 0 }
}

fn change_menu(status: char, path: &'static str) -> Build {
    Box::new(move |open| {
        let root = open.scene.project.clone();
        crate::changes::panel(open.view, &root, open.window, open.cx);
        let panel = open.view.panel.changes.clone().unwrap();
        crate::changes::change_menu(open.view, panel, &root, edited(status, path), open.cx)
    })
}

fn commit_menu(open: &mut Opened) -> Vec<Item> {
    let commit = Commit {
        hash: open.scene.head(),
        refs: vec![GitRef::Branch("main".into())],
        subject: "Plan the beds".into(),
        parents: Vec::new(),
        author: "Mira".into(),
        time: 0,
    };
    crate::commits::panel(open.view, &open.scene.project, open.window, open.cx);
    let panel = open.view.panel.commits.clone().unwrap();
    let control = Backend::of(&open.view.workspace, &open.scene.project, open.cx).controls(open.cx);
    crate::commits::commit_menu(&panel, &commit, control)
}

fn commit_file_menu(open: &mut Opened) -> Vec<Item> {
    let root = open.scene.project.clone();
    crate::commits::panel(open.view, &root, open.window, open.cx);
    let panel = open.view.panel.commits.clone().unwrap();
    let change = edited('A', "src/lib.rs");
    crate::commits::commit_file_menu(&panel, &root, &open.scene.head(), &change, open.view, open.cx)
}

fn menus_of(shown: Shown, names: &[&str], cx: &TestAppContext) {
    let mut trial = Trial::new(shown, &PLACES, cx);
    for (what, build) in menus(shown).into_iter().filter(|(what, _)| names.contains(what)) {
        trial.menu(what, build);
    }
    trial.done(|name| names.iter().any(|menu| name.starts_with(menu)));
}

#[gpui::test]
fn menus_of_tabs_do_the_same(cx: &mut TestAppContext) {
    menus_of(Shown::Shell, &["tab menu", "terminal menu"], cx);
}

#[gpui::test]
fn menus_of_files_do_the_same(cx: &mut TestAppContext) {
    menus_of(Shown::Project, &["project menu", "file menu", "folder menu", "root menu"], cx);
}

#[gpui::test]
fn menus_of_open_files_do_the_same(cx: &mut TestAppContext) {
    menus_of(Shown::File, &["file tab menu", "editor menu"], cx);
}

#[gpui::test]
fn menus_of_git_do_the_same(cx: &mut TestAppContext) {
    menus_of(Shown::Project, &["change menu", "new file menu", "commit menu", "commit file menu"], cx);
}

#[gpui::test]
fn a_tab_that_does_not_open_says_why(cx: &mut TestAppContext) {
    for place in PLACES {
        let scene = Scene::new(place, Shown::Project, Role::Both, cx);
        let path = scene.project.clone();
        scene.act(|view, _, cx| super::remote_actions::open_launcher(view, &path, "spade", cx));
        let told = scene.home().cx.pending_prompt();
        let why = "spade is not set up on that computer any more.";
        assert_eq!(told, Some(("The tab did not open".into(), why.into())), "{place:?}");
        scene.home().cx.simulate_prompt_answer("OK");
        scene.home().cx.update(|cx| scene.home().uplink.update(cx, |uplink, cx| uplink.stop(cx)));
        scene.act(|view, _, cx| super::remote_actions::open_launcher(view, &path, "hoe", cx));
        let (title, why) = scene.home().cx.pending_prompt().unwrap();
        assert!(title == "The tab did not open" && why.ends_with(" is offline."), "{place:?} {why}");
    }
}

#[gpui::test]
fn two_workspaces_of_one_name_stay_apart(cx: &mut TestAppContext) {
    let all = connected(&["home", "shed"], Role::Both, cx);
    let (home, shed) = (&all[0], &all[1]);
    let folder = |name: &str| {
        let folder = shed.folder.with_file_name(name);
        std::fs::create_dir_all(&folder).unwrap();
        real(&folder)
    };
    let paths = [shed.folder.clone(), folder("fence"), folder("pond")];
    let ids = shed.change(|store, cx| {
        let more = [store::Workspace::new("Garden of shed"), store::Workspace::new("Garden of shed (2)")];
        store.workspaces.extend(more);
        let ids: Vec<String> = store.workspaces.iter().map(|state| state.id.clone()).collect();
        for (id, path) in ids.iter().zip(&paths) {
            store.add_project(id, path.clone(), cx);
        }
        ids
    });
    ids.iter().for_each(|id| _ = shed.cx.update(|cx| crate::window::open(id, cx)).unwrap());
    settle(&all);
    let names = ["Garden of shed", "Garden of shed (3)", "Garden of shed (2)"];
    let windows = names
        .map(|name| home.cx.update(|cx| home.uplink.update(cx, |uplink, cx| uplink.open_remote(shed.key, name, cx))));
    let shown = |index: usize| {
        home.store(|store, _| {
            let state = store.workspace(&windows[index]).unwrap();
            let paths: Vec<_> = state.projects.iter().map(|project| place::raw(&project.path)).collect();
            (state.name.clone(), paths)
        })
    };
    let raw = |path: &PathBuf| path.to_string_lossy().into_owned();
    for index in 0..3 {
        assert_eq!(shown(index), (names[index].to_string(), vec![raw(&paths[index])]));
    }
    let ask = |request: Request| {
        let asked = home.cx.update(|cx| home.uplink.update(cx, |uplink, _| uplink.ask(shed.key, request)));
        assert_eq!(home.answer(home.cx.foreground_executor().spawn(asked)).unwrap(), Response::Done);
        settle(&all);
    };
    ask(Request::MuteWorkspace { workspace: names[1].into(), muted: true });
    ask(Request::RenameWorkspace { workspace: names[1].into(), name: "Orchard".into() });
    let there = shed.store(|store, _| {
        store.workspaces.iter().map(|state| (state.name.clone(), state.notifications)).collect::<Vec<_>>()
    });
    let kept = |name: &str| (name.to_string(), None);
    assert_eq!(there, [kept(names[0]), ("Orchard".into(), Some(false)), kept(names[2])]);
    assert_eq!(shown(1), ("Orchard".into(), vec![raw(&paths[1])]));
}

#[gpui::test]
fn a_program_elsewhere_copies_only_in_the_tab_in_use(cx: &mut TestAppContext) {
    for place in [Place::Own, Place::Away, Place::Hosted, Place::Third] {
        let scene = Scene::new(place, Shown::Agent, Role::Both, cx);
        let (home, owner) = (scene.home(), scene.owner());
        let own = place == Place::Own;
        let tabs: Vec<_> = scene.tabs.0.iter().chain(&scene.tabs.1).map(|tab| super::plain_id(tab)).collect();
        let copies = |tab: usize, wanted: bool, when: &str| {
            home.cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("seeds".into())));
            let session = owner.store(|store, _| store.session(tabs[tab]).unwrap().clone());
            owner.cx.update(|cx| session.update(cx, |session, _| session.terminal.write(b"\x1b]52;c;cmFrZQ==\x07")));
            let copied = || home.cx.read_from_clipboard().and_then(|item| item.text()).as_deref() == Some("rake");
            if wanted {
                return until(&scene.all, &format!("copy {place:?} {when}"), || copied().then_some(()));
            }
            settle(&scene.all);
            std::thread::sleep(Duration::from_millis(50));
            settle(&scene.all);
            assert!(!copied(), "{place:?} {when}");
        };
        let focus = |tab: usize| {
            let id = scene.tabs.0.iter().chain(&scene.tabs.1).nth(tab).unwrap().clone();
            let session = home.store(|store, _| store.session(&id).unwrap().clone());
            scene.act(|_, window, cx| session.update(cx, |session, cx| session.focus_view(window, cx)));
        };
        let front = |workspace: &str| {
            for _ in 0..2 {
                home.cx.update(|cx| crate::window::open(workspace, cx)).unwrap();
                settle(&scene.all);
            }
        };
        front(&scene.workspace);
        focus(0);
        copies(0, true, "in use");
        copies(1, own, "in the background");
        copies(2, own, "in the panel");
        scene.show(Shown::File);
        copies(0, own, "under a file");
        focus(2);
        copies(2, true, "in the panel in use");
        scene.show(Shown::Agent);
        focus(0);
        let id = &scene.tabs.0[0];
        let session = home.store(|store, _| store.session(id).unwrap().clone());
        home.cx.update(|cx| session.update(cx, |session, _| session.chat.shown = true));
        focus(0);
        copies(0, true, "as a chat");
        if scene.workspace != home.garden() {
            front(&home.garden());
            copies(0, false, "behind another window");
            front(&scene.workspace);
            copies(0, true, "in front again");
        }
        home.cx.update(|cx| scene.window.update(cx, |_, window, _| window.remove_window())).unwrap();
        settle(&scene.all);
        copies(0, own, "without a window");
    }
}

fn on_the_owner(steps: &[Effects]) -> bool {
    let there = |path: &String| ["/there", "/files", "/git"].iter().any(|start| path.starts_with(start));
    steps.iter().flatten().any(|(path, _)| there(path))
}

fn offered() -> impl Iterator<Item = &'static commands::Command> {
    let left = |name: &str| OWN.contains(&name) || OF_A_WORKSPACE.contains(&name);
    commands::COMMANDS.iter().filter(move |command| !left(command.name))
}

#[gpui::test]
fn a_computer_that_only_watches_changes_nothing(cx: &mut TestAppContext) {
    let mut found = Vec::new();
    for (place, shown) in PLACES.into_iter().flat_map(|place| [(place, Shown::Agent), (place, Shown::File)]) {
        let mut stage = Stage { role: Role::Watcher, ..Stage::new(place, shown, cx) };
        for command in offered() {
            let steps = stage.run(|scene| scene.press(command));
            if on_the_owner(&steps) {
                found.push(format!("{shown:?} {} {place:?} {}", command.name, short(&steps)));
            }
        }
    }
    assert_eq!(found, Vec::<String>::new());
}

#[gpui::test]
fn a_computer_that_is_off_gets_no_silent_command(cx: &mut TestAppContext) {
    let mut found = Vec::new();
    for shown in [Shown::Agent, Shown::File] {
        let mut own = Stage::new(Place::Own, shown, cx);
        let changing: Vec<_> =
            offered().filter(|command| on_the_owner(&own.run(|scene| scene.press(command)))).collect();
        for place in PLACES {
            let mut stage = Stage { off: true, ..Stage::new(place, shown, cx) };
            for command in &changing {
                let steps = stage.run(|scene| scene.press(command));
                if steps.iter().all(Vec::is_empty) {
                    found.push(format!("{shown:?} {} {place:?}", command.name));
                }
            }
        }
    }
    assert_eq!(found, Vec::<String>::new());
}

#[gpui::test]
fn every_question_about_a_project_gets_the_same_answer(cx: &mut TestAppContext) {
    let ask = |place: Place| {
        let scene = Scene::new(place, Shown::Project, Role::Both, cx);
        let (path, hash) = ("src/lib.rs".to_string(), scene.head());
        let queries = vec![
            Query::List { expanded: vec!["src".into()], files: Default::default() },
            Query::Decorations,
            Query::Status,
            Query::Log { limit: 5 },
            Query::CommitChanges { hash: hash.clone() },
            Query::CommitDetails { hash: hash.clone() },
            Query::Files,
            Query::Branches { limit: 5 },
            Query::Search {
                request: crate::search::Request { text: "dig".into(), max_file_mb: 1, ..Default::default() },
            },
            Query::Load { path: path.clone(), commit: None },
            Query::Colors { path: path.clone(), commit: Some(hash), diff: true },
            Query::Resolve {
                path,
                text: "pub fn dig() {}\npub fn water() { dig() }\n".into(),
                offset: 36,
                language: None,
            },
            Query::Paths { texts: vec!["docs/plan.md".into()], cwd: String::new() },
        ];
        let samples: Vec<Value> = queries.iter().map(|query| serde_json::to_value(query).unwrap()).collect();
        super::paired::every("Query", "query", &samples);
        let home = scene.home();
        let answers: Vec<(String, Value)> = queries
            .into_iter()
            .map(|query| {
                let name = format!("{query:?}");
                let asked =
                    home.cx.update(|cx| Backend::of(&scene.workspace, &scene.project, cx).answered::<Value>(query, cx));
                let answer = home.answer(asked);
                (name, scene.tidy(json!(answer)))
            })
            .collect();
        answers
    };
    let here = ask(Place::Own);
    for place in PLACES {
        for (one, other) in here.iter().zip(ask(place)) {
            assert_eq!(*one, other, "{place:?}");
        }
    }
}

const SAID: [&str; 11] = [
    "agents {there}",
    "projects {there}",
    "tabs {there}",
    "screen {agent}",
    "read {agent}",
    "send {agent} water",
    "keys {agent} y enter",
    "new hoe -p {project}",
    "new rake -p {project} water",
    "land {agent}",
    "close {agent}",
];
const NOT_ABOUT_A_TAB: [&str; 10] =
    ["computers", "copy", "help", "idea", "move", "note", "notes", "open", "review", "run"];

#[gpui::test]
fn nucli_does_the_same_on_another_computer(cx: &mut TestAppContext) {
    let listed = [crate::control::HELP, crate::control::computers::HELP].join("\n");
    for line in listed.lines().filter_map(|line| line.strip_prefix("  nucli ")) {
        let name = line.split([' ', '|']).next().unwrap();
        let known = SAID.iter().any(|said| said.split(' ').next() == Some(name)) || NOT_ABOUT_A_TAB.contains(&name);
        assert!(known, "nucli {name} has no sample");
    }
    let mut own = Stage::new(Place::Own, Shown::Shell, cx);
    let mut away = Stage::new(Place::Away, Shown::Shell, cx);
    let mut found = Vec::new();
    for said in SAID {
        let ask = |stage: &mut Stage| {
            let mut answer = Err(String::new());
            let place = stage.place;
            let steps = stage.run(|scene| {
                let (there, project) = if place == Place::Own { ("", "beds") } else { ("shed", "shed/beds") };
                let agent = super::plain_id(&scene.tabs.0[0]);
                let text = said.replace("{there}", there).replace("{project}", project).replace("{agent}", agent);
                let words = text.split_whitespace().map(String::from).collect();
                let asked = scene.home().cx.update(|cx| crate::control::user(&scene.workspace, words, cx));
                answer = scene.home().answer(asked).map(|text| scene.plain(&text)).map_err(|text| scene.plain(&text));
                settle(&scene.all);
            });
            (answer, steps)
        };
        let (here, there) = (ask(&mut own), ask(&mut away));
        println!("{said}\n    own   {:?} {}\n    there {:?} {}", here.0, short(&here.1), there.0, short(&there.1));
        let refused = here.0.is_err() && there.0.is_err() && here.1 == there.1;
        if here != there && !refused {
            found.push(said);
        }
    }
    assert_eq!(found, Vec::<&str>::new());
}

#[gpui::test]
fn the_board_does_the_same_in_the_window_of_another_computer(cx: &mut TestAppContext) {
    let deeds = |scene: &Scene| {
        let (idea, tab) = ("fence".to_string(), scene.tabs.0[0].clone());
        let project = scene.project.to_string_lossy().into_owned();
        let (title, status) = ("Dig holes".to_string(), Status::Todo);
        vec![
            Deed::Add { card: idea.clone(), title, status },
            Deed::Move { idea: idea.clone(), status: Status::Working },
            Deed::Remove { idea: idea.clone() },
            Deed::Card { idea: idea.clone(), shown: false },
            Deed::Assign { idea: idea.clone(), tab: tab.clone(), note: None },
            Deed::Start { idea, project, profile: "rake".into(), instructions: "water".into() },
            Deed::Send { tab: tab.clone(), text: "water".into() },
            Deed::Close { tab: tab.clone() },
            Deed::Land { tab },
        ]
    };
    let mut stages = [Place::Own, Place::Hosted].map(|place| Stage::new(place, Shown::Shell, cx));
    let mut count = 1;
    let mut index = 0;
    while index < count {
        let [here, there] = stages.each_mut().map(|stage| {
            stage.run(|scene| {
                let words = ["idea", "add", "fence", "Fix the fence"].map(String::from).to_vec();
                let (owner, garden) = (scene.owner(), scene.owner().garden());
                let asked = owner.cx.update(|cx| crate::control::user(&garden, words, cx));
                owner.answer(asked).unwrap();
                settle(&scene.all);
                let deeds = deeds(scene);
                let samples: Vec<Value> = deeds.iter().map(|deed| serde_json::to_value(deed).unwrap()).collect();
                super::paired::every("Deed", "do", &samples);
                count = deeds.len();
                let deed = deeds[index].clone();
                let done = Rc::new(Cell::new(false));
                let told = done.clone();
                scene.act(|view, _, cx| {
                    crate::nucleus_actions::run(&view.workspace.clone(), deed, cx, move |_| told.set(true))
                });
                let home = &scene.home().cx;
                until(&scene.all, "answer", || (done.get() || home.pending_prompt().is_some()).then_some(()));
                settle(&scene.all);
            })
        });
        println!("deed {index}\n    own   {}\n    there {}", short(&here), short(&there));
        assert_eq!(here, there, "deed {index}");
        index += 1;
    }
}
