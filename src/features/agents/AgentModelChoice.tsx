import type { GenerationConfig, ModelRouteOption } from "../../shared/contracts";
import GenerationChoice from "../settings/GenerationChoice";
import { concreteGeneration, generationBackendLabel, generationRequestLabel, generationSelection } from "../settings/generation-model";

export type AgentModelReceipt = {
  requested?: GenerationConfig;
  sent?: GenerationConfig;
  confirmed?: GenerationConfig;
};

/** Temporary request choice and historical service receipts stay visibly distinct. */
export default function AgentModelChoice({ option, value = {}, defaults = {}, onChange, receipt, disabled = false }: {
  option?: ModelRouteOption;
  value?: GenerationConfig;
  defaults?: GenerationConfig;
  onChange: (value: GenerationConfig) => void;
  receipt?: AgentModelReceipt;
  disabled?: boolean;
}) {
  const selected = concreteGeneration(option, value, defaults);
  const temporary = Object.keys(generationSelection(value)).length > 0;
  return <div className="agent-model-choice" aria-label="问答模型选择">
    <p role="status">{generationRequestLabel(value)}</p>
    <GenerationChoice compact option={option} value={value} defaults={defaults} onChange={onChange} disabled={disabled} />
    <p className="agent-selected-model" aria-label="当前模型全名"><span>{selected.model || "模型未报告"}</span></p>
    {temporary && <button type="button" disabled={disabled} onClick={() => onChange({})}>继承问答默认</button>}
    <details className="agent-model-receipt">
      <summary>来源与最近执行配置</summary>
      <p>请求后端：{generationBackendLabel(option)}</p>
      <p>最近请求模型：{receipt?.requested?.model || "未记录"}</p>
      <p>最近发送模型：{receipt?.sent?.model || "未记录"}</p>
      <p>最近服务确认模型：{receipt?.confirmed?.model || "未报告"}</p>
    </details>
  </div>;
}
