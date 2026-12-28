import type { Row } from "../../shared/api.ts";

/** Active execution has live steps; otherwise the newest persistent receipt owns the row. */
export function journalClubTasks(stored: Row[], snapshot?: { run?: Row; runningRunId: string }): Row[] {
  const current = snapshot?.run;
  if (!current) return stored;
  const saved = stored.find(run => run.id === current.id);
  if (!saved) return [current, ...stored];
  if (snapshot.runningRunId === current.id) return [current, ...stored.filter(run => run.id !== current.id)];
  const currentAt = Date.parse(current.updatedAt || ""), savedAt = Date.parse(saved.updatedAt || "");
  // Unknown or equal timestamps don't let an old in-memory snapshot replace a fresh query.
  if (!Number.isFinite(currentAt) || !Number.isFinite(savedAt) || savedAt >= currentAt) return stored;
  return [current, ...stored.filter(run => run.id !== current.id)];
}

export function journalClubTaskVersion(run: Row): string {
  // run.list and run.get share these persistent fields, including after a process restart.
  return JSON.stringify([run.id, run.state, run.updatedAt, run.hasReport ?? Boolean(run.report)]);
}

export function journalClubTaskRunning(run: Row): boolean {
  return run.executionState === "active" || run.executionState === "running" || run.steps?.some((step: Row) => step.active === true) === true;
}

export function journalClubTaskUnread(run: Row, viewed: Record<string, string>): boolean {
  return !journalClubTaskRunning(run) && ["completed", "partial", "cancelled", "failed", "interrupted", "needs-attention"].includes(run.state)
    && viewed[run.id] !== journalClubTaskVersion(run);
}
