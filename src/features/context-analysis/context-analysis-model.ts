import type { Row } from "../../shared/api.ts";
import type { GenerationConfig, ModelRequest, ModelRoute, ModelRunOrigin } from "../../shared/contracts.ts";

export type AnalysisNextAction = "generate" | "persist-existing" | "wait" | "needs-attention" | "none";
export type AnalysisStep = Row & {
  id: string; kind: "read" | "reduce" | "synthesis"; purpose: string; prompt?: string; context?: Row;
  state?: string; modelRunId?: string; resultText?: string; evidenceReceipt?: Row; coverage?: Row;
  nextAction?: AnalysisNextAction;
};
export type AnalysisPrepared = Row & {
  formatVersion: number; workspaceId: string; question: string; scope: Row;
  planFingerprint: string; sources: Row[]; steps: AnalysisStep[]; coverage: Row; canRun: boolean; issues: Row[];
};
export type AnalysisRun = Row & {
  id: string; workspaceId: string; formatVersion: number; state: string; request: Row;
  origin: ModelRunOrigin; route: ModelRoute; generation: GenerationConfig; steps: AnalysisStep[];
  coverage: Row; result?: { text: string; sourceModelRunId: string; sourceReferences: Row[]; readingSourceReferences?: Row[]; coverage: Row };
};

export function analysisPrepared(value: Row, workspaceId: string): AnalysisPrepared {
  const prepared = value.prepared || value;
  if (prepared.workspaceId !== workspaceId || prepared.formatVersion !== 1 || !prepared.planFingerprint || !prepared.question?.trim() || !prepared.scope || !Array.isArray(prepared.steps) || !Array.isArray(prepared.sources))
    throw Error("资料计划不属于当前工作区或缺少来源，本次尚未发送模型。");
  return prepared as AnalysisPrepared;
}
export function analysisRun(value: Row, workspaceId: string, id?: string): AnalysisRun {
  const run = value.run || value;
  if (!run.id || run.workspaceId !== workspaceId || run.formatVersion !== 1 || (id && run.id !== id) || !run.origin || !Array.isArray(run.steps))
    throw Error("分析记录的工作区或任务身份不一致，原记录已保留。");
  return run as AnalysisRun;
}
export function analysisRequest(claim: Row, run: AnalysisRun): ModelRequest {
  const request = claim.request;
  if (!request || typeof request.prompt !== "string" || !claim.modelRunId || claim.runId !== run.id || request.origin?.module !== run.origin.module || request.origin?.objectId !== run.id || (request.requestId && request.requestId !== claim.modelRunId) || request.generationPrepared !== true)
    throw Error("本步骤没有返回对应分析的原请求，本次尚未发送模型。");
  return { ...request, requestId: claim.modelRunId, conversation: "fresh", preparedWorkspaceId: run.workspaceId } as ModelRequest;
}
export function analysisStateLabel(state?: string) {
  return ({ prepared: "计划已保存", ready: "尚未开始", claimed: "已登记原请求", running: "正在分析", completed: "已完成", partial: "部分完成", cancelled: "已停止", failed: "未完成", "needs-attention": "需要核对原结果" } as Record<string, string>)[state || ""] || "状态待核对";
}
export function analysisCoverageText(coverage?: Row) {
  if (!coverage) return "实际发送覆盖尚未确认。";
  const count = (value: unknown) => typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;
  const planned = count(coverage.plannedGroups ?? coverage.readSteps), completed = count(coverage.completedGroups ?? coverage.completedSteps), sent = count(coverage.sentCharacters), omitted = count(coverage.omittedCharacters);
  const parts = planned === undefined ? [] : [`阅读组完成 ${completed ?? 0} / ${planned}`];
  const failed = count(coverage.failedGroups ?? coverage.failedSteps);
  if (failed) parts.push(`${failed} 组未完成`);
  parts.push(coverage.receiptKnown === true && sent !== undefined ? `实际送达 ${sent} 字符${omitted === undefined ? "，遗漏范围待确认" : `，省略 ${omitted} 字符`}` : "实际发送覆盖尚未取得完整回执");
  if (coverage.complete === false || coverage.partial === true) parts.push("覆盖不完整");
  return parts.join(" · ");
}
export function analysisCoverageSummary(coverage?: Row) {
  if (!coverage) return "实际读取范围待核验。";
  const planned = coverage.plannedGroups ?? coverage.readSteps, completed = coverage.completedGroups ?? coverage.completedSteps;
  const parts: string[] = Number.isSafeInteger(planned) && planned >= 0 ? [`阅读组完成 ${completed ?? 0} / ${planned}`] : [];
  const failed = coverage.failedGroups ?? coverage.failedSteps;
  if (Number.isSafeInteger(failed) && failed > 0) parts.push(`${failed} 组未完成`);
  parts.push(coverage.receiptKnown !== true ? "实际读取范围待核验" : coverage.complete === true && coverage.partial !== true ? "已完整提供本次资料" : "部分提供，缺口保留");
  return parts.join(" · ");
}
export function analysisItems(steps: AnalysisStep[]) {
  return steps.flatMap(step => Array.isArray(step.context?.items) ? step.context.items as Row[] : []);
}
export function analysisSource(run: AnalysisRun, reference: string) {
  return analysisItems(run.steps).find(item => item.reference === reference);
}
export function sentAnalysisReferences(step: AnalysisStep): string[] {
  const sent = step.evidenceReceipt?.readingBudget?.providedReferences;
  return Array.isArray(sent) ? sent.filter((value): value is string => typeof value === "string") : [];
}
export function unresolvedAnalysisTextReferences(text: string, references: string[]): string[] {
  const known = new Set(references);
  return [...new Set(text.match(/\bCA-[A-Za-z0-9_-]+\b/g) || [])].filter(reference => !known.has(reference));
}
export function analysisStepReferences(run: AnalysisRun, step: AnalysisStep): string[] {
  const originals = (sources: Row[]): Row[] => sources.flatMap(source => source?.sourceKind === "analysis-result"
    ? originals(Array.isArray(source.sourceReferences) ? source.sourceReferences : []) : [source]);
  const sources = step.coverage?.receiptKnown === true && Array.isArray(step.coverage.sourceReferences) ? originals(step.coverage.sourceReferences) : [];
  return [...new Set([...sentAnalysisReferences(step), ...analysisReferenceLabels(run, sources).references])];
}
export function analysisReferenceLabels(run: AnalysisRun, sourceReferences: Row[] = []) {
  const items = analysisItems(run.steps.filter(step => step.kind === "read"));
  const references: string[] = []; let unresolved = 0;
  for (const source of sourceReferences) {
    const item = source && typeof source === "object" ? items.find(item => item.sourceReference && sameAnalysisScope(item.sourceReference, source)) : undefined;
    if (item && typeof item.reference === "string") { if (!references.includes(item.reference)) references.push(item.reference); }
    else unresolved++;
  }
  return { references, unresolved };
}
export function sameAnalysisScope(left: Row, right: Row) {
  const canonical = (value: any): any => Array.isArray(value) ? value.map(canonical) : value && typeof value === "object" ? Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])])) : value;
  return JSON.stringify(canonical(left)) === JSON.stringify(canonical(right));
}
