import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useId, useState } from "react";
import type { GenerationConfig, ModelRouteOption } from "../../shared/contracts";
import {
  concreteGeneration,
  generationChoiceProblem,
  generationDescriptor,
  generationSelection,
  generationWithModel,
  reasoningChoices,
} from "./generation-model";
import "./generation-choice.css";
import { modelDirectoryLabel } from "../../shared/agent-connection-display";

/** Concrete display values are separate from saved defaults and temporary selections. */
export default function GenerationChoice({ option, value = {}, defaults = {}, resolved, onChange, disabled = false, compact = false }: {
  option?: ModelRouteOption;
  value?: GenerationConfig;
  defaults?: GenerationConfig;
  resolved?: GenerationConfig;
  onChange: (value: GenerationConfig) => void;
  disabled?: boolean;
  compact?: boolean;
}) {
  const id = useId();
  const [notice, setNotice, noticeOrigin] = useFeedbackState();
  const inherited = resolved || defaults;
  const concrete = concreteGeneration(option, value, inherited);
  const models = Array.isArray(option?.models) ? option.models : [];
  const descriptor = generationDescriptor(option, concrete);
  const modelSupported = option?.generationCapabilities?.model !== false;
  const effortSupported = option?.adapter !== "acp" && option?.generationCapabilities?.reasoningEffort !== false;
  const efforts = effortSupported ? reasoningChoices(descriptor) : [];
  const problem = generationChoiceProblem(option, { ...generationSelection(inherited), ...generationSelection(value) });
  const model = concrete.model || "";
  const effort = effortSupported ? concrete.reasoningEffort || "" : "";
  const source = option?.route?.kind === "provider" ? "服务" : "CLI";

  function selectModel(selected: string) {
    const next = generationWithModel(option, value, selected, inherited);
    const changed = concreteGeneration(option, next, inherited).reasoningEffort !== effort;
    setNotice(changed ? next.reasoningEffort
      ? `思考程度已调整为 ${next.reasoningEffort}。`
      : "新模型未报告默认思考程度，请查看可用选项。" : "");
    onChange(next);
  }

  return <div className="generation-choice" data-compact={compact || undefined} aria-label="本次模型与思考程度">
    <label htmlFor={`${id}-model`}>
      <span>模型</span>
      <select id={`${id}-model`} aria-label="模型" value={model} disabled={disabled || !modelSupported || !models.length} onChange={(event) => selectModel(event.target.value)}>
        {!model && <option value="" disabled>{modelSupported ? `${source} 未报告默认模型` : "当前连接不支持模型选择"}</option>}
        {model && !models.some((entry) => [entry.model, entry.id, entry.modelId].includes(model)) &&
          <option value={model}>{model}{option?.defaultModel === model ? "" : "（待核验）"}</option>}
        {models.map((entry) => {
          const name = String(entry.model || entry.id || entry.modelId || "");
          return name ? <option key={name} value={name}>{modelDirectoryLabel(entry, name)}</option> : null;
        })}
      </select>
    </label>
    <label htmlFor={`${id}-effort`}>
      <span>思考程度</span>
      <select id={`${id}-effort`} aria-label="思考程度" value={effort} disabled={disabled || !effortSupported || !efforts.length} onChange={(event) => {
        setNotice("");
        onChange({ ...generationSelection(value), reasoningEffort: event.target.value });
      }}>
        {!effort && <option value="" disabled>{effortSupported ? `${source} 未报告默认思考程度` : "当前连接不支持思考程度选择"}</option>}
        {effort && !efforts.includes(effort) && <option value={effort}>{effort}（待核验）</option>}
        {efforts.map((entry) => <option key={entry} value={entry}>{entry}</option>)}
      </select>
    </label>
    {notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    {problem && <p className="generation-choice-note" data-tone="warn" role="status">{problem}</p>}
  </div>;
}
