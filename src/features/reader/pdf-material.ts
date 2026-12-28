import type { Row } from "../../shared/api.ts";
import { createTextIndexer, type CoreCall, type TextIndexOutcome } from "./text-index.ts";
import { recordMaterialChange } from "../../shared/material-events.ts";
import type { TextDocumentLike } from "./text-extract.ts";
import { getWorkspaceIdentity } from "../../shared/api.ts";

const pending = new Map<string, Promise<TextIndexOutcome>>();

/** Prepare the current local PDF's physical-page text; MinerU is an optional enhancement. */
export async function preparePdfMaterial(call: CoreCall, namespace: string, paperId: string, attachmentKey: string): Promise<TextIndexOutcome> {
  const identity = JSON.stringify([namespace, paperId, attachmentKey]);
  const previous = pending.get(identity);
  if (previous) return previous;
  const job = (async (): Promise<TextIndexOutcome> => {
    const cancelled = () => Boolean(namespace && namespace !== getWorkspaceIdentity());
    const guardedCall: CoreCall = (op, args) => {
      if (cancelled()) return Promise.reject(Error("工作区已切换，PDF 文本准备已停止。"));
      return call(op, args);
    };
    let task: { destroy: () => Promise<void> } | undefined;
    try {
      const loaded = await guardedCall("reader.load", { paperId, attachmentKey });
      if (cancelled()) return { status: "cancelled" };
      if (loaded.textIndex?.current === true && loaded.textIndex.sha256 === loaded.sha256 &&
          Number.isInteger(loaded.textIndex.pageCount) && loaded.textIndex.pageCount > 0) {
        return { status: "current", pageCount: Number(loaded.textIndex.pageCount) || 0,
          textLayer: loaded.textIndex.textLayer === "absent" ? "absent" : "present" };
      }
      const pdfjs = await import("pdfjs-dist");
      const worker = await import("pdfjs-dist/build/pdf.worker.min.mjs?url");
      pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
      const opened = pdfjs.getDocument({ data: Uint8Array.from(atob(loaded.base64), character => character.charCodeAt(0)), disableAutoFetch: true });
      task = opened;
      const document = await opened.promise;
      const indexer = createTextIndexer(guardedCall);
      const request = { namespace, paperId: String(loaded.paperId || paperId), attachmentKey: String(loaded.attachmentKey || attachmentKey),
        sha256: String(loaded.sha256 || ""), document: document as unknown as TextDocumentLike, known: loaded.textIndex, isCancelled: cancelled,
        pause: () => new Promise<void>(resolve => setTimeout(resolve, 0)) };
      await indexer.observe(request);
      const result = await indexer.ensure(request);
      if (!cancelled()) await guardedCall("attachments.set", {paperId,attachmentKey,textExtractionError:result.status === "failed" ? result.message.slice(0,1800) : null}).catch(() => {});
      if (!cancelled() && (result.status === "indexed" || result.status === "current")) {
        recordMaterialChange({ paperId, attachmentKey, workspaceId: namespace, verified: true });
      }
      return result;
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      if (!cancelled()) await guardedCall("attachments.set", {paperId,attachmentKey,textExtractionError:message.slice(0,1800)}).catch(() => {});
      return { status: "failed", stage: "extract", message };
    } finally { await task?.destroy().catch(() => {}); }
  })();
  pending.set(identity, job);
  try { return await job; } finally { if (pending.get(identity) === job) pending.delete(identity); }
}

/** Resolve only the attachments Core already chose for this question; preserve ambiguous choices. */
export async function preparePdfSources(call: CoreCall, namespace: string, sources: Row[]): Promise<boolean> {
  let changed = false;
  const seen = new Set<string>();
  for (const source of sources) {
    if (namespace && namespace !== getWorkspaceIdentity()) throw Error("工作区已切换，PDF 文本准备已停止。");
    if (!source.paperId || !source.attachmentKey || source.level === "excluded" || source.level?.startsWith("fulltext")) continue;
    const identity = `${source.paperId}:${source.attachmentKey}`;
    if (seen.has(identity)) continue;
    seen.add(identity);
    const result = await preparePdfMaterial(call, namespace, source.paperId, source.attachmentKey);
    if (namespace && namespace !== getWorkspaceIdentity()) throw Error("工作区已切换，PDF 文本准备已停止。");
    if (result.status === "failed" || result.status === "no-text-layer") changed = true;
    if (result.status === "indexed" || result.status === "current" && result.textLayer === "present") {
      changed = true;
      await call("mineru.auto-verify", { paperId: source.paperId, attachmentKey: source.attachmentKey }).catch(() => {});
    }
  }
  return changed;
}
