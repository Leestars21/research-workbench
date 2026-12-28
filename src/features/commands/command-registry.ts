import type { AgentTaskContext, ContextScope, GenerationConfig, ModelRunOrigin, ProjectKnowledgeScope } from "../../shared/contracts.ts";
import { resolveScope, type AgentContextValue, type ScopeOptions } from "../agents/agent-context.ts";
import { normalizeCommandName, parseCommandSettings, parseCommandUsage, renderCommandPrompt, validCommandName, type CommandVariables, type CustomCommand, type CustomCommandScope } from "./command-settings.ts";
import { parseQuickPrompts, quickPromptCommand } from "./quick-prompts.ts";

export type CommandCategory = "application" | "conversation" | "research" | "skill" | "custom";
export type CommandWorkflow = "summarize" | "translate" | "explain" | "compare" | "qa" | "review" | "discover" | "matrix" | "graph" | "report" | "note" | "plan" | "find-skill";
export type CommandRequirement = "workspace" | "paper" | "papers" | "selection" | "project" | "context" | "idle" | "skill-package";
export type CommandParameter = { id: string; name: { zh: string; en: string }; type: "text" | "choice"; required?: boolean; choices?: { value: string; label: string }[]; defaultValue?: string };
export type CommandAvailability = { available: true } | { available: false; reason: string };
export type CommandExecution =
  | { kind: "local"; action: "help" | "new" | "history" | "clear" }
  | { kind: "configure"; target: "model" | "agent" | "context" | "directory" | "skill"; skillId?: string }
  | { kind: "navigate"; section: string; settingsCategory?: string }
  | { kind: "prepare-workflow"; workflow: CommandWorkflow; parameters?: Record<string, string>; templateId?: string }
  | { kind: "prepare-skill"; skillId: string; expectedRevision?: number; expectedTreeHash?: string; prompt?: string }
  | { kind: "prepare-prompt"; prompt: string; scope: CustomCommandScope; parameters?: Record<string, string> };
export type CommandDefinition = {
  id: string; name: string; aliases: string[]; title: { zh: string; en: string }; description: { zh: string; en: string };
  category: CommandCategory; icon: string; parameters: CommandParameter[]; requirements: CommandRequirement[];
  source: { kind: "builtin"; version: 1 } | { kind: "skill"; skillId: string; revision?: number; treeHash?: string } | { kind: "custom"; customId: string; revision: number };
  execution: CommandExecution; availability?: CommandAvailability; hidden?: boolean; scope?: CustomCommandScope;
};
export type SkillCommandInput = {
  id: string; name: string; packageName?: string; description?: string; revision?: number; treeHash?: string; routeType?: string;
  parameters?: string[]; availability?: CommandAvailability; enabled?: boolean; disabled?: boolean; requiresAgent?: boolean;
};
export type CommandContext = {
  workspaceId?: string; section: string; activity: string; origin?: ModelRunOrigin;
  contextValue: AgentContextValue; contextOptions: ScopeOptions; checkedPaperIds: string[];
  currentProject?: { id: string; name: string }; currentNote?: { id: string; title: string };
  objectTask?: AgentTaskContext; workingDirectory?: string; generation?: GenerationConfig;
  ready: boolean; busy: boolean; draftResolving?: boolean; unsavedConflict?: boolean; agentReady: boolean; selectedAgentKind?: string;
};
export type CommandPlan = {
  execution: CommandExecution; arguments: string; parameters: Record<string, string>;
  scope?: ContextScope | ProjectKnowledgeScope; scopeLabel?: string;
};
export type CommandInvocation = {
  formatVersion: 1; invocationId: string; commandId: string; name: string; source: CommandDefinition["source"];
  definition: CommandExecution; parameters: Record<string, string>; arguments: string; preparedAt: string;
  workspaceId: string; origin?: ModelRunOrigin; scope?: ContextScope | ProjectKnowledgeScope; cwd?: string; generation?: GenerationConfig;
  operationId?: string; modelRunId?: string; submittedAt?: string;
};
export const commandCategoryLabels: Record<CommandCategory, string> = { application: "应用", conversation: "会话与配置", research: "科研任务", skill: "已安装 Skills", custom: "自定义" };
function builtin(id: string, name: string, zh: string, en: string, description: string, english: string, execution: CommandExecution, requirements: CommandRequirement[] = [], aliases: string[] = []): CommandDefinition {
  return { id, name, aliases, title: { zh, en }, description: { zh: description, en: english },
    category: execution.kind === "prepare-workflow" ? "research" : id.startsWith("app.") ? "application" : "conversation",
    icon: execution.kind === "prepare-workflow" ? "research" : "agent", parameters: [], requirements, source: { kind: "builtin", version: 1 }, execution };
}
export const builtinCommands: CommandDefinition[] = [
  builtin("skills.find", "find-skill", "寻找 Skill", "Find skills", "根据需求检索真实候选并进入独立审核", "Search for skills and review candidates", { kind: "prepare-workflow", workflow: "find-skill" }, ["workspace", "idle"]),
  builtin("app.help", "help", "命令帮助", "Command help", "查看命令、资料要求与下一步操作", "Show commands, requirements and next steps", { kind: "local", action: "help" }, [], ["帮助"]),
  builtin("agent.new", "new", "新建对话", "New conversation", "保留当前会话后开始新对话", "Preserve the current session and start a new one", { kind: "local", action: "new" }, ["workspace", "idle"], ["新建"]),
  builtin("agent.history", "history", "会话历史", "Conversation history", "查看已保存会话与科研任务", "Browse saved conversations and research tasks", { kind: "local", action: "history" }, ["workspace"], ["历史"]),
  builtin("agent.model", "model", "模型与思考程度", "Model and reasoning", "选择本次模型或保存默认值", "Choose a model and reasoning effort", { kind: "configure", target: "model" }, [], ["模型"]),
  builtin("agent.select", "agent", "执行 Agent", "Select agent", "选择已配置的执行 Agent", "Choose a configured execution agent", { kind: "configure", target: "agent" }, ["idle"]),
  builtin("agent.context", "context", "资料范围", "Context scope", "查看或调整当前资料与来源", "Inspect or adjust the current evidence scope", { kind: "configure", target: "context" }, [], ["资料"]),
  builtin("agent.directory", "directory", "工作目录", "Working directory", "查看最终生效目录或选择本次目录", "Inspect or choose the working directory", { kind: "configure", target: "directory" }, [], ["目录", "cwd"]),
  builtin("agent.clear", "clear", "清空未发送输入", "Clear draft input", "清空当前输入，保留历史会话", "Clear unsent input while keeping history", { kind: "local", action: "clear" }, [], ["清空"]),
  builtin("research.summarize", "summarize", "总结文献", "Summarize papers", "打开所选文献的总结配置与模板", "Configure summaries for the selected papers", { kind: "prepare-workflow", workflow: "summarize" }, ["workspace", "paper", "idle"], ["总结"]),
  builtin("research.translate", "translate", "翻译选区", "Translate selection", "准备翻译选中文本，确认发送后运行", "Prepare translation of the selected text", { kind: "prepare-workflow", workflow: "translate" }, ["workspace", "selection", "idle"], ["翻译"]),
  builtin("research.explain", "explain", "解释内容", "Explain content", "基于当前选区或文献准备解释任务", "Prepare an explanation using current evidence", { kind: "prepare-workflow", workflow: "explain" }, ["workspace", "context", "idle"], ["解释"]),
  builtin("research.compare", "compare", "比较文献", "Compare papers", "核对至少两篇已选文献后准备比较", "Prepare a comparison of at least two papers", { kind: "prepare-workflow", workflow: "compare" }, ["workspace", "papers", "idle"], ["比较"]),
  builtin("research.qa", "qa", "文献问答", "Literature Q&A", "核对范围后准备带来源的问答", "Prepare evidence-grounded questions", { kind: "prepare-workflow", workflow: "qa" }, ["workspace", "context", "idle"], ["问答"]),
  builtin("research.review", "review", "文献综述", "Literature review", "打开资料范围与综述任务配置", "Configure a scoped literature review", { kind: "prepare-workflow", workflow: "review" }, ["workspace", "idle"], ["综述"]),
  builtin("research.discover", "discover", "文献发现", "Literature discovery", "打开调研角色和发现任务配置", "Open discovery roles and task configuration", { kind: "prepare-workflow", workflow: "discover" }, ["workspace"], ["发现"]),
  builtin("research.matrix", "matrix", "证据矩阵", "Evidence matrix", "打开字段、文献范围和审核结果", "Open evidence fields, scope and reviewed results", { kind: "prepare-workflow", workflow: "matrix" }, ["workspace"], ["矩阵"]),
  builtin("research.graph", "graph", "研究关系图", "Research graph", "打开关系分析与图谱审核", "Open relation analysis and graph review", { kind: "prepare-workflow", workflow: "graph" }, ["workspace"], ["图谱"]),
  builtin("research.report", "report", "组会汇报", "Journal club report", "打开汇报资料与生成配置", "Configure journal club materials and generation", { kind: "prepare-workflow", workflow: "report" }, ["workspace"], ["汇报"]),
  builtin("research.note", "note", "科研笔记", "Research note", "打开笔记创建或辅助修改入口", "Open note creation or assisted editing", { kind: "prepare-workflow", workflow: "note" }, ["workspace"], ["笔记"]),
  builtin("research.plan", "plan", "项目研究计划", "Research plan", "依据当前项目资料准备研究计划", "Prepare a plan grounded in the current project", { kind: "prepare-workflow", workflow: "plan" }, ["workspace", "project", "idle"], ["计划"]),
  builtin("agent.skill", "skill", "选择 Skill", "Choose a skill", "查看当前安装的 Skill 与使用条件", "Browse installed skills and their requirements", { kind: "configure", target: "skill" }, ["workspace"], ["技能"]),
];
function identitySuffix(value: string): string {
  let hash = 2166136261;
  for (const character of value) hash = Math.imul(hash ^ character.codePointAt(0)!, 16777619);
  return (hash >>> 0).toString(36);
}
function customDefinition(command: CustomCommand, skills: SkillCommandInput[], templates?: { id: string; name?: string }[]): CommandDefinition {
  const action = command.action;
  let execution: CommandExecution;
  let availability: CommandAvailability | undefined;
  if (action.kind === "workflow") {
    execution = { kind: "prepare-workflow", workflow: action.workflow, ...(action.templateId ? { templateId: action.templateId } : {}), parameters: action.parameters };
    if (action.templateId && !templates?.some(template => template.id === action.templateId)) availability = { available: false, reason: templates ? "关联模板已不存在，请重新选择。" : "关联模板尚未读取。" };
  } else if (action.skillId) {
    const skill = skills.find(item => item.id === action.skillId);
    execution = { kind: "prepare-skill", skillId: action.skillId, prompt: action.prompt, expectedRevision: skill?.revision, expectedTreeHash: skill?.treeHash };
    availability = !skill ? { available: false, reason: "关联 Skill 已不存在，请重新选择。" } : skill.disabled || skill.enabled === false ? { available: false, reason: "关联 Skill 已停用。" } : skill.routeType !== "agent" ? { available: false, reason: "关联 Skill 使用专用工作流，请通过 /skill 选择该工作流。" } : skill.availability;
  } else execution = { kind: "prepare-prompt", prompt: action.prompt, scope: command.scope };
  const workflowRequirements = action.kind === "workflow" ? builtinCommands.find(item => item.execution.kind === "prepare-workflow" && item.execution.workflow === action.workflow)?.requirements || [] : [];
  const skillRequirements: CommandRequirement[] = action.kind === "prompt" && action.skillId && skills.find(skill => skill.id === action.skillId)?.parameters?.some(parameter => ["paperId", "paperIds"].includes(parameter)) ? ["paper"] : [];
  return { id: `custom:${command.id}`, name: normalizeCommandName(command.name), aliases: command.aliases.map(normalizeCommandName),
    title: { zh: command.name, en: command.name }, description: { zh: command.description, en: command.description }, category: "custom", icon: "agent",
    parameters: structuredClone(command.parameters), requirements: [...new Set<CommandRequirement>(["workspace", "idle", ...workflowRequirements, ...skillRequirements])], source: { kind: "custom", customId: command.id, revision: command.revision },
    execution, scope: command.scope, availability, hidden: !command.enabled };
}
export function buildCommandRegistry(input: { skills?: SkillCommandInput[]; custom?: unknown; quickPrompts?: unknown; context?: CommandContext; navigation?: { id: string; label: string; english?: string; icon?: string }[]; templates?: { id: string; name?: string }[] } = {}) {
  const skills = input.skills || [];
  const commands = builtinCommands.map(command => structuredClone(command));
  const conflicts: { commandId: string; name: string; reason: string }[] = [];
  const occupied = new Map(commands.flatMap(command => [command.name, ...command.aliases].map(name => [normalizeCommandName(name), command.id] as const)));
  for (const command of parseCommandSettings(input.custom).custom) {
    const definition = customDefinition(command, skills, input.templates);
    const collision = [definition.name, ...definition.aliases].find(name => occupied.has(name));
    if (collision) { definition.availability = { available: false, reason: `/${collision} 与已有命令重名，请在设置中更名。` }; definition.hidden = true; conflicts.push({ commandId: definition.id, name: collision, reason: definition.availability.reason }); }
    else for (const name of [definition.name, ...definition.aliases]) occupied.set(name, definition.id);
    commands.push(definition);
  }
  for (const skill of [...skills].sort((a, b) => a.id.localeCompare(b.id))) {
    const id = `skill:${skill.id}`;
    const packageName = skill.packageName || skill.name;
    let name = validCommandName(packageName) ? normalizeCommandName(packageName) : `skill-${identitySuffix(skill.id)}`;
    if (occupied.has(name)) {
      conflicts.push({ commandId: id, name, reason: "Skill 名称与已有命令重名，已分配稳定快捷名。" });
      name = `skill-${name.slice(0, 42)}-${identitySuffix(skill.id)}`;
      let suffix = 2; const base = name;
      while (occupied.has(name)) name = `${base}-${suffix++}`;
    }
    occupied.set(name, id);
    const unavailable = skill.disabled || skill.enabled === false ? { available: false as const, reason: "此 Skill 已停用。" } : !["agent", "core"].includes(skill.routeType || "") ? { available: false as const, reason: "此 Skill 未登记支持的执行接口。" } : skill.availability;
    const agent = skill.routeType === "agent";
    commands.push({ id, name, aliases: [], title: { zh: skill.name, en: skill.name }, description: { zh: skill.description || "使用真实登记的 Skill", en: skill.description || "Use the installed skill" },
      category: "skill", icon: "skills", parameters: [], requirements: ["workspace", "idle", ...(skill.parameters?.some(parameter => ["paperId", "paperIds"].includes(parameter)) ? ["paper" as const] : [])],
      source: { kind: "skill", skillId: skill.id, revision: skill.revision, treeHash: skill.treeHash },
      execution: agent ? { kind: "prepare-skill", skillId: skill.id, expectedRevision: skill.revision, expectedTreeHash: skill.treeHash } : { kind: "configure", target: "skill", skillId: skill.id },
      availability: unavailable, hidden: unavailable?.available === false });
  }
  for (const item of parseQuickPrompts(input.quickPrompts).items) {
    if (!validCommandName(item.alias) || !item.name.trim() || !item.prompt.trim()) continue;
    const command = quickPromptCommand(item), collision = occupied.get(command.name);
    if (collision) { conflicts.push({ commandId: command.id, name: command.name, reason: `/${command.name} 已由其他命令占用，请在设置中更改。` }); continue; }
    occupied.set(command.name, command.id); commands.push(command);
  }
  for (const navigation of input.navigation || []) commands.push({ ...builtin(`app.navigate.${navigation.id}`, "", navigation.label, navigation.english || navigation.label, "打开应用页面", "Open application page", { kind: "navigate", section: navigation.id }), icon: navigation.icon || "reading" });
  return { commands, conflicts };
}
export function commandScope(command: CommandDefinition, context: CommandContext) {
  const scope = command.scope;
  const value = !scope || scope === "auto" ? context.contextValue : { ...context.contextValue, scope: scope === "collection" ? { mode: "collection" as const, includeSubcollections: false } : { mode: scope } };
  return resolveScope(value, context.contextOptions);
}
export function commandAvailability(command: CommandDefinition, context: CommandContext): CommandAvailability {
  if (command.hidden && command.source.kind === "custom") return command.availability?.available === false ? command.availability : { available: false, reason: "此命令已停用。" };
  if (command.availability?.available === false) return command.availability;
  const count = new Set(context.checkedPaperIds).size;
  const paper = context.contextOptions.activePaper || context.contextOptions.activeAttachment;
  for (const requirement of command.requirements) {
    if (requirement === "workspace" && (!context.workspaceId || !context.ready)) return { available: false, reason: "请先打开可用工作区。" };
    if (requirement === "idle" && (context.busy || context.draftResolving || context.unsavedConflict)) return { available: false, reason: context.unsavedConflict ? "请先处理当前草稿保存问题。" : "请结束当前任务或完成保存后再操作。" };
    if (requirement === "paper" && !paper && !count) return { available: false, reason: "请打开文献或勾选所需文献。" };
    if (requirement === "papers" && count < 2) return { available: false, reason: "比较需要至少两篇不同的已选文献。" };
    if (requirement === "selection" && !context.contextOptions.selection?.quote.trim()) return { available: false, reason: "请先在阅读器中选中原文。" };
    if (requirement === "project" && !context.currentProject && !context.contextOptions.project) return { available: false, reason: "请先选择科研项目。" };
    if (requirement === "context") { const resolved = commandScope(command, context); if (resolved.problem || !resolved.scope) return { available: false, reason: resolved.problem || "请先选择资料范围。" }; }
  }
  if (command.scope && command.scope !== "none") { const resolved = commandScope(command, context); if (resolved.problem) return { available: false, reason: resolved.problem }; }
  if (context.objectTask && ["prepare-workflow", "prepare-prompt", "prepare-skill"].includes(command.execution.kind)) return { available: false, reason: "当前对话属于已冻结的对象任务，请先新建对话后使用其他命令。" };
  return { available: true };
}
export function resolveCommand(commands: CommandDefinition[], name: string): CommandDefinition | undefined {
  const query = normalizeCommandName(name);
  return commands.find(command => command.name && [command.name, ...command.aliases].some(alias => normalizeCommandName(alias) === query));
}
export function filterCommands(commands: CommandDefinition[], query: string, context: CommandContext, usage?: unknown, locale: "zh" | "en" = "zh", includeNavigation = false) {
  const text = normalizeCommandName(query), used = parseCommandUsage(usage).entries;
  return commands.filter(command => !command.hidden && (command.name || includeNavigation) && (!text || [command.name, ...command.aliases, command.title.zh, command.title.en, command.description.zh, command.description.en].some(value => value.toLowerCase().includes(text))))
    .map((command, index) => {
      const availability = commandAvailability(command, context), history = used.find(entry => entry.commandId === command.id);
      let score = availability.available ? 100 : 0;
      if (text && [command.name, ...command.aliases].includes(text)) score += 1000;
      else if (text && command.name.startsWith(text)) score += 250;
      if (command.category === "research" && context.contextOptions.selection) score += 20;
      if (command.requirements.includes("project") && context.currentProject) score += 30;
      if (history) score += Math.min(20, history.count) + Math.max(0, 20 - used.indexOf(history));
      return { command, availability, score, index, label: command.title[locale], description: command.description[locale] };
    }).sort((a, b) => b.score - a.score || a.index - b.index);
}
export function commandVariables(context: CommandContext, argumentsText = ""): CommandVariables {
  const paper = context.contextOptions.activePaper || context.contextOptions.activeAttachment;
  return { "currentPaper.title": paper?.title, "currentPaper.id": paper?.paperId, selectedText: context.contextOptions.selection?.quote,
    "currentProject.name": context.currentProject?.name || context.contextOptions.project?.name, "currentProject.id": context.currentProject?.id || context.contextOptions.project?.id,
    "currentNote.title": context.currentNote?.title, "currentNote.id": context.currentNote?.id, arguments: argumentsText };
}
export function prepareCommandPlan(command: CommandDefinition, context: CommandContext, input: { arguments?: string; parameters?: Record<string, string>; variables?: CommandVariables } = {}): CommandPlan {
  const availability = commandAvailability(command, context);
  if (!availability.available) throw Error(availability.reason);
  const parameters: Record<string, string> = {}, values = { ...(command.execution.kind === "prepare-workflow" ? command.execution.parameters || {} : {}), ...input.parameters };
  for (const [key, value] of Object.entries(values)) if (!command.parameters.some(parameter => parameter.id === key) || typeof value !== "string") throw Error(`不支持任务参数 ${key}。`);
  for (const parameter of command.parameters) {
    const value = values[parameter.id] ?? parameter.defaultValue ?? "";
    if (parameter.required && !value.trim()) throw Error(`请填写${parameter.name.zh}。`);
    if (value && parameter.type === "choice" && !parameter.choices?.some(choice => choice.value === value)) throw Error(`${parameter.name.zh} 不在可选范围内。`);
    parameters[parameter.id] = value;
  }
  const argumentsText = input.arguments || "", variables = { ...commandVariables(context, argumentsText), ...input.variables };
  const execution = structuredClone(command.execution);
  if (execution.kind === "prepare-prompt" || execution.kind === "prepare-skill" && execution.prompt) execution.prompt = renderCommandPrompt(execution.prompt!, variables, parameters);
  let resolved = commandScope(command, context);
  if (execution.kind === "prepare-workflow" && execution.workflow === "compare") resolved = { auto: false, mode: "checked", label: `已选 ${new Set(context.checkedPaperIds).size} 篇文献`, scope: { kind: "papers", items: [...new Set(context.checkedPaperIds)] }, detail: "" };
  if (execution.kind === "prepare-workflow" && execution.workflow === "translate") resolved = { auto: false, mode: "selection", label: "当前选区", scope: { kind: "selection" }, detail: "" };
  return { execution, arguments: argumentsText, parameters, ...(resolved.scope ? { scope: structuredClone(resolved.scope), scopeLabel: resolved.label } : {}) };
}
export function createCommandInvocation(command: CommandDefinition, plan: CommandPlan, context: CommandContext, newId: string, now: string): CommandInvocation {
  if (!context.workspaceId && command.requirements.includes("workspace")) throw Error("命令工作区尚未确认。");
  return { formatVersion: 1, invocationId: newId, commandId: command.id, name: command.name, source: structuredClone(command.source), definition: structuredClone(plan.execution), parameters: structuredClone(plan.parameters), arguments: plan.arguments, preparedAt: now,
    workspaceId: context.workspaceId || "", ...(context.origin ? { origin: structuredClone(context.origin) } : {}), ...(plan.scope ? { scope: structuredClone(plan.scope) } : {}),
    ...(context.workingDirectory ? { cwd: context.workingDirectory } : {}), ...(context.generation ? { generation: structuredClone(context.generation) } : {}) };
}
