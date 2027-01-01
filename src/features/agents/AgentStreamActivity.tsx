import { useEffect, useState } from "react";
import type { Row } from "../../shared/api.ts";
import {
  agentExecutionUsage,
  agentStreamDuration,
  agentStreamPhaseLabel,
  redactAgentExecutionText,
  sanitizeAgentStreamActivity,
  type AgentStreamActivityState,
} from "./agent-stream-activity.ts";
import { contextMeterView, executionSaveLabels, executionStageLabels, executionStatusLabels, executionSummary, type ContextMeterView, type ContextMeasuresView, type ExecutionView } from "./execution-view.ts";
import "./agent-stream-activity.css";

export type AgentStreamActivityProps = {
  status?: string;
  text?: string;
  activity?: AgentStreamActivityState;
  generation?: Row;
  usage?: Row;
  agentName?: string;
  now?: number;
  disclosed?: boolean;
};
const stateLabels: Record<string, string> = {
  completed: "执行已完成", failed: "调用失败", cancelled: "已取消", interrupted: "已中断",
  superseded: "此请求已被替换", partial: "部分完成",
};

function ContextMeterDetails({ meter }: { meter: ContextMeterView }) {
  const value = (count: number | undefined) => count === undefined ? "未知" : count.toLocaleString("zh-CN");
  const rows: [string, ContextMeasuresView | undefined][] = [["初始资料", meter.initial], ["历史", meter.history], ["规则", meter.rules], ["工具输出", meter.toolOutput], ["当前轮总输入", meter.currentInput], ["累计成功读取", meter.reads?.measures],
    ["模型输出", meter.modelOutput], ["本任务累计输入", meter.cumulativeInput], ["本任务累计输出", meter.cumulativeOutput]];
  return <div className="agent-context-meter">
    <div className="agent-context-meter-table" tabIndex={0} aria-label="上下文计量表，可横向滚动"><table>
      <caption>本次上下文供给</caption>
      <thead><tr><th scope="col">范围</th><th scope="col">UTF-8 字节</th><th scope="col">Unicode 字符</th><th scope="col">JavaScript 长度</th><th scope="col">估算 Token</th></tr></thead>
      <tbody>{rows.map(([label, measure]) => <tr key={label}><th scope="row">{label}</th><td>{value(measure?.utf8Bytes)}</td><td>{value(measure?.unicodeCharacters)}</td><td>{value(measure?.javascriptLength)}</td><td>{value(measure?.estimatedTokens)}</td></tr>)}</tbody>
    </table></div>
    <p>成功读取 {value(meter.reads?.successCount)} 次 · 独立读取 {value(meter.reads?.uniqueCount)} 次 · 重复读取 {value(meter.reads?.repeatedCount)} 次</p>
    {rows.some(([, measure]) => measure?.estimateMethod === "unicode-characters/4") && <p className="agent-stream-wait">Token 粗估按 Unicode 字符数 ÷ 4；真实用量以提供方回执为准。</p>}
    {meter.budget && <div className="agent-context-budget" aria-label="本任务预算结果">
      <p>本地预算：{({ ready: "允许发送", blocked: "发送前已阻止", cancelled: "取消后未发送" })[meter.budget.status]} · 第 {meter.budget.roundCount} / {meter.budget.limits.maxRounds} 轮</p>
      <p>当前轮 {value(meter.budget.currentInput.unicodeCharacters)} / {value(meter.budget.limits.roundInputCharacters)} Unicode 字符；本任务累计 {value(meter.budget.cumulativeInput.unicodeCharacters)} / {value(meter.budget.limits.taskInputCharacters)}。</p>
      <p>资料读取 {value(meter.budget.readCharacters ?? undefined)} / {value(meter.budget.limits.readCharacters)} Unicode 字符；原生线程输入用量 {value(meter.budget.nativeThreadInputTokens ?? undefined)} Token。</p>
      {meter.budget.capacityBasis !== "unavailable" && <p>为输出预留 {value(meter.budget.limits.outputReserveTokens ?? undefined)} Token，为后续工具回合预留 {value(meter.budget.limits.futureRoundReserveTokens ?? undefined)} Token；剩余本地估算 {value(meter.budget.remainingEstimatedTokens ?? undefined)} Token。</p>}
      <p className="agent-stream-wait">本任务累计量只记录本地实际发送；减少新输入不代表原生历史已压缩。</p>
      {meter.budget.reason && <p className="agent-stream-error" role="alert" tabIndex={0}>{meter.budget.reason}</p>}
    </div>}
  </div>;
}

function ExecutionDetails({ execution }: { execution: ExecutionView }) {
  const modelValue = (row: Row | undefined, key: string) => typeof row?.[key] === "string" && row[key] ? row[key] : "未知";
  const duration = (ms: number) => ms < 1000 ? `${Math.round(ms)} 毫秒` : agentStreamDuration(0, ms);
  return <div className="agent-execution-details">
    <ol className="agent-execution-stages" aria-label="本任务实际阶段">
      {execution.stages.map((entry, index) => <li key={`${entry.stage}:${entry.startedAt}:${index}`} data-status={entry.status}>
        <span>{executionStageLabels[entry.stage]}</span><span>{executionStatusLabels[entry.status]}</span>
        {entry.finishedAt !== undefined && <small>{duration(entry.finishedAt - entry.startedAt)}</small>}
      </li>)}
    </ol>
    <dl className="agent-stream-configuration">
      <dt>请求标识</dt><dd>{execution.requestId}</dd>
      {execution.preparationMs !== undefined && <><dt>准备耗时</dt><dd>{duration(execution.preparationMs)}</dd></>}
      {execution.firstResponseMs !== undefined && <><dt>首次可见响应</dt><dd>{duration(execution.firstResponseMs)}</dd></>}
      {execution.totalMs !== undefined && <><dt>总耗时</dt><dd>{duration(execution.totalMs)}</dd></>}
      {execution.failureStage && <><dt>失败阶段</dt><dd>{executionStageLabels[execution.failureStage]}</dd></>}
      <dt>运行保存</dt><dd>{executionSaveLabels[execution.save.status]}</dd>
    </dl>
    {execution.save.error && <p className="agent-stream-error" role="alert" tabIndex={0}>{execution.save.error}</p>}
    <div className="agent-execution-identities" aria-label="模型执行身份">
      {(["selected", "sent", "confirmed"] as const).map(key => <div key={key}>
        <strong>{({ selected: "用户选择", sent: "实际发送", confirmed: "CLI / 提供方确认" })[key]}</strong>
        <dl className="agent-stream-configuration">
          <dt>Agent</dt><dd>{modelValue(execution[key], "agentKind") === "未知" ? modelValue(execution[key], "agent") : modelValue(execution[key], "agentKind")}</dd>
          <dt>提供方</dt><dd>{modelValue(execution[key], "provider") === "未知" ? modelValue(execution[key], "providerId") : modelValue(execution[key], "provider")}</dd>
          <dt>模型</dt><dd>{modelValue(execution[key], "model")}</dd>
          <dt>推理强度</dt><dd>{modelValue(execution[key], "reasoningEffort")}</dd>
        </dl>
      </div>)}
    </div>
    {execution.contextMeter && <ContextMeterDetails meter={execution.contextMeter} />}
  </div>;
}

export function AgentStreamActivity({ status, text, activity, generation, usage, agentName = "Agent", now, disclosed }: AgentStreamActivityProps) {
  activity = sanitizeAgentStreamActivity(activity);
  const execution = activity?.execution;
  const meter = execution?.contextMeter || contextMeterView(activity?.contextMeter);
  const observedStatus = execution?.status || status || activity?.status;
  const [clock, setClock] = useState(() => now ?? Date.now());
  const active = observedStatus === "generating" || observedStatus === "running";
  useEffect(() => {
    if (!active || now !== undefined) return;
    setClock(Date.now());
    const timer = setInterval(() => setClock(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [active, activity?.startedAt, now]);
  const hasText = Boolean(text?.trim());
  const missingAnswer = text === undefined ? "这条执行记录未附回答正文" : "未获得回答";
  const events = activity?.events || [];
  const hasHistory = Boolean(events.length || activity?.milestones.length || activity?.summary?.trim());
  const audit = generation || activity?.generation;
  const counts = agentExecutionUsage(usage || activity?.usage || meter?.actualTokens);
  const state = stateLabels[status || activity?.status || ""] || "已记录的执行过程";
  if (!active && !hasHistory && !audit && !counts && !activity?.observability && !activity?.error && !execution && !meter) {
    if (hasText || !["failed", "cancelled", "interrupted"].includes(status || "")) return null;
    return <div className="agent-stream-empty" role="status"><p>{missingAnswer} · {state}</p></div>;
  }
  const currentTime = execution ? active ? now ?? clock : execution.updatedAt : activity?.finishedAt ?? now ?? clock;
  const waitingSeconds = activity ? Math.max(0, Math.floor((currentTime - activity.startedAt) / 1000)) : 0;
  const phase = hasText && active ? "receiving" : activity?.phase || "waiting";
  const label = execution ? executionSummary(execution) : active ? agentStreamPhaseLabel(phase).replace("Agent", agentName) : state;
  const lastEvent = events.at(-1);
  const requested = audit?.requested || {};
  const confirmed = audit?.confirmed || {};
  const modelValue = (value: unknown, fallback: string) => typeof value === "string" && value ? redactAgentExecutionText(value, 300) : fallback;
  const History = disclosed ? "div" : "details";
  return <section className="agent-stream-activity" aria-label="Agent 调用进度" data-phase={phase} data-status={observedStatus}>
    <div className="agent-stream-current" role="status" aria-live={active ? "polite" : "off"}>
      {active && <span className="agent-stream-dot" aria-hidden="true" />}
      <span>{label}</span>
      {activity && <small>{agentStreamDuration(execution?.startedAt ?? activity.startedAt, currentTime)}</small>}
      {hasText && active && <small>已收到 {text!.length} 字</small>}
    </div>
    {execution && execution.save.status !== "not-started" && <p className="agent-execution-save" data-status={execution.save.status} role="status">{executionSaveLabels[execution.save.status]}</p>}
    {active && lastEvent && lastEvent.kind !== "progress" && <p className="agent-stream-latest">{lastEvent.label}{lastEvent.detail ? ` · ${lastEvent.detail}` : ""}</p>}
    {!active && !hasText && ["failed", "cancelled", "interrupted"].includes(status || activity?.status || "") && <p>{missingAnswer}</p>}
    {activity?.error && <p className="agent-stream-error" role="alert" tabIndex={0}>{redactAgentExecutionText(activity.error, 12000)}</p>}
    {active && !hasText && waitingSeconds >= 30 && <p className="agent-stream-wait">尚未收到回答正文，可以继续等待或点击“停止”。</p>}
    {activity?.observability && <p className="agent-stream-wait">{redactAgentExecutionText(activity.observability, 500)}</p>}
    {Boolean(activity?.summary?.trim()) && <details className="agent-stream-summary">
      <summary>{agentName} 的处理说明</summary>
      {activity!.summaryExcerpted && <small>说明较长，仅显示最近收到的内容。</small>}
      <div>{redactAgentExecutionText(activity!.summary!, 12000)}</div>
    </details>}
    {(hasHistory || audit || counts || execution || meter) && <History className="agent-stream-history">
      {!disclosed && <summary>执行详情{events.length ? ` · ${activity?.eventCount || events.length} 条事件` : ""}</summary>}
      {execution && <ExecutionDetails execution={execution} />}
      {!execution && meter && <ContextMeterDetails meter={meter} />}
      {audit && !execution && <dl className="agent-stream-configuration">
        <dt>请求模型</dt><dd>{modelValue(requested.model, "后端默认，未取得明确标识")}</dd>
        <dt>请求推理强度</dt><dd>{modelValue(requested.reasoningEffort, "未记录")}</dd>
        <dt>后端确认模型</dt><dd>{modelValue(confirmed.model, "未独立核实")}</dd>
        <dt>后端确认推理强度</dt><dd>{modelValue(confirmed.reasoningEffort, "未独立核实")}</dd>
      </dl>}
      {counts && <p className="agent-stream-usage">后端返回用量：{[
        counts.promptTokens !== undefined ? `输入 ${counts.promptTokens}` : "",
        counts.completionTokens !== undefined ? `输出 ${counts.completionTokens}` : "",
        counts.totalTokens !== undefined ? `总计 ${counts.totalTokens}` : "",
        counts.cachedInputTokens !== undefined ? `缓存输入 ${counts.cachedInputTokens}` : "",
      ].filter(Boolean).join(" · ")} Token</p>}
      {Boolean(activity?.droppedEvents) && <p className="agent-stream-wait">仅保留最近 {events.length} 条事件，此前 {activity!.droppedEvents} 条已超出展示记录上限。</p>}
      {events.length > 0 ? <ol>{events.map(entry => <li key={entry.sequence}>
        <div><span>{entry.label}</span><small>{agentStreamDuration(activity!.startedAt, entry.at)}</small></div>
        {entry.detail && <p>{redactAgentExecutionText(entry.detail)}</p>}
      </li>)}</ol> : activity?.milestones.length ? <ol>{activity.milestones.map((entry, index) => <li key={`${entry.at}:${index}`}>
        <span>{agentStreamPhaseLabel(entry.phase).replace("Agent", agentName)}</span><small>{agentStreamDuration(activity.startedAt, entry.at)}</small>
      </li>)}</ol> : null}
      {events.some(entry => entry.diagnostic) && <details className="agent-stream-diagnostics">
        <summary>诊断详情 · 脱敏事件</summary>
        <p>请求正文和内部推理不记录；令牌、认证与密码字段已隐藏。</p>
        <pre>{JSON.stringify(events.filter(entry => entry.diagnostic).map(({ sequence, at, diagnostic }) => ({ sequence, at, event: diagnostic })), null, 2)}</pre>
      </details>}
    </History>}
  </section>;
}
