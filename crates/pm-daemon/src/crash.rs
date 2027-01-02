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
    let result = &reply["result"];
    let interrupt = match std::env::var("MEMHUSH_CRASH_CHILD").as_deref() {
        Ok("pause") => result["fact_id"].is_string() && result["revision_id"].is_string(),
        Ok("memory.forget") => result["forgotten"] == true,
        Ok("memory.purge") => result["purged"] == true,
        _ => false,
    };
    if interrupt && reply["ok"] == true {
        let socket = std::path::PathBuf::from(std::env::var_os("MEMHUSH_SOCKET").unwrap());
        std::fs::File::create_new(socket.with_file_name("committed")).unwrap();
        // The parent kills this process. Never emit a late reply if it disappears.
        std::thread::sleep(Duration::from_secs(10));
        std::process::exit(1);
    }
}

fn begin(client: &mut BufReader<UnixStream>, sid: &str, method: &str) -> Value {
    let reply = scoped(
        client,
        "mutation.begin",
        json!({"method":method}),
        Some(sid),
    );
    assert_eq!(reply["ok"], true);
    reply["result"].clone()
}

fn send_erasure(
    client: &mut BufReader<UnixStream>,
    sid: &str,
    ticket: &Value,
    method: &str,
    params: &Value,
) -> String {
    let id = pm_core::Id::new().to_string();
    let frame = json!({"id":id,"v":1,"method":method,"session":sid,"params":params,
        "mutation_id":ticket["mutation_id"],"generation":ticket["generation"],"expires_at":ticket["expires_at"]});
    writeln!(client.get_mut(), "{frame}").unwrap();
    id
}

fn receive_erasure(client: &mut BufReader<UnixStream>, id: &str) -> Value {
    use std::io::BufRead;
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    check_private(line.as_bytes());
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], id);
    reply
}

#[test]
fn lost_erasure_reply_forget() {
    interrupt_erasure("memory.forget");
}

#[test]
fn lost_erasure_reply_purge() {
    interrupt_erasure("memory.purge");
}

fn recovery_session(dir: &Path, root: &Path) -> (BufReader<UnixStream>, String, pm_core::Id) {
    let mut client = BufReader::new(UnixStream::connect(dir.join("test.sock")).unwrap());
    client
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let reply = call(
        &mut client,
        "session.open",
        json!({"role":"local","root":root,"include_project_id":true}),
    );
    let session = reply["result"]["session"].as_str().unwrap().to_owned();
    let project = reply["result"]["project_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    (client, session, project)
}

fn interrupt_erasure(method: &str) {
    let fixture = Fixture::new();
    let dir = fixture.0.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (daemon, mut admin) = launch(&dir, method);
    initialize_project(&mut admin, root.path());
    let (mut client, sid, original) = recovery_session(&dir, root.path());
    let save = begin(&mut client, &sid, "memory.save");
    let text = "synthetic-project-before-erasure";
    let saved = submit(&mut client, &sid, &save, text);
    assert!(saved["result"]["fact_id"].is_string());
    let target = json!({"fact_id":saved["result"]["fact_id"]});
    let purge = method == "memory.purge";
    let params = if purge {
        json!({"confirmed":true})
    } else {
        target.clone()
    };
    let ticket = begin(&mut client, &sid, method);
    send_erasure(&mut client, &sid, &ticket, method, &params);
    wait_for_commit(&dir);
    drop(daemon);
    assert_eq!(client.read(&mut [0; 1]).unwrap(), 0);

    let (_daemon, mut admin) = launch(&dir, "recover");
    assert_eq!(
        call(&mut admin, "memory.health", json!({}))["result"]["locked"],
        true
    );
    assert_eq!(call(&mut admin, "admin.unlock", json!({}))["ok"], true);
    let (mut client, sid, recovered) = recovery_session(&dir, root.path());
    assert_eq!(recovered, original);
    let status = scoped(&mut client, "memory.status", json!({}), Some(&sid));
    assert_eq!(status["result"]["fact_count"], 0);
    let generation = status["result"]["generation"].as_u64().unwrap();
    assert_eq!(
        generation,
        ticket["generation"].as_u64().unwrap() + u64::from(purge)
    );
    assert_eq!(
        scoped(&mut client, "memory.history", target, Some(&sid))["error"]["code"],
        "not_found"
    );
    let fresh = begin(&mut client, &sid, "memory.save");
    let new = submit(&mut client, &sid, &fresh, "synthetic-project-after-erasure");
    assert!(new["result"]["fact_id"].is_string());
    assert_eq!(
        submit(&mut client, &sid, &save, text)["error"]["code"],
        if purge {
            "stale_generation"
        } else {
            "expired_mutation"
        }
    );
    // Explicit denial probes only after checking the fresh generation.
    let id = send_erasure(&mut client, &sid, &ticket, method, &params);
    let reply = receive_erasure(&mut client, &id);
    if purge {
        assert_eq!(reply["error"]["code"], "stale_generation");
        let mut altered = ticket;
        altered["generation"] = json!(generation);
        let id = send_erasure(&mut client, &sid, &altered, method, &params);
        assert_eq!(
            receive_erasure(&mut client, &id)["error"]["code"],
            "expired_mutation"
        );
        let mut substituted = save;
        substituted["generation"] = json!(generation);
        assert_eq!(
            submit(&mut client, &sid, &substituted, text)["error"]["code"],
            "expired_mutation"
        );
    } else {
        assert_eq!(reply["result"], json!({"forgotten":true}));
    }
    assert_eq!(
        scoped(&mut client, "memory.status", json!({}), Some(&sid))["result"]["fact_count"],
        1
    );
    let history = scoped(
        &mut client,
        "memory.history",
        json!({"fact_id":new["result"]["fact_id"]}),
        Some(&sid),
    );
    assert_eq!(
        history["result"]["revisions"][0]["revision_id"],
        new["result"]["revision_id"]
    );
}
