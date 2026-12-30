//! Hardened fast HTTP/1.1 loopback IPC client (`127.0.0.1` only, zero DNS, zero CSRF headers).

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::time::Duration;

/// Maximum time allowed to establish the loopback TCP connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(10);

/// Maximum time allowed for reading the HTTP status line response.
pub const READ_TIMEOUT: Duration = Duration::from_millis(15);

/// Maximum time allowed for writing the HTTP request payload.
pub const WRITE_TIMEOUT: Duration = Duration::from_millis(15);

/// Maximum HTTP body bytes transmitted to `POST /v1/event` (128 KiB, ADR-002).
pub const MAX_BODY_BYTES: usize = 131_072;

/// Maximum bytes read from the daemon's HTTP response status line.
const MAX_RESPONSE_BYTES: usize = 512;

/// Outcome of a loopback HTTP `POST /v1/event` attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostOutcome {
    /// Parsed HTTP status code if the daemon sent a status line before closing/timing out.
    pub status_code: Option<u16>,
    /// Short first line of the response for `--diagnose` output.
    pub status_line: String,
}

/// Errors encountered while connecting to or writing to the loopback IPC server.
#[derive(Debug)]
pub enum ClientError {
    /// Port was zero, token format was invalid, or body exceeded [`MAX_BODY_BYTES`].
    InvalidRequest(&'static str),
    /// Socket connect, configure, or write error.
    Io(io::Error),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(msg) => write!(f, "invalid request: {msg}"),
            Self::Io(err) => write!(f, "loopback io error: {err}"),
        }
    }
}

/// Posts `json_body` strictly to `http://127.0.0.1:<port>/v1/event` with Bearer auth.
///
/// Security invariants (ADR-002):
/// - Connects strictly via `Ipv4Addr::LOCALHOST` (never DNS, never external IP).
/// - Emits `Host: 127.0.0.1:<port>`, `Authorization: Bearer <token>`,
///   `Content-Type: application/json`, `Content-Length: <n>`, `Connection: close`.
/// - Never emits `Origin`, `Referer`, or `Sec-Fetch-Site`.
pub fn post_event(port: u16, token: &str, json_body: &str) -> Result<PostOutcome, ClientError> {
    if port == 0 {
        return Err(ClientError::InvalidRequest("port is zero"));
    }
    if !is_valid_token_hex(token) {
        return Err(ClientError::InvalidRequest("invalid bearer token format"));
    }
    if json_body.len() > MAX_BODY_BYTES {
        return Err(ClientError::InvalidRequest("envelope exceeds 128 KiB"));
    }

    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(ClientError::Io)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));

    let request = build_http_request(port, token, json_body);
    stream
        .write_all(request.as_bytes())
        .map_err(ClientError::Io)?;
    let _ = stream.flush();

    Ok(read_status_line(&mut stream))
}

/// Returns `true` iff `token` is a 64-character lowercase hexadecimal 256-bit bearer token.
pub fn is_valid_token_hex(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Builds the exact HTTP/1.1 request bytes (exposed for unit testing header invariants).
pub fn build_http_request(port: u16, token: &str, json_body: &str) -> String {
    let mut req = String::with_capacity(224 + json_body.len());
    let _ = write!(
        req,
        "POST /v1/event HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n",
        json_body.len()
    );
    req.push_str(json_body);
    req
}

fn read_status_line<R: Read>(reader: &mut R) -> PostOutcome {
    let mut buf = [0_u8; MAX_RESPONSE_BYTES];
    let mut total = 0_usize;

    while total < buf.len() {
        let Some(slice) = buf.get_mut(total..) else {
            break;
        };
        match reader.read(slice) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n);
                if buf.get(..total).is_some_and(|b| b.contains(&b'\n')) {
                    break;
                }
            }
            // Early reset, timeout, or interrupt after request write is tolerated (fail-open).
            Err(_) => break,
        }
    }

    let raw = buf.get(..total).unwrap_or(&[]);
    let first_line = raw.split(|&b| b == b'\n').next().unwrap_or(&[]);
    let line_bytes = first_line.strip_suffix(b"\r").unwrap_or(first_line);
    let status_line = String::from_utf8_lossy(line_bytes).into_owned();
    let status_code = parse_http_status_code(&status_line);
    PostOutcome {
        status_code,
        status_line,
    }
}

fn parse_http_status_code(status_line: &str) -> Option<u16> {
    let mut parts = status_line.split_ascii_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let code_str = parts.next()?;
    if code_str.len() != 3 {
        return None;
    }
    code_str.parse::<u16>().ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;

    const SAMPLE_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn http_request_has_required_headers_and_zero_browser_headers() {
        let body = r#"{"v":1}"#;
        let req = build_http_request(54321, SAMPLE_TOKEN, body);
        let lower = req.to_ascii_lowercase();

        assert!(req.starts_with("POST /v1/event HTTP/1.1\r\n"));
        assert!(req.contains("\r\nHost: 127.0.0.1:54321\r\n"));
        assert!(req.contains(&format!("\r\nAuthorization: Bearer {SAMPLE_TOKEN}\r\n")));
        assert!(req.contains("\r\nContent-Type: application/json\r\n"));
        assert!(req.contains("\r\nContent-Length: 7\r\n"));
        assert!(req.contains("\r\nConnection: close\r\n"));
        assert!(req.ends_with("\r\n\r\n{\"v\":1}"));

        assert!(!lower.contains("\r\norigin:"));
        assert!(!lower.contains("\r\nreferer:"));
        assert!(!lower.contains("\r\nsec-fetch-site:"));
    }

    #[test]
    fn loopback_roundtrip_verifies_headers_body_and_latency() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = r#"{"v":1,"provider":"antigravity","session_id":"s1","event":"pre_tool_use"}"#;

        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
            let mut received = Vec::new();
            let mut tmp = [0_u8; 1024];
            let expected_marker = b"\r\n\r\n";
            loop {
                let n = sock.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                received.extend_from_slice(&tmp[..n]);
                if let Some(hdr_end) = received
                    .windows(expected_marker.len())
                    .position(|w| w == expected_marker)
                {
                    let headers = String::from_utf8_lossy(&received[..hdr_end]);
                    let cl = headers
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    if received.len() >= hdr_end + 4 + cl {
                        break;
                    }
                }
            }
            let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
            let _ = sock.flush();
            String::from_utf8(received).unwrap()
        });

        let start = Instant::now();
        let outcome = post_event(port, SAMPLE_TOKEN, body).unwrap();
        let elapsed = start.elapsed();

        let received = handle.join().unwrap();
        assert_eq!(outcome.status_code, Some(204));
        assert_eq!(outcome.status_line, "HTTP/1.1 204 No Content");
        assert!(
            elapsed < Duration::from_millis(20),
            "expected <20ms loopback latency, got {elapsed:?}"
        );

        let lower = received.to_ascii_lowercase();
        assert!(received.contains(&format!("Host: 127.0.0.1:{port}\r\n")));
        assert!(received.contains(&format!("Authorization: Bearer {SAMPLE_TOKEN}\r\n")));
        assert!(!lower.contains("origin:"));
        assert!(!lower.contains("referer:"));
        assert!(!lower.contains("sec-fetch-site:"));
        assert!(received.ends_with(body));
    }

    #[test]
    fn early_server_close_after_read_is_tolerated() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            drop(sock);
        });

        let outcome = post_event(port, SAMPLE_TOKEN, r#"{"v":1}"#);
        handle.join().unwrap();
        // Either tolerated empty response or IO reset, never panic.
        if let Ok(resp) = outcome {
            assert_eq!(resp.status_code, None);
        }
    }

    #[test]
    fn rejects_invalid_port_token_and_oversized_body() {
        assert!(matches!(
            post_event(0, SAMPLE_TOKEN, "{}"),
            Err(ClientError::InvalidRequest(_))
        ));
        assert!(matches!(
            post_event(12345, "SHORT", "{}"),
            Err(ClientError::InvalidRequest(_))
        ));
        assert!(matches!(
            post_event(12345, &SAMPLE_TOKEN.to_ascii_uppercase(), "{}"),
            Err(ClientError::InvalidRequest(_))
        ));
        let huge = "a".repeat(MAX_BODY_BYTES + 1);
        assert!(matches!(
            post_event(12345, SAMPLE_TOKEN, &huge),
            Err(ClientError::InvalidRequest(_))
        ));
    }

    #[test]
    fn closed_port_fails_fast_without_panic() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let start = Instant::now();
        let res = post_event(port, SAMPLE_TOKEN, r#"{"v":1}"#);
        assert!(res.is_err());
        assert!(start.elapsed() < Duration::from_millis(50));
    }
}
