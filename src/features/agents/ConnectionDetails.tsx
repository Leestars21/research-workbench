import { useState } from "react";
import type { Row } from "../../shared/api";
import { scrubSecrets } from "../settings/diagnostics-report";

export default function ConnectionDetails({ state }: { state: Row }) {
  const [copied, setCopied] = useState(false);
  const name = state.agentKind === "claude-code" || state.adapter === "claude-cli" ? "Claude Code" : state.adapter === "acp" ? "ACP Agent" : "Codex";
  const retained = state.conversation?.confirmedRetention || state.threadRetention;
  return <section className="agent-connection-description" aria-label="连接说明">
    <h4>连接说明</h4>
    <dl>
      <div><dt>执行 Agent</dt><dd>{name}</dd></div>
      <div><dt>连接状态</dt><dd>{state.connected !== true ? "尚未连接" : state.inferenceReady === true ? "已连接，可以提问" : "已连接，使用条件尚未确认"}</dd></div>
      <div><dt>程序版本</dt><dd>{state.commandVersion || "尚未读取"}</dd></div>
      <div><dt>实际模型</dt><dd title={state.model ? undefined : "连接未报告实际模型"}>{state.model || "—"}</dd></div>
      <div><dt>会话保留</dt><dd>{!state.threadId ? "—" : retained === "retained" ? "保留会话" : retained === "temporary" ? "临时会话" : "等待 Agent 确认"}</dd></div>
      <div><dt>可选模型</dt><dd>{Array.isArray(state.models) && state.models.length ? `${state.models.length} 项连接报告的选项` : "尚未取得模型选项"}</dd></div>
    </dl>
    {state.adapter === "claude-cli" && <p>Claude Code 沿用自己的登录与提供方。CLI 别名代表程序接受的选择；实际可用型号由账户和回答结果确认。</p>}
    <button type="button" onClick={() => void navigator.clipboard.writeText(scrubSecrets(JSON.stringify(state, null, 2))).then(() => setCopied(true))}>{copied ? "已复制排查记录" : "复制排查记录"}</button>
  </section>;
}
