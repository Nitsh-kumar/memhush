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
    assert_eq!(vault.schema_version(), 8);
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
    assert_eq!(vault.schema_version(), 8);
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

#[test]
fn encrypted_scope_fixture_rejects_cross_project_revision_links() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let projects = tempfile::tempdir().unwrap();
    let a = projects.path().join("a/app");
    let b = projects.path().join("b/app");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let first = vault.register(&a, true).unwrap();
    let second = vault.register(&b, true).unwrap();
    vault.lock().unwrap();
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    let fact = pm_core::Id::new();
    db.execute(
        "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
        [first.id.as_bytes(), fact.as_bytes()],
    )
    .unwrap();
    let revision = pm_core::Id::new();
    let insert = |project: pm_core::Id| {
        db.execute(
        "INSERT INTO revisions(project_id,fact_id,id,sequence,text,source,effective_at,recorded_at)
        VALUES(?1,?2,?3,1,'synthetic-private-decision','local','2027-01-01T00:00:00.000000Z','2027-01-01T00:00:00.000000Z')",
        [project.as_bytes(),fact.as_bytes(),revision.as_bytes()])
    };
    assert_eq!(
        insert(second.id).unwrap_err().sqlite_error_code(),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    );
    assert_eq!(insert(first.id).unwrap(), 1);
    let another = pm_core::Id::new();
    db.execute(
        "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
        [first.id.as_bytes(), another.as_bytes()],
    )
    .unwrap();
    let duplicate = db.execute(
        "INSERT INTO revisions(project_id,fact_id,id,sequence,text,source,effective_at,recorded_at)
         SELECT project_id,?1,id,sequence+1,text,source,effective_at,recorded_at FROM revisions WHERE id=?2",
        [another.as_bytes(),revision.as_bytes()]);
    assert_eq!(
        duplicate.unwrap_err().sqlite_error_code(),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    );
    db.execute(
        "DELETE FROM facts WHERE project_id=?1 AND id=?2",
        [first.id.as_bytes(), another.as_bytes()],
    )
    .unwrap();
    db.close().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.resolve(&a).unwrap(), first);
    assert_eq!(vault.resolve(&b).unwrap(), second);
    assert_eq!(vault.fact_count(&first).unwrap(), 1);
    assert_eq!(vault.fact_count(&second).unwrap(), 0);
    let entry = vault.next_revision(&first, fact, 0).unwrap().unwrap();
    assert_eq!(entry.id, revision);
    assert_eq!(entry.text, "synthetic-private-decision");
    assert!(
        vault
            .next_revision(&first, fact, entry.sequence)
            .unwrap()
            .is_none()
    );
    for guessed in [fact, pm_core::Id::new()] {
        assert!(matches!(
            vault.next_revision(&second, guessed, 0),
            Err(StoreError::NotFound)
        ));
    }
    let mut stale = first.clone();
    stale.generation += 1;
    assert!(matches!(
        vault.fact_count(&stale),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        vault.next_revision(&stale, fact, 0),
        Err(StoreError::NotFound)
    ));
}

#[test]
fn history_sequences_are_independent_across_projects() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let projects = [
        vault.register(a.path(), true).unwrap(),
        vault.register(b.path(), true).unwrap(),
    ];
    vault.lock().unwrap();
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    let fact = pm_core::Id::new();
    let mut ids = Vec::new();
    for project in &projects {
        let id = pm_core::Id::new();
        ids.push(id);
        db.execute(
            "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
            [project.id.as_bytes(), fact.as_bytes()],
        )
        .unwrap();
        db.execute("INSERT INTO revisions(project_id,fact_id,id,sequence,text,source,effective_at,recorded_at)
        VALUES(?1,?2,?3,1,'synthetic','local','2027-01-01T00:00:00.000000Z','2027-01-01T00:00:00.000000Z')",
        [project.id.as_bytes(),fact.as_bytes(),id.as_bytes()]).unwrap();
    }
    db.close().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    for (project, id) in projects.iter().zip(ids) {
        assert_eq!(vault.fact_count(project).unwrap(), 1);
        let entry = vault.next_revision(project, fact, 0).unwrap().unwrap();
        assert_eq!(entry.id, id);
        assert_eq!(entry.sequence, 1);
    }
}

#[test]
fn interrupted_schema_creation_rolls_back_before_retry() {
    let (_dir, path, keys) = fixture();
    legacy_database(&path, &keys, 2);
    let root = tempfile::tempdir().unwrap();
    let project = pm_core::Id::new();
    let open = || {
        let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
        db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
            .unwrap();
        db
    };
    let db = open();
    db.execute_batch(
        "CREATE TABLE projects(id BLOB PRIMARY KEY, root TEXT UNIQUE, generation INTEGER);
        CREATE TABLE revisions(synthetic_collision TEXT)",
    )
    .unwrap();
    db.execute(
        "INSERT INTO projects VALUES (?1,?2,7)",
        rusqlite::params![
            project.as_bytes(),
            root.path().canonicalize().unwrap().to_str().unwrap()
        ],
    )
    .unwrap();
    db.close().unwrap();
    assert!(matches!(
        Vault::unlock(&path, &keys),
        Err(StoreError::Locked)
    ));
    let db = open();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='facts'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    db.execute_batch("DROP TABLE revisions").unwrap();
    db.close().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    let restored = vault.resolve(root.path()).unwrap();
    assert_eq!(restored.id, project);
    assert_eq!(restored.generation, 7);
    assert_eq!(vault.fact_count(&restored).unwrap(), 0);
}

#[test]
fn matching_column_names_cannot_substitute_for_scope_constraints() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch(
        "ALTER TABLE revisions RENAME TO original;
        CREATE TABLE revisions AS SELECT * FROM original;
        DROP TABLE original;",
    )
    .unwrap();
    db.close().unwrap();
    assert!(matches!(
        Vault::unlock(&path, &keys),
        Err(StoreError::Locked)
    ));
}

#[test]
fn v3_upgrade_preserves_scoped_history_and_rejects_stale_ticket_requests() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let project_dir = tempfile::tempdir().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(project_dir.path(), true).unwrap();
    vault.lock().unwrap();
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch("DROP TABLE tickets; DROP TABLE pins; DROP TABLE grants; DROP TABLE project_sequences; PRAGMA user_version=3;")
        .unwrap();
    let fact = pm_core::Id::new();
    let revision = pm_core::Id::new();
    db.execute(
        "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
        [project.id.as_bytes(), fact.as_bytes()],
    )
    .unwrap();
    db.execute("INSERT INTO revisions(project_id,fact_id,id,sequence,text,source,effective_at,recorded_at)
        VALUES(?1,?2,?3,1,'synthetic','local','2027-01-01T00:00:00.000000Z','2027-01-01T00:00:00.000000Z')",
        [project.id.as_bytes(),fact.as_bytes(),revision.as_bytes()]).unwrap();
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.schema_version(), 8);
    let mut stale = project.clone();
    stale.generation += 1;
    assert!(matches!(
        vault.begin_local_save(&stale),
        Err(StoreError::StaleGeneration)
    ));
    let ticket = vault.begin_local_save(&project).unwrap();
    assert_eq!(ticket.generation, project.generation);
    let saved = vault
        .save_local(&project, &ticket, "synthetic after upgrade")
        .unwrap();
    assert_eq!(
        vault
            .next_revision(&project, saved.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence,
        2
    );
    vault.lock().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.resolve(project_dir.path()).unwrap(), project);
    assert_eq!(
        vault.next_revision(&project, fact, 0).unwrap().unwrap().id,
        revision
    );
}

#[test]
fn save_sequences_survive_deletion_and_restart() {
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let first = vault
        .save_local(&project, &ticket, "synthetic first")
        .unwrap();
    let first_sequence = vault
        .next_revision(&project, first.fact_id, 0)
        .unwrap()
        .unwrap()
        .sequence;
    vault.lock().unwrap();

    // Use an encrypted fixture to simulate erasing the most recent fact before
    // the public forget operation is implemented.
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    assert_eq!(
        db.execute(
            "DELETE FROM facts WHERE project_id=?1 AND id=?2",
            [project.id.as_bytes(), first.fact_id.as_bytes()],
        )
        .unwrap(),
        1
    );
    db.close().unwrap();

    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 0);
    let ticket = vault.begin_local_save(&project).unwrap();
    let second = vault
        .save_local(&project, &ticket, "synthetic second")
        .unwrap();
    let second_sequence = vault
        .next_revision(&project, second.fact_id, 0)
        .unwrap()
        .unwrap()
        .sequence;
    assert_eq!(second_sequence, first_sequence + 1);
    let other_root = tempfile::tempdir().unwrap();
    let other = vault.register(other_root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&other).unwrap();
    let isolated = vault
        .save_local(&other, &ticket, "synthetic isolated")
        .unwrap();
    assert_eq!(
        vault
            .next_revision(&other, isolated.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence,
        1
    );
}

#[test]
fn v5_upgrade_seeds_the_sequence_and_preserves_the_receipt() {
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let original = vault
        .save_local(&project, &ticket, "synthetic receipt")
        .unwrap();
    vault.lock().unwrap();

    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch(
        "DROP TABLE pins; DROP TABLE grants; DROP TABLE project_sequences; PRAGMA user_version=5;",
    )
    .unwrap();
    db.close().unwrap();

    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.schema_version(), 8);
    let replay = vault
        .save_local(&project, &ticket, "synthetic receipt")
        .unwrap();
    assert_eq!(replay.fact_id, original.fact_id);
    assert_eq!(replay.revision_id, original.revision_id);
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    assert!(matches!(
        vault.save_local(&project, &ticket, "synthetic conflict"),
        Err(StoreError::Conflict)
    ));
    let next_ticket = vault.begin_local_save(&project).unwrap();
    let next = vault
        .save_local(&project, &next_ticket, "synthetic successor")
        .unwrap();
    assert_eq!(
        vault
            .next_revision(&project, next.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence,
        2
    );
}

#[test]
fn pending_index_upgrade_preserves_tickets_and_reclaims_only_expired_capacity() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let expired = vault.begin_local_save(&project).unwrap();
    for _ in 1..32 {
        vault.begin_local_save(&project).unwrap();
    }
    assert!(matches!(
        vault.begin_local_save(&project),
        Err(StoreError::Busy)
    ));
    vault.lock().unwrap();
    let open = || {
        let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
        db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
            .unwrap();
        db
    };
    let db = open();
    db.execute_batch("DROP TABLE pins; DROP TABLE grants; DROP TABLE project_sequences; DROP INDEX ticket_limit; CREATE INDEX ticket_limit ON tickets(principal,state,deadline); PRAGMA user_version=4").unwrap();
    db.execute(
        "UPDATE tickets SET deadline='2000-01-01T00:00:00.000000Z' WHERE id=?1",
        [expired.id.as_bytes()],
    )
    .unwrap();
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    vault.begin_local_save(&project).unwrap();
    assert!(matches!(
        vault.begin_local_save(&project),
        Err(StoreError::Busy)
    ));
    vault.lock().unwrap();
    let db = open();
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM tickets WHERE id=?1",
            [expired.id.as_bytes()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM pragma_index_info('ticket_limit') WHERE name='project_id'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn receipt_failure_rolls_back_and_invalid_tickets_never_write() {
    let (_dir, path, keys) = fixture();
    Vault::initialize(&path, &keys, true).unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let mut tickets = (0..6)
        .map(|_| vault.begin_local_save(&project).unwrap())
        .collect::<Vec<_>>();
    vault.lock().unwrap();
    let open = || {
        let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
        db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
            .unwrap();
        db
    };
    let db = open();
    tickets[0].expires_at = "2000-01-01T00:00:00.000000Z".into();
    db.execute(
        "UPDATE tickets SET deadline=?1 WHERE id=?2",
        rusqlite::params![tickets[0].expires_at, tickets[0].id.as_bytes()],
    )
    .unwrap();
    for (sql, ticket) in [
        (
            "UPDATE tickets SET principal='other' WHERE id=?1",
            &tickets[1],
        ),
        (
            "UPDATE tickets SET method='memory.forget' WHERE id=?1",
            &tickets[2],
        ),
        (
            "UPDATE tickets SET state='invalidated' WHERE id=?1",
            &tickets[3],
        ),
        ("DELETE FROM tickets WHERE id=?1", &tickets[4]),
    ] {
        assert_eq!(db.execute(sql, [ticket.id.as_bytes()]).unwrap(), 1);
    }
    db.execute_batch("CREATE TRIGGER fail_receipt BEFORE UPDATE ON tickets BEGIN SELECT RAISE(ABORT,'simulated failure'); END").unwrap();
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let text = "synthetic-decision";
    for ticket in &tickets[..5] {
        assert!(matches!(
            vault.save_local(&project, ticket, text),
            Err(StoreError::ExpiredMutation)
        ));
    }
    let ticket = &tickets[5];
    assert!(matches!(
        vault.save_local(&project, ticket, text),
        Err(StoreError::Locked)
    ));
    vault.lock().unwrap();
    let db = open();
    for table in ["facts", "revisions"] {
        assert_eq!(
            db.query_one(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    db.execute_batch("DROP TRIGGER fail_receipt").unwrap();
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let receipt = vault.save_local(&project, ticket, text).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    assert_eq!(
        vault
            .next_revision(&project, receipt.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence,
        1
    );
    let retry = vault.save_local(&project, ticket, text).unwrap();
    assert_eq!(receipt.fact_id, retry.fact_id);
    assert_eq!(receipt.revision_id, retry.revision_id);
}

fn open_lifecycle_fixture(path: &std::path::Path, keys: &Keys) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY")
        .unwrap();
    db
}

#[test]
fn forgotten_fact_fixture_denies_an_old_receipt_before_and_after_cleanup() {
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let text = "synthetic forgotten fact";
    let fact = vault.save_local(&project, &ticket, text).unwrap().fact_id;
    vault.lock().unwrap();

    // M1 models forget with a disposable transaction. Replay below uses the
    // same Vault entry point as the daemon.
    let mut db = open_lifecycle_fixture(&path, &keys);
    let tx = db.transaction().unwrap();
    assert_eq!(
        tx.execute(
            "DELETE FROM facts WHERE project_id=?1 AND id=?2",
            [project.id.as_bytes(), fact.as_bytes()]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        tx.execute(
            "UPDATE tickets SET state='invalidated',fingerprint=NULL,fact_id=NULL,revision_id=NULL
             WHERE project_id=?1 AND fact_id=?2",
            [project.id.as_bytes(), fact.as_bytes()],
        )
        .unwrap(),
        1
    );
    tx.commit().unwrap();
    db.close().unwrap();

    for pruned in [false, true] {
        if pruned {
            let db = open_lifecycle_fixture(&path, &keys);
            assert_eq!(
                db.execute("DELETE FROM tickets WHERE id=?1", [ticket.id.as_bytes()])
                    .unwrap(),
                1
            );
            db.close().unwrap();
        }
        let mut vault = Vault::unlock(&path, &keys).unwrap();
        assert!(matches!(
            vault.save_local(&project, &ticket, text),
            Err(StoreError::ExpiredMutation)
        ));
        assert!(matches!(
            vault.next_revision(&project, fact, 0),
            Err(StoreError::NotFound)
        ));
        assert_eq!(vault.fact_count(&project).unwrap(), 0);
        vault.lock().unwrap();
    }
}

#[test]
fn purged_generation_fixture_denies_old_and_substituted_ticket_generations() {
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let pending = vault.begin_local_save(&project).unwrap();
    let text = "synthetic purged fact";
    let fact = vault.save_local(&project, &ticket, text).unwrap().fact_id;
    vault.lock().unwrap();

    let mut db = open_lifecycle_fixture(&path, &keys);
    let tx = db.transaction().unwrap();
    for (statement, affected) in [
        ("DELETE FROM facts WHERE project_id=?1", 1),
        ("DELETE FROM tickets WHERE project_id=?1", 2),
        ("UPDATE projects SET generation=generation+1 WHERE id=?1", 1),
    ] {
        assert_eq!(
            tx.execute(statement, [project.id.as_bytes()]).unwrap(),
            affected
        );
    }
    tx.commit().unwrap();
    db.close().unwrap();

    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let current = vault.resolve(root.path()).unwrap();
    assert_eq!(current.id, project.id);
    assert_eq!(current.generation, project.generation + 1);
    for mut old in [ticket, pending] {
        assert!(matches!(
            vault.save_local(&project, &old, text),
            Err(StoreError::StaleGeneration)
        ));
        assert!(matches!(
            vault.save_local(&current, &old, text),
            Err(StoreError::StaleGeneration)
        ));
        old.generation = current.generation;
        assert!(matches!(
            vault.save_local(&current, &old, text),
            Err(StoreError::ExpiredMutation)
        ));
    }
    assert_eq!(vault.fact_count(&current).unwrap(), 0);
    assert!(matches!(
        vault.next_revision(&current, fact, 0),
        Err(StoreError::NotFound)
    ));
    let fresh = vault.begin_local_save(&current).unwrap();
    vault
        .save_local(&current, &fresh, "synthetic fresh fact")
        .unwrap();
    assert_eq!(vault.fact_count(&current).unwrap(), 1);
}

#[test]
fn grant_decisions_persist_for_only_the_confirmed_host_operation_and_project() {
    use pm_core::{Host, Permission};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let other_root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let other = vault.register(other_root.path(), true).unwrap();
    let host = Host::ClaudeCode;
    assert!(
        !vault
            .grant_allows(&project, host, Permission::Save)
            .unwrap()
    );
    assert!(matches!(
        vault.set_grant(&project, host, Permission::Save, true, false),
        Err(StoreError::Forbidden)
    ));
    assert!(
        !vault
            .grant_allows(&project, host, Permission::Save)
            .unwrap()
    );
    vault
        .set_grant(&project, host, Permission::Save, true, true)
        .unwrap();
    vault.lock().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert!(
        vault
            .grant_allows(&project, host, Permission::Save)
            .unwrap()
    );
    assert!(!vault.grant_allows(&other, host, Permission::Save).unwrap());
    assert!(
        !vault
            .grant_allows(&project, Host::Codex, Permission::Save)
            .unwrap()
    );
    assert!(
        !vault
            .grant_allows(&project, host, Permission::Recall)
            .unwrap()
    );
    assert!(
        !vault
            .grant_allows(&project, host, Permission::AutomaticSharing)
            .unwrap()
    );
    assert!(matches!(
        vault.set_grant(&project, Host::LocalCli, Permission::Save, true, true),
        Err(StoreError::Invalid)
    ));
    let mut stale = project.clone();
    stale.generation += 1;
    assert!(matches!(
        vault.set_grant(&stale, host, Permission::Save, false, true),
        Err(StoreError::StaleGeneration)
    ));
    assert!(matches!(
        vault.grant_allows(&stale, host, Permission::Save),
        Err(StoreError::StaleGeneration)
    ));
    assert!(
        vault
            .grant_allows(&project, host, Permission::Save)
            .unwrap()
    );
    vault
        .set_grant(&project, host, Permission::Recall, true, true)
        .unwrap();
    vault
        .set_grant(&project, host, Permission::Save, false, true)
        .unwrap();
    vault
        .set_grant(&project, host, Permission::Save, false, true)
        .unwrap();
    vault.lock().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert!(
        !vault
            .grant_allows(&project, host, Permission::Save)
            .unwrap()
    );
    assert!(
        vault
            .grant_allows(&project, host, Permission::Recall)
            .unwrap()
    );
}

#[test]
fn v6_upgrade_preserves_receipts_and_denies_grants_by_default() {
    use pm_core::{Host, Permission};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let text = "synthetic legacy decision";
    let saved = vault.save_local(&project, &ticket, text).unwrap();
    vault.lock().unwrap();

    let db = open_lifecycle_fixture(&path, &keys);
    db.execute_batch(
        "BEGIN IMMEDIATE; DROP TABLE pins; DROP TABLE grants; PRAGMA user_version=6; COMMIT",
    )
    .unwrap();
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(vault.schema_version(), 8);
    assert_eq!(vault.resolve(root.path()).unwrap(), project);
    let replay = vault.save_local(&project, &ticket, text).unwrap();
    assert_eq!(replay.fact_id, saved.fact_id);
    assert_eq!(replay.revision_id, saved.revision_id);
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    for permission in [
        Permission::Save,
        Permission::Recall,
        Permission::Forget,
        Permission::AutomaticSharing,
    ] {
        assert!(
            !vault
                .grant_allows(&project, Host::ClaudeCode, permission)
                .unwrap()
        );
    }
}

#[test]
fn synthetic_adapter_save_binds_permission_scope_and_principal() {
    use pm_core::{Host, Id, Permission, Principal};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let other_root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let other = vault.register(other_root.path(), true).unwrap();
    let host = Host::ClaudeCode;
    let adapter_id = Id::new();
    let principal = Principal::Adapter { host, adapter_id };
    let second = Principal::Adapter {
        host,
        adapter_id: Id::new(),
    };
    let text = "synthetic adapter fact";
    assert!(matches!(
        vault.begin_save_checked(&project, principal, || Ok(())),
        Err(StoreError::Forbidden)
    ));
    vault
        .set_grant(&project, host, Permission::Recall, true, true)
        .unwrap();
    assert!(matches!(
        vault.begin_save_checked(&project, principal, || Ok(())),
        Err(StoreError::Forbidden)
    ));
    vault
        .set_grant(&project, host, Permission::Save, true, true)
        .unwrap();
    let ticket = vault
        .begin_save_checked(&project, principal, || Ok(()))
        .unwrap();
    assert!(matches!(
        vault.begin_save_checked(&other, principal, || Ok(())),
        Err(StoreError::Forbidden)
    ));
    assert!(matches!(
        vault.save_checked(&project, second, &ticket, text, || Ok(())),
        Err(StoreError::ExpiredMutation)
    ));
    assert!(matches!(
        vault.save_local(&project, &ticket, text),
        Err(StoreError::ExpiredMutation)
    ));
    vault.lock().unwrap();

    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let receipt = vault
        .save_checked(&project, principal, &ticket, text, || Ok(()))
        .unwrap();
    let replay = vault
        .save_checked(&project, principal, &ticket, text, || Ok(()))
        .unwrap();
    assert_eq!(replay.fact_id, receipt.fact_id);
    assert_eq!(replay.revision_id, receipt.revision_id);
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    assert_eq!(vault.fact_count(&other).unwrap(), 0);
    let saved = vault
        .next_revision(&project, receipt.fact_id, 0)
        .unwrap()
        .unwrap();
    assert!(saved.text.eq(text));
    assert_eq!(saved.source, format!("claude_code:{adapter_id}"));
}

#[test]
fn revoking_save_invalidates_pending_tickets_and_receipts_even_after_regrant() {
    use pm_core::{Host, Id, Permission, Principal};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let other_root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let other = vault.register(other_root.path(), true).unwrap();
    let host = Host::ClaudeCode;
    let principal = Principal::Adapter {
        host,
        adapter_id: Id::new(),
    };
    let other_host = Principal::Adapter {
        host: Host::Codex,
        adapter_id: Id::new(),
    };
    for scope in [&project, &other] {
        vault
            .set_grant(scope, host, Permission::Save, true, true)
            .unwrap();
    }
    vault
        .set_grant(&project, Host::Codex, Permission::Save, true, true)
        .unwrap();
    let pending = vault
        .begin_save_checked(&project, principal, || Ok(()))
        .unwrap();
    let committed = vault
        .begin_save_checked(&project, principal, || Ok(()))
        .unwrap();
    let foreign = vault
        .begin_save_checked(&other, principal, || Ok(()))
        .unwrap();
    let separate_host = vault
        .begin_save_checked(&project, other_host, || Ok(()))
        .unwrap();
    let local = vault.begin_local_save(&project).unwrap();
    let text = "synthetic revocation";
    vault
        .save_checked(&project, principal, &committed, text, || Ok(()))
        .unwrap();
    vault
        .set_grant(&project, host, Permission::Recall, false, true)
        .unwrap();
    assert!(
        vault
            .save_checked(&project, principal, &committed, text, || Ok(()))
            .is_ok()
    );
    vault
        .set_grant(&project, host, Permission::Save, false, true)
        .unwrap();
    for ticket in [&pending, &committed] {
        assert!(matches!(
            vault.save_checked(&project, principal, ticket, text, || Ok(())),
            Err(StoreError::Forbidden)
        ));
    }
    vault.lock().unwrap();

    let mut vault = Vault::unlock(&path, &keys).unwrap();
    vault
        .set_grant(&project, host, Permission::Save, true, true)
        .unwrap();
    for ticket in [&pending, &committed] {
        assert!(matches!(
            vault.save_checked(&project, principal, ticket, text, || Ok(())),
            Err(StoreError::ExpiredMutation)
        ));
    }
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    vault
        .save_checked(&other, principal, &foreign, text, || Ok(()))
        .unwrap();
    vault
        .save_checked(&project, other_host, &separate_host, text, || Ok(()))
        .unwrap();
    vault.save_local(&project, &local, text).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 3);
    assert_eq!(vault.fact_count(&other).unwrap(), 1);
}

#[test]
fn pin_approval_survives_denied_correction_but_never_follows_scheduled_text() {
    use pm_core::{Principal::Local, WriteMethod};
    use pm_store::{PinChange, RevisionWrite};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let foreign = vault.register(other.path(), true).unwrap();
    let save = vault.begin_local_save(&project).unwrap();
    let saved = vault
        .save_local(&project, &save, "synthetic initial")
        .unwrap();
    let pin = PinChange {
        fact_id: saved.fact_id,
        revision_id: saved.revision_id,
        enabled: true,
    };
    let begin = |vault: &mut Vault, scope| {
        vault
            .begin_write_checked(scope, Local, WriteMethod::Pin, || Ok(()))
            .unwrap()
    };
    let denied = begin(&mut vault, &foreign);
    assert!(matches!(
        vault.set_pin_checked(&foreign, Local, &denied, &pin, || Ok(())),
        Err(StoreError::NotFound)
    ));
    let first = begin(&mut vault, &project);
    vault
        .set_pin_checked(&project, Local, &first, &pin, || Ok(()))
        .unwrap();
    assert!(matches!(
        vault.set_pin_checked(
            &project,
            Local,
            &first,
            &PinChange {
                enabled: false,
                ..pin
            },
            || Ok(())
        ),
        Err(StoreError::Conflict)
    ));
    let correction = vault
        .begin_write_checked(&project, Local, WriteMethod::Correct, || Ok(()))
        .unwrap();
    let scheduled = || RevisionWrite::Correct {
        fact_id: saved.fact_id,
        text: "synthetic scheduled",
        effective_at: "2099-01-01T00:00:00.000000Z",
    };
    assert!(matches!(
        vault.write_revision_checked(&project, Local, &correction, scheduled(), || Err::<(), _>(
            StoreError::Forbidden
        )),
        Err(StoreError::Forbidden)
    ));
    assert_eq!(vault.pins(&project, 1).unwrap().len(), 1);
    vault
        .write_revision_checked(&project, Local, &correction, scheduled(), || Ok(()))
        .unwrap();
    vault
        .set_pin_checked(&project, Local, &first, &pin, || Ok(()))
        .unwrap();
    assert!(vault.pins(&project, 1).unwrap().is_empty());
    let fresh = begin(&mut vault, &project);
    vault
        .set_pin_checked(&project, Local, &fresh, &pin, || Ok(()))
        .unwrap();
    vault.lock().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    let boundary = time::macros::datetime!(2099-01-01 00:00 UTC);
    assert_eq!(
        vault
            .pins_at(&project, boundary - time::Duration::MICROSECOND, 1)
            .unwrap()[0]
            .revision_id,
        saved.revision_id
    );
    assert!(vault.pins_at(&project, boundary, 1).unwrap().is_empty());
}

#[test]
fn lexical_statistics_exclude_foreign_and_replaced_revisions_after_restart() {
    use pm_core::{Principal::Local, WriteMethod};
    use pm_store::RevisionWrite;
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let other = vault.register(foreign.path(), true).unwrap();
    let save = |vault: &mut Vault, scope, text: &str| {
        let ticket = vault.begin_local_save(scope).unwrap();
        vault.save_local(scope, &ticket, text).unwrap()
    };
    let first = save(&mut vault, &project, "synthetic café habitat");
    let second = save(&mut vault, &project, "synthetic alternative");
    let baseline = vault
        .search_checked(&project, "cafe", 20, || Ok(()))
        .unwrap();
    assert_eq!(baseline.len(), 1);
    assert_eq!(baseline[0].revision_id, first.revision_id);
    assert_eq!(
        vault
            .search_checked(&other, "cafe", 20, || Ok(()))
            .unwrap()
            .len(),
        0
    );
    for _ in 0..5 {
        save(&mut vault, &other, "café café café");
    }
    assert_eq!(
        vault
            .search_checked(&other, "cafe", 20, || Ok(()))
            .unwrap()
            .len(),
        5
    );
    let correct = |vault: &mut Vault, text: &str| {
        let ticket = vault
            .begin_write_checked(&project, Local, WriteMethod::Correct, || Ok(()))
            .unwrap();
        vault
            .write_revision_checked(
                &project,
                Local,
                &ticket,
                RevisionWrite::Correct {
                    fact_id: second.fact_id,
                    text,
                    effective_at: "2001-01-01T00:00:00.000000Z",
                },
                || Ok(()),
            )
            .unwrap()
    };
    let changed = correct(&mut vault, "café café café");
    assert_eq!(
        vault
            .search_checked(&project, "cafe", 1, || Ok(()))
            .unwrap()[0]
            .revision_id,
        changed.revision_id
    );
    correct(&mut vault, "synthetic alternative");
    vault.lock().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let refreshed = vault
        .search_checked(&project, "cafe", 20, || Ok(()))
        .unwrap();
    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].score.to_bits(), baseline[0].score.to_bits());
    let mut stale = project.clone();
    stale.generation += 1;
    assert!(matches!(
        vault.search_checked(&stale, "cafe", 20, || Ok(())),
        Err(StoreError::NotFound)
    ));
}

#[test]
fn rollback_to_original_text_requires_fresh_approval_and_keeps_confirmation_order() {
    use pm_core::{Principal::Local, WriteMethod};
    use pm_store::{PinChange, RevisionWrite};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let begin = |vault: &mut Vault, method| {
        vault
            .begin_write_checked(&project, Local, method, || Ok(()))
            .unwrap()
    };
    let confirm = |vault: &mut Vault, fact_id, revision_id| {
        let ticket = begin(vault, WriteMethod::Pin);
        vault.set_pin_checked(
            &project,
            Local,
            &ticket,
            &PinChange {
                fact_id,
                revision_id,
                enabled: true,
            },
            || Ok(()),
        )
    };
    let mut save = |text: &str| {
        let ticket = begin(&mut vault, WriteMethod::Save);
        vault.save_local(&project, &ticket, text).unwrap()
    };
    let original = "synthetic original";
    let first = save(original);
    let second = save("synthetic other");
    confirm(&mut vault, second.fact_id, second.revision_id).unwrap();
    confirm(&mut vault, first.fact_id, first.revision_id).unwrap();
    let edit = |vault: &mut Vault, text: &str| {
        let ticket = begin(vault, WriteMethod::Correct);
        vault
            .write_revision_checked(
                &project,
                Local,
                &ticket,
                RevisionWrite::Correct {
                    fact_id: first.fact_id,
                    text,
                    effective_at: "2000-01-01T00:00:00.000000Z",
                },
                || Ok(()),
            )
            .unwrap()
    };
    let order = |vault: &Vault| {
        vault
            .pins(&project, 10)
            .unwrap()
            .into_iter()
            .map(|p| p.revision_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&vault), [first.revision_id, second.revision_id]);
    let correction = edit(&mut vault, "synthetic corrected");
    assert_eq!(order(&vault), [second.revision_id]);
    confirm(&mut vault, first.fact_id, correction.revision_id).unwrap();
    let rollback = edit(&mut vault, original);
    assert_ne!(rollback.revision_id, first.revision_id);
    assert_eq!(order(&vault), [second.revision_id]);
    assert!(matches!(
        confirm(&mut vault, first.fact_id, first.revision_id),
        Err(StoreError::Invalid)
    ));
    confirm(&mut vault, first.fact_id, rollback.revision_id).unwrap();
    confirm(&mut vault, second.fact_id, second.revision_id).unwrap();
    vault.lock().unwrap();
    let vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(order(&vault), [second.revision_id, rollback.revision_id]);
}

#[test]
fn forget_commits_index_and_receipt_cleanup_atomically_before_any_new_search() {
    use pm_core::{Principal::Local, WriteMethod};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let foreign = vault.register(other.path(), true).unwrap();
    let save = vault.begin_local_save(&project).unwrap();
    let text = "synthetic hyacinth";
    let fact = vault.save_local(&project, &save, text).unwrap().fact_id;
    let unrelated = vault.begin_local_save(&project).unwrap();
    vault
        .save_local(&project, &unrelated, "synthetic orchid")
        .unwrap();
    assert_eq!(
        vault
            .search_checked(&project, "hyacinth", 5, || Ok(()))
            .unwrap()
            .len(),
        1
    );
    let issue = |vault: &mut Vault, scope| {
        vault
            .begin_write_checked(scope, Local, WriteMethod::Forget, || Ok(()))
            .unwrap()
    };
    let denied = issue(&mut vault, &foreign);
    assert!(matches!(
        vault.forget_checked(&foreign, Local, &denied, fact, || Ok(())),
        Err(StoreError::NotFound)
    ));
    let forget = issue(&mut vault, &project);
    assert!(matches!(
        vault.forget_checked(&project, Local, &forget, fact, || Err::<(), _>(
            StoreError::Locked
        )),
        Err(StoreError::Locked)
    ));
    vault.lock().unwrap();
    let db = open_lifecycle_fixture(&path, &keys);
    assert_eq!(hyacinth_matches(&db, project.id), 1);
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert_eq!(
        vault.save_local(&project, &save, text).unwrap().fact_id,
        fact
    );
    vault
        .forget_checked(&project, Local, &forget, fact, || Ok(()))
        .unwrap();
    vault.lock().unwrap();
    let db = open_lifecycle_fixture(&path, &keys);
    assert_eq!(hyacinth_matches(&db, project.id), 0);
    assert_forgotten_tickets(&db, &save, &forget);
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    vault
        .forget_checked(&project, Local, &forget, fact, || Ok(()))
        .unwrap();
    assert!(matches!(
        vault.save_local(&project, &save, text),
        Err(StoreError::ExpiredMutation)
    ));
    assert_eq!(
        vault
            .search_checked(&project, "orchid", 1, || Ok(()))
            .unwrap()
            .len(),
        1
    );
    vault.lock().unwrap();
    let db = open_lifecycle_fixture(&path, &keys);
    assert_eq!(
        db.execute(
            "DELETE FROM tickets WHERE id IN (?1,?2)",
            [save.id.as_bytes(), forget.id.as_bytes()]
        )
        .unwrap(),
        2
    );
    db.close().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert!(matches!(
        vault.save_local(&project, &save, text),
        Err(StoreError::ExpiredMutation)
    ));
    assert!(matches!(
        vault.forget_checked(&project, Local, &forget, fact, || Ok(())),
        Err(StoreError::ExpiredMutation)
    ));
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
}

fn assert_forgotten_tickets(
    db: &rusqlite::Connection,
    save: &pm_store::Ticket,
    forget: &pm_store::Ticket,
) {
    let cleared: u32 = db
        .query_one(
            "SELECT count(*) FROM tickets WHERE id=?1 AND state='invalidated'
        AND fingerprint IS NULL AND fact_id IS NULL AND revision_id IS NULL",
            [save.id.as_bytes()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cleared, 1);
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM tickets WHERE id=?1 AND state='committed'
        AND fact_id IS NULL AND revision_id IS NULL",
            [forget.id.as_bytes()],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
}

fn hyacinth_matches(db: &rusqlite::Connection, project: pm_core::Id) -> u32 {
    let table = format!("lexical_{}", project.to_string().replace('-', ""));
    db.query_one(
        &format!("SELECT count(*) FROM {table} WHERE {table} MATCH 'hyacinth'"),
        [],
        |r| r.get::<_, u32>(0),
    )
    .unwrap()
}

#[test]
fn adapter_forget_needs_its_own_grant_and_regrant_never_revives_old_tickets() {
    use pm_core::{Host, Id, Permission, Principal, WriteMethod};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let save = vault.begin_local_save(&project).unwrap();
    let fact = vault
        .save_local(&project, &save, "synthetic remove me")
        .unwrap()
        .fact_id;
    let host = Host::ClaudeCode;
    let adapter = Principal::Adapter {
        host,
        adapter_id: Id::new(),
    };
    let begin = |vault: &mut Vault| {
        vault.begin_write_checked(&project, adapter, WriteMethod::Forget, || Ok(()))
    };
    let grant = |vault: &mut Vault, enabled| {
        vault
            .set_grant(&project, host, Permission::Forget, enabled, true)
            .unwrap();
    };
    for permission in [Permission::Recall, Permission::Save] {
        vault
            .set_grant(&project, host, permission, true, true)
            .unwrap();
    }
    assert!(matches!(begin(&mut vault), Err(StoreError::Forbidden)));
    grant(&mut vault, true);
    let pending = begin(&mut vault).unwrap();
    let unrelated = vault
        .begin_save_checked(&project, adapter, || Ok(()))
        .unwrap();
    grant(&mut vault, false);
    let erase = |vault: &mut Vault, ticket: &pm_store::Ticket| {
        vault.forget_checked(&project, adapter, ticket, fact, || Ok(()))
    };
    assert!(matches!(
        erase(&mut vault, &pending),
        Err(StoreError::Forbidden)
    ));
    grant(&mut vault, true);
    assert!(matches!(
        erase(&mut vault, &pending),
        Err(StoreError::ExpiredMutation)
    ));
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    let current = begin(&mut vault).unwrap();
    vault
        .set_grant(&project, host, Permission::Recall, false, true)
        .unwrap();
    erase(&mut vault, &current).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 0);
    grant(&mut vault, false);
    grant(&mut vault, true);
    vault.lock().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    assert!(matches!(
        erase(&mut vault, &current),
        Err(StoreError::ExpiredMutation)
    ));
    vault
        .save_checked(&project, adapter, &unrelated, "synthetic preserved", || {
            Ok(())
        })
        .unwrap();
}

#[test]
fn purge_advances_generation_without_reusing_sequences_or_touching_another_project() {
    use pm_core::{Host, Permission, Principal::Local, WriteMethod};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let foreign = vault.register(other.path(), true).unwrap();
    let host = Host::ClaudeCode;
    for scope in [&project, &foreign] {
        vault
            .set_grant(scope, host, Permission::Recall, true, true)
            .unwrap();
        let ticket = vault.begin_local_save(scope).unwrap();
        let saved = vault
            .save_local(scope, &ticket, "synthetic meadow")
            .unwrap();
        let pin = vault
            .begin_write_checked(scope, Local, WriteMethod::Pin, || Ok(()))
            .unwrap();
        vault
            .set_pin_checked(
                scope,
                Local,
                &pin,
                &pm_store::PinChange {
                    fact_id: saved.fact_id,
                    revision_id: saved.revision_id,
                    enabled: true,
                },
                || Ok(()),
            )
            .unwrap();
        assert_eq!(
            vault
                .search_checked(scope, "meadow", 1, || Ok(()))
                .unwrap()
                .len(),
            1
        );
    }
    let pending = vault.begin_local_save(&project).unwrap();
    let ticket = vault
        .begin_write_checked(&project, Local, WriteMethod::Purge, || Ok(()))
        .unwrap();
    assert!(matches!(
        vault.purge_checked(&project, Local, &ticket, true, || Err::<(), _>(
            StoreError::Locked
        )),
        Err(StoreError::Locked)
    ));
    assert_eq!(vault.pins(&project, 1).unwrap().len(), 1);
    assert!(
        vault
            .grant_allows(&project, host, Permission::Recall)
            .unwrap()
    );
    assert_eq!(
        vault
            .purge_checked(&project, Local, &ticket, true, || Ok(()))
            .unwrap(),
        2
    );
    vault.lock().unwrap();
    assert_purge_cleanup(&path, &keys, &project);
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let fresh = vault.resolve(root.path()).unwrap();
    assert_eq!(fresh.id, project.id);
    assert_eq!(fresh.generation, 2);
    assert!(matches!(
        vault.save_local(&fresh, &pending, "old"),
        Err(StoreError::StaleGeneration)
    ));
    assert!(
        vault
            .grant_allows(&foreign, host, Permission::Recall)
            .unwrap()
    );
    assert_eq!(vault.pins(&foreign, 1).unwrap().len(), 1);
    assert_eq!(
        vault
            .search_checked(&foreign, "meadow", 1, || Ok(()))
            .unwrap()
            .len(),
        1
    );
    let ticket = vault.begin_local_save(&fresh).unwrap();
    let new = vault.save_local(&fresh, &ticket, "fresh").unwrap();
    assert!(
        vault
            .next_revision(&fresh, new.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence
            > 2
    );
}

fn assert_purge_cleanup(path: &std::path::Path, keys: &Keys, project: &pm_core::Project) {
    let db = open_lifecycle_fixture(path, keys);
    for table in ["facts", "revisions", "tickets", "grants", "pins"] {
        assert_eq!(
            db.query_one(
                &format!("SELECT count(*) FROM {table} WHERE project_id=?1"),
                [project.id.as_bytes()],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            0
        );
    }
    let index = format!("lexical_{}*", project.id.to_string().replace('-', ""));
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM sqlite_schema WHERE name GLOB ?1",
            [index],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        0
    );
    db.close().unwrap();
}

#[test]
fn reauthorizing_an_adapter_after_purge_never_restores_old_mutations() {
    use pm_core::{Host, Id, Permission, Principal, WriteMethod};
    let (_dir, path, keys) = fixture();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&path, &keys, true).unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let old = vault.register(root.path(), true).unwrap();
    let host = Host::ClaudeCode;
    let adapter = Principal::Adapter {
        host,
        adapter_id: Id::new(),
    };
    let grant = |vault: &mut Vault, scope| {
        vault
            .set_grant(scope, host, Permission::Save, true, true)
            .unwrap();
    };
    grant(&mut vault, &old);
    let mut pending = vault.begin_save_checked(&old, adapter, || Ok(())).unwrap();
    let mut committed = vault.begin_save_checked(&old, adapter, || Ok(())).unwrap();
    let text = "synthetic pre-purge";
    vault
        .save_checked(&old, adapter, &committed, text, || Ok(()))
        .unwrap();
    let purge = vault
        .begin_write_checked(&old, Principal::Local, WriteMethod::Purge, || Ok(()))
        .unwrap();
    vault
        .purge_checked(&old, Principal::Local, &purge, true, || Ok(()))
        .unwrap();
    vault.lock().unwrap();
    let mut vault = Vault::unlock(&path, &keys).unwrap();
    let current = vault.resolve(root.path()).unwrap();
    assert!(matches!(
        vault.begin_save_checked(&current, adapter, || Ok(())),
        Err(StoreError::Forbidden)
    ));
    grant(&mut vault, &current);
    let fresh = vault
        .begin_save_checked(&current, adapter, || Ok(()))
        .unwrap();
    let kept = vault
        .save_checked(&current, adapter, &fresh, "synthetic post-purge", || Ok(()))
        .unwrap();
    for ticket in [&mut pending, &mut committed] {
        assert!(matches!(
            vault.save_checked(&current, adapter, ticket, text, || Ok(())),
            Err(StoreError::StaleGeneration)
        ));
        ticket.generation = current.generation;
        assert!(matches!(
            vault.save_checked(&current, adapter, ticket, text, || Ok(())),
            Err(StoreError::ExpiredMutation)
        ));
    }
    assert_eq!(vault.fact_count(&current).unwrap(), 1);
    assert_eq!(
        vault
            .next_revision(&current, kept.fact_id, 0)
            .unwrap()
            .unwrap()
            .id,
        kept.revision_id
    );
}
