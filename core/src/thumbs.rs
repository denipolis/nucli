use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Global, Image, ImageSource, RenderImage, Window};

use crate::page::draw;

const BUDGET: usize = 64 * 1024 * 1024;
const LARGEST: u64 = 100 * 1024 * 1024;
const REST: Duration = Duration::from_secs(10);

type Key = (u64, u32, u32);

struct Thumb {
    image: Option<Arc<RenderImage>>,
    used: Instant,
}

#[derive(Default)]
struct Thumbs(RefCell<HashMap<Key, Thumb>>);

impl Global for Thumbs {}

pub fn picture(image: Arc<Image>, width: f32, height: f32) -> ImageSource {
    source(image.id(), width, height, move |width, height| draw::small(image.bytes(), width, height).ok())
}

pub fn file(path: &Path, width: f32, height: f32) -> ImageSource {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let path: Arc<Path> = path.into();
    source(hasher.finish(), width, height, move |width, height| {
        if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg")) {
            return draw::picture(&path).ok().map(|drawing| drawing.image);
        }
        std::fs::metadata(&path).ok().filter(|meta| meta.is_file() && meta.len() <= LARGEST)?;
        draw::small(&std::fs::read(&path).ok()?, width, height).ok()
    })
}

fn source(
    id: u64,
    width: f32,
    height: f32,
    draw: impl Fn(u32, u32) -> Option<Arc<RenderImage>> + Clone + Send + Sync + 'static,
) -> ImageSource {
    let look = move |window: &mut Window, cx: &mut App| {
        let pixels = |length: f32| (length * window.scale_factor()).ceil().max(1.0) as u32;
        find((id, pixels(width), pixels(height)), draw.clone(), cx).map(Ok)
    };
    look.into()
}

fn find(
    key: Key,
    draw: impl Fn(u32, u32) -> Option<Arc<RenderImage>> + Send + 'static,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    if !cx.has_global::<Thumbs>() {
        cx.set_global(Thumbs::default());
    }
    let mut thumbs = cx.global::<Thumbs>().0.borrow_mut();
    if let Some(thumb) = thumbs.get_mut(&key) {
        thumb.used = Instant::now();
        return thumb.image.clone();
    }
    thumbs.insert(key, Thumb { image: None, used: Instant::now() });
    drop(thumbs);
    let drawn = cx.background_executor().spawn(async move { draw(key.1, key.2) });
    cx.spawn(async move |cx| {
        let image = drawn.await;
        cx.update(|cx| {
            let mut thumbs = cx.global::<Thumbs>().0.borrow_mut();
            thumbs.insert(key, Thumb { image, used: Instant::now() });
            let spare: Vec<_> =
                spare(&thumbs, BUDGET, Instant::now()).iter().filter_map(|key| thumbs.remove(key)?.image).collect();
            drop(thumbs);
            for image in spare {
                cx.drop_image(image, None);
            }
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

fn weight(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0 as usize * size.height.0 as usize * 4
}

fn spare(thumbs: &HashMap<Key, Thumb>, budget: usize, now: Instant) -> Vec<Key> {
    let mut held: Vec<(Instant, Key, usize)> =
        thumbs.iter().filter_map(|(key, thumb)| Some((thumb.used, *key, weight(thumb.image.as_ref()?)))).collect();
    held.sort_unstable();
    let mut total: usize = held.iter().map(|(_, _, bytes)| bytes).sum();
    let mut spare = Vec::new();
    for (used, key, bytes) in held {
        if total <= budget || now.duration_since(used) < REST {
            break;
        }
        total -= bytes;
        spare.push(key);
    }
    spare
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(width, height).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_picture_takes_only_the_room_it_is_shown_in() {
        let small = draw::small(&png(2000, 1000), 480, 320).unwrap();
        assert_eq!((small.size(0).width.0, small.size(0).height.0), (480, 240));
        let same = draw::small(&png(30, 20), 480, 320).unwrap();
        assert_eq!((same.size(0).width.0, same.size(0).height.0), (30, 20));
        assert!(draw::small(b"no picture", 480, 320).is_err());
    }

    #[test]
    fn pictures_out_of_view_go_first_and_only_above_the_budget() {
        let start = Instant::now();
        let image = draw::small(&png(10, 10), 10, 10).unwrap();
        let thumb = |after: u64| Thumb { image: Some(image.clone()), used: start + Duration::from_secs(after) };
        let mut thumbs: HashMap<Key, Thumb> = (0..5).map(|at| ((at, 10, 10), thumb(at))).collect();
        thumbs.insert((9, 10, 10), Thumb { image: None, used: start });
        let later = start + Duration::from_secs(60);
        assert_eq!(spare(&thumbs, 2000, later), []);
        assert_eq!(spare(&thumbs, 1000, later), [(0, 10, 10), (1, 10, 10), (2, 10, 10)]);
        assert_eq!(spare(&thumbs, 0, start + Duration::from_secs(11)), [(0, 10, 10), (1, 10, 10)]);
    }
}
