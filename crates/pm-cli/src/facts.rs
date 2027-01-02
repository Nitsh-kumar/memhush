//! Fact operations over a project-bound local daemon connection.
use super::{connect, denial, request_on};
use pm_core::{Id, WriteMethod};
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
            && is_utc_timestamp(&self.expires_at)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    fact_id: String,
    revision_id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Corrected {
    fact_id: String,
    revision_id: String,
    recorded_at: String,
    pinned: bool,
}

pub(super) fn save(original: Option<&str>) -> io::Result<()> {
    write::<Saved>(
        WriteMethod::Save,
        &json!({"text":read_text()?}),
        original,
        "save",
        |receipt| {
            receipt.fact_id.parse::<Id>().is_ok() && receipt.revision_id.parse::<Id>().is_ok()
        },
    )
}

pub(super) fn correct(fact_id: Id, effective_at: &str, original: Option<&str>) -> io::Result<()> {
    if !is_utc_timestamp(effective_at) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    write::<Corrected>(
        WriteMethod::Correct,
        &json!({"fact_id":fact_id.to_string(),"effective_at":effective_at,"text":read_text()?}),
        original,
        "correct FACT_ID --effective-at UTC",
        |receipt| {
            receipt.fact_id.parse::<Id>() == Ok(fact_id)
                && receipt.revision_id.parse::<Id>().is_ok()
                && is_utc_timestamp(&receipt.recorded_at)
                && !receipt.pinned
        },
    )
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HistoryPage {
    fact_id: String,
    revisions: Vec<HistoryRevision>,
    #[serde(deserialize_with = "nullable")]
    next_sequence: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HistoryRevision {
    revision_id: String,
    #[serde(deserialize_with = "nullable")]
    prior_revision_id: Option<String>,
    sequence: u64,
    source: String,
    text: String,
    effective_at: String,
    recorded_at: String,
}

fn nullable<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(input)
}

pub(super) fn history(fact_id: Id, after_sequence: Option<u64>) -> io::Result<()> {
    let mut session = ProjectSession::open()?;
    let mut params = json!({"fact_id":fact_id.to_string()});
    if let Some(after_sequence) = after_sequence {
        params["after_sequence"] = json!(after_sequence);
    }
    let page: HistoryPage = session.request(json!({"method":"memory.history","params":params}))?;
    if page.fact_id.parse::<Id>() != Ok(fact_id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    print_json(&page)
}

fn is_utc_timestamp(value: &str) -> bool {
    OffsetDateTime::parse(value, &Rfc3339).is_ok_and(|instant| instant.offset().is_utc())
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct PinReceipt {
    fact_id: String,
    revision_id: String,
    enabled: bool,
}

pub(super) fn pin(
    fact_id: Id,
    revision_id: Id,
    enabled: bool,
    original: Option<&str>,
) -> io::Result<()> {
    let expected = PinReceipt {
        fact_id: fact_id.to_string(),
        revision_id: revision_id.to_string(),
        enabled,
    };
    let retry = if enabled {
        "pin FACT_ID REVISION_ID"
    } else {
        "unpin FACT_ID REVISION_ID"
    };
    write::<PinReceipt>(
        WriteMethod::Pin,
        &json!(expected),
        original,
        retry,
        |receipt| receipt == &expected,
    )
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ForgetReceipt {
    forgotten: bool,
}

pub(super) fn forget(fact: Id, original: Option<&str>) -> io::Result<()> {
    write::<ForgetReceipt>(
        WriteMethod::Forget,
        &json!({"fact_id": fact.to_string()}),
        original,
        "forget FACT_ID",
        |receipt| receipt.forgotten,
    )
}

fn read_text() -> io::Result<String> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((pm_core::MAX_TEXT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let text = String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidInput)?;
    if !pm_core::valid_text(&text) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(text)
}

fn write<T: serde::de::DeserializeOwned + Serialize>(
    method: WriteMethod,
    params: &Value,
    original: Option<&str>,
    retry_command: &str,
    valid_receipt: impl FnOnce(&T) -> bool,
) -> io::Result<()> {
    let mut session = ProjectSession::open()?;
    let retry_input = match method {
        // Purge must resolve lost replies through a fresh generation check.
        WriteMethod::Purge => return Err(io::ErrorKind::InvalidInput.into()),
        WriteMethod::Pin => "IDs",
        WriteMethod::Forget => "fact ID",
        WriteMethod::Save | WriteMethod::Correct => "text",
    };
    let method = method.as_str();
    let ticket: Ticket = match original {
        Some(ticket) => Ticket::parse(ticket)?,
        None => session.request(json!({"method":"mutation.begin","params":{"method":method}}))?,
    };
    if !ticket.valid_for(&session) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let result = session
        .request(json!({
            "method":method,"params":params,
            "mutation_id":ticket.mutation_id,"generation":ticket.generation,"expires_at":ticket.expires_at
        }))
        .and_then(|receipt: T| {
            if !valid_receipt(&receipt) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            print_json(&receipt)
        });
    if let Err(error) = &result
        && denial(error).is_none_or(|error| matches!(error.code.as_str(), "locked" | "daemon_busy"))
    {
        eprintln!(
            "To retry with the same {retry_input}, use memhush {retry_command} --ticket {}:{}:{}",
            ticket.generation, ticket.mutation_id, ticket.expires_at
        );
    }
    result
}

fn print_json(result: &impl Serialize) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, result)?;
    writeln!(output)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Results {
    facts: Vec<FactObject>,
}

// Reject positional arrays even when their fields match the struct order.
#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct FactObject(#[serde(deserialize_with = "super::object")] ScoredFact);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ScoredFact {
    fact_id: String,
    revision_id: String,
    text: String,
    source: String,
    effective_at: String,
    score: serde_json::Number,
}

fn valid_effective_time(raw: &str) -> bool {
    let Some((_, fraction)) = raw.split_once('.') else {
        return false;
    };
    let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
    digits == 6
        && OffsetDateTime::parse(raw, &Rfc3339)
            .is_ok_and(|time| time.offset().is_utc() && time.nanosecond().is_multiple_of(1_000))
}

pub(super) fn retrieve(command: &str, k: u8) -> io::Result<()> {
    let query = read_text()?;
    let mut session = ProjectSession::open()?;
    let page: Results = session.request(json!({
        "method": format!("memory.{command}"), "params": {"query":query,"k":k}
    }))?;
    if page.facts.len() > usize::from(k)
        || page.facts.iter().any(|FactObject(fact)| {
            fact.fact_id.parse::<Id>().is_err()
                || fact.revision_id.parse::<Id>().is_err()
                || !pm_core::valid_text(&fact.text)
                || fact.source.trim().is_empty()
                || !valid_effective_time(&fact.effective_at)
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    print_json(&page)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PurgeReceipt {
    purged: bool,
    generation: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Identified {
    session: String,
    generation: u64,
    project_id: String,
}

fn identified(root: &std::path::Path) -> io::Result<(ProjectSession, Id)> {
    let root = root.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let mut stream = BufReader::new(connect()?);
    let info: Identified = request_on(
        &mut stream,
        json!({"method":"session.open","params":{"root":root,"role":"local","include_project_id":true}}),
    )?;
    if info.session.is_empty() || info.session.len() > 256 || info.generation == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let id = info
        .project_id
        .parse()
        .map_err(|()| io::ErrorKind::InvalidData)?;
    let opened = Opened {
        session: info.session,
        generation: info.generation,
    };
    Ok((ProjectSession { stream, opened }, id))
}

pub(super) fn generation() -> io::Result<()> {
    let (session, id) = identified(&std::env::current_dir()?)?;
    print_json(&json!({"project_id":id.to_string(),"generation":session.opened.generation}))
}

pub(super) fn purge() -> io::Result<()> {
    let root = std::env::current_dir()?;
    let (mut session, project) = identified(&root)?;
    let method = WriteMethod::Purge.as_str();
    let ticket: Ticket =
        session.request(json!({"method":"mutation.begin","params":{"method":method}}))?;
    if !ticket.valid_for(&session) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let expected = ticket
        .generation
        .checked_add(1)
        .ok_or(io::ErrorKind::InvalidData)?;
    let reply:io::Result<PurgeReceipt> = session.request(json!({
        "method":method, "params":{"confirmed":true},
        "mutation_id":ticket.mutation_id,"generation":ticket.generation,"expires_at":ticket.expires_at
    }));
    match reply {
        Ok(receipt) if receipt.purged && receipt.generation == expected => {
            return print_json(&receipt);
        }
        Err(error) if denial(&error).is_some() => return Err(error),
        _ => {}
    }
    drop(session);
    if let Ok((fresh, id)) = identified(&root)
        && id == project
        && fresh.opened.generation > ticket.generation
    {
        return print_json(
            &json!({"purged_generation":ticket.generation,"current_generation":fresh.opened.generation}),
        );
    }
    eprintln!(
        "Purge unconfirmed for project {project}, generation {}. Run memhush generation in the original project. Only a matching project ID and higher generation confirm removal of the old generation. Do not repeat purge.",
        ticket.generation
    );
    Err(io::ErrorKind::InvalidData.into())
}
