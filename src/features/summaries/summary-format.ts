/**
 * Labels and plain-language descriptions for summaries: what was read, what each state
 * means, and what a run is going to cost. Pure logic, imported directly by Node tests.
 */
import type { Row } from "../../shared/api.ts";
import type { ModelRouteOption } from "../../shared/contracts.ts";
import { batchProgress, type BatchItem, type BatchState, type ItemStatus } from "./summary-batch.ts";

export type Tone = "ok" | "warn" | "danger" | "muted";

const levels: Record<string, { label: string; tone: Tone; hint: string }> = {
  "fulltext-mineru": { label: "全文（MinerU 解析）", tone: "ok", hint: "读取了这个附件的 MinerU 解析全文" },
  "fulltext-pdf-text": { label: "全文（PDF 文本层）", tone: "ok", hint: "没有解析缓存，读取了 PDF 自带的文本层" },
  "metadata-abstract": { label: "仅依据摘要", tone: "warn", hint: "只读取了文献库中的摘要，没有读取全文" },
  none: { label: "没有可读取的内容", tone: "muted", hint: "没有全文，也没有摘要" },
};
/** How a source was (or will be) read. An abstract is never called full text. */
export function levelInfo(level?: string) {
  return levels[level || "none"] || levels.none;
}

export const itemStatusLabels: Record<ItemStatus, string> = {
  queued: "待检查",
  ready: "待生成",
  existing: "已有总结",
  "needs-attachment": "需要选择附件",
  "abstract-only": "只有摘要",
  unavailable: "无法总结",
  running: "生成中",
  done: "已完成",
  incomplete: "已保存（不完整）",
  failed: "失败",
  cancelled: "已取消",
  skipped: "已跳过",
};
export function itemTone(status: ItemStatus): Tone {
  if (status === "done") return "ok";
  if (status === "failed") return "danger";
  if (["incomplete", "needs-attachment", "abstract-only", "cancelled"].includes(status)) return "warn";
  return "muted";
}
export const stepStatusLabels: Record<string, string> = {
  pending: "等待",
  running: "进行中",
  done: "完成",
  failed: "失败",
  cancelled: "已取消",
};
export const runStatusLabels: Record<string, string> = {
  running: "未完成（已中断）",
  failed: "有步骤失败",
  cancelled: "已取消",
  done: "已完成",
};
const failures: Record<string, string> = {
  cancelled: "已取消",
  "not-ready": "模型路线未就绪",
  busy: "Agent 正忙",
  "needs-confirmation": "需要确认费用",
  auth: "凭据无效",
  quota: "额度或频率受限",
  config: "配置有误",
  service: "服务端出错",
  timeout: "超时",
  network: "网络问题",
  empty: "模型没有返回内容",
  "too-long": "返回内容过长",
  "output-format": "输出格式需要整理",
  core: "工作站未能处理",
  unknown: "原因未知",
};
export function failureLabel(category?: string) {
  return failures[category || "unknown"] || failures.unknown;
}

/** `2026-11-23 10:05` in local time; the raw value when it is not a date. */
export function formatTime(value?: string) {
  if (!value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const pad = (part: number) => String(part).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}
export function versionTitle(summary: Row) {
  return `${summary.templateName || summary.template?.name || "总结"} v${summary.version ?? "?"}`;
}
/** Short state of one version for lists: edited, incomplete, abstract only. */
export function versionFlags(summary: Row): string[] {
  const flags: string[] = [];
  if (summary.sourceLevel === "metadata-abstract") flags.push("仅依据摘要");
  else if (summary.coverage?.truncated || summary.coverage?.partial) flags.push("部分覆盖");
  if (summary.status === "incomplete") flags.push("不完整");
  if (summary.edited) flags.push("已人工修改");
  if (summary.noteId) flags.push("已存为笔记");
  if (summary.zotero?.writes?.length) flags.push("已写入 Zotero");
  return flags;
}

/** One visible coverage warning; the complete notices remain in the source record. */
export function summaryNoticeText(summary: Row): string {
  const parts: string[] = [];
  if (summary.sourceLevel === "metadata-abstract") parts.push("仅依据摘要，未读取全文");
  else if (!summary.sourceLevel || !String(summary.sourceLevel).startsWith("fulltext-")) parts.push("来源等级未记录，需对照原文核对");
  if (summary.coverage?.truncated || summary.coverage?.partial) parts.push("部分覆盖，具体读取范围见来源记录");
  if (["incomplete", "truncated", "partial"].includes(summary.status)) parts.push("输出不完整，已保留收到的内容");
  for (const notice of summary.notices || []) {
    if (typeof notice !== "string") continue;
    if (/仅依据摘要|部分覆盖|截断|不完整/.test(notice)) continue;
    if (/未核验|未验证|来源.*变化|无法读取|读取失败|缺少.*证据/.test(notice) && !parts.includes(notice)) parts.push(notice);
  }
  return parts.join("；");
}

/**
 * Why a preview of "save to Zotero" cannot be written, every reason Core gave and in its
 * order: while the switch is off Core names that first, so another obstacle (a Zotero
 * that cannot take a write, a target in the bin) never hides that saving is switched off.
 */
export function zoteroWriteBlocks(preview: Row | null | undefined): string[] {
  if (!preview) return [];
  const listed: unknown[] = Array.isArray(preview.blockedReasons) ? preview.blockedReasons : [preview.blockedReason];
  const lines: string[] = [];
  for (const entry of listed) {
    const line = typeof entry === "string" ? entry.trim() : "";
    if (line && !lines.includes(line)) lines.push(line);
  }
  return lines;
}

export type Plan = {
  /** Papers that will be generated when the run starts. */
  papers: number;
  /** Zero when the real per-paper reading plans have different call counts. */
  callsPerPaper: number | null;
  /** Model calls for the papers that are waiting or being generated. */
  calls: number | null;
  retryPapers: number;
  /** null means the unfinished steps have not been established. */
  retryCalls: number | null;
  canRetry: boolean;
  retryBlocked?: string;
  usesApiQuota: boolean;
  canStart: boolean;
  /** Why the run cannot start, in user terms. */
  blocked?: string;
  lines: string[];
};

function callCount(value: unknown): number | null {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : null;
}

/** Uses completed-step records rather than charging the whole original reading plan again. */
export function retryCallsForItem(item: BatchItem | Row): number | null {
  const steps: Row[] = Array.isArray(item.steps) ? item.steps : [];
  if (steps.length) {
    if (steps.some(step => !["pending", "running", "done", "failed", "cancelled"].includes(step.status))) return null;
    return steps.filter(step => step.status !== "done").length;
  }
  const pending = item.check?.pendingRun;
  const total = callCount(pending?.stepsTotal);
  const done = callCount(pending?.stepsDone);
  if (total !== null && done !== null && total >= done) return total - done;
  // A failure before Core created a run starts from the checked plan, not an empty step list.
  return !item.runId ? callCount(item.check?.calls ?? item.check?.readingPlan?.calls) : null;
}

/** Exact, local approval identity: sources, calls and steps matter; display timestamps do not. */
export function planConfirmationKey(state: BatchState, options: Row): string {
  return JSON.stringify({
    options,
    items: state.items.map(item => ({
      key: item.key, paperId: item.paperId, attachmentKey: item.attachmentKey, forced: item.forced,
      status: item.status, runId: item.runId || item.check?.pendingRun?.runId || null,
      calls: item.check?.calls ?? item.check?.readingPlan?.calls ?? null,
      fingerprint: item.check?.readingPlan?.fingerprint || null,
      pending: item.check?.pendingRun ? { total: item.check.pendingRun.stepsTotal, done: item.check.pendingRun.stepsDone } : null,
      steps: item.steps.map(step => ({ id: step.id, status: step.status, attempts: step.attempts })),
    })),
  });
}

export function costConfirmationText(plan: Plan, routeName: string) {
  const actions: string[] = [];
  if (plan.papers > 0) actions.push(plan.calls === null
    ? `新生成 ${plan.papers} 篇的调用次数尚未确认`
    : `新生成 ${plan.papers} 篇预计 ${plan.calls} 次调用`);
  if (plan.retryPapers > 0) actions.push(plan.retryCalls === null
    ? `继续 ${plan.retryPapers} 篇的未完成步骤，调用次数尚未确认`
    : `继续 ${plan.retryPapers} 篇的未完成步骤预计 ${plan.retryCalls} 次调用`);
  return `我确认本次使用“${routeName}”并消耗该服务的 API 额度：${actions.join("；") || "当前没有待处理的模型调用"}。已完成步骤不重复。`;
}
/**
 * What starting the run would do: how many papers and model calls, which route answers
 * and what that costs. Nothing here is an estimate of tokens or money; it states the facts
 * that are known before the first call.
 */
export function describePlan(
  state: BatchState,
  template: Row | undefined,
  route: ModelRouteOption | undefined,
  costConfirmed: boolean,
): Plan {
  const progress = batchProgress(state);
  const papers = progress.waiting;
  const fallback = callCount(template?.calls ?? state.template?.calls);
  const openItems = state.items.filter(item => item.status === "ready" || item.status === "running");
  const counts = openItems.map(item => {
    const actual = item.check?.calls ?? item.check?.readingPlan?.calls;
    return callCount(actual) ?? fallback;
  });
  const calls = counts.some(count => count === null) ? null : (counts as number[]).reduce((sum, count) => sum + count, 0);
  const uniform = counts.every(count => count === (counts[0] ?? fallback));
  const callsPerPaper = uniform ? counts[0] ?? fallback : 0;
  const retryItems = state.items.filter(item => item.status === "failed" || item.status === "cancelled");
  const retryCounts = retryItems.map(retryCallsForItem);
  const retryPapers = retryItems.length;
  const retryCalls = retryCounts.some(count => count === null) ? null : (retryCounts as number[]).reduce((sum, count) => sum + count, 0);
  const lines: string[] = [];
  const unchecked = progress.unchecked ? `（另有 ${progress.unchecked} 篇尚未检查）` : "";
  const running = state.phase === "running" || state.phase === "cancelling";
  const open = papers + progress.running;
  if (calls === null)
    lines.push(`预计新生成 ${papers} 篇${unchecked}，模型调用次数尚未确认；请先重新检查文献。`);
  else if (running)
    lines.push(uniform
      ? `正在生成：还有 ${open} 篇未完成（含进行中的 ${progress.running} 篇），每篇 ${callsPerPaper} 次模型调用。`
      : `正在生成：还有 ${open} 篇未完成（含进行中的 ${progress.running} 篇），这些文献的实际阅读计划共 ${calls} 次模型调用。`);
  else if (!uniform)
    lines.push(`预计处理 ${papers} 篇${unchecked}，按每篇文献的实际阅读计划共 ${calls} 次模型调用。`);
  else
    lines.push(
      callsPerPaper !== null && callsPerPaper > 1
        ? `预计处理 ${papers} 篇${unchecked}，每篇 ${callsPerPaper} 次模型调用，共 ${calls} 次。`
        : `预计处理 ${papers} 篇${unchecked}，每篇 1 次模型调用。`,
    );
  if (retryPapers)
    lines.push(retryCalls === null
      ? `继续未完成的 ${retryPapers} 篇：调用次数尚未确认，请重新检查或打开未完成记录。`
      : `继续未完成的 ${retryPapers} 篇：还需 ${retryCalls} 次模型调用，已完成步骤不重复。`);
  const left = [
    [progress.existing, "已有总结"],
    [progress.needsAttachment, "需要选择附件"],
    [progress.abstractOnly, "只有摘要"],
    [progress.unavailable, "无法总结"],
    [progress.skipped, "已跳过"],
  ].filter(([count]) => Number(count) > 0) as Array<[number, string]>;
  if (left.length)
    lines.push(`不处理：${left.map(([count, label]) => `${label} ${count} 篇`).join("，")}。`);
  let blocked: string | undefined;
  const usesApiQuota = route?.route.kind === "provider";
  if (!route) {
    blocked = "请选择模型路线。";
    lines.push("尚未选择模型路线。");
  } else {
    lines.push(`使用方式：${route.label}${route.detail ? `（${route.detail}）` : ""}。${route.costNote || ""}`);
    if (usesApiQuota)
      lines.push("这条路线调用你配置的 API 服务，会消耗该服务的额度；ChatGPT 订阅不包含 API 额度。");
    if (!route.ready) blocked = route.reason || "所选模型路线尚未就绪。";
    else if (route.needsCostConfirmation && !costConfirmed)
      blocked = "请先为本次任务确认 API 费用。";
  }
  if (!blocked && state.phase === "checking") blocked = "正在检查文献。";
  if (!blocked && running) blocked = "正在生成。";
  let retryBlocked = blocked;
  if (!blocked && papers === 0)
    blocked = progress.unchecked ? "请先检查文献。" : "没有可以生成的文献。";
  if (!blocked && calls === null) blocked = "模型调用次数尚未确认，请重新检查文献。";
  if (!blocked && calls === 0) blocked = "没有可处理的模型步骤，请重新检查文献。";
  if (!retryBlocked && retryPapers === 0) retryBlocked = "没有需要继续的文献。";
  if (!retryBlocked && retryCalls === null) retryBlocked = "继续步骤的调用次数尚未确认，请先重新检查或打开未完成记录。";
  if (!retryBlocked && retryCalls === 0) retryBlocked = "没有未完成的模型步骤，请重新核对结果。";
  return { papers, callsPerPaper, calls, retryPapers, retryCalls, canRetry: !retryBlocked, retryBlocked, usesApiQuota, canStart: !blocked, blocked, lines };
}
