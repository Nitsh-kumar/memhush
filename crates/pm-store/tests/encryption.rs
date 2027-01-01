//! SEC-01 build experiment. Never opens an application store or credential service.
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::fs::{self, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use zeroize::Zeroizing;

const MARKER: &str = "syntheticmarker";
const DATABASE: &str = "fixture.db";

fn assert_private(bytes: &[u8]) {
    assert!(
        !bytes.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()),
        "plaintext marker detected"
    );
}

fn check_files(dir: &Path) {
    assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    for entry in dir.read_dir().unwrap() {
        let entry = entry.unwrap();
        assert_eq!(
            entry.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_private(&fs::read(entry.path()).unwrap());
    }
}

fn write_fixture(dir: &Path, key: &[u8; 32]) {
    let path = dir.join(DATABASE);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    db.key(None::<&str>, key, false).unwrap();
    let version: String = db
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .unwrap();
    assert_ne!(version, "");
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;")
        .unwrap();
    for pragma in ["PRAGMA synchronous", "PRAGMA temp_store"] {
        assert_eq!(db.query_row(pragma, [], |r| r.get::<_, u32>(0)).unwrap(), 2);
    }
    db.execute_batch(
        "CREATE VIRTUAL TABLE facts USING fts5(body);
         CREATE TEMP TABLE staging(body TEXT);",
    )
    .unwrap();
    db.execute("INSERT INTO staging VALUES (?)", [MARKER])
        .unwrap();
    db.execute("INSERT INTO facts SELECT body FROM staging", [])
        .unwrap();
    assert!(
        dir.join("fixture.db-wal")
            .metadata()
            .is_ok_and(|m| m.len() > 32)
    );
    check_files(dir);
    db.close().unwrap();
    check_files(dir);
}

fn read_fixture(path: &Path, key: Option<&[u8; 32]>) -> rusqlite::Result<String> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if let Some(key) = key {
        db.key(None::<&str>, key, false)?;
    }
    db.query_row(
        "SELECT body FROM facts WHERE facts MATCH ?",
        [MARKER],
        |r| r.get(0),
    )
}

fn ordinary_sqlite_denies(dir: &Path) {
    let output = Command::new("python3")
        .current_dir(dir)
        .args([
            "-I",
            "-c",
            r"
import sqlite3
db = sqlite3.connect('file:fixture.db?mode=ro', uri=True)
assert not db.execute('PRAGMA cipher_version').fetchall()
try:
    db.execute('SELECT count(*) FROM sqlite_schema').fetchone()
except sqlite3.DatabaseError as error:
    if 'not a database' in str(error):
        raise SystemExit(0)
raise SystemExit(1)
",
        ])
        .output()
        .unwrap();
    assert_private(&output.stdout);
    assert_private(&output.stderr);
    assert!(
        output.status.success(),
        "ordinary SQLite did not report an unreadable database"
    );
}

fn check_reopen(dir: &Path, key: &[u8; 32]) {
    let path = dir.join(DATABASE);
    let original = fs::read(&path).unwrap();
    ordinary_sqlite_denies(dir);
    let mut wrong = Zeroizing::new(*key);
    wrong[0] ^= 1;
    for denied in [None, Some(&*wrong)] {
        let result = read_fixture(&path, denied);
        assert_eq!(
            result.err().and_then(|e| e.sqlite_error_code()),
            Some(ErrorCode::NotADatabase)
        );
        assert!(
            fs::read(&path).unwrap() == original,
            "failed access changed the database"
        );
    }
    let retrieved = read_fixture(&path, Some(key)).unwrap();
    assert!(retrieved.eq(MARKER), "FTS returned unexpected content");
    check_files(dir);
}

fn run_stage(dir: &Path, stage: &str, key: Option<&[u8; 32]>) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "encrypted_fts_survives_restart", "--nocapture"])
        .current_dir(dir)
        .env("MEMHUSH_TEST_STAGE", stage)
        .env("SQLITE_TMPDIR", dir)
        .env("TMPDIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(key) = key {
        child.stdin.take().unwrap().write_all(key).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert_private(&output.stdout);
    assert_private(&output.stderr);
    assert!(output.status.success(), "encrypted {stage} stage failed");
}

#[test]
fn encrypted_fts_survives_restart() {
    let mut key = Zeroizing::new([0u8; 32]);
    if let Ok(stage) = std::env::var("MEMHUSH_TEST_STAGE") {
        if stage == "lost" {
            let path = Path::new(DATABASE);
            let original = fs::read(path).unwrap();
            assert_eq!(
                read_fixture(path, None)
                    .err()
                    .and_then(|e| e.sqlite_error_code()),
                Some(ErrorCode::NotADatabase)
            );
            assert!(
                fs::read(path).unwrap() == original,
                "key loss changed the database"
            );
            return;
        }
        std::io::stdin().read_exact(key.as_mut()).unwrap();
        match stage.as_str() {
            "write" => write_fixture(Path::new("."), &key),
            "read" => check_reopen(Path::new("."), &key),
            _ => panic!("invalid fixture stage"),
        }
        return;
    }

    getrandom::fill(key.as_mut()).unwrap();
    let dir = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    // Only the writer and first reader receive the disposable key via a pipe.
    run_stage(dir.path(), "write", Some(&key));
    run_stage(dir.path(), "read", Some(&key));
    drop(key);
    run_stage(dir.path(), "lost", None);
    check_files(dir.path());
}
