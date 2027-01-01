import type { Row } from "../shared/api.ts";
import type { AgentKind } from "../shared/contracts.ts";

export type ModelDirectoryScope = { workspaceId: string; agentKind: AgentKind; selectionGeneration: number; state: Row };
export type ModelDirectoryStatus = { loading: boolean; problem: string };

type Dependencies = {
  scope: () => ModelDirectoryScope | undefined;
  busy: () => boolean;
  call: (workspaceId: string, operation: string) => Promise<Row>;
  publish: (state: Row) => void;
  changed: (status: ModelDirectoryStatus) => void;
};

function identity(state: Row): string {
  return JSON.stringify([state.agentKind, state.adapter, state.backendInstance, state.connectionGeneration]);
}
function scopeKey(scope: ModelDirectoryScope | undefined): string | undefined {
  if (!scope || !scope.workspaceId || scope.state.connected !== true || scope.state.agentKind !== scope.agentKind ||
    !scope.state.backendInstance || !Number.isFinite(scope.state.connectionGeneration)) return;
  return JSON.stringify([scope.workspaceId, scope.agentKind, scope.selectionGeneration, identity(scope.state)]);
}
function directory(value: unknown): value is Row[] {
  return Array.isArray(value) && value.length > 0 && value.every(entry => entry && typeof entry === "object" &&
    [entry.model, entry.id, entry.modelId].some(id => typeof id === "string" && id.length > 0));
}

/** Explicit metadata refresh only. Never connects, changes preferences, sends a turn or chooses a model. */
export function createAgentModelDirectory(deps: Dependencies) {
  let revision = 0;
  let flight: { key: string; ticket: number; promise: Promise<Row | undefined> } | undefined;
  return {
    invalidate() {
      revision++; flight = undefined;
      deps.changed({ loading: false, problem: "" });
    },
    refresh(expectedKind?: AgentKind): Promise<Row | undefined> {
      const scope = deps.scope(), key = scopeKey(scope);
      if (key && flight?.key === key && (!expectedKind || expectedKind === scope?.agentKind)) return flight.promise;
      const ticket = ++revision;
      const current = () => ticket === revision && key !== undefined && key === scopeKey(deps.scope());
      const promise: Promise<Row | undefined> = (async () => {
        // Defer callbacks until the in-flight promise has been installed.
        await Promise.resolve();
        let reportedProblem = false;
        try {
          if (!scope || !key || expectedKind && expectedKind !== scope.agentKind)
            throw Error("请先连接当前选择的 Agent，再刷新模型目录；所选模型 ID 保持原样。");
          if (deps.busy()) throw Error("请等待当前任务结束后刷新模型目录；所选模型 ID 保持原样。");
          if (!current()) return;
          deps.changed({ loading: true, problem: "" });
          const result = await deps.call(scope.workspaceId, "agent.models");
          if (!current()) return;
          if (!directory(result.data) || result.nextCursor != null)
            throw Error("模型目录暂时不可用或不完整，保留已有目录和所选模型 ID；请稍后重试。");
          for (const field of ["agentKind", "adapter", "backendInstance", "connectionGeneration"])
            if (result[field] != null && result[field] !== scope.state[field])
              throw Error("模型目录来自不同连接，未替换已有目录或所选模型 ID。");
          const state = await deps.call(scope.workspaceId, "agent.state");
          if (!current()) return;
          if (deps.busy() || state.turnId || Number(state.pendingApprovals) > 0 || state.connected !== true || identity(state) !== identity(scope.state))
            throw Error("连接或任务状态已变化，未替换已有目录或所选模型 ID；请重新刷新。");
          if (!directory(state.models) || JSON.stringify(state.models) !== JSON.stringify(result.data))
            throw Error("当前连接未确认完整模型目录，保留已有目录和所选模型 ID；请稍后重试。");
          deps.publish(state);
          return state;
        } catch (error) {
          if (ticket === revision && (!key || current())) {
            reportedProblem = true;
            deps.changed({ loading: false, problem: error instanceof Error ? error.message : "读取模型目录失败，所选模型 ID 保持原样。" });
            throw error;
          }
          return;
        } finally {
          if (flight?.ticket === ticket) flight = undefined;
          if (ticket === revision && !reportedProblem) deps.changed({ loading: false, problem: "" });
        }
      })();
      flight = { key: key || "", ticket, promise };
      return promise;
    },
  };
}
