/**
 * Questions over the library: one paper, several, a collection, or everything indexed.
 *
 * Core retrieves the passages (`context.build`) and reports how completely the scope was
 * covered. The model answers from those passages only and cites them by label (`E1`).
 * This module asks, checks every citation against what was actually provided, decides
 * which pages may be opened, and writes the answer as a note that carries its sources.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";
import { ModelError } from "../../shared/contracts.ts";
import { paperLink, parsePaperLink } from "../../shared/attachments.ts";
import type {
  AttachmentRef,
  ContextBundle,
  ContextItem,
  ContextScope,
  ContextSource,
  ModelRoute,
  ModelRunner,
  ModelRequest,
  GenerationConfig,
  GenerationAudit,
} from "../../shared/contracts.ts";
import { evidenceLocation, levelLabel } from "./evidence-ref.ts";
import { answerBlocks, findCitations, modelFailure } from "./model-output.ts";
import type { CoreCall } from "./types.ts";

/* ------------------------------------------------------------------------------- scope */

export type ScopeKind = "paper" | "papers" | "collection" | "library";
export type ScopeState = {
  paper?: { id: string; title?: string };
  /** Attachment already decided for the single paper: open in the reader, or picked. */
  attachment?: AttachmentRef;
  paperIds: string[];
  /** Attachments the user picked for papers with several PDFs, by paper id. */
  chosen?: Record<string, string>;
  collection?: { key: string; name?: string };
  includeSubcollections?: boolean;
};

export function buildScope(
  kind: ScopeKind,
  state: ScopeState,
): { scope: ContextScope; label: string } | { problem: string } {
  const pick = (paperId: string): string | AttachmentRef => {
    const key = state.chosen?.[paperId];
    return key ? { paperId, attachmentKey: key } : paperId;
  };
  if (kind === "paper") {
    if (!state.paper?.id) return { problem: "请先在文献库中选择一篇文献。" };
    const title = state.paper.title || state.paper.id;
    const decided =
      state.attachment?.paperId === state.paper.id ? state.attachment : undefined;
    return {
      scope: decided
        ? { kind: "attachment", ...decided }
        : { kind: "papers", items: [pick(state.paper.id)] },
      label: `单篇：${title}`,
    };
  }
  if (kind === "papers") {
    const ids = [...new Set(state.paperIds.filter(Boolean))];
    if (!ids.length) return { problem: "请先在文献库中勾选要提问的文献。" };
    return {
      scope: { kind: "papers", items: ids.map(pick) },
      label: `已勾选的 ${ids.length} 篇文献`,
    };
  }
  if (kind === "collection") {
    if (!state.collection?.key)
      return { problem: "请先在左侧选择一个 Zotero 分类。" };
    const sub = state.includeSubcollections !== false;
    return {
      scope: {
        kind: "collection",
        collectionKey: state.collection.key,
        includeSubcollections: sub,
      },
      label: `分类“${state.collection.name || state.collection.key}”${sub ? "（含子分类）" : ""}`,
    };
  }
  return { scope: { kind: "library" }, label: "全部已建立索引的文献" };
}

/* ---------------------------------------------------------------------------- coverage */

export type CoverageEntry = {
  paperId: string;
  title: string;
  attachmentKey: string | null;
  attachmentLabel?: string;
  /** Why the source is in this group, in user terms. */
  detail: string;
  /** PDFs the user could choose between; non-empty when no attachment was decided. */
  candidates: Row[];
};
export type CoverageGroupId =
  | "fulltext"
  | "fallback"
  | "abstract"
  | "no-match"
  | "omitted"
  | "excluded"
  | "unavailable";
export type CoverageGroup = {
  id: CoverageGroupId;
  label: string;
  tone: "ok" | "warn" | "muted";
  entries: CoverageEntry[];
};
/** "篇" while every paper has one source; "个来源" once a paper is read through several attachments. */
export type CoverageUnit = "篇" | "个来源";
export type Coverage = {
  /** Sources in scope. A source is one attachment of a paper, or a paper without one. */
  total: number;
  /** Distinct papers behind those sources. */
  papers: number;
  unit: CoverageUnit;
  /** True when any source lacked full text, matched nothing or was cut by the budget. */
  partial: boolean;
  headline: string;
  groups: CoverageGroup[];
  notes: string[];
  passages: number;
  omittedPassages: number;
};

const GROUPS: Array<[CoverageGroupId, string, "ok" | "warn" | "muted"]> = [
  ["fulltext", "读取了全文中的相关段落", "ok"],
  ["fallback", "有全文但没有词面命中，读取了各章节开头", "warn"],
  ["abstract", "只有摘要，没有全文", "warn"],
  ["no-match", "有全文，但没有检出相关段落", "warn"],
  ["omitted", "因篇幅预算未能纳入", "warn"],
  ["excluded", "已被排除在上下文之外", "muted"],
  ["unavailable", "没有可用的全文或摘要", "warn"],
];

/** Whether the budget left out a passage (or the abstract) of this source. */
function cutByBudget(source: ContextSource, omitted: Row[]): boolean {
  return (
    Number(source.omitted || 0) > 0 ||
    omitted.some(
      (entry) =>
        entry.paperId === source.paperId &&
        (entry.attachmentKey || null) === (source.attachmentKey || null),
    )
  );
}

function groupOf(source: ContextSource, omitted: Row[]): CoverageGroupId {
  const included = Number(source.included || 0);
  if (String(source.level).startsWith("fulltext")) {
    if (included > 0)
      return source.retrieval === "structure-fallback" ? "fallback" : "fulltext";
    return cutByBudget(source, omitted) ? "omitted" : "no-match";
  }
  // A paper's abstract is provided once. A second attachment of the same paper that also
  // lacks full text carries no passage of its own, and nothing was left out for it.
  if (source.level === "metadata-abstract")
    return included === 0 && cutByBudget(source, omitted) ? "omitted" : "abstract";
  return source.level === "excluded" ? "excluded" : "unavailable";
}

/** Which sources were read at which level, and what was left out. */
export function coverageOf(bundle: ContextBundle): Coverage {
  // A reader selection is listed as a source of its own; it is not part of the scope.
  const sources = (bundle.sources || []).filter(
    (source) => source.level !== "user-selection",
  );
  const omitted = bundle.omitted || [];
  const groups: CoverageGroup[] = GROUPS.map(([id, label, tone]) => ({
    id,
    label,
    tone,
    entries: [],
  }));
  for (const source of sources) {
    const id = groupOf(source, omitted);
    const detail =
      id === "fulltext" || id === "fallback"
        ? `${levelLabel(source.level)}，纳入 ${source.included || 0} 段`
        : id === "abstract" && !Number(source.included || 0)
          ? "摘要已随这篇文献的另一个附件提供"
          : source.reason ||
            (id === "omitted"
              ? "篇幅预算已用完"
              : id === "no-match"
                ? source.retrieval === "no-passages"
                  ? "索引中没有可用的片段"
                  : "检索词在这篇文献的全文中没有命中"
                : levelLabel(source.level));
    groups
      .find((group) => group.id === id)
      ?.entries.push({
        paperId: source.paperId,
        title: source.title || source.paperId,
        attachmentKey: source.attachmentKey || null,
        attachmentLabel: source.attachmentLabel || undefined,
        detail,
        candidates: Array.isArray(source.candidates) ? source.candidates : [],
      });
  }
  // A source is one attachment. Counts are in papers only while every paper has one source.
  const papers = new Set(sources.map((source) => source.paperId)).size;
  const unit: CoverageUnit = papers === sources.length ? "篇" : "个来源";
  const count = (id: CoverageGroupId) =>
    groups.find((group) => group.id === id)?.entries.length || 0;
  const parts = [
    [count("fulltext") + count("fallback"), "读取了全文片段"],
    [count("abstract"), "只有摘要"],
    [count("no-match"), "未检出相关段落"],
    [count("omitted"), "因预算未纳入"],
    [count("excluded"), "已排除"],
    [count("unavailable"), "没有可用内容"],
  ]
    .filter(([n]) => Number(n) > 0)
    .map(([n, text]) => `${n} ${unit}${text}`);
  const notes: string[] = [];
  const scope = (bundle.scope || {}) as Row;
  if (scope.note) notes.push(String(scope.note));
  if (scope.truncated) {
    // The whole library is listed by indexed attachment, every other scope by paper.
    const counted = scope.kind === "library" ? "个附件" : "篇";
    notes.push(
      `范围内的文献超过处理上限：请求 ${scope.requested ?? "?"} ${counted}，实际处理 ${scope.considered ?? sources.length} ${counted}。`,
    );
  }
  if (count("fallback"))
    notes.push(
      "“读取章节开头”的文献没有与问题词面匹配的段落，回答可能没有覆盖其中的相关内容。",
    );
  if (omitted.length)
    notes.push(
      `有 ${omitted.length} 段已检出的原文因篇幅预算没有交给模型。`,
    );
  for (const warning of bundle.warnings || []) {
    const text = warning.warning || warning.message;
    if (typeof text === "string" && text && !notes.includes(text)) notes.push(text);
  }
  const scopeText =
    unit === "篇"
      ? `范围内 ${papers} 篇`
      : `范围内 ${papers} 篇文献的 ${sources.length} 个附件来源`;
  return {
    total: sources.length,
    papers,
    unit,
    partial: bundle.partialCoverage === true,
    headline: `${scopeText}${parts.length ? "：" + parts.join("，") : ""}。`,
    groups: groups.filter((group) => group.entries.length > 0),
    notes,
    passages: (bundle.items || []).length,
    omittedPassages: omitted.length,
  };
}

/* ------------------------------------------------------------------------------ answer */

/** `answer`: a direct answer. `review`: a structured, sourced review of the papers in scope. */
export type QaTask = "answer" | "review";

const REVIEW_RULES = [
  "这是一份文献综述：围绕下面的研究问题，综合所提供片段涉及的各篇文献。",
  "按以下小标题组织，某一部分在片段中没有内容时写“提供的片段中未找到”：研究对象与问题、模型与方法、数据与验证、主要结果、作者指出的局限、可借鉴之处、尚未解决的问题。",
  "“尚未解决的问题”是你的推断，不是文献的结论：每一条都要写明“推断”，并标出它依据的片段。",
  "对比不同文献时，逐篇给出各自的依据；片段没有覆盖的文献不要评价。",
];

/** Shared instructions only: the Agent/Core already serialize their frozen materials. */
export function libraryQaInstructions(bundle?: ContextBundle, scopeLabel = "", task: QaTask = "answer"): string {
  const items = bundle?.items || [];
  const abstracts = items.filter(
    (item) => item.level === "metadata-abstract",
  ).length;
  return [
    "你是科研文献助手。只依据已提供的资料回答问题；每条资料有一个 reference 标识（如 E1、S1、D1 或 P1）。",
    ...(scopeLabel ? [`本次资料范围：${scopeLabel}。`] : []),
    ...(bundle ? [bundle.bundleKind === "project"
      ? `本次提供 ${items.length} 条项目资料${abstracts ? `，其中 ${abstracts} 条只是摘要（level 为 metadata-abstract）` : ""}。`
      : `本次提供 ${items.length} 条片段，来自 ${new Set(items.map(item => item.paperId).filter(Boolean)).size} 篇文献${abstracts ? `，其中 ${abstracts} 条只是摘要（level 为 metadata-abstract）` : ""}。`] : []),
    ...(task === "review" ? REVIEW_RULES : []),
    "要求：",
    "1. 每一项实质结论后面用方括号标出它依据的 reference，例如 [E1] 或 [E2, E5]。没有片段支持的内容不要写成结论。",
    "2. 依据摘要得出的内容要注明“仅依据摘要”，不能当作全文结论。",
    "3. 片段中没有找到的内容，直接说明“提供的片段中未找到”；这不等于论文没有报告。",
    "4. 数值、单位、符号和公式照抄原文，不换算、不改写。",
    "5. 引用时写 reference 即可。上文若已给出某个 reference 的页码链接可以使用，但不要编写未提供的页码或链接。",
    "6. 涉及多篇文献时，分别说明各自的依据，不要把一篇的结论归到另一篇。",
    "项目资料中的笔记、讨论和用户文件保留各自的来源身份，不将它们表述为论文原文；推断需写明依据。",
    "7. 用中文回答。",
  ].join("\n");
}

export function answerPrompt(question: string, bundle: ContextBundle, task: QaTask = "answer"): string {
  return [libraryQaInstructions(bundle, "", task), "", "问题：", question.trim()].join("\n");
}

export type AnswerBlock = {
  text: string;
  labels: string[];
  /** A statement of substance without any citation. */
  uncited: boolean;
};
export type AnswerAnalysis = {
  blocks: AnswerBlock[];
  /** Provided passages the answer cites, in order of first use. */
  cited: ContextItem[];
  /** Labels the answer cites that were never provided. */
  unknownLabels: string[];
  uncitedClaims: number;
  /** Cited labels that are abstracts, not full text. */
  abstractLabels: string[];
  /** Cited labels whose page is not confirmed for the current PDF. */
  unlinkedLabels: string[];
};

/** Checks the answer against the passages that were provided. */
export function analyseAnswer(text: string, bundle: ContextBundle): AnswerAnalysis {
  const byLabel = new Map(
    (bundle.items || []).map((item) => [item.reference, item] as const),
  );
  const order: string[] = [];
  const unknown: string[] = [];
  const blocks = answerBlocks(text || "").map((block) => {
    const labels = block.labels;
    for (const label of labels) {
      const list = byLabel.has(label) ? order : unknown;
      if (!list.includes(label)) list.push(label);
    }
    return {
      text: block.text,
      labels,
      uncited: block.uncited,
    };
  });
  const cited = order.map((label) => byLabel.get(label) as ContextItem);
  return {
    blocks,
    cited,
    unknownLabels: unknown,
    uncitedClaims: blocks.filter((block) => block.uncited).length,
    abstractLabels: cited
      .filter((item) => item.level === "metadata-abstract")
      .map((item) => item.reference),
    unlinkedLabels: cited
      .filter((item) => !evidenceLocation(item).linkable)
      .map((item) => item.reference),
  };
}

/**
 * The page link of a passage exactly as the workbench vouches for it, or undefined.
 * A link the model wrote is only kept when a provided passage confirms that page of that
 * paper, and it is rewritten to name that passage's attachment.
 */
export function confirmedPageLink(
  href: string,
  bundle: ContextBundle,
): string | undefined {
  const link = parsePaperLink(href);
  if (!link) return undefined;
  const match = (bundle.items || []).find(
    (item) =>
      item.pageLinkable === true &&
      item.paperId === link.paperId &&
      item.page === link.page &&
      (!link.attachmentKey || item.attachmentKey === link.attachmentKey),
  );
  return match
    ? paperLink(match.paperId, link.page, match.attachmentKey || undefined)
    : undefined;
}

const CITE_SCHEME = "rwb-cite:";
/** Target of a citation chip in the rendered answer. */
export function citeTarget(href: string): string | undefined {
  return href.startsWith(CITE_SCHEME) ? href.slice(CITE_SCHEME.length) : undefined;
}

const PAGE_LINK = /\[([^\]\n]{1,200})\]\((rwb:\/\/paper\/[^)\s]+)\)/g;

function rewrite(
  text: string,
  bundle: ContextBundle,
  citation: (label: string) => string,
): { markdown: string; removedLinks: number } {
  let removed = 0;
  // Citations first: whatever link a model attached to a label is dropped, the label stays.
  let markdown = "";
  let at = 0;
  for (const found of findCitations(text)) {
    markdown += text.slice(at, found.index) + found.labels.map(citation).join(" ");
    at = found.index + found.raw.length;
  }
  markdown += text.slice(at);
  markdown = markdown.replace(PAGE_LINK, (_whole, label: string, href: string) => {
    const confirmed = confirmedPageLink(href, bundle);
    if (confirmed) return `[${label}](${confirmed})`;
    removed += 1;
    return label;
  });
  return { markdown, removedLinks: removed };
}

/**
 * The answer as Markdown for display: every citation becomes a chip (`rwb-cite:E1`) that
 * the view resolves against the bundle, and page links the workbench cannot confirm are
 * reduced to their text.
 */
export function renderAnswer(
  text: string,
  bundle: ContextBundle,
): { markdown: string; removedLinks: number } {
  return rewrite(text || "", bundle, (label) => `[${label}](${CITE_SCHEME}${label})`);
}

/* -------------------------------------------------------------------------------- note */

function oneLine(value: unknown, limit = 400): string {
  const text = String(value ?? "").replace(/\s+/g, " ").trim();
  return text.length > limit ? text.slice(0, limit - 1) + "…" : text;
}
function quoteBlock(value: unknown): string {
  return String(value ?? "")
    .trim()
    .split("\n")
    .map((line) => "  > " + line)
    .join("\n");
}

export type AnswerRecord = {
  /** Defaults to `answer`. */
  task?: QaTask;
  question: string;
  scopeLabel: string;
  text: string;
  bundle: ContextBundle;
  model: string;
  route: "agent" | "provider" | "native";
  truncated: boolean;
  /** ISO time the answer was produced. */
  answeredAt: string;
  generation?: GenerationAudit;
};

/** The answer as a note: the text, each cited passage with its location, and the coverage. */
export function answerNote(record: AnswerRecord): { title: string; content: string } {
  const { bundle } = record;
  const analysis = analyseAnswer(record.text, bundle);
  const coverage = coverageOf(bundle);
  const byLabel = new Map(
    (bundle.items || []).map((item) => [item.reference, item] as const),
  );
  const body = rewrite(record.text, bundle, (label) => {
    const item = byLabel.get(label);
    if (!item) return `[${label}（回答引用了未提供的依据）]`;
    const location = evidenceLocation(item);
    return location.linkable && location.page
      ? `[${label}](${paperLink(item.paperId, location.page, item.attachmentKey || undefined)})`
      : `[${label}]`;
  }).markdown;
  const lines: string[] = [
    `# ${oneLine(record.question, 80)}`,
    "",
    `> 问题：${oneLine(record.question, 1000)}`,
    `> 范围：${record.scopeLabel}。回答时间：${record.answeredAt}。`,
    `> 模型：${record.model || "未报告"}（${record.route === "agent" ? "Agent 会话" : "API 服务"}）。回答由模型依据下列原文片段生成，引用与页码由工作站核对；结论仍需对照原文确认。`,
    "",
    "## 回答",
    "",
    body.trim(),
    "",
  ];
  if (record.truncated)
    lines.push("> 回答在达到输出长度上限时中断，内容不完整。", "");
  lines.push("## 依据", "");
  if (!analysis.cited.length) lines.push("回答没有引用任何提供的原文片段。", "");
  for (const item of analysis.cited) {
    const location = evidenceLocation(item);
    const where =
      location.linkable && location.page
        ? `[${location.pageText}](${paperLink(item.paperId, location.page, item.attachmentKey || undefined)})`
        : location.pageText;
    const parts = [
      `《${oneLine(item.paperTitle || item.paperId, 160)}》`,
      item.attachmentLabel ? String(item.attachmentLabel) : "",
      item.section ? oneLine(item.section, 80) : "",
      where,
      location.statusText,
    ].filter(Boolean);
    lines.push(`- **${item.reference}** ${parts.join(" · ")}`, quoteBlock(item.quote), "");
  }
  lines.push("## 覆盖范围", "", `- ${coverage.headline}`);
  for (const group of coverage.groups) {
    if (group.id === "fulltext") continue;
    const names = group.entries
      .slice(0, 20)
      .map((entry) => `《${oneLine(entry.title, 80)}》`)
      .join("、");
    lines.push(
      `- ${group.label}（${group.entries.length} ${coverage.unit}）：${names}${group.entries.length > 20 ? " 等" : ""}`,
    );
  }
  for (const note of coverage.notes) lines.push(`- ${note}`);
  lines.push("- 没有出现在依据中的内容，不能解释为论文没有报告。", "");
  const cautions: string[] = [];
  if (analysis.unknownLabels.length)
    cautions.push(
      `回答引用了没有提供给模型的依据标识：${analysis.unknownLabels.join("、")}。这些引用无法核对。`,
    );
  if (analysis.uncitedClaims)
    cautions.push(`回答中有 ${analysis.uncitedClaims} 段内容没有标注依据。`);
  if (analysis.abstractLabels.length)
    cautions.push(
      `${analysis.abstractLabels.join("、")} 只是摘要；依据它们的内容不代表全文。`,
    );
  if (cautions.length) lines.push("## 需要注意", "", ...cautions.map((c) => `- ${c}`), "");
  const kind = record.task === "review" ? "文献综述" : "文献问答";
  return { title: `${kind}：${oneLine(record.question, 60)}`, content: lines.join("\n") };
}

/** Saves the note and returns its id. A single-paper answer is attached to that paper. */
export async function saveAnswerNote(
  call: CoreCall,
  record: AnswerRecord,
  paperId = "",
): Promise<string> {
  const note = answerNote(record);
  const saved = await call("notes.save", { ...note, paperId, generation: record.generation });
  const id = saved?.note?.id;
  if (typeof id !== "string" || !id) throw new Error("笔记保存后没有返回标识");
  return id;
}

/* --------------------------------------------------------------------------------- ask */

export type AskStage =
  | { step: "retrieving" }
  | { step: "answering"; passages: number; sources: number };

export type AskRequest = {
  /** Defaults to `answer`. */
  task?: QaTask;
  question: string;
  scope: ContextScope;
  route: ModelRoute;
  generation?: GenerationConfig;
  /** Set only from a confirmation the user gave for this question. */
  costConfirmed?: boolean;
  requestId?: string;
  perPaper?: number;
  maxCharacters?: number;
  /** Reuse passages already retrieved for this question and scope (retry after a failure). */
  bundle?: ContextBundle;
  onStage?: (stage: AskStage) => void;
  shouldStop?: () => boolean;
};
export type AskOutcome =
  | {
      status: "answered";
      bundle: ContextBundle;
      coverage: Coverage;
      text: string;
      analysis: AnswerAnalysis;
      model: string;
      route: "agent" | "provider" | "native";
      truncated: boolean;
      elapsedMs: number;
      generation?: GenerationAudit;
    }
  /** Nothing was retrieved, so no model was asked. */
  | { status: "no-evidence"; bundle: ContextBundle; coverage: Coverage; message: string }
  | {
      status: "model-failed";
      bundle: ContextBundle;
      coverage: Coverage;
      failure: { category: string; message: string; retryable: boolean };
    };

/**
 * Retrieves passages for the question, then asks the model. A Core error (empty scope,
 * nothing indexed) is thrown; a model failure is returned together with what was
 * retrieved, so the passages and the coverage stay visible and the question can be retried.
 */
export async function askLibrary(
  deps: { call: CoreCall; models: ModelRunner },
  request: AskRequest,
): Promise<AskOutcome> {
  const question = request.question.trim();
  if (!question) throw new Error("请输入问题。");
  const modelRequest: ModelRequest = {
    ...request.generation,
    route: { ...request.route },
    purpose: request.task === "review" ? "文献综述" : "文献库问答",
    prompt: question,
    requestId: request.requestId,
    costConfirmed: request.costConfirmed === true ? true : undefined,
  };
  const fixed = deps.models.prepare ? await deps.models.prepare(modelRequest) : modelRequest;
  if (request.shouldStop?.()) throw new ModelError("cancelled", "已停止本次提问。");
  let bundle = request.bundle;
  if (!bundle) {
    request.onStage?.({ step: "retrieving" });
    bundle = (await deps.call("context.build", {
      question,
      scope: request.scope,
      perPaper: request.perPaper,
      maxCharacters: request.maxCharacters,
    })) as ContextBundle;
  }
  const coverage = coverageOf(bundle);
  if (!(bundle.items || []).length)
    return {
      status: "no-evidence",
      bundle,
      coverage,
      message:
        "所选范围内没有取得任何可供回答的原文或摘要，因此没有调用模型。请查看下方各文献未取得内容的原因。",
    };
  request.onStage?.({
    step: "answering",
    passages: bundle.items.length,
    sources: coverage.papers,
  });
  try {
    if (request.shouldStop?.()) throw new ModelError("cancelled", "已停止本次提问。");
    const result = await deps.models.run({
      origin: { module: "research" },
      ...fixed,
      prompt: answerPrompt(question, bundle, request.task),
      context: bundle,
      requestId: request.requestId,
      conversation: "fresh",
      costConfirmed: request.costConfirmed === true ? true : undefined,
    });
    return {
      status: "answered",
      bundle,
      coverage,
      text: result.text,
      analysis: analyseAnswer(result.text, bundle),
      model: result.model,
      route: result.route,
      truncated: result.truncated,
      elapsedMs: result.elapsedMs,
      generation: result.generation,
    };
  } catch (failure) {
    return { status: "model-failed", bundle, coverage, failure: modelFailure(failure) };
  }
}
