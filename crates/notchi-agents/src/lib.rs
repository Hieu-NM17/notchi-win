#![forbid(unsafe_code)]

//! Pure-Rust Antigravity hooks/transcript integration and OpenCode V1/V2
//! plugin templates, installer, and `OpenCodeDbSource` JSON usage parser.

/// Crate protocol compatibility marker.
pub fn protocol_version() -> u32 {
    notchi_protocol::PROTOCOL_VERSION
}

#[cfg(test)]
mod tests {
    use super::protocol_version;

    #[test]
    fn smoke_protocol_version() {
        assert_eq!(protocol_version(), 1);
    }
}
