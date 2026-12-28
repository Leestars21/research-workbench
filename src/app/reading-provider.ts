import type { Row } from "../shared/api.ts";
import type { SessionRetention } from "../shared/contracts.ts";
import { agentConversation, newAgentSessionArgs } from "./agent-session.ts";
import { agentResumeArgs, readingProviderIdentity, sameAgentBackend } from "./agent-identity.ts";

/** An empty aborted answer must not replay a formerly oversized native prompt on retry. */
export function needsFreshReadingContext(attempt: Row | undefined): boolean {
  if (!attempt || !["cancelled", "failed", "interrupted"].includes(attempt.status) || String(attempt.text || "").trim()) return false;
  const receipt = attempt.requestReceipt || attempt.receipt || {};
  const context = attempt.contextRecord?.context || attempt.context || {};
  const audited = receipt.readingBudget || receipt.evidence?.readingBudget;
  if (audited && Number(audited.scientificCharacters) <= Number(audited.limitCharacters)
    && Number(audited.serializedCharacters) <= Number(audited.serializedLimitCharacters)
    && Number(audited.promptCharacters) <= Number(audited.promptLimitCharacters)) return false;
  const budget = Number(context.maxCharacters || receipt.readingBudget?.limitCharacters || receipt.evidence?.readingBudget?.limitCharacters);
  if (!Number.isFinite(budget) || budget <= 0) return false;
  const evidenceCharacters = Number(receipt.evidenceCharacters ?? receipt.evidence?.evidenceCharacters);
  const promptCharacters = Number(receipt.promptCharacters);
  return Number.isFinite(evidenceCharacters) && evidenceCharacters > budget * 2
    || Number.isFinite(promptCharacters) && promptCharacters > budget * 2 + 12_000;
}

/** Restores the provider conversation while keeping the local journal authoritative. */
export async function restoreReadingProvider(deps: {
  state: Row;
  session?: Row;
  messages: Row[];
  replayRequired: boolean;
  /** After deleting a local session, its native thread cannot become a new local session implicitly. */
  forceNew?: boolean;
  /** Applies only when a new provider conversation is needed. */
  retention?: SessionRetention;
  cwd?: string;
  call(op: string, args?: Row): Promise<Row>;
  bind(threadId: string, replayRequired: boolean, conversation?: Row): Promise<void>;
  guard(): void;
}) {
  deps.guard();
  const previousProviderId = deps.session?.providerThreadId || "";
  const identity = readingProviderIdentity(deps.session);
  // A prepared Claude ID may have failed before the native CLI ever started.
  // After reopening, preserve the local journal and start a real conversation.
  const unconfirmedClaude = Boolean(previousProviderId && identity?.adapter === "claude-cli"
    && identity.identityConfirmed === false && deps.state.adapter === "claude-cli"
    && previousProviderId !== deps.state.threadId && sameAgentBackend(identity, deps.state));
  const saved = deps.forceNew || unconfirmedClaude ? "" : previousProviderId;
  const switched = Boolean(saved && !sameAgentBackend(identity, deps.state));
  const replayRequired = deps.replayRequired || Boolean(deps.session?.historyReplayRequired);
  if (!deps.forceNew && !switched && (!deps.session?.id || saved && saved === deps.state.threadId)) return { state: deps.state, replayRequired, created: false, switched: false, conversation: agentConversation(deps.state) };
  // A provider's native thread belongs to that backend. Switching creates another
  // native conversation while replaying the authoritative local reading history.
  if (saved && !switched) {
    let resumed = false;
    try { await deps.call("agent.resume", agentResumeArgs(identity, saved)); resumed = true; }
    catch { deps.guard(); }
    deps.guard();
    if (resumed) {
      const state = await deps.call("agent.state");
      deps.guard();
      return { state, replayRequired, created: false, switched: false, conversation: agentConversation(state) };
    }
  }
  const policy = deps.retention || "retained";
  const started = await deps.call("agent.new", newAgentSessionArgs(deps.state.adapter, policy, undefined, deps.cwd));
  deps.guard();
  const threadId = started.threadId || started.thread?.id || started.sessionId;
  if (!threadId) throw Error("模型没有返回新会话身份，本次问题尚未发送。");
  if ((deps.forceNew || unconfirmedClaude) && (threadId === deps.state.threadId || threadId === previousProviderId)) throw Error("Agent 返回了此前会话的标识，新问题尚未发送，请重新连接后重试。");
  if (switched && threadId === saved) throw Error("所选 Agent 未返回独立的新会话身份，本次问题尚未发送。");
  const conversation = agentConversation({ adapter: deps.state.adapter, agentKind: deps.state.agentKind, backendInstance: deps.state.backendInstance, defaultCwd: deps.state.defaultCwd, ...started }, policy);
  if (conversation && deps.state.adapter && !sameAgentBackend(conversation, deps.state)) throw Error("新会话属于其他 Agent 连接，本次问题尚未发送，请重新连接当前 Agent。");
  const needsReplay = replayRequired || deps.messages.length > 0;
  await deps.bind(threadId, needsReplay, conversation);
  deps.guard();
  const state = await deps.call("agent.state");
  deps.guard();
  if ((deps.forceNew || unconfirmedClaude || switched) && (state.threadId !== threadId || !sameAgentBackend(conversation, state))) throw Error("新的 Agent 会话身份尚未确认，本次问题尚未发送。");
  return { state, replayRequired: needsReplay, created: true, switched, conversation };
}
