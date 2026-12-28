import type { Row } from "../shared/api.ts";
import { legacyRecord, type ContextRecord } from "../features/agents/agent-context.ts";
import { agentRunTask } from "./agent-object-session.ts";

/** Historical library answers share the research table with professional artifacts. */
export function isLibraryAnswer(run: Row, workspaceId: string): boolean {
  const origin = run.origin || run;
  return run.workspaceId === workspaceId && origin.module === "research" &&
    (origin.objectId === "library-answer" || run.purpose === "文献库问答");
}

export function runContextRecord(run: Row): ContextRecord | undefined {
  const request = run.request || {}, saved = request.contextRecord || {};
  const bundle = request.context || saved.context || saved.agentTask?.context;
  const task = agentRunTask(run, run.workspaceId);
  const hasBundle = bundle && Array.isArray(bundle.items);
  if (!hasBundle && !task?.businessTools) return;
  const artifact = saved.agentTask?.contextRecord?.artifact || {};
  const question = saved.question || artifact.question || request.userQuestion || bundle?.question || request.contextQuestion || "";
  const record: ContextRecord | undefined = hasBundle ? legacyRecord(bundle, question) : {
    purpose: task!.title, scopeLabel: saved.scopeLabel || "", question, preparedAt: saved.preparedAt || "",
  };
  const evidence = run.result?.evidenceReceipt;
  const receipt = evidence && typeof evidence === "object" ? {
    promptCharacters: Number(evidence.readingBudget?.promptCharacters || saved.receipt?.promptCharacters) || 0,
    evidenceCharacters: 0, items: 0, linkedPages: 0, withoutPageLink: 0, abstractOnly: 0,
    ...saved.receipt, ...evidence,
  } : saved.receipt;
  let archiveReads: Partial<ContextRecord> = {};
  if (bundle?.bundleKind === "project" && bundle.readingMode === "progressive") {
    const projectId = bundle.projectId;
    const bound = typeof run.id === "string" && Boolean(run.id) && typeof run.workspaceId === "string" && Boolean(run.workspaceId)
      && typeof projectId === "string" && Boolean(projectId)
      && saved.workspaceId === run.workspaceId && saved.modelRunId === run.id && saved.projectId === projectId
      && run.origin?.module === "projects" && run.origin.objectId === projectId && run.origin.projectId === projectId
      && saved.origin?.module === "projects" && saved.origin.objectId === projectId && saved.origin.projectId === projectId;
    // Keep the signed catalogue unchanged; citation projection validates each read receipt.
    const trace = Array.isArray(run.result?.toolTrace) ? run.result.toolTrace : saved.projectReadTrace;
    archiveReads = { projectReadTrace: bound && Array.isArray(trace) ? structuredClone(trace) : [] };
  }
  return record ? { ...record, ...saved, context: record.context, question, origin: run.origin,
    ...archiveReads,
    ...(receipt ? { receipt } : {}),
    scope: artifact.scope || saved.scope || bundle?.scope,
    modelRunId: run.id, ...(artifact.scopeLabel ? { scopeLabel: artifact.scopeLabel } : {}) } : undefined;
}

export function runAnswerMessage(run: Row): Row {
  return { ...run.result, status: run.state, completedAt: run.completedAt };
}

export function sessionAnswerSnapshot(message: Row, record: ContextRecord, detail: Row, sessionId: string) {
  const attemptId = message.currentAttemptId || message.attemptId;
  const attempt = (detail.attempts || []).find((item: Row) => item.id === attemptId && item.sessionId === sessionId &&
    item.messageId === message.id && item.text === message.text && item.status === message.status);
  return {
    record: attempt?.contextRecord || record,
    answeredAt: attempt?.endedAt || message.completedAt || message.updatedAt,
    generation: attempt?.generation || message.generation,
  };
}

/** A session ID alone cannot authorize restoring an unrelated historical conversation. */
export function libraryRunSessionMatches(run: Row, detail: Row, workspaceId: string): boolean {
  const sessionId = run.request?.contextRecord?.sessionId;
  if (!isLibraryAnswer(run, workspaceId) || !sessionId || detail.session?.id !== sessionId) return false;
  return (detail.messages || []).some((message: Row) => message.contextRecord?.modelRunId === run.id &&
    (!message.contextRecord.origin || message.contextRecord.origin.module === run.origin?.module &&
      (message.contextRecord.origin.objectId || "") === (run.origin?.objectId || "")));
}

export function legacyQaLocation(section: string, activity: string) {
  if (section === "qa") return { section: "library", activity: "library", openAnswers: true };
  if (section === "agent") return { section: "library", activity: "library", openAnswers: false };
  if (section === "research") return { section: "review", activity: "graph", openAnswers: false };
  return { section, activity: activity === "agent" ? "library" : activity, openAnswers: false };
}
