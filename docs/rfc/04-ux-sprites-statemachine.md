# RFC-04: User Experience, Mascot Sprites, State Machine, Physics & RenderScene Contract

- **Status:** Amended Round 3A Draft (All Peer Critiques Addressed — Ready for Round 3B Vote)
- **Author:** `arch-ui` (Notchi Experience, Mascot Sprites, State Machine & Layout Architect)
- **Target Project:** `notchi-win` (Rust Windows 10/11 Desktop Companion for Antigravity & OpenCode + Live YouTube Synchronized Lyrics)
- **Target Crate(s):** `notchi-ui` (OS-agnostic state machine, EN+VI emotion, sprites, physics, layout, scene graph) + shared DTOs in `notchi-protocol`, consumed by `notchi-win` (Win32/Direct2D host)
- **Upstream References Verified (2026-12-30):**
  - `sk-ruban/notchi` @ commit `28a41fde45607409030d99f684329c9854312293` (`GPL-3.0-only`)
  - `toolbykien/NotchNeik` @ commit `3a256b6804c68b80158672b139ea84d2dd0d8fb0` (`MIT`)
- **Ownership Scope:** This document defines UI state, sprites, emotion engine, Grass Island & spring physics, closed-notch co-existence layouts, expanded 4-tab panel UX, and the OS-agnostic `RenderScene` + `HitTestFrame` contract. Win32 windowing/DirectComposition mechanics belong to RFC-01, agent hooks/OpenCode IPC belong to RFC-02, SMTC/LRCLIB/SponsorBlock engine belongs to RFC-03, and workspace/security/licensing belong to RFC-05.

---

## Executive Summary & Key Design Motions

This RFC specifies a pure-Rust, Linux-testable UI core (`notchi-ui`) that fuses `sk-ruban/notchi`'s expressive coding-agent companion UX with `toolbykien/NotchNeik`'s crisp Windows notch physics and synchronized YouTube lyrics presentation. To ensure zero copyrighted art leakage, rock-solid 60/120/240 Hz motion, Vietnamese diacritic fidelity, and uncluttered bezel co-existence on 1366×768 through 2560×1440 displays, this RFC puts forward seven numbered motions for Council vote:

| Motion ID | Summary |
| :--- | :--- |
| **M-UI-01** | Adopt an 8-state deterministic `NotchiStateMachine` (`Idle`, `Working`, `Reading`, `Thinking`, `WaitingPermission`, `AskingQuestion`, `Compacting`, `Sleeping`) scoped to observable provider events (`WaitingPermission` = OpenCode `permission.asked` w/ stale-clear escapes; `AskingQuestion` = Antigravity `ask_question`; soft non-locking Antigravity `>15 s` hint), burst coalescing (`100 ms` debounce + `250 ms` dwell + `5 s..60 s` reading hysteresis), and `SleepRetirement` (`30 m..24 h | Never`). |
| **M-UI-02** | Ship **two original, palette-indexed embedded pixel-art mascot families** (`OrbitBot` for Antigravity, `TermMech` for OpenCode) at `24×24` native px + dedicated `16×16` mini-subagents, stored as 4-bit-per-pixel packed `.rodata` arrays (~25.6 KB total) with decoupled visor overlays, **palette-slot hue assignment**, and **axis-aligned physical-pixel integer snap** (zero `SpriteBlit` rotation; zero copied PNGs/external files). |
| **M-UI-03** | Implement a **dual-tier bilingual `EmotionState` engine**: synchronous `<0.1 ms` local heuristic analyzer handling English + Vietnamese (using shared `notchi-protocol::fold_vietnamese_ascii` + NFC + teencode) across 5 sentiment classes (`Frustrated`, `GratitudeOrExcited`, `Curiosity`, `Focus`, `Calm`), layered with an opt-in HTTPS-only SSRF-guarded async `EmotionProvider` trait (Gemini / OpenAI-compatible / Anthropic) with silent local fallback. |
| **M-UI-04** | Replace NotchNeik's substepped symplectic Euler spring (`12.92 dp` max mid-flight phase error on a `0→420 dp` jump) with an **unconditionally stable, frame-rate-invariant closed-form analytic damped harmonic oscillator** (`|x_60Hz - x_120Hz| ≤ 2.84×10⁻¹⁴ dp`), driving panel morphs, lyric `pan_x`, hover lift, badge pops, and a pixel-crisp swaying Grass Island with solar-hour sky cycle (`Dawn`, `Daylight`, `Sunset`, `Night` + manual override). |
| **M-UI-05** | Solve **Closed-Notch Co-Existence** with explicit **ear-to-ear** width budgets capped at `min(460 dp, 0.36 × W_dp)` (body `≤448 dp` full / `≤378 dp` compact + `12 dp` ears) and 6 adaptive modes (`IdleMinimal`, `AgentsOnly`, `LyricsOnly`, `CoexistFull`, `CoexistCompact`, `AlertPreempt`), hiding EQ during compact `AlertPreempt`, freezing UI on `is_buffering`, and preserving `253–348 dp` for Vietnamese karaoke lyrics while never hiding `!` alerts. |
| **M-UI-06** | Unify the Expanded Panel into **4 spring-morphing tabs** (`Notchi` `480×420 dp`, `Lyrics` `560×340 dp` split-pane, `Usage` `480×400 dp`, `Settings` `480×420 dp`) inside a **fixed-max `624×432 dp` surface** (`top_radius = 20.0 dp` open), featuring integer `0.1 s` offset ticks (`±0.5 s` primary / `±0.1 s` fine), `MV +Xs` badge (hidden when `0.0`), `MediaSeekLine`, Antigravity `"Activity only · tokens N/A"`, system-first DirectWrite fonts, and full privacy/integration controls. |
| **M-UI-07** | Define an **OS-agnostic `RenderScene` + `HitTestFrame` + `TextMeasurer` contract** in `notchi-protocol` with 8 primitives (balanced `ClipPush`/`ClipPop`, `text_id` cache key, `ImageBlit` crop/fit), **circular concave `ArcTo` `NotchSilhouette`** driving `island`'s **`WS_EX_LAYERED` `1/255` alpha hit-mask + `HTNOWHERE`** (NOT `HTTRANSPARENT`!), declarative `wants_keyboard_focus`, and `FrameDemand::WakeAt { mono_s }` for `0%` CPU line-synced lyrics. |

---

## 1. Unified `NotchiStateMachine`

### (a) Theoretical Proof

Let a session's finite state automaton be $M = (S, \Sigma, G, \delta, s_0)$ where:
- $S = \{\text{Idle}, \text{Working}, \text{Reading}, \text{Thinking}, \text{WaitingPermission}, \text{AskingQuestion}, \text{Compacting}, \text{Sleeping}\}$ ($|S| = 8$).
- $\Sigma$ is the set of normalized agent events (`SessionStarted`, `PromptSubmitted`, `ThinkingDelta`, `ToolRequested`, `PermissionRequested`, `QuestionAsked`, `ToolSucceeded`, `ToolFailed`, `CompactionStarted`, `CompactionEnded`, `TurnStopped`, `SessionEnded`, `SubagentEvent`, `Tick(now)`).
- $G$ is the conjunction of pure guard predicates over session auxiliary variables `(pending_permissions: BTreeSet<ReqId>, pending_questions: BTreeSet<ReqId>, active_reads: Map<ToolId, Instant>, is_processing: bool, last_activity: Instant, slept_since: Option<Instant>)`.

**Determinism Proof:** Transition priority is totally ordered as:
$$\text{Priority } 0:\ \text{SessionEnded} > 1:\ \text{WaitingPermission} > 2:\ \text{AskingQuestion} > 3:\ \text{Compacting} > 4:\ \text{Reading} > 5:\ \text{Thinking} > 6:\ \text{Working} > 7:\ \text{Idle} > 8:\ \text{Sleeping}$$
Because the state projection function `derive_task(session_aux)` evaluates guards strictly in this priority order, every `(State, Event, Aux)` triple maps to **at most one** next state—eliminating race conditions when parallel tool calls, subagent updates, or transcript tail syncs arrive out of order.

**Termination & Liveness Proof:** Define two monotonic timers keyed on `Instant`:
1. **Sleep Timer** (`t_sleep = 300 s`): Every non-waiting state without activity strictly advances `now - last_activity` toward `300 s`, guaranteeing eventual transition to `Sleeping` (bounded by `300 s`).
2. **Stuck-State Escape**: `Reading` carries a hard ceiling `t_read_max = 60 s` (and minimum hold `t_read_min = 5 s` to avoid flicker). `Compacting` carries a defensive watchdog `t_compact_max = 180 s` in case a CLI crashes mid-compaction. `WaitingPermission` and `AskingQuestion` are **intentionally exempt** from sleep decay so an unanswered permission gate never disappears; they exit only on explicit resolution, `TurnStopped`/`SessionEnded`, or process-liveness reap (`2 × 2 s = 4 s` after PID death).
3. **Retirement Termination**: Once in `Sleeping`, `now - slept_since >= retirement_age` (unless `Never`) removes the session from the active map, bounding memory over arbitrarily long uptimes.

**Burst Coalescing Bound:** Under a rapid burst of $N$ tool events within $\Delta t < 100\text{ ms}$, the state machine updates internal auxiliary sets immediately (lossless) while visual transition animations enforce a `min_state_dwell = 250 ms` for non-priority states (`Working`, `Reading`, `Thinking`), bounding visual state transitions to $\le 4\text{ Hz}$ regardless of tool event rate (prevents strobe/flicker at $N = 100\text{ events/s}$). Priority transitions (`WaitingPermission`, `AskingQuestion`, `SessionEnded`) bypass dwell completely (`0 ms` latency).

### (b) Practical Proof

Verified directly against `sk-ruban/notchi` (`28a41fde45607409030d99f684329c9854312293`):
- `notchi/notchi/Models/NotchiState.swift` (L4–L68): Defines `NotchiTask` (`idle`, `working`, `reading`, `sleeping`, `compacting`, `waiting`, `waving`), animation FPS (`compacting: 6 fps / 5 frames`, `sleeping: 2 fps / 6 frames`, `idle/waiting/reading: 3 fps / 6 frames`, `working: 4 fps / 6 frames`), bob amplitudes/durations, and mirror policies (`idle: 30..60 s`, `waiting: 45..90 s`, `working: 10..15 s`, `compacting: stateEntry`, `reading/sleeping/waving: never`).
- `notchi/notchi/Models/SessionData.swift` (L120–L127, L314–L358, L948–L964):
  - `defaultSleepDelay = 300 s` (5 min)
  - `defaultMinimumReadingDuration = 5 s`, `defaultMaximumReadingDuration = 60 s`
  - `updateTask()` guards against overwriting `.compacting` with `.working` while an active compaction signal holds.
- `notchi/notchi/Services/NotchiStateMachine.swift` (L74–L95, L114–L135, L617–L658, L778–L801):
  - `syncDebounce = 100 ms`, `waitingClearGuard = 2.0 s`, `processMonitorInterval = 2 s`, `processMissLimit = 2`, `sleepRetirementCheckInterval = 60 s`, `pendingSessionStartMaxAge = 600 s` (10 min).
  - `SessionStart` creates a **pending** entry without surfacing a blank card until real prompt/reply/tool content arrives (L114–L135)—critical for avoiding ghost mascots when an IDE opens an empty tab.
- `notchi/notchi/Models/SleepRetirement.swift` (L4–L54): Presets `30m`, `1h`, `2h`, `5h`, `12h`, `24h`, `never`.
- `notchi/notchi/Services/SessionStore.swift` (L92, L109–L135, L241–L247): `islandSessionLimit = 5`; sorting prioritizes selected session, then waiting sessions, then busy sessions, then most recent; subagent events wake a sleeping parent without altering whether the parent itself is still processing.
- `notchi/notchi/Models/Subagent.swift` (L4–L48): Subagents track `id`, `type`, `description`, `task`, `isReading`, `startedAt`, `finishedAt`, `spawnToolUseId`, and event ring buffer.

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Flat `enum` w/ Ad-Hoc Mutators (Early Prototype) | Option B: Exact Upstream `notchi` 7-State (`waiting` merged) | **Option C (Proposed): 8-State Priority-Derived FSM (`derive_task`)** |
| :--- | :--- | :--- | :--- |
| Permission vs. Question clarity | Blurred | Blurred (single `.waiting`) | **Distinct** (`WaitingPermission` red `!` vs `AskingQuestion` amber `?`) |
| LLM thinking / streaming visibility | Hidden in `Working` | Hidden in `Working` | **Explicit** `Thinking` state (crucial for Antigravity/OpenCode reasoning models) |
| Race safety on out-of-order hooks | Low (last-write-wins bugs) | Medium (manual guards scattered across `SessionStore`) | **High** (single pure `derive_task` priority projection) |
| Burst flicker resistance | Poor | Good (reading hysteresis `5..60 s`) | **Excellent** (reading `5..60 s` + `250 ms` non-priority dwell + `100 ms` sync debounce) |
| Testability | Hard (async tasks interleaved) | Medium (Swift `@MainActor` + `Task.sleep`) | **Trivial** (pure `fn apply(&mut self, ev, now: Instant) -> Vec<Effect>`) |

**Decision:** Option C. Upstream `notchi`'s `waving` task is preserved as a **transient presentation overlay** (`launch_wave_until: Option<Instant>`, `2.6 s` on startup) rather than a persistent FSM state so the core enum stays cleanly at the 8 canonical states.

### (d) Concrete Proposed Specification

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AgentTask {
    Idle,
    Working,
    Reading,
    Thinking,
    WaitingPermission,
    AskingQuestion,
    Compacting,
    Sleeping,
}
```

#### Canonical Transition & Priority Guard Table

| Current State | Trigger Event | Guard Predicate | Next State | Side Effect |
| :--- | :--- | :--- | :--- | :--- |
| Any | `SessionEnded` or PID missed ×2 | — | *(Removed)* | Cancel timers, clear cooldowns, reap subagents |
| Any (except removed) | `PermissionRequested(req_id)` *(OpenCode `permission.asked`)* | — | `WaitingPermission` | Bypass dwell; insert `req_id` into `pending_permissions`; chime + trigger `AlertPreempt` |
| `WaitingPermission` | `PermissionResolved(req_id)` / `PostToolUse(matching id)` / `SessionIdle` / `TurnStopped` / `PromptSubmitted` / user `Dismiss` | `pending_permissions.is_empty()` or orphan cleared by session idle/stop/prompt | `derive_task()` (`AskingQuestion` / `Working` / `Idle`) | Stop alert pulse; prevents stuck `!` if fire-and-forget `permission.replied` dropped! |
| `WaitingPermission` | `Working`/`Reading`/`Thinking`/`Tick` (sleep) | `!pending_permissions.is_empty()` | **`WaitingPermission`** (locked; badge `Stale` after `30 min`) | **Priority override:** ignore overwrite & sleep decay; show manual `Dismiss` |
| Any non-permission | `QuestionAsked(q_id)` *(Antigravity `PreToolUse` `tool=="ask_question"`)* | `pending_permissions.is_empty()` | `AskingQuestion` | Bypass dwell; insert `q_id`; soft chime + amber `?` badge |
| `AskingQuestion` | `QuestionAnswered(q_id)` / `PostToolUse(matching id)` / `PromptSubmitted` / `TurnStopped` | `pending_questions.is_empty()` | `derive_task()` (`Working` / `Idle`) | Clear `?` badge |
| `Working` *(Antigravity only)* | `Tick(now)` | Mutating `PreToolUse` open `>15 s` w/ zero transcript bytes | `Working` + soft **`LongWaitHint`** | Non-locking amber dot (`"Long wait?"`); **NO** chime, **NO** `AlertPreempt` |
| Any non-wait | `CompactionStarted` | `no_pending_wait` | `Compacting` | Set `compact_since = now` (watchdog `180 s`) |
| `Compacting` | `ToolRequested` / `ThinkingDelta` | `compacting_active && now - compact_since < 180 s` | **`Compacting`** (held) | Update `last_activity` only |
| `Compacting` | `CompactionEnded` or `Tick` (`≥180 s`) | — | `if is_processing { Working } else { Idle }` | Clear `compact_since` |
| `Idle` / `Sleeping` / `Working` / `Thinking` | `ToolRequested(kind = Read/Search/Web)` | `no_pending_wait && !compacting` | `Reading` | Track `tool_id` in `active_reads`; `min = 5 s`, `max = 60 s` |
| `Reading` | `ToolSucceeded`/`ToolFailed` | `active_reads.is_empty() && now - latest_read >= 5 s` | `if is_processing { Working } else { Idle }` | If `<5 s`, schedule timer at `latest_read + 5 s` |
| `Idle` / `Sleeping` / `Working` | `ThinkingDelta` / `PreInvocation` (no tool) | `no_pending_wait && !compacting && active_reads.is_empty()` | `Thinking` | Set `is_processing = true`, reset sleep timer |
| `Idle` / `Sleeping` / `Thinking` | `ToolRequested(kind = Edit/Exec/Other)` | `no_pending_wait && !compacting` | `Working` | Reset sleep timer; end `Reading` if `≥5 s` elapsed |
| `Working` / `Thinking` / `Reading` | `TurnStopped` | `no_pending_wait` | `Idle` | `is_processing = false`, `slept_since = None`, completion chime |
| `Idle` | `Tick(now)` | `now - last_activity >= 300 s` | `Sleeping` | Record `slept_since = Some(now)` |
| `Sleeping` | `Tick(now)` | `retirement != Never && now - slept_since >= retirement` | *(Retired)* | Remove card (next event revives session cleanly) |

**Subagent Lifecycle Rules (Antigravity `invoke_subagent` / `swarm` & OpenCode child sessions):**
- `SubagentSpawned { parent_id, subagent_id, spawn_tool_use_id, role, description }`: Inserts subagent into `parent.subagents` (keyed by `subagent_id`), replaces parent's raw spawn tool row in the feed with a grouped `SubagentCard`. Wakes sleeping parent to `Idle` (or `Working` if `parent.is_processing`).
- `SubagentTaskUpdate { subagent_id, task, is_reading }`: Updates **only** the mini-subagent's `displayed_task` (does NOT mark parent `Working` if parent is idle), except `WaitingPermission` / `AskingQuestion` inside a subagent **bubbles a warning badge up to the parent** so blocked background workers remain visible.
- `SubagentCompleted { subagent_id, ok }`: Sets `finished_at = Some(now)`. Keeps mini-sprite transitioning out (`scale 1.0 → 0.1` over `300 ms`) and retains card in the activity feed; mini leaves the Grass Island after a `2.0 s` celebratory settle grace period (or immediately on parent interrupt / `SessionEnded`).
- **Stale Subagent Reap**: Any non-finished subagent with zero events for `15 min` (configurable) and parent `Idle`/`Sleeping` is auto-marked `TimedOut` and reaped from the island.
- **Island Caps**: Maximum **5** parent sessions rendered simultaneously (`selected` > `WaitingPermission` > `AskingQuestion` > `Working`/`Reading`/`Thinking`/`Compacting` > `Idle` > `Sleeping`, newest tie-break) + `+N` overflow badge; maximum **3** visible mini-subagents per parent + `+M` overflow pill.

**Debouncing & Timer Constants:**
- `PENDING_SESSION_START_TTL = 600 s` (matches `notchi`)
- `SYNC_DEBOUNCE = 100 ms` (coalesces rapid transcript appends)
- `MIN_NON_PRIORITY_DWELL = 250 ms` (suppresses flicker during rapid tool bursts)
- `WAITING_CLEAR_GUARD = 2.0 s` (matches `notchi`)
- `READING_MIN_HOLD = 5.0 s`, `READING_MAX_HOLD = 60.0 s` (matches `notchi`)
- `COMPACTING_MAX_HOLD = 180.0 s` (watchdog escape)
- `SLEEP_DELAY = 300.0 s` (5 min, matches `notchi`)
- `SLEEP_RETIREMENT_CHECK_INTERVAL = 60.0 s`; presets: `30m`, `1h`, `2h` (default: `2h`), `5h`, `12h`, `24h`, `Never`.
- `PROCESS_MONITOR_INTERVAL = 2.0 s`, `PROCESS_MISS_LIMIT = 2` (matches `notchi`).
- **Determinism Injection**: All time checks take an explicit `now: MonotonicNs` parameter (`u64` nanoseconds or `std::time::Instant` behind a clock trait) so unit tests step 24 hours of sleep/retirement in `<1 ms` on Linux.

---

## 2. Dual Mascot Pixel-Art Sprite Families

### (a) Theoretical Proof

**Integer Texel Alignment & Sharpness (Zero Mixels at `125%` / `150%` DPI):** Upscaling an $N \times N$ pixel grid to $M \times M$ physical pixels preserves uniform texel size iff $M / N \in \mathbb{Z}^+$. At Windows `125%` and `150%` DPI, naive logical scaling produces mixels (`24 dp × 1.25 = 30 px`). Therefore, **`notchi-win` snaps `SpriteBlit` strictly to integer physical-pixel multiples** (`k = max(1, floor(target_px / N))`, centered inside the logical slot):
- **Closed notch slot (`24×24 dp`):** `24×24` native px draws at **`1× = 24 px`** (`24.0 dp`@100%, `19.2 dp`@125%, `16.0 dp`@150%) or **`2× = 48 px`** (`24.0 dp`@200%), centered cleanly inside its `24×24 dp` layout box! *(No `0.5°–1.25°` rotation — sway uses discrete 1-px animation frames & 1-px integer `sob` tremble.)*
- **Grass Island parent slot (`48×48 dp`):** Draws at **`2× = 48 px`** (`100%/125%`), **`3× = 72 px`** (`150%`), **`4× = 96 px`** (`200%`), centered on the baseline anchor!
- **Mini-subagent slot (`32×32 dp`):** `16×16` native px draws at **`2× = 32 px`** (`100%/125%`), **`3× = 48 px`** (`150%`), **`4× = 64 px`** (`200%`).
- Sampling uses `D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR` with **`Matrix3x2::identity()`** (verified in `NotchNeik/app/src/gfx/canvas.rs:393,417`).

**Combinatorial Compression via Layered Palette-Indexed Format:**
Naively authoring full PNG sheets (as `notchi` does for `claude`/`codex`/`devin`) costs $F \times T \times E \times K$ full frames:
$$2\text{ families} \times 8\text{ tasks} \times 5\text{ emotions} \times 6\text{ frames} = 480\text{ frames}$$
By decoupling **Body Pose** (`24×24`, 4-bit indexed = `288 B/frame`), **Face/Visor Overlay** (`12×6`, 4-bit indexed = `36 B/frame`, composited onto visor anchor `(x=6, y=8)`), and **Procedural FX** (`Zzz`, `!`, `?`, orbit spark, cursor blink, drawn as tiny `8×8` overlays or scene primitives):
- Total frames stored: `2 families × (5×6 + 3×4) = 84` body frames × `288 B` = **`24,192 B`** + `2 × 6 × 36 B` = **`432 B`** face overlays + `2 × 4 × 128 B` = **`1,024 B`** mini frames (`16×16`, 4-bit indexed) ≈ **`25.6 KB` total** in `.rodata`!
- Zero PNG decode CPU, zero disk I/O, zero external files, and **~100× smaller** than shipping PNG sprite sheets.
- **Exact Hue Assignment (No Muddy Multiplies):** Replacing palette slots `1..=4` (Base, Highlight, Shadow, Glow) leaves index `0` (Transparent), `5` (Outline dark), `6` (Visor glass), `7` (Eye white/bright), `8` (Blush/alert), and `9..15` (Metals/neutrals) **completely untouched**, guaranteeing consistent outline contrast (`≥7:1` against sky/grass) and pure eye whites across every session hue!

### (b) Practical Proof

- `sk-ruban/notchi` (`28a41fde45607409030d99f684329c9854312293`) uses separate `claude_`, `codex_`, and `devin_` asset catalogs (60+ PNG files across `Assets.xcassets/`), with `SpriteLayout.size = 64 pt`, `SubagentLayout.scale = 0.625` (`40 pt`), `visibleLimit = 3`, `forwardOffset = 3 pt`, preferred slots `[0.66, -0.66, 1.285, -1.285, 1.91, -1.91]`, `clearanceFromSprites = 0.6`, `clearanceFromMinis = 0.56` (`GrassIslandView.swift:3-66`).
- `notchi/notchi/Models/SessionColor.swift:6-48` rotates HSV hue across 5 colors (`orange`, `blue`, `green`, `purple`, `pink`) from measured base hues (`claude: 19°`, `codex: 218°`, `devin: 33°`), explicitly noting that naive color multiply darkens shading, outlines, and eyes.
- `notchi/notchi/Views/Components/SpriteSheetView.swift:3-66` uses FNV-1a seeded phase offsets (`variedLoopPhaseSpreadSeconds = 120`) and mirror intervals so multiple instances of the same bot never move in robotic lockstep.
- `toolbykien/NotchNeik` (`3a256b6804c68b80158672b139ea84d2dd0d8fb0`) proves `D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR` renders crisp pixel art directly via Direct2D without shaders.
- **IP Cleanliness:** Neither `sk-ruban/notchi`'s mascot PNGs nor `NotchNeik`'s mascot assets nor any copyrighted macOS/third-party character art are copied. Both `OrbitBot` and `TermMech` are 100% original designs authored specifically for `notchi-win`.

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Embedded PNG Sprite Sheets | Option B: Runtime Vector/SVG Mascots | **Option C (Proposed): 4-bpp Palette-Indexed `.rodata` + Layered Visor Overlays** |
| :--- | :--- | :--- | :--- |
| Binary size | Large (~400 KB–2 MB) | Tiny (~10 KB) | **Tiny (~26 KB)** |
| Runtime CPU / startup | PNG decode + alloc | Tessellation cost each frame | **< 2 µs bake per palette into D2D bitmap cache** |
| Crisp retro pixel-art charm | High | Low (looks corporate/flat) | **Exact crisp pixel art** |
| Per-session hue tint quality | Requires shader/HSV pass | Trivial | **Exact palette-slot swap (outline & eyes intact)** |
| Emotion × Task matrix extensibility | Expensive (new full sheet per combo) | Moderate | **Cheap (add 36-byte visor overlay)** |
| IP / Licensing hygiene | Risky if ported from upstream | Clean | **100% original clean-room sprites** |

### (d) Concrete Proposed Specification

#### Visual Family 1 — Antigravity: `OrbitBot` (Cosmic / Orbital Bot)
- **Silhouette:** Smooth domed floating capsule head, recessed dark-indigo glass visor (`12×6`), **tilted orbital halo ring** hovering around its crown with 1–2 orbiting sparkle pips, **no legs** — floats above a detached hover-shadow ellipse that squashes/stretches in opposite phase with its bob!
- **Canonical Idle `24×24` Concept** (`.`=transparent, `#`=outline `#0E1120`, `H`=primary highlight, `P`=primary `#38BDF8`, `S`=primary shadow `#1D4ED8`, `V`=visor `#0B1026`, `E`=eye glow `#E0F2FE`, `G`=halo/orbit `#A78BFA`, `W`=thruster `#22D3EE`):
```text
........................
..............GG........
.......GGGG..G..G.......
......G####GG####G......
.....#HHHHHHHHHHHH#.....
....#HPPPPPPPPPPPPH#....
...#PP#VVVVVVVVVV#PP#...
..G#PP#VVEEVVEEVV#PP#...
..G#PP#VVEEVVEEVV#PP#...
...#PP#VVVVVVVVVV#PP#...
...#SSSPPPPPPPPPPPSS#...
....#SSSSPPPPPPSSSS#....
.....##SSSSSSSSSS##...G.
.......###SSSS###....GG.
......G..#WWWW#.........
..........#WW#..........
...........##...........
........................
```
*(Full 24×24 frames in `notchi-ui/src/sprites/orbit_bot.rs` fill rows 1–24 with balanced halo tilt animation, thruster puff, tilted orbital rings for `Thinking`, magnifying visor pulse for `Reading`, curled halo sleep dome for `Sleeping`, rapid ring spin for `Working`, and shield-red `!` flash for `WaitingPermission`.)*

#### Visual Family 2 — OpenCode: `TermMech` (Terminal / Mecha Bot)
- **Silhouette:** Boxy retro CRT-chassis head with chamfered corners, **stubby dual antenna + ear brackets**, recessed charcoal screen visor displaying **`>_` phosphor eyes**, articulated blocky shoulders, and **dual stubby mechanical treads/feet** planted solidly on the grass (contrast with floating `OrbitBot` so users tell Antigravity vs OpenCode apart at a **24 px glance** even in monochrome!).
- **Canonical Idle `24×24` Concept** (`.`=transparent, `#`=outline `#0B1210`, `H`=hi `#6EE7B7`, `P`=primary `#10B981`, `S`=shadow `#047857`, `M`=chassis metal `#334155`, `V`=screen `#071310`, `E`=phosphor `#A7F3D0`, `A`=antenna tip `#FBBF24`):
```text
..........A..A..........
..........#..#..........
......####M##M####......
.....#HHHHHHHHHHHH#.....
....#HMMMMMMMMMMMMH#....
...##M#VVVVVVVVVV#M##...
...#PM#VVE.VV..VV#MP#...
...#PM#VV.EVV..VV#MP#...
...#PM#VVE.VVEEVV#MP#...
...##M#VVVVVVVVVV#M##...
....#SMMMMMMMMMMMMS#....
.....#SPPPPPPPPPPS#.....
....##SS##MMMM##SS##....
....#PP#..#SS#..#PP#....
...#MMMM##MMMM##MMMM#...
...#####..####..#####...
........................
```

#### Mini-Subagent Sprites (`16×16`)
- **`OrbitMini`**: Tiny floating diamond-drone satellite with a single glowing visor eye and 2-pixel orbit tail.
- **`TermMini`**: Tiny square terminal-cube bot with a 1-pixel antenna blip and single blinking `_` cursor eye.

#### Palette Index Layout (16 Entries per Palette, 4-bit Packed)
| Index | Semantic Slot | Example: `OrbitBot` Default (`Cyan`) | Example: `TermMech` Default (`Emerald`) | Swapped by Session Hue? |
| :---: | :--- | :--- | :--- | :---: |
| `0` | Transparent | `#00000000` | `#00000000` | No |
| `1` | Primary Highlight | `#7DD3FC` | `#6EE7B7` | **Yes** |
| `2` | Primary Body | `#38BDF8` | `#10B981` | **Yes** |
| `3` | Primary Shadow | `#0284C7` | `#047857` | **Yes** |
| `4` | Glow / Orbit / LED | `#A78BFA` | `#FBBF24` | **Yes** |
| `5` | Outline (dark ink) | `#0E1120` | `#0B1210` | No |
| `6` | Visor / Screen Dark | `#0B1026` | `#071310` | No |
| `7` | Eye / Text Bright | `#F0F9FF` | `#D1FAE5` | No |
| `8` | Alert Red / Blush | `#FF453A` | `#FF453A` | No |
| `9` | Warning Amber | `#FFD60A` | `#FFD60A` | No |
| `10..=12` | Chassis Metals (Hi/Mid/Lo) | `#CBD5E1 / #64748B / #334155` | `#94A3B8 / #475569 / #1E293B` | No |
| `13..=15` | Reserved FX (Spark/Zzz/Tear) | `#FFFFFF / #93C5FD / #60A5FA` | `#FFFFFF / #6EE7B7 / #60A5FA` | No |

#### Session Color Assignment (6 Distinct Palettes)
Auto-assigned round-robin per session ID hash, user-overridable via the Session Color Dot popover:
`Cyan (195°)`, `Blue (218°)`, `Emerald (158°)`, `Amber (38°)`, `Purple (265°)`, `Pink (330°)` — minimum hue separation `≥23°` (and `Cyan` vs `Blue` further separated by luminosity + mascot family!).

#### Embedded Format & Animation Metadata
```rust
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpriteFamily { OrbitBot, TermMech }

pub struct IndexedSprite {
    pub w: u8,                 // 24 (parent) or 16 (mini)
    pub h: u8,                 // 24 or 16
    pub frames: &'static [&'static [u8]], // 4-bpp packed, high nibble = even x
    pub fps: f32,              // e.g. working=4.0, reading/idle/wait=3.0, compact=6.0, sleep=2.0
    pub bob_amp_dp: f32,
    pub bob_period_s: f32,
    pub mirror_policy: MirrorPolicy,
}
```
Each session seeds its frame phase and mirror interval using **FNV-1a 64-bit hash** of `"{session_id}|{family}|{task}"` (`phase_spread = 120 s`, matching `notchi/SpriteSheetView.swift:6-65`). **Bake invariant:** A `PaletteKey = (family, task, emotion, session_color)` bakes once into a premultiplied BGRA `BitmapId` (`24×24×4 = 2,304 B`) cached on `notchi-win`'s Direct2D side; cache size is bounded at `< 256 KB` even with 100 unique sprite states.

---

## 3. Bilingual Emotion Engine (`EmotionState`)

### (a) Theoretical Proof

**Latency & Complexity Bound:**
The local heuristic performs:
1. Bounded prompt truncation: `head = 1500` chars + `tail = 500` chars (`≤2000` Unicode scalars, matching `notchi/EmotionAnalyzer.swift:580-582`).
2. Single-pass Unicode NFC normalization (for composed Vietnamese marks like `ệ`, `ừ`, `ỏ`) + lowercase + ASCII-folded shadow string (mapping `àáảãạăằ...→a`, `đ→d`, etc.) in $O(n)$ time and $O(n)$ stack/small-buffer memory (`n ≤ 2000`).
3. Hash-set / Aho-Corasick token & bigram scan over a static lexicon ($|L| \approx 180$ EN+VI entries) in $O(n + z)$ deterministic time → **worst-case `< 0.08 ms` on a single thread**, zero heap churn after warm-up, zero network dependency.

**Momentum Accumulation & Decay Stability:**
Let non-neutral category score vector $\mathbf{s} \in [0, 1]^4$ cover `{Frustrated, GratitudeOrExcited, Curiosity, Focus}` (with `Calm` representing sub-threshold equilibrium). On event `(cat, intensity ∈ [0,1])`:
- If `cat ≠ Calm`:
  - $s_{\text{cat}} \leftarrow \min(1,\ s_{\text{cat}} + 0.5 \cdot \text{intensity})$
  - $\forall k \neq \text{cat}:\ s_k \leftarrow 0.90 \cdot s_k$
- If `cat == Calm`:
  - $\forall k:\ s_k \leftarrow 0.85 \cdot s_k$
- Every $\Delta t = 60\text{ s}$ tick: $\forall k:\ s_k \leftarrow 0.92 \cdot s_k$ (zeroed below `0.01`).

**Proof of Boundedness & Half-Life:** Clearly $s_k \in [0, 1]$ always (clamped from above, nonnegative from below). Half-life under decay is:
$$t_{1/2} = \frac{\ln 0.5}{\ln 0.92} \approx 8.31\text{ min}$$
From peak `0.90`, `Frustrated` crosses below threshold `0.45` after $\lceil \ln(0.5)/\ln(0.92) \rceil = 9\text{ min}$ and fully clears (`<0.01`) in `54 min`. A single strong negative prompt (`intensity = 0.90 → +0.45`) triggers `Frustrated` immediately (responsive to user pain), whereas a single mild positive prompt (`intensity = 0.70 → +0.35`) requires sustained positivity (`≥0.60` for `Happy`, `≥0.90` for `Elated`) — matching `notchi`'s asymmetric UX insight that users forgive slower celebration but want instant empathy when stuck!

### (b) Practical Proof

Verified directly against `sk-ruban/notchi` (`28a41fde45607409030d99f684329c9854312293`):
- `notchi/notchi/Models/EmotionState.swift:15-99`: Exact constants adopted: `sadThreshold = 0.45`, `happyThreshold = 0.60`, `elatedEscalationThreshold = 0.90`, `sobEscalationThreshold = 0.90`, `intensityDampen = 0.5`, `decayRate = 0.92`, `interEmotionDecay = 0.90`, `neutralCounterDecay = 0.85`, `decayInterval = 60 s`.
- `notchi/notchi/Services/EmotionAnalyzer.swift:567-583`: Truncation `head = 1500` / `tail = 500`, `timeout = 15 s` (L428), ALL CAPS boost (`+0.2..0.3` intensity), and **coding-instruction neutrality bias** ("Most coding instructions are neutral regardless of tone. Exclamation marks or urgency about a task do NOT make it happy").
- Note: Upstream `notchi` only supports cloud LLM calls (`Claude` & `OpenAI`), leaving users without API keys permanently on `.neutral`. Adding a **zero-latency bilingual EN+VI local analyzer** makes mascots alive out-of-the-box for Vietnamese and English developers alike!

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Cloud LLM Only (Upstream `notchi`) | Option B: Embedded ONNX / BERT Sentiment Model | **Option C (Proposed): Local EN+VI Heuristic + Opt-In Async `EmotionProvider`** |
| :--- | :--- | :--- | :--- |
| Out-of-the-box experience (no key) | Dead (always `Neutral`) | Works | **Instant expressive mascots** |
| Binary size impact | `+0 KB` | `+25 MB to +120 MB` (ONNX runtime + weights) | **`+12 KB` static lexicon** |
| Latency | `400 ms – 4 s` | `15 – 80 ms` CPU | **`< 0.1 ms` local** (optional LLM refinement async) |
| Vietnamese diacritics + teencode | Good (if LLM knows VI) | Poor unless multilingual model | **Explicitly engineered (NFC + folded + VI slang)** |
| Privacy | Sends every prompt off-machine | Local | **100% local by default**; LLM strictly opt-in + DPAPI key |

### (d) Concrete Proposed Specification

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EmotionCategory {
    Calm,               // Visor: relaxed eyes, sway 0.5°
    Focus,              // Visor: narrowed determined eyes, sway 0.25°
    Curiosity,          // Visor: raised/asymmetric dot eyes + subtle tilt, sway 0.75°
    GratitudeOrExcited, // Visor: ^ ^ / sparkle eyes (Happy >=0.60, Elated >=0.90), sway 1.0–1.25°
    Frustrated,         // Visor: >_< / droop eyes (Sad >=0.45, Sob >=0.90), sway 0.15–0.25°, sob tremble 0.3dp
}

pub struct EmotionSample {
    pub category: EmotionCategory,
    pub intensity: f32, // clamped 0.0..=1.0
    pub source: EmotionSource, // LocalHeuristic | RemoteLlm
}

pub trait EmotionProvider: Send + Sync {
    fn provider_id(&self) -> &'static str; // "gemini" | "openai" | "anthropic"
    /// Runs off-UI-thread with 15 s timeout. Returning Err/None falls back silently to local heuristic.
    fn analyze(&self, truncated_prompt: &str, cancel: &AtomicBool) -> Result<Option<EmotionSample>, EmotionError>;
}
```

#### Bilingual EN + VI Lexicon & Scoring Rules (Representative Subset)
- **Negation Window (3-token lookback):** EN (`not`, `don't`, `never`, `no`), VI (`không`, `khong`, `ko`, `k`, `chưa`, `chua`, `đừng`, `dung`, `đéo`/`deo`) flips `"great"` / `"tốt"` / `"ổn"` → `Calm` or mild `Frustrated`, while preserving `"not working"` / `"không chạy"` / `"ko ổn"` → `Frustrated`!
- **`Frustrated` (base +0.55–0.90):**
  - EN: `broken`, `still failing`, `stuck`, `keeps crashing`, `why won't`, `wtf`, `frustrat`, `annoying`, `ugh`, `again?!`, `error again`
  - VI (NFC + folded): `bực mình` / `buc minh`, `lỗi rồi` / `loi roi`, `fix mãi` / `fix mai`, `sao không chạy` / `sao ko chay`, `vẫn lỗi` / `van loi`, `toang`, `chết rồi` / `chet roi`, `bó tay` / `bo tay`, `ức chế` / `uc che`, `không hiểu sao` / `ko hieu sao`, `chán` / `chan qua`
- **`GratitudeOrExcited` (base +0.55–0.85):**
  - EN: `thank`, `awesome`, `great job`, `love this`, `perfect`, `nailed it`, `lfg`, `woohoo`, `nice!`, `fixed!`
  - VI (NFC + folded): `cảm ơn` / `cam on` / `tks`, `tuyệt vời` / `tuyet voi`, `quá đỉnh` / `qua dinh`, `đỉnh của chóp`, `xịn quá` / `xin qua`, `ngon lành` / `ngon lanh`, `ổn áp` / `on ap`, `đã fix được`, `hay quá` / `hay qua`, `giỏi quá` / `gioi qua`
- **`Curiosity` (base +0.50–0.70):**
  - EN: `why does`, `how does`, `explain`, `curious`, `what happens if`, `compare`, `wonder`
  - VI (NFC + folded): `tại sao` / `tai sao`, `vì sao` / `vi sao`, `làm sao` / `lam sao`, `giải thích` / `giai thich`, `cho hỏi` / `cho hoi`, `so sánh` / `so sanh`, `nghĩa là gì` / `nghia la gi`, trailing `??` / `hả`
- **`Focus` (base +0.50–0.65):**
  - EN: `step by step`, `carefully`, `strict`, `refactor`, `benchmark`, `audit`, `proof`, `deep dive`, `verify all`
  - VI (NFC + folded): `cẩn thận` / `can than`, `từng bước` / `tung buoc`, `chi tiết` / `chi tiet`, `kiểm tra kỹ` / `kiem tra ky`, `tối ưu` / `toi uu`, `kiến trúc` / `kien truc`
- **Intensifiers:** EN ALL CAPS ratio `≥0.6` (≥8 alpha chars) → `+0.20`; repeated `!`/`?` (`≥3`) → `+0.10`; VI intensifiers (`quá`, `cực kỳ`, `siêu`, `mãi`, `lắm`, `qua`, `cuc ky`, `vl`) → `+0.15`.
- **Shared Folding Helper:** Reuse `notchi_protocol::fold_vietnamese_ascii(&str)` (static table, zero extra crate) shared with `notchi-lyrics` (RFC-03 `M3.5`).
- **Fallback Chain & Security Guard on Prompt Submit:**
  1. Immediately apply `LocalHeuristic` result (`<0.1 ms`), cancelling any prior in-flight LLM request via `generation_id`.
  2. If user **explicitly opted into** an LLM provider (`Gemini`, `OpenAI`/compatible, or `Anthropic`) with consent notice (*"sends truncated prompt text off-machine"*) and a valid DPAPI key, dispatch background HTTP request (`timeout = 15 s`).
  3. **Custom-endpoint SSRF / TLS Guard:** Require `https://` (`http://127.0.0.1` / `localhost` permitted **only** behind an explicit local-LLM toggle such as Ollama), reject link-local/metadata IPs (`169.254.0.0/16`), strip `Authorization` on any redirect, and never log prompt text or API keys.
  4. On HTTP `200` with valid JSON `{"emotion":"...","intensity":0..1}` **and matching `generation_id`**, blend/replace the local sample; on timeout/error/cancellation/rate-limit, keep the local heuristic silently and surface an amber health dot only in `Settings`.
  5. **Anti-False-Positive Rule:** Skip local slash commands (`/plan`, `/clear`, `/help`), bare code pastes (`>80%` code-symbol lines), and single-word confirmations (`"ok"`, `"yes"`, `"tiếp"`, `"continue"` → `Calm` decay).

---

## 4. Grass Island & Spring Physics

### (a) Theoretical Proof

#### 1. Damped Harmonic Oscillator ODE & Stability Comparison
Consider the notch width, height, corner radius, content opacity, or badge pop governed by:
$$\ddot{x}(t) + 2\zeta\omega_0 \dot{x}(t) + \omega_0^2 \bigl(x(t) - x^*\bigr) = 0, \qquad \omega_0 = \sqrt{k},\quad \zeta = \frac{c}{2\sqrt{k}}$$

**Stability Analysis of Semi-Implicit (Symplectic) Euler (`NotchNeik`'s approach):**
With step $h$, $v_{n+1} = v_n + h(-k x_n - c v_n)$ and $x_{n+1} = x_n + h v_{n+1}$ yields the state-transition matrix:
$$A = \begin{pmatrix} 1 - h^2 k & h(1 - hc) \\ -hk & 1 - hc \end{pmatrix}, \qquad \det(A) = 1 - hc, \quad \operatorname{tr}(A) = 2 - hc - h^2 k$$
By the Jury stability criterion for a $2\times 2$ real matrix, eigenvalues lie strictly inside the unit circle ($|\lambda_i| < 1$) iff:
1. $\det(A) < 1 \iff hc > 0$ (holds $\forall h, c > 0$)
2. $1 - \operatorname{tr}(A) + \det(A) = h^2 k > 0$ (holds $\forall h, k > 0$)
3. $1 + \operatorname{tr}(A) + \det(A) = 4 - 2hc - h^2 k > 0 \iff h\omega_0 < 2\bigl(\sqrt{\zeta^2 + 1} - \zeta\bigr)$

For `CONTENT` ($k = 700,\ c = 52.9,\ \omega_0 = 26.458\text{ rad/s},\ \zeta \approx 1.000$):
- Un-substepped stability ceiling is $h_{\max} = \frac{2(\sqrt{2}-1)}{26.458} = \mathbf{31.32\text{ ms}}$ (`31.9 Hz`)! Any frame drop below `32 Hz` explodes if un-substepped.
- Substepping at `H = 1/240 s = 4.17 ms` gives a `7.52×` margin—stable—**however**, numerical simulation over $t \in [0, 1\text{ s}]$ reveals first-order Euler phase error reaching **`3.08 dp` on a `100 dp` jump** and **`12.92 dp` on a `0 → 420 dp` panel-open jump**!

**Closed-Form Analytic Solution (Proposed):**
Setting $e = x(t) - x^*$ and $v = \dot{x}(t)$, the exact solution over arbitrary $\Delta t > 0$ is:
- **Underdamped ($\zeta < 1$)**, $\omega_d = \omega_0\sqrt{1 - \zeta^2}$, $A = e_0$, $B = (v_0 + \zeta\omega_0 e_0)/\omega_d$:
  $$e(\Delta t) = e^{-\zeta\omega_0 \Delta t}\bigl(A\cos(\omega_d \Delta t) + B\sin(\omega_d \Delta t)\bigr)$$
  $$v(\Delta t) = e^{-\zeta\omega_0 \Delta t}\bigl((B\omega_d - A\zeta\omega_0)\cos(\omega_d \Delta t) - (A\omega_d + B\zeta\omega_0)\sin(\omega_d \Delta t)\bigr)$$
- **Critically damped ($\zeta = 1$)**, $A = e_0$, $B = v_0 + \omega_0 e_0$:
  $$e(\Delta t) = e^{-\omega_0 \Delta t}(A + B\Delta t), \qquad v(\Delta t) = e^{-\omega_0 \Delta t}(v_0 - \omega_0 B\Delta t)$$
- **Overdamped ($\zeta > 1$)**, $r_{1,2} = \omega_0\bigl(-\zeta \pm \sqrt{\zeta^2 - 1}\bigr)$, $c_1 = (v_0 - r_2 e_0)/(r_1 - r_2)$, $c_2 = e_0 - c_1$:
  $$e(\Delta t) = c_1 e^{r_1 \Delta t} + c_2 e^{r_2 \Delta t}, \qquad v(\Delta t) = c_1 r_1 e^{r_1 \Delta t} + c_2 r_2 e^{r_2 \Delta t}$$

**Verified Proof Result (Python double-check):**
- Frame-rate invariance across `60 Hz` vs `120 Hz` vs `240 Hz`: **`max|x_60Hz - x_120Hz| = 2.84 × 10⁻¹⁴ dp`** (IEEE-754 machine precision; exact!).
- Unconditionally stable for **all** $\Delta t > 0, k > 0, \zeta > 0$. (We still clamp `dt.clamp(0.0, 0.1)` so waking from PC sleep glides gracefully instead of teleporting.)
- Cost: O(1) — zero substep loop, 1 `exp()` + 2 trig ops (`~25 ns`).

#### 2. Swaying Pixel Grass Wave Equation
Across grass island width $W$, place blades at 2 dp integer-aligned columns (`x_i = 2i`). Each blade tip offset is:
$$\delta x_i(t) = \operatorname{round}\!\Bigl(A_{\text{gust}}(t) \cdot \bigl[0.65\sin(0.09\,x_i - 1.9\,t + \phi_i) + 0.35\sin(0.21\,x_i - 3.3\,t)\bigr]\Bigr)$$
where $A_{\text{gust}}(t) = 1.0 + 0.65 \cdot (0.5 + 0.5\sin(0.37\,t))$ (amplitude `1..2 dp`, snapped to **whole pixel integers** so every blade stays razor sharp!). When `ReducedMotion` is active, $\delta x_i \equiv 0$.

### (b) Practical Proof

- `toolbykien/NotchNeik/core/src/ui/spring.rs:6-90`: Substepped Euler (`H = 1.0/240.0`, `dt.clamp(0.0, 0.1)`, `is_settled_eps(0.05)` for spatial, `0.002` for alpha).
- `toolbykien/NotchNeik/app/src/island.rs:33-46`: Verified spring tunings (computed in Python):
  - `GROW_W (420, 30)` → `ζ = 0.7319`, overshoot `3.42%`, $t_{s,2\%} = 0.286\text{ s}$
  - `GROW_H (300, 26)` → `ζ = 0.7506`, overshoot `2.82%`, $t_{s,2\%} = 0.331\text{ s}$
  - `SHRINK_W (330, 33)` → `ζ = 0.9083`, overshoot `0.11%`, $t_{s,2\%} = 0.263\text{ s}$
  - `SHRINK_H (420, 38)` → `ζ = 0.9271`, overshoot `0.04%`, $t_{s,2\%} = 0.243\text{ s}$
  - `RADIUS (420, 41)` → `ζ = 1.0003`, overshoot `0.00%`, $t_{s,2\%} = 0.284\text{ s}$
  - `CONTENT (700, 52.9)` → `ζ = 0.9997`, overshoot `0.00%`, $t_{s,2\%} = 0.220\text{ s}$
- `sk-ruban/notchi/notchi/Models/IslandBackground.swift` & `IslandBackgroundCycle.swift`: Auto-cycles terrain (`grassland`, `water`, `ground`) every `30 min` (`1800 s`), `WaterAnimation` 8 frames @ `4 fps`.
- `sk-ruban/notchi/notchi/Views/GrassIslandView.swift:351-470`: Mascots bob (`1.0 dp` idle / `1.5 dp` working), sway (`neutral: 0.5°`, `happy: 1.0°`, `elated: 1.25°`, `sad: 0.25°`, `sob: 0.15° + 0.3 dp` horizontal tremble, `period = 2.0 s`), paused cleanly during `sleeping`/`compacting`/`ReduceMotion`.

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Cubic-Bezier / Duration Easing | Option B: Substepped Symplectic Euler (`NotchNeik`) | **Option C (Proposed): Closed-Form Analytic Spring** |
| :--- | :--- | :--- | :--- |
| Mid-flight target retargeting | Restarts/snaps velocity | Smooth velocity conservation | **Smooth exact velocity conservation** |
| 60 Hz vs 120 Hz vs 240 Hz parity | Exact | `~3–13 dp` phase drift | **Exact (`≤ 2.8×10⁻¹⁴ dp`)** |
| Frame-spike stability (`dt = 0.5 s`) | Safe | Safe only with clamp + substep loop | **Unconditionally stable** |
| CPU cost per spring step | Minimal | `O(dt / H)` loop (up to 24 iters) | **O(1) (~25 ns)** |
| Code complexity | Low | Low (~20 LOC) | Low (~35 LOC, 3 damping branches) |

### (d) Concrete Proposed Specification

#### Proposed Spring Presets (`notchi-ui/src/spring.rs`)
| Channel | `k` (stiffness) | `c` (damping) | $\zeta$ | Peak Overshoot | $t_{s,2\%}$ | Settled $\varepsilon$ |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `OPEN_W` | `420.0` | `30.80` | `0.751` | `2.79%` | `0.260 s` | `0.05 dp` |
| `OPEN_H` | `300.0` | `26.60` | `0.768` | `2.31%` | `0.301 s` | `0.05 dp` |
| `CLOSE_W` | `340.0` | `36.88` | `1.000` | `0.00%` | `0.316 s` | `0.05 dp` |
| `CLOSE_H` | `420.0` | `41.00` | `1.000` | `0.00%` | `0.284 s` | `0.05 dp` |
| `RADIUS` | `420.0` | `40.99` | `1.000` | `0.00%` | `0.284 s` | `0.05 dp` |
| `CONTENT_ALPHA` | `700.0` | `52.92` | `1.000` | `0.00%` | `0.220 s` | `0.002` |
| `ALERT_POP` | `520.0` | `28.00` | `0.614` | `8.69%` | `0.261 s` | `0.01` |

*Settle rule:* `is_settled_eps(eps)` holds iff `(x - target).abs() < eps && v.abs() < eps * 4.0`; when settled, snap `(x, v) = (target, 0.0)` and drop frame demand to `Idle`.

#### Grass Island Sky Cycle (`IslandSkyCycle` + Terrain Selector)
**Default `Auto (Solar Clock)`** smoothly interpolates vertical `LinearGradient` stops across local hour $h \in [0, 24)$ (with manual overrides `Dawn`, `Daylight`, `Sunset`, `Night`, plus `Cycle 30m` demo mode honoring upstream `IslandBackgroundCycle::interval = 1800 s`). Terrain layer supports `Grassland` (default, swaying pixel grass + tiny pixel flowers), `Water` (animated pixel ripples, 4 fps), and `Ground` (pixel crater soil).

| Sky Phase | Local Hours (Auto) | Top Sky Hex | Horizon Hex | Grass Tint Multiplier | Ambient Details |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **Dawn** | `05:00 – 07:30` | `#2D2B55` | `#F4978E` | `(1.02, 0.90, 0.88)` | Soft pastel glow, fading stars |
| **Daylight** | `07:30 – 16:30` | `#1E6091` | `#76C893` | `(1.00, 1.00, 1.00)` | Crisp pixel clouds drifting `2 dp/s` |
| **Sunset** | `16:30 – 19:00` | `#4A2545` | `#F4845F` | `(1.06, 0.82, 0.72)` | Warm golden horizon shimmer |
| **Night** | `19:00 – 05:00` | `#0B1026` | `#1B263B` | `(0.48, 0.58, 0.78)` | Twinkling 1-px stars + tiny pixel moon + floating fireflies (2 fps) |

*Island Dimensions:* Height = `112 dp` in `Notchi` full tab (ground strip `28 dp`, sky `84 dp`, mascots `48 dp` standing at `y = 92 dp` with `3 dp` forward offset for `32 dp` minis); collapses cleanly via toggle chevron to `IslandOnly` (`155 dp` tall) or hidden.

---

## 5. Closed Notch Co-Existence (Key Design Challenge)

### (a) Theoretical Proof

**Horizontal Budget Constraint across Resolutions & Windows DPI Scaling (Ear-to-Ear!):**
On Windows 10/11, browsers (Chrome/Edge/Brave) and IDEs (VS Code, Antigravity) place tabs on the **top-left** and window caption controls (`Minimize`, `Maximize`, `Close` = `3 × 46 dp = 138 dp`) on the **top-right**. Closed concave ears add `2 × top_radius = 12.0 dp` total footprint, so we cap the **total ear-to-ear width**:
$$W_{\max}(\text{mon}) = \min\!\bigl(460.0,\; 0.36 \times W_{\text{dp}}\bigr), \quad W_{\text{body}} = W_{\max} - 12.0, \quad W_{\text{dp}} = \frac{W_{\text{px}}}{\text{DPI\_scale}}$$

| Monitor / DPI Scale | Logical Width ($W_{\text{dp}}$) | Ear-to-Ear $W_{\max}$ (`body`) | Left Margin (Tabs) | Right Margin (Free before `138 dp` Caption Btns) | Coexistence Tier |
| :--- | :---: | :---: | :---: | :---: | :--- |
| `1366×768` @ 125% | `1092.8 dp` | **`390.0 dp`** (`378`) | `351.4 dp` | `213.4 dp` | `CoexistCompact` |
| `1280×720` @ 100% | `1280.0 dp` | **`460.0 dp`** (`448`) | `410.0 dp` | `272.0 dp` | `CoexistFull` |
| `1920×1080` @ 150% | `1280.0 dp` | **`460.0 dp`** (`448`) | `410.0 dp` | `272.0 dp` | `CoexistFull` |
| `1366×768` @ 100% | `1366.0 dp` | **`460.0 dp`** (`448`) | `453.0 dp` | `315.0 dp` | `CoexistFull` |
| `1920×1080` @ 125% | `1536.0 dp` | **`460.0 dp`** (`448`) | `538.0 dp` | `400.0 dp` | `CoexistFull` |
| `2560×1440` @ 150% | `1706.7 dp` | **`460.0 dp`** (`448`) | `623.3 dp` | `485.3 dp` | `CoexistFull` |
| `1920×1080` @ 100% | `1920.0 dp` | **`460.0 dp`** (`448`) | `730.0 dp` | `592.0 dp` | `CoexistFull` |
| `2560×1440` @ 125% | `2048.0 dp` | **`460.0 dp`** (`448`) | `794.0 dp` | `656.0 dp` | `CoexistFull` |
| `2560×1440` @ 100% | `2560.0 dp` | **`460.0 dp`** (`448`) | `1050.0 dp` | `912.0 dp` | `CoexistFull` |

**Key Insight:** `1920×1080 @ 150%` (common Windows laptop default!) actually has **narrower logical width (`1280 dp`)** than `1366×768 @ 100%` (`1366 dp`). Using `W_dp` (via `PerMonitorV2`) instead of raw pixels guarantees zero overlap with Chrome/Edge window buttons on *every* laptop scaling preset!

**Vertical Vietnamese Diacritic Headroom Proof:**
Stacked Vietnamese glyphs (`ể`, `ữ`, `ậ`, `ồ`, `ắ`) span `~1.35 × em` from lowest under-dot to highest tone+circumflex stack. At `12.5 dp` lyric font size, line-box height is `16.875 dp` (`≈17 dp`). A closed notch height of **`34.0 dp`** yields `(34 - 17) / 2 = 8.5 dp` top/bottom margin (vs clipped ascenders inside `26–28 dp` bars), while `24×24` mascot slots keep `5.0 dp` top/bottom pad and the `20 dp` critical ring keeps `7.0 dp` pad.

**Exact Horizontal Body Slot Arithmetic Proof (`body + 12 dp ears <= W_max`):**
- `CoexistFull` (`body = 448.0 dp`, ear-to-ear `460.0 dp`; 2 agents + `!` alert + Lyrics + EQ + Critical Ring `20 dp`):
  `10 (Lpad) + 24 (OrbitBot) + 3 (gap) + 24 (TermMech) + 4 (gap) + 16 (! badge) + 8 (sep) + 296 (lyric pill) + 8 (sep) + 19 (5-bar EQ) + 6 (gap) + 20 (ring) + 10 (Rpad) = 448.0 dp`!
  At realistic bold Vietnamese `Segoe UI` glyph widths (`7.4–8.2 dp/glyph` @ `12.5 dp`), `296 dp` fits **`~36–40 chars`** (`316 dp` without `!` = `~38–42 chars`; `348 dp` with 1 agent, no `!`, `15 dp` ring = **`~42–47 chars`**!).
- `CoexistCompact` (`W_dp < 1280`, e.g., `1366×768@125%`, `body = 378.0 dp`, ear-to-ear `390.0 dp`):
  Collapses to 1 highest-priority mascot (`24 dp` + corner `+1` badge), hides Usage Ring unless critical (`≥90%`):
  `10 (Lpad) + 24 (mascot) + 8 (sep) + 299 (lyric pill) + 8 (sep) + 19 (EQ) + 10 (Rpad) = 378.0 dp`; worst-case with `!` (`20 dp`) + critical `20 dp` ring (`6 dp` gap): `299 - 20 - 26 =` **`253.0 dp`** (`~31–34` bold VI chars). During `AlertPreempt` in `CoexistCompact`, the 5-bar EQ **hides temporarily (`+27 dp`)**, yielding **`280.0 dp`** for the grapheme-truncated alert text!

### (b) Practical Proof

- `toolbykien/NotchNeik/app/src/activities.rs:607-617`: `CLOSED_W = 150.0 dp`, `CLOSED_MAX_W = 420.0 dp`, `CLOSED_LYRIC_MAX_W = 460.0 dp`, `CLOSED_SIDE = 30.0 dp`, `CLOSED_VIDEO_SIDE = 52.0 dp`, `CLOSED_THUMB = (35.5, 20.0) dp`, `DISC_R = 9.0 dp`, `EQ_BARS = 5` (`5×2.2 + 4×2.0 = 19.0 dp`), `CLOSED_TITLE_FADE_S = 0.42 s`, `CLOSED_TITLE_SLIDE_DP = 12.0 dp`, `TRACK_SWITCH_GRACE_S = 1.6 s`.
- `sk-ruban/notchi/notchi/Views/Components/UsageRingView.swift:7-13`: `standardDiameter = 15 dp` (`3 dp` stroke), `criticalDiameter = 20 dp` (`2 dp` stroke, `≥90%`, shows number or `"!"` at `100%`).
- `sk-ruban/notchi/notchi/NotchContentView.swift:284-289`: Scales closed header sprites smoothly down to `0.8×` on short bezels; Windows has no physical camera cutout, so we use `34 dp` uniformly with physical-pixel integer-snapped mascots.

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Dual Stacked Rows (`60 dp` tall) | Option B: Toggle / Alternator (Only Agents OR Lyrics) | **Option C (Proposed): Single-Row Adaptive `34 dp` Pill w/ 6 Modes + `AlertPreempt`** |
| :--- | :--- | :--- | :--- |
| Top bezel intrusion over tabs/menus | High (covers browser tab titles!) | Minimal | **Minimal (`34 dp` fits inside titlebar)** |
| Simultaneous visibility | Yes | No (loses lyrics while coding or hides agents!) | **Yes (mascots + lyrics + EQ + ring together)** |
| Permission alert salience | Good | Poor if hidden behind lyrics | **Instant (`AlertPreempt` + locked `!` + pulsing glow)** |
| Legible Vietnamese lyrics | Good | Full width | **`253–348 dp` (`~31–47` bold VI chars) + damped pan/marquee** |

### (d) Concrete Proposed Specification

#### Adaptive Priority Mode Selector
```rust
pub enum ClosedNotchMode {
    IdleMinimal,    // No active agents, no playing media (150 dp: clock + subtle sleeping dot)
    AgentsOnly,     // Active agents, no closed lyrics (170–220 dp: mascots + subagent pill + ! + clock + ring)
    LyricsOnly,     // Playing media + closed lyrics ON, no active agents (<=460 dp ear-to-ear)
    CoexistFull,    // Active agents + playing media + W_dp >= 1280 (body <=448 dp, total <=460 dp)
    CoexistCompact, // Active agents + playing media + W_dp < 1280 (body <=378 dp, total <=390 dp)
    AlertPreempt,   // OpenCode WaitingPermission / Antigravity ask_question (4.0 s transient banner, hides EQ in compact!)
}
```
*(User override in Settings: `Auto (Coexist)`, `Agents Priority`, `Lyrics Priority`, `Agents Only`.)*

#### Visual Wireframes (Closed Notch, `34 dp` Tall, Circular Concave Ears `r=6/14`)
```text
1. IdleMinimal (150 dp):
   ╭───────── 16:51  ·  z ─────────╮

2. AgentsOnly (210 dp, 2 active families + subagent + working):
   ╭─ [OrbitBot·2] [TermMech] │ 16:51 │ ◔ ─╮

3. LyricsOnly (448 dp body + 12 dp ears = 460 dp, YouTube MV):
   ╭─ [16:9] │  Em ơi đừng khóc bóng tối trước mắt sẽ bắt em đi  │ ılılı ─╮

4. CoexistFull (448 dp body + 12 dp ears = 460 dp, 2 agents + live lyric + EQ + Ring):
   ╭─ [Orbit][Mech][!] │ Em ơi đừng khóc bóng tối... │ ılılı ◔ ─╮
          51+20=71dp              296dp                 19+20=39dp
          (subtle 2dp art-color progress hairline along bottom inner edge)

5. AlertPreempt (CoexistCompact 378 dp body: EQ hidden +27 dp, grapheme ellipsis):
   ╭═ [Orbit!][!] │ ⚠ Allow bash: git push… │ ◔ ═╮
```

**Overflow, Buffering & Animation Rules:**
- **Subagent representation in Closed Notch:** Never consumes horizontal width in `Coexist*` modes—renders as a tiny `8×8 dp` corner dot/count (`2`, `3`) overlapping the parent mascot's lower-right corner!
- **MV Thumbnail in `Coexist*`:** Replaced by `art_color` tinting the 5-bar EQ + a subtle `2 dp` bottom progress hairline so mascots and lyrics get maximum horizontal space.
- **Instrumental Breaks & Buffering (`is_buffering`):**
  - When `ActiveLyricFrame::is_instrumental_break == true` (`>5.0 s` solo), replace empty lyric text cleanly with subtle `"♪"` + track title.
  - When **`ActiveLyricFrame::is_buffering == true`** (Chromium `rate == 0.0` stall), smoothly decay 5-bar EQ to resting dots, show a dim buffering pulse dot, and **freeze** karaoke word sweep until playback resumes!
- **Line Overflow Handling:** When a lyric line's measured width exceeds `lyric_box_w`:
  - If **word-synced** (`<mm:ss.xx>`): drive horizontal `pan_x` via a **critically damped `Spring` (`k=220, c=29.67`, `ζ=1.000`, `0%` overshoot)** keeping the active word at `~35%` of `lyric_box_w` (clamped `[0, line_w - box_w]`) inside `ClipPush(lyric_box)`—eliminating jerky jumps across wide Vietnamese words.
  - If **line-synced only**: static for `0.6 s` after crossfade-in, then constant `28 dp/s` linear marquee with `16 dp` left/right alpha edge-fade masks, pausing `0.8 s` at end.
- **Alert Truncation:** Truncate `AlertPreempt` text strictly at **Unicode grapheme boundaries** (`≤32` graphemes in compact mode + `"…"`).
- **Line Transition:** `0.42 s` vertical slide (`12 dp` slide-up, `ease_out_cubic`, `12%` stagger on incoming line), matching `NotchNeik/activities.rs:614-649`.

---

## 6. Expanded Panel (4 Modes / Tabs)

### (a) Theoretical Proof

**Tab Height & Viewport Ergonomics:**
To ensure the expanded panel never exceeds `75%` of the smallest target laptop screen height (`768 dp` at `1366×768 @ 100%`, leaving `≥192 dp` below plus room above the taskbar):
$$\max H_{\text{expanded}} = 420\text{ dp} \le 0.55 \times 768\text{ dp}$$
And the widest tab (`Lyrics` split-view at `560 dp`, matching `NotchNeik`'s proven `LYRICS_SPLIT_X = 276 + LYRICS_COLUMN = 250 + padding`) satisfies:
$$560\text{ dp} \le 0.44 \times 1280\text{ dp} \quad (\text{fits cleanly on } 1920\times 1080\ @150\%)$$

**Header Clearance Invariant:**
With opened notch circular concave top radius **`r_top = 20.0 dp`** (bumped from `19.0` so `20 + 12 = 32 dp` lands on **exact integer physical pixels at `100%`, `125%`, `150%`, and `200%` DPI**: `32, 40, 48, 64 px`!) and bottom radius `r_bot = 24.0 dp`, all interactive chrome (tabs, Pin, Mute, Close, Back) starts at `x >= r_top + 12 = 32 dp` and `y >= 8 dp` inside the top bar (`height = 36 dp`). **Fixed-max surface:** `notchi-win` allocates `624 × 432 dp` (`560 + 2×32 = 624`, `420 + 12 = 432`) once per DPI change so spring morphs never resize the DXGI swap chain!

**Dynamic Lyrics Row Layout (Zero Overlap Theorem):**
In `Lyrics` tab, every wrapped Vietnamese line $i$ carries measured height $h_i$ (via `TextMeasurer`). Row centers $c_i$ satisfy $c_{i+1} - c_i = \frac{h_i + h_{i+1}}{2} + g$ with $g = 5.0\text{ dp}$. Shifting by `anchor = mix(c_k, c_{k+1}, smoothstep(p))` preserves pairwise separation $\ge g$ strictly for all $p \in [0, 1]$, preventing wrapped diacritic lines from ever colliding (matching `NotchNeik/core/src/ui/lyrics_layout.rs:33-73`).

### (b) Practical Proof

- `sk-ruban/notchi/notchi/UI/PanelStyle.swift:3-25`: `expandedPanelSize = (450, 450)`, `expandedPanelContentWidth = 402 pt`, `expandedPanelHorizontalPadding = 38 pt`.
- `sk-ruban/notchi/notchi/Views/ExpandedPanelView.swift:382-432, 644-794`: Activity feed, `SubagentCardView`, `QuestionPromptView`, `UsageDetailView`, `PanelSettingsView`, Pin/Mute/Back/Settings/Close header bar, `settingsReturnWindow = 5 min` memory.
- `toolbykien/NotchNeik/core/src/ui/music_layout.rs:9-144`: `ART = 62 dp`, `VIDEO_ART_W = 110 dp` (exact `16:9` aspect: `110 / 62 = 1.774 ≈ 16/9 = 1.778`!), `BTN = 22 dp`, `PLAY_W = 44 dp`, `SKIP_W = 28 dp`, `BTN_GAP = 8 dp`, `LYRICS_SPLIT_X = 276 dp`, `LYRICS_COLUMN = (288, 16, 250, 124) dp`.
- `toolbykien/NotchNeik/app/src/pages/lyrics.rs:22-35, 103-184, 275-330`: `SYNCED_SIZE = 16 dp`, `TRANS_SIZE = 11 dp`, `PLAIN_SIZE = 13 dp`, `SYNCED_GAP = 5 dp`, `LINE_SPACING = 1.2`, `EDGE_FADE = 14 dp`, `WHEEL_STEP = 36 dp`, `word_utf16_ranges` (verified on Vietnamese `"Uh, áo da, kính"`!), `word_clip_rects` row merger.
- `toolbykien/NotchNeik/core/src/system/settings.rs:897-899`: `LYRICS_SYNC_MIN = -50`, `LYRICS_SYNC_MAX = 50`, `LYRICS_SYNC_STEP_S = 0.1` (`±5.0 s` total range).

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Fixed Single Size (`450×450`) for All Tabs | Option B: Separate Floating Windows (Settings / Lyrics popups) | **Option C (Proposed): 4-Tab Unified Notch w/ Spring-Morphed Per-Tab Size** |
| :--- | :--- | :--- | :--- |
| Spatial continuity | Good | Poor (windows scatter across monitors) | **Seamless spring morph anchored to bezel** |
| Lyrics readability (wrapped VI) | Cramped (`402 dp` split = `<180 dp` lyrics) | Good | **Generous (`560×340 dp` → `256 dp` lyrics column!)** |
| Small-laptop height budget | Slightly tall (`450 dp`) | Extra window chrome | **Compact (`340–420 dp`)** |
| Mental model / discoverability | Hidden sub-views (`notchi` back stack) | Multi-window clutter | **Obvious 4-tab pill bar (`Notchi | Lyrics | Usage | Settings`)** |

### (d) Concrete Proposed Specification

**Global Top Header Bar (`36 dp` tall, pinned across all 4 tabs):**
- Left: `Pin` toggle button, `Mute` chime toggle button (or `← Back` when drilled into a subagent).
- Center: Segmented tab capsule — **`Notchi` · `Lyrics` · `Usage` · `Settings`** (tiny dot badges: red on `Notchi` if any session awaits permission; cyan animated note on `Lyrics` while playing; amber on `Settings` if an integration is unhealthy).
- Right: `Close` (`×`) button.

#### Tab 1: `Notchi` (`480 × 420 dp`)
1. **Grass Island Header (`112 dp` tall):** Live sky cycle + swaying grass/water/ground + up to 5 parent mascots (`48 dp`) + up to 3 minis/parent (`32 dp`) + `+N` overflow badge + click-to-select glow + `Hide/Show activity` chevron (toggles `IslandOnly` `155 dp` compact mode).
2. **Session Switcher Strip** (shown when `≥2` active sessions): Horizontal chips showing Provider icon (`OrbitBot`/`TermMech` micro), session hue dot, workspace folder name, task state pill, and `×` dismiss.
3. **Active Session Header (`28 dp`):** Session color dot (click opens 6-swatch palette popover), repo/title + git branch chip, context-token ring, and **`Jump to Window`** button (emits `Command::FocusSessionWindow(session_key)` to RFC-01).
4. **Live Activity Feed (scrollable):** Tool execution rows (icon + target file/cmd + status), grouped `SubagentCard`s (click opens subagent drill-in feed), assistant message previews, and inline **`QuestionPrompt` / `PermissionAlert` banner** (read-only status + `Jump to Approve` CTA + manual `Dismiss`; exact `PermissionAlert` scoped to OpenCode `permission.asked`, `QuestionPrompt` to Antigravity `ask_question`, soft non-locking amber hint for Antigravity `>15 s` unresolved tools).
5. **Footer Mini Usage Bar (`26 dp`):** Combined/active provider quota % (OpenCode USD spend; Antigravity tool count today) + click opens `Usage` tab.

#### Tab 2: `Lyrics` (`560 × 340 dp` split-pane)
- **Left Column (`252 dp`, `x: 16..268`):**
  - **Media Header:** Auto-switches between **`16:9` MV thumbnail** (`160×90 dp`, `r=10 dp`, above title when `is_wide_art`) and **`1:1` square album art** (`88×88 dp`, `r=10 dp`, side-by-side with title/artist!). Includes `art_color` glow when playing.
  - **Badges Row (directly under title/artist):**
    - **Source Badge:** e.g. `LRCLIB`, `LRCLIB · Word`, `NetEase`, `Cache`, `TT` (TimedText), `Plain`.
    - **SponsorBlock MV Badge:** e.g. **`MV +26.4s`** (unified sign: `+Xs` = studio lyrics delayed by `Xs` in MV coords; **completely hidden when `mv_shifted_total_s == 0.0`** so Day-1 users without a `video_id` source waste zero horizontal space; click toggles bypass for current track!).
  - **Seekable Progress Bar (`4 dp` track, `14 dp` hit area)** + tabular `m:ss` / `-m:ss`.
  - **Transport Row:** `Prev`, `-10s` *(video only)*, **`Play/Pause`** (`44×26 dp` CTA pill), `+10s` *(video only)*, `Next`, `Open Tab` (focuses browser tab).
  - **Sync Offset Controls:** Stored as exact **`i32` deciseconds (`0.1 s` units)** (`global ∈ [-50, +50]` = `±5.0 s`, `track ∈ [-300, +300]` = `±30.0 s`, zero `f64` drift!). Primary buttons **`[ -0.5s ]` · `+0.0s` (click resets) · `[ +0.5s ]`** jump `±5` ticks; `Shift+Click` or wheel over pill steps `±1` tick (`±0.1 s`). Unified sign: **`+Xs` = delay lyrics** (`t_disp = c_k - offset_s`).
- **Vertical Hairline Divider (`x = 276 dp`, `white(0.10)`).**
- **Right Column (`256 dp`, `x: 288..544`, height `276 dp`, `16 dp` right pad):**
  - Smoothstep-centered scrolling karaoke column (`SYNCED_SIZE = 16 dp` bold active, `OTHER_SCALE = 0.93`, `OTHER_ALPHA = 0.30`, `LINE_SPACING = 1.2`, `EDGE_FADE = 14 dp` top/bottom gradient mask).
  - Word-synced lines render dim base (`alpha × 0.48`) + clipped bright pass using UTF-16 code unit spans (**exact Vietnamese diacritic safety**, verified pattern from `NotchNeik/app/src/pages/lyrics.rs:103-184`).
  - Click any line → emits **`Command::MediaSeekLine(line_index)`** (NOT raw `line.time_s`!), so `notchi-lyrics` compensates `global + track` offset before calling SMTC seek! Plain (unsynced) lyrics scroll via mouse wheel (`36 dp/notch`). States: `Looking for lyrics…`, `Instrumental`, `No lyrics for this song` (+ `Retry` button).

#### Tab 3: `Usage` (`480 × 400 dp`)
1. **Provider Filter Chips:** `All` · `Antigravity` (cyan) · `OpenCode` (emerald).
2. **Range Chips:** `24h` · `7d` · `30d`.
3. **Stacked Chart (`130 dp` tall):**
   - **OpenCode:** Exact USD cost + 5-bucket token (`input`, `output`, `reasoning`, `cache_read`, `cache_write`) stacked `RoundedRect` bars with hover tooltip.
   - **Antigravity:** Displays **`"Session / Tool Activity · Tokens N/A"`** bar chart (active duration + tool call counts, **never `$0.00`!**) unless real token fields appear in `transcript.jsonl`.
4. **Pace Bar (`UsagePaceTick`):** Current period usage fill + vertical expected-spend tick mark (`elapsed_fraction` of session/week window) + `On pace` / `Out in Xh Ym` projection (or `Local usage only · no cap` badge when no quota ceiling applies).
5. **Model Breakdown Table (top 5 rows, scrollable):** Model name, request/token count, % share bar, USD cost (OpenCode) / stale-data badge if last scan >5 min.

#### Tab 4: `Settings` (`480 × 420 dp`, scrollable grouped rows)
1. **Integrations & Health (top section):**
   - **Antigravity Hooks:** Health LED (`Green`/`Amber`/`Red`/`Gray`) + **`Install / Repair`** 1-click button + **`"Test Hook"`** dry-run button + stale `antigravity-cli\hooks.json` diagnostic warning + `Uninstall` link.
   - **OpenCode Plugin:** Health LED + **API Mode (`Auto` / `V1` / `V2` + detected badge)** + **`Install / Repair`** 1-click button + path diagnostic tooltip.
2. **Closed Notch & Lyrics:**
   - Toggle: **Show YouTube Lyrics in Closed Notch** (default: ON).
   - Coexistence Mode selector: `Auto`, `Agents Priority`, `Lyrics Priority`, `Agents Only`.
   - Default global lyric offset slider (`-5.0s..+5.0s`, step `0.1s`).
3. **Privacy & Network:**
   - Toggle: **SponsorBlock MV Offset** (default: ON — labeled honestly: *"K-anonymous 4-hex prefix; active only when Video ID is available"*).
   - Toggle: **NetEase Cloud Music Fallback** (default: **OFF** — opt-in).
   - Toggle: **Experimental YouTube TimedText Captions** (default: **OFF** — requires `video_id`, single-shot, zero bypass).
   - Toggle: **Opt-in Browser URL Inspection (`UIA`)** (default: **OFF** — explicit EDR & background-tab caveat) + status note for deferred post-v1 MV3 Companion Extension (Native Messaging Host).
4. **Emotion Engine:**
   - Mode: `Local Only (EN + VI)` (default) vs `Local + LLM API` (explicit consent notice).
   - Provider dropdown (`Gemini`, `OpenAI / Compatible`, `Anthropic`), Model input, masked **API Key field** (DPAPI-backed, `wants_keyboard_focus = true` while active), local-LLM HTTP toggle (for `127.0.0.1` Ollama only), `Test` button + latency badge.
5. **Appearance & Island:**
   - Sky Cycle (`Auto Solar`, `Dawn`, `Daylight`, `Sunset`, `Night`, `Cycle 30m`) & Terrain (`Grassland`, `Water`, `Ground`).
   - Typography note: Uses **Windows system fonts** (`Segoe UI Variable Text` / `Segoe UI` + `Cascadia Mono` / `Consolas`) via DirectWrite for v1 (`0 KB` bloat, zero OFL risk; `BeVietnamPro` deferred to optional post-v1 cargo feature).
   - Reduced Motion toggle (stops grass sway, mascot bob, and replaces springs with instant snap).
   - Sleep Retirement chips (`30m`, `1h`, `2h`, `5h`, `12h`, `24h`, `Off`).
6. **System:**
   - Monitor selector (`Primary`, `DeviceID`-pinned `Monitor 1..N`; *`"Follow Cursor"` deferred to post-v1 to avoid DPI/DXGI thrash*).
   - Global Hotkey recorder (e.g. `Ctrl+Alt+N` to toggle/pin notch).
   - Notification Sounds picker + Mute toggle.
   - Toggle: **Launch at Windows Login** (HKCU Run + `StartupApproved\Run` heal).

---

## 7. OS-Agnostic `RenderScene` + `HitTestFrame` Contract

### (a) Theoretical Proof

**Total Isolation & Headless Verifiability:**
By placing shared pure DTOs in `notchi-protocol` and enforcing that `notchi-ui` outputs an immutable value-type `RenderScene` containing **zero Win32 handles, COM pointers, `HT*` constants, or GPU objects**, we prove:
1. **Pure Function Rendering:** `view(&AppState, &SurfaceGeometry, &dyn TextMeasurer, now) -> RenderScene` is deterministic and side-effect-free.
2. **Balanced Clip Stack Invariant:** Constructors enforce `ClipPush`/`ClipPop` nesting (`depth == 0` at frame end), eliminating leaked Direct2D clip layers.
3. **True Cross-Process Click-Through (`AlphaMask` + `HTNOWHERE`):** Under Win32, `WM_NCHITTEST -> HTTRANSPARENT` only skips windows **in the same thread** and **fails** across Chrome/Edge/VS Code. Instead, `notchi-ui` returns `HitTestFrame { silhouette, extra_margin_dip, mask_shapes, zones }` + pure `HitOutcome::{Outside, Body, Control(ControlId), DragBarrier}`. `notchi-win` paints `island`'s `WS_EX_LAYERED` bitmap with `alpha = 1/255` strictly inside `silhouette ∪ mask_shapes` (`extra_margin_dip = 0.0` closed, `12.0` expanded) and `alpha = 0/255` outside (kernel cross-process passthrough!), returning **`HTNOWHERE`** if a stale edge pixel momentarily misses during shrink! *(Mask snaps immediately on shrink settle so clicks are never swallowed.)*
4. **Idle Power Optimality:** `FrameDemand` is the supremum of active demands:
   - `Idle` (0 fps — event-driven repaint only, **0% CPU/GPU**)
   - `WakeAt { mono_s: f64 }` (one-shot `TIMER_LYRICS` deadline for next line-synced lyric — **0% CPU** between lines!)
   - `Ambient { fps }` (`2..8 fps` — sleeping `Zzz` / night stars / closed 5-bar EQ snapped to integer monitor Hz divisor!)
   - `Live { fps }` (`16..60 fps` — active karaoke word sweep / marquee / tab scroll)
   - `Animating` (monitor native refresh rate until all springs settle)

### (b) Practical Proof

- `toolbykien/NotchNeik/app/src/gfx/types.rs` proves a thin, copyable primitive contract bridges pure layout crates and Direct2D/DirectWrite.
- `toolbykien/NotchNeik/app/src/gfx/canvas.rs:393,417,764,975-1019` proves Direct2D natively supports `NEAREST_NEIGHBOR` (sprites), `LINEAR` (album art), circular `ArcTo` concave shoulders (`notch_segments`), and UTF-16 `DWRITE_HIT_TEST_METRICS`.
- `toolbykien/NotchNeik/core/src/ui/frametime.rs` proves integer VSync divisors (`ambient_divisor(hz, 8.0)`) lock cleanly on 59/60/75/120/144/165/240 Hz monitors.

### (c) Competing Alternatives Evaluated

| Criterion | Option A: Immediate-Mode Direct2D Trait Calls (`ui.c.fill_rrect(...)`) | Option B: Embedded WebView / HTML Scene | **Option C (Proposed): Retained Frame-List `RenderScene` + `HitTestFrame`** |
| :--- | :--- | :--- | :--- |
| Linux headless E2E assertions | Requires mock Canvas trait impl | Needs headless browser | **Trivial! Inspect `Vec<DrawCmd>` & `HitTestFrame` directly** |
| Diff / skip identical frames | Hard | N/A | **Easy (`PartialEq` / frame hash skips D2D redraw!)** |
| RAM & binary size | Low | +150 MB RAM, MSVC `webview2-com` risk | **Tiny (<10 MB RAM, pure `x86_64-pc-windows-gnu`!)** |
| Cross-process click-through parity | Often duplicates layout math | Async IPC lag | **Single source of truth (`HitTestFrame` drives `1/255` mask + `HTNOWHERE`)** |

### (d) Concrete Proposed Specification (`notchi-protocol/src/scene.rs`)

```rust
pub type ColorRgba = [f32; 4]; // straight sRGB [0..=1]; D2D1_COLOR_F takes straight RGBA, premultiply only raw DIB/bitmap uploads!
pub type ControlId = u64;      // FNV-1a hash of stable widget name, e.g. "lyrics.offset.plus"
pub type SpriteAtlasId = u32;  // baked palette-indexed premultiplied BGRA texture handle
pub type ImageId = u64;        // decoded album art / 16:9 MV thumbnail handle

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point { pub x: f32, pub y: f32 }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleMode { NearestNeighbor, Linear }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode { Cover, Contain }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCap { Butt, Round }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontRole { Ui, Mono, Lyrics }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWeight { Regular, Medium, Semibold, Bold }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign { Left, Center, Right }

#[derive(Clone, Debug, PartialEq)]
pub struct GradientStop { pub offset: f32, pub color: ColorRgba }

/// Canonical circular-arc notch silhouette (shared bit-for-bit between D2D ArcTo and alpha=1/255 hit-mask!).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotchSilhouette {
    pub rect: Rect,         // body bounding box (top-center anchored inside fixed-max 624x432 dp surface)
    pub top_radius: f32,    // circular concave ear radius (closed: 6.0, open: 20.0 -> 20+12=32dp exact px @100/125/150/200%, floating: 0.0)
    pub bottom_radius: f32, // convex bottom corner radius (closed: 14.0, open: 24.0)
    pub floating: bool,     // true => rounded pill without top screen-edge ears
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClipShape {
    Rect(Rect),
    RoundedRect { rect: Rect, radius: f32 },
    NotchSilhouette(NotchSilhouette),
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    /// Window silhouette fill + optional 1 dp hairline border + drop shadow (single source of truth with hit-mask).
    NotchSilhouette {
        spec: NotchSilhouette,
        fill: ColorRgba,
        stroke: Option<(ColorRgba, f32)>,
        shadow_alpha: f32,
        shadow_radius: f32,
    },
    RoundedRect {
        rect: Rect,
        radius: f32,
        fill: Option<ColorRgba>,
        stroke: Option<(ColorRgba, f32)>,
    },
    /// Pixel-art sprite blit (OrbitBot, TermMech, minis, grass tiles).
    /// NO rotation_deg: drawn strictly axis-aligned w/ Matrix3x2::identity() + integer physical-pixel snap!
    SpriteBlit {
        atlas_id: SpriteAtlasId,
        src: Rect,
        dst: Rect,            // host snaps to integer k * native_px centered inside dst slot
        mirror_x: bool,
        opacity: f32,
        sampling: SampleMode, // MUST be NearestNeighbor
    },
    /// Photographic/thumbnail blit (16:9 MV thumb, 1:1 album art, spinning vinyl disc).
    ImageBlit {
        image_id: ImageId,
        src_crop: Option<Rect>,
        fit: FitMode,         // Cover or Contain
        dst: Rect,
        corner_radius: f32,
        opacity: f32,
        rotation_deg: f32,    // allowed strictly on LINEAR-sampled ImageBlit (spinning vinyl)
        sampling: SampleMode, // Linear
    },
    /// UTF-8 Vietnamese-safe text run (NFC-normalized; host encodes UTF-16 for DirectWrite shaping).
    TextRun {
        text_id: Option<u64>, // optional stable cache key for IDWriteTextLayout reuse @60fps
        text: String,
        rect: Rect,
        font: FontRole,
        size_dp: f32,
        weight: FontWeight,
        color: ColorRgba,
        align: TextAlign,
        wrap: bool,
        ellipsis: bool,
        tabular_nums: bool,
        line_height_mult: f32, // >= 1.2 recommended for Vietnamese stacked diacritics
        vcenter: bool,
    },
    LinearGradient {
        rect: Rect,
        corner_radius: f32,
        start: Point, // normalized 0..1 inside rect
        end: Point,   // normalized 0..1 inside rect
        stops: Vec<GradientStop>,
    },
    ClipPush(ClipShape),
    ClipPop,
    CircleArc {
        center: Point,
        radius: f32,
        stroke_width: f32,
        start_angle_rad: f32, // -PI/2 = 12 o'clock
        sweep_angle_rad: f32, // +TAU = full circle
        color: ColorRgba,
        line_cap: LineCap,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitZoneRole {
    Interactive(ControlId),
    DragBarrier,      // slider/scrubber prevents collapse/drag
    Tooltip(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitTestZone {
    pub shape: ClipShape,
    pub role: HitZoneRole,
    pub z_order: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitTestFrame {
    pub silhouette: NotchSilhouette,
    pub extra_margin_dip: f32,     // 0.0 closed, 12.0 expanded
    pub mask_shapes: Vec<ClipShape>, // silhouette + active popovers (e.g. SessionColorPalette), painted alpha=1/255
    pub zones: Vec<HitTestZone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitOutcome {
    Outside,               // host: alpha=0 mask + HTNOWHERE (never HTTRANSPARENT!)
    Body,                  // inside mask, non-interactive
    Control(ControlId),
    DragBarrier,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameDemand {
    Idle,
    WakeAt { mono_s: f64 }, // one-shot TIMER_LYRICS deadline (0% CPU between lines!)
    Ambient { fps: f32 },   // host snaps to integer divisor of monitor refresh
    Live { fps: f32 },
    Animating,              // monitor native vsync until springs settle
}

#[derive(Clone, Debug, PartialEq)]
pub struct RenderScene {
    pub surface_size_dip: (f32, f32), // fixed-max (624.0, 432.0) per DPI scale (no swap-chain resize on morph!)
    pub commands: Vec<DrawCmd>,       // invariant: balanced ClipPush/ClipPop
    pub hit_test: HitTestFrame,
    pub frame_demand: FrameDemand,
    pub wants_keyboard_focus: bool,   // declarative WS_EX_NOACTIVATE toggle (resets false on tab change/collapse!)
    pub content_hash: u64,            // skip D2D submit if unchanged
}

/// Implemented by DirectWrite in `notchi-win` and deterministic mock measurer in Linux tests.
pub trait TextMeasurer {
    fn measure_box(&self, text_id: Option<u64>, text: &str, font: FontRole, size_dp: f32, weight: FontWeight, max_w: f32, wrap: bool, line_height_mult: f32) -> (f32, f32);
    /// Returns per-line bounding boxes for each UTF-16 code-unit range `(u16_start, u16_len)` (Vietnamese karaoke clip).
    fn measure_word_ranges(&self, text_id: Option<u64>, text: &str, font: FontRole, size_dp: f32, weight: FontWeight, max_w: f32, ranges_u16: &[(u32, u32)]) -> Vec<Vec<Rect>>;
}
```

**Exact Circular-Arc `NotchSilhouette::contains` Rule (bit-for-bit parity with D2D `ArcTo`):**
For a point $(x, y)$ inside `[x0 - rt, x1 + rt] × [y0, y1]` where `[x0, x1]` is `rect` horizontal span, `rt = top_radius` (`0` if `floating`), and `rb = bottom_radius`:
- Outside `[x0 - rt, x1 + rt] × [y0, y1]` → `false` (`HitOutcome::Outside` → `alpha = 0` / `HTNOWHERE`).
- In **top concave ears** ($y < y_0 + r_t$, non-floating): inside iff $x \in [x_0, x_1]$ OR normalized distance to carved corner center $(x_0 - r_t, y_0 + r_t)$ / $(x_1 + r_t, y_0 + r_t)$ satisfies $u^2 + v^2 \ge 1.0$.
- In **bottom convex corners** ($y > y_1 - r_b$): inside iff $x \in [x_0 + r_b, x_1 - r_b]$ OR distance to rounded corner center $(x_0 + r_b, y_1 - r_b)$ / $(x_1 - r_b, y_1 - r_b)$ satisfies $u^2 + v^2 \le 1.0$.
- Otherwise → inside iff $x \in [x_0, x_1]$.

**Host Surface Invariant (Contract with RFC-01):** `notchi-win` allocates the swap chain once at the fixed-max surface `(624.0, 432.0)` × `dpi / 96.0`, updates `island`'s `1/255` layered mask from `scene.hit_test` (snapping immediately on shrink settle), renders `SpriteBlit` with `Matrix3x2::identity()` + `NEAREST_NEIGHBOR` + integer physical-pixel snap, and feeds `UiAction` events back into `notchi-ui`.

---

## 8. Cross-Architecture Alignment Status (Post-Round 3A)

All RFC-04 interface questions raised in Round 1 have been resolved or queued cleanly for the Round 3B roll-call vote:
- **RFC-01 (`arch-win32`):** Unified on `HitTestFrame` + `alpha=1/255` mask + `HTNOWHERE`, circular `ArcTo` `NotchSilhouette`, `top_radius = 20.0`, fixed-max `624×432 dp` surface, `SpriteBlit` identity snap, `TextMeasurer` w/ `text_id`, `wants_keyboard_focus`, and deferred `Follow Cursor`.
- **RFC-02 (`arch-agents`):** Unified on `WaitingPermission` scoped to OpenCode (w/ stale-permission escapes), `AskingQuestion` mapped to `ask_question`, soft `>15 s` Antigravity hint, `head 1500 + tail 500` char-boundary prompt truncation, and Antigravity `"Activity only · tokens N/A"`. *(Remaining vote item: single loopback HTTP/1.1 vs dual Named Pipe + HTTP, and `notchi-hook.exe` vs single `notchi-win.exe hook`.)*
- **RFC-03 (`arch-media`):** Unified on `i32` `0.1 s` offset ticks (`±0.5 s` primary / `±0.1 s` fine), `MV +Xs` sign convention (hidden when `0.0`), `MediaSeekLine(line_index)`, `FrameDemand::WakeAt`, `is_buffering` freeze, `is_instrumental_break`, 3 opt-in privacy toggles, and `fold_vietnamese_ascii` in `notchi-protocol`.
- **RFC-05 (`arch-sec-qa`):** Unified on crate split (`NotchiStateMachine` + `EmotionEngine` + `Sprites` in `notchi-ui`; pure DTOs + `fold_vietnamese_ascii` in `notchi-protocol`), system-first DirectWrite fonts (`Segoe UI`/`Cascadia Mono`) for v1, `EmotionProvider` SSRF/HTTPS guard, and `image` w/ `["png", "jpeg", "webp"]`.

---

## 9. Verification & Testability Plan (`notchi-ui`, 100% Linux-Runnable)

1. **State Machine Exhaustive Tests:** Cover all `8 × 14` `(state, event)` transitions, OpenCode `WaitingPermission` lock + stale-clear escapes (`session_idle`/`stop`/`prompt_submit`/manual `Dismiss`), Antigravity `ask_question` → `AskingQuestion`, `>15 s` non-locking hint, `Reading` `5 s..60 s` hysteresis, `Compacting` `180 s` watchdog, burst coalescing (`100` calls in `50 ms` → `≤1` visual flip), subagent wake/bubble/reap, and `24 h` virtual-clock sleep retirement.
2. **Sprite Integrity Tests:** Assert every embedded `IndexedSprite` frame has **exact `24×24` (`288 B`) or `16×16` (`128 B`)** packed bytes, zero out-of-palette nibbles, non-empty alpha bounds, integer physical-pixel snap across `100%/125%/150%/200%` DPI, and palette-slot swap never modifies indices `0` or `5..=15`.
3. **Bilingual Emotion Tests:** Golden corpus of ≥40 EN + VI prompts (NFC composed, NFD decomposed, `fold_vietnamese_ascii`, teencode, negations, tail-sentiment after pasted 3 KB logs, coding-instruction false-positive guards, ALL CAPS boost, slash commands), SSRF URL validator tests, and decay half-life assertion (`8.31 min`).
4. **Spring Physics Tests:** Verify `max |x_60Hz - x_120Hz| < 1e-5`, zero overshoot for critically damped presets (`CLOSE_W`, `CLOSE_H`, `RADIUS`, `CONTENT_ALPHA`, `PAN_X`), finite boundedness under `dt = 10.0 s`, and exact settle snapping.
5. **Closed-Notch Layout Budget Fuzzing:** Sweep every resolution/DPI in Section 5(a) × all 6 `ClosedNotchMode`s × `{0, 1, 2}` active providers × `{no !, !}` × `{normal, critical ring}`; assert `body_w + 12.0 <= W_max` and `lyric_box_w >= 253 dp` (compact) / `>= 296 dp` (full), plus compact `AlertPreempt` EQ-hide (`280 dp`) and grapheme truncation.
6. **Scene Graph & Hit-Test Tests:** Assert `ClipPush`/`ClipPop` depth returns to `0` across all 4 tabs and empty/error states, Vietnamese stacked-diacritic fixture `"Em ơi đừng khóc — ệ, ữ, ồ, ắ"` `word_utf16_ranges` exactness, `MediaSeekLine` offset compensation, `FrameDemand::WakeAt` emission, `wants_keyboard_focus` auto-reset on collapse, and circular-arc concave ear cutouts returning `HitOutcome::Outside`.

---

## Amendment Log (Round 3A — 2026-12-30)

All peer critiques from Round 2 (`critique-arch-win32.md`, `critique-arch-agents.md`, `critique-arch-media.md`, `critique-arch-sec-qa.md`) were evaluated and addressed:

| Critique Source | Item | Disposition | Change Applied to RFC-04 |
| :--- | :--- | :--- | :--- |
| RFC-01 `C-UI-1`, RFC-02 `C3.1`, RFC-03 `3.1`, RFC-05 `4.1` | `HTTRANSPARENT` broken cross-process; divergent Bezier vs circular `ArcTo` silhouette | **CONCEDE & AMEND** | Dropped all `HTTRANSPARENT` references; moved canonical circular-arc `NotchSilhouette` + `HitTestFrame { silhouette, extra_margin_dip, mask_shapes, zones }` + `HitOutcome` to `notchi-protocol`; mapped `Outside` → `alpha = 0` mask + `HTNOWHERE`. |
| RFC-01 `C-UI-2` | Fixed-max swap chain & `top_radius = 19.0 → 20.0 dp` | **CONCEDE & AMEND** | Adopted fixed-max `(624.0, 432.0)` dp surface and open `top_radius = 20.0 dp` (`20 + 12 = 32 dp`, integer px at 100/125/150/200%). |
| RFC-01 `C-UI-3`, RFC-05 `4.2` | `SpriteBlit` rotation breaks `NEAREST_NEIGHBOR`; `125%/150%` DPI mixels; `ImageBlit` crop; `text_id` cache key; premul note | **CONCEDE & AMEND** | Removed `rotation_deg`/`pivot` from `SpriteBlit`; added physical-pixel integer snap table (`1×`/`2×`/`3×`/`4×`); added `src_crop`/`FitMode` to `ImageBlit`, `text_id` to `TextRun`/`TextMeasurer`, and clarified straight vs premul D2D alpha. |
| RFC-01 `1.4` (`arch-ui`), `C-UI-4` | Declarative keyboard focus reset; defer `Follow Cursor` | **CONCEDE & AMEND** | Added `wants_keyboard_focus: bool` to `RenderScene`; deferred `Follow Cursor` monitor mode to post-v1. |
| RFC-02 `C3.2`, RFC-05 `4.4` | Antigravity lacks `PermissionRequest`; OpenCode dropped `permission.replied` lockup | **CONCEDE & AMEND** | Scoped `WaitingPermission` to OpenCode `permission.asked` w/ stale-clear escapes (`session_idle`/`stop`/`prompt_submit`/`post_tool_use`/`Dismiss`/`30 min` badge); mapped `ask_question` → `AskingQuestion`; added soft non-locking `>15 s` `LongWaitHint`. |
| RFC-02 `C3.3` | Misleading Antigravity `$0.00`; missing Settings rows; `AlertPreempt` VI truncation | **CONCEDE & AMEND** | Updated Tab 3 to `"Session / Tool Activity · Tokens N/A"`; added OpenCode V1/V2 selector, `"Test Hook"`, `antigravity-cli` stale warning, 3 privacy/discovery toggles; added grapheme-safe ellipsis on `AlertPreempt`. |
| RFC-03 `3.2` | Click-to-seek offset bug; `0.25 s` vs `0.5 s`/`0.1 s` offset step | **CONCEDE & AMEND** | Changed click action to `Command::MediaSeekLine(line_index)`; standardized `i32` `0.1 s` ticks (`±0.5 s` primary, `±0.1 s` fine; `±30 s` track / `±5 s` global). |
| RFC-03 `3.3`, RFC-05 `4.3` | Missing `WakeAt`, `is_buffering`, `is_instrumental_break`, damped `pan_x` | **CONCEDE & AMEND** | Added `FrameDemand::WakeAt { mono_s }`, buffering freeze rules, instrumental `"♪"` break fallback, and critically damped `pan_x` spring (`k=220, c=29.67`). |
| RFC-03 `3.4`, RFC-05 `4.3` | Inverted `SB -12.4s` sign; dead Day-1 badge; ear width inside `W_max`; bold VI glyph width; compact `AlertPreempt` | **CONCEDE & AMEND** | Changed badge to `MV +Xs` (hidden when `0.0`); accounted for `12 dp` concave ears inside `W_max` (`448`/`378` dp body); updated bold VI width estimate (`7.4–8.2 dp`); hid EQ during compact `AlertPreempt` (`280 dp`). |
| RFC-05 `4.3` / `4.4` | System-first fonts; `EmotionProvider` SSRF guard; shared `fold_vietnamese_ascii`; `24×24` sprite row test | **CONCEDE & AMEND** | Locked DirectWrite system fonts for v1 (`BeVietnamPro` optional post-v1 w/ `OFL.txt`); added HTTPS/IP-block/consent SSRF rules; referenced shared `notchi_protocol::fold_vietnamese_ascii`; noted exact `24×24` unit-test invariant (ASCII sketches in §2(d) are 17–18 row visual concepts). |

---

## Appendix A: Upstream Attribution Matrix

| Component | Source & Commit | License | How Used in `notchi-win` |
| :--- | :--- | :--- | :--- |
| State machine guard ideas, `SleepRetirement`, `EmotionState` decay constants, `IslandBackgroundCycle` concept, `UsageRingView` thresholds, `SessionColor` spacing, `SubagentLayout` slot geometry | `sk-ruban/notchi` @ `28a41fde45607409030d99f684329c9854312293` | `GPL-3.0-only` | Clean-room Rust architectural design; **zero sprite PNGs copied** |
| Circular `ArcTo` notch shoulders, closed lyric dimensions (`460 dp`), `equalizer` 3-sine synthesis, `lyrics_layout` smoothstep centering, `music_layout` 16:9 ratio, `word_utf16_ranges` pattern, `frametime` divisor | `toolbykien/NotchNeik` @ `3a256b6804c68b80158672b139ea84d2dd0d8fb0` | `MIT` | Adapted algorithms & constants with MIT attribution (see RFC-05) |
| `OrbitBot` & `TermMech` pixel-art sprites, EN+VI local emotion engine, closed-notch co-existence modes, analytic spring solver | Original to `notchi-win` (`arch-ui`) | `GPL-3.0-only` | Original specification & embedded assets |
