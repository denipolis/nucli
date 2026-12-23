use gpui::{App, Global};

#[derive(Default)]
struct Awake {
    chosen: bool,
    working: bool,
    hold: Option<Hold>,
}

impl Global for Awake {}

impl Awake {
    fn sync(&mut self) {
        let wanted = self.chosen || self.working;
        if wanted != self.hold.is_some() {
            self.hold = wanted.then(Hold::new).flatten();
        }
        self.chosen &= self.hold.is_some();
    }
}

pub fn is_on(cx: &App) -> bool {
    cx.try_global::<Awake>().is_some_and(|awake| awake.chosen)
}

pub fn is_held(cx: &App) -> bool {
    cx.try_global::<Awake>().is_some_and(|awake| awake.hold.is_some())
}

pub fn restore(cx: &mut App) {
    if crate::persist::StateFile::read().is_some_and(|state| state.keep_awake) {
        let awake = cx.default_global::<Awake>();
        awake.chosen = true;
        awake.sync();
    }
}

pub fn follow(working: bool, cx: &mut App) {
    if working != cx.try_global::<Awake>().is_some_and(|awake| awake.working) {
        let awake = cx.default_global::<Awake>();
        awake.working = working;
        awake.sync();
        cx.refresh_windows();
    }
}

pub fn toggle(cx: &mut App) {
    set(!is_on(cx), cx);
}

pub fn set(enabled: bool, cx: &mut App) -> bool {
    if enabled == is_on(cx) {
        return true;
    }
    let awake = cx.default_global::<Awake>();
    awake.chosen = enabled;
    awake.sync();
    if enabled != is_on(cx) {
        return false;
    }
    crate::store::store(cx).update(cx, |store, cx| {
        store.schedule_save(cx);
        cx.notify();
    });
    cx.refresh_windows();
    true
}

#[cfg(target_os = "macos")]
const COMMAND: [&str; 3] = ["/usr/bin/caffeinate", "-i", "/bin/cat"];

#[cfg(all(unix, not(target_os = "macos")))]
const COMMAND: [&str; 5] = ["systemd-inhibit", "--what=idle:sleep", "--who=Nucli", "--why=Keep awake", "cat"];

#[cfg(unix)]
struct Hold(std::process::Child);

#[cfg(unix)]
impl Hold {
    fn new() -> Option<Self> {
        use std::process::{Command, Stdio};
        let [program, args @ ..] = COMMAND;
        Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
            .map(Hold)
    }
}

#[cfg(unix)]
impl Drop for Hold {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(windows)]
struct Hold;

#[cfg(windows)]
impl Hold {
    fn new() -> Option<Self> {
        use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
        (unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) }.0 != 0).then_some(Hold)
    }
}

#[cfg(windows)]
impl Drop for Hold {
    fn drop(&mut self) {
        use windows::Win32::System::Power::{ES_CONTINUOUS, SetThreadExecutionState};
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}
