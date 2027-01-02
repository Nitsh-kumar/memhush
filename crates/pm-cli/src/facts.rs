//! Explicit local writes over a project-bound daemon connection.
use super::{connect, denial, request_on};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Opened {
    session: String,
    generation: u64,
}

struct ProjectSession {
    stream: BufReader<UnixStream>,
    opened: Opened,
}

impl ProjectSession {
    fn open() -> io::Result<Self> {
        let root = std::env::current_dir()?;
        let root = root.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let mut stream = BufReader::new(connect()?);
        let opened: Opened = request_on(
            &mut stream,
            json!({"method":"session.open","params":{"root":root,"role":"local"}}),
        )?;
        if opened.session.is_empty() || opened.session.len() > 256 || opened.generation == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self { stream, opened })
    }

    fn request<T: serde::de::DeserializeOwned>(&mut self, mut request: Value) -> io::Result<T> {
        request["session"] = json!(self.opened.session);
        request_on(&mut self.stream, request)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    mutation_id: String,
    generation: u64,
    expires_at: String,
}

impl Ticket {
    fn parse(raw: &str) -> io::Result<Self> {
        let invalid = io::ErrorKind::InvalidInput;
        let (generation, rest) = raw.split_once(':').ok_or(invalid)?;
        let (id, expiry) = rest.split_once(':').ok_or(invalid)?;
        Ok(Self {
            mutation_id: id.to_owned(),
            generation: generation.parse().map_err(|_| invalid)?,
            expires_at: expiry.to_owned(),
        })
    }

    fn valid_for(&self, session: &ProjectSession) -> bool {
        self.mutation_id.parse::<pm_core::Id>().is_ok()
            && self.generation == session.opened.generation
            && self.expires_at.len() <= 64
            && OffsetDateTime::parse(&self.expires_at, &Rfc3339)
                .is_ok_and(|expiry| expiry.offset().is_utc())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    fact_id: String,
    revision_id: String,
}

pub(super) fn save(original: Option<&str>) -> io::Result<()> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((pm_core::MAX_TEXT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let text = String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidInput)?;
    if !pm_core::valid_text(&text) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut session = ProjectSession::open()?;
    let ticket: Ticket = match original {
        Some(ticket) => Ticket::parse(ticket)?,
        None => {
            session.request(json!({"method":"mutation.begin","params":{"method":"memory.save"}}))?
        }
    };
    if !ticket.valid_for(&session) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let result = submit_save(&mut session, &ticket, &text);
    if let Err(error) = &result
        && denial(error).is_none_or(|error| matches!(error.code.as_str(), "locked" | "daemon_busy"))
    {
        eprintln!(
            "To retry with the same text, use memhush save --ticket {}:{}:{}",
            ticket.generation, ticket.mutation_id, ticket.expires_at
        );
    }
    result
}

fn submit_save(session: &mut ProjectSession, ticket: &Ticket, text: &str) -> io::Result<()> {
    let result: Saved = session.request(json!({
        "method":"memory.save","params":{"text":text},
        "mutation_id":ticket.mutation_id,"generation":ticket.generation,"expires_at":ticket.expires_at
    }))?;
    if result.fact_id.parse::<pm_core::Id>().is_err()
        || result.revision_id.parse::<pm_core::Id>().is_err()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &result)?;
    writeln!(output)
}
