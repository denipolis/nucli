use std::collections::HashMap;

const UNKNOWN: &str = "…";
const DEPTH: usize = 4;
const TURNS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(String),
    Variable(String),
    Script(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Step {
    words: Vec<Vec<Part>>,
    stdin: Option<String>,
    piped: bool,
}

struct Reader<'a> {
    letters: std::iter::Peekable<std::str::Chars<'a>>,
    steps: Vec<Step>,
    step: Step,
    heredocs: Vec<(usize, String, bool)>,
}

pub fn commands(script: &str) -> Option<Vec<Vec<String>>> {
    let mut found = Vec::new();
    run(&steps(script)?, &mut HashMap::new(), &mut found, 0)?;
    (!found.is_empty()).then_some(found)
}

fn steps(script: &str) -> Option<Vec<Step>> {
    let mut reader =
        Reader { letters: script.chars().peekable(), steps: Vec::new(), step: Step::default(), heredocs: Vec::new() };
    reader.read()?;
    Some(reader.steps)
}

impl Reader<'_> {
    fn end(&mut self, pipe: bool) {
        let step = std::mem::replace(&mut self.step, Step { piped: pipe, ..Default::default() });
        if !step.words.is_empty() || step.stdin.is_some() {
            self.steps.push(step);
        }
    }

    fn bodies(&mut self) -> Option<()> {
        for (step, mark, indented) in std::mem::take(&mut self.heredocs) {
            let mut body = Vec::new();
            loop {
                self.letters.peek()?;
                let line: String = self.letters.by_ref().take_while(|letter| *letter != '\n').collect();
                let line = if indented { line.trim_start_matches('\t') } else { &line };
                if line == mark {
                    break;
                }
                body.push(line.to_string());
            }
            self.steps.get_mut(step)?.stdin = Some(body.join("\n"));
        }
        Some(())
    }

    fn read(&mut self) -> Option<()> {
        while let Some(&letter) = self.letters.peek() {
            match letter {
                '\n' => {
                    self.letters.next();
                    self.end(false);
                    self.bodies()?;
                }
                ' ' | '\t' | '\r' => drop(self.letters.next()),
                '#' => while self.letters.next_if(|letter| *letter != '\n').is_some() {},
                ';' => {
                    self.letters.next();
                    self.end(false);
                }
                '&' | '|' => {
                    self.letters.next();
                    let twice = self.letters.next_if_eq(&letter).is_some();
                    if letter == '&' && !twice && self.letters.next_if_eq(&'>').is_some() {
                        self.target()?;
                        continue;
                    }
                    self.end(letter == '|' && !twice);
                }
                '<' | '>' => {
                    self.letters.next();
                    self.redirect(letter)?;
                }
                '(' | ')' => return None,
                _ => {
                    let word = self.word()?;
                    let number = matches!(word.as_slice(), [Part::Text(text)] if text.chars().all(|letter| letter.is_ascii_digit()));
                    if !(number && matches!(self.letters.peek(), Some('<' | '>'))) {
                        self.step.words.push(word);
                    }
                }
            }
        }
        self.end(false);
        self.heredocs.is_empty().then_some(())
    }

    fn redirect(&mut self, arrow: char) -> Option<()> {
        if arrow == '<' && self.letters.next_if_eq(&'<').is_some() {
            if self.letters.next_if_eq(&'<').is_some() {
                self.gap();
                self.step.stdin = Some(plain(&self.word()?));
                return Some(());
            }
            let indented = self.letters.next_if_eq(&'-').is_some();
            self.gap();
            let mark = plain(&self.word()?);
            self.heredocs.push((self.steps.len(), mark, indented));
            return Some(());
        }
        if self.letters.peek() == Some(&'(') {
            return None;
        }
        self.letters.next_if_eq(&'>');
        self.letters.next_if_eq(&'&');
        self.target()
    }

    fn target(&mut self) -> Option<()> {
        self.letters.next_if_eq(&'>');
        self.gap();
        self.word().filter(|word| !word.is_empty()).map(drop)
    }

    fn gap(&mut self) {
        while self.letters.next_if(|letter| matches!(letter, ' ' | '\t')).is_some() {}
    }

    fn word(&mut self) -> Option<Vec<Part>> {
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut quoted = false;
        while let Some(&letter) = self.letters.peek() {
            match letter {
                ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => break,
                '\'' => {
                    self.letters.next();
                    quoted = true;
                    self.single(&mut text)?;
                }
                '"' => {
                    self.letters.next();
                    quoted = true;
                    self.double(&mut parts, &mut text)?;
                }
                '\\' => {
                    self.letters.next();
                    text.extend(self.letters.next().filter(|next| *next != '\n'));
                }
                '$' | '`' => self.dollar(&mut parts, &mut text)?,
                _ => text.extend(self.letters.next()),
            }
        }
        if !text.is_empty() || quoted && parts.is_empty() {
            parts.push(Part::Text(text));
        }
        Some(parts)
    }

    fn single(&mut self, text: &mut String) -> Option<()> {
        loop {
            match self.letters.next()? {
                '\'' => return Some(()),
                letter => text.push(letter),
            }
        }
    }

    fn double(&mut self, parts: &mut Vec<Part>, text: &mut String) -> Option<()> {
        loop {
            match *self.letters.peek()? {
                '"' => {
                    self.letters.next();
                    return Some(());
                }
                '\\' => {
                    self.letters.next();
                    match self.letters.next()? {
                        '\n' => {}
                        letter @ ('"' | '\\' | '$' | '`') => text.push(letter),
                        letter => text.extend(['\\', letter]),
                    }
                }
                '$' | '`' => self.dollar(parts, text)?,
                _ => text.extend(self.letters.next()),
            }
        }
    }

    fn dollar(&mut self, parts: &mut Vec<Part>, text: &mut String) -> Option<()> {
        let mut add = |part: Part| {
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(text)));
            }
            parts.push(part);
        };
        if self.letters.next()? == '`' {
            let script: String = self.letters.by_ref().take_while(|letter| *letter != '`').collect();
            add(Part::Script(script));
            return Some(());
        }
        match self.letters.peek() {
            Some('(') => {
                self.letters.next();
                add(Part::Script(self.nested()?));
            }
            Some('{') => {
                self.letters.next();
                add(Part::Variable(self.letters.by_ref().take_while(|letter| *letter != '}').collect()));
            }
            Some('\'') => {
                self.letters.next();
                self.escaped(text)?;
            }
            Some(letter) if letter.is_ascii_alphabetic() || *letter == '_' => {
                let mut name = String::new();
                while let Some(letter) = self.letters.next_if(|letter| letter.is_ascii_alphanumeric() || *letter == '_')
                {
                    name.push(letter);
                }
                add(Part::Variable(name));
            }
            Some(letter) if letter.is_ascii_digit() || matches!(letter, '?' | '@' | '#' | '!' | '*') => {
                self.letters.next();
                add(Part::Text(UNKNOWN.into()));
            }
            _ => text.push('$'),
        }
        Some(())
    }

    fn escaped(&mut self, text: &mut String) -> Option<()> {
        loop {
            match self.letters.next()? {
                '\'' => return Some(()),
                '\\' => text.push(match self.letters.next()? {
                    'n' => '\n',
                    't' => '\t',
                    letter => letter,
                }),
                letter => text.push(letter),
            }
        }
    }

    fn nested(&mut self) -> Option<String> {
        let (mut depth, mut quote, mut script) = (1, None, String::new());
        loop {
            let letter = self.letters.next()?;
            match (quote, letter) {
                (_, '\\') if quote != Some('\'') => {
                    script.push(letter);
                    script.push(self.letters.next()?);
                    continue;
                }
                (Some(open), _) if open == letter => quote = None,
                (None, '\'' | '"') if !script.contains("<<") => quote = Some(letter),
                (None, '(') => depth += 1,
                (None, ')') => depth -= 1,
                (None, '\n') if script.contains("<<") => {
                    script.push(letter);
                    self.document(&mut script)?;
                    continue;
                }
                _ => {}
            }
            if depth == 0 {
                return Some(script);
            }
            script.push(letter);
        }
    }

    fn document(&mut self, script: &mut String) -> Option<()> {
        let mark = script.rsplit_once("<<")?.1.trim_start_matches('-').trim_start();
        let mark = mark.split([' ', '\n', '|']).next()?.trim_matches(['\'', '"']).to_string();
        loop {
            self.letters.peek()?;
            let line: String = self.letters.by_ref().take_while(|letter| *letter != '\n').collect();
            script.push_str(&line);
            script.push('\n');
            if line.trim_start_matches('\t') == mark {
                return Some(());
            }
        }
    }
}

fn plain(word: &[Part]) -> String {
    let text = |part: &Part| match part {
        Part::Text(text) => text.clone(),
        _ => UNKNOWN.to_string(),
    };
    word.iter().map(text).collect()
}

type Variables = HashMap<String, String>;

fn expand(word: &[Part], variables: &mut Variables, found: &mut Vec<Vec<String>>, depth: usize) -> Option<String> {
    let mut out = String::new();
    for part in word {
        match part {
            Part::Text(text) => out.push_str(text),
            Part::Variable(name) => match variables.get(name) {
                Some(value) => out.push_str(value),
                None => out.push_str(&format!("${name}")),
            },
            Part::Script(script) => {
                let steps = steps(script)?;
                match steps.as_slice() {
                    [Step { words, stdin: Some(body), .. }] if words.len() == 1 && plain(&words[0]) == "cat" => {
                        out.push_str(body)
                    }
                    [step] if step.words.first().is_some_and(|word| harmless(&plain(word))) => out.push_str(UNKNOWN),
                    steps if depth < DEPTH => {
                        run(steps, variables, found, depth + 1)?;
                        out.push_str(UNKNOWN);
                    }
                    _ => return None,
                }
            }
        }
    }
    Some(out)
}

fn harmless(program: &str) -> bool {
    matches!(program, "cat" | "date" | "pwd" | "basename" | "dirname" | "echo" | "printf")
}

fn filters(program: &str) -> bool {
    matches!(program, "head" | "tail" | "grep" | "rg" | "jq" | "sed" | "cut" | "sort" | "uniq" | "wc" | "tr" | "cat")
}

fn is_nucli(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    name == "nucli" || name.eq_ignore_ascii_case("nucli.exe")
}

fn assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let fits = !name.is_empty() && name.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '_');
    fits.then_some((name, value))
}

fn run(steps: &[Step], variables: &mut Variables, found: &mut Vec<Vec<String>>, depth: usize) -> Option<()> {
    let mut at = 0;
    let mut text: Option<String> = None;
    while at < steps.len() {
        let step = &steps[at];
        at += 1;
        let mut words = step.words.as_slice();
        while words.first().is_some_and(|word| matches!(plain(word).as_str(), "do" | "time" | "command")) {
            words = &words[1..];
        }
        if words.first().is_some_and(|word| plain(word) == "timeout") {
            words = words.get(2..)?;
        }
        let head = words.first().map(|word| plain(word)).unwrap_or_default();
        if head == "for" {
            let [_, name, keyword, items @ ..] = words else { return None };
            if plain(keyword) != "in" || depth >= DEPTH {
                return None;
            }
            let mut open = 1;
            let length = steps[at..].iter().position(|step| {
                match step.words.first().map(|word| plain(word)).as_deref() {
                    Some("for" | "while" | "until") => open += 1,
                    Some("done") => open -= 1,
                    _ => {}
                }
                open == 0
            })?;
            let items: Vec<String> =
                items.iter().map(|item| expand(item, variables, found, depth)).collect::<Option<_>>()?;
            let split = items.iter().flat_map(|item| item.split_whitespace().map(String::from));
            for item in split.take(TURNS) {
                variables.insert(plain(name), item);
                run(&steps[at..at + length], variables, found, depth + 1)?;
            }
            at += length + 1;
            continue;
        }
        let mut values: Vec<String> = Vec::new();
        for word in words {
            let value = expand(word, variables, found, depth)?;
            let assigned = values.is_empty() && matches!(word.first(), Some(Part::Text(text)) if text.contains('='));
            match assignment(&value).filter(|_| assigned) {
                Some((name, value)) => drop(variables.insert(name.into(), value.into())),
                None => values.push(value),
            }
        }
        let feeds = steps.get(at).is_some_and(|next| next.piped);
        let stdin = step.stdin.clone().or_else(|| text.take().filter(|_| step.piped));
        let Some(program) = values.first() else { continue };
        match program.as_str() {
            program if is_nucli(program) => {
                let mut args = values[1..].to_vec();
                let dash = args.iter().rposition(|arg| arg == "-").filter(|_| stdin.is_some());
                if let (Some(dash), Some(stdin)) = (dash, stdin) {
                    args[dash] = stdin;
                }
                found.push(args);
            }
            "cat" if feeds && values.len() == 1 && stdin.is_some() => text = stdin,
            "echo" | "printf" => text = Some(values[1..].join(" ")),
            "cat" if feeds => text = Some(UNKNOWN.into()),
            "cd" | "sleep" | "true" | "wait" | "export" | "set" => {}
            program if step.piped && filters(program) => {}
            _ => return None,
        }
    }
    Some(())
}
