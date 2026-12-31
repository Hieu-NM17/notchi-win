#![forbid(unsafe_code)]

//! Pure-`std` console hook shim (`WINDOWS_CUI`) for Antigravity and OpenCode hooks.
//!
//! Reads up to 128 KiB of protojson from `stdin`, forwards a normalized `HookEnvelope`
//! to the authenticated `127.0.0.1` loopback IPC server when reachable, emits strict
//! protojson (`{}` or `{"decision":"stop"}`) on `stdout`, and always exits `0`.

mod client;
mod hook;
mod json;

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::Instant;

use hook::Provider;

/// Maximum bytes buffered from `stdin` (128 KiB, ADR-002).
const MAX_STDIN_BYTES: usize = 131_072;

/// Maximum excess bytes drained from `stdin` to avoid hanging on infinite streams.
const MAX_DRAIN_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliArgs {
    provider: Provider,
    event: Option<String>,
    force_stop: bool,
    ipc_file: Option<PathBuf>,
    diagnose: bool,
    unknown_args: Vec<String>,
}

fn parse_cli_args<I>(args: I) -> CliArgs
where
    I: IntoIterator<Item = String>,
{
    let mut provider = Provider::Antigravity;
    let mut event = None;
    let mut force_stop = false;
    let mut ipc_file = None;
    let mut diagnose = false;
    let mut unknown_args = Vec::new();

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--stop" {
            force_stop = true;
        } else if arg == "--diagnose" {
            diagnose = true;
        } else if arg == "--event" {
            if let Some(val) = iter.next() {
                event = Some(val);
            }
        } else if let Some(val) = arg.strip_prefix("--event=") {
            event = Some(val.to_owned());
        } else if arg == "--provider" {
            if let Some(val) = iter.next() {
                if let Some(p) = Provider::parse(&val) {
                    provider = p;
                } else {
                    unknown_args.push(val);
                }
            }
        } else if let Some(val) = arg.strip_prefix("--provider=") {
            if let Some(p) = Provider::parse(val) {
                provider = p;
            } else {
                unknown_args.push(val.to_owned());
            }
        } else if arg == "--ipc-file" {
            if let Some(val) = iter.next() {
                if !val.trim().is_empty() {
                    ipc_file = Some(PathBuf::from(val));
                }
            }
        } else if let Some(val) = arg.strip_prefix("--ipc-file=") {
            if !val.trim().is_empty() {
                ipc_file = Some(PathBuf::from(val));
            }
        } else if let Some(p) = Provider::parse(&arg) {
            provider = p;
        } else {
            unknown_args.push(arg);
        }
    }

    CliArgs {
        provider,
        event,
        force_stop,
        ipc_file,
        diagnose,
        unknown_args,
    }
}

/// Reads up to `max_keep` bytes from `reader`, then drains up to `max_drain` excess
/// bytes without buffering them so pipes do not stall or blow up memory.
fn read_bounded<R: Read>(mut reader: R, max_keep: usize, max_drain: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut chunk = [0_u8; 4096];

    while kept.len() < max_keep {
        let remaining = max_keep - kept.len();
        let take = remaining.min(chunk.len());
        let Some(slice) = chunk.get_mut(..take) else {
            break;
        };
        match reader.read(slice) {
            Ok(0) => return (kept, false),
            Ok(n) => {
                if let Some(bytes) = slice.get(..n) {
                    kept.extend_from_slice(bytes);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return (kept, false),
        }
    }

    let mut truncated = false;
    let mut drained = 0_usize;
    while drained < max_drain {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                truncated = true;
                drained = drained.saturating_add(n);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (kept, truncated)
}

fn run_hook(cli: &CliArgs, stdin_bytes: &[u8], truncated: bool) -> &'static str {
    let start = Instant::now();
    let mut stderr = if cli.diagnose {
        Some(io::stderr())
    } else {
        None
    };

    if let Some(ref mut err) = stderr {
        let _ = writeln!(
            err,
            "[notchi-hook] provider={} stdin_bytes={} truncated={}",
            cli.provider.as_wire_str(),
            stdin_bytes.len(),
            truncated
        );
        if !cli.unknown_args.is_empty() {
            let _ = writeln!(err, "[notchi-hook] ignored_args={:?}", cli.unknown_args);
        }
    }

    let parsed = if truncated {
        if let Some(ref mut err) = stderr {
            let _ = writeln!(err, "[notchi-hook] skip: stdin exceeded 128 KiB");
        }
        None
    } else {
        match hook::parse_payload(stdin_bytes) {
            Ok(p) => Some(p),
            Err(parse_err) => {
                if let Some(ref mut err) = stderr {
                    let _ = writeln!(err, "[notchi-hook] parse_error: {parse_err}");
                }
                None
            }
        }
    };

    let event_name =
        hook::resolve_event_name(cli.event.as_deref(), cli.force_stop, parsed.as_ref());
    let response = hook::format_hook_response(event_name, cli.force_stop);

    if let Some(ref mut err) = stderr {
        let _ = writeln!(
            err,
            "[notchi-hook] event={event_name:?} response={response}"
        );
    }

    let Some(ref payload) = parsed else {
        return response;
    };

    if let Some(ref mut err) = stderr {
        if let Some(ref tp) = payload.transcript_path {
            let _ = writeln!(err, "[notchi-hook] transcript_path={tp}");
        }
        if let Some(ref tr) = payload.termination_reason {
            let _ = writeln!(err, "[notchi-hook] termination_reason={tr}");
        }
        if let Some(idle) = payload.fully_idle {
            let _ = writeln!(err, "[notchi-hook] fully_idle={idle}");
        }
    }

    let current_exe = std::env::current_exe().ok();
    let candidates = hook::resolve_ipc_candidates_with_exe(
        cli.ipc_file.as_deref(),
        current_exe.as_deref(),
        |key| std::env::var(key).ok(),
    );
    let (ipc_path, discovery) = match hook::load_ipc_discovery(&candidates) {
        Ok(found) => found,
        Err(reason) => {
            if let Some(ref mut err) = stderr {
                let _ = writeln!(
                    err,
                    "[notchi-hook] ipc_discovery_unavailable: {reason} (candidates={candidates:?})"
                );
            }
            return response;
        }
    };

    if let Some(ref mut err) = stderr {
        let _ = writeln!(
            err,
            "[notchi-hook] ipc_file={} port={} token=[REDACTED] started_ms={}",
            ipc_path.display(),
            discovery.port,
            discovery.started_ms
        );
    }

    if !discovery.is_provider_enabled(cli.provider) {
        if let Some(ref mut err) = stderr {
            let _ = writeln!(
                err,
                "[notchi-hook] skip: provider {} disabled in ipc.json",
                cli.provider.as_wire_str()
            );
        }
        return response;
    }

    let daemon_started_ms = (discovery.started_ms > 0).then_some(discovery.started_ms);
    let Some(envelope) = hook::build_envelope(
        cli.provider,
        event_name,
        payload,
        hook::now_unix_ms(),
        std::process::id(),
        daemon_started_ms,
    ) else {
        if let Some(ref mut err) = stderr {
            let _ = writeln!(
                err,
                "[notchi-hook] skip: missing conversationId or unsupported event {event_name:?}"
            );
        }
        return response;
    };

    let body = envelope.to_json();
    match client::post_event(discovery.port, &discovery.token, &body) {
        Ok(outcome) => {
            if let Some(ref mut err) = stderr {
                let _ = writeln!(
                    err,
                    "[notchi-hook] post_ok status={:?} line={:?} elapsed_us={}",
                    outcome.status_code,
                    outcome.status_line,
                    start.elapsed().as_micros()
                );
            }
        }
        Err(post_err) => {
            if let Some(ref mut err) = stderr {
                let _ = writeln!(
                    err,
                    "[notchi-hook] post_err={post_err} elapsed_us={}",
                    start.elapsed().as_micros()
                );
            }
        }
    }

    response
}

fn main() {
    let cli = parse_cli_args(std::env::args().skip(1));
    let (stdin_bytes, truncated) =
        read_bounded(io::stdin().lock(), MAX_STDIN_BYTES, MAX_DRAIN_BYTES);
    let response = run_hook(&cli, &stdin_bytes, truncated);

    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(response.as_bytes());
    let _ = stdout.flush();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::fs;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    const TOKEN: &str = "1111111122222222333333334444444455555555666666667777777788888888";
    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ipc_path(tag: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "notchi-hook-test-{}-{tag}-{id}.json",
            std::process::id()
        ))
    }

    #[test]
    fn parses_cli_flags_and_positionals() {
        let c1 = parse_cli_args(["antigravity".to_owned(), "--stop".to_owned()]);
        assert_eq!(c1.provider, Provider::Antigravity);
        assert!(c1.force_stop);
        assert!(!c1.diagnose);

        let c2 = parse_cli_args([
            "--provider=opencode".to_owned(),
            "--event".to_owned(),
            "Stop".to_owned(),
            "--ipc-file=/tmp/ipc.json".to_owned(),
            "--diagnose".to_owned(),
        ]);
        assert_eq!(c2.provider, Provider::OpenCode);
        assert_eq!(c2.event.as_deref(), Some("Stop"));
        assert_eq!(c2.ipc_file, Some(PathBuf::from("/tmp/ipc.json")));
        assert!(c2.diagnose);
    }

    #[test]
    fn read_bounded_keeps_exact_limit_and_drains_excess() {
        let exact = vec![b'a'; 128];
        let (kept, truncated) = read_bounded(exact.as_slice(), 128, 1024);
        assert_eq!(kept.len(), 128);
        assert!(!truncated);

        let over = vec![b'b'; 600];
        let (kept_over, truncated_over) = read_bounded(over.as_slice(), 128, 1024);
        assert_eq!(kept_over.len(), 128);
        assert!(truncated_over);

        // Simulated infinite stream stops cleanly at max_drain.
        let (kept_inf, truncated_inf) = read_bounded(io::repeat(b'z'), 64, 512);
        assert_eq!(kept_inf.len(), 64);
        assert!(truncated_inf);
    }

    #[test]
    fn end_to_end_run_hook_forwards_envelope_and_fails_open() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ipc_path = temp_ipc_path("ok");
        fs::write(
            &ipc_path,
            format!(r#"{{"v":1,"pid":9,"started_ms":555,"port":{port},"token":"{TOKEN}"}}"#),
        )
        .unwrap();

        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 2048];
            loop {
                let n = sock.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr = String::from_utf8_lossy(&buf[..pos]);
                    let cl = hdr
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + cl {
                        break;
                    }
                }
            }
            let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\n\r\n");
            let _ = sock.flush();
            String::from_utf8(buf).unwrap()
        });

        let cli = CliArgs {
            provider: Provider::Antigravity,
            event: None,
            force_stop: false,
            ipc_file: Some(ipc_path.clone()),
            diagnose: false,
            unknown_args: Vec::new(),
        };
        let payload = br#"{"conversationId":"e2e-1","hookEventName":"PreToolUse","toolCall":{"id":"t1","name":"view_file","args":{"AbsolutePath":"/a.rs"}}}"#;
        let resp = run_hook(&cli, payload, false);
        assert_eq!(resp, "{}");

        let received = handle.join().unwrap();
        let body = received.split("\r\n\r\n").nth(1).unwrap();
        let env = json::parse(body).unwrap();
        assert_eq!(
            env.get("event").and_then(json::Value::as_str),
            Some("pre_tool_use")
        );
        assert_eq!(
            env.get("tool_category").and_then(json::Value::as_str),
            Some("read")
        );
        assert_eq!(
            env.get("daemon_started_ms").and_then(json::Value::as_u64),
            Some(555)
        );
        assert_eq!(
            env.get("hook_pid").and_then(json::Value::as_u64),
            Some(u64::from(std::process::id()))
        );

        let _ = fs::remove_file(&ipc_path);

        // Missing ipc.json + Stop flag -> strict fail-open stop response.
        let stop_cli = CliArgs {
            provider: Provider::Antigravity,
            event: None,
            force_stop: true,
            ipc_file: Some(temp_ipc_path("missing")),
            diagnose: false,
            unknown_args: Vec::new(),
        };
        assert_eq!(
            run_hook(&stop_cli, b"{bad json", false),
            "{\"decision\":\"stop\"}"
        );
    }

    #[test]
    fn binary_exits_zero_on_missing_ipc_and_malformed_stdin() {
        let exe = std::env::current_exe().unwrap();
        // Locate sibling `notchi-hook` binary when built; skip gracefully only if not present.
        let hook_bin = exe.parent().and_then(|d| d.parent()).map(|d| {
            d.join(if cfg!(windows) {
                "notchi-hook.exe"
            } else {
                "notchi-hook"
            })
        });
        let Some(bin) = hook_bin.filter(|p| p.is_file()) else {
            return;
        };

        let missing = temp_ipc_path("no-daemon");
        let mut child = std::process::Command::new(&bin)
            .args(["antigravity", "--ipc-file"])
            .arg(&missing)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"{invalid").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"{}");
        assert!(output.stderr.is_empty());

        let mut stop_child = std::process::Command::new(&bin)
            .args(["antigravity", "--event", "Stop", "--ipc-file"])
            .arg(&missing)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        stop_child.stdin.take().unwrap().write_all(b"").unwrap();
        let stop_out = stop_child.wait_with_output().unwrap();
        assert!(stop_out.status.success());
        assert_eq!(stop_out.stdout, br#"{"decision":"stop"}"#);
        assert!(stop_out.stderr.is_empty());
    }
}
