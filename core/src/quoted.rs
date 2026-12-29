pub fn unquote(word: &str) -> String {
    match word.strip_prefix('\'').and_then(|word| word.strip_suffix('\'')) {
        Some(inner) => inner.replace("'\\''", "'"),
        None => word.to_string(),
    }
}

pub fn typed(path: &str, shell: Option<&str>) -> String {
    let windows = matches!(path.as_bytes(), [_, b':', b'/' | b'\\', ..] | [b'\\', b'\\', ..]);
    let quoted = |path: &str| format!("'{}'", path.replace('\'', "'\\''"));
    if !windows {
        return quoted(path);
    }
    let path: String = path.chars().filter(|letter| *letter != '"' && !letter.is_control()).collect();
    match shell {
        Some("cmd") => format!("\"{path}\""),
        None if !path.contains(['$', '`', '\u{201c}', '\u{201d}', '\u{201e}']) => format!("\"{path}\""),
        Some("pwsh" | "powershell") | None => {
            let twice = |letter: char| match letter {
                '\'' | '\u{2018}'..='\u{201b}' => vec![letter; 2],
                _ => vec![letter],
            };
            format!("'{}'", path.chars().flat_map(twice).collect::<String>())
        }
        Some(_) => quoted(&path),
    }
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
        for shell in [None, Some("cmd")] {
            assert_eq!(typed("C:\\it's here\\a.png", shell), "\"C:\\it's here\\a.png\"");
            assert_eq!(typed("\\\\shed\\a.png", shell), "\"\\\\shed\\a.png\"");
        }
        assert_eq!(typed("C:\\it's here\\a.png", Some("bash")), "'C:\\it'\\''s here\\a.png'");
        for shell in [None, Some("cmd"), Some("pwsh"), Some("bash")] {
            assert_eq!(typed("/tmp/it's/a.png", shell), "'/tmp/it'\\''s/a.png'");
        }
        assert_eq!(unquote(&typed("/tmp/it's/a.png", None)), "/tmp/it's/a.png");
    }

    #[test]
    fn a_file_name_of_windows_runs_nothing_in_its_shell() {
        for shell in [None, Some("pwsh"), Some("powershell")] {
            assert_eq!(typed("C:\\$(beds).txt", shell), "'C:\\$(beds).txt'");
            assert_eq!(typed("C:\\a\u{201d};beds;\u{201c}.txt", shell), "'C:\\a\u{201d};beds;\u{201c}.txt'");
            assert_eq!(typed("C:\\$\u{2019};beds;'.txt", shell), "'C:\\$\u{2019}\u{2019};beds;''.txt'");
        }
        assert_eq!(typed("C:\\$(beds)&beds.txt", Some("cmd")), "\"C:\\$(beds)&beds.txt\"");
        assert_eq!(typed("C:\\$(beds)&beds.txt", Some("bash")), "'C:\\$(beds)&beds.txt'");
        assert_eq!(typed("C:\\a\" & beds\r\n", Some("cmd")), "\"C:\\a & beds\"");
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
