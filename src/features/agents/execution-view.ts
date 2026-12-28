import type { Row } from "../../shared/api.ts";
import { redactAgentExecutionText } from "./agent-stream-activity.ts";
import type { ContextInputMeasure, TextMeasure } from "../../shared/context-meter.ts";
import { contextBudgetReceiptRecord, type ContextBudgetReceipt } from "../../shared/context-budget.ts";

export type ExecutionStage = "preparing" | "sending" | "generating" | "verifying" | "saving" | "terminal";
export type ExecutionStatus = "running" | "completed" | "partial" | "failed" | "cancelled" | "interrupted";
export type ContextMeasuresView = { utf8Bytes?: number; unicodeCharacters?: number; javascriptLength?: number; estimatedTokens?: number; estimateMethod?: "unicode-characters/4" };
export type ContextMeterView = {
  formatVersion: 1; initial?: ContextMeasuresView; history?: ContextMeasuresView; toolOutput?: ContextMeasuresView; currentInput?: ContextMeasuresView;
  rules?: ContextMeasuresView; modelOutput?: ContextMeasuresView; cumulativeInput?: ContextMeasuresView; cumulativeOutput?: ContextMeasuresView;
  budget?: ContextBudgetReceipt;
  reads?: { successCount?: number; uniqueCount?: number; repeatedCount?: number; measures?: ContextMeasuresView }; actualTokens?: Row;
};
export type ExecutionView = {
  version: 1; requestId: string; startedAt: number; updatedAt: number;
  stage: ExecutionStage; status: ExecutionStatus;
  stages: { stage: ExecutionStage; startedAt: number; finishedAt?: number; status: ExecutionStatus }[];
  preparationMs?: number; firstResponseMs?: number; totalMs?: number; failureStage?: ExecutionStage;
  save: { status: "not-started" | "saving" | "saved" | "pending" | "unavailable"; durable?: boolean; error?: string };
  selected?: Row; sent?: Row; confirmed?: Row;
  contextMeter?: ContextMeterView;
};
const stages = new Set<ExecutionStage>(["preparing", "sending", "generating", "verifying", "saving", "terminal"]);
const statuses = new Set<ExecutionStatus>(["running", "completed", "partial", "failed", "cancelled", "interrupted"]);
const saves = new Set(["not-started", "saving", "saved", "pending", "unavailable"]);
const validTime = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0;

function measures(value: unknown): ContextMeasuresView | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Row, result: ContextMeasuresView = {};
  for (const key of ["utf8Bytes", "unicodeCharacters", "javascriptLength", "estimatedTokens"] as const)
    if (Number.isSafeInteger(row[key]) && row[key] >= 0) result[key] = row[key];
  if (row.estimateMethod === "unicode-characters/4") result.estimateMethod = row.estimateMethod;
  return Object.keys(result).length ? result : undefined;
}

export function contextMeterView(value: unknown): ContextMeterView | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Row;
  if (row.formatVersion !== 1) return;
  const result: ContextMeterView = { formatVersion: 1 };
  for (const key of ["initial", "history", "rules", "toolOutput", "currentInput", "modelOutput", "cumulativeInput", "cumulativeOutput"] as const) { const projected = measures(row[key]); if (projected) result[key] = projected; }
  const budget = contextBudgetReceiptRecord(row.budget);
  if (budget) result.budget = { ...budget, ...(budget.reason ? { reason: redactAgentExecutionText(budget.reason, 1800) } : {}) };
  if (row.reads && typeof row.reads === "object" && !Array.isArray(row.reads)) {
    const reads: NonNullable<ContextMeterView["reads"]> = {};
    for (const key of ["successCount", "uniqueCount", "repeatedCount"] as const)
      if (Number.isSafeInteger(row.reads[key]) && row.reads[key] >= 0) reads[key] = row.reads[key];
    const projected = measures(row.reads.measures || row.reads); if (projected) reads.measures = projected;
    result.reads = reads;
  }
  if (row.actualTokens && typeof row.actualTokens === "object" && !Array.isArray(row.actualTokens)) {
    const usage: Row = {};
    for (const key of ["promptTokens", "completionTokens", "totalTokens", "cachedInputTokens"])
      if (Number.isSafeInteger(row.actualTokens[key]) && row.actualTokens[key] >= 0) usage[key] = row.actualTokens[key];
    if (Object.keys(usage).length) result.actualTokens = usage;
  }
  return result;
}

/** Preserve the finite storage contract; display projections never replace its flat reads. */
export function contextMeterRecord(value: unknown): ContextInputMeasure | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Row;
  if (row.formatVersion !== 1) return;
  const recordMeasure = (value: unknown): TextMeasure | null => {
    const measure = measures(value);
    return measure?.estimateMethod === "unicode-characters/4" &&
      ["utf8Bytes", "unicodeCharacters", "javascriptLength", "estimatedTokens"].every(key => Number.isSafeInteger((measure as Row)[key]))
      ? measure as TextMeasure : null;
  };
  const readMeasure = recordMeasure(row.reads);
  const reads = readMeasure && ["successCount", "uniqueCount", "repeatedCount"].every(key => Number.isSafeInteger(row.reads[key]) && row.reads[key] >= 0)
    ? { ...readMeasure, successCount: row.reads.successCount, uniqueCount: row.reads.uniqueCount, repeatedCount: row.reads.repeatedCount } : null;
  const token = (key: string) => Number.isSafeInteger(row.actualTokens?.[key]) && row.actualTokens[key] >= 0 ? row.actualTokens[key] : null;
  const budget = contextBudgetReceiptRecord(row.budget);
  return { formatVersion: 1, initial: recordMeasure(row.initial), history: recordMeasure(row.history),
    toolOutput: recordMeasure(row.toolOutput), currentInput: recordMeasure(row.currentInput), reads,
    ...Object.fromEntries(["rules", "modelOutput", "cumulativeInput", "cumulativeOutput"].filter(key => key in row)
      .map(key => [key, recordMeasure(row[key])])),
    ...(budget ? { budget } : {}),
    actualTokens: { promptTokens: token("promptTokens"), completionTokens: token("completionTokens"), totalTokens: token("totalTokens") } };
}

function identity(value: unknown): Row | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Row, result: Row = {};
  for (const key of ["agentKind", "agent", "adapter", "providerId", "provider", "model", "reasoningEffort"]) {
    const field = row[key] ?? row.route?.[key];
    if (typeof field === "string" && field.trim()) result[key] = redactAgentExecutionText(field, 300);
  }
  return Object.keys(result).length ? result : undefined;
}

/** A finite display projection; it never synthesizes measurements for old records. */
export function executionView(value: unknown): ExecutionView | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Row;
  if (row.version !== 1 || typeof row.requestId !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(row.requestId) ||
      !validTime(row.startedAt) || !validTime(row.updatedAt) || row.updatedAt < row.startedAt ||
      !stages.has(row.stage) || !statuses.has(row.status) || !saves.has(row.save?.status) || !Array.isArray(row.stages) || row.stages.length > 32) return;
  const timeline: ExecutionView["stages"] = [];
  for (const entry of row.stages) {
    if (!entry || !stages.has(entry.stage) || !statuses.has(entry.status) || !validTime(entry.startedAt) ||
        entry.startedAt < row.startedAt || entry.startedAt > row.updatedAt ||
        (entry.finishedAt !== undefined && (!validTime(entry.finishedAt) || entry.finishedAt < entry.startedAt || entry.finishedAt > row.updatedAt))) return;
    timeline.push({ stage: entry.stage, startedAt: entry.startedAt, status: entry.status,
      ...(entry.finishedAt !== undefined ? { finishedAt: entry.finishedAt } : {}) });
  }
  const result: ExecutionView = { version: 1, requestId: row.requestId, startedAt: row.startedAt, updatedAt: row.updatedAt,
    stage: row.stage, status: row.status, stages: timeline, save: { status: row.save.status } };
  if (typeof row.save.durable === "boolean") result.save.durable = row.save.durable;
  if (typeof row.save.error === "string") result.save.error = redactAgentExecutionText(row.save.error, 12000);
  for (const key of ["preparationMs", "firstResponseMs", "totalMs"] as const) if (validTime(row[key])) result[key] = row[key];
  if (stages.has(row.failureStage)) result.failureStage = row.failureStage;
  for (const key of ["selected", "sent", "confirmed"] as const) { const projected = identity(row[key]); if (projected) result[key] = projected; }
  const meter = contextMeterView(row.contextMeter); if (meter) result.contextMeter = meter;
  return result;
}

export const executionStageLabels: Record<ExecutionStage, string> = {
  preparing: "准备", sending: "发送", generating: "读取 / 生成", verifying: "核验", saving: "保存", terminal: "终态",
};
export const executionStatusLabels: Record<ExecutionStatus, string> = {
  running: "进行中", completed: "已完成", partial: "部分完成", failed: "失败", cancelled: "已取消", interrupted: "已中断",
};
export const executionSaveLabels: Record<ExecutionView["save"]["status"], string> = {
  "not-started": "尚未保存", saving: "正在保存", saved: "运行已保存", pending: "保存待重试", unavailable: "未取得保存回执",
};

export function executionSummary(execution: ExecutionView): string {
  if (execution.save.status === "saving") return "保存中";
  if (execution.status === "running") return `${executionStageLabels[execution.stage]}中`;
  if (execution.status === "completed") return execution.save.status === "saved" ? "任务已完成" : "执行已结束";
  return executionStatusLabels[execution.status];
}
