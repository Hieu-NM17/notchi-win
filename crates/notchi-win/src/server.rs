//! Hardened pure-`std` loopback HTTP/1.1 IPC server (ADR-002).
//!
//! - Binds strictly `127.0.0.1:0` (never `0.0.0.0` or `[::]`).
//! - Zero `tokio`: `std::thread` + `mpsc::sync_channel(512)` + `Arc<(Mutex<usize>, Condvar)>`
//!   with `max_conns = 16`.
//! - Enforces `notchi_agents::ipc` security validators: constant-time bearer auth,
//!   strict `Host: 127.0.0.1:<port>`, reject `Origin`/`Referer`/`Sec-Fetch-Site`/`OPTIONS`/
//!   `Transfer-Encoding: chunked`/duplicate critical headers, `128 KiB` body cap,
//!   and `240 req/s` (`burst = 64`) token-bucket rate limit.
//! - Writes `ipc.json` atomically (`0600` on Unix; owner+SYSTEM NTFS DACL on Windows)
//!   and removes it on clean shutdown.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notchi_agents::{
    bytes_to_lower_hex, is_valid_loopback_host, remove_ipc_discovery, validate_body_len,
    validate_header_len, validate_http_request, verify_bearer_header, write_ipc_discovery_atomic,
    IpcReject, RateLimiter, IPC_EVENT_PATH, MAX_HEADER_BYTES,
};
use notchi_protocol::{HookEnvelope, IpcDiscovery, HOOK_ENVELOPE_VERSION};
use notchi_ui::UiAction;
use serde::Serialize;
use zeroize::Zeroize;

use crate::config::current_epoch_ms;
use crate::daemon::{DaemonMessage, DebugMediaRequest};

/// Maximum concurrent loopback HTTP connections allowed at once.
pub const MAX_CONNS: usize = 16;

/// Bounded event/message queue depth (`mpsc::sync_channel`).
pub const CHANNEL_CAPACITY: usize = 512;

/// Initial socket read timeout waiting for request headers.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Socket read timeout after headers have been parsed.
const BODY_READ_TIMEOUT: Duration = Duration::from_millis(500);

/// Timeout waiting for the runtime thread to answer health/debug queries.
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// Configuration options for starting [`IpcServer`].
#[derive(Clone)]
pub struct IpcServerConfig {
    /// Discovery file path (`ipc.json`).
    pub ipc_file: PathBuf,
    /// Whether Antigravity hook ingestion is enabled.
    pub antigravity_enabled: bool,
    /// Whether OpenCode plugin ingestion is enabled.
    pub opencode_enabled: bool,
    /// Enables bearer-authenticated `/v1/debug/*` routes strictly for `--headless` E2E mode.
    pub allow_debug_routes: bool,
    /// Optional wake callback fired when an IPC event is accepted into the daemon queue.
    pub on_event: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for IpcServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IpcServerConfig")
            .field("ipc_file", &self.ipc_file)
            .field("antigravity_enabled", &self.antigravity_enabled)
            .field("opencode_enabled", &self.opencode_enabled)
            .field("allow_debug_routes", &self.allow_debug_routes)
            .field("on_event", &self.on_event.is_some())
            .finish()
    }
}

struct SharedState {
    bound_port: u16,
    token: String,
    allow_debug_routes: bool,
    tx: mpsc::SyncSender<DaemonMessage>,
    on_event: Option<Arc<dyn Fn() + Send + Sync>>,
    limiter: Mutex<RateLimiter>,
    unauth_limiter: Mutex<RateLimiter>,
    conns: (Mutex<usize>, Condvar),
}

impl Drop for SharedState {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

/// Running loopback HTTP/1.1 IPC server handle. Stops cleanly and deletes `ipc.json` on Drop.
pub struct IpcServer {
    port: u16,
    started_ms: u64,
    ipc_file: PathBuf,
    token: String,
    acl_warning: Option<String>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl IpcServer {
    /// Binds `127.0.0.1:0`, generates a 256-bit CSPRNG bearer token, writes `ipc.json`,
    /// applies OS-specific restrictive permissions, and starts the accept loop.
    pub fn start(cfg: IpcServerConfig, tx: mpsc::SyncSender<DaemonMessage>) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let bound_port = listener.local_addr()?.port();
        listener.set_nonblocking(false)?;

        let mut token_bytes = [0u8; 32];
        getrandom::getrandom(&mut token_bytes)
            .map_err(|err| io::Error::other(format!("CSPRNG failure: {err}")))?;
        let token = bytes_to_lower_hex(&token_bytes);
        token_bytes.zeroize();

        #[allow(unused_mut)]
        let mut acl_warning: Option<String> = None;
        #[cfg(windows)]
        {
            if let Some(parent) = cfg.ipc_file.parent().filter(|p| !p.as_os_str().is_empty()) {
                let _ = std::fs::create_dir_all(parent);
                if is_notchi_owned_ipc_dir(parent) {
                    match crate::platform::acl::restrict_dir_to_owner_and_system(parent) {
                        Ok(crate::platform::acl::AclOutcome::Applied) => {}
                        Ok(crate::platform::acl::AclOutcome::UnsupportedFilesystem) => {
                            acl_warning = Some(
                                "IPC folder is on FAT32/exFAT without NTFS ACLs; bearer token auth remains active"
                                    .to_owned(),
                            );
                        }
                        Err(err) => {
                            tracing::warn!(%err, dir = %parent.display(), "failed to restrict IPC parent directory ACL");
                        }
                    }
                }
            }
        }

        let started_ms = current_epoch_ms();
        let mut discovery = IpcDiscovery {
            version: 1,
            port: bound_port,
            token: token.clone(),
            started_ms,
            pid: std::process::id(),
            opencode_enabled: cfg.opencode_enabled,
            antigravity_enabled: cfg.antigravity_enabled,
        };
        let write_res = write_ipc_discovery_atomic(&cfg.ipc_file, &discovery);
        discovery.token.zeroize();
        write_res?;

        #[cfg(windows)]
        {
            match crate::platform::acl::restrict_file_to_owner_and_system(&cfg.ipc_file) {
                Ok(crate::platform::acl::AclOutcome::Applied) => {}
                Ok(crate::platform::acl::AclOutcome::UnsupportedFilesystem) => {
                    if acl_warning.is_none() {
                        acl_warning = Some(
                            "ipc.json is on FAT32/exFAT without NTFS ACLs; bearer token auth remains active"
                                .to_owned(),
                        );
                    }
                }
                Err(err) => {
                    let _ = remove_ipc_discovery(&cfg.ipc_file);
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, err));
                }
            }
        }

        let shared = Arc::new(SharedState {
            bound_port,
            token: token.clone(),
            allow_debug_routes: cfg.allow_debug_routes,
            tx,
            on_event: cfg.on_event,
            limiter: Mutex::new(RateLimiter::default()),
            unauth_limiter: Mutex::new(RateLimiter::new(60.0, 32.0, Instant::now())),
            conns: (Mutex::new(0usize), Condvar::new()),
        });

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let shared_bg = Arc::clone(&shared);
        let accept_thread = thread::Builder::new()
            .name("notchi-ipc-accept".to_owned())
            .spawn(move || accept_loop(listener, stop_bg, shared_bg))?;

        Ok(Self {
            port: bound_port,
            started_ms,
            ipc_file: cfg.ipc_file,
            token,
            acl_warning,
            stop,
            accept_thread: Some(accept_thread),
        })
    }

    /// Returns a non-fatal warning message when `ipc.json` resides on a non-ACL volume (e.g. FAT32/exFAT).
    #[allow(dead_code)]
    #[must_use]
    pub fn acl_warning(&self) -> Option<&str> {
        self.acl_warning.as_deref()
    }

    /// Returns the bound loopback port.
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Returns the daemon start timestamp written to `ipc.json`.
    #[must_use]
    pub const fn started_ms(&self) -> u64 {
        self.started_ms
    }

    /// Returns the path of the written `ipc.json` discovery file.
    #[allow(dead_code)]
    #[must_use]
    pub fn ipc_file(&self) -> &std::path::Path {
        &self.ipc_file
    }

    /// Stops the accept thread and deletes `ipc.json`.
    pub fn shutdown(&mut self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            // Wake the blocking `accept()` call with a loopback poke.
            let _ = TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], self.port)),
                Duration::from_millis(50),
            )
            .and_then(|s| s.shutdown(Shutdown::Both));
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let _ = remove_ipc_discovery(&self.ipc_file);
        self.token.zeroize();
    }
}

#[cfg(any(windows, test))]
fn is_notchi_owned_ipc_dir(dir: &std::path::Path) -> bool {
    let raw = dir.to_string_lossy();
    let trimmed = raw.trim_end_matches(['/', '\\']);
    let Some(name) = trimmed.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()) else {
        return false;
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "notchiwin" | "notchi-win" | "data" | "notchi-win-data"
    )
}

fn accept_loop(listener: TcpListener, stop: Arc<AtomicBool>, shared: Arc<SharedState>) {
    for incoming in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = incoming else {
            continue;
        };
        if stop.load(Ordering::SeqCst) {
            let _ = stream.shutdown(Shutdown::Both);
            break;
        }

        if !acquire_conn_slot(&shared.conns) {
            let mut s = stream;
            let _ = write_http_response(
                &mut s,
                503,
                "Service Unavailable",
                "application/json",
                br#"{"error":"busy"}"#,
            );
            continue;
        }

        let shared_conn = Arc::clone(&shared);
        let spawn_res = thread::Builder::new()
            .name("notchi-ipc-conn".to_owned())
            .spawn(move || {
                handle_connection(stream, &shared_conn);
                release_conn_slot(&shared_conn.conns);
            });
        if spawn_res.is_err() {
            release_conn_slot(&shared.conns);
        }
    }
}

fn acquire_conn_slot(conns: &(Mutex<usize>, Condvar)) -> bool {
    let (lock, cvar) = conns;
    let Ok(mut count) = lock.lock() else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_millis(200);
    while *count >= MAX_CONNS {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return false;
        }
        let Ok((next, timeout)) = cvar.wait_timeout(count, rem) else {
            return false;
        };
        count = next;
        if timeout.timed_out() && *count >= MAX_CONNS {
            return false;
        }
    }
    *count += 1;
    true
}

fn release_conn_slot(conns: &(Mutex<usize>, Condvar)) {
    let (lock, cvar) = conns;
    if let Ok(mut count) = lock.lock() {
        *count = count.saturating_sub(1);
        cvar.notify_one();
    }
}

fn handle_connection(mut stream: TcpStream, shared: &SharedState) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HEADER_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let (raw_headers, leftover) = match read_header_block(&mut stream) {
        Ok(res) => res,
        Err(HeaderReadError::TooLarge) => {
            let _ = write_json_error(&mut stream, 413, "Payload Too Large", "headers too large");
            return;
        }
        Err(HeaderReadError::ClosedOrIo) => return,
    };

    if validate_header_len(raw_headers.len()).is_err() {
        let _ = write_json_error(&mut stream, 413, "Payload Too Large", "headers too large");
        return;
    }

    let Ok(header_str) = std::str::from_utf8(&raw_headers) else {
        let _ = write_json_error(&mut stream, 400, "Bad Request", "non-utf8 headers");
        return;
    };

    let Some((method, path, headers)) = parse_request_head(header_str) else {
        let _ = write_json_error(&mut stream, 400, "Bad Request", "malformed request line");
        return;
    };

    let _ = stream.set_read_timeout(Some(BODY_READ_TIMEOUT));

    // Check CSRF/Host/auth using a dedicated unauthenticated limiter BEFORE consuming
    // the authenticated hook token bucket so local unauth floods cannot starve real hooks (S14).
    let (host_ok, auth_ok) = precheck_host_and_auth(&headers, shared.bound_port, &shared.token);
    if !(host_ok && auth_ok) {
        let unauth_ok = shared
            .unauth_limiter
            .lock()
            .map(|mut l| l.try_acquire())
            .unwrap_or(false);
        if !unauth_ok {
            let _ = write_json_error(&mut stream, 429, "Too Many Requests", "rate limit exceeded");
            return;
        }
    } else {
        let rate_ok = shared
            .limiter
            .lock()
            .map(|mut l| l.try_acquire())
            .unwrap_or(false);
        if !rate_ok {
            let _ = write_json_error(&mut stream, 429, "Too Many Requests", "rate limit exceeded");
            return;
        }
    }

    let clean_path = path.split('?').next().unwrap_or(path);

    // Reject duplicate Content-Type universally before route dispatch.
    if has_duplicate_header(&headers, "content-type") {
        let _ = write_json_error(
            &mut stream,
            400,
            "Bad Request",
            "duplicate Content-Type header",
        );
        return;
    }

    match (method, clean_path) {
        ("POST", IPC_EVENT_PATH) => {
            handle_event_post(&mut stream, method, clean_path, &headers, leftover, shared);
        }
        ("GET", "/v1/health") => {
            if let Err(rej) =
                validate_non_body_request(method, "GET", &headers, shared.bound_port, &shared.token)
            {
                write_reject(&mut stream, rej);
                return;
            }
            handle_health_get(&mut stream, shared);
        }
        ("GET", "/v1/debug/state") if shared.allow_debug_routes => {
            if let Err(rej) =
                validate_non_body_request(method, "GET", &headers, shared.bound_port, &shared.token)
            {
                write_reject(&mut stream, rej);
                return;
            }
            handle_debug_state_get(&mut stream, shared);
        }
        ("POST", "/v1/debug/media") if shared.allow_debug_routes => {
            handle_debug_media_post(&mut stream, &headers, leftover, shared);
        }
        ("POST", "/v1/debug/ui") if shared.allow_debug_routes => {
            handle_debug_ui_post(&mut stream, &headers, leftover, shared);
        }
        _ => {
            // Check OPTIONS/CSRF/Host/auth first, then return 404 for unknown or disabled routes
            // (including `/v1/debug/*` when `allow_debug_routes == false`).
            if let Err(rej) = validate_non_body_request(
                method,
                method,
                &headers,
                shared.bound_port,
                &shared.token,
            ) {
                write_reject(&mut stream, rej);
            } else {
                write_reject(&mut stream, IpcReject::NotFound);
            }
        }
    }
}

fn precheck_host_and_auth(
    headers: &[(&str, &str)],
    bound_port: u16,
    expected_token: &str,
) -> (bool, bool) {
    let mut host: Option<&str> = None;
    let mut authorization: Option<&str> = None;
    let mut host_dup = false;
    let mut auth_dup = false;
    for &(name, value) in headers {
        if name.eq_ignore_ascii_case("origin")
            || name.eq_ignore_ascii_case("referer")
            || name.eq_ignore_ascii_case("sec-fetch-site")
        {
            return (false, false);
        }
        if name.eq_ignore_ascii_case("host") {
            if host.is_some() {
                host_dup = true;
            }
            host = Some(value);
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.is_some() {
                auth_dup = true;
            }
            authorization = Some(value);
        }
    }
    let host_ok = !host_dup && is_valid_loopback_host(host, bound_port);
    let auth_ok = host_ok && !auth_dup && verify_bearer_header(authorization, expected_token);
    (host_ok, auth_ok)
}

fn handle_event_post(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    leftover: Vec<u8>,
    shared: &SharedState,
) {
    let content_len =
        match validate_http_request(method, path, headers, shared.bound_port, &shared.token) {
            Ok(len) => len,
            Err(rej) => {
                write_reject(stream, rej);
                return;
            }
        };
    let body = match read_exact_body(stream, leftover, content_len) {
        Ok(b) => b,
        Err(rej) => {
            write_reject(stream, rej);
            return;
        }
    };
    let envelope: HookEnvelope = match serde_json::from_slice(&body) {
        Ok(env) => env,
        Err(_) => {
            let _ = write_json_error(stream, 400, "Bad Request", "invalid HookEnvelope JSON");
            return;
        }
    };
    if envelope.v != HOOK_ENVELOPE_VERSION || envelope.session_id.trim().is_empty() {
        let _ = write_json_error(
            stream,
            400,
            "Bad Request",
            "invalid envelope version or session_id",
        );
        return;
    }

    match shared
        .tx
        .try_send(DaemonMessage::HookEvent(Box::new(envelope)))
    {
        Ok(()) => {
            if let Some(ref wake) = shared.on_event {
                wake();
            }
            let _ = write_http_response(
                stream,
                202,
                "Accepted",
                "application/json",
                br#"{"accepted":true}"#,
            );
        }
        Err(mpsc::TrySendError::Full(_)) => {
            let _ = write_json_error(stream, 429, "Too Many Requests", "event queue full");
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            let _ = write_json_error(stream, 503, "Service Unavailable", "daemon shutting down");
        }
    }
}

fn handle_health_get(stream: &mut TcpStream, shared: &SharedState) {
    let (rtx, rrx) = mpsc::sync_channel(1);
    if shared
        .tx
        .try_send(DaemonMessage::GetHealth { reply: rtx })
        .is_err()
    {
        let _ = write_json_error(stream, 503, "Service Unavailable", "daemon busy");
        return;
    }
    match rrx.recv_timeout(REPLY_TIMEOUT) {
        Ok(snap) => write_json_value(stream, 200, "OK", &snap),
        Err(_) => {
            let _ = write_json_error(stream, 503, "Service Unavailable", "health timeout");
        }
    }
}

fn handle_debug_state_get(stream: &mut TcpStream, shared: &SharedState) {
    let (rtx, rrx) = mpsc::sync_channel(1);
    if shared
        .tx
        .try_send(DaemonMessage::GetDebugState { reply: rtx })
        .is_err()
    {
        let _ = write_json_error(stream, 503, "Service Unavailable", "daemon busy");
        return;
    }
    match rrx.recv_timeout(REPLY_TIMEOUT) {
        Ok(snap) => write_json_value(stream, 200, "OK", &snap),
        Err(_) => {
            let _ = write_json_error(stream, 503, "Service Unavailable", "debug state timeout");
        }
    }
}

fn handle_debug_media_post(
    stream: &mut TcpStream,
    headers: &[(&str, &str)],
    leftover: Vec<u8>,
    shared: &SharedState,
) {
    let content_len = match validate_http_request(
        "POST",
        IPC_EVENT_PATH,
        headers,
        shared.bound_port,
        &shared.token,
    ) {
        Ok(len) => len,
        Err(rej) => {
            write_reject(stream, rej);
            return;
        }
    };
    let body = match read_exact_body(stream, leftover, content_len) {
        Ok(b) => b,
        Err(rej) => {
            write_reject(stream, rej);
            return;
        }
    };
    let req: DebugMediaRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("invalid debug media JSON: {err}");
            let _ = write_json_error(stream, 400, "Bad Request", &msg);
            return;
        }
    };
    let (rtx, rrx) = mpsc::sync_channel(1);
    if shared
        .tx
        .try_send(DaemonMessage::InjectDebugMedia {
            req: Box::new(req),
            reply: rtx,
        })
        .is_err()
    {
        let _ = write_json_error(stream, 503, "Service Unavailable", "daemon busy");
        return;
    }
    match rrx.recv_timeout(REPLY_TIMEOUT) {
        Ok(snap) => write_json_value(stream, 200, "OK", &snap),
        Err(_) => {
            let _ = write_json_error(stream, 503, "Service Unavailable", "debug media timeout");
        }
    }
}

fn handle_debug_ui_post(
    stream: &mut TcpStream,
    headers: &[(&str, &str)],
    leftover: Vec<u8>,
    shared: &SharedState,
) {
    let content_len = match validate_http_request(
        "POST",
        IPC_EVENT_PATH,
        headers,
        shared.bound_port,
        &shared.token,
    ) {
        Ok(len) => len,
        Err(rej) => {
            write_reject(stream, rej);
            return;
        }
    };
    let body = match read_exact_body(stream, leftover, content_len) {
        Ok(b) => b,
        Err(rej) => {
            write_reject(stream, rej);
            return;
        }
    };
    let action: UiAction = match serde_json::from_slice(&body) {
        Ok(a) => a,
        Err(err) => {
            let msg = format!("invalid UiAction JSON: {err}");
            let _ = write_json_error(stream, 400, "Bad Request", &msg);
            return;
        }
    };
    let (rtx, rrx) = mpsc::sync_channel(1);
    if shared
        .tx
        .try_send(DaemonMessage::DispatchDebugUi { action, reply: rtx })
        .is_err()
    {
        let _ = write_json_error(stream, 503, "Service Unavailable", "daemon busy");
        return;
    }
    match rrx.recv_timeout(REPLY_TIMEOUT) {
        Ok(Ok(snap)) => write_json_value(stream, 200, "OK", &snap),
        Ok(Err(msg)) => {
            let _ = write_json_error(stream, 400, "Bad Request", &msg);
        }
        Err(_) => {
            let _ = write_json_error(stream, 503, "Service Unavailable", "debug ui timeout");
        }
    }
}

fn validate_non_body_request(
    method: &str,
    expected_method: &str,
    headers: &[(&str, &str)],
    bound_port: u16,
    expected_token: &str,
) -> Result<(), IpcReject> {
    if method.eq_ignore_ascii_case("OPTIONS") {
        return Err(IpcReject::Forbidden(
            "OPTIONS preflight disallowed".to_owned(),
        ));
    }
    if !method.eq_ignore_ascii_case(expected_method) {
        return Err(IpcReject::MethodNotAllowed);
    }

    let mut host: Option<&str> = None;
    let mut authorization: Option<&str> = None;
    for &(name, value) in headers {
        if name.eq_ignore_ascii_case("origin") {
            return Err(IpcReject::Forbidden("Origin header rejected".to_owned()));
        }
        if name.eq_ignore_ascii_case("referer") {
            return Err(IpcReject::Forbidden("Referer header rejected".to_owned()));
        }
        if name.eq_ignore_ascii_case("sec-fetch-site") {
            return Err(IpcReject::Forbidden(
                "Sec-Fetch-Site header rejected".to_owned(),
            ));
        }
        if name.eq_ignore_ascii_case("host") {
            if host.is_some() {
                return Err(IpcReject::BadRequest("duplicate Host header".to_owned()));
            }
            host = Some(value);
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.is_some() {
                return Err(IpcReject::BadRequest(
                    "duplicate Authorization header".to_owned(),
                ));
            }
            authorization = Some(value);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(IpcReject::BadRequest(
                "Transfer-Encoding header is rejected".to_owned(),
            ));
        }
    }
    if !is_valid_loopback_host(host, bound_port) {
        return Err(IpcReject::Forbidden(
            "Host must equal 127.0.0.1:<port>".to_owned(),
        ));
    }
    if !verify_bearer_header(authorization, expected_token) {
        return Err(IpcReject::Unauthorized);
    }
    Ok(())
}

fn has_duplicate_header(headers: &[(&str, &str)], target: &str) -> bool {
    let mut seen = false;
    for &(name, _) in headers {
        if name.eq_ignore_ascii_case(target) {
            if seen {
                return true;
            }
            seen = true;
        }
    }
    false
}

enum HeaderReadError {
    TooLarge,
    ClosedOrIo,
}

fn read_header_block(stream: &mut TcpStream) -> Result<(Vec<u8>, Vec<u8>), HeaderReadError> {
    let max_total = MAX_HEADER_BYTES + 4;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if buf.len() > max_total {
            return Err(HeaderReadError::TooLarge);
        }
        // Read at most one byte past `MAX_HEADER_BYTES + 4` so oversized headers are rejected
        // without over-reading into the socket (S14).
        let remaining = (max_total + 1).saturating_sub(buf.len());
        let to_read = remaining.min(chunk.len());
        let n = match stream.read(&mut chunk[..to_read]) {
            Ok(0) => return Err(HeaderReadError::ClosedOrIo),
            Ok(n) => n,
            Err(_) => return Err(HeaderReadError::ClosedOrIo),
        };
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&buf) {
            let split = pos + 4;
            if pos > MAX_HEADER_BYTES {
                return Err(HeaderReadError::TooLarge);
            }
            let leftover = buf.split_off(split);
            buf.truncate(pos);
            return Ok((buf, leftover));
        }
        if buf.len() > max_total {
            return Err(HeaderReadError::TooLarge);
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

type ParsedRequestHead<'a> = (&'a str, &'a str, Vec<(&'a str, &'a str)>);

fn parse_request_head(raw: &str) -> Option<ParsedRequestHead<'_>> {
    let mut lines = raw.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?;
    let path = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return None;
    }

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        // RFC 9112 §5.1: reject empty names and any whitespace preceding `:` (smuggling defense).
        if name.is_empty() || name.bytes().any(|b| b.is_ascii_whitespace() || b < 0x21) {
            return None;
        }
        headers.push((name, value.trim()));
    }
    Some((method, path, headers))
}

fn read_exact_body(
    stream: &mut TcpStream,
    mut leftover: Vec<u8>,
    content_len: usize,
) -> Result<Vec<u8>, IpcReject> {
    validate_body_len(content_len)?;
    if leftover.len() > content_len {
        leftover.truncate(content_len);
        return Ok(leftover);
    }
    leftover.reserve(content_len.saturating_sub(leftover.len()));
    let mut buf = [0u8; 4096];
    while leftover.len() < content_len {
        let need = (content_len - leftover.len()).min(buf.len());
        match stream.read(&mut buf[..need]) {
            Ok(0) => {
                return Err(IpcReject::BadRequest("truncated request body".to_owned()));
            }
            Ok(n) => {
                leftover.extend_from_slice(&buf[..n]);
                validate_body_len(leftover.len())?;
            }
            Err(_) => {
                return Err(IpcReject::BadRequest("body read timed out".to_owned()));
            }
        }
    }
    Ok(leftover)
}

fn write_reject(stream: &mut TcpStream, rej: IpcReject) {
    let (code, reason) = rej.status();
    let msg = rej.to_string();
    let _ = write_json_error(stream, code, reason, &msg);
}

fn write_json_error(stream: &mut TcpStream, code: u16, reason: &str, msg: &str) -> io::Result<()> {
    let body = serde_json::json!({ "error": msg }).to_string();
    write_http_response(stream, code, reason, "application/json", body.as_bytes())
}

fn write_json_value<T: Serialize>(stream: &mut TcpStream, code: u16, reason: &str, val: &T) {
    match serde_json::to_vec(val) {
        Ok(bytes) => {
            let _ = write_http_response(stream, code, reason, "application/json", &bytes);
        }
        Err(_) => {
            let _ = write_json_error(stream, 500, "Internal Server Error", "serialization failed");
        }
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    // Emit NO Access-Control-Allow-* headers ever (ADR-002).
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    let _ = stream.flush();
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use notchi_agents::{read_ipc_discovery, MAX_BODY_BYTES};
    use notchi_protocol::{AgentProvider, Confidence, EventKind};

    fn temp_ipc_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "notchi-win-srv-test-{}-{name}-{}",
            std::process::id(),
            current_epoch_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("ipc.json")
    }

    fn send_raw_http(port: u16, req: &[u8]) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        s.write_all(req).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn ipc_server_enforces_security_and_accepts_valid_events() {
        let ipc_path = temp_ipc_path("sec");
        let (tx, rx) = mpsc::sync_channel(CHANNEL_CAPACITY);
        let mut server = IpcServer::start(
            IpcServerConfig {
                ipc_file: ipc_path.clone(),
                antigravity_enabled: true,
                opencode_enabled: true,
                allow_debug_routes: false,
                on_event: None,
            },
            tx,
        )
        .unwrap();

        let disc = read_ipc_discovery(&ipc_path).unwrap();
        let port = server.port();
        assert_eq!(disc.port, port);

        // Wrong token -> 401
        let body = serde_json::to_vec(&HookEnvelope {
            v: 1,
            provider: AgentProvider::Antigravity,
            session_id: "s1".to_owned(),
            event: EventKind::Thinking,
            ts_ms: 1000,
            cwd: None,
            model: None,
            prompt_snippet: None,
            tool_name: None,
            tool_category: None,
            tool_call_id: None,
            tool_input_summary: None,
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: Confidence::Exact,
            usage_hint: None,
        })
        .unwrap();

        let bad_tok = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            "0".repeat(64),
            body.len()
        );
        let mut req = bad_tok.into_bytes();
        req.extend_from_slice(&body);
        assert!(send_raw_http(port, &req).starts_with("HTTP/1.1 401"));

        // Origin header -> 403
        let origin_req = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://evil.example\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            disc.token,
            body.len()
        );
        let mut req = origin_req.into_bytes();
        req.extend_from_slice(&body);
        assert!(send_raw_http(port, &req).starts_with("HTTP/1.1 403"));

        // localhost Host -> 403
        let bad_host = format!(
            "POST /v1/event HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            disc.token,
            body.len()
        );
        let mut req = bad_host.into_bytes();
        req.extend_from_slice(&body);
        assert!(send_raw_http(port, &req).starts_with("HTTP/1.1 403"));

        // > 128 KiB Content-Length -> 413
        let huge = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            disc.token,
            MAX_BODY_BYTES + 1
        );
        assert!(send_raw_http(port, huge.as_bytes()).starts_with("HTTP/1.1 413"));

        // Debug route disabled when allow_debug_routes == false -> 404
        let dbg_req = format!(
            "GET /v1/debug/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, dbg_req.as_bytes()).starts_with("HTTP/1.1 404"));

        // OPTIONS preflight -> 403
        let opt_req = format!(
            "OPTIONS /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, opt_req.as_bytes()).starts_with("HTTP/1.1 403"));

        // Referer / Sec-Fetch-Site -> 403
        let ref_req = format!(
            "GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nReferer: http://evil.example/\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, ref_req.as_bytes()).starts_with("HTTP/1.1 403"));
        let sfs_req = format!(
            "GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, sfs_req.as_bytes()).starts_with("HTTP/1.1 403"));

        // Transfer-Encoding: chunked AND identity -> 400 (S14)
        let chunked_req = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, chunked_req.as_bytes()).starts_with("HTTP/1.1 400"));
        let te_identity_req = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nTransfer-Encoding: identity\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            disc.token
        );
        assert!(send_raw_http(port, te_identity_req.as_bytes()).starts_with("HTTP/1.1 400"));

        // Whitespace before `:` and unsupported HTTP version -> 400 (S14)
        let ws_hdr = format!(
            "POST /v1/event HTTP/1.1\r\nHost : 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, ws_hdr.as_bytes()).starts_with("HTTP/1.1 400"));
        let bad_ver = format!(
            "GET /v1/health HTTP/1.9\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\n\r\n",
            disc.token
        );
        assert!(send_raw_http(port, bad_ver.as_bytes()).starts_with("HTTP/1.1 400"));

        // Duplicate Content-Type -> 400
        let dup_ct_req = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            disc.token
        );
        assert!(send_raw_http(port, dup_ct_req.as_bytes()).starts_with("HTTP/1.1 400"));

        // Unauthenticated flood exhausts unauth_limiter without starving valid POST (S14).
        let spam_req = format!(
            "GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
            "f".repeat(64)
        );
        let mut saw_429 = false;
        for _ in 0..40 {
            if send_raw_http(port, spam_req.as_bytes()).starts_with("HTTP/1.1 429") {
                saw_429 = true;
            }
        }
        assert!(saw_429, "expected unauth spam to hit unauth rate limiter");

        // Valid POST /v1/event -> 202 Accepted
        let ok_hdr = format!(
            "POST /v1/event HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            disc.token,
            body.len()
        );
        let mut req = ok_hdr.into_bytes();
        req.extend_from_slice(&body);
        let resp = send_raw_http(port, &req);
        assert!(resp.starts_with("HTTP/1.1 202"), "got: {resp}");
        assert!(!resp.to_ascii_lowercase().contains("access-control-allow-"));
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            DaemonMessage::HookEvent(_)
        ));

        server.shutdown();
        assert!(!ipc_path.exists());
        let _ = std::fs::remove_dir_all(ipc_path.parent().unwrap());
    }

    #[test]
    fn notchi_owned_ipc_dir_guard_skips_shared_directories() {
        use std::path::Path;
        assert!(is_notchi_owned_ipc_dir(Path::new(
            r"C:\Users\Me\AppData\Local\NotchiWin"
        )));
        assert!(is_notchi_owned_ipc_dir(Path::new(
            "/home/me/.local/state/notchi-win"
        )));
        assert!(is_notchi_owned_ipc_dir(Path::new("/tmp/portable/data")));
        assert!(is_notchi_owned_ipc_dir(Path::new(
            "/tmp/portable/notchi-win-data"
        )));
        assert!(!is_notchi_owned_ipc_dir(Path::new(r"C:\Users\Public")));
        assert!(!is_notchi_owned_ipc_dir(Path::new(r"C:\Temp")));
        assert!(!is_notchi_owned_ipc_dir(Path::new("/")));
    }
}
