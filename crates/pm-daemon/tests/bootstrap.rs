#![cfg(target_os = "macos")]
//! SEC-01 and SCOPE-01. Only use an isolated synthetic Keychain.
mod support;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use support::{
    Daemon, Fixture, build_cli, call, check_private, local_session, scoped, spawn, submit,
};

fn launch(root: &Path) -> (Daemon, BufReader<UnixStream>) {
    launch_with_chain(root, root)
}

fn launch_with_chain(root: &Path, chain: &Path) -> (Daemon, BufReader<UnixStream>) {
    spawn(
        root,
        chain,
        &mut Command::new(env!("CARGO_BIN_EXE_memhush-daemon")),
    )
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
        json!({"locked":false,"schema_version":8})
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

#[test]
fn cli_save_accepts_only_explicit_text_in_a_registered_project() {
    let cli = build_cli();
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let project = tempfile::tempdir().unwrap();
    let unknown = tempfile::tempdir().unwrap();
    let (_daemon, mut admin) = launch(&dir);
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
    let invoke = |root: &Path, args: &[&str], text: &[u8]| {
        let mut child = Command::new(&cli)
            .args(args)
            .current_dir(root)
            .env("MEMHUSH_SOCKET", dir.join("test.sock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(text).unwrap();
        child.wait_with_output().unwrap()
    };
    let run = |root: &Path, text: &[u8]| invoke(root, &["save"], text);
    let text = "synthetic-project-explicit save 🐦\n";
    let result = run(project.path(), text.as_bytes());
    assert_eq!(result.status.code(), Some(0));
    check_private(&result.stdout);
    check_private(&result.stderr);
    let receipt: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(receipt.as_object().unwrap().len(), 2);
    for key in ["fact_id", "revision_id"] {
        assert!(
            receipt[key]
                .as_str()
                .unwrap()
                .parse::<pm_core::Id>()
                .is_ok()
        );
    }
    for (root, invalid) in [
        (unknown.path(), text.as_bytes()),
        (project.path(), b"".as_slice()),
        (project.path(), b"\xff".as_slice()),
        (project.path(), &[b'x'; 8193]),
    ] {
        let result = run(root, invalid);
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(result.stdout.len(), 0);
        check_private(&result.stderr);
    }
    let (mut client, sid) = local_session(&dir, project.path());
    assert_eq!(
        scoped(&mut client, "memory.status", json!({}), Some(&sid))["result"]["fact_count"],
        1
    );
    let history = scoped(
        &mut client,
        "memory.history",
        json!({"fact_id":receipt["fact_id"]}),
        Some(&sid),
    );
    let rows = history["result"]["revisions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["revision_id"], receipt["revision_id"]);
    assert!(rows[0]["text"].eq(text));
    assert_eq!(rows[0]["source"], "local");
    assert_eq!(
        call(
            &mut admin,
            "admin.register",
            json!({"root":unknown.path(),"confirmed":true})
        )["ok"],
        true
    );
    check_cli_edits(invoke, project.path(), unknown.path(), &receipt, &rows[0]);
}

fn check_cli_edits(
    invoke: impl Fn(&Path, &[&str], &[u8]) -> std::process::Output,
    project: &Path,
    foreign: &Path,
    receipt: &Value,
    original: &Value,
) {
    let fact = receipt["fact_id"].as_str().unwrap();
    let effective = "2020-01-01T00:00:00.000001Z";
    let correct = ["correct", fact, "--effective-at", effective];
    let edit = "synthetic-project-explicit correction";
    let success = |args: &[&str], input: &str| -> Value {
        let output = invoke(project, args, input.as_bytes());
        check_private(&output.stderr);
        assert!(output.status.success());
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let revision = receipt["revision_id"].as_str().unwrap();
    let pin = ["pin", fact, revision];
    for (command, enabled) in [("pin", true), ("unpin", false), ("pin", true)] {
        let result = success(&[command, fact, revision], "");
        assert_eq!(
            result,
            json!({"fact_id":fact,"revision_id":revision,"enabled":enabled})
        );
    }
    let denied = invoke(foreign, &pin, b"");
    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(denied.stdout.len(), 0);
    check_private(&denied.stderr);
    let initial = success(&["search", "--k", "1"], "save");
    assert_eq!(initial["facts"][0]["revision_id"], revision);
    let updated = success(&correct, edit);
    let obsolete = invoke(project, &pin, b"");
    assert_eq!(obsolete.status.code(), Some(1));
    assert_eq!(obsolete.stdout.len(), 0);
    check_private(&obsolete.stderr);
    assert_eq!(updated["fact_id"], fact);
    assert_eq!(updated["pinned"], false);
    for args in [&correct[..], &["history", fact], &pin] {
        let denied = invoke(foreign, args, edit.as_bytes());
        assert_eq!(denied.status.code(), Some(1));
        assert_eq!(denied.stdout.len(), 0);
        check_private(&denied.stderr);
    }
    let cursor = original["sequence"].to_string();
    let tail = success(&["history", fact, "--after-sequence", &cursor], "");
    let edits = tail["revisions"].as_array().unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0]["revision_id"], updated["revision_id"]);
    assert_eq!(edits[0]["prior_revision_id"], receipt["revision_id"]);
    assert_eq!(edits[0]["effective_at"], effective);
    assert_eq!(edits[0]["recorded_at"], updated["recorded_at"]);
    assert!(edits[0]["text"].eq(edit));
    assert!(tail["next_sequence"].is_null());
    for method in ["search", "recall"] {
        let result = success(&[method], "correction");
        let hits = result["facts"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["revision_id"], updated["revision_id"]);
        assert_eq!(hits[0]["fact_id"], fact);
        assert!(hits[0]["text"].eq(edit));
        assert_eq!(hits[0]["source"], "local");
        assert_eq!(hits[0]["effective_at"], effective);
        assert!(hits[0]["score"].as_f64().unwrap() > 0.0);
        assert_eq!(
            success(&[method], "save")["facts"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let empty = invoke(foreign, &[method], b"correction");
        assert!(empty.status.success());
        check_private(&empty.stderr);
        let page: Value = serde_json::from_slice(&empty.stdout).unwrap();
        assert_eq!(page["facts"].as_array().unwrap().len(), 0);
    }
    let denied = invoke(foreign, &["forget", fact], b"");
    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(denied.stdout.len(), 0);
    check_private(&denied.stderr);
    assert_eq!(success(&["forget", fact], ""), json!({"forgotten":true}));
    assert_eq!(
        success(&["search"], "correction")["facts"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    for method in ["history", "forget"] {
        let gone = invoke(project, &[method, fact], b"");
        assert_eq!(gone.status.code(), Some(1));
        assert_eq!(gone.stdout.len(), 0);
        check_private(&gone.stderr);
    }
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
        json!({"fact_count":0,"generation":1,"search_modes":["lexical"]})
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

#[test]
fn cli_purge_after_restart_requires_confirmation_and_preserves_other_project() {
    let cli = build_cli();
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let project = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let run = |root: &Path, args: &[&str], input: &str| {
        let mut child = Command::new(&cli)
            .args(args)
            .current_dir(root)
            .env("MEMHUSH_SOCKET", dir.join("test.sock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        check_private(&result.stderr);
        result
    };
    let ok = |root: &Path, args: &[&str], input: &str| -> Value {
        let output = run(root, args, input);
        assert!(output.status.success());
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let (daemon, mut admin) = launch(&dir);
    assert_eq!(
        call(&mut admin, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    for root in [&project, &other] {
        assert_eq!(
            call(
                &mut admin,
                "admin.register",
                json!({"root":root.path(),"confirmed":true})
            )["ok"],
            true
        );
        let saved = ok(root.path(), &["save"], "synthetic-project-purge");
        assert!(saved["fact_id"].is_string());
        assert_eq!(
            ok(root.path(), &["recall"], "purge")["facts"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    let before = ok(project.path(), &["generation"], "");
    assert_eq!(before["generation"], 1);
    assert!(before["project_id"].is_string());
    drop(admin);
    drop(daemon);
    let (_daemon, mut admin) = launch(&dir);
    assert!(
        !run(project.path(), &["purge", "--confirm"], "")
            .status
            .success()
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    assert!(!run(project.path(), &["purge"], "").status.success());
    assert_eq!(ok(project.path(), &["generation"], ""), before);
    assert_eq!(
        ok(project.path(), &["purge", "--confirm"], ""),
        json!({"purged":true,"generation":2})
    );
    let after = ok(project.path(), &["generation"], "");
    assert_eq!(after["project_id"], before["project_id"]);
    assert_eq!(after["generation"], 2);
    for (root, count) in [(&project, 0), (&other, 1)] {
        let matches = ok(root.path(), &["search"], "purge");
        assert_eq!(matches["facts"].as_array().unwrap().len(), count);
    }
}
