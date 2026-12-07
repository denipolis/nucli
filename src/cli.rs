use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::control::{Reply, Request};

const COMMANDS: [&str; 15] = [
    "help", "tabs", "projects", "agents", "new", "land", "read", "screen", "send", "keys", "close", "review", "open",
    "note", "notes",
];

pub fn arguments() -> Option<Vec<String>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    COMMANDS.contains(&args.first()?.as_str()).then_some(args)
}

pub fn run(mut args: Vec<String>) -> i32 {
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

fn endpoint() -> Option<(String, String)> {
    if let (Ok(address), Ok(token)) = (std::env::var("NUCLI_ADDRESS"), std::env::var("NUCLI_TOKEN")) {
        return Some((address, token));
    }
    let text = std::fs::read_to_string(crate::control::file()).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((json["address"].as_str()?.to_string(), json["token"].as_str()?.to_string()))
}

fn call(args: Vec<String>) -> Result<Reply, String> {
    let (address, token) = endpoint().ok_or("Nucli is not running.")?;
    let address = address.parse().map_err(|_| "Nucli is not running.")?;
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|_| "Nucli is not running.")?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let request = Request { token, tab: std::env::var("NUCLI_TAB").ok(), args };
    let json = serde_json::to_string(&request).map_err(|error| error.to_string())?;
    writeln!(stream, "{json}").map_err(|error| error.to_string())?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(|error| error.to_string())?;
    serde_json::from_str(&answer).map_err(|_| "Nucli closed the connection.".to_string())
}
