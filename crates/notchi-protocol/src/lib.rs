#![forbid(unsafe_code)]

//! Pure-Rust shared protocol DTOs, geometry, scene graph, hit-testing,
//! Vietnamese text folding, browser stem matching, and port traits for `notchi-win`.

/// Protocol schema version shared across IPC callers and daemon.
pub const PROTOCOL_VERSION: u32 = 1;

#[cfg(test)]
mod tests {
    use super::PROTOCOL_VERSION;

    #[test]
    fn protocol_version_is_one() {
        assert_eq!(PROTOCOL_VERSION, 1);
    }
}
