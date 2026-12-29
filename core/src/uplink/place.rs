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

pub fn under(root: &Path, relative: &str) -> PathBuf {
    match split(root) {
        Some((key, raw)) => path(&key, &format!("{}/{relative}", raw.trim_end_matches(['/', '\\']))),
        None => root.join(relative),
    }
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
    let text = path.to_string_lossy();
    let windows = text.starts_with("\\\\") || text.get(1..3) == Some(":\\");
    if windows { text.replace('/', "\\") } else { text.into_owned() }
}

pub fn owner(path: &Path) -> Option<Key> {
    let (mut path, mut owner) = (path.to_path_buf(), None);
    while let Some((key, inner)) = split(&path).map(|(key, raw)| (key, PathBuf::from(raw))) {
        (path, owner) = (inner, Some(key));
    }
    owner
}

pub fn short(path: &Path) -> String {
    let plain = plain(path);
    let parts: Vec<&str> = plain.splitn(4, ['/', '\\']).collect();
    let home = match parts[..] {
        ["", "Users" | "home", _] | ["", "Users" | "home", _, _] => true,
        [drive, "Users", _] | [drive, "Users", _, _] => drive.ends_with(':'),
        _ => false,
    };
    match (home, parts.get(3)) {
        (true, None) => "~".into(),
        (true, Some(rest)) => format!("~{}{rest}", if parts[0].is_empty() { '/' } else { '\\' }),
        _ => plain,
    }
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
    fn the_home_folder_of_another_computer_shows_as_a_tilde() {
        let shown = |raw: &str| short(&path(&[7; 32], raw));
        assert_eq!((shown("/Users/mira/web"), shown("/home/mira")), ("~/web".to_string(), "~".to_string()));
        assert_eq!(
            (shown("C:\\Users\\mira\\a\\b"), shown("/srv/web")),
            ("~\\a\\b".to_string(), "/srv/web".to_string())
        );
    }

    #[test]
    fn a_folder_of_another_computer_keeps_its_place_in_its_path() {
        let (studio, tower) = ([7; 32], [9; 32]);
        let web = path(&studio, "/work/web");
        assert_eq!(split(&web), Some((studio, "/work/web")));
        assert_ne!(web, PathBuf::from("/work/web"));
        assert!(!web.is_absolute() && !web.exists());
        assert_eq!((name(&web), plain(&web)), ("web".to_string(), "/work/web".to_string()));
        assert_eq!(name(&path(&tower, "C:\\work\\shop")), "shop");
        assert_eq!(plain(&path(&tower, "C:\\work\\shop/src/till.rs")), "C:\\work\\shop\\src\\till.rs");
        let relayed = path(&tower, &web.to_string_lossy());
        for file in ["/home/mira/key", "C:\\key", "src/key"] {
            assert_eq!(owner(&under(&web, file)), Some(studio), "{file}");
            assert_eq!(owner(&under(&relayed, file)), Some(studio), "{file}");
        }
        assert_eq!(plain(&under(&web, "src/key")), "/work/web/src/key");
        assert_eq!(under(Path::new("/work"), "src/key"), Path::new("/work").join("src/key"));
        assert_eq!(split(&relayed), Some((tower, web.to_str().unwrap())));
        assert_eq!(plain(&relayed), "/work/web");
        assert_eq!((owner(&relayed), owner(&web), owner(Path::new("/work"))), (Some(studio), Some(studio), None));
        assert_eq!(split(Path::new("/work/web")), None);
        assert_eq!(split(Path::new("uplink:nope//work")), None);
    }
}
