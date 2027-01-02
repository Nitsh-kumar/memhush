//! Process interruption of a real encrypted upgrade using a disposable key.
use super::{DatabaseKey, KeyProvider, StoreError, VERSION, Vault, keyed};
use std::cell::OnceCell;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CHILD_DIR: &str = "MEMHUSH_MIGRATION_TEST_DIRECTORY";
const MARKER: &str = "migration-interrupt";
const TEST_NAME: &str = "vault::migration_tests::killed_migration_rolls_back_and_can_retry";

#[derive(Default)]
struct Keys(OnceCell<DatabaseKey>);

impl KeyProvider for Keys {
    fn store_new(&self, key: &DatabaseKey) -> Result<(), StoreError> {
        self.0.set(key.clone()).map_err(|_| StoreError::Locked)
    }

    fn load(&self) -> Result<DatabaseKey, StoreError> {
        self.0.get().cloned().ok_or(StoreError::Locked)
    }
}

struct Migrator(Child);

impl Drop for Migrator {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Migrator {
    fn spawn(dir: &Path, key: &DatabaseKey) -> Self {
        let mut child = Self(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST_NAME])
                .env(CHILD_DIR, dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        child
            .0
            .stdin
            .take()
            .unwrap()
            .write_all(key.as_ref())
            .unwrap();
        child
    }

    fn interrupt(mut self, dir: &Path) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !dir.join(MARKER).exists() {
            assert!(
                self.0.try_wait().unwrap().is_none(),
                "migration exited before interruption"
            );
            assert!(
                Instant::now() < deadline,
                "migration never reached the interruption point"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        self.0.kill().unwrap();
        assert!(self.0.wait().unwrap().signal().is_some());
    }
}

pub(super) fn pause_migrator(dir: &Path, old_version: u32) {
    if matches!(old_version, 5 | 7)
        && std::env::var_os(CHILD_DIR).is_some_and(|path| dir.as_os_str() == path)
    {
        std::fs::File::create_new(dir.join(MARKER)).unwrap();
        std::thread::sleep(Duration::from_secs(10));
        std::process::exit(1);
    }
}

#[test]
fn killed_migration_rolls_back_and_can_retry() {
    if let Some(dir) = std::env::var_os(CHILD_DIR) {
        let mut key = DatabaseKey::default();
        std::io::stdin().read_exact(key.as_mut()).unwrap();
        let keys = Keys(OnceCell::from(key));
        Vault::unlock(&PathBuf::from(dir), &keys).unwrap();
        panic!("migration returned before interruption");
    }

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let text = "synthetic migration fact";
    let original = vault.save_local(&project, &ticket, text).unwrap();
    vault.lock().unwrap();

    let key = keys.load().unwrap();
    let db = keyed(&dir, &key).unwrap();
    db.execute_batch(
        "BEGIN IMMEDIATE; DROP TABLE pins; DROP TABLE grants; DROP TABLE project_sequences; PRAGMA user_version=5; COMMIT",
    )
    .unwrap();
    db.close().unwrap();
    Migrator::spawn(&dir, &key).interrupt(&dir);

    let db = keyed(&dir, &key).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        5
    );
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('project_sequences','grants')",
            [],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        0
    );
    db.close().unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    assert_eq!(vault.schema_version(), VERSION);
    assert_eq!(vault.resolve(root.path()).unwrap(), project);
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    assert!(
        vault
            .next_revision(&project, original.fact_id, 0)
            .unwrap()
            .unwrap()
            .text
            .eq(text)
    );
    let replay = vault.save_local(&project, &ticket, text).unwrap();
    assert_eq!(replay.fact_id, original.fact_id);
    assert_eq!(replay.revision_id, original.revision_id);
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    let ticket = vault.begin_local_save(&project).unwrap();
    let next = vault
        .save_local(&project, &ticket, "synthetic after upgrade")
        .unwrap();
    assert_eq!(
        vault
            .next_revision(&project, next.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence,
        2
    );
    vault.lock().unwrap();
    let db = keyed(&dir, &key).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        VERSION
    );
}

#[test]
fn killed_migration_from_v7_preserves_scoped_grants_and_receipts() {
    use pm_core::{Host, Permission};

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    let other_root = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let other = vault.register(other_root.path(), true).unwrap();
    let host = Host::ClaudeCode;
    vault
        .set_grant(&project, host, Permission::Recall, true, true)
        .unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let text = "synthetic v7 migration fact";
    let original = vault.save_local(&project, &ticket, text).unwrap();
    vault.lock().unwrap();

    let key = keys.load().unwrap();
    let db = keyed(&dir, &key).unwrap();
    db.execute_batch("BEGIN IMMEDIATE; DROP TABLE pins; PRAGMA user_version=7; COMMIT")
        .unwrap();
    db.close().unwrap();
    Migrator::spawn(&dir, &key).interrupt(&dir);

    // Check the on-disk rollback before unlock can retry the migration.
    let db = keyed(&dir, &key).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        7
    );
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('pins','active_pin_order')",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        0
    );
    let retained: u32 = db
        .query_one(
            "SELECT count(*) FROM grants
             WHERE project_id=?1 AND host='claude_code' AND permission='recall'",
            [project.id.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, 1);
    db.close().unwrap();

    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    assert_eq!(vault.resolve(root.path()).unwrap(), project);
    assert_eq!(vault.resolve(other_root.path()).unwrap(), other);
    assert!(
        vault
            .grant_allows(&project, host, Permission::Recall)
            .unwrap()
    );
    assert!(
        !vault
            .grant_allows(&other, host, Permission::Recall)
            .unwrap()
    );
    assert!(
        !vault
            .grant_allows(&project, Host::Codex, Permission::Recall)
            .unwrap()
    );
    assert!(
        !vault
            .grant_allows(&project, host, Permission::Save)
            .unwrap()
    );
    assert_eq!(vault.pins(&project, 1).unwrap().len(), 0);
    let revision = vault
        .next_revision(&project, original.fact_id, 0)
        .unwrap()
        .unwrap();
    assert_eq!(revision.id, original.revision_id);
    assert!(revision.text.eq(text));
    assert!(matches!(
        vault.next_revision(&other, original.fact_id, 0),
        Err(StoreError::NotFound)
    ));
    let replay = vault.save_local(&project, &ticket, text).unwrap();
    assert_eq!(replay.fact_id, original.fact_id);
    assert_eq!(replay.revision_id, original.revision_id);
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    vault.lock().unwrap();
    let db = keyed(&dir, &key).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        VERSION
    );
}
