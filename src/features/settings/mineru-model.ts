/**
 * MinerU cache settings: what the scan, a directory check and a read verification say, in
 * the user's words. Which cache belongs to which attachment is decided by Core alone
 * (the keys recorded by the plugin, or a mapping the user confirmed); nothing here infers
 * it from a directory name, a file name or a shared parent item.
 *
 * No React and no Tauri imports: `tests/settings-*.test.mjs` import this file directly.
 */
import type { Row } from "../../shared/api";
import { formatBytes, formatCount, formatTime, own } from "./format.ts";
import type { Tone } from "./provider-model.ts";

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}
function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}
function list(value: unknown): Row[] {
  return Array.isArray(value) ? value : [];
}

/** Where a candidate directory came from. */
export function rootOriginLabel(origin: unknown): string {
  const value = text(origin);
  if (value === "manual") return "手动指定";
  if (value === "zotero-data-directory")
    return "Zotero 数据目录下的 llm-for-zotero-mineru";
  if (value === "workspace-cache") return "当前工作区的缓存目录";
  if (value.startsWith("zotero-preference:")) {
    const key = value.slice("zotero-preference:".length);
    if (key.includes("aiButler")) return "Zotero 插件 AI Butler 的路径设置";
    if (key.toLowerCase().includes("llm"))
      return "Zotero 插件 llm-for-zotero 的路径设置";
    return `Zotero 设置项 ${key}`;
  }
  return value || "未知来源";
}

export type RootCandidate = {
  path: string;
  origin: string;
  exists: boolean;
  readable: boolean;
  used: boolean;
  reason: string;
};
export type RootsView = {
  tone: Tone;
  /** 自动发现 / 手动指定 */
  mode: string;
  headline: string;
  /** Set when the roots need the user's attention; shown as an alert. */
  problem: string;
  manualPath: string;
  effective: string[];
  candidates: RootCandidate[];
};
/** The cache roots: which are in use, and why each of the others is not. */
export function rootsView(roots: Row | undefined): RootsView {
  const value: Row = roots || {};
  const effective = list(value.effectiveRoots).map((root) => String(root));
  const manual = value.mode === "manual";
  const status = text(value.status);
  const candidates = list(value.candidates).map((candidate) => ({
    path: String(candidate.path ?? ""),
    origin: rootOriginLabel(candidate.origin),
    exists: candidate.exists === true,
    readable: candidate.readable === true,
    used: candidate.used === true,
    reason: text(candidate.reason),
  }));
  if (status === "manual-invalid")
    return {
      tone: "error",
      mode: "手动指定",
      headline: "手动目录无效，当前没有使用任何缓存目录",
      problem:
        text(value.message) ||
        "手动指定的 MinerU 缓存目录无效。没有自动改用其他目录。",
      manualPath: text(value.manualPath),
      effective,
      candidates,
    };
  if (status === "ready")
    return {
      tone: "success",
      mode: manual ? "手动指定" : "自动发现",
      headline: manual
        ? "正在使用手动指定的目录（自动发现的目录不参与）"
        : `正在使用自动发现的 ${effective.length} 个目录`,
      problem: "",
      manualPath: text(value.manualPath),
      effective,
      candidates,
    };
  return {
    tone: "idle",
    mode: manual ? "手动指定" : "自动发现",
    headline: "没有发现可用的缓存目录",
    problem: "",
    manualPath: text(value.manualPath),
    effective,
    candidates,
  };
}

const layoutLabels: Record<string, string> = {
  plugin: "插件目录（带来源映射）",
  "legacy-directory": "旧版目录（无来源映射）",
  "legacy-file": "旧版单文件（无来源映射）",
  "markdown-directory": "仅含 Markdown 的文件夹（无来源映射）",
};
export function layoutLabel(layout: unknown): string {
  return own(layoutLabels, layout) || text(layout) || "未知";
}

export type StatRow = { label: string; value: string; note?: string };
/**
 * Scan statistics. "已匹配" counts attachments the workbench knows; "实际读取成功" counts
 * attachments whose cache was parsed and indexed, which is the only evidence of a usable cache.
 */
export function inspectStats(inspect: Row | undefined): StatRow[] {
  if (!inspect) return [];
  const known = count(inspect.knownPdfAttachments);
  const layouts = Object.entries((inspect.layouts || {}) as Row)
    .map(([layout, amount]) => `${layoutLabel(layout)} ${amount}`)
    .join("；");
  const versions = Object.entries((inspect.mappingVersions || {}) as Row)
    .map(([version, amount]) => `v${version} × ${amount}`)
    .join("，");
  const parsers = Object.entries((inspect.indexParsers || {}) as Row)
    .map(([parser, amount]) => `${parser} × ${amount}`)
    .join("，");
  return [
    {
      label: "缓存数",
      value: formatCount(inspect.caches),
      note: `扫描了 ${formatCount(inspect.scannedDirectories)} 个文件夹，其中 ${formatCount(inspect.ignoredDirectories)} 个不是解析结果${inspect.scanTruncated ? "；数量超过上限，扫描被截断" : ""}`,
    },
    {
      label: "已匹配",
      value: `${formatCount(inspect.knownAttachmentsWithCache)} / ${known}`,
      note: "工作站已读取过的 PDF 附件中，有来源映射指向它的缓存的数量",
    },
    {
      label: "未匹配",
      value: formatCount(inspect.knownAttachmentsWithoutCache),
      note: `没有缓存的已知附件。另有 ${formatCount(inspect.unmatchedMappedCaches)} 份缓存属于工作站尚未读取的附件`,
    },
    {
      label: "无来源映射",
      value: formatCount(inspect.unmappedCaches),
      note: "旧缓存没有记录属于哪个附件；不会按目录名或文件名猜测，可手动映射",
    },
    {
      label: "缺失文件",
      value: `Markdown ${formatCount(inspect.missingFullMarkdown)} · 版面块 ${formatCount(inspect.missingContentList)} · 结构清单 ${formatCount(inspect.missingManifest)}`,
      note: `来源映射损坏 ${formatCount(inspect.corruptMappings)} 份；插件正在写入 ${formatCount(inspect.beingWritten)} 份`,
    },
    {
      label: "实际读取成功",
      value: formatCount(inspect.readVerifiedAttachments),
      note: "已实际解析并建立索引的附件数。目录或映射存在不等于内容可用",
    },
    {
      label: "索引片段数",
      value: formatCount(inspect.indexedChunks),
      note: count(inspect.legacyChunksWithoutAttachment)
        ? `另有 ${inspect.legacyChunksWithoutAttachment} 个旧版本片段没有记录所属附件`
        : undefined,
    },
    {
      label: "手动映射",
      value: formatCount(inspect.userMappings),
      note: count(inspect.duplicateAttachmentCaches)
        ? `${inspect.duplicateAttachmentCaches} 个附件有多份缓存，使用解析时间最新的一份`
        : undefined,
    },
    {
      label: "解析版本",
      value: [
        versions ? `来源映射 ${versions}` : "",
        `索引规则 ${text(inspect.indexRevision) || "未知"}`,
      ]
        .filter(Boolean)
        .join("；"),
      note: [
        layouts,
        parsers ? `索引来源：${parsers}` : "",
        count(inspect.staleIndexes)
          ? `${inspect.staleIndexes} 个附件的索引按旧规则建立，需要重建`
          : "",
      ]
        .filter(Boolean)
        .join("。"),
    },
    {
      label: "更新时间",
      value: `扫描 ${formatTime(inspect.scannedAt) || "未知"}`,
      note: [
        inspect.newestParsedAt
          ? `最近一次解析 ${formatTime(inspect.newestParsedAt)}`
          : "",
        inspect.lastIndexedAt
          ? `最近一次建立索引 ${formatTime(inspect.lastIndexedAt)}`
          : "尚未建立索引",
      ]
        .filter(Boolean)
        .join("；"),
    },
  ];
}

/** Why caches could not be scanned or used, one sentence each. Empty when nothing failed. */
export function scanFailures(inspect: Row | undefined): string[] {
  if (!inspect) return [];
  const failures: string[] = [];
  const roots: Row = inspect.roots || {};
  if (roots.status === "manual-invalid" && text(roots.message))
    failures.push(text(roots.message));
  if (roots.status === "none-found" && text(roots.message))
    failures.push(text(roots.message));
  for (const failure of list(inspect.scanFailures))
    failures.push(
      `无法读取目录 ${String(failure.root ?? "")}：${text(failure.error) || "原因未知"}`,
    );
  if (inspect.scanTruncated === true)
    failures.push("缓存数量超过单次扫描上限，只扫描了一部分。");
  for (const item of list(inspect.problemItems))
    failures.push(
      `${text(item.name) || String(item.cacheDir ?? "")}：${text(item.reason) || "缓存不完整"}`,
    );
  return failures;
}

/** One unlabelled cache, for the list the user assigns from. */
export function unmappedLabel(item: Row): { title: string; detail: string } {
  const preview = text(item.preview);
  return {
    title: text(item.name) || String(item.cacheDir ?? ""),
    detail: [
      layoutLabel(item.layout),
      preview ? `内容开头：${preview}` : "没有可预览的内容",
      formatBytes(item.bytes),
      item.fileModifiedAt ? `修改于 ${formatTime(item.fileModifiedAt)}` : "",
    ]
      .filter(Boolean)
      .join(" · "),
  };
}

const cacheStatusLabels: Record<string, [Tone, string]> = {
  "cache-found": ["idle", "已发现缓存（尚未验证读取）"],
  "mapped-by-user": ["idle", "使用手动映射的缓存（尚未验证读取）"],
  "no-cache": ["idle", "没有缓存"],
  "parent-mismatch": ["warning", "缓存记录的文献与当前文献不一致，未使用"],
  "incomplete-cache": ["warning", "缓存不完整"],
  "root-invalid": ["error", "缓存根目录无效"],
  "root-missing": ["idle", "没有缓存根目录"],
  "catalog-unavailable": ["warning", "暂时无法读取缓存目录"],
};
/**
 * The cache state of one attachment as listed with a paper. Finding a cache is not the same
 * as being able to read it, so nothing here is shown as verified.
 */
export function attachmentCacheView(attachment: Row): {
  tone: Tone;
  label: string;
  indexed: string;
  mapped: boolean;
} {
  const cache: Row = attachment.mineru || {};
  const [tone, label] = own(cacheStatusLabels, cache.status) || [
    "idle",
    "状态未知",
  ];
  const index: Row = cache.index || {};
  return {
    tone,
    label,
    indexed:
      index.indexed === true
        ? `已建立索引：${formatCount(index.chunks)} 个片段${index.current === true ? "" : "（缓存已变化，需要重建）"}`
        : "尚未建立索引",
    mapped: cache.status === "mapped-by-user",
  };
}

function detailText(detail: unknown): string {
  if (detail === null || detail === undefined) return "";
  if (typeof detail === "string") return detail;
  if (Array.isArray(detail)) return detail.map(String).join("；") || "无";
  const value = detail as Row;
  // Page mapping and chunk statistics have a sentence of their own.
  if (typeof value.note === "string") return value.note;
  if (typeof value.chunks === "number")
    return `${value.chunks} 个片段，其中 ${count(value.chunksWithParserPage)} 个带有解析页码（方式：${text(value.method) || "未知"}）`;
  return JSON.stringify(detail);
}

export type ValidationView = {
  tone: Tone;
  headline: string;
  message: string;
  checks: { name: string; ok: boolean; detail: string }[];
  samples: { where: string; excerpt: string }[];
  warnings: string[];
  /** The cache can be read but its index is missing or out of date. */
  needsIndex: boolean;
};
/**
 * The result of `mineru.validate` for one attachment. Only a parse that produced passages
 * is shown as usable; every step that was checked is listed with what it found.
 */
export function validationView(result: Row | undefined): ValidationView {
  const value: Row = result || {};
  const usable = value.status === "verified" && value.usable === true;
  return {
    tone: usable ? "success" : "error",
    headline: usable ? "已验证：缓存可以实际读取" : "未通过：缓存不能使用",
    message: text(value.message) || (usable ? "" : "没有得到可用的正文片段。"),
    checks: list(value.checks).map((check) => ({
      name: text(check.name),
      ok: check.ok === true,
      detail: detailText(check.detail),
    })),
    samples: list(value.samples).map((sample) => ({
      where: [
        text(sample.section),
        typeof sample.page === "number"
          ? `解析页码 ${sample.page}（未与 PDF 核对）`
          : "页码未知",
      ]
        .filter(Boolean)
        .join(" · "),
      excerpt: text(sample.excerpt),
    })),
    warnings: list(value.warnings).map((warning) => text(warning.message)),
    needsIndex: usable && value.indexCurrent !== true,
  };
}

/** The result of checking a directory before it is saved as the manual root. */
export function probeView(probe: Row | undefined): {
  tone: Tone;
  message: string;
  usable: boolean;
} {
  if (!probe) return { tone: "idle", message: "", usable: false };
  const usable = probe.usable === true;
  return {
    tone: !usable ? "error" : count(probe.caches) ? "success" : "warning",
    message: text(probe.message),
    usable,
  };
}

/**
 * What the user confirms when assigning a cache by hand. The mapping is an assertion by the
 * user: either the cache records no source at all, or (`recordsAnotherPaper`) it records
 * this attachment under a different paper.
 */
export function mappingConfirmation(
  cache: Row,
  paperTitle: string,
  attachment: Row,
  recordsAnotherPaper = false,
): string {
  const file =
    text(attachment.filename) || text(attachment.title) || text(attachment.key);
  const name = text(cache.name) || String(cache.cacheDir ?? "");
  const basis = recordsAnotherPaper
    ? "这份缓存记录的文献与当前文献不一致，可能来自另一个文献库；它是否属于这个附件由你确认"
    : "这份缓存没有记录来源，归属由你确认";
  return `将把缓存“${name}”当作文献《${paperTitle}》的附件“${file}”的解析结果。${basis}；映射后请“验证实际读取”并核对内容确实来自该附件。确认映射吗？`;
}

/** Why a cache cannot be assigned to the chosen attachment, or "" when it can. */
export function mappingObstacle(
  cache: Row | undefined,
  attachment: Row | undefined,
): string {
  if (!cache) return "先在下方选择一份缓存。";
  if (!attachment) return "先在上方选择文献和附件。";
  if (attachment.isPdf === false) return "只能映射到 PDF 附件。";
  if (cache.files?.markdown === false)
    return "这份缓存没有解析出的 Markdown，不能作为解析结果。";
  return "";
}
