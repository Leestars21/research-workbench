// View model of the paper detail page: what `paper.detail` returned, in the words and order
// the page shows. Pure logic only: imported directly by Node tests.
import type { Row } from "../../shared/api.ts";
import {
  attachmentLabel,
  attachmentName,
  formatBytes,
  mineruStatusText,
} from "../../shared/attachments.ts";
import { readingStates } from "../../shared/workspace.ts";

export type Tone = "ok" | "warn" | "muted";

const str = (value: unknown): string =>
  typeof value === "string" ? value.trim() : "";
const rows = (value: unknown): Row[] =>
  Array.isArray(value)
    ? value.filter((item) => item && typeof item === "object")
    : [];
const strings = (value: unknown): string[] =>
  Array.isArray(value)
    ? value.filter(
        (item): item is string => typeof item === "string" && !!item.trim(),
      )
    : [];
const pad = (value: number) => String(value).padStart(2, "0");

function parseTime(value: unknown): Date | undefined {
  if (typeof value !== "string" || !value) return undefined;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? undefined : date;
}
/** Local date, `YYYY-MM-DD`; "" when the value is not a time. */
export function formatDate(value: unknown) {
  const date = parseTime(value);
  return date
    ? `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
    : "";
}
/** Local date and minute, `YYYY-MM-DD HH:mm`; "" when the value is not a time. */
export function formatDateTime(value: unknown) {
  const date = parseTime(value);
  return date
    ? `${formatDate(value)} ${pad(date.getHours())}:${pad(date.getMinutes())}`
    : "";
}

/* ------------------------------------------------------------------- A: basic info */

const itemTypes: Record<string, string> = {
  journalArticle: "期刊论文",
  conferencePaper: "会议论文",
  preprint: "预印本",
  book: "图书",
  bookSection: "图书章节",
  thesis: "学位论文",
  report: "报告",
  webpage: "网页",
  patent: "专利",
  manuscript: "手稿",
  dataset: "数据集",
  computerProgram: "软件",
  presentation: "演示文稿",
  document: "文档",
  magazineArticle: "杂志文章",
  newspaperArticle: "报纸文章",
  standard: "标准",
  encyclopediaArticle: "百科条目",
};

export const readingStateOrder = [
  "Inbox",
  "To Read",
  "Reading",
  "Important",
  "Reviewed",
  "Rubbish",
];

export type CitationView =
  | {
      known: true;
      count: number;
      /** For example "被引 12 次". A real zero is a result, not a missing value. */
      text: string;
      /** Where the number comes from and when it was read. */
      detail: string;
    }
  | {
      known: false;
      /** "尚未查询" or the state Core reported; never a number. */
      text: string;
      detail: string;
    };

/** A citation count is only a number when a real lookup returned one. */
export function citationView(citation: unknown): CitationView {
  const value = (
    citation && typeof citation === "object" ? citation : {}
  ) as Row;
  const count = value.count;
  if (typeof count === "number" && Number.isFinite(count) && count >= 0) {
    const source = str(value.source) || "来源未记录";
    const at = formatDate(value.retrievedAt);
    return {
      known: true,
      count,
      text: `被引 ${count} 次`,
      detail: `来源：${source} · ${at ? `查询于 ${at}` : "查询日期未记录"}`,
    };
  }
  const status = str(value.status);
  return {
    known: false,
    text: !status || status === "fetched" ? "尚未查询" : status,
    detail:
      str(value.note) ||
      "引用数量来自公开索引的实际查询；未查询或查询失败时不显示为 0。",
  };
}

const metricLabels: Record<string, string> = {
  impactFactor: "影响因子",
  jif: "影响因子",
  fiveYearImpactFactor: "五年影响因子",
  quartile: "分区",
  jcrQuartile: "JCR 分区",
  casQuartile: "中科院分区",
  sjr: "SJR",
  sjrQuartile: "SJR 分区",
  snip: "SNIP",
  citeScore: "CiteScore",
  hIndex: "h 指数",
  i10Index: "i10 指数",
  twoYearMeanCitedness: "两年平均被引",
  worksCount: "收录论文数",
  citedByCount: "期刊总被引次数",
  issn: "ISSN",
  issnL: "ISSN-L",
  publisher: "出版机构",
  isOa: "开放获取",
  isInDoaj: "收录于 DOAJ",
  ccfRank: "CCF 等级",
  year: "指标年份",
};
const metricMeta = new Set([
  "source",
  "sources",
  "retrievedAt",
  "updatedAt",
  "fetchedAt",
  "status",
  "note",
  "notice",
  "message",
  "error",
  "name",
  "venue",
  "title",
  "displayName",
  "id",
  "openalexId",
  "items",
  "metrics",
]);

export type MetricsView = {
  /** False when there is nothing to show: the page then leaves the block out. */
  available: boolean;
  items: { label: string; value: string }[];
  /** Source and date of the metrics, "" when Core gave none. */
  detail: string;
  /** A failed or partial lookup, in the words Core used; shown instead of values. */
  problem: string;
};

function metricValue(value: unknown): string {
  if (typeof value === "number" && Number.isFinite(value)) return String(value);
  if (typeof value === "boolean") return value ? "是" : "否";
  if (typeof value === "string") return value.trim();
  if (Array.isArray(value))
    return value
      .filter((item) => typeof item === "string" || typeof item === "number")
      .join("、");
  return "";
}

/**
 * Venue metrics come from an external lookup whose fields are not fixed. Known fields get
 * their usual names, other simple values keep the field name, and a failed lookup is
 * reported as failed instead of being rendered as empty or zero values.
 */
export function venueMetricsView(metrics: unknown): MetricsView {
  const none: MetricsView = {
    available: false,
    items: [],
    detail: "",
    problem: "",
  };
  if (!metrics || typeof metrics !== "object" || Array.isArray(metrics))
    return none;
  const value = metrics as Row;
  const items: { label: string; value: string }[] = [];
  for (const entry of [...rows(value.items), ...rows(value.metrics)]) {
    const label = str(entry.label) || str(entry.name);
    const shown = metricValue(entry.value);
    if (label && shown) items.push({ label, value: shown });
  }
  for (const [key, raw] of Object.entries(value)) {
    if (metricMeta.has(key)) continue;
    const shown = metricValue(raw);
    if (shown) items.push({ label: metricLabels[key] || key, value: shown });
  }
  const status = str(value.status).toLowerCase();
  const failed = /fail|error|partial|失败|不足|错误/.test(status);
  const problem = failed
    ? str(value.message) ||
      str(value.error) ||
      str(value.note) ||
      `期刊指标查询未完成（${str(value.status)}）`
    : "";
  const source = str(value.source) || strings(value.sources).join("、") || "";
  const at = formatDate(
    value.retrievedAt || value.updatedAt || value.fetchedAt,
  );
  const detail = [
    source ? `来源：${source}` : items.length ? "来源未记录" : "",
    at ? `查询于 ${at}` : "",
  ]
    .filter(Boolean)
    .join(" · ");
  return {
    available: items.length > 0 || !!problem,
    items: failed ? [] : items,
    detail,
    problem,
  };
}

export type BasicInfo = {
  paperId: string;
  zoteroKey: string;
  title: string;
  itemTypeLabel: string;
  authors: string[];
  year: string;
  venue: string;
  /** Volume, issue and pages as one line; "" when Zotero has none of them. */
  volumeIssuePages: string;
  publisher: string;
  language: string;
  doi: string;
  /** Opened in the system browser through the shell. "" without a DOI. */
  doiUrl: string;
  url: string;
  abstract: string;
  tags: string[];
  collections: { key: string; name: string; path: string; cached: boolean }[];
  status: string;
  statusLabel: string;
  projects: { id: string; name: string }[];
  citation: CitationView;
  venueMetrics: MetricsView;
  counts: { evidence: number; annotations: number };
  addedLabel: string;
  modifiedLabel: string;
};

export function basicInfo(detail: Row): BasicInfo {
  const paper = (detail?.paper || {}) as Row;
  const authors = (Array.isArray(paper.authors) ? paper.authors : [])
    .map((author: unknown) =>
      typeof author === "string" ? author : str((author as Row)?.name),
    )
    .map((name: string) => name.trim())
    .filter(Boolean);
  const year =
    typeof paper.year === "number" && paper.year > 0
      ? String(paper.year)
      : str(paper.year) || (str(paper.date).match(/\d{4}/)?.[0] ?? "");
  const volumeIssuePages = [
    str(paper.volume) && `卷 ${str(paper.volume)}`,
    str(paper.issue) && `期 ${str(paper.issue)}`,
    str(paper.pages) && `页 ${str(paper.pages)}`,
  ]
    .filter(Boolean)
    .join(" · ");
  const doi = str(paper.doi);
  const url = str(paper.url);
  const status = str(paper.status) || "Inbox";
  const itemType = str(paper.itemType);
  return {
    paperId: str(paper.id),
    zoteroKey: str(paper.key),
    title: str(paper.title) || "（无标题）",
    itemTypeLabel:
      itemTypes[itemType] ||
      itemType ||
      (str(paper.source) === "local-pdf" ? "本地 PDF" : "文献"),
    authors,
    year,
    venue: str(paper.venue),
    volumeIssuePages,
    publisher: str(paper.publisher),
    language: str(paper.language),
    doi,
    doiUrl: doi ? `https://doi.org/${encodeURI(doi)}` : "",
    url: /^https?:\/\//i.test(url) ? url : "",
    abstract: str(paper.abstract),
    tags: [...new Set(strings(paper.tags).map((tag) => tag.trim()))],
    collections: rows(detail?.collections).map((collection) => {
      const name = str(collection.name);
      return {
        key: str(collection.key),
        name,
        path: name ? str(collection.path) || name : "",
        cached: !!name,
      };
    }),
    status,
    statusLabel: readingStates[status] || status,
    projects: rows(detail?.projects)
      .map((project) => ({ id: str(project.id), name: str(project.name) }))
      .filter((project) => project.name),
    citation: citationView(detail?.citation),
    venueMetrics: venueMetricsView(detail?.venueMetrics),
    counts: {
      evidence: Number(detail?.counts?.evidence) || 0,
      annotations: Number(detail?.counts?.annotations) || 0,
    },
    addedLabel: formatDate(paper.dateAdded),
    modifiedLabel: formatDate(paper.dateModified),
  };
}

export type SourceState = {
  /** `live`: read from Zotero just now. `cache`: Zotero did not answer. `local`: not a Zotero item. */
  kind: "live" | "cache" | "local";
  label: string;
  /** Why the cache is shown, as Core reported it. */
  warning: string;
  cachedAtLabel: string;
  /** Zotero returned more child items than the workbench reads; the lists are incomplete. */
  truncated: boolean;
};

export function sourceState(detail: Row): SourceState {
  const source = str(detail?.source);
  const warning = str(detail?.warning);
  const kind =
    source === "local"
      ? "local"
      : source === "cache" || warning
        ? "cache"
        : "live";
  const cachedAtLabel = formatDateTime(detail?.cachedAt);
  return {
    kind,
    label:
      kind === "local"
        ? "本地 PDF，不在 Zotero 中"
        : kind === "cache"
          ? `显示工作站缓存${cachedAtLabel ? `（${cachedAtLabel} 读取）` : ""}`
          : `已从 Zotero 读取${cachedAtLabel ? ` · ${cachedAtLabel}` : ""}`,
    warning,
    cachedAtLabel,
    truncated: detail?.truncated === true,
  };
}

/* ------------------------------------------------------------------ C: attachments */

const typeLabels: [RegExp, string][] = [
  [/^application\/pdf$/, "PDF"],
  [/^text\/markdown$/, "Markdown"],
  [/^text\/html$/, "网页快照"],
  [/^text\/plain$/, "纯文本"],
  [/^application\/epub\+zip$/, "EPUB"],
  [/^image\//, "图片"],
  [/wordprocessingml|msword/, "Word 文档"],
  [/presentationml|ms-powerpoint/, "演示文稿"],
  [/spreadsheetml|ms-excel/, "表格"],
  [/zip|compressed/, "压缩包"],
];

export type AttachmentRow = {
  key: string;
  /** Title as Zotero shows it, else the file name. */
  name: string;
  filename: string;
  /** Short label that tells the attachments of one paper apart (role, else name). */
  label: string;
  typeLabel: string;
  isPdf: boolean;
  /** The file is on this machine. */
  available: boolean;
  /** A PDF with a local file: it can be opened in the reader. */
  openable: boolean;
  openLabel: string;
  openTone: Tone;
  sizeLabel: string;
  /** Role id chosen by the user, "" when none. Never guessed from the file name. */
  role: string;
  roleLabel: string;
  preferred: boolean;
  contextExcluded: boolean;
  lastReadLabel: string;
  changedSinceLastRead: boolean;
  pageCountLabel: string;
  mineru: {
    label: string;
    tone: Tone;
    parsedLabel: string;
    canValidate: boolean;
  };
  tags: string[];
};

const roleRank: Record<string, number> = {
  original: 0,
  translation: 1,
  supplement: 2,
  other: 3,
};

/**
 * Attachments in the order the page lists them: PDFs first, the preferred one on top, then
 * by the role the user gave, openable before missing, then by name. Other files follow.
 * The order never decides which file is opened.
 */
export function attachmentRows(detail: Row): AttachmentRow[] {
  const roleNames = new Map<string, string>(
    rows(detail?.roles).map((role) => [str(role.id), str(role.label)]),
  );
  const list = rows(detail?.attachments).map((attachment): AttachmentRow => {
    const isPdf = attachment.isPdf === true;
    const available = attachment.available === true;
    const role = str(attachment.role);
    const contentType = str(attachment.contentType);
    const filename = str(attachment.filename);
    const extension = filename.includes(".")
      ? filename.split(".").pop()!.toUpperCase()
      : "";
    const status = mineruStatusText(isPdf ? attachment.mineru : undefined);
    const pages = attachment.pageCount;
    const lastRead = formatDateTime(attachment.lastReadAt);
    return {
      key: str(attachment.key),
      name: attachmentName(attachment),
      filename,
      label: attachmentLabel(attachment),
      typeLabel: isPdf
        ? "PDF"
        : typeLabels.find(([pattern]) => pattern.test(contentType))?.[1] ||
          extension ||
          contentType ||
          "未知类型",
      isPdf,
      available,
      openable: isPdf && available,
      openLabel: !available
        ? "本机没有文件"
        : isPdf
          ? "可打开"
          : "不是 PDF，不在阅读器中打开",
      openTone: !available ? "warn" : isPdf ? "ok" : "muted",
      sizeLabel: formatBytes(
        typeof attachment.bytes === "number" ? attachment.bytes : undefined,
      ),
      role,
      roleLabel: role ? roleNames.get(role) || role : "未指定",
      preferred: attachment.preferred === true,
      contextExcluded: attachment.contextExcluded === true,
      lastReadLabel: lastRead || "尚未阅读",
      changedSinceLastRead: attachment.changedSinceLastRead === true,
      pageCountLabel:
        typeof pages === "number" && pages > 0 ? `${pages} 页` : "",
      mineru: {
        label: status.label,
        tone: status.tone,
        parsedLabel: formatDate(attachment.mineru?.parsedAt),
        canValidate: isPdf,
      },
      tags: strings(attachment.tags),
    };
  });
  const rank = (row: AttachmentRow) => [
    row.isPdf ? 0 : 1,
    row.preferred ? 0 : 1,
    row.role in roleRank ? roleRank[row.role] : 4,
    row.available ? 0 : 1,
  ];
  return list
    .map((row, index) => ({ row, index, rank: rank(row) }))
    .sort((a, b) => {
      for (let i = 0; i < a.rank.length; i += 1)
        if (a.rank[i] !== b.rank[i]) return a.rank[i] - b.rank[i];
      return a.row.name.localeCompare(b.row.name) || a.index - b.index;
    })
    .map((entry) => entry.row);
}

export type ChoiceView = {
  status: string;
  /** What a plain "read" opens. Undefined when the user has to choose first. */
  attachmentKey?: string;
  tone: Tone;
  /** One line under the attachment heading. */
  summary: string;
  /** The preferred attachment is gone or has no file: the user must choose again. */
  mustRechoose: boolean;
  /** Several PDFs and no preference: reading or asking needs a choice. */
  needsChoice: boolean;
  /** PDFs that can be opened right now. */
  openable: number;
  /** The stored preferred key when it no longer names a listed attachment. */
  missingPreferredKey: string;
};

/** How the page explains which attachment is meant, following `attachmentChoice` of Core. */
export function choiceView(detail: Row): ChoiceView {
  const choice = (detail?.attachmentChoice || {}) as Row;
  const list = attachmentRows(detail);
  const pdfs = list.filter((row) => row.isPdf);
  const openable = pdfs.filter((row) => row.openable).length;
  const status = str(choice.status);
  const chosen = list.find((row) => row.key === str(choice.attachmentKey));
  const preferredKey = str(detail?.preferredAttachmentKey);
  const missingPreferredKey =
    preferredKey && !list.some((row) => row.key === preferredKey)
      ? preferredKey
      : "";
  const base = {
    status,
    openable,
    missingPreferredKey,
    mustRechoose: false,
    needsChoice: false,
  };
  if (status === "resolved" && chosen) {
    const missing = pdfs.length - openable;
    const by = str(choice.by);
    return {
      ...base,
      attachmentKey: chosen.key,
      tone: "ok",
      summary:
        by === "preferred"
          ? `默认使用首选附件：${chosen.label}`
          : by === "only-available-pdf"
            ? `只有“${chosen.label}”可以打开；另有 ${missing} 个 PDF 没有本地文件`
            : `只有一个 PDF：${chosen.label}`,
    };
  }
  const message = str(choice.message);
  if (status === "ambiguous")
    return {
      ...base,
      needsChoice: true,
      tone: "warn",
      summary: `有 ${openable} 个可打开的 PDF，尚未设置首选附件。阅读或询问 Agent 前需要选择其中一个，不会自动打开任何一个。`,
    };
  if (status === "preferred-unavailable")
    return {
      ...base,
      mustRechoose: true,
      needsChoice: openable > 0,
      tone: "warn",
      summary:
        (message || "首选阅读附件当前不可用。") +
        (openable > 0
          ? " 没有改用其他附件；请在下方重新设置首选附件。"
          : " 当前没有其他可打开的 PDF。"),
    };
  return {
    ...base,
    tone: pdfs.length ? "warn" : "muted",
    summary:
      message ||
      (pdfs.length ? "PDF 附件没有可用的本地文件。" : "此文献没有 PDF 附件。"),
  };
}

export type ValidationView = {
  ok: boolean;
  pdfAvailable?: boolean;
  title: string;
  message: string;
  checks: { name: string; ok: boolean; detail: string }[];
  /** Notes Core attached to a result that did work (for example a different file name). */
  warnings: string[];
  samples: { where: string; excerpt: string }[];
  verifiedLabel: string;
  sourceLabel?: string;
  parsedLabel?: string;
  versionLabel?: string;
  /** The result in a few words, for the attachment row it belongs to. */
  short: { label: string; tone: Tone };
};

const chunkKinds: Record<string, string> = {
  text: "正文",
  equation: "公式",
  table: "表",
  figure: "图",
  code: "代码",
  reference: "参考文献",
  footnote: "脚注",
  "markdown-block": "Markdown 段落",
};
const chunkMethods: Record<string, string> = {
  "content-list": "按版面块列表解析",
  "manifest-sections": "按章节结构解析（没有页码）",
  "markdown-paragraphs": "按 Markdown 段落解析（没有页码）",
};

/** The statistics of the passages Core built from a cache, in words. */
function chunkStats(stats: Row): string {
  const parts: string[] = [];
  const count = typeof stats.chunks === "number" ? stats.chunks : 0;
  const kinds =
    stats.kinds && typeof stats.kinds === "object"
      ? Object.entries(stats.kinds as Row)
          .filter(([, value]) => typeof value === "number" && value > 0)
          .sort((a, b) => (b[1] as number) - (a[1] as number))
          .map(([kind, value]) => `${chunkKinds[kind] || kind} ${value}`)
      : [];
  parts.push(`${count} 个片段${kinds.length ? `（${kinds.join("、")}）` : ""}`);
  const withPage = stats.chunksWithParserPage;
  const range = Array.isArray(stats.parserPageRange)
    ? stats.parserPageRange
    : [];
  if (typeof withPage === "number" && count > 0)
    parts.push(
      (withPage === count
        ? "全部带解析页码"
        : withPage === 0
          ? "都没有页码"
          : `${withPage} 个带解析页码，${count - withPage} 个没有页码`) +
        (range.length === 2 ? `，解析页 ${range[0]}–${range[1]}` : ""),
    );
  const method = str(stats.method);
  if (method) parts.push(chunkMethods[method] || `解析方式 ${method}`);
  if (typeof stats.sectionsInManifest === "number")
    parts.push(`目录 ${stats.sectionsInManifest} 节`);
  if (typeof stats.skippedBlocks === "number" && stats.skippedBlocks > 0)
    parts.push(`跳过页眉、页脚、页码等 ${stats.skippedBlocks} 块`);
  return parts.join("；");
}

function plainDetail(value: unknown): string {
  if (value == null) return "";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean")
    return String(value);
  if (Array.isArray(value))
    return value.map(plainDetail).filter(Boolean).join("；");
  const object = value as Row;
  if ("chunks" in object && "kinds" in object) return chunkStats(object);
  if (typeof object.note === "string" && object.note) return object.note;
  if (typeof object.message === "string" && object.message)
    return object.message;
  return Object.entries(object)
    .map(([key, entry]) =>
      entry && typeof entry === "object" && !Array.isArray(entry)
        ? `${key}（${Object.entries(entry as Row)
            .map(([name, count]) => `${name} ${plainDetail(count)}`)
            .join("，")}）`
        : `${key} ${plainDetail(entry)}`,
    )
    .join("；");
}

/** The outcome of `mineru.validate` as Core reported it: what was checked and what failed. */
export function validationView(result: unknown): ValidationView {
  const value = (result && typeof result === "object" ? result : {}) as Row;
  const ok = value.status === "verified" && value.usable === true;
  const chunks = typeof value.chunks === "number" ? value.chunks : 0;
  return {
    ok,
    pdfAvailable: value.pdfAvailable === true,
    title: ok ? "解析结果已核验" : value.pdfAvailable === true ? "PDF 文本层可核验" : "正文尚不可核验",
    message:
      str(value.message) ||
      (ok ? `已实际读取并解析出 ${chunks} 个片段` : "没有得到可用的解析结果"),
    checks: rows(value.checks).map((check) => ({
      name: str(check.name) || "检查",
      ok: check.ok === true,
      detail: plainDetail(check.detail),
    })),
    warnings: [
      ...rows(value.warnings).map((warning) => str(warning.message)),
      ...rows(value.issues).map(
        (issue) => str(issue.message) || plainDetail(issue),
      ),
    ].filter(Boolean),
    samples: rows(value.samples)
      .map((sample) => ({
        where: [
          typeof sample.page === "number" ? `解析页 ${sample.page}` : "",
          str(sample.section),
        ]
          .filter(Boolean)
          .join(" · "),
        excerpt: str(sample.excerpt),
      }))
      .filter((sample) => sample.excerpt),
    verifiedLabel: formatDateTime(value.verifiedAt),
    sourceLabel: [str(value.origin || value.cache?.origin),str(value.cacheDir || value.cache?.cacheDir),str(value.cache?.markdownFile)].filter(Boolean).join(" · "),
    parsedLabel: formatDateTime(value.parsedAt || value.cache?.parsedAt),
    versionLabel: typeof value.source?.snapshot?.contentSha256 === "string" ? `PDF SHA256 ${value.source.snapshot.contentSha256}` : undefined,
    short: ok
      ? {
          label:
            `本次验证：可读取 ${chunks} 个片段` +
            (value.indexCurrent === true ? "，索引为最新" : "，尚未建立索引"),
          tone: "ok",
        }
      : value.pdfAvailable === true ? {label:"PDF 文本层与物理页码可核验，未声明全文已读",tone:"muted"} : { label: "仅可用摘要或元数据，全文未核验", tone: "warn" },
  };
}

/* ------------------------------------------------------------------------ D: notes */

export type NoteCard = {
  /** Unique on the page: `zotero:<KEY>` or `workbench:<id>`. */
  id: string;
  source: "zotero" | "workbench";
  /** Zotero item key, or the workbench note id. */
  key: string;
  title: string;
  /** "Zotero 笔记", "AI 总结（由 Zotero 插件生成）", "工作站笔记". */
  originLabel: string;
  /** Written by a summarising plugin, as recognised by Core. */
  generated: boolean;
  readOnly: boolean;
  dateLabel: string;
  time: number;
  markdown: string;
  /** Plain text for search, preview and copying. */
  text: string;
  preview: string;
  tags: string[];
  /** Real states the reader must know: removed elements, truncation, unfinished output. */
  notices: { tone: Tone; text: string }[];
  /** Why the note counts as generated, and how it was generated. */
  provenance: string[];
  images: Row[];
  characters: number;
  contentSha256: string;
};

function previewOf(text: string, length = 160) {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > length ? flat.slice(0, length) + "…" : flat;
}

/** One line of Markdown without its inline markup: emphasis, links, escapes. */
function plainInline(markdown: string) {
  return markdown
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/&#8203;/g, "")
    .replace(/\\([\\`*_[\]<>~&$|#])/g, "$1")
    .replace(/(\*\*|__|~~|`)/g, "");
}

/** Markdown reduced to readable text, for previews and for searching workbench notes. */
export function plainText(markdown: string) {
  return plainInline(
    markdown
      .replace(/```[\s\S]*?```/g, (block) => block.replace(/```\w*/g, ""))
      .replace(/^[ \t]{0,3}(#{1,6}|>|[-*+]|\d+[.)])[ \t]+/gm, "")
      .replace(
        /^[ \t]*\|?[ \t]*:?-{3,}:?[ \t]*(\|[ \t]*:?-{3,}:?[ \t]*)*\|?[ \t]*$/gm,
        "",
      ),
  )
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/** A folded reading preview never exposes a long TeX formula as a line of source text. */
export function summaryPreview(markdown: string, length = 150) {
  const prose = markdown.replace(/```[\s\S]*?```|~~~[\s\S]*?~~~|`[^`\r\n]*`/g, "");
  const formula = /(?<!\\)\$\$|(?<![\\$])\$(?!\s)(?:\\.|[^$\r\n])+?\$(?![$\d])|\\[([]|\\(?:frac|dfrac|begin|mathbf|mathrm|sum|int)\b/.test(prose);
  return formula ? "含公式，展开阅读" : previewOf(plainText(markdown), length);
}

function zoteroCard(note: Row): NoteCard {
  const origin = (note.origin || {}) as Row;
  const generated = /^ai-/.test(str(origin.kind));
  const markdown = typeof note.markdown === "string" ? note.markdown : "";
  const text =
    typeof note.text === "string" && note.text
      ? note.text
      : plainText(markdown);
  const notices: NoteCard["notices"] = [];
  const removed = strings(note.removedElements);
  if (removed.length)
    notices.push({
      tone: "warn",
      text: `已移除笔记中不能安全显示的内容（${removed.join("、")}），这些内容未显示也未执行。`,
    });
  if (note.truncated === true)
    notices.push({
      tone: "warn",
      text: "这条笔记超过 5 MB，只转换了开头部分，以下内容不完整。",
    });
  const remote = rows(note.images).filter(
    (image) => image.kind === "remote-not-loaded",
  ).length;
  if (remote)
    notices.push({
      tone: "muted",
      text: `笔记引用了 ${remote} 张外部图片，未加载。`,
    });
  if (generated && origin.complete === false)
    notices.push({
      tone: "warn",
      text: `插件标记这条内容未完成：${strings(origin.incompleteReasons).join("；") || "原因未记录"}。`,
    });
  const generation = (origin.generation || {}) as Row;
  const provenance: string[] = [];
  if (generated) {
    const how = [
      str(generation.tool),
      str(generation.model) && `模型 ${str(generation.model)}`,
      str(generation.provider) && `服务 ${str(generation.provider)}`,
      formatDateTime(generation.generatedAt) &&
        `生成于 ${formatDateTime(generation.generatedAt)}`,
    ].filter(Boolean);
    if (how.length) provenance.push(how.join(" · "));
    const basis = strings(origin.basis);
    if (basis.length) provenance.push(`识别依据：${basis.join("；")}`);
  }
  const modified = note.dateModified || note.dateAdded;
  return {
    id: "zotero:" + str(note.key),
    source: "zotero",
    key: str(note.key),
    title: str(note.title) || "Zotero 笔记",
    originLabel: str(origin.label) || "Zotero 笔记",
    generated,
    readOnly: true,
    dateLabel: formatDateTime(modified)
      ? `修改于 ${formatDateTime(modified)}`
      : "修改时间未记录",
    time: parseTime(modified)?.getTime() ?? 0,
    markdown,
    text,
    preview: summaryPreview(markdown || text, 160),
    tags: strings(note.tags),
    notices,
    provenance,
    images: rows(note.images),
    characters: text.length,
    contentSha256: str(note.contentSha256),
  };
}

function workbenchCard(note: Row): NoteCard {
  const markdown = typeof note.content === "string" ? note.content : "";
  const text = plainText(markdown);
  return {
    id: "workbench:" + str(note.id),
    source: "workbench",
    key: str(note.id),
    title: str(note.title) || "未命名笔记",
    originLabel: "工作站笔记",
    generated: false,
    readOnly: false,
    dateLabel: formatDateTime(note.updatedAt)
      ? `保存于 ${formatDateTime(note.updatedAt)}`
      : "保存时间未记录",
    time: parseTime(note.updatedAt)?.getTime() ?? 0,
    markdown,
    text,
    preview: summaryPreview(markdown, 160),
    tags: [],
    notices: [],
    provenance: [],
    images: [],
    characters: text.length,
    contentSha256: "",
  };
}

function unique(cards: NoteCard[]) {
  const seen = new Set<string>();
  return cards
    .filter((card) => card.key && !seen.has(card.id) && !!seen.add(card.id))
    .sort((a, b) => b.time - a.time);
}

/**
 * The two kinds of notes of a paper, kept apart: Zotero's own notes (read-only here) and
 * workbench Markdown notes. A record appears once; equal titles do not merge anything.
 */
export function noteCards(detail: Row): {
  zotero: NoteCard[];
  workbench: NoteCard[];
} {
  return {
    zotero: unique(rows(detail?.zoteroNotes).map(zoteroCard)),
    workbench: unique(rows(detail?.workbenchNotes).map(workbenchCard)),
  };
}

function terms(query: string) {
  return query.toLowerCase().split(/\s+/).filter(Boolean);
}

/** Notes containing every word of the query in their title, text or tags. */
export function filterNotes(cards: NoteCard[], query: string) {
  const wanted = terms(query);
  if (!wanted.length) return cards;
  return cards.filter((card) => {
    const haystack = [card.title, card.text, card.tags.join(" ")]
      .join("\n")
      .toLowerCase();
    return wanted.every((term) => haystack.includes(term));
  });
}

/** The text around the first match of the query, for showing why a note was found. */
export function searchSnippet(text: string, query: string, radius = 60) {
  const lower = text.toLowerCase();
  let at = -1;
  let found = "";
  for (const term of terms(query)) {
    const index = lower.indexOf(term);
    if (index >= 0 && (at < 0 || index < at)) {
      at = index;
      found = term;
    }
  }
  if (at < 0) return undefined;
  const start = Math.max(0, at - radius);
  const end = Math.min(text.length, at + found.length + radius);
  const flat = (value: string) => value.replace(/\s+/g, " ");
  return {
    before: (start > 0 ? "…" : "") + flat(text.slice(start, at)),
    match: text.slice(at, at + found.length),
    after:
      flat(text.slice(at + found.length, end)) + (end < text.length ? "…" : ""),
  };
}

/* ------------------------------------------------------------------ B: quick view */

export type QuickAspectId =
  | "background"
  | "object"
  | "method"
  | "experiment"
  | "results"
  | "limitations"
  | "takeaways";

export const quickAspects: { id: QuickAspectId; label: string }[] = [
  { id: "background", label: "背景与核心问题" },
  { id: "object", label: "研究对象" },
  { id: "method", label: "方法与模型" },
  { id: "experiment", label: "实验 / 数据" },
  { id: "results", label: "主要结果" },
  { id: "limitations", label: "局限" },
  { id: "takeaways", label: "对后续研究有用的信息" },
];

type SummaryAspectId = QuickAspectId | "basic" | "overview" | "terms" | "sentence";
const detailedAspects: { id: SummaryAspectId; label: string; pattern: RegExp }[] = [
  { id: "basic", label: "基本信息", pattern: /^(?:论文)?基本信息$/ },
  { id: "overview", label: "整体概括", pattern: /^(?:论文)?整体(?:概括|概述)$/ },
  { id: "method", label: "方法", pattern: /^(?:研究|论文)?方法$/ },
  { id: "experiment", label: "实验设置", pattern: /^实验(?:设置|设计)$/ },
  { id: "results", label: "结果分析", pattern: /^结果(?:分析|与分析)$/ },
  { id: "limitations", label: "局限", pattern: /^(?:研究|论文)?局限(?:性)?$/ },
  { id: "takeaways", label: "启发", pattern: /^(?:研究|论文)?(?:启发|启示)$/ },
  { id: "terms", label: "术语", pattern: /^(?:关键|核心)?术语(?:解释|表)?$/ },
  { id: "sentence", label: "一句话", pattern: /^一句话(?:总结|概括)?$/ },
];
function detailedHeading(heading: string) {
  return plainInline(heading).replace(/^\s*(?:[一二三四五六七八九十0-9０-９]+[.、．)）:：\s]+)+/, "")
    .replace(/[（(][^()（）]*[)）]\s*$/, "").replace(/[：:]\s*$/, "").trim();
}

// Checked in this order: a heading such as "实验结果与分析" is about results, and
// "结论、贡献与局限" is first of all where the limitations are.
const aspectPatterns: [QuickAspectId, RegExp][] = [
  [
    "limitations",
    /局限|不足|缺点|缺陷|limitation|weakness|shortcoming|caveat|threats? to validity/i,
  ],
  [
    "takeaways",
    /启发|启示|借鉴|可复用|后续|未来工作|下一步|展望|建议|future work|future direction|implication|takeaway|outlook|lessons?/i,
  ],
  [
    "results",
    /结果|发现|结论|贡献|成果|性能|result|finding|conclusion|contribution|performance/i,
  ],
  [
    "experiment",
    /实验|数据|算例|案例|评估|评价指标|验证|仿真|experiment|dataset|data\b|evaluation|benchmark|setup|case stud|validation|simulation/i,
  ],
  [
    "method",
    /方法|模型|算法|框架|技术路线|公式|理论|推导|method|approach|model|algorithm|framework|architecture|formulation/i,
  ],
  [
    "object",
    /研究对象|对象|研究范围|适用范围|问题设定|研究内容|object|subject|scope|problem setting/i,
  ],
  [
    "background",
    /背景|动机|问题|现状|意义|引言|background|motivation|problem|introduction|context|research question|gap/i,
  ],
];

/** Aspects a heading speaks to, most specific first; empty when it names none of them. */
export function headingAspects(heading: string): QuickAspectId[] {
  return aspectPatterns
    .filter(([, pattern]) => pattern.test(heading))
    .map(([id]) => id);
}

export type SummarySection = {
  /** 1–6 for `#` headings, 7 for a bold lead-in such as `**方法**：`. */
  level: number;
  heading: string;
  /** Text directly under the heading, up to the next heading of any level. */
  body: string;
};

/**
 * Splits a summary into its sections. Headings inside code fences and display formulas are
 * text, not structure. A summary without `#` headings is split at bold lead-ins instead
 * (`**研究问题**：…`, `1. **方法**：…`), which is how short summaries are usually laid out.
 */
export function summarySections(markdown: string): {
  lead: string;
  sections: SummarySection[];
} {
  const lines = markdown.replace(/\r\n?/g, "\n").split("\n");
  const marks: {
    line: number;
    level: number;
    heading: string;
    rest: string;
  }[] = [];
  let fence = "";
  let math = false;
  lines.forEach((line, index) => {
    const fenced = line.match(/^\s{0,3}(`{3,}|~{3,})/);
    if (fenced && !math) {
      if (!fence) fence = fenced[1][0];
      else if (fenced[1][0] === fence) fence = "";
      return;
    }
    if (fence) return;
    if (/^\s*\$\$\s*$/.test(line)) {
      math = !math;
      return;
    }
    if (math) return;
    const heading = line.match(/^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/);
    if (heading && heading[2])
      marks.push({
        line: index,
        level: heading[1].length,
        heading: plainInline(heading[2]).trim(),
        rest: "",
      });
  });
  if (!marks.length) {
    fence = "";
    lines.forEach((line, index) => {
      const fenced = line.match(/^\s{0,3}(`{3,}|~{3,})/);
      if (fenced) {
        if (!fence) fence = fenced[1][0];
        else if (fenced[1][0] === fence) fence = "";
        return;
      }
      if (fence) return;
      const lead = line.match(
        /^\s{0,3}(?:[-*+]\s+|\d+[.)、]\s*)?\*\*([^*\n]{1,40}?)[:：]?\*\*\s*[:：]?\s*(.*)$/,
      );
      if (lead && lead[1].trim())
        marks.push({
          line: index,
          level: 7,
          heading: lead[1].trim(),
          rest: lead[2].replace(/^&#8203;/, "").trim(),
        });
    });
    // One or two bold phrases are emphasis, not a structure.
    if (marks.length < 3) marks.length = 0;
  }
  const first = marks.length ? marks[0].line : lines.length;
  const sections = marks.map((mark, index) => {
    const end = index + 1 < marks.length ? marks[index + 1].line : lines.length;
    const body = [mark.rest, ...lines.slice(mark.line + 1, end)]
      .join("\n")
      .trim();
    return { level: mark.level, heading: mark.heading, body };
  });
  return { lead: lines.slice(0, first).join("\n").trim(), sections };
}

export type QuickSource = {
  /** `summary:<id>` or `zotero-note:<KEY>`. */
  id: string;
  kind: "workbench-summary" | "zotero-plugin-note";
  /** "工作站总结" or "Zotero 插件笔记". */
  originLabel: string;
  title: string;
  /** What the summary was written from. `unverified`: the workbench cannot tell. */
  level: "fulltext" | "abstract" | "unverified";
  levelLabel: string;
  levelTone: Tone;
  /** Model, date and attachment, as far as they are recorded. */
  detail: string;
  /** What a reader must know before relying on it. Abstract-only comes first. */
  warnings: string[];
  /** The text of the summary. Notices about it are in `warnings`, not in the text. */
  markdown: string;
  /** Workbench note the summary was saved to, if any. */
  noteId: string;
  /** Zotero note key, when the source is a plugin note. */
  noteKey: string;
  attachmentKey: string;
  images: Row[];
  /** Changes when the text changes; pictures of a plugin note are read again then. */
  revision: string;
  time: number;
};

const levelLabels: Record<string, string> = {
  "fulltext-mineru": "全文（MinerU 解析）",
  "fulltext-pdf-text": "全文（PDF 文本层）",
  "metadata-abstract": "仅摘要",
};

function summarySource(
  summary: Row,
  attachments: AttachmentRow[],
): QuickSource | undefined {
  const markdown = typeof summary.markdown === "string" ? summary.markdown : "";
  const content =
    typeof summary.content === "string" && summary.content.trim()
      ? summary.content
      : markdown;
  if (!content.trim()) return undefined;
  const status = str(summary.status).toLowerCase();
  if (/^(failed|error|cancelled|canceled|running|pending|queued)$/.test(status))
    return undefined;
  const sourceLevel = str(summary.sourceLevel);
  const level: QuickSource["level"] = sourceLevel.startsWith("fulltext-")
    ? "fulltext"
    : sourceLevel === "metadata-abstract"
      ? "abstract"
      : "unverified";
  // The record may carry its own notices; they are used as they are. What must never be
  // missing is derived here as well: an abstract-level summary always says so first.
  const given = strings(summary.notices).map((notice) => notice.trim());
  const warnings: string[] = [];
  if (
    level === "abstract" &&
    !given.some((notice) => notice.startsWith("仅依据摘要"))
  )
    warnings.push(
      "仅依据摘要：这份总结只读取了文献库中的题录与摘要，没有读取全文，不能当作全文总结。",
    );
  if (level === "unverified")
    warnings.push("这份总结没有记录它读取的是全文还是摘要。");
  if (given.length) {
    warnings.push(...given);
    // The stable sort keeps every other notice in the order the record gave it.
    warnings.sort(
      (a, b) =>
        Number(b.startsWith("仅依据摘要")) - Number(a.startsWith("仅依据摘要")),
    );
  } else {
    if (
      status === "incomplete" ||
      status === "partial" ||
      status === "truncated"
    )
      warnings.push("不完整：模型输出在长度上限处被截断。");
    const coverage = (summary.coverage || {}) as Row;
    if (
      level === "fulltext" &&
      (coverage.truncated === true || coverage.partial === true)
    )
      warnings.push(
        str(summary.coverageText) ||
          "部分覆盖：全文按篇幅预算截取，部分章节只读取了开头。",
      );
  }
  const attachmentKey = str(summary.attachmentKey);
  const attachment = attachments.find((row) => row.key === attachmentKey);
  const template = str(summary.templateName);
  const version =
    typeof summary.version === "number" ? `第 ${summary.version} 版` : "";
  const at = formatDateTime(summary.updatedAt || summary.createdAt);
  return {
    id: "summary:" + str(summary.id),
    kind: "workbench-summary",
    originLabel: "工作站总结",
    title: [template || "AI 总结", version].filter(Boolean).join(" · "),
    level,
    levelLabel:
      levelLabels[sourceLevel] ||
      (level === "fulltext" ? "全文" : "来源层级未记录"),
    levelTone: level === "fulltext" ? "ok" : "warn",
    detail: [
      str(summary.model) && `模型 ${str(summary.model)}`,
      at && `生成于 ${at}`,
      attachment
        ? `附件：${attachment.label}`
        : attachmentKey
          ? `附件 ${attachmentKey}（已不在附件列表中）`
          : "",
      summary.edited === true ? "生成后经过人工编辑" : "",
    ]
      .filter(Boolean)
      .join(" · "),
    warnings,
    markdown: content,
    noteId: str(summary.noteId),
    noteKey: "",
    attachmentKey,
    images: [],
    revision: str(summary.updatedAt || summary.createdAt),
    time: parseTime(summary.updatedAt || summary.createdAt)?.getTime() ?? 0,
  };
}

function pluginSource(note: Row): QuickSource | undefined {
  const origin = (note.origin || {}) as Row;
  const markdown = typeof note.markdown === "string" ? note.markdown : "";
  if (origin.reusableAsSummary !== true || !markdown.trim()) return undefined;
  const generation = (origin.generation || {}) as Row;
  const at = formatDateTime(generation.generatedAt || note.dateModified);
  const warnings = [
    "由 Zotero 插件生成：工作站无法确认它读取的是全文还是摘要，也没有核对其中的页码与数值。",
  ];
  if (note.truncated === true)
    warnings.push("这条笔记超过 5 MB，只转换了开头部分。");
  return {
    id: "zotero-note:" + str(note.key),
    kind: "zotero-plugin-note",
    originLabel: "Zotero 插件笔记",
    title: str(note.title) || str(origin.label) || "AI 总结",
    level: "unverified",
    levelLabel: "依据未核实",
    levelTone: "warn",
    detail: [
      str(generation.tool) || "Zotero 插件",
      str(generation.model) && `模型 ${str(generation.model)}`,
      at && `生成于 ${at}`,
    ]
      .filter(Boolean)
      .join(" · "),
    warnings,
    markdown,
    noteId: "",
    noteKey: str(note.key),
    attachmentKey: "",
    images: rows(note.images),
    revision: str(note.contentSha256) || str(note.dateModified),
    time:
      parseTime(generation.generatedAt || note.dateModified)?.getTime() ?? 0,
  };
}

/**
 * Existing summaries that can stand in for a first reading, best first: a workbench summary
 * written from the full text, then a summary note of a Zotero plugin (what it read is not
 * known), then a workbench summary written from the abstract alone. Within a group the
 * newest complete one leads. Nothing is generated here.
 */
export function quickSources(detail: Row): QuickSource[] {
  const attachments = attachmentRows(detail);
  const group = (source: QuickSource) =>
    source.kind === "workbench-summary"
      ? source.level === "fulltext"
        ? 0
        : source.level === "abstract"
          ? 2
          : 3
      : 1;
  const incomplete = (source: QuickSource) =>
    source.warnings.some((warning) => warning.startsWith("不完整")) ? 1 : 0;
  const seen = new Set<string>();
  return [
    ...rows(detail?.summaries).map((summary) =>
      summarySource(summary, attachments),
    ),
    ...rows(detail?.zoteroNotes).map(pluginSource),
  ]
    .filter((source): source is QuickSource => !!source)
    .filter((source) => !seen.has(source.id) && !!seen.add(source.id))
    .sort(
      (a, b) =>
        group(a) - group(b) || incomplete(a) - incomplete(b) || b.time - a.time,
    );
}

export type QuickAspect = {
  id: SummaryAspectId;
  label: string;
  /** The sections of the summary that speak to this aspect; "" when it has none. */
  markdown: string;
  preview: string;
  /** Headings the text was taken from, so the reader can find it in the summary. */
  headings: string[];
  /** The aspect is covered inside the section shown under another aspect. */
  seeAlso: string;
};

export type QuickView = {
  sources: QuickSource[];
  selected?: QuickSource;
  aspects: QuickAspect[];
  /** At least one aspect was found in the selected summary. */
  structured: boolean;
  /** Generated notes that exist but were not used, with the reason. */
  skipped: { title: string; reason: string }[];
};

/**
 * The seven things a reader wants to know first, taken from an existing summary by its
 * headings. A part the summary does not have stays empty: nothing is inferred or written.
 */
export function quickView(detail: Row, sourceId?: string): QuickView {
  const sources = quickSources(detail);
  const selected =
    sources.find((source) => source.id === sourceId) || sources[0];
  const skipped = rows(detail?.zoteroNotes)
    .filter((note) => {
      const origin = (note.origin || {}) as Row;
      return (
        str(origin.kind) === "ai-summary-note" &&
        origin.reusableAsSummary !== true
      );
    })
    .map((note) => ({
      title: str(note.title) || "AI 总结",
      reason:
        strings(note.origin?.incompleteReasons).join("；") ||
        "插件标记为未完成",
    }));
  const empty = quickAspects.map((aspect) => ({
    ...aspect,
    markdown: "",
    preview: "",
    headings: [] as string[],
    seeAlso: "",
  }));
  if (!selected) return { sources, aspects: empty, structured: false, skipped };

  const { sections } = summarySections(selected.markdown);
  const detailedMatches = detailedAspects.filter(aspect => sections.some(section => aspect.pattern.test(detailedHeading(section.heading))));
  const detailed = detailedMatches.length >= 5 && detailedMatches.some(aspect => aspect.id === "basic") && detailedMatches.some(aspect => aspect.id === "overview");
  const chosenAspects = detailed ? detailedAspects.map(({ id, label }) => ({ id, label })) : quickAspects;
  const base = chosenAspects.map(aspect => ({ ...aspect, markdown: "", preview: "", headings: [] as string[], seeAlso: "" }));
  // The heading that names the document (the plugin's "AI 总结 - <title>", the paper title,
  // or the single top heading everything else hangs under) describes no aspect, even when
  // the title happens to contain a word such as "model".
  const paperTitle = str(detail?.paper?.title).toLowerCase().slice(0, 40);
  const namesDocument = (heading: string, index: number) =>
    /^ai\s*(总结|管家|精读|summary|deep reading)\s*[-–—:：]/i.test(heading) ||
    heading.length > 60 ||
    (paperTitle.length >= 12 && heading.toLowerCase().includes(paperTitle)) ||
    (index === 0 &&
      sections.length > 1 &&
      sections.slice(1).every((other) => other.level > sections[0].level));
  // Each section belongs to the aspect of its own heading, else to the one of the nearest
  // heading above it in the outline.
  const owners: (SummaryAspectId | undefined)[] = [];
  const own: (SummaryAspectId | undefined)[] = [];
  const also: SummaryAspectId[][] = [];
  const open: { level: number; owner?: SummaryAspectId }[] = [];
  sections.forEach((section, index) => {
    while (open.length && open[open.length - 1].level >= section.level)
      open.pop();
    const matched = namesDocument(section.heading, index)
      ? []
      : detailed
        ? detailedAspects.filter(aspect => aspect.pattern.test(detailedHeading(section.heading))).map(aspect => aspect.id)
        : headingAspects(section.heading);
    const inherited = open.length ? open[open.length - 1].owner : undefined;
    own[index] = matched[0];
    owners[index] = matched[0] ?? inherited;
    also[index] = matched.slice(1);
    open.push({ level: section.level, owner: owners[index] });
  });
  const aspects = base.map((aspect) => {
    const parts: string[] = [];
    const headings: string[] = [];
    sections.forEach((section, index) => {
      if (owners[index] !== aspect.id) return;
      // A parent that only holds sub-sections contributes its heading, not empty text.
      if (!section.body && section.level < 7) {
        if (own[index] === aspect.id) headings.push(section.heading);
        return;
      }
      headings.push(section.heading);
      parts.push(
        section.level >= 7
          ? `**${section.heading}**\n\n${section.body}`
          : `#### ${section.heading}\n\n${section.body}`,
      );
    });
    const markdown = parts.join("\n\n").trim();
    return {
      ...aspect,
      markdown,
      preview: summaryPreview(parts.map((part) => part.replace(/^.*\n\n/, "")).join(" ")),
      headings: [...new Set(headings)],
      seeAlso: "",
    };
  });
  for (const aspect of aspects) {
    if (aspect.markdown) continue;
    const holder = sections.findIndex((_, index) =>
      also[index].includes(aspect.id),
    );
    const owner = holder >= 0 ? owners[holder] : undefined;
    const target = aspects.find(
      (other) => other.id === owner && other.markdown,
    );
    if (target) aspect.seeAlso = target.label;
  }
  return {
    sources,
    selected,
    aspects,
    structured: aspects.some((aspect) => aspect.markdown),
    skipped,
  };
}

/* ---------------------------------------------------------------------- E: actions */

export type ReadTarget =
  | { kind: "open"; attachmentKey: string; label: string }
  | { kind: "choose"; label: string }
  | { kind: "none"; label: string; reason: string };

/** What the primary "read" button does. It names the attachment it will open. */
export function readTarget(detail: Row): ReadTarget {
  const choice = choiceView(detail);
  const list = attachmentRows(detail);
  if (choice.attachmentKey) {
    const row = list.find((item) => item.key === choice.attachmentKey);
    return {
      kind: "open",
      attachmentKey: choice.attachmentKey,
      label: `阅读${row?.role ? row.roleLabel : "原文"}`,
    };
  }
  if (choice.openable > 0) return { kind: "choose", label: "选择附件阅读" };
  return { kind: "none", label: "没有可阅读的 PDF", reason: choice.summary };
}
