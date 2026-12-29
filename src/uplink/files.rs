use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Context, Entity, Image, PathPromptOptions, Task, Window};

use super::protocol::{Catalog, Request, Response};
use super::wire::Key;
use crate::palette::{Item, Palette};
use crate::session::Session;
use crate::terminal::links::Target;
use crate::window::WorkspaceView;
use crate::{actions, icons, store};

const ANY_FILE_PROTOCOL: u32 = 8;
pub const OUTSIDE: &str = "This file is outside the projects that the other computer shares.";

fn absolute(path: &str) -> bool {
    path.starts_with(['/', '\\']) || path.starts_with(super::MIRROR) || path.as_bytes().get(1) == Some(&b':')
}

pub fn outside(path: &str) -> bool {
    absolute(path)
        || path.starts_with("~/")
        || crate::kept::split(path).is_some_and(|(root, _)| root == crate::kept::FOLDER)
}

pub fn place(roots: impl IntoIterator<Item = impl AsRef<str>>, path: &str) -> Option<(String, String)> {
    if !absolute(path) {
        return None;
    }
    let owned = |root: &str| {
        let relative = match (super::place::split(Path::new(root)), super::place::split(Path::new(path))) {
            (Some((key, root)), Some((owner, path))) if key == owner => crate::chat::media::relative_media(root, path),
            (None, None) => crate::chat::media::relative_media(root, path),
            _ => None,
        };
        Some((root.to_string(), relative?))
    };
    roots.into_iter().filter_map(|root| owned(root.as_ref())).max_by_key(|(root, _)| root.len())
}

pub fn source(key: &Key, path: &str, cx: &App) -> Result<(String, String), String> {
    let catalog = super::remote_actions::catalog(key, cx).ok_or(super::OFFLINE)?;
    let protocol = super::uplink(cx).map_or(0, |uplink| uplink.read(cx).protocol(key));
    reached(&catalog, protocol, path)
}

fn reached(catalog: &Catalog, protocol: u32, path: &str) -> Result<(String, String), String> {
    if let Some(place) = place(catalog.projects.iter().map(|project| &project.path), path) {
        return Ok(place);
    }
    if let Some(kept) = crate::kept::split(path) {
        return Ok(kept);
    }
    if !catalog.control {
        return Err(OUTSIDE.into());
    }
    if protocol < ANY_FILE_PROTOCOL {
        return Err("Update Nucli on the other computer to open files outside its projects.".into());
    }
    Ok((String::new(), path.to_string()))
}

pub fn within(projects: &[store::Project], path: &Path) -> Option<(PathBuf, String)> {
    let same = projects.iter().find(|project| !project.is_scratch() && project.path == path);
    if let Some(project) = same {
        return Some((project.path.clone(), String::new()));
    }
    let roots = projects.iter().filter(|project| !project.is_scratch()).map(|project| project.path.to_string_lossy());
    place(roots, &path.to_string_lossy()).map(|(root, relative)| (PathBuf::from(root), relative))
}

pub fn opens(catalog: &Catalog, protocol: u32, projects: &[store::Project], key: &Key, target: &Target) -> bool {
    match target {
        Target::Url(_) => true,
        Target::File(path, _) => reached(catalog, protocol, &path.to_string_lossy()).is_ok(),
        Target::Folder(path) => within(projects, &super::place::path(key, &path.to_string_lossy())).is_some(),
    }
}

fn name_of(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

pub fn fetch(key: Key, project: &Path, path: &str, limit: u64, cx: &mut App) -> Task<Result<PathBuf, String>> {
    let Some(uplink) = super::uplink(cx) else { return Task::ready(Err("Uplink is off.".into())) };
    let name = std::path::Path::new(path).file_name().unwrap_or_default();
    if name.to_string_lossy().contains(char::is_control) {
        return Task::ready(Err("The name of this file has a line break or another control character.".into()));
    }
    let target = crate::paths::cache_dir().join("remote").join(uuid::Uuid::new_v4().to_string()).join(name);
    let project = project.to_string_lossy();
    let fetched = uplink.update(cx, |uplink, cx| uplink.download_bounded(key, &project, path, (target, limit), cx));
    cx.background_executor().spawn(async move { fetched.await.map_err(|_| "The transfer stopped.".to_string())? })
}

pub fn together(session: &Session, file: &Path, cx: &App) -> bool {
    let own = super::uplink(cx).map(|uplink| *uplink.read(cx).identity());
    let home = match &session.remote {
        None => None,
        Some(remote) if remote.computer.is_some() && !super::place::is_away(Path::new(&remote.root)) => return false,
        Some(remote) => super::place::owner(&super::place::path(&remote.key, &remote.root)),
    };
    home.or(own) == super::place::owner(file).or(own)
}

pub fn bring(
    path: PathBuf,
    cx: &mut Context<Session>,
    then: impl FnOnce(&mut Session, PathBuf, &mut Context<Session>) + 'static,
) {
    let name = super::place::name(&path);
    let fetched = match super::place::split(&path) {
        None => Task::ready(Ok(path)),
        Some((key, raw)) => match source(&key, raw, cx) {
            Ok((project, file)) => fetch(key, Path::new(&project), &file, u64::MAX, cx),
            Err(reason) => Task::ready(Err(reason)),
        },
    };
    let progress = store::begin_progress(format!("attaching {name}"), cx);
    cx.spawn(async move |session, cx| {
        let brought = fetched.await;
        cx.update(|cx| store::finish_progress(progress, cx));
        let _ = session.update(cx, |session, cx| match brought {
            Ok(file) => then(session, file, cx),
            Err(reason) => {
                let store = store::store(cx).read(cx);
                let workspace = store.shower_of(&session.id).map(|state| state.id.clone()).unwrap_or_default();
                actions::alert(&workspace, &format!("{name} was not attached"), reason, cx)
            }
        });
    })
    .detach();
}

pub fn upload(key: Key, project: &str, folder: &str, files: Vec<PathBuf>, workspace: &str, cx: &mut App) {
    let Some(uplink) = super::uplink(cx) else { return };
    for file in files {
        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let progress = store::begin_progress(format!("uploading {name}"), cx);
        let done = uplink.update(cx, |uplink, cx| uplink.upload(key, project, folder, file, cx));
        let workspace = workspace.to_string();
        cx.spawn(async move |cx| {
            let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
            cx.update(|cx| {
                store::finish_progress(progress, cx);
                if let Err(reason) = outcome {
                    actions::alert(&workspace, &format!("{name} was not uploaded"), reason, cx);
                }
            });
        })
        .detach();
    }
}

pub fn attach(session: Entity<Session>, files: Vec<PathBuf>, cx: &mut App) {
    let delivered = deliver(session.clone(), files, cx);
    cx.spawn(async move |cx| {
        let paths: Vec<String> = delivered.await.into_iter().flatten().collect();
        if !paths.is_empty() {
            session.update(cx, |session, cx| {
                let typed = |text: &String| session.typed(&nucli_core::quoted::unquote(text));
                let paths: Vec<String> = paths.iter().map(typed).collect();
                session.paste_text(&format!("{} ", paths.join(" ")), cx)
            });
        }
    })
    .detach();
}

pub fn deliver(session: Entity<Session>, files: Vec<PathBuf>, cx: &mut App) -> Task<Vec<Option<String>>> {
    let count = files.len();
    let Some(remote) = session.read(cx).remote.clone().filter(|remote| remote.control) else {
        return Task::ready(vec![None; count]);
    };
    let Some(uplink) = super::uplink(cx) else { return Task::ready(vec![None; count]) };
    let id = session.read(cx).id.clone();
    let workspace = store::store(cx).read(cx).shower_of(&id).map(|workspace| workspace.id.clone()).unwrap_or_default();
    if uplink.read(cx).protocol(&remote.key) < 1 {
        let reason = format!("Update Nucli on {} to send files to its tabs.", remote.device);
        actions::alert(&workspace, "Files were not sent", reason, cx);
        return Task::ready(vec![None; count]);
    }
    let sending: Vec<_> = files
        .into_iter()
        .map(|file| {
            let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let progress = store::begin_progress(format!("sending {name}"), cx);
            let done = uplink.update(cx, |uplink, cx| uplink.attach(remote.key, &remote.tab, file, cx));
            (name, progress, done)
        })
        .collect();
    cx.spawn(async move |cx| {
        let mut paths = Vec::new();
        for (name, progress, done) in sending {
            let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
            cx.update(|cx| {
                store::finish_progress(progress, cx);
                match outcome {
                    Ok(Response::Attached { text }) => paths.push(Some(text)),
                    Ok(_) => paths.push(None),
                    Err(reason) => {
                        paths.push(None);
                        actions::alert(&workspace, &format!("{name} was not sent"), reason, cx)
                    }
                }
            });
        }
        paths
    })
}

pub fn attach_image(session: Entity<Session>, image: Image, cx: &mut App) {
    let name = format!("image.{}", image.format.extension());
    cx.spawn(async move |cx| {
        let written = cx.background_executor().spawn(async move { crate::kept::write(&name, &image.bytes) }).await;
        if let Ok(file) = written {
            cx.update(|cx| attach(session, vec![file], cx));
        }
    })
    .detach();
}

pub fn pick_upload(key: Key, project: String, folder: String, workspace: String, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Upload".into()),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(files))) = picked.await {
            cx.update(|cx| upload(key, &project, &folder, files, &workspace, cx));
        }
    })
    .detach();
}

pub(super) fn save(key: Key, project: String, path: String, workspace: String, cx: &mut App) {
    let name = name_of(&path);
    let folder = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(&name));
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(target))) = chosen.await else { return };
        cx.update(|cx| download(key, project, path, target, workspace, cx));
    })
    .detach();
}

pub fn download(key: Key, project: String, path: String, target: PathBuf, workspace: String, cx: &mut App) {
    let Some(uplink) = super::uplink(cx) else { return };
    let name = name_of(&path);
    let progress = store::begin_progress(format!("downloading {name}"), cx);
    let done = uplink.update(cx, |uplink, cx| uplink.download(key, &project, &path, target, cx));
    cx.spawn(async move |cx| {
        let outcome = done.await.unwrap_or_else(|_| Err("The transfer stopped.".into()));
        cx.update(|cx| {
            store::finish_progress(progress, cx);
            if let Err(reason) = outcome {
                actions::alert(&workspace, &format!("{name} was not downloaded"), reason, cx);
            }
        });
    })
    .detach();
}

pub fn pick_download(
    view: &mut WorkspaceView,
    key: Key,
    project: String,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) {
    let Some(uplink) = super::uplink(cx) else { return };
    let answered = uplink.update(cx, |uplink, _| uplink.ask(key, Request::Tree { project: project.clone() }));
    let workspace = view.workspace.clone();
    cx.spawn_in(window, async move |view, cx| {
        let response = answered.await.unwrap_or(Response::Failed { reason: "No answer.".into() });
        let _ = view.update_in(cx, |view, window, cx| {
            let files = match response {
                Response::Tree { files } => files,
                Response::Failed { reason } => {
                    actions::alert(&workspace, "Files are not available", reason, cx);
                    return;
                }
                _ => return,
            };
            let items = files
                .into_iter()
                .map(|file| {
                    let (project, path, workspace) = (project.clone(), file.clone(), workspace.clone());
                    let (glyph, color) = icons::file(&name_of(&file));
                    let theme = view.theme(cx);
                    Item::new(file, move |_, _, cx| save(key, project.clone(), path.clone(), workspace.clone(), cx))
                        .glyph(glyph, Some(color.color(theme.dark)))
                })
                .collect();
            let palette = cx.new(|cx| Palette::new("download", "download a file", items, 0, cx));
            view.show_palette(palette, window, cx);
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_paths_of_the_other_system_in_shared_projects() {
        let place = |path: &str| place(["/Users/sam/shop", "/Users/sam/shop/web", "C:\\work\\shop"], path);
        let found = |root: &str, path: &str| Some((root.to_string(), path.to_string()));
        assert_eq!(place("/Users/sam/shop/docs/plan.png"), found("/Users/sam/shop", "docs/plan.png"));
        assert_eq!(place("/Users/sam/shop/web/a.ts"), found("/Users/sam/shop/web", "a.ts"));
        assert_eq!(place("C:\\work\\shop\\src\\a.rs"), found("C:\\work\\shop", "src/a.rs"));
        assert_eq!(place("/Users/sam/shopping/a.ts"), None);
        assert_eq!(place("/Users/sam/shop/../secret.txt"), None);
        assert_eq!(place("/Users/sam/Documents/plan.png"), None);
        assert_eq!(place("docs/plan.png"), None);
        assert_eq!(place("~/shop/plan.png"), None);
        assert!(outside("~/plan.png") && outside("/a/b") && outside("C:\\a") && !outside("docs/plan.png"));
    }
}
