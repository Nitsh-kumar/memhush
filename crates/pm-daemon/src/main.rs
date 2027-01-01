//! Health-only harness fixture. No storage or administrative operations.
mod endpoint;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

const FRAME_LIMIT: usize = 64 * 1024;
const MAX_CLIENTS: usize = 32;

fn main() -> std::io::Result<()> {
    let path = std::env::var_os("MEMHUSH_SOCKET").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "set MEMHUSH_SOCKET in a private directory",
        )
    })?;
    let (_instance, listener) = endpoint::bind(std::path::Path::new(&path))?;
    let mut clients: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for stream in listener.incoming() {
        let stream = stream?;
        clients.retain(|client| !client.is_finished());
        if clients.len() < MAX_CLIENTS {
            clients.push(std::thread::Builder::new().spawn(move || {
                let _ = handle(&stream);
            })?);
        }
    }
    Ok(())
}

fn handle(mut stream: &UnixStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        reader
            .by_ref()
            .take(FRAME_LIMIT as u64 + 1)
            .read_line(&mut line)?;
        if line.len() > FRAME_LIMIT || !line.ends_with('\n') {
            return Ok(());
        }
        let Some(reply) = response(&line) else {
            return Ok(());
        };
        let frame = format!("{reply}\n");
        if frame.len() > FRAME_LIMIT {
            // The opaque ID cannot be truncated or replaced.
            return Ok(());
        }
        stream.write_all(frame.as_bytes())?;
    }
}

fn response(line: &str) -> Option<Value> {
    let request = serde_json::from_str::<Value>(line).ok()?;
    let id = request["id"].as_str()?;
    let reply = if request["v"].as_u64().is_some_and(|version| version != 1) {
        json!({"v":1,"id":id,"ok":false,"error":{"code":"unsupported_version"}})
    } else if request["v"] == 1
        && request.as_object().is_some_and(|fields| fields.len() == 4)
        && request["method"] == "memory.health"
        && request["params"] == json!({})
    {
        json!({"v":1,"id":id,"ok":true,"result":{"v":1,"locked":true}})
    } else {
        json!({"v":1,"id":id,"ok":false,"error":{"code":"invalid"}})
    };
    Some(reply)
}
