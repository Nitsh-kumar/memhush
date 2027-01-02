//! RUN-01. Only this test executable can stop at the pre-delivery boundary.
#[path = "../tests/support/mod.rs"]
mod support;

use serde_json::{Value, json};
use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;
use support::{
    Daemon, Fixture, build_cli, call, check_private, local_session, scoped, send_save, spawn,
    submit,
};

fn launch(dir: &Path, mode: &str) -> (Daemon, BufReader<UnixStream>) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "crash::kill_after_commit_before_reply"])
        .env("MEMHUSH_CRASH_CHILD", mode);
    spawn(dir, dir, &mut cmd)
}

fn initialize_project(admin: &mut BufReader<UnixStream>, root: &Path) {
    assert_eq!(
        call(admin, "admin.init", json!({"accept_key_loss":true}))["ok"],
        true
    );
    assert_eq!(call(admin, "admin.unlock", json!({}))["ok"], true);
    assert_eq!(
        call(
            admin,
            "admin.register",
            json!({"root":root,"confirmed":true})
        )["ok"],
        true
    );
}

fn wait_for_commit(dir: &Path) {
    let marker = dir.join("committed");
    for _ in 0..200 {
        if marker.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("commit boundary was not reached");
}

#[test]
fn kill_after_commit_before_reply() {
    if std::env::var_os("MEMHUSH_CRASH_CHILD").is_some() {
        crate::main().unwrap();
        panic!("daemon stopped unexpectedly");
    }
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let project = tempfile::tempdir().unwrap();
    let (daemon, mut admin) = launch(&dir, "pause");
    initialize_project(&mut admin, project.path());
    let (mut client, sid) = local_session(&dir, project.path());
    let ticket = scoped(
        &mut client,
        "mutation.begin",
        json!({"method":"memory.save"}),
        Some(&sid),
    )["result"]
        .clone();
    let text = "synthetic-project-lost-reply";
    send_save(&mut client, &sid, &ticket, text);
    wait_for_commit(&dir);
    drop(daemon);
    assert_eq!(client.read(&mut [0; 1]).unwrap(), 0);
    let (_daemon, mut admin) = launch(&dir, "recover");
    assert_eq!(
        call(&mut admin, "memory.health", json!({}))["result"]["locked"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    let (mut client, sid) = local_session(&dir, project.path());
    assert_eq!(
        scoped(&mut client, "memory.status", json!({}), Some(&sid))["result"]["fact_count"],
        1
    );
    let receipt = submit(&mut client, &sid, &ticket, text)["result"].clone();
    assert!(receipt["fact_id"].is_string());
    assert_eq!(submit(&mut client, &sid, &ticket, text)["result"], receipt);
    assert_eq!(
        submit(&mut client, &sid, &ticket, "altered")["error"]["code"],
        "conflict"
    );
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
}

#[test]
fn cli_retries_a_lost_save_reply_with_the_original_ticket() {
    let cli = build_cli();
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let project = tempfile::tempdir().unwrap();
    let (daemon, mut admin) = launch(&dir, "pause");
    initialize_project(&mut admin, project.path());
    let text = "synthetic-project-cli-lost-reply";
    let submit_cli = |input: &str, ticket: Option<&str>| {
        let mut command = Command::new(&cli);
        command.arg("save");
        if let Some(ticket) = ticket {
            command.args(["--ticket", ticket]);
        }
        let mut child = command
            .current_dir(project.path())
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
        child
    };
    let client = submit_cli(text, None);
    wait_for_commit(&dir);
    drop(daemon);
    let lost = client.wait_with_output().unwrap();
    assert_eq!(lost.status.code(), Some(1));
    assert_eq!(lost.stdout.len(), 0);
    check_private(&lost.stderr);
    let diagnostics = String::from_utf8(lost.stderr).unwrap();
    let ticket = diagnostics
        .lines()
        .find_map(|line| {
            line.strip_prefix("To retry with the same text, use memhush save --ticket ")
        })
        .expect("the CLI lost the original ticket");
    assert!(ticket.starts_with("1:"));

    let (_daemon, mut admin) = launch(&dir, "recover");
    assert_eq!(
        call(&mut admin, "memory.health", json!({}))["result"]["locked"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    let (mut client, sid) = local_session(&dir, project.path());
    let mut count = || {
        scoped(&mut client, "memory.status", json!({}), Some(&sid))["result"]["fact_count"].clone()
    };
    assert_eq!(count(), 1);
    let receipt = |output: Output| {
        assert_eq!(output.status.code(), Some(0));
        check_private(&output.stdout);
        check_private(&output.stderr);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let retry = || receipt(submit_cli(text, Some(ticket)).wait_with_output().unwrap());
    let accepted = retry();
    assert!(
        accepted["fact_id"]
            .as_str()
            .unwrap()
            .parse::<pm_core::Id>()
            .is_ok()
    );
    assert_eq!(retry(), accepted);
    let changed = submit_cli("synthetic-project-changed", Some(ticket))
        .wait_with_output()
        .unwrap();
    assert_eq!(changed.status.code(), Some(1));
    assert_eq!(changed.stdout.len(), 0);
    check_private(&changed.stderr);
    let diagnostics = String::from_utf8(changed.stderr).unwrap();
    assert!(diagnostics.contains("Request denied (conflict)."));
    assert!(!diagnostics.contains("--ticket"));
    let expiry = ticket.splitn(3, ':').nth(2).unwrap();
    let unknown = format!("1:{}:{expiry}", pm_core::Id::new());
    let expired = submit_cli(text, Some(&unknown)).wait_with_output().unwrap();
    assert_eq!(expired.status.code(), Some(1));
    assert_eq!(expired.stdout.len(), 0);
    check_private(&expired.stderr);
    let diagnostics = String::from_utf8(expired.stderr).unwrap();
    assert!(diagnostics.contains("Request denied (expired_mutation)."));
    assert!(!diagnostics.contains("--ticket"));
    assert_eq!(count(), 1);
}

pub(super) fn before_delivery(reply: &serde_json::Value) {
    if reply["result"]["fact_id"].is_string()
        && reply["result"]["revision_id"].is_string()
        && std::env::var("MEMHUSH_CRASH_CHILD").as_deref() == Ok("pause")
    {
        let socket = std::path::PathBuf::from(std::env::var_os("MEMHUSH_SOCKET").unwrap());
        std::fs::File::create_new(socket.with_file_name("committed")).unwrap();
        // The parent kills this process. Never emit a late reply if it disappears.
        std::thread::sleep(Duration::from_secs(10));
        std::process::exit(1);
    }
}
