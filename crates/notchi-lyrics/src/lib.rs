#![forbid(unsafe_code)]

//! Pure-Rust SMTC browser detection, title normalization, LRC/word-LRC parsing,
//! disk caching, LRCLIB/NetEase/TimedText/SponsorBlock HTTP clients, and playback timeline.
//!
//! Portions adapted from `toolbykien/NotchNeik` (MIT License, commit `3a256b68`).

pub mod cache;
pub mod error;
pub mod http;
pub mod lookup;
pub mod lrc;
pub mod lrclib;
pub mod netease;
pub mod normalize;
pub mod nowplaying;
pub mod ports;
pub mod sponsorblock;
pub mod timedtext;
pub mod timeline;

pub use cache::{
    compute_cache_key, default_cache_dir, CacheConfig, CacheEntry, DiskCacheStore,
    InMemoryCacheStore, LyricsCacheStore, UserOffsets,
};
pub use error::{CacheError, HttpError, LyricsError, ParseError};
#[cfg(feature = "net")]
pub use http::UreqTransport;
pub use http::{
    CircuitBreaker, HttpBytesResponse, HttpRequestOptions, HttpResponse, HttpTransport,
    RateLimiter, RedirectPolicy, SplitMix64, UreqTransportConfig,
};
pub use lookup::{LookupRequest, LookupResult, LyricsConfig, LyricsService};
pub use lrc::{
    insert_instrumental_breaks, merge_translation_lrc, parse_lrc, parse_lyricsfile_yaml,
    parse_plain_lyrics, parse_yrc, scale_timing, ParsedLyrics,
};
pub use lrclib::{LrclibClient, LrclibFetch, LrclibRecord, LrclibV2Summary};
pub use netease::{fetch_netease_lyrics, NetEaseResult};
pub use normalize::{
    clean_channel_name, normalize_query, score_candidate, strip_noise_brackets, NormalizedQuery,
    SpeedVariant, TitleHypothesis,
};
pub use nowplaying::{
    is_browser, is_browser_app_id, is_browser_or_pwa_app_id, is_pwa_app_id, is_wide_art,
    make_track_key, media_kind, pick_window, playback_rate, site_from_window_title,
    strip_invisible_format_chars, worth_lookup, MediaSite, WindowCandidate, BROWSER_STEMS,
    MIN_SONG_S, VIDEO_ART_RATIO,
};
pub use ports::{
    LyricsClock, MediaBackend, NoopVideoIdResolver, NoopWindowLocator, SystemClock, VideoIdHint,
    VideoIdResolver, WindowLocator,
};
pub use sponsorblock::{
    build_skip_segments_url, fetch_offtopic_segments, is_valid_video_id, lyrics_look_mv_timed,
    parse_offtopic_segments, sha256_prefix4, shift_timestamp, should_apply_offtopic_to_lyrics,
    total_offtopic_s,
};
pub use timedtext::{
    build_timedtext_url, fetch_timedtext_json3, parse_json3_captions, TimedTextFetch,
};
pub use timeline::{LyricClock, PendingSeek, PlaybackTimeline, Timeline};

/// Installs the `ring` crypto provider for `rustls` (idempotent).
#[cfg(feature = "net")]
pub fn install_crypto_provider() -> bool {
    // `rustls 0.23.49` deprecates `ring` for lacking post-quantum support,
    // but `aws-lc-rs`/`aws-lc-sys` is banned for `x86_64-pc-windows-gnu` cross-builds.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    provider.install_default().is_ok()
}

/// Crate protocol compatibility marker.
#[must_use]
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
