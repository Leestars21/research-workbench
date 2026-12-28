import type { Row } from "../../shared/api.ts";
import type { GenerationConfig, ModelRequest, ModelResult, ModelRoute, ModelRunner, ModelRunOrigin } from "../../shared/contracts.ts";
import { generationConfig, generationSelection } from "../settings/generation-model.ts";
import { analysisPrepared, analysisRequest, analysisRun, type AnalysisPrepared, type AnalysisRun } from "./context-analysis-model.ts";

export type AnalysisWorkflowDependencies = {
  workspaceId: string; call: (op: string, args?: Row) => Promise<Row>; models: ModelRunner;
  isCurrent: () => boolean; onSaving?: (saving: boolean) => void; onRun?: (run: AnalysisRun) => void;
};
export function createContextAnalysisWorkflow(deps: AnalysisWorkflowDependencies) {
  let stopped = false, activeId = "", executing = false;
  const current = () => { if (!deps.isCurrent()) throw Error("工作区或资料范围已改变，本次没有继续发送模型。"); };
  const call = async (op: string, args: Row = {}, write = false) => {
    current(); if (write) deps.onSaving?.(true);
    try { return await deps.call(op, { workspaceId: deps.workspaceId, ...args }); }
    finally { if (write) deps.onSaving?.(false); }
  };
  const read = async (id: string) => analysisRun(await call("context-analysis.run.get", { id }), deps.workspaceId, id);
  const publish = (run: AnalysisRun) => { current(); deps.onRun?.(run); return run; };
  async function mutation(op: string, args: Row, id: string) {
    const response = await call(op, args, true), saved = response.run || response;
    current();
    if (saved.id !== id || saved.workspaceId !== deps.workspaceId) throw Error("保存回执的工作区或分析身份不一致，原记录已保留。");
    return publish(await read(id));
  }
  async function prepare(input: Row) { const result = analysisPrepared(await call("context-analysis.prepare", input), deps.workspaceId); current(); return result; }
  async function start(prepared: AnalysisPrepared, input: { id: string; origin: ModelRunOrigin; cwd?: string; route: ModelRoute; generation?: GenerationConfig }) {
    current();
    if (!prepared.canRun || prepared.workspaceId !== deps.workspaceId || !prepared.steps.length) throw Error("当前资料没有可执行的分析步骤。");
    const first = prepared.steps[0];
    const request: ModelRequest = { route: input.route, origin: { ...input.origin, objectId: input.id }, purpose: first.purpose, prompt: first.prompt || prepared.question, context: first.context, cwd: input.cwd || undefined, conversation: "fresh", ...input.generation, generationSelection: input.generation };
    const frozen = deps.models.prepare ? await deps.models.prepare(request) : request;
    current();
    return mutation("context-analysis.run.start", { id: input.id, prepared, origin: input.origin, route: frozen.route, cwd: frozen.cwd, cwdAudit: frozen.cwdAudit, generation: generationConfig(frozen), generationSelection: generationSelection(frozen.generationSelection), configurationSource: frozen.configurationSource }, input.id);
  }
  async function record(run: AnalysisRun, stepId: string, modelRunId: string) {
    return mutation("context-analysis.step.record", { runId: run.id, stepId, modelRunId }, run.id);
  }
  async function recoverSaved(id: string, stepId: string) {
    let run = await read(id); current();
    const step = run.steps.find(item => item.id === stepId);
    if (!step?.modelRunId || !["claimed", "needs-attention"].includes(step.state || "")) throw Error("本步骤没有待核对的原模型任务。");
    if (deps.models.retrySave) {
      const receipts = await deps.models.retrySave(step.modelRunId); current();
      if (receipts.some(receipt => receipt.workspaceId && receipt.workspaceId !== deps.workspaceId)) throw Error("保存回执属于另一工作区，原结果未登记。");
      if (receipts.some(receipt => receipt.status === "pending")) { run = publish(await read(id)); throw Error("原结果仍待保存。处理保存问题后可再次核对，本次没有重新推理。"); }
    }
    const model = (await call("model.runs.get", { id: step.modelRunId })).run; current();
    if (model?.id !== step.modelRunId || model.workspaceId !== deps.workspaceId || model.origin?.module !== run.origin.module || model.origin?.objectId !== id)
      throw Error("保存的模型结果不属于本分析步骤，原结果未登记。");
    if (model.active !== false || !["completed", "failed", "cancelled"].includes(model.state)) throw Error("原模型任务尚未确认终态，已保留原请求，本次没有重新推理。");
    return record(run, step.id, step.modelRunId);
  }
  async function execute(id: string) {
    if (executing) throw Error("本分析已经在执行，请等待当前步骤。");
    executing = true; stopped = false;
    try {
      let run = await read(id);
      for (let iteration = 0; iteration < 1000 && !stopped; iteration++) {
        current(); publish(run);
        if (["completed", "cancelled", "needs-attention", "failed"].includes(run.state)) return run;
        const step = run.steps.find(item => !["completed", "failed", "cancelled"].includes(item.state || "ready"));
        if (!step) return run;
        const claim = await call("context-analysis.step.claim", { runId: id, stepId: step.id }, true); current();
        if (stopped) return publish(await read(id));
        if (claim.nextAction === "generate") {
          const claimedRun = await read(id);
          if (stopped) return publish(await read(id));
          if (["completed", "cancelled", "needs-attention", "failed"].includes(claimedRun.state)) return publish(claimedRun);
          const claimedStep = claimedRun.steps.find(item => item.id === step.id);
          if (!claimedStep || claimedStep.modelRunId !== claim.modelRunId || claimedStep.state !== "claimed") throw Error("当前步骤的原模型任务登记不一致，本次尚未发送模型。");
          const request = analysisRequest(claim, claimedRun);
          run = publish(claimedRun);
          if (stopped) return run;
          activeId = claim.modelRunId;
          let result: ModelResult;
          try {
            result = await deps.models.run(request); current();
          } catch (failure) {
            if (!deps.isCurrent()) throw failure;
            try { run = await record(run, step.id, activeId); } catch { throw failure; }
            return run;
          } finally { activeId = ""; }
          if (result.runId && result.runId !== claim.modelRunId) throw Error("模型返回的任务身份不一致，原请求未登记。");
          if (result.persistence?.workspaceId && result.persistence.workspaceId !== deps.workspaceId) throw Error("模型保存回执属于另一工作区，原请求未登记。");
          if (result.persistence?.status === "pending") return publish(await read(id));
          run = await record(run, step.id, claim.modelRunId);
        } else if (claim.nextAction === "persist-existing") {
          run = await recoverSaved(id, step.id);
        } else if (["wait", "needs-attention", "none"].includes(claim.nextAction)) {
          run = publish(await read(id));
          const next = run.steps.find(item => !["completed", "failed", "cancelled"].includes(item.state || "ready"));
          if (claim.nextAction === "wait" && next?.kind === "reduce" && next.id !== step.id && next.state === "ready") continue;
          return run;
        }
        else throw Error("本步骤返回了未知执行状态，本次没有发送模型。");
      }
      if (!stopped) throw Error("分析步骤超出本次执行范围，请重新读取任务记录。");
      return publish(await read(id));
    } finally { executing = false; }
  }
  async function cancel(id: string) {
    stopped = true;
    const modelId = activeId;
    const run = await mutation("context-analysis.run.cancel", { runId: id }, id);
    if (modelId) {
      try { await deps.models.cancel(modelId); }
      catch (failure) { throw Error(`后续步骤已停止并保存。当前模型的中断尚未确认，请核对原结果：${failure instanceof Error ? failure.message : String(failure)}`); }
    }
    return run;
  }
  async function stopLocal() { stopped = true; if (activeId) await deps.models.cancel(activeId); }
  async function retry(id: string, stepId: string) {
    return mutation("context-analysis.step.retry", { runId: id, stepId, confirmed: true }, id);
  }
  return { prepare, start, read, execute, cancel, stopLocal, retry, recoverSaved };
}
