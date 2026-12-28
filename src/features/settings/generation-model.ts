import type { Row } from "../../shared/api.ts";
import type { AgentKind, GenerationConfig } from "../../shared/contracts.ts";

export const generationDefaultsKey = "generationDefaults";
export const functionGenerationOverridesKey = "functionGenerationOverrides";
export const agentGenerationPreferencesKey = "agentGenerationPreferences";
export type GenerationFunction = "agent" | "summary" | "translate" | "research" | "extraction" | "skill";
export const generationFields = [
  "model",
  "reasoningEffort",
  "timeoutSeconds",
  "temperature",
  "maxTokens",
] as const;

/** Copy only public generation options; keys, prompts and connection settings stay out. */
export function generationConfig(value: unknown): GenerationConfig {
  const source = value && typeof value === "object" ? (value as Row) : {};
  const config: Row = {};
  for (const key of generationFields) {
    const entry = source[key];
    if (entry !== undefined && entry !== null && entry !== "")
      config[key] = entry;
  }
  return config;
}

/** A null choice explicitly returns that field to the backend default. */
export function generationSelection(value: unknown): GenerationConfig {
  const source = value && typeof value === "object" ? (value as Row) : {};
  const selection: Row = {};
  for (const key of generationFields) {
    const entry = source[key];
    if (entry !== undefined && entry !== "") selection[key] = entry;
  }
  return selection;
}

export function agentGenerationDefaults(settings: Row, kind: AgentKind = "codex"): GenerationConfig {
  const saved = settings[agentGenerationPreferencesKey]?.[kind];
  return { ...(kind === "codex" ? generationSelection(settings[generationDefaultsKey]) : {}), ...generationSelection(saved) };
}

export function setAgentGenerationDefaults(settings: Row, kind: AgentKind, value: GenerationConfig): Row {
  const preferences = settings[agentGenerationPreferencesKey] || {};
  const previous = preferences[kind] || {};
  return { ...preferences, [kind]: { ...generationSelection(value), ...(previous.functionGenerationOverrides ? { functionGenerationOverrides: previous.functionGenerationOverrides } : {}) } };
}

export function agentFunctionGenerationOverrides(settings: Row, kind: AgentKind = "codex"): Row {
  return {
    ...(kind === "codex" ? settings[functionGenerationOverridesKey] || {} : {}),
    ...(settings[agentGenerationPreferencesKey]?.[kind]?.functionGenerationOverrides || {}),
  };
}

export function setAgentFunctionGenerationOverride(settings: Row, kind: AgentKind, feature: GenerationFunction, value: GenerationConfig): Row {
  const preferences = settings[agentGenerationPreferencesKey] || {};
  const previous = preferences[kind] || {};
  return { ...preferences, [kind]: { ...previous, functionGenerationOverrides: { ...(previous.functionGenerationOverrides || {}), [feature]: generationSelection(value) } } };
}

export function generationFunction(purpose: string): GenerationFunction {
  if (/翻译/.test(purpose)) return "translate";
  if (/总结/.test(purpose)) return "summary";
  if (/字段提取/.test(purpose)) return "extraction";
  if (/\bskills?\b|科研技能/i.test(purpose)) return "skill";
  if (/调研|综述|文献发现/.test(purpose)) return "research";
  return "agent";
}

/** Request > role > feature > backend/shared preferences > existing service/CLI defaults. */
export function resolveGeneration(
  settings: Row,
  feature: GenerationFunction,
  request: GenerationConfig = {},
  route: "agent" | "provider" = "agent",
  role: GenerationConfig = {},
  agentKind: AgentKind = "codex",
) {
  const defaults = generationSelection(settings[generationDefaultsKey]);
  if (route === "provider" || agentKind !== "codex") {
    delete defaults.model;
    if (route === "agent") delete defaults.reasoningEffort;
  }
  const overrides = route === "agent"
    ? agentFunctionGenerationOverrides(settings, agentKind)
    : settings[functionGenerationOverridesKey] || {};
  const specialised = ["research", "extraction", "skill"].includes(feature);
  const layers: Array<[string, GenerationConfig]> = [["generationDefaults", defaults]];
  if (route === "agent") layers.push([`${agentGenerationPreferencesKey}.${agentKind}`, generationSelection(settings[agentGenerationPreferencesKey]?.[agentKind])]);
  if (specialised) layers.push([`${functionGenerationOverridesKey}.agent`, generationSelection(overrides.agent)]);
  layers.push(
    [`${functionGenerationOverridesKey}.${feature}`, generationSelection(overrides[feature])],
    ["role", generationSelection(role)],
    ["request", generationSelection(request)],
  );
  const config: Row = {};
  const sources: string[] = [];
  for (const [source, layer] of layers) {
    if (!Object.keys(layer).length) continue;
    sources.push(source);
    for (const key of generationFields) {
      if (!(key in layer)) continue;
      if (layer[key] === null) delete config[key];
      else config[key] = layer[key];
    }
  }
  const defaultedFields = generationFields.filter((key) => request[key] === null);
  const configurationSource = sources.join(" → ") || (route === "agent" ? "cli-default" : "provider-default");
  return {
    config: config as GenerationConfig,
    configurationSource: defaultedFields.length ? `${configurationSource} (${defaultedFields.join(",")}: backend-default)` : configurationSource,
    defaultedFields,
  };
}

export function agentDefaultLabel(option?: Row): string {
  if (option?.route?.kind === "provider") return "采用服务默认";
  if (option?.agentKind === "claude-code") return "采用Claude Code默认";
  if (option?.agentKind === "codex") return "采用Codex默认";
  return "采用当前后端默认";
}

export function generationBackendLabel(option?: Row): string {
  if (option?.route?.kind === "provider") return option.label || "模型服务";
  if (option?.agentKind === "claude-code") return "Claude Code";
  if (option?.agentKind === "codex") return "Codex";
  return option?.adapter === "acp" ? "Agent（ACP）" : "后端未确认";
}

export function generationRequestLabel(value: GenerationConfig): string {
  return Object.keys(generationSelection(value)).length ? "仅下一次发送" : "继承问答默认";
}

export type GenerationRequestSnapshot = {
  owner: string;
  revision: number;
  requestId: string;
  generation: GenerationConfig;
};

/** A choice belongs to one logical send, including its internal preparation and retries. */
export function generationRequestSnapshot(value: GenerationConfig, owner: string, revision: number, requestId: string): GenerationRequestSnapshot {
  return { owner, revision, requestId, generation: generationSelection(value) };
}

/** Only the matching actual-send receipt may clear the still-current temporary choice. */
export function consumeGenerationRequest(current: { owner: string; revision: number }, sent: GenerationRequestSnapshot, confirmedRequestId: string): boolean {
  return Boolean(sent.owner && sent.requestId && confirmedRequestId === sent.requestId &&
    current.owner === sent.owner && current.revision === sent.revision);
}

function reportedDefaultModel(option: Row | undefined): string | undefined {
  if (typeof option?.defaultModel === "string" && option.defaultModel.trim()) return option.defaultModel;
  const reported: Row[] = Array.isArray(option?.models) ? option.models.filter((model: Row) => model.isDefault === true) : [];
  if (reported.length !== 1) return;
  const name = reported[0].model || reported[0].id || reported[0].modelId;
  return typeof name === "string" && name ? name : undefined;
}

/** Display resolved choices without changing the request's inheritance or audit values. */
export function concreteGeneration(
  option: Row | undefined,
  value: GenerationConfig = {},
  defaults: GenerationConfig = {},
): GenerationConfig {
  const combined = { ...generationSelection(defaults), ...generationSelection(value) };
  const concrete = generationConfig(combined);
  if (!concrete.model) concrete.model = reportedDefaultModel(option);
  const descriptor = generationDescriptor(option, concrete);
  if (!concrete.reasoningEffort) {
    const reported = descriptor?.defaultReasoningEffort ||
      (concrete.model === reportedDefaultModel(option) ? option?.defaultReasoningEffort : undefined);
    if (typeof reported === "string" && reported) concrete.reasoningEffort = reported;
  }
  return generationConfig(concrete);
}

/** Keep a compatible choice, otherwise use only a default reported by the new model. */
export function generationWithModel(
  option: Row | undefined,
  value: GenerationConfig,
  model: string,
  defaults: GenerationConfig = {},
): GenerationConfig {
  const next = { ...generationSelection(value), model };
  const descriptor = generationDescriptor(option, next);
  const supported = option?.adapter === "acp" || option?.generationCapabilities?.reasoningEffort === false
    ? [] : reasoningChoices(descriptor);
  const currentEffort = concreteGeneration(option, value, defaults).reasoningEffort;
  if (next.reasoningEffort === null && supported.length) return next;
  if (typeof currentEffort === "string" && supported.includes(currentEffort)) return next;
  const reported = descriptor?.defaultReasoningEffort;
  next.reasoningEffort = typeof reported === "string" && supported.includes(reported) ? reported : null;
  return next;
}

export function generationDescriptor(option: Row | undefined, selection: GenerationConfig): Row | undefined {
  const models: Row[] = Array.isArray(option?.models) ? option.models : [];
  const selected = typeof selection.model === "string" ? selection.model : reportedDefaultModel(option);
  if (typeof selected !== "string" || !selected) return;
  return models.find((model) => [model.model, model.id, model.modelId].includes(selected));
}

export function generationChoiceProblem(option: Row | undefined, selection: GenerationConfig): string {
  const syntax = generationProblem(generationConfig(selection));
  if (syntax) return syntax;
  if (!option) return "";
  const models: Row[] = Array.isArray(option.models) ? option.models : [];
  if (typeof selection.model === "string") {
    if (option.generationCapabilities?.model === false) return "当前连接不支持显式选择模型。";
    if (!models.some((model) => [model.model, model.id, model.modelId].includes(selection.model)))
      return "所选模型尚未在当前连接中确认，请刷新模型列表后重新选择。";
  }
  if (typeof selection.reasoningEffort === "string") {
    if (option.adapter === "acp" || option.generationCapabilities?.reasoningEffort === false)
      return "当前连接不支持显式选择思考程度。";
    const descriptor = generationDescriptor(option, selection);
    if (!descriptor) return "当前模型尚未确认，无法核验思考程度；请刷新模型列表后选择。";
    if (!reasoningChoices(descriptor).includes(selection.reasoningEffort))
      return "所选模型不支持当前思考程度，请重新选择。";
  }
  return "";
}

export function reasoningChoices(model: Row | undefined): string[] {
  return [
    ...new Set(
      (Array.isArray(model?.supportedReasoningEfforts)
        ? model.supportedReasoningEfforts
        : []
      )
        .map((entry: unknown) =>
          typeof entry === "string" ? entry : (entry as Row)?.reasoningEffort,
        )
        .filter(
          (value: unknown): value is string =>
            typeof value === "string" && Boolean(value),
        ),
    ),
  ];
}

export function generationProblem(config: GenerationConfig): string {
  if (
    config.model !== undefined && config.model !== null &&
    (typeof config.model !== "string" ||
      config.model.length > 120 ||
      // eslint-disable-next-line no-control-regex -- Model identifiers reject control characters and accidental secret values.
      /[\u0000-\u001f]|^sk-|^bearer /i.test(config.model))
  )
    return "模型名称无效。密钥请在 API 服务的密钥栏填写。";
  if (
    config.reasoningEffort !== undefined && config.reasoningEffort !== null &&
    (typeof config.reasoningEffort !== "string" ||
      config.reasoningEffort.length > 40 ||
      // eslint-disable-next-line no-control-regex -- Reasoning identifiers reject control characters before transport.
      /[\u0000-\u001f]/.test(config.reasoningEffort))
  )
    return "思考程度无效，请选择模型报告的支持值。";
  if (
    config.timeoutSeconds !== undefined &&
    (!Number.isInteger(config.timeoutSeconds) ||
      config.timeoutSeconds < 5 ||
      config.timeoutSeconds > 600)
  )
    return "等待时限须为 5～600 秒的整数。";
  if (
    config.temperature !== undefined &&
    (!Number.isFinite(config.temperature) ||
      config.temperature < 0 ||
      config.temperature > 2)
  )
    return "温度须为 0～2 的数字。";
  if (
    config.maxTokens !== undefined &&
    (!Number.isInteger(config.maxTokens) ||
      config.maxTokens < 1 ||
      config.maxTokens > 200000)
  )
    return "输出上限须为 1～200000 的整数。";
  return "";
}
