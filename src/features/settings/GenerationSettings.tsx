import { useEffect, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { latestOnly, type GenerationConfig, type ModelRouteOption } from "../../shared/contracts";
import { Button } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import { Field } from "./parts";
import GenerationChoice from "./GenerationChoice";
import {
  agentFunctionGenerationOverrides,
  agentGenerationDefaults,
  agentGenerationPreferencesKey,
  functionGenerationOverridesKey,
  generationConfig,
  generationProblem,
  resolveGeneration,
  setAgentFunctionGenerationOverride,
  setAgentGenerationDefaults,
  type GenerationFunction,
} from "./generation-model";

type Scope = "shared" | GenerationFunction;
type Props = { settings: Row; onChange: (key: string, value: Row) => void; connectionKey: string; directoryRevision?: number; onRefreshAgentModels?: (agentKind: "codex" | "claude-code") => Promise<Row | undefined> };
const scopeLabels: Record<Scope, string> = {
  shared: "通用设置", agent: "连续问答", summary: "AI 总结", translate: "划词翻译",
  research: "文献调研与综述", extraction: "AI 字段提取", skill: "科研 Skills",
};

/** Preferences share the task selector; saving them never starts a model request. */
export default function GenerationSettings({ settings, onChange, connectionKey, directoryRevision, onRefreshAgentModels }: Props) {
  const [scope, setScope] = useState<Scope>("shared");
  const [agent, setAgent] = useState<Row>({});
  const [providers, setProviders] = useState<Row[]>([]);
  const [discovery, setDiscovery] = useState<Row>();
  const [loading, setLoading] = useState(false);
  const [problem, setProblem] = useState("");
  const guard = useRef(latestOnly());
  const connectionGuard = useRef(latestOnly());
  const agentKind = settings.agentKind === "claude-code" ? "claude-code" : "codex";
  const translation = scope === "translate";
  const current: GenerationConfig = scope === "shared"
    ? agentGenerationDefaults(settings, agentKind)
    : translation ? settings[functionGenerationOverridesKey]?.[scope] || {}
      : agentFunctionGenerationOverrides(settings, agentKind)[scope] || {};
  const selectedProvider = providers.find(provider => provider.id === (settings.translateProvider || "mymemory"));
  const languageService = translation && selectedProvider?.type !== "openai-compatible";
  const effective = scope === "shared" ? agentGenerationDefaults(settings, agentKind)
    : resolveGeneration(settings, scope, {}, translation ? "provider" : "agent", {}, agentKind).config;
  const knownDiscovery = discovery?.providerId === selectedProvider?.id
    ? discovery : settings[`providerModelCapabilities:${selectedProvider?.id}`];
  const matchingAgent = (agent.agentKind || "codex") === agentKind;
  const option: ModelRouteOption = translation ? {
    route: { kind: "provider", providerId: String(selectedProvider?.id || settings.translateProvider || "mymemory") },
    label: selectedProvider?.name || "翻译服务", detail: "", ready: selectedProvider?.ready === true,
    costNote: "", needsCostConfirmation: true,
    models: languageService ? [] : knownDiscovery?.models || [],
    defaultModel: selectedProvider?.defaultModel || undefined,
    generationCapabilities: languageService ? { model: false, reasoningEffort: false }
      : knownDiscovery?.generationCapabilities || selectedProvider?.generationCapabilities,
  } : {
    route: { kind: "agent", agentKind }, agentKind, adapter: matchingAgent ? agent.adapter : undefined,
    label: agentKind === "claude-code" ? "Claude Code" : "Codex", detail: "", ready: matchingAgent && agent.inferenceReady === true,
    costNote: "", needsCostConfirmation: false,
    models: matchingAgent && Array.isArray(agent.models) ? agent.models : [],
    defaultModel: matchingAgent ? agent.defaultModel : undefined,
    generationCapabilities: matchingAgent ? agent.generationCapabilities : undefined,
  };
  const validation = generationProblem(generationConfig(current));

  useEffect(() => { guard.current.cancel(); setProblem(""); setLoading(false); return () => guard.current.cancel(); }, [scope, connectionKey, agentKind]);
  useEffect(() => {
    const ticket = connectionGuard.current.next();
    Promise.allSettled([call("agent.state"), call("providers.list")]).then(results => {
      if (!connectionGuard.current.isCurrent(ticket)) return;
      if (results[0].status === "fulfilled") setAgent(results[0].value || {});
      if (results[1].status === "fulfilled") setProviders(results[1].value?.items || []);
    });
    return () => connectionGuard.current.cancel();
  }, [connectionKey, agentKind, directoryRevision]);

  function changeConfig(next: GenerationConfig) {
    if (scope === "shared") onChange(agentGenerationPreferencesKey, setAgentGenerationDefaults(settings, agentKind, next));
    else if (!translation) onChange(agentGenerationPreferencesKey, setAgentFunctionGenerationOverride(settings, agentKind, scope, next));
    else onChange(functionGenerationOverridesKey, { ...(settings[functionGenerationOverridesKey] || {}), [scope]: next });
  }
  function change(field: string, value: string | number | null | undefined) {
    const next: Row = { ...current };
    if (value === undefined || value === "") delete next[field];
    else next[field] = value;
    changeConfig(next);
  }
  async function refresh() {
    const ticket = guard.current.next();
    setLoading(true); setProblem("");
    try {
      if (translation && selectedProvider?.type === "openai-compatible") {
        const result = await call("providers.models", { id: selectedProvider.id });
        if (guard.current.isCurrent(ticket)) setDiscovery(result);
      } else {
        if (!onRefreshAgentModels) throw Error("当前窗口未提供共享模型目录刷新入口；所选模型 ID 保持原样。");
        const state = await onRefreshAgentModels(agentKind);
        if (state && guard.current.isCurrent(ticket)) setAgent(state);
      }
    } catch (error) {
      if (guard.current.isCurrent(ticket)) setProblem(errorText(error));
    } finally { if (guard.current.isCurrent(ticket)) setLoading(false); }
  }

  return <section className="generation-settings" aria-label="生成设置">
    <div className="generation-settings-heading"><h4>模型与思考程度</h4>
      <HelpTip label="生成设置范围说明">各 Agent 分别保存偏好。功能配置优先于通用设置，调研角色和本次选择优先；修改从新任务生效，历史记录保留原参数。</HelpTip>
    </div>
    <Field label="应用范围"><select value={scope} onChange={event => setScope(event.target.value as Scope)}>
      {Object.entries(scopeLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
    </select></Field>
    {translation && <p className="muted">当前翻译服务：{selectedProvider?.name || settings.translateProvider || "MyMemory"}</p>}
    <GenerationChoice option={option} value={current} resolved={effective} onChange={changeConfig} disabled={loading} />
    <div className="toolbar generation-settings-actions">
      {scope !== "shared" && <Button small onClick={() => changeConfig({})}>恢复通用生成设置</Button>}
      {scope === "shared" && <Button small onClick={() => changeConfig({ ...current, model: null, reasoningEffort: null })}>重置模型与思考程度</Button>}
      {!languageService && <Button small disabled={loading} onClick={() => void refresh()}>{loading ? "正在读取…" : "刷新可用模型"}</Button>}
    </div>
    <Field label="等待时限（秒）" hint="5～600 秒；超时后保留已有回答。">
      <input type="number" min={5} max={600} step={1} value={current.timeoutSeconds ?? ""}
        placeholder={String(effective.timeoutSeconds || "服务未报告默认时限")}
        onChange={event => change("timeoutSeconds", event.target.value ? Number(event.target.value) : undefined)} />
    </Field>
    {scope !== "shared" && <Button small onClick={() => change("timeoutSeconds", null)}>重置等待时限</Button>}
    {translation && selectedProvider?.type === "openai-compatible" && <details>
      <summary>模型翻译参数</summary>
      <Field label="温度" hint="0～2，仅用于支持此参数的服务。"><input type="number" min={0} max={2} step={0.1} value={current.temperature ?? ""} onChange={event => change("temperature", event.target.value ? Number(event.target.value) : undefined)} /></Field>
      <Field label="输出上限"><input type="number" min={1} max={200000} step={1} value={current.maxTokens ?? ""} onChange={event => change("maxTokens", event.target.value ? Number(event.target.value) : undefined)} /></Field>
    </details>}
    {validation && <p className="field-error" role="alert">{validation}</p>}
    {problem && <p className="field-error" role="alert">读取模型失败：{problem}</p>}
  </section>;
}
