import type { CommandDefinition, CommandParameter, CommandWorkflow } from "./command-registry.ts";

export const agentCommandsKey = "agentCommands";
export const agentCommandUsageKey = "agentCommandUsage";
export type CustomCommandScope = "auto" | "none" | "selection" | "current-paper" | "checked" | "project" | "collection" | "library";
export type CustomCommand = {
  id: string; revision: number; name: string; aliases: string[]; description: string; enabled: boolean;
  scope: CustomCommandScope; parameters: CommandParameter[];
  action: { kind: "prompt"; prompt: string; skillId?: string } |
    { kind: "workflow"; workflow: CommandWorkflow; templateId?: string; parameters?: Record<string, string> };
  createdAt: string; updatedAt: string;
};
export type CommandSettings = { formatVersion: 1; custom: CustomCommand[] };
export type CommandUsageSettings = { formatVersion: 1; entries: { commandId: string; count: number; lastUsedAt: string }[] };
export type CommandVariables = Partial<Record<"currentPaper.title" | "currentPaper.id" | "selectedText" | "currentProject.name" | "currentProject.id" | "currentNote.title" | "currentNote.id" | "arguments", string>>;
export const commandWorkflows: CommandWorkflow[] = ["summarize", "translate", "explain", "compare", "qa", "review", "discover", "matrix", "graph", "report", "note", "plan"];
export const customCommandScopes: CustomCommandScope[] = ["auto", "none", "selection", "current-paper", "checked", "project", "collection", "library"];
const variables = new Set(["currentPaper.title", "currentPaper.id", "selectedText", "currentProject.name", "currentProject.id", "currentNote.title", "currentNote.id", "arguments"]);
const object = (value: unknown): value is Record<string, unknown> => Boolean(value && typeof value === "object" && !Array.isArray(value));
const nonempty = (value: unknown): value is string => typeof value === "string" && Boolean(value.trim());
export function normalizeCommandName(value: string): string { return value.normalize("NFKC").replace(/^\//, "").trim().toLocaleLowerCase("en-US"); }
export function validCommandName(value: unknown): value is string {
  return typeof value === "string" && /^[\p{L}][\p{L}\p{N}_-]{0,63}$/u.test(normalizeCommandName(value));
}
export function commandVariableNames(prompt: string): string[] { return [...prompt.matchAll(/\{\{\s*([^{}]+?)\s*\}\}/g)].map(match => match[1]); }

export function customCommandProblems(value: unknown): string[] {
  if (!object(value)) return ["命令记录须为对象。"];
  const errors: string[] = [];
  if (!nonempty(value.id) || value.id.length > 160) errors.push("命令身份无效。");
  if (!Number.isSafeInteger(value.revision) || Number(value.revision) < 1) errors.push("命令版本无效。");
  if (!validCommandName(value.name)) errors.push("名称须以中文或字母开始，仅含中文、字母、数字、横线或下划线，最长 64 字符。");
  if (!Array.isArray(value.aliases) || value.aliases.length > 12 || value.aliases.some(alias => !validCommandName(alias))) errors.push("别名无效，最多 12 个。");
  if (typeof value.description !== "string" || value.description.length > 240) errors.push("说明须为 240 字符以内的文本。");
  if (typeof value.enabled !== "boolean") errors.push("启用状态无效。");
  if (!customCommandScopes.includes(value.scope as CustomCommandScope)) errors.push("资料范围无效。");
  const parameters = Array.isArray(value.parameters) ? value.parameters : [];
  if (!Array.isArray(value.parameters) || parameters.length > 16 || parameters.some(parameter => !object(parameter) || !/^[a-z][a-z0-9_-]{0,39}$/.test(String(parameter.id)) ||
      !object(parameter.name) || typeof parameter.name.zh !== "string" || typeof parameter.name.en !== "string" || !["text", "choice"].includes(String(parameter.type)) ||
      parameter.required !== undefined && typeof parameter.required !== "boolean" || parameter.defaultValue !== undefined && typeof parameter.defaultValue !== "string" ||
      parameter.type === "choice" && (!Array.isArray(parameter.choices) || !parameter.choices.length || parameter.choices.some(choice => !object(choice) || !nonempty(choice.value) || typeof choice.label !== "string")))) errors.push("任务参数无效。");
  if (new Set(parameters.map(parameter => object(parameter) ? parameter.id : undefined)).size !== parameters.length) errors.push("任务参数 ID 重复。");
  if (!object(value.action)) errors.push("执行方式无效。");
  else if (value.action.kind === "prompt") {
    if (!nonempty(value.action.prompt) || value.action.prompt.length > 64_000) errors.push("提示词须为非空文本，最长 64000 字符。");
    if (value.action.skillId !== undefined && !nonempty(value.action.skillId)) errors.push("关联 Skill 身份无效。");
    if (typeof value.action.prompt === "string") for (const variable of commandVariableNames(value.action.prompt)) {
      if (!variables.has(variable) && !(variable.startsWith("parameter.") && parameters.some(parameter => object(parameter) && parameter.id === variable.slice(10)))) errors.push(`不支持变量 {{${variable}}}。`);
    }
    if (Object.keys(value.action).some(key => !["kind", "prompt", "skillId"].includes(key))) errors.push("提示词命令含不支持的执行字段。");
  } else if (value.action.kind === "workflow") {
    if (!commandWorkflows.includes(value.action.workflow as CommandWorkflow)) errors.push("工作流尚未支持。");
    if (value.action.templateId !== undefined && (value.action.workflow !== "summarize" || !nonempty(value.action.templateId))) errors.push("模板关联仅适用于总结工作流。");
    if (value.action.parameters !== undefined && (!object(value.action.parameters) || Object.entries(value.action.parameters).some(([key, parameter]) => !parameters.some(item => object(item) && item.id === key) || typeof parameter !== "string"))) errors.push("工作流参数不在已定义范围内。");
    if (Object.keys(value.action).some(key => !["kind", "workflow", "templateId", "parameters"].includes(key))) errors.push("工作流命令含不支持的执行字段。");
  } else errors.push("只支持提示词或已登记工作流。");
  if (Object.keys(value).some(key => !["id", "revision", "name", "aliases", "description", "enabled", "scope", "parameters", "action", "createdAt", "updatedAt"].includes(key))) errors.push("命令含不支持的配置字段。");
  if (typeof value.createdAt !== "string" || !Number.isFinite(Date.parse(value.createdAt)) || typeof value.updatedAt !== "string" || !Number.isFinite(Date.parse(value.updatedAt))) errors.push("命令时间无效。");
  return errors;
}

export function commandSettingsProblems(value: unknown): string[] {
  if (value === undefined || value === null) return [];
  if (!object(value) || value.formatVersion !== 1 || !Array.isArray(value.custom)) return ["自定义命令配置版本或格式无效，原配置未修改。"];
  if (value.custom.length > 200) return ["自定义命令最多 200 个。"];
  const errors = value.custom.flatMap((command, index) => customCommandProblems(command).map(problem => `第 ${index + 1} 项：${problem}`));
  if (new Set(value.custom.map(command => object(command) ? command.id : undefined)).size !== value.custom.length) errors.push("配置中的命令 ID 重复。");
  return errors;
}
export function parseCommandSettings(value: unknown): CommandSettings {
  if (!object(value) || value.formatVersion !== 1 || !Array.isArray(value.custom)) return { formatVersion: 1, custom: [] };
  const ids = new Set<string>();
  return { formatVersion: 1, custom: value.custom.slice(0, 200).filter((command): command is CustomCommand => {
    if (customCommandProblems(command).length || !object(command) || ids.has(String(command.id))) return false;
    ids.add(String(command.id)); return true;
  }).map(command => structuredClone(command)) };
}
export function validateCustomCommand(command: CustomCommand, others: CustomCommand[], commands: CommandDefinition[] = []): string[] {
  const problems = customCommandProblems(command);
  const names = [command.name, ...command.aliases].map(normalizeCommandName);
  if (new Set(names).size !== names.length) problems.push("名称与别名不能重复。");
  for (const other of others) {
    if (other.id === command.id) continue;
    for (const name of [other.name, ...other.aliases].map(normalizeCommandName)) if (names.includes(name)) problems.push(`/${name} 已由自定义命令“${other.name}”占用。`);
  }
  for (const registered of commands) {
    if (registered.id === `custom:${command.id}` || registered.source.kind === "custom") continue;
    for (const name of [registered.name, ...registered.aliases].map(normalizeCommandName)) if (names.includes(name)) problems.push(`/${name} 已由“${registered.title.zh}”占用。`);
  }
  return [...new Set(problems)];
}
export function availableCommandName(base: string, commands: { name: string; aliases?: string[] }[]): string {
  const occupied = new Set(commands.flatMap(command => [command.name, ...(command.aliases || [])]).map(normalizeCommandName));
  const initial = normalizeCommandName(base);
  let name = validCommandName(initial) ? initial : "custom-command";
  if (!occupied.has(name)) return name;
  for (let suffix = 2; suffix < 1000; suffix++) { name = `${initial.slice(0, 58)}-${suffix}`; if (!occupied.has(name)) return name; }
  throw Error("命令名称冲突过多，请选择新的名称。");
}
export function copyCustomCommand(command: CustomCommand, newId: string, now: string, occupied: { name: string; aliases?: string[] }[]): CustomCommand {
  return { ...structuredClone(command), id: newId, revision: 1, name: availableCommandName(`${command.name.slice(0, 55)}-copy`, occupied), aliases: [], createdAt: now, updatedAt: now };
}
export function renderCommandPrompt(prompt: string, values: CommandVariables, parameters: Record<string, string> = {}): string {
  return prompt.replace(/\{\{\s*([^{}]+?)\s*\}\}/g, (_match, name: string) => {
    const value = name.startsWith("parameter.") ? parameters[name.slice(10)] : variables.has(name) ? values[name as keyof CommandVariables] : undefined;
    if (value === undefined || !value.trim()) throw Error(`变量 {{${name}}} 缺少对应资料或参数。`);
    return value;
  });
}
export function exportCommandSettings(commands: CustomCommand[]): string { return JSON.stringify({ formatVersion: 1, custom: commands }, null, 2); }
export function previewCommandImport(input: string, existing: CustomCommand[], commands: CommandDefinition[], newId: () => string, now: string) {
  let value: unknown;
  try { value = JSON.parse(input); } catch { return { additions: [] as CustomCommand[], conflicts: [] as CustomCommand[], errors: ["导入内容不是有效 JSON。"] }; }
  const errors = commandSettingsProblems(value);
  if (errors.length) return { additions: [] as CustomCommand[], conflicts: [] as CustomCommand[], errors };
  const imported = parseCommandSettings(value).custom;
  const additions: CustomCommand[] = [], conflicts: CustomCommand[] = [];
  for (const original of imported) {
    const item = { ...original, id: newId(), revision: 1, createdAt: now, updatedAt: now };
    if (validateCustomCommand(item, [...existing, ...additions], commands).length) conflicts.push(item);
    else additions.push(item);
  }
  return { additions, conflicts, errors: [] as string[] };
}
export function parseCommandUsage(value: unknown): CommandUsageSettings {
  if (!object(value) || value.formatVersion !== 1 || !Array.isArray(value.entries)) return { formatVersion: 1, entries: [] };
  return { formatVersion: 1, entries: value.entries.filter((entry): entry is CommandUsageSettings["entries"][number] => object(entry) && nonempty(entry.commandId) && Number.isSafeInteger(entry.count) && Number(entry.count) > 0 && typeof entry.lastUsedAt === "string" && Number.isFinite(Date.parse(entry.lastUsedAt))).slice(0, 100).map(entry => ({ ...entry })) };
}
export function recordCommandUse(value: unknown, commandId: string, now: string): CommandUsageSettings {
  const previous = parseCommandUsage(value).entries, count = previous.find(entry => entry.commandId === commandId)?.count || 0;
  return { formatVersion: 1, entries: [{ commandId, count: Math.min(count + 1, 1_000_000), lastUsedAt: now }, ...previous.filter(entry => entry.commandId !== commandId)].slice(0, 100) };
}
