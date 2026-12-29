use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::control::{Reply, Request};

const NOT_RUNNING: &str = "Nucli is not running. Run nucli in a Nucli tab, or start Nucli first.";

pub(crate) const COMMANDS: [&str; 22] = [
    "help",
    "computers",
    "tabs",
    "run",
    "copy",
    "move",
    "projects",
    "agents",
    "new",
    "land",
    "read",
    "screen",
    "send",
    "keys",
    "close",
    "review",
    "open",
    "note",
    "notes",
    "idea",
    crate::nucleus::visualization::STDIO_COMMAND,
    crate::heartbeat::GUARD,
];

pub const MAY_HAVE_RUN: &str = "The command may have run: look before you repeat it.";
const SLOW: [&str; 5] = ["new", "run", "copy", "move", "land"];

pub enum Launch {
    App,
    Command(Vec<String>),
}

pub fn launch() -> Launch {
    let in_tab = !started_by_system()
        && ["NUCLI_ADDRESS", "NUCLI_TOKEN", "NUCLI_TAB"].iter().any(|name| std::env::var_os(name).is_some());
    decide(std::env::args().skip(1).collect(), in_tab, crate::paths::DEV, |argument| {
        std::fs::canonicalize(argument).is_ok()
    })
}

#[cfg(target_os = "macos")]
fn started_by_system() -> bool {
    unsafe { libc::getppid() == 1 }
}

#[cfg(not(target_os = "macos"))]
fn started_by_system() -> bool {
    false
}

fn decide(args: Vec<String>, in_tab: bool, dev: bool, is_path: impl Fn(&str) -> bool) -> Launch {
    let Some(first) = args.first() else {
        return if in_tab && !dev { Launch::Command(vec!["help".into()]) } else { Launch::App };
    };
    let opens_app = !in_tab
        && !COMMANDS.contains(&first.as_str())
        && args.iter().all(|argument| argument.starts_with("-psn_") || is_path(argument));
    if opens_app { Launch::App } else { Launch::Command(args) }
}

pub fn run(mut args: Vec<String>) -> i32 {
    match args.first().map(String::as_str) {
        Some(crate::nucleus::visualization::STDIO_COMMAND) => {
            return i32::from(
                crate::nucleus::visualization::serve(std::io::stdin().lock(), std::io::stdout().lock()).is_err(),
            );
        }
        Some(crate::heartbeat::GUARD) => return crate::heartbeat::guard(&args[1..]),
        Some("--version" | "-V") => {
            println!("nucli {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Some("help" | "--help" | "-h") => {
            if args.get(1).is_some_and(|topic| topic == crate::nucleus::skills::VISUALIZATION) {
                print!(
                    "{}",
                    crate::nucleus::skills::visualization_help(args.get(2).is_some_and(|arg| arg == "examples"))
                );
                return 0;
            }
            let mut request = args.clone();
            request[0] = "help".into();
            match call(request) {
                Ok(reply) if reply.ok => print!("{}", reply.text),
                Ok(reply) if args.len() > 1 => {
                    eprintln!("nucli: {}", reply.text);
                    return 1;
                }
                _ => print!("{}", crate::control::reference(None)),
            }
            return 0;
        }
        Some(command) if !COMMANDS.contains(&command) => {
            eprintln!("nucli: unknown command \"{command}\". Run `nucli help`.");
            return 2;
        }
        _ => {}
    }
    let files = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["idea", "ask", ..] => match crate::kept::asked(&args) {
            Ok((rest, wanted)) => {
                args = rest;
                crate::kept::told(wanted)
            }
            Err(error) => {
                eprintln!("nucli: {error}");
                return 2;
            }
        },
        _ => Vec::new(),
    };
    let stdin_at =
        if args.first().is_some_and(|arg| arg == "idea") && args.len() >= 3 && args[args.len() - 2] == "--summary" {
            reads_stdin(&args[..args.len() - 2]).then(|| args.len() - 3)
        } else {
            reads_stdin(&args).then(|| args.len() - 1)
        };
    if let Some(at) = stdin_at {
        let mut text = String::new();
        if std::io::stdin().read_to_string(&mut text).is_err() {
            eprintln!("nucli: could not read stdin");
            return 2;
        }
        args[at] = text;
    }
    if args.first().is_some_and(|command| command == "open")
        && let Some(path) = args.get(1).and_then(|path| std::fs::canonicalize(path).ok())
    {
        args[1] = path.to_string_lossy().into_owned();
    }
    if args.first().is_some_and(|command| command == "copy") {
        for path in
            args.iter_mut().skip(1).filter(|path| *path != "--open" && crate::handover::elsewhere(path).is_none())
        {
            if let Ok(full) = std::path::absolute(crate::paths::expand(path)) {
                *path = full.to_string_lossy().into_owned();
            }
        }
    }
    let hint = summary_hint(&args);
    args.extend(files);
    match call(args) {
        Ok(reply) if reply.ok => {
            println!("{}", reply.text);
            if hint {
                eprintln!("Tip: add --summary with a short sentence (up to 120 characters) for the user.");
            }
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

fn summary_hint(args: &[String]) -> bool {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let text = match words.as_slice() {
        ["idea", "add", _, _, flags @ ..] => {
            if flags.chunks(2).any(|pair| matches!(pair, ["--summary", _])) {
                return false;
            }
            flags.chunks(2).find_map(|pair| match pair {
                ["--text", text] => Some(*text),
                _ => None,
            })
        }
        ["idea", "text" | "report" | "result", _, text] | ["idea", "step" | "block", _, _, text] => Some(*text),
        ["idea", "ask", _, rest @ ..] => {
            if matches!(rest, [.., "--summary", _]) {
                return false;
            }
            match rest {
                ["--about", _, _, text, ..] | [_, text, ..] => Some(*text),
                _ => None,
            }
        }
        _ => None,
    };
    text.is_some_and(|text| text.chars().count() > nucli_core::ideas::SUMMARY_LIMIT)
}

fn reads_stdin(args: &[String]) -> bool {
    let Some((dash, before)) = args.split_last() else { return false };
    if dash != "-" {
        return false;
    }
    let words: Vec<_> = before.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["send" | "run", _, ..] => true,
        ["idea", "add", _] => true,
        ["idea", "add", _, _, flags @ ..] => {
            matches!(flags.chunks(2).last(), Some(["--text"]))
        }
        ["idea", "title" | "text" | "reject" | "report" | "result" | "propose", _]
        | ["idea", "step" | "block" | "answer", _, _]
        | ["idea", "ask", _, _, ..] => true,
        ["new", args @ ..] => {
            let (flag, _) = last_value(
                args,
                &["-p", "--project", "--title", "--idea", "--model", "--effort", "--cache"],
                &["--worktree"],
            );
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
    file_endpoint()
}

fn file_endpoint() -> Option<(String, String, Option<String>)> {
    let text = std::fs::read_to_string(crate::control::file()).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((json["address"].as_str()?.to_string(), json["token"].as_str()?.to_string(), None))
}

fn call(args: Vec<String>) -> Result<Reply, String> {
    let (address, token, tab) = endpoint().ok_or(NOT_RUNNING)?;
    request(&address, Request { token, tab, args })
}

pub fn hand_off(folders: &[std::path::PathBuf]) -> crate::instance::Handoff {
    use crate::instance::{Handoff, QUITTING};
    let args =
        std::iter::once("launch".to_string()).chain(folders.iter().map(|folder| folder.to_string_lossy().into_owned()));
    let args: Vec<String> = args.collect();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let reply = file_endpoint().ok_or(NOT_RUNNING.to_string());
        let _ = sender.send(reply.and_then(|(address, token, tab)| request(&address, Request { token, tab, args })));
    });
    match receiver.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(reply)) if reply.ok => Handoff::Opened,
        Ok(Ok(reply)) if reply.text == QUITTING => Handoff::Quitting,
        _ => Handoff::Unreachable,
    }
}

pub(crate) fn request(address: &str, request: Request) -> Result<Reply, String> {
    let address = address.parse().map_err(|_| NOT_RUNNING)?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|_| NOT_RUNNING)?;
    let patience = request.args.first().is_some_and(|command| SLOW.contains(&command.as_str()));
    let patience = if patience { 2400 } else { 60 };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(patience)));
    let json = serde_json::to_string(&request).map_err(|error| error.to_string())?;
    writeln!(stream, "{json}").map_err(|error| error.to_string())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(|error| match error.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => {
            format!("Nucli did not answer in {patience} seconds. {MAY_HAVE_RUN}")
        }
        _ => error.to_string(),
    })?;
    serde_json::from_str(&answer).map_err(|_| "Nucli closed the connection.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launches(args: &[&str], in_tab: bool) -> &'static str {
        launches_in(args, in_tab, false)
    }

    fn launches_in(args: &[&str], in_tab: bool, dev: bool) -> &'static str {
        let args = args.iter().map(|argument| argument.to_string()).collect();
        match decide(args, in_tab, dev, |argument| argument.starts_with('/')) {
            Launch::App => "app",
            Launch::Command(_) => "command",
        }
    }

    #[test]
    fn hints_only_for_long_text_that_lacks_a_summary() {
        let long = "word ".repeat(40);
        let args = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        assert!(summary_hint(&args(&["idea", "result", "sample", &long])));
        assert!(!summary_hint(&args(&["idea", "result", "sample", &long, "--summary", "Short"])));
        assert!(summary_hint(&args(&["idea", "ask", "sample", "--about", "child", "q", &long, "Yes"])));
        assert!(summary_hint(&args(&["idea", "add", "sample", "Sample", "--text", &long])));
        assert!(!summary_hint(&args(&["idea", "report", "sample", "Short"])));
    }

    #[test]
    fn a_bare_development_build_starts_the_app_inside_a_tab() {
        assert_eq!(launches_in(&[], true, true), "app");
        assert_eq!(launches_in(&[], true, false), "command");
        for args in [&["--help"][..], &["-h"], &["--version"], &["tabs"], &["/work/a"]] {
            assert_eq!(launches_in(args, true, true), "command", "{args:?}");
        }
    }

    #[test]
    fn starts_the_app_only_for_a_launch() {
        for (args, in_tab, expected) in [
            (&[][..], false, "app"),
            (&["/work/a", "/work/b"], false, "app"),
            (&["-psn_0_1"], false, "app"),
            (&[], true, "command"),
            (&["/work/a"], true, "command"),
            (&["--help"], false, "command"),
            (&["-h"], false, "command"),
            (&["--version"], false, "command"),
            (&["help"], false, "command"),
            (&["tabs"], false, "command"),
            (&["bogus"], false, "command"),
            (&["/work/a", "--bogus"], false, "command"),
            (&["tabs", "/work/a"], false, "command"),
        ] {
            assert_eq!(launches(args, in_tab), expected, "{args:?} in_tab={in_tab}");
        }
    }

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
