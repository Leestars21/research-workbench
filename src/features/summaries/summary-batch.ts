/**
 * Runs summaries for a list of papers: a check per paper, then one paper at a time and one
 * model call per step. Core prepares and stores (`summaries.*`); the model route of the
 * shell answers. Every state shown to the user is one that actually occurred: a paper is
 * "done" only when Core saved a version, and a failed or cancelled step keeps its reason.
 *
 * No React and no Tauri imports: `call` and `models` are injected, tests use stand-ins.
 */
import type { Row } from "../../shared/api.ts";
import { modelRunObservation } from "../agents/model-run-observation.ts";
import {
  ModelError,
  isModelError,
  type ModelRoute,
  type ModelRouteOption,
  type ModelRunner,
  type ModelRequest,
  type GenerationConfig,
} from "../../shared/contracts.ts";
import { generationSelection } from "../settings/generation-model.ts";

export type CoreCall = (op: string, args?: Row) => Promise<any>;
export type AttachmentScope = "auto" | "original" | "translation";
export type SummaryTargetItem = {
  paperId: string;
  attachmentKey?: string;
  title?: string;
};

export type CheckOptions = {
  templateId: string;
  /** Generate again for papers that already have a summary (saved as a new version). */
  regenerate: boolean;
  /** Papers without full text are summarised from their abstract and labelled as such. */
  allowAbstractOnly: boolean;
  attachmentScope: AttachmentScope;
};
export type BatchOptions = CheckOptions & {
  commandInvocation?: import("../commands/command-registry.ts").CommandInvocation;
  route: ModelRoute;
  /** Recorded with each result, e.g. "Codex（订阅）". */
  routeLabel?: string;
  /**
   * The user confirmed, for this task, that the chosen API service may spend its quota.
   * Set it only from a confirmation the user actually gave.
   */
  costConfirmed: boolean;
  researchQuestion?: string;
  language?: string;
  generation?: GenerationConfig;
  /** Frozen once when a multi-step task starts; saved by Core for a later continuation. */
  generationRequest?: Row;
};

export type ItemStatus =
  /** Not checked yet. */
  | "queued"
  /** Checked; will be generated. */
  | "ready"
  /** Already has a summary; left alone unless the user asks. */
  | "existing"
  /** Several PDFs and no decision: the user has to choose. */
  | "needs-attachment"
  /** Only an abstract, and abstract-level summaries were not allowed. */
  | "abstract-only"
  /** Nothing to read. */
  | "unavailable"
  | "running"
  | "done"
  /** Saved, but the model output was cut off at its limit. */
  | "incomplete"
  | "failed"
  | "cancelled"
  /** The user took it out of this run. */
  | "skipped";

export type BatchStep = {
  id: string;
  title: string;
  kind: string;
  status: string;
  attempts: number;
  model?: string;
  truncated?: boolean;
  error?: string;
  category?: string;
  modelRunId?: string;
  activity?: Row;
  text?: string;
};
export type BatchFailure = { category: string; message: string; retryable: boolean };
export type BatchItem = {
  key: string;
  paperId: string;
  title: string;
  /** The attachment the caller or the user decided; "" leaves it to the attachment scope. */
  attachmentKey: string;
  status: ItemStatus;
  message: string;
  /** Result of `summaries.prepare` for this paper. */
  check?: Row;
  /** The user asked for this paper although it already has a summary. */
  forced: boolean;
  runId?: string;
  steps: BatchStep[];
  /** The saved version, once there is one. */
  summary?: Row;
  error?: BatchFailure;
  /** The template the outcome on this row (run, steps, saved version) was generated with. */
  templateId?: string;
};
export type BatchPhase =
  | "idle"
  | "checking"
  | "checked"
  | "running"
  | "cancelling"
  | "stopped"
  | "finished";
export type BatchState = {
  phase: BatchPhase;
  items: BatchItem[];
  current?: { key: string; stepTitle: string; stepIndex: number; stepCount: number; modelRunId?: string };
  /** Why the run ended before the end of the list, in user terms. */
  stopReason?: string;
  /** Template facts returned by the last check. */
  template?: Row;
};
export type StartResult = { started: boolean; reason?: string };

/** Used when a route neither answers nor confirms a cancellation in time. */
const NOT_CONFIRMED = "模型路线没有确认停止";
/** Failures that would repeat for every further paper: the batch stops instead of going on. */
const ROUTE_FAILURES = ["not-ready", "auth", "quota", "config", "needs-confirmation", "busy"];
const BEFORE_RUN: ItemStatus[] = [
  "queued",
  "ready",
  "existing",
  "needs-attachment",
  "abstract-only",
  "unavailable",
];
/** Rows that show how a generation went. */
const REPORTED: ItemStatus[] = ["done", "incomplete", "failed", "cancelled"];
const DECISIONS: Record<string, ItemStatus> = {
  ready: "ready",
  existing: "existing",
  "needs-attachment": "needs-attachment",
  "abstract-only": "abstract-only",
  unavailable: "unavailable",
};
const SKIPS: Record<string, ItemStatus> = {
  "existing-summary": "existing",
  "needs-attachment": "needs-attachment",
  "abstract-only": "abstract-only",
  "no-source": "unavailable",
};

export function routeKey(route: ModelRoute): string {
  return route.kind === "agent"
    ? "agent"
    : `provider:${route.providerId}:${route.model || ""}`;
}
export function findRoute(
  options: ModelRouteOption[],
  route: ModelRoute,
): ModelRouteOption | undefined {
  return (
    options.find((option) => routeKey(option.route) === routeKey(route)) ||
    // The same service with its default model.
    options.find(
      (option) =>
        route.kind === "provider" &&
        option.route.kind === "provider" &&
        option.route.providerId === route.providerId &&
        !route.model,
    )
  );
}

function failureOf(error: unknown): BatchFailure {
  if (isModelError(error))
    return { category: error.category, message: error.message, retryable: error.retryable };
  const value = error as { category?: unknown; message?: unknown; retryable?: unknown } | null;
  if (value && typeof value === "object" && typeof value.category === "string")
    return {
      category: value.category,
      message: typeof value.message === "string" ? value.message : "模型调用失败",
      retryable: value.retryable === true,
    };
  return { category: "unknown", message: errorMessage(error), retryable: false };
}
function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}
function stepsOf(run: Row | undefined): BatchStep[] {
  return ((run?.steps as Row[]) || []).map((step) => ({
    id: String(step.id),
    title: String(step.title || ""),
    kind: String(step.kind || "stage"),
    status: String(step.status || "pending"),
    attempts: Number(step.attempts || 0),
    model: step.model || undefined,
    truncated: step.truncated === true,
    error: step.error?.message || undefined,
    category: step.error?.category || undefined,
    modelRunId: step.modelRunId || undefined,
    activity: step.activity || undefined,
    text: typeof step.text === "string" ? step.text : undefined,
  }));
}

export function batchProgress(state: BatchState) {
  const count = (...statuses: ItemStatus[]) =>
    state.items.filter((item) => statuses.includes(item.status)).length;
  const done = count("done", "incomplete");
  const failed = count("failed");
  const cancelled = count("cancelled");
  const waiting = count("ready");
  const running = count("running");
  const finished = done + failed + cancelled;
  const planned = finished + waiting + running;
  return {
    total: state.items.length,
    /** Papers that are, were or will be generated in this run. */
    planned,
    finished,
    done,
    incomplete: count("incomplete"),
    failed,
    cancelled,
    waiting,
    running,
    unchecked: count("queued"),
    existing: count("existing"),
    needsAttachment: count("needs-attachment"),
    abstractOnly: count("abstract-only"),
    unavailable: count("unavailable"),
    skipped: count("skipped"),
    /** Share of the planned papers that have a saved result. Failures are not progress. */
    percent: planned ? Math.round((done / planned) * 100) : 0,
  };
}

export function createSummaryBatch(deps: {
  call: CoreCall;
  models: ModelRunner;
  onChange?: (state: BatchState) => void;
  sleep?: (milliseconds: number) => Promise<void>;
  /** How often a busy agent is asked again, and the pause in between. */
  busyRetries?: number;
  busyDelayMs?: number;
  /** Papers failing in a row after which the run pauses. */
  failureLimit?: number;
  /** Papers per `summaries.prepare` call. */
  chunkSize?: number;
  /**
   * How long a cancelled request may take to end by itself. After that the step is recorded
   * as cancelled and a late answer is discarded, so a route that hangs cannot hold the run.
   */
  cancelGraceMs?: number;
}) {
  const { call, models } = deps;
  const sleep =
    deps.sleep || ((milliseconds: number) => new Promise<void>((resolve) => setTimeout(resolve, milliseconds)));
  const busyRetries = deps.busyRetries ?? 3;
  const busyDelayMs = deps.busyDelayMs ?? 4000;
  const failureLimit = deps.failureLimit ?? 3;
  const chunkSize = Math.min(100, Math.max(1, deps.chunkSize ?? 25));
  const cancelGraceMs = deps.cancelGraceMs ?? 20000;

  let state: BatchState = { phase: "idle", items: [] };
  let busy = false;
  let cancelRequested = false;
  let idleWaiters: Array<() => void> = [];
  /** Ends the busy state and lets everyone waiting in `whenIdle` go on. */
  function release() {
    busy = false;
    const waiting = idleWaiters;
    idleWaiters = [];
    waiting.forEach((resolve) => resolve());
  }
  /** The template of the last check of the whole list; "" for a list not checked yet. */
  let checkedTemplateId = "";
  let activeRequest = "";
  /** Ends the wait for the active request without its answer. */
  let abandonActive: ((reason: ModelError) => void) | undefined;
  let graceTimer: ReturnType<typeof setTimeout> | undefined;

  function snapshot(): BatchState {
    return {
      ...state,
      current: state.current ? { ...state.current } : undefined,
      items: state.items.map((item) => ({ ...item, steps: item.steps.map((step) => ({ ...step })) })),
    };
  }
  function emit() {
    deps.onChange?.(snapshot());
  }
  function find(key: string) {
    return state.items.find((item) => item.key === key);
  }

  /** Replaces the list. Refused while a check or a run is in progress. */
  function load(targets: SummaryTargetItem[]) {
    if (busy) throw new Error("当前任务仍在进行，请先取消或等待它结束。");
    const seen = new Set<string>();
    const items: BatchItem[] = [];
    for (const target of targets) {
      const key = `${target.paperId}::${target.attachmentKey || ""}`;
      if (!target.paperId || seen.has(key)) continue;
      seen.add(key);
      items.push({
        key,
        paperId: target.paperId,
        title: target.title || target.paperId,
        attachmentKey: target.attachmentKey || "",
        status: "queued",
        message: "",
        forced: false,
        steps: [],
      });
    }
    state = { phase: "idle", items };
    checkedTemplateId = "";
    emit();
  }

  /**
   * An outcome belongs to the template it was generated with. When the whole list is
   * checked for another template than last time, the rows that still show the outcome of
   * the earlier one are checked like every other paper. Nothing is lost by that: saved
   * versions and unfinished generations stay in Core, and a check for their own template
   * reports them again (as an existing summary, or as a generation that can be continued).
   */
  function planForTemplate(templateId: string) {
    const changed = Boolean(checkedTemplateId) && checkedTemplateId !== templateId;
    checkedTemplateId = templateId;
    if (!changed) return;
    let reset = false;
    for (const item of state.items) {
      if (!REPORTED.includes(item.status) || item.templateId === templateId) continue;
      item.status = "queued";
      item.message = "";
      // "Generate although it has a summary" was asked for the earlier template only.
      item.forced = false;
      item.runId = undefined;
      item.steps = [];
      item.summary = undefined;
      item.error = undefined;
      item.templateId = undefined;
      reset = true;
    }
    if (reset) emit();
  }

  async function checkItems(options: CheckOptions, only?: string[]) {
    if (!only) planForTemplate(options.templateId);
    const targets = state.items.filter((item) =>
      only ? only.includes(item.key) && item.status !== "running" : BEFORE_RUN.includes(item.status),
    );
    for (let offset = 0; offset < targets.length; offset += chunkSize) {
      if (cancelRequested) break;
      const chunk = targets.slice(offset, offset + chunkSize);
      const result = await call("summaries.prepare", {
        papers: chunk.map((item) => ({
          paperId: item.paperId,
          attachmentKey: item.attachmentKey,
          regenerate: item.forced || undefined,
        })),
        templateId: options.templateId,
        regenerate: options.regenerate,
        allowAbstractOnly: options.allowAbstractOnly,
        attachmentScope: options.attachmentScope,
      });
      state.template = result.template;
      chunk.forEach((item, index) => {
        const checked: Row | undefined = result.items?.[index];
        if (!checked) return;
        item.check = checked;
        item.title = checked.title || item.title;
        item.status = DECISIONS[checked.decision] || "unavailable";
        item.message = checked.message || "";
        item.error = undefined;
      });
      emit();
    }
  }

  /**
   * Checks every paper that has not been generated yet (or only `only`): existing
   * summaries, the attachment, full text, and whether only an abstract is available.
   */
  async function check(options: CheckOptions, only?: string[]) {
    if (busy) throw new Error("当前任务仍在进行，请先取消或等待它结束。");
    busy = true;
    cancelRequested = false;
    state.phase = "checking";
    state.stopReason = undefined;
    emit();
    try {
      await checkItems(options, only);
    } finally {
      state.phase = "checked";
      release();
      emit();
    }
  }

  async function ask(next: Row, options: BatchOptions, title: string, item: BatchItem) {
    const source = next.context?.sources?.find((entry: Row) => entry.paperId === item.paperId);
    for (let again = 0; ; again += 1) {
      // Cancelled while waiting for a busy agent: nothing more is sent.
      if (again > 0 && cancelRequested)
        return { failure: { category: "cancelled", message: "已取消", retryable: true }, record: { status: "cancelled" } as Row };
      const requestId = `${next.runId}-${next.stepId}-${next.attempt}-${again}`.slice(0, 120);
      activeRequest = requestId;
      if (state.current) { state.current.modelRunId = requestId; emit(); }
      const abandoned = new Promise<never>((_, reject) => {
        abandonActive = reject;
      });
      try {
        const result = await Promise.race([
          models.run({
            origin: { module: "summaries", objectId: next.runId },
            ...(options.generationRequest || generationSelection(options.generation)),
            route: options.route,
            purpose: next.purpose,
            prompt: next.prompt,
            context: next.context || undefined,
            ...(options.commandInvocation ? { preparedWorkspaceId: options.commandInvocation.workspaceId, contextRecord: {
              commandInvocation: { ...structuredClone(options.commandInvocation), operationId: requestId, modelRunId: requestId,
                scope: { kind: "papers", items: [{ paperId: item.paperId, ...(source?.attachmentKey ? { attachmentKey: source.attachmentKey } : {}) }] },
                origin: { module: "summaries", objectId: next.runId }, generation: options.generationRequest || generationSelection(options.generation),
                cwd: undefined, submittedAt: new Date().toISOString() }, context: next.context,
            } } : {}),
            requestId,
            conversation: "fresh",
            taskSession: options.route.kind === "agent" ? {
              title: `${title} · AI 总结`,
              ...(next.conversation ? {
                adapter: next.conversation.adapter,
                agentKind: next.conversation.agentKind,
                backendInstance: next.conversation.backendInstance,
                connectionDefaultCwd: next.conversation.connectionDefaultCwd,
                cwd: next.conversation.cwd,
                requestedCwd: next.conversation.requestedCwd,
                cwdConfirmed: next.conversation.cwdConfirmed,
                cwdSource: next.conversation.cwdSource,
                retention: next.conversation.retention,
                threadId: next.conversation.retention === "retained" ? next.conversation.threadId : undefined,
              } : {}),
            } : undefined,
            costConfirmed: options.route.kind === "provider" && options.costConfirmed === true ? true : undefined,
          }),
          abandoned,
        ]);
        return {
          failure: undefined,
          record: {
            status: "done",
            ...modelRunObservation(result, requestId),
            text: result.text,
            model: result.model,
            route: result.route,
            providerId: result.providerId,
            truncated: result.truncated === true,
            usage: result.usage || undefined,
            elapsedMs: result.elapsedMs,
            generation: result.generation,
            conversation: result.conversation,
          } as Row,
        };
      } catch (error) {
        const failure = failureOf(error);
        const conversation = isModelError(error) ? error.conversation : undefined;
        const observation = modelRunObservation(error, requestId);
        const text = error && typeof error === "object" && "text" in error && typeof error.text === "string" ? error.text : undefined;
        if (failure.category === "cancelled")
          return { failure, record: { status: "cancelled", text, conversation, ...observation } as Row };
        if (failure.category === "busy" && again < busyRetries && !cancelRequested) {
          await sleep(busyDelayMs);
          continue;
        }
        return {
          failure,
          record: {
            status: "failed",
            ...observation,
            text,
            category: failure.category,
            message: failure.message,
            retryable: failure.retryable,
            conversation,
          } as Row,
        };
      } finally {
        activeRequest = "";
        abandonActive = undefined;
        if (graceTimer) clearTimeout(graceTimer);
        graceTimer = undefined;
      }
    }
  }

  /** Generates one paper. Returns false when the whole run has to stop. */
  async function runItem(item: BatchItem, options: BatchOptions, resume: boolean): Promise<boolean> {
    const continuing = resume && Boolean(item.runId);
    if (!continuing) {
      item.runId = undefined;
      item.steps = [];
      item.templateId = options.templateId;
    }
    item.status = "running";
    item.message = "";
    item.error = undefined;
    emit();
    let started: Row;
    try {
      started = continuing
        ? await call("summaries.run.retry", { runId: item.runId })
        : await call("summaries.run.start", {
              paperId: item.paperId,
              attachmentKey: item.attachmentKey,
              templateId: options.templateId,
              regenerate: options.regenerate || item.forced,
              allowAbstractOnly: options.allowAbstractOnly,
              attachmentScope: options.attachmentScope,
              researchQuestion: options.researchQuestion || undefined,
              language: options.language || undefined,
              expectedPlanFingerprint: item.check?.readingPlan?.fingerprint || undefined,
              generationRequest: options.generationRequest,
              route: {
                ...options.route,
                label: options.routeLabel,
              },
            });
    } catch (error) {
      item.status = "failed";
      item.error = { category: "core", message: errorMessage(error), retryable: true };
      item.message = item.error.message;
      emit();
      return true;
    }
    if (started.status === "skipped") {
      // What Core found when it looked again decides, not the earlier check.
      item.status = SKIPS[started.reason] || "unavailable";
      item.message = started.message || "";
      item.check = started.check || item.check;
      emit();
      return true;
    }
    item.runId = started.run?.id;
    const generationRequest = continuing && started.run?.generationRequest
      ? started.run.generationRequest : options.generationRequest;
    const taskOptions = generationRequest
      ? { ...options, generationRequest, route: generationRequest.route || options.route }
      : options;
    item.steps = stepsOf(started.run);
    let next: Row | null = started.next || null;
    let goOn = true;
    while (next) {
      state.current = {
        key: item.key,
        stepTitle: String(next.title || ""),
        stepIndex: Number(next.index || 0),
        stepCount: Number(next.total || 1),
      };
      emit();
      if (cancelRequested) {
        const stopped = await call("summaries.run.cancel", { runId: item.runId });
        item.steps = stepsOf(stopped.run);
        item.status = "cancelled";
        item.message = "已取消。已完成的步骤保留，可以继续生成。";
        goOn = false;
        break;
      }
      const answer = await ask(next, taskOptions, item.title, item);
      let recorded: Row;
      try {
        recorded = await call("summaries.run.record", {
          runId: next.runId,
          stepId: next.stepId,
          outcome: answer.record,
        });
      } catch (error) {
        item.status = "failed";
        item.error = { category: "core", message: errorMessage(error), retryable: true };
        item.message = item.error.message;
        break;
      }
      item.steps = stepsOf(recorded.run);
      if (answer.failure?.category === "cancelled") {
        item.status = "cancelled";
        item.message = "已取消。已完成的步骤保留，可以继续生成。";
        if (answer.failure.message === NOT_CONFIRMED)
          item.message += "模型路线没有确认停止，这一步迟到的回答会被丢弃；使用 API 服务时，这次调用仍可能计费。";
        goOn = false;
        break;
      }
      if (answer.failure && ROUTE_FAILURES.includes(answer.failure.category)) {
        // The next paper would fail the same way. Keep the run so it can be continued.
        if (recorded.next) {
          const stopped = await call("summaries.run.cancel", { runId: item.runId });
          item.steps = stepsOf(stopped.run);
        }
        item.status = "failed";
        item.error = answer.failure;
        item.message = answer.failure.message;
        state.stopReason = `模型路线不可用，已暂停：${answer.failure.message}`;
        goOn = false;
        break;
      }
      if (recorded.summary) {
        item.summary = recorded.summary;
        item.status = recorded.summary.status === "incomplete" ? "incomplete" : "done";
        item.message =
          item.status === "incomplete"
            ? "已保存，但模型输出被截断，内容不完整。"
            : `已保存为 ${recorded.summary.templateName || "总结"} v${recorded.summary.version}`;
        break;
      }
      next = recorded.next || null;
      if (!next) {
        const failedStep = item.steps.find((step) => step.status === "failed");
        item.status = "failed";
        item.error = answer.failure || {
          category: failedStep?.category || "unknown",
          message: failedStep?.error || "有步骤没有完成",
          retryable: true,
        };
        item.message = failedStep
          ? `步骤“${failedStep.title}”失败：${failedStep.error || "原因未知"}`
          : "有步骤没有完成";
      }
    }
    state.current = undefined;
    emit();
    return goOn;
  }

  async function run(options: BatchOptions, pick: (item: BatchItem) => boolean, resume: boolean): Promise<StartResult> {
    if (busy) return { started: false, reason: "当前任务仍在进行。" };
    // Taken before the first await, so that nothing else can start in between.
    busy = true;
    // Initialise once: a cancellation received during the route query must survive it.
    cancelRequested = false;
    state.stopReason = undefined;
    const refuse = (reason: string): StartResult => {
      state.stopReason = reason;
      release();
      emit();
      return { started: false, reason };
    };
    // The route is looked up again now: it may have changed since the user chose it.
    let chosen: ModelRouteOption | undefined;
    try {
      chosen = findRoute(await models.routes(), options.route);
    } catch (error) {
      return refuse(`无法确认模型路线：${errorMessage(error)}`);
    }
    if (!chosen) return refuse("所选的模型路线已不存在，请重新选择。");
    if (!chosen.ready) return refuse(chosen.reason || "所选的模型路线尚未就绪。");
    if (chosen.needsCostConfirmation && options.costConfirmed !== true)
      return refuse("这条路线会消耗 API 服务的额度，需要先为本次任务确认费用。");
    try {
      const request: ModelRequest = {
        ...generationSelection(options.generation),
        route: options.route,
        purpose: "AI 总结",
        prompt: "AI 总结",
        costConfirmed: options.costConfirmed,
      };
      const fixed = models.prepare ? await models.prepare(request) : request;
      options = { ...options, route: fixed.route, generationRequest: {
        ...generationSelection(fixed),
        generationPrepared: fixed.generationPrepared,
        generationSelection: fixed.generationSelection,
        configurationSource: fixed.configurationSource,
        route: { ...fixed.route },
      } };
      if (!resume && state.items.some((item) => item.status === "queued")) {
        state.phase = "checking";
        emit();
        await checkItems(options);
      }
      state.phase = cancelRequested ? "cancelling" : "running";
      emit();
      let failuresInARow = 0;
      for (const item of state.items) {
        if (cancelRequested) break;
        if (!pick(item)) continue;
        const goOn = await runItem(item, options, resume);
        if (!goOn) break;
        if (item.status === "failed") {
          failuresInARow += 1;
          if (failuresInARow >= failureLimit) {
            state.stopReason = `连续 ${failuresInARow} 篇失败，已暂停。请检查模型路线后再继续。`;
            break;
          }
        } else if (item.status === "done" || item.status === "incomplete") {
          failuresInARow = 0;
        }
      }
    } catch (error) {
      state.stopReason = errorMessage(error);
    } finally {
      if (cancelRequested && !state.stopReason) state.stopReason = "已取消。";
      state.phase = state.stopReason ? "stopped" : "finished";
      state.current = undefined;
      release();
      emit();
    }
    return { started: true };
  }

  return {
    getState: snapshot,
    isBusy: () => busy,
    /** Resolves once no check and no run is in progress (at once when there is none). */
    whenIdle: () => (busy ? new Promise<void>((resolve) => idleWaiters.push(resolve)) : Promise.resolve()),
    load,
    check,
    /** Generates every paper that is ready. Calling it again continues after a stop. */
    start: (options: BatchOptions) => run(options, (item) => item.status === "ready", false),
    /** Runs the failed and cancelled papers again; only their unfinished steps are asked. */
    retryFailed: (options: BatchOptions) =>
      run(options, (item) => item.status === "failed" || item.status === "cancelled", true),
    /** Continues one paper, optionally from an unfinished run of an earlier session. */
    retryItem(key: string, options: BatchOptions, runId?: string) {
      const item = find(key);
      if (item && runId) item.runId = runId;
      return run(options, (candidate) => candidate.key === key, Boolean(item?.runId));
    },
    /** Asks the running request to stop. The states follow from what then really happens. */
    async cancel() {
      if (!busy) return;
      cancelRequested = true;
      if (state.phase === "running") state.phase = "cancelling";
      emit();
      const request = activeRequest;
      if (request) {
        // The pending request decides how it ends: as cancelled, or with its real result.
        // Only a route that does neither in time is given up on.
        const abandon = abandonActive;
        if (graceTimer) clearTimeout(graceTimer);
        graceTimer = setTimeout(() => {
          if (activeRequest === request) abandon?.(new ModelError("cancelled", NOT_CONFIRMED, true));
        }, cancelGraceMs);
        try {
          await models.cancel(request);
        } catch {
          // Nothing to add: the request is still watched by the timer above.
        }
      }
    },
    /** Records the attachment the user chose for a paper; check it again afterwards. */
    setAttachment(key: string, attachmentKey: string) {
      const item = find(key);
      if (!item || item.status === "running") return;
      item.attachmentKey = attachmentKey;
      // An unfinished run read another attachment: it is not continued with this one.
      item.runId = undefined;
      item.steps = [];
      item.status = "queued";
      item.message = "";
      emit();
    },
    /** Marks a paper to be generated although it already has a summary. */
    setForced(key: string, forced: boolean) {
      const item = find(key);
      if (!item || item.status === "running") return;
      item.forced = forced;
      item.runId = undefined;
      item.steps = [];
      item.status = "queued";
      emit();
    },
    skip(key: string) {
      const item = find(key);
      if (!item || !BEFORE_RUN.includes(item.status)) return;
      item.status = "skipped";
      item.message = "已从本次任务中跳过";
      emit();
    },
    unskip(key: string) {
      const item = find(key);
      if (!item || item.status !== "skipped") return;
      item.status = "queued";
      item.message = "";
      emit();
    },
    /**
     * Takes over a run that an earlier session left unfinished (`summaries.run.get`), so
     * that retrying the paper continues it instead of starting again.
     */
    adopt(key: string, run: Row) {
      const item = find(key);
      if (!item || item.status === "running" || !run?.id || run.status === "done") return;
      item.runId = String(run.id);
      item.steps = stepsOf(run);
      item.templateId = run.template?.id ? String(run.template.id) : undefined;
      item.status = run.status === "failed" ? "failed" : "cancelled";
      const done = item.steps.filter((step) => step.status === "done").length;
      item.message = `上次生成未完成（已完成 ${done}/${item.steps.length} 步），可以继续。`;
      item.error = undefined;
      emit();
    },
  };
}
export type SummaryBatch = ReturnType<typeof createSummaryBatch>;
