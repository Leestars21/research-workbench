import type { Row } from "../../shared/api";
export type AgentOperation = {
  id: string;
  feedbackScope: string;
  /** `model`: a request made through `host.models`, reported by its caller, not in the chat. */
  purpose: "normal" | "skill" | "model";
  adapter: string;
  stage: "preparing" | "sending" | "running";
  threadId?: string;
  turnId?: string;
  cancelRequested: boolean;
  outputClosed: boolean;
  pending: Row[];
  pendingSize: number;
  overflow: boolean;
  text: string;
  retryOffset?: number;
  retryPending?: boolean;
  retryStarted?: string | true;
  answerItemId?: string;
  retiredItems?: Set<string>;
  seenEvents: Set<string>;
};
export function agentEventIdentity(event: Row) {
  return {
    operationId: event.uiOperationId || event.params?.uiOperationId,
    threadId:
      event.threadId ||
      event.sessionId ||
      event.params?.threadId ||
      event.params?.sessionId,
    turnId: event.turnId || event.params?.turnId || event.params?.turn?.id,
  };
}
export function scopedAgentEvent(event: Row) {
  return (
    ["delta", "progress", "reasoning", "reasoning/delta", "completed", "error", "approval", "approvalResolved", "usage"].includes(
      event.kind,
    ) ||
    (event.kind === "item" &&
      (["item/started", "item/completed", "item/reasoning/summaryTextDelta", "thread/tokenUsage/updated"].includes(event.method) ||
        event.method === "session/update" && ["tool_call", "tool_call_update", "usage_update"].includes(event.params?.update?.sessionUpdate)))
  );
}
function incrementalAgentEvent(event: Row) {
  return ["delta", "progress", "reasoning", "reasoning/delta", "approval", "item"].includes(event.kind);
}
export function isAgentRetry(event: Row) {
  return event.kind === "error" && (event.willRetry === true || event.params?.willRetry === true);
}

export function unscopedAgentFailure(event: Row) {
  const identity = agentEventIdentity(event);
  return event.kind === "error" && !isAgentRetry(event) && !identity.operationId && !identity.threadId && !identity.turnId;
}

/** Called only after the gate accepts an event, including buffered replay. */
export function retryState(owner: AgentOperation, event: Row): boolean | undefined {
  if (owner.cancelRequested || owner.outputClosed || event.kind === "completed") return false;
  if (event.kind === "error") return isAgentRetry(event);
  if (event.kind === "delta" && (event.text || event.delta || event.params?.delta)) return false;
  if (event.kind === "item" && event.method === "item/completed" &&
      event.params?.item?.type === "agentMessage" && event.params.item.text) return false;
  if (event.kind === "reasoning/delta" && (event.summary || event.params?.delta)) return false;
}

export function retryVisible(retry: AgentOperation | undefined, current: AgentOperation | undefined,
  scope: string, messageOperation: string | undefined, busy: boolean) {
  return Boolean(busy && retry && retry === current && retry.feedbackScope === scope &&
    retry.id === messageOperation && !retry.cancelRequested && !retry.outputClosed);
}

export class AgentOperationGate {
  owner: AgentOperation | undefined;
  begin(id: string, purpose: AgentOperation["purpose"], adapter: string, feedbackScope = "") {
    if (this.owner) return;
    return (this.owner = {
      id,
      purpose,
      feedbackScope,
      adapter,
      stage: "preparing",
      cancelRequested: false,
      outputClosed: false,
      pending: [],
      pendingSize: 0,
      overflow: false,
      text: "",
      seenEvents: new Set(),
    });
  }
  owns(id: string) {
    return this.owner?.id === id;
  }
  freezeOutput(id: string) {
    if (this.owns(id)) this.owner!.outputClosed = true;
  }
  ensure(id: string) {
    if (!this.owns(id)) throw Error("当前 Agent 操作已取消或被替换。");
    return this.owner!;
  }
  sending(id: string) {
    this.ensure(id).stage = "sending";
  }
  configure(id: string, adapter: string) {
    this.ensure(id).adapter = adapter;
  }
  matches(event: Row) {
    const owner = this.owner;
    if (!owner || owner.stage !== "running") return false;
    if (event.adapter && event.adapter !== owner.adapter) return false;
    const identity = agentEventIdentity(event);
    if (identity.operationId && identity.operationId !== owner.id) return false;
    if (owner.adapter === "acp")
      return (
        identity.operationId === owner.id &&
        identity.threadId === owner.threadId
      );
    return (
      identity.threadId === owner.threadId && identity.turnId === owner.turnId
    );
  }
  receive(event: Row): "ignore" | "buffer" | "accept" {
    const owner = this.owner;
    if (!owner || !scopedAgentEvent(event) || owner.stage === "preparing")
      return "ignore";
    if (event.adapter && event.adapter !== owner.adapter) return "ignore";
    if ((owner.cancelRequested || owner.outputClosed) && incrementalAgentEvent(event)) return "ignore";
    const eventId = event.eventId || (event.eventSequence !== undefined ? `${event.connectionGeneration ?? ""}:${event.eventSequence}` : "");
    if (eventId) {
      if (owner.seenEvents.has(String(eventId))) return "ignore";
      owner.seenEvents.add(String(eventId));
      if (owner.seenEvents.size > 10_000) owner.seenEvents.delete(owner.seenEvents.values().next().value!);
    }
    if (owner.stage === "running")
      return this.matches(event) ? "accept" : "ignore";
    const identity = agentEventIdentity(event);
    if (identity.operationId && identity.operationId !== owner.id)
      return "ignore";
    if (
      owner.adapter === "acp"
        ? identity.operationId !== owner.id || !identity.threadId
        : !identity.threadId || !identity.turnId
    )
      return "ignore";
    const size = JSON.stringify(event).length;
    if (owner.pending.length >= 512 || owner.pendingSize + size > 2_000_000) {
      owner.overflow = true;
      return "ignore";
    }
    owner.pending.push(event);
    owner.pendingSize += size;
    return "buffer";
  }
  bind(id: string, response: Row) {
    const owner = this.ensure(id);
    if (owner.stage !== "sending") throw Error("Agent 发送阶段与回执不匹配。");
    const threadId =
      response.threadId || response.thread?.id || response.sessionId;
    const turnId = response.turnId || response.turn?.id;
    if (
      !threadId ||
      (response.uiOperationId && response.uiOperationId !== id) ||
      (owner.adapter !== "acp" && !turnId) ||
      (owner.adapter === "acp" && response.uiOperationId !== id)
    )
      throw Error("Agent 未返回可关联的会话/轮次身份，结果未归入当前操作。");
    owner.threadId = threadId;
    owner.turnId = turnId;
    owner.stage = "running";
    if (owner.overflow)
      throw Error("Agent 身份确认前的事件超过缓冲上限，结果未被标记为完成。");
    const accepted = owner.pending.filter((event) => this.matches(event) && (!(owner.cancelRequested || owner.outputClosed) || !incrementalAgentEvent(event)));
    owner.pending = [];
    owner.pendingSize = 0;
    return accepted;
  }
  cancel(id: string) {
    this.ensure(id).cancelRequested = true;
  }
  release(id: string) {
    if (!this.owns(id)) return false;
    this.owner = undefined;
    return true;
  }
}

const stringId = (value: unknown) => typeof value === "string" && value ? value : undefined;
const nonempty = (...values: unknown[]): string | undefined => values.find((value): value is string => typeof value === "string" && value.length > 0);
const rejected = () => ({ accepted: false });

export function reduceAgentEvent(owner: AgentOperation, event: Row): { accepted: boolean; text?: string; retry?: boolean } {
  // Cancellation/freeze/release already clear the UI retry owner explicitly.
  if (owner.cancelRequested || owner.outputClosed)
    return event.kind === "completed" ? { accepted: true, retry: false } : rejected();
  const item = event.kind === "item" ? event.params?.item : undefined;
  const explicitId = stringId(item?.id) || stringId(event.params?.itemId) || stringId(event.itemId);
  // Apply this to all event kinds, not only text: stale errors and activity are stale too.
  if (explicitId && owner.retiredItems?.has(explicitId)) return rejected();
  const answerItem = item?.type === "agentMessage" ? item : undefined;
  const started = answerItem && event.method === "item/started";
  const snapshot = answerItem && event.method === "item/completed" ? nonempty(item.text) : undefined;
  const delta = event.kind === "delta" ? nonempty(event.text, event.delta, event.params?.delta) : undefined;
  const boundaryId = typeof owner.retryStarted === "string" ? owner.retryStarted : undefined;
  if ((started || snapshot || delta) && owner.retryPending && boundaryId && explicitId && explicitId !== boundaryId)
    return rejected();

  if (event.kind === "error") {
    const retry = event.willRetry === true || event.params?.willRetry === true;
    if (retry) {
      owner.retryOffset = owner.text.length;
      owner.retryStarted = undefined;
      owner.retryPending = true;
    } else owner.retryPending = false;
    return { accepted: true, retry };
  }
  if (event.kind === "completed") {
    owner.retryPending = false;
    return { accepted: true, retry: false };
  }

  if (started) {
    if (!explicitId) return { accepted: true }; // Missing identity cannot assert restart.
    if (owner.retryPending) {
      if (owner.answerItemId && explicitId !== owner.answerItemId)
        (owner.retiredItems ??= new Set()).add(owner.answerItemId);
      owner.answerItemId = explicitId;
      owner.retryStarted = explicitId;
    } else {
      // Identified resume left the prefix in canonical text. A delayed started
      // packet with the same id cannot reinterpret that resume as a restart.
      if (owner.retryOffset !== undefined && explicitId === owner.answerItemId) return rejected();
      owner.answerItemId = explicitId;
    }
    return { accepted: true };
  }
  if (!snapshot && !delta) return { accepted: true };

  const id = explicitId || boundaryId;
  const changed = Boolean(id && owner.answerItemId && id !== owner.answerItemId);
  // An old completion arriving after the retry notice is not evidence of
  // recovery. Require a started boundary, same-item delta, or new-item id.
  if (snapshot && owner.retryPending && !boundaryId &&
      (!explicitId || explicitId === owner.answerItemId)) return rejected();
  const fresh = owner.retryPending && (Boolean(boundaryId) || changed);
  if (fresh) {
    if (changed && owner.answerItemId) (owner.retiredItems ??= new Set()).add(owner.answerItemId);
    owner.text = "";
    owner.retryOffset = undefined;
  }
  if (snapshot) {
    owner.text = snapshot;
    owner.retryOffset = undefined;
  } else owner.text += delta;
  if (id) owner.answerItemId = id;

  // Without identity/boundary, preserve canonical text and the isolated
  // preview but leave retry visible; a transport-resume packet is ambiguous.
  const recovered = !owner.retryPending || Boolean(id);
  if (recovered) {
    owner.retryPending = false;
    owner.retryStarted = undefined;
  }
  return { accepted: true, text: owner.text.slice(owner.retryOffset ?? 0),
    ...(recovered ? { retry: false } : {}) };
}

// Retain the original stream-test/public helper. App must not call both.
export function agentAnswerUpdate(owner: AgentOperation, event: Row): string | undefined {
  return reduceAgentEvent(owner, event).text;
}
