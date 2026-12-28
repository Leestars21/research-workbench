import { StatusIndicator } from "../../shared/ui";
import type { ConnectionAction, ConnectionStatus } from "./connection-status";

const actionLabels: Record<ConnectionAction, string> = {
  connect: "连接", refresh: "刷新状态", login: "使用 ChatGPT 登录",
  stop: "停止当前任务", approvals: "查看确认请求", diagnostics: "查看连接诊断",
};

export function AgentConnectionStatus({ status, onAction }: {
  status: ConnectionStatus;
  onAction(action: ConnectionAction): void;
}) {
  return <section className="agent-readable-status" aria-label="连接状态" aria-live="polite">
    <StatusIndicator status={status.tone} label={status.title} />
    {(status.tone === "error" || status.tone === "warning") && <p className="agent-connection-reason">{status.detail}</p>}
    <dl className="agent-connection-facts">
      <div><dt>模型</dt><dd>{status.model}</dd></div>
      <div><dt>会话</dt><dd>{status.retention}</dd></div>
    </dl>
    {status.actions.length > 0 && <div className="toolbar">
      {status.actions.map(action => <button key={action} type="button" onClick={() => onAction(action)}>{actionLabels[action]}</button>)}
    </div>}
  </section>;
}
