import type { Row } from "../../shared/api.ts";
import { batchProgress, type BatchState } from "../summaries/summary-batch.ts";

export const summaryActivityLabels: Record<string, string> = {
  running: "正在生成", done: "已完成", failed: "生成失败", cancelled: "已取消",
  interrupted: "已中断，可继续", unknown: "未完成，运行状态未知", superseded: "已有后续结果",
};

export function summaryTasks(stored: Row[], state: BatchState): Row[] {
  const rows: Row[] = stored.map(item => ({ ...item, id: item.runId || item.id, title: item.title || item.paper?.title || "未命名文献" }));
  for (const item of state.items) {
    if (!item.runId) continue;
    const index = rows.findIndex(row => row.id === item.runId);
    const prior: Row = index < 0 ? {} : rows[index];
    const ownRunning = item.status === "running" && ["running", "cancelling"].includes(state.phase);
    // An old in-memory outcome never replaces newer persistent activity from another window.
    if (!ownRunning && index >= 0) continue;
    const activityState = ownRunning ? "running" : item.status === "incomplete" ? "done" : item.status;
    const row = { ...prior, id: item.runId, runId: item.runId, paperId: item.paperId, title: item.title,
      attachmentKey: item.attachmentKey, activityState, status: ownRunning ? "running" : item.status,
      currentStep: ownRunning ? state.current : prior.currentStep,
      completedSteps: item.steps.filter(step => step.status === "done").length,
      stepCount: item.steps.length, canResume: ["failed", "cancelled"].includes(item.status),
      summaryId: item.summary?.id || prior.summaryId, ownRunning };
    if (index < 0) rows.unshift(row); else rows[index] = row;
  }
  return rows;
}

export function summaryCurrentText(state: BatchState) {
  if (state.phase === "checking") return `正在检查 ${state.items.length} 篇文献`;
  if (state.phase !== "running" && state.phase !== "cancelling") return "正在准备本次总结";
  const counted = batchProgress(state);
  return `${state.phase === "cancelling" ? "正在确认停止" : "正在生成总结"} · 已保存 ${counted.done}/${counted.planned} 篇${counted.waiting ? `，等待 ${counted.waiting} 篇` : ""}`;
}

export function summaryActivityState(row: Row) {
  if (typeof row.activityState === "string") return row.activityState;
  // Only an explicit activity observation or the current owned batch proves it is running.
  return row.status === "running" ? "unknown" : row.status || "unknown";
}

export function summaryTaskUnread(row: Row, viewed: Record<string, string>) {
  const state = summaryActivityState(row);
  return state !== "running" && state !== "superseded" && viewed[row.id] !== summaryNotificationVersion(row);
}

/** Association edits do not create another result; the old API fallback is stable too. */
export function summaryNotificationVersion(row: Row): string {
  if (typeof row.notificationVersion === "string" && row.notificationVersion) return row.notificationVersion;
  const steps: Row[] = Array.isArray(row.steps) ? row.steps : [];
  const finished = steps.map(step => step.finishedAt).filter(value => typeof value === "string" && value).sort().at(-1);
  return "legacy:" + JSON.stringify({
    id: row.runId || row.id, status: row.storedStatus || row.status || summaryActivityState(row),
    resultAt: row.finishedAt || finished || row.createdAt || "unrecorded", summaryId: row.summaryId || "",
    steps: steps.map(step => ({ id: step.id, status: step.status, attempts: step.attempts, finishedAt: step.finishedAt })),
  });
}

export function summaryTaskElapsed(row: Row, now = Date.now()) {
  if (summaryActivityState(row) !== "running" && Number.isFinite(row.elapsedMs)) {
    const seconds = Math.floor(Math.max(0, row.elapsedMs) / 1000);
    return seconds < 60 ? `${seconds} 秒` : `${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;
  }
  const start = Date.parse(row.startedAt || row.createdAt || "");
  const end = summaryActivityState(row) === "running" ? now : Date.parse(row.updatedAt || "");
  if ((!Number.isFinite(start) || !Number.isFinite(end)) && !Number.isFinite(row.elapsedMs)) return "耗时未记录";
  const milliseconds = Number.isFinite(start) && Number.isFinite(end) ? Math.max(0, end - start) : Math.max(0, row.elapsedMs);
  const seconds = Math.floor(milliseconds / 1000);
  return seconds < 60 ? `${seconds} 秒` : `${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;
}
