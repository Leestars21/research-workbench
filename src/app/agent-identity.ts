import type { Row } from "../shared/api.ts";
import type { AgentKind, ModelConversation } from "../shared/contracts.ts";

export function agentKind(value: Row | undefined): AgentKind {
  return value?.agentKind === "claude-code" || value?.adapter === "claude-cli"
    ? "claude-code" : "codex";
}

export function agentName(value: Row | AgentKind | undefined): string {
  return (typeof value === "string" ? value : agentKind(value)) === "claude-code"
    ? "Claude Code" : "Codex";
}

/** Saved identities belong to their original execution backend, including legacy Codex. */
export function sameAgentBackend(saved: Row | undefined, current: Row): boolean {
  if (agentKind(saved) !== agentKind(current)) return false;
  if (saved?.adapter && saved.adapter !== current.adapter) return false;
  if (saved?.codexHome && current.codexHome) {
    const normalized = (value: string) => value.replaceAll("\\", "/").replace(/\/$/, "").toLowerCase();
    if (normalized(saved.codexHome) !== normalized(current.codexHome)) return false;
  }
  return !saved?.backendInstance || saved.backendInstance === current.backendInstance;
}

export function assertAgentBackend(saved: Row | undefined, current: Row, label = "会话"): void {
  if (!sameAgentBackend(saved, current))
    throw Error(`这份${label}属于 ${agentName(saved)} 的原连接。请切回原连接继续，或新建 ${agentName(current)} 会话。`);
}

export function agentResumeArgs(saved: Partial<ModelConversation> | Row | undefined, threadId: string): Row {
  return {
    threadId,
    agentKind: agentKind(saved),
    ...(saved?.adapter ? { adapter: saved.adapter } : {}),
    ...(saved?.backendInstance ? { backendInstance: saved.backendInstance } : {}),
    ...(saved?.cwd ? { cwd: saved.cwd } : {}),
  };
}

export function readingProviderIdentity(session: Row | undefined): Row | undefined {
  return session?.providerConversation || session?.sourceConversation;
}
