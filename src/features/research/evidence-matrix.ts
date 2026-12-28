/**
 * The evidence matrix: papers × fields, each cell with its passage, page and state.
 *
 * Three ways fill a cell: a person types it, a keyword excerpt proposes a passage, or a
 * model extracts a value from passages Core retrieved. Core verifies the model's output
 * against those passages and refuses to touch anything a person reviewed, edited or
 * entered; this module drives the batch and presents what happened.
 *
 * No React and no Tauri imports: tests import this file directly.
 */
import type { Row } from "../../shared/api.ts";
import { modelRunObservation } from "../agents/model-run-observation.ts";
import type { GenerationAudit, GenerationConfig, ModelRequest, ModelRoute, ModelRunner } from "../../shared/contracts.ts";
import { generationSelection } from "../settings/generation-model.ts";
import { evidenceLocation } from "./evidence-ref.ts";
import { extractJson, modelFailure, stopsBatch } from "./model-output.ts";
import type { CoreCall } from "./types.ts";

/* ------------------------------------------------------------------------------ states */

export type CellStatus =
  | "extracted"
  | "verified"
  | "not-found"
  | "not-reported"
  | "insufficient-source"
  | "parse-failed";

export const cellStatuses: Array<{
  id: CellStatus;
  label: string;
  tone: "ok" | "warn" | "muted" | "danger";
  hint: string;
}> = [
  { id: "extracted", label: "已提取待核验", tone: "warn", hint: "值与原文摘录已取得，尚未经人工对照原文。" },
  { id: "verified", label: "已人工核验", tone: "ok", hint: "已由人工对照原文确认；自动提取不会覆盖。" },
  { id: "not-found", label: "未检索到", tone: "muted", hint: "在检索到的片段中没有找到；不代表论文没有报告。" },
  { id: "not-reported", label: "原文明确未报告", tone: "muted", hint: "原文有明确说明，或已由人工通读确认。" },
  { id: "insufficient-source", label: "来源不足", tone: "warn", hint: "没有可读的全文，或模型给出的值无法在原文片段中核对。" },
  { id: "parse-failed", label: "解析失败", tone: "danger", hint: "模型的输出无法识别为字段结果，可以重新提取。" },
];

function humanReviewed(cell: Row): boolean {
  return cell.verification === "verified" || cell.verification === "human_verified";
}

/** The state of a cell; also for cells saved before states were recorded. */
export function statusOf(cell: Row): CellStatus {
  const stored = String(cell.status || "");
  if (humanReviewed(cell)) return stored === "not-reported" ? "not-reported" : "verified";
  if (
    stored === "not-found" ||
    stored === "not-reported" ||
    stored === "insufficient-source" ||
    stored === "parse-failed"
  )
    return stored;
  return cell.verification === "not-found-in-index" ? "not-found" : "extracted";
}
export function statusInfo(cell: Row) {
  const id = statusOf(cell);
  return cellStatuses.find((status) => status.id === id) || cellStatuses[0];
}

const PLACEHOLDERS = ["待核验摘录", "未检出，待人工核验", ""];
/**
 * Why automatic extraction must leave this cell alone, if it must. Core decides and
 * reports it as `protected`; the fallback covers cells read from an older Core.
 */
export function protectionOf(cell: Row): string | undefined {
  if (typeof cell.protected === "string" && cell.protected) return cell.protected;
  if (cell.protected === null) return undefined;
  if (humanReviewed(cell)) return "已人工核验";
  if (cell.edited === true) return "已人工修改";
  if (cell.method === "agent-artifact") return "Agent 成果候选";
  if (cell.method === "ai-extraction") return undefined;
  if (cell.method === "keyword-excerpt")
    return PLACEHOLDERS.includes(String(cell.value ?? "")) ? undefined : "已人工修改";
  return "人工录入";
}

export function methodLabel(cell: Row): string {
  switch (cell.method) {
    case "agent-artifact":
      return "Agent 成果候选";
    case "ai-extraction":
      return cell.model ? `AI 提取 · ${cell.model}` : "AI 提取";
    case "keyword-excerpt":
      return "关键词摘录";
    default:
      return "人工录入";
  }
}

/* ------------------------------------------------------------------------------ matrix */

export type MatrixRow = {
  paperId: string;
  title: string;
  cells: Record<string, Row | undefined>;
  /** Further cells of the same field (an older keyword excerpt beside an AI value, say). */
  others: Record<string, Row[]>;
};
export type Matrix = {
  fields: string[];
  rows: MatrixRow[];
  counts: Record<CellStatus, number>;
  total: number;
};

/** The cell that represents a field: what a person settled first, then AI, then excerpts. */
function rank(cell: Row): number {
  if (humanReviewed(cell)) return 0;
  if (protectionOf(cell)) return 1;
  if (cell.method === "ai-extraction") return statusOf(cell) === "extracted" ? 2 : 4;
  return statusOf(cell) === "extracted" ? 3 : 5;
}

export function buildMatrix(
  cells: Row[],
  options: { fields?: string[]; paperIds?: string[]; titles?: Record<string, string> } = {},
): Matrix {
  const fields = [...(options.fields || [])];
  const order = [...(options.paperIds || [])];
  const titles: Record<string, string> = { ...(options.titles || {}) };
  const grouped = new Map<string, Map<string, Row[]>>();
  for (const cell of cells) {
    const paperId = String(cell.paperId || "");
    const field = String(cell.field || "");
    if (!paperId || !field) continue;
    if (!fields.includes(field)) fields.push(field);
    if (!order.includes(paperId)) order.push(paperId);
    if (cell.paperTitle && !titles[paperId]) titles[paperId] = String(cell.paperTitle);
    const byField = grouped.get(paperId) || new Map<string, Row[]>();
    byField.set(field, [...(byField.get(field) || []), cell]);
    grouped.set(paperId, byField);
  }
  const counts = Object.fromEntries(
    cellStatuses.map((status) => [status.id, 0]),
  ) as Record<CellStatus, number>;
  let total = 0;
  const rows = order.map((paperId) => {
    const row: MatrixRow = { paperId, title: titles[paperId] || paperId, cells: {}, others: {} };
    for (const field of fields) {
      const found = [...(grouped.get(paperId)?.get(field) || [])].sort(
        (a, b) => rank(a) - rank(b),
      );
      row.cells[field] = found[0];
      row.others[field] = found.slice(1);
      if (found[0]) {
        counts[statusOf(found[0])] += 1;
        total += 1;
      }
    }
    return row;
  });
  return { fields, rows, counts, total };
}

/** Rows for the spreadsheet export, in the column order the exporter writes. */
export function exportRows(cells: Row[]): Row[] {
  return cells.map((cell) => {
    const location = evidenceLocation(cell);
    return {
      paperId: cell.paperTitle || cell.paperId,
      field: cell.field,
      value: cell.value,
      quote: cell.quote,
      page: cell.page == null ? "" : location.linkable ? cell.page : `${cell.page}（未核验）`,
      source: [cell.section, cell.source].filter(Boolean).join(" · "),
      verification: statusInfo(cell).label,
    };
  });
}

/* ------------------------------------------------------------------------------- edits */

export type CellDraft = { value: string; quote: string; page: number | null; attachmentKey: string };

/**
 * The arguments of `evidence.save` for what a person typed into a cell. A new cell is a
 * manual entry. An existing cell keeps what Core stored with it, except that a page, a
 * passage or an attachment the person changed no longer carries the page status of the
 * old one: a page that was typed in is never passed on as a confirmed one.
 */
export function cellUpdate(
  cell: Row | undefined,
  target: { paperId: string; field: string },
  draft: CellDraft,
): Row {
  const attachmentKey = draft.attachmentKey || (typeof cell?.attachmentKey === "string" ? cell.attachmentKey : "");
  if (!cell)
    return {
      paperId: target.paperId,
      field: target.field,
      source: "人工录入",
      method: "manual",
      verification: "pending",
      value: draft.value,
      quote: draft.quote,
      page: draft.page,
      attachmentKey: attachmentKey || undefined,
    };
  const moved =
    (cell.page ?? null) !== draft.page ||
    String(cell.quote ?? "") !== draft.quote ||
    String(cell.attachmentKey ?? "") !== attachmentKey;
  const { pageStatus, pageLinkable, ...stored } = cell;
  return {
    ...stored,
    ...(moved ? {} : { pageStatus, pageLinkable }),
    value: draft.value,
    quote: draft.quote,
    page: draft.page,
    attachmentKey: attachmentKey || undefined,
  };
}

/* ------------------------------------------------------------------------------ fields */

export type FieldSpec = { name: string; description: string; query: string };

/** One field per line: `名称 | 说明 | 检索词`; the last two parts are optional. */
export function parseFieldLines(text: string): FieldSpec[] {
  const out: FieldSpec[] = [];
  for (const line of text.split("\n")) {
    const [name, description = "", query = ""] = line.split(/[|｜]/).map((part) => part.trim());
    if (name && !out.some((field) => field.name === name))
      out.push({ name, description, query });
  }
  return out;
}
export function formatFieldLines(fields: FieldSpec[]): string {
  return fields
    .map((field) =>
      [field.name, field.description, field.query]
        .map((part) => part || "")
        .join(" | ")
        .replace(/(\s\|\s)+$/, ""),
    )
    .join("\n");
}

/* --------------------------------------------------------------------------- extraction */

export function extractionPrompt(task: Row): string {
  const fields = (task.fields || []) as Row[];
  const lines = fields.map((field, index) => {
    const candidates = Array.isArray(field.candidates) ? field.candidates : [];
    return `${index + 1}. ${field.name}${field.description ? " — " + field.description : ""}${candidates.length ? `（为它检索到的片段：${candidates.join("、")}）` : "（没有为它检索到片段）"}`;
  });
  return [
    `从随附的原文片段中，为文献《${task.title || task.paperId}》逐个字段提取信息。只依据 items 中的片段；每条片段有一个 reference 标识（如 E1）。`,
    task.level === "metadata-abstract"
      ? "注意：这篇文献只有摘要可用，片段不是全文。"
      : "",
    "字段：",
    ...lines,
    "",
    "只输出一个 JSON 对象，不要输出其他文字：",
    '{"fields":[{"field":"字段名","status":"found","value":"…","quote":"…","refs":["E1"]}]}',
    "规则：",
    "- 每个字段各有一项，field 与上面的字段名完全一致；status 只能是 found、not_reported 或 not_found。",
    "- found：value 简洁填写，数值、单位、符号照抄原文，不换算、不四舍五入；quote 必须是从同一条片段中逐字复制的连续文字（不要改写、翻译，也不要拼接不同片段），refs 填这条片段的 reference。",
    "- not_reported：只有片段中有明确文字说明这一项没有做、没有给出或不适用时才使用，并在 quote 中逐字复制这句话。",
    "- not_found：片段中没有相关内容。没有找到不等于没有报告；不要根据常识补充，也不要猜测。",
  ]
    .filter((line) => line !== "")
    .join("\n");
}

/** Field results in the shape Core verifies, or the reason the reply cannot be used. */
export function parseExtraction(
  text: string,
  fieldNames: string[],
): { results: Row[] } | { parseError: string } {
  const parsed = extractJson(text);
  if ("error" in parsed) return { parseError: parsed.error };
  const value = parsed.value as any;
  const list: unknown = Array.isArray(value)
    ? value
    : Array.isArray(value?.fields)
      ? value.fields
      : Array.isArray(value?.results)
        ? value.results
        : undefined;
  if (!Array.isArray(list)) return { parseError: "输出中没有 fields 数组" };
  const wanted = new Map(fieldNames.map((name) => [name.trim().toLowerCase(), name]));
  const results: Row[] = [];
  for (const entry of list) {
    if (!entry || typeof entry !== "object") continue;
    const row = entry as Row;
    const name = wanted.get(String(row.field ?? row.name ?? "").trim().toLowerCase());
    if (!name || results.some((result) => result.field === name)) continue;
    const refs = Array.isArray(row.refs) ? row.refs : row.refs ? [row.refs] : row.ref ? [row.ref] : [];
    results.push({
      field: name,
      status: String(row.status ?? ""),
      value: row.value == null ? "" : String(row.value),
      quote: row.quote == null ? "" : String(row.quote),
      refs: refs.map((ref: unknown) => String(ref)),
    });
  }
  if (!results.length) return { parseError: "输出中没有可识别的字段结果" };
  return { results };
}

export type ExtractionProgress =
  | { phase: "preparing" }
  | {
      phase: "extracting";
      /** 1-based position among the papers that need a model. */
      index: number;
      total: number;
      paperId: string;
      title: string;
      /** Pass to `models.cancel` to stop the request in flight. */
      requestId: string;
    }
  | { phase: "saving"; index: number; total: number; paperId: string; title: string };

export type PaperOutcome = {
  paperId: string;
  title: string;
  /** `applied`, `failed`, `skipped`, `no-source`, `no-match`, `unavailable` or `not-run`. */
  state: string;
  sourceLevel?: string;
  outcomes: Row[];
  skippedFields: Row[];
  failure?: { category: string; message: string };
  parseError?: string;
  reason?: string;
  generation?: GenerationAudit;
  modelRunId?: string;
  activity?: Row;
};
export type ExtractionSummary = {
  runId: string;
  papers: PaperOutcome[];
  /** Cells written in this run, by state. */
  counts: Partial<Record<CellStatus, number>>;
  /** Cells left untouched because a person reviewed, edited or entered them. */
  protectedCells: number;
  modelCalls: number;
  stopped?: { reason: "cancelled" | "model" | "failures"; message: string };
};

export type ExtractionRequest = {
  papers: Array<string | { paperId: string; attachmentKey: string }>;
  fields: FieldSpec[];
  route: ModelRoute;
  generation?: GenerationConfig;
  /** Set only from a confirmation the user gave for this batch. */
  costConfirmed?: boolean;
  rerun?: "unreviewed" | "missing";
  /** Prefix of the request ids of this batch. */
  requestId: string;
  onProgress?: (progress: ExtractionProgress) => void;
  /** Asked before each paper; true ends the batch after the papers already done. */
  shouldStop?: () => boolean;
};

/** Consecutive per-request failures after which the batch stops instead of going on. */
const MAX_CONSECUTIVE_FAILURES = 3;

/**
 * Prepares the batch in Core, asks the model once per paper that has something to
 * extract, and hands every reply back to Core for verification. A failed call writes no
 * cell; a failure that would repeat for every paper ends the batch.
 */
export async function runExtraction(
  deps: { call: CoreCall; models: ModelRunner },
  request: ExtractionRequest,
): Promise<ExtractionSummary> {
  request.onProgress?.({ phase: "preparing" });
  const generationRequest: ModelRequest = {
    ...generationSelection(request.generation),
    route: { ...request.route }, purpose: "AI 字段提取", prompt: "AI 字段提取",
    costConfirmed: request.costConfirmed,
  };
  const fixed = deps.models.prepare ? await deps.models.prepare(generationRequest) : generationRequest;
  const generationSnapshot = {
    ...generationSelection(fixed),
    generationPrepared: fixed.generationPrepared,
    generationSelection: fixed.generationSelection,
    configurationSource: fixed.configurationSource,
    route: { ...fixed.route },
  };
  const prepared = await deps.call("evidence.ai.prepare", {
    papers: request.papers,
    fields: request.fields,
    rerun: request.rerun,
    generationRequest: generationSnapshot,
  });
  const tasks = (prepared.tasks || []) as Row[];
  const ready = tasks.filter((task) => task.state === "ready");
  const summary: ExtractionSummary = {
    runId: String(prepared.runId || ""),
    papers: [],
    counts: {},
    protectedCells: Number(prepared.counts?.protectedCells || 0),
    modelCalls: 0,
  };
  const tally = (outcomes: Row[]) => {
    for (const outcome of outcomes) {
      if (outcome.outcome === "skipped") continue;
      const status = outcome.status as CellStatus;
      summary.counts[status] = (summary.counts[status] || 0) + 1;
    }
  };
  let position = 0;
  let consecutiveFailures = 0;
  for (const task of tasks) {
    const base: PaperOutcome = {
      paperId: String(task.paperId),
      title: String(task.title || task.paperId),
      state: String(task.state),
      sourceLevel: task.level,
      outcomes: (task.outcomes || []) as Row[],
      skippedFields: (task.skipped || []) as Row[],
      reason: task.reason || undefined,
    };
    if (task.state !== "ready") {
      // Settled by Core without a model: nothing to read, nothing matched, or all protected.
      tally(base.outcomes);
      summary.papers.push(base);
      continue;
    }
    if (summary.stopped || request.shouldStop?.()) {
      summary.stopped ||= { reason: "cancelled", message: "已停止；尚未处理的文献没有改动。" };
      summary.papers.push({ ...base, state: "not-run", outcomes: [] });
      continue;
    }
    position += 1;
    const requestId = `${request.requestId}-${position}`;
    const progress = { index: position, total: ready.length, paperId: base.paperId, title: base.title };
    request.onProgress?.({ phase: "extracting", ...progress, requestId });
    const names = ((task.fields || []) as Row[]).map((field) => String(field.name));
    try {
      summary.modelCalls += 1;
      const result = await deps.models.run({
        origin: { module: "research", objectId: base.paperId },
        ...generationSnapshot,
        route: fixed.route,
        purpose: `AI 字段提取 · ${base.title}`,
        prompt: extractionPrompt(task),
        context: task.context,
        requestId,
        conversation: "fresh",
        costConfirmed: request.costConfirmed === true ? true : undefined,
        ...(fixed.route.kind === "provider" ? { temperature: fixed.temperature ?? 0 } : {}),
      });
      request.onProgress?.({ phase: "saving", ...progress });
      const parsed = parseExtraction(result.text, names);
      const applied = await deps.call("evidence.ai.apply", {
        runId: summary.runId,
        paperId: base.paperId,
        model: result.model,
        route: result.route,
        truncated: result.truncated,
        generation: result.generation,
        ...modelRunObservation(result, requestId),
        ...("results" in parsed
          ? { results: parsed.results }
          : { parseError: parsed.parseError, rawOutput: result.text.slice(0, 2000) }),
      });
      const outcomes = (applied.outcomes || []) as Row[];
      tally(outcomes);
      summary.papers.push({
        ...base,
        state: "applied",
        outcomes,
        parseError: "parseError" in parsed ? parsed.parseError : undefined,
        generation: result.generation,
        ...modelRunObservation(result, requestId),
      });
      consecutiveFailures = 0;
    } catch (failure) {
      const reason = modelFailure(failure);
      // Recorded with the run; a failed call never writes or changes a cell.
      await deps
        .call("evidence.ai.apply", {
          runId: summary.runId,
          paperId: base.paperId,
          failure: { category: reason.category, message: reason.message },
          ...modelRunObservation(failure, requestId),
        })
        .catch(() => undefined);
      summary.papers.push({
        ...base,
        state: "failed",
        outcomes: [],
        failure: { category: reason.category, message: reason.message },
        ...modelRunObservation(failure, requestId),
      });
      consecutiveFailures += 1;
      if (reason.category === "cancelled")
        summary.stopped = { reason: "cancelled", message: "已取消；尚未处理的文献没有改动。" };
      else if (stopsBatch(reason.category))
        summary.stopped = { reason: "model", message: reason.message };
      else if (consecutiveFailures >= MAX_CONSECUTIVE_FAILURES)
        summary.stopped = {
          reason: "failures",
          message: `连续 ${consecutiveFailures} 次模型调用失败，已停止以免继续消耗时间或额度。最近一次：${reason.message}`,
        };
    }
  }
  return summary;
}

/** One sentence per fact of a finished batch, for the status area. */
export function summaryLines(summary: ExtractionSummary): string[] {
  const lines: string[] = [];
  const written = cellStatuses
    .filter((status) => summary.counts[status.id])
    .map((status) => `${status.label} ${summary.counts[status.id]}`);
  lines.push(
    written.length
      ? `本次写入：${written.join("，")}。`
      : "本次没有写入任何单元格。",
  );
  if (summary.protectedCells)
    lines.push(
      `${summary.protectedCells} 个单元格已有人工核验、修改或录入的内容，保持不变。`,
    );
  const count = (state: string) => summary.papers.filter((paper) => paper.state === state).length;
  if (count("no-source")) lines.push(`${count("no-source")} 篇文献没有可读的全文或摘要，已标为“来源不足”。`);
  if (count("no-match")) lines.push(`${count("no-match")} 篇文献的全文中没有与字段匹配的段落，已标为“未检索到”。`);
  if (count("failed")) lines.push(`${count("failed")} 篇文献的模型调用失败，没有写入内容，可以重试。`);
  if (count("unavailable")) lines.push(`${count("unavailable")} 篇文献无法读取。`);
  if (count("not-run")) lines.push(`${count("not-run")} 篇文献尚未处理。`);
  if (summary.stopped) lines.push(summary.stopped.message);
  return lines;
}
