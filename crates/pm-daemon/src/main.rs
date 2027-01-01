//! Health-only harness fixture. No storage or administrative operations.
mod endpoint;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

fn main() -> std::io::Result<()> {
    let path = std::env::var_os("MEMHUSH_SOCKET").ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "set MEMHUSH_SOCKET in a private directory",
        )
    })?;
    let (_instance, listener) = endpoint::bind(std::path::Path::new(&path))?;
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
    let _ = writeln!(stream, "{reply}");
}
