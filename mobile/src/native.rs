use futures::channel::mpsc::UnboundedSender;

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub enum Told {
    Part(u64, u64),
    Ended(Option<String>),
}

#[cfg(target_os = "ios")]
mod ios {
    use std::path::Path;

    use block2::{DynBlock, RcBlock};
    use objc2_foundation::NSString;

    use super::{Told, UnboundedSender};

    unsafe extern "C" {
        fn nucli_play_film(
            film: u64,
            name: &NSString,
            size: i64,
            ask: &DynBlock<dyn Fn(i64, i64)>,
            ended: &DynBlock<dyn Fn(*const NSString)>,
        ) -> bool;
        fn nucli_film_part(film: u64, from: i64, bytes: *const u8, count: usize);
        fn nucli_film_stop(film: u64, reason: &NSString);
        fn nucli_show_file(path: &NSString) -> bool;
    }

    pub fn play(film: u64, name: &str, size: u64, tell: UnboundedSender<Told>) -> bool {
        let last = tell.clone();
        let ask = RcBlock::new(move |from: i64, count: i64| {
            let _ = tell.unbounded_send(Told::Part(from as u64, count as u64));
        });
        let ended = RcBlock::new(move |reason: *const NSString| {
            let reason = unsafe { reason.as_ref() }.map(|reason| reason.to_string());
            let _ = last.unbounded_send(Told::Ended(reason));
        });
        unsafe { nucli_play_film(film, &NSString::from_str(name), size as i64, &ask, &ended) }
    }

    pub fn part(film: u64, from: u64, bytes: &[u8]) {
        unsafe { nucli_film_part(film, from as i64, bytes.as_ptr(), bytes.len()) }
    }

    pub fn stop(film: u64, reason: &str) {
        unsafe { nucli_film_stop(film, &NSString::from_str(reason)) }
    }

    pub fn show(path: &Path) -> bool {
        unsafe { nucli_show_file(&NSString::from_str(&path.to_string_lossy())) }
    }
}

#[cfg(target_os = "ios")]
pub use ios::{part, play, show, stop};

#[cfg(not(target_os = "ios"))]
mod other {
    use super::{Told, UnboundedSender};

    pub fn play(_: u64, _: &str, _: u64, tell: UnboundedSender<Told>) -> bool {
        tell.unbounded_send(Told::Ended(Some("Videos play on the phone only.".into()))).is_ok()
    }

    pub fn part(_: u64, _: u64, _: &[u8]) {}

    pub fn stop(_: u64, _: &str) {}

    pub fn show(_: &std::path::Path) -> bool {
        false
    }
}

#[cfg(not(target_os = "ios"))]
pub use other::{part, play, show, stop};
