#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use notchi_agents::{
    bytes_to_lower_hex, constant_time_eq, discovery_event_url, is_valid_discovery,
    is_valid_loopback_host, is_valid_token_hex, read_ipc_discovery, remove_ipc_discovery,
    resolve_ipc_discovery_path_from, validate_body_len, validate_header_len, validate_http_request,
    verify_bearer_header, write_ipc_discovery_atomic, IpcReject, RateLimiter, MAX_BODY_BYTES,
    MAX_HEADER_BYTES, RATE_LIMIT_BURST, RATE_LIMIT_PER_SEC,
};
use notchi_protocol::IpcDiscovery;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "notchi-agents-ipc-{label}-{}-{id}",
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

#[test]
fn constant_time_eq_matches_identical_and_rejects_diff_and_length_mismatch() {
    assert!(constant_time_eq(b"abcdef", b"abcdef"));
    assert!(constant_time_eq(b"", b""));
    assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
    assert!(!constant_time_eq(b"abc", b"abcd"));
    assert_eq!(bytes_to_lower_hex(&[0x00, 0xab, 0xff]), "00abff");
    assert!(is_valid_token_hex(&"0123456789abcdef".repeat(4)));
    assert!(!is_valid_token_hex(&"A".repeat(64)));
    assert!(!is_valid_token_hex("short"));
}

#[test]
fn bearer_header_validation_case_insensitive_scheme_and_rejects_bad_tokens() {
    let tok = "f".repeat(64);
    assert!(verify_bearer_header(Some(&format!("Bearer {tok}")), &tok));
    assert!(verify_bearer_header(Some(&format!("bearer  {tok} ")), &tok));
    assert!(!verify_bearer_header(Some(&format!("Basic {tok}")), &tok));
    assert!(!verify_bearer_header(Some("Bearer wrong"), &tok));
    assert!(!verify_bearer_header(None, &tok));
    assert!(!verify_bearer_header(Some(&format!("Bearer {tok}")), ""));
}

#[test]
fn host_header_requires_exact_127_0_0_1_port_and_rejects_localhost() {
    assert!(is_valid_loopback_host(Some("127.0.0.1:54321"), 54321));
    assert!(!is_valid_loopback_host(Some("localhost:54321"), 54321));
    assert!(!is_valid_loopback_host(Some("127.0.0.1:54322"), 54321));
    assert!(!is_valid_loopback_host(Some("127.0.0.1"), 54321));
    assert!(!is_valid_loopback_host(Some("[::1]:54321"), 54321));
    assert!(!is_valid_loopback_host(None, 54321));
}

#[test]
fn validate_http_request_accepts_valid_post_and_json_charset() {
    let tok = "c".repeat(64);
    let auth = format!("Bearer {tok}");
    let headers = [
        ("Host", "127.0.0.1:43210"),
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json; charset=utf-8"),
        ("Content-Length", "512"),
    ];
    let len = validate_http_request("POST", "/v1/event", &headers, 43210, &tok).unwrap();
    assert_eq!(len, 512);
}

#[test]
fn validate_http_request_rejects_origin_referer_sec_fetch_site_and_options() {
    let tok = "d".repeat(64);
    let auth = format!("Bearer {tok}");

    assert_eq!(
        validate_http_request("OPTIONS", "/v1/event", &[], 43210, &tok)
            .unwrap_err()
            .status()
            .0,
        403
    );
    assert_eq!(
        validate_http_request("GET", "/v1/event", &[], 43210, &tok).unwrap_err(),
        IpcReject::MethodNotAllowed
    );
    assert_eq!(
        validate_http_request("POST", "/other", &[], 43210, &tok).unwrap_err(),
        IpcReject::NotFound
    );

    for (hdr, val) in [
        ("Origin", "https://evil.example"),
        ("Origin", "chrome-extension://abcdef"),
        ("Referer", "http://127.0.0.1:43210/"),
        ("Sec-Fetch-Site", "cross-site"),
    ] {
        let headers = [
            ("Host", "127.0.0.1:43210"),
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("Content-Length", "2"),
            (hdr, val),
        ];
        assert_eq!(
            validate_http_request("POST", "/v1/event", &headers, 43210, &tok)
                .unwrap_err()
                .status()
                .0,
            403
        );
    }
}

#[test]
fn validate_http_request_rejects_chunked_duplicate_headers_wrong_ct_and_oversized_body() {
    let tok = "e".repeat(64);
    let auth = format!("Bearer {tok}");

    let chunked = [
        ("Host", "127.0.0.1:43210"),
        ("Authorization", auth.as_str()),
        ("Transfer-Encoding", "chunked"),
        ("Content-Type", "application/json"),
        ("Content-Length", "2"),
    ];
    assert_eq!(
        validate_http_request("POST", "/v1/event", &chunked, 43210, &tok)
            .unwrap_err()
            .status()
            .0,
        400
    );

    let dup_host = [
        ("Host", "127.0.0.1:43210"),
        ("Host", "localhost:43210"),
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("Content-Length", "2"),
    ];
    assert_eq!(
        validate_http_request("POST", "/v1/event", &dup_host, 43210, &tok)
            .unwrap_err()
            .status()
            .0,
        400
    );

    let wrong_ct = [
        ("Host", "127.0.0.1:43210"),
        ("Authorization", auth.as_str()),
        ("Content-Type", "text/plain"),
        ("Content-Length", "2"),
    ];
    assert_eq!(
        validate_http_request("POST", "/v1/event", &wrong_ct, 43210, &tok).unwrap_err(),
        IpcReject::UnsupportedMediaType
    );

    let too_big_str = (MAX_BODY_BYTES + 1).to_string();
    let too_big = [
        ("Host", "127.0.0.1:43210"),
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("Content-Length", too_big_str.as_str()),
    ];
    assert_eq!(
        validate_http_request("POST", "/v1/event", &too_big, 43210, &tok).unwrap_err(),
        IpcReject::PayloadTooLarge
    );

    assert!(validate_body_len(MAX_BODY_BYTES).is_ok());
    assert!(validate_body_len(MAX_BODY_BYTES + 1).is_err());
    assert!(validate_header_len(MAX_HEADER_BYTES).is_ok());
    assert!(validate_header_len(MAX_HEADER_BYTES + 1).is_err());
}

#[test]
fn rate_limiter_enforces_burst_64_and_refills_at_240_per_sec_deterministically() {
    let t0 = Instant::now();
    let mut rl = RateLimiter::new(RATE_LIMIT_PER_SEC, RATE_LIMIT_BURST, t0);
    for _ in 0..64 {
        assert!(rl.try_acquire_at(t0));
    }
    assert!(!rl.try_acquire_at(t0));

    // After 1/240 s (~4.2 ms), 1 token refills.
    let t1 = t0 + Duration::from_millis(5);
    assert!(rl.try_acquire_at(t1));
    assert!(!rl.try_acquire_at(t1));

    // After 1 s, bucket refills cleanly up to burst cap (64).
    let t2 = t1 + Duration::from_secs(1);
    assert!(rl.try_acquire_at(t2));
    assert!((rl.available_tokens() - 63.0).abs() < 1e-6);
}

#[test]
fn ipc_discovery_atomic_roundtrip_legacy_fallback_and_unix_0600_mode() {
    let tmp = TempDir::new("disc");
    let path = tmp.path().join("sub").join("ipc.json");
    let doc = IpcDiscovery {
        version: 1,
        port: 51234,
        token: "0123456789abcdef".repeat(4),
        started_ms: 1_798_649_400_000,
        pid: 4242,
        opencode_enabled: true,
        antigravity_enabled: false,
    };
    assert!(is_valid_discovery(&doc));
    assert_eq!(discovery_event_url(&doc), "http://127.0.0.1:51234/v1/event");

    write_ipc_discovery_atomic(&path, &doc).unwrap();
    let loaded = read_ipc_discovery(&path).unwrap();
    assert_eq!(loaded, doc);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    // Legacy RFC-02 shape remains readable.
    let legacy_path = tmp.path().join("legacy.json");
    let legacy_tok = "a".repeat(64);
    fs::write(
        &legacy_path,
        format!(
            r#"{{"v":1,"pid":99,"started_ms":123,"http_url":"http://127.0.0.1:55555/v1/event","http_token":"{legacy_tok}"}}"#
        ),
    )
    .unwrap();
    let legacy = read_ipc_discovery(&legacy_path).unwrap();
    assert_eq!(legacy.port, 55555);
    assert_eq!(legacy.token, legacy_tok);
}

#[test]
fn ipc_discovery_resolution_order_and_validation() {
    let vars: HashMap<&str, &str> = HashMap::from([
        ("NOTCHI_IPC_DISCOVERY", "/override/ipc.json"),
        ("LOCALAPPDATA", "/win/local"),
        ("XDG_RUNTIME_DIR", "/run/user/1000"),
    ]);
    assert_eq!(
        resolve_ipc_discovery_path_from(|k| vars.get(k).map(|v| (*v).to_string())),
        Some(PathBuf::from("/override/ipc.json"))
    );

    let win: HashMap<&str, &str> = HashMap::from([("LOCALAPPDATA", "/win/local")]);
    assert_eq!(
        resolve_ipc_discovery_path_from(|k| win.get(k).map(|v| (*v).to_string())),
        Some(PathBuf::from("/win/local/NotchiWin/ipc.json"))
    );

    let linux: HashMap<&str, &str> = HashMap::from([("XDG_RUNTIME_DIR", "/run/user/1000")]);
    assert_eq!(
        resolve_ipc_discovery_path_from(|k| linux.get(k).map(|v| (*v).to_string())),
        Some(PathBuf::from("/run/user/1000/notchi-win/ipc.json"))
    );

    let bad = IpcDiscovery {
        version: 2,
        port: 1234,
        token: "a".repeat(64),
        started_ms: 0,
        pid: 1,
        opencode_enabled: true,
        antigravity_enabled: true,
    };
    assert!(!is_valid_discovery(&bad));
}

#[test]
fn ipc_discovery_remove_is_idempotent() {
    let tmp = TempDir::new("rm");
    let path = tmp.path().join("ipc.json");
    assert!(remove_ipc_discovery(&path).is_ok());
    fs::write(&path, "{}").unwrap();
    assert!(remove_ipc_discovery(&path).is_ok());
    assert!(!path.exists());
}
