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
                let mut session = None;
                let _ = handle(&stream, &state, &mut session);
                if let Some(id) = session
                    && let Ok(mut guard) = state.lock()
                {
                    guard.disconnect(id);
                }
            })?);
        }
    }
    Ok(())
}

fn handle(
    mut stream: &UnixStream,
    state: &Mutex<State>,
    session: &mut Option<pm_core::Id>,
) -> std::io::Result<()> {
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
        let Some(reply) = response(&line, &mut guard, session) else {
            return Ok(());
        };
        let frame = format!("{reply}\n");
        if frame.len() > FRAME_LIMIT {
            // The opaque ID cannot be truncated or replaced.
            return Ok(());
        }
        #[cfg(all(test, target_os = "macos"))]
        crash::before_delivery(&reply);
        stream.write_all(frame.as_bytes())?;
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    v: u64,
    id: String,
    method: String,
    #[serde(default, deserialize_with = "present")]
    session: Option<String>,
    #[serde(default, deserialize_with = "present")]
    mutation_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    generation: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    expires_at: Option<String>,
    #[serde(deserialize_with = "parameters")]
    params: Value,
}

fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

fn parameters<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Value, D::Error> {
    struct Params;
    impl<'de> serde::de::Visitor<'de> for Params {
        type Value = Value;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique parameter names")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
            let mut params = serde_json::Map::new();
            while let Some((name, value)) = map.next_entry::<String, Value>()? {
                if params.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate parameter"));
                }
            }
            Ok(Value::Object(params))
        }
    }
    input.deserialize_map(Params)
}

fn failure(id: &str, code: &str) -> Value {
    json!({"v":1,"id":id,"ok":false,"error":{"code":code}})
}

fn response(line: &[u8], state: &mut State, session: &mut Option<pm_core::Id>) -> Option<Value> {
    // Serde also accepts positional arrays for structs. The wire format requires an object.
    if !line.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let Ok(request) = serde_json::from_slice::<Request>(line) else {
        // Recover only the correlation ID. Never execute a partially parsed request.
        let envelope = serde_json::from_slice::<Value>(line).ok()?;
        return Some(failure(envelope["id"].as_str()?, "invalid"));
    };
    let id = request.id.as_str();
    if id.is_empty() || id.len() > ID_LIMIT {
        return Some(failure(id, "invalid"));
    }
    if request.v != 1 {
        return Some(failure(id, "unsupported_version"));
    }
    Some(match state.dispatch(&request, session) {
        Ok(result) => json!({"v":1,"id":id,"ok":true,"result":result}),
        Err(error) => {
            let code = match error {
                StoreError::Conflict => "conflict",
                StoreError::ExpiredMutation => "expired_mutation",
                StoreError::Busy => "daemon_busy",
                StoreError::StaleGeneration => "stale_generation",
                StoreError::Forbidden => "forbidden",
                StoreError::Locked => "locked",
                StoreError::Invalid => "invalid",
                StoreError::NotFound => "not_found",
            };
            failure(id, code)
        }
    })
}

#[cfg(all(test, target_os = "macos"))]
mod crash;
