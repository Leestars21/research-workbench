import { normalizeCommandName, validCommandName } from "./command-settings.ts";
import type { CommandDefinition } from "./command-registry.ts";

export const agentQuickPromptsKey = "agentQuickPrompts";
export type QuickPrompt = { id: string; name: string; prompt: string; alias: string; pinned: boolean };
export type QuickPromptSettings = { formatVersion: 1; items: QuickPrompt[] };
const defaults: QuickPromptSettings = { formatVersion: 1, items: [
  { id: "research-question", name: "梳理研究问题", alias: "question", pinned: true, prompt: "请结合当前资料，帮我梳理研究问题、已有方法与值得验证的假设。" },
  { id: "paper-method", name: "理解论文方法", alias: "method", pinned: true, prompt: "请解释这篇论文的方法、关键公式和实验设置，并说明它们如何回答研究问题。" },
  { id: "paper-figure", name: "解读论文图表", alias: "figure", pinned: false, prompt: "请结合当前论文，解释图表的变量、实验条件、主要结果及其依据，并保留原文页码。" },
] };

export function parseQuickPrompts(value: unknown): QuickPromptSettings {
  if (value === undefined || value === null) return structuredClone(defaults);
  const config = value as QuickPromptSettings;
  if (config?.formatVersion !== 1 || !Array.isArray(config.items)) return { formatVersion: 1, items: [] };
  return { formatVersion: 1, items: config.items.filter(item => item && typeof item.id === "string" &&
    typeof item.name === "string" && typeof item.prompt === "string" && typeof item.alias === "string" && typeof item.pinned === "boolean")
    .map(item => ({ ...item, alias: normalizeCommandName(item.alias) })) };
}

export function quickPromptProblems(value: unknown, commands: CommandDefinition[] = []): string[] {
  const config = value as QuickPromptSettings;
  if (config?.formatVersion !== 1 || !Array.isArray(config.items)) return ["快捷提示词配置格式无效。"];
  if (config.items.length > 100) return ["快捷提示词最多 100 项。"];
  const problems: string[] = [], ids = new Set<string>(), aliases = new Set<string>();
  for (const item of config.items) {
    if (!item || typeof item.id !== "string" || !item.id || ids.has(item.id)) { problems.push("快捷提示词身份重复或无效。"); continue; }
    ids.add(item.id);
    if (typeof item.name !== "string" || !item.name.trim() || item.name.length > 80) problems.push("请填写不超过 80 字的显示名称。");
    if (typeof item.prompt !== "string" || !item.prompt.trim() || item.prompt.length > 32000) problems.push(`“${item.name}”需要提示词正文（最多 32000 字）。`);
    if (!validCommandName(item.alias)) { problems.push(`“${item.name}”的斜杠别名格式无效，请使用中文或字母开头的名称，可含数字、下划线或短横线。`); continue; }
    const alias = normalizeCommandName(item.alias);
    if (aliases.has(alias)) problems.push(`/${alias} 在快捷提示词中重复。`);
    aliases.add(alias);
    const conflict = commands.find(command => command.id !== `quick:${item.id}` &&
      [command.name, ...command.aliases].some(name => normalizeCommandName(name) === alias));
    if (conflict) problems.push(`/${alias} 已由“${conflict.title.zh}”占用，请更改别名。`);
    if (typeof item.pinned !== "boolean") problems.push("固定到开场区的选项无效。");
  }
  return [...new Set(problems)];
}

export function quickPromptCommand(item: QuickPrompt): CommandDefinition {
  return { id: `quick:${item.id}`, name: normalizeCommandName(item.alias), aliases: [],
    title: { zh: item.name, en: item.name }, description: { zh: item.name, en: item.name }, category: "custom", icon: "agent",
    parameters: [], requirements: ["workspace", "idle"], source: { kind: "custom", customId: item.id, revision: [...JSON.stringify(item)].reduce((hash, char) => (Math.imul(hash,31) + char.charCodeAt(0)) >>> 0, 1) },
    execution: { kind: "prepare-prompt", prompt: item.prompt, scope: "auto" } };
}
