#![forbid(unsafe_code)]

//! Pure-Rust SMTC browser detection, title normalization, LRC/word-LRC parsing,
//! disk caching, LRCLIB/NetEase/TimedText/SponsorBlock HTTP clients, and playback timeline.

/// Installs the `ring` crypto provider for `rustls` (idempotent).
#[cfg(feature = "net")]
pub fn install_crypto_provider() -> bool {
    // `rustls 0.23.49` deprecates `ring` for lacking post-quantum support,
    // but `aws-lc-rs`/`aws-lc-sys` is banned for `x86_64-pc-windows-gnu` cross-builds.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    provider.install_default().is_ok()
}

/// Computes a lowercase SHA-256 hex digest prefix probe (verifies `sha2 =0.11.3`).
pub fn sha256_prefix4(input: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(input.as_bytes());
    format!("{:02x}{:02x}", digest[0], digest[1])
}

/// Crate protocol compatibility marker.
pub fn protocol_version() -> u32 {
    notchi_protocol::PROTOCOL_VERSION
}

/// Probe function verifying `ureq` + `rustls` + `ring` + `webpki-roots` link cleanly.
#[cfg(feature = "net")]
pub fn probe_net_client() -> Result<usize, String> {
    let _ = install_crypto_provider();
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .root_certs(ureq::tls::RootCerts::WebPki)
                .build(),
        )
        .build();
    let _agent: ureq::Agent = config.into();
    Ok(webpki_roots::TLS_SERVER_ROOTS.len())
}

#[cfg(test)]
mod tests {
    use super::{protocol_version, sha256_prefix4};

    #[test]
    fn smoke_protocol_and_sha256() {
        assert_eq!(protocol_version(), 1);
        assert_eq!(sha256_prefix4("notchi-win").len(), 4);
    }

    #[cfg(feature = "net")]
    #[test]
    fn smoke_tls_agent_builder() {
        let roots = super::probe_net_client();
        assert!(roots.is_ok());
        assert!(roots.unwrap_or(0) > 0);
    }
}
