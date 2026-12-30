//! Embedded zero-dependency OpenCode V1 and V2 ESM plugin templates.
//!
//! Because OpenCode V1 invokes every module export as a factory function while
//! OpenCode V2 requires `export default { id, setup }`, a single dual-export file
//! crashes V1 (`anomalyco/opencode#41234`). We therefore embed two strictly
//! separate, mutually exclusive vanilla JS ESM files via `include_str!`.

use notchi_protocol::OpenCodeApiVersion;

/// Zero-dependency OpenCode V1 ESM plugin (`export const NotchiWinPlugin = async (...) => ...`).
///
/// Intentionally contains NO `export default`.
pub const OPENCODE_PLUGIN_V1_JS: &str = include_str!("../../plugins/notchi-win.v1.js");

/// Zero-dependency OpenCode V2 ESM plugin (`export default { id: "notchi-win", setup }`).
///
/// Intentionally contains NO named exports and always emits `hook_pid: null` for shared daemons.
pub const OPENCODE_PLUGIN_V2_JS: &str = include_str!("../../plugins/notchi-win.v2.js");

/// Installed plugin filename inside `<config_dir>/plugins/`.
pub const OPENCODE_PLUGIN_FILENAME: &str = "notchi-win.js";

/// Returns the embedded JS plugin source for `version`.
///
/// `OpenCodeApiVersion::Unknown` defaults to V2 (current `anomalyco/opencode` release line).
pub fn plugin_template_for_version(version: OpenCodeApiVersion) -> &'static str {
    match version {
        OpenCodeApiVersion::V1 => OPENCODE_PLUGIN_V1_JS,
        OpenCodeApiVersion::V2 | OpenCodeApiVersion::Unknown => OPENCODE_PLUGIN_V2_JS,
    }
}

/// Resolves `OpenCodeApiVersion::Unknown` to the default target generation (`V2`).
pub const fn effective_api_version(version: OpenCodeApiVersion) -> OpenCodeApiVersion {
    match version {
        OpenCodeApiVersion::V1 => OpenCodeApiVersion::V1,
        OpenCodeApiVersion::V2 | OpenCodeApiVersion::Unknown => OpenCodeApiVersion::V2,
    }
}
