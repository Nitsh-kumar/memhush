mod search;
pub use search::SearchHit;
mod grants;
mod pins;
mod tickets;
pub use tickets::{RevisionReceipt, RevisionWrite, Ticket};
#[cfg(test)]
mod migration_tests;
mod reads;
use crate::{DatabaseKey, KeyProvider, StoreError, validate_directory};
pub use pins::{PinChange, PinnedFact};
use pm_core::{Id, Project, ProjectRoots};
pub use reads::HistoryEntry;
use rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::fs::OpenOptions;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

const DATABASE: &str = "memory.db";
const VERSION: u32 = 8;
const FACTS: &str = "CREATE TABLE facts (
    project_id BLOB NOT NULL REFERENCES projects(id),
    id BLOB NOT NULL CHECK(length(id) = 16),
    PRIMARY KEY(project_id, id)
) STRICT";
const REVISIONS: &str = "CREATE TABLE revisions (
    sequence INTEGER NOT NULL CHECK(sequence > 0),
    project_id BLOB NOT NULL,
    fact_id BLOB NOT NULL,
    id BLOB NOT NULL CHECK(length(id) = 16),
    prior_revision_id BLOB,
    text TEXT NOT NULL CHECK(length(CAST(text AS BLOB)) BETWEEN 1 AND 8192),
    source TEXT NOT NULL,
    effective_at TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY(project_id, sequence),
    UNIQUE(project_id, id),
    UNIQUE(project_id, fact_id, id),
    FOREIGN KEY(project_id, fact_id) REFERENCES facts(project_id, id) ON DELETE CASCADE,
    FOREIGN KEY(project_id, fact_id, prior_revision_id) REFERENCES revisions(project_id, fact_id, id)
) STRICT";
const HISTORY_INDEX: &str =
    "CREATE INDEX revision_history ON revisions(project_id, fact_id, sequence)";
const PROJECTS: &str = "CREATE TABLE projects (
    id BLOB PRIMARY KEY NOT NULL CHECK(length(id) = 16),
    root TEXT NOT NULL UNIQUE,
    generation INTEGER NOT NULL CHECK(generation > 0)
) STRICT";
const PROJECT_SEQUENCES: &str = "CREATE TABLE project_sequences (
    project_id BLOB PRIMARY KEY NOT NULL REFERENCES projects(id),
    last_sequence INTEGER NOT NULL CHECK(last_sequence > 0)
) STRICT";
const APP_ID: u32 = 0x4d48_5553;

pub struct Vault {
    db: Connection,
}

fn validate(dir: &Path, creating: bool) -> Result<(), StoreError> {
    validate_directory(dir).map_err(|_| StoreError::Invalid)?;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match dir.join(format!("{DATABASE}{suffix}")).symlink_metadata() {
            Ok(meta)
                if !creating
                    && meta.is_file()
                    && meta.nlink() == 1
                    && pm_core::owner_only(&meta, 0o600)
                    && (!suffix.is_empty() || meta.len() > 0) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound && (creating || !suffix.is_empty()) => {
            }
            _ => return Err(StoreError::Invalid),
        }
    }
    Ok(())
}

fn keyed(dir: &Path, key: &DatabaseKey) -> Result<Connection, StoreError> {
    let db = Connection::open_with_flags(
        dir.join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| StoreError::Locked)?;
    // Closing even a wrong-key connection can checkpoint a crashed writer's WAL.
    // Only allow checkpoint-on-close after validating the key and schema.
    db.set_db_config(SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .map_err(|_| StoreError::Locked)?;
    db.key(None::<&str>, key.as_ref(), false)
        .map_err(|_| StoreError::Locked)?;
    let cipher: String = db
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .map_err(|_| StoreError::Locked)?;
    if cipher.is_empty() {
        return Err(StoreError::Locked);
    }
    Ok(db)
}

fn configure(db: &Connection) -> Result<(), StoreError> {
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
        .map_err(|_| StoreError::Locked)?;
    if mode != "wal" {
        return Err(StoreError::Locked);
    }
    db.execute_batch("PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON;")
        .map_err(|_| StoreError::Locked)
}

// Only accept the DDL emitted
// by the supported migration, including composite keys and predecessor links.
fn schema(db: &Connection, version: u32) -> Result<(), StoreError> {
    if version == 4 {
        db.execute_batch("DROP INDEX ticket_limit")
            .map_err(|_| StoreError::Locked)?;
    }
    for (name, ddl, introduced) in [
        ("facts", FACTS, 3),
        ("revisions", REVISIONS, 3),
        ("revision_history", HISTORY_INDEX, 3),
        ("tickets", tickets::TICKETS, 4),
        ("ticket_limit", tickets::PENDING, 5),
        ("project_sequences", PROJECT_SEQUENCES, 6),
        ("grants", grants::GRANTS, 7),
        ("pins", pins::PINS, 8),
        ("active_pin_order", pins::PIN_ORDER, 8),
    ] {
        if version < introduced {
            db.execute_batch(ddl).map_err(|_| StoreError::Locked)?;
        }
        let actual: String = db
            .query_one(
                "SELECT sql FROM sqlite_schema WHERE name=?1 AND type IN ('table','index')",
                [name],
                |row| row.get(0),
            )
            .map_err(|_| StoreError::Locked)?;
        if actual != ddl {
            return Err(StoreError::Locked);
        }
    }
    if version < 6 {
        db.execute_batch(
            "INSERT INTO project_sequences(project_id,last_sequence)
             SELECT project_id,max(sequence) FROM revisions GROUP BY project_id",
        )
        .map_err(|_| StoreError::Locked)?;
    }
    Ok(())
}

fn next_sequence(db: &Connection, project: Id) -> Result<i64, StoreError> {
    db.query_one(
        "INSERT INTO project_sequences(project_id,last_sequence) VALUES(?1,1)
         ON CONFLICT(project_id) DO UPDATE SET last_sequence=last_sequence+1
         RETURNING last_sequence",
        [project.as_bytes()],
        |row| row.get(0),
    )
    .map_err(|_| StoreError::Locked)
}

impl Vault {
    /// Create a new encrypted store and close it before returning.
    /// # Errors
    /// Refuses missing consent, preexisting storage or unsafe paths.
    pub fn initialize(
        dir: &Path,
        keys: &impl KeyProvider,
        accept_key_loss: bool,
    ) -> Result<(), StoreError> {
        if !accept_key_loss {
            return Err(StoreError::Invalid);
        }
        validate(dir, true)?;
        let path = dir.join(DATABASE);
        let mut key = DatabaseKey::default();
        getrandom::fill(key.as_mut()).map_err(|_| StoreError::Locked)?;
        let created = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| StoreError::Invalid)?;
        // Publish the key only after the encrypted schema commits and closes.
        // On failure remove only the empty store exclusively created by this call.
        let result = Self::create_schema(dir, &key).and_then(|()| keys.store_new(&key));
        if result.is_err() {
            let owned = created.metadata().map_err(|_| StoreError::Invalid)?;
            let actual = path.symlink_metadata().map_err(|_| StoreError::Invalid)?;
            if owned.dev() == actual.dev() && owned.ino() == actual.ino() {
                std::fs::remove_file(path).map_err(|_| StoreError::Invalid)?;
            }
        }
        result
    }

    fn create_schema(dir: &Path, key: &DatabaseKey) -> Result<(), StoreError> {
        let mut db = keyed(dir, key)?;
        db.set_db_config(SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)
            .map_err(|_| StoreError::Locked)?;
        configure(&db)?;
        let tx = db.transaction().map_err(|_| StoreError::Locked)?;
        tx.pragma_update(None, "application_id", APP_ID)
            .map_err(|_| StoreError::Locked)?;
        tx.execute_batch(PROJECTS).map_err(|_| StoreError::Locked)?;
        schema(&tx, 0)?;
        tx.pragma_update(None, "user_version", VERSION)
            .map_err(|_| StoreError::Locked)?;
        tx.commit().map_err(|_| StoreError::Locked)?;
        Self { db }.lock()
    }

    /// # Errors
    /// Rejects missing or wrong keys, unsafe files and unknown schemas.
    pub fn unlock(dir: &Path, keys: &impl KeyProvider) -> Result<Self, StoreError> {
        validate(dir, false)?;
        let mut db = keyed(dir, &keys.load()?)?;
        let app: u32 = db
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(|_| StoreError::Locked)?;
        let version: u32 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| StoreError::Locked)?;
        if app != APP_ID || !(1..=VERSION).contains(&version) {
            return Err(StoreError::Locked);
        }
        configure(&db)?;
        let tx = db.transaction().map_err(|_| StoreError::Locked)?;
        if version == 1 {
            tx.execute_batch(PROJECTS).map_err(|_| StoreError::Locked)?;
        }
        // A composite or partial index cannot establish one identity per root.
        let unique: u32 = tx
            .query_row(
                "SELECT count(DISTINCT col.name)
             FROM pragma_index_list('projects') AS idx
             JOIN pragma_index_xinfo(idx.name) AS col
             WHERE idx.[unique] = 1 AND idx.partial = 0
               AND col.[key] = 1 AND col.coll = 'BINARY' AND col.name IN ('root', 'id')
               AND (SELECT count(*) FROM pragma_index_info(idx.name)) = 1",
                [],
                |row| row.get(0),
            )
            .map_err(|_| StoreError::Locked)?;
        if unique != 2 {
            return Err(StoreError::Locked);
        }
        tx.prepare("SELECT id, root, generation FROM projects LIMIT 0")
            .map_err(|_| StoreError::Locked)?;
        schema(&tx, version)?;
        if version < VERSION {
            tx.pragma_update(None, "user_version", VERSION)
                .map_err(|_| StoreError::Locked)?;
        }
        #[cfg(test)]
        migration_tests::pause_migrator(dir, version);
        tx.commit().map_err(|_| StoreError::Locked)?;
        db.set_db_config(SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)
            .map_err(|_| StoreError::Locked)?;
        Ok(Self { db })
    }

    fn project(&self, root: &str) -> Result<Option<Project>, StoreError> {
        self.db
            .query_one(
                "SELECT id, generation FROM projects WHERE root COLLATE BINARY = ?1",
                [root],
                |row| {
                    Ok(Project {
                        id: Id::from_bytes(row.get(0)?),
                        canonical_root: root.to_owned(),
                        generation: u64::try_from(row.get::<_, i64>(1)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    })
                },
            )
            .optional()
            .map_err(|_| StoreError::Locked)
    }

    /// Register a confirmed project once, preserving generation on repeated registration.
    /// # Errors
    /// Denies unconfirmed, invalid or inaccessible roots and storage failures.
    pub fn register(&mut self, path: &Path, confirmed: bool) -> Result<Project, StoreError> {
        self.register_checked(path, confirmed, None)
    }

    /// Bind a preview to the same canonical string used for insertion.
    /// # Errors
    /// Rejects a redirected preview before changing the registry.
    pub fn register_checked(
        &mut self,
        path: &Path,
        confirmed: bool,
        expected: Option<&str>,
    ) -> Result<Project, StoreError> {
        let canonical = crate::registry::canonical_directory(path)?;
        if expected.is_some_and(|root| canonical.to_str() != Some(root)) {
            return Err(StoreError::Invalid);
        }
        let root =
            ProjectRoots::confirmed_root(&canonical, confirmed).ok_or(StoreError::Invalid)?;
        let id = Id::new();
        self.db
            .execute(
                "INSERT INTO projects (id, root, generation) VALUES (?1, ?2, 1)
                         ON CONFLICT(root COLLATE BINARY) DO NOTHING",
                params![id.as_bytes(), root],
            )
            .map_err(|_| StoreError::Locked)?;
        self.project(root)?.ok_or(StoreError::Locked)
    }

    /// # Errors
    /// Denies invalid directories, unregistered scopes and unreadable registries.
    pub fn resolve(&self, path: &Path) -> Result<Project, StoreError> {
        let canonical = crate::registry::canonical_directory(path)?;
        for candidate in ProjectRoots::candidates(&canonical) {
            let root = candidate.to_str().ok_or(StoreError::Invalid)?;
            if let Some(project) = self.project(root)? {
                return Ok(project);
            }
        }
        Err(StoreError::NotFound)
    }

    #[must_use]
    pub fn schema_version(&self) -> u32 {
        VERSION
    }

    /// # Errors
    /// Reports a failed close without returning the unlocked handle.
    pub fn lock(self) -> Result<(), StoreError> {
        self.db.close().map_err(|_| StoreError::Locked)
    }
}
