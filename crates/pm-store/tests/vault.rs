//! SEC-01 public encrypted store lifecycle, using only disposable keys.
use pm_store::{DatabaseKey, KeyProvider, StoreError, Vault};
use std::cell::RefCell;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[derive(Default)]
struct Keys(RefCell<Option<DatabaseKey>>);

impl KeyProvider for Keys {
    fn store_new(&self, key: &DatabaseKey) -> Result<(), StoreError> {
        if self.0.borrow().is_some() {
            return Err(StoreError::Locked);
        }
        self.0.replace(Some(key.clone()));
        Ok(())
    }

    fn load(&self) -> Result<DatabaseKey, StoreError> {
        self.0.borrow().clone().ok_or(StoreError::Locked)
    }
}

fn fixture() -> (tempfile::TempDir, PathBuf, Keys) {
    let dir = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let path = dir.path().canonicalize().unwrap();
    (dir, path, Keys::default())
}

#[test]
fn consent_then_explicit_unlock_never_reinitializes() {
    let (_dir, path, keys) = fixture();
    assert!(Vault::initialize(&path, &keys, false).is_err());
    assert!(keys.load().is_err());
    assert!(Vault::unlock(&path, &keys).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    Vault::initialize(&path, &keys, true).unwrap();
    let other = Keys::default();
    assert!(Vault::initialize(&path, &other, true).is_err());
    assert!(other.load().is_err());
    let database = path.join("memory.db");
    let original = fs::read(&database).unwrap();
    assert!(!original.is_empty() && !original.starts_with(b"SQLite format 3"));
    assert!(matches!(
        Vault::unlock(&path, &other),
        Err(StoreError::Locked)
    ));
    other.store_new(&DatabaseKey::default()).unwrap();
    assert!(matches!(
        Vault::unlock(&path, &other),
        Err(StoreError::Locked)
    ));
    assert!(
        original == fs::read(database).unwrap(),
        "failed access altered the database"
    );
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.schema_version(), 1);
    vault.lock().unwrap();
}

#[test]
fn unsafe_sidecars_and_database_modes_block_access() {
    let (_dir, path, keys) = fixture();
    let wal = path.join("memory.db-wal");
    let db = path.join("memory.db");
    std::os::unix::fs::symlink(&db, &wal).unwrap();
    assert!(Vault::initialize(&path, &keys, true).is_err());
    assert!(keys.load().is_err());
    fs::remove_file(&wal).unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    std::os::unix::fs::symlink(&db, &wal).unwrap();
    assert!(matches!(
        Vault::unlock(&path, &keys),
        Err(StoreError::Invalid)
    ));
    fs::remove_file(&wal).unwrap();
    fs::set_permissions(&db, Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        Vault::unlock(&path, &keys),
        Err(StoreError::Invalid)
    ));
    fs::set_permissions(&db, Permissions::from_mode(0o600)).unwrap();
    Vault::unlock(&path, &keys).unwrap().lock().unwrap();
}

#[test]
fn missing_or_empty_database_is_never_recreated_on_unlock() {
    let (_dir, path, keys) = fixture();
    keys.store_new(&DatabaseKey::default()).unwrap();
    assert!(Vault::initialize(&path, &keys, true).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    assert!(Vault::unlock(&path, &keys).is_err());
    let file = path.join("memory.db");
    fs::File::create_new(&file).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    assert!(Vault::unlock(&path, &keys).is_err());
    assert_eq!(file.metadata().unwrap().len(), 0);
}

#[test]
fn failed_key_persistence_leaves_no_partial_store_and_allows_explicit_retry() {
    struct Unavailable(PathBuf);
    impl KeyProvider for Unavailable {
        fn load(&self) -> Result<DatabaseKey, StoreError> {
            Err(StoreError::Locked)
        }
        fn store_new(&self, _key: &DatabaseKey) -> Result<(), StoreError> {
            assert!(
                self.0.join("memory.db").metadata().unwrap().len() > 0,
                "key persistence attempted before committing schema"
            );
            Err(StoreError::Locked)
        }
    }
    let (_dir, path, keys) = fixture();
    assert!(Vault::initialize(&path, &Unavailable(path.clone()), true).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    Vault::initialize(&path, &keys, true).unwrap();
    Vault::unlock(&path, &keys).unwrap().lock().unwrap();
}
