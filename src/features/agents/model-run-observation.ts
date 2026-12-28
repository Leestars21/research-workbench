import type { Row } from "../../shared/api.ts";
import { sanitizeAgentStreamActivity } from "./agent-stream-activity.ts";

/** Keep observations from the existing request; never infer missing history. */
export function modelRunObservation(value: unknown, requestId?: string): { modelRunId?: string; activity?: Row } {
  const result = value && typeof value === "object" ? value as Row : {};
  if (requestId && result.runId && result.runId !== requestId) throw Error("模型返回的任务标识与原请求不一致，活动未关联到其他任务。");
  const id = result.runId || requestId;
  const modelRunId = typeof id === "string" && id.length <= 128 && /^[A-Za-z0-9_-]+$/.test(id) ? id : undefined;
  const current = sanitizeAgentStreamActivity(result.activity);
  if (!current) return modelRunId ? { modelRunId } : {};
  if (modelRunId && current.execution && current.execution.requestId !== modelRunId)
    throw Error("执行汇总的任务标识与原请求不一致，未展示其他任务的过程。");
  const operations = Array.isArray(result.activity.operations)
    ? (result.activity.operations as unknown[]).map(sanitizeAgentStreamActivity).filter(item => item !== undefined) : undefined;
  return { ...(modelRunId ? { modelRunId } : {}), activity: { ...current, ...(operations ? { operations } : {}) } };
}

export function savedModelRunObservation(run: Row, expected: { requestId: string; workspaceId: string; module: string; objectId: string }): Row | undefined {
  if (run?.id !== expected.requestId || run.workspaceId !== expected.workspaceId || run.origin?.module !== expected.module || run.origin?.objectId !== expected.objectId)
    throw Error("原模型任务的工作区或对象身份不一致，执行过程未展示。");
  return persistedModelRunObservation(run);
}

/** Call after the owning view verifies the stored run. Never changes SQL or pending packets. */
export function persistedModelRunObservation(run: Row): Row | undefined {
  const activity = modelRunObservation({ runId: run.id, activity: run.result?.activity || run.error?.activity }, run.id).activity;
  // Core readback confirms persistence; the original pre-save packet remains untouched.
  if (activity?.execution && ["completed", "failed", "cancelled"].includes(run.state) && Number.isSafeInteger(run.revision)) {
    const completedAt = Date.parse(run.completedAt);
    const timed = Number.isFinite(completedAt) && completedAt >= activity.execution.updatedAt;
    const status = run.state === "completed" && (run.result?.truncated || run.result?.proposalError || run.result?.artifactError) ? "partial" : run.state;
    return { ...activity, execution: { ...activity.execution, stage: "terminal", status,
      ...(timed ? { updatedAt: completedAt, totalMs: completedAt - activity.execution.startedAt } : {}),
      stages: [...activity.execution.stages.filter((item: Row) => item.stage !== "terminal").map((item: Row) =>
        item.finishedAt === undefined && timed ? { ...item, finishedAt: completedAt, status: "completed" } : item),
        ...(timed ? [{ stage: "terminal", startedAt: completedAt, finishedAt: completedAt, status }] : [])],
      save: { status: "saved", durable: true } } };
  }
  return activity;
}
