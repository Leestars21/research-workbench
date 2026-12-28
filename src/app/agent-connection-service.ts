import type { Row } from "../shared/api.ts";
import { connectionPreferences, selectedAgentKind } from "./agent-settings.ts";
import type { AgentKind } from "../shared/contracts.ts";
import { assertAgentRouteConfirmed } from "./agent-route-confirmation.ts";

export type ConnectionTrigger = "startup" | "view" | "focus" | "settings" | "explicit";

export function agentConnectionArgs(settings: Row): Row {
  const agentKind = selectedAgentKind(settings);
  const preference = connectionPreferences(settings, agentKind);
  const adapter = preference.adapter;
  let args: unknown;
  if (adapter === "acp") {
    args = JSON.parse(settings.acpArgs || "[]");
    if (!Array.isArray(args) || args.some(value => typeof value !== "string"))
      throw Error("ACP 参数必须是字符串数组。");
  }
  return {
    agentKind, adapter, mode: preference.mode,
    acceptProviderCosts: preference.acceptProviderCosts === true,
    command: adapter === "acp" ? settings.acpCommand || undefined : preference.command || undefined,
    codexHome: adapter === "app-server" ? preference.codexHome || undefined : undefined,
    args,
    cwd: String(settings.agentWorkingDirectory || "").trim() || undefined,
  };
}

/** Latest workspace settings decide a connection; this service never opens a conversation. */
export function createAgentConnectionService(deps: {
  call: (op: string, args?: Row) => Promise<Row>;
  workspaceId: () => string | undefined;
  publish: (state: Row, settings: Row) => void;
  failure: (message: string) => void;
  busy: () => boolean;
  agentKind?: () => AgentKind;
  scopeGeneration?: () => number;
}) {
  let revision = 0;
  let flight: { key: string; ticket: number; promise: Promise<Row | undefined> } | undefined;
  return {
    invalidate() { revision++; flight = undefined; },
    ensure(trigger: ConnectionTrigger, connectionDefaultCwd?: string): Promise<Row | undefined> {
      const workspaceId = deps.workspaceId();
      if (!workspaceId) return Promise.resolve(undefined);
      const kind = deps.agentKind?.();
      const generation = deps.scopeGeneration?.();
      const key = JSON.stringify([workspaceId, kind, generation, connectionDefaultCwd || null]);
      const automatic = trigger === "startup" || trigger === "view" || trigger === "focus";
      if (automatic && flight?.key === key && flight.ticket === revision) return flight.promise;
      if (deps.busy()) return Promise.resolve(undefined);
      const ticket = ++revision;
      const current = () => ticket === revision && workspaceId === deps.workspaceId() && kind === deps.agentKind?.() && generation === deps.scopeGeneration?.();
      const promise = (async () => {
        try {
          const settings = await deps.call("settings.get");
          if (!current() || deps.busy()) return;
          if (kind && selectedAgentKind(settings) !== kind) throw Error("最新设置中的 Agent 身份已改变，请刷新后重新连接。");
          assertAgentRouteConfirmed(settings, kind);
          const state = await deps.call("agent.ensure", {
            ...agentConnectionArgs(settings), trigger,
            ...(connectionDefaultCwd ? { cwd: connectionDefaultCwd } : {}),
            ...(trigger === "explicit" ? { force: true } : {}),
          });
          if (!current()) return;
          deps.publish(state, settings);
          if (state.autoConnection?.status === "failed")
            deps.failure(String(state.autoConnection.reason || "当前 Agent 配置连接失败。"));
          return state;
        } catch (error) {
          if (current()) deps.failure(error instanceof Error ? error.message : String(error));
          return;
        } finally {
          if (flight?.ticket === ticket) flight = undefined;
        }
      })();
      flight = { key, ticket, promise };
      return promise;
    },
  };
}
