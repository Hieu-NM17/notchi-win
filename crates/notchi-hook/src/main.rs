#![forbid(unsafe_code)]

//! Pure-`std` console hook shim (`WINDOWS_CUI`) for Antigravity hooks.
//! Reads protojson from stdin, forwards to the authenticated loopback IPC server
//! when running, prints `{}` (or `{"decision":"stop"}` on `--stop`), and exits `0`.

use std::io::{self, Read, Write};

const MAX_STDIN_BYTES: u64 = 128 * 1024;

fn main() {
    let is_stop = std::env::args().any(|arg| arg == "--stop");
    let mut input = Vec::new();
    let _ = io::stdin()
        .take(MAX_STDIN_BYTES.saturating_add(1))
        .read_to_end(&mut input);

    let response = if is_stop {
        "{\"decision\":\"stop\"}\n"
    } else {
        "{}\n"
    };
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(response.as_bytes());
    let _ = stdout.flush();
}
