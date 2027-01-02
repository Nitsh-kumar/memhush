//! Per-account daemon. Every launch starts locked.
mod admin;
mod admission;
use admin::State;
use admission::Admission;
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

struct Server {
    state: Mutex<State>,
    admission: Admission,
}

impl Server {
    fn new(state: State) -> Self {
        Self {
            state: Mutex::new(state),
            admission: Admission::default(),
        }
    }
}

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
    let server = Arc::new(Server::new(State::new(dir)));
    let mut clients: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for stream in listener.incoming() {
        let stream = stream?;
        clients.retain(|client| !client.is_finished());
        if clients.len() < MAX_CLIENTS {
            let server = Arc::clone(&server);
            clients.push(std::thread::Builder::new().spawn(move || {
                let mut session = None;
                let _ = handle(&stream, &server, &mut session);
                if let Some(id) = session
                    && let Ok(mut guard) = server.state.lock()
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
    server: &Server,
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
        let request = match parse_request(&line) {
            Ok(request) => request,
            Err(Some(reply)) => {
                if !deliver(&mut stream, &reply)? {
                    return Ok(());
                }
                continue;
            }
            Err(None) => return Ok(()),
        };
        let locking = request.is_local_lock(*session);
        let permit = match server.admission.enter(locking) {
            Ok(permit) => permit,
            Err(error) => {
                let reply = failure(&request.id, error_code(&error));
                if !deliver(&mut stream, &reply)? {
                    return Ok(());
                }
                continue;
            }
        };
        let reply = {
            let Ok(mut state) = server.state.lock() else {
                return Ok(());
            };
            response(&request, &mut state, session, &permit)
        };
        #[cfg(test)]
        admin::observe_request("before_delivery");
        #[cfg(all(test, target_os = "macos"))]
        crash::before_delivery(&reply);
        // The active slot excludes concurrent writes, but scheduled changes
        // can become effective while a successful read awaits delivery.
        let reply = if matches!(
            request.method.as_str(),
            "memory.pins" | "memory.search" | "memory.recall"
        ) && reply["ok"] == true
        {
            let Ok(mut state) = server.state.lock() else {
                return Ok(());
            };
            response(&request, &mut state, session, &permit)
        } else {
            reply
        };
        // A committed operation keeps its acknowledgment. Lock cannot
        // acquire the active slot until that delivery ends.
        let committed = request.acknowledges_effect() && reply["ok"] == true;
        let reply = if permit.start_delivery() || committed {
            reply
        } else {
            failure(&request.id, "locked")
        };
        if !deliver(&mut stream, &reply)? {
            return Ok(());
        }
    }
}

fn deliver(stream: &mut &UnixStream, reply: &Value) -> std::io::Result<bool> {
    let frame = format!("{reply}\n");
    if frame.len() > FRAME_LIMIT {
        // The opaque ID cannot be truncated or replaced.
        return Ok(false);
    }
    stream.write_all(frame.as_bytes())?;
    Ok(true)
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

impl Request {
    fn acknowledges_effect(&self) -> bool {
        matches!(
            self.method.as_str(),
            "admin.init" | "admin.unlock" | "admin.register" | "mutation.begin"
        ) || pm_core::WriteMethod::from_wire(&self.method).is_some()
    }

    fn is_local_lock(&self, bound: Option<pm_core::Id>) -> bool {
        self.method == "admin.lock"
            && bound.is_none()
            && self.session.is_none()
            && self.mutation_id.is_none()
            && self.generation.is_none()
            && self.expires_at.is_none()
            && self
                .params
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
    }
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

fn parse_request(line: &[u8]) -> Result<Request, Option<Value>> {
    // Serde also accepts positional arrays for structs. The wire format requires an object.
    if !line.trim_ascii_start().starts_with(b"{") {
        return Err(None);
    }
    let Ok(request) = serde_json::from_slice::<Request>(line) else {
        // Recover only the correlation ID. Never execute a partially parsed request.
        let reply = serde_json::from_slice::<Value>(line)
            .ok()
            .and_then(|envelope| envelope["id"].as_str().map(|id| failure(id, "invalid")));
        return Err(reply);
    };
    let id = request.id.as_str();
    if id.is_empty() || id.len() > ID_LIMIT {
        return Err(Some(failure(id, "invalid")));
    }
    if request.v != 1 {
        return Err(Some(failure(id, "unsupported_version")));
    }
    Ok(request)
}

fn response(
    request: &Request,
    state: &mut State,
    session: &mut Option<pm_core::Id>,
    permit: &admission::Permit<'_>,
) -> Value {
    match state.dispatch(request, session, permit) {
        Ok(result) => json!({"v":1,"id":request.id,"ok":true,"result":result}),
        Err(error) => failure(&request.id, error_code(&error)),
    }
}

fn error_code(error: &StoreError) -> &'static str {
    match error {
        StoreError::Conflict => "conflict",
        StoreError::ExpiredMutation => "expired_mutation",
        StoreError::Busy => "daemon_busy",
        StoreError::StaleGeneration => "stale_generation",
        StoreError::Forbidden => "forbidden",
        StoreError::Locked => "locked",
        StoreError::Invalid => "invalid",
        StoreError::NotFound => "not_found",
    }
}

#[cfg(all(test, target_os = "macos"))]
mod crash;
