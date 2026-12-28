import type { Row } from "../../shared/api";
export type AgentOperation = {
  id: string;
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
export class AgentOperationGate {
  owner: AgentOperation | undefined;
  begin(id: string, purpose: AgentOperation["purpose"], adapter: string) {
    if (this.owner) return;
    return (this.owner = {
      id,
      purpose,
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
