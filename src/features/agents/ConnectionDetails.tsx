import { useState } from "react";
import type { Row } from "../../shared/api";
import { scrubSecrets } from "../settings/diagnostics-report";
import { agentConnectionDisplay, modelDirectoryLabel } from "../../shared/agent-connection-display";

export default function ConnectionDetails({ state }: { state: Row }) {
  const [copied, setCopied] = useState(false);
  const name = state.agentKind === "claude-code" || state.adapter === "claude-cli" ? "Claude Code" : state.adapter === "acp" ? "ACP Agent" : "Codex";
  const retained = state.conversation?.confirmedRetention || state.threadRetention;
  const display = agentConnectionDisplay(state);
  return <section className="agent-connection-description" aria-label="连接说明">
    <h4>连接说明</h4>
    <dl>
      <div><dt>执行 Agent</dt><dd>{name}</dd></div>
      <div><dt>连接状态</dt><dd>{state.connected !== true ? "尚未连接" : state.inferenceReady === true ? "已连接，可以提问" : "已连接，使用条件尚未确认"}</dd></div>
      <div><dt>连接类型</dt><dd>{display.connectionType}</dd></div>
      <div><dt>默认供应商</dt><dd>{display.defaultProvider}</dd></div>
      <div><dt>费用与额度</dt><dd>{display.costStatus}</dd></div>
      <div><dt>程序版本</dt><dd>{state.commandVersion || "尚未读取"}</dd></div>
      <div><dt>连接报告模型</dt><dd>{state.model || "未报告"}</dd></div>
      <div><dt>会话保留</dt><dd>{!state.threadId ? "—" : retained === "retained" ? "保留会话" : retained === "temporary" ? "临时会话" : "等待 Agent 确认"}</dd></div>
      <div><dt>可选模型</dt><dd>{Array.isArray(state.models) && state.models.length ? `${state.models.length} 项连接报告的选项` : "尚未取得模型选项"}</dd></div>
    </dl>
    {Array.isArray(state.models) && state.models.length > 0 && <details>
      <summary>{state.connected === true ? "连接报告的模型 ID" : "已有模型目录（当前未连接）"}</summary>
      <p>目录选项不代表调用成功、默认供应商身份或费用来源已确认。</p>
      <ul>{state.models.map((entry: Row, index: number) => {
        if (!entry || typeof entry !== "object") return null;
        const model = entry.model || entry.id || entry.modelId;
        return typeof model === "string" && model ? <li key={index}>{modelDirectoryLabel(entry, model)}</li> : null;
      })}</ul>
    </details>}
    {state.adapter === "claude-cli" && <p>Claude Code 沿用自己的登录与提供方。CLI 别名代表程序接受的选择；实际可用型号由账户和回答结果确认。</p>}
    <button type="button" onClick={() => void navigator.clipboard.writeText(scrubSecrets(JSON.stringify(state, null, 2))).then(() => setCopied(true))}>{copied ? "已复制排查记录" : "复制排查记录"}</button>
  </section>;
}
