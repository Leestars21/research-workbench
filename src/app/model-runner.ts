/**
 * The shell's implementation of `ModelRunner`: one place decides how a generation is routed.
 *
 * Explicit routes are never substituted for each other:
 * - `agent`: the Codex or Claude Code session the user connected;
 * - `provider`: an API service the user configured, which spends that service's quota and
 *   therefore needs the user's confirmation for every task.
 * - `native`: Core's fixed-target read-only tool executor, using the same run/save guards.
 *
 * No React and no Tauri imports: the agent session and Core access are injected.
 */
import type { Row } from "../shared/api.ts";
import type { ModelRunFinishPacket, ModelRunStore } from "./model-run-store.ts";
import { beginAgentStreamActivity, finishAgentStreamActivity, mergeAgentStreamActivity, sanitizeAgentStreamActivity } from "../features/agents/agent-stream-activity.ts";
import { verifyPreparedContext } from "../features/agents/agent-context.ts";
import { generationChoiceProblem, generationConfig, generationFields, generationFunction, generationProblem, generationSelection, resolveGeneration } from "../features/settings/generation-model.ts";
import { connectionAvailabilityReason } from "../features/agents/connection-status.ts";
import { executionDirectoryFeature, resolveWorkingDirectory } from "../shared/working-directory.ts";
import { restoreCommandDraft, submittedCommandInvocation } from "../features/commands/command-invocation.ts";
import { parseBusinessArtifacts, runBusinessToolLoop, submittedBusinessProposal, validateBusinessScope } from "../features/agents/business-tool-runtime.ts";
import type { BusinessRequestFields, BusinessResultFields, BusinessToolTurn } from "../shared/business-contracts.ts";
import { applicationHelpScope, restoreApplicationHelpScope } from "../features/help/application-help-scope.ts";
import { startExecution, enterExecutionStage, observeExecutionResponse, finishExecution, type ExecutionStage, type ExecutionSummary } from "./execution-lifecycle.ts";
import { measureContextInput, serializedMaterialText } from "../shared/context-meter.ts";
import { contextBudgetPolicy, createContextBudgetLedger, type ContextBudgetLedger, type ContextBudgetReceipt } from "../shared/context-budget.ts";
import { modelInputBudget, type ModelInputObserver } from "./model-input-budget.ts";
import {
  ModelError,
  type ContextBundle,
  type ModelFailure,
  type ModelRequest,
  type ModelResult,
  type ModelRouteOption,
  type ModelRunner,
  type ModelRunPersistence,
  type ModelRunSaveOptions,
} from "../shared/contracts.ts";

export type AgentSession = {
  /** Current availability of the connected agent as a route option. */
  option(): Promise<ModelRouteOption>;
  /** Runs one turn and resolves with the final text. Rejects with a `ModelError`. */
  run(request: ModelRequest, requestId: string, toolTurn?: BusinessToolTurn, inputObserver?: ModelInputObserver): Promise<ModelResult>;
  /** Asks a running or preparing turn to stop. */
  cancel(requestId: string): Promise<void>;
};

const categories: ModelFailure[] = [
  "auth",
  "quota",
  "config",
  "service",
  "timeout",
  "network",
];

function validateSkillExecution(request: ModelRequest) {
  const binding = request.skillExecution;
  if (!binding) return;
  if (!binding.id || typeof binding.id !== "string" || !Number.isInteger(binding.revision) || binding.revision < 1 ||
      typeof binding.treeHash !== "string" || !/^[a-f0-9]{64}$/.test(binding.treeHash) ||
      request.origin?.module !== "skills" || request.origin.objectId !== binding.id)
    throw new ModelError("config", "Skill 执行身份或冻结版本无效，任务尚未发送。");
}

async function verifySkillExecution(call: (op: string, args?: Row) => Promise<any>, request: ModelRequest, workspaceId: string) {
  if (!request.skillExecution) return;
  validateSkillExecution(request);
  const binding = request.skillExecution;
  let receipt: Row;
  try {
    receipt = await call("skills.execution.check", { workspaceId, id: binding.id, expectedRevision: binding.revision, expectedTreeHash: binding.treeHash });
  } catch (failure) {
    throw new ModelError("config", failure instanceof Error ? failure.message : String(failure));
  }
  if (receipt.workspaceId !== workspaceId || receipt.id !== binding.id || receipt.revision !== binding.revision || receipt.treeHash !== binding.treeHash || receipt.ready !== true)
    throw new ModelError("config", "Skill 执行校验回执与本次冻结任务不一致，任务尚未发送。");
}

function providerOption(provider: Row, discovery?: Row): ModelRouteOption {
  const missing: string[] = Array.isArray(provider.missing)
    ? provider.missing
    : [];
  return {
    route: {
      kind: "provider",
      providerId: String(provider.id),
      model: provider.defaultModel || undefined,
    },
    label: String(provider.name || provider.id),
    detail: provider.defaultModel
      ? `API 服务 · ${provider.defaultModel}`
      : "API 服务 · 尚未设置模型",
    ready: provider.ready === true,
    reason:
      provider.ready === true
        ? undefined
        : missing.length
          ? `尚未配置完成，缺少${missing.join("、")}`
          : "尚未配置完成",
    costNote:
      provider.costNote ||
      "费用、限额和数据处理规则由该 API 服务决定，与 ChatGPT 订阅无关。",
    needsCostConfirmation: true,
    defaultModel: provider.defaultModel || undefined,
    models: Array.isArray(discovery?.models) ? discovery.models : [],
    generationCapabilities: discovery?.generationCapabilities || provider.generationCapabilities,
  };
}

export function createModelRunner(deps: {
  call: (op: string, args?: Row) => Promise<any>;
  agent: AgentSession;
  newId?: () => string;
  /** Current workspace settings, supplied by the shell; never a saved historical request. */
  settings?: () => Row | Promise<Row>;
  /** Connects or refreshes metadata only; route discovery never starts a connection. */
  ensure?: (request: ModelRequest) => Promise<unknown>;
  /** Fresh Agent confirmation before reservation, activity or record creation. */
  validateAgentRequest?: (request: ModelRequest) => Promise<unknown>;
  store?: ModelRunStore;
  onActivity?: (detail: { requestId: string; activity: Row }) => void;
  subscribeNative?: (listener: (event: Row) => void) => Promise<() => void>;
}): ModelRunner {
  const newId = deps.newId || (() => crypto.randomUUID());
  /** Which route a running request uses, so `cancel` reaches the right place. */
  const running = new Map<string, "agent" | "provider" | "native">();
  const nativeRunWorkspaces = new Map<string, string>();
  const cancelled = new Set<string>();
  const activities = new Map<string, Row>();
  const executions = new Map<string, ExecutionSummary>();
  const activityListeners = new Set<(requestId: string) => void>();
  function sameContextBudgetTurn(current?: ContextBudgetReceipt, previous?: ContextBudgetReceipt): boolean {
    return Boolean(current && previous && current.workspaceId === previous.workspaceId && current.taskId === previous.taskId &&
      current.attemptId === previous.attemptId && current.turnId === previous.turnId && current.policyId === previous.policyId);
  }
  function publishActivity(requestId: string, activity: Row) {
    const execution = executions.get(requestId);
    const contextMeter = execution?.contextMeter;
    if (contextMeter?.budget && Array.isArray(activity.operations)) {
      activity = { ...activity, operations: activity.operations.map((operation: Row) => {
        if (!sameContextBudgetTurn(contextMeter.budget, operation.contextMeter?.budget)) return operation;
        const frozenOutput = operation.finishedAt !== undefined ? operation.contextMeter?.modelOutput : undefined;
        return { ...operation, contextMeter: { ...contextMeter, ...(frozenOutput ? { modelOutput: frozenOutput } : {}) } };
      }) };
    }
    activity = { ...activity, modelRunId: requestId, ...(execution ? { execution,
      ...(execution.contextMeter ? { contextMeter: execution.contextMeter } : {}) } : {}) };
    activities.set(requestId, activity);
    try { deps.onActivity?.({ requestId, activity: structuredClone(activity) }); } catch { /* An observer cannot fail the model request. */ }
    for (const listener of activityListeners) {
      try { listener(requestId); } catch { /* Other views still receive the same observations. */ }
    }
  }
  function recordActivity(requestId: string, value: Row) {
    if (!running.has(requestId)) return;
    const next = sanitizeAgentStreamActivity(value);
    if (!next) return;
    const execution = executions.get(requestId);
    if (execution) executions.set(requestId, { ...observeExecutionResponse(execution, next),
      ...(value.contextMeter?.formatVersion === 1 ? { contextMeter: structuredClone(value.contextMeter) } : {}) });
    const previous = activities.get(requestId);
    const operations = mergeAgentStreamActivity(previous?.operations || [], next);
    const matching = operations.find(item => item.operationId === next.operationId);
    const activity: Row = { ...(matching || next), operations };
    // Leave room for the original request and answer in Core's 5 MiB record budget.
    while (JSON.stringify(activity).length > 128000) {
      const oldest = operations.find(item => item.events?.length);
      if (oldest) {
        oldest.events!.shift();
        oldest.droppedEvents = Math.max(0, (oldest.eventCount || 0) - oldest.events!.length);
        if (oldest === matching) activity.droppedEvents = oldest.droppedEvents;
        continue;
      }
      const summary = operations.find(item => item.summary?.length);
      if (!summary) break;
      delete summary.summary;
      summary.summaryExcerpted = true;
      if (summary === matching) { delete activity.summary; activity.summaryExcerpted = true; }
    }
    publishActivity(requestId, activity);
    if (activities.size > 100) {
      const expired = [...activities.keys()].find(id => !running.has(id));
      if (expired) activities.delete(expired);
    }
  }
  function stage(requestId: string, next: ExecutionStage) {
    const current = executions.get(requestId);
    if (!current) return;
    executions.set(requestId, enterExecutionStage(current, next));
    publishActivity(requestId, activities.get(requestId) || beginAgentStreamActivity());
  }
  function finishActivity(requestId: string, status: string, metadata: Row): Row | undefined {
    const current = activities.get(requestId);
    if (!current) return;
    const final = { ...finishAgentStreamActivity(current as ReturnType<typeof beginAgentStreamActivity>, status, metadata),
      status, finishedAt: Math.max(Date.now(), current.updatedAt),
      ...(metadata.error ? { error: metadata.error } : {}), ...(metadata.generation ? { generation: metadata.generation } : {}),
      ...(metadata.usage ? { usage: metadata.usage } : {}) };
    const safe = sanitizeAgentStreamActivity(final);
    if (safe) publishActivity(requestId, { ...safe, operations: current.operations });
    return structuredClone(activities.get(requestId));
  }

  async function workingDirectory(request: ModelRequest, settings: Row, workspacePath?: string): Promise<Partial<ModelRequest>> {
    const saved = request.taskSession?.cwd?.trim();
    const requested = request.cwd?.trim() || request.origin?.cwd?.trim();
    let projectDirectory: string | undefined;
    if (!saved && !requested && request.origin?.projectId) {
      const result = await deps.call("projects.get", { id: request.origin.projectId });
      projectDirectory = result.project?.workingDirectory;
    }
    const resolved = resolveWorkingDirectory({ historicalDirectory: saved, taskDirectory: requested, projectDirectory,
      feature: executionDirectoryFeature(request.origin, request.purpose), settings,
      workspaceDirectory: deps.store ? workspacePath : settings.dataRoot });
    const cwd = resolved.path || "";
    const preparedAudit = request.generationPrepared && request.cwdAudit?.cwd === cwd ? request.cwdAudit : undefined;
    const source = saved ? request.taskSession?.cwdSource || "task-session" : preparedAudit?.cwdSource ||
      (resolved.source === "global" ? "settings" : resolved.source === "task" ? "request" : resolved.source);
    if (!cwd) return {};
    if (!/^(?:[a-z]:[\\/]|\\\\[^\\]+\\|\/)/i.test(cwd))
      throw new ModelError("config", "Agent 工作目录必须是绝对路径，原会话目录已保留。");
    const cwdAudit = {
      requestedCwd: saved ? request.taskSession?.requestedCwd || saved : preparedAudit?.requestedCwd || cwd,
      cwd,
      cwdConfirmed: saved ? request.taskSession?.cwdConfirmed === true : false,
      cwdSource: source,
    };
    const directory = { cwd, cwdAudit, origin: { module: request.origin?.module || "agent", ...request.origin, cwd } };
    if (!request.taskSession?.threadId) return directory;
    return { ...directory, taskSession: {
      ...request.taskSession,
      ...cwdAudit,
    } };
  }

  async function prepare(request: ModelRequest): Promise<ModelRequest> {
    if (request.route.kind === "native" && request.reasoningEffort !== undefined && request.reasoningEffort !== null)
      throw new ModelError("config", "原生协议未声明思考程度参数，任务尚未发送。");
    if (request.route.kind !== "agent" && request.costConfirmed !== true)
      throw new ModelError("needs-confirmation", "使用 API 服务会消耗该服务的额度，需要先在界面中确认本次任务。");
    const workspace = deps.store ? await deps.store.workspace() : undefined;
    if (request.taskSession?.threadId !== undefined &&
        (!request.taskSession.threadId.trim() ||
         !["app-server", "acp", "claude-cli"].includes(request.taskSession.adapter || "") ||
         !["retained", "temporary"].includes(request.taskSession.retention || "")))
      throw new ModelError("config", "保存的任务会话身份不完整，原标识已保留；请读取原任务档案后继续。");
    if (request.preparedWorkspaceId && workspace && request.preparedWorkspaceId !== workspace.id)
      throw new ModelError("config", "本次参数来自另一个工作区，请在当前工作区重新准备任务。");
    if (request.route.kind === "agent" && deps.ensure) await deps.ensure(request);
    const option = request.route.kind === "agent" ? await deps.agent.option() : undefined;
    if (option?.route?.kind === "agent" && request.route.kind === "agent") {
      for (const field of ["agentKind", "adapter", "backendInstance"] as const)
        if (request.route[field] && request.route[field] !== option.route[field])
          throw new ModelError("config", "执行 Agent 已改变；本次任务保留原连接，请切回原 Agent 或重新开始。");
    }
    const route = option?.route?.kind === "agent" && request.route.kind === "agent"
      ? { ...option.route, ...request.route } : { ...request.route };
    const selection = request.generationSelection || generationSelection(request);
    const settings = deps.settings ? await deps.settings() : {};
    const explicit = generationSelection(request);
    if (explicit.model === undefined && request.route.kind !== "agent" && request.route.model)
      explicit.model = request.route.model;
    const resolved = request.route.kind === "native" ? {
      config: { model: request.route.model, ...(request.timeoutSeconds !== undefined ? { timeoutSeconds: request.timeoutSeconds } : {}),
        ...(request.temperature !== undefined ? { temperature: request.temperature } : {}), ...(request.maxTokens !== undefined ? { maxTokens: request.maxTokens } : {}) },
      configurationSource: "native-fixed-task",
    } : request.generationPrepared ? {
      config: generationConfig(request),
      configurationSource: request.configurationSource || "prepared-task",
    } : resolveGeneration(settings, generationFunction(request.purpose), explicit, request.route.kind, request.roleGeneration, option?.agentKind || (request.route.kind === "agent" ? request.route.agentKind : undefined));
    const problem = generationProblem(resolved.config) ||
      (option && (option.models || option.generationCapabilities) ? generationChoiceProblem(option, resolved.config) : "");
    if (problem) throw new ModelError("config", problem);
    const prepared = { ...request, route };
    for (const field of generationFields) delete prepared[field];
    const directory = await workingDirectory(request, settings, workspace?.path);
    let helpTools = (request as ModelRequest & BusinessRequestFields).businessTools;
    if (workspace && request.route.kind === "agent" && !request.generationPrepared) {
      // Existing runs restore only the exact help extension they previously saved.
      const stored = request.requestId && typeof deps.store!.get === "function" ? await deps.store!.get(request.requestId) : undefined;
      const origin = request.origin || { module: "agent" };
      if (!request.requestId || (typeof deps.store!.get === "function" && !stored))
        helpTools = applicationHelpScope(workspace.id, origin, helpTools);
      else if (stored) helpTools = restoreApplicationHelpScope(workspace.id, origin, helpTools, stored.request?.businessTools);
    }
    if (workspace && (await deps.store!.workspace()).id !== workspace.id)
      throw new ModelError("config", "准备期间工作区已改变，模型任务尚未发送。");
    return {
      ...prepared,
      ...resolved.config,
      generationPrepared: true,
      generationSelection: { ...selection },
      configurationSource: request.configurationSource || resolved.configurationSource,
      ...directory,
      ...(helpTools ? { businessTools: helpTools } : {}),
      ...(workspace ? { preparedWorkspaceId: workspace.id } : {}),
    };
  }

  async function runProvider(
    request: ModelRequest & { route: { kind: "provider" } },
    requestId: string,
    started: () => void,
    inputObserver?: ModelInputObserver,
  ): Promise<ModelResult> {
    if (request.costConfirmed !== true)
      throw new ModelError(
        "needs-confirmation",
        "使用 API 服务会消耗该服务的额度，需要先在界面中确认本次任务。",
      );
    // The same evidence wrapper the agent receives, so both routes answer the same prompt.
    const built = await deps.call("agent.prompt", {
      text: request.prompt,
      context: request.context,
    });
    const current = executions.get(requestId);
    if (current) {
      executions.set(requestId, { ...current, contextMeter: inputObserver?.prepare(built.prompt) || measureContextInput({
        initialText: typeof request.contextRecord?.initialMaterialText === "string" ? request.contextRecord.initialMaterialText
          : request.context == null ? null : serializedMaterialText(built.prompt, request.context),
        currentInputText: built.prompt,
      }) });
      publishActivity(requestId, activities.get(requestId)!);
    }
    if (cancelled.has(requestId)) throw new ModelError("cancelled", "已取消。");
    started();
    const pending = deps.call("providers.chat", {
      providerId: request.route.providerId,
      model: request.model || request.route.model,
      reasoningEffort: request.reasoningEffort,
      timeoutSeconds: request.timeoutSeconds,
      configurationSource: request.configurationSource,
      messages: [{ role: "user", content: built.prompt }],
      temperature: request.temperature,
      maxTokens: request.maxTokens,
      requestId,
      costAcknowledged: true,
    });
    inputObserver?.submitted();
    const result = await pending;
    if (result.status === "cancelled" || cancelled.has(requestId))
      throw new ModelError("cancelled", "已取消。");
    if (result.status !== "completed")
      throw Object.assign(new ModelError(
        result.category === "unsupported" ? "config" : categories.includes(result.category) ? result.category : "unknown",
        result.message || "API 服务没有返回结果。",
        result.retryable === true,
      ), result.generation ? { generation: result.generation } : {});
    return {
      text: String(result.text || ""),
      route: "provider",
      model: String(result.model || ""),
      providerId: request.route.providerId,
      truncated: result.truncated === true,
      usage: result.usage || null,
      elapsedMs: Number(result.elapsedMs) || 0,
      ...(result.generation ? { generation: result.generation } : {}),
      ...(built.evidence ? { evidenceReceipt: built.evidence } : {}),
    };
  }

  return {
    prepare,
    beginPreparation: (requestId, selected) => {
      if (running.has(requestId) || executions.has(requestId)) return;
      executions.set(requestId, startExecution(requestId, selected));
      publishActivity(requestId, beginAgentStreamActivity());
    },
    failPreparation: (requestId, error) => {
      const current = executions.get(requestId);
      if (!current || current.stage !== "preparing" || current.status !== "running" || running.has(requestId)) return;
      const cancelled = error.category === "cancelled";
      executions.set(requestId, finishExecution(current, cancelled ? "cancelled" : "failed", {
        error: { category: error.category || "unknown", message: error.message || "任务准备失败。", retryable: error.retryable === true },
        save: { status: "unavailable" },
      }));
      publishActivity(requestId, { ...activities.get(requestId), status: cancelled ? "cancelled" : "failed" });
      return structuredClone(activities.get(requestId));
    },
    getActivity: requestId => {
      const activity = activities.get(requestId);
      return activity ? structuredClone(activity) : undefined;
    },
    subscribeActivity: listener => {
      activityListeners.add(listener);
      return () => { activityListeners.delete(listener); };
    },
    recordActivity,
    async routes() {
      const options = [await deps.agent.option()];
      try {
        const listed = await deps.call("providers.list");
        const settings = deps.settings ? await deps.settings() : {};
        for (const provider of listed?.items || [])
          if (
            provider.type === "openai-compatible" &&
            (provider.capabilities || []).includes("chat")
          )
            options.push(providerOption(provider, settings[`providerModelCapabilities:${provider.id}`]));
      } catch {
        // The agent route is still usable when provider settings cannot be read.
      }
      return options;
    },
    async run(request) {
      if (request.route.kind === "agent") await deps.validateAgentRequest?.(request);
      if (request.skillExecution) request = { ...request, skillExecution: structuredClone(request.skillExecution) };
      const requestId = request.requestId || newId();
      if (running.has(requestId))
        throw new ModelError("busy", "相同标识的请求仍在进行。", true);
      running.set(requestId, request.route.kind);
      const preparing = executions.get(requestId);
      executions.set(requestId, { ...(preparing?.stage === "preparing" && preparing.status === "running" ? preparing : startExecution(requestId, { route: request.route, ...generationSelection(request) })),
        contextMeter: measureContextInput({initialText: typeof request.contextRecord?.initialMaterialText === "string" ? request.contextRecord.initialMaterialText : null}) });
      publishActivity(requestId, beginAgentStreamActivity());
      let run: Row | undefined;
      let budgetLedger: ContextBudgetLedger | undefined;
      let inferenceStarted = false;
      let ownsRun = false;
      const persist = async (state: ModelRunFinishPacket["state"], result?: ModelResult, error?: ModelError, proposal?: Row): Promise<ModelRunPersistence | undefined> => {
        if (!deps.store || !run || !ownsRun) return;
        const packet: ModelRunFinishPacket = { id: requestId, workspaceId: run.workspaceId, expectedRevision: run.revision, state, inferenceStarted,
          ...(result ? { result } : {}), ...(proposal ? { proposal } : {}), ...(error ? { error: { category: error.category, message: error.message, retryable: error.retryable,
            ...(error.conversation ? { conversation: error.conversation } : {}), ...(error.activity ? { activity: error.activity } : {}) } } : {}) };
        try { return await deps.store.finish(packet); }
        catch (failure) { return { status: "pending", workspaceId: run.workspaceId, durable: false, error: failure instanceof Error ? failure.message : String(failure) }; }
      };
      try {
        if (!request.prompt?.trim()) throw new ModelError("config", "缺少要发送给模型的内容。");
        // API quota consent is checked before even resolving workspace settings.
        if (request.route.kind !== "agent" && request.costConfirmed !== true)
          throw new ModelError("needs-confirmation", "使用 API 服务会消耗该服务的额度，需要先在界面中确认本次任务。");
        const originalWorkspace = deps.store ? await deps.store.workspace() : undefined;
        request = await prepare(request);
        const business = request as ModelRequest & BusinessRequestFields;
        validateSkillExecution(request);
        if (request.skillExecution && !deps.store) throw new ModelError("config", "Skill 执行需要持久化任务登记，任务尚未发送。");
        if (business.businessTools) {
          if (!deps.store) throw new ModelError("config", "业务工具任务需要持久化任务登记，任务尚未发送。");
          validateBusinessScope(business.businessTools, originalWorkspace!.id, request.origin || { module: "agent" });
        }
        if (originalWorkspace && (await deps.store!.workspace()).id !== originalWorkspace.id)
          throw new ModelError("config", "准备期间工作区已改变，模型任务尚未发送。");
        // Core verifies new context registrations. Existing records must be reusable
        // before rechecking live sources that may have changed since their completion.
        const storedContext = !!deps.store && ["project", "context-analysis"].includes(request.context?.bundleKind);
        if (!storedContext && (request.route.kind === "agent" || request.costConfirmed === true)) {
          await verifyPreparedContext(deps.call, request.context as ContextBundle | undefined, request.contextQuestion);
          if (cancelled.has(requestId)) throw new ModelError("cancelled", "已取消。");
        }
        if (deps.store) {
          const workspace = await deps.store.workspace();
          const draft = restoreCommandDraft(request.contextRecord?.commandInvocation, workspace.id);
          const invocation = submittedCommandInvocation(draft, { workspaceId: workspace.id, operationId: requestId, modelRunId: requestId,
            origin: request.origin || { module: "agent" }, scope: draft?.scope, cwd: request.cwd,
            generation: generationConfig(request), now: draft?.modelRunId === requestId && draft.submittedAt && Number.isFinite(Date.parse(draft.submittedAt)) ? draft.submittedAt : new Date().toISOString() });
          if (invocation) request.contextRecord = { ...request.contextRecord, commandInvocation: invocation };
          if (request.route.kind === "agent") await deps.validateAgentRequest?.(request);
          if (cancelled.has(requestId)) throw new ModelError("cancelled", "已取消。");
          const begun = await deps.store.begin({ id: requestId, workspaceId: workspace.id, origin: request.origin || { module: "agent" }, purpose: request.purpose,
            request: { prompt: request.prompt, ...(request.userQuestion ? { userQuestion: request.userQuestion } : {}), route: request.route, generation: generationConfig(request), configurationSource: request.configurationSource,
              conversation: { mode: request.conversation || "fresh", ...(request.taskSession?.threadId ? { taskSession: request.taskSession } : {}) },
              ...(request.route.kind === "native" ? { nativeAuthorization: request.costConfirmed === true } : {}),
              ...((request.origin?.module === "journal-club" || request.context?.bundleKind === "context-analysis") && request.cwd ? { cwd: request.cwd } : {}),
              ...(request.cwdAudit ? { cwdAudit: request.cwdAudit } : {}),
               ...(request.context ? { context: request.context } : {}), ...(request.contextQuestion ? { contextQuestion: request.contextQuestion } : {}), ...(request.contextRecord ? { contextRecord: request.contextRecord } : {}),
                ...(business.businessTools ? { businessTools: business.businessTools } : {}), ...(business.artifactType ? { artifactType: business.artifactType } : {}),
                ...(request.skillExecution ? { skillExecution: request.skillExecution } : {}) },
            ...(request.target ? { target: request.target } : {}) });
          run = begun.run;
          if (!begun.inferenceAllowed) {
            const pending = (await deps.store.list()).find(entry => entry.packet.id === requestId);
            if (pending) {
              const [persistence] = await deps.store.retrySave(requestId);
              if (pending.packet.state === "completed" && pending.packet.result)
                return { ...pending.packet.result as ModelResult, runId: requestId, persistence, ...(persistence?.proposalError ? { proposalError: persistence.proposalError } : {}) };
              const savedError = pending.packet.error || {};
              throw Object.assign(new ModelError(pending.packet.state === "cancelled" ? "cancelled" : categories.includes(savedError.category) ? savedError.category : "unknown", savedError.message || "原运行已结束，保存重试不会再次推理。"), { runId: requestId, persistence, conversation: savedError.conversation, activity: savedError.activity });
            }
            if (run.state === "completed" && run.result)
              return { ...run.result as ModelResult, runId: requestId, persistence: { status: "saved", workspaceId: workspace.id, revision: run.revision, durable: true } };
            throw Object.assign(new ModelError(run.state === "cancelled" ? "cancelled" : run.state === "running" ? "busy" : "unknown",
              run.error?.message || "相同运行标识已使用，原任务不会再次推理。"), { runId: requestId, conversation: run.error?.conversation, activity: run.error?.activity });
          }
          ownsRun = true;
          if (request.route.kind === "native") nativeRunWorkspaces.set(requestId, run.workspaceId);
          if ((await deps.store.workspace()).id !== workspace.id)
            throw new ModelError("config", "工作区已改变，模型任务尚未发送。");
        }
        if (storedContext) await verifyPreparedContext(deps.call, request.context as ContextBundle, request.contextQuestion);
        if (cancelled.has(requestId)) throw new ModelError("cancelled", "已取消。");
        executions.set(requestId, { ...executions.get(requestId)!, sent: { route: request.route, ...generationConfig(request), configurationSource: request.configurationSource } });
        stage(requestId, "sending");
        recordActivity(requestId, {
          ...beginAgentStreamActivity(),
          ...(request.route.kind === "provider" ? { observability: "当前 API 仅返回最终响应，工具、文件和流式执行事件不可获得。" } : {}),
        });
        let result: ModelResult & BusinessResultFields = request.route.kind === "native" ? await (async () => {
          let lastSequence = 0;
          const unsubscribe = await deps.subscribeNative?.(event => {
            if (event.runId !== requestId || event.workspaceId !== run?.workspaceId || event.sequence <= lastSequence || cancelled.has(requestId) || !running.has(requestId)) return;
            lastSequence = event.sequence;
            if (event.kind === "request.issued") inferenceStarted = true;
            if (event.kind === "text.delta") stage(requestId, "generating");
          });
          try {
            const response = await deps.call("native.agent.send", { runId: requestId, workspaceId: run?.workspaceId || request.preparedWorkspaceId });
            inferenceStarted = response.nativeReceipt?.requestCount > 0;
            return response as ModelResult;
          } finally { unsubscribe?.(); }
        })() : await runBusinessToolLoop({
          request: business, requestId, call: deps.call, cancelled: () => cancelled.has(requestId),
          invoke: async (next, toolTurn) => {
            await verifySkillExecution(deps.call, next, run?.workspaceId || next.preparedWorkspaceId || "");
            if (cancelled.has(requestId)) throw new ModelError("cancelled", "已取消。");
            stage(requestId, "generating");
            const workspaceId = run?.workspaceId || next.preparedWorkspaceId;
            if (!budgetLedger && workspaceId && (next.contextRecord?.progressiveProject === true || next.contextRecord?.progressivePaper === true)) {
              budgetLedger = createContextBudgetLedger({ workspaceId, taskId: requestId, attemptId: requestId }, contextBudgetPolicy({
                kind: next.contextRecord.progressivePaper === true ? "paper-reading" : "project-question",
                maxCharacters: Number.isSafeInteger(next.context?.maxCharacters) ? next.context!.maxCharacters : 24000,
                maxRounds: (next.businessTools?.maxCalls || 0) + 1,
              }));
            }
            const inputObserver = budgetLedger ? modelInputBudget({ ledger: budgetLedger, request: next,
              turnId: requestId + "-" + (toolTurn?.round || 0), cancelled: () => cancelled.has(requestId),
              publish: contextMeter => {
                const execution = executions.get(requestId)!, previous = execution.contextMeter;
                const measured = sameContextBudgetTurn(contextMeter.budget, previous?.budget) && !contextMeter.modelOutput && previous?.modelOutput
                  ? { ...contextMeter, modelOutput: previous.modelOutput } : contextMeter;
                executions.set(requestId, { ...execution, contextMeter: measured });
                publishActivity(requestId, activities.get(requestId) || beginAgentStreamActivity());
              } }) : undefined;
            try {
              const response = next.route.kind === "provider"
                ? await runProvider(next as ModelRequest & { route: { kind: "provider" } }, requestId, () => { inferenceStarted = true; }, inputObserver)
                : await (() => { inferenceStarted = true; return deps.agent.run(next, requestId, toolTurn, inputObserver); })();
              inputObserver?.complete(response); return response;
            } catch (problem) { inputObserver?.close(); throw problem; }
          },
        });
        if (request.route.kind === "native" && result.nativeReceipt?.completed !== true) {
          const state = cancelled.has(requestId) || (result as Row).status === "cancelled" ? "cancelled" : "failed";
          const failure = new ModelError(state === "cancelled" ? "cancelled" : "service", (result as Row).message || "原生回答未完成，已保留部分正文。");
          const persistence = await persist(state, result, failure);
          executions.set(requestId, finishExecution(executions.get(requestId)!, state, { error: { category: failure.category, message: failure.message, retryable: false }, save: persistence ? { status: persistence.status } : { status: "unavailable" } }));
          publishActivity(requestId, { ...activities.get(requestId), status: state });
          return { ...result, runId: requestId, persistence, activity: structuredClone(activities.get(requestId)) };
        }
        // A request the user stopped ends as cancelled even when an answer still arrived.
        if (cancelled.has(requestId)) throw Object.assign(new ModelError("cancelled", "已取消。"), { conversation: result.conversation, generation: result.generation });
        result = result.generation ? {
          ...result,
          generation: {
            ...result.generation,
            requested: { ...result.generation.requested, ...request.generationSelection },
            configurationSource: request.configurationSource || result.generation.configurationSource,
          },
        } : result;
        stage(requestId, "verifying");
        const execution = executions.get(requestId)!;
        const readMeter = measureContextInput({readReceipts: result.toolTrace, identity: {
          workspaceId: run?.workspaceId || request.preparedWorkspaceId || "", runId: requestId, projectId: request.origin?.projectId,
          ...(Array.isArray(request.businessTools?.paperIds) ? { paperIds: request.businessTools.paperIds } : {}),
        }, usage: result.usage || activities.get(requestId)?.usage});
        const contextMeter = execution.contextMeter ? { ...execution.contextMeter, reads: readMeter.reads,
          actualTokens: readMeter.actualTokens, modelOutput: measureContextInput({ modelOutputText: result.text }).modelOutput } : readMeter;
        executions.set(requestId, { ...execution, contextMeter, ...(result.generation?.confirmed ? { confirmed: result.generation.confirmed } : {}),
          ...(execution.firstResponseMs === undefined ? { firstResponseMs: Date.now() - execution.startedAt } : {}) });
        let proposal: Row | undefined;
        if (business.artifactType) {
          try { result.artifacts = parseBusinessArtifacts(result, business, requestId); }
          catch (failure) { result = { ...result, artifactError: failure instanceof Error ? failure.message : "业务成果结构无效，回答已保留。" }; }
        }
        if (request.parseProposal) {
          try {
            const submitted = submittedBusinessProposal(result, request, requestId);
            const parsingResult = submitted ? { ...result, text: JSON.stringify(submitted) } : result;
            const parsed = request.parseProposal(JSON.parse(JSON.stringify(parsingResult)));
            if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error("回答没有包含有效的可审核提案。");
            proposal = JSON.parse(JSON.stringify(parsed));
          }
          catch (failure) { result = { ...result, proposalError: failure instanceof Error ? failure.message : "无法从回答中提取可审核修改，完整回答已保留。" }; }
        }
        stage(requestId, "saving");
        // The durable packet says saving until Core confirms it. Keep its fingerprint stable on retry.
        const activity = finishActivity(requestId, "completed", { generation: result.generation, usage: result.usage });
        if (activity) result = { ...result, activity };
        const persistence = await persist("completed", result, undefined, proposal);
        const partial = result.truncated || result.proposalError || result.artifactError || persistence?.proposalError || persistence?.status === "pending";
        executions.set(requestId, finishExecution(executions.get(requestId)!, partial ? "partial" : "completed", {
          save: persistence ? { status: persistence.status, durable: persistence.durable, ...(persistence.error ? { error: persistence.error } : {}) } : { status: "unavailable" },
        }));
        publishActivity(requestId, { ...activities.get(requestId), status: partial ? "partial" : "completed" });
        result = { ...result, activity: structuredClone(activities.get(requestId)) };
        return persistence ? { ...result, runId: requestId, persistence, ...(persistence.proposalError ? { proposalError: persistence.proposalError } : {}) } : result;
      } catch (failure) {
        const reported = cancelled.has(requestId) ? Object.assign(new ModelError("cancelled", "已取消。"), {
          conversation: (failure as { conversation?: unknown })?.conversation,
          generation: (failure as { generation?: unknown })?.generation,
        }) : failure;
        const message =
          typeof reported === "string"
            ? reported
            : reported instanceof Error
              ? reported.message
              : "模型调用失败。";
        const error = reported instanceof ModelError ? reported : new ModelError("unknown", message);
        const failureStatus = error.category === "cancelled" ? "cancelled" : "failed";
        executions.set(requestId, finishExecution(executions.get(requestId)!, failureStatus, {
          error: { category: error.category, message: error.message, retryable: error.retryable },
          save: { status: run && ownsRun ? "saving" : "unavailable" },
        }));
        const activity = finishActivity(requestId, error.category === "cancelled" ? "cancelled" : "failed", { error: error.message,
          generation: (reported as { generation?: Row })?.generation });
        if (activity) error.activity = activity;
        const persistence = await persist(error.category === "cancelled" ? "cancelled" : "failed", undefined, error);
        if (persistence) {
          executions.set(requestId, { ...executions.get(requestId)!, save: { status: persistence.status, durable: persistence.durable,
            ...(persistence.error ? { error: persistence.error } : {}) } });
          publishActivity(requestId, activities.get(requestId)!);
          error.activity = structuredClone(activities.get(requestId));
          error.persistence = persistence;
        }
        error.runId = requestId;
        throw error;
      } finally {
        running.delete(requestId);
        nativeRunWorkspaces.delete(requestId);
        cancelled.delete(requestId);
      }
    },
    async cancel(requestId) {
      const route = running.get(requestId);
      if (!route) return;
      cancelled.add(requestId);
      if (route === "agent") await deps.agent.cancel(requestId);
      else if (route === "native") {
        const workspaceId = nativeRunWorkspaces.get(requestId);
        if (workspaceId) await deps.call("native.agent.revoke", { runId: requestId, workspaceId });
      } else await deps.call("request.cancel", { requestId });
    },
    ...(deps.store ? { retrySave: (runId?: string, options?: ModelRunSaveOptions) => deps.store!.retrySave(runId, options), pendingSaves: () => deps.store!.list() } : {}),
  };
}

/** How the connected agent is described as a route. */
export function agentRouteOption(
  state: Row,
  connectionMode: string,
): ModelRouteOption {
  const existingCli = connectionMode === "existing-cli";
  const agentKind = state?.agentKind === "claude-code" || state?.adapter === "claude-cli" ? "claude-code" : "codex";
  const models: Row[] = Array.isArray(state?.models) ? state.models : [];
  const defaultDescriptor = models.find((model) => model.isDefault === true);
  const reason = !state?.connected
    ? "尚未连接 Agent。请在右侧 Agent 面板连接。"
    : !state.inferenceReady
      ? `Agent 已连接，暂不能提问：${connectionAvailabilityReason(state)}`
      : state.turnId
        ? "Agent 正在回答，请等待结束。"
        : undefined;
  return {
    route: { kind: "agent", agentKind, ...(state?.adapter ? { adapter: state.adapter } : {}), ...(state?.backendInstance ? { backendInstance: state.backendInstance } : {}) },
    label: agentKind === "claude-code" ? "Claude Code" : state?.adapter === "acp" ? "ACP Agent" : "Codex",
    detail: agentKind === "claude-code" ? "沿用 Claude Code 的登录与提供方" : existingCli ? "沿用本机 CLI 的提供方" : "ChatGPT 订阅登录",
    ready: !reason,
    reason,
    costNote: agentKind === "claude-code"
      ? "费用和额度按 Claude Code 当前登录及提供方的规则处理。"
      : existingCli
      ? "按本机 CLI 现有提供方的规则计费。"
      : "使用 ChatGPT 订阅内的 Codex 额度；订阅不是 API 额度，不会按 API 计费。",
    needsCostConfirmation: false,
    agentKind,
    adapter: state?.adapter,
    backendInstance: state?.backendInstance,
    models,
    defaultModel: state?.defaultModel || defaultDescriptor?.model || defaultDescriptor?.id || undefined,
    generationCapabilities: state?.generationCapabilities || {
      model: models.length > 0,
      reasoningEffort: state?.adapter !== "acp" && models.some((model) => Array.isArray(model.supportedReasoningEfforts) && model.supportedReasoningEfforts.length > 0),
    },
  };
}
