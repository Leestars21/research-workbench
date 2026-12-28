/**
 * How a model request runs on the connected Codex / ACP agent.
 *
 * A request normally runs in a conversation of its own, so that batch work (summaries,
 * extraction) neither reads nor fills the user's chat: a new conversation is started for
 * the request and, when it has ended, the agent is put back on the user's conversation.
 * The sequencing is here, free of React, so that it can be tested; the shell supplies the
 * turn itself (its operation gate, events and approvals).
 */
import type { Row } from "../shared/api.ts";
import type { BusinessToolTurn } from "../shared/business-contracts.ts";
import {
  ModelError,
  type ModelRequest,
  type ModelResult,
  type GenerationConfig,
  type GenerationAudit,
  type ModelConversation,
  type SessionRetention,
} from "../shared/contracts.ts";
import { agentRouteOption, type AgentSession } from "./model-runner.ts";
import { agentKind, agentResumeArgs, sameAgentBackend } from "./agent-identity.ts";
import type { ModelInputObserver } from "./model-input-budget.ts";

export function agentTurnResult(message: Row, receipt?: Row) {
  return {
    text: String(message.content || ""),
    model: message.generation?.confirmed?.model || "",
    generation: message.generation,
    conversation: message.conversation,
    ...(receipt?.evidence ? { evidenceReceipt: receipt.evidence as Row } : {}),
  };
}

export type AgentTurnHost = {
  call(op: string, args?: Row): Promise<any>;
  /** Claims the agent for this request. False when it is preparing or running something else. */
  begin(requestId: string, modelRunId?: string): boolean | Promise<boolean>;
  /** Gives up a claim whose turn never started. */
  abandon(requestId: string): void;
  /**
   * Sends one turn and resolves with the final answer once the agent has completed it.
   * `visible` turns appear in the chat panel; others only mark the agent as busy.
   */
  turn(
    requestId: string,
    args: { text: string; modelRunId?: string; userQuestion?: string; contextRecord?: Row; context?: Row; purpose: string; visible: boolean; providerPrepared?: boolean; onProviderAdopted?: () => void; cwd?: string; generation?: GenerationConfig; generationSelection?: GenerationConfig; configurationSource?: string; inputObserver?: ModelInputObserver },
  ): Promise<{ text: string; model: string; generation?: GenerationAudit; conversation?: ModelConversation; evidenceReceipt?: Row }>;
  /** Asks the turn of this request to stop. */
  interrupt(requestId: string): Promise<void>;
  /** Keeps the user from sending or reconnecting while the conversation is switched back. */
  control<T>(action: () => Promise<T>): Promise<T>;
  /** The conversation the user's chat continues in ("" when none could be established). */
  conversation(threadId: string): void;
  notice(message: string): void;
  connectionMode(): string;
  selectedAgentKind?(): string;
  sessionRetention?(): SessionRetention;
};

function describe(error: unknown) {
  return typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : "未知错误";
}
function conversationId(result: Row | undefined) {
  const id = result?.conversation?.threadId || result?.thread?.id || result?.sessionId || result?.threadId;
  return typeof id === "string" ? id : "";
}

function retention(value: unknown, fallback: SessionRetention = "retained"): SessionRetention {
  if (value === undefined || value === null || value === "") return fallback;
  if (value === "retained" || value === "temporary") return value;
  throw new ModelError("config", "会话保留方式无效，问题尚未发送。");
}

/** Reads only returned identity/metadata. A requested flag alone cannot confirm retention. */
export function agentConversation(result: Row, policy: SessionRetention = "retained"): ModelConversation | undefined {
  const id = conversationId(result);
  // eslint-disable-next-line no-control-regex -- Returned conversation identifiers must not contain control characters.
  if (!id || /[\u0000-\u001f]/.test(id)) return;
  const saved = result.conversation || {};
  const nested = result.conversation && typeof result.conversation === "object";
  const actual = nested ? saved.ephemeral : result.thread?.ephemeral ?? result.ephemeral ?? result.threadEphemeral;
  const confirmed = typeof actual === "boolean"
    ? actual ? "temporary" : "retained"
    : ["retained", "temporary"].includes(nested ? saved.confirmedRetention : result.threadRetention)
      ? nested ? saved.confirmedRetention : result.threadRetention : null;
  const adapter = saved.adapter || result.adapter || "app-server";
  if (!["app-server", "acp", "claude-cli"].includes(adapter)) return;
  const title = nested ? saved.title : result.thread?.name || result.threadTitle;
  const requestedTitle = nested ? saved.requestedTitle : result.threadRequestedTitle;
  return {
    adapter, threadId: id,
    agentKind: agentKind({ ...result, ...saved, adapter }),
    ...(typeof (saved.backendInstance || result.backendInstance) === "string" ? { backendInstance: saved.backendInstance || result.backendInstance } : {}),
    retention: retention(nested ? saved.retention : result.threadRetentionRequested, policy),
    confirmedRetention: adapter !== "acp" ? confirmed : null,
    ephemeral: adapter !== "acp" && typeof actual === "boolean" ? actual : null,
    ...(typeof (saved.codexHome || result.codexHome) === "string" ? { codexHome: saved.codexHome || result.codexHome } : {}),
    ...(typeof (saved.cwd || result.thread?.cwd || result.cwd) === "string" ? { cwd: saved.cwd || result.thread?.cwd || result.cwd } : {}),
    ...(typeof (saved.requestedCwd || result.requestedCwd) === "string" ? { requestedCwd: saved.requestedCwd || result.requestedCwd } : {}),
    ...(typeof (saved.connectionDefaultCwd || result.connectionDefaultCwd || result.defaultCwd) === "string" ? { connectionDefaultCwd: saved.connectionDefaultCwd || result.connectionDefaultCwd || result.defaultCwd } : {}),
    ...(typeof saved.cwdConfirmed === "boolean" || typeof result.cwdConfirmed === "boolean" || typeof result.thread?.cwd === "string" ? { cwdConfirmed: saved.cwdConfirmed === true || result.cwdConfirmed === true || typeof result.thread?.cwd === "string" } : {}),
    ...(typeof (saved.cwdSource || result.cwdSource) === "string" ? { cwdSource: saved.cwdSource || result.cwdSource } : {}),
    ...(typeof title === "string" && title ? { title } : {}),
    ...(typeof requestedTitle === "string" && requestedTitle ? { requestedTitle } : {}),
    titleConfirmed: nested ? saved.titleConfirmed === true : result.threadTitleConfirmed === true || Boolean(result.thread?.name),
    ...(typeof saved.titleError === "string" && saved.titleError ? { titleError: saved.titleError } : {}),
    ...(typeof saved.resumeConfirmed === "boolean" ? { resumeConfirmed: saved.resumeConfirmed } : {}),
    ...(typeof (saved.identityConfirmed ?? result.identityConfirmed) === "boolean" ? { identityConfirmed: saved.identityConfirmed ?? result.identityConfirmed } : {}),
  };
}

export function newAgentSessionArgs(adapter: string | undefined, policy: SessionRetention, title?: string, cwd?: string): Row {
  if (adapter === "acp") {
    if (policy === "temporary") throw new ModelError("config", "当前 ACP 适配器未声明临时会话能力，问题尚未发送。请使用保留会话。");
    return cwd ? { cwd } : {};
  }
  return { retention: policy, ephemeral: policy === "temporary", ...(title ? { title } : {}), ...(cwd ? { cwd } : {}) };
}
/** Whether the agent can go back to an earlier conversation. */
export function canResume(state: Row) {
  return (
    state?.adapter !== "acp" ||
    state?.capabilities?.agentCapabilities?.loadSession === true
  );
}

export function createAgentSession(host: AgentTurnHost): AgentSession {
  /** Requests between the start and the end of `run`. */
  const active = new Set<string>();
  const cancelled = new Set<string>();
  /** Requests whose turn has been handed to the shell and may be interrupted. */
  const running = new Map<string, string>();
  let lastNotice = { text: "", at: 0 };
  function notice(text: string) {
    const now = Date.now();
    // A batch repeats the same situation for every paper; say it once.
    if (text === lastNotice.text && now - lastNotice.at < 60_000) return;
    lastNotice = { text, at: now };
    host.notice(text);
  }
  function stopIfCancelled(requestId: string) {
    if (cancelled.has(requestId)) throw new ModelError("cancelled", "已取消。");
  }

  /** Puts the agent back on the user's conversation after a request ran in its own. */
  async function restore(previous: string, state: Row) {
    let resumeFailure = "";
    if (previous && canResume(state)) {
      try {
        await host.call("agent.resume", agentResumeArgs(state, previous));
        host.conversation(previous);
        return;
      } catch (error) {
        resumeFailure = describe(error);
      }
    }
    try {
      // A clean conversation, so that the user's next question does not continue the request's.
      const started = await host.call("agent.new", newAgentSessionArgs(state.adapter, state.adapter === "acp" ? "retained" : retention(host.sessionRetention?.()), undefined, state.conversation?.cwd || state.cwd));
      host.conversation(conversationId(started));
      if (resumeFailure)
        notice(
          `后台任务结束后未能回到之前的对话（${resumeFailure}），已开始新的对话；面板中的记录仍然保留。`,
        );
      else if (previous)
        notice(
          "此 Agent 不支持恢复会话：后台任务结束后已开始新的对话，之前对话的上下文不再延续；面板中的记录仍然保留。",
        );
    } catch (error) {
      host.conversation("");
      notice(
        `后台任务结束后未能切换回对话会话（${describe(error)}）。请在 Agent 面板新建会话或重新连接后再提问。`,
      );
    }
  }

  return {
    async option() {
      let state: Row = { connected: false };
      try {
        state = await host.call("agent.state");
      } catch {
        // Reported as not connected.
      }
      const selected = host.selectedAgentKind?.();
      const changed = selected && selected !== agentKind(state);
      const option = agentRouteOption(changed || !state.connected && selected
        ? { connected: false, agentKind: selected, ...(selected === "claude-code" ? { adapter: "claude-cli" } : {}) } : state, host.connectionMode());
      if (changed && state.connected) option.reason = "执行 Agent 的选择已更新，请连接所选 Agent 后开始新任务。";
      if (state.connected && host.selectedAgentKind?.() && host.selectedAgentKind() !== agentKind(state)) {
        option.ready = false;
        option.reason = "执行 Agent 的选择已更新，请连接所选 Agent 后开始新任务。";
      }
      if (option.ready && !canResume(state))
        option.costNote +=
          " 此 Agent 不支持恢复会话：后台任务运行后，当前对话的上下文不再延续。";
      return option;
    },
    async run(request: ModelRequest, requestId: string, toolTurn?: BusinessToolTurn, inputObserver?: ModelInputObserver): Promise<ModelResult> {
      if (toolTurn && (toolTurn.runId !== requestId || !Number.isInteger(toolTurn.round) || toolTurn.round < 0 ||
          !request.businessTools || !Number.isInteger(request.businessTools.maxCalls) || request.businessTools.maxCalls < 1 || request.businessTools.maxCalls > 32 || toolTurn.round > request.businessTools.maxCalls ||
          (request as ModelRequest & { nativeToolBinding?: unknown }).nativeToolBinding))
        throw new ModelError("config", "业务工具回合身份或预算无效，问题尚未发送。");
      // Later text turns must not reuse immutable reading attempts or terminal event gates.
      const operationId = toolTurn?.round ? crypto.randomUUID() : requestId;
      if (!await host.begin(operationId, requestId))
        throw new ModelError(
          "busy",
          "Agent 正在准备或执行其他任务，请等待结束后再试。",
          true,
        );
      const started = Date.now();
      let claimed = true;
      let conversation: ModelConversation | undefined;
      active.add(requestId);
      try {
        const state: Row = await host.call("agent.state");
        const nativeToolBinding = (request as ModelRequest & { nativeToolBinding?: { workspaceId: string; runId: string } }).nativeToolBinding;
        const nativeVisibleSession = Boolean(nativeToolBinding && (request as ModelRequest & { nativeVisibleSession?: boolean }).nativeVisibleSession && request.conversation === "current" && request.contextRecord?.freshBusinessSession === true && request.contextRecord?.sessionId);
        const textVisibleSession = Boolean(toolTurn?.round === 0 && request.businessTools && request.conversation === "current" && request.contextRecord?.freshBusinessSession === true && request.contextRecord?.sessionId);
        const preparedVisibleSession = nativeVisibleSession || textVisibleSession;
        stopIfCancelled(requestId);
        if (request.route.kind === "agent" &&
          ((request.route.agentKind && request.route.agentKind !== agentKind(state)) ||
           (request.route.adapter && request.route.adapter !== state.adapter) ||
           (request.route.backendInstance && request.route.backendInstance !== state.backendInstance)))
          throw new ModelError("config", "任务启动后执行 Agent 已变化。请重新确认当前选择再开始任务。");
        if (request.route.kind === "agent" && !request.route.agentKind && host.selectedAgentKind?.() && host.selectedAgentKind() !== agentKind(state))
          throw new ModelError("not-ready", "请先连接当前选择的执行 Agent，再开始新任务。");
        const option = agentRouteOption(state, host.connectionMode());
        if (!option.ready)
          throw new ModelError(
            state?.turnId ? "busy" : "not-ready",
            option.reason || "Agent 尚未就绪。",
            Boolean(state?.turnId),
          );
        if (request.taskSession && request.conversation === "current")
          throw new ModelError("config", "后台任务会话不能同时使用当前阅读对话，问题尚未发送。");
        const fresh = request.conversation !== "current" || preparedVisibleSession;
        const previous = typeof state.threadId === "string" ? state.threadId : "";
        const policy = retention(request.taskSession?.retention, state.adapter === "acp" ? "retained" : retention(host.sessionRetention?.()));
        const saved = request.taskSession?.threadId;
        if (saved && !sameAgentBackend(request.taskSession, state))
          throw Object.assign(new ModelError("config", "保存的任务会话与当前连接方式不同，请连接原后端继续，或另行开始总结。"), {
            conversation: { ...request.taskSession, adapter: request.taskSession?.adapter || "app-server", threadId: saved, retention: policy, confirmedRetention: null },
          });
        // eslint-disable-next-line no-control-regex -- Stored identifiers are checked before any conversation is resumed.
        if (saved && (policy === "temporary" || /[\u0000-\u001f]/.test(saved)))
          throw new ModelError("config", "临时会话不能作为可恢复任务继续，问题尚未发送。");
        if (saved && !canResume(state))
          throw new ModelError("config", "当前 Agent 未声明会话恢复能力，问题尚未发送。");
        if (saved) conversation = {
          ...request.taskSession,
          adapter: state.adapter || "app-server", agentKind: agentKind(state), backendInstance: state.backendInstance, threadId: saved,
          retention: policy, confirmedRetention: null, resumeConfirmed: false,
          ...(request.taskSession?.title ? { requestedTitle: request.taskSession.title } : {}),
        };
        let switched = false;
        let visibleProviderAdopted = false;
        let answer: { text: string; model: string; generation?: GenerationAudit; conversation?: ModelConversation; evidenceReceipt?: Row };
        try {
          if (fresh) {
            let response: Row;
            try {
              response = await host.call(saved ? "agent.resume" : "agent.new", saved
                ? agentResumeArgs(request.taskSession, saved)
                : { ...newAgentSessionArgs(state.adapter, policy, request.taskSession?.title, request.taskSession?.cwd || request.cwd), ...(nativeToolBinding ? { businessTools: nativeToolBinding } : {}) });
            } catch (problem) {
              if (nativeToolBinding && String(problem).includes("[business-tools-unavailable]")) throw Object.assign(new ModelError("config", String(problem)), { nativeRegistrationRejected: true });
              throw problem;
            }
            switched = true;
            conversation = agentConversation({ adapter: state.adapter, agentKind: state.agentKind, backendInstance: state.backendInstance, ...response }, policy);
            if (!conversation || saved && conversation.threadId !== saved)
              throw new ModelError("config", "模型未返回匹配的真实会话身份，问题尚未发送。");
            if (!saved && (nativeToolBinding || preparedVisibleSession) && conversation.threadId === previous)
              throw new ModelError("config", "Agent 返回了此前会话的标识，业务任务尚未发送。");
            if (saved && state.adapter !== "claude-cli") conversation.resumeConfirmed = true;
            if (saved && conversation.confirmedRetention === "temporary")
              throw new ModelError("config", "该会话实际为临时会话，不能作为保留任务继续，问题尚未发送。");
            if (!saved && conversation.confirmedRetention && conversation.confirmedRetention !== policy)
              throw new ModelError("config", "模型没有按选择的方式创建会话，问题尚未发送。");
          } else conversation = agentConversation(state, policy);
          stopIfCancelled(requestId);
          running.set(requestId, operationId);
          // From here the shell owns the claim: it releases it when the turn ends.
          claimed = false;
          answer = await host.turn(operationId, {
            text: request.prompt,
            modelRunId: requestId,
            userQuestion: request.userQuestion,
            contextRecord: request.contextRecord,
            context: request.context,
            purpose: request.purpose,
            visible: !fresh || preparedVisibleSession,
            ...(preparedVisibleSession ? { providerPrepared: true, onProviderAdopted: () => { visibleProviderAdopted = true; } } : {}),
            ...((request.taskSession?.cwd || request.cwd) ? { cwd: request.taskSession?.cwd || request.cwd } : {}),
            generation: {
              model: request.model, reasoningEffort: request.reasoningEffort,
              timeoutSeconds: request.timeoutSeconds, temperature: request.temperature,
              maxTokens: request.maxTokens,
            },
            configurationSource: request.configurationSource,
            generationSelection: request.generationSelection,
            inputObserver,
          });
          conversation = answer.conversation || conversation;
        } finally {
          running.delete(requestId);
          if (switched) {
            // The claim may still be held when the turn never started.
            if (claimed) {
              host.abandon(operationId);
              claimed = false;
            }
            await host.control(async () => {
              try { if (nativeToolBinding) await host.call("agent.business.clear", nativeToolBinding); }
              finally {
                if (preparedVisibleSession && visibleProviderAdopted && conversation) host.conversation(conversation.threadId);
                else await restore(previous, state);
              }
            });
          }
        }
        stopIfCancelled(requestId);
        if (!answer.text.trim())
          throw new ModelError("service", "Agent 没有返回内容。", true);
        return {
          text: answer.text,
          route: "agent",
          model: answer.model || "",
          // The agent protocol does not report an output limit.
          truncated: false,
          usage: null,
          elapsedMs: Date.now() - started,
          ...(answer.generation ? { generation: answer.generation } : {}),
          ...(conversation ? { conversation } : {}),
          ...(answer.evidenceReceipt ? { evidenceReceipt: answer.evidenceReceipt } : {}),
        };
      } catch (failure) {
        const error = cancelled.has(requestId) ? new ModelError("cancelled", "已取消。")
          : failure instanceof ModelError ? failure : new ModelError("unknown", describe(failure));
        const confirmedFailureConversation = (failure as { conversation?: ModelConversation } | undefined)?.conversation;
        if (confirmedFailureConversation) error.conversation = confirmedFailureConversation;
        else if (conversation && !error.conversation) error.conversation = conversation;
        if ((failure as { generation?: GenerationAudit } | undefined)?.generation) Object.assign(error, { generation: (failure as { generation: GenerationAudit }).generation });
        throw error;
      } finally {
        if (claimed) host.abandon(operationId);
        active.delete(requestId);
        cancelled.delete(requestId);
      }
    },
    async cancel(requestId: string) {
      // Stopping a request that is not running must not affect a later one with its id.
      if (!active.has(requestId)) return;
      cancelled.add(requestId);
      const operationId = running.get(requestId);
      if (operationId) await host.interrupt(operationId);
    },
  };
}
