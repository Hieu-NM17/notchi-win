# RFC 02: Antigravity & OpenCode Windows Integrations and Local IPC

- **Author:** `arch-agents` (Antigravity & OpenCode Windows Integration Architect)
- **Status:** Amended — Round 3A Council Convergence (ready for Round 3B Roll-Call Vote)
- **Target Project:** `/home/antigravity/notchi-win` (Rust, Windows 10/11, GPL-3.0-only)
- **Scope:** Antigravity lifecycle hooks & transcript reader, OpenCode V1/V2 plugin & `winsqlite3.dll`/JSON usage scanner, single authenticated loopback HTTP/1.1 IPC, discovery schema, and headless Linux testability.
- **Non-Goals:** Win32 overlay windowing (`arch-win32`), media/lyrics ingestion (`arch-media`), mascot sprites/FSM/emotion UI (`arch-ui`), full threat-model sign-off & CI harness (`arch-sec-qa`).

---

## Executive Summary & Key Motions

This RFC specifies how `notchi-win` observes **Google Antigravity** and **OpenCode** on Windows 10/11 with minimal latency, strict fail-open reliability, zero unintended tool blocking or auto-approval, and clean cross-platform unit testability on headless Linux.

**Key Motions (Amended in Round 3A for Council Vote):**

1. **Motion A1 — Dedicated Zero-GUI Hook Shim (`notchi-hook.exe`) [OPEN VOTE vs Single-Binary]:** Ship a minimal pure-`std` console-subsystem Rust shim (`~300 KB`, zero `tokio`/COM/Direct2D/SQLite linkage, `VERSIONINFO` embedded) invoked by Antigravity via `cmd /c` (`<1.5 ms` self-time; clean interactive `cmd.exe` stdout diagnostics). *Fallback trigger:* If Council votes single-exe for Defender reputation OR Win11 benchmarks prove GUI `notchi-win.exe hook antigravity` warm wall time `<= 25 ms`, the shared `notchi-agents` command template swaps cleanly to one binary.
2. **Motion A2 — Fail-Open, Non-Bypassing Antigravity Outputs + Inline `if exist` Guard:** Emit strictly `{}` on `SessionStart`, `PreInvocation`, `PostInvocation`, `PreToolUse`, and `PostToolUse` (never `"decision": "allow"`, which bypasses user prompts!), emit `{"decision":"stop"}` on `Stop`, wrap commands with an `if exist` guard (`orca#48254`), reject all `cmd /c` metacharacters including `%` (no `%%` batch escaping!), stage cleanly (no 8.3 `GetShortPathNameW` reliance) with SHA-256 tracking, and surgically merge top-level `"notchi-win"` in `%USERPROFILE%\.gemini\config\hooks.json`.
3. **Motion A3 — Dual-Source Subagent, `ask_question`, & Strict Transcript Correlation:** Map `PreToolUse(tool == "ask_question")` deterministically to `question_asked`, correlate `invoke_subagent` / `swarm` via `toolCall.id`, and tail `transcript.jsonl` strictly under `%USERPROFILE%\.gemini\{antigravity,antigravity-cli,antigravity-ide,jetski}\` (no `workspacePaths`, reject reparse points, open-read-close per poll with `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`).
4. **Motion O1 — Version-Detected Single-File OpenCode Plugin (V1 vs V2 Split):** Resolve OpenCode config via `OPENCODE_CONFIG_DIR` → `XDG_CONFIG_HOME\opencode` → `%USERPROFILE%\.config\opencode` (never `%APPDATA%\opencode\plugins\`). Emit exact matching zero-dependency `notchi-win.v1.js` or `notchi-win.v2.js` (`#41234`), skip writes on byte equality to prevent hot-reload form cancellation, and track `{ api_version, sha256 }` in `installed_plugins.json`.
5. **Motion O2 — Non-Blocking Dispatch & Dynamic `winsqlite3.dll` Scanner (No `rusqlite` `bundled`):** OpenCode plugins enqueue into a bounded ring buffer (`MAX_QUEUE = 128`) drained via `fetch()` (`AbortSignal.timeout(200)`, errors swallowed; `pid = None` in shared V2 daemon). Read `opencode.db` read-only (`mode=ro`, WAL-safe) via dynamic `System32\winsqlite3.dll` (`LOAD_LIBRARY_SEARCH_SYSTEM32`; `libsqlite3.so.0` on Linux CI) selecting raw `data` TEXT parsed in pure-Rust `serde_json` (immune to Win10 JSON1 skew), behind an `OpenCodeDbSource` trait in `notchi-agents` (`#![forbid(unsafe_code)]`).
6. **Motion I1 — Single Hardened Loopback HTTP/1.1 IPC (Conceded from Dual-Transport for v1):** Bind `127.0.0.1:0` only when Antigravity or OpenCode integration is enabled. Enforce strict `Host: 127.0.0.1:<port>` (no `localhost`), reject `Origin` / `Referer` / `Sec-Fetch-Site` on `/v1/event`, constant-time 256-bit bearer token, no `Transfer-Encoding: chunked`, owner+SYSTEM NTFS ACL on `ipc.json`, **`128 KiB` body cap** (noting RFC-05 `64 KiB` delta for Round 3B), and **`240 req/s` (`burst 64`)**. Defer MV3 Companion Extension to post-v1 Chrome/Edge Native Messaging Host (no `Origin: chrome-extension://` punch-through!).

---

## 1. Unified Wire Schema & Event Normalization

Before detailing each provider, both Antigravity and OpenCode adapters normalize into one canonical JSON wire envelope delivered over IPC. Modeled on `sk-ruban/notchi`'s `AgentHookEnvelope` and `ProviderSessionKey` (`provider:raw_session_id`), this decouples upstream churn from `arch-ui`'s `NotchiStateMachine`.

### 1.1 Canonical `HookEnvelope` (v1)

```json
{
  "v": 1,
  "provider": "antigravity",
  "session_id": "ec33ebf9-0cba-4100-8142-c61503f6c587",
  "parent_session_id": null,
  "agent_id": null,
  "agent_name": null,
  "transcript_path": "C:\\Users\\dev\\.gemini\\antigravity\\brain\\ec33ebf9\\...\\transcript.jsonl",
  "artifact_dir": "C:\\Users\\dev\\.gemini\\antigravity\\brain\\ec33ebf9",
  "cwd": "C:\\src\\notchi-win",
  "workspace_paths": ["C:\\src\\notchi-win"],
  "event": "pre_tool_use",
  "raw_event": "PreToolUse",
  "status": "running_tool",
  "model": "auto",
  "tool": "run_command",
  "tool_use_id": "toolu_01",
  "tool_input_preview": "{\"CommandLine\":\"cargo test\"}",
  "step_idx": 19,
  "invocation_num": null,
  "prompt": null,
  "error": null,
  "termination_reason": null,
  "fully_idle": null,
  "continuation_active": null,
  "permission_action": null,
  "permission_resources": null,
  "usage_hint": null,
  "pid": 14820,
  "ts_ms": 1798649500123
}
```

#### Field Constraints & Payload Budgets

| Field | Type | Required | Constraint / Rationale |
|---|---|---|---|
| `v` | `u8` | Yes | Wire protocol version; must equal `1`. Unknown versions logged and dropped. |
| `provider` | `"antigravity" \| "opencode"` | Yes | Forms stable key `ProviderSessionKey = "{provider}:{session_id}"` (matches `ProviderSessionKey.swift`). |
| `session_id` | `string` | Yes | 1–256 chars, non-empty. Antigravity `conversationId` or OpenCode `sessionID`. |
| `parent_session_id` | `string \| null` | No | Set when OpenCode emits a child session (`parentID`) or Antigravity subagent links to parent. |
| `agent_id` / `agent_name` | `string \| null` | No | Subagent identifier/roster name (e.g., `swarm` `name` or OpenCode `agent`). |
| `transcript_path` | `string \| null` | No | Antigravity `transcriptPath` only; validated before opening (see §2.6). |
| `artifact_dir` | `string \| null` | No | Antigravity `artifactDirectoryPath`. |
| `cwd` | `string` | Yes | Agent working directory (default `""` if omitted); UTF-8, max 4096 bytes. |
| `workspace_paths` | `string[] \| null` | No | Capped at 16 entries, 1024 bytes each. |
| `event` | enum string | Yes | One of: `session_start`, `prompt_submit`, `thinking`, `pre_tool_use`, `post_tool_use`, `post_tool_failure`, `permission_request`, `permission_replied`, `question_asked`, `question_answered`, `compacting`, `compacted`, `subagent_spawn`, `subagent_update`, `subagent_stop`, `step_ended`, `usage_updated`, `session_idle`, `session_error`, `session_end`, `stop`. |
| `raw_event` | `string` | Yes | Verbatim upstream event name for diagnostics (`PreToolUse`, `session.status`, etc.). |
| `status` | enum string | Yes | One of: `idle`, `waiting_for_input`, `processing`, `running_tool`, `compacting`, `retrying`, `error`, `ended`. |
| `tool` / `tool_use_id` | `string \| null` | No | Normalized lowercase tool name (`run_command`, `bash`, `read`, `swarm`, `ask_question`, etc.) + call ID for start/end pairing. |
| `tool_input_preview` | `string \| null` | No | Truncated JSON/text preview capped at **2,000 UTF-8 bytes** (mirrors `notchi-hook.sh` `MAX_TOOL_INPUT_TEXT = 2000`; raw file contents never cross IPC!). |
| `prompt` | `string \| null` | No | User input text truncated at **UTF-8 char boundaries** as **`head 1,500 chars + "\n…\n" + tail 500 chars`** (`≤ 6–8 KiB` worst-case Vietnamese UTF-8, preserving closing sentiment for `notchi-ui`'s EN/VI emotion engine!). |
| `error` | `string \| null` | No | Tool or session error summary, capped at 1,024 bytes. |
| `usage_hint` | `object \| null` | No | Optional `{ input, output, reasoning, cache_read, cache_write, cost_usd }` from OpenCode `session.usage.updated` / `session.step.ended` to trigger immediate DB rescan. |
| `pid` | `u32 \| null` | No | **Antigravity:** ancestor PID (walking past `notchi-hook.exe` and `cmd.exe`) populated on `session_start` **AND** whenever `ipc.json`'s `started_ms` changes (handles mid-session `notchi-win` launches!). **OpenCode V2 shared daemon:** `None` (unless `--standalone` detected), so `arch-win32` doesn't misattribute the headless server PID. |
| `ts_ms` | `u64` | Yes | Sender Unix epoch milliseconds. |

**Hard Envelope Limit:** Reject any HTTP body or stdin hook payload exceeding **128 KiB (`131,072` bytes)** *(Round 3B vote aligns `64 KiB` vs `128 KiB` with RFC-05)*.

### 1.2 Shared Discovery File Schema (`ipc.json`)

Written atomically on `notchi-win` startup (temp file in same dir → `FlushFileBuffers` → rename with busy-retry mirroring OpenCode's `storage.rs` `write_text_atomic`) whenever Antigravity **or** OpenCode integration is enabled:
- **Windows:** `%LOCALAPPDATA%\NotchiWin\ipc.json` (protected by owner+SYSTEM NTFS ACL: `D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)`, inheritance disabled).
- **Linux / Test Override:** `$NOTCHI_IPC_DISCOVERY` (if set), else `$XDG_RUNTIME_DIR/notchi-win/ipc.json` or `$HOME/.local/state/notchi-win/ipc.json` (`0600` inside `0700` dir).

```json
{
  "v": 1,
  "pid": 19432,
  "started_ms": 1798649400000,
  "http_url": "http://127.0.0.1:54321/v1/event",
  "http_token": "<64-hex-char 256-bit CSPRNG secret>"
}
```

When **both** Antigravity and OpenCode integrations are disabled, no TCP port is bound and `ipc.json` is deleted. On clean shutdown, `ipc.json` is removed atomically.

---

## 2. Pillar 1: Antigravity Windows Integration

### 2.1 Theoretical Proof

1. **Synchronous Blocking Contract & Latency Budget:**
   Antigravity executes command hooks synchronously on the agent loop's critical path via `cmd /c <command>` on Windows (`hooks.md` lines 129–130, 488–489). A turn with `K` rounds of tool calls invokes `PreInvocation` `K + 1` times, `PostInvocation` `K + 1` times, and `PreToolUse` + `PostToolUse` `2T` times for `T` tool calls.
   Let end-to-end hook overhead per event be:
   $$L_{\text{total}} = L_{\text{cmd}} + L_{\text{spawn}} + L_{\text{init}} + L_{\text{io}} + L_{\text{ipc}} + L_{\text{exit}}$$
   - `L_cmd`: `cmd.exe /c` cold start + command parse + `if exist` stat: **~8–18 ms** warm on NVMe SSD (can spike to 35–80 ms under Windows Defender real-time scanning or cold page cache).
   - `L_spawn`: `CreateProcessW` for hook executable: **~2–5 ms** warm.
   - `L_init`: CRT/DLL loader + binary startup. A full GUI binary linking `windows-rs`, Direct2D/DirectWrite, WebView2/COM, `cpal`, and SQLite pays **~10–35 ms** of loader/TLS overhead; a pure-`std` console-subsystem shim (`notchi-hook.exe`, ~300 KB, static CRT or minimal `kernel32`/`ws2_32` imports) pays **< 0.5 ms**.
   - `L_io`: Reading stdin (< 8 KB typical), parsing JSON, building normalized envelope, writing `{}` to stdout: **~0.1–0.3 ms**.
   - `L_ipc`: Loopback Fast Path HTTP/1.1 `std::net::TcpStream::connect_timeout(50 ms)` + raw POST + `204` (`write_timeout = 100 ms`): **~0.08–0.20 ms** when Notchi is running; **< 0.1 ms** fast-fail when `ipc.json` is absent or port refuses!
   - `L_exit`: Process teardown: **~0.3–0.6 ms**.
   - **Result:** Shim self-time `L_init + L_io + L_ipc + L_exit` is **~0.7–1.6 ms** (well under the **< 5 ms** executable target!). Total wall-clock overhead including OS-mandated `cmd /c` + `CreateProcessW` is **~11–25 ms warm** (vs ~45–95 ms for Python in `notchi-hook.sh`, and zero `ps`/WMI process-table scan on hot tool events!). Over a 20-tool-call turn, total added latency is ~0.5–1.0 s instead of ~2–4 s, and never blocks when Notchi is closed (missing `ipc.json` exits `0` immediately!).

2. **Strict Protojson & Permission-Preservation Invariant:**
   All Antigravity stdin/stdout payloads are strict camelCase protojson (`hooks.md` lines 149–158). Unrecognized top-level stdout keys trigger deserialization failure. While user/workspace hooks fail open on error (`hooks.md` lines 476–478), emitting invalid keys creates error spam in transcripts. Crucially, `PreToolUse` treats `"decision": "allow"` as **automatic approval bypassing user prompts** (`hooks.md` line 225). Therefore, an observability-only hook MUST emit `{}` on `PreToolUse` so Antigravity retains its native permission flow untouched!

3. **Failure-Mode Bounds:**
   - Notchi closed → `ipc.json` missing or TCP connection refused → shim emits `{}` (or `{"decision":"stop"}` on `Stop`) and exits `0` immediately.
   - Notchi hung / channel full → connect timeout `50 ms`, write timeout `100 ms` → drop event, emit valid JSON, exit `0`.
   - `notchi-win` uninstalled manually (files deleted without running uninstaller) → inline `if exist` guard in `hooks.json` skips launching the missing executable, prints `{}` (or `{"decision":"stop"}` for `Stop`), and exits `0`.
   - Antigravity runs hook from directory containing `hooks.json`, NOT agent `cwd` (`hooks.md` lines 131, 177–179) → shim uses absolute resolved path and reads `cwd` strictly from stdin JSON.

### 2.2 Practical Proof (Verified Evidence)

1. **Official Antigravity Hook Spec (`/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md`):**
   - **File format (lines 15–61):** Top-level JSON object keyed by hook name (e.g., `"notchi-win"`), supporting `"enabled": bool`. Multiple named hooks merge and execute sequentially.
   - **Flat vs grouped events (lines 85–119):** `SessionStart`, `PreInvocation`, `PostInvocation`, and `Stop` are **flat** (arrays of handler objects directly); `PreToolUse` and `PostToolUse` are **grouped** (`[{"matcher": "*", "hooks": [...]}]`). Tool names are lowercased step types with `CORTEX_STEP_TYPE_` stripped.
   - **Handler fields (lines 125–134):** `type` (`"command"` only; no HTTP or prompt hooks yet per line 488), `command` (run via `sh -c` on Unix, `cmd /c` on Windows), `timeout` (int seconds, default `30`).
   - **Common stdin fields (lines 160–179):** `conversationId`, `workspacePaths`, `transcriptPath`, `artifactDirectoryPath`, `modelName`, `lastUserInput`, `hookEventName`, `cwd`.
   - **Product-specific paths (lines 181–187):** `antigravity/` (Antigravity 2.0), `antigravity-cli/` (CLI), `antigravity-ide/` (IDE). Note also `jetski/brain/<conversation-id>/.system_generated/logs/transcript.jsonl` observed in Windows desktop logs (`stablyai/orca#48254`).
   - **Per-event stdin fields:**
     - `PreToolUse` (lines 195–209): `toolCall: { id, name, args }`, `stepIdx`, common fields.
     - `PostToolUse` (lines 259–274, 286): `toolCall: { id, name, args }` (same `id` as `PreToolUse`), `stepIdx`, optional `error`. **Does NOT include tool output/result.**
     - `SessionStart` (lines 298–299): common fields (`conversationId`, `workspacePaths`, `transcriptPath`, `artifactDirectoryPath`, `modelName`).
     - `PreInvocation` / `PostInvocation` (lines 326–344, 404): `invocationNum` (0 at start of turn, 1, 2, ... after each tool round), `initialNumSteps`, common fields.
     - `Stop` (lines 428–457): `executionNum`, `terminationReason` (`NO_TOOL_CALL`, `MAX_INVOCATIONS`, `MAX_FORCED_INVOCATIONS`, `MAX_TOKEN_BUDGET_EXCEEDED`, `ERROR`, `USER_CANCELED`, `TERMINAL_STEP_TYPE`, `TERMINAL_CUSTOM_HOOK`, `INJECTED_RESPONSE`), `error`, `fullyIdle`, `continuationActive`, common fields.
   - **Strict output contracts:**
     - `PreToolUse` (lines 221–225): `decision` optional, defaults to `"allow"` (normal proceed when omitted in `{}` — vs explicit `"decision": "allow"` which **auto-allows** tool execution!).
     - `PostToolUse` (line 276): explicitly `{}`.
     - `SessionStart` / `PreInvocation` / `PostInvocation` (lines 303–317, 357–373, 407–420): all fields optional; `{}` is valid.
     - `Stop` (lines 467–470): `decision` (string, required): `"continue"` blocks stop; any other value allows stop.
   - **Fail-open semantics (lines 152–158, 476–482):** User and workspace hooks fail open on non-zero exit, missing binary, timeout, or invalid JSON (only org-required `PreToolUse`, sandbox refusals, and MCP/SDK policy hooks are fail-closed).

2. **Real-World Windows Field Failures:**
   - **`stablyai/orca#48254` (Nov 2026, Windows 11, Antigravity 2.34.0):** Orphaned `orca-status` entries in `~/.gemini/config/hooks.json` pointing to deleted `.cmd` scripts caused `JSON hook "jsonhook__orca-status_PreToolUse_0_0" failed: command failed: exit status 1`, hanging the IDE on "Working". Also references `#2426` where an earlier build misread `{}` on `PreToolUse` as deny. **Design implication:** (a) Always unregister on uninstall, (b) wrap command with inline `if exist` guard, (c) verify `{}` behavior against live Antigravity version in `notchi-win` Health Check ("Test Hook" button).
   - **`google-antigravity/antigravity-cli#49` (May 2026, Windows 11):** `agy-cli` triggers hooks from `~\.gemini\config\hooks.json` (matching `https://antigravity.google/docs/hooks/`), but CLI settings writes targeted `~\.gemini\antigravity-cli\hooks.json`. **Design implication:** Always write `%USERPROFILE%\.gemini\config\hooks.json`, and show a read-only warning in Settings diagnostics if an orphaned `notchi-win` key is found in `antigravity-cli\hooks.json`.
   - **Workspace Trust:** Per `antigravity.google/docs/hooks/`, workspace `.agents\hooks.json` hooks are blocked in Restricted Mode until all project folders are trusted. Thus global `%USERPROFILE%\.gemini\config\hooks.json` is the primary install target; workspace `.agents\hooks.json` is opt-in only.

3. **Upstream `sk-ruban/notchi` Reference Patterns:**
   - `HookInstaller.swift` & `HookConfigJSON.swift`: Never overwrite unparseable JSON (`editableObject` returns `nil` on syntax errors), prune only managed entries (`isManagedCommand`), write atomically preserving symlinks/permissions (`HookFile.writeConfig`).
   - `notchi-hook.sh`: Truncates bulky `tool_input` fields (`MAX_TOOL_INPUT_TEXT = 2000`), skips `ps` subprocess spawning on hot events (`PreToolUse`/`PostToolUse`), exits `0` silently if socket is missing.
   - `ConversationParser.swift` & `CostLogFiles.swift`: Tracks byte offset per transcript file, resets on file shrink, iterates complete lines terminated by `\n` (never consuming a partially written trailing line).

### 2.3 Competing Alternatives Evaluated

| Criterion | Alt 1: Full GUI binary (`notchi-win.exe hook antigravity`) | Alt 2: `.cmd` / PowerShell / Python wrapper script | **Alt 3: Dedicated pure-`std` `notchi-hook.exe` shim (Recommended)** |
|---|---|---|---|
| **Binary / Dll load overhead** | High: loads D2D/COM/SQLite/WebView2 (~10–35 ms) | Very High: PowerShell ~150–400 ms; Python ~40–80 ms; double `cmd` spawn | **Minimal:** `~300 KB`, pure `std` + `serde_json` (~0.3–0.8 ms) |
| **Window flash risk** | Low (GUI subsystem), but stdout/stdin pipe bugs require `AttachConsole` care | `cmd` → `.cmd` double-spawn overhead; PowerShell flashes unless hidden | **Zero** (`cmd /c` already hides child; console subsystem inherits stdio pipes natively!) |
| **External runtime dependency** | None | Requires Python/Node installed on user PC | **None** |
| **Single-file deployment** | Best (1 exe) | Worst (exe + scripts + interpreter) | Good (2 exes in same install dir; MSI/portable zip bundles both) |
| **Orphan/uninstall safety** | Same (needs `if exist` guard) | Same (`orca#48254` hit deleted `.cmd`!) | **Best:** `if exist` guard in `hooks.json` + no external script tree |
| **Code maintenance** | Shared binary, complex early-arg routing | Polyglot Python/Batch/Rust | Tiny ~350 LoC Rust binary sharing `notchi-protocol` crate with app |

**Decision (Pending Round 3B Vote vs Alt 1):** Recommend **Alt 3 (`notchi-hook.exe`, `VERSIONINFO` embedded)** living next to `notchi-win.exe` (e.g., `%LOCALAPPDATA%\Programs\NotchiWin\notchi-hook.exe`) for `<1.5 ms` self-time and clean interactive `cmd.exe` diagnostics. Share `HookEnvelope` structs in **`notchi-protocol`** (zero GUI/async deps). Set `"timeout": 5` (down from default `30`) so a catastrophic hang fails open rapidly. *(Fallback trigger: adopt Alt 1 single GUI binary if Council votes single-exe for Defender reputation OR Win11 benchmark shows `notchi-win.exe hook antigravity` warm wall time `<= 25 ms`.)*

### 2.4 Concrete Specification: `hooks.json` Schema, Quoting & Surgical Merger

#### Target Paths
- **Primary (global):** `%USERPROFILE%\.gemini\config\hooks.json` (prefer `USERPROFILE`, fallback `HOME`; overrideable via `NOTCHI_ANTIGRAVITY_HOOKS_PATH` for tests).
- **Optional opt-in (workspace):** `<workspace>\.agents\hooks.json` (only written when user clicks "Install to Workspace").
- **Diagnostic check only:** `%USERPROFILE%\.gemini\antigravity-cli\hooks.json` (never written automatically; warned if stale).

#### Windows `cmd /c` Quoting Trap & Canonical Command String

Antigravity invokes `cmd /c <command>` (`hooks.md` line 130). Per `cmd.exe /c` specification: if `<command>` starts with `"` AND contains more than two `"` characters, `cmd.exe` strips the first and last quote — breaking paths with spaces such as `C:\Users\Nguyen Van A\AppData\Local\Programs\NotchiWin\notchi-hook.exe`!

**Rule:** Never begin the command with `"`. Starting with `if exist` prevents `cmd.exe` outer-quote stripping cleanly! **Do NOT use `%%` escaping** (in `cmd /c` one-liners, `%%` passes literally as two `%` chars and does NOT prevent `%VAR%` expansion — `%%` only works inside `.bat`/`.cmd` batch files!). Validate the **final** executable path against the strict forbidden set `{ %, &, |, <, >, (, ), ^, !, ", ;, \r, \n, \0 }` (spaces remain safe inside `"..."`).

- **Clean-path staging (no 8.3 `GetShortPathNameW` reliance):** Windows 10/11 disables NTFS 8.3 short-name generation on many NVMe/secondary volumes (`NtfsDisable8dot3NameCreation = 2`), so `GetShortPathNameW` frequently returns the long path unchanged. If the primary executable path hits a forbidden char (e.g., `C:\Program Files (x86)\...`), stage a copy to `%LOCALAPPDATA%\NotchiWin\bin\notchi-hook.exe`, **re-validate the staged path** against the exact same forbidden set (since `%USERPROFILE%` itself may contain `&` or `(`!), and record `{ staged_path, sha256, source_exe }` in `%LOCALAPPDATA%\NotchiWin\installed_hooks.json` so upgrades re-sync and `--uninstall` cleans up cleanly. If the staged path is *also* unsafe, refuse auto-install with an explicit UI error — never write an unverified command!

Canonical command templates (all hooks use `"type": "command"`, `"timeout": 5`):
- **Non-Stop events (`SessionStart`, `PreInvocation`, `PostInvocation`, `PreToolUse`, `PostToolUse`):**
  ```text
  if exist "C:\Users\dev\AppData\Local\Programs\NotchiWin\notchi-hook.exe" ("C:\Users\dev\AppData\Local\Programs\NotchiWin\notchi-hook.exe" antigravity) else (echo {})
  ```
- **Stop event (`Stop`):**
  ```text
  if exist "C:\Users\dev\AppData\Local\Programs\NotchiWin\notchi-hook.exe" ("C:\Users\dev\AppData\Local\Programs\NotchiWin\notchi-hook.exe" antigravity --stop) else (echo {"decision":"stop"})
  ```

On headless Linux tests (`#[cfg(unix)]`), the command uses POSIX single-quoting:
`if [ -x '<exe>' ]; then '<exe>' antigravity; else printf '{}'; fi`

#### Exact `hooks.json` Fragment (Flat vs Grouped)

```json
{
  "user-existing-linter": {
    "PostToolUse": [
      { "matcher": "run_command", "hooks": [{ "type": "command", "command": "./scripts/lint.sh", "timeout": 10 }] }
    ]
  },
  "notchi-win": {
    "enabled": true,
    "SessionStart": [
      { "type": "command", "command": "<cmd-default>", "timeout": 5 }
    ],
    "PreInvocation": [
      { "type": "command", "command": "<cmd-default>", "timeout": 5 }
    ],
    "PostInvocation": [
      { "type": "command", "command": "<cmd-default>", "timeout": 5 }
    ],
    "PreToolUse": [
      {
        "matcher": "*",
        "hooks": [
          { "type": "command", "command": "<cmd-default>", "timeout": 5 }
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "*",
        "hooks": [
          { "type": "command", "command": "<cmd-default>", "timeout": 5 }
        ]
      }
    ],
    "Stop": [
      { "type": "command", "command": "<cmd-stop>", "timeout": 5 }
    ]
  }
}
```

#### Surgical Merge & Uninstall Algorithm

Because Antigravity's `hooks.json` is keyed at top-level by **hook name** (`hooks.md` lines 15–16, 58–59), `notchi-win` owns **strictly** the single top-level key `"notchi-win"`:

```text
function install_antigravity_hooks(path, exe_path):
  1. Ensure final exe_path passes forbidden-char check {%,&,|,<,>,(,^,!,),",;,\r,\n,\0}
     (else stage to %LOCALAPPDATA%\NotchiWin\bin\notchi-hook.exe, re-validate, record SHA-256 in installed_hooks.json;
     abort with UI error if staged path also fails — do NOT rely on 8.3 short names).
  2. Read existing bytes at `path` (if missing or whitespace-only, treat as `{}`).
  3. Parse using `serde_json::Value` (preserve insertion order via `preserve_order` feature).
     - If parse fails OR root is not a JSON Object:
         ABORT without modifying file! Return Err(UnparseableHooksJson { path }).
         (Never clobber a hand-edited hooks.json — matches HookConfigJSON.swift.)
  4. Construct desired `"notchi-win"` object (exact flat/grouped layout above).
     - If user previously set root["notchi-win"]["enabled"] == false, preserve it ONLY on repair,
       or reset to true on explicit user "Enable" action.
  5. Also detect legacy/migrated command strings referencing `notchi-hook.exe` inside other top-level keys?
     - Do NOT delete unrelated keys; warn in UI diagnostics if duplicate found.
  6. If root.get("notchi-win") == Some(&desired):
         return Ok(NoChange)   // Avoid unnecessary filesystem mtime churn.
  7. Backup previous file once to `<path>.notchi-win.bak` if file exists and backup doesn't exist.
  8. Set root["notchi-win"] = desired.
  9. Atomic write: create parent dirs → write `<path>.<pid>.<nonce>.tmp` → sync_all() →
     replace with Windows busy-retry (handles concurrent Antigravity readers without FILE_SHARE_DELETE,
     matching OpenCode storage.rs busy::replace).
 10. Verify dry-run: spawn `cmd /c <cmd-default>` with stdin `{}` and assert exit 0 + stdout `{}`.

function uninstall_antigravity_hooks(path):
  1. Read existing bytes; if missing or blank, return Ok(NoChange).
  2. Parse JSON Object; if invalid JSON, log error and leave file untouched.
  3. Remove ONLY key `"notchi-win"`. All other top-level hook keys survive byte-intact.
  4. Atomic write updated JSON (if object is now `{}`, write `{}` rather than deleting the file so
     user directory permissions/symlinks remain intact).
```

> **Note:** Never delete `notchi-hook.exe` (or a staged copy tracked in `installed_hooks.json`) *before* removing `"notchi-win"` from `hooks.json`; uninstall order is **(1) strip `hooks.json`, (2) delete staged/installed hook binary**.

### 2.5 Antigravity Event Mapping Table

| Antigravity `hookEventName` | Normalized `event` | Normalized `status` | Extracted Fields | Stdout Emitted |
|---|---|---|---|---|
| `SessionStart` | `session_start` | `waiting_for_input` | `conversationId`, `workspacePaths`, `transcriptPath`, `artifactDirectoryPath`, `modelName`, `cwd`, `pid` (ancestor) | `{}` |
| `PreInvocation` (`invocationNum == 0`) | `prompt_submit` | `processing` | Above + `lastUserInput` → `prompt` (`head 1500 + tail 500` chars), `invocationNum`, `initialNumSteps` | `{}` |
| `PreInvocation` (`invocationNum > 0`) | `thinking` | `processing` | Same (omit `prompt` to avoid duplicate emotion analysis! Per `hooks.md` lines 345–348) | `{}` |
| `PreToolUse` (`tool == "ask_question"`) | `question_asked` | `waiting_for_input` | `toolCall.{id, name, args}` (preview ≤2 KB), `stepIdx` | `{}` |
| `PreToolUse` (other / `invoke_subagent` / `swarm` `add`) | `pre_tool_use` (or `subagent_spawn`) | `running_tool` | `toolCall.{id, name, args}` (preview ≤2 KB), `stepIdx` | `{}` |
| `PostToolUse` (`tool == "ask_question"`) | `question_answered` | `processing` | `toolCall.{id, name}`, `stepIdx` | `{}` |
| `PostToolUse` (no `error`) | `post_tool_use` (or `subagent_update` for `swarm` kill/model) | `processing` | `toolCall.{id, name}`, `stepIdx` | `{}` |
| `PostToolUse` (`error` non-empty) | `post_tool_failure` | `error` | Same + `error` (≤1 KB) | `{}` |
| `PostInvocation` | `thinking` | `processing` | `invocationNum`, `initialNumSteps` | `{}` |
| `Stop` (`terminationReason == "USER_CANCELED"`) | `stop` | `idle` | `terminationReason`, `fullyIdle`, `continuationActive`, `executionNum` | `{"decision":"stop"}` |
| `Stop` (`terminationReason == "ERROR"`) | `stop` | `error` | Above + `error` | `{"decision":"stop"}` |
| `Stop` (other, e.g. `NO_TOOL_CALL`) | `stop` | `waiting_for_input` | Above | `{"decision":"stop"}` |

> **Permission scope note:** Antigravity has **no `PermissionRequest` hook** (`hooks.md` lines 85–106). Confirmed `WaitingPermission` (`confidence: Exact`) fires **only** from OpenCode `permission.asked`. Antigravity maps `ask_question` deterministically to `AskingQuestion`; for confirmation-prone tools (`run_command`, etc.) lingering `> 10 s` with zero transcript activity, `notchi-ui` may show a soft non-locking `Heuristic` indicator (no loud chime / no `AlertPreempt`).

### 2.6 Subagent Tracking (`invoke_subagent` & `swarm`) and Incremental `transcript.jsonl` Reading

Antigravity does **not** have `SubagentStart` / `SubagentStop` hooks (`hooks.md` lines 85–106), nor does `PostToolUse` return tool output (`hooks.md` line 286). Therefore:

1. **Hook-level capture:**
   - `PreToolUse` with `toolCall.name == "invoke_subagent"`: create a pending subagent entry keyed by `toolCall.id` with label/description extracted from `toolCall.args` (trimmed ≤120 chars).
   - `PreToolUse` with `toolCall.name == "swarm"`:
     - `args.action == "add"`: spawn pending subagent(s) for `args.name` (or `<name>-1..n` / `<name>-1..len(tasks)` when `n > 1` or `tasks` array is provided), recording `args.model` if set.
     - `args.action == "kill"`: mark named roster subagent `ended` on paired `PostToolUse` (if no `error`).
     - `args.action == "status"` / `"models"`: treat as ordinary tool call (no subagent sprite spawned).
   - `PostToolUse` correlates strictly via `toolCall.id` (guaranteed identical per `hooks.md` line 264). If `error` is present, fail/remove the pending subagent immediately.
   - `Stop` with `fullyIdle == true`: reap any still-active synchronous subagents whose parent loop returned fully idle (defensive cleanup mirroring `notchi-hook.sh` `running_subagents`).

2. **Incremental `transcript.jsonl` Tailing:**
   - **Source paths:** Primary is `transcriptPath` supplied in hook stdin. Verified product directories (`hooks.md` lines 181–187 + `orca#48254`):
     - `%USERPROFILE%\.gemini\antigravity\brain\<id>\.system_generated\logs\transcript.jsonl` (Antigravity 2.0)
     - `%USERPROFILE%\.gemini\antigravity-cli\...` (CLI)
     - `%USERPROFILE%\.gemini\antigravity-ide\...` (IDE)
     - `%USERPROFILE%\.gemini\jetski\brain\<id>\.system_generated\logs\transcript.jsonl` (legacy/remote desktop)
     - `transcript_full.jsonl` read *only* on-demand for a specific line number if `truncated_fields` is present.
   - **Strict path validation (no `workspacePaths` wildcard!):** Reject symlinks/junctions (`FILE_ATTRIBUTE_REPARSE_POINT` on Windows, `!is_symlink` on Unix) and allow **only** canonicalized `.jsonl` files strictly inside `%USERPROFILE%\.gemini\{antigravity,antigravity-cli,antigravity-ide,jetski}\` (arbitrary IPC `workspacePaths` are never trusted!). Enforce a `1 MiB` max line cap during streaming read (`Read::take(1_048_576 + 1)`).
   - **Windows sharing flags & handle hygiene:** Open with `OpenOptionsExt::share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)` (`0x7`), read available bytes, and **close the file handle immediately** after each read (never keep transcript handles open across idle periods!).
   - **Offset & truncation logic:** Track `HashMap<PathBuf, FileCursor { offset: u64, size: u64, seen_hashes: RingSet<u64> }>` (inspired by `ConversationParser.swift` & `CostLogFiles.swift`):
     - If `current_len < cursor.offset`: reset `offset = 0` and clear `seen_hashes` (file truncated/replaced).
     - Seek to `cursor.offset`, read bytes, scan for `\n`. **Only process complete lines ending in `\n`**; leave trailing partial bytes unread for the next tick.
     - Trigger reads on `PostToolUse`, `PostInvocation`, `Stop`, and a lightweight 1 s fallback poll while a session is `processing` / `running_tool` (zero polling while `idle`/`sleeping`).
     - Extract subagent completion notices (`invoke_subagent` return IDs / background task completions), latest assistant text snippet for the Activity feed, and token metrics *if/when* Antigravity writes them to transcripts (see `antigravity-cli#49` — today Antigravity hooks omit token usage, so `notchi-ui`'s Usage tab must show Antigravity `"Session/Tool Activity · Tokens N/A"` — never a misleading `$0.00`!).

---

## 3. Pillar 2: OpenCode Windows Integration

### 3.1 Theoretical Proof

1. **Critical Discovery — OpenCode V1 vs V2 Plugin API Incompatibility:**
   Current `anomalyco/opencode` (`main` branch, Dec 2026) runs **OpenCode V2**, whose module loader (`packages/core/src/plugin/module.ts`) *only* accepts a `default` export shaped `{ id: string, setup: fn }` (or `effect: fn`). Conversely, OpenCode V1 (`services/site/src/docs/v1/content/plugins.mdx`) iterates `Object.values(mod)` and invokes *every* export as a factory function (`export const MyPlugin = async (ctx) => ({ ... })`).
   **Consequence (`anomalyco/opencode#41234`):** Shipping a single "dual-export" JS file with both a named V1 function and a default V2 `{ id, setup }` object causes **V1 to throw `Plugin export is not a function` and silently disable the entire plugin!** Therefore, a single hybrid export is mathematically impossible; the installer MUST emit either the V1 format *or* the V2 format matching the detected OpenCode major version.

2. **Zero-Blocking Host Guarantee:**
   In OpenCode V1 (`"tool.execute.before"`) and V2 (`packages/core/src/plugin/hooks.ts:26`, `tool.execute.before` failure channel = `Tool.Error`), **any thrown exception or rejected promise aborts the tool call**. Even awaiting a slow HTTP socket adds latency directly to every agent tool execution.
   By making the plugin enqueue events synchronously into a bounded ring buffer (`capacity = 128`, drop-oldest on overflow) and draining via detached async `fetch()` with `AbortSignal.timeout(200)` and `catch {}`:
   - Hook execution time inside OpenCode is **< 0.05 ms** (O(1) array push).
   - Memory usage is strictly bounded even if `notchi-win` is closed for hours.
   - If `notchi-win` exits or hangs, **zero** OpenCode tool calls fail or stall.

3. **Hot-Reload Side Effect Avoidance:**
   OpenCode watches `<config_dir>\plugins\` and reloads *all* plugins across locations whenever a file is written — cancelling pending interactive forms. Thus the installer must perform a byte-exact comparison (`existing == desired`) before writing `notchi-win.js`, making periodic health checks completely side-effect-free.

4. **Zero-Dependency Startup:**
   OpenCode runs `bun install` at startup only when `<config_dir>\package.json` declares external npm dependencies (`plugins.mdx`). Because V2's `Plugin.define(p)` is literally the identity function `(p) => p` (`packages/plugin/src/promise/plugin.ts:77`), emitting pure dependency-free ESM JavaScript guarantees **zero** `bun install` delay, **zero** network requirement, and instant loading under Bun.

### 3.2 Practical Proof (Verified Evidence from `anomalyco/opencode`)

1. **Windows Global Paths (`packages/cli-rs/crates/local/src/paths.rs`):**
   - Home resolution (`home_dir`, lines 88–93): On Windows (`Flavor::Windows`), checks **`USERPROFILE` first, then `HOME`** (preventing Git Bash/MSYS `HOME` mismatch!).
   - Roots (`from_vars`, lines 41–56):
     - `config`: `%OPENCODE_CONFIG_DIR%`, else `%XDG_CONFIG_HOME%\opencode`, else `%USERPROFILE%\.config\opencode`
     - `data`: `%XDG_DATA_HOME%\opencode`, else `%USERPROFILE%\.local\share\opencode`
     - `cache`: `%XDG_CACHE_HOME%\opencode`, else `%USERPROFILE%\.cache\opencode`
     - `state`: `%XDG_STATE_HOME%\opencode`, else `%USERPROFILE%\.local\state\opencode`
   - **Verified `%APPDATA%` check:** Code search for `APPDATA` across `anomalyco/opencode` shows it is **not** used for CLI/server config or plugin discovery (only desktop installer/browser paths). Therefore, the global plugin path on Windows is **`%USERPROFILE%\.config\opencode\plugins\notchi-win.js`**, NOT `%APPDATA%\opencode\plugins\`.
   - Discovery directories (`packages/core/src/plugin/source-directory.ts:7–29`, `services/site/src/docs/content/plugins.mdx`): OpenCode auto-discovers direct `.ts`/`.js` files and immediate package dirs in both `plugin/` and `plugins/` under every config root (global + project `.opencode/plugins/`).

2. **Verified V1 Plugin API (`services/site/src/docs/v1/content/plugins.mdx`):**
   - Signature: `export const NotchiWinPlugin = async ({ project, client, $, directory, worktree }) => ({ event, "tool.execute.before", "tool.execute.after" })`.
   - Verified V1 event names: `session.created`, `session.status`, `session.idle` (deprecated), `session.compacted`, `session.error`, `session.updated`, `session.deleted`, `message.updated`, `message.part.updated`, `permission.asked`, `permission.replied` (note: `permission.updated` is absent from current `plugins.mdx` and `packages/schema/src/permission.ts` — handled defensively as a legacy alias).

3. **Verified V2 Plugin API (`packages/core/src/plugin/module.ts`, `packages/plugin/src/promise/*.ts`, `packages/schema/src/*.ts`):**
   - Module check (`module.ts:105–118`): requires `default: { id: string, setup: Function }` (or `effect: Function`).
   - Context (`promise/plugin.ts`): `ctx.location`, `ctx.options`, `ctx.event.subscribe({ types })` (`promise/event.ts`), `ctx.tool.hook("execute.before" | "execute.after")` (`effect/tool.ts`), `ctx.permission.hook("evaluate")` (`effect/permission.ts`), `ctx.session.hook("experimental.idle" | "retry" | ...)` (`plugin/src/README.md`).
   - Verified V2 event names:
     - `session-status-event.ts`: `session.status` with `status.type` ∈ `{"idle", "busy", "retry"}`; `session.idle` (deprecated).
     - `session-event.ts`: `session.created`, `session.deleted`, `session.forked`, `session.renamed`, `session.agent.selected`, `session.model.selected`, `session.execution.{started,succeeded,failed,interrupted}`, `session.step.{started,ended,failed}`, `session.tool.{called,progress,success,failed}`, `session.compaction.{started,delta,ended,failed}`, `session.retry.scheduled`, `session.usage.updated` (note: `session.usage.recorded` is internal-only per lines 649–650!), `session.text.{started,delta,ended}`, `session.reasoning.{started,delta,ended}`.
     - `permission.ts`: `permission.asked` (`{ id, sessionID, action, resources, message, source }`), `permission.replied` (`{ sessionID, requestID, reply: "once"|"always"|"reject" }`).
     - `v1/legacy-event.ts`: `command.executed`.
   - `module.ts:105–118` + `issue #41234`: **mutually exclusive** entrypoints confirmed!

4. **Verified OpenCode SQLite Storage (`database-path.ts`, `C09-db-channel.md`, `database.ts`, `session/sql.ts`, migrations):**
   - Path (`database-path.ts:4–13`, `C09-db-channel.md`): `<data_dir>\<filename>`, where `<filename>` is `%OPENCODE_DB%`, else `opencode.db` for channels `latest`, `dev`, `beta`, `next`, `prod` (or `OPENCODE_DISABLE_CHANNEL_DB=1|true`), else `opencode-<channel>.db`.
   - Pragmas (`packages/core/src/database/database.ts:42–46`): **`PRAGMA journal_mode = WAL`**, `synchronous = NORMAL`, `busy_timeout = 5000`, `foreign_keys = ON`.
   - **V2 tables (`packages/core/src/session/sql.ts:40–145`):** `session_v2` (already holds materialized `cost`, `tokens_input`, `tokens_output`, `tokens_reasoning`, `tokens_cache_read`, `tokens_cache_write`, `parent_id`, `directory`, `title`, `agent`, `model`, `time_busy`, `time_idle`, `time_compacting`, `time_updated`), `session_message` (`type`, `seq`, `data`), `session_part` (`type`, `call_id`, `ordinal`, `data`).
   - **V1 tables (`20260127222353_familiar_lady_ursula.ts`, `20260510033149_session_usage.ts`):** `session` (same `cost`, `tokens_*` columns added May 2026!), `message` (`data` JSON with `$.role`, `$.cost`, `$.tokens.*`), `part`.
   - **Money/Token units (`money.ts`, `token-usage.ts`):** `cost` is float **USD**; `tokens` = `{ input, output, reasoning, cache: { read, write } }`.

### 3.3 Competing Alternatives Evaluated

| Criterion | Alt 1: Dual-export single JS file | Alt 2: Subscribe to OpenCode HTTP/SSE server API directly | **Alt 3: Version-detected single-file plugin + Read-only SQLite scanner (Recommended)** |
|---|---|---|---|
| **V1 & V2 compatibility** | **BROKEN** (`#41234`: V1 crashes on non-function default!) | Needs server port discovery & changes across V1/V2/multi-instance | **100% clean** (emits exact V1 or V2 module matching installed version) |
| **Live tool/permission latency** | N/A | Good, but misses local unattached/standalone servers | **Sub-ms push** via Bun `fetch()` on both TUI & shared server |
| **Token/cost accuracy** | N/A | Requires polling REST endpoints per session | **Exact SQLite read** (`session_v2` / `session` materialized USD + tokens, even when OpenCode is closed!) |
| **Offline / zero-dep startup** | Yes | No server running = zero history | **Yes** (0 npm deps, historical costs readable with OpenCode closed) |
| **Hot-reload safety** | N/A | N/A | **Yes** (byte-equality check before write; idempotent) |

**Decision:** Adopt **Alt 3**.

### 3.4 Concrete Specification: OpenCode Plugin & Event Mapping

#### Version Detection & Install Algorithm
1. Resolve `config_dir` using `OPENCODE_CONFIG_DIR` → `XDG_CONFIG_HOME\opencode` → `%USERPROFILE%\.config\opencode` (with `USERPROFILE` before `HOME` on Windows). If `config_dir` does not exist and `opencode` is not on `PATH`, show "OpenCode not detected" in Settings with a manual "Install Anyway" override.
2. Detect API generation (unless user pinned `v1` or `v2` in Settings):
   - Run `opencode --version` (timeout 2 s, parse leading major digit `1` vs `2`).
   - Fallback: probe `opencode.db` read-only for table `session_v2` (`sqlite_master`). Found → V2; only `session` → V1.
   - Default (fresh install): V2.
3. Also check if `<config_dir>\plugins\notchi-win.js` already exists with matching bytes → **skip write** (avoids hot-reload cancellation of pending OpenCode forms!).
4. Check `<config_dir>\plugin\notchi-win.js` (singular alias) and remove if previously left by older versions so it never double-loads!
5. Atomic write (temp file → sync → busy-retry rename, matching OpenCode `storage.rs`) only when content differs. Record `{ api_version: "v1"|"v2", path, sha256 }` in `%LOCALAPPDATA%\NotchiWin\installed_plugins.json`; on upgrade/uninstall, refuse to overwrite or delete a file whose hash differs from the recorded SHA-256 unless the user confirms.
6. Uninstall: delete `<config_dir>\plugins\notchi-win.js` (when SHA-256 matches or user confirms; leave all other files and `opencode.json(c)` untouched!).
7. **Diagnostic fallback only (never write):** If `%APPDATA%\opencode\plugins\` or `%LOCALAPPDATA%\opencode\` exists, surface its path in Settings diagnostics only.

#### OpenCode Plugin Dispatch Design (V2 & V1 Shapes)

Shared internal transport rules inside `notchi-win.js` (pure JS, ~120 lines, zero imports):
- **Discovery cache:** Read `process.env.LOCALAPPDATA + "\\NotchiWin\\ipc.json"` (or `NOTCHI_IPC_DISCOVERY` / XDG fallback on Linux tests) using `node:fs` `readFileSync` **at most once every 5,000 ms** or immediately after a failed `fetch()`. Cache `{ http_url, http_token }` in memory. If missing or `http_url == null`, drop events silently without throwing.
- **Bounded async ring buffer:** `MAX_QUEUE = 128`. `enqueue(payload)` pushes synchronously (drops oldest if full) and schedules a single microtask/drain loop calling `fetch(http_url, { method: "POST", headers: { "Content-Type": "application/json", "Authorization": "Bearer " + http_token }, body, signal: AbortSignal.timeout(200) }).catch(() => {})`. One retry on `ECONNREFUSED`/401 after re-reading `ipc.json` (handles `notchi-win` restart rotating port & token!).
- **Strict sanitization & PID safety:** Preview tool inputs trimmed to 2,000 chars (`JSON.stringify` wrapped in `try/catch`); truncate prompts at char boundaries as **`head 1,500 chars + "\n…\n" + tail 500 chars`**. Emit **`pid: null`** inside shared V2 background daemon sessions (unless standalone TUI is confirmed). Skip high-frequency streaming deltas (`session.text.delta`, `session.reasoning.delta`, `session.tool.input.delta`, `session.compaction.delta`) so IPC stays quiet!
- **V2 Module (`export default { id: "notchi-win", setup }`)**: Subscribes via `ctx.event.subscribe({ types: [...] })` inside an async task aborted cleanly when `setup`'s returned cleanup runs, plus `ctx.tool.hook("execute.before" | "execute.after")` and `ctx.permission.hook("evaluate")` (never throwing, never mutating `event.effect`!).
- **V1 Module (`export const NotchiWinPlugin = async ({ directory, worktree }) => ({ ... })`)**: **Only one export, strictly a function** (avoids `#41234`!). Implements `event`, `"tool.execute.before"`, and `"tool.execute.after"`. All handlers return `undefined` without awaiting network I/O.

#### OpenCode Event Mapping Table (V1 + V2 → Canonical `HookEnvelope`)

| OpenCode Event (V1) | OpenCode Event / Hook (V2) | Normalized `event` | Normalized `status` | Notes |
|---|---|---|---|---|
| `session.created` | `session.created` | `session_start` | `waiting_for_input` | Captures `parentID` → `parent_session_id`, `title`, `agent`, `model` |
| `session.status` (`busy`) | `session.status` (`busy`) / `session.execution.started` | `thinking` | `processing` | `session-status-event.ts` |
| `session.status` (`retry`) | `session.status` (`retry`) / `session.retry.scheduled` | `thinking` | `retrying` | Captures retry `attempt` & `message` |
| `session.status` (`idle`) / `session.idle` | `session.status` (`idle`) / `session.execution.succeeded` | `session_idle` | `waiting_for_input` | Deduplicate `session.idle` vs `status: idle`; also clears stale `pending_permissions`! |
| — | `session.execution.interrupted` | `stop` | `idle` | Captures `reason` (`user`, `shutdown`, etc.); clears stale permissions |
| `session.compacted` / `experimental.session.compacting` | `session.compaction.started` | `compacting` | `compacting` | V2 also sends `reason: "auto"\|"manual"` |
| — | `session.compaction.ended` | `compacted` | `processing` | Carries `cost` & `tokens` → triggers DB rescan |
| `session.error` | `session.execution.failed` / `session.compaction.failed` | `session_error` | `error` | Structured `SessionError` message |
| `session.deleted` | `session.deleted` | `session_end` | `ended` | Retire session promptly |
| `"tool.execute.before"` | `ctx.tool.hook("execute.before")` / `session.tool.called` | `pre_tool_use` | `running_tool` | **Never** throw or await IPC! |
| `"tool.execute.after"` | `ctx.tool.hook("execute.after")` / `session.tool.success` | `post_tool_use` | `processing` | Correlate via `id` / `call_id`; clears matching permission |
| — | `ctx.tool.hook("execute.after", status:"error")` / `session.tool.failed` | `post_tool_failure` | `error` | Error preview ≤1 KB |
| `permission.asked` (alias: `permission.updated`) | `permission.asked` / `ctx.permission.hook("evaluate")` (`effect == "ask"`) | `permission_request` | `waiting_for_input` | Maps to `WaitingPermission` (`Exact`) in `notchi-ui`! |
| `permission.replied` | `permission.replied` | `permission_replied` | `processing` | Clears `WaitingPermission` badge |
| `message.updated` (user role) | `session.step.started` (or first user message text) | `prompt_submit` | `processing` | Deduplicated per `messageID`; clears stale permissions |
| `message.part.updated` | `session.usage.updated` / `session.step.ended` | `usage_updated` | *(unchanged)* | Populates `usage_hint`; debounces DB rescan (500 ms) |

> **Subagent tracking & stale-permission safety in OpenCode:** Child sessions emit `session.created` with `parentID` (`parent_id` in `session_v2`), mapping mini-subagent sprites directly beside their parent. Because OpenCode IPC is fire-and-forget, a dropped `permission.replied` must **never** lock the red `!` badge permanently — `notchi-ui` clears stale `pending_permissions` on `post_tool_use` (matching `source.id` / `tool_use_id`), `session_idle`, `stop`, `prompt_submit`, or `session_end`, plus a manual UI dismiss!

### 3.5 OpenCode Windows SQLite & JSON Cost Scanner (`winsqlite3.dll`, No `rusqlite` `bundled`)

- **Database path resolution:**
  1. `data_dir` = `%XDG_DATA_HOME%\opencode` else `%USERPROFILE%\.local\share\opencode` (`USERPROFILE` before `HOME`).
  2. `db_file` = `%OPENCODE_DB%` (skip if `":memory:"`), else `opencode.db` if `OPENCODE_CHANNEL` is unset or ∈ `{latest, dev, beta, next, prod}` or `OPENCODE_DISABLE_CHANNEL_DB` ∈ `{1, true}`, else `opencode-<sanitized_channel>.db`.
  3. Read-only fallback scan: also check legacy `<data_dir>\storage\` JSON directory (pre-SQLite OpenCode installs) and log presence of `%LOCALAPPDATA%\opencode\opencode.db` if found.
- **Dynamic system SQLite loader (Amended per RFC-05 `M5.2` & OpenCode `P08-zed-system-sqlite.md`):**
  - Do **NOT** link `rusqlite` `bundled` in release builds (saves 6 crates, ~0.8 MB binary bloat, and the largest C compile).
  - Define a safe `OpenCodeDbSource` trait inside `notchi-agents` (`#![forbid(unsafe_code)]`). Implement the thin ~160-LOC `unsafe` dynamic loader inside `notchi-win` (mirroring OpenCode's `packages/cli-rs/crates/tui/src/prompt/editor_context.rs:958-1120`):
    - **Windows:** `LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)`.
    - **Linux CI:** `dlopen("libsqlite3.so.0")` (plus optional `rusqlite` strictly in `[dev-dependencies]` for seeding test fixture DBs if desired!).
    - **Graceful degradation:** If `winsqlite3.dll` fails to load or the DB is unreadable, degrade silently to aggregating live IPC `usage_hint` deltas + legacy `<data_dir>\storage\` JSON files (never crash or stall!).
- **WAL-safe read-only connection:** Open via `sqlite3_open_v2` with `SQLITE_OPEN_READONLY | SQLITE_OPEN_URI` (`0x1 | 0x40`) using `file:<path>?mode=ro`, `sqlite3_busy_timeout(db, 1000)`, and `PRAGMA query_only = ON`. Do *not* pass `immutable=1` on a live WAL database (bypasses `-wal`!). Only fall back to `immutable=1` when `-wal` is absent or 0 bytes and `-shm` creation fails on a read-only folder.
- **Dual-schema queries with ZERO SQL `json_extract()` (immune to Win10 `winsqlite3.dll` JSON1 build skew!):**
  - **V2 (`session_v2` present):**
    ```sql
    SELECT id, parent_id, directory, title, agent, model,
           cost, tokens_input, tokens_output, tokens_reasoning,
           tokens_cache_read, tokens_cache_write, time_updated
    FROM session_v2
    WHERE time_updated > ?1
    ORDER BY time_updated ASC;
    ```
    Per-model daily attribution selects **raw `data` TEXT** (`SELECT id, time_created, data FROM session_message WHERE type = 'assistant' AND time_updated > ?1`) and extracts `model.providerID`, `model.id`, `cost`, and `tokens.*` in **pure-Rust `serde_json`** inside `notchi-agents` (100% Linux-testable, zero SQLite JSON1 dependency!), deduplicated by message `id` in `notchi-win`'s cache.
  - **V1 (`session` present):** Identical session query against `session` (if `cost` column exists per `20260510033149_session_usage.ts`), else select raw `SELECT id, data FROM message` and filter `role == "assistant"` in pure-Rust `serde_json`.
- **Polling cadence:** Triggered on `usage_updated` / `compacted` / `session_idle` IPC events (500 ms debounce), plus background poll every **5 s** when an OpenCode session is active, **30 s** when idle (skipped if `opencode.db` + `-wal` mtime/size are unchanged!).

---

## 4. Pillar 3: Local IPC Transport

### 4.1 Theoretical Proof

1. **Latency Comparison (Windows 10/11, payload ~400 bytes, loopback localhost):**
   - **Windows Named Pipe (`\\.\pipe\...`):** Kernel-mode `NPFS` buffer; connect+write+close RTT: **~0.02–0.08 ms**.
   - **Loopback HTTP/1.1 (`127.0.0.1:<port>`):** Windows Loopback Fast Path (Win 8+/10/11); connect+POST+204+close RTT: **~0.08–0.20 ms** (keep-alive inside Bun `fetch()`: **~0.04–0.08 ms**).
   - **Decisive ratio:** The `~0.07 ms` delta is **0.4%** of Antigravity's `~15 ms` `cmd /c` overhead! Therefore, **minimal `unsafe` surface, single-parser auditability, zero cross-platform divergence, and Bun `fetch()` ergonomics** outweigh microsecond pipe RTT for v1.

2. **Security Threat Model (Same-Machine Multi-User & Browser Origins):**
   - **Threat T1 — Cross-user local spoofing/DoS (shared Windows host):** `127.0.0.1:<port>` TCP sockets lack kernel user-SID ACLs. Mitigated via a fresh **256-bit CSPRNG bearer token** stored only in `%LOCALAPPDATA%\NotchiWin\ipc.json` protected by owner+SYSTEM NTFS ACL (`D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)`, inheritance disabled) and verified via constant-time compare (`subtle`/XOR accumulator).
   - **Threat T2 — Browser CSRF / DNS Rebinding:** Reject requests containing **any** `Origin`, `Referer`, or `Sec-Fetch-Site` header (`403`), require exact **`Host: 127.0.0.1:<bound_port>`** (reject `localhost` too!), emit **zero** `Access-Control-Allow-*` headers, reject `OPTIONS` (`403`/`405`), reject `Transfer-Encoding: chunked`, and require `POST /v1/event` + `Content-Type: application/json`.
   - **Threat T3 — Companion Browser Extension Isolation:** Because MV3 service workers **cannot read `ipc.json`** from disk and wildcard `Origin: chrome-extension://` weakens the zero-`Origin` CSRF firewall, any future YouTube Companion Extension is **deferred post-v1 using Chrome/Edge Native Messaging Host** (OS-spawned stdio 4-byte LE JSON locked to exact `allowed_origins`, zero TCP port!).
   - **Threat T4 — Windows Firewall & Corporate EDR:** `127.0.0.1` does not prompt Windows Defender Firewall. Bind the listener **only** when Antigravity or OpenCode integration is enabled. *(Named Pipe with `GetNamedPipeServerProcessId` SID verification remains documented as a v1.1 fallback only if corporate EDRs ever flag `127.0.0.1` listeners.)*
   - **Threat T5 — Ephemeral Token Rotation:** Bind `127.0.0.1:0` and rotate a fresh 256-bit token (`BCryptGenRandom` / `getrandom`) on every startup.

### 4.2 Practical Proof

- `sk-ruban/notchi` `SocketServer.swift` bounds concurrent accept handling with a `0.5 s` read timeout and large listen backlog so parallel tool bursts never drop events. In pure `std` (zero `tokio`!), `std::net::TcpListener` with a bounded **`Arc<(Mutex<usize>, Condvar)>` connection cap (`max_conns = 16`)**, worker threads, and `mpsc::sync_channel(512)` achieves identical burst safety with **zero async runtime bloat**!
- Bun JS `fetch()` natively speaks HTTP/1.1 keep-alive to `http://127.0.0.1:<port>`, and `notchi-hook.exe` sends raw HTTP/1.1 POST over `std::net::TcpStream` (~35 LoC, zero `ureq`/`reqwest` dependency!).
- Note: `pipe_name` squatting attacks (where another user pre-creates a deterministic pipe name when `notchi-win` is stopped, requiring `GetNamedPipeServerProcessId` checks) are completely eliminated by ephemeral `127.0.0.1:0` + rotating token!

### 4.3 Competing Alternatives Evaluated

| Criterion | Alt A: Named Pipe only | **Alt B: Single Hardened Loopback HTTP/1.1 (Adopted for v1)** | Alt C: Dual-Transport (Pipe + HTTP) |
|---|---|---|---|
| **Antigravity hook IPC RTT** | ~0.05 ms | ~0.12 ms (`0.4%` of `cmd /c`) | ~0.05 ms |
| **OpenCode Bun JS ergonomics** | Poor (`node:net` framing) | **Native `fetch()`** | Native `fetch()` |
| **Multi-user / CSRF isolation** | Kernel SID DACL + server-SID check | **Owner-ACL `ipc.json` + 256-bit token + strict `Host`/`Origin`/`Referer`/`Sec-Fetch-Site`** | Both |
| **Zero TCP port (if agents off)** | Yes | **Yes** (listener disabled when both integrations off) | Yes |
| **`unsafe` surface & complexity** | Medium (SDDL + overlapped I/O) | **Lowest** (~150 LoC pure `std::net`!) | Highest (~350 LoC, 2 protocols) |
| **Headless Linux CI parity** | Needs `AF_UNIX` shim | **100% identical** | 2 test harnesses |

**Decision (Amended Round 3A):** Concede Dual-Transport (`I1` v0) → adopt **Alt B (Single Hardened Loopback HTTP/1.1)** matching RFC-05 `M5.3`, keeping Named Pipe (+ server-SID check) strictly as a documented v1.1 EDR contingency.

### 4.4 Concrete Specification: Loopback HTTP/1.1 Protocol & Linux Testability

1. **Authenticated Loopback HTTP/1.1 (`notchi-win` server, pure `std` — NO `tokio`!):**
   - Bind strictly `TcpListener::bind(("127.0.0.1", 0))` only when Antigravity or OpenCode integration is enabled.
   - Concurrency & timeouts: `max_conns = 16` (`Arc<(Mutex<usize>, Condvar)>` guard), `read_timeout = 500 ms`, max header block `8 KiB`. Client (`notchi-hook.exe`): `connect_timeout = 50 ms`, `write_timeout = 100 ms`.
   - Only route: `POST /v1/event` (all others `404`; wrong method `405`; `OPTIONS` `403`/`405`).
   - Validation order (fail fast before body parse):
     1. Reject if `Origin`, `Referer`, or `Sec-Fetch-Site` header is present → `403 Forbidden`.
     2. Reject if `Host` ≠ `127.0.0.1:<port>` (exact literal; `localhost` rejected!) → `403 Forbidden`.
     3. Verify `Authorization: Bearer <token>` via constant-time byte compare → `401 Unauthorized`.
     4. Reject `Transfer-Encoding: chunked` → `400 Bad Request`.
     5. Verify `Content-Type` starts with `application/json` → `415 Unsupported Media Type`.
     6. Reject `Content-Length > 131_072` (128 KiB; *pending Round 3B alignment with RFC-05 `64 KiB`*) → `413 Payload Too Large`.
     7. Parse `HookEnvelope` (`v == 1`) → `400 Bad Request` on invalid JSON/schema.
     8. `mpsc::sync_channel(512).try_send(...)` → return `204 No Content` (or `429 Too Many Requests` if full). Never emit CORS headers.
   - Rate limit: token bucket **`240 req/s` sustained, `burst = 64`** (absorbs parallel 20-worker `swarm` bursts without dropping `permission.asked`!).

2. **Headless Linux Test Matrix (runs in standard `cargo test`):**
   - **Unit tests (`notchi-agents`):** `hooks.json` merge into missing, blank, valid (with existing user hooks), corrupt (assert untouched + `Err`), idempotent re-install (byte-identical), uninstall (user hooks preserved), forbidden-char rejection (`%`, `(`, `)`, `&`, `|`, `^`, `!`), clean-path staging & SHA-256 verification, `head 1500 + tail 500` Vietnamese UTF-8 char-boundary truncation, `ask_question` → `question_asked` / `question_answered`, `Stop` → `{"decision":"stop"}`, `PreToolUse` → `{}` (never `"decision":"allow"`).
   - **Integration tests (IPC):** Spin up `127.0.0.1:0` server; run `notchi-hook` binary against synthetic protojson fixtures for all 6 Antigravity events + `swarm` + `invoke_subagent`; test `Origin`/`Referer`/`Sec-Fetch-Site` (`403`), `Host: localhost:<port>` (`403`), wrong token (`401`), `chunked` (`400`), oversized body (`413`), and 64 parallel burst events (zero panics/deadlocks).
   - **Integration tests (OpenCode V1 & V2 plugins + SQLite):** Run Node v22 ESM `import()` contract tests verifying **both** `notchi-win.v1.js` (single function export, zero non-function exports per `#41234`!) and `notchi-win.v2.js` (`default { id, setup }`, clean abort) against loopback test server; test dynamic `libsqlite3.so.0` `mode=ro` WAL scanner against seeded V1 (`session`/`message`) and V2 (`session_v2`/`session_message`) temp DBs using raw `data` TEXT + `serde_json` (zero SQL `json_extract()`!).

---

## 5. Cross-RFC Interface Checklist

- **For `arch-win32`:** Expose `set_acl_owner_only(path: &Path)` (`D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)`) and the ~160-LOC `LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)` implementation of `notchi_agents::OpenCodeDbSource` inside `notchi-win`. Note OpenCode V2 shared-daemon sessions emit `pid: None` (rank by `cwd`/title/host); Antigravity populates `pid` on `session_start` and daemon `started_ms` rotation.
- **For `arch-ui`:** `notchi-agents` outputs normalized `HookEnvelope` + `UsageSnapshot` only; `NotchiStateMachine`, EN/VI `EmotionEngine`, and sprites live in `notchi-ui`. Scope confirmed `WaitingPermission` (`Exact`) to OpenCode `permission.asked` with stale-permission clearing (`post_tool_use`/`session_idle`/`stop`/`prompt_submit`/`session_end` + manual dismiss). Map Antigravity `ask_question` → `AskingQuestion`. Show Antigravity in Usage tab as `"Session/Tool Activity · Tokens N/A"` (never `$0.00`). Expose Settings rows: Antigravity `"Test Hook"` + stale `antigravity-cli\hooks.json` warning, OpenCode `Auto`/`V1`/`V2` selector, and health LEDs.
- **For `arch-sec-qa`:** Audit (1) `ipc.json` ACL enforcement (owner+SYSTEM, inheritance disabled), (2) strict `Host: 127.0.0.1:<port>` + `Origin`/`Referer`/`Sec-Fetch-Site` rejection + constant-time bearer compare, (3) `transcriptPath` strict `.gemini/` allowlist + no reparse points, (4) `notchi-hook.exe` / staged binary SHA-256 in `installed_hooks.json` + no `%%` escaping, (5) `notchi-win.v1.js` + `v2.js` SHA-256 in `installed_plugins.json` + Node v22 ESM `import()` tests in Gate 5, and (6) Gate 4 PE32+ check for both EXEs (if `A1` passes Round 3B vote).

---

## 6. Sources & Evidence Index

1. `/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md` (lines 15–490) — Antigravity hook format, flat vs grouped events, protojson stdin/stdout contracts, fail-open rules, Windows `cmd /c`, product dirs.
2. `sk-ruban/notchi` (GPL-3.0-only): `notchi/notchi/Resources/notchi-hook.sh`, `HookEvent.swift`, `ProviderSessionKey.swift`, `SocketServer.swift`, `HookInstaller.swift`, `HookConfigJSON.swift`, `HookFile.swift`, `ConversationParser.swift`, `Cost/ClaudeCostScanner.swift`, `Cost/CostLogFiles.swift`, `EmotionAnalyzer.swift`.
3. `anomalyco/opencode` (`main`, Dec 2026): `services/site/src/docs/v1/content/plugins.mdx`, `services/site/src/docs/content/plugins.mdx`, `packages/cli-rs/crates/local/src/paths.rs`, `packages/cli-rs/crates/local/src/storage.rs`, `packages/cli-rs/parity/deviations/C09-db-channel.md`, `packages/cli-rs/parity/deviations/P08-zed-system-sqlite.md`, `packages/cli-rs/crates/tui/src/prompt/editor_context.rs:958-1120`, `packages/cli/src/database-path.ts`, `packages/core/src/config/plugin/source.ts`, `packages/core/src/plugin/source-directory.ts`, `packages/core/src/plugin/module.ts`, `packages/core/src/plugin/hooks.ts`, `packages/core/src/database/database.ts`, `packages/core/src/session/sql.ts`, `packages/core/src/database/migration/20260510033149_session_usage.ts`, `packages/plugin/src/promise/{plugin,event}.ts`, `packages/plugin/src/effect/{tool,permission}.ts`, `packages/schema/src/{event-manifest,session-status-event,session-event,session-message,permission,money,token-usage,session-error,v1/legacy-event}.ts`.
4. Field reports: `stablyai/orca#48254` (Nov 2026, orphaned Windows Antigravity hooks), `google-antigravity/antigravity-cli#49` (May 2026, `antigravity-cli` vs `config/hooks.json` mismatch), `anomalyco/opencode#41234` (Aug 2026, V1/V2 mutually exclusive plugin exports), `https://antigravity.google/docs/hooks/`.

---

## 7. Amendment Log (Round 3A)

| ID | Raised By | Disposition | Change Made in RFC-02 |
|---|---|---|---|
| **R3-1** | `arch-win32`, `arch-media`, `arch-ui`, `arch-sec-qa` | **CONCEDE & AMEND** | Dropped `rusqlite` `bundled`. Adopted dynamic `System32\winsqlite3.dll` (`LOAD_LIBRARY_SEARCH_SYSTEM32`) + Linux `libsqlite3.so.0` loader inside `notchi-win` behind pure `OpenCodeDbSource` trait in `notchi-agents` (mirroring OpenCode `P08`/`editor_context.rs`), selecting **raw `data` TEXT → `serde_json`** (immune to Win10 JSON1 build skew!). |
| **R3-2** | `arch-media`, `arch-sec-qa` | **CONCEDE & AMEND** | Removed stray `Tokio Semaphore(32)` reference. Pure `std::thread` + `mpsc::sync_channel(512)` + `Arc<(Mutex<usize>, Condvar)>` (`max_conns = 16`). |
| **R3-3** | `arch-win32`, `arch-media`, `arch-ui`, `arch-sec-qa` | **CONCEDE & AMEND** | Fixed real `cmd /c` bug: **removed `%%` escaping** and dropped `GetShortPathNameW` 8.3 reliance. Strict forbidden set `{%,&,|,<,>,(,^,!,),",;,\r,\n,\0}` checked on final & staged paths; SHA-256 tracked in `installed_hooks.json`. |
| **R3-4** | `arch-sec-qa`, `arch-win32` | **CONCEDE & AMEND** | Removed `workspacePaths` wildcard from `transcriptPath` allowlist (strictly `.gemini\{antigravity,antigravity-cli,antigravity-ide,jetski}\`, reject reparse points, `1 MiB` line cap, open-read-close immediately per poll). |
| **R3-5** | `arch-win32`, `arch-media`, `arch-ui`, `arch-sec-qa` | **CONCEDE & AMEND** | Converged Dual-Transport (`I1` v0) → **Single Hardened Loopback HTTP/1.1 (`127.0.0.1:0`)** for v1 (no Named Pipe SDDL `unsafe` code; Named Pipe documented as v1.1 EDR contingency). Strict `Host: 127.0.0.1:<port>` (dropped `localhost`), reject `Origin`/`Referer`/`Sec-Fetch-Site`/`chunked`, owner+SYSTEM ACL on `ipc.json`, `240 req/s` (`burst 64`). |
| **R3-6** | `arch-win32`, `arch-sec-qa` | **CONCEDE & AMEND** | Kept `/v1/event` 100% zero-`Origin`; **deferred** MV3 Companion Extension to post-v1 Chrome/Edge Native Messaging Host (MV3 cannot read `ipc.json`, and wildcard `Origin: chrome-extension://` weakens CSRF barrier). |
| **R3-7** | `arch-ui`, `arch-win32` | **CONCEDE & AMEND** | Added `question_asked`/`question_answered` (`ask_question` tool); scoped exact `WaitingPermission` to OpenCode `permission.asked` with stale-permission clearing; switched prompt truncation to char-boundary `head 1500 + tail 500` chars; `pid` sent on `session_start` + `started_ms` rotation (Antigravity) and `None` in shared OpenCode V2 daemon; renamed `notchi-proto` → `notchi-protocol`; moved FSM/Emotion ownership acknowledgment to `notchi-ui`. |
| **R3-8** | `arch-sec-qa` | **CONCEDE & AMEND** | Recorded `{ api_version, path, sha256 }` in `installed_plugins.json` for `notchi-win.js` (refuse overwriting/deleting user-edited file); upgraded Gate 5 spec to Node v22 ESM `import()` tests for **both** V1 and V2 plugin templates. |
| **R3-9** | `arch-win32` vs `arch-agents`/`arch-media`/`arch-ui` | **OPEN FOR ROUND 3B VOTE** | **Motion A1 — `notchi-hook.exe` vs Single GUI `notchi-win.exe hook`:** `arch-agents` defends dedicated pure-`std` `notchi-hook.exe` (`<1.5 ms` self-time, zero D2D/COM/image DLL load on 20–40 synchronous calls/turn, working interactive `cmd.exe` diagnostics, `VERSIONINFO` embedded + Gate 4 checking both EXEs); accepts single-exe *only* if Council votes single-binary for AV reputation or Win11 benchmark confirms `notchi-win.exe hook` warm wall time `<= 25 ms`. Also flags minor body-cap reconciliation (`64 KiB` vs `128 KiB`). |

