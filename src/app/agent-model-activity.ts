import type { Row } from "../shared/api.ts";
import type { AgentTaskContext, ModelRequest } from "../shared/contracts.ts";
import { readingQuestionIndex } from "../features/agents/reading-navigation.ts";
import { modelRunObservation, persistedModelRunObservation } from "../features/agents/model-run-observation.ts";
import { agentRunTask, agentTaskKey, savedAgentTask } from "./agent-object-session.ts";

export type BusinessModelActivitySource = {
  key: string; requestId: string; workspaceId: string; sessionId: string;
  task?: AgentTaskContext; projectId?: string; live: boolean; text?: string;
};
export type BusinessModelActivityRecord = { key: string; activity?: Row; text?: string; error?: string };

function projectOrigin(origin: Row | undefined, projectId: string): boolean {
  return origin?.module === "projects" && origin.objectId === projectId && origin.projectId === projectId;
}

function projectSource(record: Row | undefined, workspaceId: string, sessionId: string, projectId: string | undefined,
  live: boolean, text?: string): BusinessModelActivitySource | undefined {
  const context = record?.context, snapshot = context?.snapshot;
  const requestId = modelRunObservation({ runId: record?.modelRunId }).modelRunId;
  if (!projectId || !requestId || record?.agentTask !== undefined || record?.workspaceId !== workspaceId || record.sessionId !== sessionId ||
      record.projectId !== projectId || !projectOrigin(record.origin, projectId) || record.progressiveProject !== true ||
      typeof record.question !== "string" || !record.question.trim() || context?.question !== record.question ||
      context?.bundleKind !== "project" || context.version !== 1 || context.readingMode !== "progressive" || context.projectId !== projectId ||
      (context.currentSessionId != null && context.currentSessionId !== sessionId) || context.scope?.kind !== "project" || context.scope.projectId !== projectId ||
      context.projectSelection?.kind !== "project" || context.projectSelection.projectId !== projectId ||
      !Array.isArray(context.items) || context.items.length || snapshot?.version !== 1 ||
      snapshot.workspaceId !== workspaceId || snapshot.projectId !== projectId ||
      typeof snapshot.bundleFingerprint !== "string" || !/^[a-f0-9]{64}$/i.test(snapshot.bundleFingerprint)) return;
  return { key: JSON.stringify([workspaceId, sessionId, requestId, "project", projectId, snapshot.bundleFingerprint]),
    requestId, workspaceId, sessionId, projectId, live, text };
}

/** The visible business session owns its request; other modules cannot select it. */
export function currentBusinessModelActivity(input: {
  workspaceId: string; sessionId: string; task?: AgentTaskContext; projectId?: string; messages: Row[]; sending?: ModelRequest;
}): BusinessModelActivitySource | undefined {
  const { workspaceId, sessionId, messages, sending } = input;
  const task = savedAgentTask(input.task, workspaceId);
  if (!workspaceId || !sessionId || (input.task !== undefined && !task)) return;
  const taskKey = task && agentTaskKey(task);
  function source(record: Row | undefined, live: boolean, text?: string): BusinessModelActivitySource | undefined {
    if (!task) return projectSource(record, workspaceId, sessionId, input.projectId, live, text);
    const recordedTask = savedAgentTask(record?.agentTask, workspaceId);
    const requestId = modelRunObservation({ runId: record?.modelRunId }).modelRunId;
    if (!requestId || record?.sessionId !== sessionId || !recordedTask || agentTaskKey(recordedTask) !== taskKey) return;
    return { key: JSON.stringify([workspaceId, sessionId, requestId, taskKey]), requestId, workspaceId, sessionId, task: recordedTask, live, text };
  }
  // This source exists before the first assistant message is registered.
  if (task && sending?.preparedWorkspaceId === workspaceId && sending.requestId === sending.contextRecord?.modelRunId) {
    const active = source(sending.contextRecord, true);
    if (active) return active;
  }
  if (!task && sending?.requestId === sending?.contextRecord?.modelRunId &&
      (sending?.preparedWorkspaceId === undefined || sending.preparedWorkspaceId === workspaceId) &&
      projectOrigin(sending?.origin, input.projectId || "") && sending?.contextQuestion === sending?.contextRecord?.question &&
      JSON.stringify(sending?.context) === JSON.stringify(sending?.contextRecord?.context)) {
    const active = source(sending?.contextRecord, true);
    if (active) return active;
  }
  const answer = messages.filter(message => message.role === "assistant").at(-1);
  if (!answer || answer.sessionId && answer.sessionId !== sessionId) return;
  const asked = readingQuestionIndex(messages, answer);
  return source(answer.contextRecord || (asked >= 0 ? messages[asked].contextRecord : undefined), false, answer.text);
}

/** Read the same saved run and verify its object task or signed ordinary project question. */
export async function loadBusinessModelActivity(source: BusinessModelActivitySource, call: (op: string, args: Row) => Promise<Row>): Promise<BusinessModelActivityRecord> {
  const { run } = await call("model.runs.get", { workspaceId: source.workspaceId, id: source.requestId });
  const activity = run?.result?.activity || run?.error?.activity;
  if (run?.id !== source.requestId || run.workspaceId !== source.workspaceId || run.request?.contextRecord?.sessionId !== source.sessionId ||
      activity?.modelRunId && activity.modelRunId !== source.requestId)
    throw Error("原模型任务与当前业务会话或对象不一致，执行过程未展示。");
  if (source.task) {
    const task = agentRunTask(run, source.workspaceId);
    if (!task || agentTaskKey(task) !== agentTaskKey(source.task))
      throw Error("原模型任务与当前业务会话或对象不一致，执行过程未展示。");
  } else {
    const record = run.request?.contextRecord;
    const saved = projectSource(record, source.workspaceId, source.sessionId, source.projectId, false);
    if (!source.projectId || !saved || saved.key !== source.key || !projectOrigin(run.origin, source.projectId) || run.target ||
        run.request?.contextQuestion !== record?.question || JSON.stringify(run.request?.context) !== JSON.stringify(record?.context))
      throw Error("原模型任务与当前业务会话或项目不一致，执行过程未展示。");
  }
  return { key: source.key, activity: persistedModelRunObservation(run),
    text: typeof run.result?.text === "string" ? run.result.text : source.text };
}
