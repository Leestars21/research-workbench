/**
 * Where a piece of evidence is, and whether its page may be opened.
 *
 * A page is a link target only when Core says so (`pageLinkable`) and both identities are
 * known: the paper and the attachment. Everything else is shown as text, with the reason.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";
import type { AttachmentRef } from "../../shared/contracts.ts";

const PAGE_STATUS: Record<string, string> = {
  "pdf-text-layer": "PDF 文本层页码",
  "pdf-text-verified": "已与 PDF 文本核验",
  "parser-pages-consistent": "解析页码与 PDF 一致",
  "user-selection": "阅读器选区",
  "human-verified": "人工核对的页码",
  "parser-page-unverified": "解析页码，未与 PDF 核验",
  "page-count-mismatch": "解析结果与 PDF 页数不一致",
  "cache-older-than-attachment": "解析缓存早于当前附件",
  "pdf-text-mismatch": "解析页码与 PDF 文本不一致",
  "legacy-index-attachment-unconfirmed": "旧索引，所属附件未确认",
  "source-changed": "原文片段已变化，页码不再可靠",
  "metadata-abstract": "摘要（Zotero 元数据，非全文）",
  unverified: "页码未核验",
  unknown: "页码未知",
};
export function pageStatusLabel(status: unknown): string {
  return PAGE_STATUS[String(status || "unknown")] || "页码未核验";
}

const LEVEL: Record<string, string> = {
  "fulltext-mineru": "全文（MinerU 解析）",
  "fulltext-pdf-text": "全文（PDF 文本层）",
  "metadata-abstract": "仅摘要",
  "user-selection": "阅读器选区",
  excluded: "已排除",
  none: "无可用内容",
};
export function levelLabel(level: unknown): string {
  return LEVEL[String(level || "")] || "来源层级未知";
}

export type EvidenceLocation = {
  /** True only for a page Core confirmed for the current PDF. */
  linkable: boolean;
  /** Present when the page can be opened directly. */
  ref?: AttachmentRef;
  page?: number;
  /** "第 5 页", "解析页 7（未核验）" or "页码未知". */
  pageText: string;
  /** Why the page is or is not a link target. */
  statusText: string;
  /** The paper is known but its attachment is not: the user has to choose one. */
  needsAttachment: boolean;
};

function positive(value: unknown): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value >= 1
    ? value
    : undefined;
}

/** Works for context items, evidence cells and citation contexts alike. */
export function evidenceLocation(item: Row): EvidenceLocation {
  const status = String(item.pageStatus || "unknown");
  const page = positive(item.page);
  const parserPage = positive(item.parserPage);
  const paperId = typeof item.paperId === "string" ? item.paperId : "";
  const attachmentKey =
    typeof item.attachmentKey === "string" ? item.attachmentKey : "";
  const linkable = item.pageLinkable === true && page !== undefined && !!paperId;
  if (linkable)
    return {
      linkable: true,
      ref: attachmentKey ? { paperId, attachmentKey } : undefined,
      page,
      pageText: `第 ${page} 页`,
      statusText: pageStatusLabel(status),
      needsAttachment: !attachmentKey,
    };
  const shown = page ?? parserPage;
  // A page someone typed in is not a parser's page; neither may be opened unverified.
  const typed = status === "unverified" || status === "source-changed";
  return {
    linkable: false,
    pageText:
      status === "metadata-abstract"
        ? "摘要"
        : shown !== undefined
          ? `${typed ? `第 ${shown} 页` : `解析页 ${shown}`}（未核验）`
          : "页码未知",
    statusText: pageStatusLabel(status),
    needsAttachment: false,
  };
}

/** One line that says where a quote comes from, for lists and notes. */
export function sourceLine(item: Row): string {
  const parts = [
    item.paperTitle || item.title || item.paperId || "未知文献",
    item.attachmentLabel,
    item.section,
    evidenceLocation(item).pageText,
  ];
  return parts.filter((part) => typeof part === "string" && part).join(" · ");
}
