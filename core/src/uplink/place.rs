use std::path::{Path, PathBuf};

use super::wire::{self, Key};

pub const MIRROR: &str = "uplink:";

pub fn path(key: &Key, raw: &str) -> PathBuf {
    PathBuf::from(format!("{MIRROR}{}/{raw}", wire::encode_key(key)))
}

pub fn split(path: &Path) -> Option<(Key, &str)> {
    let (key, raw) = path.to_str()?.strip_prefix(MIRROR)?.split_once('/')?;
    Some((wire::decode_key(key)?, raw))
}

pub fn is_away(path: &Path) -> bool {
    split(path).is_some()
}

pub fn raw(path: &Path) -> String {
    match split(path) {
        Some((_, raw)) => raw.to_string(),
        None => path.to_string_lossy().into_owned(),
    }
}

pub fn plain(path: &Path) -> String {
    let mut path = path.to_path_buf();
    while let Some(inner) = split(&path).map(|(_, raw)| PathBuf::from(raw)) {
        path = inner;
    }
    path.to_string_lossy().into_owned()
}

pub fn name(path: &Path) -> String {
    let plain = plain(path);
    let trimmed = plain.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_another_computer_keeps_its_place_in_its_path() {
        let (studio, tower) = ([7; 32], [9; 32]);
        let web = path(&studio, "/work/web");
        assert_eq!(split(&web), Some((studio, "/work/web")));
        assert_ne!(web, PathBuf::from("/work/web"));
        assert!(!web.is_absolute() && !web.exists());
        assert_eq!((name(&web), plain(&web)), ("web".to_string(), "/work/web".to_string()));
        assert_eq!(name(&path(&tower, "C:\\work\\shop")), "shop");
        let relayed = path(&tower, &web.to_string_lossy());
        assert_eq!(split(&relayed), Some((tower, web.to_str().unwrap())));
        assert_eq!(plain(&relayed), "/work/web");
        assert_eq!(split(Path::new("/work/web")), None);
        assert_eq!(split(Path::new("uplink:nope//work")), None);
    }
}
