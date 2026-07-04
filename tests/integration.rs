use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

const TOKEN: &str = "test-token-123";

struct Bridge {
    child: Child,
    addr: String,
    #[allow(dead_code)]
    state_dir: Option<tempdir::TempDir>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

mod tempdir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    pub struct TempDir(PathBuf);

    static SEQ: AtomicU32 = AtomicU32::new(0);

    impl TempDir {
        pub fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "pass-bridge-test-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            TempDir(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn shim_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/shim/pass-cli")
}

fn spawn_bridge(extra_env: &[(&str, &str)], with_state_dir: bool) -> Bridge {
    let state_dir = with_state_dir.then(|| tempdir::TempDir::new("state"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pass-bridge"));
    cmd.env("BRIDGE_LISTEN_ADDR", "127.0.0.1:0")
        .env("BRIDGE_TOKEN", TOKEN)
        .env("BRIDGE_CLI_PATH", shim_path())
        .env("PROTON_PASS_PERSONAL_ACCESS_TOKEN", "pst_test::key")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(dir) = &state_dir {
        cmd.env("SHIM_STATE_DIR", dir.path());
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn pass-bridge");

    let stdout = child.stdout.take().expect("stdout piped");
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("read startup line");
    let addr = line
        .trim()
        .strip_prefix("pass-bridge listening on ")
        .unwrap_or_else(|| panic!("unexpected startup line: {line:?}"))
        .to_string();

    Bridge {
        child,
        addr,
        state_dir,
    }
}

struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn http_get(addr: &str, path: &str, token: Option<&str>) -> HttpResponse {
    let mut stream = TcpStream::connect(addr).expect("connect");
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n"
    )
    .expect("write request");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("response has header terminator");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = raw[split + 4..].to_vec();

    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .expect("status code");
    let headers = lines
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
        .collect();
    HttpResponse {
        status,
        headers,
        body,
    }
}

#[test]
fn health_and_readiness() {
    let bridge = spawn_bridge(&[], false);
    let health = http_get(&bridge.addr, "/healthz", None);
    assert_eq!(health.status, 200);
    assert_eq!(health.body, b"ok");

    let ready = http_get(&bridge.addr, "/readyz", None);
    assert_eq!(ready.status, 200);
    assert_eq!(ready.body, b"ready");
}

#[test]
fn field_fetch_roundtrip() {
    let bridge = spawn_bridge(&[], false);
    let res = http_get(&bridge.addr, "/v1/get/Vault/db/password", Some(TOKEN));
    assert_eq!(res.status, 200);
    assert_eq!(
        res.body, b"s3cr3t-pw",
        "raw value, trailing newline stripped"
    );
    assert!(
        res.headers["content-type"].starts_with("text/plain"),
        "content-type: {:?}",
        res.headers.get("content-type")
    );
}

#[test]
fn totp_query_param_is_forwarded() {
    let bridge = spawn_bridge(&[], false);
    let res = http_get(&bridge.addr, "/v1/get/Vault/db/totp?totp=code", Some(TOKEN));
    assert_eq!(res.status, 200);
    assert_eq!(res.body, b"123456");

    let bad = http_get(&bridge.addr, "/v1/get/Vault/db/totp?totp=nope", Some(TOKEN));
    assert_eq!(bad.status, 400);
}

#[test]
fn item_map_fetch() {
    let bridge = spawn_bridge(&[], false);
    let res = http_get(&bridge.addr, "/v1/get/Vault/db", Some(TOKEN));
    assert_eq!(res.status, 200);
    assert!(res.headers["content-type"].starts_with("application/json"));
    let map: HashMap<String, String> = serde_json::from_slice(&res.body).expect("json map body");
    assert_eq!(map["password"], "s3cr3t-pw");
    assert_eq!(map["username"], "app_user");
    assert_eq!(map["api_key"], "xyz-123");
    assert_eq!(map["totp"], "otpauth://totp/x?secret=ABC");
    assert_eq!(map["title"], "db");
    assert!(!map.contains_key("email"), "empty fields skipped");
}

#[test]
fn auth_is_enforced() {
    let bridge = spawn_bridge(&[], false);
    assert_eq!(
        http_get(&bridge.addr, "/v1/get/Vault/db/password", None).status,
        401
    );
    assert_eq!(
        http_get(&bridge.addr, "/v1/get/Vault/db/password", Some("wrong")).status,
        401
    );
}

#[test]
fn missing_item_and_field_are_404() {
    let bridge = spawn_bridge(&[], false);
    assert_eq!(
        http_get(&bridge.addr, "/v1/get/Vault/absent/password", Some(TOKEN)).status,
        404
    );
    assert_eq!(
        http_get(&bridge.addr, "/v1/get/Vault/db/nofield", Some(TOKEN)).status,
        404
    );
}

#[test]
fn names_with_spaces_work() {
    let bridge = spawn_bridge(&[], false);
    let res = http_get(
        &bridge.addr,
        "/v1/get/My%20Vault/spaced%20item/password",
        Some(TOKEN),
    );
    assert_eq!(res.status, 200);
    assert_eq!(res.body, b"spaced-secret");
}

#[test]
fn values_are_cached_within_ttl() {
    let log = tempdir::TempDir::new("log");
    let log_file = log.path().join("calls.log");
    let bridge = spawn_bridge(
        &[
            ("SHIM_LOG", log_file.to_str().unwrap()),
            ("BRIDGE_CACHE_TTL_SECS", "60"),
        ],
        false,
    );
    for _ in 0..3 {
        assert_eq!(
            http_get(&bridge.addr, "/v1/get/Vault/db/password", Some(TOKEN)).status,
            200
        );
    }
    let calls = std::fs::read_to_string(&log_file).expect("shim log");
    let views = calls.lines().filter(|l| l.starts_with("item view")).count();
    assert_eq!(
        views, 1,
        "expected one CLI call for three requests:\n{calls}"
    );
}

#[test]
fn session_loss_triggers_relogin_and_retry() {
    let bridge = spawn_bridge(&[("BRIDGE_CACHE_TTL_SECS", "0")], true);
    let state_dir = bridge.state_dir.as_ref().unwrap().path().to_path_buf();

    for _ in 0..50 {
        if state_dir.join("logged_in").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        http_get(&bridge.addr, "/v1/get/Vault/db/password", Some(TOKEN)).status,
        200
    );

    std::fs::remove_file(state_dir.join("logged_in")).expect("drop session");
    let res = http_get(&bridge.addr, "/v1/get/Vault/db/password", Some(TOKEN));
    assert_eq!(
        res.status,
        200,
        "body: {:?}",
        String::from_utf8_lossy(&res.body)
    );
    assert_eq!(res.body, b"s3cr3t-pw");
    assert!(
        state_dir.join("logged_in").exists(),
        "bridge should have re-logged in"
    );
}

#[test]
fn wedged_cli_times_out_as_502() {
    let bridge = spawn_bridge(&[("BRIDGE_CLI_TIMEOUT_SECS", "1")], false);
    let res = http_get(&bridge.addr, "/v1/get/Vault/slow/password", Some(TOKEN));
    assert_eq!(res.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&res.body).unwrap();
    assert!(
        body["error"].as_str().unwrap().contains("timed out"),
        "body: {body}"
    );
}
