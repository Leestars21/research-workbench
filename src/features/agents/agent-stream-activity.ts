import type { Row } from "../../shared/api.ts";
import { agentEventIdentity } from "./agent-operation.ts";
import { contextMeterRecord, executionView, type ExecutionView } from "./execution-view.ts";
import type { ContextInputMeasure } from "../../shared/context-meter.ts";

export type AgentStreamPhase = "starting" | "waiting" | "processing" | "receiving";
export type AgentExecutionEvent = {
  sequence: number;
  at: number;
  kind: "progress" | "tool" | "file" | "usage" | "approval" | "error" | "status";
  label: string;
  detail?: string;
  diagnostic?: Row;
};
export type AgentStreamActivityState = {
  startedAt: number;
  updatedAt: number;
  phase: AgentStreamPhase;
  milestones: { phase: AgentStreamPhase; at: number }[];
  summary?: string;
  summaryExcerpted?: boolean;
  /** Optional fields keep existing saved activity records readable. */
  events?: AgentExecutionEvent[];
  eventCount?: number;
  droppedEvents?: number;
  operationId?: string;
  threadId?: string;
  turnId?: string;
  adapter?: string;
  status?: string;
  finishedAt?: number;
  error?: string;
  usage?: Row;
  generation?: Row;
  observability?: string;
  /** Independent task summary survives bounded native event histories. */
  execution?: ExecutionView;
  contextMeter?: ContextInputMeasure;
};
export type AgentStreamIdentity = {
  operationId: string;
  threadId?: string;
  turnId?: string;
  adapter?: string;
};

const phases = new Set<AgentStreamPhase>(["starting", "waiting", "processing", "receiving"]);
export const AGENT_EXECUTION_EVENT_LIMIT = 120;

/** Scrub before recording: folded diagnostics must be safe to persist or export too. */
export function redactAgentExecutionText(value: string, limit = 1800): string {
  return value
    .replace(/(^|[^A-Za-z0-9])sk-[A-Za-z0-9_.*-]{8,}/gi, "$1sk-***")
    .replace(/\b(bearer|deepl-auth-key)\s+[^\s\"',;]+/gi, "$1 ***")
    .replace(/\b(client_secret|refresh_token|access_token|password|api[_-]?key|apikey|passwd|secret|token|authorization|cookie)[\"']?\s*([=:])\s*(?:\"[^\"]*\"|'[^']*'|[^\s&\"',;)#]+)/gi, "$1$2***")
    .replace(/(https?:\/\/)[^\s/@:]+:[^\s/@]+@/gi, "$1***@")
    .slice(0, limit);
}

const privateKey = /^(?:apikey|accesstoken|refreshtoken|clientsecret|authorization|cookie|password|passwd|secret|token|credentials?)$/i;
const requestBodyKey = /^(?:arguments|rawInput|input|prompt|instructions|requestBody|requestHeaders|rawAnalysis|chainOfThought|internalReasoning)$/i;
const terminalStatuses = new Set(["completed", "failed", "cancelled", "interrupted", "superseded", "partial"]);

function diagnosticValue(value: unknown, depth = 0): unknown {
  if (depth > 5) return "[嵌套内容已省略]";
  if (typeof value === "string") return redactAgentExecutionText(value);
  if (Array.isArray(value)) return value.slice(0, 20).map(entry => diagnosticValue(entry, depth + 1));
  if (value && typeof value === "object") {
    const object = value as Row;
    if (object.type === "raw_analysis") return "[内部推理内容未记录]";
    return Object.fromEntries(Object.entries(object).slice(0, 35).map(([key, entry]) => [key,
      privateKey.test(key.replace(/[_-]/g, "")) ? "***" : requestBodyKey.test(key.replace(/[_-]/g, "")) ? "[请求内容未记录]"
        : object.type === "reasoning" && key === "content" ? "[内部推理内容未记录]"
          : diagnosticValue(entry, depth + 1),
    ]));
  }
  return typeof value === "number" && !Number.isFinite(value) ? null : value;
}

/** Shared by activity recorders; callers never need to retain the unsanitized payload. */
export function redactAgentExecutionDiagnostic(value: unknown): Row | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const cleaned = diagnosticValue(value) as Row;
  const serialized = JSON.stringify(cleaned);
  return serialized.length > 4000 ? { excerpt: serialized.slice(0, 4000), truncated: true } : cleaned;
}

/** Validates the optional persisted shape without changing the identity of a live request. */
export function sanitizeAgentStreamActivity(value: unknown): AgentStreamActivityState | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Row;
  const validTime = (at: unknown): at is number => typeof at === "number" && Number.isFinite(at) && at >= 0;
  if (!validTime(row.startedAt) || !validTime(row.updatedAt) || row.updatedAt < row.startedAt || !phases.has(row.phase)) return;
  if (!Array.isArray(row.milestones)) return;
  let lastTime = row.startedAt;
  for (const entry of row.milestones) {
    if (!entry || !phases.has(entry.phase) || !validTime(entry.at) || entry.at < lastTime || entry.at > row.updatedAt) return;
    lastTime = entry.at;
  }
  const kinds = new Set(["progress", "tool", "file", "usage", "approval", "error", "status"]);
  const events: AgentExecutionEvent[] = [];
  if (row.events !== undefined && !Array.isArray(row.events)) return;
  for (const entry of (row.events || []).slice(-AGENT_EXECUTION_EVENT_LIMIT) as Row[]) {
    if (!entry || !Number.isSafeInteger(entry.sequence) || entry.sequence < 1 || !validTime(entry.at) || entry.at < row.startedAt || entry.at > row.updatedAt || !kinds.has(entry.kind) || typeof entry.label !== "string") return;
    if (entry.detail !== undefined && typeof entry.detail !== "string") return;
    if (events.length && (entry.sequence <= events.at(-1)!.sequence || entry.at < events.at(-1)!.at)) return;
    events.push({ sequence: entry.sequence, at: entry.at, kind: entry.kind, label: redactAgentExecutionText(entry.label, 300),
      ...(typeof entry.detail === "string" ? { detail: redactAgentExecutionText(entry.detail) } : {}),
      ...(entry.diagnostic ? { diagnostic: redactAgentExecutionDiagnostic(entry.diagnostic) } : {}),
    });
  }
  const result: AgentStreamActivityState = { startedAt: row.startedAt, updatedAt: row.updatedAt, phase: row.phase,
    milestones: row.milestones.slice(-8).map((entry: Row) => ({ phase: entry.phase, at: entry.at })),
  };
  if (row.events !== undefined) {
    const lastSequence = events.at(-1)?.sequence || 0;
    if (row.eventCount !== undefined && (!Number.isSafeInteger(row.eventCount) || row.eventCount < lastSequence)) return;
    const count = row.eventCount ?? lastSequence;
    result.events = events; result.eventCount = count; result.droppedEvents = Math.max(0, count - events.length);
  }
  for (const key of ["operationId", "threadId", "turnId", "adapter", "status"] as const) {
    if (row[key] !== undefined && (typeof row[key] !== "string" || row[key].length > 200 || [...row[key]].some(character => character.charCodeAt(0) < 32 || character.charCodeAt(0) === 127))) return;
    if (row[key] !== undefined) result[key] = row[key];
  }
  if (row.status !== undefined && !terminalStatuses.has(row.status) && !["generating", "running"].includes(row.status)) return;
  if (row.finishedAt !== undefined) {
    if (!validTime(row.finishedAt) || row.finishedAt < row.updatedAt) return;
    result.finishedAt = row.finishedAt;
  }
  if (typeof row.summary === "string") result.summary = redactAgentExecutionText(row.summary, Math.max(row.summary.length, 12000)).slice(-12000);
  if (typeof row.summaryExcerpted === "boolean") result.summaryExcerpted = row.summaryExcerpted;
  if (typeof row.error === "string") result.error = redactAgentExecutionText(row.error, 12000);
  if (typeof row.observability === "string") result.observability = redactAgentExecutionText(row.observability, 500);
  const usage = agentExecutionUsage(row.usage);
  if (usage) result.usage = usage;
  if (row.generation) result.generation = redactAgentExecutionDiagnostic(row.generation);
  const execution = executionView(row.execution);
  if (execution) result.execution = execution;
  const meter = contextMeterRecord(row.contextMeter);
  if (meter) result.contextMeter = meter;
  return result;
}

/** A business run may contain several actual Agent operations; each keeps its own receipt order. */
export function mergeAgentStreamActivity(
  history: AgentStreamActivityState[] | undefined,
  next: AgentStreamActivityState | undefined,
): AgentStreamActivityState[] {
  let previous = (Array.isArray(history) ? history : []).map(sanitizeAgentStreamActivity)
    .filter((entry): entry is AgentStreamActivityState => Boolean(entry));
  const incoming = sanitizeAgentStreamActivity(next);
  if (!incoming) return previous;
  if (incoming.operationId) previous = previous.filter(entry => entry.operationId || entry.finishedAt !== undefined ||
    entry.events?.length || entry.milestones.length || entry.summary?.trim());
  const index = previous.findIndex(entry => incoming.operationId
    ? entry.operationId === incoming.operationId
    : !entry.operationId && entry.startedAt === incoming.startedAt);
  if (index < 0) return [...previous, incoming];
  const current = previous[index];
  if (current.finishedAt !== undefined || terminalStatuses.has(current.status || "") || incoming.updatedAt < current.updatedAt) return previous;
  if ((current.threadId && incoming.threadId && current.threadId !== incoming.threadId) ||
    (current.turnId && incoming.turnId && current.turnId !== incoming.turnId)) return previous;
  const keepEvents = (incoming.eventCount || 0) < (current.eventCount || 0);
  const merged = sanitizeAgentStreamActivity({ ...current, ...incoming, startedAt: current.startedAt,
    ...(keepEvents ? { events: current.events, eventCount: current.eventCount, droppedEvents: current.droppedEvents } : {}),
    milestones: incoming.milestones.length ? incoming.milestones : current.milestones,
  });
  if (merged) previous[index] = merged;
  return previous;
}

/** Only explicitly named backend counters are shown; missing usage is never zero. */
export function agentExecutionUsage(value: unknown): Row | undefined {
  if (!value || typeof value !== "object") return;
  const row = value as Row;
  const result: Row = {};
  for (const [key, aliases] of Object.entries({
    promptTokens: ["promptTokens", "inputTokens", "input_tokens", "prompt_tokens"],
    completionTokens: ["completionTokens", "outputTokens", "output_tokens", "completion_tokens"],
    totalTokens: ["totalTokens", "total_tokens"],
    cachedInputTokens: ["cachedInputTokens", "cached_input_tokens"],
  })) {
    const count = aliases.map(alias => row[alias]).find(entry => typeof entry === "number" && Number.isSafeInteger(entry) && entry >= 0);
    if (count !== undefined) result[key] = count;
  }
  return Object.keys(result).length ? result : undefined;
}

function eventDiagnostic(event: Row): Row {
  const metadata = { kind: event.kind, method: event.method, eventId: event.eventId, eventSequence: event.eventSequence,
    ...agentEventIdentity(event), adapter: event.adapter };
  // Progress may carry unrelated backend diagnostic fields. Record the actual phase only.
  if (event.kind === "progress") return { ...metadata, phase: event.phase };
  const item = event.params?.item;
  if (item?.type === "reasoning" || event.kind === "reasoning" || event.kind === "reasoning/delta" || event.method === "item/reasoning/summaryTextDelta")
    return { ...metadata, itemType: "reasoning-summary", content: "[仅展示后端公开摘要]" };
  return redactAgentExecutionDiagnostic({ ...metadata, ...(event.params ? { params: event.params } : {}),
    ...(event.message ? { message: event.message } : {}), ...(event.error ? { error: event.error } : {}),
    ...(event.usage ? { usage: event.usage } : {}), ...(event.willRetry !== undefined ? { willRetry: event.willRetry } : {}),
  })!;
}

type ObservedEvent = { kind: AgentExecutionEvent["kind"]; label: string; detail?: string; usage?: Row };
function observedEvent(event: Row): ObservedEvent | undefined {
  if (event.kind === "progress" && phases.has(event.phase)) return { kind: "progress", label: agentStreamPhaseLabel(event.phase) };
  if (event.kind === "approval") return { kind: "approval", label: "操作等待审核", detail: redactAgentExecutionText(String(event.method || ""), 300) };
  if (event.kind === "approvalResolved") return { kind: "approval", label: "操作审核已处理" };
  if (event.kind === "error") return { kind: "error", label: event.willRetry === true || event.params?.willRetry === true ? "后端报告错误并准备重试" : "后端报告错误", detail: redactAgentExecutionText(String(event.message || event.error?.message || event.error || "")) };
  if (event.kind === "completed") return { kind: "status", label: "后端执行已结束", detail: typeof event.params?.turn?.status === "string" ? event.params.turn.status : undefined };
  if (event.kind === "usage") {
    const usage = agentExecutionUsage(event.usage || event.params?.usage);
    return usage ? { kind: "usage", label: "后端返回 Token 用量", usage } : undefined;
  }
  if (event.kind !== "item") return;
  if (event.method === "thread/tokenUsage/updated") {
    const usage = agentExecutionUsage(event.params?.tokenUsage?.last || event.params?.tokenUsage);
    return usage ? { kind: "usage", label: "后端返回 Token 用量", usage } : undefined;
  }
  const item = event.params?.item;
  const ended = event.method === "item/completed";
  if (["item/started", "item/completed"].includes(event.method)) {
    if (item?.type === "commandExecution") return { kind: "tool", label: ended ? "命令执行已返回" : "开始执行命令", detail: redactAgentExecutionText(String(item.command || ""), 500) };
    if (item?.type === "mcpToolCall") return { kind: "tool", label: ended ? "工具调用已返回" : "开始调用工具", detail: redactAgentExecutionText([item.server, item.tool].filter(Boolean).join(" · "), 300) };
    if (item?.type === "webSearch") return { kind: "tool", label: ended ? "检索已返回" : "开始检索", detail: redactAgentExecutionText(String(item.query || item.action?.query || ""), 500) };
    if (item?.type === "fileChange") return { kind: "file", label: ended ? "文件修改操作已返回" : "开始修改文件", detail: redactAgentExecutionText((Array.isArray(item.changes) ? item.changes : []).map((change: Row) => change?.path || "").filter(Boolean).slice(0, 10).join("；"), 600) };
    if (item?.type === "contextCompaction") return { kind: "status", label: ended ? "上下文整理已返回" : "正在整理上下文" };
  }
  if (event.method === "session/update") {
    const update = event.params?.update;
    if (["tool_call", "tool_call_update"].includes(update?.sessionUpdate)) return { kind: "tool", label: update.status === "completed" ? "工具调用已返回" : update.status === "failed" ? "工具调用报告失败" : "工具调用更新", detail: redactAgentExecutionText([update.title, update.status, ...(Array.isArray(update.locations) ? update.locations : []).map((location: Row) => location?.path || "")].filter(Boolean).join(" · "), 600) };
    if (update?.sessionUpdate === "usage_update") {
      const usage = agentExecutionUsage(update.usage || update);
      return usage ? { kind: "usage", label: "后端返回 Token 用量", usage } : undefined;
    }
  }
}

function progressOf(event: Row): { phase: AgentStreamPhase; summary?: string; append?: boolean } | undefined {
  if (event.kind === "progress" && phases.has(event.phase)) return { phase: event.phase };
  if (event.kind === "reasoning" || event.kind === "reasoning/delta") {
    const summary = typeof event.summary === "string" ? event.summary : event.summary?.text;
    return { phase: "processing", summary: typeof summary === "string" ? summary : undefined, append: event.kind === "reasoning/delta" };
  }
  if (event.kind !== "item") return;
  if (event.method === "item/reasoning/summaryTextDelta")
    return { phase: "processing", summary: typeof event.params?.delta === "string" ? event.params.delta : undefined, append: true };
  if (!["item/started", "item/completed"].includes(event.method)) return;
  const item = event.params?.item;
  if (item?.type === "reasoning") {
    const summary = Array.isArray(item.summary)
      ? item.summary.map((part: unknown) => typeof part === "string" ? part : (part as Row)?.type === "summary_text" ? (part as Row).text : "")
        .filter((part: unknown) => typeof part === "string" && part).join("\n")
      : undefined;
    return { phase: "processing", summary: summary || undefined };
  }
  if (item?.type === "agentMessage") return { phase: "receiving" };
  if (["commandExecution", "mcpToolCall", "webSearch", "fileChange"].includes(item?.type)) return { phase: "processing" };
}

export function beginAgentStreamActivity(now = Date.now()): AgentStreamActivityState {
  return { startedAt: now, updatedAt: now, phase: "starting", milestones: [], events: [], eventCount: 0, droppedEvents: 0 };
}

/** Only progress belonging to this request changes its visible activity. */
export function updateAgentStreamActivity(
  current: AgentStreamActivityState | undefined,
  event: Row,
  expected: AgentStreamIdentity,
  now = Date.now(),
): AgentStreamActivityState | undefined {
  if (current?.finishedAt !== undefined) return current;
  const progress = progressOf(event);
  const observed = observedEvent(event);
  if (!progress && !observed) return current;
  const identity = agentEventIdentity(event);
  if (!expected.operationId) return current;
  if (identity.operationId !== expected.operationId) {
    // Native App Server items may omit the UI operation; require both bound IDs.
    if (identity.operationId || expected.adapter !== "app-server" || !expected.threadId || !expected.turnId) return current;
  }
  if (expected.threadId && identity.threadId !== expected.threadId) return current;
  if (expected.turnId && identity.turnId !== expected.turnId) return current;
  if (expected.adapter && event.adapter && event.adapter !== expected.adapter) return current;
  const activity = current || beginAgentStreamActivity(now);
  const at = Math.max(now, activity.updatedAt);
  const phase = progress?.phase || activity.phase;
  const last = activity.milestones.at(-1);
  const summary = progress?.summary !== undefined
    ? progress.append ? (activity.summary || "") + progress.summary : progress.summary
    : activity.summary;
  const safeSummary = summary === undefined ? undefined : redactAgentExecutionText(summary, Math.max(summary.length, 12000));
  // Repeated phase notifications are not distinct tool operations.
  const addEvent = observed && (observed.kind !== "progress" || activity.events?.at(-1)?.label !== observed.label);
  const eventCount = (activity.eventCount || 0) + (addEvent ? 1 : 0);
  const events = addEvent ? [...(activity.events || []), { sequence: eventCount, at, kind: observed.kind, label: observed.label,
    ...(observed.detail ? { detail: observed.detail } : {}), diagnostic: eventDiagnostic(event),
  }].slice(-AGENT_EXECUTION_EVENT_LIMIT) : activity.events;
  return {
    ...activity,
    phase,
    updatedAt: at,
    operationId: expected.operationId,
    ...(expected.threadId ? { threadId: expected.threadId } : {}),
    ...(expected.turnId ? { turnId: expected.turnId } : {}),
    ...(expected.adapter ? { adapter: expected.adapter } : {}),
    ...(events ? { events, eventCount, droppedEvents: Math.max(0, eventCount - events.length) } : {}),
    ...(observed?.usage ? { usage: observed.usage } : {}),
    milestones: last?.phase === phase
      ? activity.milestones
      : [...activity.milestones, { phase, at }].slice(-8),
    ...(safeSummary !== undefined ? { summary: safeSummary.slice(-12000), summaryExcerpted: activity.summaryExcerpted || (summary?.length || 0) > 12000 } : {}),
  };
}

/** Called from an actual lifecycle receipt; it does not invent a backend execution event. */
export function finishAgentStreamActivity(
  current: AgentStreamActivityState | undefined,
  status: string,
  metadata: { error?: string; generation?: Row; usage?: Row; observability?: string } = {},
  now = Date.now(),
): AgentStreamActivityState | undefined {
  if (!current || !terminalStatuses.has(status)) return current;
  if (current.finishedAt !== undefined) return current;
  const usage = agentExecutionUsage(metadata.usage);
  return { ...current, status, finishedAt: Math.max(now, current.updatedAt),
    ...(metadata.error ? { error: redactAgentExecutionText(metadata.error) } : {}),
    ...(metadata.generation ? { generation: redactAgentExecutionDiagnostic(metadata.generation) } : {}),
    ...(usage ? { usage } : {}),
    ...(metadata.observability ? { observability: redactAgentExecutionText(metadata.observability, 500) } : {}),
  };
}

export function agentStreamPhaseLabel(phase: AgentStreamPhase): string {
  return ({
    starting: "正在准备调用",
    waiting: "等待 Agent 返回内容",
    processing: "Agent 正在处理问题",
    receiving: "正在接收回答",
  })[phase];
}

export function agentStreamDuration(startedAt: number, now: number): string {
  const seconds = Math.max(0, Math.floor((now - startedAt) / 1000));
  if (seconds < 60) return `${seconds} 秒`;
  return `${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;
}
