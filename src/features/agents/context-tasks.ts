/**
 * Evidence for the three workflows that used to read papers on their own: comparing papers,
 * the journal-club outline and skills that run through the agent.
 *
 * Each function returns `{ prompt, context }` for one agent turn (or one `host.models.run`).
 * The material is organised for the task instead of cut to a length: a comparison searches
 * every aspect in every paper, an outline reads one paper section by section within a
 * budget, and a long paper is read in depth only where a task asks for it.
 *
 * No JSX, React or Tauri imports: tests import this file directly and inject `call`.
 */
import type { Row } from "../../shared/api.ts";
import type {
  AttachmentRef,
  ContextBundle,
  ContextItem,
  ContextScope,
} from "../../shared/contracts.ts";
import {
  ContextEmptyError,
  compactBundle,
  emptyContextMessage,
  materialSignature,
  selectionEvidence,
  sourceArgs,
  type AgentSelection,
  type BudgetId,
  type ContextBudget,
  type ContextRecord,
  type CoreCall,
  type ExcludedSource,
} from "./agent-context.ts";

/** `host.pickAttachment`: lets the user choose one PDF of a paper. */
export type PickAttachment = (
  paperId: string,
  purpose: string,
) => Promise<AttachmentRef | null>;

/** One aspect a task looks for in every paper. Explicit terms are searched as given. */
export type TaskAspect = { id: string; label: string; terms?: string[]; query?: string };

export type PreparedTask = {
  /** Instructions and question: `text` of `agent.send` or `prompt` of `host.models.run`. */
  prompt: string;
  /** The evidence: `context` of `agent.send` or of `host.models.run`. */
  context: ContextBundle;
  record: ContextRecord;
  /** Attachments the user chose while the task was prepared; worth remembering as picks. */
  choices: AttachmentRef[];
};

/** Full texts are mostly English, so every aspect carries the words papers use for it. */
export const comparisonAspects: TaskAspect[] = [
  { id: "problem", label: "研究问题与对象", terms: ["problem", "objective", "aim", "motivation", "challenge", "propose"] },
  { id: "method", label: "方法与模型", terms: ["method", "methodology", "model", "framework", "approach", "algorithm"] },
  { id: "assumptions", label: "先验、似然与假设", terms: ["prior", "likelihood", "posterior", "assumption", "assumptions", "Bayesian"] },
  { id: "validation", label: "数据、实验与验证", terms: ["experiment", "experimental", "dataset", "validation", "verification", "benchmark"] },
  { id: "results", label: "主要结果", terms: ["results", "accuracy", "error", "performance", "improvement", "compared"] },
  { id: "limitations", label: "局限与未来工作", terms: ["limitation", "limitations", "future", "drawback", "restricted", "cannot"] },
];
const analysisAspects: TaskAspect[] = [
  comparisonAspects[0],
  comparisonAspects[1],
  { id: "formulation", label: "数学表述与关键公式", terms: ["equation", "formulation", "defined", "denotes", "distribution", "objective"] },
  comparisonAspects[3],
  comparisonAspects[4],
  comparisonAspects[5],
];
const gapAspects: TaskAspect[] = [
  comparisonAspects[5],
  { id: "scope", label: "假设与适用范围", terms: ["assumption", "assumptions", "assume", "restricted", "valid", "scope"] },
  { id: "open", label: "作者提出的后续问题", terms: ["future", "further", "remains", "open", "extend", "investigate"] },
  comparisonAspects[1],
  comparisonAspects[4],
];

/** How much of one paper a section-by-section reading may take, per budget preset. */
export const documentBudgets: Record<BudgetId, number> = {
  compact: 20_000,
  standard: 40_000,
  thorough: 72_000,
  maximum: 120_000,
};

/** Causes under which choosing an attachment is what unlocks the full text. */
const undecided = ["attachment-ambiguous", "attachment-preferred-unavailable", "attachment-not-found"];
/** More undecided papers than this are left to the source list instead of a row of dialogs. */
const MAX_PICK_DIALOGS = 4;

const lines = (...parts: Array<string | false | undefined>) => parts.filter(Boolean).join("\n");

function recordOf(
  purpose: string,
  scopeLabel: string,
  question: string,
  scope: ContextScope | undefined,
  context: ContextBundle,
  prompt: string,
  now: () => Date,
): ContextRecord {
  return {
    purpose,
    scope,
    scopeLabel,
    question,
    preparedAt: now().toISOString(),
    context,
    material: materialSignature(prompt, context),
  };
}

/** Rules every task prompt ends with: how to cite, and what must not be claimed. */
function citationRules(context: ContextBundle): string {
  const abstracts = Number(context.coverage?.abstractOnly) || 0;
  return lines(
    "引用规则：",
    "- 每条结论后标注所依据证据的编号，例如 [E3]；证据给出了页码入口的，使用该入口的完整链接；没有入口的只写编号、文献与章节，不要自己写页码。",
    "- 数值、单位、符号与公式照原文书写，不要换算或补全。",
    "- 明确区分三类内容：原文陈述、你的综合判断、证据中没有找到的。没有找到就写“未检出”，不要推测；未检出不等于论文没有报告。",
    abstracts > 0 &&
      `- 有 ${abstracts} 篇文献只提供了文献库中的摘要（level 为 metadata-abstract）：把依据摘要的内容单独标注“仅依据摘要”，不要与依据全文的结论并列为同等证据。`,
    context.partialCoverage &&
      "- 本次资料覆盖不完整（见 coverage 与 sources）：在回答末尾列出哪些文献没有取得全文、哪些要点没有检出。",
  );
}

type EvidenceInput = {
  scope: ContextScope;
  question?: string;
  aspects?: TaskAspect[];
  perFacet?: number;
  selection?: AgentSelection;
  excluded?: ExcludedSource[];
  attachmentChoices?: AttachmentRef[];
  budget?: Partial<ContextBudget>;
  pickAttachment?: PickAttachment;
  purpose: string;
};

/**
 * `context.build` for a task. When a few papers have several PDFs and none was decided, the
 * user is asked once per paper (through the shell's chooser) and the evidence is built again.
 */
async function buildEvidence(
  call: CoreCall,
  input: EvidenceInput,
): Promise<{ context: ContextBundle; choices: AttachmentRef[] }> {
  const made: AttachmentRef[] = [];
  const build = async () => {
    const args: Row = {
      scope: input.scope,
      ...sourceArgs({
        excluded: input.excluded,
        attachmentChoices: [...(input.attachmentChoices ?? []), ...made],
      }),
    };
    if (input.question?.trim()) args.question = input.question.trim();
    if (input.aspects?.length) {
      args.facets = input.aspects.map((aspect) => {
        const facet: Row = { id: aspect.id, label: aspect.label };
        if (aspect.terms?.length) facet.terms = aspect.terms;
        if (aspect.query) facet.query = aspect.query;
        return facet;
      });
      if (input.perFacet) args.perFacet = input.perFacet;
    }
    const selection = selectionEvidence(input.selection);
    if (selection) args.selection = selection;
    if (input.budget?.maxCharacters) args.maxCharacters = input.budget.maxCharacters;
    if (input.budget?.perPaper && !input.aspects?.length) args.perPaper = input.budget.perPaper;
    return compactBundle(await call("context.build", args));
  };
  let context = await build();
  const open = context.sources.filter((source) => undecided.includes(String(source.cause ?? "")));
  if (input.pickAttachment && open.length && open.length <= MAX_PICK_DIALOGS) {
    for (const source of open) {
      const picked = await input.pickAttachment(source.paperId, `用于${input.purpose}`);
      if (picked) made.push({ paperId: source.paperId, attachmentKey: picked.attachmentKey });
    }
    if (made.length) context = await build();
  }
  return { context, choices: made };
}

/* -------------------------------------------------------------------------- comparison */

export type ComparisonInput = {
  /** The papers to compare, each optionally with a decided attachment. */
  papers: Array<string | AttachmentRef>;
  /** What the user wants compared, in their own words. Searched as an aspect of its own. */
  focus?: string;
  /** Replaces the default aspects. */
  aspects?: TaskAspect[];
  excluded?: ExcludedSource[];
  attachmentChoices?: AttachmentRef[];
  budget?: Partial<ContextBudget>;
  pickAttachment?: PickAttachment;
};

/**
 * Evidence and instructions for comparing papers. Every aspect is searched separately in
 * every paper, so a paper that says much about one aspect cannot crowd out the others, and
 * an aspect a paper has nothing on is reported as not found.
 */
export async function prepareComparison(
  call: CoreCall,
  input: ComparisonInput,
  now: () => Date = () => new Date(),
): Promise<PreparedTask> {
  if (!input.papers.length) throw new Error("请先勾选要比较的文献。");
  const focus = input.focus?.trim() ?? "";
  const aspects = [
    ...(focus ? [{ id: "focus", label: focus.slice(0, 40), query: focus }] : []),
    ...(input.aspects?.length ? input.aspects : comparisonAspects),
  ].slice(0, 8);
  const scope: ContextScope = { kind: "papers", items: input.papers };
  const { context, choices } = await buildEvidence(call, {
    scope,
    question: focus,
    aspects,
    perFacet: 1,
    excluded: input.excluded,
    attachmentChoices: input.attachmentChoices,
    budget: input.budget,
    pickAttachment: input.pickAttachment,
    purpose: "多文献比较",
  });
  const prompt = lines(
    `比较证据中的 ${context.sources.length} 篇文献（见 sources）。逐项比较以下要点：`,
    ...aspects.map((aspect, index) => `${index + 1}. ${aspect.label}`),
    "",
    "写法：",
    "- 每个要点一个小节，逐篇写出原文怎么说。证据的 facetLabel 标明它是为哪个要点检索的；一条证据也可以用于其他要点。",
    "- 某篇文献在某个要点上没有证据时写“未检出”。sources 中的 facetsMissing 列出了该文献没有检出的要点。",
    "- 最后给出一张“文献 × 要点”的对比表，以及你的综合判断：共同点、差异、互相矛盾之处。综合判断与原文陈述分开写。",
    focus && `- 用户特别关注：${focus}`,
    "",
    citationRules(context),
  );
  const record = recordOf(
    "多文献比较",
    `${input.papers.length} 篇文献`,
    focus || "按默认要点比较",
    scope,
    context,
    prompt,
    now,
  );
  if (!context.items.length) throw new ContextEmptyError(emptyContextMessage(context), record);
  return { prompt, context, record, choices };
}

/* ----------------------------------------------------------------- reading one document */

/**
 * Turns a `context.document` result into a context bundle: every stretch of a section that
 * lies on one page becomes a citable passage (D1, D2 ...) with its own page status, so the
 * page of a statement can be cited where it is confirmed and is withheld where it is not.
 */
export function documentBundle(document: Row): ContextBundle {
  const level = String(document.level ?? "none");
  const fulltext = level.startsWith("fulltext");
  const index: Row = document.index ?? {};
  const items: ContextItem[] = [];
  const identity = {
    paperId: String(document.paperId ?? ""),
    paperTitle: document.title,
    attachmentKey: document.attachmentKey ?? null,
    attachmentLabel: document.attachmentLabel,
    level: level as ContextItem["level"],
  };
  const sections: Row[] = Array.isArray(document.sections) ? document.sections : [];
  for (const section of sections) {
    if (section.included !== true || !String(section.text ?? "").trim()) continue;
    const pages: number[] = Array.isArray(section.pages) ? section.pages : [];
    // Without page parts a section is only linkable when it lies on a single confirmed page.
    const parts: Row[] =
      Array.isArray(section.parts) && section.parts.length
        ? section.parts
        : [
            {
              text: section.text,
              page: pages[0] ?? null,
              parserPage: pages[0] ?? null,
              pageLinkable: section.pagesLinkable === true && pages.length === 1,
              pageStatus:
                section.pagesLinkable === true ? "parser-pages-consistent" : "parser-page-unverified",
            },
          ];
    parts.forEach((part, position) => {
      const linkable = part.pageLinkable === true && typeof part.page === "number";
      const item: ContextItem = {
        ...identity,
        reference: `D${items.length + 1}`,
        quote: String(part.text ?? ""),
        page: linkable ? part.page : null,
        parserPage: part.parserPage ?? part.page ?? null,
        pageStatus: String(part.pageStatus ?? "unknown"),
        pageLinkable: linkable,
        section: String(section.heading ?? ""),
        sectionId: section.sectionId,
        role: section.role,
        kind: "section",
        parserVersion: index.parser,
        cache: { fingerprint: index.fingerprint, indexedAt: index.indexedAt, parsedAt: index.parsedAt },
      };
      if (position === 0 && Array.isArray(section.formulas) && section.formulas.length)
        item.formulas = section.formulas;
      if (position === parts.length - 1 && section.complete === false) item.complete = false;
      items.push(item);
    });
  }
  const abstract = String(document.abstract ?? "").trim();
  if (!items.length && level === "metadata-abstract" && abstract)
    items.push({
      ...identity,
      attachmentKey: null,
      reference: "D1",
      quote: abstract,
      page: null,
      pageStatus: "metadata-abstract",
      pageLinkable: false,
      kind: "abstract",
      section: "Abstract (Zotero metadata)",
      verification: "zotero-metadata",
    });
  const read = sections.filter((section) => section.included === true);
  const figures: Row[] = (Array.isArray(document.figures) ? document.figures : [])
    .slice(0, 30)
    // A figure page is only stated where it is confirmed for the current PDF.
    .map((figure: Row) => ({
      caption: figure.caption,
      section: figure.section,
      page: figure.pageLinkable === true ? figure.page : null,
    }));
  return {
    items,
    sources: [
      {
        paperId: identity.paperId,
        title: document.title,
        doi: document.doi,
        attachmentKey: document.attachmentKey ?? null,
        attachmentLabel: document.attachmentLabel,
        attachmentChosenBy: document.attachmentChosenBy ?? null,
        level: level as ContextBundle["sources"][number]["level"],
        reason: document.reason ?? "",
        cause: document.cause ?? "",
        listing: document.listing ?? null,
        listingCachedAt: document.listingCachedAt ?? null,
        retrieval: items.length && fulltext ? "document-sections" : "",
        retrieved: items.length,
        included: items.length,
        omitted: 0,
        index: fulltext ? index : null,
        candidates: Array.isArray(document.candidates) ? document.candidates : [],
      },
    ],
    scope: { kind: "attachment", note: "按章节读取一个附件", requested: 1, considered: 1, truncated: false },
    coverage: {
      sources: 1,
      fullText: fulltext ? 1 : 0,
      fullTextMineru: level === "fulltext-mineru" ? 1 : 0,
      fullTextPdfLayer: level === "fulltext-pdf-text" ? 1 : 0,
      abstractOnly: level === "metadata-abstract" ? 1 : 0,
      excluded: 0,
      unavailable: level === "none" ? 1 : 0,
      withoutEvidence: items.length ? 0 : 1,
      passages: items.length,
      selection: 0,
    },
    omitted: [],
    omittedSources: [],
    warnings: [],
    zotero: {
      offline: document.listing === "cache",
      oldestCachedAt: document.listing === "cache" ? (document.listingCachedAt ?? null) : null,
    },
    characters: Number(document.characters) || 0,
    maxCharacters: Number(document.maxCharacters) || 0,
    partialCoverage: document.truncated === true || !fulltext,
    document: {
      characters: Number(document.characters) || 0,
      totalCharacters: Number(document.totalCharacters) || 0,
      documentCharacters: Number(document.documentCharacters ?? document.totalCharacters) || 0,
      truncated: document.truncated === true,
      chosenSections: document.chosenSections === true,
      sectionsIncomplete: read.filter((section) => section.complete === false).length,
      // The outline of the whole paper, including what was not read.
      sections: sections.map((section) => ({
        sectionId: section.sectionId,
        heading: section.heading,
        role: section.role,
        included: section.included === true,
        complete: section.included === true ? section.complete !== false : false,
        totalCharacters: section.totalCharacters,
        ...(section.reason ? { reason: section.reason } : {}),
      })),
      figures,
    },
    notice: document.notice,
  } as ContextBundle;
}

type DocumentInput = {
  paperId: string;
  attachmentKey?: string;
  maxCharacters?: number;
  sectionIds?: string[];
  roles?: string[];
  pickAttachment?: PickAttachment;
  purpose: string;
};

/** `context.document`, asking the user for an attachment when the paper has several. */
async function readDocument(
  call: CoreCall,
  input: DocumentInput,
): Promise<{ context: ContextBundle; choices: AttachmentRef[] }> {
  const read = async (attachmentKey?: string) => {
    const args: Row = { paperId: input.paperId, includeParts: true };
    if (attachmentKey) args.attachmentKey = attachmentKey;
    if (input.maxCharacters) args.maxCharacters = input.maxCharacters;
    if (input.sectionIds?.length) args.sectionIds = input.sectionIds;
    if (input.roles?.length) args.roles = input.roles;
    return (await call("context.document", args)) as Row;
  };
  let document = await read(input.attachmentKey);
  const choices: AttachmentRef[] = [];
  if (input.pickAttachment && undecided.includes(String(document.cause ?? ""))) {
    const picked = await input.pickAttachment(input.paperId, `用于${input.purpose}`);
    if (picked) {
      choices.push({ paperId: String(document.paperId || input.paperId), attachmentKey: picked.attachmentKey });
      document = await read(picked.attachmentKey);
    }
  }
  return { context: documentBundle(document), choices };
}

function documentRules(context: ContextBundle): string {
  const document: Row = context.document ?? {};
  const abstractOnly = Number(context.coverage?.abstractOnly) > 0;
  if (abstractOnly)
    return lines(
      "注意：这篇文献没有可用全文，证据只有文献库中的摘要。",
      "- 开头明确写出“仅依据摘要，未读取全文”。",
      "- 只给出摘要能支持的简要介绍，不要按全文的各部分展开，也不要推测方法细节、数据或结果。",
      "- 说明需要选择附件或建立全文索引后才能完成这项任务。",
    );
  return lines(
    "资料说明：证据是同一附件按章节读取的原文，每段有编号（D1、D2 …）、章节标题与章节角色（role）。",
    "- 每个要点后标注所依据的编号，例如 [D4]；有页码入口的使用给定的完整链接，没有的只写章节标题，不要自己写页码。",
    "- 公式、符号、数值与单位照原文书写；formulas 字段给出了解析得到的 LaTeX。",
    document.truncated === true &&
      "- 带有 complete:false 的段落所在章节只读取了开头（document.sections 列出了全文的章节与各自的完整程度）。涉及这些章节的内容注明“该章节仅读取了开头，需回到原文核对”，没有读到的内容不能当作论文没有写。",
    "- 图表只能依据 document.figures 中的图注描述，不要臆测图中的数据。",
    "- 不要编造影响因子、引用次数、作者单位等证据中没有的信息。",
  );
}

export type JournalClubInput = {
  paperId: string;
  /** Absent: the preferred or only PDF; with several PDFs the user is asked. */
  attachmentKey?: string;
  title?: string;
  /** What to emphasise, in the user's words. */
  focus?: string;
  /** Characters of the paper to read; see `documentBudgets`. */
  maxCharacters?: number;
  pickAttachment?: PickAttachment;
};

/**
 * Evidence and instructions for a journal-club outline: one attachment read section by
 * section within a budget, with abstract, introduction, method, results and conclusion
 * weighted over the rest, instead of the first 60,000 characters of a serialised cache.
 */
export async function prepareJournalClub(
  call: CoreCall,
  input: JournalClubInput,
  now: () => Date = () => new Date(),
): Promise<PreparedTask> {
  if (!input.paperId) throw new Error("请先选择一篇文献。");
  const { context, choices } = await readDocument(call, {
    paperId: input.paperId,
    attachmentKey: input.attachmentKey,
    maxCharacters: input.maxCharacters ?? documentBudgets.standard,
    pickAttachment: input.pickAttachment,
    purpose: "组会汇报提纲",
  });
  const source = context.sources[0];
  const title = input.title || source.title || input.paperId;
  const focus = input.focus?.trim() ?? "";
  const prompt = lines(
    `为《${title}》写一份中文组会汇报提纲。`,
    "按以下部分组织，每部分 2–4 个要点，并建议这一页幻灯片引用的图或公式：",
    "1. 背景与研究问题",
    "2. 核心思路与贡献",
    "3. 模型与方法（含关键公式）",
    "4. 实验设计与验证",
    "5. 主要结果",
    "6. 局限",
    "7. 对我们工作的启发",
    focus && `重点：${focus}`,
    "",
    documentRules(context),
  );
  const ref: ContextScope | undefined = source.attachmentKey
    ? { kind: "attachment", paperId: source.paperId, attachmentKey: source.attachmentKey }
    : { kind: "papers", items: [source.paperId] };
  const record = recordOf("组会汇报提纲", title, focus || "组会汇报提纲", ref, context, prompt, now);
  if (!context.items.length) throw new ContextEmptyError(emptyContextMessage(context), record);
  return { prompt, context, record, choices };
}

export type SectionReadingInput = {
  paperId: string;
  attachmentKey: string;
  title?: string;
  /** Sections to read in depth, by the ids of an earlier outline. */
  sectionIds?: string[];
  /** Or by role: "abstract", "introduction", "method", "results", "conclusion", "appendix". */
  roles?: string[];
  /** What to find out from these sections. */
  question: string;
  maxCharacters?: number;
};

/**
 * Reads chosen sections of a long paper in depth: the whole budget goes to them. Used after
 * an overview showed that a section was only read in part.
 */
export async function prepareSectionReading(
  call: CoreCall,
  input: SectionReadingInput,
  now: () => Date = () => new Date(),
): Promise<PreparedTask> {
  if (!input.sectionIds?.length && !input.roles?.length)
    throw new Error("请指定要精读的章节。");
  const question = input.question.trim();
  if (!question) throw new Error("请输入问题。");
  const { context } = await readDocument(call, {
    paperId: input.paperId,
    attachmentKey: input.attachmentKey,
    maxCharacters: input.maxCharacters ?? documentBudgets.standard,
    sectionIds: input.sectionIds,
    roles: input.roles,
    purpose: "章节精读",
  });
  const headings = [...new Set(context.items.map((item) => String(item.section ?? "")))].filter(Boolean);
  const prompt = lines(
    question,
    "",
    `只依据证据中这 ${headings.length || "几"} 个章节的原文回答；其他章节本次没有读取（见 document.sections），不要引用或推测它们的内容。`,
    documentRules(context),
  );
  const record = recordOf(
    "章节精读",
    `${input.title || input.paperId} · ${headings.slice(0, 3).join("、") || "指定章节"}`,
    question,
    { kind: "attachment", paperId: input.paperId, attachmentKey: input.attachmentKey },
    context,
    prompt,
    now,
  );
  if (!context.items.length)
    throw new ContextEmptyError("没有读到指定的章节：它们可能不在当前索引中。请重新生成提纲后再选择章节。", record);
  return { prompt, context, record, choices: [] };
}

/* ------------------------------------------------------------------------------- skills */

export type SkillEvidenceInput = {
  /** The skill as listed by `skills.list`. */
  skill: { id: string; name?: string; prompt?: string };
  /** Instructions of the skill as returned by `skills.read`. */
  instructions?: string;
  question?: string;
  /** Papers the skill runs on, each optionally with a decided attachment. */
  papers: Array<string | AttachmentRef>;
  /** Explicitly declared for skills whose parameters do not require papers. */
  allowWithoutPapers?: boolean;
  /** The reader selection; used when it belongs to one of the papers. */
  selection?: AgentSelection;
  excluded?: ExcludedSource[];
  attachmentChoices?: AttachmentRef[];
  budget?: Partial<ContextBudget>;
  /** Characters to read when the skill works on one whole document. */
  documentCharacters?: number;
  pickAttachment?: PickAttachment;
};

type SkillPlan =
  | { mode: "document" }
  | { mode: "aspects"; aspects: TaskAspect[]; perFacet: number; question: string };

/** How each agent skill wants its material. Unknown skills retrieve by their question. */
export const skillPlans: Record<string, SkillPlan> = {
  "zotero-journal-club": { mode: "document" },
  "paper-analysis": {
    mode: "aspects",
    aspects: analysisAspects,
    perFacet: 2,
    question: "分析研究问题、数学模型、实验与验证",
  },
  "research-gap-analysis": {
    mode: "aspects",
    aspects: gapAspects,
    perFacet: 1,
    question: "分析作者明确的局限、多篇文献呈现的趋势与可验证的新假设",
  },
};

const paperIdOf = (paper: string | AttachmentRef) =>
  typeof paper === "string" ? paper : paper.paperId;

/**
 * Evidence and instructions for a skill that runs through the agent. The skill decides how
 * the material is organised: one document by section, or passages per aspect and paper.
 */
export async function prepareSkillEvidence(
  call: CoreCall,
  input: SkillEvidenceInput,
  now: () => Date = () => new Date(),
): Promise<PreparedTask> {
  if (!input.papers.length && !input.allowWithoutPapers) throw new Error("请先打开或勾选论文。");
  const name = input.skill.name || input.skill.id;
  const purpose = `Skill · ${name}`;
  const instructions = (input.instructions || input.skill.prompt || "").trim();
  const plan = skillPlans[input.skill.id];
  const asked = input.question?.trim() ?? "";

  if (!input.papers.length) {
    const prompt = lines(instructions, "", `任务要求：${asked || name}`, "依据当前 Skill 与任务要求完成分析。需要外部资料时明确说明缺口；修改文件或执行脚本须遵循用户授权与审核流程。");
    const context: ContextBundle = { bundleKind: "skill", items: [], sources: [], coverage: { sources: 0, fullText: 0, abstractOnly: 0 }, omitted: [], warnings: [], characters: 0, maxCharacters: 0, partialCoverage: false };
    const record: ContextRecord = { purpose, question: asked || name, scopeLabel: "当前 Skill 与任务要求", preparedAt: now().toISOString(), context, promptCharacters: prompt.length };
    return { prompt, context, record, choices: [] };
  }

  if (plan?.mode === "document") {
    const first = input.papers[0];
    const { context, choices } = await readDocument(call, {
      paperId: paperIdOf(first),
      attachmentKey: typeof first === "string" ? undefined : first.attachmentKey,
      maxCharacters: input.documentCharacters ?? documentBudgets.standard,
      pickAttachment: input.pickAttachment,
      purpose: name,
    });
    const prompt = lines(
      instructions,
      asked && `\n研究问题：${asked}`,
      "",
      documentRules(context),
    );
    const source = context.sources[0];
    const record = recordOf(
      purpose,
      String(source.title || source.paperId),
      asked || name,
      source.attachmentKey
        ? { kind: "attachment", paperId: source.paperId, attachmentKey: source.attachmentKey }
        : { kind: "papers", items: [source.paperId] },
      context,
      prompt,
      now,
    );
    if (!context.items.length) throw new ContextEmptyError(emptyContextMessage(context), record);
    return { prompt, context, record, choices };
  }

  const question = asked || (plan?.mode === "aspects" ? plan.question : "分析研究问题、方法与验证");
  const scope: ContextScope = { kind: "papers", items: input.papers };
  const ids = input.papers.map(paperIdOf);
  const aspects =
    plan?.mode === "aspects"
      ? [
          ...(asked ? [{ id: "focus", label: asked.slice(0, 40), query: asked }] : []),
          ...plan.aspects,
        ].slice(0, 8)
      : undefined;
  const { context, choices } = await buildEvidence(call, {
    scope,
    question,
    aspects,
    perFacet: plan?.mode === "aspects" ? plan.perFacet : undefined,
    // A selection made in another paper is not evidence for this skill run.
    selection: input.selection && ids.includes(input.selection.paperId) ? input.selection : undefined,
    excluded: input.excluded,
    attachmentChoices: input.attachmentChoices,
    budget: aspects ? { maxCharacters: input.budget?.maxCharacters } : { perPaper: 5, ...input.budget },
    pickAttachment: input.pickAttachment,
    purpose: name,
  });
  const prompt = lines(
    instructions,
    `\n研究问题：${question}`,
    "",
    aspects &&
      "资料说明：证据按要点分别检索，facetLabel 标明每条证据对应的要点；sources 中的 facetsMissing 列出了没有检出的要点。",
    citationRules(context),
  );
  const record = recordOf(
    purpose,
    input.papers.length === 1 ? String(context.sources[0]?.title || ids[0]) : `${input.papers.length} 篇文献`,
    question,
    scope,
    context,
    prompt,
    now,
  );
  if (!context.items.length)
    throw new ContextEmptyError(emptyContextMessage(context), record);
  return { prompt, context, record, choices };
}
