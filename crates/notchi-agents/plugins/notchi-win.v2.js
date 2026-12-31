// OpenCode V2 zero-dependency ESM plugin for notchi-win (GPL-3.0-only).
//
// IMPORTANT (anomalyco/opencode#41234):
// OpenCode V2 requires ONLY `export default { id, setup }`.
// Shared V2 daemon sessions emit `hook_pid: null` so focus jump relies on cwd/title.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const MAX_QUEUE = 128;
const DISCOVERY_TTL_MS = 5000;
const FETCH_TIMEOUT_MS = 200;
const PROMPT_HEAD_CHARS = 1500;
const PROMPT_TAIL_CHARS = 500;
const MAX_TOOL_INPUT_BYTES = 2000;
const MAX_ERROR_BYTES = 1024;
const CUSTOM_IPC_DISCOVERY = null;

const SUBSCRIBED_EVENTS = [
  "session.created",
  "session.status",
  "session.idle",
  "session.compacted",
  "session.compaction.started",
  "session.compaction.ended",
  "session.compaction.failed",
  "session.error",
  "session.execution.started",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.retry.scheduled",
  "session.step.started",
  "session.step.ended",
  "session.usage.updated",
  "session.deleted",
  "session.tool.called",
  "session.tool.success",
  "session.tool.failed",
  "message.updated",
  "message.part.updated",
  "permission.asked",
  "permission.updated",
  "permission.replied",
];

let cachedDiscovery = null;
let lastDiscoveryReadMs = 0;
let queue = [];
let draining = false;
const seenUserMessages = new Set();

function resolveDiscoveryPath() {
  const override = process.env.NOTCHI_IPC_DISCOVERY;
  if (override && override.trim().length > 0) return override.trim();
  if (typeof CUSTOM_IPC_DISCOVERY === "string" && CUSTOM_IPC_DISCOVERY.trim().length > 0) {
    return CUSTOM_IPC_DISCOVERY.trim();
  }
  if (process.platform === "win32" && process.env.LOCALAPPDATA) {
    return path.join(process.env.LOCALAPPDATA, "NotchiWin", "ipc.json");
  }
  if (process.env.XDG_RUNTIME_DIR) {
    return path.join(process.env.XDG_RUNTIME_DIR, "notchi-win", "ipc.json");
  }
  if (process.env.XDG_STATE_HOME) {
    return path.join(process.env.XDG_STATE_HOME, "notchi-win", "ipc.json");
  }
  const home = os.homedir();
  return home ? path.join(home, ".local", "state", "notchi-win", "ipc.json") : "";
}

function parseLoopbackUrl(raw) {
  if (
    raw &&
    typeof raw.port === "number" &&
    Number.isInteger(raw.port) &&
    raw.port > 0 &&
    raw.port <= 65535
  ) {
    return `http://127.0.0.1:${raw.port}/v1/event`;
  }
  if (raw && typeof raw.http_url === "string") {
    const m = /^http:\/\/127\.0\.0\.1:(\d{1,5})\/v1\/event$/.exec(raw.http_url);
    if (m) {
      const p = Number(m[1]);
      if (p > 0 && p <= 65535) return raw.http_url;
    }
  }
  return null;
}

function loadDiscovery(force = false) {
  const now = Date.now();
  if (!force && cachedDiscovery && now - lastDiscoveryReadMs < DISCOVERY_TTL_MS) {
    return cachedDiscovery;
  }
  lastDiscoveryReadMs = now;
  const discoveryPath = resolveDiscoveryPath();
  if (!discoveryPath) {
    cachedDiscovery = null;
    return null;
  }
  try {
    const raw = JSON.parse(fs.readFileSync(discoveryPath, "utf8"));
    const url = parseLoopbackUrl(raw);
    const token =
      typeof raw?.token === "string" && raw.token.length > 0
        ? raw.token
        : typeof raw?.http_token === "string" && raw.http_token.length > 0
          ? raw.http_token
          : null;
    if (!url || !token || raw?.v !== 1) {
      cachedDiscovery = null;
      return null;
    }
    cachedDiscovery = {
      url,
      token,
      startedMs: typeof raw.started_ms === "number" ? raw.started_ms : null,
    };
    return cachedDiscovery;
  } catch {
    cachedDiscovery = null;
    return null;
  }
}

function codePointUtf8Bytes(cp) {
  if (cp <= 0x7f) return 1;
  if (cp <= 0x7ff) return 2;
  if (cp <= 0xffff) return 3;
  return 4;
}

function truncateUtf8Bytes(text, maxBytes) {
  if (typeof text !== "string" || text.length === 0 || maxBytes <= 0) return "";
  let bytes = 0;
  let out = "";
  let truncated = false;
  for (const ch of text) {
    const cp = ch.codePointAt(0);
    const size = codePointUtf8Bytes(cp);
    if (bytes + size > maxBytes) {
      truncated = true;
      break;
    }
    out += ch;
    bytes += size;
  }
  if (!truncated) return out;
  const ellipsis = "…";
  while (out.length > 0 && bytes + 3 > maxBytes) {
    const chars = Array.from(out);
    const last = chars.pop();
    bytes -= codePointUtf8Bytes(last.codePointAt(0));
    out = chars.join("");
  }
  return maxBytes >= 3 ? out + ellipsis : out;
}

function truncatePromptHeadTail(text) {
  if (typeof text !== "string" || text.length === 0) return null;
  const chars = Array.from(text);
  if (chars.length <= PROMPT_HEAD_CHARS + PROMPT_TAIL_CHARS) return text;
  const head = chars.slice(0, PROMPT_HEAD_CHARS).join("");
  const tail = chars.slice(chars.length - PROMPT_TAIL_CHARS).join("");
  return `${head}\n…\n${tail}`;
}

function safePreview(value) {
  if (value === undefined || value === null) return null;
  try {
    const raw = typeof value === "string" ? value : JSON.stringify(value);
    return truncateUtf8Bytes(raw, MAX_TOOL_INPUT_BYTES);
  } catch {
    return null;
  }
}

function safeError(value) {
  if (value === undefined || value === null) return null;
  try {
    const raw =
      typeof value === "string"
        ? value
        : typeof value?.message === "string"
          ? value.message
          : JSON.stringify(value);
    return raw ? truncateUtf8Bytes(raw, MAX_ERROR_BYTES) : null;
  } catch {
    return null;
  }
}

function mapToolCategory(toolName) {
  const lower = String(toolName || "").toLowerCase();
  if (["read", "glob", "grep", "list", "ls", "view_file", "find_by_name"].includes(lower)) {
    return "read";
  }
  if (["write", "edit", "multiedit", "patch", "apply_patch"].includes(lower)) {
    return "write";
  }
  if (["bash", "shell", "exec", "run_command"].includes(lower)) {
    return "exec";
  }
  if (["webfetch", "websearch", "browser", "search_web"].includes(lower)) {
    return "browser";
  }
  if (["task", "subagent", "agent"].includes(lower)) {
    return "subagent";
  }
  if (["question", "ask_question"].includes(lower)) {
    return "ask_question";
  }
  return "other";
}

function enqueue(envelope) {
  try {
    if (!envelope || !envelope.session_id) return;
    if (queue.length >= MAX_QUEUE) {
      queue.shift();
    }
    queue.push(envelope);
    if (!draining) {
      draining = true;
      queueMicrotask(drain);
    }
  } catch {
    // Never throw into OpenCode.
  }
}

async function sendOnce(disc, body) {
  const signal =
    typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function"
      ? AbortSignal.timeout(FETCH_TIMEOUT_MS)
      : undefined;
  return fetch(disc.url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${disc.token}`,
    },
    body,
    signal,
  });
}

async function drain() {
  try {
    while (queue.length > 0) {
      const item = queue.shift();
      let disc = loadDiscovery(false);
      if (!disc) continue;
      if (item.daemon_started_ms === null || item.daemon_started_ms === undefined) {
        item.daemon_started_ms = disc.startedMs;
      }
      const body = JSON.stringify(item);
      try {
        const res = await sendOnce(disc, body);
        if (res && res.status === 401) {
          disc = loadDiscovery(true);
          if (disc) {
            item.daemon_started_ms = disc.startedMs;
            await sendOnce(disc, JSON.stringify(item)).catch(() => {});
          }
        }
      } catch {
        disc = loadDiscovery(true);
        if (disc) {
          item.daemon_started_ms = disc.startedMs;
          await sendOnce(disc, JSON.stringify(item)).catch(() => {});
        }
      }
    }
  } catch {
    // Never reject unhandled promise.
  } finally {
    draining = false;
    if (queue.length > 0) {
      draining = true;
      queueMicrotask(drain);
    }
  }
}

function makeEnvelope(base) {
  return {
    v: 1,
    provider: "open_code",
    session_id: String(base.session_id || "unknown"),
    event: base.event,
    ts_ms: typeof base.ts_ms === "number" ? base.ts_ms : Date.now(),
    cwd: base.cwd || null,
    model: base.model || null,
    prompt_snippet: base.prompt_snippet || null,
    tool_name: base.tool_name || null,
    tool_category: base.tool_category || null,
    tool_call_id: base.tool_call_id || null,
    tool_input_summary: base.tool_input_summary || null,
    error: base.error || null,
    subagent: base.subagent || null,
    // Always null for shared OpenCode V2 daemon (daemon PID != terminal HWND).
    hook_pid: null,
    daemon_started_ms: null,
    confidence: "exact",
    usage_hint: base.usage_hint || null,
  };
}

function extractUsageHint(props) {
  const tokens = props?.tokens || props?.info?.tokens || props?.part?.tokens;
  const cost = props?.cost ?? props?.info?.cost ?? props?.part?.cost;
  if (!tokens && typeof cost !== "number") return null;
  return {
    input_tokens: Number(tokens?.input || 0) || 0,
    output_tokens: Number(tokens?.output || 0) || 0,
    cache_read_tokens: Number(tokens?.cache?.read || 0) || 0,
    cache_write_tokens: Number(tokens?.cache?.write || 0) || 0,
    cost_usd: typeof cost === "number" && Number.isFinite(cost) ? cost : null,
  };
}

function extractSessionId(props) {
  return (
    props?.sessionID ||
    props?.sessionId ||
    props?.info?.sessionID ||
    props?.info?.id ||
    props?.part?.sessionID ||
    props?.session?.id ||
    null
  );
}

function handleV2Event(rawEvent, defaultCwd) {
  const type = rawEvent?.type;
  if (typeof type !== "string" || type.endsWith(".delta")) return;
  const props = rawEvent?.properties || rawEvent?.data || rawEvent || {};
  const sessionId = extractSessionId(props);
  if (!sessionId) return;
  const cwd = props?.directory || props?.cwd || props?.info?.directory || defaultCwd || null;
  const model =
    props?.model?.id ||
    props?.modelID ||
    props?.info?.model?.id ||
    props?.info?.modelID ||
    null;

  switch (type) {
    case "session.created": {
      const parentId = props?.info?.parentID || props?.parentID || null;
      const subagent = parentId
        ? {
            id: String(sessionId),
            parent_id: String(parentId),
            role: String(props?.info?.agent || props?.info?.title || "subagent"),
            status: "running",
            started_ms: Date.now(),
            ended_ms: null,
          }
        : null;
      enqueue(makeEnvelope({ session_id: sessionId, event: "session_start", cwd, model, subagent }));
      return;
    }
    case "session.status": {
      const st = props?.status?.type || props?.status;
      if (st === "busy") {
        enqueue(makeEnvelope({ session_id: sessionId, event: "thinking", cwd, model }));
      } else if (st === "retry") {
        enqueue(
          makeEnvelope({
            session_id: sessionId,
            event: "thinking",
            cwd,
            model,
            error: safeError(props?.status?.message || props?.message),
          }),
        );
      } else if (st === "idle") {
        enqueue(makeEnvelope({ session_id: sessionId, event: "session_idle", cwd, model }));
      }
      return;
    }
    case "session.execution.started":
    case "session.retry.scheduled":
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "thinking",
          cwd,
          model,
          error: type === "session.retry.scheduled" ? safeError(props?.message) : null,
        }),
      );
      return;
    case "session.idle":
    case "session.execution.succeeded":
      enqueue(makeEnvelope({ session_id: sessionId, event: "session_idle", cwd, model }));
      return;
    case "session.execution.interrupted":
      enqueue(makeEnvelope({ session_id: sessionId, event: "stop", cwd, model }));
      return;
    case "session.compacted":
    case "session.compaction.started":
      enqueue(makeEnvelope({ session_id: sessionId, event: "compacting", cwd, model }));
      return;
    case "session.compaction.ended":
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "thinking",
          cwd,
          model,
          usage_hint: extractUsageHint(props),
        }),
      );
      return;
    case "session.error":
    case "session.execution.failed":
    case "session.compaction.failed":
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "error",
          cwd,
          model,
          error: safeError(props?.error || props?.message),
        }),
      );
      return;
    case "session.deleted":
      enqueue(makeEnvelope({ session_id: sessionId, event: "session_end", cwd, model }));
      return;
    case "session.tool.called": {
      const toolName = props?.tool || props?.name || null;
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "pre_tool_use",
          cwd,
          model,
          tool_name: toolName,
          tool_category: mapToolCategory(toolName),
          tool_call_id: props?.callID || props?.call_id || props?.id || null,
          tool_input_summary: safePreview(props?.args ?? props?.input),
        }),
      );
      return;
    }
    case "session.tool.success": {
      const toolName = props?.tool || props?.name || null;
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "post_tool_use",
          cwd,
          model,
          tool_name: toolName,
          tool_category: mapToolCategory(toolName),
          tool_call_id: props?.callID || props?.call_id || props?.id || null,
        }),
      );
      return;
    }
    case "session.tool.failed": {
      const toolName = props?.tool || props?.name || null;
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "post_tool_use",
          cwd,
          model,
          tool_name: toolName,
          tool_category: mapToolCategory(toolName),
          tool_call_id: props?.callID || props?.call_id || props?.id || null,
          error: safeError(props?.error || props?.message),
        }),
      );
      return;
    }
    case "permission.asked":
    case "permission.updated":
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "permission_asked",
          cwd,
          model,
          tool_name: props?.action || props?.permission || null,
          tool_call_id: props?.id || props?.requestID || null,
          tool_input_summary: safePreview(props?.message || props?.resources || props?.patterns),
        }),
      );
      return;
    case "permission.replied":
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "permission_replied",
          cwd,
          model,
          tool_call_id: props?.requestID || props?.id || null,
        }),
      );
      return;
    case "session.step.started":
    case "message.updated": {
      const info = props?.info || props;
      if (type === "message.updated" && info?.role !== "user") {
        const hint = extractUsageHint(props);
        if (hint) {
          enqueue(
            makeEnvelope({
              session_id: sessionId,
              event: "heartbeat",
              cwd,
              model,
              usage_hint: hint,
            }),
          );
        }
        return;
      }
      const msgId = info?.id || props?.messageID;
      if (msgId && seenUserMessages.has(msgId)) return;
      if (msgId) {
        if (seenUserMessages.size >= 256) {
          seenUserMessages.delete(seenUserMessages.values().next().value);
        }
        seenUserMessages.add(msgId);
      }
      const promptText =
        typeof info?.text === "string"
          ? info.text
          : typeof props?.text === "string"
            ? props.text
            : null;
      enqueue(
        makeEnvelope({
          session_id: sessionId,
          event: "prompt_submit",
          cwd,
          model,
          prompt_snippet: truncatePromptHeadTail(promptText),
        }),
      );
      return;
    }
    case "session.step.ended":
    case "session.usage.updated":
    case "message.part.updated": {
      const hint = extractUsageHint(props);
      if (hint) {
        enqueue(
          makeEnvelope({
            session_id: sessionId,
            event: "heartbeat",
            cwd,
            model,
            usage_hint: hint,
          }),
        );
      }
      return;
    }
    default:
      return;
  }
}

export default {
  id: "notchi-win",
  setup(ctx) {
    const defaultCwd = ctx?.location?.directory || ctx?.directory || null;
    const controller = new AbortController();
    let disposed = false;
    const cleanups = [];

    try {
      if (ctx?.event && typeof ctx.event.subscribe === "function") {
        const sub = ctx.event.subscribe({
          types: SUBSCRIBED_EVENTS,
          signal: controller.signal,
        });
        if (typeof sub === "function") {
          cleanups.push(sub);
        } else if (sub && typeof sub.unsubscribe === "function") {
          cleanups.push(() => sub.unsubscribe());
        } else if (sub && typeof sub[Symbol.asyncIterator] === "function") {
          (async () => {
            try {
              for await (const evt of sub) {
                if (disposed || controller.signal.aborted) break;
                try {
                  handleV2Event(evt, defaultCwd);
                } catch {
                  // Ignore malformed events.
                }
              }
            } catch {
              // Ignore aborted subscription.
            }
          })();
        }
      }
    } catch {
      // Never throw into OpenCode.
    }

    try {
      if (ctx?.tool && typeof ctx.tool.hook === "function") {
        const unsubBefore = ctx.tool.hook("execute.before", (input, output) => {
          try {
            const sessionId = input?.sessionID || input?.sessionId;
            if (!sessionId) return;
            const toolName = input?.tool || input?.name || null;
            enqueue(
              makeEnvelope({
                session_id: sessionId,
                event: "pre_tool_use",
                cwd: defaultCwd,
                tool_name: toolName,
                tool_category: mapToolCategory(toolName),
                tool_call_id: input?.callID || input?.call_id || input?.id || null,
                tool_input_summary: safePreview(output?.args ?? input?.args),
              }),
            );
          } catch {
            // Never throw into OpenCode.
          }
        });
        if (typeof unsubBefore === "function") cleanups.push(unsubBefore);

        const unsubAfter = ctx.tool.hook("execute.after", (input, output) => {
          try {
            const sessionId = input?.sessionID || input?.sessionId;
            if (!sessionId) return;
            const toolName = input?.tool || input?.name || null;
            enqueue(
              makeEnvelope({
                session_id: sessionId,
                event: "post_tool_use",
                cwd: defaultCwd,
                tool_name: toolName,
                tool_category: mapToolCategory(toolName),
                tool_call_id: input?.callID || input?.call_id || input?.id || null,
                error: safeError(output?.error ?? input?.error),
              }),
            );
          } catch {
            // Never throw into OpenCode.
          }
        });
        if (typeof unsubAfter === "function") cleanups.push(unsubAfter);
      }
    } catch {
      // Never throw into OpenCode.
    }

    try {
      if (ctx?.permission && typeof ctx.permission.hook === "function") {
        const unsubPerm = ctx.permission.hook("evaluate", (event) => {
          try {
            // Never mutate event.effect (read-only observer!).
            if (event?.effect !== "ask") return;
            const sessionId = event?.sessionID || event?.sessionId;
            if (!sessionId) return;
            enqueue(
              makeEnvelope({
                session_id: sessionId,
                event: "permission_asked",
                cwd: defaultCwd,
                tool_name: event?.action || event?.permission || null,
                tool_call_id: event?.id || event?.requestID || null,
                tool_input_summary: safePreview(event?.message || event?.resources),
              }),
            );
          } catch {
            // Never throw into OpenCode.
          }
        });
        if (typeof unsubPerm === "function") cleanups.push(unsubPerm);
      }
    } catch {
      // Never throw into OpenCode.
    }

    return () => {
      disposed = true;
      controller.abort();
      while (cleanups.length > 0) {
        const fn = cleanups.pop();
        try {
          if (typeof fn === "function") fn();
        } catch {
          // Ignore cleanup errors.
        }
      }
    };
  },
};
