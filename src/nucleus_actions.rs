use gpui::{App, AppContext, Context, Task, Window};

use crate::control::short;
use crate::ideas::{Idea, Pick, Status};
use crate::menu;
use crate::palette::{self, Item, Palette};
use crate::session::Activity;
use crate::store::{self, Workspace};
use crate::uplink::protocol::{Deed, NotePick, NucleusAction};
use crate::window::WorkspaceView;
use crate::{icons, nucleus};

fn about(title: &str, idea: &str) -> String {
    format!("\"{title}\" (idea {idea})")
}

pub fn added(title: &str, idea: &str, status: Status) -> String {
    format!("[nucli] the user added {} under {}.", about(title, idea), status.title())
}

pub fn moved(title: &str, idea: &str, status: Status) -> String {
    format!("[nucli] the user moved {} to {}.", about(title, idea), status.title())
}

pub fn removed(title: &str, idea: &str) -> String {
    format!("[nucli] the user removed {}.", about(title, idea))
}

pub fn started(title: &str, idea: &str, reply: &str) -> String {
    format!("[nucli] the user started an agent for {}: {reply}", about(title, idea))
}

pub fn sent(tab: &str, title: &str, text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    let line = match line.char_indices().nth(160) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    };
    format!("[nucli] the user sent tab {} ({title}): {line}", short(tab))
}

pub fn closed(tab: &str, title: &str, reply: &str) -> String {
    format!("[nucli] the user closed tab {} ({title}): {reply}", short(tab))
}

pub fn landed(tab: &str, title: &str, reply: &str) -> String {
    format!("[nucli] the user landed tab {} ({title}): {reply}", short(tab))
}

pub fn assigned(idea: &str, tab: &str, title: &str) -> String {
    format!("[nucli] the user assigned the idea {idea} to tab {} ({title}).", short(tab))
}

pub fn started_id(reply: &str) -> Option<&str> {
    reply.strip_prefix("Started ")?.split_whitespace().next()
}

pub(crate) fn run(workspace: &str, deed: Deed, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    let done = match crate::uplink::remote_actions::host(workspace, cx) {
        Some(_) => crate::uplink::remote_actions::board(workspace, deed, cx),
        None => perform(workspace, deed, cx),
    };
    let workspace = workspace.to_string();
    cx.spawn(async move |cx| {
        let done = done.await;
        cx.update(|cx| match done {
            Ok(()) => then(cx),
            Err(error) => crate::actions::alert(&workspace, "Not done", error, cx),
        })
    })
    .detach();
}

pub(crate) fn perform(workspace: &str, deed: Deed, cx: &mut App) -> Task<Result<(), String>> {
    if let Deed::Card { idea, shown } = &deed {
        store::store(cx).update(cx, |store, cx| store.set_card(workspace, idea, *shown, cx));
        return Task::ready(Ok(()));
    }
    let known = |idea: &str| {
        let state = store::store(cx).read(cx).workspace(workspace).ok_or("The workspace is closed.")?;
        find(state, idea).ok_or("The idea is gone.".to_string())
    };
    let planned = match &deed {
        Deed::Add { card, title, status } => {
            let ideas = store::store(cx).read(cx).workspace(workspace).map(|state| &state.nucleus.ideas);
            let id = crate::ideas::fresh_id(ideas.map_or(&[], |ideas| ideas.as_slice()), title);
            let args = strings(&["idea", "add", &id, title, "--parent", card, "--status", status.name()]);
            Ok((args, title.clone(), id))
        }
        Deed::Move { idea, status } => known(idea)
            .map(|found| (strings(&["idea", "move", idea, status.name()]), found.title().to_string(), idea.clone())),
        Deed::Remove { idea } => {
            known(idea).map(|found| (strings(&["idea", "remove", idea]), found.title().to_string(), idea.clone()))
        }
        Deed::Assign { idea, tab, note } => {
            let mut args = strings(&["idea", "assign", idea, tab]);
            args.extend(note.clone());
            Ok((args, title_of(tab, cx), idea.clone()))
        }
        Deed::Start { idea, project, profile, instructions } => known(idea).map(|found| {
            let parts = [found.title(), found.text.as_str(), instructions.as_str()];
            let prompt = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
            let args = strings(&["new", profile, "-p", project, "--idea", idea, &prompt]);
            (args, found.title().to_string(), idea.clone())
        }),
        Deed::Send { tab, text } => Ok((strings(&["send", tab, text]), title_of(tab, cx), tab.clone())),
        Deed::Close { tab } => Ok((strings(&["close", tab]), title_of(tab, cx), tab.clone())),
        Deed::Land { tab } => Ok((strings(&["land", tab]), title_of(tab, cx), tab.clone())),
        Deed::Card { .. } | Deed::Unknown => Err("Unsupported action.".to_string()),
    };
    let (args, title, id) = match planned {
        Ok(planned) => planned,
        Err(error) => return Task::ready(Err(error)),
    };
    let task = crate::control::user(workspace, args, cx);
    let workspace = workspace.to_string();
    cx.spawn(async move |cx| {
        let reply = task.await?;
        cx.update(|cx| {
            let line = match &deed {
                Deed::Add { status, .. } => added(&title, &id, *status),
                Deed::Move { status, .. } => moved(&title, &id, *status),
                Deed::Remove { .. } => removed(&title, &id),
                Deed::Assign { tab, .. } => assigned(&id, tab, &title),
                Deed::Start { .. } => {
                    supervise(&workspace, &reply, cx);
                    started(&title, &id, &reply)
                }
                Deed::Send { text, .. } => sent(&id, &title, text),
                Deed::Close { .. } => closed(&id, &title, &reply),
                Deed::Land { .. } => landed(&id, &title, &reply),
                Deed::Card { .. } | Deed::Unknown => return,
            };
            store::store(cx).update(cx, |store, cx| store.tell_nucleus(&workspace, line, cx));
        });
        Ok(())
    })
}

fn supervise(workspace: &str, reply: &str, cx: &mut App) {
    let Some(short) = started_id(reply) else { return };
    let store = store::store(cx).read(cx);
    let started = store
        .workspace(workspace)
        .into_iter()
        .flat_map(|state| state.all_projects().flat_map(|project| project.tabs.iter()))
        .find(|tab| tab.starts_with(short))
        .and_then(|tab| store.session(tab))
        .cloned();
    if let Some(started) = started {
        started.update(cx, |session, _| session.supervised = true);
    }
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

fn find(state: &Workspace, idea: &str) -> Option<Idea> {
    state.nucleus.ideas.iter().find(|known| known.id == idea).cloned()
}

pub fn add_item(workspace: &str, card: &str, title: String, status: Status, cx: &mut App) {
    let title = title.trim().to_string();
    if !title.is_empty() {
        run(workspace, Deed::Add { card: card.into(), title, status }, cx, |_| {});
    }
}

pub(crate) fn move_item(workspace: &str, idea: &Idea, status: Status, cx: &mut App) {
    run(workspace, Deed::Move { idea: idea.id.clone(), status }, cx, |_| {});
}

fn remove_item(workspace: &str, idea: &Idea, cx: &mut App) {
    run(workspace, Deed::Remove { idea: idea.id.clone() }, cx, |_| {});
}

fn removal_prompt(removal: &crate::ideas::Removal) -> (String, String) {
    let detail = match removal.children {
        0 => "This cannot be undone.".to_string(),
        1 => "1 child task goes with it. This cannot be undone.".to_string(),
        count => format!("{count} child tasks go with it. This cannot be undone."),
    };
    (format!("Remove {}?", removal.title), detail)
}

fn confirm_remove(view: &mut WorkspaceView, idea: Idea, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let Some(removal) = crate::ideas::removal(&state.nucleus.ideas, &idea.id) else { return };
    let (title, detail) = removal_prompt(&removal);
    let theme = view.theme(cx);
    let workspace = view.workspace.clone();
    let remove =
        Item::new("Remove", move |_, _, cx| remove_item(&workspace, &idea, cx)).glyph(icons::TRASH, Some(theme.red));
    let cancel = Item::new("Cancel", |_, _, _| {}).glyph(icons::CLOSE, None);
    let palette = cx.new(|cx| Palette::new(&title, &detail, vec![remove, cancel], 1, cx));
    view.show_palette(palette, window, cx);
}

pub fn show_card(view: &mut WorkspaceView, idea: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    run(&workspace, Deed::Card { idea: idea.into(), shown: true }, cx, |_| {});
    nucleus::go_to_chat(view, window, cx);
    let name = view
        .state(cx)
        .and_then(|state| find(state, idea))
        .and_then(|idea| idea.note)
        .unwrap_or_else(|| crate::ideas::PLAN.into());
    crate::nucleus_view::flash(view, name, cx);
}

pub fn open_card(
    view: &mut WorkspaceView,
    idea: &str,
    fallback: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let own = view.state(cx).and_then(|state| {
        find(state, idea).map(|found| (crate::ideas::card_shown(&state.nucleus.notes, &found), found.note))
    });
    match own {
        Some((false, Some(_))) if !nucleus::watch_only(view, cx) => show_card(view, idea, window, cx),
        Some((_, Some(name))) => {
            nucleus::go_to_chat(view, window, cx);
            crate::nucleus_view::flash(view, name, cx);
        }
        _ => {
            nucleus::go_to_chat(view, window, cx);
            crate::nucleus_view::flash(view, fallback.to_string(), cx);
        }
    }
}

fn hide_card(workspace: &str, idea: &str, cx: &mut App) {
    run(workspace, Deed::Card { idea: idea.into(), shown: false }, cx, |_| {});
}

pub fn prompt_item(
    view: &mut WorkspaceView,
    card: String,
    status: Status,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let title = format!("new item under {}", status.title());
    crate::actions::prompt(view, &title, "", window, cx, move |text, view, _, cx| {
        add_item(&view.workspace, &card, text, status, cx)
    });
}

pub fn pick(view: &mut WorkspaceView, idea: &str, choice: Pick, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let Some(found) = find(state, idea) else { return };
    if state.host.is_some() {
        let Some(note) = crate::ideas::card(&state.nucleus.ideas, &found).map(String::from) else {
            let detail = "It has no card on the other computer. Change it there.";
            return crate::actions::alert(&view.workspace, "Not done", detail.into(), cx);
        };
        let pick = match choice {
            Pick::Check => NotePick::Check,
            Pick::Withdraw => NotePick::Withdraw,
            Pick::Close => NotePick::Close,
            Pick::Reopen => NotePick::Reopen,
        };
        let action = NucleusAction::Pick { note, item: found.title().to_string(), pick };
        crate::uplink::remote_actions::nucleus_action(&view.workspace, action, cx);
        return;
    }
    pick_idea_in(&view.workspace, idea, choice, cx);
}

pub fn pick_idea_in(workspace: &str, idea: &str, choice: Pick, cx: &mut App) {
    let verify = crate::settings::of(cx, workspace).nucleus.on(crate::settings::Feature::VerifyChecks);
    let heard = store::store(cx).read(cx).workspace(workspace).and_then(|state| state.nucleus.tab.clone()).is_some();
    let told = crate::ideas::change(workspace, cx, |nucleus| {
        let found = nucleus.ideas.iter_mut().find(|known| known.id == idea).ok_or("The idea is gone.")?;
        Ok(crate::ideas::pick(found, choice, verify && heard))
    });
    match told {
        Ok(line) => _ = store::store(cx).update(cx, |store, cx| store.tell_nucleus(workspace, line, cx)),
        Err(error) => crate::actions::alert(workspace, "Not done", error, cx),
    }
}

fn title_of(tab: &str, cx: &App) -> String {
    store::store(cx).read(cx).session(tab).map(|session| session.read(cx).display_title()).unwrap_or_default()
}

fn send(workspace: &str, tab: &str, text: String, cx: &mut App) {
    send_then(workspace, tab, text, cx, |_| {});
}

pub(crate) fn send_then(workspace: &str, tab: &str, text: String, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    if !text.trim().is_empty() {
        run(workspace, Deed::Send { tab: tab.into(), text }, cx, then);
    }
}

pub(crate) fn message_agent(view: &mut WorkspaceView, tab: &str, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let title = format!("message {}", title_of(tab, cx));
    let tab = tab.to_owned();
    crate::actions::prompt(view, &title, "", window, cx, move |text, view, _, cx| {
        if !crate::uplink::remote_actions::older_board(&view.workspace, cx) {
            send(&view.workspace, &tab, text, cx);
        } else if !text.is_empty()
            && let Some(entity) = view.store(cx).session(&tab).cloned()
        {
            entity.update(cx, |session, cx| {
                if crate::answer::can_answer(session)
                    && session.activity != Activity::Waiting
                    && session.asked(&session.terminal.screen_lines()).is_none()
                {
                    session.say(&text, cx);
                }
            });
        }
    });
}

fn close(workspace: &str, tab: &str, cx: &mut App) {
    run(workspace, Deed::Close { tab: tab.into() }, cx, |_| {});
}

fn land(workspace: &str, tab: &str, cx: &mut App) {
    land_then(workspace, tab, cx, |_| {});
}

pub(crate) fn land_then(workspace: &str, tab: &str, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    run(workspace, Deed::Land { tab: tab.into() }, cx, then);
}

fn assign(workspace: &str, tab: &str, idea: String, note: Option<String>, cx: &mut App) {
    let idea = idea.trim().to_string();
    if !idea.is_empty() {
        run(workspace, Deed::Assign { idea, tab: tab.into(), note }, cx, |_| {});
    }
}

fn start(workspace: &str, idea: &Idea, project: String, profile: String, cx: &mut App) {
    start_with_prompt(workspace, idea, project, profile, "", cx);
}

pub(crate) fn start_with_prompt(
    workspace: &str,
    idea: &Idea,
    project: String,
    profile: String,
    instructions: &str,
    cx: &mut App,
) {
    let (idea, instructions) = (idea.id.clone(), instructions.to_string());
    run(workspace, Deed::Start { idea, project, profile, instructions }, cx, |_| {});
}

pub(crate) struct Starter {
    pub name: String,
    pub agent: String,
    pub default: bool,
}

pub(crate) fn starters(workspace: &str, cx: &App) -> Vec<Starter> {
    if crate::uplink::remote_actions::host(workspace, cx).is_some() {
        let there = crate::uplink::remote_actions::nucleus_agents(workspace, cx).into_iter();
        return there.map(|(name, _)| Starter { agent: name.clone(), name, default: false }).collect();
    }
    let default = nucleus::agents_of(workspace, cx).and_then(|agents| agents.default);
    let mut starters: Vec<Starter> = nucleus::offered(workspace, cx)
        .into_iter()
        .map(|profile| Starter {
            agent: format!("id:{}", profile.id),
            default: Some(&profile.id) == default.as_ref(),
            name: profile.name,
        })
        .collect();
    starters.sort_by_key(|starter| !starter.default);
    starters
}

fn start_title(idea: &str) -> String {
    format!("start an agent for {idea}")
}

pub(crate) fn start_palette(
    idea: &str,
    placeholder: &str,
    items: Vec<palette::Item>,
    cx: &mut Context<Palette>,
) -> Palette {
    let mut palette = Palette::new(&start_title(idea), placeholder, items, 0, cx);
    palette.choices = palette::Choices::Confirm;
    palette.confirm_label = "Start agent".into();
    palette
}

fn pick_start(view: &mut WorkspaceView, idea: Idea, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let theme = view.theme(cx);
    let items: Vec<palette::Item> = state
        .all_projects()
        .filter(|project| !project.is_scratch())
        .map(|project| {
            let (path, idea) = (project.path.to_string_lossy().to_string(), idea.clone());
            palette::Item::new(project.display_name(), move |view, window, cx| {
                pick_profile(view, idea.clone(), path.clone(), window, cx)
            })
            .glyph(icons::FOLDER, Some(theme.accent))
            .detail(crate::paths::display(&project.path))
            .place(crate::uplink::mark::of_project(state, project, cx))
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new(&start_title(idea.title()), "in which project?", items, 0, cx));
    view.show_palette(palette, window, cx);
}

fn pick_profile(
    view: &mut WorkspaceView,
    idea: Idea,
    project: String,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let items: Vec<palette::Item> = starters(&view.workspace, cx)
        .into_iter()
        .map(|starter| {
            let (idea, project, agent) = (idea.clone(), project.clone(), starter.agent);
            palette::Item::new(starter.name, move |view, _, cx| {
                start(&view.workspace, &idea, project.clone(), agent.clone(), cx)
            })
            .glyph(icons::AGENT, None)
            .detail(if starter.default { "default" } else { "" })
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let palette = cx.new(|cx| start_palette(idea.title(), "which agent?", items, cx));
    view.show_palette(palette, window, cx);
}

fn pick_idea(
    view: &mut WorkspaceView,
    tab: String,
    note: Option<String>,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let ideas: Vec<String> = store::store(cx)
        .read(cx)
        .workspace(&view.workspace)
        .map(|state| state.nucleus.ideas.iter().map(|idea| idea.id.clone()).collect())
        .unwrap_or_default();
    let fresh = (tab.clone(), note.clone());
    let mut items: Vec<palette::Item> = ideas
        .into_iter()
        .map(|idea| {
            let (tab, note) = (tab.clone(), note.clone());
            palette::Item::new(idea.clone(), move |view, _, cx| {
                assign(&view.workspace, &tab, idea.clone(), note.clone(), cx)
            })
        })
        .collect();
    items.push(
        palette::Item::new("New Idea…", move |view, window, cx| {
            let (tab, note) = fresh.clone();
            crate::actions::prompt(view, "new idea id", "", window, cx, move |text, view, _, cx| {
                assign(&view.workspace, &tab, text, note.clone(), cx)
            });
        })
        .glyph(icons::ADD, None),
    );
    let palette = cx.new(|cx| Palette::new("assign an idea", "which idea?", items, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn session_menu(view: &WorkspaceView, tab: &str, show: bool, cx: &App) -> Vec<menu::Item> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    agent_menu(state, tab, None, show, cx)
}

pub fn agent_menu(state: &Workspace, tab: &str, note: Option<&str>, show: bool, cx: &App) -> Vec<menu::Item> {
    let Some(session) = store::store(cx).read(cx).session(tab).map(|session| session.read(cx)) else {
        return Vec::new();
    };
    let lands = session.own_branch().is_some() && session.activity != Activity::Working;
    let mut items = Vec::new();
    let id = tab.to_string();
    if show {
        let watch = id.clone();
        items.push(menu::action("Show Agent", move |view, window, cx| {
            nucleus::show(view, window, cx);
            nucleus::watch(view, Some(watch.clone()), window, cx)
        }));
        let open = id.clone();
        items.push(menu::action("Open in Tabs", move |view, window, cx| {
            nucleus::show_direct(view, window, cx);
            view.select_tab(&open, window, cx)
        }));
    }
    items.push(menu::copy("Copy Tab ID", crate::uplink::plain_id(tab)));
    let watches = state.host.is_some() && !crate::uplink::remote_actions::control(&state.id, cx);
    if watches || (session.kind != crate::session::Kind::Agent && session.running_agent.is_none()) {
        return items;
    }
    let message = id.clone();
    items.push(menu::action("Message Agent…", move |view, window, cx| {
        message_agent(view, &message, window, cx);
    }));
    let (idea, note) = (id.clone(), note.map(String::from));
    items.push(menu::action("Assign Idea…", move |view, window, cx| {
        pick_idea(view, idea.clone(), note.clone(), window, cx)
    }));
    if lands {
        let land_tab = id.clone();
        items.push(menu::action("Land Branch", move |view, _, cx| land(&view.workspace, &land_tab, cx)));
    }
    items.push(menu::action("Close Agent", move |view, _, cx| close(&view.workspace, &id, cx)));
    items
}

pub fn picks(open: bool, pending: bool) -> Vec<(Pick, &'static str)> {
    match (open, pending) {
        (true, true) => vec![(Pick::Withdraw, "Take Check Back")],
        (true, false) => vec![(Pick::Check, "Check"), (Pick::Close, "Close as Not Needed")],
        (false, _) => vec![(Pick::Reopen, "Reopen")],
    }
}

pub fn idea_menu(view: &WorkspaceView, idea: &str, cx: &App) -> Vec<menu::Item> {
    let Some(state) = view.state(cx) else { return Vec::new() };
    let Some(idea) = find(state, idea) else { return Vec::new() };
    let mut items = Vec::new();
    let local = !nucleus::watch_only(view, cx);
    let open = idea.status.open();
    let shown = crate::ideas::card_shown(&state.nucleus.notes, &idea);
    if shown && let Some(name) = idea.note.clone() {
        items.push(menu::action("Open Card", move |view, window, cx| {
            nucleus::go_to_chat(view, window, cx);
            crate::nucleus_view::flash(view, name.clone(), cx)
        }));
    }
    if local {
        let id = idea.id.clone();
        match shown {
            true => items.push(menu::action("Hide Card", move |view, _, cx| hide_card(&view.workspace, &id, cx))),
            false => items.push(menu::action("Show Card", move |view, window, cx| show_card(view, &id, window, cx))),
        }
    }
    match idea.tab.as_ref().filter(|tab| store::store(cx).read(cx).session(tab).is_some()) {
        Some(tab) => items.extend(agent_menu(state, tab, None, true, cx)),
        None if local && open => {
            let start = idea.clone();
            items.push(menu::action("Start Agent…", move |view, window, cx| {
                pick_start(view, start.clone(), window, cx)
            }));
        }
        None => {}
    }
    if !items.is_empty() {
        items.push(menu::Item::Separator);
    }
    for (choice, label) in picks(open, idea.checking()).into_iter().filter(|_| local) {
        let id = idea.id.clone();
        items.push(menu::action(label, move |view, _, cx| pick(view, &id, choice, cx)));
    }
    if local && open {
        for status in Status::GROUPS.into_iter().filter(|status| *status != idea.status && *status != Status::Done) {
            let moving = idea.clone();
            items.push(menu::action(format!("Move to {}", status.title()), move |view, _, cx| {
                move_item(&view.workspace, &moving, status, cx)
            }));
        }
    }
    if local {
        let gone = idea.clone();
        items.push(menu::action("Remove Item…", move |view, window, cx| {
            confirm_remove(view, gone.clone(), window, cx)
        }));
    }
    if !matches!(items.last(), None | Some(menu::Item::Separator)) {
        items.push(menu::Item::Separator);
    }
    items.push(menu::copy("Copy Text", idea.title()));
    items
}

fn as_palette(
    title: &str,
    items: Vec<menu::Item>,
    window: &mut Window,
    view: &mut WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) {
    let rows: Vec<palette::Item> = items
        .into_iter()
        .filter_map(|item| match item {
            menu::Item::Action { label, run, .. } => {
                Some(palette::Item::new(label, move |view, window, cx| run(view, window, cx)))
            }
            _ => None,
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new(title, "what to do?", rows, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn item_actions(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let theme = view.theme(cx);
    let ideas = &state.nucleus.ideas;
    let rows: Vec<palette::Item> = ideas
        .iter()
        .filter(|idea| idea.id != crate::ideas::PLAN)
        .map(|idea| {
            let (glyph, color) = if idea.status.open() { ("○", theme.muted) } else { ("✓", theme.green) };
            let (id, text) = (idea.id.clone(), idea.title().to_string());
            let parent = idea.parent.as_ref().and_then(|parent| ideas.iter().find(|known| known.id == *parent));
            palette::Item::new(text.clone(), move |view, window, cx| {
                let items = idea_menu(view, &id, cx);
                as_palette(&text, items, window, view, cx);
            })
            .glyph(glyph, Some(color))
            .detail(parent.map(|parent| parent.title().to_string()).unwrap_or_default())
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("item actions", "pick an idea", rows, 0, cx));
    view.show_palette(palette, window, cx);
}

pub fn agent_actions(view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let Some(state) = view.state(cx) else { return };
    let watched = state.nucleus.watching().cloned().filter(|_| state.nucleus.shown);
    if let Some(tab) = watched {
        let items = agent_menu(state, &tab, None, false, cx);
        as_palette(&title_of(&tab, cx), items, window, view, cx);
        return;
    }
    let store = store::store(cx).read(cx);
    let mut tabs: Vec<String> = Vec::new();
    for tab in state.nucleus.ideas.iter().filter_map(|idea| idea.tab.clone()) {
        if store.session(&tab).is_some() && !tabs.contains(&tab) {
            tabs.push(tab);
        }
    }
    let rows: Vec<palette::Item> = tabs
        .into_iter()
        .map(|tab| {
            let title = title_of(&tab, cx);
            palette::Item::new(title.clone(), move |view, window, cx| {
                let Some(state) = view.state(cx) else { return };
                let items = agent_menu(state, &tab, None, true, cx);
                as_palette(&title, items, window, view, cx);
            })
            .glyph(icons::AGENT, None)
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let palette = cx.new(|cx| Palette::new("agent actions", "pick an agent of an idea", rows, 0, cx));
    view.show_palette(palette, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirms_a_removal_with_the_task_and_its_children() {
        let mut ideas = vec![
            Idea { id: "plan".into(), ..Default::default() },
            Idea { id: "a".into(), title: "Login".into(), parent: Some("plan".into()), ..Default::default() },
            Idea { id: "b".into(), parent: Some("a".into()), ..Default::default() },
            Idea { id: "c".into(), parent: Some("b".into()), ..Default::default() },
        ];
        let removal = crate::ideas::removal(&ideas, "a").unwrap();
        let (title, detail) = removal_prompt(&removal);
        assert_eq!(title, "Remove Login?");
        assert_eq!(detail, "2 child tasks go with it. This cannot be undone.");
        let leaf = crate::ideas::removal(&ideas, "c").unwrap();
        assert_eq!(removal_prompt(&leaf).1, "This cannot be undone.");
        ideas.truncate(2);
        assert_eq!(
            removal_prompt(&crate::ideas::removal(&ideas, "plan").unwrap()).1,
            "1 child task goes with it. This cannot be undone."
        );
    }

    #[test]
    fn item_picks_follow_the_check_state() {
        let labels = |open, pending| picks(open, pending).into_iter().map(|(_, label)| label).collect::<Vec<_>>();
        assert_eq!(labels(true, false), ["Check", "Close as Not Needed"]);
        assert_eq!(labels(true, true), ["Take Check Back"]);
        assert_eq!(labels(false, false), ["Reopen"]);
        assert_eq!(picks(true, false)[0].0, Pick::Check);
        assert_eq!(picks(true, true)[0].0, Pick::Withdraw);
    }

    #[test]
    fn tells_the_nucleus_what_the_user_did() {
        assert_eq!(
            added("Logout", "logout", Status::Todo),
            "[nucli] the user added \"Logout\" (idea logout) under To Do."
        );
        assert_eq!(
            moved("Login form", "login", Status::Blocked),
            "[nucli] the user moved \"Login form\" (idea login) to Has Blockers."
        );
        assert_eq!(removed("Logout", "logout"), "[nucli] the user removed \"Logout\" (idea logout).");
        assert_eq!(
            started("Logout", "logout", "Started 3f2a9c1d (claude) in proj."),
            "[nucli] the user started an agent for \"Logout\" (idea logout): Started 3f2a9c1d (claude) in proj."
        );
        let tab = "3f2a9c1d-0000-0000-0000-000000000000";
        assert_eq!(sent(tab, "Docs", "fix it\nnow"), "[nucli] the user sent tab 3f2a9c1d (Docs): fix it");
        assert_eq!(
            closed(tab, "Docs", "Closed 3f2a9c1d."),
            "[nucli] the user closed tab 3f2a9c1d (Docs): Closed 3f2a9c1d."
        );
        assert_eq!(
            landed(tab, "Docs", "Landed docs on main."),
            "[nucli] the user landed tab 3f2a9c1d (Docs): Landed docs on main."
        );
        assert_eq!(assigned("auth", tab, "Docs"), "[nucli] the user assigned the idea auth to tab 3f2a9c1d (Docs).");
        assert!(sent(tab, "Docs", &"x".repeat(200)).ends_with(&format!("{}…", "x".repeat(160))));
    }

    #[test]
    fn reads_the_started_tab() {
        assert_eq!(started_id("Started 3f2a9c1d (claude) in proj."), Some("3f2a9c1d"));
        assert_eq!(started_id("Typed into 3f2a9c1d."), None);
    }
}
