import type { Row } from "../../shared/api.ts";
import type { GenerationConfig, ModelRoute, ModelRequest, SourceSnapshot } from "../../shared/contracts.ts";

export const journalClubSections = [
  ["background", "研究背景"], ["problem", "研究问题"], ["objective", "研究目标"],
  ["theory", "理论模型"], ["methods", "实验与研究方法"], ["results", "关键结果"],
  ["novelty", "创新点"], ["limitations", "局限性"], ["future", "后续研究计划"],
] as const;
export type JournalClubSectionId = typeof journalClubSections[number][0];
export type JournalClubNextAction = "generate" | "persist-existing" | "wait" | "needs-attention" | "none";
export type JournalClubStep = Row & {
  id: string; kind: "read" | "synthesis"; state?: string; paperId?: string;
  sectionIds?: string[]; prompt?: string; context?: Row; coverage?: Row;
  modelRunId?: string; nextAction?: JournalClubNextAction;
};
export type JournalClubCandidate = Row & {
  id: string; paperId: string; attachmentKey: string; paperTitle: string;
  kind: "figure" | "table"; figureNumber: string | null; caption: string;
  sourceOrdinal: number; sourceBlockId: string; sourceFingerprint: string;
  sourceSha256: string | null; parserPage: number | null; page: number | null;
  pageVerification: string; imageVerification: string;
  originKind: "mineru" | "user-pdf-crop"; availability: "available" | "metadata-only";
  assetRef: { id: string; runId: string; mime: string; sha256: string; bytes: number; width: number; height: number } | null;
  sectionIds?: string[];
};
export type JournalClubPrepared = Row & {
  formatVersion: number; workspaceId: string; fingerprint: string; requestFingerprint: string;
  skill: Row; request: Row; papers: Row[]; steps: JournalClubStep[];
  figures: JournalClubCandidate[]; issues: Row[]; canRun: boolean;
};
export type JournalClubRun = Row & {
  id: string; workspaceId: string; state: string; steps: JournalClubStep[];
  figures: JournalClubCandidate[]; route: ModelRoute; generation: GenerationConfig;
  prepared?: JournalClubPrepared; report?: Row; nextAction?: JournalClubNextAction;
};
export type JournalClubAsset = { mime: string; base64: string; sha256: string; bytes: number; width: number; height: number };
export type PdfCropPacket = {
  paperId: string; attachmentKey: string; sourceSha256: string; sourceSnapshot: SourceSnapshot;
  page: number; pageCount: number; pageBox: number[]; rotation: number; pdfRect: number[];
  renderScale: number; pngBase64: string; confirmed: true; caption?: string; usageNote?: string;
  linkedCandidateId?: string;
};

export function preparedJournalClub(value: Row, workspaceId: string): JournalClubPrepared {
  const prepared = value.prepared || value;
  if (prepared.workspaceId !== workspaceId || !prepared.fingerprint || !Array.isArray(prepared.steps) || !Array.isArray(prepared.papers))
    throw Error("汇报资料回执不属于当前工作区或缺少阅读计划。");
  return prepared as JournalClubPrepared;
}
export function savedJournalClub(value: Row, workspaceId: string, id?: string): JournalClubRun {
  const run = value.run || value;
  if (!run.id || run.workspaceId !== workspaceId || (id && run.id !== id) || !Array.isArray(run.steps))
    throw Error("汇报记录的工作区或任务身份不一致，原记录已保留。");
  return run as JournalClubRun;
}
export function journalClubHistoryPlan(run: JournalClubRun): JournalClubPrepared | undefined {
  if (run.prepared) return { ...run.prepared, canRun: false };
  if (!Array.isArray(run.papers) || !run.preparedFingerprint || !run.skill || !run.request) return;
  return { formatVersion: run.formatVersion, workspaceId: run.workspaceId, fingerprint: run.preparedFingerprint, requestFingerprint: run.requestFingerprint, skill: run.skill, request: run.request, papers: run.papers, steps: run.steps, figures: run.figures, issues: run.issues || [], canRun: false };
}
export function journalClubStateLabel(state?: string) {
  return ({ prepared: "资料已准备", ready: "尚未开始", claimed: "已登记本步骤", running: "正在执行", active: "正在执行", interrupted: "执行已中断，结果待核对", completed: "步骤已完成", partial: "部分完成", cancelled: "已停止", failed: "未完成", "needs-attention": "需要确认上次结果" } as Record<string, string>)[state || ""] || "状态待核对";
}
export function journalClubRecoveryAction(step: JournalClubStep, run: JournalClubRun): string {
  if (step.state === "completed") return "已保存本步骤结果，继续时复用。";
  if (step.active === true || step.nextAction === "wait") return "原模型尝试仍在执行，等待结果后核对。";
  if (step.active === null && step.modelRunId) return "执行归属尚未确认，保留原结果；请先核对活动状态。";
  if (step.nextAction === "persist-existing") return "已有模型结果，优先重试保存和步骤登记。";
  if (step.state === "failed") return "明确重试会创建新模型尝试，已完成步骤和原错误保留。";
  if (["claimed", "needs-attention"].includes(step.state || "")) return "先核对原结果；结果无法恢复时，可明确重新运行新尝试。";
  if (step.state === "cancelled" || run.state === "cancelled") return "后续执行已停止，明确恢复此步骤后才会继续。";
  return "继续未完成步骤时，沿用本任务已确认的模型和资料配置。";
}
export function candidatePageLabel(candidate: JournalClubCandidate) {
  return Number.isInteger(candidate.page) && Number(candidate.page) > 0
    ? `PDF 物理第 ${candidate.page} 页${candidate.pageVerification === "user-confirmed-physical-page" ? " · 用户确认" : ""}`
    : "PDF 物理页未核验";
}
export function candidateNumberLabel(candidate: JournalClubCandidate) {
  return candidate.figureNumber || (candidate.kind === "table" ? "原文表号未核验" : "原文图号未核验");
}
export function reportText(run: JournalClubRun) {
  const report = effectiveJournalClubReport(run);
  if (typeof report?.text === "string") return report.text;
  return (Array.isArray(report?.sections) ? report.sections : []).map((section: Row) => `## ${section.title}\n\n${section.text || ""}`).join("\n\n");
}
export function effectiveJournalClubReport(run: Row): Row | undefined { return run.reviewedReport || run.report; }
export function journalClubRequest(claim: Row, run: JournalClubRun): ModelRequest {
  const request = claim.request;
  if (!request || typeof request.prompt !== "string" || !claim.modelRunId || claim.runId !== run.id || request.origin?.module !== "journal-club" || request.origin?.objectId !== run.id || (request.requestId && request.requestId !== claim.modelRunId) || request.generationPrepared !== true)
    throw Error("本步骤没有返回对应汇报的原请求；尚未发送模型。");
  return { ...request, requestId: claim.modelRunId, conversation: "fresh", preparedWorkspaceId: run.workspaceId } as ModelRequest;
}
export function journalClubCoverageText(coverage?: Row) {
  if (!coverage) return "实际发送覆盖尚未确认。";
  const count = (value: unknown) => typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;
  const planned = count(coverage.plannedGroups), completed = count(coverage.completedGroups), failed = count(coverage.failedGroups);
  const sent = count(coverage.sentCharacters), omitted = count(coverage.omittedCharacters);
  const parts = planned !== undefined ? [`阅读组完成 ${completed ?? 0} / ${planned}`] : [];
  if (failed) parts.push(`${failed} 组未完成`);
  parts.push(coverage.receiptKnown === true && sent !== undefined ? `实际送达 ${sent} 字符${omitted !== undefined ? `，省略 ${omitted} 字符` : "，省略范围尚未确认"}` : "实际发送覆盖尚未取得完整回执");
  if (coverage.complete === false) parts.push("覆盖不完整");
  return parts.join(" · ");
}
export function journalClubSource(run: JournalClubRun, reference: string): Row | undefined {
  return run.steps.flatMap(step => Array.isArray(step.context?.items) ? step.context.items : []).find((item: Row) => item.reference === reference);
}
