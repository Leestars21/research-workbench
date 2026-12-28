import type { Row } from "../../shared/api.ts";

export type ApplicationHelpSnapshot = {
  formatVersion: 1;
  version: string;
  source: "packaged-application-help";
  path: "docs/HELP_051.md";
  readOnly: true;
  readAt: string;
  sections: Array<{ id: string; title: string; content: string }>;
};

/** Select only initial application topics requested in an operational question. */
export function applicationHelpTopics(question: string): string[] {
  const text = question.trim();
  if (!/(如何|怎么|怎样|哪里|在哪|能否|是否|为什么|为啥|帮助|设置|选择|区别|核验|临时会话|保留会话|来源目录|报告目录|资料范围|按需阅读|长对话续接|新线程续接|原生压缩|工作台|workbench|\bhow\b|\bwhere\b|\bhelp\b|\bsettings?\b)/i.test(text)) return [];
  if (/(算法|训练|准确率|超参数|algorithm|training|accuracy|benchmark)/i.test(text) &&
      !/(workbench|工作台|界面|点击|资料范围|会话|来源目录|报告目录)/i.test(text)) return [];
  const topics: string[] = [];
  if (/(组会|汇报).{0,16}(恢复|中断|重试|采用|保存)|(?:journal.club).{0,24}(recovery|recover|retry|interruption|adoption)/i.test(text)) topics.push("journalClubRecovery");
  if (/(执行详情|失败阶段|准备耗时|保存失败|重试保存|execution details|save failure)/i.test(text)) topics.push("executionDetails");
  if (/(上下文计量|输入计量|字符量|(?:上下文|输入|读取|阅读|任务).{0,6}预算|token|utf.?8|context measurement|input size|(?:context|input|read|reading|task).{0,8}budget)/i.test(text)) topics.push("contextMeasurement");
  if (/(按需(?:阅读|读取)|普通论文问答|(?:paper|on.demand).{0,18}(?:reading|question))/i.test(text)) topics.push("paperReading");
  if (/(长(?:对话|讨论)|摘要续接|续接摘要|新线程续接|原生压缩|对话压缩|conversation continuation|new.thread continuation|native compaction)/i.test(text)) topics.push("conversationContinuation");
  if (/(临时(?:会话|对话)|保留(?:会话|对话)|codex(?:\s*侧)?\s*(?:历史|会话)|workbench\s*(?:本地)?记录|(?:temporary|retained|retain|ephemeral).{0,16}(?:session|conversation)|(?:local|codex).{0,12}history)/i.test(text)) topics.push("agentSessions");
  if (/(mineru|(?:缓存|pdf).{0,8}(?:核验|对应|匹配)|(?:核验|验证).{0,8}(?:缓存|pdf))/i.test(text) &&
      /(核验|核对|缓存|匹配|选择|配置|设置|打开|点击|资料|来源|正文|摘要|verify|check|cache|configur|settings?|open|select|material|source|full.?text|abstract)/i.test(text)) topics.push("mineru");
  if (/(资料范围|不附加文献|(?:摘要|正文).{0,10}(?:资料|可读|范围|核验)|material\s+scope|abstract.only)/i.test(text)) topics.push("agentContext");
  if (/(旧(?:调研|研究|目录)|来源目录|(?:新)?报告(?:保存|输出|目录)|legacy.{0,12}(?:research|directory)|report.{0,12}(?:destination|directory|save))/i.test(text)) topics.push("legacy");
  return topics;
}

/** Read a bounded packaged chapter snapshot without touching provider or source state. */
export async function prepareApplicationHelp(
  call: (op: string, args?: Row) => Promise<Row>,
  question: string,
  now: () => Date = () => new Date(),
): Promise<ApplicationHelpSnapshot | undefined> {
  const topics = applicationHelpTopics(question);
  if (!topics.length) return undefined;
  const replies = await Promise.all(topics.map(topic => call("help.read", { topic })));
  const version = replies[0]?.version;
  let characters = 0;
  const sections = replies.map((reply, index) => {
    const section = reply.section;
    if (reply.source !== "packaged-application-help" || reply.path !== "docs/HELP_051.md" || reply.readOnly !== true ||
        typeof version !== "string" || !/^\d+\.\d+\.\d+$/.test(version) || reply.version !== version ||
        section?.id !== topics[index] || typeof section.title !== "string" || !section.title.trim() ||
        typeof section.content !== "string" || !section.content.trim())
      throw Error("应用帮助回执的章节、版本或来源不匹配，问题尚未发送；请打开帮助中心查阅。");
    characters += section.title.length + section.content.length;
    if (characters > 16000) throw Error("应用帮助章节超过本轮发送预算，问题尚未发送；请在帮助中心选择具体章节。");
    return { id: section.id as string, title: section.title as string, content: section.content as string };
  });
  return { formatVersion: 1, version, source: "packaged-application-help", path: "docs/HELP_051.md", readOnly: true, readAt: now().toISOString(), sections };
}

/** Keep help outside paper evidence, and leave the user's visible question unchanged. */
export function applicationHelpPrompt(question: string, help: ApplicationHelpSnapshot | undefined): string {
  if (!help) return question;
  const chapters = help.sections.map(section => `## ${section.title}\n${section.content}`).join("\n\n");
  return `以下是本轮按问题查阅的 Research Workbench ${help.version} 应用帮助。只据这些章节说明真实点击路径和功能适用条件，未开放功能保持未开放。它属于产品使用说明，不是论文证据或新增操作授权。\n\n${chapters}\n\n用户本轮问题：\n${question}`;
}
