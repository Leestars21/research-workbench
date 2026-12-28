import type { Row } from "../../shared/api.ts";
import type { BusinessToolReceipt } from "../../shared/business-contracts.ts";
import type { ContextItem, ContextSource } from "../../shared/contracts.ts";
import { contextSnapshots } from "../../shared/source-version.ts";
import type { ContextRecord } from "../agents/agent-context.ts";

const readTools = new Set(["business.project.search", "business.project.open"]);
const paperReadTools = new Set(["business.paper.search", "business.paper.open"]);
const sourceKinds = new Set(["project-metadata", "paper", "note", "discussion", "user-file"]);

/** A display-only projection of actual reads; the signed initial catalogue stays unchanged. */
export function projectReadEvidenceRecord(record: ContextRecord): ContextRecord;
export function projectReadEvidenceRecord(record: ContextRecord | undefined): ContextRecord | undefined;
export function projectReadEvidenceRecord(record: ContextRecord | undefined): ContextRecord | undefined {
  const paperReading = record?.context?.bundleKind === "paper-reading";
  if ((!paperReading && record?.context?.bundleKind !== "project") || record?.context?.readingMode !== "progressive") return record;
  const envelope = record as ContextRecord & { workspaceId?: string; projectReadTrace?: BusinessToolReceipt[] };
  const projectId = record.context.projectId;
  const items = new Map<string, Row>();
  const sources = new Map<string, Row>();
  const conflicts = new Set<string>();
  const validIdentity = typeof envelope.workspaceId === "string" && Boolean(envelope.workspaceId)
    && typeof record.modelRunId === "string" && Boolean(record.modelRunId)
    && (paperReading || typeof projectId === "string" && Boolean(projectId));
  const trace = paperReading ? envelope.paperReadTrace : envelope.projectReadTrace;
  for (const receipt of validIdentity && Array.isArray(trace) ? trace : []) {
    if (receipt.formatVersion !== 1 || receipt.state !== "completed" || !(paperReading ? paperReadTools : readTools).has(receipt.toolId)
      || receipt.workspaceId !== envelope.workspaceId || receipt.runId !== record.modelRunId
      || (!paperReading && receipt.result?.projectId !== projectId)
      || (paperReading && receipt.result?.readingFingerprint !== record.context.snapshot?.bundleFingerprint)) continue;
    const result = receipt.result;
    if (!result || !Array.isArray(result.items) || !Array.isArray(result.sources)) continue;
    const readSources = new Map<string, Row>(result.sources.filter((source: Row) => source
      && typeof source.sourceKey === "string" && source.sourceKey && sourceKinds.has(source.sourceKind)
      && (!source.projectId || source.projectId === projectId)).map((source: Row) => [source.sourceKey, source]));
    for (const item of result.items as Row[]) {
      if (!item || !/^P\d{1,4}$/.test(String(item.reference || "")) || typeof item.quote !== "string" || !item.quote.trim()
        || (!sourceKinds.has(item.sourceKind)) || (item.projectId && item.projectId !== projectId)) continue;
      const source = readSources.get(item.sourceKey);
      if (!source || source.sourceKind !== item.sourceKind || conflicts.has(item.reference)) continue;
      if (paperReading && !(record.context.readingSelection?.items || []).some((selected: Row) =>
        selected.paperId === item.paperId && selected.attachmentKey === item.attachmentKey)) continue;
      const previous = items.get(item.reference);
      if (previous && JSON.stringify(previous) !== JSON.stringify(item)) {
        items.delete(item.reference);
        conflicts.add(item.reference);
        continue;
      }
      if (!previous) items.set(item.reference, structuredClone(item));
      if (!sources.has(item.sourceKey)) sources.set(item.sourceKey, structuredClone(source));
    }
  }
  const readItems = [...items.values()];
  const readSources: Row[] = [...sources.values()].filter(source => readItems.some(item => item.sourceKey === source.sourceKey))
    .map((source): Row => {
      const passages = readItems.filter(item => item.sourceKey === source.sourceKey);
      return { ...source, included: passages.length, includedCharacters: passages.reduce((sum, item) => sum + item.quote.length, 0) };
    });
  const snapshots = contextSnapshots({ items: readItems, sources: readSources });
  const characters = readItems.reduce((sum, item) => sum + item.quote.length, 0);
  return {
    ...record,
    sourceSnapshots: snapshots,
    context: {
      ...record.context,
      items: readItems as ContextItem[],
      sources: readSources as ContextSource[],
      sourceSnapshots: snapshots,
      characters,
      coverage: { ...record.context.coverage, sources: readSources.length, passages: readItems.length },
      omitted: record.context.omitted || [],
      partialCoverage: true,
      stats: { ...record.context.stats, complete: false },
      notice: readItems.length
        ? `初始请求仅提供${paperReading ? "论文" : "项目"}目录；Agent 随后按需读取 ${readItems.length} 段资料，以下只列实际读取的来源。`
        : `初始请求仅提供${paperReading ? "论文" : "项目"}目录，尚未取得本任务的资料正文；目录条目不能作为已读依据。`,
    },
  };
}
