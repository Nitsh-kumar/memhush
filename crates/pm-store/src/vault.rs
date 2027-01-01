use crate::{DatabaseKey, KeyProvider, StoreError, private::private, validate_directory};
use rusqlite::{Connection, OpenFlags};
use std::fs::OpenOptions;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

const DATABASE: &str = "memory.db";
const VERSION: u32 = 1;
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
                    && private(&meta, 0o600)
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
        configure(&db)?;
        let tx = db.transaction().map_err(|_| StoreError::Locked)?;
        tx.pragma_update(None, "application_id", APP_ID)
            .map_err(|_| StoreError::Locked)?;
        tx.pragma_update(None, "user_version", VERSION)
            .map_err(|_| StoreError::Locked)?;
        tx.commit().map_err(|_| StoreError::Locked)?;
        Self { db }.lock()
    }

    /// # Errors
    /// Rejects missing or wrong keys, unsafe files and unknown schemas.
    pub fn unlock(dir: &Path, keys: &impl KeyProvider) -> Result<Self, StoreError> {
        validate(dir, false)?;
        let db = keyed(dir, &keys.load()?)?;
        for (pragma, expected) in [
            ("PRAGMA application_id", APP_ID),
            ("PRAGMA user_version", VERSION),
        ] {
            let value: u32 = db
                .query_row(pragma, [], |r| r.get(0))
                .map_err(|_| StoreError::Locked)?;
            if value != expected {
                return Err(StoreError::Locked);
            }
        }
        configure(&db)?;
        Ok(Self { db })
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
