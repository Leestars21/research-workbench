import type { Row } from "../../shared/api.ts";
import type { GenerationConfig, ModelRequest, ModelRoute, ModelRunner } from "../../shared/contracts.ts";
import { generationConfig, generationSelection } from "../settings/generation-model.ts";
import { journalClubRequest, preparedJournalClub, savedJournalClub, type JournalClubPrepared, type JournalClubRun } from "./journal-club-model.ts";

export type JournalClubWorkflowDependencies = {
  workspaceId: string; call: (op: string, args?: Row) => Promise<Row>; models: ModelRunner;
  isCurrent: () => boolean; onSaving?: (saving: boolean) => void; onRun?: (run: JournalClubRun) => void;
  onActive?: (id: string) => void;
};

export function createJournalClubWorkflow(deps: JournalClubWorkflowDependencies) {
  let stopped = false, executing = false, cancelling = false, activeModelRunId = "";
  const current = () => { if (!deps.isCurrent()) throw Error("工作区或汇报任务已改变，本次没有继续发送模型。"); };
  const call = async (op: string, args: Row = {}, write = false) => {
    current();
    if (write) deps.onSaving?.(true);
    try { return await deps.call(op, { workspaceId: deps.workspaceId, ...args }); }
    finally { if (write) deps.onSaving?.(false); }
  };
  const read = async (id: string) => savedJournalClub(await call("journal-club.run.get", { id }), deps.workspaceId, id);

  async function prepare(input: Row) {
    return preparedJournalClub(await call("journal-club.prepare", input), deps.workspaceId);
  }
  async function start(prepared: JournalClubPrepared, input: { id: string; cwd?: string; route: ModelRoute; generation?: GenerationConfig }) {
    current();
    if (!prepared.canRun || prepared.workspaceId !== deps.workspaceId || !prepared.steps.length) throw Error("当前资料没有可执行的阅读步骤。");
    const first = prepared.steps[0];
    const request: ModelRequest = { route: input.route, origin: { module: "journal-club", objectId: input.id, ...(prepared.request.projectId ? { projectId: prepared.request.projectId } : {}) }, purpose: "组会汇报", prompt: first.prompt || "组会汇报资料准备", context: first.context, cwd: input.cwd || undefined, conversation: "fresh", ...(input.generation || {}) };
    const frozen = deps.models.prepare ? await deps.models.prepare(request) : request;
    current();
    const run = savedJournalClub(await call("journal-club.run.start", { id: input.id, prepared, route: frozen.route, cwd: frozen.cwd, cwdAudit: frozen.cwdAudit, generation: generationConfig(frozen), generationSelection: generationSelection(frozen.generationSelection), configurationSource: frozen.configurationSource }, true), deps.workspaceId, input.id);
    deps.onRun?.(run); return run;
  }
  async function record(run: JournalClubRun, stepId: string, modelRunId: string) {
    const saved = savedJournalClub(await call("journal-club.step.record", { runId: run.id, stepId, modelRunId }, true), deps.workspaceId, run.id);
    deps.onRun?.(saved); return saved;
  }
  async function execute(id: string, continueKnownFailures = false) {
    if (executing) throw Error("本汇报正在执行，重复恢复请求没有启动新步骤。");
    executing = true;
    stopped = false;
    try {
    let run = await read(id);
    const previousFailures = new Set(continueKnownFailures ? run.steps.filter(step => step.state === "failed").map(step => step.modelRunId || step.id) : []);
    for (let iteration = 0; iteration < 1000 && !stopped; iteration++) {
      current(); deps.onRun?.(run);
      const step = run.steps.find(item => !["completed", "failed", "cancelled"].includes(item.state || "ready"));
      if (!step || ["completed", "cancelled", "needs-attention", "failed", "partial"].includes(run.state)) return run;
      if (run.steps.some(item => item.state === "cancelled" || item.state === "failed" && !previousFailures.has(item.modelRunId || item.id))) return run;
      const claim = await call("journal-club.step.claim", { runId: id, stepId: step.id, expectedRevision: run.revision }, true);
      current();
      if (stopped) return read(id);
      if (claim.nextAction === "generate") {
        const request = journalClubRequest(claim, run);
        if (claim.step?.id === step.id) {
          run = { ...run, state: "running", steps: run.steps.map(item => item.id === step.id ? { ...item, ...claim.step } : item) };
          deps.onRun?.(run);
        }
        activeModelRunId = claim.modelRunId; deps.onActive?.(activeModelRunId);
        try {
          const result = await deps.models.run(request);
          if (result.persistence?.status === "pending") { run = await read(id); deps.onRun?.(run); return run; }
        }
        catch (failure) {
          if (!deps.isCurrent()) throw failure;
          try { run = await record(run, step.id, activeModelRunId); } catch { throw failure; }
          deps.onRun?.(run); return run;
        } finally { activeModelRunId = ""; deps.onActive?.(""); }
        current(); run = await record(run, step.id, claim.modelRunId);
      } else if (claim.nextAction === "persist-existing") {
        if (deps.models.retrySave) {
          const receipts = await deps.models.retrySave(claim.modelRunId);
          current();
          if (receipts.some(receipt => receipt.status === "pending")) { run = await read(id); deps.onRun?.(run); return run; }
        }
        current(); run = await record(run, step.id, claim.modelRunId);
      } else if (["wait", "needs-attention", "none"].includes(claim.nextAction)) {
        run = await read(id); deps.onRun?.(run); return run;
      } else throw Error("本步骤返回了未知执行状态，没有发送模型。");
    }
    if (!stopped) throw Error("阅读步骤超出本次执行范围，请重新读取任务记录。");
    return read(id);
    } finally { executing = false; }
  }
  async function cancel(id: string) {
    stopped = true;
    if (cancelling) return read(id);
    cancelling = true;
    try {
    const run = savedJournalClub(await call("journal-club.run.cancel", { runId: id }, true), deps.workspaceId, id);
    deps.onRun?.(run);
    if (activeModelRunId) await deps.models.cancel(activeModelRunId);
    return read(id);
    } finally { cancelling = false; }
  }
  async function retry(id: string, stepId: string, expectedRevision?: number, options: Row = {}) {
    if (executing || cancelling) throw Error("请先等待当前步骤停止，再重试未完成步骤。");
    const run = savedJournalClub(await call("journal-club.step.retry", { runId: id, stepId, expectedRevision, ...options, confirmed: true }, true), deps.workspaceId, id);
    deps.onRun?.(run); return run;
  }
  async function reprepare(id: string, expectedRevision: number, resumeCancelled = false) {
    if (executing || cancelling) throw Error("请先等待当前步骤停止，再核对变化资料。");
    const run = savedJournalClub(await call("journal-club.run.reprepare", { id, expectedRevision, resumeCancelled, confirmed: true }, true), deps.workspaceId, id);
    deps.onRun?.(run); return run;
  }
  async function recoverReport(id: string, expectedRevision: number) {
    const run = savedJournalClub(await call("journal-club.report.recover", { id, expectedRevision, confirmed: true }, true), deps.workspaceId, id);
    deps.onRun?.(run); return run;
  }
  async function reconcileTools(id: string, stepId: string) {
    const run = await read(id);
    const step = run.steps.find(item => item.id === stepId);
    if (!step?.modelRunId) throw Error("本步骤没有可核对的模型尝试。");
    let model = (await call("model.runs.get", { id: step.modelRunId })).run;
    if (model?.id !== step.modelRunId || model.workspaceId !== deps.workspaceId || model.origin?.module !== "journal-club" || model.origin?.objectId !== id || model.active !== false)
      throw Error("原模型尝试身份或活动状态待核对，本次没有重放工具。");
    const receipts: Row[] = [];
    for (const claim of Array.isArray(model.toolClaims) ? model.toolClaims : []) {
      if ((model.toolTrace || []).some((receipt: Row) => receipt.callId === claim.callId)) continue;
      const receipt = await call("business.tools.reconcile", { runId: step.modelRunId, callId: claim.callId, expectedRevision: model.revision, confirmed: true }, true);
      receipts.push(receipt);
      if (receipt.state === "needs-attention") break;
      model = (await call("model.runs.get", { id: step.modelRunId })).run;
      current();
    }
    const saved = await read(id); deps.onRun?.(saved);
    if (receipts.some(receipt => receipt.state === "needs-attention")) throw Error("工具原执行结果仍待核对。已保留原调用，本次没有重新生成成果。");
    return saved;
  }
  async function recoverSaved(id: string, stepId: string, executionEndedConfirmed = false) {
    let run = await read(id);
    current();
    const step = run.steps.find(item => item.id === stepId);
    if (!step?.modelRunId || !["claimed", "needs-attention"].includes(step.state || "")) throw Error("本步骤没有待核对的原模型任务。");
    if (deps.models.retrySave) {
      const receipts = await deps.models.retrySave(step.modelRunId, executionEndedConfirmed ? { executionEndedConfirmed: true } : undefined);
      current();
      if (executionEndedConfirmed && receipts.length === 0) throw Error("没有可恢复的原结果包。原尝试已保留，请核对原执行程序与诊断后另建任务。");
      if (receipts.some(receipt => receipt.workspaceId && receipt.workspaceId !== deps.workspaceId)) throw Error("保存回执属于另一工作区，原结果未登记。");
      if (receipts.some(receipt => receipt.status === "pending")) {
        run = await read(id); deps.onRun?.(run);
        throw Error("原结果仍待保存。请处理文件保存问题后再次核对；本次没有重新推理。");
      }
    }
    const model = (await call("model.runs.get", { id: step.modelRunId })).run;
    current();
    if (model?.id !== step.modelRunId || model.workspaceId !== deps.workspaceId || model.origin?.module !== "journal-club" || model.origin?.objectId !== id) throw Error("保存的模型结果不属于本汇报步骤，原结果未登记。");
    if (model.active !== false || !["completed", "failed", "cancelled"].includes(model.state)) throw Error("原模型任务尚未确认终态。已保留原请求，本次没有重新推理或登记。");
    return record(run, step.id, step.modelRunId);
  }
  return { prepare, start, read, execute, cancel, retry, recoverSaved, reprepare, recoverReport, reconcileTools };
}

export type JournalClubExecutionSnapshot = {
  run?: JournalClubRun; runningRunId: string; saving: boolean; error: string; activeModelRunId: string;
};
export type JournalClubExecutionDependencies = Pick<JournalClubWorkflowDependencies, "workspaceId" | "call" | "models" | "isCurrent">;

/** The existing workflow owns execution; views only observe it or issue a command. */
export function createJournalClubExecution(deps: JournalClubExecutionDependencies) {
  let snapshot: JournalClubExecutionSnapshot = { runningRunId: "", saving: false, error: "", activeModelRunId: "" };
  let valid = true, savingCount = 0;
  let execution: { id: string; promise: Promise<JournalClubRun> } | undefined;
  const listeners = new Set<() => void>();
  const isCurrent = () => valid && deps.isCurrent();
  const update = (value: Partial<JournalClubExecutionSnapshot>) => {
    snapshot = { ...snapshot, ...value };
    for (const listener of listeners) listener();
    if (typeof window !== "undefined" && (value.run || value.runningRunId !== undefined)) window.dispatchEvent(new CustomEvent("rwb-journal-club-execution-changed", { detail: { workspaceId: deps.workspaceId, runId: snapshot.run?.id || snapshot.runningRunId } }));
  };
  const workflow = createJournalClubWorkflow({ ...deps, isCurrent,
    onRun: run => update({ run }),
    onSaving: saving => { savingCount = Math.max(0, savingCount + (saving ? 1 : -1)); update({ saving: savingCount > 0 }); },
    onActive: activeModelRunId => update({ activeModelRunId }),
  });
  function execute(id: string, continueKnownFailures = false): Promise<JournalClubRun> {
    if (execution) return execution.id === id ? execution.promise : Promise.reject(Error("本工作区正在执行另一份汇报，请先停止后续步骤。"));
    const promise = Promise.resolve().then(() => workflow.execute(id, continueKnownFailures)).catch(failure => {
      update({ error: failure instanceof Error ? failure.message : String(failure) });
      throw failure;
    }).finally(() => { execution = undefined; update({ runningRunId: "" }); });
    execution = { id, promise };
    update({ runningRunId: id, error: "" });
    return promise;
  }
  const flow = { ...workflow, execute };
  return {
    flow, isCurrent, invalidate: () => { valid = false; },
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
  };
}

const workspaceExecutions = new WeakMap<ModelRunner, Map<string, ReturnType<typeof createJournalClubExecution>>>();
export function getJournalClubExecution(deps: JournalClubExecutionDependencies) {
  let workspaces = workspaceExecutions.get(deps.models);
  if (!workspaces) { workspaces = new Map(); workspaceExecutions.set(deps.models, workspaces); }
  const existing = workspaces.get(deps.workspaceId);
  if (existing?.isCurrent()) return existing;
  const session = createJournalClubExecution(deps);
  workspaces.set(deps.workspaceId, session);
  if (typeof window !== "undefined") {
    const changed = () => {
      if (session.isCurrent()) return;
      session.invalidate();
      window.removeEventListener("rwb-feedback-workspace-changed", changed);
    };
    window.addEventListener("rwb-feedback-workspace-changed", changed);
  }
  return session;
}
