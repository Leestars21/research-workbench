import { budgetPresets, contextBudget, resolveScope, specifyAttachment, type AgentContextValue, type ScopeOptions } from "./agent-context.ts";

export function contextHeadingSummary(value: AgentContextValue, options: ScopeOptions) {
  const resolved = resolveScope(value, options);
  const preset = budgetPresets.find(entry => entry.id === value.budget) ?? budgetPresets[1];
  const budget = contextBudget(value);
  const inactive = !resolved.scope || resolved.mode === "none" || resolved.scope.kind === "selection";
  return {
    scope: resolved.auto ? `自动 · ${resolved.label}` : resolved.label,
    detail: resolved.problem || resolved.detail,
    problem: resolved.problem,
    selectionIncluded: Boolean(options.selection) && resolved.mode !== "none",
    budgetLabel: value.readingBudget ? "自定预算" : `${preset.label}预算`,
    budgetDetail: `最多 ${budget.maxCharacters.toLocaleString("zh-CN")} 字符原文 · 每篇 ${budget.perPaper} 段`,
    exclusionLabel: value.excluded.length ? `${inactive ? "保留 " : ""}${value.excluded.length} 项排除${inactive ? "" : "设置"}` : "",
    exclusionDetail: inactive ? "当前未检索其他来源；这些排除设置仍保留，切换范围后按指定来源应用。" : "这些来源已设为不使用；实际是否属于本次范围，以检查范围和发送记录为准。",
  };
}

/** The full-text choice belongs to the added selection, even after the active PDF changes. */
export function selectionFullTextValue(value: AgentContextValue, options: ScopeOptions): AgentContextValue | undefined {
  const selection = options.selection;
  if (!selection?.paperId || !selection.attachmentKey) return undefined;
  const scoped = specifyAttachment(value, { paperId: selection.paperId, attachmentKey: selection.attachmentKey }, selection.title);
  return { ...scoped, picks: { ...scoped.picks, [selection.paperId]: selection.attachmentKey } };
}

export function selectionScopeState(value: AgentContextValue, options: ScopeOptions) {
  const scope = resolveScope(value, options).scope;
  const selection = options.selection;
  return {
    onlySelection: scope?.kind === "selection",
    fullText: Boolean(selection && selection.attachmentKey && scope?.kind === "attachment" && scope.paperId === selection.paperId && scope.attachmentKey === selection.attachmentKey),
  };
}
