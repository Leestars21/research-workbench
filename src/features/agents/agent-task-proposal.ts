import type { Row } from "../../shared/api.ts";
import type { AgentTaskContext, ModelResult } from "../../shared/contracts.ts";
import { parseSkillProposal } from "../skills/skill-management.ts";
import { generationFields, generationProblem } from "../settings/generation-model.ts";

const fields: Record<string, string[]> = {
  note: ["title", "content"],
  project: ["name", "description", "question", "conclusions", "workingDirectory"],
  template: ["name", "description", "mode", "language", "maxCharacters", "steps", "merge"],
  "automation-task": ["name", "query", "schedule", "windowDays", "days", "limit", "queries", "workingDirectory"],
  "research-role": ["name", "track", "question", "background", "analysisFocus", "instructions", "reportTemplate", "generation", "generationByAgent", "sourceWorkspace", "diaryPath", "lookbackDays", "queryGroups", "maxSourceRequests", "perQuery", "maxCandidates", "maxReadingTasks", "readingCharacters", "weights", "minimumTargets", "maximumDisplay", "maximumTotalDisplay", "maximumManualDisplay", "minimumCoreFit", "impactFactorPolicy", "journalPreferences", "includeConferences", "includePreprints", "requiredTerms", "excludedTerms", "deferredTopics", "localResources", "libraryScopes", "primaryStage", "boundaries", "stages", "workflowInputs", "specialRules", "calendarYears", "earlyPaperExceptions", "researchFitPolicy"],
  "research-graph": ["nodes", "edges"],
};
const protectedFields = new Set(["id", "configVersion", "configFingerprint", "version", "fingerprint", "createdAt", "updatedAt", "origin", "sourceSchedule", "status", "enabled", "systemScheduleRegistered", "executionMode", "connectionId", "configurationPath", "compatibilityValidated"]);

function object(value: unknown): value is Row { return Boolean(value) && typeof value === "object" && !Array.isArray(value); }

function roleGeneration(value: unknown): void {
  if (!object(value) || Object.keys(value).some(key => !generationFields.includes(key as typeof generationFields[number])))
    throw Error("角色生成设置只接受公开模型参数，不能修改连接、认证或执行方式。");
  const problem = generationProblem(value);
  if (problem) throw Error(problem);
}

function boundedRoleText(value: unknown, maximum: number): boolean {
  return typeof value === "string" && Array.from(value).length <= maximum && !value.includes("\0");
}

function roleProposalFields(after: Row): void {
  if (after.instructions !== undefined && !boundedRoleText(after.instructions, 20000))
    throw Error("角色执行说明须为不超过20000字的文本。");
  if (after.generation !== undefined) roleGeneration(after.generation);
  if (after.generationByAgent !== undefined) {
    if (!object(after.generationByAgent) || Object.keys(after.generationByAgent).some(key => !["codex", "claude-code"].includes(key)))
      throw Error("角色 Agent 生成设置只接受 Codex 和 Claude Code 的公开参数。");
    Object.values(after.generationByAgent).forEach(roleGeneration);
  }
  if (after.calendarYears !== undefined && (!Number.isInteger(after.calendarYears) || after.calendarYears < 1 || after.calendarYears > 100))
    throw Error("历年检索窗口须为1至100年的整数。");
  if (after.researchFitPolicy !== undefined && (!object(after.researchFitPolicy) || after.researchFitPolicy.mode !== "configured" || Object.keys(after.researchFitPolicy).some(key => key !== "mode")))
    throw Error("专项研究适配规则只接受 configured 模式。");
  if (after.workflowInputs !== undefined) {
    if (!Array.isArray(after.workflowInputs) || after.workflowInputs.length > 24)
      throw Error("每个角色最多指定24份调研资料。");
    const ids = new Set<string>();
    for (const input of after.workflowInputs) {
      if (!object(input) || Object.keys(input).some(key => !["id", "label", "kind", "path", "required", "lineStart", "lineEnd"].includes(key)) ||
          !boundedRoleText(input.id, 80) || !input.id.trim() || ids.has(input.id) ||
          !["profile", "rules", "history", "context", "readable-index"].includes(input.kind) ||
          !boundedRoleText(input.path, 2000) || !/^(?:[A-Za-z]:[\\/]|\\\\[^\\/]+[\\/][^\\/]+[\\/]|\/)/.test(input.path) ||
          input.label !== undefined && !boundedRoleText(input.label, 200) || input.required !== undefined && typeof input.required !== "boolean")
        throw Error("调研资料需要独立标识、明确用途和绝对文件路径，不能带入运行或认证字段。");
      ids.add(input.id);
      if ((input.lineStart !== undefined || input.lineEnd !== undefined) &&
          (!Number.isSafeInteger(input.lineStart) || !Number.isSafeInteger(input.lineEnd) || input.lineStart < 1 || input.lineEnd < input.lineStart))
        throw Error("调研资料选段须同时提供有效的起始行和结束行。");
    }
  }
  if (after.earlyPaperExceptions !== undefined) {
    if (!Array.isArray(after.earlyPaperExceptions) || after.earlyPaperExceptions.length > 30)
      throw Error("早期方法论文例外最多30篇。");
    for (const paper of after.earlyPaperExceptions) {
      if (!object(paper) || Object.keys(paper).some(key => !["doi", "title", "reason"].includes(key)) ||
          !boundedRoleText(paper.reason, 1000) || !paper.reason.trim() ||
          paper.doi !== undefined && !boundedRoleText(paper.doi, 2000) || paper.title !== undefined && !boundedRoleText(paper.title, 2000) ||
          ![paper.doi, paper.title].some(value => typeof value === "string" && value.trim()))
        throw Error("早期论文例外需要 DOI 或题名及具体方法价值依据。");
    }
  }
  if (after.specialRules !== undefined) {
    const rules = after.specialRules;
    const forbidden = ["track", "specialRules", "workflowInputs", "sourceWorkspace", "diaryPath", "localResources"];
    if (!object(rules) || Object.keys(rules).some(key => forbidden.includes(key) || protectedFields.has(key) || !fields["research-role"].includes(key)))
      throw Error("专项覆盖规则不能修改角色身份、轨道、资料入口、连接或嵌套专项规则。");
    roleProposalFields(rules);
  }
}

/** A persisted parser id rebuilds the same proposal contract on every conversation turn. */
export function parseAgentTaskProposal(result: ModelResult, task: AgentTaskContext): Row {
  if (result.truncated) throw Error("回答未完整返回，修改建议暂不能保存；完整任务记录仍可查看。");
  if (!task.parser || !task.target || !["create", "update"].includes(task.intent)) throw Error("任务没有明确的修改目标，回答已保留。");
  const kind = task.parser === "template" ? "template" : task.parser;
  const mode = task.intent === "create" ? "create" : "update";
  if (task.target.kind !== kind || task.target.mode !== mode) throw Error("任务解析方式与原修改目标不一致。");
  if (kind === "skill") return parseSkillProposal(result, mode);
  let value: Row;
  try {
    const text = result.text.trim().replace(/^```(?:json)?\s*/i, "").replace(/\s*```$/, "");
    value = JSON.parse(text);
  } catch { throw Error("Agent 未返回完整的结构化修改建议，回答已保留。可以在对话中继续修改。"); }
  if (!object(value)) throw Error("修改建议必须包含一个完整对象。");
  // Earlier template prompts used a named template envelope. Preserve its identity check.
  if (kind === "template" && object(value.template) && !value.after) {
    if (Object.keys(value).some(key => !["summary", "template"].includes(key))) throw Error("模板建议包含未知配置。");
    if (value.template.id && value.template.id !== task.target.id) throw Error("模板建议改变了原对象身份。");
    const after = { ...value.template };
    delete after.id;
    value = { kind, mode, after, explanation: typeof value.summary === "string" ? value.summary : "" };
  }
  if (Object.keys(value).some(key => !["kind", "mode", "after", "explanation"].includes(key)) ||
      value.kind !== undefined && value.kind !== kind || value.mode !== undefined && value.mode !== mode || !object(value.after))
    throw Error("修改建议的对象类型、操作或字段结构不匹配。");
  const after = value.after;
  if (!Object.keys(after).length || Object.keys(after).some(key => protectedFields.has(key) || fields[kind] && !fields[kind].includes(key)))
    throw Error("修改建议包含不可修改或未知的字段，原对象保留。");
  if (kind === "note" && typeof after.content !== "string") throw Error("笔记建议必须提供修改后的完整正文。");
  if (kind === "template" && (!Array.isArray(after.steps) || !after.steps.length || after.steps.some((step: unknown) => !object(step))))
    throw Error("模板建议必须提供完整的阶段配置。");
  if (kind === "automation-task" && mode === "create" && (typeof after.name !== "string" || typeof after.query !== "string"))
    throw Error("新任务建议缺少名称或检索问题。");
  if (kind === "research-role") roleProposalFields(after);
  if (kind === "research-graph") {
    if (!Array.isArray(after.nodes) || !Array.isArray(after.edges) ||
        after.nodes.some((node: unknown) => !object(node) || typeof node.id !== "string" || Object.keys(node).some(key => !["id", "position"].includes(key)) || node.position !== undefined && (!object(node.position) || Object.keys(node.position).some(key => !["x", "y"].includes(key)) || !Number.isFinite(node.position.x) || !Number.isFinite(node.position.y))) ||
        after.edges.some((edge: unknown) => !object(edge) || typeof edge.source !== "string" || typeof edge.target !== "string" || Object.keys(edge).some(key => !["source", "target"].includes(key))))
      throw Error("图谱建议只能调整已有文献节点、位置和关系，不能改写文献事实。");
  }
  return { kind, mode, after, explanation: typeof value.explanation === "string" ? value.explanation : "" };
}
