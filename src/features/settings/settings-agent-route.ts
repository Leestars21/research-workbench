import type { Row } from "../../shared/api.ts";
import type { AgentKind } from "../../shared/contracts.ts";
import { agentRouteConfirmation } from "../../app/agent-route-confirmation.ts";

export const agentRouteDraftNotice = "ACP 程序与参数可先保存，不会确认路由或连接。其他未确认的 Agent 连接改动仍是草稿。请在连接区明确选择模式并确认保存；其他设置可单独保存。";

// ACP transport parameters can be saved as partial settings without confirming a route.
const legacyRouteKinds: Record<string, AgentKind> = {
  agentMode: "codex", providerCostsAccepted: "codex", codexCommand: "codex", codexHome: "codex",
  claudeCommand: "claude-code",
};

/** Remember an existing route's adapter without turning an unconfirmed draft into saved preferences. */
export function stagedCodexAdapter(settings: Row, draft: Row, adapter: string): Row | undefined {
  if (agentRouteConfirmation(settings, "codex").status !== "confirmed") return;
  return { ...(draft.agentConnectionPreferences || {}), codex: { ...(draft.agentConnectionPreferences?.codex || {}), adapter } };
}

export function settingsAgentSavePlan(settings: Row, draft: Row, dirtyFields: Iterable<string>) {
  const writable: string[] = [];
  const deferred: string[] = [];
  const preferencePatches: { kind: AgentKind; value: Row }[] = [];
  for (const key of dirtyFields) {
    if (key === "dataRoot" || JSON.stringify(draft[key]) === JSON.stringify(settings[key])) continue;
    if (key === "agentConnectionPreferences") {
      let pending = false;
      // This page edits only the Codex adapter and retention; stale draft fields are not mutations.
      for (const kind of ["codex"] as AgentKind[]) {
        const before = settings.agentConnectionPreferences?.[kind] || {};
        const after = draft.agentConnectionPreferences?.[kind] || {};
        const value: Row = {};
        for (const field of ["adapter", "sessionRetention"]) {
          if (!Object.hasOwn(after, field)) continue;
          if (JSON.stringify(before[field]) === JSON.stringify(after[field])) continue;
          if (field !== "sessionRetention" && agentRouteConfirmation(settings, kind).status !== "confirmed") {
            pending = true;
            continue;
          }
          value[field] = after[field];
        }
        if (Object.keys(value).length) preferencePatches.push({ kind, value });
      }
      if (pending) deferred.push(key);
      continue;
    }
    const kind = key === "agentAdapter" ? (draft[key] === "claude-cli" ? "claude-code" : "codex") : legacyRouteKinds[key];
    if (kind && agentRouteConfirmation(settings, kind).status !== "confirmed") deferred.push(key);
    else writable.push(key);
  }
  return { writable, deferred, preferencePatches };
}
