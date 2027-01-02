use super::{Id, Project, StoreError, Ticket, Vault};
use pm_core::{Principal, WriteMethod};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

pub(super) const PINS: &str = "CREATE TABLE pins (
    project_id BLOB NOT NULL,
    fact_id BLOB NOT NULL,
    revision_id BLOB NOT NULL,
    confirmation_sequence INTEGER NOT NULL CHECK(confirmation_sequence > 0),
    PRIMARY KEY(project_id,fact_id),
    FOREIGN KEY(project_id,fact_id,revision_id) REFERENCES revisions(project_id,fact_id,id) ON DELETE CASCADE
) STRICT";
pub(super) const PIN_ORDER: &str =
    "CREATE INDEX active_pin_order ON pins(project_id,confirmation_sequence DESC)";

pub struct PinnedFact {
    pub fact_id: Id,
    pub revision_id: Id,
    pub text: String,
    pub source: String,
    pub effective_at: String,
}

pub struct PinChange {
    pub fact_id: Id,
    pub revision_id: Id,
    pub enabled: bool,
}

pub(super) fn clear(db: &Connection, project: Id, fact: Id) -> Result<(), StoreError> {
    db.execute(
        "DELETE FROM pins WHERE project_id=?1 AND fact_id=?2",
        [project.as_bytes(), fact.as_bytes()],
    )
    .map_err(|_| StoreError::Locked)?;
    Ok(())
}

fn ensure_revision(db: &Connection, project: Id, pin: &PinChange) -> Result<(), StoreError> {
    let exists: bool = db
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM revisions WHERE project_id=?1 AND fact_id=?2 AND id=?3)",
            params![
                project.as_bytes(),
                pin.fact_id.as_bytes(),
                pin.revision_id.as_bytes()
            ],
            |row| row.get(0),
        )
        .map_err(|_| StoreError::Locked)?;
    if !exists {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

fn ensure_current(
    db: &Connection,
    project: &Project,
    pin: &PinChange,
    now: OffsetDateTime,
) -> Result<(), StoreError> {
    let current = super::reads::revision_at(db, project, pin.fact_id, now, now)?;
    if current.is_none_or(|revision| revision.id != pin.revision_id) {
        return Err(StoreError::Invalid);
    }
    Ok(())
}

impl Vault {
    /// Read current pins at the daemon's clock.
    /// # Errors
    /// Rejects stale projects and unreadable stores.
    pub fn pins(&self, project: &Project, limit: u16) -> Result<Vec<PinnedFact>, StoreError> {
        self.pins_at(project, OffsetDateTime::now_utc(), limit)
    }

    /// Confirm or remove approval for one exact revision.
    /// # Errors
    /// Rejects unauthorized changes, stale or mismatched tickets and invisible revisions.
    pub fn set_pin_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        ticket: &Ticket,
        pin: &PinChange,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<(), StoreError> {
        let mut fingerprint = Sha256::new();
        fingerprint.update(pin.fact_id.as_bytes());
        fingerprint.update(pin.revision_id.as_bytes());
        fingerprint.update([u8::from(pin.enabled)]);
        let fingerprint = fingerprint.finalize().into();
        let mutation = self.open_write(project, principal, WriteMethod::Pin, ticket)?;
        let ids = (pin.fact_id, pin.revision_id);
        if let Some(prior) = mutation.replay(fingerprint)? {
            return if prior == ids {
                Ok(())
            } else {
                Err(StoreError::Locked)
            };
        }
        ensure_revision(&mutation.tx, project.id, pin)?;
        if pin.enabled {
            ensure_current(&mutation.tx, project, pin, mutation.instant)?;
            let confirmation = super::next_sequence(&mutation.tx, project.id)?;
            mutation.tx.execute(
                "INSERT INTO pins(project_id,fact_id,revision_id,confirmation_sequence) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(project_id,fact_id) DO UPDATE SET
                   revision_id=excluded.revision_id, confirmation_sequence=excluded.confirmation_sequence",
                params![project.id.as_bytes(), pin.fact_id.as_bytes(), pin.revision_id.as_bytes(), confirmation],
            ).map_err(|_| StoreError::Locked)?;
        } else {
            mutation
                .tx
                .execute(
                    "DELETE FROM pins WHERE project_id=?1 AND fact_id=?2 AND revision_id=?3",
                    params![
                        project.id.as_bytes(),
                        pin.fact_id.as_bytes(),
                        pin.revision_id.as_bytes()
                    ],
                )
                .map_err(|_| StoreError::Locked)?;
        }
        mutation.commit(project.id, ticket, fingerprint, Some(ids), authorize_commit)
    }

    /// Read still-current pinned revisions in confirmation order.
    /// # Errors
    /// Rejects stale projects and unreadable stores.
    pub fn pins_at(
        &self,
        project: &Project,
        now: OffsetDateTime,
        limit: u16,
    ) -> Result<Vec<PinnedFact>, StoreError> {
        let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
        let now = super::tickets::utc(now.to_offset(time::UtcOffset::UTC))?;
        let present: bool = self.db.query_one(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND generation=?2 AND root COLLATE BINARY=?3)",
            params![project.id.as_bytes(), generation, project.canonical_root], |row| row.get(0),
        ).map_err(|_| StoreError::Locked)?;
        if !present {
            return Err(StoreError::NotFound);
        }
        let mut query = self
            .db
            .prepare_cached(
                "SELECT r.fact_id,r.id,r.text,r.source,r.effective_at
             FROM pins p JOIN revisions r
               ON r.project_id=p.project_id AND r.fact_id=p.fact_id AND r.id=p.revision_id
             WHERE p.project_id=?1 AND r.effective_at<=?2 AND r.recorded_at<=?2
               AND NOT EXISTS (
                   SELECT 1 FROM revisions n
                   WHERE n.project_id=p.project_id AND n.fact_id=p.fact_id
                     AND n.sequence>r.sequence AND n.effective_at<=?2 AND n.recorded_at<=?2
               )
             ORDER BY p.confirmation_sequence DESC LIMIT ?3",
            )
            .map_err(|_| StoreError::Locked)?;
        query
            .query_map(params![project.id.as_bytes(), now, limit], |row| {
                Ok(PinnedFact {
                    fact_id: Id::from_bytes(row.get(0)?),
                    revision_id: Id::from_bytes(row.get(1)?),
                    text: row.get(2)?,
                    source: row.get(3)?,
                    effective_at: row.get(4)?,
                })
            })
            .map_err(|_| StoreError::Locked)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| StoreError::Locked)
    }
}
