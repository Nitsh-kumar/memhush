use serde_json::{Value, json};
use std::fs::{self, DirBuilder, Permissions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const FACT: &str = "00000000-0000-4000-8000-000000000001";
const REVISION: &str = "00000000-0000-4000-8000-000000000002";
const MUTATION: &str = "00000000-0000-4000-8000-000000000003";
const EFFECTIVE: &str = "2026-12-30T01:02:03.000004Z";
const RECORDED: &str = "2027-01-02T04:05:06.000007Z";
const EXPIRES: &str = "2027-01-03T04:05:06.000007Z";
const TEXT: &str = "synthetic private correction 🐦\n";
const WAIT: Duration = Duration::from_secs(5);

struct SocketFixture {
    root: PathBuf,
    listener: UnixListener,
}

impl SocketFixture {
    fn new() -> Self {
        let root = Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("mh-{}", pm_core::Id::new()));
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let socket = root.join("fixture.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { root, listener }
    }

    fn run(
        &self,
        args: &[&str],
        input: &str,
        exchange: impl FnOnce(&mut BufReader<UnixStream>),
    ) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_memhush"))
            .args(args)
            .env("MEMHUSH_SOCKET", self.root.join("fixture.sock"))
            .current_dir(&self.root)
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
        let deadline = Instant::now() + WAIT;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    let mut client = BufReader::new(stream);
                    let session = receive(&mut client, "session.open");
                    assert_eq!(session["params"], json!({"root":self.root,"role":"local"}));
                    respond(
                        &mut client,
                        &session,
                        &json!({"session":"local-fixture","generation":7}),
                    );
                    exchange(&mut client);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if child.try_wait().unwrap().is_some() {
                        return child.wait_with_output().unwrap();
                    }
                    if Instant::now() >= deadline {
                        child.kill().unwrap();
                        child.wait().unwrap();
                        panic!("CLI did not connect to the synthetic socket");
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accepting synthetic socket connection failed: {error}"),
            }
        }
        child.wait_with_output().unwrap()
    }
}

impl Drop for SocketFixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn receive(client: &mut BufReader<UnixStream>, method: &str) -> Value {
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    let request: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["v"], 1);
    assert_eq!(request["method"], method);
    if method != "session.open" {
        assert_eq!(request["session"], "local-fixture");
    }
    request
}

fn respond(client: &mut BufReader<UnixStream>, request: &Value, result: &Value) {
    let reply = json!({"v":1,"id":request["id"],"ok":true,"result":result});
    writeln!(client.get_mut(), "{reply}").unwrap();
}

fn begin_correction(client: &mut BufReader<UnixStream>) {
    let begin = receive(client, "mutation.begin");
    assert_eq!(begin["params"], json!({"method":"memory.correct"}));
    respond(
        client,
        &begin,
        &json!({"mutation_id":MUTATION,"generation":7,"expires_at":EXPIRES}),
    );
}

fn receive_correction(client: &mut BufReader<UnixStream>, text: &str) -> Value {
    let correction = receive(client, "memory.correct");
    assert_eq!(
        correction["params"],
        json!({"fact_id":FACT,"text":text,"effective_at":EFFECTIVE})
    );
    assert_eq!(correction["mutation_id"], MUTATION);
    assert_eq!(correction["generation"], 7);
    assert_eq!(correction["expires_at"], EXPIRES);
    correction
}

fn correction_receipt() -> Value {
    json!({"fact_id":FACT,"revision_id":REVISION,"recorded_at":RECORDED,"pinned":false})
}

fn assert_result(output: &Output, result: &Value) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stderr.len(), 0);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        *result
    );
}

#[test]
fn correct_uses_a_local_ticket_and_preserves_explicit_stdin() {
    let socket = SocketFixture::new();
    let receipt = correction_receipt();
    let output = socket.run(
        &["correct", FACT, "--effective-at", EFFECTIVE],
        TEXT,
        |client| {
            begin_correction(client);
            let correction = receive_correction(client, TEXT);
            respond(client, &correction, &receipt);
        },
    );
    assert_result(&output, &receipt);
}

#[test]
fn correct_reuses_the_original_ticket_after_an_unconfirmed_reply() {
    let socket = SocketFixture::new();
    let args = ["correct", FACT, "--effective-at", EFFECTIVE];
    let unconfirmed = socket.run(&args, TEXT, |client| {
        begin_correction(client);
        receive_correction(client, TEXT);
    });
    assert_eq!(unconfirmed.status.code(), Some(1));
    assert_eq!(unconfirmed.stdout.len(), 0);
    let diagnostics = String::from_utf8(unconfirmed.stderr).unwrap();
    let ticket = format!("7:{MUTATION}:{EXPIRES}");
    assert!(diagnostics.contains(&format!(
        "memhush correct FACT_ID --effective-at UTC --ticket {ticket}"
    )));
    assert!(diagnostics.contains("Request unconfirmed"));
    assert!(!diagnostics.contains(TEXT.trim()));
    assert!(!diagnostics.contains(FACT));
    assert!(!diagnostics.contains(EFFECTIVE));

    let mut retry_args = args.to_vec();
    retry_args.extend(["--ticket", ticket.as_str()]);
    let receipt = correction_receipt();
    let replayed = socket.run(&retry_args, TEXT, |client| {
        let correction = receive_correction(client, TEXT);
        respond(client, &correction, &receipt);
    });
    assert_result(&replayed, &receipt);

    let changed = "synthetic private changed input";
    let denied = socket.run(&retry_args, changed, |client| {
        let correction = receive_correction(client, changed);
        reject(client, &correction, "conflict");
    });
    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(denied.stdout.len(), 0);
    assert_eq!(denied.stderr, b"Request denied (conflict).\n");
}

fn reject(client: &mut BufReader<UnixStream>, request: &Value, code: &str) {
    let reply = json!({"v":1,"id":request["id"],"ok":false,"error":{"code":code}});
    writeln!(client.get_mut(), "{reply}").unwrap();
}

#[test]
fn history_prints_one_page_and_preserves_the_continuation_cursor() {
    let socket = SocketFixture::new();
    let first_revision = json!({
        "revision_id":REVISION,"prior_revision_id":null,"sequence":42,"source":"local",
        "text":"synthetic initial value","effective_at":EFFECTIVE,"recorded_at":RECORDED
    });
    let later_revision = json!({
        "revision_id":"00000000-0000-4000-8000-000000000004","prior_revision_id":REVISION,
        "sequence":57,"source":"local","text":TEXT,"effective_at":EFFECTIVE,"recorded_at":RECORDED
    });
    for (args, params, page) in [
        (
            vec!["history", FACT],
            json!({"fact_id":FACT}),
            json!({"fact_id":FACT,"revisions":[first_revision],"next_sequence":42}),
        ),
        (
            vec!["history", FACT, "--after-sequence", "42"],
            json!({"fact_id":FACT,"after_sequence":42}),
            json!({"fact_id":FACT,"revisions":[later_revision],"next_sequence":null}),
        ),
    ] {
        let output = socket.run(&args, "", |client| {
            let request = receive(client, "memory.history");
            assert_eq!(request["params"], params);
            respond(client, &request, &page);
            let mut extra = String::new();
            assert_eq!(client.read_line(&mut extra).unwrap(), 0);
        });
        assert_result(&output, &page);
    }
}

#[test]
fn history_does_not_output_a_page_for_an_inaccessible_fact() {
    let socket = SocketFixture::new();
    let output = socket.run(&["history", FACT], "", |client| {
        let request = receive(client, "memory.history");
        reject(client, &request, "not_found");
    });
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout.len(), 0);
    assert_eq!(output.stderr, b"Request denied (not_found).\n");
}

fn pin_params(enabled: bool) -> Value {
    json!({"fact_id": FACT, "revision_id": REVISION, "enabled":enabled})
}

fn begin_pin(client: &mut BufReader<UnixStream>) {
    let begin = receive(client, "mutation.begin");
    assert_eq!(begin["params"], json!({"method":"memory.pin"}));
    respond(
        client,
        &begin,
        &json!({"mutation_id":MUTATION,"generation":7,"expires_at":EXPIRES}),
    );
}

fn receive_pin(client: &mut BufReader<UnixStream>, enabled: bool) -> Value {
    let request = receive(client, "memory.pin");
    assert_eq!(request["params"], pin_params(enabled));
    assert_eq!(request["generation"], 7);
    assert_eq!(request["mutation_id"], MUTATION);
    assert_eq!(request["expires_at"], EXPIRES);
    request
}

#[test]
fn pin_and_unpin_change_only_the_explicit_revision_without_text() {
    let socket = SocketFixture::new();
    for (command, enabled) in [("pin", true), ("unpin", false)] {
        let output = socket.run(&[command, FACT, REVISION], "", |client| {
            begin_pin(client);
            let request = receive_pin(client, enabled);
            respond(client, &request, &pin_params(enabled));
        });
        assert_result(&output, &pin_params(enabled));
    }
}

#[test]
fn unpin_recovers_the_original_ticket_without_disclosing_inputs() {
    let socket = SocketFixture::new();
    let lost = socket.run(&["unpin", FACT, REVISION], TEXT, |client| {
        begin_pin(client);
        receive_pin(client, false);
    });
    assert_eq!(lost.status.code(), Some(1));
    assert_eq!(lost.stdout.len(), 0);
    let diagnostics = String::from_utf8(lost.stderr).unwrap();
    let ticket = format!("7:{MUTATION}:{EXPIRES}");
    assert!(diagnostics.contains(&format!(
        "memhush unpin FACT_ID REVISION_ID --ticket {ticket}"
    )));
    for secret in [TEXT.trim(), FACT, REVISION] {
        assert!(!diagnostics.contains(secret));
    }
    let replay = socket.run(
        &["unpin", FACT, REVISION, "--ticket", &ticket],
        "",
        |client| {
            let request = receive_pin(client, false);
            respond(client, &request, &pin_params(false));
        },
    );
    assert_result(&replay, &pin_params(false));
}

#[test]
fn pin_rejects_mismatched_receipts_and_never_prints_extra_fields() {
    let socket = SocketFixture::new();
    for (field, replacement) in [
        ("fact_id", json!(MUTATION)),
        ("revision_id", json!(MUTATION)),
        ("enabled", json!(false)),
        ("text", json!(TEXT)),
    ] {
        let output = socket.run(&["pin", FACT, REVISION], "", |client| {
            begin_pin(client);
            let request = receive_pin(client, true);
            let mut receipt = pin_params(true);
            receipt[field] = replacement;
            respond(client, &request, &receipt);
        });
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.len(), 0);
        let diagnostics = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostics.contains("Request unconfirmed"));
        assert!(diagnostics.contains("memhush pin FACT_ID REVISION_ID --ticket"));
        assert!(!diagnostics.contains(TEXT.trim()));
    }
}

#[test]
fn pin_denial_has_no_receipt_or_retry_hint() {
    let socket = SocketFixture::new();
    let output = socket.run(&["pin", FACT, REVISION], "", |client| {
        begin_pin(client);
        let request = receive_pin(client, true);
        reject(client, &request, "not_found");
    });
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout.len(), 0);
    assert_eq!(output.stderr, b"Request denied (not_found).\n");
}

#[test]
fn pin_requires_two_explicit_ids_and_only_a_ticket_option() {
    let socket = SocketFixture::new();
    for args in [
        vec!["pin"],
        vec!["unpin", FACT],
        vec!["pin", TEXT, REVISION],
        vec!["unpin", FACT, TEXT],
        vec!["pin", FACT, REVISION, TEXT],
        vec!["unpin", FACT, REVISION, "--ticket"],
        vec!["pin", FACT, REVISION, "--ticket", MUTATION, TEXT],
    ] {
        let output = socket.run(&args, "", |_| panic!("unexpected request"));
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout.len(), 0);
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains(TEXT.trim())
        );
    }
}

#[test]
fn pin_never_confirms_a_receipt_with_duplicate_fields() {
    let socket = SocketFixture::new();
    let output = socket.run(&["pin", FACT, REVISION], "", |client| {
        begin_pin(client);
        let request = receive_pin(client, true);
        // Write raw JSON so both conflicting keys reach the CLI.
        writeln!(
            client.get_mut(),
            r#"{{"v":1,"id":{},"ok":true,"result":{{"fact_id":"{FACT}","revision_id":"{REVISION}","enabled":false,"enabled":true}}}}"#,
            request["id"]
        ).unwrap();
    });
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout.len(), 0);
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    assert!(diagnostics.contains("Request unconfirmed"));
    assert!(diagnostics.contains(&format!(
        "memhush pin FACT_ID REVISION_ID --ticket 7:{MUTATION}:{EXPIRES}"
    )));
}

const QUERY: &str = "synthetic 🐦 query\n";

fn hit() -> Value {
    json!({"fact_id":FACT,"revision_id":REVISION,"text":TEXT,"source":"local","effective_at":EFFECTIVE,"score":0.75})
}

#[test]
fn retrieval_preserves_query_and_returns_scored_facts_or_empty_results() {
    let socket = SocketFixture::new();
    for (args, method, k, page) in [
        (vec!["search"], "memory.search", 5, json!({"facts":[hit()]})),
        (
            vec!["recall", "--k", "20"],
            "memory.recall",
            20,
            json!({"facts":[hit()]}),
        ),
        (
            vec!["search", "--k", "1"],
            "memory.search",
            1,
            json!({"facts":[]}),
        ),
    ] {
        let output = socket.run(&args, QUERY, |client| {
            let request = receive(client, method);
            assert_eq!(request["params"], json!({"query":QUERY,"k":k}));
            respond(client, &request, &page);
        });
        assert_result(&output, &page);
    }
}

#[test]
fn retrieval_never_prints_malformed_or_excess_results() {
    let socket = SocketFixture::new();
    let mut pages = vec![
        json!({"facts":[hit(), hit()]}),
        json!({"facts":[[FACT,REVISION,TEXT,"local",EFFECTIVE,0.75]]}),
        json!({"facts":[hit()],"unexpected":QUERY}),
    ];
    for (key, value) in [
        ("fact_id", json!("bad-id")),
        ("revision_id", json!("bad-id")),
        ("effective_at", json!("not UTC")),
        ("effective_at", json!("2026-12-30T01:02:03.0000049Z")),
        ("effective_at", json!("2016-12-31T23:59:60Z")),
        ("effective_at", json!("2016-12-31T23:59:60.000000Z")),
        ("source", json!("")),
        ("text", json!("")),
        ("score", json!("0.75")),
        ("extra", json!(QUERY)),
    ] {
        let mut fact = hit();
        fact[key] = value;
        pages.push(json!({"facts":[fact]}));
    }
    for page in pages {
        let output = socket.run(&["search", "--k", "1"], QUERY, |client| {
            let request = receive(client, "memory.search");
            respond(client, &request, &page);
        });
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.len(), 0);
        let diagnostics = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostics.contains("Request unconfirmed"));
        assert!(!diagnostics.contains(QUERY.trim()));
        assert!(!diagnostics.contains(TEXT.trim()));
    }
}

#[test]
fn retrieval_denial_shows_only_the_code() {
    let socket = SocketFixture::new();
    let output = socket.run(&["recall"], QUERY, |client| {
        let request = receive(client, "memory.recall");
        assert_eq!(request["params"], json!({"query":QUERY,"k":5}));
        reject(client, &request, "forbidden");
    });
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout.len(), 0);
    assert_eq!(output.stderr, b"Request denied (forbidden).\n");
}

#[test]
fn retrieval_rejects_invalid_k_and_positional_queries_before_connecting() {
    let socket = SocketFixture::new();
    for args in [
        vec!["search", QUERY],
        vec!["recall", "--k"],
        vec!["search", "--k", "0"],
        vec!["recall", "--k", "21"],
        vec!["search", "--k", "-1"],
        vec!["recall", "--k", QUERY],
        vec!["search", "--k", "1", QUERY],
    ] {
        let output = socket.run(&args, "", |_| panic!("unexpected request"));
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout.len(), 0);
        assert!(
            !String::from_utf8(output.stderr)
                .unwrap()
                .contains(QUERY.trim())
        );
    }
    for query in ["", &"x".repeat(8193)] {
        let output = socket.run(&["search"], query, |_| panic!("unexpected request"));
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.len(), 0);
    }
}

fn begin_forget(client: &mut BufReader<UnixStream>) {
    let begin = receive(client, "mutation.begin");
    assert_eq!(begin["params"], json!({"method":"memory.forget"}));
    respond(
        client,
        &begin,
        &json!({"mutation_id":MUTATION,"generation":7,"expires_at":EXPIRES}),
    );
}

fn receive_forget(client: &mut BufReader<UnixStream>) -> Value {
    let request = receive(client, "memory.forget");
    assert_eq!(request["params"], json!({"fact_id":FACT}));
    assert_eq!(request["generation"], 7);
    assert_eq!(request["mutation_id"], MUTATION);
    assert_eq!(request["expires_at"], EXPIRES);
    request
}

#[test]
fn forget_targets_only_the_explicit_fact_and_returns_a_boolean_receipt() {
    let socket = SocketFixture::new();
    let receipt = json!({"forgotten":true});
    let output = socket.run(&["forget", FACT], TEXT, |client| {
        begin_forget(client);
        let request = receive_forget(client);
        respond(client, &request, &receipt);
    });
    assert_result(&output, &receipt);
}

fn assert_forget_unconfirmed(output: &Output) {
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout.len(), 0);
    let diagnostic = std::str::from_utf8(&output.stderr).unwrap();
    assert!(diagnostic.contains("Request unconfirmed"));
    assert!(diagnostic.contains(&format!(
        "To retry with the same fact ID, use memhush forget FACT_ID --ticket 7:{MUTATION}:{EXPIRES}"
    )));
    for secret in [FACT, TEXT.trim()] {
        assert!(!diagnostic.contains(secret));
    }
}

#[test]
fn forget_retries_a_lost_receipt_with_the_original_ticket() {
    let socket = SocketFixture::new();
    let lost = socket.run(&["forget", FACT], TEXT, |client| {
        begin_forget(client);
        receive_forget(client);
    });
    assert_forget_unconfirmed(&lost);
    let ticket = format!("7:{MUTATION}:{EXPIRES}");
    let receipt = json!({"forgotten":true});
    let replay = socket.run(&["forget", FACT, "--ticket", &ticket], "", |client| {
        let request = receive_forget(client);
        respond(client, &request, &receipt);
    });
    assert_result(&replay, &receipt);
}

#[test]
fn forget_rejects_false_or_malformed_receipts_without_echoing_them() {
    let socket = SocketFixture::new();
    for receipt in [
        json!({"forgotten":false}),
        json!({"forgotten":"true"}),
        json!({"forgotten":true,"text":TEXT,"fact_id":FACT}),
        json!([true]),
        json!({}),
    ] {
        let output = socket.run(&["forget", FACT], "", |client| {
            begin_forget(client);
            let request = receive_forget(client);
            respond(client, &request, &receipt);
        });
        assert_forget_unconfirmed(&output);
    }
}

#[test]
fn forget_denial_has_no_retry_guidance_or_identifiers() {
    let socket = SocketFixture::new();
    for code in ["not_found", "forbidden", "expired_mutation", "conflict"] {
        let output = socket.run(&["forget", FACT], TEXT, |client| {
            begin_forget(client);
            let request = receive_forget(client);
            reject(client, &request, code);
        });
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.len(), 0);
        assert_eq!(
            output.stderr,
            format!("Request denied ({code}).\n").as_bytes()
        );
    }
}

#[test]
fn forget_requires_an_explicit_id_and_rejects_extra_arguments() {
    let socket = SocketFixture::new();
    for args in [
        vec!["forget"],
        vec!["forget", TEXT],
        vec!["forget", FACT, REVISION],
        vec!["forget", FACT, "--ticket"],
        vec!["forget", FACT, "--ticket", MUTATION, TEXT],
    ] {
        let output = socket.run(&args, "", |_| panic!("unexpected request"));
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout.len(), 0);
        for secret in [FACT, REVISION, MUTATION, TEXT.trim()] {
            assert!(
                !std::str::from_utf8(&output.stderr)
                    .unwrap()
                    .contains(secret)
            );
        }
    }
}
