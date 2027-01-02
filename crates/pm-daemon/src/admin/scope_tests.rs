use super::{DatabaseKey, KeyProvider, State, StoreError, Vault};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

type Observer = Box<dyn FnMut(&'static str)>;
thread_local! {
    static OBSERVER: std::cell::RefCell<Option<Observer>> = std::cell::RefCell::new(None);
}

pub(crate) fn observe_request(event: &'static str) {
    OBSERVER.with_borrow_mut(|observer| {
        if let Some(observe) = observer {
            observe(event);
        }
    });
}

#[derive(Default)]
struct Keys(std::cell::OnceCell<DatabaseKey>);
impl KeyProvider for Keys {
    fn store_new(&self, key: &DatabaseKey) -> Result<(), StoreError> {
        self.0.set(key.clone()).map_err(|_| StoreError::Locked)
    }
    fn load(&self) -> Result<DatabaseKey, StoreError> {
        self.0.get().cloned().ok_or(StoreError::Locked)
    }
}

fn seed_history(dir: &Path, roots: &[&Path], keys: &Keys) -> pm_core::Id {
    Vault::initialize(dir, keys, true).unwrap();
    let mut vault = Vault::unlock(dir, keys).unwrap();
    for root in roots {
        vault.register(root, true).unwrap();
    }
    let project = vault.resolve(roots[0]).unwrap();
    vault.lock().unwrap();
    let db = rusqlite::Connection::open(dir.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA synchronous=FULL")
        .unwrap();
    let fact = pm_core::Id::new();
    db.execute(
        "INSERT INTO facts(project_id,id) VALUES(?1,?2)",
        [project.id.as_bytes(), fact.as_bytes()],
    )
    .unwrap();
    let mut prior: Option<pm_core::Id> = None;
    for sequence in 1..=3 {
        let id = pm_core::Id::new();
        let text = format!("synthetic-project-{sequence}{}", "\u{1}".repeat(8000));
        db.execute("INSERT INTO revisions(project_id,fact_id,id,prior_revision_id,sequence,text,source,effective_at,recorded_at)
        VALUES(?1,?2,?3,?4,?5,?6,'local','2027-01-01T00:00:00.000000Z','2027-01-01T00:00:00.000000Z')",
        rusqlite::params![project.id.as_bytes(),fact.as_bytes(),id.as_bytes(),prior.as_ref().map(pm_core::Id::as_bytes),sequence,text]).unwrap();
        prior = Some(id);
    }
    db.close().unwrap();
    fact
}

fn exchange(
    client: &mut BufReader<UnixStream>,
    method: &str,
    params: Value,
    sid: Option<&str>,
) -> Value {
    let id = pm_core::Id::new().to_string();
    let mut frame = json!({"id":id,"v":1,"method":method});
    frame["params"] = params;
    if let Some(sid) = sid {
        frame["session"] = json!(sid);
    }
    writeln!(client.get_mut(), "{frame}").unwrap();
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    assert!(line.len() <= crate::FRAME_LIMIT && line.ends_with('\n'));
    let mut reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply.as_object_mut().unwrap().remove("id"), Some(json!(id)));
    assert_eq!(reply["v"], 1);
    reply
}

fn check_pages(mut history: impl FnMut(Value) -> Value, fact: &str) {
    let mut params = json!({"fact_id":fact});
    let mut prior = Value::Null;
    for sequence in 1..=3 {
        let reply = history(params.clone());
        assert_eq!(reply["ok"], true);
        let page = &reply["result"];
        assert_eq!(page["fact_id"], fact);
        assert_eq!(page["revisions"].as_array().unwrap().len(), 1);
        let row = &page["revisions"][0];
        assert_eq!(row["sequence"], sequence);
        assert_eq!(row["prior_revision_id"], prior);
        assert!(row["text"].eq(&format!(
            "synthetic-project-{sequence}{}",
            "\u{1}".repeat(8000)
        )));
        assert_eq!(row["source"], "local");
        assert_eq!(row["recorded_at"], "2027-01-01T00:00:00.000000Z");
        assert_eq!(row["effective_at"], row["recorded_at"]);
        prior = row["revision_id"].clone();
        assert!(prior.as_str().unwrap().parse::<pm_core::Id>().is_ok());
        assert_eq!(
            page.get("next_sequence"),
            Some(&if sequence < 3 {
                json!(sequence)
            } else {
                Value::Null
            })
        );
        params["after_sequence"] = json!(sequence);
    }
    assert_eq!(
        history(params)["result"],
        json!({"fact_id":fact,"revisions":[],"next_sequence":null})
    );
}

#[test]
fn populated_history_and_counts_stay_scoped_after_reopen() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let a = projects.path().join("a/app");
    let b = projects.path().join("b/app");
    for root in [&a, &b] {
        std::fs::create_dir_all(root).unwrap();
    }
    let fact = seed_history(&dir, &[&a, &b], &keys).to_string();
    for _ in 0..2 {
        let mut state = State::new(&dir);
        state.vault = Some(Vault::unlock(&dir, &keys).unwrap());
        let state = Arc::new(crate::Server::new(state));
        for (root, count) in [(&a, 1), (&b, 0)] {
            let (client, server) = UnixStream::pair().unwrap();
            let shared = Arc::clone(&state);
            let worker = std::thread::spawn(move || crate::handle(&server, &shared, &mut None));
            let mut local = BufReader::new(client);
            local
                .get_mut()
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let opened = exchange(
                &mut local,
                "session.open",
                json!({"root":root,"role":"local"}),
                None,
            );
            let sid = opened["result"]["session"].as_str().unwrap();
            assert_eq!(
                exchange(&mut local, "memory.status", json!({}), Some(sid))["result"]["fact_count"],
                count
            );
            let mut history = |args| exchange(&mut local, "memory.history", args, Some(sid));
            for bad in [
                json!({"fact_id":fact,"root":a}),
                json!({"fact_id":fact,"after_sequence":-1}),
                json!({"fact_id":fact,"after_sequence":null}),
            ] {
                assert_eq!(history(bad)["error"]["code"], "invalid");
            }
            if count == 0 {
                for guess in [fact.clone(), pm_core::Id::new().to_string()] {
                    assert!(
                        history(json!({"fact_id":guess}))
                            .eq(&json!({"v":1,"ok":false,"error":{"code":"not_found"}}))
                    );
                }
            } else {
                check_pages(history, &fact);
            }
            drop(local);
            worker.join().unwrap().unwrap();
        }
        for name in ["memory.db", "memory.db-wal", "memory.db-shm"] {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let marker = b"synthetic-project";
            assert!(!bytes.windows(marker.len()).any(|chunk| chunk == marker));
        }
    }
}

fn observed_client(
    state: &Arc<crate::Server>,
    observe: impl FnMut(&'static str) + Send + 'static,
) -> (BufReader<UnixStream>, std::thread::JoinHandle<()>) {
    let (client, server) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let state = Arc::clone(state);
    let worker = std::thread::spawn(move || {
        OBSERVER.with_borrow_mut(|slot| *slot = Some(Box::new(observe)));
        crate::handle(&server, &state, &mut None).unwrap();
    });
    (BufReader::new(client), worker)
}

const WAIT: Duration = Duration::from_secs(4);

fn send(client: &mut BufReader<UnixStream>, frame: &Value) {
    writeln!(client.get_mut(), "{frame}").unwrap();
}

fn receive(client: &mut BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

fn open_session(client: &mut BufReader<UnixStream>, root: &Path) -> String {
    exchange(
        client,
        "session.open",
        json!({"root":root,"role":"local"}),
        None,
    )["result"]["session"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn fill_queue_with_health(
    state: &Arc<crate::Server>,
    slots: usize,
) -> Vec<(BufReader<UnixStream>, std::thread::JoinHandle<()>)> {
    use std::sync::mpsc::channel;
    let mut queued = Vec::new();
    for _ in 0..slots {
        let (ready, waiting) = channel();
        let (mut client, worker) = observed_client(state, move |event| {
            if event == "queued" {
                ready.send(()).unwrap();
            }
        });
        send(
            &mut client,
            &json!({"id":"health","v":1,"method":"memory.health","params":{}}),
        );
        waiting.recv_timeout(WAIT).unwrap();
        queued.push((client, worker));
    }
    let (mut overflow, overflow_worker) = observed_client(state, |_| {});
    for (method, params) in [
        ("memory.health", json!({})),
        ("admin.lock", json!({"unexpected":true})),
    ] {
        assert_eq!(
            exchange(&mut overflow, method, params, None)["error"]["code"],
            "daemon_busy"
        );
    }
    drop(overflow);
    overflow_worker.join().unwrap();
    queued
}

#[test]
fn lock_suppresses_undelivered_history_and_cancels_a_queued_save() {
    use std::sync::mpsc::channel;

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let fact = vault
        .save_local(&project, &ticket, "synthetic first")
        .unwrap()
        .fact_id;
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let state = Arc::new(crate::Server::new(state));

    let (read_ready, read_waiting) = channel();
    let (resume_read, read_resume) = channel();
    let mut replies = 0;
    let (mut reader, reader_worker) = observed_client(&state, move |event| {
        if event == "before_delivery" {
            replies += 1;
            if replies == 2 {
                read_ready.send(()).unwrap();
                read_resume.recv_timeout(WAIT).unwrap();
            }
        }
    });
    let (write_ready, write_waiting) = channel();
    let mut requests = 0;
    let (mut writer, writer_worker) = observed_client(&state, move |event| {
        if event == "queued" {
            requests += 1;
            if requests == 3 {
                write_ready.send(()).unwrap();
            }
        }
    });
    let (lock_ready, lock_waiting) = channel();
    let (mut admin, admin_worker) = observed_client(&state, move |event| {
        if event == "queued" {
            lock_ready.send(()).unwrap();
        }
    });

    let reader_session = open_session(&mut reader, root.path());
    let writer_session = open_session(&mut writer, root.path());
    let ticket = exchange(
        &mut writer,
        "mutation.begin",
        json!({"method":"memory.save"}),
        Some(&writer_session),
    );
    let ticket = &ticket["result"];
    send(
        &mut reader,
        &json!({"id":"read","v":1,"session":reader_session,"method":"memory.history","params":{"fact_id":fact.to_string()}}),
    );
    read_waiting.recv_timeout(WAIT).unwrap();
    send(
        &mut writer,
        &json!({"id":"write","v":1,"session":writer_session,"method":"memory.save",
        "mutation_id":ticket["mutation_id"],"generation":ticket["generation"],"expires_at":ticket["expires_at"],"params":{"text":"synthetic queued"}}),
    );
    write_waiting.recv_timeout(WAIT).unwrap();
    let queued = fill_queue_with_health(&state, 15);
    send(
        &mut admin,
        &json!({"id":"lock","v":1,"method":"admin.lock","params":{}}),
    );
    lock_waiting.recv_timeout(WAIT).unwrap();
    resume_read.send(()).unwrap();

    assert_eq!(receive(&mut reader), crate::failure("read", "locked"));
    assert_eq!(receive(&mut writer), crate::failure("write", "locked"));
    assert_eq!(
        receive(&mut admin),
        json!({"v":1,"id":"lock","ok":true,"result":{"locked":true}})
    );
    for (mut client, worker) in queued {
        assert_eq!(receive(&mut client), crate::failure("health", "locked"));
        drop(client);
        worker.join().unwrap();
    }
    for (client, worker) in [
        (reader, reader_worker),
        (writer, writer_worker),
        (admin, admin_worker),
    ] {
        drop(client);
        worker.join().unwrap();
    }
    assert!(!dir.join("memory.db-wal").exists());
    assert!(!dir.join("memory.db-shm").exists());
    let vault = Vault::unlock(&dir, &keys).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
}

#[test]
fn lock_delivers_a_committed_ticket_before_acknowledging() {
    use std::sync::mpsc::channel;

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));

    let (ticket_ready, ticket_waiting) = channel();
    let (resume_ticket, ticket_resume) = channel();
    let mut replies = 0;
    let (mut writer, writer_worker) = observed_client(&server, move |event| {
        if event == "before_delivery" {
            replies += 1;
            if replies == 2 {
                ticket_ready.send(()).unwrap();
                ticket_resume.recv_timeout(WAIT).unwrap();
            }
        }
    });
    let sid = open_session(&mut writer, root.path());
    send(
        &mut writer,
        &json!({"id":"begin","v":1,"session":sid,"method":"mutation.begin","params":{"method":"memory.save"}}),
    );
    ticket_waiting.recv_timeout(WAIT).unwrap();
    let (lock_ready, lock_waiting) = channel();
    let (mut admin, admin_worker) = observed_client(&server, move |event| {
        if event == "queued" {
            lock_ready.send(()).unwrap();
        }
    });
    send(
        &mut admin,
        &json!({"id":"lock","v":1,"method":"admin.lock","params":{}}),
    );
    lock_waiting.recv_timeout(WAIT).unwrap();
    resume_ticket.send(()).unwrap();
    let issued = receive(&mut writer);
    assert_eq!(issued["id"], "begin");
    assert_eq!(issued["ok"], true);
    assert_eq!(receive(&mut admin)["result"], json!({"locked":true}));
    for (client, worker) in [(writer, writer_worker), (admin, admin_worker)] {
        drop(client);
        worker.join().unwrap();
    }

    let tuple = &issued["result"];
    let ticket = pm_store::Ticket {
        id: tuple["mutation_id"].as_str().unwrap().parse().unwrap(),
        generation: tuple["generation"].as_u64().unwrap(),
        expires_at: tuple["expires_at"].as_str().unwrap().to_owned(),
    };
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 0);
    vault
        .save_local(&project, &ticket, "synthetic after lock")
        .unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
}

#[test]
fn lock_rolls_back_a_save_that_has_not_committed() {
    use std::sync::mpsc::channel;

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));

    let (save_ready, save_waiting) = channel();
    let (resume_save, save_resume) = channel();
    let (mut writer, writer_worker) = observed_client(&server, move |event| {
        if event == "before_commit" {
            save_ready.send(()).unwrap();
            save_resume.recv_timeout(WAIT).unwrap();
        }
    });
    let sid = open_session(&mut writer, root.path());
    let text = "synthetic interrupted save";
    send(
        &mut writer,
        &json!({"id":"save","v":1,"session":sid,"method":"memory.save",
        "mutation_id":ticket.id.to_string(),"generation":ticket.generation,"expires_at":ticket.expires_at,"params":{"text":text}}),
    );
    save_waiting.recv_timeout(WAIT).unwrap();

    let (lock_ready, lock_waiting) = channel();
    let (mut admin, admin_worker) = observed_client(&server, move |event| {
        if event == "queued" {
            lock_ready.send(()).unwrap();
        }
    });
    send(
        &mut admin,
        &json!({"id":"lock","v":1,"method":"admin.lock","params":{}}),
    );
    lock_waiting.recv_timeout(WAIT).unwrap();
    resume_save.send(()).unwrap();
    assert_eq!(receive(&mut writer), crate::failure("save", "locked"));
    assert_eq!(receive(&mut admin)["result"], json!({"locked":true}));
    for (client, worker) in [(writer, writer_worker), (admin, admin_worker)] {
        drop(client);
        worker.join().unwrap();
    }

    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 0);
    let receipt = vault.save_local(&project, &ticket, text).unwrap();
    assert_eq!(vault.fact_count(&project).unwrap(), 1);
    assert_eq!(
        vault
            .next_revision(&project, receipt.fact_id, 0)
            .unwrap()
            .unwrap()
            .sequence,
        1
    );
}

#[test]
fn lock_close_error_leaves_the_daemon_disabled() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    vault.register(root.path(), true).unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    state.close_vault = |vault| {
        vault.lock().unwrap();
        Err(StoreError::Locked)
    };
    let server = Arc::new(crate::Server::new(state));
    let (mut user, user_worker) = observed_client(&server, |_| {});
    let (mut admin, admin_worker) = observed_client(&server, |_| {});

    let sid = open_session(&mut user, root.path());
    assert_eq!(
        exchange(&mut user, "memory.status", json!({}), Some(&sid))["ok"],
        true
    );
    assert_eq!(
        exchange(&mut admin, "admin.lock", json!({}), None)["error"]["code"],
        "locked"
    );
    assert_eq!(
        exchange(&mut admin, "memory.health", json!({}), None)["result"]["locked"],
        true
    );
    assert_eq!(
        exchange(&mut user, "memory.status", json!({}), Some(&sid))["error"]["code"],
        "locked"
    );
    assert_eq!(
        exchange(
            &mut admin,
            "session.open",
            json!({"root":root.path(),"role":"local"}),
            None
        )["error"]["code"],
        "locked"
    );
    // Reopen with the disposable provider to distinguish cleared sessions
    // from sessions that were only masked while the vault was unavailable.
    server.state.lock().unwrap().vault = Some(Vault::unlock(&dir, &keys).unwrap());
    assert_eq!(
        exchange(&mut user, "memory.status", json!({}), Some(&sid))["error"]["code"],
        "forbidden"
    );
    let fresh = open_session(&mut admin, root.path());
    assert_eq!(
        exchange(&mut admin, "memory.status", json!({}), Some(&fresh))["ok"],
        true
    );
    for (client, worker) in [(user, user_worker), (admin, admin_worker)] {
        drop(client);
        worker.join().unwrap();
    }
}

#[test]
fn queued_adapter_save_cannot_commit_after_a_scoped_revocation() {
    use pm_core::{Host, Id, Permission};
    use std::sync::mpsc::channel;

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let host = Host::ClaudeCode;
    vault
        .set_grant(&project, host, Permission::Save, true, true)
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));

    let (save_ready, save_waiting) = channel();
    let (mut adapter, adapter_worker) = observed_client(&server, move |event| {
        if event == "queued" {
            save_ready.send(()).unwrap();
        }
    });
    let sid = open_session(&mut adapter, root.path());
    bind_adapter_fixture(&server, &sid, host);
    let issued = exchange(
        &mut adapter,
        "mutation.begin",
        json!({"method":"memory.save"}),
        Some(&sid),
    );
    assert_eq!(issued["ok"], true);
    let ticket = &issued["result"];
    for (method, params) in [
        ("memory.status", json!({})),
        ("memory.history", json!({"fact_id":Id::new().to_string()})),
    ] {
        assert_eq!(
            exchange(&mut adapter, method, params, Some(&sid))["error"]["code"],
            "forbidden"
        );
    }
    for _ in 0..4 {
        save_waiting.recv_timeout(WAIT).unwrap();
    }

    let (health_ready, health_waiting) = channel();
    let (resume_health, health_resume) = channel();
    let (mut active, active_worker) = observed_client(&server, move |event| {
        if event == "before_delivery" {
            health_ready.send(()).unwrap();
            health_resume.recv_timeout(WAIT).unwrap();
        }
    });
    send(
        &mut active,
        &json!({"id":"health","v":1,"method":"memory.health","params":{}}),
    );
    health_waiting.recv_timeout(WAIT).unwrap();
    let mut save = json!({"id":"save","v":1,"session":sid,"method":"memory.save",
        "mutation_id":ticket["mutation_id"],"generation":ticket["generation"],
        "expires_at":ticket["expires_at"],"params":{"text":"synthetic revoked save"}});
    send(&mut adapter, &save);
    save_waiting.recv_timeout(WAIT).unwrap();
    let change_grant = |granted| {
        server
            .state
            .lock()
            .unwrap()
            .vault
            .as_mut()
            .unwrap()
            .set_grant(&project, host, Permission::Save, granted, true)
            .unwrap();
    };
    change_grant(false);
    resume_health.send(()).unwrap();
    assert_eq!(receive(&mut active)["ok"], true);
    assert_eq!(receive(&mut adapter), crate::failure("save", "forbidden"));

    change_grant(true);
    save["id"] = json!("retry");
    send(&mut adapter, &save);
    assert_eq!(
        receive(&mut adapter),
        crate::failure("retry", "expired_mutation")
    );
    for (client, worker) in [(adapter, adapter_worker), (active, active_worker)] {
        drop(client);
        worker.join().unwrap();
    }
    let state = server.state.lock().unwrap();
    assert_eq!(
        state.vault.as_ref().unwrap().fact_count(&project).unwrap(),
        0
    );
}

fn bind_adapter_fixture(server: &crate::Server, sid: &str, host: pm_core::Host) {
    // Install a trusted fixture identity without adding public enrollment.
    server
        .state
        .lock()
        .unwrap()
        .sessions
        .get_mut(&sid.parse::<pm_core::Id>().unwrap())
        .unwrap()
        .principal = pm_core::Principal::Adapter {
        host,
        adapter_id: pm_core::Id::new(),
    };
}

#[test]
fn correction_preserves_fact_identity_and_replays_only_the_bound_request() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let foreign = vault.register(other.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let original = vault
        .save_local(&project, &ticket, "synthetic original")
        .unwrap();
    let ticket = vault.begin_local_save(&foreign).unwrap();
    let foreign = vault
        .save_local(&foreign, &ticket, "synthetic foreign")
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let (mut client, worker) = observed_client(&server, |_| {});
    let sid = open_session(&mut client, root.path());
    let issued = exchange(
        &mut client,
        "mutation.begin",
        json!({"method":"memory.correct"}),
        Some(&sid),
    );
    assert_eq!(issued["ok"], true);
    let ticket = &issued["result"];
    let effective = "2099-01-02T00:00:00.000000Z";
    let text = "synthetic correction";
    let mut mutate =
        |method: &str, params: Value| scoped_mutation(&mut client, &sid, ticket, method, &params);
    let correction = |fact: pm_core::Id, text: &str, effective_at: &str| json!({"fact_id":fact.to_string(),"text":text,"effective_at":effective_at});
    assert_eq!(
        mutate("memory.save", json!({"text":text}))["error"]["code"],
        "expired_mutation"
    );
    for invalid in ["2099-01-02", "2016-12-31T23:59:60.000000Z"] {
        assert_eq!(
            mutate(
                "memory.correct",
                correction(original.fact_id, text, invalid)
            )["error"]["code"],
            "invalid"
        );
    }
    for id in [foreign.fact_id, pm_core::Id::new()] {
        assert_eq!(
            mutate("memory.correct", correction(id, text, effective))["error"]["code"],
            "not_found"
        );
    }
    let args = correction(original.fact_id, text, effective);
    let corrected = mutate("memory.correct", args.clone());
    assert_eq!(corrected["ok"], true);
    let receipt = &corrected["result"];
    assert_eq!(receipt["fact_id"], original.fact_id.to_string());
    assert_ne!(receipt["revision_id"], original.revision_id.to_string());
    assert_eq!(receipt["pinned"], false);
    assert_eq!(&mutate("memory.correct", args)["result"], receipt);
    assert_eq!(
        &mutate(
            "memory.correct",
            correction(original.fact_id, text, "2099-01-02T00:00:00.000000+00:00")
        )["result"],
        receipt
    );
    assert_eq!(
        mutate(
            "memory.correct",
            correction(original.fact_id, "synthetic altered", effective)
        )["error"]["code"],
        "conflict"
    );
    let params = json!({"fact_id":original.fact_id.to_string()});
    let history = exchange(&mut client, "memory.history", params, Some(&sid));
    let revisions = history["result"]["revisions"].as_array().unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(
        revisions[0]["revision_id"],
        original.revision_id.to_string()
    );
    assert_eq!(
        revisions[1]["prior_revision_id"],
        original.revision_id.to_string()
    );
    assert_eq!(revisions[1]["revision_id"], receipt["revision_id"]);
    assert_eq!(revisions[1]["recorded_at"], receipt["recorded_at"]);
    assert_eq!(revisions[1]["effective_at"], effective);
    assert!(revisions[1]["text"].eq(text));
    assert_eq!(revisions[1]["source"], "local");
    assert_eq!(revisions[1]["sequence"], 2);
    drop(client);
    worker.join().unwrap();
}

fn scoped_mutation(
    client: &mut BufReader<UnixStream>,
    sid: &str,
    ticket: &Value,
    method: &str,
    params: &Value,
) -> Value {
    let id = pm_core::Id::new().to_string();
    send(
        client,
        &json!({
            "v":1,"id":id,"session":sid,"method":method,"params":params,
            "mutation_id":ticket["mutation_id"],"expires_at":ticket["expires_at"],"generation":ticket["generation"]
        }),
    );
    let reply = receive(client);
    assert_eq!(reply["id"], id);
    reply
}

#[test]
fn correction_requires_an_unlocked_local_session() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let server = Arc::new(crate::Server::new(State::new(&dir)));
    let (mut client, worker) = observed_client(&server, |_| {});
    assert_eq!(
        exchange(&mut client, "memory.correct", json!({}), None)["error"]["code"],
        "locked"
    );
    let root = tempfile::tempdir().unwrap();
    let host = pm_core::Host::ClaudeCode;
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    vault
        .set_grant(&project, host, pm_core::Permission::Save, true, true)
        .unwrap();
    server.state.lock().unwrap().vault = Some(vault);
    assert_eq!(
        exchange(&mut client, "memory.correct", json!({}), None)["error"]["code"],
        "forbidden"
    );
    let sid = open_session(&mut client, root.path());
    let ticket = exchange(
        &mut client,
        "mutation.begin",
        json!({"method":"memory.correct"}),
        Some(&sid),
    );
    assert_eq!(ticket["ok"], true);
    bind_adapter_fixture(&server, &sid, host);
    assert_eq!(
        exchange(
            &mut client,
            "mutation.begin",
            json!({"method":"memory.correct"}),
            Some(&sid)
        )["error"]["code"],
        "forbidden"
    );
    assert_eq!(
        scoped_mutation(
            &mut client,
            &sid,
            &ticket["result"],
            "memory.correct",
            &json!({"fact_id":pm_core::Id::new().to_string(),"text":"synthetic denied edit",
            "effective_at":"2027-01-02T00:00:00.000000Z"})
        )["error"]["code"],
        "forbidden"
    );
    drop(client);
    worker.join().unwrap();
}

#[test]
fn pin_confirms_only_the_current_revision_and_a_correction_clears_it() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let original = vault
        .save_local(&project, &ticket, "synthetic pinned fact")
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let (mut client, worker) = observed_client(&server, |_| {});
    let sid = open_session(&mut client, root.path());
    let issue = |client: &mut BufReader<UnixStream>, method| {
        let reply = exchange(
            client,
            "mutation.begin",
            json!({"method":method}),
            Some(&sid),
        );
        assert_eq!(reply["ok"], true);
        reply["result"].clone()
    };
    let pins = |client: &mut BufReader<UnixStream>| {
        let reply = exchange(client, "memory.pins", json!({}), Some(&sid));
        assert_eq!(reply["ok"], true);
        reply["result"]["facts"].as_array().unwrap().clone()
    };
    let fact = original.fact_id.to_string();
    let revision = original.revision_id.to_string();
    let ticket = issue(&mut client, "memory.pin");
    let unknown =
        json!({"fact_id":fact,"revision_id":pm_core::Id::new().to_string(),"enabled":true});
    assert_eq!(
        scoped_mutation(&mut client, &sid, &ticket, "memory.pin", &unknown)["error"]["code"],
        "not_found"
    );
    let pin = json!({"fact_id":fact,"revision_id":revision,"enabled":true});
    let receipt = scoped_mutation(&mut client, &sid, &ticket, "memory.pin", &pin);
    assert_eq!(receipt["result"], pin);
    assert_eq!(
        scoped_mutation(&mut client, &sid, &ticket, "memory.pin", &pin)["result"],
        pin
    );
    let rows = pins(&mut client);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["fact_id"], fact);
    assert_eq!(rows[0]["revision_id"], revision);
    assert!(rows[0]["text"].eq("synthetic pinned fact"));

    let ticket = issue(&mut client, "memory.correct");
    let future = scoped_mutation(
        &mut client,
        &sid,
        &ticket,
        "memory.correct",
        &json!({"fact_id":fact,"text":"synthetic future","effective_at":"2099-01-02T00:00:00.000000Z"}),
    );
    assert_eq!(future["ok"], true);
    assert_eq!(pins(&mut client).len(), 0);
    let ticket = issue(&mut client, "memory.pin");
    let not_current =
        json!({"fact_id":fact,"revision_id":future["result"]["revision_id"],"enabled":true});
    assert_eq!(
        scoped_mutation(&mut client, &sid, &ticket, "memory.pin", &not_current)["error"]["code"],
        "invalid"
    );
    assert_eq!(
        scoped_mutation(&mut client, &sid, &ticket, "memory.pin", &pin)["result"],
        pin
    );
    let ticket = issue(&mut client, "memory.pin");
    let disable = json!({"fact_id":fact,"revision_id":revision,"enabled":false});
    assert_eq!(
        scoped_mutation(&mut client, &sid, &ticket, "memory.pin", &disable)["result"],
        disable
    );
    assert_eq!(pins(&mut client).len(), 0);
    drop(client);
    worker.join().unwrap();
}

#[test]
fn scheduled_pin_expires_while_waiting_for_delivery() {
    use pm_core::{Principal::Local, WriteMethod};
    use pm_store::{PinChange, RevisionWrite};
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let keys = Keys::default();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let save = vault.begin_local_save(&project).unwrap();
    let saved = vault
        .save_local(&project, &save, "synthetic initial")
        .unwrap();
    let correction = vault
        .begin_write_checked(&project, Local, WriteMethod::Correct, || Ok(()))
        .unwrap();
    let deadline = (OffsetDateTime::now_utc() + time::Duration::seconds(1))
        .replace_microsecond(123_456)
        .unwrap()
        + time::Duration::milliseconds(500);
    let effective = deadline.format(&Rfc3339).unwrap();
    vault
        .write_revision_checked(
            &project,
            Local,
            &correction,
            RevisionWrite::Correct {
                fact_id: saved.fact_id,
                text: "synthetic scheduled",
                effective_at: &effective,
            },
            || Ok(()),
        )
        .unwrap();
    let approval = vault
        .begin_write_checked(&project, Local, WriteMethod::Pin, || Ok(()))
        .unwrap();
    vault
        .set_pin_checked(
            &project,
            Local,
            &approval,
            &PinChange {
                fact_id: saved.fact_id,
                revision_id: saved.revision_id,
                enabled: true,
            },
            || Ok(()),
        )
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let mut deliveries = 0;
    let (mut client, worker) = observed_client(&server, move |event| {
        if event == "before_delivery" {
            deliveries += 1;
            if deliveries == 3 {
                let remaining = deadline - OffsetDateTime::now_utc();
                assert!(remaining.is_positive());
                std::thread::sleep(remaining.unsigned_abs());
            }
        }
    });
    let sid = open_session(&mut client, root.path());
    for expected in [1, 0] {
        let reply = exchange(&mut client, "memory.pins", json!({}), Some(&sid));
        assert_eq!(reply["result"]["facts"].as_array().unwrap().len(), expected);
    }
    drop(client);
    worker.join().unwrap();
}

#[test]
fn lexical_results_rank_only_current_project_revisions() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let keys = Keys::default();
    let root = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let other = vault.register(foreign.path(), true).unwrap();
    let mut save = |scope, text: &str| {
        let ticket = vault.begin_local_save(scope).unwrap();
        vault.save_local(scope, &ticket, text).unwrap()
    };
    let saved = save(&project, "synthetic otter habitat");
    let obsolete = save(&project, "otter otter otter vanished");
    save(&other, "otter otter foreign");
    for (fact_id, text, effective_at) in [
        (
            obsolete.fact_id,
            "synthetic replacement",
            "2000-01-01T00:00:00.000000Z",
        ),
        (
            saved.fact_id,
            "otter scheduled",
            "2099-01-01T00:00:00.000000Z",
        ),
    ] {
        let ticket = vault
            .begin_write_checked(
                &project,
                pm_core::Principal::Local,
                pm_core::WriteMethod::Correct,
                || Ok(()),
            )
            .unwrap();
        vault
            .write_revision_checked(
                &project,
                pm_core::Principal::Local,
                &ticket,
                pm_store::RevisionWrite::Correct {
                    fact_id,
                    text,
                    effective_at,
                },
                || Ok(()),
            )
            .unwrap();
    }
    vault.lock().unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(Vault::unlock(&dir, &keys).unwrap());
    let server = Arc::new(crate::Server::new(state));
    let (mut client, worker) = observed_client(&server, |_| {});
    let sid = open_session(&mut client, root.path());
    for method in ["memory.search", "memory.recall"] {
        let mut query = |params| exchange(&mut client, method, params, Some(&sid));
        let reply = query(json!({"query":"OTTER","k":1}));
        assert_eq!(reply["ok"], true);
        let rows = reply["result"]["facts"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["fact_id"], saved.fact_id.to_string());
        assert_eq!(rows[0]["revision_id"], saved.revision_id.to_string());
        assert_eq!(rows[0]["source"], "local");
        assert!(rows[0]["text"].eq("synthetic otter habitat"));
        assert!(rows[0]["score"].as_f64().unwrap() > 0.0);
        for term in ["vanished", "scheduled", "foreign", "unrelated", "\"* OR ("] {
            assert_eq!(
                query(json!({"query":term}))["result"]["facts"]
                    .as_array()
                    .unwrap()
                    .len(),
                0
            );
        }
        for params in [
            json!({"query":"otter","k":0}),
            json!({"query":"otter","k":21}),
            json!({"query":"otter","project":"foreign"}),
            json!({"query":""}),
        ] {
            assert_eq!(query(params)["error"]["code"], "invalid");
        }
    }
    drop(client);
    worker.join().unwrap();
}

#[test]
fn lock_rolls_back_pending_lexical_index() {
    use std::sync::mpsc::channel;

    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let keys = Keys::default();
    let dir = fixture.path().canonicalize().unwrap();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    vault
        .save_local(&project, &ticket, "synthetic interrupted index")
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));

    let (index_ready, index_waiting) = channel();
    let (resume_index, index_resume) = channel();
    let (mut writer, writer_worker) = observed_client(&server, move |event| {
        if event == "before_commit" {
            index_ready.send(()).unwrap();
            index_resume.recv_timeout(WAIT).unwrap();
        }
    });
    let sid = open_session(&mut writer, root.path());
    send(
        &mut writer,
        &json!({"id":"search","v":1,"session":sid,"method":"memory.search","params":{"query":"synthetic"}}),
    );
    index_waiting.recv_timeout(WAIT).unwrap();

    let (lock_ready, lock_waiting) = channel();
    let (mut admin, admin_worker) = observed_client(&server, move |event| {
        if event == "queued" {
            lock_ready.send(()).unwrap();
        }
    });
    send(
        &mut admin,
        &json!({"id":"lock","v":1,"method":"admin.lock","params":{}}),
    );
    lock_waiting.recv_timeout(WAIT).unwrap();
    resume_index.send(()).unwrap();
    assert_eq!(receive(&mut writer), crate::failure("search", "locked"));
    assert_eq!(receive(&mut admin)["result"], json!({"locked":true}));
    for (client, worker) in [(writer, writer_worker), (admin, admin_worker)] {
        drop(client);
        worker.join().unwrap();
    }

    let db = rusqlite::Connection::open(dir.join("memory.db")).unwrap();
    db.key(None::<&str>, keys.load().unwrap().as_ref(), false)
        .unwrap();
    let indexes: u32 = db
        .query_one(
            "SELECT count(*) FROM sqlite_schema WHERE name GLOB 'lexical_*'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexes, 0);
    db.close().unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    assert_eq!(
        vault
            .search_checked(&project, "synthetic", 1, || Ok(()))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn adapter_recall_rechecks_permission_before_releasing_ranked_content() {
    use pm_core::{Host, Permission};
    use std::sync::mpsc::channel;
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let keys = Keys::default();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let ticket = vault.begin_local_save(&project).unwrap();
    let saved = vault
        .save_local(&project, &ticket, "synthetic orchid")
        .unwrap();
    let host = Host::ClaudeCode;
    vault
        .set_grant(&project, host, Permission::Save, true, true)
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let grant = |enabled| {
        server
            .state
            .lock()
            .unwrap()
            .vault
            .as_mut()
            .unwrap()
            .set_grant(&project, host, Permission::Recall, enabled, true)
            .unwrap();
    };
    let (pause, armed) = channel();
    let (ready, waiting) = channel();
    let (resume, release) = channel();
    let (mut client, worker) = observed_client(&server, move |event| {
        if event == "before_delivery" && armed.try_recv().is_ok() {
            ready.send(()).unwrap();
            release.recv_timeout(WAIT).unwrap();
        }
    });
    let sid = open_session(&mut client, root.path());
    bind_adapter_fixture(&server, &sid, host);
    let params = json!({"query":"orchid"});
    for method in ["memory.search", "memory.recall"] {
        let denied = exchange(&mut client, method, params.clone(), Some(&sid));
        assert_eq!(denied["error"]["code"], "forbidden");
        assert!(denied.get("result").is_none());
        grant(true);
        let allowed = exchange(&mut client, method, params.clone(), Some(&sid));
        assert_eq!(
            allowed["result"]["facts"][0]["revision_id"],
            saved.revision_id.to_string()
        );
        pause.send(()).unwrap();
        send(
            &mut client,
            &json!({"v":1,"id":"pending","method":method,"params":params,"session":sid}),
        );
        waiting.recv_timeout(WAIT).unwrap();
        grant(false);
        resume.send(()).unwrap();
        let response = receive(&mut client);
        assert!(response.eq(&crate::failure("pending", "forbidden")));
    }
    drop(client);
    worker.join().unwrap();
}

#[test]
fn forget_removes_history_approval_and_matches_and_blocks_old_receipts() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let keys = Keys::default();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    vault.register(root.path(), true).unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let (mut client, worker) = observed_client(&server, |_| {});
    let sid = open_session(&mut client, root.path());
    let issue = |client: &mut BufReader<UnixStream>, method: &str| {
        let reply = exchange(
            client,
            "mutation.begin",
            json!({"method":method}),
            Some(&sid),
        );
        assert_eq!(reply["ok"], true);
        reply["result"].clone()
    };
    let save = issue(&mut client, "memory.save");
    let initial = json!({"text":"synthetic orchid"});
    let saved = scoped_mutation(&mut client, &sid, &save, "memory.save", &initial);
    let fact = &saved["result"]["fact_id"];
    let update = issue(&mut client, "memory.correct");
    let edit = json!({"fact_id":fact,"text":"synthetic violet","effective_at":"2001-01-01T00:00:00.000000Z"});
    let changed = scoped_mutation(&mut client, &sid, &update, "memory.correct", &edit);
    let pin = issue(&mut client, "memory.pin");
    let approval =
        json!({"fact_id":fact,"revision_id":changed["result"]["revision_id"],"enabled":true});
    assert_eq!(
        scoped_mutation(&mut client, &sid, &pin, "memory.pin", &approval)["ok"],
        true
    );
    let count = |client: &mut BufReader<UnixStream>, method: &str, params| {
        exchange(client, method, params, Some(&sid))["result"]["facts"]
            .as_array()
            .unwrap()
            .len()
    };
    let query = json!({"query":"violet"});
    assert_eq!(count(&mut client, "memory.search", query.clone()), 1);
    assert_eq!(count(&mut client, "memory.pins", json!({})), 1);
    let forget = issue(&mut client, "memory.forget");
    let target = json!({"fact_id":fact});
    for _ in 0..2 {
        assert_eq!(
            scoped_mutation(&mut client, &sid, &forget, "memory.forget", &target)["result"],
            json!({"forgotten":true})
        );
    }
    let other = json!({"fact_id":pm_core::Id::new().to_string()});
    assert_eq!(
        scoped_mutation(&mut client, &sid, &forget, "memory.forget", &other)["error"]["code"],
        "conflict"
    );
    for (method, ticket, params) in [
        ("memory.save", save, initial),
        ("memory.correct", update, edit),
        ("memory.pin", pin, approval),
    ] {
        assert_eq!(
            scoped_mutation(&mut client, &sid, &ticket, method, &params)["error"]["code"],
            "expired_mutation"
        );
    }
    assert_eq!(
        exchange(&mut client, "memory.history", target, Some(&sid))["error"]["code"],
        "not_found"
    );
    assert_eq!(count(&mut client, "memory.pins", json!({})), 0);
    assert_eq!(count(&mut client, "memory.recall", query), 0);
    drop(client);
    worker.join().unwrap();
}

#[test]
fn purge_requires_local_confirmation_and_invalidates_all_old_project_sessions() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let keys = Keys::default();
    let root = tempfile::tempdir().unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let project = vault.register(root.path(), true).unwrap();
    let save = vault.begin_local_save(&project).unwrap();
    vault
        .save_local(&project, &save, "synthetic purge")
        .unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let (mut owner, owner_worker) = observed_client(&server, |_| {});
    let (mut reader, reader_worker) = observed_client(&server, |_| {});
    let sid = open_session(&mut owner, root.path());
    let old = open_session(&mut reader, root.path());
    let method = "memory.purge";
    let issue = exchange(
        &mut owner,
        "mutation.begin",
        json!({"method":method}),
        Some(&sid),
    );
    assert_eq!(issue["ok"], true);
    let ticket = &issue["result"];
    for bad in [
        json!({}),
        json!({"confirmed":false}),
        json!({"confirmed":true,"root":"override"}),
    ] {
        assert_eq!(
            scoped_mutation(&mut owner, &sid, ticket, method, &bad)["error"]["code"],
            "invalid"
        );
    }
    assert_eq!(
        exchange(&mut reader, "memory.status", json!({}), Some(&old))["result"]["fact_count"],
        1
    );
    let confirm = json!({"confirmed":true});
    let reply = scoped_mutation(&mut owner, &sid, ticket, method, &confirm);
    assert_eq!(reply["result"], json!({"purged":true,"generation":2}));
    for (client, id) in [(&mut owner, &sid), (&mut reader, &old)] {
        assert_eq!(
            exchange(client, "memory.status", json!({}), Some(id))["error"]["code"],
            "forbidden"
        );
    }
    let (mut fresh, fresh_worker) = observed_client(&server, |_| {});
    let new = open_session(&mut fresh, root.path());
    let status = exchange(&mut fresh, "memory.status", json!({}), Some(&new));
    assert_eq!(status["result"]["generation"], 2);
    assert_eq!(status["result"]["fact_count"], 0);
    assert_eq!(
        scoped_mutation(&mut fresh, &new, ticket, method, &confirm)["error"]["code"],
        "stale_generation"
    );
    let mut altered = ticket.clone();
    altered["generation"] = json!(2);
    assert_eq!(
        scoped_mutation(&mut fresh, &new, &altered, method, &confirm)["error"]["code"],
        "expired_mutation"
    );
    bind_adapter_fixture(&server, &new, pm_core::Host::ClaudeCode);
    assert_eq!(
        exchange(
            &mut fresh,
            "mutation.begin",
            json!({"method":method}),
            Some(&new)
        )["error"]["code"],
        "forbidden"
    );
    for (client, worker) in [
        (owner, owner_worker),
        (reader, reader_worker),
        (fresh, fresh_worker),
    ] {
        drop(client);
        worker.join().unwrap();
    }
}

#[test]
fn local_recovery_distinguishes_new_nested_registration_at_the_same_directory() {
    let fixture = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let dir = fixture.path().canonicalize().unwrap();
    let keys = Keys::default();
    let root = tempfile::tempdir().unwrap();
    let nested = tempfile::tempdir_in(root.path()).unwrap();
    Vault::initialize(&dir, &keys, true).unwrap();
    let mut vault = Vault::unlock(&dir, &keys).unwrap();
    let parent = vault.register(root.path(), true).unwrap();
    let mut state = State::new(&dir);
    state.vault = Some(vault);
    let server = Arc::new(crate::Server::new(state));
    let identity = || {
        let (mut client, worker) = observed_client(&server, |_| {});
        for invalid in [
            json!({"root":nested.path(),"role":"local","include_project_id":"true"}),
            json!({"root":nested.path(),"role":"local","project_id":parent.id.to_string()}),
            json!({"root":nested.path(),"role":"adapter","include_project_id":true}),
        ] {
            let denied = exchange(&mut client, "session.open", invalid, None);
            assert_eq!(denied["ok"], false);
            assert!(denied.get("result").is_none());
        }
        let reply = exchange(
            &mut client,
            "session.open",
            json!({"root":nested.path(),"role":"local","include_project_id":true}),
            None,
        );
        drop(client);
        worker.join().unwrap();
        assert_eq!(reply["ok"], true);
        reply["result"].clone()
    };
    let before = identity();
    assert_eq!(before["project_id"], parent.id.to_string());
    assert_eq!(before["generation"], 1);
    let child = {
        let mut state = server.state.lock().unwrap();
        let vault = state.vault.as_mut().unwrap();
        let child = vault.register(nested.path(), true).unwrap();
        let ticket = vault
            .begin_write_checked(
                &child,
                pm_core::Principal::Local,
                pm_core::WriteMethod::Purge,
                || Ok(()),
            )
            .unwrap();
        vault
            .purge_checked(&child, pm_core::Principal::Local, &ticket, true, || Ok(()))
            .unwrap();
        child
    };
    let after = identity();
    assert_eq!(after["generation"], 2);
    assert_eq!(after["project_id"], child.id.to_string());
    assert_ne!(before["project_id"], after["project_id"]);
}
