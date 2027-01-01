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
    assert_eq!(vault.schema_version(), 2);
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

#[test]
fn encrypted_registry_restores_nested_scopes_and_denies_unknown_roots() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let projects = tempfile::tempdir().unwrap();
    let parent = projects.path().join("synthetic-scope-marker");
    let nested = parent.join("dashboard");
    let other = projects.path().join("other/dashboard");
    let child = nested.join("src");
    for entry in [&child, &other] {
        fs::create_dir_all(entry).unwrap();
    }
    let alias = projects.path().join("alias");
    std::os::unix::fs::symlink(&nested, &alias).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert!(vault.register(&parent, false).is_err());
    assert!(vault.resolve(&child).is_err());
    let outer = vault.register(&parent, true).unwrap();
    assert_eq!(vault.resolve(&child).unwrap(), outer);
    let first = vault.register(&nested, true).unwrap();
    let second = vault.register(&other, true).unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(vault.resolve(&child).unwrap(), first);
    assert_eq!(vault.register(&alias, true).unwrap(), first);
    for entry in fs::read_dir(&path).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        let marker = b"synthetic-scope-marker";
        assert!(
            !bytes.windows(marker.len()).any(|w| w == marker),
            "plaintext root detected"
        );
    }
    vault.lock().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.resolve(&alias).unwrap(), first);
    assert_eq!(vault.resolve(&other).unwrap(), second);
    assert_eq!(vault.register(&parent, true).unwrap(), outer);
    assert!(matches!(
        vault.resolve(projects.path()),
        Err(StoreError::NotFound)
    ));
}

fn legacy_database(path: &std::path::Path, keys: &Keys, version: u32) {
    let mut key = DatabaseKey::default();
    getrandom::fill(key.as_mut()).unwrap();
    keys.store_new(&key).unwrap();
    let file = path.join("memory.db");
    fs::File::create_new(&file).unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    let db = rusqlite::Connection::open(file).unwrap();
    db.key(None::<&str>, key.as_ref(), false).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA application_id=0x4d485553;")
        .unwrap();
    db.pragma_update(None, "user_version", version).unwrap();
}

#[test]
fn v1_upgrade_survives_reopen_and_does_not_repeat() {
    let (_dir, path, keys) = fixture();
    legacy_database(&path, &keys, 1);
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.schema_version(), 2);
    let root = tempfile::tempdir().unwrap();
    let project = vault.register(root.path(), true).unwrap();
    vault.lock().unwrap();
    let reopened = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(reopened.resolve(root.path()).unwrap(), project);
}

#[test]
fn incompatible_schema_is_rejected_without_changing_database() {
    for version in [0, 99] {
        let (_dir, path, keys) = fixture();
        legacy_database(&path, &keys, version);
        let db = path.join("memory.db");
        let original = fs::read(&db).unwrap();
        assert!(matches!(
            Vault::unlock(&path, &keys),
            Err(StoreError::Locked)
        ));
        assert!(
            original == fs::read(&db).unwrap(),
            "incompatible schema modified"
        );
    }
}

#[test]
fn ambiguous_encrypted_registry_never_opens() {
    let (_dir, path, keys) = fixture();
    legacy_database(&path, &keys, 2);
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch(
        "CREATE TABLE projects(id BLOB PRIMARY KEY, root TEXT, generation INTEGER);
      INSERT INTO projects VALUES(randomblob(16), '/synthetic/ambiguous', 1);
      INSERT INTO projects VALUES(randomblob(16), '/synthetic/ambiguous', 2);",
    )
    .unwrap();
    db.close().unwrap();
    assert!(matches!(
        Vault::unlock(&path, &keys),
        Err(StoreError::Locked)
    ));
}

#[test]
fn case_insensitive_column_cannot_redirect_canonical_lookups() {
    let (_dir, path, keys) = fixture();
    legacy_database(&path, &keys, 2);
    let root = tempfile::Builder::new()
        .prefix("synthetic-lower")
        .tempdir()
        .unwrap();
    let actual = root
        .path()
        .canonicalize()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch(
        "CREATE TABLE projects(id BLOB PRIMARY KEY, root TEXT COLLATE NOCASE, generation INTEGER);
                      CREATE UNIQUE INDEX by_root ON projects(root COLLATE BINARY);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO projects VALUES(randomblob(16), ?1, 1)",
        [actual.to_uppercase()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO projects VALUES(randomblob(16), ?1, 2)",
        [&actual],
    )
    .unwrap();
    db.close().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.resolve(root.path()).unwrap().generation, 2);
}

#[test]
fn a_checkout_cannot_host_the_private_store() {
    let (_dir, root, keys) = fixture();
    fs::write(root.join(".git"), "gitdir: synthetic").unwrap();
    let path = root.join("private");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(
        Vault::initialize(&path, &keys, true),
        Err(StoreError::Invalid)
    ));
    assert!(keys.load().is_err());
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);
}

#[test]
fn mismatched_preview_never_inserts_the_redirected_project() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let other = tempfile::tempdir().unwrap();
    let preview = path.join("synthetic-project");
    std::os::unix::fs::symlink(other.path(), &preview).unwrap();
    assert!(matches!(
        vault.register_checked(&preview, true, Some(preview.to_str().unwrap())),
        Err(StoreError::Invalid)
    ));
    vault.lock().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert!(matches!(
        vault.resolve(other.path()),
        Err(StoreError::NotFound)
    ));
}
