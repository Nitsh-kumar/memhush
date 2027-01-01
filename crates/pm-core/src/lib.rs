//! Pure domain types for Memhush. No I/O, no dependencies.
//! See docs/protocol.md for the daemon contract these types serve.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Synthetic fixture ID. Replace with OS-generated UUIDs before persistent storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id([u8; 16]);

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl Id {
    pub fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or_default());
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut state =
            nanos ^ (n.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ u64::from(std::process::id());
        let mut bytes = [0u8; 16];
        for chunk in bytes.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
        }
        Self(bytes)
    }

    #[must_use]
    pub fn from_bytes(b: [u8; 16]) -> Self {
        Self(b)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl Default for Id {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Host {
    ClaudeCode,
    Codex,
    Hermes,
    OpenClaw,
    LocalCli,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    Save,
    Recall,
    Forget,
    AutomaticSharing,
}

/// Default-deny grant for one host in one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub host: Host,
    pub project_id: Id,
    pub allowed: BTreeSet<Permission>,
}

impl Grant {
    #[must_use]
    pub fn new(host: Host, project_id: Id) -> Self {
        Self {
            host,
            project_id,
            allowed: BTreeSet::new(),
        }
    }
    #[must_use]
    pub fn allows(&self, p: Permission) -> bool {
        self.allowed.contains(&p)
    }
}

/// A registered project: random ID bound to a user-confirmed canonical root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: Id,
    pub canonical_root: String,
    pub generation: u64,
}

impl Project {
    pub fn new(canonical_root: impl Into<String>) -> Self {
        Self {
            id: Id::new(),
            canonical_root: canonical_root.into(),
            generation: 1,
        }
    }
}

/// One immutable revision of a fact. Corrections append; nothing is edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub id: Id,
    pub fact_id: Id,
    pub prior_revision_id: Option<Id>,
    pub text: String,
    pub source: Host,
    pub effective_at: String, // UTC RFC 3339, microsecond precision
    pub recorded_at: String,  // UTC RFC 3339, microsecond precision
    pub sequence: u64,        // monotonic commit sequence
    pub pinned: bool,
}

/// Resolve the applicable revision at a knowledge cutoff: the latest
/// recorded sequence whose effective time is not in the future of the cutoff.
/// Returns None when no revision is applicable yet.
#[must_use]
pub fn applicable_revision<'a>(
    revisions: &'a [Revision],
    effective_cutoff: &str,
) -> Option<&'a Revision> {
    revisions
        .iter()
        .filter(|r| r.effective_at.as_str() <= effective_cutoff)
        .max_by_key(|r| r.sequence)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(seq: u64, effective: &str, text: &str) -> Revision {
        Revision {
            id: Id::from_bytes([u8::try_from(seq).unwrap(); 16]),
            fact_id: Id::from_bytes([42; 16]),
            prior_revision_id: None,
            text: text.into(),
            source: Host::LocalCli,
            effective_at: effective.into(),
            recorded_at: format!("2027-01-0{seq}T00:00:00.000000Z"),
            sequence: seq,
            pinned: false,
        }
    }

    #[test]
    fn future_correction_does_not_change_today() {
        let rs = vec![
            rev(1, "2027-01-01T00:00:00.000000Z", "Use Postgres"),
            rev(2, "2027-02-01T00:00:00.000000Z", "Use SQLite"),
        ];
        assert_eq!(
            applicable_revision(&rs, "2027-01-15T00:00:00.000000Z")
                .unwrap()
                .text,
            "Use Postgres"
        );
        assert_eq!(
            applicable_revision(&rs, "2027-02-15T00:00:00.000000Z")
                .unwrap()
                .text,
            "Use SQLite"
        );
        assert!(applicable_revision(&rs, "2026-12-31T00:00:00.000000Z").is_none());
    }

    #[test]
    fn grants_default_deny() {
        let g = Grant::new(Host::ClaudeCode, Id::from_bytes([1; 16]));
        assert!(!g.allows(Permission::Recall));
        assert!(!g.allows(Permission::Save));
    }

    #[test]
    fn ids_are_unique_enough() {
        let a = Id::new();
        let b = Id::new();
        assert_ne!(a, b);
        assert_eq!(a.to_string().len(), 36);
    }
}
