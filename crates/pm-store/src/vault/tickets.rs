use super::{Id, Project, StoreError, Vault};
use pm_core::{Permission, Principal, WriteMethod};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use time::{
    Duration, OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description,
};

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

pub(super) fn utc(at: OffsetDateTime) -> Result<String, StoreError> {
    at.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6]Z"
    ))
    .map_err(|_| StoreError::Locked)
}

fn canonical_effective_at(raw: &str) -> Result<String, StoreError> {
    let (_, fractional) = raw.split_once('.').ok_or(StoreError::Invalid)?;
    let digits = fractional.get(..6).ok_or(StoreError::Invalid)?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit())
        || !matches!(&fractional[6..], "Z" | "z" | "+00:00" | "-00:00")
    {
        return Err(StoreError::Invalid);
    }
    let instant = OffsetDateTime::parse(raw, &Rfc3339).map_err(|_| StoreError::Invalid)?;
    // The parser represents a leap second as the final nanosecond of the
    // preceding second. Reject it instead of rounding to a different time.
    if !instant.nanosecond().is_multiple_of(1_000) {
        return Err(StoreError::Invalid);
    }
    utc(instant)
}

fn write_principal(
    db: &Connection,
    project: &Project,
    principal: Principal,
    method: WriteMethod,
) -> Result<String, StoreError> {
    match principal {
        Principal::Local => Ok("local".to_owned()),
        Principal::Adapter { host, adapter_id } => {
            let permission = match method {
                WriteMethod::Save => Permission::Save,
                WriteMethod::Forget => Permission::Forget,
                _ => return Err(StoreError::Forbidden),
            };
            if !super::grants::allows(db, project, host, permission)? {
                return Err(StoreError::Forbidden);
            }
            let host = super::grants::host_key(host)?;
            Ok(format!("{host}:{adapter_id}"))
        }
    }
}

pub(super) fn invalidate_adapter_writes(
    db: &Connection,
    project: Id,
    host: &str,
    method: WriteMethod,
) -> Result<(), StoreError> {
    let prefix = format!("{host}:");
    db.execute(
        "UPDATE tickets SET state='invalidated',fingerprint=NULL,fact_id=NULL,revision_id=NULL
         WHERE project_id=?1 AND substr(principal,1,length(?2))=?2
           AND method=?3 AND state IN ('pending','committed')",
        params![project.as_bytes(), prefix, method.as_str()],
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
        self.begin_write_checked(project, principal, WriteMethod::Save, authorize_commit)
    }

    /// Issue a scoped ticket for one project write.
    /// # Errors
    /// Rejects denied authority, stale scopes, exhausted capacity and failed commits.
    pub fn begin_write_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        method: WriteMethod,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<Ticket, StoreError> {
        let tx = self.db.transaction().map_err(|_| StoreError::Locked)?;
        let principal = write_principal(&tx, project, principal, method)?;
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
            SELECT ?1,id,generation,?6,?7,?2,'pending' FROM projects
            WHERE id=?3 AND generation=?4 AND root COLLATE BINARY=?5",
                params![
                    id.as_bytes(),
                    expires_at,
                    project.id.as_bytes(),
                    generation,
                    project.canonical_root,
                    principal,
                    method.as_str()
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

#[derive(Clone, Copy)]
pub enum RevisionWrite<'a> {
    Save(&'a str),
    Correct {
        fact_id: Id,
        text: &'a str,
        effective_at: &'a str,
    },
}

impl<'a> RevisionWrite<'a> {
    fn method(&self) -> WriteMethod {
        match self {
            Self::Save(_) => WriteMethod::Save,
            Self::Correct { .. } => WriteMethod::Correct,
        }
    }

    fn text(&self) -> &'a str {
        match self {
            Self::Save(text) | Self::Correct { text, .. } => text,
        }
    }

    fn fingerprint(&self) -> Result<[u8; 32], StoreError> {
        if !pm_core::valid_text(self.text()) {
            return Err(StoreError::Invalid);
        }
        let mut fingerprint = Sha256::new();
        if let Self::Correct {
            fact_id,
            effective_at,
            ..
        } = self
        {
            // UUID and canonical UTC time have fixed widths. The method is
            // bound separately, and save retains its existing text fingerprint.
            fingerprint.update(fact_id.as_bytes());
            fingerprint.update(effective_at.as_bytes());
        }
        fingerprint.update(self.text().as_bytes());
        Ok(fingerprint.finalize().into())
    }
}

pub struct RevisionReceipt {
    pub fact_id: Id,
    pub revision_id: Id,
    pub recorded_at: String,
}

struct TicketState {
    state: String,
    fingerprint: Option<[u8; 32]>,
    fact: Option<[u8; 16]>,
    revision: Option<[u8; 16]>,
}

fn checked_ticket(
    db: &Connection,
    project: Id,
    generation: i64,
    principal: &str,
    method: WriteMethod,
    ticket: &Ticket,
    now: &str,
) -> Result<TicketState, StoreError> {
    db.query_one(
        "SELECT state,fingerprint,fact_id,revision_id FROM tickets WHERE id=?1 AND project_id=?2
         AND generation=?3 AND principal=?6 AND method=?7 AND deadline=?4 AND deadline>?5",
        params![
            ticket.id.as_bytes(),
            project.as_bytes(),
            generation,
            ticket.expires_at,
            now,
            principal,
            method.as_str()
        ],
        |row| {
            Ok(TicketState {
                state: row.get(0)?,
                fingerprint: row.get(1)?,
                fact: row.get(2)?,
                revision: row.get(3)?,
            })
        },
    )
    .optional()
    .map_err(|_| StoreError::Locked)?
    .ok_or(StoreError::ExpiredMutation)
}

fn append_revision(
    db: &Connection,
    project: Id,
    principal: &str,
    write: RevisionWrite<'_>,
    now: &str,
) -> Result<RevisionReceipt, StoreError> {
    let (fact, prior, effective) = match write {
        RevisionWrite::Save(_) => {
            let fact = Id::new();
            db.execute(
                "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
                [project.as_bytes(), fact.as_bytes()],
            )
            .map_err(|_| StoreError::Locked)?;
            (fact, None, now)
        }
        RevisionWrite::Correct {
            fact_id,
            effective_at,
            ..
        } => {
            let prior = db.query_one(
                "SELECT id FROM revisions WHERE project_id=?1 AND fact_id=?2 ORDER BY sequence DESC LIMIT 1",
                [project.as_bytes(), fact_id.as_bytes()],
                |row| row.get::<_, [u8;16]>(0),
            ).optional().map_err(|_| StoreError::Locked)?.ok_or(StoreError::NotFound)?;
            super::pins::clear(db, project, fact_id)?;
            (fact_id, Some(prior), effective_at)
        }
    };
    let revision = Id::new();
    let sequence = super::next_sequence(db, project)?;
    db.execute(
        "INSERT INTO revisions(project_id,fact_id,id,prior_revision_id,sequence,text,source,effective_at,recorded_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![project.as_bytes(), fact.as_bytes(), revision.as_bytes(), prior, sequence, write.text(), principal, effective, now],
    ).map_err(|_| StoreError::Locked)?;
    Ok(RevisionReceipt {
        fact_id: fact,
        revision_id: revision,
        recorded_at: now.to_owned(),
    })
}

fn replay_revision(
    db: &Connection,
    project: Id,
    fact: Id,
    revision: Id,
) -> Result<RevisionReceipt, StoreError> {
    let recorded_at = db
        .query_one(
            "SELECT recorded_at FROM revisions WHERE project_id=?1 AND fact_id=?2 AND id=?3",
            params![project.as_bytes(), fact.as_bytes(), revision.as_bytes()],
            |row| row.get(0),
        )
        .map_err(|_| StoreError::Locked)?;
    Ok(RevisionReceipt {
        fact_id: fact,
        revision_id: revision,
        recorded_at,
    })
}

pub(super) struct OpenWrite<'a> {
    pub(super) tx: Transaction<'a>,
    pub(super) instant: OffsetDateTime,
    now: String,
    principal: String,
    state: TicketState,
}

impl OpenWrite<'_> {
    pub(super) fn replay(&self, fingerprint: [u8; 32]) -> Result<Option<(Id, Id)>, StoreError> {
        match self.state.state.as_str() {
            "committed" if self.state.fingerprint == Some(fingerprint) => {
                let fact = self.state.fact.ok_or(StoreError::Locked)?;
                let revision = self.state.revision.ok_or(StoreError::Locked)?;
                Ok(Some((Id::from_bytes(fact), Id::from_bytes(revision))))
            }
            "committed" => Err(StoreError::Conflict),
            "pending" => Ok(None),
            _ => Err(StoreError::ExpiredMutation),
        }
    }

    pub(super) fn commit<G>(
        self,
        project: Id,
        ticket: &Ticket,
        fingerprint: [u8; 32],
        outcome: Option<(Id, Id)>,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<(), StoreError> {
        let changed = self
            .tx
            .execute(
                "UPDATE tickets SET state='committed',fingerprint=?1,fact_id=?2,revision_id=?3
             WHERE id=?4 AND project_id=?5 AND state='pending' AND deadline>?6",
                params![
                    fingerprint,
                    outcome.as_ref().map(|ids| ids.0.as_bytes()),
                    outcome.as_ref().map(|ids| ids.1.as_bytes()),
                    ticket.id.as_bytes(),
                    project.as_bytes(),
                    utc(OffsetDateTime::now_utc())?
                ],
            )
            .map_err(|_| StoreError::Locked)?;
        if changed != 1 {
            return Err(StoreError::ExpiredMutation);
        }
        let _authorization = authorize_commit()?;
        self.tx.commit().map_err(|_| StoreError::Locked)
    }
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
    ) -> Result<RevisionReceipt, StoreError> {
        self.save_checked(project, Principal::Local, ticket, text, || Ok(()))
    }

    /// Hold the returned authorization through the save and receipt commit.
    /// # Errors
    /// Rejects invalid or unauthorized operations, ticket binding failures and conflicts.
    pub fn save_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        ticket: &Ticket,
        text: &str,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<RevisionReceipt, StoreError> {
        self.write_revision_checked(
            project,
            principal,
            ticket,
            RevisionWrite::Save(text),
            authorize_commit,
        )
    }

    /// Append one immutable revision and receipt, or replay a matching receipt.
    /// # Errors
    /// Rejects invalid or unauthorized operations, unknown facts and ticket binding failures.
    pub fn write_revision_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        ticket: &Ticket,
        write: RevisionWrite<'_>,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<RevisionReceipt, StoreError> {
        let canonical;
        let write = match write {
            RevisionWrite::Correct {
                fact_id,
                text,
                effective_at,
            } => {
                canonical = canonical_effective_at(effective_at)?;
                RevisionWrite::Correct {
                    fact_id,
                    text,
                    effective_at: &canonical,
                }
            }
            RevisionWrite::Save(_) => write,
        };
        let fingerprint = write.fingerprint()?;
        let mutation = self.open_write(project, principal, write.method(), ticket)?;
        if let Some((fact, revision)) = mutation.replay(fingerprint)? {
            return replay_revision(&mutation.tx, project.id, fact, revision);
        }
        let receipt = append_revision(
            &mutation.tx,
            project.id,
            &mutation.principal,
            write,
            &mutation.now,
        )?;
        mutation.commit(
            project.id,
            ticket,
            fingerprint,
            Some((receipt.fact_id, receipt.revision_id)),
            authorize_commit,
        )?;
        Ok(receipt)
    }

    pub(super) fn open_write(
        &mut self,
        project: &Project,
        principal: Principal,
        method: WriteMethod,
        ticket: &Ticket,
    ) -> Result<OpenWrite<'_>, StoreError> {
        if ticket.generation != project.generation {
            return Err(StoreError::StaleGeneration);
        }
        let generation = i64::try_from(project.generation).map_err(|_| StoreError::Invalid)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| StoreError::Locked)?;
        let instant = OffsetDateTime::now_utc();
        let now = utc(instant)?;
        let current: bool = tx.query_one(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND generation=?2 AND root COLLATE BINARY=?3)",
            params![project.id.as_bytes(), generation, project.canonical_root],
            |row| row.get(0),
        ).map_err(|_| StoreError::Locked)?;
        if !current {
            return Err(StoreError::StaleGeneration);
        }
        let principal = write_principal(&tx, project, principal, method)?;
        let state = checked_ticket(
            &tx, project.id, generation, &principal, method, ticket, &now,
        )?;
        Ok(OpenWrite {
            tx,
            instant,
            now,
            principal,
            state,
        })
    }
}

impl Vault {
    /// Forget every revision and derived entry for one scoped fact.
    /// # Errors
    /// Rejects inaccessible facts, unbound tickets and denied commits.
    pub fn forget_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        ticket: &Ticket,
        fact: Id,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<(), StoreError> {
        let mutation = self.open_write(project, principal, WriteMethod::Forget, ticket)?;
        let fingerprint = Sha256::digest(fact.as_bytes()).into();
        match mutation.state.state.as_str() {
            "committed" if mutation.state.fingerprint == Some(fingerprint) => return Ok(()),
            "committed" => return Err(StoreError::Conflict),
            "pending" => {}
            _ => return Err(StoreError::ExpiredMutation),
        }
        super::search::remove_fact(&mutation.tx, project.id, fact)
            .map_err(|_| StoreError::Locked)?;
        let scope = [project.id.as_bytes(), fact.as_bytes()];
        let removed = mutation
            .tx
            .execute("DELETE FROM facts WHERE project_id=?1 AND id=?2", scope)
            .map_err(|_| StoreError::Locked)?;
        if removed != 1 {
            return Err(StoreError::NotFound);
        }
        mutation.tx.execute("UPDATE tickets SET state='invalidated',fingerprint=NULL,fact_id=NULL,revision_id=NULL
            WHERE project_id=?1 AND fact_id=?2",scope).map_err(|_|StoreError::Locked)?;
        // The committed state alone represents forgotten=true. Retain no object IDs.
        mutation.commit(project.id, ticket, fingerprint, None, authorize_commit)
    }
}

impl Vault {
    /// Retain the registered root and advance its generation on explicit local purge.
    /// The new generation is the durable confirmation after a lost reply.
    /// # Errors
    /// Rejects missing consent, invalid tickets, stale scopes and denied commits.
    pub fn purge_checked<G>(
        &mut self,
        project: &Project,
        principal: Principal,
        ticket: &Ticket,
        confirmed: bool,
        authorize_commit: impl FnOnce() -> Result<G, StoreError>,
    ) -> Result<u64, StoreError> {
        if !confirmed || principal != Principal::Local {
            return Err(StoreError::Forbidden);
        }
        let mutation = self.open_write(project, principal, WriteMethod::Purge, ticket)?;
        if mutation.state.state != "pending" {
            return Err(StoreError::ExpiredMutation);
        }
        let next = project
            .generation
            .checked_add(1)
            .and_then(|n| i64::try_from(n).ok())
            .ok_or(StoreError::Locked)?;
        let tx = mutation.tx;
        let id = project.id.as_bytes();
        super::search::drop_index(&tx, project.id).map_err(|_| StoreError::Locked)?;
        for statement in [
            "DELETE FROM facts WHERE project_id=?1",
            "DELETE FROM grants WHERE project_id=?1",
            "DELETE FROM tickets WHERE project_id=?1",
        ] {
            tx.execute(statement, [id])
                .map_err(|_| StoreError::Locked)?;
        }
        if tx
            .execute(
                "UPDATE projects SET generation=?2 WHERE id=?1",
                params![id, next],
            )
            .map_err(|_| StoreError::Locked)?
            != 1
        {
            return Err(StoreError::Locked);
        }
        let _authorization = authorize_commit()?;
        if ticket.expires_at <= utc(OffsetDateTime::now_utc())? {
            return Err(StoreError::ExpiredMutation);
        }
        tx.commit().map_err(|_| StoreError::Locked)?;
        Ok(project.generation + 1)
    }
}
