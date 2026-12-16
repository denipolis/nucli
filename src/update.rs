use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use gpui::{App, AsyncApp, Global, PromptLevel, Window};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::paths;
use crate::settings::{self, AutoUpdate, Settings};
use crate::usage::hidden;

const INTERVAL: Duration = Duration::from_secs(14400);
const TICK: Duration = Duration::from_secs(60);
const STAGING: &str = ".nucli-update";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const KEY: &str = "/poyCVVPeSoHbF6FwTEhAdpOkIOuvP4nXEz6IfLWHfs=";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub download: Option<Download>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    pub signature: Option<String>,
}

#[derive(Clone)]
struct Install {
    root: PathBuf,
    app: PathBuf,
    exe: PathBuf,
}

#[derive(Clone, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    Downloading,
    Ready,
    Failed(String),
}

#[derive(Default)]
pub struct Updater {
    release: Option<Release>,
    install: Option<Install>,
    phase: Phase,
    checked: Option<Instant>,
    dismissed: Option<String>,
    restart: bool,
}

impl Global for Updater {}

fn url() -> Option<String> {
    match std::env::var("NUCLI_UPDATE_URL") {
        Ok(url) => Some(url),
        Err(_) => (!paths::DEV).then(|| {
            let api = env!("CARGO_PKG_REPOSITORY").replace("https://github.com/", "https://api.github.com/repos/");
            format!("{api}/releases/latest")
        }),
    }
}

fn asset() -> String {
    let arch = std::env::consts::ARCH;
    if cfg!(target_os = "macos") {
        format!("Nucli-{arch}-apple-darwin.dmg")
    } else if cfg!(windows) {
        format!("Nucli-{arch}-pc-windows-msvc.zip")
    } else {
        format!("nucli-{arch}-unknown-linux-gnu.tar.gz")
    }
}

fn parts(version: &str) -> Option<Vec<u64>> {
    version.trim_start_matches('v').split('.').map(|part| part.parse().ok()).collect()
}

fn newer(latest: &str, current: &str) -> bool {
    matches!((parts(latest), parts(current)), (Some(latest), Some(current)) if latest > current)
}

fn parse(json: &Value, asset: &str) -> Option<Release> {
    let find = |name: &str| {
        let item = json["assets"].as_array().into_iter().flatten().find(|item| item["name"] == name)?;
        Some((item, item["browser_download_url"].as_str()?.to_string()))
    };
    let download = find(asset).and_then(|(item, url)| {
        Some(Download {
            url,
            sha256: item["digest"].as_str()?.strip_prefix("sha256:")?.to_lowercase(),
            signature: find(&format!("{asset}.sig")).map(|(_, url)| url),
        })
    });
    Some(Release {
        version: json["tag_name"].as_str()?.trim_start_matches('v').to_string(),
        page: json["html_url"].as_str()?.to_string(),
        download,
    })
}

fn sha256(path: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn verified(path: &Path, expected: &str) -> bool {
    sha256(path).is_ok_and(|hash| hash == expected)
}

fn signed(version: &str, sha256: &str, signature: &Path, key: &[u8]) -> Result<(), String> {
    let signature = std::fs::read(signature).map_err(|_| "the download has no signature")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(format!("{version} {sha256}").as_bytes(), &signature)
        .map_err(|_| format!("the download is not signed as version {version}"))
}

fn install() -> Option<Install> {
    if std::env::var_os("FLATPAK_ID").is_some() || std::env::var_os("SNAP").is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let app = if cfg!(target_os = "macos") {
        exe.ancestors().nth(3).filter(|bundle| is_app(bundle))?.to_path_buf()
    } else {
        exe.clone()
    };
    Some(Install { root: app.parent()?.to_path_buf(), app, exe })
}

fn writable(root: &Path) -> bool {
    let staging = root.join(STAGING);
    let made = std::fs::create_dir_all(&staging).is_ok();
    let _ = std::fs::remove_dir(&staging);
    made
}

fn is_app(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "app")
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    entries(dir).into_iter().flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
}

fn replacements(new: &Path, root: &Path, all: bool) -> Vec<(PathBuf, PathBuf)> {
    files(new)
        .into_iter()
        .filter_map(|path| {
            let target = root.join(path.strip_prefix(new).ok()?);
            (all || target.exists()).then_some((path, target))
        })
        .collect()
}

fn pairs(install: &Install, new: &Path) -> Vec<(PathBuf, PathBuf)> {
    if cfg!(target_os = "macos") {
        let app = entries(new).into_iter().find(|path| is_app(path));
        return app.map(|app| (app, install.app.clone())).into_iter().collect();
    }
    replacements(new, &install.root, cfg!(windows))
}

fn swap(pairs: &[(PathBuf, PathBuf)], old: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(old)?;
    let mut moves = Vec::new();
    for (index, (new, target)) in pairs.iter().enumerate() {
        if target.symlink_metadata().is_ok() {
            moves.push((target.clone(), old.join(index.to_string())));
        }
        moves.push((new.clone(), target.clone()));
    }
    let mut done: Vec<&(PathBuf, PathBuf)> = Vec::new();
    for step in &moves {
        let (from, to) = step;
        let result = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(from, to));
        if let Err(error) = result {
            for (from, to) in done.into_iter().rev() {
                let _ = std::fs::rename(to, from);
            }
            return Err(error);
        }
        done.push(step);
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command.stdin(Stdio::null()).output().map_err(|error| error.to_string())?;
    if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        let system = std::env::var("SystemRoot").ok().filter(|_| cfg!(windows));
        let tar = system.map_or("tar".to_string(), |root| format!("{root}\\System32\\tar.exe"));
        return run(hidden(&tar).arg("-xf").arg(archive).arg("-C").arg(into));
    }
    let mount = archive.with_extension("mount");
    run(hidden("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(&mount)
        .arg(archive))?;
    let copied = match entries(&mount).into_iter().find(|path| is_app(path)) {
        Some(app) => run(hidden("ditto").arg(&app).arg(into.join(app.file_name().unwrap_or_default()))),
        None => Err("the disk image holds no app".into()),
    };
    let _ = run(hidden("hdiutil").args(["detach", "-force"]).arg(&mount));
    copied
}

fn unpack(archive: &Path, staging: &Path, install: &Install, version: &str) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(staging);
    let new = staging.join("new");
    std::fs::create_dir_all(&new).map_err(|error| error.to_string())?;
    extract(archive, &new)?;
    if !pairs(install, &new).iter().any(|(_, target)| *target == install.app) {
        return Err("the download holds no Nucli for this computer".into());
    }
    std::fs::write(staging.join("version"), version).map_err(|error| error.to_string())
}

fn stage(release: &Release, install: &Install) -> Result<(), String> {
    let download = release.download.as_ref().ok_or("the release has no download for this computer")?;
    let folder = paths::cache_dir().join("update");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let archive = folder.join(asset());
    let signature = folder.join(format!("{}.sig", asset()));
    let get = |url: &str, path: &Path| {
        run(hidden("curl").args(["-fsSL", "--retry", "2", "-m", "1800", "-o"]).arg(path).arg(url))
    };
    let staging = install.root.join(STAGING);
    let result = download
        .signature
        .as_ref()
        .ok_or_else(|| "the release has no signature for this computer".to_string())
        .and_then(|url| get(url, &signature))
        .and_then(|()| get(&download.url, &archive))
        .and_then(|()| {
            if verified(&archive, &download.sha256) {
                Ok(())
            } else {
                Err("the download does not match its SHA-256 digest".into())
            }
        })
        .and_then(|()| {
            let key = base64::engine::general_purpose::STANDARD.decode(KEY).map_err(|error| error.to_string())?;
            signed(&release.version, &download.sha256, &signature, &key)
        })
        .and_then(|()| unpack(&archive, &staging, install, &release.version));
    let _ = std::fs::remove_file(&archive);
    let _ = std::fs::remove_file(&signature);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

fn fetch(url: &str, force: bool) -> Option<Value> {
    let cache = paths::cache_dir().join("update").join("latest.json");
    let age = std::fs::metadata(&cache).and_then(|meta| meta.modified()).ok().and_then(|time| time.elapsed().ok());
    if !force
        && age.is_some_and(|age| age < INTERVAL)
        && let Some(json) = std::fs::read(&cache).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())
    {
        return Some(json);
    }
    let json = crate::usage::request(url, &["Accept: application/vnd.github+json".to_string()], None)?;
    let _ = paths::write_atomic(&cache, json.to_string().as_bytes());
    Some(json)
}

pub fn apply_staged() {
    let Some(install) = url().and(install()) else { return };
    let staging = install.root.join(STAGING);
    if !staging.exists() {
        return;
    }
    let version = std::fs::read_to_string(staging.join("version")).unwrap_or_default();
    let mode = Settings::read().ok().flatten().unwrap_or_default().auto_update;
    let applied = mode != AutoUpdate::Off
        && newer(&version, VERSION)
        && std::fs::remove_file(staging.join("version")).is_ok()
        && swap(&pairs(&install, &staging.join("new")), &staging.join("old")).is_ok();
    if applied {
        relaunch(&install.exe);
    }
    let _ = std::fs::remove_dir_all(&staging);
}

fn relaunch_command(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command.args(std::env::args_os().skip(1));
    for name in ["NUCLI_ADDRESS", "NUCLI_TOKEN", "NUCLI_TAB"] {
        command.env_remove(name);
    }
    command
}

#[cfg(unix)]
fn relaunch(exe: &Path) {
    use std::os::unix::process::CommandExt;
    let _ = relaunch_command(exe).exec();
}

#[cfg(windows)]
fn relaunch(exe: &Path) {
    if relaunch_command(exe).spawn().is_ok() {
        std::process::exit(0);
    }
}

pub fn init(cx: &mut App) {
    cx.set_global(Updater::default());
    let Some(url) = url() else { return };
    cx.spawn(async move |cx| {
        loop {
            let (mode, due) = cx.update(|cx| {
                let checked = cx.global::<Updater>().checked;
                (settings::get(cx).auto_update, checked.is_none_or(|time| time.elapsed() >= INTERVAL))
            });
            if mode != AutoUpdate::Off && due {
                check(url.clone(), false, cx).await;
            }
            if mode == AutoUpdate::Install {
                cx.update(download);
            }
            cx.background_executor().timer(TICK).await;
        }
    })
    .detach();
}

async fn check(url: String, force: bool, cx: &mut AsyncApp) -> bool {
    cx.update(|cx| cx.global_mut::<Updater>().checked = Some(Instant::now()));
    let found = cx
        .background_executor()
        .spawn(async move {
            let release = parse(&fetch(&url, force)?, &asset())?;
            Some((release, install().filter(|install| writable(&install.root))))
        })
        .await;
    cx.update(|cx| {
        let Some((release, install)) = found else { return false };
        let updater = cx.global_mut::<Updater>();
        if matches!(updater.phase, Phase::Idle | Phase::Failed(_)) {
            updater.phase = Phase::Idle;
            updater.release = newer(&release.version, VERSION).then_some(release);
            updater.install = install;
        }
        cx.refresh_windows();
        true
    })
}

fn download(cx: &mut App) {
    let updater = cx.global_mut::<Updater>();
    let (Some(release), Some(install)) = (updater.release.clone(), updater.install.clone()) else { return };
    if updater.phase != Phase::Idle || release.download.is_none() {
        return;
    }
    updater.phase = Phase::Downloading;
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        let result = cx.background_executor().spawn(async move { stage(&release, &install) }).await;
        cx.update(|cx| {
            let updater = cx.global_mut::<Updater>();
            let restart = updater.restart && result.is_ok();
            updater.restart = restart;
            updater.phase = match result {
                Ok(()) => Phase::Ready,
                Err(error) => Phase::Failed(error),
            };
            cx.refresh_windows();
            if restart {
                crate::actions::request_restart(cx);
            }
        });
    })
    .detach();
}

fn restart(cx: &mut App) {
    let updater = cx.global_mut::<Updater>();
    updater.restart = true;
    match updater.phase {
        Phase::Ready => crate::actions::request_restart(cx),
        Phase::Downloading => {}
        _ => {
            updater.phase = Phase::Idle;
            download(cx);
        }
    }
}

pub fn pending(cx: &App) -> Option<(String, Phase)> {
    let updater = cx.try_global::<Updater>()?;
    let release = updater.release.as_ref()?;
    let shown =
        settings::get(cx).auto_update != AutoUpdate::Off && updater.dismissed.as_ref() != Some(&release.version);
    shown.then(|| (release.version.clone(), updater.phase.clone()))
}

pub fn show(window: &mut Window, cx: &mut App) {
    let Some(updater) = cx.try_global::<Updater>() else { return };
    let Some(release) = updater.release.clone() else {
        let detail = format!("Version {VERSION} is the latest.");
        drop(window.prompt(PromptLevel::Info, "Nucli is up to date", Some(&detail), &["OK"], cx));
        return;
    };
    let installable = updater.install.is_some() && release.download.is_some();
    let note = match &updater.phase {
        Phase::Downloading => "It is downloading and installs when Nucli restarts.".to_string(),
        Phase::Ready => "It is downloaded and installs when Nucli restarts.".to_string(),
        Phase::Failed(error) => format!("The last download failed: {error}"),
        Phase::Idle if installable => "Restart to download, check and install it.".to_string(),
        Phase::Idle => "This copy of Nucli cannot update itself: its folder is not writable or a package manager installed it. Download the new version from the release page.".to_string(),
    };
    let detail = format!("You have {VERSION}. {note}");
    let answers: &'static [&'static str] =
        if installable { &["Restart to Update", "Release Notes", "Later"] } else { &["Release Notes", "Later"] };
    let title = format!("Nucli {} is available", release.version);
    let answer = window.prompt(PromptLevel::Info, &title, Some(&detail), answers, cx);
    cx.spawn(async move |cx| {
        let choice = answer.await.ok().and_then(|choice| answers.get(choice).copied());
        cx.update(|cx| match choice {
            Some("Restart to Update") => restart(cx),
            Some("Release Notes") => cx.open_url(&release.page),
            _ => {
                cx.global_mut::<Updater>().dismissed = Some(release.version.clone());
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

pub fn check_now(window: &mut Window, cx: &mut App) {
    let Some(url) = url() else {
        let detail = "Development builds do not update.";
        drop(window.prompt(PromptLevel::Info, "Updates are off", Some(detail), &["OK"], cx));
        return;
    };
    cx.global_mut::<Updater>().dismissed = None;
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let reached = check(url, true, cx).await;
        let _ = handle.update(cx, |_, window, cx| {
            if reached {
                show(window, cx);
            } else {
                let detail = "GitHub did not answer. Check the connection and try again later.";
                drop(window.prompt(PromptLevel::Warning, "Could not check for updates", Some(detail), &["OK"], cx));
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunch_drops_the_tab_variables() {
        let command = relaunch_command(Path::new("nucli"));
        let envs: Vec<_> = command.get_envs().collect();
        for name in ["NUCLI_ADDRESS", "NUCLI_TOKEN", "NUCLI_TAB"] {
            assert!(envs.contains(&(std::ffi::OsStr::new(name), None)), "{name}");
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nucli-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn compares_versions() {
        assert!(newer("v2.22.0", "2.21.1"));
        assert!(newer("2.21.10", "2.21.9"));
        assert!(newer("3.0.0", "2.99.99"));
        assert!(newer("2.21.1.1", "2.21.1"));
        assert!(!newer("2.21.1", "2.21.1"));
        assert!(!newer("v2.20.9", "2.21.1"));
        assert!(!newer("2.22.0-beta.1", "2.21.1"));
        assert!(!newer("", "2.21.1"));
    }

    #[test]
    fn parses_releases() {
        let json = serde_json::json!({
            "tag_name": "v2.22.0",
            "html_url": "https://github.com/o/r/releases/tag/v2.22.0",
            "assets": [
                {"name": "Nucli-aarch64-apple-darwin.dmg", "browser_download_url": "https://x/a.dmg", "digest": "sha256:ABC1"},
                {"name": "Nucli-aarch64-apple-darwin.dmg.sig", "browser_download_url": "https://x/a.dmg.sig", "digest": "sha256:DEF2"},
                {"name": "Nucli-x86_64-pc-windows-msvc.zip", "browser_download_url": "https://x/c.zip", "digest": "sha256:0123"},
                {"name": "nucli-x86_64-unknown-linux-gnu.tar.gz", "browser_download_url": "https://x/b", "digest": null}
            ]
        });
        let release = parse(&json, "Nucli-aarch64-apple-darwin.dmg").unwrap();
        assert_eq!(release.version, "2.22.0");
        assert_eq!(release.page, "https://github.com/o/r/releases/tag/v2.22.0");
        let download = Download {
            url: "https://x/a.dmg".into(),
            sha256: "abc1".into(),
            signature: Some("https://x/a.dmg.sig".into()),
        };
        assert_eq!(release.download, Some(download));
        let unsigned = Download { url: "https://x/c.zip".into(), sha256: "0123".into(), signature: None };
        assert_eq!(parse(&json, "Nucli-x86_64-pc-windows-msvc.zip").unwrap().download, Some(unsigned));
        assert_eq!(parse(&json, "nucli-x86_64-unknown-linux-gnu.tar.gz").unwrap().download, None);
        assert_eq!(parse(&json, "nucli-aarch64-unknown-linux-gnu.tar.gz").unwrap().download, None);
        assert!(parse(&serde_json::json!({"message": "API rate limit exceeded"}), "x").is_none());
        assert!(asset().contains(std::env::consts::ARCH));
    }

    #[test]
    fn verifies_checksums() {
        let dir = scratch("hash");
        let file = dir.join("archive");
        write(&file, "abc");
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256(&file).unwrap(), digest);
        assert!(verified(&file, digest));
        assert!(!verified(&file, &digest.replace('b', "c")));
        assert!(!verified(&dir.join("missing"), digest));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn verifies_signatures() {
        use ring::rand::SystemRandom;
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let pair = || {
            Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap()
        };
        let (pair, other) = (pair(), pair());
        let key = pair.public_key().as_ref();
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let dir = scratch("sign");
        let sig = dir.join("archive.sig");
        std::fs::write(&sig, pair.sign(format!("2.22.0 {sha}").as_bytes())).unwrap();
        assert_eq!(signed("2.22.0", sha, &sig, key), Ok(()));
        assert_eq!(signed("2.23.0", sha, &sig, key), Err("the download is not signed as version 2.23.0".into()));
        assert!(signed("2.22.0", &sha.replace('b', "c"), &sig, key).is_err());
        assert!(signed("2.22.0", sha, &sig, other.public_key().as_ref()).is_err());
        let mut bad = std::fs::read(&sig).unwrap();
        bad[0] ^= 1;
        std::fs::write(&sig, &bad).unwrap();
        assert!(signed("2.22.0", sha, &sig, key).is_err());
        std::fs::write(&sig, other.sign(format!("2.22.0 {sha}").as_bytes())).unwrap();
        assert!(signed("2.22.0", sha, &sig, key).is_err());
        std::fs::remove_file(&sig).unwrap();
        assert_eq!(signed("2.22.0", sha, &sig, key), Err("the download has no signature".into()));
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(KEY).unwrap().len(), 32);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picks_files_to_replace() {
        let dir = scratch("pick");
        let (new, root) = (dir.join("new"), dir.join("root"));
        write(&new.join("nucli"), "new");
        write(&new.join("LICENSE"), "new");
        write(&new.join("grammars/rust.dll"), "new");
        write(&root.join("nucli"), "old");
        let mut existing = replacements(&new, &root, false);
        existing.sort();
        assert_eq!(existing, vec![(new.join("nucli"), root.join("nucli"))]);
        assert_eq!(replacements(&new, &root, true).len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn swaps_files_and_rolls_back() {
        let dir = scratch("swap");
        let (new, root, old) = (dir.join("new"), dir.join("root"), dir.join("old"));
        write(&new.join("nucli.exe"), "new exe");
        write(&new.join("grammars/rust.dll"), "new dll");
        write(&root.join("nucli.exe"), "old exe");
        write(&root.join("grammars/rust.dll"), "old dll");
        let pairs = replacements(&new, &root, true);
        let mut broken = pairs.clone();
        broken.push((new.join("missing"), root.join("other")));
        assert!(swap(&broken, &old).is_err());
        assert_eq!(read(&root.join("nucli.exe")), "old exe");
        assert_eq!(read(&root.join("grammars/rust.dll")), "old dll");
        assert_eq!(read(&new.join("nucli.exe")), "new exe");
        swap(&pairs, &old).unwrap();
        assert_eq!(read(&root.join("nucli.exe")), "new exe");
        assert_eq!(read(&root.join("grammars/rust.dll")), "new dll");
        assert_eq!(files(&old).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn swaps_a_bundle() {
        let dir = scratch("bundle");
        let (new, old) = (dir.join("new/Nucli.app"), dir.join("old"));
        let target = dir.join("Applications/Nucli.app");
        write(&new.join("Contents/MacOS/nucli"), "new");
        write(&target.join("Contents/MacOS/nucli"), "old");
        write(&target.join("Contents/Resources/gone"), "old");
        swap(&[(new.clone(), target.clone())], &old).unwrap();
        assert_eq!(read(&target.join("Contents/MacOS/nucli")), "new");
        assert!(!target.join("Contents/Resources/gone").exists());
        assert_eq!(read(&old.join("0/Contents/MacOS/nucli")), "old");
        let _ = std::fs::remove_dir_all(dir);
    }
}
