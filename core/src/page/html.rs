#[derive(Debug, PartialEq)]
pub enum Token {
    Open { name: String, attributes: Vec<(String, String)> },
    Close(String),
    Text(String),
}

pub fn attribute<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
}

fn entity(name: &str) -> Option<String> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|c| *c != '\0').map(String::from);
    }
    let found = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "ensp" | "emsp" | "thinsp" => " ",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "bull" => "•",
        "middot" => "·",
        "laquo" => "«",
        "raquo" => "»",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        "times" => "×",
        "deg" => "°",
        "plusmn" => "±",
        "check" => "✓",
        _ => return None,
    };
    Some(found.to_string())
}

pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.char_indices().take(12).find(|(_, c)| *c == ';').map(|(end, _)| end);
        match end.and_then(|end| Some((entity(&rest[1..end])?, end))) {
            Some((found, end)) => {
                out.push_str(&found);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn tag(rest: &str) -> Option<(Token, usize)> {
    let close = rest.starts_with("</");
    let start = 1 + usize::from(close);
    let name_end = rest[start..].find(|c: char| !c.is_ascii_alphanumeric() && c != '-').map(|end| start + end)?;
    if !rest[start..].starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let name = rest[start..name_end].to_ascii_lowercase();
    let mut attributes = Vec::new();
    let mut at = name_end;
    loop {
        at += rest[at..].len() - rest[at..].trim_start_matches(|c: char| c.is_whitespace() || c == '/').len();
        if rest[at..].starts_with('>') {
            break;
        }
        let end = at + rest[at..].find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))?;
        let key = rest[at..end].to_ascii_lowercase();
        let after = rest[end..].trim_start();
        let Some(value) = after.strip_prefix('=') else {
            at = if end == at { end + rest[end..].chars().next()?.len_utf8() } else { end };
            attributes.push((key, String::new()));
            continue;
        };
        let value = value.trim_start();
        let from = rest.len() - value.len();
        let (from, to, next) = match value.chars().next()? {
            quote @ ('"' | '\'') => {
                let end = from + 1 + rest[from + 1..].find(quote)?;
                (from + 1, end, end + 1)
            }
            _ => {
                let end = from + rest[from..].find(|c: char| c.is_whitespace() || c == '>')?;
                (from, end, end)
            }
        };
        attributes.push((key, unescape(&rest[from..to])));
        at = next;
    }
    Some((if close { Token::Close(name) } else { Token::Open { name, attributes } }, at + 1))
}

pub fn tokens(source: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut at = 0;
    while at < source.len() {
        let rest = &source[at..];
        let next = rest.find('<').unwrap_or(rest.len());
        text.push_str(&rest[..next]);
        at += next;
        let rest = &source[at..];
        if rest.is_empty() {
            break;
        }
        if let Some(comment) = rest.strip_prefix("<!--") {
            at += comment.find("-->").map_or(rest.len(), |end| end + 7);
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            at += rest.find('>').map_or(rest.len(), |end| end + 1);
            continue;
        }
        match tag(rest) {
            Some((token, length)) => {
                if !text.is_empty() {
                    out.push(Token::Text(unescape(&std::mem::take(&mut text))));
                }
                out.push(token);
                at += length;
            }
            None => {
                text.push('<');
                at += 1;
            }
        }
    }
    if !text.is_empty() {
        out.push(Token::Text(unescape(&text)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tags_attributes_and_text() {
        let found = tokens("a &amp; b<IMG src='x y.png' width=20 hidden/><!-- <b> --></p>1 < 2 &nope; &#x41;");
        let image = Token::Open {
            name: "img".into(),
            attributes: vec![
                ("src".into(), "x y.png".into()),
                ("width".into(), "20".into()),
                ("hidden".into(), String::new()),
            ],
        };
        assert_eq!(
            found,
            vec![Token::Text("a & b".into()), image, Token::Close("p".into()), Token::Text("1 < 2 &nope; A".into())]
        );
    }

    #[test]
    fn broken_tags_end_and_never_panic() {
        for source in
            ["<", "<a", "<a href", "<a href=", "<a href='x", "<a =é>", "<é>", "<a/ / é=1>", "<!--", "&#0;", "<a =>"]
        {
            tokens(source);
        }
    }
}
