//! Local client. The daemon owns storage and key access.
mod admin;
mod facts;
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::{fs::FileTypeExt, net::UnixStream};
use std::path::PathBuf;
use std::time::Duration;

const LIMIT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Success<T> {
    v: u64,
    id: String,
    ok: bool,
    #[serde(deserialize_with = "object")]
    result: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    v: u64,
    id: String,
    ok: bool,
    #[serde(deserialize_with = "object")]
    error: Denial,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Denial {
    code: String,
}

impl std::fmt::Display for Denial {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.code)
    }
}

impl std::error::Error for Denial {}

fn denial(error: &io::Error) -> Option<&Denial> {
    error.get_ref()?.downcast_ref()
}

// Serde structs also accept positional arrays by default. Require a named map.
fn object<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(input: D) -> Result<T, D::Error> {
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a result object")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    input.deserialize_map(Object(std::marker::PhantomData))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Health {
    v: u64,
    locked: bool,
}

fn connect() -> io::Result<UnixStream> {
    let path = PathBuf::from(std::env::var_os("MEMHUSH_SOCKET").ok_or(io::ErrorKind::NotFound)?);
    pm_core::validate_directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let meta = path.symlink_metadata()?;
    if !meta.file_type().is_socket() || !pm_core::owner_only(&meta, 0o600) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let stream = UnixStream::connect(path)?;
    let timeout = Some(Duration::from_secs(5));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    Ok(stream)
}

fn request<T: serde::de::DeserializeOwned>(method: &str, params: &Value) -> io::Result<T> {
    request_on(
        &mut BufReader::new(connect()?),
        json!({"method":method,"params":params}),
    )
}

fn request_on<T: serde::de::DeserializeOwned>(
    stream: &mut BufReader<UnixStream>,
    mut request: Value,
) -> io::Result<T> {
    let id = pm_core::Id::new().to_string();
    request["v"] = json!(1);
    request["id"] = json!(id);
    let frame = format!("{request}\n");
    if frame.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    stream.get_mut().write_all(frame.as_bytes())?;
    let mut line = Vec::new();
    stream.take(LIMIT as u64).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') || !line.trim_ascii_start().starts_with(b"{") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Ok(reply) = serde_json::from_slice::<Success<T>>(&line) {
        return if reply.v == 1 && reply.id == id && reply.ok {
            Ok(reply.result)
        } else {
            Err(io::ErrorKind::InvalidData.into())
        };
    }
    let reply: Failure = serde_json::from_slice(&line)?;
    if reply.v != 1
        || reply.id != id
        || reply.ok
        || !matches!(
            reply.error.code.as_str(),
            "invalid"
                | "unsupported_version"
                | "locked"
                | "forbidden"
                | "daemon_busy"
                | "stale_generation"
                | "expired_mutation"
                | "conflict"
                | "not_found"
        )
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Err(io::Error::other(reply.error))
}

fn health(doctor: bool) -> io::Result<()> {
    let state: Health = request("memory.health", &json!({}))?;
    if state.v != 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let label = if state.locked { "locked" } else { "unlocked" };
    if doctor {
        println!("Private socket verified. Protocol v1. Store is {label}.");
    } else {
        println!("{label}");
    }
    Ok(())
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    let result = match (command.as_deref().and_then(OsStr::to_str), args.next()) {
        (Some("status"), None) => health(false),
        (Some("doctor"), None) => health(true),
        (Some("init"), None) => admin::init(),
        (Some("unlock"), None) => admin::unlock(),
        (Some("lock"), None) => admin::lock(),
        (Some("save"), None) => facts::save(None),
        (Some("save"), Some(flag)) if flag == "--ticket" => {
            match args.next().filter(|_| args.next().is_none()) {
                Some(ticket) => match ticket.to_str() {
                    Some(ticket) => facts::save(Some(ticket)),
                    None => usage(),
                },
                None => usage(),
            }
        }
        (Some("correct"), Some(id)) => {
            let id = parse_id(&id);
            let effective_at = flag_value(&mut args, "--effective-at").unwrap_or_else(|| usage());
            let ticket = flag_value(&mut args, "--ticket");
            if args.next().is_some() {
                usage();
            }
            facts::correct(id, &effective_at, ticket.as_deref())
        }
        (Some(command @ ("pin" | "unpin")), Some(id)) => {
            let fact = parse_id(&id);
            let revision = parse_id(&args.next().unwrap_or_else(|| usage()));
            let ticket = flag_value(&mut args, "--ticket");
            if args.next().is_some() {
                usage();
            }
            facts::pin(fact, revision, command == "pin", ticket.as_deref())
        }
        (Some(command @ ("search" | "recall")), flag) => {
            let mut options = flag.into_iter().chain(args);
            let k = flag_value(&mut options, "--k").map_or(5, |value| {
                value
                    .parse::<u8>()
                    .ok()
                    .filter(|n| (1..=20).contains(n))
                    .unwrap_or_else(|| usage())
            });
            if options.next().is_some() {
                usage();
            }
            facts::retrieve(command, k)
        }
        (Some("generation"), None) => facts::generation(),
        (Some("purge"), Some(flag)) if flag == "--confirm" && args.next().is_none() => {
            facts::purge()
        }
        (Some("forget"), Some(id)) => {
            let fact = parse_id(&id);
            let ticket = flag_value(&mut args, "--ticket");
            if args.next().is_some() {
                usage();
            }
            facts::forget(fact, ticket.as_deref())
        }
        (Some("history"), Some(id)) => {
            let id = parse_id(&id);
            let after_sequence = flag_value(&mut args, "--after-sequence")
                .map(|value| value.parse().unwrap_or_else(|_| usage()));
            if args.next().is_some() {
                usage();
            }
            facts::history(id, after_sequence)
        }
        (Some("register"), Some(path)) if args.next().is_none() => {
            admin::register(std::path::Path::new(&path))
        }
        _ => usage(),
    };
    if let Err(error) = result {
        if let Some(error) = denial(&error) {
            eprintln!("Request denied ({error}).");
        } else {
            eprintln!(
                "Request unconfirmed. Check daemon availability and private socket settings."
            );
        }
        std::process::exit(1);
    }
}

fn parse_id(value: &OsStr) -> pm_core::Id {
    value
        .to_str()
        .and_then(|id| id.parse().ok())
        .unwrap_or_else(|| usage())
}

fn flag_value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Option<String> {
    args.next().map(|arg| {
        if arg != flag {
            usage();
        }
        args.next()
            .and_then(|value| value.into_string().ok())
            .unwrap_or_else(|| usage())
    })
}

fn usage() -> ! {
    eprintln!(
        "usage: memhush <status|doctor|init|unlock|lock|register ROOT|save [--ticket TICKET]|\n       correct FACT_ID --effective-at UTC [--ticket TICKET]|history FACT_ID [--after-sequence N]|\n       pin FACT_ID REVISION_ID [--ticket TICKET]|unpin FACT_ID REVISION_ID [--ticket TICKET]|\n       search [--k N]|recall [--k N]|forget FACT_ID [--ticket TICKET]|purge --confirm|generation>"
    );
    std::process::exit(2);
}
