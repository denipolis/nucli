pub mod boxes;
pub mod keys;
pub mod render;

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::Processor;

#[derive(Clone)]
pub enum Feed {
    Start { cols: usize, rows: usize },
    Bytes { local: bool, data: Vec<u8> },
    Size { cols: usize, rows: usize },
    Flush,
    Receipt(Arc<dyn Send + Sync>),
}

pub const HOLD: &str = "\x1b[?2026h";
pub const SHOW: &str = "\x1b[?2026l";

pub fn spawn_mirror<T: EventListener + Send + 'static>(
    term: Arc<FairMutex<Term<T>>>,
    mut resize: impl FnMut(&mut Term<T>, usize, usize) + Send + 'static,
    mut fed: impl FnMut(&Feed) + Send + 'static,
) -> Sender<Feed> {
    let (feeds, received) = channel::<Feed>();
    std::thread::spawn(move || {
        let mut reader: Processor = Processor::new();
        let mut local: Processor = Processor::new();
        let (mut fresh, mut scrolled) = (None, 0);
        while let Ok(feed) = received.recv() {
            if matches!(feed, Feed::Receipt(_)) {
                continue;
            }
            let mut term = term.lock();
            if !matches!(feed, Feed::Start { .. })
                && let Some((cols, rows)) = fresh.take()
            {
                scrolled = term.grid().display_offset().max(scrolled);
                resize(&mut term, cols, rows);
                reader = Processor::new();
                local = Processor::new();
                if matches!(&feed, Feed::Bytes { data, .. } if data.starts_with(HOLD.as_bytes())) {
                    reader.advance(&mut *term, HOLD.as_bytes());
                }
                reader.advance(&mut *term, b"\x1bc");
            }
            match &feed {
                Feed::Start { cols, rows } => fresh = Some((*cols, *rows)),
                Feed::Bytes { local: true, data } => local.advance(&mut *term, data),
                Feed::Bytes { local: false, data } => reader.advance(&mut *term, data),
                Feed::Size { cols, rows } => resize(&mut term, *cols, *rows),
                Feed::Flush => reader.stop_sync(&mut *term),
                Feed::Receipt(_) => {}
            }
            if scrolled > 0 && fresh.is_none() && reader.sync_bytes_count() == 0 {
                term.scroll_display(Scroll::Delta(std::mem::take(&mut scrolled) as i32));
            }
            drop(term);
            fed(&feed);
        }
    });
    feeds
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;

    #[test]
    fn mirror_rebuilds_the_screen_from_feeds() {
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &TermSize::new(10, 3), VoidListener)));
        let (done, fed) = channel();
        let feeds = spawn_mirror(
            term.clone(),
            |term, cols, rows| term.resize(TermSize::new(cols, rows)),
            move |feed| done.send(matches!(feed, Feed::Bytes { local: false, .. })).unwrap(),
        );
        feeds.send(Feed::Bytes { local: false, data: b"stale".to_vec() }).unwrap();
        feeds.send(Feed::Start { cols: 20, rows: 4 }).unwrap();
        feeds.send(Feed::Bytes { local: false, data: b"hi\r\nthere".to_vec() }).unwrap();
        feeds.send(Feed::Bytes { local: true, data: b"!".to_vec() }).unwrap();
        assert_eq!(fed.iter().take(4).collect::<Vec<_>>(), [true, false, true, false]);
        let term = term.lock();
        assert_eq!((term.columns(), term.screen_lines()), (20, 4));
        let row = |line: i32| -> String {
            (0..20).map(|column| term.grid()[Point::new(Line(line), Column(column))].c).collect::<String>()
        };
        assert_eq!(row(0).trim_end(), "hi");
        assert_eq!(row(1).trim_end(), "there!");
    }

    #[test]
    fn a_fresh_copy_takes_the_place_of_the_old_one_when_it_is_whole() {
        let config = Config { scrolling_history: 100, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &TermSize::new(20, 4), VoidListener)));
        let (done, applied) = channel();
        let feeds = spawn_mirror(term.clone(), |_, _, _| {}, move |_| done.send(()).unwrap());
        let give = |feed: Feed| {
            feeds.send(feed).unwrap();
            applied.recv().unwrap();
            let term = term.lock();
            let row = &term.grid()[Line(0)];
            ((0..5).map(|column| row[Column(column)].c).collect::<String>(), term.grid().display_offset())
        };
        let output = |text: String| Feed::Bytes { local: false, data: text.into_bytes() };
        give(Feed::Start { cols: 20, rows: 4 });
        give(output(format!("{HOLD}{}old{SHOW}", "past\r\n".repeat(10))));
        term.lock().scroll_display(Scroll::Delta(3));
        let old = ("past ".to_string(), 3);
        assert_eq!(give(Feed::Start { cols: 20, rows: 4 }), old);
        assert_eq!(give(output(format!("{HOLD}{}", "news\r\n".repeat(20)))), old);
        assert_eq!(give(output(format!("end{SHOW}"))), ("news ".to_string(), 3));
    }
}
