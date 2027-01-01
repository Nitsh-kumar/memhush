//! RUN-01. Only this test executable can stop at the pre-delivery boundary.
#[path = "../tests/support/mod.rs"]
mod support;

use serde_json::json;
use std::io::Read;
use std::process::Command;
use std::time::Duration;
use support::{Fixture, call, local_session, scoped, send_save, spawn, submit};

#[test]
fn kill_after_commit_before_reply() {
    if std::env::var_os("MEMHUSH_CRASH_CHILD").is_some() {
        crate::main().unwrap();
        panic!("daemon stopped unexpectedly");
    }
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let project = tempfile::tempdir().unwrap();
    let launch = |mode: &str| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "crash::kill_after_commit_before_reply"])
            .env("MEMHUSH_CRASH_CHILD", mode);
        spawn(&dir, &dir, &mut cmd)
    };
    let (daemon, mut admin) = launch("pause");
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
    let marker = dir.join("committed");
    for _ in 0..200 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(marker.exists(), "commit boundary was not reached");
    drop(daemon);
    assert_eq!(client.read(&mut [0; 1]).unwrap(), 0);
    let (_daemon, mut admin) = launch("recover");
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
