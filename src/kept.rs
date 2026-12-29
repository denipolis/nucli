pub mod view;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::future::Shared;
use gpui::{App, AsyncApp, Global, Image, Task};
use sha2::{Digest, Sha256};

pub use nucli_core::kept::{Attached, FOLDER, split};

use crate::ideas::Idea;
use crate::store::{self, Store};
use crate::uplink::wire::{self, Key};

const LASTS: Duration = Duration::from_secs(90 * 24 * 60 * 60);
const AGAIN: Duration = Duration::from_secs(30);
const LARGEST: u64 = 100 * 1024 * 1024;
const MOST: usize = 12;
const ROOM: u64 = 2 * 1024 * 1024 * 1024;
const DRAWN: usize = 200;
const FILE: &str = "--file";
const OPTION_FILE: &str = "--option-file";
const GONE: &str = "This file is gone.";

pub fn root() -> PathBuf {
    crate::paths::data_dir().join(FOLDER)
}

pub fn fresh(name: &str) -> PathBuf {
    root().join(uuid::Uuid::new_v4().simple().to_string()).join(name)
}

pub fn place(file: &Attached) -> PathBuf {
    root().join(&file.id).join(&file.name)
}

pub fn write(name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let path = fresh(name);
    std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
    std::fs::write(&path, bytes).map(|_| path)
}

pub fn lasting(path: PathBuf) -> PathBuf {
    let passing = path.components().any(|part| part.as_os_str() == "TemporaryItems")
        || path.starts_with(crate::paths::cache_dir().join("remote"));
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
    let Some(name) = name.filter(|_| passing && path.is_file()) else { return path };
    let target = fresh(&name);
    let copied =
        std::fs::create_dir_all(target.parent().unwrap_or(&target)).and_then(|_| std::fs::copy(&path, &target));
    copied.map_or(path, |_| target)
}

fn plain_name(path: &Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let odd = |letter: char| letter.is_control() || "\\/:*?\"<>|".contains(letter);
    name.chars().map(|letter| if odd(letter) { '_' } else { letter }).collect()
}

fn identify(path: &Path, name: &str) -> std::io::Result<(String, u64)> {
    let mut hash = Sha256::new_with_prefix(format!("{name}\0"));
    let size = std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
    Ok((hash.finalize().iter().take(16).map(|byte| format!("{byte:02x}")).collect(), size))
}

fn keep(path: &Path) -> Result<Attached, String> {
    let named = path.display();
    let meta = path.metadata().map_err(|_| format!("There is no file {named}."))?;
    if !meta.is_file() {
        return Err(format!("{named} is not a file. Attach files, not folders."));
    }
    if meta.len() > LARGEST {
        return Err(format!("{named} is larger than {} MB.", LARGEST / 1024 / 1024));
    }
    let failed = |error: std::io::Error| format!("{named} could not be kept: {error}");
    let name = plain_name(path);
    let copy = root().join(format!(".{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(root()).map_err(failed)?;
    let stored = || -> std::io::Result<Attached> {
        std::fs::copy(path, &copy)?;
        let (id, size) = identify(&copy, &name)?;
        let reader = image::ImageReader::open(&copy)?.with_guessed_format()?;
        let (width, height) = reader.into_dimensions().unwrap_or_default();
        let file = Attached { id, name: name.clone(), size, width, height, ..Default::default() };
        std::fs::create_dir_all(root().join(&file.id))?;
        std::fs::rename(&copy, place(&file))?;
        Ok(file)
    };
    stored().map_err(|error| {
        let _ = std::fs::remove_file(&copy);
        failed(error)
    })
}

pub type Wanted = Vec<(Option<usize>, PathBuf)>;

pub fn asked(args: &[String]) -> Result<(Vec<String>, Wanted), String> {
    let (mut rest, mut wanted) = (Vec::new(), Vec::new());
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            FILE => {
                let path = words.next().ok_or("--file needs a path.")?;
                wanted.push((None, PathBuf::from(path)));
            }
            OPTION_FILE => {
                let usage = "Use --option-file <number of the option> <path>.";
                let number = words.next().and_then(|number| number.parse::<usize>().ok()).filter(|number| *number > 0);
                let (number, path) = number.zip(words.next()).ok_or(usage)?;
                wanted.push((Some(number - 1), PathBuf::from(path)));
            }
            _ => rest.push(word.clone()),
        }
    }
    match wanted.len() > MOST {
        true => Err(format!("A question takes at most {MOST} files.")),
        false => Ok((rest, wanted)),
    }
}

pub fn unsent(words: &[impl AsRef<str>]) -> bool {
    words.iter().any(|word| [FILE, OPTION_FILE].contains(&word.as_ref()))
}

pub fn told(wanted: Wanted) -> Vec<String> {
    let flags = wanted.into_iter().map(|(option, path)| {
        let path = std::path::absolute(&path).unwrap_or(path).to_string_lossy().into_owned();
        match option {
            Some(option) => vec![OPTION_FILE.into(), (option + 1).to_string(), path],
            None => vec![FILE.into(), path],
        }
    });
    flags.flatten().collect()
}

pub fn keep_all(wanted: Wanted) -> Result<Vec<Attached>, String> {
    wanted.into_iter().map(|(option, path)| Ok(Attached { option, ..keep(&path)? })).collect()
}

pub fn joined(args: Vec<String>, files: Vec<Attached>, from: Option<&Key>) -> Vec<String> {
    let mut args = parted(&args).0;
    args.retain(|word| sent(word).is_none());
    for file in files.into_iter().filter(Attached::valid).take(MOST) {
        let file = Attached { from: from.map(wire::encode_key), ..file };
        if let Ok(text) = serde_json::to_string(&file) {
            args.extend([FILE.to_string(), text]);
        }
    }
    args
}

fn sent(word: &str) -> Option<Attached> {
    serde_json::from_str(word).ok().filter(Attached::valid)
}

pub fn parted(args: &[impl AsRef<str>]) -> (Vec<String>, Vec<Attached>) {
    let (mut rest, mut files) = (Vec::new(), Vec::new());
    let mut words = args.iter().map(AsRef::as_ref).peekable();
    while let Some(word) = words.next() {
        match words.peek().filter(|_| word == FILE).and_then(|text| sent(text)) {
            Some(file) => {
                words.next();
                files.push(file);
            }
            None => rest.push(word.to_string()),
        }
    }
    (rest, files)
}

fn all(ideas: &[Idea]) -> impl Iterator<Item = &Attached> {
    ideas.iter().flat_map(|idea| &idea.log).flat_map(|entry| entry.event.files())
}

fn in_ideas(store: &Store) -> impl Iterator<Item = &Attached> {
    store.workspaces.iter().filter(|state| state.host.is_none()).flat_map(|state| all(&state.nucleus.ideas))
}

fn fits<'a>(known: impl Iterator<Item = &'a Attached>, new: &'a [Attached]) -> bool {
    let Some(from) = new.first().map(|file| &file.from) else { return true };
    let files: HashSet<_> =
        known.filter(|file| file.from == *from).chain(new).map(|file| (&file.id, file.size.min(LARGEST))).collect();
    files.iter().map(|(_, size)| size).sum::<u64>() <= ROOM
}

pub fn accept(args: &[String], cx: &App) -> Result<(), String> {
    match fits(in_ideas(store::store(cx).read(cx)), &parted(args).1) {
        true => Ok(()),
        false => Err(format!(
            "The computer with this idea already keeps {} GB of files from yours. Ask without files, or the user removes old ideas there.",
            ROOM / 1024 / 1024 / 1024
        )),
    }
}

pub fn elsewhere(path: &str, cx: &App) -> Option<Attached> {
    let found = in_ideas(store::store(cx).read(cx)).find(|file| file.from.is_some() && file.place() == path)?;
    (!place(found).is_file()).then(|| found.clone())
}

pub async fn bring(file: Attached, owner: Option<Key>, cx: &mut AsyncApp) -> Result<PathBuf, String> {
    if !file.valid() {
        return Err(GONE.into());
    }
    let path = place(&file);
    let looked = path.clone();
    if cx.background_executor().spawn(async move { looked.is_file() }).await {
        return Ok(path);
    }
    let coming = cx.update(|cx| {
        let id = file.id.clone();
        if let Some(coming) = cx.default_global::<Kept>().coming.get(&id) {
            return coming.clone();
        }
        let done = id.clone();
        let coming = cx.spawn(async move |cx| {
            let brought = download(file, owner, cx).await;
            cx.update(|cx| cx.default_global::<Kept>().coming.remove(&done));
            brought
        });
        let coming = coming.shared();
        cx.default_global::<Kept>().coming.insert(id, coming.clone());
        coming
    });
    coming.await
}

async fn download(file: Attached, owner: Option<Key>, cx: &mut AsyncApp) -> Result<PathBuf, String> {
    let key = owner.or_else(|| wire::decode_key(file.from.as_deref()?)).ok_or(GONE)?;
    let fetched =
        cx.update(|cx| crate::uplink::files::fetch(key, Path::new(FOLDER), &file.place(), file.size.min(LARGEST), cx));
    let fetched = fetched.await?;
    let stored = cx.background_executor().spawn(async move {
        let stored = match identify(&fetched, &file.name) {
            Ok((id, _)) if id == file.id => keep(&fetched).map(|_| place(&file)),
            _ => Err("The other computer sent a different file.".into()),
        };
        let _ = std::fs::remove_file(&fetched);
        let _ = fetched.parent().map(std::fs::remove_dir);
        stored
    });
    stored.await
}

pub fn shown(path: &str, cx: &App) -> Option<Attached> {
    let (root, place) = split(path)?;
    let (id, name) = place.split_once('/').filter(|_| root == FOLDER)?;
    let known = cx.try_global::<Kept>()?.pictures.borrow().contains_key(id);
    known.then(|| Attached { id: id.into(), name: name.into(), size: LARGEST, ..Default::default() })
}

pub fn gather(cx: &mut App) {
    let wanted: Vec<Attached> =
        in_ideas(store::store(cx).read(cx)).filter(|file| file.from.is_some()).cloned().collect();
    if let Some(kept) = cx.try_global::<Kept>() {
        kept.pictures.borrow_mut().retain(|_, look| !matches!(look, Look::Failed(..)));
    }
    if wanted.is_empty() {
        return;
    }
    cx.spawn(async move |cx| {
        for file in wanted {
            let _ = bring(file, None, cx).await;
        }
    })
    .detach();
}

pub fn sweep(cx: &App) {
    let used: HashSet<String> = in_ideas(store::store(cx).read(cx)).map(|file| file.id.clone()).collect();
    cx.background_executor().spawn(async move { clean(&root(), &used, LASTS) }).detach();
}

fn clean(root: &Path, used: &HashSet<String>, lasts: Duration) {
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let age = path.metadata().and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok());
        if used.contains(entry.file_name().to_string_lossy().as_ref()) || age.is_none_or(|age| age < lasts) {
            continue;
        }
        let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
}

#[derive(Clone)]
pub enum Look {
    Loading,
    Picture(Arc<Image>),
    Failed(String, Instant),
}

#[derive(Default)]
pub struct Kept {
    pictures: RefCell<HashMap<String, Look>>,
    coming: HashMap<String, Shared<Task<Result<PathBuf, String>>>>,
    drawing: Arc<futures::lock::Mutex<()>>,
}

impl Global for Kept {}

pub fn look(file: &Attached, owner: Option<Key>, cx: &App) -> Look {
    let Some(kept) = cx.try_global::<Kept>() else { return Look::Loading };
    let mut pictures = kept.pictures.borrow_mut();
    match pictures.get(&file.id) {
        Some(Look::Failed(_, at)) if at.elapsed() > AGAIN => {}
        Some(look) => return look.clone(),
        None => {}
    }
    if pictures.len() > DRAWN {
        pictures.retain(|_, look| matches!(look, Look::Loading));
    }
    pictures.insert(file.id.clone(), Look::Loading);
    let (file, drawing) = (file.clone(), kept.drawing.clone());
    cx.spawn(async move |cx| {
        let id = file.id.clone();
        let look = match bring(file, owner, cx).await {
            Ok(path) => {
                let _alone = drawing.lock().await;
                let drawn = cx.background_executor().spawn(async move { nucli_core::viz_media::large_picture(&path) });
                drawn.await.map_or_else(|| Look::Failed("No preview".into(), Instant::now()), Look::Picture)
            }
            Err(reason) => Look::Failed(reason, Instant::now()),
        };
        cx.update(|cx| {
            cx.global::<Kept>().pictures.borrow_mut().insert(id, look);
            cx.refresh_windows();
        });
    })
    .detach();
    Look::Loading
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("nucli-kept-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_file_of_a_question_outlives_the_folder_it_came_from() {
        let folder = folder();
        let path = folder.join("round pond.png");
        image::RgbImage::new(32, 24).save(&path).unwrap();
        let file = keep(&path).unwrap();
        assert_eq!((file.width, file.height, file.name.as_str()), (32, 24, "round pond.png"));
        assert!(file.valid());
        assert_eq!(keep(&path).unwrap(), file);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(place(&file).is_file());
        assert!(keep(&path).unwrap_err().contains("There is no file"));
        assert!(keep(&std::env::temp_dir()).unwrap_err().contains("not a file"));
    }

    #[test]
    fn files_are_named_for_the_question_or_for_an_option() {
        let words = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        let (rest, wanted) =
            asked(&words("ask garden rake Which? --file plan.md Big --option-file 1 big.png Small")).unwrap();
        assert_eq!(rest, words("ask garden rake Which? Big Small"));
        assert_eq!(wanted, [(None, "plan.md".into()), (Some(0), "big.png".into())]);
        for wrong in ["ask --file", "ask --option-file big.png", "ask --option-file 0 big.png", "ask --option-file 1"] {
            assert!(asked(&words(wrong)).is_err(), "{wrong}");
        }
        let file =
            Attached { id: "0123456789abcdef0123456789abcdef".into(), name: "a.md".into(), ..Default::default() };
        let odd = Attached { name: "../a.md".into(), ..file.clone() };
        let args = joined(words("ask garden"), vec![file.clone(), odd], Some(&[7; 32]));
        let sent = Attached { from: Some(wire::encode_key(&[7; 32])), ..file };
        assert_eq!(parted(&args), (words("ask garden"), vec![sent.clone()]));
        let own = |from: &str| serde_json::to_string(&Attached { from: Some(from.into()), ..sent.clone() }).unwrap();
        let nested = [words("ask garden --file --file --file"), vec![own("barn"), own("shed"), own("tower")]].concat();
        assert_eq!(parted(&joined(nested, vec![sent.clone()], Some(&[7; 32]))).1, [sent]);
    }

    #[test]
    fn the_files_of_one_computer_have_a_limit() {
        let file = |id: usize, size: u64, from: &str| Attached {
            id: format!("{id:032x}"),
            name: "a.md".into(),
            size,
            from: Some(from.into()),
            ..Default::default()
        };
        let known: Vec<_> = (0..20).map(|id| file(id, LARGEST, "shed")).collect();
        let fits = |new: &[Attached]| super::fits(known.iter(), new);
        let small = ROOM - 20 * LARGEST;
        assert!(fits(&[]) && fits(&known[..2]) && fits(&[file(20, small, "shed")]));
        assert!(!fits(&[file(20, small + 1, "shed")]) && !fits(&[file(20, u64::MAX, "shed")]));
        assert!(!fits(&[file(20, small, "shed"), file(21, 1, "shed")]));
        assert!(fits(&[file(20, LARGEST, "barn")]));
        assert!(!super::fits([file(0, 0, "shed")].iter().chain(&known), &[file(20, LARGEST, "shed")]));
    }

    #[test]
    fn only_old_files_that_no_question_needs_go() {
        let root = folder();
        for name in ["used", "free"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let used = HashSet::from(["used".to_string()]);
        clean(&root, &used, LASTS);
        assert!(root.join("free").is_dir());
        clean(&root, &used, Duration::ZERO);
        assert!(root.join("used").is_dir() && !root.join("free").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
