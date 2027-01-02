use super::{Id, Project, StoreError, Vault};
use pm_core::{Permission, Principal};
use rusqlite::{Connection, params};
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

fn save_principal(
    db: &Connection,
    project: &Project,
    principal: Principal,
) -> Result<String, StoreError> {
    match principal {
        Principal::Local => Ok("local".to_owned()),
        Principal::Adapter { host, adapter_id } => {
            if !super::grants::allows(db, project, host, Permission::Save)? {
                return Err(StoreError::Forbidden);
            }
            let host = super::grants::host_key(host)?;
            Ok(format!("{host}:{adapter_id}"))
        }
    }
}

pub(super) fn invalidate_adapter_saves(
    db: &Connection,
    project: Id,
    host: &str,
) -> Result<(), StoreError> {
    let prefix = format!("{host}:");
    db.execute(
        "UPDATE tickets SET state='invalidated',fingerprint=NULL,fact_id=NULL,revision_id=NULL
         WHERE project_id=?1 AND substr(principal,1,length(?2))=?2
           AND method='memory.save' AND state IN ('pending','committed')",
        params![project.as_bytes(), prefix],
    )
    .map_err(|_| StoreError::Locked)?;
    Ok(())
}

impl Vault {
    /// Issue an encrypted local save ticket. Pending capacity spans all projects.
    /// # Errors
    /// Rejects stale scopes, exhausted capacity and failed commits.
    pub fn begin_local_save(&mut self, project: &Project) -> Result<Ticket, StoreError> {
        self.begin_save_checked(project, Principal::Local, || Ok(()))
    }

    /// Issue a ticket while holding the returned authorization through commit.
    /// # Errors
    /// Rejects stale scopes, exhausted capacity, denied authorization and failed commits.
    pub fn begin_save_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<Ticket, StoreError> {
        let tx = self.db.transaction().map_err(|_| StoreError::Locked)?;
        let principal = save_principal(&tx, project, principal)?;
        let now = OffsetDateTime::now_utc();
        let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
        let id = Id::new();
        let expires_at = utc(now + Duration::hours(pm_core::TICKET_LIFETIME_HOURS))?;
        tx.execute("DELETE FROM tickets WHERE deadline <= ?1", [utc(now)?])
            .map_err(|_| StoreError::Locked)?;
        let pending: i64 = tx
            .query_one(
                "SELECT count(*) FROM tickets WHERE principal=?1 AND state='pending'",
                [&principal],
                |row| row.get(0),
            )
            .map_err(|_| StoreError::Locked)?;
        if pending >= pm_core::MAX_PENDING_TICKETS {
            return Err(StoreError::Busy);
        }
        let inserted = tx
            .execute(
                "INSERT INTO tickets(id,project_id,generation,principal,method,deadline,state)
            SELECT ?1,id,generation,?6,'memory.save',?2,'pending' FROM projects
            WHERE id=?3 AND generation=?4 AND root COLLATE BINARY=?5",
                params![
                    id.as_bytes(),
                    expires_at,
                    project.id.as_bytes(),
                    generation,
                    project.canonical_root,
                    principal
                ],
            )
            .map_err(|_| StoreError::Locked)?;
        if inserted != 1 {
            return Err(StoreError::StaleGeneration);
        }
        let _authorization = authorize_commit()?;
        tx.commit().map_err(|_| StoreError::Locked)?;
        Ok(Ticket {
            id,
            generation: project.generation,
            expires_at,
        })
    }
}

pub struct SaveReceipt {
    pub fact_id: Id,
    pub revision_id: Id,
}

impl Vault {
    /// Atomically commit a local save and its minimal receipt, or replay that receipt.
    /// # Errors
    /// Rejects invalid text, stale generation, incorrect ticket bindings, expired
    /// requests, conflicting retries and failed transactions.
    pub fn save_local(
        &mut self,
        project: &Project,
        ticket: &Ticket,
        text: &str,
    ) -> Result<SaveReceipt, StoreError> {
        self.save_checked(project, Principal::Local, ticket, text, || Ok(()))
    }

    /// Hold the returned authorization through the effect and receipt commit.
    /// # Errors
    /// Rejects invalid or unauthorized operations, ticket binding failures and conflicts.
    pub fn save_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        ticket: &Ticket,
        text: &str,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<SaveReceipt, StoreError> {
        use rusqlite::{OptionalExtension, TransactionBehavior};
        use sha2::{Digest, Sha256};
        if !pm_core::valid_text(text) {
            return Err(StoreError::Invalid);
        }
        if ticket.generation != project.generation {
            return Err(StoreError::StaleGeneration);
        }
        let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Locked)?;
        let now = utc(OffsetDateTime::now_utc())?;
        let current:bool=tx.query_one("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND generation=?2 AND root COLLATE BINARY=?3)",
            params![project.id.as_bytes(),generation,project.canonical_root],|row|row.get(0)).map_err(|_|StoreError::Locked)?;
        if !current {
            return Err(StoreError::StaleGeneration);
        }
        let principal = save_principal(&tx, project, principal)?;
        let (state,stored,fact,revision)=tx.query_one(
            "SELECT state,fingerprint,fact_id,revision_id FROM tickets WHERE id=?1 AND project_id=?2
             AND generation=?3 AND principal=?6 AND method='memory.save' AND deadline=?4 AND deadline>?5",
            params![ticket.id.as_bytes(),project.id.as_bytes(),generation,ticket.expires_at,now,principal],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<[u8;32]>>(1)?,r.get::<_,Option<[u8;16]>>(2)?,r.get::<_,Option<[u8;16]>>(3)?))
        ).optional().map_err(|_|StoreError::Locked)?.ok_or(StoreError::ExpiredMutation)?;
        // The method is bound separately. Its only parameter is exact UTF-8 text.
        let fingerprint: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        match state.as_str() {
            "committed" => {
                if stored != Some(fingerprint) {
                    return Err(StoreError::Conflict);
                }
                return Ok(SaveReceipt {
                    fact_id: Id::from_bytes(fact.ok_or(StoreError::Locked)?),
                    revision_id: Id::from_bytes(revision.ok_or(StoreError::Locked)?),
                });
            }
            "pending" => (),
            _ => return Err(StoreError::ExpiredMutation),
        }
        let fact_id = Id::new();
        let revision_id = Id::new();
        tx.execute(
            "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
            [project.id.as_bytes(), fact_id.as_bytes()],
        )
        .map_err(|_| StoreError::Locked)?;
        let sequence = super::next_sequence(&tx, project.id)?;
        tx.execute(
            "INSERT INTO revisions(project_id,fact_id,id,sequence,text,source,effective_at,recorded_at)
             VALUES(?1,?2,?3,?4,?5,?7,?6,?6)",
            params![project.id.as_bytes(),fact_id.as_bytes(),revision_id.as_bytes(),sequence,text,now,principal],
        )
        .map_err(|_| StoreError::Locked)?;
        let changed = tx
            .execute(
                "UPDATE tickets SET state='committed',fingerprint=?1,fact_id=?2,revision_id=?3
            WHERE id=?4 AND project_id=?5 AND state='pending' AND deadline>?6",
                params![
                    fingerprint,
                    fact_id.as_bytes(),
                    revision_id.as_bytes(),
                    ticket.id.as_bytes(),
                    project.id.as_bytes(),
                    utc(OffsetDateTime::now_utc())?
                ],
            )
            .map_err(|_| StoreError::Locked)?;
        if changed != 1 {
            return Err(StoreError::ExpiredMutation);
        }
        let _authorization = authorize_commit()?;
        tx.commit().map_err(|_| StoreError::Locked)?;
        Ok(SaveReceipt {
            fact_id,
            revision_id,
        })
    }
}
