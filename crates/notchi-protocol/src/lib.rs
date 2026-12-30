#![forbid(unsafe_code)]

//! Pure-Rust shared protocol DTOs, geometry, scene graph, hit-testing,
//! Vietnamese text folding, browser stem matching, pricing rollups, and port
//! traits for `notchi-win`.

pub mod agent;
pub mod cost;
pub mod lyrics;
pub mod scene;
pub mod text;

/// Protocol schema version shared across IPC callers and daemon.
pub const PROTOCOL_VERSION: u32 = 1;

pub use agent::{
    truncate_prompt_head_tail, AgentProvider, Clock, Confidence, EmotionState, EventKind,
    HookEnvelope, HookHealth, IpcDiscovery, NotchiState, OpenCodeApiVersion, ProtocolError,
    ProviderSessionKey, SecretRedacted, SubagentInfo, SubagentStatus, ToolCategory, UsageHint,
    HOOK_ENVELOPE_VERSION, MAX_ERROR_BYTES, MAX_IPC_BODY_BYTES, MAX_TOOL_INPUT_PREVIEW_BYTES,
    PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS,
};
pub use cost::{
    CostRollup, CostWindow, ModelCostBreakdown, ModelPricing, PricingCatalog, UsageRecord,
    ACTIVITY_ONLY_LABEL,
};
pub use lyrics::{
    ActiveLyricFrame, LyricLine, LyricSource, LyricWord, LyricsMetadata, MediaCommand,
    MediaControls, MediaKind, MediaSnapshot, GLOBAL_OFFSET_MAX_DS, GLOBAL_OFFSET_MIN_DS,
    TRACK_OFFSET_MAX_DS, TRACK_OFFSET_MIN_DS,
};
pub use scene::{
    ClipShape, ColorRgba, CursorKind, FitMode, FontFamily, FrameDemand, GradientStop, HitOutcome,
    HitTestFrame, HitZone, HitZoneId, ImageBlit, NotchSilhouette, Point, Rect, RenderScene,
    ScenePrimitive, SpriteBlit, SpriteSheetId, TextAlign, TextMeasurer, TextRun,
    CLOSED_TOP_RADIUS_DP, MAX_SURFACE_HEIGHT_DP, MAX_SURFACE_WIDTH_DP, OPEN_BOTTOM_RADIUS_DP,
    OPEN_HIT_MARGIN_DP, OPEN_TOP_RADIUS_DP,
};
pub use text::{
    fold_vietnamese_ascii, is_browser_app_id, is_browser_or_pwa_app_id,
    strip_invisible_format_chars, truncate_grapheme_ellipsis, utf8_range_to_utf16_span, Utf16Span,
    BROWSER_STEMS,
};
