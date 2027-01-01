import type { Row } from "../shared/api.ts";
import type { AgentTaskContext } from "../shared/contracts.ts";
import { agentTaskKey, savedAgentTask } from "./agent-object-session.ts";
import { readingSessionPaperId } from "./reading-workflow.ts";

export type AgentDraftOwner = { workspaceId: string; kind: "paper" | "project" | "task" | "general"; id: string };

export function agentDraftOwner(workspaceId: string, input: { task?: AgentTaskContext; projectId?: string; paperId?: string }): AgentDraftOwner {
  if (input.task) return { workspaceId, kind: "task", id: agentTaskKey(input.task) };
  if (input.projectId) return { workspaceId, kind: "project", id: input.projectId };
  if (input.paperId) return { workspaceId, kind: "paper", id: input.paperId };
  return { workspaceId, kind: "general", id: "" };
}

export function agentDraftOwnerKey(owner: AgentDraftOwner): string {
  return JSON.stringify([owner.workspaceId, owner.kind, owner.id]);
}

export function readingSessionDraftOwner(session: Row | undefined, workspaceId: string, projects: Row[] = []): AgentDraftOwner | undefined {
  if (!session?.id || session.workspaceId && session.workspaceId !== workspaceId) return;
  const task = savedAgentTask(session.scope?.agentTask, workspaceId);
  if (task) return agentDraftOwner(workspaceId, { task });
  const scope = session.scope?.scope;
  const projectId = session.projectId || session.scope?.projectId || (scope?.mode === "fixed" && scope.scope?.kind === "project" ? scope.scope.projectId : "") ||
    (session.scope?.kind === "project" ? session.scope.projectId : "");
  if (projectId) return agentDraftOwner(workspaceId, { projectId });
  const paperId = readingSessionPaperId(session);
  if (paperId) return agentDraftOwner(workspaceId, { paperId });
  const linkedProject = projects.find(project => (project.sessionIds || []).includes(session.id));
  return agentDraftOwner(workspaceId, { projectId: linkedProject?.id });
}

export function readingSessionMatchesOwner(session: Row | undefined, owner: AgentDraftOwner, projects: Row[] = []): boolean {
  const saved = readingSessionDraftOwner(session, owner.workspaceId, projects);
  return Boolean(saved && agentDraftOwnerKey(saved) === agentDraftOwnerKey(owner));
}

/** Cached view preferences never authorize adopting another object's conversation. */
export function sessionForDraftOwner(owner: AgentDraftOwner, history: Row[], projects: Row[] = [], preferredId?: string): Row | undefined {
  const matches = history.filter(session => readingSessionMatchesOwner(session, owner, projects));
  return matches.find(session => session.id === preferredId) || matches[0];
}

type ReadingViewStore = {
  readonly session?: Row;
  invalidateView?(): void;
  flush(): Promise<unknown>;
  load(id: string): Promise<Row>;
  resetView(defaults?: Row): Promise<void>;
};

/** The existing store owns writes. A blank object view does not allocate an empty journal. */
export async function activateDraftOwner(store: ReadingViewStore, owner: AgentDraftOwner, options: {
  history: Row[]; projects?: Row[]; preferredId?: string; current?: () => boolean; defaults?: Row;
}): Promise<{ sessionId: string; superseded?: boolean }> {
  const current = options.current || (() => true);
  store.invalidateView?.();
  await store.flush();
  if (!current()) return { sessionId: "", superseded: true };
  if (readingSessionMatchesOwner(store.session, owner, options.projects)) return { sessionId: store.session!.id };
  const target = sessionForDraftOwner(owner, options.history, options.projects, options.preferredId);
  if (target) {
    const loaded = await store.load(target.id);
    if (loaded.superseded) return { sessionId: "", superseded: true };
  }
  else await store.resetView(options.defaults);
  if (!current()) return { sessionId: "", superseded: true };
  return { sessionId: target?.id || "" };
}
