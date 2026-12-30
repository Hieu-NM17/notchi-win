#![forbid(unsafe_code)]

//! Pure-Rust `NotchiStateMachine`, bilingual EN+VI `EmotionEngine`, 4-bpp
//! clean-room mascot sprites, analytic `Spring`, Grass Island, and scene builder.

/// Crate protocol compatibility marker across sibling dependencies.
pub fn protocol_version() -> u32 {
    let _ = notchi_agents::protocol_version();
    let _ = notchi_lyrics::protocol_version();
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
