//! Per-account daemon. Every launch starts locked.
mod admin;
use admin::State;
use pm_store::StoreError;
use std::sync::{Arc, Mutex};
mod endpoint;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use std::time::{Duration, Instant};

const ID_LIMIT: usize = 256;
const IDLE: Duration = Duration::from_secs(60);
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);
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
    let dir = std::path::Path::new(&path)
        .parent()
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let state = Arc::new(Mutex::new(State::new(dir)));
    let mut clients: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for stream in listener.incoming() {
        let stream = stream?;
        clients.retain(|client| !client.is_finished());
        if clients.len() < MAX_CLIENTS {
            let state = Arc::clone(&state);
            clients.push(std::thread::Builder::new().spawn(move || {
                let _ = handle(&stream, &state);
            })?);
        }
    }
    Ok(())
}

fn handle(mut stream: &UnixStream, state: &Mutex<State>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    stream.set_write_timeout(Some(FRAME_TIMEOUT))?;
    let mut line = Vec::new();
    loop {
        stream.set_read_timeout(Some(IDLE))?;
        if reader.fill_buf()?.is_empty() {
            return Ok(());
        }
        line.clear();
        let deadline = Instant::now() + FRAME_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            stream.set_read_timeout(Some(remaining))?;
            let chunk = reader.fill_buf()?;
            let end = chunk.iter().position(|&byte| byte == b'\n');
            let len = end.map_or(chunk.len(), |pos| pos + 1);
            if len == 0 || line.len() + len > FRAME_LIMIT {
                return Ok(());
            }
            line.extend_from_slice(&chunk[..len]);
            reader.consume(len);
            if end.is_some() {
                break;
            }
        }
        // Serialize delivery with lock acknowledgement.
        let Ok(mut guard) = state.lock() else {
            return Ok(());
        };
        let Some(reply) = response(&line, &mut guard) else {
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

fn response(line: &[u8], state: &mut State) -> Option<Value> {
    let request = serde_json::from_slice::<Value>(line).ok()?;
    let id = request["id"].as_str()?;
    let reply = if id.is_empty() || id.len() > ID_LIMIT {
        json!({"v":1,"id":id,"ok":false,"error":{"code":"invalid"}})
    } else if request["v"].as_u64().is_some_and(|version| version != 1) {
        json!({"v":1,"id":id,"ok":false,"error":{"code":"unsupported_version"}})
    } else if request["v"] == 1
        && request.as_object().is_some_and(|fields| fields.len() == 4)
        && request["params"].is_object()
    {
        match state.dispatch(
            request["method"].as_str().unwrap_or_default(),
            &request["params"],
        ) {
            Ok(result) => json!({"v":1,"id":id,"ok":true,"result":result}),
            Err(error) => {
                let code = match error {
                    StoreError::Locked => "locked",
                    StoreError::Invalid => "invalid",
                    StoreError::NotFound => "not_found",
                };
                json!({"v":1,"id":id,"ok":false,"error":{"code":code}})
            }
        }
    } else {
        json!({"v":1,"id":id,"ok":false,"error":{"code":"invalid"}})
    };
    Some(reply)
}
