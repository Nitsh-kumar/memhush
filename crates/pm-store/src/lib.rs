//! Encrypted storage boundary. `MemoryStore` remains a synthetic fixture only.
mod vault;
pub use pm_core::validate_directory;
pub use vault::{
    HistoryEntry, PinChange, PinnedFact, RevisionReceipt, RevisionWrite, SearchHit, Ticket, Vault,
};
mod keys;
#[cfg(target_os = "macos")]
pub use keys::MacKeychain;
pub use keys::{DatabaseKey, KeyProvider};
mod registry;
pub use registry::ProjectRegistry;

use pm_core::Revision;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug)]
pub enum StoreError {
    Conflict,
    ExpiredMutation,
    Busy,
    StaleGeneration,
    Forbidden,
    Locked,
    NotFound,
    Invalid,
}

#[derive(Default)]
pub struct MemoryStore {
    revisions: Mutex<HashMap<pm_core::Id, Vec<Revision>>>,
}

impl MemoryStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// # Errors
    /// Rejects empty text and text over 8 KiB.
    /// # Panics
    /// Panics if a previous writer poisoned the fixture lock.
    pub fn append_revision(&self, rev: Revision) -> Result<(), StoreError> {
        if !pm_core::valid_text(&rev.text) {
            return Err(StoreError::Invalid);
        }
        self.revisions
            .lock()
            .expect("poisoned")
            .entry(rev.fact_id)
            .or_default()
            .push(rev);
        Ok(())
    }

    /// # Panics
    /// Panics if a previous writer poisoned the fixture lock.
    pub fn revisions_of(&self, fact_id: pm_core::Id) -> Vec<Revision> {
        self.revisions
            .lock()
            .expect("poisoned")
            .get(&fact_id)
            .cloned()
            .unwrap_or_default()
    }

    /// # Errors
    /// Returns an error when the fact is missing.
    /// # Panics
    /// Panics if a previous writer poisoned the fixture lock.
    pub fn forget(&self, fact_id: pm_core::Id) -> Result<(), StoreError> {
        let removed = self
            .revisions
            .lock()
            .expect("poisoned")
            .remove(&fact_id)
            .is_some();
        if removed {
            Ok(())
        } else {
            Err(StoreError::NotFound)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_core::{Host, Id};

    fn rev(fact: Id, seq: u64) -> Revision {
        Revision {
            id: Id::from_bytes([u8::try_from(seq).unwrap(); 16]),
            fact_id: fact,
            prior_revision_id: None,
            text: "decision".into(),
            source: Host::LocalCli,
            effective_at: "2027-01-01T00:00:00.000000Z".into(),
            recorded_at: "2027-01-01T00:00:00.000000Z".into(),
            sequence: seq,
            pinned: false,
        }
    }

    #[test]
    fn append_then_forget() {
        let s = MemoryStore::new();
        let fact = Id::from_bytes([7; 16]);
        s.append_revision(rev(fact, 1)).unwrap();
        assert_eq!(s.revisions_of(fact).len(), 1);
        s.forget(fact).unwrap();
        assert_eq!(s.revisions_of(fact), [] as [pm_core::Revision; 0]);
        assert!(matches!(s.forget(fact), Err(StoreError::NotFound)));
    }
}
