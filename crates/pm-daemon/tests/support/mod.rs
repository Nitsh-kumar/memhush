use security_framework::os::macos::keychain::CreateOptions;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::{fs::PermissionsExt, net::UnixStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub struct Fixture(pub tempfile::TempDir);

impl Fixture {
    pub fn new() -> Self {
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

pub fn check_private(bytes: &[u8]) {
    assert!(
        !bytes.windows(MARKER.len()).any(|chunk| chunk == MARKER),
        "plaintext project path detected"
    );
}

pub struct Daemon(Child);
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

pub fn spawn(root: &Path, chain: &Path, command: &mut Command) -> (Daemon, BufReader<UnixStream>) {
    let socket = root.join("test.sock");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut daemon = Daemon(
        command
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

pub fn call(client: &mut BufReader<UnixStream>, method: &str, params: Value) -> Value {
    scoped(client, method, params, None)
}

pub fn scoped(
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

pub fn local_session(dir: &Path, root: &Path) -> (BufReader<UnixStream>, String) {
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

pub fn send_save(
    client: &mut BufReader<UnixStream>,
    sid: &str,
    ticket: &Value,
    text: &str,
) -> String {
    let mut frame = ticket.clone();
    let id = pm_core::Id::new().to_string();
    frame["id"] = json!(id);
    frame["session"] = json!(sid);
    frame["method"] = json!("memory.save");
    frame["params"] = json!({"text":text});
    frame["v"] = json!(1);
    writeln!(client.get_mut(), "{frame}").unwrap();
    id
}
pub fn submit(client: &mut BufReader<UnixStream>, sid: &str, ticket: &Value, text: &str) -> Value {
    let id = send_save(client, sid, ticket, text);
    let mut line = String::new();
    client.read_line(&mut line).unwrap();
    check_private(line.as_bytes());
    let result: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(result["id"], id);
    assert_eq!(result["v"], 1);
    result
}

// Cargo only exports CARGO_BIN_EXE for binaries in this package. Resolve the
// sibling CLI from Cargo's build output, including with custom target paths.
pub fn build_cli() -> std::path::PathBuf {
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
