import type { Row } from "../shared/api.ts";
import { redactAgentExecutionDiagnostic, redactAgentExecutionText } from "../features/agents/agent-stream-activity.ts";

export type ExecutionStage = "preparing" | "sending" | "generating" | "verifying" | "saving" | "terminal";
export type ExecutionStatus = "running" | "completed" | "partial" | "failed" | "cancelled";
export type ExecutionSummary = {
  version: 1; requestId: string; startedAt: number; updatedAt: number;
  stage: ExecutionStage; status: ExecutionStatus;
  stages: { stage: ExecutionStage; startedAt: number; finishedAt?: number; status: ExecutionStatus }[];
  preparationMs?: number; firstResponseMs?: number; totalMs?: number;
  failureStage?: ExecutionStage; error?: Row;
  save: { status: "not-started" | "saving" | "saved" | "pending" | "unavailable"; durable?: boolean; error?: string };
  selected?: Row; sent?: Row; confirmed?: Row; contextMeter?: Row;
};

export function startExecution(requestId: string, selected?: Row, now = Date.now()): ExecutionSummary {
  return { version: 1, requestId, startedAt: now, updatedAt: now, stage: "preparing", status: "running",
    stages: [{ stage: "preparing", startedAt: now, status: "running" }], save: { status: "not-started" },
    ...(selected ? { selected: redactAgentExecutionDiagnostic(selected) } : {}) };
}

/** Stage summaries survive event trimming; only stages actually reached are added. */
export function enterExecutionStage(value: ExecutionSummary, stage: ExecutionStage, now = Date.now()): ExecutionSummary {
  const at = Math.max(now, value.updatedAt);
  if (value.status !== "running" || stage === value.stage) return value;
  const stages = value.stages.map(item => item.finishedAt === undefined ? { ...item, finishedAt: at, status: "completed" as const } : item);
  stages.push({ stage, startedAt: at, status: "running" });
  return { ...value, stages, stage, updatedAt: at,
    ...(value.stage === "preparing" ? { preparationMs: at - value.startedAt } : {}),
    ...(stage === "saving" ? { save: { status: "saving" as const } } : {}) };
}

export function observeExecutionResponse(value: ExecutionSummary, activity: Row): ExecutionSummary {
  if (value.firstResponseMs !== undefined || value.status !== "running") return value;
  const visible = activity.events?.find((event: Row) => ["tool", "file"].includes(event.kind))?.at
    ?? activity.milestones?.find((milestone: Row) => milestone.phase === "receiving")?.at;
  if (typeof visible !== "number" || !Number.isFinite(visible) || visible < value.startedAt) return value;
  return { ...value, firstResponseMs: visible - value.startedAt };
}

export function finishExecution(value: ExecutionSummary, status: Exclude<ExecutionStatus, "running">, extra: {
  save?: ExecutionSummary["save"]; error?: { category: string; message: string; retryable: boolean }; now?: number;
} = {}): ExecutionSummary {
  const at = Math.max(extra.now ?? Date.now(), value.updatedAt);
  const failure = status === "failed" || status === "cancelled";
  const save = extra.save ? { ...extra.save, ...(extra.save.error ? { error: redactAgentExecutionText(extra.save.error) } : {}) } : value.save;
  return { ...value, updatedAt: at, stage: "terminal", status, totalMs: at - value.startedAt, save,
    ...(failure ? { failureStage: value.stage } : {}),
    ...(extra.error ? { error: { ...extra.error, message: redactAgentExecutionText(extra.error.message) } } : {}),
    stages: [...value.stages.map(item => item.finishedAt === undefined ? { ...item, finishedAt: at, status: failure ? status : "completed" as const } : item),
      { stage: "terminal", startedAt: at, finishedAt: at, status }] };
}
