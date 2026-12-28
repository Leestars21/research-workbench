// Attachment identity helpers shared by the detail page, tabs, reader and links.
// Pure logic only: imported directly by Node tests.

export type AttachmentLike = {
  key?: string;
  title?: string;
  filename?: string;
  role?: string;
  isPdf?: boolean;
  available?: boolean;
  preferred?: boolean;
};

export const attachmentRoles: Record<string, string> = {
  original: "原文",
  translation: "译文",
  supplement: "补充材料",
  other: "其他",
  mineru: "MinerU 解析结果",
};

export function paperTabId(paperId: string) {
  return "paper-" + paperId;
}
/** One tab per attachment, so the original and its translation can be open together. */
export function pdfTabId(paperId: string, attachmentKey?: string) {
  return attachmentKey && attachmentKey !== "local"
    ? `pdf-${paperId}::${attachmentKey}`
    : "pdf-" + paperId;
}

export function attachmentName(attachment: AttachmentLike) {
  return attachment.title || attachment.filename || attachment.key || "附件";
}
/** Short label that tells attachments of one paper apart: the user's role, else the file name. */
export function attachmentLabel(attachment: AttachmentLike) {
  const role = attachment.role ? attachmentRoles[attachment.role] : "";
  if (role) return role;
  const name = attachmentName(attachment).replace(/\.pdf$/i, "");
  return name.length > 18 ? name.slice(0, 17) + "…" : name;
}
/**
 * Title of a reader tab. With several PDFs the attachment comes first: tab titles are cut
 * off at the end, and the part that tells the original from its translation must stay visible.
 */
export function pdfTabTitle(
  paperTitle: string,
  attachment: AttachmentLike,
  pdfCount: number,
) {
  return pdfCount > 1
    ? `${attachmentLabel(attachment)} · ${paperTitle}`
    : paperTitle;
}

export type PaperLink = { paperId: string; page: number; attachmentKey?: string };
/** `rwb://paper/<id>/page/<n>` with an optional `?att=<attachment key>`. */
export function paperLink(
  paperId: string,
  page: number,
  attachmentKey?: string,
  version?: { contentSha256: string; libraryIdentity: string },
) {
  const base = `rwb://paper/${encodeURIComponent(paperId)}/page/${page}`;
  const link = attachmentKey && (attachmentKey !== "local" || version)
    ? `${base}?att=${encodeURIComponent(attachmentKey)}`
    : base;
  return version?.contentSha256 && version.libraryIdentity
    ? `${link}${link.includes("?") ? "&" : "?"}sha=${encodeURIComponent(version.contentSha256)}&lib=${encodeURIComponent(version.libraryIdentity)}`
    : link;
}
export function parsePaperLink(href: string): PaperLink | undefined {
  const match = href.match(
    /^rwb:\/\/paper\/([^?#]+)\/page\/(\d+)(?:\?([^#]*))?/,
  );
  if (!match) return undefined;
  const page = Number(match[2]);
  if (!Number.isInteger(page) || page < 1) return undefined;
  let paperId: string;
  let attachmentKey: string | undefined;
  try {
    paperId = decodeURIComponent(match[1]);
    const value = new URLSearchParams(match[3] || "").get("att");
    attachmentKey = value || undefined;
  } catch {
    return undefined;
  }
  return { paperId, page, attachmentKey };
}

type TabLike = {
  id: string;
  kind: string;
  paper?: { id?: string };
  source?: { attachmentKey?: string; path?: string };
};
/**
 * Which open PDF tab a page link refers to. A link that names an attachment only matches
 * that attachment. A link without one (written before attachments were tracked) is only
 * resolved when exactly one PDF of the paper is open; otherwise the caller must ask.
 */
export function tabForLink<T extends TabLike>(
  tabs: T[],
  link: PaperLink,
  activeId?: string,
): { tab?: T; ambiguous: boolean } {
  const open = tabs.filter(
    (tab) => tab.kind === "pdf" && tab.paper?.id === link.paperId,
  );
  if (link.attachmentKey) {
    return {
      tab: open.find((tab) => tab.source?.attachmentKey === link.attachmentKey),
      ambiguous: false,
    };
  }
  if (open.length === 1) return { tab: open[0], ambiguous: false };
  const active = open.find((tab) => tab.id === activeId);
  if (active) return { tab: active, ambiguous: false };
  return { tab: undefined, ambiguous: open.length > 1 };
}

/** Tabs saved by 0.1.3 used `pdf-<paperId>`; give them their attachment identity. */
export function migratePdfTabId<T extends TabLike>(tab: T): T {
  const key = tab.source?.attachmentKey;
  if (tab.kind !== "pdf" || !tab.paper?.id || !key || key === "local") return tab;
  const id = pdfTabId(tab.paper.id, key);
  return tab.id === id ? tab : { ...tab, id };
}

export function formatBytes(bytes?: number) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes < 0)
    return "大小未知";
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + " KB";
  return (bytes / 1024 / 1024).toFixed(1) + " MB";
}

/** Plain-language MinerU state of an attachment. Finding a cache is not the same as using it. */
export function mineruStatusText(mineru?: {
  status?: string;
  index?: { indexed?: boolean; current?: boolean; chunks?: number };
}): { label: string; tone: "ok" | "warn" | "muted" } {
  if (!mineru) return { label: "不适用", tone: "muted" };
  const index = mineru.index;
  switch (mineru.status) {
    case "cache-found":
    case "mapped-by-user":
      if (index?.indexed && index.current)
        return { label: `已读取并索引 ${index.chunks} 段`, tone: "ok" };
      if (index?.indexed)
        return { label: "缓存已变化，索引需重建", tone: "warn" };
      return { label: "已发现缓存，尚未读取验证", tone: "warn" };
    case "no-cache":
      return { label: "此附件没有解析缓存", tone: "muted" };
    case "association-ambiguous":
      return { label: "解析归属有歧义，请选择对应 PDF", tone: "warn" };
    case "incomplete-cache":
      return { label: "缓存不完整（缺少全文）", tone: "warn" };
    case "parent-mismatch":
      return { label: "缓存属于其他文献，未使用", tone: "warn" };
    case "root-invalid":
      return { label: "缓存目录设置无效", tone: "warn" };
    case "root-missing":
      return { label: "未发现缓存目录", tone: "muted" };
    default:
      return { label: "状态未知", tone: "muted" };
  }
}
