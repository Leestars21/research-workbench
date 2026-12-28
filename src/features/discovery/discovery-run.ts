/**
 * Iterative literature discovery, as the UI drives it.
 *
 * Core executes one round per call and decides, from the recorded state of the run, what
 * the next round would be and when to stop. This module asks for rounds until Core says
 * stop or the user does, and describes a run strictly by what was executed: a run that
 * performed one round is not presented as a multi-round search.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";
import { extractJson } from "../research/model-output.ts";
import type { CoreCall } from "../research/types.ts";

/* -------------------------------------------------------------------------------- plan */

export type PlanQuery = { query: string; origin: string; basis: string };
export type Plan = {
  /** `rule-based` (Core), `model` (decomposed by a model) or `user` (edited by hand). */
  method: string;
  model?: string;
  subQuestions: string[];
  queries: PlanQuery[];
  notes?: string[];
};

export function planPrompt(question: string): string {
  return [
    "为下面的研究问题制定学术文献检索计划。检索对象是 OpenAlex 与 Crossref 的题名和摘要，它们以英文文献为主。",
    "只输出一个 JSON 对象，不要输出其他文字：",
    '{"subQuestions":["…"],"queries":[{"query":"…","origin":"sub-question","basis":"…"}]}',
    "要求：",
    "- subQuestions：把问题拆成 2 至 4 个可以分别检索的子问题，用中文写；问题本身已经足够具体时可以只有 1 个。",
    "- queries：4 至 8 条英文关键词查询，每条 3 至 7 个词，不要写成完整句子，不要使用布尔运算符或引号。",
    "- 查询要覆盖每个子问题，并包含同义词或不同表述的变体（例如 surrogate model / metamodel）。",
    "- origin 取 question（针对原问题）、sub-question（针对某个子问题）或 synonym（同义词变体）；basis 用一句中文说明这条查询对应什么。",
    "- 只做检索计划，不要回答问题，也不要编造文献。",
    "",
    "研究问题：",
    question.trim(),
  ].join("\n");
}

const ORIGINS = ["question", "sub-question", "synonym"];

/** A model's plan, cleaned: unusable queries are dropped rather than repaired. */
export function parsePlan(
  text: string,
  model: string,
): { plan: Plan } | { error: string } {
  const parsed = extractJson(text);
  if ("error" in parsed) return { error: `模型的检索计划无法解析：${parsed.error}` };
  const value = parsed.value as any;
  const rawQueries: unknown[] = Array.isArray(value?.queries) ? value.queries : [];
  const queries: PlanQuery[] = [];
  for (const entry of rawQueries) {
    const row = (typeof entry === "string" ? { query: entry } : entry || {}) as Row;
    const query = String(row.query ?? "").replace(/["“”()]/g, " ").replace(/\s+/g, " ").trim();
    const words = query.split(" ").filter(Boolean);
    // The indexes are searched in English; a query has to be a handful of keywords.
    if (words.length < 2 || words.length > 12 || !/^[\x20-\x7e]+$/.test(query)) continue;
    if (queries.some((known) => known.query.toLowerCase() === query.toLowerCase())) continue;
    queries.push({
      query,
      origin: ORIGINS.includes(String(row.origin)) ? String(row.origin) : "question",
      basis: String(row.basis ?? "").slice(0, 200),
    });
    if (queries.length >= 8) break;
  }
  if (!queries.length)
    return { error: "模型的检索计划中没有可用的英文关键词查询。" };
  const subQuestions = (Array.isArray(value?.subQuestions) ? value.subQuestions : [])
    .filter((entry: unknown): entry is string => typeof entry === "string" && !!entry.trim())
    .map((entry: string) => entry.trim().slice(0, 300))
    .slice(0, 6);
  return { plan: { method: "model", model, subQuestions, queries } };
}

/** One query per line, for editing by hand. */
export function planQueryText(plan: Plan | undefined): string {
  return (plan?.queries || []).map((query) => query.query).join("\n");
}
/**
 * The plan after the user edited the query list. Lines that were kept retain their origin;
 * the plan as a whole counts as the user's once anything was changed.
 */
export function editedPlan(plan: Plan | undefined, text: string): Plan | undefined {
  const lines = [...new Set(text.split("\n").map((line) => line.replace(/\s+/g, " ").trim()).filter(Boolean))].slice(0, 12);
  if (!lines.length) return undefined;
  const known = new Map((plan?.queries || []).map((query) => [query.query, query]));
  const queries = lines.map(
    (line) => known.get(line) || { query: line, origin: "user", basis: "用户填写" },
  );
  const unchanged =
    !!plan &&
    queries.length === plan.queries.length &&
    queries.every((query, index) => query === plan.queries[index]);
  return unchanged
    ? plan
    : { method: "user", subQuestions: plan?.subQuestions || [], queries, notes: plan?.notes };
}

export function planMethodLabel(plan: Row | undefined): string {
  switch (plan?.method) {
    case "model":
      return plan.model ? `模型拆解（${plan.model}）` : "模型拆解";
    case "user":
      return "用户填写";
    default:
      return "规则生成（未使用模型）";
  }
}

/* ------------------------------------------------------------------------------ budget */

export type Budget = {
  maxRounds: number;
  maxRequests: number;
  maxCandidates: number;
  perQuery: number;
};
export const defaultBudget: Budget = {
  maxRounds: 3,
  maxRequests: 24,
  maxCandidates: 120,
  perQuery: 15,
};
/** The limits Core enforces; shown so the form never promises more than will run. */
export function clampBudget(budget: Partial<Budget>): Budget {
  const within = (value: unknown, fallback: number, low: number, high: number) => {
    const number = Math.round(Number(value));
    return Number.isFinite(number) ? Math.min(high, Math.max(low, number)) : fallback;
  };
  return {
    maxRounds: within(budget.maxRounds, defaultBudget.maxRounds, 1, 6),
    maxRequests: within(budget.maxRequests, defaultBudget.maxRequests, 2, 80),
    maxCandidates: within(budget.maxCandidates, defaultBudget.maxCandidates, 10, 400),
    perQuery: within(budget.perQuery, defaultBudget.perQuery, 5, 40),
  };
}

/**
 * The time window of a single pass. Core searches at most the last five years there, so a
 * longer window (or "all years") chosen for a multi-round run is shown and sent as five
 * years instead of being shortened silently.
 */
export const SINGLE_WINDOW_MAX = 1825;
export function singleWindowDays(days: number): number {
  return Number.isFinite(days) && days > 0 ? Math.min(Math.round(days), SINGLE_WINDOW_MAX) : SINGLE_WINDOW_MAX;
}

/* --------------------------------------------------------------------------------- run */

/** Adds candidates that are not listed yet; a paper appears once however often it is found. */
export function mergeCandidates(current: Row[], added: Row[]): Row[] {
  const seen = new Set(current.map((paper) => String(paper.id)));
  const out = [...current];
  for (const paper of added) {
    const id = String(paper.id || "");
    if (!id || seen.has(id)) continue;
    seen.add(id);
    out.push(paper);
  }
  return out;
}

export type DiscoveryView = {
  runId: string;
  /** Rounds that were executed, in order. Nothing planned appears here. */
  rounds: Row[];
  items: Row[];
  usage: Row;
  /** What Core would do next, or why it stopped. */
  next?: Row;
  /** True while a round is being executed. */
  executing: boolean;
};

export type DiscoveryRequest = {
  question: string;
  plan?: Plan;
  budget?: Partial<Budget>;
  /** Limit keyword search to works published in the last N days; omit for all years. */
  windowDays?: number;
  expandCitations?: boolean;
  runId?: string;
  onUpdate?: (view: DiscoveryView) => void;
  /** Asked between rounds; true ends the run with the rounds already executed. */
  shouldStop?: () => boolean;
  /**
   * Asked when `shouldStop` ended the loop. True leaves the run waiting, so it can be
   * continued later, instead of closing it (the view went away; nobody chose to stop).
   */
  leaveOpen?: () => boolean;
};
type Control = Pick<DiscoveryRequest, "onUpdate" | "shouldStop" | "leaveOpen">;
type LoopEnd = { failure?: unknown; stoppedByCaller: boolean };

async function rounds(call: CoreCall, view: DiscoveryView, request: Control): Promise<LoopEnd> {
  // Core's own limit is 6 rounds; the bound only guards against a loop that never stops.
  for (let i = 0; i < 12; i += 1) {
    if (request.shouldStop?.()) return { stoppedByCaller: true };
    view.executing = true;
    request.onUpdate?.({ ...view });
    let step: Row;
    try {
      step = await call("discovery.iterative.round", { runId: view.runId });
    } catch (failure) {
      view.executing = false;
      request.onUpdate?.({ ...view });
      return { failure, stoppedByCaller: false };
    }
    view.executing = false;
    if (step.round) view.rounds = [...view.rounds, step.round];
    view.items = mergeCandidates(view.items, (step.newItems || []) as Row[]);
    view.usage = step.usage || view.usage;
    view.next = step.stop || step.next;
    request.onUpdate?.({ ...view });
    if (step.stop) return { stoppedByCaller: false };
  }
  return { stoppedByCaller: false };
}

async function finish(call: CoreCall, view: DiscoveryView, end: LoopEnd, request: Control): Promise<Row> {
  // Left waiting: the record as it stands, to be continued or closed later.
  if (end.stoppedByCaller && request.leaveOpen?.())
    return (await call("discovery.status", { runId: view.runId })) as Row;
  // Otherwise the run is closed, so its report describes exactly what was executed.
  const run = (await call("discovery.iterative.finish", { runId: view.runId })) as Row;
  if (end.failure !== undefined)
    run.roundError = end.failure instanceof Error ? end.failure.message : String(end.failure);
  return run;
}

/**
 * Starts a run and executes rounds until Core reports a stop condition, the user stops,
 * or a round fails. Returns the closed run; `roundError` is set when a round failed.
 */
export async function runDiscovery(call: CoreCall, request: DiscoveryRequest): Promise<Row> {
  const started = (await call("discovery.iterative.start", {
    question: request.question,
    plan: request.plan,
    budget: request.budget ? clampBudget(request.budget) : undefined,
    windowDays: request.windowDays,
    expandCitations: request.expandCitations,
    runId: request.runId,
  })) as Row;
  const view: DiscoveryView = {
    runId: String(started.runId),
    rounds: [],
    items: [],
    usage: started.usage || {},
    next: started.next,
    executing: false,
  };
  request.onUpdate?.({ ...view });
  return finish(call, view, await rounds(call, view, request), request);
}

/** Continues a run that was left waiting between rounds (the view or the program was closed). */
export async function resumeDiscovery(call: CoreCall, run: Row, request: Control = {}): Promise<Row> {
  const view: DiscoveryView = {
    runId: String(run.runId),
    rounds: [...((run.rounds || []) as Row[])],
    items: [...((run.items || []) as Row[])],
    usage: run.usage || {},
    next: run.next,
    executing: false,
  };
  return finish(call, view, await rounds(call, view, request), request);
}

/** An unfinished multi-round run: what the user can do with it. */
export function openRunActions(run: Row | undefined): { resume: boolean; close: boolean } {
  if (!isIterative(run) || run?.finishedAt != null) return { resume: false, close: false };
  const state = String(run?.state || "");
  return {
    // Only a run that waits between rounds can take another round.
    resume: state === "waiting",
    // A run that was cancelled or interrupted mid-way still has its rounds to report.
    close: ["waiting", "cancelled", "interrupted"].includes(state),
  };
}

/* ------------------------------------------------------------------------- description */

export const runStates: Record<string, string> = {
  waiting: "等待下一轮",
  running: "检索中",
  completed: "已完成",
  partial: "部分来源失败",
  failed: "检索失败",
  cancelled: "已取消",
  interrupted: "运行已中断",
};

export function isIterative(run: Row | undefined): boolean {
  return run?.mode === "iterative";
}
export function executedRounds(run: Row | undefined): number {
  return Array.isArray(run?.rounds) ? run.rounds.length : 0;
}
/**
 * What kind of search this was, by what actually ran. "多轮检索" needs at least two
 * executed rounds; a multi-round plan that stopped after one is reported as one round.
 */
export function runKind(run: Row | undefined): string {
  if (!isIterative(run)) return "单轮检索";
  const executed = executedRounds(run);
  if (executed >= 2) return `多轮检索 · 已执行 ${executed} 轮`;
  if (executed === 1) return "只执行了 1 轮（未形成多轮检索）";
  return "尚未执行任何一轮";
}

const ROUND_KINDS: Record<string, string> = { search: "关键词检索", citations: "引用扩展" };
const DIRECTIONS: Record<string, string> = {
  references: "参考文献",
  citing: "施引文献",
  lookup: "查找起点",
};
const ATTEMPT_STATES: Record<string, string> = { ok: "成功", empty: "无结果", failed: "失败" };

export type AttemptRow = {
  round: number;
  kind: string;
  /** The query, or the seed paper and direction of a citation expansion. */
  subject: string;
  source: string;
  status: "ok" | "empty" | "failed";
  statusLabel: string;
  /** A count, or "未知" for a failed request: failure is never shown as zero. */
  hits: string;
  added: string;
  duplicates: string;
  note: string;
};

/** One row per request that was made, plus the lookups that needed none. */
export function attemptRows(run: Row | undefined): AttemptRow[] {
  const out: AttemptRow[] = [];
  const number = (value: unknown) => (typeof value === "number" ? String(value) : "未知");
  for (const round of (run?.rounds || []) as Row[]) {
    for (const attempt of (round.attempts || []) as Row[]) {
      const failed = attempt.status === "failed";
      out.push({
        round: Number(round.round),
        kind: ROUND_KINDS[String(round.kind)] || String(round.kind),
        subject: attempt.query
          ? String(attempt.query)
          : `${attempt.seedTitle || attempt.seed} · ${DIRECTIONS[String(attempt.direction)] || attempt.direction}`,
        source: String(attempt.source || ""),
        status: failed ? "failed" : attempt.status === "empty" ? "empty" : "ok",
        statusLabel: ATTEMPT_STATES[String(attempt.status)] || String(attempt.status),
        hits: failed ? "未知" : number(attempt.hits),
        added: failed ? "未知" : number(attempt.new),
        duplicates: failed ? "—" : number(attempt.duplicates ?? 0),
        note: failed
          ? String(attempt.error || "")
          : [
              attempt.note,
              attempt.truncated ? `索引中共 ${attempt.total} 条，只取回前 ${attempt.hits} 条` : "",
              attempt.omittedByCandidateCap ? `${attempt.omittedByCandidateCap} 条因候选上限未收入` : "",
            ]
              .filter(Boolean)
              .join("；"),
      });
    }
  }
  return out;
}

export function roundSummary(round: Row): string {
  const kind = ROUND_KINDS[String(round.kind)] || String(round.kind);
  const failed = Number(round.failed || 0);
  return `第 ${round.round} 轮 · ${kind} · ${round.attempted} 次请求${failed ? `（${failed} 次失败）` : ""} · 新增 ${round.new} 篇 · 重复 ${round.duplicates} 篇`;
}

/** Why coverage may be incomplete, as recorded by Core when the run was closed. */
export function coverageNotes(run: Row | undefined): string[] {
  const reasons = run?.coverage?.reasons;
  return Array.isArray(reasons) ? reasons.filter((reason) => typeof reason === "string") : [];
}

export function nextStepText(next: Row | undefined): string {
  if (!next) return "";
  if (next.kind === "stop") return String(next.detail || "已停止");
  if (next.kind === "citations")
    return `下一轮：从 ${(next.seeds || []).length} 篇高相关候选扩展引用关系`;
  const queries = ((next.queries || []) as Row[]).map((query) => String(query.query));
  return `下一轮：检索 ${queries.map((query) => `“${query}”`).join("、")}`;
}

/** How a candidate entered the run: which round, by which query or citation. */
export function candidateOrigin(paper: Row): string {
  const origin = (paper.origins || [])[0] as Row | undefined;
  if (!origin) return "";
  const round = `第 ${origin.round} 轮`;
  if (origin.kind === "citation")
    return `${round} · ${origin.direction === "citing" ? "引用了" : "被引用于"}《${origin.seedTitle || "候选"}》`;
  return `${round} · ${origin.source} · “${origin.query}”`;
}

const TIERS: Record<string, string> = { high: "词面相关度高", medium: "词面相关度中", low: "词面相关度低" };
export function tierLabel(paper: Row): string {
  return TIERS[String(paper.relevanceTier)] || "";
}

export type CandidateFilter = {
  /** `all`, `high`, `medium` or `low`. */
  tier?: string;
  /** `all`, `search` or `citation`. */
  origin?: string;
  /** `all`, `library` (already in Zotero) or `new`. */
  library?: string;
  text?: string;
};
export function filterCandidates(items: Row[], filter: CandidateFilter): Row[] {
  const text = (filter.text || "").trim().toLowerCase();
  return items.filter((paper) => {
    if (filter.tier && filter.tier !== "all" && paper.relevanceTier !== filter.tier) return false;
    if (filter.origin && filter.origin !== "all") {
      const kinds = ((paper.origins || []) as Row[]).map((origin) => origin.kind);
      if (!kinds.includes(filter.origin)) return false;
    }
    if (filter.library === "library" && !paper.inLibrary) return false;
    if (filter.library === "new" && paper.inLibrary) return false;
    if (text && !`${paper.title || ""} ${paper.abstract || ""} ${paper.doi || ""}`.toLowerCase().includes(text))
      return false;
    return true;
  });
}
