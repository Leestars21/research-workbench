import { measureText, type TextMeasure } from "./context-meter.ts";

export type ContextBudgetIdentity = { workspaceId: string; taskId: string; attemptId: string };
export type ContextBudgetPolicy = {
  id: "paper-reading" | "project-question";
  roundInputCharacters: number;
  taskInputCharacters: number;
  readCharacters: number;
  maxRounds: number;
  contextWindowTokens: number | null;
  outputReserveTokens: number | null;
  futureRoundReserveTokens: number | null;
};
export type ContextBudgetReceipt = {
  formatVersion: 1;
  workspaceId: string;
  taskId: string;
  attemptId: string;
  turnId: string;
  policyId: ContextBudgetPolicy["id"];
  status: "ready" | "blocked" | "cancelled";
  limits: Omit<ContextBudgetPolicy, "id">;
  roundCount: number;
  currentInput: TextMeasure;
  localInputFingerprint: string;
  cumulativeInput: TextMeasure;
  cumulativeOutput: TextMeasure | null;
  readCharacters: number | null;
  nativeThreadInputTokens: number | null;
  capacityBasis: "unavailable" | "estimated-local-input" | "reported-thread-input";
  remainingEstimatedTokens: number | null;
  reason?: string;
};
type BudgetTurn = { id: string; input: TextMeasure; fingerprint: string; output: TextMeasure | null };
/** Local task accounting. Raw prompts and source text never enter the ledger. */
export type ContextBudgetLedger = {
  identity: ContextBudgetIdentity;
  policy: ContextBudgetPolicy;
  turns: BudgetTurn[];
};

const safeCount = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= 0;
function validId(value: string): boolean {
  if (!value.length || new TextEncoder().encode(value).byteLength > 200) return false;
  for (const character of value) {
    const code = character.codePointAt(0)!;
    if (code < 32 || code >= 127 && code <= 159) return false;
  }
  return true;
}
const measuredZero = () => measureText("")!;
// A local replay check, separate from Core's cryptographic source signatures.
function localFingerprint(text: string): string {
  let left = 2166136261, right = 2246822519;
  for (let index = 0; index < text.length; index++) {
    left = Math.imul(left ^ text.charCodeAt(index), 16777619);
    right = Math.imul(right ^ text.charCodeAt(index), 3266489917);
  }
  return (left >>> 0).toString(16).padStart(8, "0") + (right >>> 0).toString(16).padStart(8, "0");
}
function sumMeasures(values: TextMeasure[]): TextMeasure {
  const result = measuredZero();
  for (const value of values) {
    result.utf8Bytes += value.utf8Bytes;
    result.unicodeCharacters += value.unicodeCharacters;
    result.javascriptLength += value.javascriptLength;
  }
  result.estimatedTokens = Math.ceil(result.unicodeCharacters / 4);
  return result;
}

/** Defaults retain the serializer's 88k bound and 12 tool calls plus the final answer.
 * The product is a local task bound, never a model window or native-thread claim. */
export function contextBudgetPolicy(input: {
  kind: ContextBudgetPolicy["id"];
  maxCharacters?: number;
  maxRounds?: number;
  contextWindowTokens?: number | null;
  outputReserveTokens?: number | null;
  futureRoundReserveTokens?: number | null;
}): ContextBudgetPolicy {
  const readCharacters = input.maxCharacters ?? 24000;
  const maxRounds = input.maxRounds ?? 13;
  if (!safeCount(readCharacters) || readCharacters < 1 || readCharacters > 200000 ||
      !safeCount(maxRounds) || maxRounds < 1 || maxRounds > 65)
    throw Error("上下文预算配置无效；请保留有效资料上限与工具轮数。");
  const roundInputCharacters = readCharacters * 2 + 40000;
  const tokenLimit = (value: number | null | undefined) => safeCount(value) ? value : null;
  return { id: input.kind, readCharacters, maxRounds, roundInputCharacters,
    taskInputCharacters: roundInputCharacters * maxRounds,
    contextWindowTokens: tokenLimit(input.contextWindowTokens),
    outputReserveTokens: tokenLimit(input.outputReserveTokens),
    futureRoundReserveTokens: tokenLimit(input.futureRoundReserveTokens) };
}

export function createContextBudgetLedger(identity: ContextBudgetIdentity, policy: ContextBudgetPolicy): ContextBudgetLedger {
  if (![identity.workspaceId, identity.taskId, identity.attemptId].every(validId))
    throw Error("上下文预算缺少工作区、任务或 attempt 身份。");
  return { identity: { ...identity }, policy: { ...policy }, turns: [] };
}

/** Preview the exact serialized request immediately before sending. No counters change. */
export function prepareContextBudgetTurn(ledger: ContextBudgetLedger, input: {
  turnId: string;
  currentInputText: string;
  readCharacters?: number | null;
  nativeThreadInputTokens?: number | null;
  cancelled?: boolean;
}): ContextBudgetReceipt {
  if (!validId(input.turnId)) throw Error("上下文预算回合身份无效。");
  const currentInput = measureText(input.currentInputText)!;
  const localInputFingerprint = localFingerprint(input.currentInputText);
  const previous = ledger.turns.find(turn => turn.id === input.turnId);
  if (previous && previous.fingerprint !== localInputFingerprint)
    throw Error("同一预算回合的发送规模已变化；请创建新的回合身份。");
  const cumulativeInput = sumMeasures([...ledger.turns.map(turn => turn.input), ...(previous ? [] : [currentInput])]);
  const outputs = ledger.turns.flatMap(turn => turn.output ? [turn.output] : []);
  const policy = ledger.policy, { id: policyId, ...limits } = policy;
  const readCharacters = safeCount(input.readCharacters) ? input.readCharacters : null;
  const nativeThreadInputTokens = safeCount(input.nativeThreadInputTokens) ? input.nativeThreadInputTokens : null;
  const roundCount = ledger.turns.length + (previous ? 0 : 1);
  let reason: string | undefined;
  if (currentInput.unicodeCharacters > policy.roundInputCharacters)
    reason = `当前轮完整输入为 ${currentInput.unicodeCharacters} 个 Unicode 字符，超过 ${policy.roundInputCharacters} 的本地发送上限。请缩小读取片段、分页或减少重复回执；问题和关键来源未被截断。`;
  else if (cumulativeInput.unicodeCharacters > policy.taskInputCharacters)
    reason = `本任务累计发送将达到 ${cumulativeInput.unicodeCharacters} 个 Unicode 字符，超过 ${policy.taskInputCharacters} 的本地任务上限。请使用有界摘要的新线程续接，或新建任务并选择必要资料。`;
  else if (roundCount > policy.maxRounds)
    reason = `本任务将进入第 ${roundCount} 个发送回合，超过 ${policy.maxRounds} 回合上限。请缩小问题或使用新线程续接。`;
  else if (readCharacters !== null && readCharacters > policy.readCharacters)
    reason = `本任务成功读取正文为 ${readCharacters} 个 Unicode 字符，超过 ${policy.readCharacters} 的资料上限。请选择更小范围或调整本次资料预算。`;
  let capacityBasis: ContextBudgetReceipt["capacityBasis"] = "unavailable";
  let remainingEstimatedTokens: number | null = null;
  if (policy.contextWindowTokens !== null && policy.outputReserveTokens !== null && policy.futureRoundReserveTokens !== null) {
    capacityBasis = nativeThreadInputTokens === null ? "estimated-local-input" : "reported-thread-input";
    const inputTokens = (nativeThreadInputTokens ?? 0) + currentInput.estimatedTokens;
    remainingEstimatedTokens = policy.contextWindowTokens - inputTokens - policy.outputReserveTokens - policy.futureRoundReserveTokens;
    if (!reason && remainingEstimatedTokens < 0)
      reason = `本地估算的新输入及已确认线程用量无法保留 ${policy.outputReserveTokens} 个输出 Token 和 ${policy.futureRoundReserveTokens} 个后续工具回合 Token。请缩小读取片段或选择新线程续接；估算不代表提供方实际计费。`;
  }
  return { formatVersion: 1, ...ledger.identity, turnId: input.turnId, policyId, limits,
    status: input.cancelled ? "cancelled" : reason ? "blocked" : "ready", roundCount,
    currentInput, localInputFingerprint, cumulativeInput,
    cumulativeOutput: outputs.length === ledger.turns.length && outputs.length ? sumMeasures(outputs) : null,
    readCharacters, nativeThreadInputTokens, capacityBasis, remainingEstimatedTokens,
    ...(input.cancelled ? { reason: "任务已取消，未发送下一回合。" } : reason ? { reason } : {}) };
}

export function assertContextBudgetReady(receipt: ContextBudgetReceipt): void {
  if (receipt.status !== "ready") throw Error(receipt.reason || "上下文预算未允许发送。");
}

/** Commit once after a request actually starts. A failed preparation never consumes input. */
export function commitContextBudgetTurn(ledger: ContextBudgetLedger, receipt: ContextBudgetReceipt, input: {
  sent: boolean;
  modelOutputText?: string | null;
}): void {
  if (receipt.workspaceId !== ledger.identity.workspaceId || receipt.taskId !== ledger.identity.taskId ||
      receipt.attemptId !== ledger.identity.attemptId || receipt.policyId !== ledger.policy.id)
    throw Error("上下文预算回执不属于当前任务与 attempt。");
  if (!input.sent) return;
  assertContextBudgetReady(receipt);
  const existing = ledger.turns.find(turn => turn.id === receipt.turnId);
  if (existing) {
    if (input.modelOutputText !== undefined) existing.output = measureText(input.modelOutputText);
    return;
  }
  if (ledger.turns.length >= ledger.policy.maxRounds) throw Error("上下文预算回合已过期，请重新核对发送规模。");
  ledger.turns.push({ id: receipt.turnId, input: { ...receipt.currentInput }, fingerprint: receipt.localInputFingerprint,
    output: measureText(input.modelOutputText) });
}

/** After output arrives, keep the same observed input and add only returned output text. */
export function completedContextBudgetReceipt(ledger: ContextBudgetLedger, receipt: ContextBudgetReceipt): ContextBudgetReceipt {
  const outputs = ledger.turns.flatMap(turn => turn.output ? [turn.output] : []);
  return { ...receipt, cumulativeInput: sumMeasures(ledger.turns.map(turn => turn.input)),
    cumulativeOutput: outputs.length === ledger.turns.length && outputs.length ? sumMeasures(outputs) : null, roundCount: ledger.turns.length };
}

/** Read the finite receipt from retained history without supplying absent values. */
export function contextBudgetReceiptRecord(value: unknown): ContextBudgetReceipt | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const row = value as Record<string, unknown>;
  if (row.formatVersion !== 1 || !["paper-reading", "project-question"].includes(String(row.policyId)) ||
      !["ready", "blocked", "cancelled"].includes(String(row.status)) ||
      !["unavailable", "estimated-local-input", "reported-thread-input"].includes(String(row.capacityBasis)) ||
      !["workspaceId", "taskId", "attemptId", "turnId"].every(key => typeof row[key] === "string" && validId(row[key])) ||
      !safeCount(row.roundCount) || row.roundCount > 66 || typeof row.localInputFingerprint !== "string" ||
      !/^[0-9a-f]{16}$/.test(row.localInputFingerprint)) return;
  const limits = row.limits as Record<string, unknown> | undefined;
  if (!limits || typeof limits !== "object" || Array.isArray(limits) ||
      !["roundInputCharacters", "taskInputCharacters", "readCharacters", "maxRounds"].every(key => safeCount(limits[key]) && limits[key] > 0) ||
      (limits.maxRounds as number) > 65 ||
      !["contextWindowTokens", "outputReserveTokens", "futureRoundReserveTokens"].every(key => limits[key] === null || safeCount(limits[key]))) return;
  const textMeasure = (value: unknown): value is TextMeasure => {
    if (!value || typeof value !== "object" || Array.isArray(value)) return false;
    const measure = value as Record<string, unknown>;
    return measure.estimateMethod === "unicode-characters/4" &&
      ["utf8Bytes", "unicodeCharacters", "javascriptLength", "estimatedTokens"].every(key => safeCount(measure[key]));
  };
  if (!textMeasure(row.currentInput) || !textMeasure(row.cumulativeInput) ||
      row.cumulativeOutput !== null && !textMeasure(row.cumulativeOutput) ||
      !["readCharacters", "nativeThreadInputTokens"].every(key => row[key] === null || safeCount(row[key])) ||
      row.remainingEstimatedTokens !== null && !Number.isSafeInteger(row.remainingEstimatedTokens) ||
      row.reason !== undefined && (typeof row.reason !== "string" || row.reason.length > 1800)) return;
  const copyMeasure = (measure: TextMeasure): TextMeasure => ({ utf8Bytes: measure.utf8Bytes,
    unicodeCharacters: measure.unicodeCharacters, javascriptLength: measure.javascriptLength,
    estimatedTokens: measure.estimatedTokens, estimateMethod: "unicode-characters/4" });
  return { formatVersion: 1, workspaceId: row.workspaceId as string, taskId: row.taskId as string,
    attemptId: row.attemptId as string, turnId: row.turnId as string,
    policyId: row.policyId as ContextBudgetReceipt["policyId"], status: row.status as ContextBudgetReceipt["status"],
    limits: { roundInputCharacters: limits.roundInputCharacters as number, taskInputCharacters: limits.taskInputCharacters as number,
      readCharacters: limits.readCharacters as number, maxRounds: limits.maxRounds as number,
      contextWindowTokens: limits.contextWindowTokens as number | null, outputReserveTokens: limits.outputReserveTokens as number | null,
      futureRoundReserveTokens: limits.futureRoundReserveTokens as number | null },
    roundCount: row.roundCount as number, currentInput: copyMeasure(row.currentInput),
    localInputFingerprint: row.localInputFingerprint, cumulativeInput: copyMeasure(row.cumulativeInput),
    cumulativeOutput: row.cumulativeOutput === null ? null : copyMeasure(row.cumulativeOutput),
    readCharacters: row.readCharacters as number | null, nativeThreadInputTokens: row.nativeThreadInputTokens as number | null,
    capacityBasis: row.capacityBasis as ContextBudgetReceipt["capacityBasis"], remainingEstimatedTokens: row.remainingEstimatedTokens as number | null,
    ...(typeof row.reason === "string" ? { reason: row.reason } : {}) };
}
