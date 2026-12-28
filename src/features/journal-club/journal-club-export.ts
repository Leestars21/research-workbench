import type { Row } from "../../shared/api.ts";
import { type JournalClubMetadata } from "../../shared/deck-plan.ts";
import { journalClubDeckPlan, validateJournalClubDeck, type JournalClubDeckImages, type JournalClubDeckPage, type JournalClubDeckPlan } from "./journal-club-deck.ts";
import { candidateNumberLabel, candidatePageLabel, effectiveJournalClubReport, journalClubCoverageText, journalClubSource, reportText, type JournalClubRun } from "./journal-club-model.ts";

export type JournalClubExportPayload = {
  runId: string; workspaceId: string; identity: string; title: string; content: string; doi: string;
  metadata: JournalClubMetadata;
  plan: JournalClubDeckPlan; images?: JournalClubDeckImages;
};
export type JournalClubExportPreview = {
  identity: string; payload: JournalClubExportPayload; pages: JournalClubDeckPage[];
};
export function journalClubExportIdentity(run: JournalClubRun) {
  return JSON.stringify([run.workspaceId, run.id, run.revision, run.report, run.reviewedReport, run.steps.map(step => [step.id, step.context, step.coverage]), run.figures, run.selections, run.coverage, run.prepared?.papers || run.papers, run.title, run.request?.focus, run.deckPlan]);
}
export function journalClubExportPayload(run: JournalClubRun, title?: string): JournalClubExportPayload {
  const report = effectiveJournalClubReport(run);
  if (!run.id || !run.workspaceId || !report) throw Error("尚未保存对应工作区的组会汇报文字。");
  const content = reportText(run).trim();
  if (!content) throw Error("没有可导出的已保存汇报文字。");
  const papers: Row[] = run.prepared?.papers || run.papers || [];
  const resolvedTitle = (title || run.deckPlan?.title || report.title || run.title || run.request?.focus || "组会汇报").trim();
  const plan = journalClubDeckPlan(run, resolvedTitle);
  const references = [...new Set<string>([...(Array.isArray(report.sections) ? report.sections : []), ...plan.pages].flatMap((section: Row) => Array.isArray(section.sourceReferences) ? section.sourceReferences.filter((reference: unknown) => typeof reference === "string") : []))];
  const missing: string[] = [];
  const sources = references.map(reference => {
    const source = journalClubSource(run, reference);
    if (!source?.paperId) { missing.push(reference); return { reference, page: null, verification: "source-not-located" }; }
    const paper = papers.find(item => item.paperId === source.paperId);
    const verifiedPage = source.pageLinkable === true && Number.isInteger(source.page) && source.page > 0;
    return { paperId: source.paperId, title: source.paperTitle || source.title || paper?.title || source.paperId,
      doi: source.doi || paper?.doi || "", page: verifiedPage ? source.page : null,
      quote: typeof source.quote === "string" ? source.quote : "", reference,
      verification: verifiedPage ? source.pageVerification || source.verification || "verified-physical-page" : "physical-page-unverified" };
  });
  const selections: Row[] = (Array.isArray(run.selections) ? run.selections : []).filter((item: Row) => item.selected === true);
  const figureNotes = selections.map(selection => {
    const candidate = run.figures.find(item => item.id === selection.candidateId);
    return candidate ? `${candidate.paperTitle} · ${candidateNumberLabel(candidate)} · ${candidatePageLabel(candidate)}${selection.usageNote ? `；展示用途：${selection.usageNote}` : ""}${!candidate.assetRef ? "；图片未嵌入，需明确跳过或补充原图。" : ""}` : "已选图片未能定位，图片未嵌入。";
  });
  const description = ["本文件按组会页计划输出独立文字与原图，长来源保留在备注；缺图需明确跳过，公式保留可编辑 LaTeX 文本，未转换为 Office 公式对象。",
    `汇报任务：${run.id}；工作区：${run.workspaceId}。`,
    run.coverage ? `实际阅读覆盖：${journalClubCoverageText(run.coverage.synthesis || run.coverage)}` : "实际发送覆盖以原任务记录为准。",
    missing.length ? `以下原文引用尚未定位：${missing.join("、")}。` : "",
    ...figureNotes].filter(Boolean).join("\n");
  if (run.deckPlan && plan.baseRevision !== run.revision) throw Error("页计划保存后资料或报告已变化，请保留人工修改并重新核对保存。");
  return { runId: run.id, workspaceId: run.workspaceId, identity: journalClubExportIdentity(run), title: plan.title, content, plan,
    doi: papers.length === 1 ? papers[0].doi || "" : "", metadata: { description, sources } };
}
export function previewJournalClubExport(run: JournalClubRun, title?: string): JournalClubExportPreview {
  const payload = journalClubExportPayload(run, title);
  validateJournalClubDeck(payload.plan, run);
  return { identity: journalClubExportIdentity(run), payload, pages: payload.plan.pages };
}
export function assertJournalClubExportCurrent(preview: JournalClubExportPreview, run: JournalClubRun, workspaceId: string) {
  if (preview.identity !== preview.payload.identity) throw Error("导出预览身份已变化，请重新预览。");
  assertJournalClubExportPayloadCurrent(preview.payload, run, workspaceId);
}
export function assertJournalClubExportPayloadCurrent(payload: JournalClubExportPayload, run: JournalClubRun, workspaceId: string) {
  if (workspaceId !== payload.workspaceId || run.workspaceId !== workspaceId || run.id !== payload.runId || journalClubExportIdentity(run) !== payload.identity
    || JSON.stringify(payload.plan) !== JSON.stringify(journalClubExportPayload(run).plan))
    throw Error("汇报对象、正文或来源在预览后已变化，请重新预览；原记录保留。");
}
