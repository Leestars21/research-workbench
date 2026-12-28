/**
 * One summary run per workspace, kept outside the view: leaving the summary page does not
 * abandon a run that is asking a model, and coming back shows its real state. The host
 * object identifies the workspace (it is stable for its lifetime), so a workspace switch
 * starts from nothing.
 *
 * No React and no Tauri imports.
 */
import type { Row } from "../../shared/api.ts";
import type { ModelRunner } from "../../shared/contracts.ts";
import {
  batchProgress,
  createSummaryBatch,
  type BatchState,
  type CoreCall,
  type SummaryBatch,
} from "./summary-batch.ts";

export type SummarySession = {
  batch: SummaryBatch;
  /** Calls `listener` with every new state until the returned function is called. */
  subscribe(listener: (state: BatchState) => void): () => void;
  /** What the view wants to find again after it was closed: scope, selection, options. */
  memo: Row;
  /** Marks the latest outcome as seen; it never changes a stored summary. */
  markViewed(): void;
};

export function activitySummary(session: SummarySession, now = Date.now()) {
  const state = session.batch.getState();
  const counted = batchProgress(state);
  const startedAt = Number(session.memo.activityStartedAt) || undefined;
  const finishedAt = Number(session.memo.activityFinishedAt) || undefined;
  return {
    phase: state.phase,
    active: session.batch.isBusy(),
    unread: session.memo.activityUnread === true,
    startedAt,
    finishedAt,
    elapsedMs: startedAt ? Math.max(0, (finishedAt || now) - startedAt) : 0,
    completed: counted.done,
    total: counted.planned,
    failed: counted.failed,
    cancelled: counted.cancelled,
    waiting: counted.waiting,
    current: state.current,
    title: state.items.find(item => item.key === state.current?.key)?.title || "AI 总结",
    stopReason: state.stopReason || "",
  };
}
export type SummaryActivity = ReturnType<typeof activitySummary>;

const sessions = new WeakMap<object, SummarySession>();

/** What a run that just ended amounted to, for the status area of the shell. */
export function runOutcomeText(state: BatchState): string {
  const counted = batchProgress(state);
  const parts = [`完成 ${counted.done} 篇`];
  if (counted.incomplete) parts.push(`其中 ${counted.incomplete} 篇输出不完整`);
  if (counted.failed) parts.push(`失败 ${counted.failed} 篇`);
  if (counted.cancelled) parts.push(`取消 ${counted.cancelled} 篇`);
  if (counted.waiting) parts.push(`尚未处理 ${counted.waiting} 篇`);
  return `AI 总结：${parts.join("，")}`;
}

export function summarySession(
  owner: object,
  deps: { call: CoreCall; models: ModelRunner; notice?: (message: string) => void; now?: () => number },
): SummarySession {
  const existing = sessions.get(owner);
  if (existing) return existing;
  const listeners = new Set<(state: BatchState) => void>();
  const memo: Row = {};
  let previous = "idle";
  const now = deps.now || Date.now;
  const batch = createSummaryBatch({
    call: deps.call,
    models: deps.models,
    onChange: (state) => {
      const was = previous;
      previous = state.phase;
      const active = ["checking", "running", "cancelling"].includes(state.phase);
      if (active && !["checking", "running", "cancelling"].includes(was)) {
        memo.activityStartedAt = now();
        memo.activityFinishedAt = undefined;
      }
      // The end of a run is handled here, not in the view: the view may be closed by then.
      if ((was === "running" || was === "cancelling") && (state.phase === "finished" || state.phase === "stopped")) {
        // A cost confirmation was given for the task that just ended, not for the next one.
        if (state.phase === "finished") memo.costConfirmedFor = "";
        memo.activityFinishedAt = now();
        memo.activityUnread = true;
        deps.notice?.(runOutcomeText(state));
      }
      if (was === "checking" && state.phase === "checked") memo.activityFinishedAt = now();
      listeners.forEach((listener) => listener(state));
    },
  });
  const session: SummarySession = {
    batch,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    memo,
    markViewed() {
      if (!memo.activityUnread) return;
      memo.activityUnread = false;
      const state = batch.getState();
      listeners.forEach(listener => listener(state));
    },
  };
  sessions.set(owner, session);
  return session;
}

/**
 * Whether a check or a generation of this workspace is in progress. The shell can ask
 * before it switches workspace or exits; an interrupted generation is kept by Core and
 * can be continued later, so this is a courtesy to the user, not a safeguard for data.
 */
export function summaryBusy(owner: object): boolean {
  return sessions.get(owner)?.batch.isBusy() ?? false;
}
