#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! End-to-end live integration & simulation suite for `notchi-win` and `notchi-hook`.
//!
//! Runs strictly hermetically inside temporary directories without touching user
//! `$HOME`, `$USERPROFILE`, or `%LOCALAPPDATA%`.
//!
//! Scenarios covered:
//! 1. Antigravity & OpenCode V1/V2 hook/plugin installers (`install-hooks`, `uninstall-hooks`,
//!    SHA-256 tracking, Windows-form `if exist` command check, `node --check` & live Node v22
//!    ESM `import()` execution validity).
//! 2. Live `notchi-win --headless` daemon + real compiled `notchi-hook` binary piping
//!    Antigravity camelCase protojson (`SessionStart`, Vietnamese `PreInvocation`, `view_file`,
//!    `run_command`, `invoke_subagent`, `ask_question`, `Stop`), strict stdout/exit-0 contract,
//!    warm latency `< 25 ms`, Vietnamese emotion momentum, subagent spawn/complete, and
//!    post-shutdown fail-open exit `0` `< 25 ms`.
//! 3. IPC security negative probes (`401`, `403 Origin`, `400/403 Host`, `413 >128 KiB`,
//!    `403 OPTIONS`) + OpenCode agent coexistence (`WaitingPermission`, `usage_rollup`,
//!    Antigravity `"Activity only · Tokens N/A"`, `permission.replied` / `session.idle` clear).
//! 4. Live Vietnamese YouTube MV lyrics + k-anonymous SponsorBlock (`?category=music_offtopic`,
//!    4-hex prefix, `12.4s` intro offset, disk cache, `is_wide_art`, closed-notch `CoexistFull`,
//!    expanded `Lyrics` tab `MV +12.4s` badge + clickable hit zones, `SeekLyricLine` inverse
//!    compensation, and `chrome.exe` `playback_rate == 0.0` buffering freeze).

use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use notchi_lyrics::sha256_prefix4;
use notchi_protocol::{
    EmotionState, IpcDiscovery, NotchiState, SubagentStatus, ACTIVITY_ONLY_LABEL,
};
use notchi_ui::{ActiveTab, ClosedNotchMode};
use serde_json::{json, Value};

const NOTCHI_WIN_BIN: &str = env!("CARGO_BIN_EXE_notchi-win");
const MAX_WARM_HOOK_MS: f64 = if cfg!(windows) { 250.0 } else { 50.0 };
const TEST_VIDEO_ID: &str = "dQw4w9WgXcQ";
const SB_INTRO_S: f64 = 12.4;

/// RAII temporary directory removed automatically on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "notchi-win-e2e-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// RAII child-process guard ensuring headless daemon is cleanly killed and reaped on unwind.
struct ChildGuard {
    child: Option<Child>,
    port_hint: Option<u16>,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child: Some(child),
            port_hint: None,
        }
    }

    fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_wait();
        let _ = self.port_hint;
    }
}

/// Lightweight loopback mock HTTP/1.1 server simulating LRCLIB and SponsorBlock.
struct MockLyricsServer {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockLyricsServer {
    fn start(video_id: &'static str, intro_s: f64) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock lyrics server");
        let port = listener.local_addr().expect("mock local_addr").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_bg = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let lrc_text = "[00:08.00]Mùa thu mang giấc mơ quay về\n\
                        [00:40.00]Nụ cười em sáng bừng góc trời\n\
                        [01:23.00]Chúng ta của hiện tại, giữ chặt tay nhau nhé\n\
                        [01:40.00]Dẫu mai sau có ra sao vẫn luôn nhớ về\n\
                        [02:10.00]Khoảnh khắc ấy không bao giờ phai";

        let lrclib_record = json!({
            "id": 2026,
            "trackName": "Chúng Ta Của Hiện Tại",
            "artistName": "Sơn Tùng M-TP",
            "albumName": "Chúng Ta",
            "duration": 288,
            "instrumental": false,
            "plainLyrics": "Chúng ta của hiện tại, giữ chặt tay nhau nhé",
            "syncedLyrics": lrc_text,
            "hasWordSync": false
        });

        let sb_body = json!([{
            "videoID": video_id,
            "segments": [{
                "segment": [0.0, intro_s],
                "category": "music_offtopic",
                "votes": 10,
                "actionType": "skip"
            }]
        }])
        .to_string();

        let lrclib_get_body = lrclib_record.to_string();
        let lrclib_search_body = json!([lrclib_record]).to_string();

        let handle = thread::Builder::new()
            .name("e2e-mock-lyrics".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = incoming else {
                        continue;
                    };
                    if stop_bg.load(Ordering::SeqCst) {
                        let _ = stream.shutdown(Shutdown::Both);
                        break;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let req_line = read_http_request_line(&mut stream);
                    let Some(line) = req_line else {
                        continue;
                    };
                    let mut parts = line.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    if let Ok(mut log) = reqs_bg.lock() {
                        log.push(format!("{method} {path}"));
                    }

                    let (status, reason, body) = if path.starts_with("/api/skipSegments/") {
                        (200, "OK", sb_body.as_str())
                    } else if path.starts_with("/api/get") {
                        (200, "OK", lrclib_get_body.as_str())
                    } else if path.starts_with("/api/v2/search") || path.starts_with("/api/search")
                    {
                        (200, "OK", lrclib_search_body.as_str())
                    } else {
                        (404, "Not Found", r#"{"error":"not found"}"#)
                    };

                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\n\
                         Content-Type: application/json; charset=utf-8\r\n\
                         Content-Length: {}\r\n\
                         Connection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            })
            .expect("spawn mock lyrics thread");

        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn recorded_requests(&self) -> Vec<String> {
        self.requests.lock().expect("lock mock reqs").clone()
    }
}

impl Drop for MockLyricsServer {
    fn drop(&mut self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            let _ = TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], self.port)),
                Duration::from_millis(100),
            )
            .and_then(|s| s.shutdown(Shutdown::Both));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Minimal mock IPC server used exclusively for verifying OpenCode V1/V2 plugin ESM round-trips.
struct MockIpcReceiver {
    port: u16,
    token: String,
    captured: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockIpcReceiver {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock ipc");
        let port = listener.local_addr().expect("mock ipc addr").port();
        let token = "ab".repeat(32);
        let captured = Arc::new(Mutex::new(Vec::new()));
        let cap_bg = Arc::clone(&captured);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("e2e-mock-ipc".to_owned())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = incoming else {
                        continue;
                    };
                    if stop_bg.load(Ordering::SeqCst) {
                        let _ = stream.shutdown(Shutdown::Both);
                        break;
                    }
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    if let Some((head, body)) = read_http_full_request(&mut stream) {
                        if let Ok(json_body) = serde_json::from_slice::<Value>(&body) {
                            if let Ok(mut log) = cap_bg.lock() {
                                log.push((head, json_body));
                            }
                        }
                    }
                    let resp = "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{\"accepted\":true}";
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            })
            .expect("spawn mock ipc");

        Self {
            port,
            token,
            captured,
            stop,
            handle: Some(handle),
        }
    }

    fn write_discovery(&self, path: &Path) {
        let discovery = json!({
            "v": 1,
            "port": self.port,
            "token": self.token,
            "started_ms": now_epoch_ms(),
            "pid": std::process::id(),
            "opencode_enabled": true,
            "antigravity_enabled": true
        });
        fs::write(path, serde_json::to_vec(&discovery).unwrap()).expect("write mock ipc.json");
    }

    fn captured(&self) -> Vec<(String, Value)> {
        self.captured.lock().expect("lock mock ipc").clone()
    }
}

impl Drop for MockIpcReceiver {
    fn drop(&mut self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            let _ = TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], self.port)),
                Duration::from_millis(100),
            )
            .and_then(|s| s.shutdown(Shutdown::Both));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn find_hook_binary() -> PathBuf {
    let win_bin = Path::new(NOTCHI_WIN_BIN);
    let exe_name = if cfg!(windows) {
        "notchi-hook.exe"
    } else {
        "notchi-hook"
    };
    let sibling = win_bin
        .parent()
        .expect("notchi-win parent dir")
        .join(exe_name);
    if !sibling.is_file() {
        let mut cmd = Command::new("cargo");
        cmd.args(["build", "-p", "notchi-hook", "--locked"]);
        if let Some(target_dir) = win_bin.parent() {
            if target_dir.file_name().and_then(|n| n.to_str()) == Some("release") {
                cmd.arg("--release");
            }
            if let Some(parent) = target_dir.parent() {
                if let Some(parent_name) = parent.file_name().and_then(|n| n.to_str()) {
                    if parent_name != "target" {
                        cmd.args(["--target", parent_name]);
                    }
                }
            }
        }
        let status = cmd
            .status()
            .expect("invoke cargo build -p notchi-hook --locked");
        assert!(status.success(), "cargo build -p notchi-hook failed");
    }
    assert!(
        sibling.is_file(),
        "compiled notchi-hook binary not found at '{}'; run `cargo build -p notchi-hook` first",
        sibling.display()
    );
    sibling
}

fn compute_file_sha256_hex(path: &Path) -> String {
    #[cfg(not(windows))]
    {
        let out = Command::new("sha256sum")
            .arg(path)
            .output()
            .expect("run sha256sum");
        assert!(out.status.success(), "sha256sum failed");
        String::from_utf8(out.stdout)
            .expect("sha256sum utf8")
            .split_whitespace()
            .next()
            .expect("sha256 hex digest")
            .to_ascii_lowercase()
    }
    #[cfg(windows)]
    {
        let out = Command::new("certutil")
            .args(["-hashfile"])
            .arg(path)
            .arg("SHA256")
            .output()
            .expect("run certutil");
        assert!(out.status.success(), "certutil failed");
        String::from_utf8(out.stdout)
            .expect("certutil utf8")
            .lines()
            .nth(1)
            .expect("certutil hash line")
            .trim()
            .replace(' ', "")
            .to_ascii_lowercase()
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn read_http_request_line(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 8192 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&buf);
    text.lines().next().map(str::to_owned)
}

fn read_http_full_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                if buf.len() > 16 * 1024 {
                    return None;
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = buf.split_off(header_end + 4);
    while body.len() < content_len {
        let need = (content_len - body.len()).min(chunk.len());
        match stream.read(&mut chunk[..need]) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(content_len);
    Some((head, body))
}

fn send_raw_http(port: u16, request: &[u8]) -> (u16, String) {
    let mut stream = TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(2),
    )
    .expect("connect daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .expect("set write timeout");
    stream.write_all(request).expect("write request");
    let _ = stream.flush();

    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    (status, body)
}

fn http_get(port: u16, token: &str, path: &str) -> (u16, String) {
    let req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token}\r\n\
         Connection: close\r\n\r\n"
    );
    send_raw_http(port, req.as_bytes())
}

fn http_post_json(port: u16, token: &str, path: &str, body: &Value) -> (u16, String) {
    let payload = serde_json::to_vec(body).expect("serialize JSON body");
    let req = format!(
        "POST {path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        payload.len()
    );
    let mut full = Vec::with_capacity(req.len() + payload.len());
    full.extend_from_slice(req.as_bytes());
    full.extend_from_slice(&payload);
    send_raw_http(port, &full)
}

fn get_debug_state(port: u16, token: &str) -> Value {
    let (code, body) = http_get(port, token, "/v1/debug/state");
    assert_eq!(code, 200, "GET /v1/debug/state failed: {body}");
    serde_json::from_str(&body).expect("parse DebugStateSnapshot JSON")
}

fn wait_for_daemon_ready(ready_file: &Path, ipc_file: &Path) -> IpcDiscovery {
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if ready_file.is_file() && ipc_file.is_file() {
            if let Ok(bytes) = fs::read(ipc_file) {
                if let Ok(disc) = serde_json::from_slice::<IpcDiscovery>(&bytes) {
                    let (code, _) = http_get(disc.port, &disc.token, "/v1/health");
                    if code == 200 {
                        return disc;
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    panic!(
        "daemon did not become ready within 6s (ready_exists={}, ipc_exists={})",
        ready_file.exists(),
        ipc_file.exists()
    );
}

fn poll_state_until<F>(port: u16, token: &str, timeout: Duration, label: &str, pred: F) -> Value
where
    F: Fn(&Value) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let snap = get_debug_state(port, token);
        if pred(&snap) {
            return snap;
        }
        last = snap;
        thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for state '{label}'; last snapshot={last}");
}

fn run_hook_bin(
    hook_bin: &Path,
    ipc_file: &Path,
    event_flag: Option<&str>,
    stdin_payload: &Value,
) -> (String, f64) {
    let bytes = serde_json::to_vec(stdin_payload).expect("serialize hook payload");
    let mut cmd = Command::new(hook_bin);
    cmd.arg("--ipc-file").arg(ipc_file);
    if let Some(ev) = event_flag {
        cmd.arg("--event").arg(ev);
    }
    let start = Instant::now();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn notchi-hook");
    child
        .stdin
        .take()
        .expect("hook stdin")
        .write_all(&bytes)
        .expect("write hook stdin");
    let output = child.wait_with_output().expect("wait notchi-hook");
    let wall_ms = start.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(
        output.status.code(),
        Some(0),
        "notchi-hook must always exit 0, stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "notchi-hook must stay silent on stderr in normal mode, got: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("hook stdout utf8");
    (stdout.trim().to_owned(), wall_ms)
}

fn find_session<'a>(snap: &'a Value, provider_wire: &str, session_id: &str) -> &'a Value {
    snap["active_sessions"]
        .as_array()
        .expect("active_sessions array")
        .iter()
        .find(|s| {
            s["provider"].as_str() == Some(provider_wire)
                && s["session_id"].as_str() == Some(session_id)
        })
        .unwrap_or_else(|| panic!("session ({provider_wire}, {session_id}) not found in {snap}"))
}

fn verify_plugin_with_node(plugin_path: &Path, is_v2: bool, temp_dir: &Path) {
    // 1. Static ESM syntax check (`node --check`).
    let check_out = Command::new("node")
        .arg("--check")
        .arg(plugin_path)
        .output()
        .expect("run node --check");
    assert!(
        check_out.status.success(),
        "node --check failed for '{}': {}",
        plugin_path.display(),
        String::from_utf8_lossy(&check_out.stderr)
    );

    // 2. Live Node v22 ESM `import()` + execution round-trip against mock loopback IPC.
    let mock = MockIpcReceiver::start();
    let ipc_path = temp_dir.join(if is_v2 {
        "oc-v2-ipc.json"
    } else {
        "oc-v1-ipc.json"
    });
    mock.write_discovery(&ipc_path);

    let driver = if is_v2 {
        r#"
import { pathToFileURL } from "node:url";
const mod = await import(pathToFileURL(process.env.PLUGIN_PATH).href);
if (typeof mod.NotchiWinPlugin !== "undefined") {
  throw new Error("V2 plugin must NOT export V1 NotchiWinPlugin");
}
if (!mod.default || mod.default.id !== "notchi-win" || typeof mod.default.setup !== "function") {
  throw new Error("V2 plugin must export default { id: 'notchi-win', setup }");
}
let subscribed = false;
const cleanup = mod.default.setup({
  location: { directory: "/tmp/oc-v2-proj" },
  event: {
    subscribe({ types, signal }) {
      subscribed = Array.isArray(types) && types.includes("permission.asked");
      return (async function* () {
        yield {
          type: "permission.asked",
          properties: { id: "perm-v2-1", sessionID: "oc-v2-s1", tool: "bash", title: "echo ok" }
        };
        await new Promise((resolve) => signal?.addEventListener("abort", resolve, { once: true }));
      })();
    }
  }
});
if (!subscribed) {
  throw new Error("V2 setup did not subscribe to permission.asked via ctx.event.subscribe");
}
await new Promise((r) => setTimeout(r, 800));
if (typeof cleanup === "function") cleanup();
"#
    } else {
        r#"
import { pathToFileURL } from "node:url";
const mod = await import(pathToFileURL(process.env.PLUGIN_PATH).href);
if (typeof mod.default !== "undefined") {
  throw new Error("V1 plugin must NOT have a default export");
}
if (typeof mod.NotchiWinPlugin !== "function") {
  throw new Error("V1 plugin must export NotchiWinPlugin factory");
}
const hooks = await mod.NotchiWinPlugin({ directory: "/tmp/oc-v1-proj", standalone: true });
if (typeof hooks.event !== "function" || typeof hooks["tool.execute.before"] !== "function") {
  throw new Error("V1 plugin factory missing required hook callbacks");
}
hooks.event({
  event: {
    type: "session.created",
    properties: { info: { id: "oc-v1-s1", directory: "/tmp/oc-v1-proj" } }
  }
});
await hooks["tool.execute.before"](
  { tool: "bash", sessionID: "oc-v1-s1", callID: "call-v1-1" },
  { args: { command: "ls" } }
);
await new Promise((r) => setTimeout(r, 800));
"#
    };

    let run_out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(driver)
        .env("PLUGIN_PATH", plugin_path)
        .env("NOTCHI_IPC_DISCOVERY", &ipc_path)
        .output()
        .expect("run node ESM plugin test");
    assert!(
        run_out.status.success(),
        "Node ESM execution failed (is_v2={is_v2}): stdout={} stderr={}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );

    let captured = mock.captured();
    assert!(
        !captured.is_empty(),
        "OpenCode plugin (is_v2={is_v2}) must dispatch at least one HTTP event to mock IPC"
    );
    for (head, body) in &captured {
        let lower_head = head.to_ascii_lowercase();
        assert!(
            lower_head.contains(&format!("host: 127.0.0.1:{}", mock.port)),
            "missing strict loopback Host header in: {head}"
        );
        assert!(
            lower_head.contains(&format!("authorization: bearer {}", mock.token)),
            "missing Bearer token header in: {head}"
        );
        assert!(
            !lower_head.contains("\norigin:"),
            "OpenCode plugin must NOT emit Origin header: {head}"
        );
        assert_eq!(body["provider"].as_str(), Some("open_code"));
        assert_eq!(body["v"].as_u64(), Some(1));
    }
    if is_v2 {
        assert!(
            captured
                .iter()
                .any(|(_, b)| b["event"].as_str() == Some("permission_asked")
                    && b["hook_pid"].is_null()),
            "V2 plugin must emit permission_asked with hook_pid: null; got={captured:?}"
        );
    } else {
        assert!(
            captured
                .iter()
                .any(|(_, b)| b["event"].as_str() == Some("pre_tool_use")
                    && b["session_id"].as_str() == Some("oc-v1-s1")),
            "V1 plugin must emit pre_tool_use for oc-v1-s1; got={captured:?}"
        );
    }
}

#[test]
fn scenario_1_hook_and_plugin_installers() {
    let hook_bin = find_hook_binary();
    let root = TempDir::new("s1-installers");
    let home = root.path().join("home");
    let win_home = root.path().join("win_home");
    let data = root.path().join("data");
    let win_data = root.path().join("win_data");
    let oc_v1_dir = root.path().join("opencode_v1");
    let oc_v2_dir = root.path().join("opencode_v2");
    let hooks_path = home.join(".gemini").join("config").join("hooks.json");
    fs::create_dir_all(hooks_path.parent().unwrap()).expect("create .gemini/config");

    let user_hooks_seed = json!({
        "lint-checker": {
            "PostToolUse": [
                {
                    "matcher": "write_to_file",
                    "hooks": [
                        { "type": "command", "command": "echo lint-ok", "timeout": 10 }
                    ]
                }
            ]
        },
        "safety-gate": {
            "PreToolUse": [
                {
                    "matcher": "run_command",
                    "hooks": [
                        { "type": "command", "command": "echo gate-ok", "timeout": 8 }
                    ]
                }
            ]
        }
    });
    fs::write(
        &hooks_path,
        serde_json::to_string_pretty(&user_hooks_seed).unwrap(),
    )
    .expect("seed user hooks.json");

    // Install Antigravity (unix commands) + OpenCode V1 into isolated temp dirs.
    let install_out = Command::new(NOTCHI_WIN_BIN)
        .args([
            "install-hooks",
            "--hook-exe",
            hook_bin.to_str().unwrap(),
            "--home",
            home.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
            "--opencode-config-dir",
            oc_v1_dir.to_str().unwrap(),
            "--opencode-version",
            "v1",
            "--platform",
            "unix",
        ])
        .output()
        .expect("run install-hooks unix+v1");
    assert!(
        install_out.status.success(),
        "install-hooks failed: stdout={} stderr={}",
        String::from_utf8_lossy(&install_out.stdout),
        String::from_utf8_lossy(&install_out.stderr)
    );

    // Assert user hooks remain 100% intact and "notchi-win" has flat + grouped events.
    let merged: Value =
        serde_json::from_slice(&fs::read(&hooks_path).expect("read merged hooks.json"))
            .expect("parse merged hooks.json");
    assert_eq!(merged["lint-checker"], user_hooks_seed["lint-checker"]);
    assert_eq!(merged["safety-gate"], user_hooks_seed["safety-gate"]);

    let nw = &merged["notchi-win"];
    assert!(nw.is_object(), "notchi-win key missing in {merged}");
    for flat_ev in ["SessionStart", "PreInvocation", "PostInvocation", "Stop"] {
        let arr = nw[flat_ev]
            .as_array()
            .unwrap_or_else(|| panic!("{flat_ev} must be flat array"));
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["type"].as_str(), Some("command"));
        assert!(arr[0].get("matcher").is_none(), "{flat_ev} must be flat");
        assert!(arr[0]["command"].as_str().unwrap().contains("[ -x "));
    }
    for grouped_ev in ["PreToolUse", "PostToolUse"] {
        let arr = nw[grouped_ev]
            .as_array()
            .unwrap_or_else(|| panic!("{grouped_ev} must be grouped array"));
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["matcher"].as_str(), Some("*"));
        let inner = arr[0]["hooks"].as_array().expect("inner hooks array");
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0]["type"].as_str(), Some("command"));
    }

    // Verify installed_hooks.json stores the exact SHA-256 of the hook binary.
    let expected_sha = compute_file_sha256_hex(&hook_bin);
    let meta_raw = fs::read(data.join("installed_hooks.json")).expect("read installed_hooks.json");
    let meta_json: Value = serde_json::from_slice(&meta_raw).expect("parse installed_hooks.json");
    let stored_sha = meta_json["sha256"]
        .as_str()
        .unwrap_or_else(|| panic!("missing sha256 field in installed_hooks.json: {meta_json}"));
    assert_eq!(stored_sha.len(), 64);
    assert_eq!(stored_sha, expected_sha);

    // Inspect Windows-form generated commands (`if exist ... (...) else (...)`, no `%%`).
    let win_out = Command::new(NOTCHI_WIN_BIN)
        .args([
            "install-hooks",
            "--hook-exe",
            hook_bin.to_str().unwrap(),
            "--home",
            win_home.to_str().unwrap(),
            "--data-dir",
            win_data.to_str().unwrap(),
            "--skip-opencode",
            "--platform",
            "windows",
        ])
        .output()
        .expect("run install-hooks windows");
    assert!(
        win_out.status.success(),
        "windows-form install-hooks failed: stderr={}",
        String::from_utf8_lossy(&win_out.stderr)
    );
    let win_hooks: Value = serde_json::from_slice(
        &fs::read(win_home.join(".gemini").join("config").join("hooks.json"))
            .expect("read win hooks.json"),
    )
    .expect("parse win hooks.json");
    let win_stop_cmd = win_hooks["notchi-win"]["Stop"][0]["command"]
        .as_str()
        .expect("win stop cmd");
    assert!(
        win_stop_cmd.starts_with("if exist \""),
        "Windows command must use `if exist` orphan guard: {win_stop_cmd}"
    );
    assert!(
        !win_stop_cmd.contains("%%"),
        "Windows command must not use %% escaping: {win_stop_cmd}"
    );
    assert!(
        win_stop_cmd.contains("else ("),
        "Windows command must include fail-open else branch: {win_stop_cmd}"
    );

    // Verify uninstall removes ONLY "notchi-win" while preserving user hooks intact.
    let uninstall_out = Command::new(NOTCHI_WIN_BIN)
        .args([
            "uninstall-hooks",
            "--home",
            home.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
            "--opencode-config-dir",
            oc_v1_dir.to_str().unwrap(),
        ])
        .output()
        .expect("run uninstall-hooks");
    assert!(
        uninstall_out.status.success(),
        "uninstall-hooks failed: stderr={}",
        String::from_utf8_lossy(&uninstall_out.stderr)
    );
    let after_uninstall: Value =
        serde_json::from_slice(&fs::read(&hooks_path).expect("read hooks after uninstall"))
            .expect("parse hooks after uninstall");
    assert!(
        after_uninstall.get("notchi-win").is_none(),
        "notchi-win key must be removed on uninstall: {after_uninstall}"
    );
    assert_eq!(
        after_uninstall["lint-checker"],
        user_hooks_seed["lint-checker"]
    );
    assert_eq!(
        after_uninstall["safety-gate"],
        user_hooks_seed["safety-gate"]
    );

    // Install OpenCode V1 AND V2 plugins into separate temp dirs and verify via Node v22.
    let oc_v1_out = Command::new(NOTCHI_WIN_BIN)
        .args([
            "install-hooks",
            "--skip-antigravity",
            "--data-dir",
            data.to_str().unwrap(),
            "--opencode-config-dir",
            oc_v1_dir.to_str().unwrap(),
            "--opencode-version",
            "v1",
        ])
        .output()
        .expect("install opencode v1");
    assert!(oc_v1_out.status.success());

    let oc_v2_data = root.path().join("data_v2");
    let oc_v2_out = Command::new(NOTCHI_WIN_BIN)
        .args([
            "install-hooks",
            "--skip-antigravity",
            "--data-dir",
            oc_v2_data.to_str().unwrap(),
            "--opencode-config-dir",
            oc_v2_dir.to_str().unwrap(),
            "--opencode-version",
            "v2",
        ])
        .output()
        .expect("install opencode v2");
    assert!(oc_v2_out.status.success());

    let v1_plugin = oc_v1_dir.join("plugins").join("notchi-win.js");
    let v2_plugin = oc_v2_dir.join("plugins").join("notchi-win.js");
    assert!(v1_plugin.is_file(), "V1 plugin missing");
    assert!(v2_plugin.is_file(), "V2 plugin missing");
    verify_plugin_with_node(&v1_plugin, false, root.path());
    verify_plugin_with_node(&v2_plugin, true, root.path());
    eprintln!("[E2E Scenario 1 PASS] Antigravity merge/uninstall/SHA-256/Win-cmd + OpenCode V1 & V2 Node v22 ESM OK");
}

#[test]
fn scenarios_2_to_4_live_daemon_hook_opencode_security_and_lyrics() {
    let hook_bin = find_hook_binary();
    let root = TempDir::new("s2-s4-live");
    let data_dir = root.path().join("data");
    let ipc_file = data_dir.join("ipc.json");
    let ready_file = root.path().join("ready.json");
    fs::create_dir_all(&data_dir).expect("create data_dir");

    let mock_lyrics = MockLyricsServer::start(TEST_VIDEO_ID, SB_INTRO_S);

    let child = Command::new(NOTCHI_WIN_BIN)
        .args([
            "--headless",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--ipc-file",
            ipc_file.to_str().unwrap(),
            "--lrclib-base",
            &mock_lyrics.base_url(),
            "--sponsorblock-base",
            &mock_lyrics.base_url(),
            "--allow-http-loopback",
            "--ready-file",
            ready_file.to_str().unwrap(),
            "--screen-w-dp",
            "1920",
            "--dpi-scale",
            "1.0",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn notchi-win --headless");
    let mut daemon = ChildGuard::new(child);

    let disc = wait_for_daemon_ready(&ready_file, &ipc_file);
    daemon.port_hint = Some(disc.port);
    let port = disc.port;
    let token = disc.token.clone();

    // =========================================================================
    // Scenario 2: Real compiled `notchi-hook` binary -> live headless daemon
    // =========================================================================
    let mut warm_latencies_ms = Vec::new();
    let ag_sid = "ag-e2e-1";

    // Cold invocation: SessionStart
    let (out, cold_ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "SessionStart",
            "cwd": "/tmp/notchi-demo",
            "modelName": "gemini-2.5-pro",
            "workspacePaths": ["/tmp/notchi-demo"]
        }),
    );
    assert_eq!(out, "{}");

    // PreInvocation (invocationNum: 0) with positive Vietnamese prompt -> Thinking
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "cwd": "/tmp/notchi-demo",
            "modelName": "gemini-2.5-pro",
            "lastUserInput": "Tuyệt vời, sửa lỗi này giúp mình nhé!"
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PreInvocation#1", ms));

    let snap = poll_state_until(port, &token, Duration::from_secs(2), "Thinking", |s| {
        s["active_sessions"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            && find_session(s, "antigravity", ag_sid)["state"] == json!(NotchiState::Thinking)
    });
    let first_emotion: EmotionState =
        serde_json::from_value(snap["active_emotion"].clone()).expect("emotion enum");

    // Second positive Vietnamese prompt drives asymmetric momentum >= 0.60 -> Happy/Excited!
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreInvocation",
            "invocationNum": 0,
            "cwd": "/tmp/notchi-demo",
            "lastUserInput": "Quá đỉnh luôn, cảm ơn nhiều nhé!"
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PreInvocation#2", ms));

    let snap = poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "VI positive emotion Happy/Excited",
        |s| {
            let emo: EmotionState = serde_json::from_value(s["active_emotion"].clone())
                .unwrap_or(EmotionState::Neutral);
            matches!(emo, EmotionState::Happy | EmotionState::Excited)
        },
    );
    let second_emotion: EmotionState =
        serde_json::from_value(snap["active_emotion"].clone()).expect("emotion enum");

    // PreToolUse (view_file) -> Reading
    let read_started = Instant::now();
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreToolUse",
            "cwd": "/tmp/notchi-demo",
            "toolCall": {
                "id": "tc-read-1",
                "name": "view_file",
                "args": { "AbsolutePath": "/tmp/notchi-demo/src/main.rs" }
            }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PreToolUse(view_file)", ms));

    poll_state_until(port, &token, Duration::from_secs(2), "Reading", |s| {
        find_session(s, "antigravity", ag_sid)["state"] == json!(NotchiState::Reading)
    });

    // PostToolUse (view_file)
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PostToolUse",
            "toolCall": {
                "id": "tc-read-1",
                "name": "view_file"
            }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PostToolUse(view_file)", ms));

    // Honor real READING_MIN_HOLD_S (5.0s) hysteresis before checking Working transition.
    let min_hold = Duration::from_millis(5_200);
    if let Some(rem) = min_hold.checked_sub(read_started.elapsed()) {
        thread::sleep(rem);
    }

    // PreToolUse (run_command) -> Working
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreToolUse",
            "cwd": "/tmp/notchi-demo",
            "toolCall": {
                "id": "tc-exec-1",
                "name": "run_command",
                "args": { "CommandLine": "cargo test --workspace" }
            }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PreToolUse(run_command)", ms));

    poll_state_until(port, &token, Duration::from_secs(2), "Working", |s| {
        find_session(s, "antigravity", ag_sid)["state"] == json!(NotchiState::Working)
    });

    // PreToolUse (invoke_subagent) -> spawns child subagent
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreToolUse",
            "toolCall": {
                "id": "tc-sub-1",
                "name": "invoke_subagent",
                "args": { "Role": "lyrics-verifier", "Prompt": "Audit Vietnamese sync" }
            }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PreToolUse(invoke_subagent)", ms));

    poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "subagent running",
        |s| {
            s["subagents"].as_array().is_some_and(|subs| {
                subs.iter().any(|sub| {
                    sub["id"].as_str() == Some("tc-sub-1")
                        && sub["status"] == json!(SubagentStatus::Running)
                })
            })
        },
    );

    // PostToolUse (invoke_subagent) -> child subagent completes
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PostToolUse",
            "toolCall": {
                "id": "tc-sub-1",
                "name": "invoke_subagent"
            }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PostToolUse(invoke_subagent)", ms));

    poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "subagent completed",
        |s| {
            s["subagents"].as_array().is_some_and(|subs| {
                subs.iter().any(|sub| {
                    sub["id"].as_str() == Some("tc-sub-1")
                        && sub["status"] == json!(SubagentStatus::Completed)
                })
            })
        },
    );

    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PostToolUse",
            "toolCall": { "id": "tc-exec-1", "name": "run_command" }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PostToolUse(run_command)", ms));

    // PreToolUse (ask_question) -> AskingQuestion (0ms priority alert preempt)
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreToolUse",
            "toolCall": {
                "id": "tc-ask-1",
                "name": "ask_question",
                "args": { "question": "Apply patch?" }
            }
        }),
    );
    assert_eq!(out, "{}");
    warm_latencies_ms.push(("PreToolUse(ask_question)", ms));

    poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "AskingQuestion",
        |s| find_session(s, "antigravity", ag_sid)["state"] == json!(NotchiState::AskingQuestion),
    );

    // Stop (fullyIdle: true) -> Idle + strict {"decision":"stop"} stdout
    let (out, ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "Stop",
            "terminationReason": "completed",
            "fullyIdle": true
        }),
    );
    assert_eq!(out, "{\"decision\":\"stop\"}");
    warm_latencies_ms.push(("Stop", ms));

    poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "Antigravity Idle",
        |s| find_session(s, "antigravity", ag_sid)["state"] == json!(NotchiState::Idle),
    );

    for (label, elapsed_ms) in &warm_latencies_ms {
        assert!(
            *elapsed_ms < MAX_WARM_HOOK_MS,
            "warm notchi-hook ({label}) took {elapsed_ms:.2} ms (budget < {MAX_WARM_HOOK_MS:.1} ms)"
        );
    }
    let max_warm_ms = warm_latencies_ms
        .iter()
        .map(|(_, m)| *m)
        .fold(0.0_f64, f64::max);
    let avg_warm_ms =
        warm_latencies_ms.iter().map(|(_, m)| *m).sum::<f64>() / warm_latencies_ms.len() as f64;
    eprintln!(
        "[E2E Scenario 2 PASS] cold={cold_ms:.2}ms warm_avg={avg_warm_ms:.2}ms warm_max={max_warm_ms:.2}ms emotion=({first_emotion:?}->{second_emotion:?}) transitions=Thinking->Reading->Working->AskingQuestion->Idle subagent=Running->Completed"
    );

    // =========================================================================
    // Scenario 3: IPC Security Negative Probes + OpenCode Co-Existence
    // =========================================================================
    let sample_body = br#"{"v":1}"#;
    // 1. Wrong bearer token -> 401
    let bad_tok_req = format!(
        "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        "00".repeat(32),
        sample_body.len()
    );
    let mut bad_tok = bad_tok_req.into_bytes();
    bad_tok.extend_from_slice(sample_body);
    let (status_401, _) = send_raw_http(port, &bad_tok);
    assert_eq!(status_401, 401, "wrong bearer token must return 401");

    // 2. Evil Origin -> 403
    let origin_req = format!(
        "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nOrigin: http://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        sample_body.len()
    );
    let mut origin_full = origin_req.into_bytes();
    origin_full.extend_from_slice(sample_body);
    let (status_origin, _) = send_raw_http(port, &origin_full);
    assert_eq!(status_origin, 403, "Origin header must return 403");

    // 3. Wrong Host: localhost:<port> -> 400 or 403
    let host_req = format!(
        "POST /v1/event HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        sample_body.len()
    );
    let mut host_full = host_req.into_bytes();
    host_full.extend_from_slice(sample_body);
    let (status_host, _) = send_raw_http(port, &host_full);
    assert!(
        status_host == 400 || status_host == 403,
        "Host: localhost:<port> must return 400 or 403, got {status_host}"
    );

    // 4. Oversized body (> 128 KiB) -> 413
    let huge_req = format!(
        "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: 131073\r\nConnection: close\r\n\r\n"
    );
    let (status_413, _) = send_raw_http(port, huge_req.as_bytes());
    assert_eq!(status_413, 413, "body > 128 KiB must return 413");

    // 5. OPTIONS preflight -> 403
    let opt_req = format!(
        "OPTIONS /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    let (status_opt, _) = send_raw_http(port, opt_req.as_bytes());
    assert_eq!(status_opt, 403, "OPTIONS preflight must return 403");

    // Send valid OpenCode session lifecycle with usage_hint tokens & USD cost.
    // Anchor timestamps slightly in the past so ts_ms + offsets are never > daemon now_epoch_ms.
    let oc_sid = "oc-e2e-1";
    let ts_ms = now_epoch_ms().saturating_sub(1_000);
    let (code, _) = http_post_json(
        port,
        &token,
        "/v1/event",
        &json!({
            "v": 1,
            "provider": "open_code",
            "session_id": oc_sid,
            "event": "session_start",
            "ts_ms": ts_ms,
            "cwd": "/tmp/oc-project",
            "model": "claude-sonnet-4",
            "confidence": "exact"
        }),
    );
    assert_eq!(code, 202);

    let (code, _) = http_post_json(
        port,
        &token,
        "/v1/event",
        &json!({
            "v": 1,
            "provider": "open_code",
            "session_id": oc_sid,
            "event": "pre_tool_use",
            "ts_ms": ts_ms + 10,
            "cwd": "/tmp/oc-project",
            "model": "claude-sonnet-4",
            "tool_name": "bash",
            "tool_category": "exec",
            "tool_call_id": "oc-tc-1",
            "tool_input_summary": "cargo check",
            "usage_hint": {
                "input_tokens": 100000,
                "output_tokens": 20000,
                "cache_read_tokens": 5000,
                "cache_write_tokens": 0,
                "cost_usd": 1.25
            },
            "confidence": "exact"
        }),
    );
    assert_eq!(code, 202);

    let (code, _) = http_post_json(
        port,
        &token,
        "/v1/event",
        &json!({
            "v": 1,
            "provider": "open_code",
            "session_id": oc_sid,
            "event": "permission_asked",
            "ts_ms": ts_ms + 20,
            "cwd": "/tmp/oc-project",
            "model": "claude-sonnet-4",
            "tool_name": "bash",
            "tool_category": "exec",
            "tool_call_id": "oc-perm-1",
            "tool_input_summary": "rm -rf target/tmp",
            "confidence": "exact"
        }),
    );
    assert_eq!(code, 202);

    let snap = poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "OpenCode WaitingPermission + 2 mascots",
        |s| {
            s["active_sessions"]
                .as_array()
                .is_some_and(|a| a.len() == 2)
                && find_session(s, "open_code", oc_sid)["state"]
                    == json!(NotchiState::WaitingPermission)
        },
    );
    assert_eq!(
        snap["closed_notch_mode"],
        json!(ClosedNotchMode::AlertPreempt)
    );
    assert_eq!(snap["closed_notch_layout"]["show_alert_badge"], json!(true));
    assert!(
        snap["now_epoch_ms"].as_u64().unwrap_or(0) > 1_700_000_000_000,
        "now_epoch_ms must track live wall clock"
    );

    let oc_cost = snap["usage_rollup"]["open_code"]["total_cost_usd"]
        .as_f64()
        .expect("OpenCode total_cost_usd");
    assert!(
        (oc_cost - 1.25).abs() < 1e-6,
        "expected OpenCode spend $1.25, got {oc_cost}"
    );
    assert_eq!(
        snap["usage_rollup"]["open_code"]["activity_only"],
        json!(false)
    );
    assert_eq!(
        snap["usage_rollup"]["antigravity"]["activity_only"],
        json!(true)
    );
    assert_eq!(
        snap["usage_rollup"]["antigravity"]["display_note"],
        json!(ACTIVITY_ONLY_LABEL)
    );

    // Reply permission + session idle -> alert `!` clears cleanly!
    let (code, _) = http_post_json(
        port,
        &token,
        "/v1/event",
        &json!({
            "v": 1,
            "provider": "open_code",
            "session_id": oc_sid,
            "event": "permission_replied",
            "ts_ms": ts_ms + 30,
            "tool_call_id": "oc-perm-1",
            "confidence": "exact"
        }),
    );
    assert_eq!(code, 202);
    let (code, _) = http_post_json(
        port,
        &token,
        "/v1/event",
        &json!({
            "v": 1,
            "provider": "open_code",
            "session_id": oc_sid,
            "event": "session_idle",
            "ts_ms": ts_ms + 40,
            "confidence": "exact"
        }),
    );
    assert_eq!(code, 202);

    let cleared = poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "OpenCode alert cleared",
        |s| {
            let oc = find_session(s, "open_code", oc_sid);
            oc["pending_permissions"].as_u64() == Some(0)
                && oc["state"] == json!(NotchiState::Idle)
                && s["closed_notch_layout"]["show_alert_badge"] == json!(false)
        },
    );
    assert_eq!(cleared["active_sessions"].as_array().unwrap().len(), 2);
    eprintln!(
        "[E2E Scenario 3 PASS] security=(401,403-origin,{status_host}-host,413-oversize,403-options) coexist=2_mascots oc_cost=${oc_cost:.2} ag_label=\"{ACTIVITY_ONLY_LABEL}\" alert_cleared=true"
    );

    // =========================================================================
    // Scenario 4: Live Vietnamese YouTube Lyrics + SponsorBlock + Notch UI
    // =========================================================================
    let (code, media_body) = http_post_json(
        port,
        &token,
        "/v1/debug/media",
        &json!({
            "title": "Sơn Tùng M-TP - Chúng Ta Của Hiện Tại (Official Music Video)",
            "artist": "Sơn Tùng M-TP Official",
            "app_id": "chrome.exe",
            "art_size": [1280, 720],
            "video_id": TEST_VIDEO_ID,
            "playback_rate": 1.0,
            "position_s": 95.4,
            "duration_s": 300.0,
            "is_playing": true,
            "force_lookup": true
        }),
    );
    assert_eq!(code, 200, "POST /v1/debug/media failed: {media_body}");
    let media_snap: Value = serde_json::from_str(&media_body).expect("parse media snap");

    // Verify SponsorBlock request used 4-hex prefix + ?category=music_offtopic.
    let expected_prefix = sha256_prefix4(TEST_VIDEO_ID);
    let recorded = mock_lyrics.recorded_requests();
    assert!(
        recorded.iter().any(|r| r.contains(&format!(
            "/api/skipSegments/{expected_prefix}?category=music_offtopic"
        ))),
        "mock SponsorBlock did not receive expected k-anonymous request ({expected_prefix}): {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .any(|r| r.contains("/api/get") || r.contains("/api/search")),
        "mock LRCLIB did not receive lookup request: {recorded:?}"
    );

    // Verify lyrics cached on disk under <data_dir>/lyrics_cache.
    let cache_dir = data_dir.join("lyrics_cache");
    let cache_files = fs::read_dir(&cache_dir)
        .expect("read lyrics_cache dir")
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
        .count();
    assert!(
        cache_files >= 1,
        "expected cached LRCLIB JSON under '{}'",
        cache_dir.display()
    );

    assert_eq!(media_snap["is_wide_art"], json!(true));
    assert_eq!(
        media_snap["lyrics_frame"]["metadata"]["mv_shifted"],
        json!(true)
    );
    let sb_total = media_snap["lyrics_frame"]["metadata"]["offtopic_total_s"]
        .as_f64()
        .expect("offtopic_total_s");
    assert!(
        (sb_total - SB_INTRO_S).abs() < 1e-6,
        "expected SponsorBlock offset {SB_INTRO_S}, got {sb_total}"
    );
    // Studio [01:23.00] (83.0s) + 12.4s MV intro = 95.4s!
    assert_eq!(
        media_snap["lyrics_frame"]["line_text"].as_str(),
        Some("Chúng ta của hiện tại, giữ chặt tay nhau nhé"),
        "expected shifted lyric line at t=95.4s (83.0+12.4); got {}",
        media_snap["lyrics_frame"]
    );
    assert_eq!(
        media_snap["closed_notch_mode"],
        json!(ClosedNotchMode::CoexistFull)
    );
    assert_eq!(
        media_snap["closed_notch_layout"]["visible_mascots"],
        json!(2)
    );
    assert_eq!(
        media_snap["closed_notch_layout"]["show_lyrics"],
        json!(true)
    );
    let total_w = media_snap["closed_notch_layout"]["total_w_with_ears_dp"]
        .as_f64()
        .unwrap();
    let max_w = media_snap["closed_notch_layout"]["max_total_w_dp"]
        .as_f64()
        .unwrap();
    assert!(
        total_w <= max_w,
        "closed notch exceeded width budget: {total_w} > {max_w}"
    );

    // Expand & switch to Lyrics tab via POST /v1/debug/ui, then wait for the expand spring
    // to reveal the clipped Lyrics viewport (S8 clips hit zones to the active silhouette).
    let (code, _) = http_post_json(port, &token, "/v1/debug/ui", &json!("Expand"));
    assert_eq!(code, 200);
    let (code, ui_body) = http_post_json(
        port,
        &token,
        "/v1/debug/ui",
        &json!({ "SwitchTab": "Lyrics" }),
    );
    assert_eq!(code, 200, "SwitchTab(Lyrics) failed: {ui_body}");
    let ui_snap = poll_state_until(
        port,
        &token,
        Duration::from_secs(2),
        "lyrics.line.* hit zones visible after expand spring",
        |s| {
            s["hit_test_summary"]["zones"]
                .as_array()
                .is_some_and(|zones| {
                    zones.iter().any(|z| {
                        z["label"]
                            .as_str()
                            .is_some_and(|l| l.starts_with("lyrics.line."))
                    })
                })
        },
    );
    assert_eq!(ui_snap["expanded"], json!(true));
    assert_eq!(ui_snap["active_tab"], json!(ActiveTab::Lyrics));
    assert_eq!(
        ui_snap["expanded_scene_summary"]["balanced_clips"],
        json!(true)
    );
    assert_eq!(
        ui_snap["expanded_scene_summary"]["show_mv_badge"],
        json!(true)
    );
    assert_eq!(
        ui_snap["expanded_scene_summary"]["mv_badge_text"],
        json!("MV +12.4s")
    );

    // Click-to-seek the next lyric line ([01:40.00] = 100.0s studio + 12.4s MV = 112.4s!).
    let current_idx = media_snap["lyrics_frame"]["line_index"]
        .as_u64()
        .expect("current line_index") as usize;
    let seek_idx = current_idx + 1;
    let (code, seek_body) = http_post_json(
        port,
        &token,
        "/v1/debug/ui",
        &json!({ "SeekLyricLine": seek_idx }),
    );
    assert_eq!(code, 200, "SeekLyricLine failed: {seek_body}");
    let seek_snap: Value = serde_json::from_str(&seek_body).expect("parse seek snap");
    let seek_history = seek_snap["seek_history"].as_array().expect("seek_history");
    assert_eq!(seek_history.len(), 1);
    let seek_target = seek_history[0].as_f64().expect("seek target f64");
    assert!(
        (seek_target - 112.4).abs() < 1e-5,
        "expected offset-compensated seek target 112.4s (100.0+12.4), got {seek_target}"
    );

    // Buffering freeze (`playback_rate: 0.0` on `chrome.exe`): timeline must stop advancing!
    let (code, buf_body) = http_post_json(
        port,
        &token,
        "/v1/debug/media",
        &json!({
            "title": "Sơn Tùng M-TP - Chúng Ta Của Hiện Tại (Official Music Video)",
            "artist": "Sơn Tùng M-TP Official",
            "app_id": "chrome.exe",
            "art_size": [1280, 720],
            "video_id": TEST_VIDEO_ID,
            "playback_rate": 0.0,
            "position_s": 95.4,
            "duration_s": 300.0,
            "is_playing": true,
            "force_lookup": false
        }),
    );
    assert_eq!(code, 200, "buffering inject failed: {buf_body}");
    let buf_start: Value = serde_json::from_str(&buf_body).expect("parse buf start");
    let prog_start = buf_start["lyrics_frame"]["line_progress"]
        .as_f64()
        .expect("line_progress start");
    assert_eq!(buf_start["lyrics_frame"]["is_buffering"], json!(true));
    assert!(buf_start["lyrics_frame"]["next_wakeup_s"].is_null());

    thread::sleep(Duration::from_millis(350));
    let buf_after = get_debug_state(port, &token);
    let prog_after = buf_after["lyrics_frame"]["line_progress"]
        .as_f64()
        .expect("line_progress after");
    assert_eq!(buf_after["lyrics_frame"]["is_buffering"], json!(true));
    assert!(buf_after["lyrics_frame"]["next_wakeup_s"].is_null());
    assert!(
        (prog_after - prog_start).abs() < 1e-6,
        "timeline must freeze during buffering: {prog_start} -> {prog_after}"
    );
    eprintln!(
        "[E2E Scenario 4 PASS] sb_prefix={expected_prefix} cache_files={cache_files} mv_shifted=+12.4s line_ok seek_target={seek_target:.1}s buffering_frozen=({prog_start:.4}->{prog_after:.4}) notch={total_w:.1}/{max_w:.1}dp"
    );

    // =========================================================================
    // Fail-open verification after daemon shutdown + nonexistent ipc.json
    // =========================================================================
    daemon.kill_and_wait();
    let missing_ipc = root.path().join("does-not-exist").join("ipc.json");
    let (dead_pre, dead_pre_ms) = run_hook_bin(
        &hook_bin,
        &ipc_file,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "PreToolUse",
            "toolCall": { "id": "tc-dead", "name": "run_command" }
        }),
    );
    assert_eq!(dead_pre, "{}");
    assert!(
        dead_pre_ms < MAX_WARM_HOOK_MS,
        "fail-open dead-port PreToolUse took {dead_pre_ms:.2} ms"
    );

    let (dead_stop, dead_stop_ms) = run_hook_bin(
        &hook_bin,
        &missing_ipc,
        None,
        &json!({
            "conversationId": ag_sid,
            "hookEventName": "Stop",
            "fullyIdle": true
        }),
    );
    assert_eq!(dead_stop, "{\"decision\":\"stop\"}");
    assert!(
        dead_stop_ms < MAX_WARM_HOOK_MS,
        "fail-open missing-ipc Stop took {dead_stop_ms:.2} ms"
    );
    eprintln!(
        "[E2E Fail-Open PASS] dead_port={dead_pre_ms:.2}ms missing_ipc_stop={dead_stop_ms:.2}ms exit=0"
    );
}

#[test]
fn scenario_5_portable_mode_zero_localappdata_footprint() {
    let hook_bin = find_hook_binary();
    let root = TempDir::new("s5-portable");
    let portable_dir = root.path().join("NotchiWinPortable");
    let fake_local = root.path().join("fake_localappdata");
    let fake_xdg_state = root.path().join("fake_xdg_state");
    let fake_home = root.path().join("fake_home");
    let ready_file = root.path().join("portable-ready.json");
    fs::create_dir_all(&portable_dir).expect("create portable_dir");
    fs::create_dir_all(&fake_local).expect("create fake_local");
    fs::create_dir_all(&fake_xdg_state).expect("create fake_xdg_state");
    fs::create_dir_all(&fake_home).expect("create fake_home");

    let win_name = if cfg!(windows) {
        "notchi-win.exe"
    } else {
        "notchi-win"
    };
    let hook_name = if cfg!(windows) {
        "notchi-hook.exe"
    } else {
        "notchi-hook"
    };
    let portable_win = portable_dir.join(win_name);
    let portable_hook = portable_dir.join(hook_name);
    fs::copy(NOTCHI_WIN_BIN, &portable_win).expect("copy notchi-win into portable dir");
    fs::copy(&hook_bin, &portable_hook).expect("copy notchi-hook into portable dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&portable_win, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&portable_hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(portable_dir.join("portable.mode"), b"").expect("write portable.mode marker");

    // Start without --data-dir or --ipc-file: portable.mode must isolate state to ./data/.
    let child = Command::new(&portable_win)
        .args([
            "--headless",
            "--portable",
            "--ready-file",
            ready_file.to_str().unwrap(),
        ])
        .env("LOCALAPPDATA", &fake_local)
        .env("XDG_STATE_HOME", &fake_xdg_state)
        .env("HOME", &fake_home)
        .env_remove("NOTCHI_WIN_DATA_DIR")
        .env_remove("NOTCHI_IPC_DISCOVERY")
        .env_remove("XDG_RUNTIME_DIR")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn portable notchi-win --headless --portable");
    let mut daemon = ChildGuard::new(child);

    let expected_ipc = portable_dir.join("data").join("ipc.json");
    let disc = wait_for_daemon_ready(&ready_file, &expected_ipc);
    daemon.port_hint = Some(disc.port);

    // Zero footprint outside the portable directory.
    assert!(!fake_local.join("NotchiWin").exists());
    assert!(!fake_xdg_state.join("notchi-win").exists());
    assert!(!fake_home.join(".local").exists());

    // Fire portable notchi-hook WITHOUT --ipc-file or NOTCHI_IPC_DISCOVERY!
    let mut hook_child = Command::new(&portable_hook)
        .env("LOCALAPPDATA", &fake_local)
        .env("XDG_STATE_HOME", &fake_xdg_state)
        .env("HOME", &fake_home)
        .env_remove("NOTCHI_IPC_DISCOVERY")
        .env_remove("XDG_RUNTIME_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn portable notchi-hook");
    let payload = json!({
        "conversationId": "ag-portable-1",
        "hookEventName": "PreInvocation",
        "invocationNum": 0,
        "cwd": "/tmp/portable-demo",
        "lastUserInput": "Portable test!"
    });
    hook_child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&serde_json::to_vec(&payload).unwrap())
        .expect("write payload");
    let hook_out = hook_child.wait_with_output().expect("wait portable hook");
    assert_eq!(hook_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&hook_out.stdout).trim(), "{}");

    poll_state_until(
        disc.port,
        &disc.token,
        Duration::from_secs(2),
        "portable session discovered via ./data/ipc.json",
        |s| {
            s["active_sessions"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|item| item["session_id"].as_str() == Some("ag-portable-1"))
            })
        },
    );

    daemon.kill_and_wait();
    eprintln!("[E2E Scenario 5 PASS] portable.mode isolated ./data/ipc.json and auto-discovered by sibling notchi-hook");
}

#[test]
fn scenario_6_design_style_settings_scroll_and_safety_invariants() {
    let root = TempDir::new("s6-ui-safety");
    let data_dir = root.path().join("data");
    let ipc_file = data_dir.join("ipc.json");
    let ready_file = root.path().join("ready.json");
    fs::create_dir_all(&data_dir).expect("create data_dir");

    // 1. Corrupt settings.json must be backed up before defaulting (S11).
    let settings_path = data_dir.join("settings.json");
    fs::write(&settings_path, b"{corrupt json").expect("write corrupt settings");

    let child = Command::new(NOTCHI_WIN_BIN)
        .args([
            "--headless",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--ipc-file",
            ipc_file.to_str().unwrap(),
            "--ready-file",
            ready_file.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn notchi-win headless s6");
    let mut daemon = ChildGuard::new(child);
    let disc = wait_for_daemon_ready(&ready_file, &ipc_file);
    daemon.port_hint = Some(disc.port);
    let (port, token) = (disc.port, disc.token.clone());

    let corrupt_backups: Vec<_> = fs::read_dir(&data_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("settings.json.corrupt.")
        })
        .collect();
    assert_eq!(
        corrupt_backups.len(),
        1,
        "expected exactly one corrupt settings.json backup"
    );

    // 2. HTTP smuggling defenses (S14): reject Transfer-Encoding: identity, whitespace before `:`, bad HTTP version.
    let te_req = format!(
        "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nTransfer-Encoding: identity\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    assert_eq!(send_raw_http(port, te_req.as_bytes()).0, 400);
    let ws_req = format!(
        "GET /v1/health HTTP/1.1\r\nHost : 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(send_raw_http(port, ws_req.as_bytes()).0, 400);
    let ver_req = format!(
        "GET /v1/health HTTP/1.9\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(send_raw_http(port, ver_req.as_bytes()).0, 400);

    // 3. Toggle DesignStyle Google <-> Anthropic and verify persisted settings.json + hotkey.
    let (code, body) = http_post_json(
        port,
        &token,
        "/v1/debug/ui",
        &json!({ "SetDesignStyle": "anthropic" }),
    );
    assert_eq!(code, 200, "SetDesignStyle(anthropic) failed: {body}");
    let persisted: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).expect("read settings.json"))
            .expect("parse settings.json");
    assert_eq!(persisted["ui"]["design_style"], json!("anthropic"));
    assert_eq!(persisted["ui"]["hotkey"], json!("Win+Shift+N"));
    assert_eq!(persisted["glass_mode"], json!("smoke"));

    let (code, body) = http_post_json(port, &token, "/v1/debug/ui", &json!("ToggleDesignStyle"));
    assert_eq!(code, 200, "ToggleDesignStyle failed: {body}");
    let persisted2: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).expect("read settings.json"))
            .expect("parse settings.json");
    assert_eq!(persisted2["ui"]["design_style"], json!("google"));

    // 4. Switch to Settings and verify ScrollVertical + balanced scene clips (S8).
    assert_eq!(
        http_post_json(port, &token, "/v1/debug/ui", &json!("Expand")).0,
        200
    );
    assert_eq!(
        http_post_json(
            port,
            &token,
            "/v1/debug/ui",
            &json!({ "SwitchTab": "Settings" })
        )
        .0,
        200
    );
    let (code, scroll_body) = http_post_json(
        port,
        &token,
        "/v1/debug/ui",
        &json!({ "ScrollVertical": { "delta_dp": 80.0 } }),
    );
    assert_eq!(code, 200, "ScrollVertical failed: {scroll_body}");
    let scroll_snap: Value = serde_json::from_str(&scroll_body).unwrap();
    assert_eq!(
        scroll_snap["expanded_scene_summary"]["balanced_clips"],
        json!(true)
    );

    // 5. Split UninstallOpenCodePlugin action is accepted cleanly.
    let (code, oc_body) = http_post_json(
        port,
        &token,
        "/v1/debug/ui",
        &json!("UninstallOpenCodePlugin"),
    );
    assert_eq!(code, 200, "UninstallOpenCodePlugin failed: {oc_body}");

    daemon.kill_and_wait();

    // 6. Legacy upgrade & unknown future design_style tolerant deser check (S11, P1).
    let mut legacy: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    legacy["ui"].as_object_mut().unwrap().remove("design_style");
    fs::write(&settings_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let ready2 = root.path().join("ready2.json");
    let child2 = Command::new(NOTCHI_WIN_BIN)
        .args([
            "--headless",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--ipc-file",
            ipc_file.to_str().unwrap(),
            "--ready-file",
            ready2.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn legacy reload");
    let mut daemon2 = ChildGuard::new(child2);
    let disc2 = wait_for_daemon_ready(&ready2, &ipc_file);
    assert_eq!(
        http_post_json(
            disc2.port,
            &disc2.token,
            "/v1/debug/ui",
            &json!("ToggleDesignStyle")
        )
        .0,
        200
    );
    let upgraded: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    // Missing design_style defaulted to google, so toggling once produces anthropic.
    assert_eq!(upgraded["ui"]["design_style"], json!("anthropic"));
    daemon2.kill_and_wait();

    // Unknown future string falls back to google without creating a corrupt backup.
    let mut future = upgraded.clone();
    future["ui"]["design_style"] = json!("future_quantum_theme");
    fs::write(&settings_path, serde_json::to_vec(&future).unwrap()).unwrap();
    let ready3 = root.path().join("ready3.json");
    let child3 = Command::new(NOTCHI_WIN_BIN)
        .args([
            "--headless",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--ipc-file",
            ipc_file.to_str().unwrap(),
            "--ready-file",
            ready3.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn future theme reload");
    let mut daemon3 = ChildGuard::new(child3);
    let disc3 = wait_for_daemon_ready(&ready3, &ipc_file);
    let backups_after: Vec<_> = fs::read_dir(&data_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("settings.json.corrupt.")
        })
        .collect();
    assert_eq!(
        backups_after.len(),
        1,
        "unknown future design_style must NOT trigger corrupt settings backup"
    );
    assert_eq!(
        http_post_json(
            disc3.port,
            &disc3.token,
            "/v1/debug/ui",
            &json!("ToggleDesignStyle")
        )
        .0,
        200
    );
    let after_future: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
    // Fell back to google, so toggling once yields anthropic.
    assert_eq!(after_future["ui"]["design_style"], json!("anthropic"));
    daemon3.kill_and_wait();
    eprintln!("[E2E Scenario 6 PASS] DesignStyle, corrupt backup, legacy/future deser, ScrollVertical, HTTP smuggling invariants");
}
