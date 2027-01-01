use super::{DatabaseKey, KeyProvider, State, StoreError, Vault};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
        let state = Arc::new(Mutex::new(state));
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
