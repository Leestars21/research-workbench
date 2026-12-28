import type { Row } from "../../shared/api.ts";
import type { AgentTaskContext, ContextScope, ProjectContextBundle, ProjectKnowledgeScope } from "../../shared/contracts.ts";
import type { BusinessToolScope } from "../../shared/business-contracts.ts";
import { projectToolSelection } from "../agents/research-agent-tasks.ts";

type CoreCall = (operation: string, args?: Row) => Promise<Row>;
export function isDeepResearchAdaptation(skill: Row | undefined): boolean {
  return skill?.packageName === "deep-research" && skill.route?.type === "agent" &&
    skill.metadata?.metadata?.origin === "google-gemini/demolab" && skill.metadata.metadata["workbench-adaptation"] === "0.4.5";
}
export type DeepResearchInput = {
  workspaceId: string; skillId?: string; question: string; paperIds?: string[];
  projectId?: string; cwd?: string; maxCalls?: number; allowNetwork?: boolean;
  context?: Row; contextRecord?: Row;
  expectedRevision?: number; expectedTreeHash?: string;
};

/** Opens a real frozen task; inference still waits for the existing Agent Send action. */
export async function prepareDeepResearchTask(call: CoreCall, input: DeepResearchInput): Promise<AgentTaskContext> {
  if (!input.workspaceId || !input.question.trim()) throw Error("请先打开工作区并填写研究问题。");
  const id = input.skillId || "deep-research", question = input.question.trim();
  const [loaded, settings] = await Promise.all([call("skills.read", { id }), call("settings.get")]);
  const skill = loaded.skill;
  if (!skill || skill.id !== id || !isDeepResearchAdaptation(skill)) throw Error("此对象没有当前 Workbench Deep Research 适配入口，请按普通 Skill 使用原包或先创建独立适配。");
  if (skill.enabled === false || settings.skillDisabled?.[id]) throw Error("Deep Research 已停用，请先启用。");
  if (input.expectedRevision !== undefined && skill.revision !== input.expectedRevision || input.expectedTreeHash && skill.treeHash !== input.expectedTreeHash) throw Error("Deep Research 版本已变化，请刷新后重新准备任务。");
  if (!Number.isInteger(skill.revision) || !skill.treeHash || typeof loaded.instructions !== "string") throw Error("Deep Research 版本或说明回执不完整。");
  const [original, adaptation, sourceFile] = await Promise.all([
    call("skills.read", { id, path: "upstream/SKILL.md", revision: skill.revision }),
    call("skills.read", { id, path: "ADAPTATION.md", revision: skill.revision }),
    call("skills.read", { id, path: "source.json", revision: skill.revision }),
  ]);
  for (const item of [original, adaptation, sourceFile]) {
    if (item.skill?.id !== id || item.skill?.revision !== skill.revision || item.skill?.treeHash !== skill.treeHash || typeof item.file?.text !== "string") throw Error("Deep Research 包内文件与冻结版本不一致。");
  }
  let source: Row;
  try { source = JSON.parse(sourceFile.file.text); } catch { throw Error("Deep Research 来源记录无法解析。"); }
  if (source.repository !== "google-gemini/demolab" || source.directory !== "skills/deep-research" || !/^[a-f0-9]{40}$/.test(source.commit || "") || source.license !== "Apache-2.0") throw Error("Deep Research 来源身份不符合指定原包。");
  let paperIds = [...new Set(input.paperIds || [])];
  let context = input.context, project: Row | undefined;
  let projectScope: Row | undefined;
  let scope: ContextScope | ProjectKnowledgeScope | undefined;
  if (input.projectId) {
    project = (await call("projects.get", { id: input.projectId })).project;
    if (!project) throw Error("没有取得当前项目。");
    if (project.id !== input.projectId) throw Error("项目身份已变化，请重新准备任务。");
    scope = { kind: "project", projectId: input.projectId, mode: "auto" };
    context = await call("context.project.build", { projectId: input.projectId, question, scope });
    if (context.bundleKind !== "project" || context.projectId !== input.projectId || context.question !== question) throw Error("项目资料回执与研究问题不一致。");
    await call("context.project.verify", { projectId: input.projectId, question, bundle: context });
    if (context.scope?.kind !== "project" || context.scope.projectId !== input.projectId) throw Error("项目资料选择与当前任务不一致。");
    projectScope = projectToolSelection(context as ProjectContextBundle);
    paperIds = [...new Set([...paperIds, ...(projectScope.selected?.paperIds || [])])];
  } else if (paperIds.length) {
    scope = { kind: "papers", items: paperIds };
    context ||= await call("context.build", { question, scope });
  }
  const origin = { module: "skills", objectId: id, ...(input.projectId ? { projectId: input.projectId } : {}) };
  const businessTools: BusinessToolScope = {
    formatVersion: 1, workspaceId: input.workspaceId, origin, artifactDataVersion: 1,
    toolIds: ["business.object.read", ...(projectScope ? ["business.project.context"] : []), "research.evidence.search", "research.mineru.read", "research.library.search", ...(input.allowNetwork === true ? ["research.search"] : []), "business.skill.read", "business.task.read", "business.artifact.submit"],
    paperIds, ...(input.projectId ? { projectId: input.projectId, projectScope } : {}),
    object: { kind: "skill", id, expectedVersion: skill.revision, expectedFingerprint: skill.treeHash },
    allowNetwork: input.allowNetwork === true,
    maxCalls: Math.max(1, Math.min(32, Math.floor(input.maxCalls || 24))),
  };
  return JSON.parse(JSON.stringify({
    formatVersion: 1, workspaceId: input.workspaceId, origin, title: "Deep Research", intent: "discuss",
    sourceVersion: JSON.stringify({ skillId: id, revision: skill.revision, treeHash: skill.treeHash, projectUpdatedAt: project?.updatedAt, paperIds, projectScope, question, allowNetwork: input.allowNetwork === true, snapshot: context?.snapshot }),
    skillExecution: { id, revision: skill.revision, treeHash: skill.treeHash },
    question, instructions: [loaded.instructions, "上游原文（保持原始来源）：", original.file.text, "Workbench 适配：", adaptation.file.text,
      '先保存研究计划与中间证据。最终只返回一个 JSON 对象，顶层字段为 kind、artifactType、data、sources，kind 固定为 "workbench-artifact"，artifactType 固定为 "deep-research"。data 必须包含 title 与 content（完整中文 Markdown 研究报告，包含研究问题、方法、证据、引用与未解决问题），并提供 summary、plan、findings、citations、unresolved、coverage。content 解码后保留实际段落换行。sources 每项必须有 id 和 verification（retrieved/unverified），id 对应本任务实际取得的证据或成功读取回执，URL 与读取结果一致；未取得资料保持 unverified。中间成果工具同样遵守来源字段要求。无已提供的并行工具时顺序执行。网络搜索许可为本次用户选择，不得自行扩大。',
      '最终成果封套示例：\n{"kind":"workbench-artifact","artifactType":"deep-research","data":{"title":"研究报告","content":"完整中文 Markdown 正文","summary":"简述","plan":[],"findings":[],"citations":[],"unresolved":[],"coverage":{}},"sources":[{"id":"待核验资料","verification":"unverified"}]}\n将示例内容替换为本次真实研究成果，保留字段名称。'].join("\n\n"),
    context, contextQuestion: question, scope, cwd: input.cwd,
    contextRecord: { ...(input.contextRecord || {}), skill: { id, revision: skill.revision, treeHash: skill.treeHash, source: skill.origin }, upstream: source, project: project ? { id: project.id, updatedAt: project.updatedAt } : undefined, paperIds },
    businessTools, artifactType: "deep-research",
  })) as AgentTaskContext;
}
