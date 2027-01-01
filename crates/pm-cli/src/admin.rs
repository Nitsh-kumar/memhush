use super::{Deserialize, io, json, request};
use std::io::{BufRead, Read, Write};

fn confirm(warning: &str) -> io::Result<()> {
    let mut prompt = io::stderr().lock();
    writeln!(prompt, "{warning}")?;
    write!(prompt, "Type yes to confirm. ")?;
    prompt.flush()?;
    let mut answer = Vec::new();
    io::stdin().lock().take(6).read_until(b'\n', &mut answer)?;
    if !matches!(answer.as_slice(), b"yes\n" | b"yes\r\n") {
        writeln!(prompt, "Cancelled.")?;
        std::process::exit(1);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Initialized {
    initialized: bool,
    locked: bool,
}

pub fn init() -> io::Result<()> {
    confirm(
        "Losing the only Keychain key makes encrypted memories unrecoverable. There is no recovery.\nAll agent integrations are off. A shell under the same account can administer Memhush. Only use trusted hosts or isolate them from the CLI, socket, files and Keychain.",
    )?;
    let result: Initialized = request("admin.init", &json!({"accept_key_loss":true}))?;
    if !result.initialized || !result.locked {
        return Err(io::ErrorKind::InvalidData.into());
    }
    println!("Encrypted store initialized and locked.");
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Locked {
    locked: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unlocked {
    locked: bool,
    schema_version: u32,
}

pub fn lock() -> io::Result<()> {
    let result: Locked = request("admin.lock", &json!({}))?;
    if !result.locked {
        return Err(io::ErrorKind::InvalidData.into());
    }
    println!("locked");
    Ok(())
}

pub fn unlock() -> io::Result<()> {
    let result: Unlocked = request("admin.unlock", &json!({}))?;
    if result.locked || result.schema_version == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    println!("unlocked");
    Ok(())
}
