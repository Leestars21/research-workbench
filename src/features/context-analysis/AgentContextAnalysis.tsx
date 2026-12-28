import { askInput, type AgentContextValue, type ScopeOptions } from "../agents/agent-context";
import type { GenerationConfig, WorkbenchHost } from "../../shared/contracts";
import type { Row } from "../../shared/api";
import { errorText } from "../../shared/api";
import ContextAnalysisPanel from "./ContextAnalysisPanel";

export default function AgentContextAnalysis({ host, workspaceId, value, options, question, cwd, generation, disabled, onSavingChange, onBusyChange, compact }: {
  host: WorkbenchHost; workspaceId: string; value: AgentContextValue; options: ScopeOptions; question: string;
  cwd?: string; generation?: GenerationConfig; disabled?: boolean; onSavingChange?: (saving: boolean) => void; onBusyChange?: (busy: boolean) => void; compact?: boolean;
}) {
  let input: Row | undefined, inputProblem = "";
  try {
    const resolved = askInput(value, options, question);
    if (resolved.scope) input = { question: resolved.question, scope: resolved.scope, selection: resolved.selection, excluded: resolved.excluded, attachmentChoices: resolved.attachmentChoices, maxStepCharacters: Math.min(16_000, resolved.budget?.maxCharacters || 16_000) };
    else inputProblem = "当前未附加资料。选择资料范围后可创建分阶段阅读计划。";
  } catch (failure) { inputProblem = errorText(failure); }
  return <ContextAnalysisPanel compact={compact} host={host} workspaceId={workspaceId} input={input} inputProblem={inputProblem} origin={{ module: "agent", ...(input?.scope.kind === "project" ? { projectId: input.scope.projectId } : {}) }} cwd={cwd} generation={generation} disabled={disabled} onSavingChange={onSavingChange} onBusyChange={onBusyChange} />;
}
