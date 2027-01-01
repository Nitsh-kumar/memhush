//! Health-only harness fixture. No storage or administrative operations.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};

fn main() -> std::io::Result<()> {
    let path = std::env::var_os("MEMHUSH_SOCKET").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "set MEMHUSH_SOCKET in a private directory",
        )
    })?;
    let listener = UnixListener::bind(path)?;
    for stream in listener.incoming() {
        handle(stream?);
    }
    Ok(())
}

fn handle(mut stream: UnixStream) {
    let mut line = String::new();
    if BufReader::new(&stream)
        .take(65537)
        .read_line(&mut line)
        .is_err()
        || line.len() > 65536
        || !line.ends_with('\n')
    {
        return;
    }
    let Ok(request) = serde_json::from_str::<Value>(&line) else {
        return;
    };
    let Some(id) = request["id"].as_str() else {
        return;
    };
    let reply = if request["v"] == 1
        && request["method"] == "memory.health"
        && request["params"] == json!({})
    {
        json!({"v":1,"id":id,"ok":true,"result":{"v":1,"locked":true}})
    } else {
        json!({"v":1,"id":id,"ok":false,"error":{"code":"invalid"}})
    };
    let _ = writeln!(stream, "{reply}");
}
