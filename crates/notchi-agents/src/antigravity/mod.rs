//! Google Antigravity hook installer, protojson parser, and hardened transcript tailer.

pub mod installer;
pub mod parser;
pub mod transcript;

pub use installer::{
    build_notchi_hook_entry, check_antigravity_health, ensure_safe_hook_exe, format_hook_command,
    has_stale_cli_shadow, install_antigravity_hooks, load_metadata, resolve_antigravity_paths,
    resolve_antigravity_paths_from, save_metadata, uninstall_antigravity_hooks,
    validate_hook_exe_path, workspace_hooks_path, AntigravityHealth, AntigravityInstallError,
    AntigravityPaths, HookPlatform, InstallOutcome, InstalledHookMetadata,
    FORBIDDEN_HOOK_PATH_CHARS, HOOK_TIMEOUT_SECONDS, NOTCHI_HOOK_KEY,
};
pub use parser::{
    format_hook_response, map_antigravity_tool, normalize_antigravity_payload,
    parse_antigravity_event, parse_antigravity_event_detailed, AntigravityHookPayload,
    AntigravityParseError, AntigravityToolCall, ParsedAntigravityEvent,
};
pub use transcript::{
    discover_antigravity_brain_dirs, parse_rfc3339_to_epoch_ms, validate_transcript_path,
    AntigravityUsageScanner, SubagentMarker, TranscriptDelta, TranscriptError, TranscriptTailer,
    ALLOWED_GEMINI_PRODUCTS, MAX_TRANSCRIPT_LINE_BYTES,
};
