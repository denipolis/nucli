use std::path::Path;

use serde::{Deserialize, Serialize};

pub const FOLDER: &str = "nucli-uplink";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Attached {
    pub id: String,
    pub name: String,
    pub size: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub width: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

impl Attached {
    pub fn valid(&self) -> bool {
        self.id.len() == 32
            && self.id.bytes().all(|byte| byte.is_ascii_hexdigit())
            && crate::uplink::transfer::valid_name(&self.name)
    }

    pub fn place(&self) -> String {
        format!("{}/{}", self.id, self.name)
    }

    pub fn is_picture(&self) -> bool {
        self.width > 0 && self.height > 0
    }

    pub fn fit(&self, width: f32, height: f32) -> (f32, f32) {
        let scale = (width / self.width.max(1) as f32).min(height / self.height.max(1) as f32).min(1.0);
        ((self.width as f32 * scale).round().max(1.0), (self.height as f32 * scale).round().max(1.0))
    }
}

pub fn split(path: &str) -> Option<(String, String)> {
    let (dir, name) = split_last(path)?;
    let (root, folder) = split_last(dir)?;
    let kept = Path::new(root).file_name().is_some_and(|name| name == FOLDER) || root.ends_with("\\nucli-uplink");
    kept.then(|| (root.to_string(), format!("{folder}/{name}")))
}

fn split_last(path: &str) -> Option<(&str, &str)> {
    let index = path.rfind(['/', '\\'])?;
    Some((&path[..index], &path[index + 1..]))
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_file_is_known_by_its_path_on_every_system() {
        let found = |root: &str, path: &str| Some((root.to_string(), path.to_string()));
        assert_eq!(split("/T/nucli-uplink/abc/p.jpg"), found("/T/nucli-uplink", "abc/p.jpg"));
        assert_eq!(split("C:\\data\\nucli-uplink\\abc\\p.jpg"), found("C:\\data\\nucli-uplink", "abc/p.jpg"));
        assert_eq!(split("nucli-uplink/abc/p.jpg"), found("nucli-uplink", "abc/p.jpg"));
        assert_eq!(split("/T/nucli-uplink/abc"), None);
        assert_eq!(split("/T/other/abc/p.jpg"), None);
    }

    #[test]
    fn only_plain_names_are_files_of_a_question() {
        let file = |id: &str, name: &str| Attached { id: id.into(), name: name.into(), ..Default::default() };
        let id = "0123456789abcdef0123456789abcdef";
        assert!(file(id, "pond.png").valid());
        for (id, name) in [("..", "pond.png"), (id, "../pond.png"), (id, ""), ("", "pond.png")] {
            assert!(!file(id, name).valid(), "{id} {name}");
        }
        let wide = Attached { width: 3000, height: 1000, ..file(id, "pond.png") };
        assert_eq!(wide.fit(300.0, 300.0), (300.0, 100.0));
    }
}
