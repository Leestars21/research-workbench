import type { Row } from "../../shared/api.ts";
import { ModelError, type ModelFailure } from "../../shared/contracts.ts";
import { notReadyReason, observeAgent, scrubSecrets } from "../settings/diagnostics-report.ts";

export type ConnectionAction = "connect" | "refresh" | "login" | "stop" | "approvals" | "diagnostics";
export type ConnectionIssue = {
  attempt: number;
  scope: "connection" | "request";
  message: string;
  category?: string;
  operationId?: string;
};
export type ConnectionStatus = {
  kind: "offline" | "connecting" | "blocked" | "ready" | "working" | "approval" | "failed";
  tone: "idle" | "loading" | "success" | "warning" | "error";
  title: string;
  detail: string;
  name: string;
  model: string;
  retention: string;
  actions: ConnectionAction[];
};

const knownAuthStates = new Set([
  "login_in_progress", "login_unverified_in_current_identity", "api_provider_not_enabled",
  "existing_cli_auth_unverified", "diagnostics_only", "login_required",
]);

/** Keep a backend error useful without putting a debug payload in the normal status area. */
export function connectionErrorText(message: string, category = ""): string {
  if (["agent_process_exited", "process_exited", "process-exit"].includes(category)) return "后台连接已结束，请重新连接。";
  if (category === "permission") return "当前运行身份没有所需访问权限，请查看连接诊断。";
  if (category === "network-tls") return "安全连接未能建立，请核对网络和证书环境。";
  if (category === "stdout_closed" || category === "connection_closed") return "连接通道已关闭，请重新连接。";
  const cleaned = scrubSecrets(message).trim();
  if (!cleaned || /^[\[{]/.test(cleaned)) return "尚未取得具体原因，请查看诊断详情。";
  return cleaned.length > 220 ? cleaned.slice(0, 220) + "…" : cleaned;
}

/** Preserve a safe native failure category; message text does not establish it. */
export function agentFailureFromEvent(event: Row): ModelError {
  const category: ModelFailure = ["auth", "quota", "config", "service", "timeout", "network"].includes(event.category) ? event.category : "unknown";
  return new ModelError(category, connectionErrorText(event.message || event.error?.message || event.error || "", event.category || event.errorType),
    ["quota", "service", "timeout", "network"].includes(category));
}

export function connectionAvailabilityReason(state: Row): string {
  const observed = observeAgent(state);
  if (observed.adapter === "claude-cli") {
    if (observed.authStatus === "login_required") return "Claude Code 尚未登录。请在自己的终端打开 Claude Code 完成登录，再刷新连接状态。";
    return connectionErrorText(state.message || state.authMessage || "Claude Code 的可用性尚未确认，请刷新状态或查看连接说明。");
  }
  if (observed.adapter === "acp") return "当前后端尚未确认可以提问。";
  if (observed.loginInProgress) return "登录流程还没有完成。";
  return knownAuthStates.has(observed.authStatus) ? notReadyReason(observed) : "当前连接的可用性尚未确认。";
}

/** A transport connection, permission to ask, and an active turn are separate facts. */
export function presentConnection(input: {
  state: Row;
  attempt: number;
  issue?: ConnectionIssue;
  busy?: boolean;
  controlling?: boolean;
  connecting?: boolean;
  stage?: string;
  approvalCount?: number;
  sendBlocked?: boolean;
}): ConnectionStatus {
  const state = input.state;
  const observed = observeAgent(state);
  const name = observed.agentKind === "claude-code" ? "Claude Code" : observed.adapter === "acp" ? "ACP Agent" : "Codex";
  const issue = input.issue?.attempt === input.attempt ? input.issue : undefined;
  const confirmedRetention = state.threadRetention ?? (typeof state.threadEphemeral === "boolean" ? state.threadEphemeral ? "temporary" : "retained" : null);
  const base = {
    name,
    model: observed.model || "—",
    retention: !state.threadId ? "—" : confirmedRetention === "retained" ? "保留会话" : confirmedRetention === "temporary" ? "临时会话" : "尚未确认",
  };
  const result = (kind: ConnectionStatus["kind"], tone: ConnectionStatus["tone"], title: string, detail: string, actions: ConnectionAction[]): ConnectionStatus => ({ ...base, kind, tone, title, detail, actions });

  if (input.connecting)
    return result("connecting", "loading", `正在连接 ${name}…`, "正在核对连接状态，请等待结果。", []);
  if ((input.approvalCount || observed.pendingApprovals) > 0)
    return result("approval", "warning", "等待你确认", "当前任务需要你的确认才能继续。", ["approvals"]);
  if (input.busy || state.turnId) {
    if (issue?.scope === "request")
      return result("working", "warning", "请求出现错误，正在确认任务状态", connectionErrorText(issue.message, issue.category), ["stop"]);
    if (input.controlling)
      return result("working", "loading", "正在核对连接或恢复会话", "请等待当前操作完成。", []);
    const title = input.stage === "preparing" ? "正在准备" : input.stage === "sending" ? "正在确认发送" : "正在回答";
    return result("working", "loading", title, "本次任务仍在进行。", ["stop"]);
  }
  if (!observed.connected) {
    if (issue?.scope === "connection")
      return result("failed", "error", `${name} 连接未完成`, connectionErrorText(issue.message, issue.category), ["connect", "diagnostics"]);
    return result("offline", "idle", `尚未连接 ${name}`, "连接后可以使用当前模型提问。", ["connect"]);
  }
  if (!observed.inferenceReady) {
    const reason = connectionAvailabilityReason(state);
    const login = observed.mode === "subscription" && observed.authStatus === "login_required" && !observed.runtimeHomeMismatch;
    return result("blocked", "warning", `已连接 ${name}，暂不能提问`, reason, login ? ["login", "refresh"] : ["refresh", "diagnostics"]);
  }
  if (input.sendBlocked)
    return result("blocked", "warning", `已连接 ${name}，请先处理保存状态`, "会话正在保存或有待处理的保存问题，处理后可以提问。", []);
  const detail = issue?.scope === "request" ? `上次请求未完成：${connectionErrorText(issue.message, issue.category)}` : "当前连接已就绪。";
  return result("ready", "success", `已连接 ${name}，可以开始提问`, detail, issue?.scope === "request" ? ["diagnostics"] : []);
}
