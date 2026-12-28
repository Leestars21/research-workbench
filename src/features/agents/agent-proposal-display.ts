import type { Row } from "../../shared/api.ts";
import type { AgentTaskParser, ModelRequest, ModelResult } from "../../shared/contracts.ts";
import { savedAgentTask } from "../../app/agent-object-session.ts";
import { parseAgentTaskProposal } from "./agent-task-proposal.ts";

export type AgentProposalReply = {
  text: string;
  status?: string;
  truncated?: boolean;
  error?: unknown;
  proposalError?: string;
  request?: Pick<ModelRequest, "contextRecord">;
};

export type AgentProposalDisplay = {
  kind: AgentTaskParser;
  mode: "create" | "update";
  markdown: string;
  originalText: string;
};

const kinds: Record<AgentTaskParser, string> = {
  note: "笔记", project: "项目", template: "总结模板", skill: "Skill 文件包",
  "automation-task": "检索任务", "research-role": "调研规则", "research-graph": "研究图谱",
};
const labels: Record<string, string> = {
  title: "标题", content: "正文", name: "名称", description: "说明", question: "研究问题", conclusions: "研究结论", workingDirectory: "执行工作目录",
  mode: "方式", language: "语言", maxCharacters: "资料字符预算", steps: "阶段", merge: "结果整合", prompt: "完整提示词", focus: "读取章节",
  query: "检索问题", schedule: "执行计划", windowDays: "检索窗口（天）", days: "检索窗口（天）", limit: "每来源上限", queries: "检索变体",
  background: "研究背景", track: "研究方向", primaryStage: "当前阶段", analysisFocus: "分析重点", reportTemplate: "报告要求",
  sourceWorkspace: "资料来源目录", diaryPath: "阅读日记", lookbackDays: "检索时间窗口（天）", queryGroups: "检索关键词组", terms: "关键词", label: "名称",
  enabled: "启用", weight: "权重", minimumQueries: "最少查询数", candidateBudget: "候选预算", maxSourceRequests: "来源请求预算", perQuery: "每查询上限",
  maxCandidates: "候选总量上限", maxReadingTasks: "全文阅读预算", readingCharacters: "全文字符预算", weights: "评分权重", keyword: "关键词", reading_value: "阅读价值", research_fit: "研究适配",
  minimumTargets: "最低推荐数量", maximumDisplay: "分类展示上限", maximumTotalDisplay: "总展示上限", maximumManualDisplay: "人工审核展示上限", minimumCoreFit: "核心适配最低分",
  impactFactorPolicy: "影响因子规则", minimum: "最低值", unknownAction: "未知值处理", journalPreferences: "期刊偏好", high: "高优先级", medium: "中优先级", additional: "补充期刊",
  includeConferences: "包含会议", includePreprints: "包含预印本", requiredTerms: "必要关键词", excludedTerms: "排除关键词", deferredTopics: "暂缓主题",
  localResources: "本地资料", libraryScopes: "文献范围", include_descendants: "包含子分类", boundaries: "研究边界", stages: "研究阶段",
  nodes: "文献节点", edges: "文献关系", id: "标识", position: "位置", x: "横坐标", y: "纵坐标", source: "来源节点", target: "目标节点", path: "路径",
};
const choices: Record<string, Record<string, string>> = {
  schedule: { manual: "手动", daily: "每日", weekly: "每周" },
  mode: { single: "单轮", staged: "分阶段", "staged-merge": "分阶段后整合", advisory: "仅作参考", "prefer-high": "优先较高影响因子", strict: "最低影响因子门槛" },
  unknownAction: { keep: "保留待核", exclude: "排除" },
  track: { main: "主研究方向", extension: "拓展研究方向" },
  focus: { abstract: "摘要", introduction: "引言", method: "方法", results: "结果", conclusion: "结论", appendix: "附录", other: "其他" },
};

function inline(text: string): string {
  return text.replace(/[\\`*_{}[\]()#+.!<>|~$&-]/g, "\\$&");
}

/** A content-chosen fence keeps Markdown and embedded fences inside the complete text. */
function completeText(text: string): string {
  const longest = [...text.matchAll(/`+/g)].reduce((length, match) => Math.max(length, match[0].length), 0);
  const fence = "`".repeat(Math.max(3, longest + 1));
  return `${fence}text\n${text}\n${fence}`;
}

function readableValue(value: unknown, key: string): string {
  if (value === null) return "未设置（null）";
  if (value === "") return "空文本";
  if (typeof value === "boolean") return value ? "是" : "否";
  if (typeof value === "string") {
    const choice = choices[key]?.[value];
    if (choice) return `${choice}（${inline(value)}）`;
    return /[\r\n]/.test(value) || ["content", "prompt"].includes(key) ? completeText(value) : inline(value);
  }
  if (Array.isArray(value)) return value.length
    ? value.map((item, index) => `**第 ${index + 1} 项**\n\n${readableValue(item, key)}`).join("\n\n")
    : "无（空列表）";
  if (typeof value === "object" && value) return Object.entries(value).map(([field, item]) =>
    `**${inline(labels[field] || field)}**\n\n${readableValue(item, field)}`).join("\n\n") || "无（空配置）";
  return String(value);
}

function skillFiles(files: Row[]): string {
  return files.map((file, index) => [
    `### 文件 ${index + 1}：${inline(file.path)}`,
    `操作：${file.operation === "write" ? "写入完整文本" : "删除文件"}`,
    `原文件校验值：${file.expectedFileHash === null ? "无（新增文件）" : inline(file.expectedFileHash)}`,
    ...(file.operation === "write" ? ["完整文件内容：", completeText(file.content)] : []),
  ].join("\n\n")).join("\n\n");
}

/** Only the reply's frozen request identifies its proposal; no current page or session is consulted. */
export function agentProposalDisplay(reply: AgentProposalReply): AgentProposalDisplay | undefined {
  if (reply.status !== "completed" || reply.truncated || reply.error || reply.proposalError || typeof reply.text !== "string") return;
  const saved = reply.request?.contextRecord?.agentTask;
  if (typeof saved?.workspaceId !== "string" || !saved.workspaceId.trim()) return;
  try {
    const task = savedAgentTask(saved, saved.workspaceId);
    if (!task?.parser || !task.target || task.intent === "discuss") return;
    const proposal = parseAgentTaskProposal({ text: reply.text, truncated: false } as ModelResult, task);
    const kind = task.parser, mode = task.intent;
    const content = kind === "skill" ? skillFiles(proposal.after.files) : Object.entries(proposal.after).map(([field, value]) =>
      `### ${inline(labels[field] || field)}\n\n${readableValue(value, field)}`).join("\n\n");
    return {
      kind, mode, originalText: reply.text,
      markdown: [`## ${mode === "create" ? "创建" : "修改"}建议 · ${kinds[kind]}`,
        ...(proposal.explanation ? [`### 修改说明\n\n${readableValue(proposal.explanation, "explanation")}`] : []), content].join("\n\n"),
    };
  } catch { return; }
}

/** Reading messages project the original request record onto their own contextRecord. */
export function agentMessageProposalDisplay(message: Row): AgentProposalDisplay | undefined {
  if (message.role !== "assistant") return;
  return agentProposalDisplay({
    text: message.text, status: message.status, truncated: message.truncated, error: message.error, proposalError: message.proposalError,
    request: { contextRecord: message.contextRecord },
  });
}
