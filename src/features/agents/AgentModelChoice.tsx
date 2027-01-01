import type { GenerationConfig, ModelRouteOption } from "../../shared/contracts";
import GenerationChoice from "../settings/GenerationChoice";
import { concreteGeneration, generationBackendLabel, generationRequestLabel, generationSelection } from "../settings/generation-model";

export type AgentModelReceipt = {
  requested?: GenerationConfig;
  sent?: GenerationConfig;
  confirmed?: GenerationConfig;
};

/** Temporary request choice and historical service receipts stay visibly distinct. */
export default function AgentModelChoice({ option, value = {}, defaults = {}, onChange, receipt, disabled = false, onRefresh, refreshing = false, refreshProblem = "" }: {
  option?: ModelRouteOption;
  value?: GenerationConfig;
  defaults?: GenerationConfig;
  onChange: (value: GenerationConfig) => void;
  receipt?: AgentModelReceipt;
  disabled?: boolean;
  onRefresh?: () => Promise<void>;
  refreshing?: boolean;
  refreshProblem?: string;
}) {
  const selected = concreteGeneration(option, value, defaults);
  const temporary = Object.keys(generationSelection(value)).length > 0;
  return <div className="agent-model-choice" aria-label="问答模型选择">
    <p role="status">{generationRequestLabel(value)}</p>
    {onRefresh && <button type="button" disabled={disabled || refreshing} onClick={() => void onRefresh()}>{refreshing ? "正在读取…" : "刷新可用模型"}</button>}
    {refreshProblem && <p role="status">{refreshProblem}</p>}
    <GenerationChoice compact option={option} value={value} defaults={defaults} onChange={onChange} disabled={disabled} />
    <p className="agent-selected-model" aria-label="当前模型全名"><span>{selected.model || "模型未报告"}</span></p>
    <p>当前思考程度：{selected.reasoningEffort || "后端未报告"}</p>
    {temporary && <button type="button" disabled={disabled} onClick={() => onChange({})}>继承问答默认</button>}
    <details className="agent-model-receipt">
      <summary>来源与最近执行配置</summary>
      <p>请求后端：{generationBackendLabel(option)}</p>
      {option?.route.kind === "agent" && <>
        <p>连接类型：{option.detail || "未核验"}</p>
        <p>默认供应商：身份未核验（由当前后端管理）</p>
        <p>{option.costNote || "费用与额度来源未核验"}</p>
      </>}
      <p>以下为最近记录，不作为当前连接或费用来源的确认。</p>
      <p>最近请求模型：{receipt?.requested?.model || "未记录"}</p>
      <p>最近请求思考程度：{receipt?.requested?.reasoningEffort || "未记录"}</p>
      <p>最近发送模型：{receipt?.sent?.model || "未记录"}</p>
      <p>最近发送思考程度：{receipt?.sent?.reasoningEffort || "未记录"}</p>
      <p>最近服务确认模型：{receipt?.confirmed?.model || "未报告"}</p>
      <p>最近服务确认思考程度：{receipt?.confirmed?.reasoningEffort || "未报告"}</p>
    </details>
  </div>;
}
