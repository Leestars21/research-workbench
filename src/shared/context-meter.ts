import type { BusinessToolReceipt } from "./business-contracts.ts";
import type { ContextBudgetReceipt } from "./context-budget.ts";

/** Counts observed text. The rough estimate is never a provider token measurement. */
export type TextMeasure = {
  utf8Bytes: number;
  unicodeCharacters: number;
  javascriptLength: number;
  estimatedTokens: number;
  estimateMethod: "unicode-characters/4";
};
export type ContextMeterIdentity = { workspaceId: string; runId: string; projectId?: string; paperIds?: readonly string[] };
export type ContextInputMeasure = {
  formatVersion: 1;
  initial: TextMeasure | null;
  history: TextMeasure | null;
  toolOutput: TextMeasure | null;
  currentInput: TextMeasure | null;
  rules?: TextMeasure | null;
  modelOutput?: TextMeasure | null;
  cumulativeInput?: TextMeasure | null;
  cumulativeOutput?: TextMeasure | null;
  budget?: ContextBudgetReceipt;
  reads: (TextMeasure & { successCount: number; uniqueCount: number; repeatedCount: number }) | null;
  actualTokens: { promptTokens: number | null; completionTokens: number | null; totalTokens: number | null };
};

/** Extract only the evidence JSON emitted by the actual prompt serializer. */
export function serializedMaterialText(prompt: unknown, context?: unknown): string | null {
  if (typeof prompt !== "string") return null;
  if (context === undefined || context === null) return "";
  const opening = "\n<research_evidence>\n", closing = "\n</research_evidence>\n\n用户问题：\n";
  const start = prompt.indexOf(opening);
  if (start < 0) return null;
  const end = prompt.indexOf(closing, start + opening.length);
  if (end < 0) return null;
  const text = prompt.slice(start + opening.length, end);
  try {
    const value = JSON.parse(text);
    return value && typeof value === "object" ? text : null;
  } catch { return null; }
}

/** The serializer's rule/header segment; unknown formats keep this component unknown. */
export function serializedRulesText(prompt: unknown): string | null {
  if (typeof prompt !== "string") return null;
  const material = prompt.indexOf("\n<research_evidence>\n");
  const question = prompt.indexOf("\n\n用户问题：\n");
  if (material >= 0 && (question < 0 || material < question) && prompt.includes("\n</research_evidence>\n\n用户问题：\n", material))
    return prompt.slice(0, material);
  return question >= 0 ? prompt.slice(0, question) : null;
}

export function measureText(text: string | null | undefined): TextMeasure | null {
  if (typeof text !== "string") return null;
  let unicodeCharacters = 0;
  for (const _character of text) unicodeCharacters++;
  return {
    utf8Bytes: new TextEncoder().encode(text).byteLength,
    unicodeCharacters,
    javascriptLength: text.length,
    estimatedTokens: Math.ceil(unicodeCharacters / 4),
    estimateMethod: "unicode-characters/4",
  };
}

function tokenCount(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
}

/** The caller supplies the exact serialized input; missing components remain unknown. */
export function measureContextInput(input: {
  initialText?: string | null;
  historyText?: string | null;
  toolOutputText?: string | null;
  currentInputText?: string | null;
  rulesText?: string | null;
  modelOutputText?: string | null;
  budget?: ContextBudgetReceipt;
  readReceipts?: readonly BusinessToolReceipt[];
  identity?: ContextMeterIdentity;
  usage?: { promptTokens?: number; completionTokens?: number; totalTokens?: number } | null;
}): ContextInputMeasure {
  const identity = input.identity;
  let reads: ContextInputMeasure["reads"] = null;
  if (Array.isArray(input.readReceipts) && identity?.workspaceId && identity.runId) {
    reads = { ...measureText("")!, successCount: 0, uniqueCount: 0, repeatedCount: 0 };
    const calls = new Set<string>(), passages = new Set<string>();
    for (const receipt of input.readReceipts) {
      if (receipt?.formatVersion !== 1 || receipt.state !== "completed" || !receipt.callId
        || receipt.workspaceId !== identity.workspaceId || receipt.runId !== identity.runId
        || (identity.projectId && receipt.result?.projectId !== identity.projectId)
        || !["business.project.search", "business.project.open", "business.paper.search", "business.paper.open"].includes(receipt.toolId)
        || calls.has(receipt.callId)) continue;
      const result = receipt.result;
      if (!result || !Array.isArray(result.items)) continue;
      if (identity.paperIds?.length && result.items.some((item: { paperId?: string }) =>
        typeof item?.paperId === "string" && !identity.paperIds!.includes(item.paperId))) continue;
      calls.add(receipt.callId);
      reads.successCount++;
      for (const item of result.items) {
        if (!item || typeof item.quote !== "string" || !item.quote.trim()) continue;
        if (identity.paperIds?.length && !identity.paperIds.includes(item.paperId)) continue;
        const reference = typeof item.reference === "string" ? item.reference : "";
        if (!reference) continue;
        if (passages.has(reference)) { reads.repeatedCount++; continue; }
        passages.add(reference);
        reads.uniqueCount++;
        const measured = measureText(item.quote)!;
        reads.utf8Bytes += measured.utf8Bytes;
        reads.unicodeCharacters += measured.unicodeCharacters;
        reads.javascriptLength += measured.javascriptLength;
      }
      if (Array.isArray(result.reusedReferences))
        reads.repeatedCount += result.reusedReferences.filter((reference: unknown) => typeof reference === "string" && passages.has(reference)).length;
    }
    reads.estimatedTokens = Math.ceil(reads.unicodeCharacters / 4);
  }
  return {
    formatVersion: 1,
    initial: measureText(input.initialText),
    history: measureText(input.historyText),
    toolOutput: measureText(input.toolOutputText),
    currentInput: measureText(input.currentInputText),
    ...(input.rulesText !== undefined ? { rules: measureText(input.rulesText) } : {}),
    ...(input.modelOutputText !== undefined ? { modelOutput: measureText(input.modelOutputText) } : {}),
    ...(input.budget ? { budget: structuredClone(input.budget), cumulativeInput: { ...input.budget.cumulativeInput },
      cumulativeOutput: input.budget.cumulativeOutput ? { ...input.budget.cumulativeOutput } : null } : {}),
    reads,
    actualTokens: {
      promptTokens: tokenCount(input.usage?.promptTokens),
      completionTokens: tokenCount(input.usage?.completionTokens),
      totalTokens: tokenCount(input.usage?.totalTokens),
    },
  };
}
