import type { Row } from "../shared/api.ts";
import type { AgentKind, SessionRetention } from "../shared/contracts.ts";

export function selectedAgentKind(settings: Row): AgentKind {
  if (settings.agentKind === "codex" || settings.agentKind === "claude-code") return settings.agentKind;
  return settings.agentAdapter === "claude-cli" ? "claude-code" : "codex";
}

export function legacyAgentKind(settings: Row): AgentKind {
  return settings.agentAdapter === "claude-cli" ? "claude-code" : "codex";
}

export function connectionPreferences(settings: Row, kind = selectedAgentKind(settings)): Row {
  const saved = settings.agentConnectionPreferences?.[kind] || {};
  if (kind === "claude-code") return { adapter: "claude-cli", mode: "existing-cli", command: settings.claudeCommand || "", ...saved };
  const legacyMode = legacyAgentKind(settings) === "codex" ? settings.agentMode : undefined;
  const inheritedCosts = !Object.hasOwn(saved, "mode") || saved.mode === legacyMode;
  return { adapter: settings.agentAdapter === "acp" ? "acp" : "app-server", mode: legacyMode || "subscription", command: settings.codexCommand || "", codexHome: settings.codexHome || "", acceptProviderCosts: legacyAgentKind(settings) === "codex" && inheritedCosts && settings.providerCostsAccepted === true, ...saved };
}

export function retentionPreference(settings: Row, kind = selectedAgentKind(settings)): SessionRetention {
  const saved = settings.agentConnectionPreferences?.[kind]?.sessionRetention;
  const value = saved ?? (kind === "codex" ? settings.agentSessionRetention : "retained");
  return value === "temporary" ? "temporary" : "retained";
}

export function updatedConnectionPreferences(settings: Row, kind: AgentKind, value: Row): Row {
  return { ...(settings.agentConnectionPreferences || {}), [kind]: { ...(settings.agentConnectionPreferences?.[kind] || {}), ...value } };
}
