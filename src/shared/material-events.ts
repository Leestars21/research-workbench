import type { ContextScope } from "./contracts.ts";

export const PAPER_MATERIALS_CHANGED = "rwb:paper-materials-changed";
export type PaperMaterialsChange = { paperId: string; attachmentKey: string; verified: boolean; workspaceId?: string };
const revisions = new Map<string, number>();
let revision = 0;

/** Current availability only; already answered records keep their own immutable sources. */
export function recordMaterialChange(change: PaperMaterialsChange): void {
  revision += 1;
  revisions.set(change.paperId, revision);
  if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent(PAPER_MATERIALS_CHANGED, { detail: change }));
}

export function materialRevision(scope: ContextScope | { kind: "project" } | undefined): number {
  if (!scope || scope.kind === "selection") return 0;
  if (scope.kind === "attachment") return revisions.get(scope.paperId) || 0;
  if (scope.kind === "papers") return Math.max(0, ...scope.items.map(item => revisions.get(typeof item === "string" ? item : item.paperId) || 0));
  return revision;
}

export function materialChangeAffects(scope: ContextScope | { kind: "project" } | undefined, paperId: string): boolean {
  if (!scope || scope.kind === "selection") return false;
  if (scope.kind === "attachment") return scope.paperId === paperId;
  if (scope.kind === "papers") return scope.items.some(item => (typeof item === "string" ? item : item.paperId) === paperId);
  return true;
}

export function abstractOnlyMaterialNotice(context: { sources?: Array<{ level?: string }> } | undefined): string {
  const sources = (context?.sources || []).filter(source => source.level !== "excluded" && source.level !== "none" && source.level !== "user-selection");
  return sources.length && sources.every(source => source.level === "metadata-abstract")
    ? "当前资料尚未取得正文。发送前会准备所选 PDF 的文本层；只有正文仍不可用时才依据摘要。旧回答的引用保留。"
    : "";
}
