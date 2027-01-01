use super::{Id, Project, StoreError, Vault};
use rusqlite::params;
use time::{Duration, OffsetDateTime, macros::format_description};

pub(super) const TICKETS: &str = "CREATE TABLE tickets (
    id BLOB PRIMARY KEY NOT NULL CHECK(length(id)=16),
    project_id BLOB NOT NULL REFERENCES projects(id),
    generation INTEGER NOT NULL CHECK(generation>0),
    principal TEXT NOT NULL,
    method TEXT NOT NULL,
    deadline TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','committed','invalidated')),
    fingerprint BLOB,
    fact_id BLOB,
    revision_id BLOB
) STRICT";
pub(super) const PENDING: &str =
    "CREATE INDEX ticket_limit ON tickets(principal,state,deadline,project_id)";

pub struct Ticket {
    pub id: Id,
    pub generation: u64,
    pub expires_at: String,
}

fn utc(at: OffsetDateTime) -> Result<String, StoreError> {
    at.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]Z"
    ))
    .map_err(|_| StoreError::Locked)
}

impl Vault {
    /// Issue an encrypted local save ticket. Pending capacity spans all projects.
    /// # Errors
    /// Rejects stale scopes, exhausted capacity and failed commits.
    pub fn begin_local_save(&mut self, project: &Project) -> Result<Ticket, StoreError> {
        let tx = self.db.transaction().map_err(|_| StoreError::Locked)?;
        let now = OffsetDateTime::now_utc();
        let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
        let id = Id::new();
        let expires_at = utc(now + Duration::hours(pm_core::TICKET_LIFETIME_HOURS))?;
        tx.execute("DELETE FROM tickets WHERE deadline <= ?1", [utc(now)?])
            .map_err(|_| StoreError::Locked)?;
        let pending: i64 = tx
            .query_one(
                "SELECT count(*) FROM tickets WHERE principal='local' AND state='pending'",
                [],
                |row| row.get(0),
            )
            .map_err(|_| StoreError::Locked)?;
        if pending >= pm_core::MAX_PENDING_TICKETS {
            return Err(StoreError::Busy);
        }
        let inserted = tx
            .execute(
                "INSERT INTO tickets(id,project_id,generation,principal,method,deadline,state)
            SELECT ?1,id,generation,'local','memory.save',?2,'pending' FROM projects
            WHERE id=?3 AND generation=?4 AND root COLLATE BINARY=?5",
                params![
                    id.as_bytes(),
                    expires_at,
                    project.id.as_bytes(),
                    generation,
                    project.canonical_root
                ],
            )
            .map_err(|_| StoreError::Locked)?;
        if inserted != 1 {
            return Err(StoreError::StaleGeneration);
        }
        tx.commit().map_err(|_| StoreError::Locked)?;
        Ok(Ticket {
            id,
            generation: project.generation,
            expires_at,
        })
    }
}
