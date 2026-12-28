import type { GenerationConfig, ModelRunOrigin } from "../../shared/contracts.ts";
import type { CommandInvocation, CommandPlan } from "./command-registry.ts";

/** A saved invocation remains readable after its command or Skill is removed. */
export function restoreCommandDraft(value: unknown, workspaceId: string): CommandInvocation | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const draft = value as CommandInvocation;
  if (draft.formatVersion !== 1 || draft.workspaceId !== workspaceId || !draft.invocationId ||
      !draft.commandId || typeof draft.name !== "string" || !draft.source || !draft.definition ||
      typeof draft.arguments !== "string" || !draft.parameters || !Number.isFinite(Date.parse(draft.preparedAt))) return;
  return structuredClone(draft);
}

export function submittedCommandInvocation(value: CommandInvocation | undefined, actual: {
  workspaceId: string; operationId: string; modelRunId?: string; origin: ModelRunOrigin;
  scope?: CommandPlan["scope"]; cwd?: string; generation: GenerationConfig; now: string;
}): CommandInvocation | undefined {
  const draft = restoreCommandDraft(value, actual.workspaceId);
  return draft ? { ...draft, origin: structuredClone(actual.origin), scope: actual.scope ? structuredClone(actual.scope) : undefined,
    cwd: actual.cwd, generation: structuredClone(actual.generation), operationId: actual.operationId,
    modelRunId: actual.modelRunId, submittedAt: actual.now } : undefined;
}
