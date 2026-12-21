use crate::paths;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(5);
const QUIT_WAIT: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_millis(100);

static HELD: OnceLock<File> = OnceLock::new();
pub static LEAVING: AtomicBool = AtomicBool::new(false);

pub const QUITTING: &str = "Nucli is quitting.";

pub fn is_leaving() -> bool {
    LEAVING.load(Ordering::SeqCst)
}

pub fn quit(cx: &mut gpui::App) {
    LEAVING.store(true, Ordering::SeqCst);
    cx.quit();
}

pub fn restart(cx: &mut gpui::App) {
    LEAVING.store(true, Ordering::SeqCst);
    cx.restart();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handoff {
    Opened,
    Quitting,
    Unreachable,
}

#[derive(Debug)]
pub enum Taken {
    Owner(File),
    HandedOff,
}

pub fn acquire(folders: &[PathBuf]) -> Result<bool, String> {
    let path = paths::data_dir().join("lock");
    std::fs::create_dir_all(paths::data_dir())
        .map_err(|error| format!("Could not create Nucli's data folder: {error}"))?;
    match take(&path, WAIT, || crate::cli::hand_off(folders))? {
        Taken::Owner(file) => {
            let _ = HELD.set(file);
            Ok(true)
        }
        Taken::HandedOff => Ok(false),
    }
}

pub fn take(path: &Path, wait: Duration, mut hand_off: impl FnMut() -> Handoff) -> Result<Taken, String> {
    let mut deadline = Instant::now() + wait;
    loop {
        let error = match OpenOptions::new().create(true).truncate(false).write(true).open(path) {
            Ok(file) => match file.try_lock() {
                Ok(()) => return Ok(Taken::Owner(file)),
                Err(std::fs::TryLockError::WouldBlock) => "Nucli is already running but did not answer.".into(),
                Err(std::fs::TryLockError::Error(error)) => format!("Could not acquire Nucli's instance lock: {error}"),
            },
            Err(error) => format!("Could not open Nucli's instance lock: {error}"),
        };
        match hand_off() {
            Handoff::Opened => return Ok(Taken::HandedOff),
            Handoff::Quitting => deadline = deadline.max(Instant::now() + QUIT_WAIT.max(wait)),
            Handoff::Unreachable => {}
        }
        if Instant::now() >= deadline {
            return Err(error);
        }
        std::thread::sleep(RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("nucli-lock-{name}-{}", std::process::id()))
    }

    #[test]
    fn allows_one_owner_and_frees_the_lock_when_it_ends() {
        let path = scratch("owner");
        let first = take(&path, Duration::ZERO, || Handoff::Unreachable).unwrap();
        assert!(matches!(first, Taken::Owner(_)));
        assert!(take(&path, Duration::ZERO, || Handoff::Unreachable).is_err());
        assert!(matches!(take(&path, Duration::ZERO, || Handoff::Opened).unwrap(), Taken::HandedOff));
        let mut tries = 0;
        let waited = take(&path, Duration::from_secs(1), || {
            tries += 1;
            if tries == 3 { Handoff::Opened } else { Handoff::Unreachable }
        });
        assert!(matches!(waited.unwrap(), Taken::HandedOff));
        drop(first);
        let again = take(&path, Duration::from_secs(5), || Handoff::Unreachable).unwrap();
        assert!(matches!(again, Taken::Owner(_)));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn keeps_waiting_while_the_owner_quits_and_then_takes_over() {
        let path = scratch("quit");
        let owner = take(&path, Duration::ZERO, || Handoff::Unreachable).unwrap();
        let mut owner = Some(owner);
        let mut tries = 0;
        let taken = take(&path, Duration::from_millis(300), || {
            tries += 1;
            if tries == 6 {
                owner = None;
            }
            Handoff::Quitting
        })
        .unwrap();
        assert!(owner.is_none());
        assert!(tries >= 6);
        assert!(matches!(taken, Taken::Owner(_)));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn an_unavailable_instance_lock_cannot_start_a_second_process() {
        let path = scratch("unavailable");
        std::fs::create_dir(&path).unwrap();
        assert!(take(&path, Duration::ZERO, || Handoff::Unreachable).is_err());
        assert!(matches!(take(&path, Duration::ZERO, || Handoff::Opened).unwrap(), Taken::HandedOff));
        std::fs::remove_dir(path).unwrap();
    }
}
