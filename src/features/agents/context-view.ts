/**
 * What the interface says about a context record: for every source how it was read and what
 * to do when it could not be, for every passage where it is from and whether its page may
 * be followed, and notices about coverage, budget and degraded sources.
 *
 * Three rules shape the wording. An abstract is never called full text. A page that is not
 * confirmed for the current PDF is never offered as a jump. "Not found" is never turned
 * into "not reported".
 *
 * No JSX, React or Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";
import { projectReadEvidenceRecord } from "../projects/project-read-evidence.ts";
import type {
  AttachmentRef,
  ContextBundle,
  ContextItem,
  ContextSource,
} from "../../shared/contracts.ts";
import {
  applyPick,
  compactBundle,
  estimateTokens,
  excludeSource,
  restoreSource,
  type AgentContextValue,
  type ContextRecord,
  type CoreCall,
  type ExcludedSource,
  type ScopeOptions,
} from "./agent-context.ts";

export type Tone = "ok" | "info" | "warn" | "muted";

/** A next step offered for one source. The component decides how to carry it out. */
export type SourceAction =
  | { kind: "pick-attachment"; label: string; paperId: string }
  | { kind: "open-attachment"; label: string; ref: AttachmentRef }
  | { kind: "open-paper"; label: string; paperId: string }
  | { kind: "exclude"; label: string; target: ExcludedSource }
  | { kind: "exclude-always"; label: string; ref: AttachmentRef }
  | { kind: "restore"; label: string; target: ExcludedSource; by: "request" | "setting" };

export type PassageView = {
  /** S1, E1, D1 ...: what an answer cites. */
  reference: string;
  sourceKey: string;
  paperId: string;
  attachmentKey: string | null;
  section: string;
  /** "选区", "摘要", "表格" ...; empty for ordinary body text. */
  kindLabel: string;
  /** The aspect of the task this passage was retrieved for. */
  facetLabel: string;
  quote: string;
  /** Length of the passage as it was provided (the stored quote may be shorter). */
  characters: number;
  /** The stored quote is only the opening of the passage (older records). */
  shortened: boolean;
  /** "第 4 页", "解析页码 4（未核对）", "无页码" ... */
  pageLabel: string;
  /** Core's page status, and its short and long explanation. */
  pageStatus: string;
  pageStatusLabel: string;
  pageStatusDetail: string;
  /** True only when Core confirmed the page for the current PDF. */
  linkable: boolean;
  /** The confirmed physical page; null whenever `linkable` is false. */
  page: number | null;
  /** The page the parser states, when it is not confirmed for the current PDF. */
  parserPage: number | null;
  /** Parser, index version and where the wording of the quote comes from. */
  versionLabel: string;
};

export type SourceView = {
  key: string;
  paperId: string;
  attachmentKey: string | null;
  title: string;
  attachmentLabel: string;
  /** "首选附件", "唯一的 PDF", "本次指定"; empty when the scope named the attachment. */
  chosenByLabel: string;
  level: string;
  levelLabel: string;
  tone: Tone;
  /** Core's code for why the source is degraded; empty when it is read as full text. */
  cause: string;
  /** Core's code for how its passages were chosen. */
  retrieval: string;
  retrievalLabel: string;
  /** "纳入 4 段" and what the budget left out. */
  countLabel: string;
  included: number;
  omitted: number;
  /** One line on why the source is not read as full text, or was left out. */
  problem: string;
  /** Core's own explanation, for the details. */
  reason: string;
  /** Aspects of the task nothing was found for in this source. */
  missingFacets: string[];
  indexLabel: string;
  pageNote: string;
  /** PDFs to choose between when none was decided. */
  candidates: string[];
  excludedBy: "" | "request" | "setting";
  actions: SourceAction[];
  passages: PassageView[];
};

export type ContextNotice = {
  code: string;
  tone: Tone;
  text: string;
  /** A control the panel can offer next to the notice. */
  action?: "raise-budget" | "selection-only";
};

/** A section of a document that was read in part or not at all. */
export type SectionView = {
  sectionId: string;
  heading: string;
  state: "partial" | "unread";
  totalCharacters: number;
};

export type ContextView = {
  /** "4 段原文 · 1 篇文献", or what a scope check found. */
  headline: string;
  /** Budget accounting of the evidence; empty where no budget applies. */
  budgetLabel: string;
  /** Size of the whole prompt as reported by the runtime; empty before a preview. */
  promptLabel: string;
  /** How the passages were chosen: search terms and what was dropped as duplicate. */
  retrievalNote: string;
  sources: SourceView[];
  notices: ContextNotice[];
  /**
   * For a document read by section: the attachment and the sections that could be read in
   * depth. Back matter is not offered.
   */
  document?: { ref: AttachmentRef; title: string; sections: SectionView[] };
  totals: {
    sources: number;
    passages: number;
    papers: number;
    characters: number;
    maxCharacters: number;
    linkedPassages: number;
    unlinkedPassages: number;
    omittedPassages: number;
    abstractOnly: number;
    /** Rough token count of the provided text; models tokenise differently. */
    estimatedTokens: number;
  };
  /** A scope check: sources only, nothing retrieved. */
  sourcesOnly: boolean;
  /** Nothing was attached to the question. */
  empty: boolean;
};

const count = (value: number) => value.toLocaleString("en-US");
const day = (value: unknown) =>
  typeof value === "string" && /^\d{4}-\d{2}-\d{2}/.test(value) ? value.slice(0, 10) : "";
const flat = (value: unknown, length: number) => {
  const text = String(value ?? "").replace(/\s+/g, " ").trim();
  return text.length > length ? text.slice(0, length - 1) + "…" : text;
};

export function sourceKey(paperId: string, attachmentKey?: string | null): string {
  return `${paperId}::${attachmentKey ?? ""}`;
}
/** Unique per row: the selection is a source next to the attachment it was made in. */
function rowKey(source: Pick<ContextSource, "paperId" | "attachmentKey" | "level">): string {
  const key = sourceKey(source.paperId, source.attachmentKey);
  return String(source.level) === "user-selection" ? key + "::selection" : key;
}

export const levelText: Record<string, { label: string; tone: Tone }> = {
  "fulltext-mineru": { label: "可检索全文 · MinerU", tone: "ok" },
  "fulltext-pdf-text": { label: "可检索全文 · PDF 文本层", tone: "ok" },
  "metadata-abstract": { label: "仅摘要", tone: "warn" },
  "user-selection": { label: "阅读器选区", tone: "ok" },
  excluded: { label: "已排除", tone: "muted" },
  none: { label: "无可用内容", tone: "warn" },
};

/** How far a page can be trusted, by Core's `pageStatus`. Only the first four are links. */
export const pageStatusText: Record<string, { label: string; detail: string }> = {
  "pdf-text-layer": {
    label: "PDF 文本层页码",
    detail: "原文取自当前 PDF 的文本层，页码就是物理页。",
  },
  "pdf-text-verified": {
    label: "已与 PDF 核对",
    detail: "这段原文已在当前 PDF 的对应页找到。",
  },
  "parser-pages-consistent": {
    label: "解析页码已核对",
    detail: "该附件的解析页码已与当前 PDF 的文本逐页比对相符。",
  },
  "user-selection": {
    label: "阅读器选区",
    detail: "页码来自你在阅读器中选中文字的那一页。",
  },
  "parser-page-unverified": {
    label: "页码未核对",
    detail: "页码来自解析结果，尚未与当前 PDF 核对；在阅读器中打开该附件后会自动核对。",
  },
  "page-count-mismatch": {
    label: "页数不一致",
    detail: "解析结果的页数与当前 PDF 不同，解析页码不能用来定位。",
  },
  "cache-older-than-attachment": {
    label: "解析早于文件修改",
    detail: "附件文件在解析之后被修改过，解析页码不再可信。",
  },
  "pdf-text-mismatch": {
    label: "页码与 PDF 不符",
    detail: "这些段落在当前 PDF 中位于其他页，解析页码不用来定位。",
  },
  "legacy-index-attachment-unconfirmed": {
    label: "旧索引",
    detail: "索引建立时还没有记录附件，无法确认页码属于哪个 PDF。",
  },
  "metadata-abstract": {
    label: "摘要，无页码",
    detail: "这是文献库中的摘要，不对应 PDF 的某一页。",
  },
  unknown: { label: "页码未知", detail: "解析结果没有给出这段原文的页码。" },
};
/** Statuses under which the parser's page is known not to fit the current PDF. */
const withheldPages = ["page-count-mismatch", "cache-older-than-attachment", "pdf-text-mismatch"];

const retrievalText: Record<string, string> = {
  "lexical-bm25": "按问题检索（关键词匹配）",
  "structure-fallback": "没有关键词命中，取各主要章节的开头",
  "no-passages": "索引中没有可用片段",
  "no-match": "没有检出相关原文",
  "user-selection": "你选中的原文",
  "document-sections": "按章节读取",
};

const kindText: Record<string, string> = {
  selection: "选区",
  abstract: "摘要",
  table: "表格",
  equation: "公式",
  figure: "图注",
  code: "代码",
  footnote: "脚注",
  reference: "参考文献",
};

const parserText: Record<string, string> = {
  "mineru-content-list": "MinerU 解析（结构化）",
  "mineru-markdown": "MinerU 解析（Markdown）",
  "pdfjs-text": "PDF 文本层",
};

const quoteSourceText: Record<string, string> = {
  "pdf-text-layer": "措辞取自当前 PDF 的文本层",
  "pdf-text-layer-previous-file": "措辞取自旧版 PDF 的文本层",
  parser: "措辞取自解析结果",
};

const chosenByText: Record<string, string> = {
  request: "本次指定",
  preferred: "首选附件",
  "only-pdf": "唯一的 PDF",
  "only-available-pdf": "唯一已下载的 PDF",
};

/** One line per cause Core reports for a source that is not read as full text. */
function problemOf(source: ContextSource): string {
  const candidates = Array.isArray(source.candidates) ? source.candidates.length : 0;
  switch (String(source.cause ?? "")) {
    case "attachment-ambiguous":
      return `有 ${candidates || "多"} 个 PDF，还没有选定用哪一个`;
    case "attachment-preferred-unavailable":
      return "首选附件现在不可用";
    case "attachment-not-found":
      return "指定的附件已不在这篇文献中";
    case "attachment-not-pdf":
      return "指定的附件不是 PDF";
    case "attachment-file-missing":
      return "PDF 文件没有下载到本机";
    case "no-pdf-attachment":
      return "没有 PDF 附件";
    case "attachment-lookup-failed":
      return "读不到附件列表";
    case "no-fulltext-index":
      return "还没有全文索引";
    case "text-index-stale":
      return "PDF 已更换，文本索引需要更新";
    case "paper-not-found":
      return "工作站里没有这篇文献的记录";
    case "excluded":
      return source.excludedBy === "setting" ? "已在附件设置中排除" : "本次已排除";
    default:
      return "";
  }
}

function passageView(item: ContextItem, key: string): PassageView {
  const level = String(item.level ?? "");
  const status = String(item.pageStatus ?? "unknown");
  const page = typeof item.page === "number" && item.page > 0 ? item.page : null;
  const stated =
    typeof item.parserPage === "number" && item.parserPage > 0 ? item.parserPage : page;
  const linkable = item.pageLinkable === true && page !== null;
  const statusText = pageStatusText[status] ?? pageStatusText.unknown;
  let pageLabel: string;
  if (linkable) pageLabel = `第 ${page} 页`;
  else if (level === "metadata-abstract") pageLabel = "无页码";
  else if (!stated) pageLabel = "页码未知";
  else if (withheldPages.includes(status)) pageLabel = `解析页码 ${stated}（不适用于当前 PDF）`;
  else pageLabel = `解析页码 ${stated}（未核对）`;
  const cache: Row = item.cache ?? {};
  const version = [
    parserText[String(item.parserVersion ?? "")],
    typeof cache.fingerprint === "string" && cache.fingerprint
      ? `索引 ${cache.fingerprint.slice(0, 8)}`
      : "",
    day(cache.indexedAt) ? `建于 ${day(cache.indexedAt)}` : "",
    quoteSourceText[String(item.quoteSource ?? "")],
  ].filter(Boolean);
  const quote = String(item.quote ?? "");
  return {
    reference: String(item.reference ?? ""),
    sourceKey: key,
    paperId: item.paperId,
    attachmentKey: item.attachmentKey ?? null,
    section: flat(item.section, 80),
    kindLabel: kindText[String(item.kind ?? "")] ?? "",
    facetLabel: flat(item.facetLabel, 24),
    quote,
    characters: Number(item.quoteCharacters) || quote.length,
    shortened: item.quoteShortened === true,
    pageLabel,
    pageStatus: status,
    pageStatusLabel: statusText.label,
    pageStatusDetail: statusText.detail,
    linkable,
    page: linkable ? page : null,
    parserPage: linkable ? null : stated,
    versionLabel: version.join(" · "),
  };
}

function indexLabel(source: ContextSource): string {
  const index: Row = source.index ?? {};
  const parser = parserText[String(index.parser ?? "")];
  if (!parser) return "";
  return [
    parser,
    day(index.parsedAt) ? `解析于 ${day(index.parsedAt)}` : "",
    typeof index.fingerprint === "string" && index.fingerprint
      ? `索引 ${index.fingerprint.slice(0, 8)}${day(index.indexedAt) ? `（${day(index.indexedAt)}）` : ""}`
      : "",
    Number(index.chunks) > 0 ? `共 ${count(Number(index.chunks))} 段` : "",
  ]
    .filter(Boolean)
    .join(" · ");
}

function actionsOf(
  source: ContextSource,
  excludedBy: "" | "request" | "setting",
): SourceAction[] {
  const actions: SourceAction[] = [];
  const paperId = source.paperId;
  const level = String(source.level);
  const ref: AttachmentRef | undefined = source.attachmentKey
    ? { paperId, attachmentKey: source.attachmentKey }
    : undefined;
  const target: ExcludedSource = ref
    ? { ...ref, title: source.title }
    : { paperId, title: source.title };
  if (level === "user-selection") return actions;
  if (excludedBy) {
    actions.push({ kind: "restore", label: "恢复使用", target, by: excludedBy });
    return actions;
  }
  switch (String(source.cause ?? "")) {
    case "attachment-ambiguous":
    case "attachment-preferred-unavailable":
    case "attachment-not-found":
    case "attachment-not-pdf":
      actions.push({ kind: "pick-attachment", label: "选择附件", paperId });
      break;
    case "no-fulltext-index":
      if (ref) actions.push({ kind: "open-attachment", label: "在阅读器中打开以建立文本索引", ref });
      actions.push({ kind: "open-paper", label: "在文献详情中读取解析缓存", paperId });
      break;
    case "text-index-stale":
      if (ref) actions.push({ kind: "open-attachment", label: "重新打开附件以更新索引", ref });
      break;
    case "attachment-file-missing":
    case "no-pdf-attachment":
    case "attachment-lookup-failed":
      actions.push({ kind: "open-paper", label: "打开文献详情", paperId });
      break;
    case "paper-not-found":
      return actions;
    default:
      if (ref && level.startsWith("fulltext"))
        actions.push({ kind: "open-attachment", label: "打开附件", ref });
  }
  actions.push({ kind: "exclude", label: "本次不使用", target });
  if (ref && level.startsWith("fulltext"))
    actions.push({ kind: "exclude-always", label: "始终不用于 AI", ref });
  return actions;
}

function sourceView(
  source: ContextSource,
  passages: PassageView[],
  context: ContextBundle,
): SourceView {
  const level = String(source.level);
  const included = Number(source.included) || 0;
  const omitted = Number(source.omitted) || 0;
  const checking = context.sourcesOnly === true;
  const excludedBy: SourceView["excludedBy"] =
    level === "excluded" ? (source.excludedBy === "setting" ? "setting" : "request") : "";
  const facets: Row[] = Array.isArray(context.retrieval?.facets) ? context.retrieval.facets : [];
  const missing = (Array.isArray(source.facetsMissing) ? source.facetsMissing : []).map(
    (id: string) => String(facets.find((facet) => facet.id === id)?.label || id),
  );
  const index: Row = source.index ?? {};
  const pageStatus = pageStatusText[String(index.pageStatus ?? "")];
  let countLabel: string;
  if (level === "user-selection") countLabel = `选中 ${included} 段`;
  else if (checking || level === "excluded") countLabel = "";
  else if (level === "metadata-abstract")
    countLabel = included ? "纳入摘要" : omitted ? "摘要未提供" : "未纳入";
  else if (level === "none") countLabel = "未纳入";
  else countLabel = `纳入 ${included} 段` + (omitted ? `，另有 ${omitted} 段未提供` : "");
  return {
    key: rowKey(source),
    paperId: source.paperId,
    attachmentKey: source.attachmentKey ?? null,
    title: flat(source.title, 120) || source.paperId,
    attachmentLabel: flat(source.attachmentLabel, 60),
    chosenByLabel: chosenByText[String(source.attachmentChosenBy ?? "")] ?? "",
    level,
    levelLabel: (levelText[level] ?? levelText.none).label,
    tone: (levelText[level] ?? levelText.none).tone,
    cause: String(source.cause ?? ""),
    retrieval: String(source.retrieval ?? ""),
    retrievalLabel:
      retrievalText[String(source.retrieval ?? "")] ??
      (level === "metadata-abstract" && !checking ? "使用文献库中的摘要" : ""),
    countLabel,
    included,
    omitted,
    problem: problemOf(source),
    reason: String(source.reason ?? ""),
    missingFacets: missing,
    indexLabel: indexLabel(source),
    pageNote: level.startsWith("fulltext") && pageStatus ? pageStatus.detail : "",
    candidates: (Array.isArray(source.candidates) ? source.candidates : []).map((candidate: Row) =>
      flat(candidate.title || candidate.filename || candidate.key, 60),
    ),
    excludedBy,
    actions: actionsOf(source, excludedBy),
    passages,
  };
}

function noticesOf(
  context: ContextBundle,
  sources: SourceView[],
  totals: ContextView["totals"],
): ContextNotice[] {
  const notices: ContextNotice[] = [];
  const coverage: Row = context.coverage ?? {};
  const scope: Row = context.scope ?? {};
  const checking = context.sourcesOnly === true;
  const scopeSources = sources.filter((source) => source.level !== "user-selection");
  const passages = sources.flatMap((source) => source.passages);
  const push = (code: string, tone: Tone, text: string, action?: ContextNotice["action"]) =>
    notices.push(action ? { code, tone, text, action } : { code, tone, text });

  const zotero: Row = context.zotero ?? {};
  const listedFromCache = (context.warnings ?? []).some(
    (warning) => warning.collectionKey || warning.scope === "collections",
  );
  if (zotero.offline === true) {
    const since = day(zotero.oldestCachedAt);
    push(
      "zotero-offline",
      "warn",
      `Zotero 没有连接：${listedFromCache ? "分类中的文献列表和" : ""}附件列表来自工作站缓存${since ? `（最早为 ${since}）` : ""}。已建索引的全文照常可用，但 Zotero 里新增、删除或更换的内容不会反映出来。连接 Zotero 后重新预览即可更新。`,
    );
  } else if (listedFromCache)
    push(
      "listing-from-cache",
      "warn",
      "分类中的文献列表来自工作站缓存，可能不是 Zotero 的当前内容。",
    );
  const undecided = scopeSources.filter((source) => source.cause === "attachment-ambiguous").length;
  if (undecided)
    push(
      "attachment-undecided",
      "warn",
      `${undecided} 篇文献有多个 PDF 而没有选定用哪一个，没有读取它们的全文。为它们选择附件后即可读取。`,
    );
  if (totals.abstractOnly)
    push(
      "abstract-only",
      "warn",
      checking
        ? `${totals.abstractOnly} 篇文献提问时只能提供文献库里的摘要。摘要不是全文依据。`
        : `${totals.abstractOnly} 篇文献本次只提供了文献库里的摘要。摘要不是全文依据：回答中依据它们的内容会注明“仅依据摘要”。`,
    );
  const unavailable = Number(coverage.unavailable) || 0;
  if (unavailable)
    push("unavailable", "warn", `${unavailable} 篇文献既没有可用全文也没有摘要，没有纳入。`);
  if (totals.omittedPassages) {
    const touched = Array.isArray(context.omittedSources) ? context.omittedSources.length : 0;
    // An abstract that did not fit is an abstract, not a passage of the paper.
    const abstracts = Math.min(
      totals.omittedPassages,
      scopeSources
        .filter((source) => source.level === "metadata-abstract")
        .reduce((sum, source) => sum + source.omitted, 0),
    );
    const passages = totals.omittedPassages - abstracts;
    const what = [passages ? `${passages} 段原文` : "", abstracts ? `${abstracts} 篇摘要` : ""]
      .filter(Boolean)
      .join("和 ");
    const how = [
      passages ? "每个来源先各取一段，再依次补充，所以被省略的是排序靠后的段落。" : "",
      abstracts ? "摘要排在全文片段之后纳入，预算用完后的摘要没有提供。" : "",
    ].join("");
    push(
      "budget-cut",
      "warn",
      `受字符预算限制，省略了 ${what}${touched ? `（涉及 ${touched} 个来源）` : ""}。${how}可以提高预算或缩小范围。`,
      "raise-budget",
    );
  }
  if (!checking) {
    const silent = scopeSources.filter(
      (source) => source.level.startsWith("fulltext") && source.included === 0 && !source.omitted,
    ).length;
    if (silent)
      push(
        "nothing-found",
        "info",
        `${silent} 个来源有全文，但没有检出与问题相关的原文。没有检出不等于论文没有报告。`,
      );
    const fallback = scopeSources.filter((source) => source.retrieval === "structure-fallback").length;
    if (fallback)
      push(
        "structure-fallback",
        "info",
        `${fallback} 个来源没有关键词命中，提供的是各主要章节的开头段落。全文为英文时，在问题中写出英文术语可以检索得更准。`,
      );
  }
  if (scope.truncated === true)
    push(
      "scope-truncated",
      "warn",
      `范围内的文献超过 ${count(Number(scope.limit) || 300)} 篇，只考虑了其中 ${count(Number(scope.considered) || 0)} 篇。请缩小范围。`,
    );
  const onDemandLimit = Number(scope.indexOnDemandLimit) || 60;
  if (
    scope.indexedOnDemand === false &&
    (scope.kind === "collection" || scope.kind === "papers") &&
    Number(scope.considered) > onDemandLimit
  )
    push(
      "index-not-on-demand",
      "info",
      `范围内有 ${count(Number(scope.considered))} 篇文献。超过 ${onDemandLimit} 篇时不会逐篇建立索引，只使用已有的索引；没有索引的文献只有摘要。`,
    );
  if (scope.kind === "library" && scope.note) push("library-scope", "info", `${scope.note}。`);
  if (!checking) {
    const unverified = passages.filter(
      (passage) =>
        !passage.linkable && passage.parserPage !== null && !withheldPages.includes(passage.pageStatus),
    ).length;
    if (unverified)
      push(
        "pages-unverified",
        "info",
        `${unverified} 段原文的页码还没有与当前 PDF 核对：回答可以引用它们，但不会生成页码跳转。在阅读器中打开对应附件即可完成核对。`,
      );
    const withheld = passages.filter((passage) => withheldPages.includes(passage.pageStatus)).length;
    if (withheld)
      push(
        "pages-withheld",
        "warn",
        `${withheld} 段原文的解析页码不适用于当前 PDF（解析结果可能来自文件的另一个版本），只提供文字，不生成页码跳转。`,
      );
  }
  const facets: Row[] = Array.isArray(context.retrieval?.facets) ? context.retrieval.facets : [];
  const unsearchable = facets
    .filter((facet) => !Array.isArray(facet.terms) || !facet.terms.length)
    .map((facet) => String(facet.label || facet.id));
  if (unsearchable.length)
    push(
      "facet-without-terms",
      "info",
      `要点“${unsearchable.join("”“")}”没有可用的检索词，没有单独检索。全文为英文时请补充英文关键词。`,
    );
  const document: Row | undefined = context.document;
  if (document?.truncated === true)
    push(
      "document-truncated",
      "info",
      `这篇文献正文约 ${count(Number(document.totalCharacters) || 0)} 字符，按章节读取了 ${count(Number(document.characters) || 0)} 字符；${Number(document.sectionsIncomplete) || 0} 个章节只读取了开头。没有读到的内容不能当作论文没有写。`,
      "raise-budget",
    );
  const selection = context.items.find((item) => String(item.level) === "user-selection");
  if (selection && !selection.attachmentKey && !String(selection.paperId).startsWith("local-pdf-"))
    push(
      "selection-without-attachment",
      "warn",
      "选区没有记录它来自哪个附件，页码链接不会指定附件；这篇文献打开了多个 PDF 时需要你确认。",
    );
  if (context.storedShortened === true)
    push(
      "stored-shortened",
      "muted",
      "这条较早的记录只保存了每段原文的开头，来源、章节与页码完整保留。",
    );
  return notices;
}

/** Everything the interface shows for one record. */
export function describeContext(record: ContextRecord): ContextView {
  record = projectReadEvidenceRecord(record);
  const context = record.context ? compactBundle(record.context) : undefined;
  const totals = {
    sources: 0,
    passages: 0,
    papers: 0,
    characters: 0,
    maxCharacters: 0,
    linkedPassages: 0,
    unlinkedPassages: 0,
    omittedPassages: 0,
    abstractOnly: 0,
    estimatedTokens: 0,
  };
  const receipt = record.receipt;
  const promptLabel = receipt
    ? `整条提问 ${count(receipt.promptCharacters)} 字符${receipt.evidenceCharacters ? `，其中资料 ${count(receipt.evidenceCharacters)}` : ""}（${receipt.sentAt ? "已发送" : "预览"}）`
    : "";
  if (!context)
    return {
      headline: "本次没有附加文献资料",
      budgetLabel: "",
      promptLabel,
      retrievalNote: "",
      sources: [],
      notices: [],
      totals,
      sourcesOnly: false,
      empty: true,
    };
  // Passages are attached to the source they were read from. An abstract carries no
  // attachment key, so it belongs to the abstract-level source of its paper.
  const rows = context.sources.map((source) => ({ source, passages: [] as PassageView[] }));
  const orphans: Array<{ item: ContextItem; view: PassageView }> = [];
  for (const item of context.items) {
    const level = String(item.level ?? "");
    const samePaper = rows.filter(({ source }) => source.paperId === item.paperId);
    const row =
      level === "user-selection"
        ? samePaper.find(({ source }) => String(source.level) === "user-selection")
        : level === "metadata-abstract"
          ? samePaper.find(({ source }) => String(source.level) === "metadata-abstract")
          : samePaper.find(
              ({ source }) =>
                String(source.level) !== "user-selection" &&
                (source.attachmentKey ?? null) === (item.attachmentKey ?? null),
            );
    const view = passageView(
      item,
      row
        ? rowKey(row.source)
        : rowKey({
            paperId: item.paperId,
            attachmentKey: item.attachmentKey ?? null,
            level: (item.level ?? "none") as ContextSource["level"],
          }),
    );
    if (row) row.passages.push(view);
    else orphans.push({ item, view });
  }
  const sources = rows.map(({ source, passages }) => sourceView(source, passages, context));
  // Passages without a source row (contexts built before sources were reported).
  for (const { item, view } of orphans) {
    const known = sources.find((source) => source.key === view.sourceKey);
    if (known) {
      known.passages.push(view);
      known.included = known.passages.length;
      known.countLabel = `纳入 ${known.included} 段`;
      continue;
    }
    sources.push(
      sourceView(
        {
          paperId: item.paperId,
          title: item.paperTitle,
          attachmentKey: item.attachmentKey ?? null,
          attachmentLabel: item.attachmentLabel,
          level: (item.level ?? "none") as ContextSource["level"],
          included: 1,
        },
        [view],
        context,
      ),
    );
  }
  const all = sources.flatMap((source) => source.passages);
  const levelOf = (passage: PassageView) =>
    sources.find((source) => source.key === passage.sourceKey)?.level ?? "";
  totals.sources = sources.filter((source) => source.level !== "user-selection").length;
  totals.passages = all.length;
  totals.papers = new Set(all.map((passage) => passage.paperId)).size;
  totals.characters = context.characters;
  totals.maxCharacters = context.maxCharacters;
  totals.linkedPassages = all.filter((passage) => passage.linkable).length;
  totals.unlinkedPassages = all.length - totals.linkedPassages;
  totals.omittedPassages = context.omitted.length;
  totals.abstractOnly = Number(context.coverage?.abstractOnly) || 0;
  totals.estimatedTokens = all.reduce((sum, passage) => sum + estimateTokens(passage.quote), 0);

  const coverage: Row = context.coverage ?? {};
  const sourcesOnly = context.sourcesOnly === true;
  const selected = all.filter((passage) => levelOf(passage) === "user-selection").length;
  const abstracts = all.filter((passage) => levelOf(passage) === "metadata-abstract").length;
  const body = all.length - selected - abstracts;
  let headline: string;
  if (sourcesOnly) {
    const parts = [
      `${Number(coverage.fullText) || 0} 个可读全文`,
      totals.abstractOnly ? `${totals.abstractOnly} 个只有摘要` : "",
      Number(coverage.unavailable) ? `${coverage.unavailable} 个没有可用内容` : "",
      Number(coverage.excluded) ? `${coverage.excluded} 个已排除` : "",
    ].filter(Boolean);
    headline = `范围内 ${totals.sources} 个来源：${parts.join("，")}`;
  } else if (!all.length) headline = "没有可提供的原文";
  else {
    // An abstract is counted as an abstract, never as a passage of the paper.
    const parts = [
      selected ? `选区 ${selected} 段` : "",
      body ? (context.document ? `按章节读取 ${body} 段` : `${body} 段原文`) : "",
      abstracts ? `${abstracts} 篇摘要` : "",
    ].filter(Boolean);
    headline = `${parts.join(" + ")} · ${totals.papers} 篇文献`;
  }

  const retrieval: Row = context.retrieval ?? {};
  const terms: string[] = Array.isArray(retrieval.terms) ? retrieval.terms : [];
  const facets: Row[] = Array.isArray(retrieval.facets) ? retrieval.facets : [];
  const retrievalNote = sourcesOnly
    ? ""
    : [
        facets.length
          ? `按 ${facets.length} 个要点分别检索：${facets.map((facet) => flat(facet.label || facet.id, 16)).join("、")}`
          : terms.length
            ? `检索词：${terms.slice(0, 12).join("、")}${terms.length > 12 ? " 等" : ""}`
            : "",
        // Every source gets one passage before any source gets a second one.
        totals.sources > 1 && Number(retrieval.perPaper)
          ? `每个来源最多 ${retrieval.perPaper} 段，逐个来源轮流纳入`
          : "",
        Number(retrieval.duplicatesDropped)
          ? `去掉了 ${retrieval.duplicatesDropped} 段重复或已被选区包含的原文`
          : "",
      ]
        .filter(Boolean)
        .join("；");
  let document: ContextView["document"];
  const read: Row | undefined = context.document;
  const reader = context.sources[0];
  if (read && reader?.attachmentKey && String(reader.level).startsWith("fulltext")) {
    const outline: Row[] = Array.isArray(read.sections) ? read.sections : [];
    document = {
      ref: { paperId: reader.paperId, attachmentKey: reader.attachmentKey },
      title: flat(reader.title, 120) || reader.paperId,
      sections: outline
        .filter((section) => section.reason !== "back-matter" && section.complete !== true && section.sectionId)
        .map((section) => ({
          sectionId: String(section.sectionId),
          heading: flat(section.heading, 80) || "（无标题）",
          state: section.included === true ? ("partial" as const) : ("unread" as const),
          totalCharacters: Number(section.totalCharacters) || 0,
        })),
    };
  }
  return {
    headline,
    // The selection is never cut, so a selection-only context has no budget to show.
    budgetLabel:
      !sourcesOnly && totals.maxCharacters && totals.sources
        ? `预算用量 ${count(totals.characters)} / ${count(totals.maxCharacters)} 字符`
        : "",
    promptLabel,
    retrievalNote,
    sources,
    notices: noticesOf(context, sources, totals),
    ...(document ? { document } : {}),
    totals,
    sourcesOnly,
    empty: false,
  };
}

export type MaterialCoverage = {
  linkedPapers: number;
  searchablePapers: number;
  providedTextPapers: number;
  abstractPapers: number;
  failedPapers: number;
  unprovidedPapers: number;
  checkedOnly: boolean;
  partial: boolean;
  detail: string;
};

/** Availability and actual provided evidence are separate, including in legacy records. */
export function materialCoverage(record: ContextRecord): MaterialCoverage {
  record = projectReadEvidenceRecord(record);
  const view = describeContext(record);
  const context = record.context;
  const linked = new Set(view.sources.map(source => source.paperId));
  if (record.scope?.kind === "attachment") linked.add(record.scope.paperId);
  if (record.scope?.kind === "papers")
    for (const item of record.scope.items) linked.add(typeof item === "string" ? item : item.paperId);
  const requested = Number(context?.scope?.requested) || 0;
  const linkedPapers = Math.max(linked.size, requested);
  const checkedOnly = view.sourcesOnly;
  const searchable = new Set(view.sources.filter(source => source.level.startsWith("fulltext") && !source.excludedBy).map(source => source.paperId));
  const budget = record.receipt?.readingBudget;
  const providedReferences = Array.isArray(budget?.providedReferences) ? new Set(budget.providedReferences) : undefined;
  const omittedReferences = new Set(budget?.omittedReferences || []);
  const provided = (context?.items || []).filter(item =>
    Boolean(item.quote?.trim()) && !omittedReferences.has(item.reference) && (!providedReferences || providedReferences.has(item.reference)));
  const providedPapers = new Set(provided.map(item => item.paperId));
  const providedTextPapers = checkedOnly ? 0 : new Set(provided
    .filter(item => String(item.level || "").startsWith("fulltext") && item.paperId)
    .map(item => item.paperId)).size;
  const abstracts = new Set(checkedOnly
    ? view.sources.filter(source => source.level === "metadata-abstract" && !source.excludedBy).map(source => source.paperId)
    : provided.filter(item => item.level === "metadata-abstract" || item.kind === "abstract").map(item => item.paperId));
  const failed = new Set(view.sources.filter(source => !source.excludedBy && (
    source.level === "none" || ["attachment-lookup-failed", "attachment-file-missing", "paper-not-found", "text-index-stale"].includes(source.cause)
  )).map(source => source.paperId));
  const usable = new Set(view.sources.filter(source => !source.excludedBy && !failed.has(source.paperId)).map(source => source.paperId));
  const unprovidedPapers = Math.max(0, linkedPapers - (checkedOnly ? usable.size : providedPapers.size));
  const fullTextProvided = provided.some(item => String(item.level || "").startsWith("fulltext"));
  const sections: Row[] = Array.isArray(context?.document?.sections) ? context!.document.sections : [];
  const bodySections = sections.filter(section => section.reason !== "back-matter" && section.role !== "back-matter");
  const wholeParsedBody = bodySections.length > 0 && bodySections.every(section => section.included === true && section.complete === true);
  const limited = Boolean(context?.partialCoverage || context?.scope?.truncated || context?.storedShortened || context?.document?.truncated || context?.omitted?.length || budget?.omittedPassages || omittedReferences.size || provided.some(item => item.quoteShortened === true) || unprovidedPapers);
  const partial = limited || (!checkedOnly && (abstracts.size > 0 || fullTextProvided && !wholeParsedBody || provided.length > 0 && !fullTextProvided));
  let detail: string;
  if (!context) detail = "本次未附加文献资料。";
  else if (checkedOnly) detail = "已检查资料可用性，尚未准备本次原文。";
  else if (!provided.length) detail = "本次没有可提供的原文，请检查来源与读取失败原因。";
  else if (fullTextProvided && (!wholeParsedBody || limited)) detail = "部分覆盖：本次提供相关原文片段，未覆盖全部正文；可查看实际资料与未提供的来源。";
  else if (fullTextProvided) detail = "已提供解析结果中的全部正文章节；解析结果的覆盖范围以来源记录为准。";
  else if (abstracts.size) detail = "本次仅提供摘要或选区，未读取文献全文。";
  else detail = "仅提供当前选区，未读取文献全文。";
  return { linkedPapers, searchablePapers: searchable.size, providedTextPapers, abstractPapers: abstracts.size, failedPapers: failed.size, unprovidedPapers, checkedOnly, partial, detail };
}

/** A compact, nontechnical summary; detailed accounting stays in advanced settings. */
export function summaryLine(record: ContextRecord): string {
  const view = describeContext(record);
  if (view.empty) return view.headline;
  const warnings = view.notices.filter((notice) => notice.tone === "warn").length;
  return [
    view.headline,
    materialCoverage(record).partial ? "部分覆盖" : "",
    warnings ? `${warnings} 项覆盖提示` : "",
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Problems that affect this answer's evidence, rather than ordinary cache or search details. */
export function answerEvidenceWarnings(record: ContextRecord): string[] {
  record = projectReadEvidenceRecord(record);
  if (record.context?.bundleKind === "project") {
    const context = record.context;
    const warnings: string[] = [];
    if (context.readingMode === "progressive" && !context.items.length) warnings.push("尚未取得本任务的资料正文，项目目录不能作为已读依据");
    const papers = context.items.filter(item => item.sourceKind === "paper");
    if (context.stats?.complete !== true) warnings.push("部分项目资料未完整提供");
    if (papers.some(item => withheldPages.includes(String(item.pageStatus)))) warnings.push("部分解析页码不适用于当前 PDF，无法回跳");
    else if (papers.some(item => item.level !== "metadata-abstract" && !item.pageLinkable)) warnings.push("部分文献原文页码未知或未核验，无法直接回跳");
    if (papers.some(item => item.level === "metadata-abstract")) warnings.push("部分依据仅来自文献摘要");
    if (context.sources.some(source => source.level === "none")) warnings.push("部分项目来源不可用，本轮未提供正文");
    return warnings;
  }
  const view = describeContext(record);
  const warnings = view.sources
    .filter((source) => source.problem && source.cause !== "excluded")
    .map((source) => source.problem);
  const passages = view.sources
    .filter((source) => source.level !== "metadata-abstract")
    .flatMap((source) => source.passages);
  if (passages.some((passage) => withheldPages.includes(passage.pageStatus)))
    warnings.push("部分解析页码不适用于当前 PDF，无法回跳");
  else if (passages.some((passage) => !passage.linkable))
    warnings.push("部分原文页码未知或未核验，无法直接回跳");
  if (view.sources.some((source) => source.level === "metadata-abstract" && source.included > 0))
    warnings.push("部分依据仅来自文献摘要");
  if (view.sources.some((source) => source.level === "none"))
    warnings.push("部分来源不可用，本轮未读取其全文");
  if (view.notices.some((notice) => notice.code === "selection-without-attachment"))
    warnings.push("选区未记录所属附件，来源需要确认");
  if (view.notices.some((notice) => notice.code === "scope-truncated"))
    warnings.push("部分文献超出范围上限，未纳入本轮资料");
  return [...new Set(warnings)];
}

/* ------------------------------------------------------------------ carrying out a step */

export type SourceActionDeps = {
  /** `call` of `src/shared/api`. */
  call: CoreCall;
  /** `host.pickAttachment`. */
  pickAttachment: (paperId: string, purpose: string) => Promise<AttachmentRef | null>;
  /**
   * The controls as they are when the step takes effect: a chooser may stay open for a
   * while, and what the user changed meanwhile must not be overwritten.
   */
  current: () => { value: AgentContextValue; options: ScopeOptions };
};

export type SourceActionOutcome = {
  /** The new state of the controls; absent when the step did not change it. */
  value?: AgentContextValue;
  /** A setting stored with the attachment changed: what is shown has to be read again. */
  settingChanged?: boolean;
  /** Confirmation for the status area. */
  notice?: string;
};

/**
 * Carries out a step that changes what the next question is given: choosing the PDF of a
 * paper, leaving a source out of this conversation or of every AI context, restoring it.
 * Opening an attachment or a paper is navigation and is left to the component.
 */
export async function performSourceAction(
  action: SourceAction,
  deps: SourceActionDeps,
  purpose = "用于询问 Agent",
): Promise<SourceActionOutcome> {
  const changed = (next: AgentContextValue, before: AgentContextValue): SourceActionOutcome =>
    next === before ? {} : { value: next };
  switch (action.kind) {
    case "pick-attachment": {
      const ref = await deps.pickAttachment(action.paperId, purpose);
      if (!ref) return {};
      const { value, options } = deps.current();
      return {
        value: applyPick(value, options, {
          paperId: action.paperId,
          attachmentKey: ref.attachmentKey,
        }),
      };
    }
    case "exclude": {
      const { value } = deps.current();
      return changed(excludeSource(value, action.target), value);
    }
    case "restore": {
      if (action.by === "request") {
        const { value } = deps.current();
        const next = restoreSource(value, action.target);
        return next.excluded.length === value.excluded.length ? {} : { value: next };
      }
      // Excluded by the attachment's own setting; a whole paper has no such setting.
      if (!action.target.attachmentKey) return {};
      await deps.call("attachments.set", {
        paperId: action.target.paperId,
        attachmentKey: action.target.attachmentKey,
        contextExcluded: false,
      });
      return { settingChanged: true, notice: "已恢复：这个附件可以再次用于 AI。" };
    }
    case "exclude-always":
      await deps.call("attachments.set", {
        paperId: action.ref.paperId,
        attachmentKey: action.ref.attachmentKey,
        contextExcluded: true,
      });
      return {
        settingChanged: true,
        notice: "这个附件不再用于 AI；可以在来源列表或文献详情中恢复。",
      };
    default:
      return {};
  }
}
