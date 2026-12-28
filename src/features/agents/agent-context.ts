/**
 * Literature context for a question to the agent: what the question is asked about, how
 * that choice follows the workbench, and the one request that turns it into evidence.
 *
 * `prepareAsk` is the single place where a question meets Core `context.build`. What it
 * returns as `context` is passed to `agent.send` unchanged, and the same object is what the
 * interface shows as "what the AI was given" — the two cannot drift apart.
 *
 * No JSX, React or Tauri imports: tests import this file directly and inject `call`.
 */
import type { Row } from "../../shared/api.ts";
import { materialRevision } from "../../shared/material-events.ts";
import { verifySourceSnapshots } from "../../shared/source-version.ts";
import type {
  AgentAsk,
  AttachmentRef,
  ContextBundle,
  ContextScope,
  ProjectKnowledgeScope,
} from "../../shared/contracts.ts";

/** `call` of `src/shared/api.ts`, injected so tests can use a fake. */
export type CoreCall = (op: string, args?: Row) => Promise<any>;

/** A passage selected in the reader. `attachmentKey` says which PDF of the paper it is from. */
export type AgentSelection = {
  paperId: string;
  attachmentKey?: string;
  /** Already recorded by the reader when this passage was selected. */
  attachmentSha256?: string;
  contentSha256?: string;
  libraryIdentity?: string;
  sourceSnapshot?: Row;
  snapshot?: Row;
  title?: string;
  page: number;
  endPage?: number;
  quote: string;
  /** One entry per page the selection covers. */
  segments?: Array<{ page: number; quote: string }>;
};

export type PaperOption = { paperId: string; title?: string };
export type AttachmentOption = AttachmentRef & {
  /** Title of the paper. */
  title?: string;
  /** What tells this attachment from the others of the paper, e.g. "原文" or a file name. */
  label?: string;
};

/**
 * What the shell can offer as a scope right now. Everything is optional; pass only what is
 * in front of the user (the attachment of the visible reader tab, not of a background tab).
 */
export type ScopeOptions = {
  prepareMaterials?: (sources: Row[]) => Promise<boolean>;
  /** The reader selection waiting to be asked about. */
  selection?: AgentSelection;
  /** The PDF shown in the active reader tab. */
  activeAttachment?: AttachmentOption;
  /** The paper whose detail page is in front, when no PDF is. */
  activePaper?: PaperOption;
  /** Papers checked in the library list. */
  checkedPapers?: PaperOption[];
  /** The collection selected in the sidebar. */
  collection?: { key: string; name?: string; hasSubcollections?: boolean };
  /** The complete project knowledge selection, including notes, discussions and files. */
  project?: { id: string; name?: string; scope?: ProjectKnowledgeScope };
};

export type AgentContextScope = ContextScope | ProjectKnowledgeScope;

/**
 * The user's choice of scope. All but `fixed` follow the workbench: "current attachment"
 * means whichever PDF is in front when the question is sent.
 */
export type ScopeMode =
  /** The narrowest scope that is in front of the user (see `resolveScope`). */
  | { mode: "auto" }
  | { mode: "selection" }
  | { mode: "current-attachment" }
  | { mode: "current-paper" }
  | { mode: "checked" }
  | { mode: "collection"; includeSubcollections: boolean }
  | { mode: "library" }
  | { mode: "project"; scope?: ProjectKnowledgeScope }
  /** A follow-up question: no literature is attached. */
  | { mode: "none" }
  /** Exactly this scope, whatever is in front: from `host.askAgent` or a picked attachment. */
  | { mode: "fixed"; scope: AgentContextScope; label?: string };

export const budgetPresets = [
  { id: "compact", label: "精简", maxCharacters: 12_000, perPaper: 3 },
  { id: "standard", label: "标准", maxCharacters: 24_000, perPaper: 4 },
  { id: "thorough", label: "充分", maxCharacters: 48_000, perPaper: 6 },
  { id: "maximum", label: "最大", maxCharacters: 96_000, perPaper: 8 },
] as const;
export type BudgetId = (typeof budgetPresets)[number]["id"];
/** Upper bounds of one request: characters of evidence and passages per paper. */
export type ContextBudget = { maxCharacters: number; perPaper: number };
export const perPaperChoices = [2, 4, 6, 8] as const;
export const maxCharacterChoices = [12_000, 24_000, 48_000, 96_000] as const;

export function budgetOf(id: BudgetId): ContextBudget {
  const preset = budgetPresets.find((entry) => entry.id === id) ?? budgetPresets[1];
  return { maxCharacters: preset.maxCharacters, perPaper: preset.perPaper };
}
/** Reads the stored `agentContextBudget` setting; anything unknown is the standard budget. */
export function parseBudgetId(value: unknown): BudgetId {
  return budgetPresets.some((entry) => entry.id === value)
    ? (value as BudgetId)
    : "standard";
}

export type ExcludedSource = {
  paperId: string;
  /** Absent: the whole paper is left out. */
  attachmentKey?: string;
  title?: string;
};

/** State of the context controls. The shell owns it and passes it back on every change. */
export type AgentContextValue = {
  scope: ScopeMode;
  /**
   * The PDF to read for a paper that has several (paper id -> attachment key), chosen
   * through `host.pickAttachment`. It applies to every scope and is not stored as a preference.
   */
  picks: Record<string, string>;
  /** Sources left out of the context until the user restores them. */
  excluded: ExcludedSource[];
  budget: BudgetId;
  /** Explicit single-request controls; absent fields inherit the saved preset. */
  readingBudget?: Partial<ContextBudget>;
};

export function initialContextValue(budget?: unknown): AgentContextValue {
  return { scope: { mode: "auto" }, picks: {}, excluded: [], budget: parseBudgetId(budget) };
}

export function contextBudget(value: AgentContextValue): ContextBudget {
  const preset = budgetOf(value.budget);
  return {
    maxCharacters: maxCharacterChoices.some(amount => amount === value.readingBudget?.maxCharacters)
      ? value.readingBudget!.maxCharacters! : preset.maxCharacters,
    perPaper: perPaperChoices.some(amount => amount === value.readingBudget?.perPaper)
      ? value.readingBudget!.perPaper! : preset.perPaper,
  };
}

/** Restore old and current session controls without dropping explicit project selection. */
export function restoreContextValue(saved: unknown, fallbackBudget?: unknown): AgentContextValue {
  const row = saved && typeof saved === "object" ? saved as Row : {};
  const initial = initialContextValue(row.budget ?? fallbackBudget);
  const modes = ["auto", "selection", "current-attachment", "current-paper", "checked", "collection", "library", "project", "none", "fixed"];
  const legacyScope = ["selection", "attachment", "papers", "collection", "library", "project"].includes(row.kind);
  const readingBudget: Partial<ContextBudget> = {};
  if (maxCharacterChoices.some(amount => amount === row.readingBudget?.maxCharacters)) readingBudget.maxCharacters = row.readingBudget.maxCharacters;
  if (perPaperChoices.some(amount => amount === row.readingBudget?.perPaper)) readingBudget.perPaper = row.readingBudget.perPaper;
  return {
    ...initial,
    scope: row.scope && modes.includes(row.scope.mode) ? structuredClone(row.scope)
      : legacyScope ? { mode: "fixed", scope: structuredClone(row) as AgentContextScope } : initial.scope,
    picks: row.picks && typeof row.picks === "object" && !Array.isArray(row.picks)
      ? Object.fromEntries(Object.entries(row.picks).filter((entry): entry is [string, string] => typeof entry[1] === "string")) : {},
    excluded: Array.isArray(row.excluded) ? structuredClone(row.excluded) : [],
    ...(Object.keys(readingBudget).length ? { readingBudget } : {}),
  };
}

export type ResolvedScope = {
  /** The mode in effect; for "auto" the mode it resolved to. */
  mode: Exclude<ScopeMode["mode"], "auto">;
  auto: boolean;
  /** Absent when nothing is attached (`none`) or when `problem` is set. */
  scope?: AgentContextScope;
  /** Short name, e.g. "当前附件". */
  label: string;
  /** What it refers to, e.g. the paper title and which attachment. */
  detail: string;
  /** Why this scope cannot be used right now, with what to do about it. */
  problem?: string;
};

const short = (text: string | undefined, length: number) => {
  const flat = (text ?? "").replace(/\s+/g, " ").trim();
  return flat.length > length ? flat.slice(0, length - 1) + "…" : flat;
};

function autoMode(options: ScopeOptions): ScopeMode {
  if (options.activeAttachment) return { mode: "current-attachment" };
  if (options.selection) return { mode: "selection" };
  if (options.activePaper) return { mode: "current-paper" };
  if (options.checkedPapers?.length) return { mode: "checked" };
  if (options.collection) return { mode: "collection", includeSubcollections: false };
  return { mode: "library" };
}

function fixedLabel(scope: AgentContextScope): string {
  switch (scope.kind) {
    case "selection":
      return "仅当前选区";
    case "attachment":
      return "指定附件";
    case "papers":
      return scope.items.length === 1 ? "指定文献" : `指定的 ${scope.items.length} 篇文献`;
    case "collection":
      return scope.includeSubcollections ? "指定分类（含子分类）" : "指定分类";
    case "library":
      return "已建索引的文献库";
    case "project":
      return "指定项目资料";
  }
}

/**
 * Turns the user's choice into the scope a question is asked with. "auto" takes the
 * narrowest thing in front of the user: the open PDF, else the selection, the paper whose
 * detail page is open, the checked papers, the current collection, the indexed library.
 */
export function resolveScope(
  value: AgentContextValue,
  options: ScopeOptions,
): ResolvedScope {
  const auto = value.scope.mode === "auto";
  const chosen = value.scope.mode === "auto" ? autoMode(options) : value.scope;
  const base = { auto, label: "", detail: "" };
  switch (chosen.mode) {
    case "selection": {
      const selection = options.selection;
      return selection
        ? {
            ...base,
            mode: "selection",
            scope: { kind: "selection" },
            label: "仅当前选区",
            detail: `第 ${selection.page} 页 · ${short(selection.quote, 40)}`,
          }
        : {
            ...base,
            mode: "selection",
            label: "仅当前选区",
            problem: "还没有选中的原文。在 PDF 中选中一段文字，或改用其他范围。",
          };
    }
    case "current-attachment": {
      const active = options.activeAttachment;
      return active
        ? {
            ...base,
            mode: "current-attachment",
            scope: {
              kind: "attachment",
              paperId: active.paperId,
              attachmentKey: active.attachmentKey,
            },
            label: "当前附件",
            detail: [short(active.title, 48), active.label].filter(Boolean).join(" · "),
          }
        : {
            ...base,
            mode: "current-attachment",
            label: "当前附件",
            problem: "没有正在阅读的 PDF 附件。打开一个附件，或改用其他范围。",
          };
    }
    case "current-paper": {
      const paper = options.activePaper;
      return paper
        ? {
            ...base,
            mode: "current-paper",
            scope: { kind: "papers", items: [paper.paperId] },
            label: "当前文献",
            detail: short(paper.title, 48) || paper.paperId,
          }
        : {
            ...base,
            mode: "current-paper",
            label: "当前文献",
            problem: "没有打开的文献详情。打开一篇文献，或改用其他范围。",
          };
    }
    case "checked": {
      const checked = options.checkedPapers ?? [];
      return checked.length
        ? {
            ...base,
            mode: "checked",
            scope: { kind: "papers", items: checked.map((paper) => paper.paperId) },
            label: `已勾选的 ${checked.length} 篇文献`,
            detail:
              checked
                .slice(0, 2)
                .map((paper) => short(paper.title, 24) || paper.paperId)
                .join("、") + (checked.length > 2 ? " 等" : ""),
          }
        : {
            ...base,
            mode: "checked",
            label: "已勾选的文献",
            problem: "还没有勾选文献。在文献列表中勾选后可用。",
          };
    }
    case "collection": {
      const collection = options.collection;
      const label = chosen.includeSubcollections ? "当前分类（含子分类）" : "当前分类";
      return collection
        ? {
            ...base,
            mode: "collection",
            scope: {
              kind: "collection",
              collectionKey: collection.key,
              includeSubcollections: chosen.includeSubcollections,
            },
            label,
            detail: short(collection.name, 40) || collection.key,
          }
        : {
            ...base,
            mode: "collection",
            label,
            problem: "没有选中的分类。在文献库侧栏选择一个分类后可用。",
          };
    }
    case "project": {
      const project = options.project;
      const scope = chosen.scope ?? project?.scope ?? (project ? { kind: "project" as const, projectId: project.id, mode: "auto" as const } : undefined);
      return scope ? {
        ...base, mode: "project", scope: structuredClone(scope), label: "当前项目资料",
        detail: short(project?.id === scope.projectId ? project.name : undefined, 40) || scope.projectId,
      } : { ...base, mode: "project", label: "当前项目资料", problem: "没有当前项目。请先打开项目，或选择其他资料范围。" };
    }
    case "library":
      return {
        ...base,
        mode: "library",
        scope: { kind: "library" },
        label: "已建索引的文献库",
        detail: "只包含已建立全文索引的附件",
      };
    case "none":
      return {
        ...base,
        mode: "none",
        label: "不附加文献资料",
        detail: "只发送问题，适合对上一条回答追问",
      };
    case "fixed": {
      const scope = chosen.scope;
      if (scope.kind === "selection" && !options.selection)
        return resolveScope({ ...value, scope: { mode: "selection" } }, options);
      return {
        ...base,
        mode: "fixed",
        scope,
        label: fixedLabel(scope),
        detail: short(chosen.label, 48),
      };
    }
    default:
      return { ...base, mode: "library", scope: { kind: "library" }, label: "已建索引的文献库" };
  }
}

export type ScopeChoice = {
  id: string;
  label: string;
  /** Absent for "pick-attachment", which first asks the user for an attachment. */
  mode?: ScopeMode;
  available: boolean;
  /** Why it is not available. */
  reason?: string;
};

/** The paper an attachment can be picked for: the one in front of the user. */
export function paperToPickFor(options: ScopeOptions): PaperOption | undefined {
  if (options.activeAttachment)
    return { paperId: options.activeAttachment.paperId, title: options.activeAttachment.title };
  if (options.activePaper) return options.activePaper;
  return options.checkedPapers?.length === 1 ? options.checkedPapers[0] : undefined;
}

export function choiceId(mode: ScopeMode): string {
  return mode.mode === "collection" && mode.includeSubcollections
    ? "collection-tree"
    : mode.mode;
}

/** Entries of the scope selector, in a fixed order, with why an entry cannot be used. */
export function scopeChoices(
  value: AgentContextValue,
  options: ScopeOptions,
): ScopeChoice[] {
  const probe = (mode: ScopeMode) => resolveScope({ ...value, scope: mode }, options);
  const entry = (mode: ScopeMode, label?: string): ScopeChoice => {
    const resolved = probe(mode);
    return {
      id: choiceId(mode),
      label: label ?? resolved.label,
      mode,
      available: !resolved.problem,
      reason: resolved.problem,
    };
  };
  const automatic = probe({ mode: "auto" });
  const checked = options.checkedPapers?.length ?? 0;
  const collection = options.collection;
  const choices: ScopeChoice[] = [
    { ...entry({ mode: "auto" }), label: `自动（${automatic.label}）`, available: true, reason: undefined },
    entry({ mode: "selection" }),
    entry({ mode: "current-attachment" }),
    {
      id: "pick-attachment",
      label: "指定附件…",
      available: Boolean(paperToPickFor(options)),
      reason: paperToPickFor(options) ? undefined : "先打开或选中一篇文献。",
    },
  ];
  // Listed while a detail page is in front, and for as long as it is the chosen scope: the
  // selector must show the scope in effect, also after the detail page was left.
  if (options.activePaper || value.scope.mode === "current-paper")
    choices.push(entry({ mode: "current-paper" }));
  choices.push(
    entry({ mode: "checked" }, checked ? undefined : "已勾选的文献"),
    entry(
      { mode: "collection", includeSubcollections: false },
      collection ? `当前分类：${short(collection.name, 24) || collection.key}` : undefined,
    ),
  );
  const tree = entry({ mode: "collection", includeSubcollections: true });
  if (collection && collection.hasSubcollections === false) {
    tree.available = false;
    tree.reason = "这个分类没有子分类。";
  }
  choices.push(tree, entry({ mode: "library" }), entry({ mode: "project", scope: value.scope.mode === "project" ? value.scope.scope : undefined }), entry({ mode: "none" }));
  if (value.scope.mode === "fixed") {
    const fixed = probe(value.scope);
    choices.push({
      id: "fixed",
      label: fixed.detail ? `${fixed.label}：${fixed.detail}` : fixed.label,
      mode: value.scope,
      available: true,
    });
  }
  return choices;
}

/** The state after `host.askAgent(ask)`: the asked scope is used as given. */
export function applyAsk(
  value: AgentContextValue,
  ask: Pick<AgentAsk, "scope">,
  label?: string,
): AgentContextValue {
  return {
    ...value,
    scope:
      ask.scope.kind === "selection"
        ? { mode: "selection" }
        : { mode: "fixed", scope: ask.scope, label },
  };
}

/**
 * The state after the reader selection was removed. A selection-only scope has nothing left
 * to refer to and follows the workbench again; every other scope stays what it is.
 */
export function withoutSelection(value: AgentContextValue): AgentContextValue {
  const scope = value.scope;
  const selectionOnly =
    scope.mode === "selection" || (scope.mode === "fixed" && scope.scope.kind === "selection");
  return selectionOnly ? { ...value, scope: { mode: "auto" } } : value;
}

const sameSource = (a: ExcludedSource, b: ExcludedSource) =>
  a.paperId === b.paperId && (a.attachmentKey ?? "") === (b.attachmentKey ?? "");

/** Leaves a source out of the context until it is restored. */
export function excludeSource(
  value: AgentContextValue,
  target: ExcludedSource,
): AgentContextValue {
  return value.excluded.some((entry) => sameSource(entry, target))
    ? value
    : { ...value, excluded: [...value.excluded, target] };
}

export function restoreSource(
  value: AgentContextValue,
  target: ExcludedSource,
): AgentContextValue {
  return {
    ...value,
    excluded: value.excluded.filter((entry) => !sameSource(entry, target)),
  };
}

/** "Ask about this attachment": the scope becomes exactly the picked PDF. */
export function specifyAttachment(
  value: AgentContextValue,
  ref: AttachmentRef,
  label?: string,
): AgentContextValue {
  return {
    ...value,
    scope: {
      mode: "fixed",
      scope: { kind: "attachment", paperId: ref.paperId, attachmentKey: ref.attachmentKey },
      label,
    },
    // Picking an attachment is a decision to use it.
    excluded: value.excluded.filter(
      (entry) =>
        entry.paperId !== ref.paperId ||
        (entry.attachmentKey !== undefined && entry.attachmentKey !== ref.attachmentKey),
    ),
  };
}

/**
 * The state after the user chose a PDF for one paper of the current scope. A scope that
 * itself names an attachment of that paper is rewritten; otherwise the choice is remembered
 * for the paper and travels with every request as an attachment choice.
 */
export function applyPick(
  value: AgentContextValue,
  options: ScopeOptions,
  ref: AttachmentRef,
  label?: string,
): AgentContextValue {
  const used = specifyAttachment(value, ref).excluded;
  const scope = resolveScope(value, options).scope;
  if (scope?.kind === "attachment" && scope.paperId === ref.paperId)
    return specifyAttachment(value, ref, label);
  if (
    scope?.kind === "papers" &&
    scope.items.some((item) => typeof item !== "string" && item.paperId === ref.paperId)
  )
    return {
      ...value,
      excluded: used,
      scope: {
        mode: "fixed",
        scope: {
          kind: "papers",
          items: scope.items.map((item) =>
            typeof item !== "string" && item.paperId === ref.paperId
              ? { paperId: ref.paperId, attachmentKey: ref.attachmentKey }
              : item,
          ),
        },
        label: value.scope.mode === "fixed" ? value.scope.label : undefined,
      },
    };
  return {
    ...value,
    excluded: used,
    picks: { ...value.picks, [ref.paperId]: ref.attachmentKey },
  };
}

/* ----------------------------------------------------------------------------- asking */

export type AskInput = {
  /** Absent: nothing is attached (a follow-up question). */
  scope?: AgentContextScope;
  scopeLabel?: string;
  question: string;
  /** Leads the context whenever present, whatever the scope. */
  selection?: AgentSelection;
  excluded?: ExcludedSource[];
  /** The PDF to read for a paper the scope lists without one. Nothing is stored. */
  attachmentChoices?: AttachmentRef[];
  budget?: Partial<ContextBudget>;
  /** An explicit per-paper choice also applies to formula retrieval. */
  explicitPerPaper?: boolean;
};

/** What the runtime reports about a prompt: from `agent.prompt` or the `agent.send` result. */
export type ReadingBudgetReceipt = {
  limitCharacters: number;
  scientificCharacters: number;
  omittedPassages: number;
  omittedCharacters: number;
  serializedCharacters?: number;
  serializedLimitCharacters?: number;
  promptCharacters?: number;
  promptLimitCharacters?: number;
  providedReferences?: string[];
  omittedReferences?: string[];
  omittedPassageReferences?: string[];
};

export type SendReceipt = {
  /** Characters of the whole prompt, instructions included. */
  promptCharacters: number;
  /** Characters of the evidence inside it. */
  evidenceCharacters: number;
  items: number;
  linkedPages: number;
  withoutPageLink: number;
  abstractOnly: number;
  /** Actual outbound budget; the locally retained context can contain omitted passages. */
  readingBudget?: ReadingBudgetReceipt;
  /** Set once the turn was really sent; a preview has none. */
  sentAt?: string;
};

/** What one question was given. Kept with the message so it can be inspected later. */
export type ContextRecord = {
  /** Packaged application chapters read for this question, separate from paper evidence. */
  applicationHelp?: import("../help/application-help-context.ts").ApplicationHelpSnapshot;
  /** Frozen command definition and actual execution scope; absent in older records. */
  commandInvocation?: import("../commands/command-registry.ts").CommandInvocation;
  agentTask?: import("../../shared/contracts.ts").AgentTaskContext;
  sessionId?: string;
  modelRunId?: string;
  /** Project tool reads stay outside the original Core-signed catalog. */
  workspaceId?: string;
  progressiveProject?: boolean;
  projectToolRound?: number;
  projectReadTrace?: import("../../shared/business-contracts.ts").BusinessToolReceipt[];
  progressivePaper?: boolean;
  paperToolRound?: number;
  paperReadTrace?: import("../../shared/business-contracts.ts").BusinessToolReceipt[];
  /** Explicit module/object origin; absent in records saved by earlier versions. */
  origin?: Row;
  /** Dynamic Skill identity and immutable content version used for this task. */
  skill?: Row;
  /** "提问", "多文献比较", ... */
  purpose: string;
  scope?: AgentContextScope;
  scopeLabel: string;
  question: string;
  preparedAt: string;
  promptCharacters?: number;
  /** Exactly the `context` passed to `agent.send`; absent when nothing was attached. */
  context?: ContextBundle;
  /** Request audit belongs outside a Core-signed project bundle. */
  sourceSnapshots?: Row[];
  historyRange?: Row;
  receipt?: SendReceipt;
  /**
   * Identifies the instructions together with the material: equal for two requests that
   * would send the same passages of the same index versions (see `findEarlierAnswer`).
   */
  material?: string;
};

export type PreparedAsk = {
  /** The question, passed to `agent.send` as `text`. */
  text: string;
  /** Passed to `agent.send` as `context`. */
  context: ContextBundle | undefined;
  record: ContextRecord;
  /** Identifies the inputs, so a preview can be reused for the send that follows it. */
  signature: string;
};

/** Nothing could be provided for the chosen scope. `record` says why, source by source. */
export class ContextEmptyError extends Error {
  record: ContextRecord;
  constructor(message: string, record: ContextRecord) {
    super(message);
    this.name = "ContextEmptyError";
    this.record = record;
  }
}

/** The selection as evidence: text and pages, without the layout the reader keeps with it. */
export function selectionEvidence(
  selection: AgentSelection | undefined,
): AgentSelection | undefined {
  if (!selection?.paperId) return undefined;
  const segments = (selection.segments ?? [])
    .filter((segment) => segment.quote?.trim())
    .map((segment) => ({ page: segment.page, quote: segment.quote }));
  if (!segments.length && !selection.quote?.trim()) return undefined;
  const evidence: AgentSelection = {
    paperId: selection.paperId,
    page: selection.page,
    quote: selection.quote,
  };
  if (selection.attachmentKey) evidence.attachmentKey = selection.attachmentKey;
  if (selection.attachmentSha256) evidence.attachmentSha256 = selection.attachmentSha256;
  if (selection.contentSha256) evidence.contentSha256 = selection.contentSha256;
  if (selection.libraryIdentity) evidence.libraryIdentity = selection.libraryIdentity;
  if (selection.sourceSnapshot !== undefined) evidence.sourceSnapshot = structuredClone(selection.sourceSnapshot);
  if (selection.snapshot !== undefined) evidence.snapshot = structuredClone(selection.snapshot);
  if (selection.title) evidence.title = selection.title;
  if (selection.endPage) evidence.endPage = selection.endPage;
  if (segments.length) evidence.segments = segments;
  return evidence;
}

/**
 * Drops what only Core needs from a `context.build` result: the parser's own markup of a
 * passage and local file paths. Quotes, pages and index versions are untouched.
 */
export function compactBundle(raw: Row | undefined): ContextBundle {
  // Core verifies every field of a project bundle, including its original shape.
  if (raw?.bundleKind === "project" || raw?.bundleKind === "paper-reading") return structuredClone(raw) as ContextBundle;
  const list = (value: unknown): Row[] => (Array.isArray(value) ? value : []);
  const items = list(raw?.items).map((item) => {
    const copy: Row = { ...item };
    delete copy.parserText;
    delete copy.source;
    delete copy.raw;
    return copy;
  });
  return {
    ...(raw ?? {}),
    items,
    sources: list(raw?.sources),
    coverage: raw?.coverage ?? {},
    omitted: list(raw?.omitted),
    warnings: list(raw?.warnings),
    characters: Number(raw?.characters) || 0,
    maxCharacters: Number(raw?.maxCharacters) || 0,
    partialCoverage: Boolean(raw?.partialCoverage),
  } as ContextBundle;
}

function hash(text: string): string {
  let value = 5381;
  for (let index = 0; index < text.length; index++)
    value = ((value << 5) + value + text.charCodeAt(index)) >>> 0;
  return value.toString(36) + "." + text.length;
}

/**
 * Identifies what a request sends: its text and, for every passage, where it is from and
 * which index version it was read from. Asking again with the same signature repeats an
 * inference whose answer already exists.
 */
export function materialSignature(text: string, context: ContextBundle | undefined): string {
  const items = (context?.items ?? []).map((item) => [
    item.reference,
    item.paperId,
    item.attachmentKey ?? "",
    item.id ?? item.sectionId ?? "",
    item.cache?.fingerprint ?? "",
    hash(String(item.quote ?? "")),
    item.page ?? "",
    item.sourceKind ?? "",
    item.sourceKey ?? "",
    item.version ?? null,
  ]);
  return hash(JSON.stringify([text.trim(), items, context?.bundleKind === "project" ? context.snapshot : null]));
}

/**
 * The answer an earlier, identical request received in this conversation, if any. Lets the
 * shell offer the existing answer instead of running the same inference again.
 */
export function findEarlierAnswer(
  messages: Row[],
  material: string | undefined,
  key = "contextRecord",
): { text: string; index: number } | undefined {
  if (!material) return undefined;
  for (let index = messages.length - 1; index >= 0; index--) {
    const message = messages[index];
    if (message.role !== "user" || message[key]?.material !== material) continue;
    const answer = messages.findIndex(
      (candidate, at) =>
        at > index &&
        candidate.role === "assistant" &&
        (message.uiOperationId === undefined || candidate.uiOperationId === message.uiOperationId),
    );
    const text = answer >= 0 ? String(messages[answer].text ?? "").trim() : "";
    if (text) return { text, index: answer };
  }
  return undefined;
}

/** Equal for two inputs that lead to the same request. */
export function askSignature(input: AskInput): string {
  const selection = input.scope ? selectionEvidence(input.selection) : undefined;
  return hash(
    JSON.stringify([
      input.question.trim(),
      input.scope ?? null,
      materialRevision(input.scope),
      selection ?? null,
      (input.excluded ?? [])
        .map((entry) => `${entry.paperId}::${entry.attachmentKey ?? ""}`)
        .sort(),
      (input.attachmentChoices ?? [])
        .map((entry) => `${entry.paperId}::${entry.attachmentKey}`)
        .sort(),
      input.budget?.maxCharacters ?? null,
      input.budget?.perPaper ?? null,
      Boolean(input.explicitPerPaper),
    ]),
  );
}

/** Whether a preview may be sent as it is: same inputs and recent enough to trust. */
export function reusable(
  prepared: PreparedAsk | undefined,
  input: AskInput,
  now = Date.now(),
  maxAgeMs = 120_000,
): prepared is PreparedAsk {
  if (!prepared || prepared.signature !== askSignature(input)) return false;
  const age = now - Date.parse(prepared.record.preparedAt);
  return age >= 0 && age <= maxAgeMs;
}

/** Why a context is empty, in the words Core gave for each source. */
export function emptyContextMessage(context: ContextBundle): string {
  const sources = context.sources.filter(
    (source) => String(source.level) !== "user-selection",
  );
  const reasons = sources.slice(0, 3).map((source) => {
    const name = `《${short(source.title, 40) || source.paperId}》`;
    const reason = String(source.reason ?? "").replace(/[。；;.\s]+$/, "");
    return reason ? `${name}：${reason}` : name;
  });
  const more = sources.length > 3 ? `（共 ${sources.length} 个来源）` : "";
  return (
    "所选范围内没有可以提供给 AI 的原文或摘要，问题没有发送。" +
    (reasons.length ? `${reasons.join("；")}${more}。` : "") +
    "可以选择附件、建立索引，或改用其他范围。"
  );
}

export function excludedArgs(excluded: ExcludedSource[] | undefined): Row[] {
  return (excluded ?? []).map((entry) =>
    entry.attachmentKey
      ? { paperId: entry.paperId, attachmentKey: entry.attachmentKey }
      : { paperId: entry.paperId },
  );
}

/** What a request says about sources besides its scope: exclusions and attachment choices. */
export function sourceArgs(input: Pick<AskInput, "excluded" | "attachmentChoices">): Row {
  const args: Row = {};
  const excluded = excludedArgs(input.excluded);
  if (excluded.length) args.excluded = excluded;
  const choices = (input.attachmentChoices ?? []).map((choice) => ({
    paperId: choice.paperId,
    attachmentKey: choice.attachmentKey,
  }));
  if (choices.length) args.attachmentChoices = choices;
  return args;
}

/**
 * Prepares one question. The selection leads when there is one; a selection-only scope
 * retrieves nothing; every other scope goes through `context.build`, which reads the
 * strictly matched MinerU index, else the PDF text layer, else the abstract, and says which.
 * Throws `ContextEmptyError` when the scope has nothing to offer.
 */
export async function prepareAsk(
  call: CoreCall,
  input: AskInput,
  now: () => Date = () => new Date(),
): Promise<PreparedAsk> {
  const question = input.question.trim();
  if (!question) throw new Error("请输入问题。");
  const signature = askSignature(input);
  const record: ContextRecord = {
    purpose: "提问",
    scope: input.scope,
    scopeLabel: input.scopeLabel ?? "",
    question,
    preparedAt: now().toISOString(),
  };
  // A follow-up: nothing is retrieved and nothing is attached.
  if (!input.scope)
    return {
      text: question,
      context: undefined,
      // No material: a follow-up depends on the conversation, so it is never "the same".
      record: { ...record, scopeLabel: input.scopeLabel || "不附加文献资料" },
      signature,
    };
  const scope = input.scope;
  if (scope.kind === "project") {
    const context = compactBundle(await call("context.project.build", {
      projectId: scope.projectId, question, scope, ...input.budget,
    }));
    if (context.bundleKind !== "project" || context.projectId !== scope.projectId || context.question !== question)
      throw new Error("项目资料回执与本次问题或项目不一致，请重新准备资料。");
    record.context = context;
    if (!context.items.length) throw new ContextEmptyError("当前项目范围没有提供可用资料，请检查项目关联和所选资料。", record);
    record.material = materialSignature(question, context);
    return { text: question, context, record, signature };
  }
  const selection = selectionEvidence(input.selection);
  if (scope.kind === "selection" && !selection)
    throw new Error("没有选中的原文。在 PDF 中选中一段文字，或改用其他上下文范围。");
  const args: Row = { question, scope };
  if (selection) args.selection = selection;
  if (scope.kind !== "selection") {
    const equations = /公式|方程|注意力|损失函数|符号(?:含义|定义)|\b(?:equations?|formulas?|attention|notation|loss function)\b/i.test(question);
    if (equations) args.retrievalIntent = "equations";
    Object.assign(args, sourceArgs(input));
    if (input.budget?.maxCharacters) args.maxCharacters = input.budget.maxCharacters;
    const presetBudget = budgetPresets.some(preset => preset.maxCharacters === input.budget?.maxCharacters && preset.perPaper === input.budget?.perPaper);
    // Formula candidates follow the same character budget; a preset's small text-passage
    // count must not silently turn "every formula" into four chapter openings.
    if (input.budget?.perPaper && !(equations && presetBudget && !input.explicitPerPaper)) args.perPaper = input.budget.perPaper;
  }
  const context = compactBundle(await call("context.build", args));
  record.context = context;
  if (!context.items.length)
    throw new ContextEmptyError(emptyContextMessage(context), record);
  record.material = materialSignature(question, context);
  return { text: question, context, record, signature };
}

/**
 * What to add when a question could not be given its literature. With nothing in front of
 * the user the automatic scope is the whole indexed library; a question that needs no
 * literature at all (a greeting, a follow-up) then fails for a reason its author never
 * chose. The way out is named. Any scope the user chose, or that follows something that
 * is open, needs no such hint: its own message says what is missing.
 */
export function withoutLiteratureHint(value: AgentContextValue, options: ScopeOptions): string {
  const resolved = resolveScope(value, options);
  return resolved.auto && resolved.mode === "library"
    ? "如果这个问题不需要文献资料，请把“资料范围”改为“不附加文献资料”后再发送。"
    : "";
}

/** The input of `prepareAsk` for the current state of the controls. */
export function askInput(
  value: AgentContextValue,
  options: ScopeOptions,
  question: string,
): AskInput {
  const resolved = resolveScope(value, options);
  if (resolved.problem) throw new Error(resolved.problem);
  return {
    scope: resolved.scope,
    scopeLabel: resolved.detail ? `${resolved.label}：${resolved.detail}` : resolved.label,
    question,
    // "Attach nothing" means nothing: a selection still held in the reader is not sent.
    selection: resolved.mode === "none" ? undefined : options.selection,
    excluded: value.excluded,
    attachmentChoices: Object.entries(value.picks).map(([paperId, attachmentKey]) => ({
      paperId,
      attachmentKey,
    })),
    budget: contextBudget(value),
    ...(perPaperChoices.some(amount => amount === value.readingBudget?.perPaper) ? { explicitPerPaper: true } : {}),
  };
}

/**
 * Rechecks the decided attachments of material already prepared. The snapshot verifies
 * availability and known content versions; it never replaces the preview's passages.
 */
export async function verifyPreparedContext(
  call: CoreCall,
  context: ContextBundle | undefined,
  contextQuestion?: string,
): Promise<void> {
  if (context?.bundleKind === "paper-reading") {
    await call("context.paper.verify", { bundle: context, question: contextQuestion || context.question });
    return;
  }
  if (context?.bundleKind === "context-analysis") {
    await call("context-analysis.verify", { bundle: context, question: contextQuestion });
    return;
  }
  if (context?.bundleKind === "project") {
    if (!contextQuestion?.trim() || contextQuestion.trim() !== context.question)
      throw new Error("本次项目问题与已准备的资料不一致，请重新检索后发送。");
    await call("context.project.verify", { bundle: context, question: contextQuestion.trim() });
    return;
  }
  if (!context || !Array.isArray(context.items) || !context.items.length) return;
  const preparedSources = Array.isArray(context.sources) ? context.sources : [];
  const targets = new Map<string, AttachmentRef & {
    title: string;
    levels: Set<string>;
    fingerprints: Set<string>;
    hashes: Set<string>;
    libraries: Set<string>;
  }>();
  for (const item of context.items) {
    if (!item.paperId || !item.attachmentKey || !String(item.quote ?? "").trim()) continue;
    const identity = `${item.paperId}::${item.attachmentKey}`;
    const source = preparedSources.find((entry) => entry.paperId === item.paperId && entry.attachmentKey === item.attachmentKey && entry.level !== "user-selection");
    let target = targets.get(identity);
    if (!target) {
      target = { paperId: item.paperId, attachmentKey: item.attachmentKey, title: String(item.paperTitle || source?.title || item.paperId), levels: new Set(), fingerprints: new Set(), hashes: new Set(), libraries: new Set() };
      targets.set(identity, target);
    }
    const level = String(item.level || source?.level || "");
    if (level.startsWith("fulltext")) {
      target.levels.add(level);
      const fingerprint = String(item.cache?.fingerprint || source?.index?.fingerprint || "");
      if (fingerprint) target.fingerprints.add(fingerprint);
    }
    const ownSnapshots = [item.sourceSnapshot, item.snapshot].filter((value) => value && typeof value === "object");
    const snapshots = [...ownSnapshots, source?.sourceSnapshot, source?.snapshot].filter((value) => value && typeof value === "object");
    const ownHashes = [item.attachmentSha256, item.contentSha256, ...ownSnapshots.flatMap((value) => [value.contentSha256, value.attachmentSha256])].filter((value): value is string => typeof value === "string" && !!value);
    const selectionSource = level === "user-selection" || item.kind === "selection";
    const hashes = selectionSource ? ownHashes : [...ownHashes, source?.attachmentSha256, ...snapshots.flatMap((value) => [value.contentSha256, value.attachmentSha256])].filter((value): value is string => typeof value === "string" && !!value);
    if (selectionSource && (!ownHashes.length || ownHashes.some((value) => !/^[a-f0-9]{64}$/i.test(value))))
      throw new Error("选区未记录可核验的旧 PDF 内容版本，问题没有发送。请重新选择原文并重新准备资料后再发送。");
    if (selectionSource && ownSnapshots.some((snapshot) => (snapshot.paperId && snapshot.paperId !== item.paperId) || (snapshot.attachmentKey && snapshot.attachmentKey !== item.attachmentKey)))
      throw new Error("选区的来源快照与文献或附件身份不一致，问题没有发送。请重新选择原文并重新准备资料后再发送。");
    for (const hash of hashes) target.hashes.add(hash.toLowerCase());
    for (const library of [item.libraryIdentity, source?.libraryIdentity, ...snapshots.map((value) => value.libraryIdentity)])
      if (typeof library === "string" && library) target.libraries.add(library);
  }
  if (!targets.size) return;
  const snapshot = await call("context.build", {
    scope: { kind: "papers", items: [...targets.values()].map(({ paperId, attachmentKey }) => ({ paperId, attachmentKey })) },
    sourcesOnly: true,
  });
  const sources: Row[] = Array.isArray(snapshot?.sources) ? snapshot.sources : [];
  const unavailable = ["paper-not-found", "attachment-not-found", "attachment-not-pdf", "attachment-file-missing", "attachment-preferred-unavailable", "attachment-lookup-failed", "no-pdf-attachment", "attachment-file-changed", "attachment-content-changed", "excluded"];
  for (const target of targets.values()) {
    const current = sources.find((source) => source.paperId === target.paperId && source.attachmentKey === target.attachmentKey);
    let reason = "";
    if (!current) reason = sources.find((source) => source.paperId === target.paperId && !source.attachmentKey)?.reason || "所选附件当前无法确认，可能已删除或不可用";
    else if (unavailable.includes(String(current.cause || "")) || current.level === "excluded") reason = current.reason || "所选附件当前不可用或内容已变化";
    else if ([...target.levels].some((level) => current.level !== level)) reason = current.reason || "原先读取的全文索引已降级或改用其他来源";
    else if ([...target.fingerprints].some((fingerprint) => fingerprint !== current.index?.fingerprint)) reason = "原先读取的索引版本已变化";
    else if (target.libraries.size && [...target.libraries].some((library) => library !== (current.libraryIdentity || current.sourceSnapshot?.libraryIdentity || current.snapshot?.libraryIdentity))) reason = "当前文献库身份与选文来源不同或无法核验";
    else if (target.hashes.size && ![current.attachmentSha256, current.sourceSnapshot?.contentSha256, current.snapshot?.contentSha256].some((hash) => typeof hash === "string" && hash)) reason = "附件当前没有提供可核验的内容哈希";
    else if (target.hashes.size && [...target.hashes].some((hash) => hash !== String(current.attachmentSha256 || current.sourceSnapshot?.contentSha256 || current.snapshot?.contentSha256 || "").toLowerCase())) reason = "附件当前已记录的内容哈希与选文来源不同";
    if (reason) throw new Error(`文献资料已变化或当前不可用，问题没有发送。《${short(target.title, 48)}》附件 ${target.attachmentKey}：${reason}。请核对当前附件并重新准备资料后再发送。`);
  }
}

export async function prepareForSend(
  call: CoreCall,
  value: AgentContextValue,
  options: ScopeOptions,
  question: string,
  preview?: PreparedAsk,
  now: () => Date = () => new Date(),
): Promise<PreparedAsk> {
  const input = askInput(value, options, question);
  const preparationSources = (context: ContextBundle | undefined): Row[] =>
    context?.bundleKind === "project" ? context.preparationSources || [] : context?.sources || [];
  const prepareMaterials = async (context: ContextBundle | undefined) => {
    if (!options.prepareMaterials) return false;
    const sources = preparationSources(context);
    const snapshots = context?.bundleKind === "project" ? sources.filter(source => source.attachmentKey && source.level !== "excluded")
      .map(source => source.sourceSnapshot || source.snapshot).filter(Boolean) : [];
    if (snapshots.length) await verifySourceSnapshots(call, { sourceSnapshots: snapshots });
    const changed = await options.prepareMaterials(sources);
    // A preparation may create an index, but must not silently rebind a replaced PDF.
    if (snapshots.length) await verifySourceSnapshots(call, { sourceSnapshots: snapshots });
    return changed;
  };
  if (preview?.signature === askSignature(input)) {
    if (preview.context?.bundleKind === "project") await verifyPreparedContext(call, preview.context, input.question);
    const refreshed = await prepareMaterials(preview.context);
    // Expiration may request a fresh preparation, but cannot hide a changed old source.
    if (preview.context?.bundleKind !== "project") await verifyPreparedContext(call, preview.context, input.question);
    if (!refreshed && reusable(preview, input, now().getTime())) return preview;
  }
  let prepared: PreparedAsk;
  try { prepared = await prepareAsk(call, input, now); }
  catch (error) {
    if (!(error instanceof ContextEmptyError) || !options.prepareMaterials ||
        !await prepareMaterials(error.record.context)) throw error;
    prepared = await prepareAsk(call, input, now);
  }
  if (await prepareMaterials(prepared.context))
    prepared = await prepareAsk(call, input, now);
  await verifyPreparedContext(call, prepared.context, input.question);
  return prepared;
}

/**
 * Checks a scope without a question: which sources there are and how each can be read.
 * Nothing is retrieved, so the record has sources and coverage but no passages.
 */
export async function checkScope(
  call: CoreCall,
  input: Omit<AskInput, "question">,
  now: () => Date = () => new Date(),
): Promise<ContextRecord> {
  const record: ContextRecord = {
    purpose: "范围检查",
    scope: input.scope,
    scopeLabel: input.scopeLabel ?? "",
    question: "",
    preparedAt: now().toISOString(),
  };
  if (!input.scope) return record;
  if (input.scope.kind === "project") {
    record.context = compactBundle(await call("context.project.build", { projectId: input.scope.projectId, question: "查看项目资料范围", scope: input.scope, ...input.budget }));
    return record;
  }
  const args: Row = { scope: input.scope, sourcesOnly: true };
  const selection = selectionEvidence(input.selection);
  if (selection) args.selection = selection;
  if (input.scope.kind !== "selection") Object.assign(args, sourceArgs(input));
  record.context = compactBundle(await call("context.build", args));
  return record;
}

/** Adds what the runtime reported: `agent.prompt` for a preview, `agent.send` for a turn. */
export function withReceipt(
  record: ContextRecord,
  response: Row | undefined,
  sentAt?: string,
): ContextRecord {
  const characters = Number(response?.promptCharacters ?? response?.characters);
  if (!Number.isFinite(characters) || characters <= 0) return record;
  const evidence: Row = response?.evidence ?? {};
  const count = (key: string) => Number(evidence[key]) || 0;
  const receipt: SendReceipt = {
    promptCharacters: characters,
    evidenceCharacters: count("evidenceCharacters"),
    items: count("items"),
    linkedPages: count("linkedPages"),
    withoutPageLink: count("withoutPageLink"),
    abstractOnly: count("abstractOnly"),
  };
  const budget = response?.readingBudget ?? evidence.readingBudget;
  const nonnegative = (key: string) => typeof budget?.[key] === "number" && Number.isFinite(budget[key]) && budget[key] >= 0;
  if (budget && nonnegative("limitCharacters") && budget.limitCharacters > 0 &&
    ["scientificCharacters", "omittedPassages", "omittedCharacters"].every(nonnegative)) {
    receipt.readingBudget = {
      limitCharacters: budget.limitCharacters,
      scientificCharacters: budget.scientificCharacters,
      omittedPassages: budget.omittedPassages,
      omittedCharacters: budget.omittedCharacters,
    };
    for (const key of ["serializedCharacters", "serializedLimitCharacters", "promptCharacters", "promptLimitCharacters"] as const)
      if (nonnegative(key)) receipt.readingBudget[key] = budget[key];
    for (const key of ["providedReferences", "omittedReferences", "omittedPassageReferences"] as const)
      if (Array.isArray(budget[key])) receipt.readingBudget[key] = budget[key].filter((reference: unknown): reference is string => typeof reference === "string" && Boolean(reference.trim()));
  }
  if (sentAt) receipt.sentAt = sentAt;
  return { ...record, receipt };
}

/**
 * A rough token count of a prompt. Models tokenise differently: this assumes about four
 * Latin characters or one and a half CJK characters per token and is shown as an estimate.
 */
export function estimateTokens(text: string): number {
  let narrow = 0;
  let wide = 0;
  for (const character of text) {
    if (character.codePointAt(0)! > 0x2e7f) wide++;
    else narrow++;
  }
  return Math.round(narrow / 4 + wide / 1.5);
}

/** The question for a quick action on a selection. Page links come from the context. */
export function selectionQuestion(action: string): string {
  const verb = action.trim();
  if (verb === "翻译")
    return "将选中的论文原文翻译为中文，保留公式、符号与单位；逐段给出译文，并附对应选文片段的页码链接。";
  return `${verb || "解释"}选中的论文原文。保留关键符号、公式与单位，用中文说明；每个要点后给出对应选文片段的页码链接。`;
}

/**
 * A record for a message stored before records existed, from the `context` it was sent
 * with: a reader selection or a 0.1.3 evidence bundle. A selection keeps its pages, which
 * the user picked in the reader. Pages of an old bundle were never checked against the PDF
 * and are therefore not link targets.
 */
export function legacyRecord(
  context: Row | undefined,
  question = "",
  preparedAt = "",
): ContextRecord | undefined {
  if (!context || typeof context !== "object") return undefined;
  const base = { purpose: "提问", scopeLabel: "", question, preparedAt };
  if (context.bundleKind === "project")
    return { ...base, question: question || context.question, scope: structuredClone(context.scope), context: structuredClone(context) as ContextBundle };
  if (Array.isArray(context.items)) {
    const items = context.items.map((item: Row) => {
      const oldSelection = item.level === "user-selection" || item.kind === "selection";
      const versionKnown = item.attachmentKey && /^[a-f0-9]{64}$/i.test(String(item.attachmentSha256 || item.sourceSnapshot?.contentSha256 || item.snapshot?.contentSha256 || ""));
      return {
        ...item,
        pageLinkable: item.pageLinkable === true && (!oldSelection || !!versionKnown),
        pageStatus: oldSelection && !versionKnown ? "unknown" : item.pageStatus ?? (item.page ? "parser-page-unverified" : "unknown"),
      };
    });
    return { ...base, context: compactBundle({ ...context, items }) };
  }
  const selection = selectionEvidence(context as AgentSelection);
  if (!selection) return undefined;
  const parts = selection.segments?.length
    ? selection.segments
    : [{ page: selection.page, quote: selection.quote }];
  const items = parts.map((part, index) => {
    const page = Number.isInteger(part.page) && part.page > 0 ? part.page : null;
    return {
      reference: `S${index + 1}`,
      paperId: selection.paperId,
      paperTitle: selection.title,
      attachmentKey: selection.attachmentKey ?? null,
      quote: part.quote,
      page,
      pageStatus: "unknown",
      pageLinkable: false,
      level: "user-selection",
      kind: "selection",
      verification: "user-provided-source-unverified",
      selectionSnapshot: selection.sourceSnapshot ?? selection.snapshot,
      section: "",
    };
  });
  return {
    ...base,
    scope: { kind: "selection" },
    scopeLabel: "仅当前选区",
    context: compactBundle({
      items,
      sources: [
        {
          paperId: selection.paperId,
          title: selection.title,
          attachmentKey: selection.attachmentKey ?? null,
          level: "user-selection",
          retrieval: "user-selection",
          included: items.length,
        },
      ],
      scope: { kind: "selection" },
    }),
  };
}

/* ----------------------------------------------------------------------------- storing */

function quoteCharacters(record: ContextRecord | undefined): number {
  return (record?.context?.items ?? []).reduce(
    (total, item) => total + String(item.quote ?? "").length,
    0,
  );
}

/** A record whose quotes are cut to their opening; says so on every shortened passage. */
export function shortenRecord(record: ContextRecord, quoteLength = 240): ContextRecord {
  if (!record.context) return record;
  const items = record.context.items.map((item) => {
    const quote = String(item.quote ?? "");
    return quote.length > quoteLength
      ? { ...item, quote: quote.slice(0, quoteLength), quoteShortened: true, quoteCharacters: quote.length }
      : item;
  });
  return { ...record, context: { ...record.context, items, storedShortened: true } };
}

/**
 * Bounds what a conversation stores. The newest records keep their full quotes; once
 * `limit` characters of quotes are used, older records keep only the opening of each
 * passage. Sources, pages and references are always kept.
 */
export function limitStoredRecords<T extends Row>(
  messages: T[],
  limit = 240_000,
  key = "contextRecord",
): T[] {
  let used = 0;
  const kept = [...messages];
  for (let index = kept.length - 1; index >= 0; index--) {
    const record: ContextRecord | undefined = kept[index][key];
    if (!record?.context) continue;
    used += quoteCharacters(record);
    if (used > limit && !record.context.storedShortened)
      kept[index] = { ...kept[index], [key]: shortenRecord(record) };
  }
  return kept;
}
