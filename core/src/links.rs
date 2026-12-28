use std::ops::Range;

use crate::quoted;

const BACK: usize = 4;
const FORWARD: usize = 12;

fn is_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | '\0')
}

pub fn tokens(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut found = Vec::new();
    let mut start = None;
    let mut quoted = 0;
    for (index, character) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        if index < quoted {
            continue;
        }
        if let (None, Some(length)) = (start, quoted::path(&text[index..])) {
            quoted = index + length;
            found.push((index..quoted, &text[index..quoted]));
            continue;
        }
        match (start, is_boundary(character)) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                let token = &text[from..index];
                let trimmed = token.trim_start_matches(['(', '[', '{']);
                let begin = from + token.len() - trimmed.len();
                let trimmed = trimmed.trim_end_matches([')', ']', '}', '.', ',', ';', ':', '!', '?', '…']);
                if !trimmed.is_empty() {
                    found.push((begin..begin + trimmed.len(), trimmed));
                }
                start = None;
            }
            _ => {}
        }
    }
    found
}

pub fn is_address(token: &str) -> bool {
    ["http://", "https://", "ftp://", "mailto:"].iter().any(|scheme| token.starts_with(scheme))
        && !token.contains(char::is_whitespace)
}

fn is_rooted(token: &str) -> bool {
    let token = token.strip_prefix('@').unwrap_or(token);
    let drive = token
        .as_bytes()
        .get(..3)
        .is_some_and(|drive| drive[0].is_ascii_alphabetic() && drive[1] == b':' && matches!(drive[2], b'/' | b'\\'));
    drive || ["/", "~/", "\\\\"].iter().any(|root| token.starts_with(root))
}

pub fn might_be_target(token: &str) -> bool {
    if is_address(token) || token.starts_with("file://") {
        return true;
    }
    let (path, _) = split_position(token);
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.');
    let named = extension.is_some_and(|(stem, extension)| {
        !stem.is_empty() && extension.len() <= 10 && extension.chars().any(|character| character.is_ascii_alphabetic())
    });
    let folders = path.contains('/') || is_rooted(path);
    (folders && !path.contains("://") && path.contains(char::is_alphanumeric)) || named
}

pub fn has_target(text: &str) -> bool {
    tokens(text).into_iter().any(|(_, token)| might_be_target(token))
}

fn position(text: &str) -> Option<usize> {
    match text.split_once(['-', '–']) {
        Some((first, last)) => last.parse::<usize>().ok().and(first.parse().ok()),
        None => text.parse().ok(),
    }
}

pub fn split_position(token: &str) -> (&str, Option<usize>) {
    let mut path = token;
    let mut numbers = Vec::new();
    while let Some((head, tail)) = path.rsplit_once(':') {
        match position(tail) {
            Some(number) if numbers.len() < 2 => {
                numbers.push(number);
                path = head;
            }
            _ => break,
        }
    }
    (path, numbers.last().copied())
}

fn reach(text: &str, words: &[(Range<usize>, &str)], index: usize) -> (usize, usize) {
    let alone = |at: usize| is_address(words[at].1) || words[at].1.contains("://") || words[at].1.starts_with('\'');
    let joined = |left: usize| {
        let gap = &text[words[left].0.end..words[left + 1].0.start];
        let spaces = gap.chars().filter(|character| is_boundary(*character)).collect::<Vec<_>>();
        matches!(spaces[..], [space] if space.is_whitespace() && !space.is_control())
    };
    let (mut first, mut last) = (index, index);
    if alone(index) {
        return (first, last);
    }
    while !is_rooted(words[first].1) && first > 0 && index - first < BACK && joined(first - 1) && !alone(first - 1) {
        first -= 1;
    }
    let folders = words[index].1.contains(['/', '\\']);
    while folders
        && last + 1 < words.len()
        && last - index < FORWARD
        && joined(last)
        && !alone(last + 1)
        && !is_rooted(words[last + 1].1)
    {
        last += 1;
    }
    (first, last)
}

pub fn located<'a, T>(
    text: &'a str,
    at: Option<usize>,
    known: &dyn Fn(&str) -> Option<T>,
) -> Vec<(Range<usize>, &'a str, T)> {
    let words = tokens(text);
    let mut found: Vec<(Range<usize>, &str, T)> = Vec::new();
    for (index, (range, word)) in words.iter().enumerate() {
        let done = found.last().map_or(0, |(range, ..)| range.end);
        if range.start < done || !might_be_target(word) {
            continue;
        }
        let (first, last) = reach(text, &words, index);
        if at.is_some_and(|at| at < words[first].0.start || at > words[last].0.end) {
            continue;
        }
        let ends = |to: usize| {
            let end = words[to].0.end;
            let bracket =
                [('(', ')'), ('[', ']'), ('{', '}')].into_iter().find(|(_, close)| text[end..].starts_with(*close));
            let inside = bracket.filter(|(open, _)| !is_address(words[to].1) || words[to].1.contains(*open));
            inside.map(|_| end + 1).into_iter().chain([end])
        };
        let starts = (first..=index).map(|from| words[from].0.start).filter(|start| *start >= done);
        found.extend(starts.flat_map(|start| (index..=last).rev().flat_map(ends).map(move |end| start..end)).find_map(
            |range| {
                let token = &text[range.clone()];
                known(token).map(|target| (range, token, target))
            },
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, known: &[&str]) -> Vec<&'a str> {
        let places = located(text, None, &|token| known.contains(&token).then_some(()));
        places
            .into_iter()
            .map(|(range, token, _)| {
                assert_eq!(&text[range], token);
                token
            })
            .collect()
    }

    #[test]
    fn splits_text_into_tokens() {
        let text = "see `src/a.rs:3`, (https://x.io/y). and e.g. 1.2 done";
        let found: Vec<&str> = tokens(text).into_iter().map(|(_, token)| token).collect();
        assert_eq!(found, ["see", "src/a.rs:3", "https://x.io/y", "and", "e.g", "1.2", "done"]);
        let text = "look at it\n\n'/tmp/a b/tour.mp4' '/tmp/c.mp4'";
        let found: Vec<&str> = tokens(text).into_iter().map(|(_, token)| token).collect();
        assert_eq!(found, ["look", "at", "it", "'/tmp/a b/tour.mp4'", "/tmp/c.mp4"]);
        assert!(might_be_target(found[3]));
        let (range, token) = tokens("» héllo src/b.rs").pop().unwrap();
        assert_eq!(&"» héllo src/b.rs"[range], token);
        for token in ["src/a.rs:3", "README.md", "https://x.io/y", "beds.py:4-5", "C:\\Program", "~/Library"] {
            assert!(might_be_target(token), "{token}");
        }
        for token in ["1.2", "and", "/", "~/", "../", "12:30-13"] {
            assert!(!might_be_target(token), "{token}");
        }
    }

    #[test]
    fn reads_the_lines_of_a_path() {
        assert_eq!(split_position("src/a.rs:12:4"), ("src/a.rs", Some(12)));
        assert_eq!(split_position("/garden/beds.py:4-5"), ("/garden/beds.py", Some(4)));
        assert_eq!(split_position("beds.py:4–5"), ("beds.py", Some(4)));
        assert_eq!(split_position("a:4-b"), ("a:4-b", None));
        assert_eq!(split_position("C:\\garden"), ("C:\\garden", None));
    }

    #[test]
    fn finds_a_path_with_spaces_as_one() {
        let folder = "~/Library/Garden Support/Tools";
        assert_eq!(found(&format!("Go to Folder, enter {folder} and drag the rest."), &[folder]), [folder]);
        let known = ["~/Garden", "~/Garden Plans", "~/Garden Plans/north bed.md:4-5"];
        assert_eq!(found("(~/Garden Plans/north bed.md:4-5), then", &known), [known[2]]);
        assert_eq!(found("in ~/Garden Plans and in ~/Garden, too", &known), [known[1], known[0]]);
        assert_eq!(found("~/Garden Sheds/key.md", &known), [known[0]]);
        assert_eq!(found("~/Old Sheds/key.md", &known), [""; 0]);
        let (words, plan) = ("open My Plan v2.md or Old Notes/a b.md now", ["My Plan v2.md", "Old Notes/a b.md"]);
        assert_eq!(found(words, &plan), plan);
        assert_eq!(found("see docs/Report (1) here", &["docs/Report (1)"]), ["docs/Report (1)"]);
        assert_eq!(found("see (docs/a)", &["docs/a"]), ["docs/a"]);
        assert_eq!(found("C:\\Garden Tools\\rake.md", &["C:\\Garden Tools\\rake.md"]).len(), 1);
    }

    #[test]
    fn keeps_apart_what_one_space_does_not_join() {
        let known = ["/a/b c", "/a/b", "/a/b /a/b"];
        assert_eq!(found("/a/b  c", &known), ["/a/b"]);
        assert_eq!(found("`/a/b` c", &known), ["/a/b"]);
        assert_eq!(found("/a/b\nc", &known), ["/a/b"]);
        assert_eq!(found("/a/b\tc", &known), ["/a/b"]);
        assert_eq!(found("/a/b /a/b", &known), ["/a/b", "/a/b"]);
    }

    #[test]
    fn ends_an_address_at_the_first_space() {
        let addresses = |text: &str| {
            let found = located(text, None, &|token| is_address(token).then_some(()));
            found.into_iter().map(|(_, token, _)| token.to_string()).collect::<Vec<_>>()
        };
        let plan = "ftp://192.0.2.10/plans/tulip-beds.png";
        assert_eq!(addresses(&format!("Plans: {plan} and tulip-path.png")), [plan]);
        assert_eq!(addresses(&format!("old notes.md {plan}, {plan}.")), [plan, plan]);
        assert_eq!(
            addresses("mailto:sam@garden.example or ftp://192.0.2.10/plans"),
            ["mailto:sam@garden.example", "ftp://192.0.2.10/plans"]
        );
        assert_eq!(addresses("(https://x.io/y) [https://x.io/a_(b)]"), ["https://x.io/y", "https://x.io/a_(b)"]);
        let line = format!("{plan} and tulip-path.png");
        let both = located(&line, None, &|token| Some(token.to_string()));
        assert!(both.iter().all(|(_, token, _)| !token.contains("://") || *token == plan));
        let sftp = "sftp://192.0.2.10/a.png and b.png";
        assert_eq!(found(sftp, &[sftp, "b.png"]), ["b.png"]);
    }

    #[test]
    fn looks_only_around_one_place() {
        let text = "/a/b and more words, then /c/d e";
        let known = |token: &str| ["/a/b", "/c/d e"].contains(&token).then_some(());
        let at = |place: &str| located(text, text.find(place), &known).into_iter().map(|(_, token, _)| token);
        assert_eq!(at("/a").collect::<Vec<_>>(), ["/a/b"]);
        assert_eq!(at("d e").collect::<Vec<_>>(), ["/c/d e"]);
    }
}
