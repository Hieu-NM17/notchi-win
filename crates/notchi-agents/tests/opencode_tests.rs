#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use notchi_agents::{
    collect_usage_from_db, detect_opencode_api_version, install_opencode_plugin,
    is_streaming_delta_event, legacy_appdata_warning, load_plugin_metadata, map_opencode_tool,
    normalize_opencode_event, parse_opencode_version_output, resolve_opencode_paths_from,
    resolve_opencode_storage_paths_from, scan_legacy_storage_dir, should_clear_stale_permissions,
    uninstall_opencode_plugin, OpenCodeDbSource, OpenCodeInstallError, PluginInstallOutcome,
    RawDbMessage, StorageError, OPENCODE_PLUGIN_V1_JS, OPENCODE_PLUGIN_V2_JS,
};
use notchi_protocol::{
    AgentProvider, EventKind, HookEnvelope, IpcDiscovery, OpenCodeApiVersion, ToolCategory,
};
use serde_json::json;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "notchi-agents-oc-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

struct MockDb {
    available: bool,
    v2_schema: bool,
    v1_schema: bool,
    v2_rows: Vec<RawDbMessage>,
    v1_rows: Vec<RawDbMessage>,
}

impl OpenCodeDbSource for MockDb {
    fn is_available(&self) -> bool {
        self.available
    }
    fn has_v2_schema(&self) -> bool {
        self.v2_schema
    }
    fn has_v1_schema(&self) -> bool {
        self.v1_schema
    }
    fn read_v2_messages(&self, _since_ms: u64) -> Result<Vec<RawDbMessage>, StorageError> {
        Ok(self.v2_rows.clone())
    }
    fn read_v1_messages(&self, _since_ms: u64) -> Result<Vec<RawDbMessage>, StorageError> {
        Ok(self.v1_rows.clone())
    }
}

struct CaptureServer {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<Vec<HookEnvelope>>,
}

impl CaptureServer {
    fn stop(self) -> Vec<HookEnvelope> {
        self.stop.store(true, Ordering::Release);
        if let Ok(sock) = TcpStream::connect(("127.0.0.1", self.port)) {
            let _ = sock.shutdown(Shutdown::Both);
        }
        self.handle.join().unwrap()
    }
}

fn dedup_consecutive_retries(events: Vec<HookEnvelope>) -> Vec<HookEnvelope> {
    let mut out: Vec<HookEnvelope> = Vec::with_capacity(events.len());
    for ev in events {
        let is_retry = out.last().is_some_and(|prev| {
            prev.session_id == ev.session_id
                && prev.event == ev.event
                && prev.tool_call_id == ev.tool_call_id
        });
        if !is_retry {
            out.push(ev);
        }
    }
    out
}

fn start_capture_server(expected_token: String) -> CaptureServer {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        let mut received = Vec::new();
        while let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let conn_deadline = Instant::now() + Duration::from_secs(2);
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                match stream.read(&mut tmp) {
                    Ok(0) => break None,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break Some(pos + 4);
                        }
                    }
                    Err(err)
                        if (err.kind() == std::io::ErrorKind::Interrupted
                            || err.kind() == std::io::ErrorKind::WouldBlock)
                            && Instant::now() < conn_deadline =>
                    {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break None,
                }
            };
            let Some(hdr_end) = header_end else {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                continue;
            };
            let hdr_str = String::from_utf8_lossy(&buf[..hdr_end]).to_string();
            let mut content_len = 0usize;
            let mut auth_ok = false;
            let mut host_ok = false;
            for line in hdr_str.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("authorization") {
                        auth_ok = v.trim() == format!("Bearer {expected_token}");
                    } else if k.eq_ignore_ascii_case("host") {
                        host_ok = v.trim() == format!("127.0.0.1:{port}");
                    }
                }
            }
            assert!(auth_ok, "plugin request missing valid bearer token");
            assert!(
                host_ok,
                "plugin request used invalid Host header: {hdr_str}"
            );

            while buf.len() < hdr_end + content_len {
                match stream.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    Err(err)
                        if (err.kind() == std::io::ErrorKind::Interrupted
                            || err.kind() == std::io::ErrorKind::WouldBlock)
                            && Instant::now() < conn_deadline =>
                    {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            let body = &buf[hdr_end..hdr_end + content_len];
            let env: HookEnvelope = serde_json::from_slice(body).unwrap();
            received.push(env);

            let _ = stream.write_all(
                b"HTTP/1.1 204 No Content\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            );
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
        received
    });

    CaptureServer { port, stop, handle }
}

#[test]
fn config_path_resolution_precedence_and_never_uses_appdata() {
    let vars_appdata_only: HashMap<&str, &str> = HashMap::from([
        ("USERPROFILE", "/u"),
        ("HOME", "/msys"),
        ("APPDATA", "/u/AppData/Roaming"),
    ]);
    let p = resolve_opencode_paths_from(|k| vars_appdata_only.get(k).map(|v| (*v).to_string()))
        .unwrap();
    assert_eq!(p.config_dir, PathBuf::from("/u/.config/opencode"));
    assert_eq!(
        p.plugin_path,
        PathBuf::from("/u/.config/opencode/plugins/notchi-win.js")
    );
    assert_eq!(
        p.legacy_appdata_plugins_dir,
        Some(PathBuf::from("/u/AppData/Roaming/opencode/plugins"))
    );

    let vars_xdg: HashMap<&str, &str> =
        HashMap::from([("XDG_CONFIG_HOME", "/xdg/cfg"), ("USERPROFILE", "/u")]);
    assert_eq!(
        resolve_opencode_paths_from(|k| vars_xdg.get(k).map(|v| (*v).to_string()))
            .unwrap()
            .config_dir,
        PathBuf::from("/xdg/cfg/opencode")
    );

    let vars_override: HashMap<&str, &str> = HashMap::from([
        ("OPENCODE_CONFIG_DIR", "/override/oc"),
        ("XDG_CONFIG_HOME", "/xdg/cfg"),
    ]);
    assert_eq!(
        resolve_opencode_paths_from(|k| vars_override.get(k).map(|v| (*v).to_string()))
            .unwrap()
            .config_dir,
        PathBuf::from("/override/oc")
    );
}

#[test]
fn storage_path_resolution_channels_disable_flag_and_explicit_db() {
    let base: HashMap<&str, &str> = HashMap::from([("USERPROFILE", "/home/dev")]);
    let (db, storage) =
        resolve_opencode_storage_paths_from(|k| base.get(k).map(|v| (*v).to_string()));
    assert_eq!(
        db,
        Some(PathBuf::from("/home/dev/.local/share/opencode/opencode.db"))
    );
    assert_eq!(
        storage,
        Some(PathBuf::from("/home/dev/.local/share/opencode/storage"))
    );

    let canary: HashMap<&str, &str> =
        HashMap::from([("USERPROFILE", "/home/dev"), ("OPENCODE_CHANNEL", "canary")]);
    assert_eq!(
        resolve_opencode_storage_paths_from(|k| canary.get(k).map(|v| (*v).to_string())).0,
        Some(PathBuf::from(
            "/home/dev/.local/share/opencode/opencode-canary.db"
        ))
    );

    let disabled: HashMap<&str, &str> = HashMap::from([
        ("USERPROFILE", "/home/dev"),
        ("OPENCODE_CHANNEL", "canary"),
        ("OPENCODE_DISABLE_CHANNEL_DB", "1"),
    ]);
    assert_eq!(
        resolve_opencode_storage_paths_from(|k| disabled.get(k).map(|v| (*v).to_string())).0,
        Some(PathBuf::from("/home/dev/.local/share/opencode/opencode.db"))
    );

    let mem: HashMap<&str, &str> =
        HashMap::from([("USERPROFILE", "/home/dev"), ("OPENCODE_DB", ":memory:")]);
    assert_eq!(
        resolve_opencode_storage_paths_from(|k| mem.get(k).map(|v| (*v).to_string())).0,
        None
    );
}

#[test]
fn version_detection_parses_cli_output_and_falls_back_to_db_schema_and_v2_default() {
    assert_eq!(
        parse_opencode_version_output("opencode v1.4.2"),
        Some(OpenCodeApiVersion::V1)
    );
    assert_eq!(
        parse_opencode_version_output("2.0.1-beta.3\n"),
        Some(OpenCodeApiVersion::V2)
    );
    assert_eq!(parse_opencode_version_output("unknown"), None);

    assert_eq!(
        detect_opencode_api_version(OpenCodeApiVersion::V1, false, None),
        OpenCodeApiVersion::V1
    );

    let v1_db = MockDb {
        available: true,
        v2_schema: false,
        v1_schema: true,
        v2_rows: vec![],
        v1_rows: vec![],
    };
    assert_eq!(
        detect_opencode_api_version(OpenCodeApiVersion::Unknown, false, Some(&v1_db)),
        OpenCodeApiVersion::V1
    );

    assert_eq!(
        detect_opencode_api_version(OpenCodeApiVersion::Unknown, false, None),
        OpenCodeApiVersion::V2
    );
}

#[test]
fn install_skips_byte_equal_writes_and_cleans_legacy_singular_plugin() {
    let tmp = TempDir::new("install");
    let cfg = tmp.path().join("opencode");
    let vars: HashMap<&str, String> = HashMap::from([
        ("OPENCODE_CONFIG_DIR", cfg.to_string_lossy().into_owned()),
        (
            "LOCALAPPDATA",
            tmp.path().join("local").to_string_lossy().into_owned(),
        ),
    ]);
    let paths = resolve_opencode_paths_from(|k| vars.get(k).cloned()).unwrap();

    // Seed legacy singular plugin matching V1 template.
    fs::create_dir_all(paths.legacy_singular_plugin_path.parent().unwrap()).unwrap();
    fs::write(&paths.legacy_singular_plugin_path, OPENCODE_PLUGIN_V1_JS).unwrap();

    let first = install_opencode_plugin(&paths, OpenCodeApiVersion::V2, false).unwrap();
    assert!(matches!(
        first,
        PluginInstallOutcome::Installed {
            api_version: OpenCodeApiVersion::V2,
            removed_legacy_singular: true,
            ..
        }
    ));
    assert!(!paths.legacy_singular_plugin_path.exists());
    let meta = load_plugin_metadata(&paths.metadata_path).unwrap().unwrap();
    assert_eq!(meta.api_version, OpenCodeApiVersion::V2);
    assert_eq!(meta.sha256.len(), 64);

    // Second install must skip write (hot-reload safety).
    let second = install_opencode_plugin(&paths, OpenCodeApiVersion::V2, false).unwrap();
    assert!(matches!(
        second,
        PluginInstallOutcome::SkippedUnchanged { .. }
    ));

    // Upgrading V2 -> V1 is permitted because existing V2 hash is managed.
    let upgrade = install_opencode_plugin(&paths, OpenCodeApiVersion::V1, false).unwrap();
    assert!(matches!(
        upgrade,
        PluginInstallOutcome::Installed {
            api_version: OpenCodeApiVersion::V1,
            ..
        }
    ));
}

#[test]
fn install_and_uninstall_refuse_user_modified_file_unless_forced() {
    let tmp = TempDir::new("usermod");
    let vars: HashMap<&str, String> = HashMap::from([
        (
            "OPENCODE_CONFIG_DIR",
            tmp.path().join("oc").to_string_lossy().into_owned(),
        ),
        (
            "LOCALAPPDATA",
            tmp.path().join("local").to_string_lossy().into_owned(),
        ),
    ]);
    let paths = resolve_opencode_paths_from(|k| vars.get(k).cloned()).unwrap();
    install_opencode_plugin(&paths, OpenCodeApiVersion::V2, false).unwrap();

    fs::write(&paths.plugin_path, "// user edited this plugin").unwrap();

    let err_install = install_opencode_plugin(&paths, OpenCodeApiVersion::V2, false).unwrap_err();
    assert!(matches!(
        err_install,
        OpenCodeInstallError::UserModifiedFile { .. }
    ));

    let err_uninst = uninstall_opencode_plugin(&paths, false).unwrap_err();
    assert!(matches!(
        err_uninst,
        OpenCodeInstallError::UserModifiedFile { .. }
    ));

    // Force allows overwrite and clean removal.
    assert!(matches!(
        install_opencode_plugin(&paths, OpenCodeApiVersion::V2, true).unwrap(),
        PluginInstallOutcome::Installed { .. }
    ));
    assert!(matches!(
        uninstall_opencode_plugin(&paths, true).unwrap(),
        PluginInstallOutcome::Removed { .. }
    ));
}

#[test]
fn templates_are_mutually_exclusive_zero_dep_esm() {
    for js in [OPENCODE_PLUGIN_V1_JS, OPENCODE_PLUGIN_V2_JS] {
        assert!(!js.contains("eval("));
        assert!(!js.contains("new Function"));
        assert!(!js.contains("import("));
        assert!(js.contains("MAX_QUEUE = 128"));
        assert!(js.contains("FETCH_TIMEOUT_MS = 200"));
        assert!(js.contains("AbortSignal.timeout(FETCH_TIMEOUT_MS)"));
        assert!(js.contains("provider: \"open_code\""));
        assert!(js.contains("permission.replied"));
    }
    assert!(OPENCODE_PLUGIN_V1_JS.contains("export const NotchiWinPlugin"));
    assert!(!OPENCODE_PLUGIN_V1_JS.contains("export default"));
    assert!(OPENCODE_PLUGIN_V2_JS.contains("export default {"));
    assert!(OPENCODE_PLUGIN_V2_JS.contains("id: \"notchi-win\""));
    assert!(!OPENCODE_PLUGIN_V2_JS.contains("export const "));
    assert!(OPENCODE_PLUGIN_V2_JS.contains("hook_pid: null"));
}

#[test]
fn node_check_and_live_esm_mock_v1_plugin_posts_valid_hook_envelopes() {
    if !node_available() {
        return;
    }
    let tmp = TempDir::new("node-v1");
    let plugin_file = tmp.path().join("notchi-win.v1.mjs");
    fs::write(&plugin_file, OPENCODE_PLUGIN_V1_JS).unwrap();

    let check = Command::new("node")
        .arg("--check")
        .arg(&plugin_file)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "node --check v1 failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    let token = "a".repeat(64);
    let server = start_capture_server(token.clone());
    let port = server.port;
    let ipc_path = tmp.path().join("ipc.json");
    let disc = IpcDiscovery {
        version: 1,
        port,
        token,
        started_ms: 1_798_649_400_000,
        pid: 999,
        opencode_enabled: true,
        antigravity_enabled: true,
    };
    fs::write(&ipc_path, serde_json::to_string(&disc).unwrap()).unwrap();

    let harness = format!(
        r#"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const mod = await import(pathToFileURL({plugin_path}).href);
assert.deepEqual(Object.keys(mod), ["NotchiWinPlugin"]);
assert.equal(typeof mod.NotchiWinPlugin, "function");

const hooks = await mod.NotchiWinPlugin({{ directory: "/proj" }});
hooks.event({{ event: {{ type: "session.created", properties: {{ info: {{ id: "s1", modelID: "claude-sonnet" }} }} }} }});
hooks.event({{ event: {{ type: "session.text.delta", properties: {{ sessionID: "s1", delta: "hi" }} }} }});
hooks["tool.execute.before"]({{ sessionID: "s1", tool: "bash", callID: "c1" }}, {{ args: {{ command: "ls" }} }});
hooks["tool.execute.after"]({{ sessionID: "s1", tool: "bash", callID: "c1" }}, {{}});
hooks.event({{ event: {{ type: "permission.asked", properties: {{ sessionID: "s1", id: "p1", action: "bash", message: "Run ls?" }} }} }});
hooks.event({{ event: {{ type: "permission.replied", properties: {{ sessionID: "s1", requestID: "p1", reply: "once" }} }} }});

await new Promise((r) => setTimeout(r, 1200));
"#,
        plugin_path = serde_json::to_string(&plugin_file.to_string_lossy().to_string()).unwrap()
    );

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&harness)
        .env("NOTCHI_IPC_DISCOVERY", &ipc_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "node v1 harness failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Under heavy Windows runner load, the plugin's 200ms fetch timeout can fire
    // after the server already accepted the request, triggering one identical retry.
    let received = dedup_consecutive_retries(server.stop());
    assert_eq!(received.len(), 5);
    assert_eq!(received[0].provider, AgentProvider::OpenCode);
    assert_eq!(received[0].event, EventKind::SessionStart);
    assert_eq!(received[1].event, EventKind::PreToolUse);
    assert_eq!(received[1].tool_category, Some(ToolCategory::Exec));
    assert_eq!(received[2].event, EventKind::PostToolUse);
    assert_eq!(received[3].event, EventKind::PermissionAsked);
    assert_eq!(received[4].event, EventKind::PermissionReplied);
}

#[test]
fn node_check_and_live_esm_mock_v2_plugin_posts_valid_hook_envelopes_with_null_pid() {
    if !node_available() {
        return;
    }
    let tmp = TempDir::new("node-v2");
    let plugin_file = tmp.path().join("notchi-win.v2.mjs");
    fs::write(&plugin_file, OPENCODE_PLUGIN_V2_JS).unwrap();

    let check = Command::new("node")
        .arg("--check")
        .arg(&plugin_file)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "node --check v2 failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    let token = "b".repeat(64);
    let server = start_capture_server(token.clone());
    let port = server.port;
    let ipc_path = tmp.path().join("ipc.json");
    let disc = IpcDiscovery {
        version: 1,
        port,
        token,
        started_ms: 1_798_649_500_000,
        pid: 1001,
        opencode_enabled: true,
        antigravity_enabled: true,
    };
    fs::write(&ipc_path, serde_json::to_string(&disc).unwrap()).unwrap();

    let harness = format!(
        r#"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const mod = await import(pathToFileURL({plugin_path}).href);
assert.deepEqual(Object.keys(mod), ["default"]);
assert.equal(mod.default.id, "notchi-win");
assert.equal(typeof mod.default.setup, "function");

let toolBefore, toolAfter, permEval;
const ctx = {{
  location: {{ directory: "/repo-v2" }},
  event: {{
    subscribe: () => ({{
      async *[Symbol.asyncIterator]() {{
        yield {{ type: "session.created", properties: {{ info: {{ id: "child-1", parentID: "parent-1", agent: "coder" }} }} }};
        yield {{ type: "session.reasoning.delta", properties: {{ sessionID: "child-1", delta: "ignored" }} }};
        yield {{ type: "session.idle", properties: {{ sessionID: "child-1" }} }};
      }}
    }})
  }},
  tool: {{
    hook: (name, fn) => {{
      if (name === "execute.before") toolBefore = fn;
      if (name === "execute.after") toolAfter = fn;
      return () => {{}};
    }}
  }},
  permission: {{
    hook: (name, fn) => {{
      if (name === "evaluate") permEval = fn;
      return () => {{}};
    }}
  }}
}};

const cleanup = mod.default.setup(ctx);
toolBefore({{ sessionID: "child-1", tool: "read", callID: "t1" }}, {{ args: {{ path: "a.rs" }} }});
toolAfter({{ sessionID: "child-1", tool: "read", callID: "t1" }}, {{}});
const permObj = {{ sessionID: "child-1", id: "pm1", action: "bash", effect: "ask", message: "Approve?" }};
permEval(permObj);
assert.equal(permObj.effect, "ask");

await new Promise((r) => setTimeout(r, 1200));
cleanup();
"#,
        plugin_path = serde_json::to_string(&plugin_file.to_string_lossy().to_string()).unwrap()
    );

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&harness)
        .env("NOTCHI_IPC_DISCOVERY", &ipc_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "node v2 harness failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // See V1 test comment: collapse identical consecutive timeout-retry deliveries.
    let received = dedup_consecutive_retries(server.stop());
    assert_eq!(received.len(), 5);
    for env in &received {
        assert_eq!(env.provider, AgentProvider::OpenCode);
        assert_eq!(env.hook_pid, None);
    }
    assert!(received
        .iter()
        .any(|e| e.event == EventKind::SessionStart && e.subagent.is_some()));
    assert!(received.iter().any(|e| e.event == EventKind::SessionIdle));
    assert!(received.iter().any(|e| e.event == EventKind::PreToolUse));
    assert!(received.iter().any(|e| e.event == EventKind::PostToolUse));
    assert!(received
        .iter()
        .any(|e| e.event == EventKind::PermissionAsked));
}

#[test]
fn node_v2_plugin_ring_buffer_survives_dead_ipc_without_throwing() {
    if !node_available() {
        return;
    }
    let tmp = TempDir::new("node-dead");
    let plugin_file = tmp.path().join("notchi-win.v2.mjs");
    fs::write(&plugin_file, OPENCODE_PLUGIN_V2_JS).unwrap();
    let missing_ipc = tmp.path().join("does-not-exist.json");

    let harness = format!(
        r#"
import {{ pathToFileURL }} from "node:url";
const mod = await import(pathToFileURL({plugin_path}).href);
let before;
const cleanup = mod.default.setup({{
  tool: {{ hook: (n, fn) => {{ if (n === "execute.before") before = fn; }} }}
}});
for (let i = 0; i < 200; i++) {{
  before({{ sessionID: "s1", tool: "bash", callID: "c" + i }}, {{ args: {{ i }} }});
}}
await new Promise((r) => setTimeout(r, 150));
cleanup();
"#,
        plugin_path = serde_json::to_string(&plugin_file.to_string_lossy().to_string()).unwrap()
    );
    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&harness)
        .env("NOTCHI_IPC_DISCOVERY", &missing_ipc)
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn opencode_event_normalizer_covers_v1_and_v2_events_and_skips_deltas() {
    assert!(is_streaming_delta_event("session.text.delta"));
    assert_eq!(map_opencode_tool("edit"), ToolCategory::Write);
    assert_eq!(map_opencode_tool("bash"), ToolCategory::Exec);

    let delta = json!({"type": "session.text.delta", "properties": {"sessionID": "s1"}});
    assert!(normalize_opencode_event(&delta, 10, None, true, Some(77)).is_none());

    let child = json!({
        "type": "session.created",
        "properties": { "info": { "id": "sub-1", "parentID": "root-1", "agent": "researcher" } }
    });
    let env = normalize_opencode_event(&child, 20, Some("/cwd"), true, Some(77)).unwrap();
    assert_eq!(env.provider, AgentProvider::OpenCode);
    assert_eq!(env.event, EventKind::SessionStart);
    assert_eq!(env.hook_pid, None); // shared V2 daemon forces None
    assert_eq!(env.subagent.unwrap().parent_id.as_deref(), Some("root-1"));

    let perm = json!({
        "type": "permission.updated",
        "properties": { "sessionID": "s1", "id": "req-1", "permission": "bash", "message": "ok?" }
    });
    let penv = normalize_opencode_event(&perm, 30, None, false, Some(77)).unwrap();
    assert_eq!(penv.event, EventKind::PermissionAsked);
    assert_eq!(penv.hook_pid, Some(77));

    let usage = json!({
        "type": "session.usage.updated",
        "properties": { "sessionID": "s1", "cost": 0.04, "tokens": { "input": 100, "output": 50, "cache": { "read": 10, "write": 5 } } }
    });
    let uenv = normalize_opencode_event(&usage, 40, None, true, None).unwrap();
    assert_eq!(uenv.usage_hint.unwrap().total_tokens(), 165);
}

#[test]
fn stale_permission_clearing_rules_match_adr_004() {
    for ev in [
        EventKind::PermissionReplied,
        EventKind::PostToolUse,
        EventKind::SessionIdle,
        EventKind::Stop,
        EventKind::PromptSubmit,
        EventKind::SessionEnd,
    ] {
        assert!(
            should_clear_stale_permissions(ev),
            "{ev:?} must clear stale permissions"
        );
    }
    assert!(!should_clear_stale_permissions(EventKind::Thinking));
    assert!(!should_clear_stale_permissions(EventKind::PermissionAsked));
}

#[test]
fn storage_parses_v2_and_v1_raw_json_dedupes_and_handles_malformed_rows() {
    let v2 = MockDb {
        available: true,
        v2_schema: true,
        v1_schema: false,
        v2_rows: vec![
            RawDbMessage {
                id: "m1".to_string(),
                session_id: Some("s1".to_string()),
                row_type: Some("assistant".to_string()),
                time_created_ms: 1000,
                data_json: r#"{"model":{"providerID":"anthropic","id":"claude-sonnet-4"},"cost":0.12,"tokens":{"input":1000,"output":200,"reasoning":50,"cache":{"read":100,"write":20}}}"#.to_string(),
            },
            // Duplicate message ID should be deduplicated.
            RawDbMessage {
                id: "m1".to_string(),
                session_id: Some("s1".to_string()),
                row_type: Some("assistant".to_string()),
                time_created_ms: 1000,
                data_json: r#"{"cost":99.0}"#.to_string(),
            },
            // Non-assistant row ignored.
            RawDbMessage {
                id: "m2".to_string(),
                session_id: Some("s1".to_string()),
                row_type: Some("user".to_string()),
                time_created_ms: 1001,
                data_json: r#"{"role":"user"}"#.to_string(),
            },
            // Malformed JSON ignored safely.
            RawDbMessage {
                id: "m3".to_string(),
                session_id: Some("s1".to_string()),
                row_type: Some("assistant".to_string()),
                time_created_ms: 1002,
                data_json: "{bad".to_string(),
            },
        ],
        v1_rows: vec![],
    };
    let recs = collect_usage_from_db(&v2, 0).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].model.as_deref(), Some("anthropic/claude-sonnet-4"));
    assert_eq!(recs[0].output_tokens, 250);
    assert_eq!(recs[0].cache_read_tokens, 100);
    assert_eq!(recs[0].reported_cost_usd, Some(0.12));

    let v1 = MockDb {
        available: true,
        v2_schema: false,
        v1_schema: true,
        v2_rows: vec![],
        v1_rows: vec![RawDbMessage {
            id: "v1-m1".to_string(),
            session_id: None,
            row_type: None,
            time_created_ms: 2000,
            data_json: r#"{"role":"assistant","sessionID":"sv1","providerID":"openai","modelID":"gpt-4o","tokens":{"input":500,"output":100},"cost":0.01}"#.to_string(),
        }],
    };
    let v1_recs = collect_usage_from_db(&v1, 0).unwrap();
    assert_eq!(v1_recs.len(), 1);
    assert_eq!(v1_recs[0].session_id, "sv1");
    assert_eq!(v1_recs[0].model.as_deref(), Some("openai/gpt-4o"));
}

#[test]
fn legacy_storage_json_scanner_walks_messages_skips_symlinks_and_corrupt_json() {
    let tmp = TempDir::new("legacy-store");
    let msg_dir = tmp.path().join("message").join("ses_1");
    fs::create_dir_all(&msg_dir).unwrap();
    fs::write(
        msg_dir.join("msg_1.json"),
        r#"{"role":"assistant","sessionID":"ses_1","modelID":"deepseek-v3","tokens":{"input":200,"output":40},"cost":0.002}"#,
    )
    .unwrap();
    fs::write(msg_dir.join("corrupt.json"), "{nope").unwrap();

    #[cfg(unix)]
    {
        let external = tmp.path().join("outside.json");
        fs::write(
            &external,
            r#"{"role":"assistant","sessionID":"evil","tokens":{"input":999}}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&external, msg_dir.join("sym.json")).unwrap();
    }

    let scanned = scan_legacy_storage_dir(tmp.path()).unwrap();
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].message_id.as_deref(), Some("msg_1"));
    assert_eq!(scanned[0].model.as_deref(), Some("deepseek-v3"));
}

#[test]
fn legacy_appdata_warning_reports_existing_dir_without_writing() {
    let tmp = TempDir::new("appdata");
    let appdata_plugins = tmp.path().join("Roaming").join("opencode").join("plugins");
    fs::create_dir_all(&appdata_plugins).unwrap();

    let vars: HashMap<&str, String> = HashMap::from([
        (
            "USERPROFILE",
            tmp.path().join("u").to_string_lossy().into_owned(),
        ),
        (
            "APPDATA",
            tmp.path().join("Roaming").to_string_lossy().into_owned(),
        ),
    ]);
    let paths = resolve_opencode_paths_from(|k| vars.get(k).cloned()).unwrap();
    assert_eq!(
        legacy_appdata_warning(&paths),
        Some(appdata_plugins.clone())
    );
    // Installing never writes into %APPDATA%.
    install_opencode_plugin(&paths, OpenCodeApiVersion::V2, false).unwrap();
    assert!(!appdata_plugins.join("notchi-win.js").exists());
}

#[test]
fn portable_custom_ipc_plugin_installs_passes_node_check_and_uninstalls() {
    let tmp = TempDir::new("portable-ipc");
    let vars: HashMap<&str, String> = HashMap::from([(
        "OPENCODE_CONFIG_DIR",
        tmp.path().join("cfg").to_string_lossy().into_owned(),
    )]);
    let paths = resolve_opencode_paths_from(|k| vars.get(k).cloned()).unwrap();
    let custom_ipc = tmp.path().join("portable-data").join("ipc.json");

    let out = notchi_agents::install_opencode_plugin_with_ipc(
        &paths,
        OpenCodeApiVersion::V2,
        false,
        Some(&custom_ipc),
    )
    .unwrap();
    let sha = match out {
        PluginInstallOutcome::Installed { sha256, .. } => sha256,
        other => panic!("expected Installed, got {other:?}"),
    };
    let rendered = fs::read_to_string(&paths.plugin_path).unwrap();
    let expected_lit = serde_json::to_string(&custom_ipc.to_string_lossy().into_owned()).unwrap();
    assert!(rendered.contains(&format!("const CUSTOM_IPC_DISCOVERY = {expected_lit};")));
    assert_eq!(
        load_plugin_metadata(&paths.metadata_path)
            .unwrap()
            .unwrap()
            .sha256,
        sha
    );

    if node_available() {
        let check = Command::new("node")
            .arg("--check")
            .arg(&paths.plugin_path)
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "node --check failed for portable plugin: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    assert!(matches!(
        uninstall_opencode_plugin(&paths, false).unwrap(),
        PluginInstallOutcome::Removed { .. }
    ));
}
