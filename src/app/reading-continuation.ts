import type { Row } from "../shared/api.ts";
import type { ModelRequest } from "../shared/contracts.ts";
import { agentKind, readingProviderIdentity, sameAgentBackend } from "./agent-identity.ts";

/** An explicit compaction action belongs to this local discussion's confirmed native thread. */
export function continuationNativeIdentity(session: Row, state: Row): Row {
  const identity = readingProviderIdentity(session), threadId = session.providerThreadId;
  if (!threadId || session.continuationActive?.status === "prepared" || !identity || identity.threadId !== threadId)
    throw Error("当前本地讨论尚无可核验的原生线程。请先明确连接原线程，或发送已准备的新线程续接问题。");
  if (!state.connected || state.turnId || state.threadId !== threadId || state.adapter !== "app-server"
      || agentKind(state) !== "codex" || !sameAgentBackend(identity, state))
    throw Error("当前 Agent 线程或连接不属于这份本地讨论，原生压缩尚未发送。请先明确连接该讨论的原线程。");
  return { ...identity, threadId, agentKind: agentKind(state), adapter: state.adapter,
    backendInstance: state.backendInstance, ...(state.codexHome ? { codexHome: state.codexHome } : {}) };
}

export function continuationSummaryPrompt(input: Row) {
  return "为这段本地讨论生成不超过8,000 Unicode字符的中文续接摘要。只总结所给消息；明确列出重要结论、用户已明确的决策、未完成事项、覆盖缺口、来源ID和版本及原消息ID。不要将AI意见当作用户决定，不新增论文数值、公式、引用或操作授权。摘要仅作导航，具体事实需回查原消息或原文。被省略的中间消息不能声称已覆盖。使用简短Markdown。\n\n"
    + JSON.stringify({ coverage: input.coverage, sourceRefs: input.sourceRefs, messages: input.messages });
}

export function continuationSummaryRequest(input: Row, requestId: string, generation: Row = {}, cwd?: string): ModelRequest {
  return { route: { kind: "agent" }, origin: { module: "agent", objectId: input.sessionId }, purpose: "生成续接摘要", requestId,
    conversation: "fresh", prompt: continuationSummaryPrompt(input), preparedWorkspaceId: input.workspaceId, ...(cwd ? { cwd } : {}),
    ...generation, contextRecord: { continuationInputFingerprint: input.inputFingerprint, continuationMessageRefs: input.messageRefs,
      continuationSourceRefs: input.sourceRefs, continuationCoverage: input.coverage } };
}

/** The summary is navigation. Original evidence must be read again for a scientific claim. */
export function continuationHistory(session?: Row): Row | undefined {
  const summary = session?.continuation, active = session?.continuationActive;
  if (summary?.formatVersion !== 1 || summary.evidenceRole !== "navigation-only" || summary.sessionId !== session?.id
    || summary.workspaceId !== session?.workspaceId || !["prepared", "confirmed"].includes(active?.status)
    || active.summaryVersion !== summary.version || active.summaryId !== summary.id || typeof summary.text !== "string") return;
  return summary;
}

export function continuationNavigationText(summary?: Row) {
  if (!summary || summary.evidenceRole !== "navigation-only") return "";
  return `本地续接摘要（版本${summary.version}，仅作导航；具体公式、数值和引用需回查原消息或重新读取原文）：\n${summary.text}\n`
    + `原消息定位：${JSON.stringify(summary.messageRefs)}\n来源版本定位：${JSON.stringify(summary.sourceRefs)}\n覆盖缺口：${JSON.stringify(summary.coverage)}\n\n`;
}
