//! Claude Code hook adapter. Reads stdin JSON, 50 ms budget,
//! exit 0 silently on any failure. Never persists payloads.
use std::io::Read;
fn main() {
    let _ = std::io::stdin().lock().read_to_end(&mut Vec::new());
}
