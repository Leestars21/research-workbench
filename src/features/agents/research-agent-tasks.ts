import type { AgentTaskContext, ModelRunOrigin, ProjectContextBundle, WorkbenchHost } from "../../shared/contracts.ts";
import { callInWorkspace, type Row } from "../../shared/api.ts";
import type { BusinessArtifactKind, BusinessToolScope } from "../../shared/business-contracts.ts";

const localPaperTools = ["research.library.search", "research.evidence.search", "research.mineru.read"];
const ids = (values: unknown[]) => [...new Set(values.filter((value): value is string => typeof value === "string" && !!value.trim()))];
function paperIds(scope?: Row, context?: Row, snapshot?: Row): string[] {
  const selected = scope?.kind === "papers" ? (scope.items || []).map((item: string | Row) => typeof item === "string" ? item : item.paperId)
    : scope?.kind === "paper" || scope?.kind === "attachment" ? [scope.paperId] : undefined;
  if (selected) return ids(selected);
  return ids([...(context?.items || []).map((item: Row) => item.paperId), ...(context?.sources || []).map((item: Row) => item.paperId),
    ...(snapshot?.checkedPaperIds || []), ...(snapshot?.data?.nodes || []).map((item: Row) => item.id), ...(snapshot?.run?.request?.paperIds || snapshot?.chosen || [])]);
}
function grant(workspaceId: string, origin: ModelRunOrigin, papers: string[], extra: string[] = [], allowNetwork = false): BusinessToolScope {
  return { formatVersion: 1, workspaceId, origin, artifactDataVersion: 1, toolIds: [...extra, ...(papers.length ? localPaperTools : []), "business.task.read", "business.artifact.submit", ...(allowNetwork ? ["research.search"] : [])], paperIds: papers, allowNetwork, maxCalls: 12 };
}
export function projectToolSelection(bundle: ProjectContextBundle): Row {
  if (bundle.scope.mode === "selected") return bundle.scope;
  const selected: Row = { paperIds: [], noteIds: [], sessionIds: [], messageIds: [], fileIds: [] };
  for (const source of [...(bundle.sources || []), ...(bundle.items || [])]) {
    const key = source.sourceKind === "paper" ? "paperIds" : source.sourceKind === "note" ? "noteIds" : source.sourceKind === "user-file" ? "fileIds" : source.sourceKind === "discussion" ? "messageIds" : "";
    const id = source.sourceKind === "paper" ? source.paperId || source.sourceId : source.sourceKind === "discussion" ? source.locator?.messageId || source.sourceId : source.sourceId || source.id;
    if (key && id) selected[key].push(id);
  }
  for (const key of Object.keys(selected)) selected[key] = ids(selected[key]);
  return { kind: "project", projectId: bundle.projectId, mode: "selected", selected };
}
function resultInstruction(kind: BusinessArtifactKind): string {
  const shape = kind === "evidence-matrix" ? 'data.fields 为完整候选字段列表 [{"name":"字段","description":"说明","query":"检索词"}]；data.cells 为候选单元格 [{"paperId":"真实授权ID","field":"字段名","value":"值","quote":"实际原文或空串","page":null,"verification":"pending"}]。字段或单元格无需修改时返回空列表。不得冒认人工核验。'
    : kind === "research-graph" ? 'data.nodes 为完整候选节点 [{"id":"真实授权文献ID","position":{"x":0,"y":0}}]；data.edges 为完整引用边 [{"source":"ID","target":"ID"}]。只用冻结范围中的真实ID与已获取引用边；未知关系在正文说明，不构造保存边。'
    : kind === "journal-club" ? 'data.sections 必须含 background/problem/objective/theory/methods/results/novelty/limitations/future 九节，每节 {"id":"小节ID","title":"中文标题","text":"完整中文正文","figureIds":[],"sourceReferences":[]}。data.content 必须依上述顺序等于各节“## 标题\\n\\n正文”以两个换行拼接。图片和引用只关联本次真实提供的ID；未读资料与覆盖缺口写入对应正文。' : '';
  return `\n\n准备最终成果时，返回一个完整JSON封套 {"kind":"workbench-artifact","artifactType":"${kind}","data":{"title":"中文标题","content":"完整中文Markdown正文"},"sources":[{"id":"真实来源或读取回执ID","verification":"retrieved或unverified"}]}。data.content 必须包含可独立阅读的全部成果，不能只给摘要、路径或指向聊天。${shape} 来源读取必须有实际回执或本次冻结证据。成果先保留为候选，由用户在来源页面审核采用。`;
}

/** The sidebar receives a snapshot, so later page edits cannot alter an opened task. */
export function researchAgentTask(input: Omit<AgentTaskContext, "formatVersion">): AgentTaskContext {
  let task = input;
  if (!input.businessTools && input.parser === "research-graph" && input.target?.kind === "research-graph") {
    const papers = ids([...(input.contextRecord?.knownPapers || []).map((paper: Row) => paper.id), ...(input.contextRecord?.graph?.nodes || []).map((paper: Row) => paper.id)]);
    const tools = grant(input.workspaceId, input.origin, papers, ["business.object.read", "business.proposal.submit"]);
    tools.toolIds = tools.toolIds.filter(id => id !== "business.artifact.submit");
    tools.object = { kind: "research-graph", id: input.target.id, expectedUpdatedAt: input.target.expectedUpdatedAt, expectedFingerprint: input.target.expectedFingerprint };
    task = { ...input, businessTools: tools };
  } else if (!input.businessTools && input.parser === "research-role" && input.target?.kind === "research-role") {
    const updating = input.target.mode === "update";
    const tools: BusinessToolScope = {
      formatVersion: 1, workspaceId: input.workspaceId, origin: input.origin,
      toolIds: [...(updating ? ["business.object.read"] : []), "business.proposal.submit"],
      ...(updating ? { object: { kind: "research-role", id: input.target.id, expectedVersion: input.target.expectedVersion,
        expectedUpdatedAt: input.target.expectedUpdatedAt, expectedFingerprint: input.target.expectedFingerprint } } : {}),
      allowNetwork: false, maxCalls: 8,
    };
    task = { ...input, businessTools: tools, instructions: `${input.instructions}\n${updating ? "先使用 business.object.read 核对本次绑定的角色及版本。" : "角色身份 after.id 由应用分配，禁止自行提供。"}queryGroups 每项必须有独立的检索组 id、label、terms、weight 和 minimumQueries；minimumQueries 是含 OpenAlex/Crossref 的非负整数对象，各值不得超过本组 terms 数量。修改检索组时提供完整列表。maxSourceRequests 缺省沿用应用配置，如提供必须为1至200整数；创建或修改配置不执行查询。通过 business.proposal.submit 提交配置建议，工具不保存配置或启动调研。` };
  }
  return JSON.parse(JSON.stringify({ formatVersion: 1, ...task })) as AgentTaskContext;
}

/** Compares the editable graph payload; fetched titles and derived relations are not edits. */
export function graphDraftMatches(draft: Row, saved: Row): boolean {
  const key = (value: Row) => JSON.stringify({
    name: value.name,
    nodes: (value.nodes || []).map((node: Row) => ({ id: node.id, position: node.position })).sort((a: Row, b: Row) => a.id.localeCompare(b.id)),
    edges: (value.edges || []).map((edge: Row) => `${edge.source}>${edge.target}`).sort(),
    view: value.view,
  });
  return key(draft) === key(saved);
}

export function projectKnowledgeTask(workspaceId: string, project: Row, bundle: ProjectContextBundle, instructions?: string): AgentTaskContext {
  const origin: ModelRunOrigin = { module: "projects", objectId: project.id, projectId: project.id };
  const projectScope = projectToolSelection(bundle);
  const tools = grant(workspaceId, origin, ids(projectScope.selected?.paperIds || []), ["business.object.read", "business.project.context"]);
  tools.projectId = project.id; tools.projectScope = projectScope;
  tools.object = { kind: "project", id: project.id, expectedUpdatedAt: project.updatedAt };
  return researchAgentTask({
    workspaceId, origin, businessTools: tools, artifactType: "project-report",
    title: `项目知识 · ${project.name}`, intent: "discuss", sourceVersion: JSON.stringify([project.updatedAt, bundle.snapshot, bundle.scope, bundle.question]),
    instructions: (instructions || "依据冻结的项目资料回答并继续讨论。使用资料中的实际引用标识关联结论，区分文献原文、项目笔记、讨论内容和推断；保留未提供的信息与覆盖缺口。提出资料修改时先讨论，确认修改目标后生成可审核建议。") + resultInstruction("project-report"),
    question: bundle.question, context: bundle, contextQuestion: bundle.question, scope: bundle.scope,
    contextRecord: { bundleKind: "project", projectId: project.id, question: bundle.question, scope: bundle.scope, context: bundle },
    cwd: typeof project.workingDirectory === "string" && project.workingDirectory.trim() ? project.workingDirectory : undefined,
  });
}

export function researchArtifactTask(workspaceId: string, origin: ModelRunOrigin, title: string, snapshot: Row, instructions: string, options: Partial<Pick<AgentTaskContext, "question" | "scope" | "context" | "contextQuestion" | "cwd">> & { allowNetwork?: boolean } = {}): AgentTaskContext {
  const { allowNetwork = false, ...taskOptions } = options;
  const kind: BusinessArtifactKind = origin.module === "journal-club" ? "journal-club" : origin.objectId === "evidence-matrix" || snapshot.fields ? "evidence-matrix"
    : snapshot.data?.nodes ? "research-graph" : snapshot.qaTask === "review" ? "literature-review" : "literature-qa";
  const runPapers = kind === "journal-club" && snapshot.run?.id ? (snapshot.run.request?.papers || snapshot.run.papers || []).map((paper: Row) => paper.paperId || paper.id) : undefined;
  const tools = grant(workspaceId, origin, runPapers ? ids(runPapers) : paperIds(options.scope, options.context, snapshot), [], allowNetwork);
  if (kind === "journal-club" && snapshot.run?.id === origin.objectId) tools.object = { kind: "journal-club", id: snapshot.run.id, expectedVersion: snapshot.run.revision, expectedUpdatedAt: snapshot.run.updatedAt };
  const sources = kind === "journal-club" ? (snapshot.run?.steps || []).filter((step: Row) => step.state === "completed").flatMap((step: Row) => (step.context?.items || []).filter((item: Row) => (step.coverage?.providedReferences || []).includes(item.reference))) : [];
  return researchAgentTask({
    workspaceId, origin, title, intent: "discuss", sourceVersion: JSON.stringify([snapshot, options.scope, options.context?.snapshot, options.question, allowNetwork]),
    instructions: instructions + resultInstruction(kind), contextRecord: { artifact: snapshot, origin, ...(sources.length ? { sources } : {}) }, ...taskOptions,
    artifactType: kind, businessTools: tools,
    ...(runPapers ? { scope: { kind: "papers", items: ids(runPapers) } } : {}),
  });
}

export async function openProjectKnowledgeTask(host: WorkbenchHost, workspaceId: string, project: Row, question: string, instructions?: string): Promise<void> {
  const scope = { kind: "project" as const, projectId: project.id, mode: "auto" as const };
  const bundle = await callInWorkspace(workspaceId, "context.project.build", { projectId: project.id, question, scope }) as ProjectContextBundle;
  if (bundle.bundleKind !== "project" || bundle.projectId !== project.id || bundle.question !== question) throw Error("项目资料回执与当前项目不一致。");
  await callInWorkspace(workspaceId, "context.project.verify", { projectId: project.id, question, bundle });
  await host.openAgentTask(projectKnowledgeTask(workspaceId, project, bundle, instructions));
}
