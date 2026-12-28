import type { Row } from "../../shared/api.ts";
import type { GenerationConfig, ModelRequest, ModelRoute, ModelRunner } from "../../shared/contracts.ts";
import type { CoreCall } from "../research/types.ts";
import { modelFailure } from "../research/model-output.ts";
import { bindResearchHelpScope } from "../help/application-help-scope.ts";
import type { BusinessRequestFields } from "../../shared/business-contracts.ts";

export type RoleRunOptions = {
  roleId: string;
  overrides?: Row;
  question?: string;
  route?: ModelRoute;
  generation?: GenerationConfig;
  costConfirmed?: boolean;
  modelAnalysis: boolean;
  runId?: string;
  prepared?: Row;
  onUpdate?: (run: Row) => void;
  onModelRequest?: (requestId: string) => void;
  shouldStop?: () => boolean;
  leaveOpen?: () => boolean;
};

export function roleSummary(role: Row): string {
  const windows = role.calendarYears ? `按运行日期回溯${role.calendarYears}年` : (role.lookbackDays || []).map((days: number) => `${days}天`).join(" → ");
  const mode = role.impactFactorPolicy?.mode;
  const metric = mode === "strict" ? `最低JIF ${role.impactFactorPolicy.minimum}，未知值${role.impactFactorPolicy.unknownAction === "exclude" ? "排除" : "保留待核"}` : mode === "prefer-high" ? "优先较高JIF" : "JIF仅作参考";
  return `${windows} · 首页最多${role.maximumTotalDisplay}篇 · 全文阅读预算${role.maxReadingTasks}次 · ${metric}`;
}

export function latestRoleRead(run: Row, paper: Row): Row | undefined {
  const source = paper.readingSource;
  return [...(run.reads || [])].reverse().find((read: Row) => read.paperId === paper.id && (!source
    || (read.sourcePaperId === source.paperId
      && (!source.attachmentKey || read.attachmentKey === source.attachmentKey)
      && (!source.contentSha256 || read.sourceSnapshot?.contentSha256 === source.contentSha256))));
}

export function roleStageLabel(run: Row | undefined): string {
  if (!run) return "还没有开始调研";
  if (run.state === "cancelled") return "已停止，保留已有结果";
  if (run.state === "failed") return "执行异常，已保存阶段与错误原因";
  if (run.state === "interrupted") return "执行中断，已保存检查点";
  if (["completed", "partial"].includes(run.state)) return run.state === "partial" ? "本次调研部分完成，覆盖与待核查事项已保留" : run.review?.status === "skipped" && !(run.reads || []).some((read: Row) => read.status === "completed") ? "本次检索与筛选完成" : "本次调研完成";
  if (run.next === "search") return `检索文献 · 已完成${run.completedSources || 0}/${run.totalSources || 0}次查询`;
  return String(run.stage || "准备资料");
}

/** Read the actual Core records; an activity ID alone is not proof of inference. */
export async function researchModelProofs(call: CoreCall, run: Row, workspaceId: string): Promise<Row[]> {
  const records = [run.review, ...(Array.isArray(run.reads) ? run.reads : [])];
  const ids = [...new Set(records.map(record => record?.activity?.modelRunId).filter((id): id is string => typeof id === "string" && Boolean(id)))];
  return await Promise.all(ids.map(async id => {
    try {
      const value = (await call("model.runs.get", { id, workspaceId })).run;
      return value?.id === id && value.workspaceId === workspaceId && value.origin?.module === "research" && value.origin?.objectId === run.runId
        ? { id, state: value.state, verified: true } : { id, verified: false };
    } catch { return { id, verified: false }; }
  }));
}

export function roleStepLabel(run: Row, step: Row, proofs: Row[] = []): string {
  if (step.label === "模型候选分析" && run.review?.status === "skipped") return "本次未调用模型";
  if (step.label === "全文精读" && run.configSnapshot?.maxReadingTasks === 0 && (run.reads || []).length === 0) return "本次未安排全文阅读";
  if (step.label === "生成报告" && step.status === "completed" && run.state === "partial") return "成果已保存，任务部分完成";
  if (step.label === "模型候选分析" && step.status === "completed") {
    const proof = proofs.find(p => p.id === run.review?.activity?.modelRunId);
    if (!proof?.verified) return "结果已保存，模型运行尚未核实";
    if (proof.state !== "completed") return "结果已保存，模型运行尚未完成";
    if (run.review?.status === "completed" && run.review.standardOutputsComplete === false) return "分析已返回，成果仍有缺口";
  }
  if (step.label === "全文精读" && step.status === "completed") {
    const reads: Row[] = run.reads || [];
    if (!reads.length || reads.some(read => !proofs.some(proof => proof.id === read.activity?.modelRunId && proof.verified))) return "结果已保存，全文阅读尚未核实";
    if (reads.some(read => !proofs.some(proof => proof.id === read.activity?.modelRunId && proof.state === "completed"))) return "结果已保存，全文阅读尚未完成";
  }
  return ({ completed: "已完成", running: "进行中", failed: "未完成", interrupted: "已中断", partial: "部分完成" } as Row)[step.status] || "待进行";
}

/** The same frozen configuration is displayed before inference and passed to Core. */
export async function previewResearchRole(call: CoreCall, models: ModelRunner | undefined, options: RoleRunOptions): Promise<Row> {
  const runId = options.runId || crypto.randomUUID();
  const listed = await call("research.roles.list");
  const saved = (listed.items || []).find((role: Row) => role.id === options.roleId);
  if (!saved) throw Error("该角色已不可用，请重新选择。");
  const role = { ...saved, ...options.overrides };
  let generationRequest: ModelRequest | undefined;
  if (models && options.modelAnalysis && options.route) {
    const kind = options.route.kind === "agent" ? options.route.agentKind || "codex" : "provider";
    const base: ModelRequest = {
      route: options.route, ...(options.generation || {}), origin: { module: "research", objectId: runId },
      roleGeneration: options.route.kind === "agent" ? role.generationByAgent?.[kind] || (kind === "codex" ? role.generation : undefined) : undefined,
      purpose: "文献调研", prompt: "准备本次调研的生成参数", conversation: "fresh",
      costConfirmed: options.route.kind === "provider" && options.costConfirmed === true ? true : undefined,
    };
    generationRequest = models.prepare ? await models.prepare(base) : base;
  }
  const packet = { runId, roleId: options.roleId, overrides: options.overrides, question: options.question,
    route: generationRequest?.route || options.route, generation: options.generation, generationRequest };
  return { ...(await call("research.roles.run.preview", packet)), packet };
}

/** Runs saved Core steps once. Leaving a view keeps a resumable checkpoint. */
export function canRetryRoleReview(run: Row): boolean {
  return run.mode === "role" && run.state === "partial" && run.next === "done" &&
    (["failed", "interrupted", "cancelled"].includes(run.review?.status) ||
      (run.review?.status === "completed" && (run.review.standardOutputsComplete !== true || run.review.staleAfterLibraryRefresh === true))) &&
    !(run.reads || []).some((read: Row) => read.status === "generating");
}

/** Explicitly reopen a failed candidate analysis; the Core preserves its source and output history. */
export async function retryRoleReview(call: CoreCall, run: Row): Promise<Row> {
  return await call("research.roles.run.review.retry", { runId: run.runId, confirmed: true,
    expectedUpdatedAt: run.updatedAt, expectedConfigFingerprint: run.configFingerprint,
    expectedConfigurationFingerprint: run.configurationSnapshot?.fingerprint });
}

export async function runResearchRole(
  call: CoreCall,
  models: ModelRunner | undefined,
  options: RoleRunOptions,
  resume?: Row,
): Promise<Row> {
  const runId = resume?.runId || options.prepared?.packet?.runId || options.runId || crypto.randomUUID();
  let generationRequest: ModelRequest | undefined;
  if (!resume && options.prepared?.packet) generationRequest = options.prepared.packet.generationRequest;
  else if (!resume && models && options.modelAnalysis && options.route) {
    const roles = await call("research.roles.list");
    const saved = (roles.items || []).find((role: Row) => role.id === options.roleId);
    const role = { ...saved, ...options.overrides };
    const agentKind = options.route.kind === "agent" ? options.route.agentKind || "codex" : "provider";
    const base: ModelRequest = {
      route: options.route, ...(options.generation || {}),
      origin: { module: "research", objectId: runId },
      roleGeneration: options.route.kind === "agent" ? role.generationByAgent?.[agentKind] || (agentKind === "codex" ? role.generation : undefined) : undefined,
      purpose: "文献调研 · 候选分析", prompt: "准备本次文献调研的生成参数",
      conversation: "fresh", costConfirmed: options.route.kind === "provider" && options.costConfirmed === true ? true : undefined,
    };
    generationRequest = models.prepare ? await models.prepare(base) : base;
  }
  let run = resume || await call("research.roles.run.start", {
    ...(options.prepared?.packet || {}),
    runId,
    roleId: options.prepared?.packet?.roleId || options.roleId,
    overrides: options.prepared?.packet ? options.prepared.packet.overrides : options.overrides,
    question: options.prepared?.packet ? options.prepared.packet.question : options.question,
    route: options.prepared?.packet?.route || options.route,
    generation: options.prepared?.packet ? options.prepared.packet.generation : options.generation,
    generationRequest,
    expectedConfigurationFingerprint: options.prepared?.configurationSnapshot?.fingerprint,
  });
  const update = (value: Row) => { run = value; options.onUpdate?.(value); };
  update(run);
  if (resume && ["cancelled", "interrupted"].includes(run.state)) update(await call("research.roles.run.resume", { runId: run.runId }));
  const stopped = () => options.shouldStop?.() === true;
  const checkpoint = async () => {
    if (!stopped()) return false;
    if (!options.leaveOpen?.()) await call("research.roles.run.cancel", { runId: run.runId });
    update(await call("research.roles.run.status", { runId: run.runId }));
    return true;
  };
  if (run.next === "prepare") update(await call("research.roles.run.prepare", { runId: run.runId }));
  while (run.next === "search" || run.next === "screen") {
    if (await checkpoint()) return run;
    update(await call("research.roles.run.step", { runId: run.runId }));
    if (run.state === "cancelled") return run;
  }
  if (await checkpoint()) return run;

  let modelStopped = false;
  async function generate(prepared: Row, operation: string) {
    if (!models || !options.modelAnalysis || prepared.candidateCount === 0)
      return await call(operation, { runId: run.runId, paperId: prepared.paperId, status: "skipped", message: "本次仅检索与规则筛选，尚未调用模型。" });
    const requestId = `role-${crypto.randomUUID()}`;
    options.onModelRequest?.(requestId);
    try {
      const route = run.route || options.route;
      if (!route) throw Error("此任务没有保存模型执行路线，请在新任务中选择已连接的Agent。");
      const result = await models.run({
        route,
        ...(run.generation || {}),
        ...(run.generationRequest || {}),
        origin: { module: "research", objectId: run.runId },
        ...researchHelpBinding(run),
        roleGeneration: route.kind === "agent" ? run.roleGeneration || undefined : undefined,
        purpose: prepared.purpose,
        prompt: prepared.prompt,
        context: prepared.context || undefined,
        requestId,
        conversation: "fresh",
        taskSession: route.kind === "agent" ? { title: prepared.paperId ? `${prepared.record?.title || prepared.paperId} · 调研精读` : `${run.roleName} · 文献调研` } : undefined,
        costConfirmed: route.kind === "provider" && options.costConfirmed === true ? true : undefined,
      });
      if (result.truncated) modelStopped = true;
      return await call(operation, {
        runId: run.runId, paperId: prepared.paperId,
        status: result.truncated ? "failed" : "completed", text: result.text,
        outputTruncated: result.truncated,
        message: result.truncated ? "模型回答达到输出限制，保留部分结果。" : undefined,
        generation: result.generation, conversation: result.conversation,
        ...(result.activity ? { activity: result.activity } : {}),
      });
    } catch (failure) {
      const error = modelFailure(failure);
      modelStopped = true;
      return await call(operation, { runId: run.runId, paperId: prepared.paperId, status: error.category === "cancelled" ? "cancelled" : "failed", category: error.category, message: error.message,
        ...((failure as { activity?: Row })?.activity ? { activity: (failure as { activity: Row }).activity } : {}) });
    } finally { options.onModelRequest?.(""); }
  }

  if (run.next === "review") {
    const prepared = await call("research.roles.run.review.prepare", { runId: run.runId });
    update(await generate(prepared, "research.roles.run.review.finish"));
  }
  if (await checkpoint()) return run;
  if (options.modelAnalysis && !modelStopped && run.analysisOnly !== true) {
    for (;;) {
      if (await checkpoint()) return run;
      const prepared = await call("research.roles.run.read.prepare", { runId: run.runId });
      update(await call("research.roles.run.status", { runId: run.runId }));
      if (["reading-budget-complete", "no-pending-reading"].includes(prepared.status)) break;
      if (prepared.status !== "generating") continue;
      update(await generate(prepared, "research.roles.run.read.finish"));
      if (modelStopped) break;
    }
  }
  return await call("research.roles.run.finish", { runId: run.runId });
}

/** User-started reading of a linked candidate, with this run's frozen settings. */
export async function readRoleCandidate(
  call: CoreCall,
  models: ModelRunner,
  run: Row,
  paperId: string,
  options: { costConfirmed?: boolean; onRequest?: (id: string) => void },
): Promise<Row> {
  if (!run.route) throw Error("本次原先仅检索；请先选择当前模型，并确认这个新阅读步骤的生成参数。");
  const prepared = await call("research.roles.run.read.prepare", { runId: run.runId, paperId });
  if (prepared.status !== "generating") return { ...(await call("research.roles.run.status", { runId: run.runId })), actionNotice: prepared.status === "reading-budget-complete" ? "本次全文请求预算已用完；可以为下一次任务调整阅读预算，旧结果继续保留。" : "当前还没有新的可读正文，请检查所关联的全文。" };
  const requestId = `role-${crypto.randomUUID()}`;
  options.onRequest?.(requestId);
  try {
    const answer = await models.run({
      route: run.route, ...(run.generation || {}),
      ...(run.generationRequest || {}),
      origin: { module: "research", objectId: run.runId },
      ...researchHelpBinding(run),
      roleGeneration: run.route.kind === "agent" ? run.roleGeneration || undefined : undefined,
      prompt: prepared.prompt, context: prepared.context, purpose: prepared.purpose,
      taskSession: run.route.kind === "agent" ? { title: `${prepared.record?.title || paperId} · 调研精读` } : undefined,
      requestId, conversation: "fresh",
      costConfirmed: run.route?.kind === "provider" && options.costConfirmed === true ? true : undefined,
    });
    await call("research.roles.run.read.finish", { runId: run.runId, paperId, status: answer.truncated ? "failed" : "completed", outputTruncated: answer.truncated, text: answer.text, generation: answer.generation, conversation: answer.conversation,
      ...(answer.activity ? { activity: answer.activity } : {}) });
  } catch (failure) {
    const error = modelFailure(failure);
    await call("research.roles.run.read.finish", { runId: run.runId, paperId, status: error.category === "cancelled" ? "cancelled" : "failed", category: error.category, message: error.message,
      ...((failure as { activity?: Row })?.activity ? { activity: (failure as { activity: Row }).activity } : {}) });
  } finally { options.onRequest?.(""); }
  return await call("research.roles.run.finish", { runId: run.runId });
}

function researchHelpBinding(run: Row): Pick<BusinessRequestFields, "businessTools"> {
  const scope = run.generationRequest?.businessTools;
  return scope ? { businessTools: bindResearchHelpScope(scope, run.runId) } : {};
}

/** A pure search has no model request. Its first explicit reading action binds one once. */
export async function bindRoleGeneration(call: CoreCall, models: ModelRunner, run: Row, route: ModelRoute, generation: GenerationConfig, costConfirmed?: boolean): Promise<Row> {
  if (run.generationRequest?.route) return run;
  const kind = route.kind === "agent" ? route.agentKind || "codex" : "provider";
  const base: ModelRequest = {
    route, ...generation, roleGeneration: route.kind === "agent" ? run.configSnapshot?.generationByAgent?.[kind] || (kind === "codex" ? run.configSnapshot?.generation : undefined) : undefined,
    origin: { module: "research", objectId: run.runId },
    prompt: "准备这个人工全文阅读步骤的生成参数", purpose: "文献调研 · 全文精读", conversation: "fresh",
    costConfirmed: route.kind === "provider" && costConfirmed === true ? true : undefined,
  };
  const request = models.prepare ? await models.prepare(base) : base;
  return await call("research.roles.run.bind-generation", { runId: run.runId, generationRequest: request });
}
