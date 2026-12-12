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
    if let [command, rest @ ..] = args.as_slice()
        && command == "idea"
        && crate::control::ideas::wants_help(rest)
    {
        print!("{}", crate::control::ideas::HELP);
        return 0;
    }
    if args.last().map(String::as_str) == Some("-") {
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
