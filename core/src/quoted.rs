pub fn unquote(word: &str) -> String {
    match word.strip_prefix('\'').and_then(|word| word.strip_suffix('\'')) {
        Some(inner) => inner.replace("'\\''", "'"),
        None => word.to_string(),
    }
}

pub fn typed(path: &str) -> String {
    let windows = matches!(path.as_bytes(), [_, b':', b'/' | b'\\', ..] | [b'\\', b'\\', ..]);
    if windows { format!("\"{path}\"") } else { format!("'{}'", path.replace('\'', "'\\''")) }
}

pub fn end(text: &str) -> Option<usize> {
    let mut at = text.strip_prefix('\'').map(|_| 1)?;
    loop {
        let close = at + text[at..].find('\'')?;
        if !text[close..].starts_with("'\\''") {
            return Some(close + 1);
        }
        at = close + 4;
    }
}

pub fn path(text: &str) -> Option<usize> {
    let word = &text[..end(text)?];
    let absolute = matches!(word.as_bytes(), [_, b'/', ..] | [_, _, b':', b'/' | b'\\', ..]);
    (absolute && word.contains(' ') && !word.contains('\n')).then_some(word.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_a_path_the_way_its_shell_reads_it() {
        assert_eq!(typed("C:\\it's here\\a.png"), "\"C:\\it's here\\a.png\"");
        assert_eq!(typed("\\\\shed\\a.png"), "\"\\\\shed\\a.png\"");
        assert_eq!(typed("/tmp/it's/a.png"), "'/tmp/it'\\''s/a.png'");
        assert_eq!(unquote(&typed("/tmp/it's/a.png")), "/tmp/it's/a.png");
    }

    #[test]
    fn finds_a_quoted_path_with_spaces() {
        let file = "'/tmp/a b/it'\\''s.mp4'";
        assert_eq!(path(&format!("{file} and more")), Some(file.len()));
        assert_eq!(unquote(file), "/tmp/a b/it's.mp4");
        assert_eq!(unquote("/tmp/x.png"), "/tmp/x.png");
        assert_eq!(path("'C:\\a b\\c.mp4'"), Some(14));
        for text in ["'/tmp/x.mp4'", "'two words'", "'/tmp/a b", "'/tmp/a\nb c'", "/tmp/a b", "", "'", "''"] {
            assert_eq!(path(text), None, "{text}");
        }
    }
}
