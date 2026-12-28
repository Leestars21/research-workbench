// Hands the text layer of an opened PDF to Core, once per file content. Core is asked
// whether it already has the text of this exact file before any page is read, so opening
// the same attachment again costs nothing. `call` is injected: tests run without a desktop.
import { extractPageTexts, type TextDocumentLike } from "./text-extract.ts";

type Row = Record<string, any>;
export type CoreCall = (op: string, args?: Row) => Promise<any>;

export type TextIndexProgress =
  | { stage: "checking" }
  | { stage: "extracting"; done: number; total: number }
  | { stage: "saving" };

/** What is known about the stored text of a file without reading it again. */
type Coverage = {
  textLayer: "present" | "absent" | "unknown";
  /** Pages whose text is stored, when fewer than the document has. */
  partialPages?: number;
};
export type TextIndexOutcome =
  /** The text of this file is already stored; nothing was read. */
  | ({ status: "current"; pageCount: number } & Coverage)
  | {
      status: "indexed";
      chunks: number;
      pages: number;
      pageCount: number;
      emptyPages: number;
      /** Extraction stopped at a size limit: only the first `pages` pages are indexed. */
      truncated: boolean;
    }
  /** No page has text: probably a scan. Recorded, so it is not tried again. */
  | { status: "no-text-layer"; pageCount: number }
  /** The document was closed or replaced before the text was stored. */
  | { status: "cancelled" }
  | { status: "failed"; stage: "extract" | "save"; message: string };

export type TextIndexRequest = {
  /** Workspace the reader runs in; the same paper id may exist in another one. */
  namespace: string;
  paperId: string;
  attachmentKey: string;
  /** Content hash reported by `reader.load` for the bytes that are displayed. */
  sha256: string;
  document: TextDocumentLike;
  /** `textIndex` of this attachment, when the caller already got it from Core. */
  known?: Row | null;
  isCancelled: () => boolean;
  onProgress?: (progress: TextIndexProgress) => void;
  /** Runs between pages; see `extractPageTexts`. */
  pause?: (page: number) => Promise<void> | void;
};

function message(error: unknown) {
  return typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : String(error ?? "");
}

export function createTextIndexer(call: CoreCall) {
  /** File contents dealt with in this session, by workspace, paper and attachment. */
  const handled = new Map<string, { sha256: string } & Coverage>();
  const observed = new Map<string, string>();
  const identity = (request: {
    namespace: string;
    paperId: string;
    attachmentKey: string;
  }) => [request.namespace, request.paperId, request.attachmentKey].join("\n");

  /** Tells Core the page count only the reader knows. Never fails the caller. */
  async function observe(request: TextIndexRequest): Promise<string> {
    const key = identity(request);
    if (observed.get(key) === request.sha256) return "";
    try {
      await call("attachments.observe", {
        paperId: request.paperId,
        attachmentKey: request.attachmentKey,
        pageCount: request.document.numPages,
      });
      observed.set(key, request.sha256);
      return "";
    } catch (error) {
      return message(error);
    }
  }

  async function ensure(request: TextIndexRequest): Promise<TextIndexOutcome> {
    const { paperId, attachmentKey, sha256, isCancelled } = request;
    const key = identity(request);
    const pageCount = request.document.numPages;
    if (!/^[0-9a-f]{64}$/i.test(sha256))
      return {
        status: "failed",
        stage: "save",
        message: "没有取得文件指纹，未建立文本索引。",
      };
    const remember = (coverage: Coverage) =>
      handled.set(key, { sha256, ...coverage });
    const before = handled.get(key);
    if (before?.sha256 === sha256)
      return {
        status: "current",
        pageCount,
        textLayer: before.textLayer,
        partialPages: before.partialPages,
      };
    request.onProgress?.({ stage: "checking" });
    let state = request.known;
    if (!state) {
      try {
        const detail = await call("paper.detail", { paperId, refresh: false });
        const attachments: Row[] = Array.isArray(detail?.attachments)
          ? detail.attachments
          : [];
        state = attachments.find((item) => item?.key === attachmentKey)
          ?.textIndex as Row | undefined;
      } catch {
        // Not being able to ask is no reason to skip: storing the text again is harmless.
        state = undefined;
      }
    }
    if (isCancelled()) return { status: "cancelled" };
    if (
      state?.current === true &&
      (!state.sha256 ||
        String(state.sha256).toLowerCase() === sha256.toLowerCase())
    ) {
      const stored = Number(state.pages);
      const coverage: Coverage = {
        textLayer:
          state.textLayer === "absent"
            ? "absent"
            : state.textLayer === "present" || state.indexed === true
              ? "present"
              : "unknown",
        partialPages:
          Number.isInteger(stored) && stored > 0 && stored < pageCount
            ? stored
            : undefined,
      };
      remember(coverage);
      return { status: "current", pageCount, ...coverage };
    }
    let extraction;
    try {
      extraction = await extractPageTexts(request.document, {
        isCancelled,
        pause: request.pause,
        onProgress: (done, total) =>
          request.onProgress?.({ stage: "extracting", done, total }),
      });
    } catch (error) {
      if (isCancelled()) return { status: "cancelled" };
      return { status: "failed", stage: "extract", message: message(error) };
    }
    if (extraction.cancelled || isCancelled()) return { status: "cancelled" };
    if (!extraction.pages.length)
      return {
        status: "failed",
        stage: "extract",
        message: "PDF 没有可读取的页面。",
      };
    request.onProgress?.({ stage: "saving" });
    try {
      const result: Row =
        (await call("fulltext.index.pages", {
          paperId,
          attachmentKey,
          sha256,
          pageCount: extraction.pageCount,
          pages: extraction.pages,
        })) || {};
      // What Core stored belongs to this file whatever the reader shows by now.
      const partialPages = extraction.truncated
        ? extraction.pages.length
        : undefined;
      if (result.status === "no-text-layer") {
        remember({ textLayer: "absent", partialPages });
        return { status: "no-text-layer", pageCount: extraction.pageCount };
      }
      remember({ textLayer: "present", partialPages });
      return {
        status: "indexed",
        chunks: Number(result.chunks) || 0,
        pages: extraction.pages.length,
        pageCount: extraction.pageCount,
        emptyPages: extraction.emptyPages,
        truncated: extraction.truncated,
      };
    } catch (error) {
      return { status: "failed", stage: "save", message: message(error) };
    }
  }

  return {
    observe,
    ensure,
    /** Forgets what was handled for an attachment, so that a retry reads it again. */
    forget(request: {
      namespace: string;
      paperId: string;
      attachmentKey: string;
    }) {
      handled.delete(identity(request));
    },
  };
}
export type TextIndexer = ReturnType<typeof createTextIndexer>;

const NO_TEXT_LAYER =
  "此 PDF 没有可提取的文本层（可能是扫描件），正文检索需要 MinerU 等解析结果。";
function partialLabel(pages: number, pageCount: number, tail: string) {
  return {
    label: `已索引前 ${pages} 页`,
    detail: `文件共 ${pageCount} 页，超出单次提取上限；只有前 ${pages} 页的文本层进入索引${tail}`,
    tone: "warn" as const,
  };
}

/** Short label and explanation of an outcome for the reader's toolbar. */
export function textIndexLabel(outcome: TextIndexOutcome): {
  label: string;
  detail: string;
  tone: "ok" | "warn" | "muted";
} {
  switch (outcome.status) {
    case "current":
      if (outcome.textLayer === "absent")
        return { label: "无文本层", detail: NO_TEXT_LAYER, tone: "warn" };
      if (outcome.partialPages)
        return partialLabel(outcome.partialPages, outcome.pageCount, "。");
      return {
        label: "文本已索引",
        detail: "此文件的文本层此前已建立索引，未重复提取。",
        tone: "ok",
      };
    case "indexed":
      if (outcome.truncated)
        return partialLabel(
          outcome.pages,
          outcome.pageCount,
          `（${outcome.chunks} 段）。`,
        );
      return {
        label: "文本已索引",
        detail:
          `已提取 ${outcome.pages} 页文本层并建立索引（${outcome.chunks} 段）` +
          (outcome.emptyPages
            ? `，其中 ${outcome.emptyPages} 页没有文字。`
            : "。"),
        tone: "ok",
      };
    case "no-text-layer":
      return {
        label: "无文本层",
        detail: "未建立文本索引。" + NO_TEXT_LAYER,
        tone: "warn",
      };
    case "cancelled":
      return { label: "", detail: "", tone: "muted" };
    case "failed":
      return {
        label: "文本索引失败",
        detail:
          (outcome.stage === "extract"
            ? "提取文本层时出错："
            : "保存文本索引时出错：") +
          outcome.message +
          " 阅读不受影响，可在工具栏点“重试”。",
        tone: "warn",
      };
  }
}
