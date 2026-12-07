fn letters(query: &str) -> Vec<char> {
    query.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).collect()
}

pub fn score(query: &str, candidate: &str) -> Option<(i32, Vec<usize>)> {
    score_letters(&letters(query), candidate)
}

fn score_letters(query: &[char], candidate: &str) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    if !subsequence(query, candidate) {
        return None;
    }
    let chars: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let bonus = |index: usize| -> i32 {
        if index == 0 {
            return 16;
        }
        let previous = chars[index - 1];
        let current = chars[index];
        if matches!(previous, '/' | '\\' | '_' | '-' | ' ' | '.' | ':') {
            14
        } else if previous.is_lowercase() && current.is_uppercase() {
            12
        } else {
            0
        }
    };
    let rows = query.len();
    let cols = lower.len();
    let unset = i32::MIN / 2;
    let mut best = vec![unset; rows * cols];
    let mut from = vec![usize::MAX; rows * cols];
    for i in 0..rows {
        let mut running = unset;
        let mut running_index = usize::MAX;
        for j in 0..cols {
            if i > 0 && j >= 2 && best[(i - 1) * cols + j - 2] > unset {
                let candidate = best[(i - 1) * cols + j - 2] + (j as i32 - 2);
                if candidate > running {
                    running = candidate;
                    running_index = j - 2;
                }
            }
            if lower[j] != query[i] {
                continue;
            }
            let base = 16 + bonus(j);
            if i == 0 {
                best[j] = base - j as i32 / 4;
                continue;
            }
            let diagonal = if j >= 1 { best[(i - 1) * cols + j - 1] } else { unset };
            let consecutive = if diagonal > unset { diagonal + base + 8 } else { unset };
            let gap = if running > unset { running - (j as i32 - 1) + base - 3 } else { unset };
            if consecutive > unset && consecutive >= gap {
                best[i * cols + j] = consecutive;
                from[i * cols + j] = j - 1;
            } else if gap > unset {
                best[i * cols + j] = gap;
                from[i * cols + j] = running_index;
            }
        }
    }
    let last = rows - 1;
    let (end, total) =
        best[last * cols..].iter().enumerate().filter(|(_, value)| **value > unset).max_by_key(|(_, value)| **value)?;
    let mut positions = vec![0; rows];
    let mut column = end;
    for row in (0..rows).rev() {
        positions[row] = column;
        if row > 0 {
            column = from[row * cols + column];
        }
    }
    Some((*total - cols as i32 / 8, positions))
}

pub fn score_path(query: &str, path: &str) -> Option<(i32, Vec<usize>)> {
    score_path_letters(&letters(query), path)
}

fn score_path_letters(query: &[char], path: &str) -> Option<(i32, Vec<usize>)> {
    let name_start = path.rfind(['/', '\\']).map(|index| index + 1).unwrap_or(0);
    let name_offset = path[..name_start].chars().count();
    match score_letters(query, &path[name_start..]) {
        Some((score, positions)) => {
            Some((score + 40, positions.into_iter().map(|index| index + name_offset).collect()))
        }
        None => score_letters(query, path),
    }
}

fn subsequence(query: &[char], candidate: &str) -> bool {
    let mut wanted = query.iter();
    let mut next = wanted.next();
    for character in candidate.chars() {
        let Some(target) = next else { return true };
        if character.to_lowercase().next().unwrap_or(character) == *target {
            next = wanted.next();
        }
    }
    next.is_none()
}

fn starts_word(previous: Option<char>, current: char) -> bool {
    previous.is_none_or(|previous| !previous.is_alphanumeric() || (previous.is_lowercase() && current.is_uppercase()))
}

pub const EXACT: u8 = 4;
const WORDS: u8 = 3;
const SUBSTRING: u8 = 2;
const SCATTERED: u8 = 1;

fn tier(text: &str, positions: &[usize]) -> u8 {
    let (mut exact, mut words, mut runs) = (true, true, 0);
    let (mut next, mut previous, mut in_run) = (0, None, false);
    for (index, character) in text.chars().enumerate() {
        let matched = positions.get(next) == Some(&index);
        if matched {
            next += 1;
            if !in_run {
                runs += 1;
                words &= starts_word(previous, character);
            }
        } else if character.is_alphanumeric() {
            exact = false;
        }
        in_run = matched;
        previous = Some(character);
    }
    if exact {
        EXACT
    } else if words {
        WORDS
    } else if runs == 1 {
        SUBSTRING
    } else {
        SCATTERED
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Found {
    pub tier: u8,
    pub score: i32,
    pub title: Vec<usize>,
    pub id: Vec<usize>,
    pub keyword: Option<usize>,
}

impl Found {
    fn key(&self) -> (u8, i32) {
        (self.tier, self.score)
    }
}

fn better(a: Option<Found>, b: Option<Found>) -> Option<Found> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.key() > a.key() { b } else { a }),
        (a, b) => a.or(b),
    }
}

pub struct Query {
    lower: String,
    letters: Vec<char>,
    words: Vec<Query>,
}

impl Query {
    pub fn new(text: &str) -> Query {
        let lower = text.trim().to_lowercase();
        let words: Vec<&str> = lower.split_whitespace().collect();
        let words = if words.len() < 2 { Vec::new() } else { words.into_iter().map(Query::new).collect() };
        Query { letters: letters(&lower), lower, words }
    }

    pub fn lower(&self) -> &str {
        &self.lower
    }
}

fn single<'a>(
    query: &Query,
    title: &str,
    path: bool,
    id: &str,
    kind: &str,
    keywords: impl Iterator<Item = &'a str>,
    whole: bool,
) -> Option<Found> {
    let in_title = if path { score_path_letters(&query.letters, title) } else { score_letters(&query.letters, title) };
    let mut found = in_title.map(|(score, positions)| {
        let tier = title_tier(title, path, &positions);
        Found { tier: if whole { tier } else { tier.min(WORDS) }, score, title: positions, ..Found::default() }
    });
    if !id.is_empty()
        && let Some((score, positions)) = score_letters(&query.letters, id)
    {
        let tier = self::tier(id, &positions);
        let tier = if whole { tier } else { tier.min(WORDS) };
        found = better(found, Some(Found { tier, score: score - 6, id: positions, ..Found::default() }));
    }
    let lower = &query.lower;
    if !kind.is_empty() && *lower == kind {
        found = better(found, Some(Found { tier: WORDS, score: 0, ..Found::default() }));
    }
    if lower.chars().count() >= 3 && !lower.contains(char::is_whitespace) {
        for (index, keyword) in keywords.enumerate() {
            if !keyword.starts_with(lower.as_str()) {
                continue;
            }
            let tier = if keyword.len() == lower.len() { WORDS } else { SUBSTRING };
            let score = score_letters(&query.letters, keyword).map_or(0, |(score, _)| score) - 10;
            found = better(found, Some(Found { tier, score, keyword: Some(index), ..Found::default() }));
        }
    }
    found
}

fn title_tier(title: &str, path: bool, positions: &[usize]) -> u8 {
    let name = title.rsplit(['/', '\\']).next().unwrap_or(title);
    let start = title.chars().count() - name.chars().count();
    if path && start > 0 && positions.first().is_some_and(|first| *first >= start) {
        let inside: Vec<usize> = positions.iter().map(|position| position - start).collect();
        return tier(name, &inside);
    }
    tier(title, positions)
}

pub fn find<'a>(
    query: &Query,
    title: &str,
    path: bool,
    id: &str,
    kind: &str,
    keywords: impl Iterator<Item = &'a str> + Clone,
) -> Option<Found> {
    let whole = single(query, title, path, id, kind, keywords.clone(), true);
    if query.words.is_empty() {
        return whole;
    }
    let mut combined = Found { tier: EXACT, ..Found::default() };
    for word in &query.words {
        let found = single(word, title, path, id, kind, keywords.clone(), false)?;
        combined.tier = combined.tier.min(found.tier);
        combined.score += found.score;
        combined.title.extend(found.title);
        combined.id.extend(found.id);
        combined.keyword = combined.keyword.or(found.keyword);
    }
    combined.title.sort_unstable();
    combined.title.dedup();
    combined.id.sort_unstable();
    combined.id.dedup();
    combined.score -= 4 * (query.words.len() as i32 - 1);
    better(whole, Some(combined))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_matches() {
        assert!(score("xyz", "abc").is_none());
        let (_, positions) = score("nt", "New Tab").unwrap();
        assert_eq!(positions, vec![0, 4]);
        let word = score("nt", "New Tab").unwrap().0;
        let middle = score("nt", "printer").unwrap().0;
        assert!(word > middle);
        let file = score_path("main", "src/main.rs").unwrap().0;
        let folder = score_path("main", "main/other.rs").unwrap().0;
        assert!(file > folder);
        assert!(score("ab", "a_b").unwrap().0 > score("ab", "axxxb").unwrap().0);
    }

    fn found(query: &str, title: &str, id: &str, keywords: &[&str]) -> Option<Found> {
        find(&Query::new(query), title, false, id, "command", keywords.iter().copied())
    }

    fn file(query: &str, path: &str) -> Option<Found> {
        find(&Query::new(query), path, true, "", "file", std::iter::empty())
    }

    #[test]
    fn tiers_follow_match_quality() {
        assert_eq!(found("close", "Close", "", &[]).unwrap().tier, EXACT);
        assert_eq!(found("new tab", "New Tab…", "", &[]).unwrap().tier, EXACT);
        assert_eq!(found("clo", "Close Project", "", &[]).unwrap().tier, WORDS);
        assert_eq!(found("cp", "Close Project", "", &[]).unwrap().tier, WORDS);
        assert_eq!(found("lose", "Close", "", &[]).unwrap().tier, SUBSTRING);
        assert_eq!(found("cse", "Close", "", &[]).unwrap().tier, SCATTERED);
        assert_eq!(file("main", "src/main.rs").unwrap().tier, WORDS);
        assert_eq!(file("main.rs", "src/main.rs").unwrap().tier, EXACT);
        assert_eq!(file("main", "src/domain/x.rs").unwrap().tier, SUBSTRING);
    }

    #[test]
    fn matches_words_in_any_order() {
        let found = found("terminal chat", "Chat or Terminal", "", &[]).unwrap();
        assert_eq!(found.tier, WORDS);
        assert_eq!(found.title, vec![0, 1, 2, 3, 8, 9, 10, 11, 12, 13, 14, 15]);
        assert!(self::found("terminal xyz", "Chat or Terminal", "", &[]).is_none());
    }

    #[test]
    fn matches_ids_and_keywords() {
        let by_id = found("toggle_chat", "Chat or Terminal", "toggle_chat", &[]).unwrap();
        assert_eq!(by_id.tier, EXACT);
        assert_eq!(by_id.id.len(), 11);
        assert!(by_id.title.is_empty());
        assert_eq!(found("toggle chat", "Chat or Terminal", "toggle_chat", &[]).unwrap().tier, EXACT);
        assert_eq!(found("tog cha", "Chat or Terminal", "toggle_chat", &[]).unwrap().tier, WORDS);
        let by_keyword = found("kill", "Close", "close", &["exit", "kill"]).unwrap();
        assert_eq!((by_keyword.tier, by_keyword.keyword), (WORDS, Some(1)));
        assert_eq!(found("kil", "Close", "close", &["kill"]).unwrap().tier, SUBSTRING);
        assert!(found("ki", "Close", "close", &["kill"]).is_none());
        let mixed = found("kill project", "Close Project", "close_project", &["kill"]).unwrap();
        assert_eq!((mixed.tier, mixed.keyword), (WORDS, Some(0)));
        assert_eq!(mixed.title, (6..13).collect::<Vec<_>>());
        assert_eq!(found("command", "Close", "close", &[]).unwrap().tier, WORDS);
        assert!(found("comm", "Close", "close", &[]).is_none());
        let kind = file("file main", "src/main.rs").unwrap();
        assert_eq!((kind.tier, kind.title), (WORDS, vec![4, 5, 6, 7]));
        assert!(found("file main", "Main Menu", "", &[]).is_none());
        let title = found("close", "Close", "close", &["close"]).unwrap();
        assert!(!title.title.is_empty() && title.id.is_empty() && title.keyword.is_none());
    }
}
