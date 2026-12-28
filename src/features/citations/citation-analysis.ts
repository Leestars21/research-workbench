/**
 * Citation analysis: where one paper cites another, what the citing sentence says, and
 * how a person classified it.
 *
 * A classification exists only for a context a person verified against the PDF. A model
 * may read a real citing sentence and suggest a class with its reasons; the suggestion is
 * stored beside the context and changes nothing until a person adopts it. Without a
 * citing sentence there is nothing to classify: citation counts and titles are not used.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";
import { modelRunObservation } from "../agents/model-run-observation.ts";
import type { GenerationConfig, ModelRoute, ModelRunner } from "../../shared/contracts.ts";
import { extractJson, modelFailure } from "../research/model-output.ts";
import type { CoreCall } from "../research/types.ts";

export type Classification = "supporting" | "contrasting" | "mentioning" | "unknown";

export const classifications: Array<{ id: Classification; label: string; hint: string }> = [
  { id: "supporting", label: "支持", hint: "引用方的结果、方法或结论与被引论文一致，或明确采纳、证实它。" },
  { id: "contrasting", label: "质疑", hint: "引用方得到不同结果，或批评、指出被引论文的局限。" },
  { id: "mentioning", label: "提及", hint: "作为背景、来源或相关工作提到，没有表达支持或质疑。" },
  { id: "unknown", label: "未知", hint: "尚未判断，或仅凭这句话无法判断。" },
];
const LABELS: Record<string, string> = {
  supporting: "支持",
  contrasting: "质疑",
  mentioning: "提及",
  unknown: "未知",
  mixed: "判断不一致",
};
export function classificationLabel(id: unknown): string {
  return LABELS[String(id || "unknown")] || "未知";
}
const VERIFICATION: Record<string, string> = {
  pending: "待核验",
  verified: "已人工核验",
  rejected: "已否定",
};
export function verificationLabel(context: Row): string {
  return VERIFICATION[String(context.verification || "pending")] || "待核验";
}

/** Only a verified context with its sentence and page can carry a classification. */
export function canClassify(context: Row): boolean {
  return context.verification === "verified" && !!String(context.quote || "").trim();
}
/** A suggestion needs the actual citing sentence; nothing else is given to the model. */
export function canSuggest(context: Row): boolean {
  return String(context.quote || "").trim().length >= 20 && context.verification !== "rejected";
}

/** How the context came to be recorded. */
export function originLabel(context: Row): string {
  if (context.origin === "fulltext-candidate")
    return context.marker ? `按引用标记 ${context.marker} 在全文中定位` : "在全文中定位";
  return "人工录入";
}

/** Why an edge has the classification it has, for the overview. */
export function edgeBasis(row: Row): string {
  const contexts = Number(row.contextCount || 0);
  const classified = Number(row.classifiedContexts || 0);
  if (!contexts) return "没有引用语境：未知";
  if (!classified) return `${contexts} 条语境，尚无经人工核验的分类`;
  return `${classified} / ${contexts} 条语境已人工分类`;
}

/* --------------------------------------------------------------------------- candidates */

const CANDIDATE_STATES: Record<string, string> = {
  found: "找到了引用位置",
  "no-mentions": "参考文献列表中有被引论文，但正文中没有找到对应的引用标记",
  "target-not-in-references": "在引用论文的参考文献列表中没有找到被引论文",
  "marker-unknown": "找到了参考文献条目，但无法确定它的引用标记",
  "no-fulltext": "引用论文还没有可用的全文索引",
  "attachment-unresolved": "需要先选择引用论文的 PDF 附件",
};
export function candidateStateLabel(result: Row): string {
  return CANDIDATE_STATES[String(result.status)] || String(result.status || "");
}

/**
 * Arguments that record a located sentence as a pending context. A context needs a
 * page; when the passage has none the user supplies it after finding the sentence.
 */
export function candidateArgs(
  candidate: Row,
  pair: { sourcePaperId: string; targetPaperId: string },
  page?: number,
): { args: Row } | { problem: string } {
  const chosen = page ?? candidate.page;
  if (!Number.isInteger(chosen) || chosen < 1)
    return { problem: "这句原文没有页码。请在阅读器中找到它，填写所在页码后再保存。" };
  return {
    args: {
      ...pair,
      quote: candidate.quote,
      page: chosen,
      source: "已索引的全文",
      sourceParser: candidate.parserVersion || "fulltext-index",
      verification: "pending",
      attachmentKey: candidate.attachmentKey,
      section: candidate.section,
      passageId: candidate.passageId,
      marker: candidate.marker,
      markerStyle: candidate.markerStyle,
      origin: "fulltext-candidate",
    },
  };
}

/* --------------------------------------------------------------------------- suggestion */

export function suggestionPrompt(context: Row): string {
  return [
    "随附的片段 C1 是一篇论文（引用方）正文中引用另一篇论文（被引方）的原句。只根据这句话，判断引用方对被引论文的态度。",
    `引用方：《${context.sourceTitle || context.sourcePaperId}》`,
    `被引方：《${context.targetTitle || context.targetPaperId}》`,
    context.marker ? `被引论文在句中的引用标记是 ${context.marker}。句中其他标记指向别的文献，不要把对它们的评价算在被引论文上。` : "",
    "只输出一个 JSON 对象，不要输出其他文字：",
    '{"classification":"supporting","rationale":"…"}',
    "classification 只能是：",
    "- supporting：这句话表明引用方的结果、方法或结论与被引论文一致，或明确采纳、证实它。",
    "- contrasting：这句话表明结果不一致，或批评、指出被引论文的局限。",
    "- mentioning：只是作为背景、来源或相关工作提到，没有表达支持或质疑。",
    "- unknown：仅凭这句话无法判断。拿不准时选择 unknown，不要猜测。",
    "rationale 用一句中文说明依据，并指出原句中起决定作用的词语。不要依据被引次数、期刊或题目判断。",
  ]
    .filter(Boolean)
    .join("\n");
}

export function parseSuggestion(
  text: string,
): { classification: Classification; rationale: string } | { error: string } {
  const parsed = extractJson(text);
  if ("error" in parsed) return { error: `模型的回答无法解析：${parsed.error}` };
  const value = (parsed.value || {}) as Row;
  const classification = String(value.classification || "").trim().toLowerCase();
  if (!classifications.some((entry) => entry.id === classification))
    return { error: "模型给出的分类不在支持、质疑、提及、未知之中。" };
  const rationale = String(value.rationale || "").trim();
  if (!rationale) return { error: "模型没有说明分类依据，建议未保存。" };
  return { classification: classification as Classification, rationale: rationale.slice(0, 1000) };
}

export type SuggestionOutcome =
  | { status: "saved"; context: Row; modelRunId?: string; activity?: Row }
  | { status: "unusable"; message: string; modelRunId?: string; activity?: Row }
  | { status: "model-failed"; failure: { category: string; message: string; retryable: boolean }; modelRunId?: string; activity?: Row };

/**
 * Asks a model about one citing sentence and stores its suggestion with the context.
 * The classification of the context itself is not touched.
 */
export async function suggestClassification(
  deps: { call: CoreCall; models: ModelRunner },
  request: { context: Row; route: ModelRoute; generation?: GenerationConfig; costConfirmed?: boolean; requestId?: string },
): Promise<SuggestionOutcome> {
  const { context } = request;
  if (!canSuggest(context))
    return { status: "unusable", message: "没有可供判断的引用原文，不能生成分类建议。" };
  let result;
  try {
    result = await deps.models.run({
      origin: { module: "research", objectId: context.sourcePaperId },
      ...request.generation,
      route: request.route,
      purpose: "引用语境分类建议",
      prompt: suggestionPrompt(context),
      context: {
        items: [
          {
            reference: "C1",
            paperId: context.sourcePaperId,
            paperTitle: context.sourceTitle,
            attachmentKey: context.attachmentKey || null,
            quote: context.quote,
            page: context.page ?? null,
            pageStatus: context.pageStatus || "unverified",
            pageLinkable: context.pageLinkable === true,
            section: context.section,
          },
        ],
      },
      requestId: request.requestId,
      conversation: "fresh",
      costConfirmed: request.costConfirmed === true ? true : undefined,
      ...(request.route.kind === "provider" ? { temperature: 0 } : {}),
    });
  } catch (failure) {
    return { status: "model-failed", failure: modelFailure(failure), ...modelRunObservation(failure, request.requestId) };
  }
  const parsed = parseSuggestion(result.text);
  if ("error" in parsed) return { status: "unusable", message: parsed.error, ...modelRunObservation(result, request.requestId) };
  const saved = await deps.call("citations.context.suggest", {
    id: context.id,
    classification: parsed.classification,
    rationale: parsed.rationale,
    model: result.model,
    route: result.route,
    ...modelRunObservation(result, request.requestId),
    ...(result.generation ? { generation: result.generation } : {}),
  });
  return { status: "saved", context: saved.context, ...modelRunObservation(result, request.requestId) };
}

/** Text of a stored suggestion and where it stands. */
export function suggestionText(context: Row): { label: string; state: string; rationale: string; model: string } | undefined {
  const suggestion = context.suggestion as Row | undefined;
  if (!suggestion || typeof suggestion !== "object") return undefined;
  const states: Record<string, string> = {
    "pending-human-review": "模型建议，待人工确认",
    "adopted-by-human": "已由人工采纳",
    "not-adopted": "未采纳",
  };
  return {
    label: classificationLabel(suggestion.classification),
    state: states[String(suggestion.status)] || "模型建议，待人工确认",
    rationale: String(suggestion.rationale || ""),
    model: String(suggestion.model || ""),
  };
}
