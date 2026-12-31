//! Unified 8-state priority-derived `NotchiStateMachine` and multi-session store.
//!
//! Priority order (ADR-006):
//! `WaitingPermission` (OpenCode `permission.asked`, with stale-clear escapes)
//! > `AskingQuestion` (deterministic `ask_question`)
//! > `Compacting` (`180 s` watchdog)
//! > `Reading` (`5 s..60 s` hysteresis)
//! > `Working`
//! > `Thinking`
//! > `Idle`
//! > `Sleeping` (`300 s` decay, configurable `SleepRetirement`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use notchi_protocol::{
    AgentProvider, EventKind, HookEnvelope, NotchiState, ProviderSessionKey, SubagentInfo,
    SubagentStatus, ToolCategory,
};
use serde::{Deserialize, Serialize};

use crate::sprites::{default_hue_slot, SpriteSheet};

pub const SYNC_DEBOUNCE_S: f64 = 0.100;
pub const MIN_NON_PRIORITY_DWELL_S: f64 = 0.250;
pub const READING_MIN_HOLD_S: f64 = 5.0;
pub const READING_MAX_HOLD_S: f64 = 60.0;
pub const COMPACTING_MAX_HOLD_S: f64 = 180.0;
pub const SLEEP_DELAY_S: f64 = 300.0;
pub const LONG_WAIT_HINT_S: f64 = 15.0;
pub const PERMISSION_STALE_S: f64 = 1800.0; // 30 min UI stale badge
pub const SUBAGENT_SETTLE_GRACE_S: f64 = 2.0;
pub const SUBAGENT_STALE_REAP_S: f64 = 900.0; // 15 min idle reap
pub const PENDING_SESSION_START_TTL_S: f64 = 600.0;
pub const LAUNCH_WAVE_DURATION_S: f64 = 2.6;
pub const MAX_ACTIVITY_ENTRIES: usize = 64;
pub const PROCESS_MISS_LIMIT: u8 = 2;

/// Sleep-retirement presets after entering `Sleeping`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SleepRetirement {
    Min30,
    Hour1,
    #[default]
    Hour2,
    Hour5,
    Hour12,
    Hour24,
    Never,
}

impl SleepRetirement {
    /// Preset list for Settings chips.
    pub const ALL: [Self; 7] = [
        Self::Min30,
        Self::Hour1,
        Self::Hour2,
        Self::Hour5,
        Self::Hour12,
        Self::Hour24,
        Self::Never,
    ];

    /// Short UI chip label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Min30 => "30m",
            Self::Hour1 => "1h",
            Self::Hour2 => "2h",
            Self::Hour5 => "5h",
            Self::Hour12 => "12h",
            Self::Hour24 => "24h",
            Self::Never => "Off",
        }
    }

    /// Retirement age in seconds, or `None` when disabled (`Never`).
    pub const fn duration_s(self) -> Option<f64> {
        match self {
            Self::Min30 => Some(1_800.0),
            Self::Hour1 => Some(3_600.0),
            Self::Hour2 => Some(7_200.0),
            Self::Hour5 => Some(18_000.0),
            Self::Hour12 => Some(43_200.0),
            Self::Hour24 => Some(86_400.0),
            Self::Never => None,
        }
    }
}

/// Kind of entry in a session's ring-buffer Activity Feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityKind {
    Prompt,
    Tool {
        name: String,
        category: ToolCategory,
        active: bool,
        failed: bool,
    },
    AssistantReply,
    Subagent {
        subagent_id: String,
        role: String,
        status: SubagentStatus,
    },
    PermissionAlert {
        req_id: String,
        stale: bool,
    },
    QuestionPrompt {
        q_id: String,
    },
    Error,
}

/// Single timestamped entry in the per-session live activity ring buffer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub id: u64,
    pub ts_ms: u64,
    pub kind: ActivityKind,
    pub summary: String,
}

/// Tracked child subagent or swarm worker nested inside a parent session.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackedSubagent {
    pub info: SubagentInfo,
    pub last_event_mono_s: f64,
    pub finished_mono_s: Option<f64>,
    pub displayed_task: NotchiState,
    pub summary: String,
    pub has_alert: bool,
}

/// Pending OpenCode permission gate or Antigravity question metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingRequest {
    pub req_id: String,
    pub summary: String,
    pub opened_mono_s: f64,
}

/// Complete tracked state for one coding-agent session (`Antigravity` or `OpenCode`).
#[derive(Clone, Debug, PartialEq)]
pub struct SessionRecord {
    pub key: ProviderSessionKey,
    pub workspace_label: String,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub model: Option<String>,
    pub hue_slot: u8,
    pub hook_pid: Option<u32>,
    pub process_misses: u8,
    /// `true` once real content (prompt/tool/reply) arrived after `SessionStart`.
    pub surfaced: bool,
    pub is_processing: bool,
    pub pending_permissions: BTreeMap<String, PendingRequest>,
    pub pending_questions: BTreeMap<String, PendingRequest>,
    pub active_reads: BTreeMap<String, f64>,
    pub active_execs: BTreeMap<String, f64>,
    pub compact_since_mono_s: Option<f64>,
    pub latest_read_start_mono_s: Option<f64>,
    pub last_activity_mono_s: f64,
    pub last_transcript_mono_s: f64,
    pub slept_since_mono_s: Option<f64>,
    pub long_wait_hint: bool,
    pub derived_state: NotchiState,
    pub displayed_state: NotchiState,
    pub displayed_since_mono_s: f64,
    pub pending_visual_state: Option<(NotchiState, f64)>,
    pub activity: VecDeque<ActivityEntry>,
    pub subagents: BTreeMap<String, TrackedSubagent>,
    pub tool_calls_today: u32,
    pub last_error: Option<String>,
    next_entry_id: u64,
}

impl SessionRecord {
    fn new(key: ProviderSessionKey, now_mono_s: f64) -> Self {
        let is_opencode = key.provider == AgentProvider::OpenCode;
        let hue_slot = default_hue_slot(&key.session_id, is_opencode);
        let fallback_label = shorten_id(&key.session_id);
        Self {
            key,
            workspace_label: fallback_label,
            cwd: None,
            git_branch: None,
            model: None,
            hue_slot,
            hook_pid: None,
            process_misses: 0,
            surfaced: false,
            is_processing: false,
            pending_permissions: BTreeMap::new(),
            pending_questions: BTreeMap::new(),
            active_reads: BTreeMap::new(),
            active_execs: BTreeMap::new(),
            compact_since_mono_s: None,
            latest_read_start_mono_s: None,
            last_activity_mono_s: now_mono_s,
            last_transcript_mono_s: now_mono_s,
            slept_since_mono_s: None,
            long_wait_hint: false,
            derived_state: NotchiState::Idle,
            displayed_state: NotchiState::Idle,
            displayed_since_mono_s: now_mono_s,
            pending_visual_state: None,
            activity: VecDeque::with_capacity(MAX_ACTIVITY_ENTRIES),
            subagents: BTreeMap::new(),
            tool_calls_today: 0,
            last_error: None,
            next_entry_id: 1,
        }
    }

    /// Mascot family sprite sheet matching this session's provider.
    pub const fn sprite_sheet(&self) -> SpriteSheet {
        match self.key.provider {
            AgentProvider::Antigravity => SpriteSheet::OrbitBot,
            AgentProvider::OpenCode => SpriteSheet::TermMech,
        }
    }

    /// Returns `true` when any pending OpenCode permission request has sat `>= 30 min`.
    pub fn is_permission_stale(&self, now_mono_s: f64) -> bool {
        self.pending_permissions
            .values()
            .any(|req| (now_mono_s - req.opened_mono_s) >= PERMISSION_STALE_S)
    }

    /// Summary text of the active permission or question banner, if any.
    pub fn active_alert_summary(&self) -> Option<&str> {
        self.pending_permissions
            .values()
            .next()
            .or_else(|| self.pending_questions.values().next())
            .map(|req| req.summary.as_str())
    }

    /// Count of subagents currently visible on the island (running or within `2 s` grace).
    pub fn visible_subagent_count(&self, now_mono_s: f64) -> usize {
        self.subagents
            .values()
            .filter(|sub| {
                sub.finished_mono_s
                    .is_none_or(|done| (now_mono_s - done) < SUBAGENT_SETTLE_GRACE_S)
            })
            .count()
    }

    fn push_activity(&mut self, ts_ms: u64, kind: ActivityKind, summary: String) {
        let id = self.next_entry_id;
        self.next_entry_id = self.next_entry_id.wrapping_add(1);
        if self.activity.len() >= MAX_ACTIVITY_ENTRIES {
            self.activity.pop_front();
        }
        self.activity.push_back(ActivityEntry {
            id,
            ts_ms,
            kind,
            summary,
        });
    }

    /// Pure priority projection over auxiliary session variables (`ADR-006`).
    pub fn derive_state(&self, now_mono_s: f64) -> NotchiState {
        if !self.pending_permissions.is_empty() {
            return NotchiState::WaitingPermission;
        }
        if !self.pending_questions.is_empty() {
            return NotchiState::AskingQuestion;
        }
        if let Some(since) = self.compact_since_mono_s {
            if (now_mono_s - since) < COMPACTING_MAX_HOLD_S {
                return NotchiState::Compacting;
            }
        }
        let read_holding = self.latest_read_start_mono_s.is_some_and(|start| {
            let elapsed = now_mono_s - start;
            elapsed < READING_MIN_HOLD_S
                || (!self.active_reads.is_empty() && elapsed < READING_MAX_HOLD_S)
        });
        if read_holding {
            return NotchiState::Reading;
        }
        if !self.active_execs.is_empty() {
            return NotchiState::Working;
        }
        if self.is_processing {
            return NotchiState::Thinking;
        }
        if (now_mono_s - self.last_activity_mono_s) >= SLEEP_DELAY_S {
            return NotchiState::Sleeping;
        }
        NotchiState::Idle
    }

    fn update_states(&mut self, now_mono_s: f64) {
        // Expire compaction watchdog.
        if let Some(since) = self.compact_since_mono_s {
            if (now_mono_s - since) >= COMPACTING_MAX_HOLD_S {
                self.compact_since_mono_s = None;
            }
        }
        // Expire reading max-hold ceiling.
        if let Some(start) = self.latest_read_start_mono_s {
            if (now_mono_s - start) >= READING_MAX_HOLD_S {
                self.active_reads.clear();
                self.latest_read_start_mono_s = None;
            } else if self.active_reads.is_empty() && (now_mono_s - start) >= READING_MIN_HOLD_S {
                self.latest_read_start_mono_s = None;
            }
        }
        // Soft non-locking Antigravity LongWaitHint (>15 s open exec/write tool).
        self.long_wait_hint = self.key.provider == AgentProvider::Antigravity
            && self.pending_permissions.is_empty()
            && self.pending_questions.is_empty()
            && self.active_execs.values().any(|&started| {
                (now_mono_s - started) >= LONG_WAIT_HINT_S
                    && (now_mono_s - self.last_transcript_mono_s) >= LONG_WAIT_HINT_S
            });

        let next = self.derive_state(now_mono_s);
        let prev_derived = self.derived_state;
        self.derived_state = next;

        if next == NotchiState::Sleeping && self.slept_since_mono_s.is_none() {
            self.slept_since_mono_s = Some(now_mono_s);
        } else if next != NotchiState::Sleeping {
            self.slept_since_mono_s = None;
        }

        // Priority states bypass dwell completely (0 ms latency).
        if next.is_alert() || (prev_derived.is_alert() && !next.is_alert()) {
            self.displayed_state = next;
            self.displayed_since_mono_s = now_mono_s;
            self.pending_visual_state = None;
            return;
        }

        if next == self.displayed_state {
            self.pending_visual_state = None;
            return;
        }

        let dwell_elapsed = now_mono_s - self.displayed_since_mono_s;
        if dwell_elapsed >= MIN_NON_PRIORITY_DWELL_S {
            self.displayed_state = next;
            self.displayed_since_mono_s = now_mono_s;
            self.pending_visual_state = None;
        } else {
            self.pending_visual_state =
                Some((next, self.displayed_since_mono_s + MIN_NON_PRIORITY_DWELL_S));
        }
    }
}

/// Side-effect signals emitted by [`NotchiStateMachine`] to `AppState`/host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateEffect {
    AlertPreempt(ProviderSessionKey),
    ChimePermission,
    ChimeQuestion,
    ChimeComplete,
    HopMascot(ProviderSessionKey),
    EmotionPrompt {
        key: ProviderSessionKey,
        prompt: String,
    },
    SessionRemoved(ProviderSessionKey),
}

/// Multi-session state machine managing concurrent Antigravity & OpenCode sessions.
#[derive(Clone, Debug, PartialEq)]
pub struct NotchiStateMachine {
    pub sessions: BTreeMap<ProviderSessionKey, SessionRecord>,
    pub selected_session: Option<ProviderSessionKey>,
    pub sleep_retirement: SleepRetirement,
    pub launch_wave_until_mono_s: Option<f64>,
    last_sync_mono_s: BTreeMap<ProviderSessionKey, f64>,
    pending_tool_burst: BTreeSet<ProviderSessionKey>,
}

impl Default for NotchiStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl NotchiStateMachine {
    /// Creates an empty state machine with default `2 h` sleep retirement.
    pub fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            selected_session: None,
            sleep_retirement: SleepRetirement::Hour2,
            launch_wave_until_mono_s: None,
            last_sync_mono_s: BTreeMap::new(),
            pending_tool_burst: BTreeSet::new(),
        }
    }

    /// Triggers the transient `2.6 s` startup wave overlay.
    pub fn start_launch_wave(&mut self, now_mono_s: f64) {
        self.launch_wave_until_mono_s = Some(now_mono_s + LAUNCH_WAVE_DURATION_S);
    }

    /// Returns `true` if the transient launch wave greeting is active.
    pub fn is_waving(&self, now_mono_s: f64) -> bool {
        self.launch_wave_until_mono_s
            .is_some_and(|until| now_mono_s < until)
    }

    /// Ingests a normalized [`HookEnvelope`] and returns emitted [`StateEffect`]s.
    pub fn apply_envelope(&mut self, env: &HookEnvelope, now_mono_s: f64) -> Vec<StateEffect> {
        let mut effects = Vec::new();
        let key = env.session_key();

        if env.event == EventKind::SessionEnd {
            if self.sessions.remove(&key).is_some() {
                self.last_sync_mono_s.remove(&key);
                self.pending_tool_burst.remove(&key);
                if self.selected_session.as_ref() == Some(&key) {
                    self.selected_session = self.sessions.keys().next().cloned();
                }
                effects.push(StateEffect::SessionRemoved(key));
            }
            return effects;
        }

        let record = self
            .sessions
            .entry(key.clone())
            .or_insert_with(|| SessionRecord::new(key.clone(), now_mono_s));
        record.process_misses = 0;

        if let Some(pid) = env.hook_pid {
            record.hook_pid = Some(pid);
        }
        if let Some(ref model) = env.model {
            if !model.trim().is_empty() {
                record.model = Some(model.clone());
            }
        }
        if let Some(ref cwd) = env.cwd {
            if !cwd.trim().is_empty() {
                record.cwd = Some(cwd.clone());
                record.workspace_label = basename_from_path(cwd);
            }
        }

        // Update subagent info when attached.
        if let Some(ref sub) = env.subagent {
            let wake_only = !record.is_processing;
            let entry = record
                .subagents
                .entry(sub.id.clone())
                .or_insert_with(|| TrackedSubagent {
                    info: sub.clone(),
                    last_event_mono_s: now_mono_s,
                    finished_mono_s: None,
                    displayed_task: NotchiState::Working,
                    summary: sub.role.clone(),
                    has_alert: false,
                });
            entry.info = sub.clone();
            entry.last_event_mono_s = now_mono_s;
            if matches!(
                sub.status,
                SubagentStatus::Completed | SubagentStatus::Failed | SubagentStatus::Killed
            ) {
                if entry.finished_mono_s.is_none() {
                    entry.finished_mono_s = Some(now_mono_s);
                }
                entry.displayed_task = NotchiState::Idle;
                entry.has_alert = false;
            } else {
                entry.displayed_task = if env.tool_category == Some(ToolCategory::Read) {
                    NotchiState::Reading
                } else {
                    NotchiState::Working
                };
            }
            record.surfaced = true;
            record.push_activity(
                env.ts_ms,
                ActivityKind::Subagent {
                    subagent_id: sub.id.clone(),
                    role: sub.role.clone(),
                    status: sub.status,
                },
                format!("Subagent {} ({:?})", sub.role, sub.status),
            );
            if wake_only && record.derived_state == NotchiState::Sleeping {
                record.last_activity_mono_s = now_mono_s;
            }
        }

        let prev_state = record.derived_state;

        match env.event {
            EventKind::SessionStart => {
                // Pending until real content arrives so empty IDE tabs don't show ghost bots.
                record.last_activity_mono_s = now_mono_s;
            }
            EventKind::PromptSubmit => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                record.last_transcript_mono_s = now_mono_s;
                record.is_processing = true;
                // Mandatory stale-permission & question clear on fresh user prompt!
                record.pending_permissions.clear();
                record.pending_questions.clear();
                record.active_execs.clear();
                record.long_wait_hint = false;
                if let Some(ref prompt) = env.prompt_snippet {
                    record.push_activity(env.ts_ms, ActivityKind::Prompt, prompt.clone());
                    effects.push(StateEffect::EmotionPrompt {
                        key: key.clone(),
                        prompt: prompt.clone(),
                    });
                }
            }
            EventKind::Thinking => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                record.last_transcript_mono_s = now_mono_s;
                record.is_processing = true;
            }
            EventKind::PreToolUse => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                record.is_processing = true;
                record.tool_calls_today = record.tool_calls_today.saturating_add(1);
                let tool_name = env.tool_name.clone().unwrap_or_else(|| "tool".to_owned());
                let is_ask_question = env.tool_category == Some(ToolCategory::AskQuestion)
                    || tool_name == "ask_question";
                let cat = if is_ask_question {
                    ToolCategory::AskQuestion
                } else {
                    env.tool_category.unwrap_or(ToolCategory::Other)
                };
                let corr_id = env
                    .tool_call_id
                    .clone()
                    .unwrap_or_else(|| format!("{tool_name}@{}", env.ts_ms));
                let summary = env
                    .tool_input_summary
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| tool_name.clone());

                if is_ask_question {
                    record.pending_questions.insert(
                        corr_id.clone(),
                        PendingRequest {
                            req_id: corr_id.clone(),
                            summary: summary.clone(),
                            opened_mono_s: now_mono_s,
                        },
                    );
                    record.push_activity(
                        env.ts_ms,
                        ActivityKind::QuestionPrompt { q_id: corr_id },
                        summary,
                    );
                    effects.push(StateEffect::ChimeQuestion);
                    effects.push(StateEffect::HopMascot(key.clone()));
                } else {
                    match cat {
                        ToolCategory::Read | ToolCategory::Search | ToolCategory::Browser => {
                            record.active_reads.insert(corr_id, now_mono_s);
                            record.latest_read_start_mono_s = Some(now_mono_s);
                        }
                        ToolCategory::Exec
                        | ToolCategory::Write
                        | ToolCategory::Subagent
                        | ToolCategory::Other => {
                            record.active_execs.insert(corr_id, now_mono_s);
                        }
                        ToolCategory::AskQuestion => {}
                    }
                    record.push_activity(
                        env.ts_ms,
                        ActivityKind::Tool {
                            name: tool_name,
                            category: cat,
                            active: true,
                            failed: false,
                        },
                        summary,
                    );
                }
            }
            EventKind::PostToolUse => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                record.last_transcript_mono_s = now_mono_s;
                if let Some(ref corr_id) = env.tool_call_id {
                    record.active_reads.remove(corr_id);
                    record.active_execs.remove(corr_id);
                    record.pending_questions.remove(corr_id);
                    // Matching post_tool_use clears stale OpenCode permission gate!
                    record.pending_permissions.remove(corr_id);
                } else {
                    record.active_execs.clear();
                    record.active_reads.clear();
                }
                let failed = env.error.is_some();
                if let Some(ref err) = env.error {
                    record.last_error = Some(err.clone());
                }
                let tool_name = env.tool_name.clone().unwrap_or_else(|| "tool".to_owned());
                let cat = env.tool_category.unwrap_or(ToolCategory::Other);
                let summary = env
                    .error
                    .clone()
                    .or_else(|| env.tool_input_summary.clone())
                    .unwrap_or_else(|| tool_name.clone());
                record.push_activity(
                    env.ts_ms,
                    ActivityKind::Tool {
                        name: tool_name,
                        category: cat,
                        active: false,
                        failed,
                    },
                    summary,
                );
            }
            EventKind::PermissionAsked => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                let req_id = env
                    .tool_call_id
                    .clone()
                    .unwrap_or_else(|| format!("perm@{}", env.ts_ms));
                let summary = env
                    .tool_input_summary
                    .clone()
                    .or_else(|| env.tool_name.clone())
                    .unwrap_or_else(|| "Permission requested".to_owned());
                if env.provider == AgentProvider::OpenCode {
                    // Exact WaitingPermission scoped strictly to OpenCode `permission.asked`!
                    record.pending_permissions.insert(
                        req_id.clone(),
                        PendingRequest {
                            req_id: req_id.clone(),
                            summary: summary.clone(),
                            opened_mono_s: now_mono_s,
                        },
                    );
                    record.push_activity(
                        env.ts_ms,
                        ActivityKind::PermissionAlert {
                            req_id,
                            stale: false,
                        },
                        summary,
                    );
                    effects.push(StateEffect::AlertPreempt(key.clone()));
                    effects.push(StateEffect::ChimePermission);
                    effects.push(StateEffect::HopMascot(key.clone()));
                } else {
                    // Antigravity never emits PermissionRequest; record as soft non-locking hint only.
                    record.long_wait_hint = true;
                }
            }
            EventKind::PermissionReplied => {
                record.last_activity_mono_s = now_mono_s;
                record.last_transcript_mono_s = now_mono_s;
                if let Some(ref req_id) = env.tool_call_id {
                    record.pending_permissions.remove(req_id);
                } else {
                    record.pending_permissions.clear();
                }
            }
            EventKind::QuestionAsked => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                let q_id = env
                    .tool_call_id
                    .clone()
                    .unwrap_or_else(|| format!("q@{}", env.ts_ms));
                let summary = env
                    .tool_input_summary
                    .clone()
                    .or_else(|| env.prompt_snippet.clone())
                    .unwrap_or_else(|| "Agent asked a question".to_owned());
                record.pending_questions.insert(
                    q_id.clone(),
                    PendingRequest {
                        req_id: q_id.clone(),
                        summary: summary.clone(),
                        opened_mono_s: now_mono_s,
                    },
                );
                record.push_activity(env.ts_ms, ActivityKind::QuestionPrompt { q_id }, summary);
                effects.push(StateEffect::ChimeQuestion);
                effects.push(StateEffect::HopMascot(key.clone()));
            }
            EventKind::QuestionAnswered => {
                record.last_activity_mono_s = now_mono_s;
                record.last_transcript_mono_s = now_mono_s;
                if let Some(ref q_id) = env.tool_call_id {
                    record.pending_questions.remove(q_id);
                } else {
                    record.pending_questions.clear();
                }
            }
            EventKind::Compacting => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                record.is_processing = true;
                if record.compact_since_mono_s.is_none() {
                    record.compact_since_mono_s = Some(now_mono_s);
                }
            }
            EventKind::Error => {
                record.surfaced = true;
                record.last_activity_mono_s = now_mono_s;
                let msg = env
                    .error
                    .clone()
                    .unwrap_or_else(|| "Unknown agent error".to_owned());
                record.last_error = Some(msg.clone());
                record.push_activity(env.ts_ms, ActivityKind::Error, msg);
            }
            EventKind::Stop | EventKind::SessionIdle => {
                record.last_activity_mono_s = now_mono_s;
                record.last_transcript_mono_s = now_mono_s;
                record.is_processing = false;
                record.active_execs.clear();
                record.active_reads.clear();
                record.compact_since_mono_s = None;
                // Mandatory stale-permission & question clear escapes on idle/stop!
                record.pending_permissions.clear();
                record.pending_questions.clear();
                record.long_wait_hint = false;
                if let Some(ref reply) = env.prompt_snippet {
                    if !reply.trim().is_empty() {
                        record.surfaced = true;
                        record.push_activity(
                            env.ts_ms,
                            ActivityKind::AssistantReply,
                            reply.clone(),
                        );
                    }
                }
                if prev_state != NotchiState::Idle && prev_state != NotchiState::Sleeping {
                    effects.push(StateEffect::ChimeComplete);
                }
            }
            EventKind::Heartbeat => {
                // Keep session alive without resetting idle sleep countdown.
            }
            EventKind::SessionEnd => {}
        }

        // Burst coalescing: track `100 ms` sync debounce window on rapid tool calls.
        let last_sync = self
            .last_sync_mono_s
            .get(&key)
            .copied()
            .unwrap_or(f64::NEG_INFINITY);
        if (now_mono_s - last_sync) < SYNC_DEBOUNCE_S && env.event == EventKind::PreToolUse {
            self.pending_tool_burst.insert(key.clone());
        } else {
            self.last_sync_mono_s.insert(key.clone(), now_mono_s);
            self.pending_tool_burst.remove(&key);
        }

        record.update_states(now_mono_s);
        if record.surfaced && self.selected_session.is_none() {
            self.selected_session = Some(key);
        }
        effects
    }

    /// Manually dismisses any stuck/stale permission or question alert on a session.
    pub fn dismiss_permission(&mut self, key: &ProviderSessionKey, now_mono_s: f64) -> bool {
        let Some(rec) = self.sessions.get_mut(key) else {
            return false;
        };
        let had = !rec.pending_permissions.is_empty() || !rec.pending_questions.is_empty();
        rec.pending_permissions.clear();
        rec.pending_questions.clear();
        rec.long_wait_hint = false;
        rec.update_states(now_mono_s);
        had
    }

    /// Records a PID liveness probe miss; removes the session after `PROCESS_MISS_LIMIT`.
    pub fn record_process_miss(&mut self, key: &ProviderSessionKey) -> bool {
        let should_remove = if let Some(rec) = self.sessions.get_mut(key) {
            rec.process_misses = rec.process_misses.saturating_add(1);
            rec.process_misses >= PROCESS_MISS_LIMIT
        } else {
            false
        };
        if should_remove {
            self.sessions.remove(key);
            if self.selected_session.as_ref() == Some(key) {
                self.selected_session = self.sessions.keys().next().cloned();
            }
        }
        should_remove
    }

    /// Removes all tracked sessions belonging to `provider` (used immediately when hooks/plugins are uninstalled).
    pub fn remove_provider_sessions(&mut self, provider: AgentProvider) -> usize {
        let keys: Vec<ProviderSessionKey> = self
            .sessions
            .keys()
            .filter(|k| k.provider == provider)
            .cloned()
            .collect();
        let count = keys.len();
        for key in &keys {
            self.sessions.remove(key);
            self.last_sync_mono_s.remove(key);
            self.pending_tool_burst.remove(key);
        }
        if self
            .selected_session
            .as_ref()
            .is_some_and(|k| k.provider == provider)
        {
            self.selected_session = self.sorted_surfaced_keys().into_iter().next();
        }
        count
    }

    /// Updates timers, dwell expirations, sleep transitions, stale subagent reaps, and retirement.
    pub fn tick(&mut self, now_mono_s: f64) -> Vec<ProviderSessionKey> {
        let mut removed = Vec::new();
        let retirement_s = self.sleep_retirement.duration_s();

        for (key, rec) in &mut self.sessions {
            // Reap stale subagents after 15 min idle when parent isn't processing.
            if !rec.is_processing {
                rec.subagents.retain(|_, sub| {
                    let is_finished = sub.finished_mono_s.is_some();
                    if is_finished {
                        true // keep card in feed; island hides sprite after 2 s grace
                    } else {
                        (now_mono_s - sub.last_event_mono_s) < SUBAGENT_STALE_REAP_S
                    }
                });
            }

            // Refresh displayed state after dwell window expires.
            rec.update_states(now_mono_s);

            // Check unsurfaced SessionStart TTL (`600 s`).
            if !rec.surfaced
                && (now_mono_s - rec.last_activity_mono_s) >= PENDING_SESSION_START_TTL_S
            {
                removed.push(key.clone());
                continue;
            }

            // Check SleepRetirement.
            if rec.derived_state == NotchiState::Sleeping {
                if let (Some(max_age), Some(slept_since)) = (retirement_s, rec.slept_since_mono_s) {
                    if (now_mono_s - slept_since) >= max_age {
                        removed.push(key.clone());
                    }
                }
            }
        }

        for key in &removed {
            self.sessions.remove(key);
            self.last_sync_mono_s.remove(key);
            self.pending_tool_burst.remove(key);
            if self.selected_session.as_ref() == Some(key) {
                self.selected_session = None;
            }
        }
        if self.selected_session.is_none() {
            self.selected_session = self.sorted_surfaced_keys().into_iter().next();
        }
        removed
    }

    /// Returns surfaced sessions ordered for island display:
    /// selected > `WaitingPermission` > `AskingQuestion` > active > `Idle` > `Sleeping`.
    pub fn sorted_surfaced_keys(&self) -> Vec<ProviderSessionKey> {
        let mut keys: Vec<&SessionRecord> = self.sessions.values().filter(|s| s.surfaced).collect();
        keys.sort_by(|a, b| {
            let rank = |s: &SessionRecord| -> u8 {
                if self.selected_session.as_ref() == Some(&s.key) {
                    0
                } else {
                    match s.derived_state {
                        NotchiState::WaitingPermission => 1,
                        NotchiState::AskingQuestion => 2,
                        NotchiState::Compacting
                        | NotchiState::Reading
                        | NotchiState::Thinking
                        | NotchiState::Working => 3,
                        NotchiState::Idle => 4,
                        NotchiState::Sleeping => 5,
                    }
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| b.last_activity_mono_s.total_cmp(&a.last_activity_mono_s))
                .then_with(|| a.key.cmp(&b.key))
        });
        keys.into_iter().map(|s| s.key.clone()).collect()
    }

    /// Returns the currently selected surfaced session, if any.
    pub fn active_session(&self) -> Option<&SessionRecord> {
        if let Some(ref sel) = self.selected_session {
            if let Some(rec) = self.sessions.get(sel) {
                if rec.surfaced {
                    return Some(rec);
                }
            }
        }
        self.sorted_surfaced_keys()
            .first()
            .and_then(|k| self.sessions.get(k))
    }

    /// Returns `true` if any surfaced session is awaiting OpenCode permission confirmation.
    pub fn any_waiting_permission(&self) -> bool {
        self.sessions
            .values()
            .any(|s| s.surfaced && s.derived_state == NotchiState::WaitingPermission)
    }

    /// Returns `true` if any surfaced session is asking a question (`ask_question`).
    pub fn any_asking_question(&self) -> bool {
        self.sessions
            .values()
            .any(|s| s.surfaced && s.derived_state == NotchiState::AskingQuestion)
    }

    /// Returns the highest-priority active alert across all surfaced sessions.
    pub fn top_alert(&self) -> Option<(&SessionRecord, bool)> {
        if let Some(rec) = self
            .sessions
            .values()
            .find(|s| s.surfaced && s.derived_state == NotchiState::WaitingPermission)
        {
            return Some((rec, true));
        }
        self.sessions
            .values()
            .find(|s| s.surfaced && s.derived_state == NotchiState::AskingQuestion)
            .map(|rec| (rec, false))
    }
}

fn basename_from_path(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("workspace")
        .to_owned()
}

fn shorten_id(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.chars().count() <= 10 {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(10).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(
        provider: AgentProvider,
        sid: &str,
        event: EventKind,
        tool: Option<&str>,
        cat: Option<ToolCategory>,
        call_id: Option<&str>,
    ) -> HookEnvelope {
        HookEnvelope {
            v: 1,
            provider,
            session_id: sid.to_owned(),
            event,
            ts_ms: 1_000,
            cwd: Some("C:\\dev\\notchi-win".to_owned()),
            model: None,
            prompt_snippet: None,
            tool_name: tool.map(str::to_owned),
            tool_category: cat,
            tool_call_id: call_id.map(str::to_owned),
            tool_input_summary: Some("cargo test".to_owned()),
            error: None,
            subagent: None,
            hook_pid: Some(4242),
            daemon_started_ms: None,
            confidence: notchi_protocol::Confidence::Exact,
            usage_hint: None,
        }
    }

    #[test]
    fn all_8_states_and_priority_ordering_work() {
        let mut sm = NotchiStateMachine::new();
        let key = ProviderSessionKey::new(AgentProvider::OpenCode, "oc-1");

        // 1. SessionStart stays unsurfaced until content arrives.
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::SessionStart,
                None,
                None,
                None,
            ),
            0.0,
        );
        assert!(sm.sorted_surfaced_keys().is_empty());

        // 2. Thinking
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::Thinking,
                None,
                None,
                None,
            ),
            1.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Thinking)
        );

        // 3. Working
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::PreToolUse,
                Some("bash"),
                Some(ToolCategory::Exec),
                Some("c1"),
            ),
            2.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Working)
        );

        // 4. Reading (beats Working)
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::PreToolUse,
                Some("read"),
                Some(ToolCategory::Read),
                Some("r1"),
            ),
            3.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Reading)
        );

        // 5. Compacting (beats Reading)
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::Compacting,
                None,
                None,
                None,
            ),
            4.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Compacting)
        );

        // 6. AskingQuestion (beats Compacting)
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::QuestionAsked,
                Some("ask_question"),
                Some(ToolCategory::AskQuestion),
                Some("q1"),
            ),
            5.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::AskingQuestion)
        );

        // 7. WaitingPermission (beats AskingQuestion, bypasses dwell)
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::PermissionAsked,
                Some("bash"),
                Some(ToolCategory::Exec),
                Some("p1"),
            ),
            5.01,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::WaitingPermission)
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.displayed_state),
            Some(NotchiState::WaitingPermission)
        );

        // 8. Stop clears permission & question -> Idle -> Sleeping after 300 s.
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::Stop,
                None,
                None,
                None,
            ),
            10.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Idle)
        );
        sm.tick(315.0);
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Sleeping)
        );
    }

    #[test]
    fn opencode_waiting_permission_stale_clear_escapes_and_30m_badge() {
        let mut sm = NotchiStateMachine::new();
        let key = ProviderSessionKey::new(AgentProvider::OpenCode, "oc-stale");

        // Escape 1: matching post_tool_use
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::PermissionAsked,
                Some("bash"),
                None,
                Some("p1"),
            ),
            1.0,
        );
        assert!(sm
            .sessions
            .get(&key)
            .is_some_and(|s| s.derived_state == NotchiState::WaitingPermission));
        // Permission stays locked across sleep delay and flags stale after 30 min.
        sm.tick(1805.0);
        assert!(sm
            .sessions
            .get(&key)
            .is_some_and(|s| s.derived_state == NotchiState::WaitingPermission
                && s.is_permission_stale(1805.0)));
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::PostToolUse,
                Some("bash"),
                None,
                Some("p1"),
            ),
            1810.0,
        );
        assert!(sm
            .sessions
            .get(&key)
            .is_some_and(|s| s.pending_permissions.is_empty()));

        // Escape 2: SessionIdle
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::PermissionAsked,
                Some("bash"),
                None,
                Some("p2"),
            ),
            1820.0,
        );
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::SessionIdle,
                None,
                None,
                None,
            ),
            1825.0,
        );
        assert!(sm
            .sessions
            .get(&key)
            .is_some_and(|s| s.pending_permissions.is_empty()));

        // Escape 3: PromptSubmit
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::PermissionAsked,
                Some("bash"),
                None,
                Some("p3"),
            ),
            1830.0,
        );
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::PromptSubmit,
                None,
                None,
                None,
            ),
            1835.0,
        );
        assert!(sm
            .sessions
            .get(&key)
            .is_some_and(|s| s.pending_permissions.is_empty()));

        // Escape 4: manual Dismiss
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-stale",
                EventKind::PermissionAsked,
                Some("bash"),
                None,
                Some("p4"),
            ),
            1840.0,
        );
        assert!(sm.dismiss_permission(&key, 1842.0));
        assert!(sm
            .sessions
            .get(&key)
            .is_some_and(|s| s.pending_permissions.is_empty()));
    }

    #[test]
    fn antigravity_ask_question_and_soft_long_wait_hint() {
        let mut sm = NotchiStateMachine::new();
        let key = ProviderSessionKey::new(AgentProvider::Antigravity, "ag-1");

        // Antigravity ask_question -> AskingQuestion.
        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-1",
                EventKind::PreToolUse,
                Some("ask_question"),
                None,
                Some("q1"),
            ),
            1.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::AskingQuestion)
        );
        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-1",
                EventKind::PostToolUse,
                Some("ask_question"),
                None,
                Some("q1"),
            ),
            2.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Thinking)
        );

        // Antigravity shell exec >15 s sets soft LongWaitHint, NOT WaitingPermission.
        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-1",
                EventKind::PreToolUse,
                Some("run_command"),
                Some(ToolCategory::Exec),
                Some("cmd1"),
            ),
            10.0,
        );
        sm.tick(26.0);
        let rec = sm.sessions.get(&key);
        assert!(rec.is_some_and(|s| s.long_wait_hint && s.derived_state == NotchiState::Working));
        assert!(!sm.any_waiting_permission());
    }

    #[test]
    fn reading_hysteresis_compacting_watchdog_and_burst_dwell() {
        let mut sm = NotchiStateMachine::new();
        let key = ProviderSessionKey::new(AgentProvider::Antigravity, "ag-2");

        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-2",
                EventKind::PreToolUse,
                Some("view_file"),
                Some(ToolCategory::Read),
                Some("r1"),
            ),
            10.0,
        );
        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-2",
                EventKind::PostToolUse,
                Some("view_file"),
                Some(ToolCategory::Read),
                Some("r1"),
            ),
            11.0,
        );
        // Still holds Reading before 5 s minimum.
        sm.tick(13.0);
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Reading)
        );
        // Releases after 5 s minimum.
        sm.tick(16.0);
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Thinking)
        );

        // Compacting watchdog clears at 180 s.
        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-2",
                EventKind::Compacting,
                None,
                None,
                None,
            ),
            20.0,
        );
        assert_eq!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Compacting)
        );
        sm.tick(201.0);
        assert_ne!(
            sm.sessions.get(&key).map(|s| s.derived_state),
            Some(NotchiState::Compacting)
        );

        // Burst dwell bounds displayed transitions under rapid toggles.
        sm.apply_envelope(
            &env(
                AgentProvider::Antigravity,
                "ag-2",
                EventKind::PreToolUse,
                Some("bash"),
                Some(ToolCategory::Exec),
                Some("e1"),
            ),
            210.0,
        );
        let first_disp = sm.sessions.get(&key).map(|s| s.displayed_state);
        for i in 0..20 {
            let t = 210.0 + (i as f64) * 0.005;
            let ev = if i % 2 == 0 {
                ToolCategory::Read
            } else {
                ToolCategory::Exec
            };
            sm.apply_envelope(
                &env(
                    AgentProvider::Antigravity,
                    "ag-2",
                    EventKind::PreToolUse,
                    Some("t"),
                    Some(ev),
                    Some(&format!("b{i}")),
                ),
                t,
            );
        }
        assert_eq!(sm.sessions.get(&key).map(|s| s.displayed_state), first_disp);
    }

    #[test]
    fn sleep_retirement_removes_expired_sessions_after_virtual_24h() {
        let mut sm = NotchiStateMachine::new();
        sm.sleep_retirement = SleepRetirement::Hour2;
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-r",
                EventKind::Thinking,
                None,
                None,
                None,
            ),
            0.0,
        );
        sm.apply_envelope(
            &env(
                AgentProvider::OpenCode,
                "oc-r",
                EventKind::Stop,
                None,
                None,
                None,
            ),
            1.0,
        );
        sm.tick(301.0); // enters Sleeping
        assert_eq!(sm.sessions.len(), 1);
        let removed = sm.tick(301.0 + 7201.0); // 2 h later
        assert_eq!(removed.len(), 1);
        assert!(sm.sessions.is_empty());
    }
}
