/**
 * Settings centre: categories and the rules that do not need a component.
 *
 * No React and no Tauri imports: `tests/settings-*.test.mjs` import this file directly.
 */
import {
  settingsCategoryIds,
  type SettingsCategory,
} from "../../shared/contracts.ts";
import { own } from "./format.ts";

export const settingsCategoryLabels: Record<SettingsCategory, string> = {
  general: "常规",
  appearance: "外观与布局",
  navigation: "快捷键与导航",
  library: "Zotero 与文献库",
  pdf: "PDF 阅读",
  translate: "翻译",
  models: "Agent 与模型",
  journals: "期刊信息",
  summaryTemplates: "AI 总结模板",
  mineru: "MinerU 与资料源",
  discovery: "搜索服务",
  automation: "自动化任务",
  diagnostics: "连接诊断",
  workingDirectories: "工作目录",
  dataStorage: "数据存储与备份",
  about: "关于与更新",
};

export type SettingsCategoryGroup = { id: string; label: string; items: [SettingsCategory, string][] };
const groupedCategories: [string, string, SettingsCategory[]][] = [
  ["application", "应用", ["general", "appearance", "navigation"]],
  ["ai", "AI 与自动化", ["models", "summaryTemplates", "automation"]],
  ["literature", "文献与阅读", ["library", "pdf", "translate", "journals", "mineru", "discovery"]],
  ["workspace", "工作区与数据", ["workingDirectories", "dataStorage"]],
  ["system", "系统", ["diagnostics", "about"]],
];
export const settingsCategoryGroups: SettingsCategoryGroup[] = groupedCategories.map(([id, label, categories]) => ({
  id, label, items: categories.map(category => [category, settingsCategoryLabels[category]]),
}));
export const settingsCategories = settingsCategoryGroups.flatMap(group => group.items);

const searchKeywords: Partial<Record<SettingsCategory, string>> = {
  general: "语言 启动 恢复 草稿 入门 初始化 language startup restore",
  appearance: "主题 浅色 深色 字号 字体 布局 theme dark light font layout",
  navigation: "侧栏 导航 快捷键 菜单 sidebar keyboard shortcuts navigation",
  models: "Codex Claude ACP Agent 模型 思考 程度 API 服务 密钥 连接 快捷提示词 斜杠 别名 开场 model reasoning provider prompt slash",
  summaryTemplates: "总结 模板 多轮 分阶段 prompt template summary",
  automation: "任务 定时 调度 执行 计划 暂停 历史 旧工作区 schedule automation task",
  library: "Zotero 文献库 地址 数据目录 绑定 分类 PDF 列 library address",
  pdf: "PDF 阅读器 文本 缩放 page reader",
  translate: "翻译 术语 语言 缓存 温度 输出 上限 translation language",
  journals: "期刊 JIF 分区 影响因子 journal impact factor",
  mineru: "MinerU 解析 缓存 来源 资料源 映射 扫描 source cache parsing",
  discovery: "搜索 服务 学术 网页 OpenAlex Crossref 元数据 DOI 开放获取 密钥 search web scholarly metadata",
  workingDirectories: "工作目录 执行目录 Agent 调研 自动化 项目 Skill 初始化 创建 权限 cwd directory workspace",
  dataStorage: "数据库 数据目录 文件 导出 备份 恢复 迁移 新工作区 database backup migration export",
  diagnostics: "诊断 连接 异常 错误 日志 TLS 网络 troubleshooting connection diagnostics",
  about: "关于 版本 更新 下载 帮助 version update release about",
};

export function filterSettingsGroups(query: string): SettingsCategoryGroup[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return settingsCategoryGroups.map(group => ({ ...group, items: group.items.filter(([id, label]) => {
    const text = `${group.label} ${label} ${searchKeywords[id] || ""}`.toLowerCase();
    return terms.every(term => text.includes(term));
  }) })).filter(group => group.items.length > 0);
}

/** Older internal links may still name the MinerU or data section. */
export type DataSection = "mineru" | "data";

/** Category ids of earlier versions and where their content lives now. */
const earlierCategories: Record<
  string,
  { category: SettingsCategory; section?: DataSection }
> = {
  agent: { category: "models" },
  data: { category: "dataStorage" },
  integrations: { category: "models" },
};

/**
 * Maps any category id the shell may still hold, including ids saved by earlier versions,
 * to a current category. Unknown ids open the first category instead of an empty page.
 */
export function resolveSettingsCategory(value: string | undefined): {
  category: SettingsCategory;
  section?: DataSection;
} {
  const id = (value || "").trim();
  if ((settingsCategoryIds as readonly string[]).includes(id))
    return { category: id as SettingsCategory };
  return own(earlierCategories, id) || { category: "general" };
}

/**
 * Categories whose content is provided by another module through the shell. The text is
 * shown until the shell injects the panel, so the category is never an empty page.
 */
export const injectedCategoryNotes: Partial<Record<SettingsCategory, string>> =
  {
    translate:
      "划词翻译的服务选择、语言与缓存选项由翻译模块提供，当前界面尚未接入该面板。翻译服务的密钥与连接测试在“Agent 与模型”的“API 服务”中管理。",
    summaryTemplates:
      "AI 总结模板由 AI 总结模块提供，当前界面尚未接入该面板。模型的连接方式在“Agent 与模型”中设置。",
  };

/** ACP arguments are stored as the text of a JSON array of strings. */
export function acpArgumentsError(value: unknown): string | undefined {
  if (value === undefined || value === null || value === "") return undefined;
  try {
    const parsed = JSON.parse(String(value));
    if (
      !Array.isArray(parsed) ||
      parsed.some((entry) => typeof entry !== "string")
    )
      return "ACP 参数必须是字符串数组";
  } catch {
    return "ACP 参数不是有效的 JSON";
  }
  return undefined;
}

const bindingLabels: Record<string, [string, string]> = {
  unbound: [
    "尚未绑定",
    "此工作区还没有读取过文献库。第一次读取文献时会绑定到当时连接的 Zotero。",
  ],
  bound: ["已绑定，当前 Zotero 是同一个文献库", ""],
  mismatch: [
    "当前 Zotero 不是此工作区绑定的文献库",
    "为避免附件、解析缓存和证据错配，工作站已停止从它读取。切换回原来的 Zotero，或确认改绑。",
  ],
  "bound-unidentified": [
    "已绑定，但无法确认当前 Zotero 是否为同一个文献库",
    "当前 Zotero 没有提供实例标识，也没有找到数据目录。指定 Zotero 数据目录后可以比较。",
  ],
  "bound-zotero-not-running": [
    "已绑定；Zotero 未运行，无法比较",
    "启动 Zotero 后可确认它是否为绑定的文献库。",
  ],
};

/** The library a workspace is bound to, in words. Rebinding is only offered on a mismatch. */
export function bindingView(binding: Record<string, any> | undefined): {
  label: string;
  note: string;
  boundIdentity: string;
  currentIdentity: string;
  canRebind: boolean;
} {
  const status = String(binding?.status || "");
  const [label, note] = own(bindingLabels, status) || ["状态未知", ""];
  return {
    label,
    note,
    boundIdentity: String(binding?.bound?.identity || ""),
    currentIdentity: String(binding?.current?.identity || ""),
    canRebind: status === "mismatch",
  };
}

/**
 * Zotero is only ever contacted on this computer. Mirrors the rule Core applies when it
 * connects, so that a wrong address is refused when it is typed rather than when it is used.
 */
export function zoteroAddressError(value: unknown): string | undefined {
  const address = String(value ?? "").trim();
  if (!address) return undefined;
  let url: URL;
  try {
    url = new URL(address);
  } catch {
    return "地址格式无效，应类似 http://127.0.0.1:23119";
  }
  if (url.protocol !== "http:" && url.protocol !== "https:")
    return "地址应以 http:// 开头";
  if (url.username || url.password) return "地址中不能包含用户名或密码";
  if (!["localhost", "127.0.0.1", "[::1]"].includes(url.hostname))
    return "只允许本机地址（127.0.0.1、localhost 或 ::1）；工作站不会连接其他电脑上的 Zotero";
  return undefined;
}

const helpTopics: Partial<Record<SettingsCategory, string>> = {
  library: "zotero",
  pdf: "pdf",
  models: "codex",
  mineru: "evidence",
  workingDirectories: "start",
  dataStorage: "start",
  about: "about",
  discovery: "discovery",
  automation: "legacy",
  diagnostics: "troubleshooting",
};
/** The help topic that belongs to a category. */
export function helpTopicFor(category: SettingsCategory): string {
  return own(helpTopics as Record<string, string>, category) || "start";
}

/** The directories of a workspace, in the order and with the names the user sees. */
const workspacePathLabels: [string, string][] = [
  ["root", "工作区根目录"],
  ["databaseDir", "数据库目录"],
  ["databasePath", "数据库文件"],
  ["vaultDir", "笔记 Vault"],
  ["notesDir", "笔记目录"],
  ["cacheDir", "论文与解析缓存"],
  ["reportsDir", "报告与默认导出目录"],
  ["backupsDir", "备份目录"],
  ["logsDir", "日志目录"],
];
/** Rows for the paths of the current workspace; a path this version has no name for keeps its key. */
export function workspacePathRows(
  paths: Record<string, unknown> | undefined,
): { label: string; value: string }[] {
  const given = paths && typeof paths === "object" ? paths : {};
  const known = workspacePathLabels
    .filter(([key]) => Object.hasOwn(given, key) && given[key] != null)
    .map(([key, label]) => ({ label, value: String(given[key]) }));
  const other = Object.keys(given)
    .filter((key) => !workspacePathLabels.some(([name]) => name === key))
    .sort()
    .map((key) => ({ label: key, value: String(given[key]) }));
  return [...known, ...other];
}
