export { restoreCommandDraft, submittedCommandInvocation } from "../features/commands/command-invocation.ts";
import type { ContextRecord } from "../features/agents/agent-context.ts";
import { compactBundle } from "../features/agents/agent-context.ts";
import type { ContextBundle } from "../shared/contracts.ts";
import type { Row } from "../shared/api.ts";

/** Project evidence stays byte-equivalent to Core's signed bundle. */
export function requestContext(context: Row | undefined, snapshots: Row[], historyRange?: Row): ContextBundle | undefined {
  if (context?.bundleKind === "project" || context?.bundleKind === "paper-reading") return structuredClone(context) as ContextBundle;
  if (!context && !historyRange) return undefined;
  return compactBundle({
    ...(context || { items: [], sources: [], coverage: {}, omitted: [], warnings: [], characters: 0, maxCharacters: 0, partialCoverage: false }),
    sourceSnapshots: snapshots,
    ...(historyRange ? { historyRange } : {}),
  });
}

/** Retrying reuses the saved evidence; current selections cannot silently replace it. */
export function prepareSavedRetry(record: ContextRecord, question: string, workspaceId: string, now: string) {
  if (record.commandInvocation && record.commandInvocation.workspaceId !== workspaceId) throw Error("重试记录所属工作区不一致。");
  if (record.context?.storedShortened) throw Error("这条历史资料已缩短，请重新检索资料后发送。");
  const frozen = structuredClone(record);
  return { text: question, context: frozen.context, record: { ...frozen, question, preparedAt: now, receipt: undefined } };
}

export function commandPaperTargets(scope: import("../features/commands/command-registry.ts").CommandPlan["scope"], fallback: string[], projects: { id?: string; paperIds?: string[] }[]) {
  if (!scope) return fallback;
  if (scope.kind === "papers") return scope.items;
  if (scope.kind === "attachment") return [{ paperId: scope.paperId, attachmentKey: scope.attachmentKey }];
  if (scope.kind === "project") {
    const project = projects.find(item => item.id === scope.projectId);
    if (!project?.paperIds?.length) throw Error("当前项目没有关联文献，请先在项目中选择资料。");
    return [...new Set(project.paperIds)];
  }
  throw Error("此工作流需要明确的文献清单，请选择文献或项目关联文献。");
}

/** UI-only workflow commands open the existing professional result/configuration pages. */
export const commandWorkflowSections = { review: "review", discover: "discovery", matrix: "evidence", graph: "graph", note: "vault" } as const;

export function commandQuestion(workflow: "translate" | "explain" | "qa" | "plan", argumentsText: string) {
  const instructions = {
    translate: "请将当前选中的原文翻译成中文，保留公式、符号及来源定位。",
    explain: "请结合当前资料解释内容，区分原文结论、推断及仍需核对的部分，并给出来源。",
    qa: "请基于指定文献资料回答问题，给出可核验来源，准确说明资料缺口。",
    plan: "请依据当前项目资料辅助制定研究计划，说明目标、步骤、验证条件及资料依据。",
  };
  return argumentsText.trim() ? `${instructions[workflow]}\n\n${argumentsText.trim()}` : instructions[workflow];
}
