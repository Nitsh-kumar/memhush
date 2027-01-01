#![cfg(target_os = "macos")]
//! SEC-01 and SCOPE-01. Only use an isolated synthetic Keychain.
use security_framework::os::macos::keychain::CreateOptions;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .unwrap();
        let password = zeroize::Zeroizing::new(pm_core::Id::new().to_string());
        CreateOptions::new()
            .password(&password)
            .prompt_user(false)
            .create(dir.path().join("isolated.keychain"))
            .expect("isolated keychain required");
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let cleanup = Command::new("/usr/bin/security")
            .arg("delete-keychain")
            .arg(self.0.path().join("isolated.keychain"))
            .output();
        assert!(
            cleanup.is_ok_and(|out| out.status.success()) || std::thread::panicking(),
            "keychain cleanup failed"
        );
    }
}

const MARKER: &[u8] = b"synthetic-project";

fn check_private(bytes: &[u8]) {
    assert!(
        !bytes.windows(MARKER.len()).any(|chunk| chunk == MARKER),
        "plaintext project path detected"
    );
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
        let mut output = Vec::new();
        self.0
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut output)
            .unwrap();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut output)
            .unwrap();
        if !std::thread::panicking() {
            check_private(&output);
        }
    }
}

fn launch(root: &Path) -> (Daemon, BufReader<UnixStream>) {
    launch_with_chain(root, root)
}

fn launch_with_chain(root: &Path, chain: &Path) -> (Daemon, BufReader<UnixStream>) {
    let socket = root.join("test.sock");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_memhush-daemon"))
            .env("MEMHUSH_SOCKET", &socket)
            .env("TMPDIR", &scratch)
            .env("SQLITE_TMPDIR", &scratch)
            .env("MEMHUSH_KEYCHAIN", chain.join("isolated.keychain"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    for _ in 0..150 {
        assert!(daemon.0.try_wait().unwrap().is_none(), "early daemon exit");
        if let Ok(stream) = UnixStream::connect(&socket) {
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            return (daemon, BufReader::new(stream));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("socket unavailable");
}

fn call(client: &mut BufReader<UnixStream>, method: &str, params: Value) -> Value {
    scoped(client, method, params, None)
}

fn scoped(
    client: &mut BufReader<UnixStream>,
    method: &str,
    params: Value,
    session: Option<&str>,
) -> Value {
    let id = pm_core::Id::new().to_string();
    let mut frame = json!({"v":1,"id":id,"method":method});
    frame["params"] = params;
    if let Some(session) = session {
        frame["session"] = json!(session);
    }
    writeln!(client.get_mut(), "{frame}").unwrap();
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], id);
    assert_eq!(reply["v"], 1);
    reply
}

#[test]
fn encrypted_bootstrap_and_restart() {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let (daemon, mut client) = launch(&dir);
    assert_eq!(
        call(&mut client, "admin.init", json!({"accept_key_loss":false}))["error"]["code"],
        "invalid"
    );
    assert!(!dir.join("memory.db").exists());
    client.get_mut().write_all(br#"{"v":1,"id":"duplicate","method":"admin.init","params":{"accept_key_loss":false,"accept_key_loss":true}}
"#).unwrap();
    let mut reply = String::new();
    client.read_line(&mut reply).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap(),
        json!({"v":1,"id":"duplicate","ok":false,"error":{"code":"invalid"}})
    );
    assert!(!dir.join("memory.db").exists());
    let init = json!({"accept_key_loss":true});
    assert_eq!(
        call(&mut client, "admin.init", init.clone())["result"],
        json!({"locked":true,"initialized":true})
    );
    assert_eq!(call(&mut client, "admin.init", init)["ok"], false);
    assert_eq!(
        call(&mut client, "memory.health", json!({}))["result"]["locked"],
        true
    );
    assert_eq!(
        call(&mut client, "admin.unlock", json!({}))["result"],
        json!({"locked":false,"schema_version":5})
    );
    assert_eq!(
        call(&mut client, "memory.health", json!({}))["result"]["locked"],
        false
    );
    let project = tempfile::Builder::new()
        .prefix("synthetic-project")
        .tempdir()
        .unwrap();
    let register = json!({"root":project.path(),"confirmed":true});
    let result = call(&mut client, "admin.register", register.clone())["result"].clone();
    assert_eq!(result["generation"], 1);
    assert!(result["canonical_root"].eq(&json!(project.path().canonicalize().unwrap())));
    assert!(result["project_id"].is_string());
    for name in ["memory.db", "memory.db-shm", "memory.db-wal"] {
        let entry = dir.join(name);
        assert_eq!(
            entry.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        check_private(&std::fs::read(entry).unwrap());
    }
    assert!(
        std::fs::read_dir(dir.join("scratch"))
            .unwrap()
            .next()
            .is_none()
    );
    drop(client);
    drop(daemon);
    let (_daemon, mut client) = launch(&dir);
    assert_eq!(
        call(&mut client, "admin.register", register.clone())["error"]["code"],
        "locked"
    );
    assert_eq!(
        call(&mut client, "memory.health", json!({}))["result"]["locked"],
        true
    );
    assert_eq!(
        call(&mut client, "admin.unlock", json!({}))["result"]["locked"],
        false
    );
    assert!(call(&mut client, "admin.register", register)["result"].eq(&result));
    assert_eq!(
        call(
            &mut client,
            "admin.register",
            json!({"root":project.path(),"confirmed":false})
        )["error"]["code"],
        "invalid"
    );
    assert_eq!(
        call(&mut client, "admin.lock", json!({}))["result"]["locked"],
        true
    );
}

#[test]
fn missing_and_wrong_keychains_preserve_the_original_store() {
    let original = Fixture::new();
    let other = Fixture::new();
    let dir = original.0.path().canonicalize().unwrap();
    let alternate = other.0.path().canonicalize().unwrap();
    let init = json!({"accept_key_loss":true});
    let project = tempfile::Builder::new()
        .prefix("synthetic-project")
        .tempdir()
        .unwrap();
    let register = json!({"root":project.path(),"confirmed":true});
    let identity;
    {
        let (_daemon, mut client) = launch(&dir);
        assert_eq!(call(&mut client, "admin.init", init.clone())["ok"], true);
        assert_eq!(call(&mut client, "admin.unlock", json!({}))["ok"], true);
        identity = call(&mut client, "admin.register", register.clone())["result"].clone();
        assert!(identity["project_id"].is_string());
    }
    let wal = dir.join("memory.db-wal");
    let pending = std::fs::read(&wal).unwrap();
    assert!(pending.len() > 32);
    check_private(&pending);
    let database = dir.join("memory.db");
    let bytes = std::fs::read(&database).unwrap();
    for wrong in [false, true] {
        if wrong {
            let (_daemon, mut client) = launch(&alternate);
            assert_eq!(call(&mut client, "admin.init", init.clone())["ok"], true);
        }
        let (_daemon, mut client) = launch_with_chain(&dir, &alternate);
        assert_eq!(
            call(&mut client, "admin.unlock", json!({}))["error"]["code"],
            "locked"
        );
        assert_eq!(call(&mut client, "admin.init", init.clone())["ok"], false);
        assert_eq!(
            call(&mut client, "memory.health", json!({}))["result"]["locked"],
            true
        );
        assert!(
            std::fs::read(&database).unwrap() == bytes,
            "failed unlock changed database, wrong key present={wrong}, WAL exists={}",
            wal.exists()
        );
        assert!(
            std::fs::read(&wal).unwrap() == pending,
            "failed unlock changed pending WAL"
        );
    }
    let (_daemon, mut client) = launch(&dir);
    assert_eq!(call(&mut client, "admin.unlock", json!({}))["ok"], true);
    assert!(call(&mut client, "admin.register", register)["result"].eq(&identity));
}

// Cargo only exports CARGO_BIN_EXE for binaries in this package. Resolve the
// sibling CLI from Cargo's build output, including with custom target paths.
fn build_cli() -> std::path::PathBuf {
    let build = Command::new(env!("CARGO"))
        .args([
            "build",
            "--offline",
            "--locked",
            "-p",
            "pm-cli",
            "--message-format=json",
        ])
        .output()
        .unwrap();
    assert!(build.status.success(), "CLI build failed");
    String::from_utf8(build.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            let artifact: Value = serde_json::from_str(line).ok()?;
            if artifact["target"]["name"] != "memhush" {
                return None;
            }
            artifact["executable"]
                .as_str()
                .map(std::path::PathBuf::from)
        })
        .expect("missing CLI binary")
}

#[test]
fn cli_requires_consent_and_reports_real_lock_state() {
    let cli = build_cli();
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let (_daemon, _client) = launch(&dir);
    let run = |command: &str, input: &[u8], expected: i32| {
        let mut process = Command::new(&cli)
            .arg(command)
            .env("MEMHUSH_SOCKET", dir.join("test.sock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        process.stdin.take().unwrap().write_all(input).unwrap();
        let output = process.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(expected));
        check_private(&output.stderr);
        check_private(&output.stdout);
        (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    for input in [b"no\n".as_slice(), b"", b"yes please\n"] {
        let (out, warning) = run("init", input, 1);
        assert_eq!(out, "");
        assert!(warning.contains("unrecoverable"));
        assert!(warning.contains("same account"));
        assert!(warning.contains("integrations are off"));
        assert!(!dir.join("memory.db").exists());
    }
    assert_eq!(
        run("init", b"yes\n", 0).0,
        "Encrypted store initialized and locked.\n"
    );
    run("init", b"yes\n", 1);
    assert_eq!(run("status", b"", 0).0, "locked\n");
    assert_eq!(run("unlock", b"", 0).0, "unlocked\n");
    assert_eq!(run("status", b"", 0).0, "unlocked\n");
    assert_eq!(
        run("doctor", b"", 0).0,
        "Private socket verified. Protocol v1. Store is unlocked.\n"
    );
    assert_eq!(run("lock", b"", 0).0, "locked\n");
    assert_eq!(run("status", b"", 0).0, "locked\n");
}

#[test]
fn cli_confirms_the_physical_project_before_registration() {
    let cli = build_cli();
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let (_daemon, mut client) = launch(&dir);
    let projects = tempfile::tempdir().unwrap();
    let root = projects.path().join("synthetic-project");
    std::fs::create_dir(&root).unwrap();
    let alias = projects.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let register = |path: &Path, answer: &[u8], code: i32| {
        let mut process = Command::new(&cli)
            .args(["register"])
            .arg(path)
            .env("MEMHUSH_SOCKET", dir.join("test.sock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        process.stdin.take().unwrap().write_all(answer).unwrap();
        let output = process.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(code));
        let prompt = String::from_utf8(output.stderr).unwrap();
        assert!(prompt.contains(root.canonicalize().unwrap().to_str().unwrap()));
        check_private(&output.stdout);
        if code != 0 {
            assert_eq!(output.stdout.len(), 0);
        }
        output.stdout
    };
    assert_eq!(
        call(&mut client, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    register(&alias, b"yes\n", 1);
    assert_eq!(call(&mut client, "admin.unlock", json!({}))["ok"], true);
    register(&alias, b"no\n", 1);
    let first = register(&alias, b"yes\n", 0);
    assert_eq!(first, b"Project registered.\n");
    let original = call(
        &mut client,
        "admin.register",
        json!({"confirmed":true,"root":root}),
    )["result"]
        .clone();
    assert!(original["project_id"].is_string());
    assert_eq!(register(&root, b"yes\n", 0), first);
    assert!(
        call(
            &mut client,
            "admin.register",
            json!({"confirmed":true,"root":alias})
        )["result"]
            .eq(&original)
    );
}

#[test]
fn confirmed_root_must_still_match_before_insertion() {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let (_daemon, mut client) = launch(&dir);
    assert_eq!(
        call(&mut client, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(&mut client, "admin.unlock", json!({}))["ok"], true);
    let project = tempfile::tempdir().unwrap();
    let root = project
        .path()
        .canonicalize()
        .unwrap()
        .join("synthetic-project");
    std::fs::create_dir(&root).unwrap();
    let request = json!({"root":root,"expected_root":root,"confirmed":true});
    let other = tempfile::tempdir().unwrap();
    std::fs::remove_dir(&root).unwrap();
    std::os::unix::fs::symlink(other.path(), &root).unwrap();
    assert_eq!(
        call(&mut client, "admin.register", request.clone())["error"]["code"],
        "invalid"
    );
    std::fs::remove_file(&root).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert_eq!(call(&mut client, "admin.register", request)["ok"], true);
}

#[test]
fn local_sessions_are_bound_to_connection_project_and_unlock() {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let (_daemon, mut admin) = launch(&dir);
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let open = json!({"root":root,"role":"local"});
    assert_eq!(
        call(&mut admin, "session.open", open.clone())["error"]["code"],
        "locked"
    );
    assert_eq!(
        call(&mut admin, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    assert_eq!(
        call(&mut admin, "session.open", open.clone())["error"]["code"],
        "not_found"
    );
    assert_eq!(
        call(
            &mut admin,
            "admin.register",
            json!({"root":root,"confirmed":true})
        )["ok"],
        true
    );
    for bad in [
        json!({"root":root,"role":"adapter","adapter_id":"guess"}),
        json!({"root":root,"role":"local","project_id":"guess"}),
        json!({"root":root,"role":"local","adapter_id":"guess"}),
    ] {
        assert_eq!(call(&mut admin, "session.open", bad)["ok"], false);
    }
    let connect = || {
        let stream = UnixStream::connect(dir.join("test.sock")).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        BufReader::new(stream)
    };
    let mut local = connect();
    let opened = call(&mut local, "session.open", open.clone());
    assert_eq!(opened["result"]["generation"], 1);
    let sid = opened["result"]["session"].as_str().unwrap();
    let status = |stream: &mut BufReader<UnixStream>, session| {
        scoped(stream, "memory.status", json!({}), session)
    };
    assert_eq!(
        status(&mut local, Some(sid))["result"],
        json!({"fact_count":0,"generation":1,"search_modes":[]})
    );
    for session in [None, Some("guess")] {
        assert_eq!(status(&mut local, session)["error"]["code"], "forbidden");
    }
    assert_eq!(status(&mut admin, Some(sid))["error"]["code"], "forbidden");
    assert_eq!(call(&mut local, "session.open", open.clone())["ok"], false);
    assert_eq!(call(&mut local, "admin.lock", json!({}))["ok"], false);
    assert_eq!(
        call(&mut local, "memory.health", json!({}))["result"]["locked"],
        false
    );
    assert_eq!(call(&mut admin, "admin.lock", json!({}))["ok"], true);
    assert_eq!(status(&mut local, Some(sid))["error"]["code"], "locked");
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    assert_eq!(status(&mut local, Some(sid))["error"]["code"], "forbidden");
    drop(local);
    let mut other = connect();
    assert_eq!(status(&mut other, Some(sid))["error"]["code"], "forbidden");
    let reopened = call(&mut other, "session.open", open);
    assert_eq!(reopened["result"]["generation"], 1);
    assert_ne!(reopened["result"]["session"], sid);
}

#[test]
fn nested_registration_invalidates_an_open_parent_binding() {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let (_daemon, mut admin) = launch(&dir);
    let project = tempfile::tempdir().unwrap();
    let child = project.path().join("app");
    std::fs::create_dir(&child).unwrap();
    assert_eq!(
        call(&mut admin, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    assert_eq!(
        call(
            &mut admin,
            "admin.register",
            json!({"root":project.path(),"confirmed":true})
        )["ok"],
        true
    );
    let mut local = BufReader::new(UnixStream::connect(dir.join("test.sock")).unwrap());
    local
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let opened = call(
        &mut local,
        "session.open",
        json!({"root":child,"role":"local"}),
    );
    let sid = opened["result"]["session"].as_str().unwrap();
    let mut status = || scoped(&mut local, "memory.status", json!({}), Some(sid));
    assert_eq!(status()["ok"], true);
    assert_eq!(
        call(
            &mut admin,
            "admin.register",
            json!({"root":child,"confirmed":true})
        )["ok"],
        true
    );
    assert_eq!(status()["error"]["code"], "forbidden");
}

fn local_session(dir: &Path, root: &Path) -> (BufReader<UnixStream>, String) {
    let mut client = BufReader::new(UnixStream::connect(dir.join("test.sock")).unwrap());
    client
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let result = call(
        &mut client,
        "session.open",
        json!({"role":"local","root":root}),
    );
    (
        client,
        result["result"]["session"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn pending_tickets_are_bounded_across_projects_and_restarts() {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let begin = json!({"method":"memory.save"});
    let (daemon, mut admin) = launch(&dir);
    assert_eq!(
        call(&mut admin, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    for root in [a.path(), b.path()] {
        assert_eq!(
            call(
                &mut admin,
                "admin.register",
                json!({"root":root,"confirmed":true})
            )["ok"],
            true
        );
    }
    let (mut client, sid) = local_session(&dir, a.path());
    for bad in [
        json!({"method":"memory.status"}),
        json!({"method":"memory.save","principal":"local"}),
    ] {
        assert_eq!(
            scoped(&mut client, "mutation.begin", bad, Some(&sid))["error"]["code"],
            "invalid"
        );
    }
    let mut issued = std::collections::HashSet::new();
    for _ in 0..32 {
        let start = time::OffsetDateTime::now_utc();
        let reply = scoped(&mut client, "mutation.begin", begin.clone(), Some(&sid));
        assert_eq!(reply["ok"], true);
        let ticket = &reply["result"];
        assert_eq!(ticket.as_object().unwrap().len(), 3);
        assert_eq!(ticket["generation"], 1);
        let id = ticket["mutation_id"]
            .as_str()
            .unwrap()
            .parse::<pm_core::Id>()
            .unwrap();
        assert!(issued.insert(id));
        let expiry = time::OffsetDateTime::parse(
            ticket["expires_at"].as_str().unwrap(),
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        let issued_at = expiry - time::Duration::DAY;
        assert!(
            issued_at >= start - time::Duration::MICROSECOND
                && issued_at <= time::OffsetDateTime::now_utc()
        );
    }
    drop(daemon);
    let (_daemon, mut admin) = launch(&dir);
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    let (mut client, sid) = local_session(&dir, b.path());
    assert_eq!(
        scoped(&mut client, "mutation.begin", begin, Some(&sid))["error"]["code"],
        "daemon_busy"
    );
}

fn submit(client: &mut BufReader<UnixStream>, sid: &str, ticket: &Value, text: &str) -> Value {
    let mut frame = ticket.clone();
    let id = pm_core::Id::new().to_string();
    frame["id"] = json!(id);
    frame["session"] = json!(sid);
    frame["method"] = json!("memory.save");
    frame["params"] = json!({"text":text});
    frame["v"] = json!(1);
    writeln!(client.get_mut(), "{frame}").unwrap();
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    check_private(line.as_bytes());
    let result: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(result["id"], id);
    assert_eq!(result["v"], 1);
    result
}

#[test]
fn one_receipt_survives_restart_and_foreign_project_denial() {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (daemon, mut admin) = launch(&dir);
    assert_eq!(
        call(&mut admin, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    for root in [a.path(), b.path()] {
        assert_eq!(
            call(
                &mut admin,
                "admin.register",
                json!({"root":root,"confirmed":true})
            )["ok"],
            true
        );
    }
    let (mut client, sid) = local_session(&dir, a.path());
    let ticket = scoped(
        &mut client,
        "mutation.begin",
        json!({"method":"memory.save"}),
        Some(&sid),
    )["result"]
        .clone();
    let text = "synthetic-project-local-decision";
    let (mut other, foreign) = local_session(&dir, b.path());
    assert_eq!(
        submit(&mut other, &foreign, &ticket, text)["error"]["code"],
        "expired_mutation"
    );
    reject_altered_submissions(&mut client, &sid, &ticket, text);
    let original = submit(&mut client, &sid, &ticket, text);
    assert_eq!(original["ok"], true);
    let receipt = &original["result"];
    assert_eq!(receipt.as_object().unwrap().len(), 2);
    for field in ["fact_id", "revision_id"] {
        assert!(
            receipt[field]
                .as_str()
                .unwrap()
                .parse::<pm_core::Id>()
                .is_ok()
        );
    }
    for name in ["memory.db", "memory.db-wal", "memory.db-shm"] {
        check_private(&std::fs::read(dir.join(name)).unwrap());
    }
    drop(daemon);
    let (_daemon, mut admin) = launch(&dir);
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    let (mut client, sid) = local_session(&dir, a.path());
    assert_eq!(&submit(&mut client, &sid, &ticket, text)["result"], receipt);
    assert_eq!(
        submit(&mut client, &sid, &ticket, "changed")["error"]["code"],
        "conflict"
    );
    assert_eq!(
        scoped(&mut client, "memory.status", json!({}), Some(&sid))["result"]["fact_count"],
        1
    );
    let params = json!({"fact_id":receipt["fact_id"]});
    let page = scoped(&mut client, "memory.history", params.clone(), Some(&sid));
    let rows = page["result"]["revisions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0]["text"].eq(text));
    assert_eq!(rows[0]["revision_id"], receipt["revision_id"]);
    let (mut other, foreign) = local_session(&dir, b.path());
    assert_eq!(
        submit(&mut other, &foreign, &ticket, text)["error"]["code"],
        "expired_mutation"
    );
    assert_eq!(
        scoped(&mut other, "memory.status", json!({}), Some(&foreign))["result"]["fact_count"],
        0
    );
    assert_eq!(
        scoped(&mut other, "memory.history", params, Some(&foreign))["error"]["code"],
        "not_found"
    );
}

fn reject_altered_submissions(
    client: &mut BufReader<UnixStream>,
    sid: &str,
    ticket: &Value,
    text: &str,
) {
    for (field, altered, code) in [
        ("generation", json!(2), "stale_generation"),
        (
            "expires_at",
            json!("2099-01-01T00:00:00.000000Z"),
            "expired_mutation",
        ),
        (
            "mutation_id",
            json!(pm_core::Id::new().to_string()),
            "expired_mutation",
        ),
    ] {
        let mut bad = ticket.clone();
        bad[field] = altered;
        assert_eq!(submit(client, sid, &bad, text)["error"]["code"], code);
        bad.as_object_mut().unwrap().remove(field);
        assert_eq!(submit(client, sid, &bad, text)["error"]["code"], "invalid");
    }
    for bad in ["", &"é".repeat(4097)] {
        assert_eq!(submit(client, sid, ticket, bad)["error"]["code"], "invalid");
    }
}
