use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::control::{Reply, Request};

const COMMANDS: [&str; 16] = [
    "help", "tabs", "projects", "agents", "new", "land", "read", "screen", "send", "keys", "close", "review", "open",
    "note", "notes", "idea",
];

pub fn arguments() -> Option<Vec<String>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    COMMANDS.contains(&args.first()?.as_str()).then_some(args)
}

pub fn run(mut args: Vec<String>) -> i32 {
    if reads_stdin(&args) {
        let mut text = String::new();
        if std::io::stdin().read_to_string(&mut text).is_err() {
            eprintln!("nucli: could not read stdin");
            return 2;
        }
        args.pop();
        args.push(text);
    }
    if args.first().map(String::as_str) == Some("open")
        && let Some(path) = args.get(1).and_then(|path| std::fs::canonicalize(path).ok())
    {
        args[1] = path.to_string_lossy().into_owned();
    }
    match call(args) {
        Ok(reply) if reply.ok => {
            println!("{}", reply.text);
            0
        }
        Ok(reply) => {
            eprintln!("{}", reply.text);
            1
        }
        Err(error) => {
            eprintln!("nucli: {error}");
            2
        }
    }
}

fn reads_stdin(args: &[String]) -> bool {
    let Some((dash, before)) = args.split_last() else { return false };
    if dash != "-" {
        return false;
    }
    let words: Vec<_> = before.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["send", _, ..] => true,
        ["idea", "add", _] => true,
        ["idea", "add", _, _, flags @ ..] => {
            matches!(flags.chunks(2).last(), Some(["--text"]))
        }
        ["idea", "title" | "text" | "reject" | "report" | "result" | "propose", _]
        | ["idea", "step" | "block" | "answer", _, _]
        | ["idea", "ask", _, _, ..] => true,
        ["new", args @ ..] => {
            let (flag, _) = last_value(args, &["-p", "--project", "--title", "--idea", "--model"], &["--worktree"]);
            flag.is_none_or(|flag| flag == "--title")
        }
        ["note", name, args @ ..] if !matches!(*name, "rm" | "remove") => {
            let (flag, _) = last_value(
                args,
                &["--title", "--color", "--changes", "--done", "--add", "--move", "--remove", "--group"],
                &["--left", "--right"],
            );
            flag.is_none_or(|flag| matches!(flag, "--title" | "--add"))
        }
        ["review", args @ ..] => {
            let (flag, positional) = last_value(args, &["-p", "--project", "--check", "--option"], &[]);
            matches!(flag, Some("--check" | "--option")) || (flag.is_none() && positional == 0)
        }
        _ => false,
    }
}

fn last_value<'a>(args: &[&'a str], values: &[&str], switches: &[&str]) -> (Option<&'a str>, usize) {
    let mut args = args.iter();
    let mut positional = 0;
    while let Some(&arg) = args.next() {
        if values.contains(&arg) {
            if args.next().is_none() {
                return (Some(arg), positional);
            }
        } else if !switches.contains(&arg) {
            positional += 1;
        }
    }
    (None, positional)
}

fn endpoint() -> Option<(String, String, Option<String>)> {
    match (std::env::var_os("NUCLI_ADDRESS"), std::env::var_os("NUCLI_TOKEN"), std::env::var_os("NUCLI_TAB")) {
        (Some(address), Some(token), tab) => {
            return Some((
                address.into_string().ok()?,
                token.into_string().ok()?,
                tab.map(|tab| tab.into_string()).transpose().ok()?,
            ));
        }
        (None, None, None) => {}
        _ => return None,
    }
    let text = std::fs::read_to_string(crate::control::file()).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((json["address"].as_str()?.to_string(), json["token"].as_str()?.to_string(), None))
}

fn call(args: Vec<String>) -> Result<Reply, String> {
    let (address, token, tab) = endpoint().ok_or("Nucli is not running.")?;
    request(&address, Request { token, tab, args })
}

pub(crate) fn request(address: &str, request: Request) -> Result<Reply, String> {
    let address = address.parse().map_err(|_| "Nucli is not running.")?;
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|_| "Nucli is not running.")?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let json = serde_json::to_string(&request).map_err(|error| error.to_string())?;
    writeln!(stream, "{json}").map_err(|error| error.to_string())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(|error| error.to_string())?;
    serde_json::from_str(&answer).map_err(|_| "Nucli closed the connection.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_trailing_dash_only_in_text_arguments() {
        let reads = |args: &str| reads_stdin(&args.split_whitespace().map(String::from).collect::<Vec<_>>());
        for args in [
            "idea parent sample -",
            "idea parent sample --parent -",
            "idea parent sample --none",
            "idea add sample Example --parent -",
            "idea add sample Example --text --parent --color -",
            "idea color sample -",
            "idea done sample -",
            "note sample --changes -",
            "note rm -",
            "new fake --idea -",
            "review Example -",
            "send -",
        ] {
            assert!(!reads(args), "{args}");
        }
        for args in [
            "idea add sample -",
            "idea add sample Example --text -",
            "idea step sample check -",
            "idea text sample -",
            "note sample -",
            "new fake --title Example -",
            "review -",
            "send sample -",
        ] {
            assert!(reads(args), "{args}");
        }
    }
}
