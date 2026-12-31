//! OpenCode V1/V2 plugin templates, installer, event normalizer, and WAL-safe storage scanner.

pub mod installer;
pub mod parser;
pub mod plugin_templates;
pub mod storage;

pub use installer::{
    detect_opencode_api_version, install_opencode_plugin, install_opencode_plugin_with_ipc,
    legacy_appdata_warning, load_plugin_metadata, parse_opencode_version_output,
    render_plugin_template, resolve_opencode_paths, resolve_opencode_paths_from,
    save_plugin_metadata, uninstall_opencode_plugin, InstalledPluginMetadata, OpenCodeInstallError,
    OpenCodePaths, PluginInstallOutcome,
};
pub use parser::{
    is_streaming_delta_event, map_opencode_tool, normalize_opencode_event,
    should_clear_stale_permissions,
};
pub use plugin_templates::{
    effective_api_version, plugin_template_for_version, OPENCODE_PLUGIN_FILENAME,
    OPENCODE_PLUGIN_V1_JS, OPENCODE_PLUGIN_V2_JS,
};
pub use storage::{
    collect_usage_from_db, parse_v1_message_row, parse_v2_message_row,
    resolve_opencode_storage_paths, resolve_opencode_storage_paths_from, scan_legacy_storage_dir,
    OpenCodeDbSource, RawDbMessage, StorageError,
};
