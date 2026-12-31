#![forbid(unsafe_code)]

//! Pure-Rust Antigravity hooks/transcript integration, OpenCode V1/V2 zero-dependency
//! ESM plugin templates and installer, `OpenCodeDbSource` JSON usage parser, and
//! loopback HTTP/1.1 IPC security validators for `notchi-win`.

pub mod antigravity;
pub mod ipc;
pub mod opencode;
pub(crate) mod util;

pub use antigravity::{
    build_notchi_hook_entry, check_antigravity_health, discover_antigravity_brain_dirs,
    ensure_safe_hook_exe, format_hook_command, format_hook_response, has_stale_cli_shadow,
    install_antigravity_hooks, load_metadata, map_antigravity_tool, normalize_antigravity_payload,
    parse_antigravity_event, parse_antigravity_event_detailed, parse_rfc3339_to_epoch_ms,
    resolve_antigravity_paths, resolve_antigravity_paths_from, save_metadata,
    uninstall_antigravity_hooks, validate_hook_exe_path, validate_transcript_path,
    workspace_hooks_path, AntigravityHealth, AntigravityHookPayload, AntigravityInstallError,
    AntigravityParseError, AntigravityPaths, AntigravityToolCall, AntigravityUsageScanner,
    HookPlatform, InstallOutcome, InstalledHookMetadata, ParsedAntigravityEvent, SubagentMarker,
    TranscriptDelta, TranscriptError, TranscriptTailer, ALLOWED_GEMINI_PRODUCTS,
    FORBIDDEN_HOOK_PATH_CHARS, HOOK_TIMEOUT_SECONDS, MAX_TRANSCRIPT_LINE_BYTES, NOTCHI_HOOK_KEY,
};
pub use ipc::{
    bytes_to_lower_hex, constant_time_eq, discovery_event_url, is_valid_discovery,
    is_valid_loopback_host, is_valid_token_hex, read_ipc_discovery, remove_ipc_discovery,
    resolve_ipc_discovery_path, resolve_ipc_discovery_path_from, validate_body_len,
    validate_header_len, validate_http_request, verify_bearer_header, write_ipc_discovery_atomic,
    IpcReject, RateLimiter, IPC_EVENT_PATH, MAX_BODY_BYTES, MAX_HEADER_BYTES, RATE_LIMIT_BURST,
    RATE_LIMIT_PER_SEC,
};
pub use opencode::{
    collect_usage_from_db, detect_opencode_api_version, effective_api_version,
    install_opencode_plugin, install_opencode_plugin_with_ipc, is_streaming_delta_event,
    legacy_appdata_warning, load_plugin_metadata, map_opencode_tool, normalize_opencode_event,
    parse_opencode_version_output, parse_v1_message_row, parse_v2_message_row,
    plugin_template_for_version, render_plugin_template, resolve_opencode_paths,
    resolve_opencode_paths_from, resolve_opencode_storage_paths,
    resolve_opencode_storage_paths_from, save_plugin_metadata, scan_legacy_storage_dir,
    should_clear_stale_permissions, uninstall_opencode_plugin, InstalledPluginMetadata,
    OpenCodeDbSource, OpenCodeInstallError, OpenCodePaths, PluginInstallOutcome, RawDbMessage,
    StorageError, OPENCODE_PLUGIN_FILENAME, OPENCODE_PLUGIN_V1_JS, OPENCODE_PLUGIN_V2_JS,
};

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
