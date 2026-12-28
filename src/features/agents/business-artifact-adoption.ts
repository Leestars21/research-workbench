import type { Row } from "../../shared/api.ts";
import { effectiveJournalClubReport } from "../journal-club/journal-club-model.ts";

type CoreCall = (operation: string, args?: Row) => Promise<Row>;
export type ArtifactAdoptionPlan = {
  kind: "note" | "evidence-matrix" | "research-graph" | "journal-club";
  runId: string; artifactFingerprint: string; workspaceId: string;
  before?: Row; targetId?: string; label: string;
};
const rows = (value: unknown): Row[] => Array.isArray(value) ? value : [];
const stableId = (run: Row, artifact: Row) => `artifact-${String(run.id).replace(/[^A-Za-z0-9-]/g, "-")}-${artifact.fingerprint}`;
function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).sort(([one], [two]) => one.localeCompare(two)).map(([key, item]) => [key, canonical(item)]));
  return value;
}
export const artifactValuesMatch = (left: unknown, right: unknown) => JSON.stringify(canonical(left)) === JSON.stringify(canonical(right));
const same = artifactValuesMatch;
const fieldsOf = (value: unknown) => rows(value).map(field => ({ name: field.name, description: field.description || "", query: field.query || "" }));
const cellMatches = (saved: Row, candidate: Row) => saved.verification === "pending" && ["paperId", "field", "value", "quote", "page", "attachmentKey", "basis"].every(key => !(key in candidate) || same(saved[key], candidate[key]));
const graphPayload = (graph: Row) => ({
  nodes: rows(graph.nodes).map(node => ({ id: node.id, position: node.position || null })).sort((one, two) => one.id.localeCompare(two.id)),
  edges: rows(graph.edges).map(edge => `${edge.source}>${edge.target}`).sort(),
});
function checkIdentity(run: Row, artifact: Row, plan?: ArtifactAdoptionPlan) {
  if (!run.id || !run.workspaceId || run.state !== "completed" || !artifact.fingerprint || artifact.runId !== run.id || artifact.workspaceId !== run.workspaceId ||
    !run.result?.artifacts?.some((item: Row) => item.fingerprint === artifact.fingerprint) ||
    plan && (plan.runId !== run.id || plan.workspaceId !== run.workspaceId || plan.artifactFingerprint !== artifact.fingerprint)) throw Error("成果与冻结的任务身份不一致，请重新读取后审核。");
  if (typeof artifact.data?.title !== "string" || !artifact.data.title.trim() || typeof artifact.data.content !== "string" || !artifact.data.content.trim()) throw Error("成果缺少完整标题或正文，尚未保存。");
}

/** Reads the actual target before review; this operation never writes a business object. */
export async function prepareArtifactAdoption(call: CoreCall, run: Row, artifact: Row): Promise<ArtifactAdoptionPlan> {
  checkIdentity(run, artifact);
  const plan: ArtifactAdoptionPlan = { kind: "note", runId: run.id, workspaceId: run.workspaceId, artifactFingerprint: artifact.fingerprint, label: "保存为研究笔记" };
  if (artifact.kind === "evidence-matrix") {
    const fields = rows(artifact.data.fields), cells = rows(artifact.data.cells);
    if (!fields.length && !cells.length) throw Error("矩阵成果没有候选字段或单元格；完整报告仍可阅读。");
    const before = await call("evidence.fields.get");
    return { ...plan, kind: "evidence-matrix", before, label: "保存矩阵候选字段与待核验证据" };
  }
  if (artifact.kind === "research-graph") {
    if (!rows(artifact.data.nodes).length || !Array.isArray(artifact.data.edges)) throw Error("图谱成果没有完整的节点与引用边。");
    return { ...plan, kind: "research-graph", targetId: stableId(run, artifact), label: "另存研究成果视图" };
  }
  if (artifact.kind === "journal-club") {
    const target = run.request?.businessTools?.object;
    if (!target || target.kind !== "journal-club") return { ...plan, label: "保存为组会计划笔记；正式生成由组会工作流执行" };
    const loaded = await call("journal-club.run.get", { id: target.id }), before = loaded.run || loaded;
    if (before.id !== target.id || before.workspaceId !== run.workspaceId || !["completed", "partial"].includes(before.state) || !before.report) throw Error("请先完成原组会工作流，再采用报告修订。");
    const reused = before.reviewedReport?.sourceModelRunId === run.id && before.reviewedReport?.artifactFingerprint === artifact.fingerprint;
    if (!reused && (before.revision !== target.expectedVersion || before.updatedAt !== target.expectedUpdatedAt)) throw Error("原组会报告在任务准备后已变化，请读取最新报告后重新提出建议。");
    return { ...plan, kind: "journal-club", targetId: target.id, before, label: "保存为这份组会汇报的修订版" };
  }
  return plan;
}

/** Saves only the reviewed module object. The caller records adoption after this receipt. */
export async function saveModuleArtifact(call: CoreCall, run: Row, artifact: Row, plan: ArtifactAdoptionPlan): Promise<{ target: Row; object: Row; notice: string }> {
  checkIdentity(run, artifact, plan);
  const data = artifact.data;
  if (plan.kind === "evidence-matrix") {
    const candidates = rows(data.cells), fields = fieldsOf(data.fields), current = await call("evidence.fields.get");
    if (fields.length && !same(fields, fieldsOf(current.fields)) && !same(fieldsOf(current.fields), fieldsOf(plan.before?.fields))) throw Error("矩阵字段在预览后已变化，请重新审核差异；已有单元格保留。");
    if (fields.length && !same(fields, rows(data.fields))) throw Error("候选字段含未规范的名称或描述，请继续完善成果后再保存。");
    if (fields.length && !same(fields, fieldsOf(current.fields))) {
      const saved = await call("evidence.fields.set", { fields, ...(current.fingerprint ? { expectedFingerprint: current.fingerprint } : {}) });
      if (!same(fieldsOf(saved.fields), fields)) throw Error("矩阵字段保存回执与候选不同，未登记采用。");
    }
    const listed = await call("evidence.list"), savedCells: Row[] = [];
    for (const [index, candidate] of candidates.entries()) {
      if (candidate.verification && candidate.verification !== "pending") throw Error("Agent 矩阵候选必须保持待核验状态。");
      const id = `${stableId(run, artifact)}-${index}`, existing = rows(listed.items).find(cell => cell.id === id);
      if (existing && !cellMatches(existing, candidate)) throw Error("这份成果的已保存候选包含后续人工修改，当前内容保留。请重新核对成果。");
      const saved = existing || await call("evidence.save", { ...candidate, id, expectedAbsent: true, verification: "pending", method: "agent-artifact", source: "Agent 成果候选", modelRunId: run.id, artifactFingerprint: artifact.fingerprint });
      if (saved.id !== id || !saved.updatedAt || !cellMatches(saved, candidate)) throw Error("矩阵单元格保存回执不一致；已保存候选保留，未登记采用。");
      savedCells.push(saved);
    }
    const checked = rows((await call("evidence.list")).items);
    if (savedCells.some(saved => !checked.some(cell => cell.id === saved.id && cell.updatedAt === saved.updatedAt && cellMatches(cell, saved)))) throw Error("保存后的矩阵单元格尚未核对成功，未登记采用。");
    return { target: { kind: "evidence-matrix", fields: fields.length > 0, cells: savedCells.map(cell => ({ id: cell.id, expectedUpdatedAt: cell.updatedAt })) }, object: { fields, cells: savedCells }, notice: `已保存 ${fields.length} 个候选字段、${savedCells.length} 条待核验证据。` };
  }
  if (plan.kind === "research-graph") {
    const listed = await call("graph.list"), existing = rows(listed.items).some(graph => graph.id === plan.targetId) ? await call("graph.get", { id: plan.targetId }) : undefined;
    if (existing && (existing.name !== data.title || !same(graphPayload(existing), graphPayload(data)))) throw Error("成果视图已有后续修改，请先核对该视图；当前图谱和草稿保留。");
    const saved = existing || await call("graph.save", { id: plan.targetId, expectedAbsent: true, name: data.title, nodes: data.nodes, edges: data.edges });
    if (saved.id !== plan.targetId || !saved.updatedAt || !saved.configFingerprint || !same(graphPayload(saved), graphPayload(data))) throw Error("成果视图的实际节点、位置或引用边与候选不同，未登记采用。");
    const checked = await call("graph.get", { id: saved.id });
    if (checked.updatedAt !== saved.updatedAt || checked.configFingerprint !== saved.configFingerprint || !same(graphPayload(checked), graphPayload(data))) throw Error("保存后的成果视图尚未核对成功，未登记采用。");
    return { target: { kind: "research-graph", mode: "create", id: saved.id, expectedUpdatedAt: saved.updatedAt, expectedFingerprint: saved.configFingerprint }, object: saved, notice: "已另存成果视图，原图谱与当前草稿保留。" };
  }
  if (plan.kind === "journal-club") {
    const saved = await call("journal-club.report.save", { id: plan.targetId, expectedRevision: plan.before?.revision, expectedUpdatedAt: plan.before?.updatedAt, modelRunId: run.id, artifactFingerprint: artifact.fingerprint, confirmed: true });
    const object = saved.run || saved, report = effectiveJournalClubReport(object);
    if (saved.localSaved !== true || object.id !== plan.targetId || object.workspaceId !== run.workspaceId || !object.updatedAt || !object.revision ||
      report?.sourceModelRunId !== run.id || report?.artifactFingerprint !== artifact.fingerprint || report?.title !== data.title || report?.text !== data.content || !same(object.report, plan.before?.report)) throw Error("组会修订保存回执与原报告或本次完整成果不同，未登记采用。");
    return { target: { kind: "journal-club", id: object.id, expectedRevision: object.revision, expectedUpdatedAt: object.updatedAt }, object, notice: "组会修订已保存，原汇报、阅读步骤和覆盖记录保留。" };
  }
  throw Error("此成果采用计划没有对应的模块保存入口。");
}
