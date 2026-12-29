use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AsyncApp, Context, WeakEntity};

use crate::backend::{Backend, Query};
use crate::terminal::links::{Disk, Kind, Target, find, has_target, located};
use crate::uplink;
use crate::window::WorkspaceView;

const AGAIN: Duration = Duration::from_secs(10);
const KEPT: usize = 5000;
const TEXTS: usize = 200;
const LENGTH: usize = 20000;

pub type Found = Vec<(Range<usize>, Target)>;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Place {
    cwd: PathBuf,
    project: PathBuf,
}

struct Line {
    checked: Instant,
    found: Rc<Found>,
}

#[derive(Default)]
pub struct Checks {
    lines: HashMap<(Place, String), Line>,
    wanted: HashMap<Place, Vec<String>>,
}

pub fn scan(text: &str, cwd: &Path, project: &Path, kind: &dyn Fn(&Path) -> Option<Kind>) -> Found {
    let known = |token: &str| find(token, cwd, project, kind).filter(|target| !matches!(target, Target::Url(_)));
    located(text, None, &known).into_iter().map(|(range, _, target)| (range, target)).collect()
}

fn on_disk(texts: &[String], cwd: &Path, project: &Path, allowed: &dyn Fn(&Path) -> bool) -> Vec<Found> {
    let disk = Disk::default();
    let kind = |path: &Path| disk.kind(path).filter(|_| allowed(path));
    texts.iter().map(|text| scan(text, cwd, project, &kind)).collect()
}

pub fn answer(mut texts: Vec<String>, cwd: &str, project: &Path) -> Vec<Found> {
    texts.truncate(TEXTS);
    texts.iter_mut().filter(|text| text.len() > LENGTH).for_each(String::clear);
    let shared = |path: &Path| {
        let relative = path.strip_prefix(project).ok().and_then(Path::to_str);
        relative.is_some_and(|relative| uplink::host::inside(project, relative).is_some())
    };
    let anywhere = project.as_os_str().is_empty();
    on_disk(&texts, &crate::paths::expand(cwd), project, &|path| anywhere || shared(path))
}

pub fn found(view: &WorkspaceView, text: &str, cwd: &Path, project: &Path, cx: &Context<WorkspaceView>) -> Rc<Found> {
    if !has_target(text) {
        return Rc::default();
    }
    let place = Place { cwd: cwd.to_path_buf(), project: project.to_path_buf() };
    let mut checks = view.path_checks.borrow_mut();
    let checks = &mut *checks;
    if checks.lines.len() > KEPT {
        checks.lines.clear();
    }
    let known = checks.lines.get_mut(&(place.clone(), text.to_string()));
    let found = known.as_ref().map(|line| line.found.clone()).unwrap_or_default();
    match known {
        Some(line) if line.checked.elapsed() < AGAIN => return found,
        Some(line) => line.checked = Instant::now(),
        None => {
            let line = Line { checked: Instant::now(), found: found.clone() };
            checks.lines.insert((place.clone(), text.to_string()), line);
        }
    }
    if checks.wanted.is_empty() {
        cx.spawn(async move |view, cx| check(view, cx).await).detach();
    }
    checks.wanted.entry(place).or_default().push(text.to_string());
    found
}

async fn check(view: WeakEntity<WorkspaceView>, cx: &mut AsyncApp) {
    let Ok(wanted) = view.update(cx, |view, _| std::mem::take(&mut view.path_checks.borrow_mut().wanted)) else {
        return;
    };
    let batches = wanted.into_iter().flat_map(|(place, texts)| {
        let batches: Vec<_> = texts.chunks(TEXTS).map(|texts| (place.clone(), texts.to_vec())).collect();
        batches
    });
    for (place, texts) in batches {
        let Some(found) = ask(&view, &place, texts.clone(), cx).await else { continue };
        let _ = view.update(cx, |view, cx| {
            let mut checks = view.path_checks.borrow_mut();
            for (text, found) in texts.into_iter().zip(found) {
                if let Some(line) = checks.lines.get_mut(&(place.clone(), text))
                    && *line.found != found
                {
                    line.found = Rc::new(found);
                    cx.notify();
                }
            }
        });
    }
}

async fn ask(
    view: &WeakEntity<WorkspaceView>,
    place: &Place,
    texts: Vec<String>,
    cx: &mut AsyncApp,
) -> Option<Vec<Found>> {
    let (cwd, project) = (place.cwd.clone(), place.project.clone());
    let owner = view.read_with(cx, |view, cx| uplink::remote_actions::owner(&view.workspace, &project, cx)).ok()?;
    let Some((key, project)) = owner.map(|(key, raw)| (key, PathBuf::from(raw))) else {
        return Some(cx.background_executor().spawn(async move { on_disk(&texts, &cwd, &project, &|_| true) }).await);
    };
    let relayed = uplink::place::split(&project).map(|(key, _)| key);
    let anywhere = relayed.map_or_else(PathBuf::new, |key| uplink::place::path(&key, ""));
    let roots = match project.as_os_str().is_empty() {
        true => vec![anywhere],
        false => vec![project, anywhere],
    };
    let mut all: Option<Vec<Found>> = None;
    for root in roots {
        let query = Query::Paths { texts: texts.clone(), cwd: cwd.to_string_lossy().into_owned() };
        let asked = cx.update(|cx| {
            let backend = Backend::Remote { key, root: root.clone() };
            (!uplink::place::raw(&root).is_empty() || backend.controls(cx))
                .then(|| backend.ask::<Vec<Found>>(query, cx))
        });
        let Some(asked) = asked else { continue };
        let Some(mut answered) = asked.await else { continue };
        let shown = view.read_with(cx, |view, cx| {
            let projects = view.state(cx).map(|state| state.projects.as_slice()).unwrap_or_default();
            let protocol = uplink::uplink(cx).map_or(0, |uplink| uplink.read(cx).protocol(&key));
            let Some(catalog) = uplink::remote_actions::catalog(&key, cx) else { return };
            for (found, text) in answered.iter_mut().zip(&texts) {
                fit(found, text);
                if let Some(owner) = relayed {
                    for (_, target) in found.iter_mut() {
                        if let Target::File(path, _) | Target::Folder(path) = target {
                            *path = uplink::place::path(&owner, &path.to_string_lossy());
                        }
                    }
                }
                found.retain(|(_, target)| uplink::files::opens(&catalog, protocol, projects, &key, target));
                for (_, target) in found.iter_mut() {
                    if let Target::File(path, _) | Target::Folder(path) = target {
                        *path = uplink::place::path(&key, &path.to_string_lossy());
                    }
                }
            }
        });
        shown.ok()?;
        all = Some(match all {
            Some(known) => known.into_iter().zip(answered).map(|(known, more)| merged(known, more)).collect(),
            None => answered,
        });
    }
    all
}

fn fit(found: &mut Found, text: &str) {
    let mut end = 0;
    found.sort_by_key(|(range, _)| range.start);
    found.retain(|(range, _)| {
        let fits = range.start >= end && !range.is_empty() && text.get(range.clone()).is_some();
        end = if fits { range.end } else { end };
        fits
    });
}

fn merged(known: Found, more: Found) -> Found {
    let mut all = known;
    for (range, target) in more {
        let clash = |other: &Range<usize>| other.start < range.end && range.start < other.end;
        let longer = all.iter().filter(|(other, _)| clash(other)).all(|(other, _)| other.len() < range.len());
        if longer {
            all.retain(|(other, _)| !clash(other));
            all.push((range, target));
        }
    }
    all.sort_by_key(|(range, _)| range.start);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_stay_inside_their_line() {
        let link = |start: usize, end: usize| (start..end, Target::Folder("beds".into()));
        let mut found = vec![link(6, 9), link(0, 4), link(3, 5), link(7, 90), link(1, 1)];
        fit(&mut found, "beds, shed");
        assert_eq!(found, [link(0, 4), link(6, 9)]);
        let mut found = vec![link(0, 1)];
        fit(&mut found, "\u{e9}t\u{e9}");
        assert!(found.is_empty());
    }

    #[test]
    fn finds_what_exists_and_may_be_shown() {
        let base = std::env::temp_dir().join(format!("nucli-paths-{}", uuid::Uuid::new_v4()));
        let project = base.join("garden");
        std::fs::create_dir_all(project.join("Bed Plans")).unwrap();
        std::fs::create_dir_all(base.join("Tool Shed")).unwrap();
        std::fs::write(project.join("Bed Plans/north bed.md"), "x").unwrap();
        let shed = base.join("Tool Shed");
        let texts = [
            format!("Open Bed Plans/north bed.md:4-5 and {} now.", shed.display()),
            "Nothing at Bed Plans/south.md, see https://garden.example/a b".to_string(),
        ];
        let all = answer(texts.to_vec(), &project.to_string_lossy(), Path::new(""));
        let bed = Target::File(project.join("Bed Plans/north bed.md"), Some(4));
        let targets = |found: &Found| found.iter().map(|(_, target)| target.clone()).collect::<Vec<_>>();
        assert_eq!(targets(&all[0]), [bed.clone(), Target::Folder(shed)]);
        assert_eq!(&texts[0][all[0][0].0.clone()], "Bed Plans/north bed.md:4-5");
        assert!(all[1].is_empty());
        let inside = answer(texts.to_vec(), "", &project);
        assert_eq!(targets(&inside[0]), [bed]);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn takes_the_longer_of_two_answers() {
        let file = |name: &str| Target::File(name.into(), None);
        let known = vec![(0..4, file("a")), (10..14, file("b"))];
        let all = merged(known, vec![(0..9, file("c")), (10..12, file("d")), (20..22, file("e"))]);
        assert_eq!(all, [(0..9, file("c")), (10..14, file("b")), (20..22, file("e"))]);
    }
}
