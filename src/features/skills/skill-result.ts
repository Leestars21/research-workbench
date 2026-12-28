import type { Row } from "../../shared/api.ts";

export type SkillResultSummary = {
  title: string;
  message: string;
  counts: Array<{ label: string; value: number }>;
  notes: string[];
};

/** Present known workflow facts without exposing the raw result payload. */
export function skillResultSummary(log: Row): SkillResultSummary {
  const result = log.result || {};
  const items = Array.isArray(result.items) ? result.items : [];
  const failures = Array.isArray(result.failures) ? result.failures : [];
  const summary: SkillResultSummary = { title: "执行结果", message: "结果已保存在当前工作区，可打开对应材料查看。", counts: [], notes: [] };
  if (log.skillId === "literature-discovery") {
    summary.title = "文献检索结果";
    summary.message = result.partialCoverage || failures.length ? "检索未覆盖全部来源，已取得的候选保留。" : "已完成本次检索，候选还需阅读与筛选。";
    summary.counts.push({ label: "取得候选", value: items.length });
    if (Number.isInteger(result.completedSources)) summary.counts.push({ label: "已完成来源查询", value: result.completedSources });
    summary.notes.push("候选依据题名、书目信息或摘要取得，尚未自动完成全文精读。");
  } else if (log.skillId === "evidence-synthesis") {
    summary.title = "证据摘录结果";
    summary.message = "已按字段检索原文。摘录与未检出项可在证据矩阵中逐项核对。";
    summary.counts.push({ label: "取得摘录", value: items.filter((item: Row) => item.status === "extracted").length });
    summary.counts.push({ label: "待补充或核验", value: items.filter((item: Row) => item.status !== "extracted").length });
    if (Array.isArray(result.skipped)) summary.counts.push({ label: "保留已有人工内容", value: result.skipped.length });
    summary.notes.push("本次为关键词摘录，未检出不代表论文没有报告该信息。");
  } else if (log.skillId === "zotero-mineru-extract") {
    summary.title = ["indexed", "reindexed"].includes(result.status) ? "文献索引已更新" : "文献索引结果";
    summary.message = result.message || "原文索引可供后续提问、总结与证据定位使用。";
    if (Number.isInteger(result.chunks)) summary.counts.push({ label: "可检索片段", value: result.chunks });
  } else if (log.skillId === "scheduled-literature-monitoring") {
    summary.title = "检索任务已创建";
    summary.message = "任务配置已保存，尚未因此执行文献检索。请到任务中心查看并运行。";
  } else if (typeof result.message === "string" && result.message.trim()) {
    summary.message = result.message;
  }
  if (failures.length) summary.counts.push({ label: "未完成项", value: failures.length });
  for (const entry of [...(Array.isArray(result.warnings) ? result.warnings : []), ...failures]) {
    const message = typeof entry === "string" ? entry : entry?.message || entry?.reason;
    if (typeof message === "string" && message.trim()) summary.notes.push(message);
  }
  return summary;
}


export function skillResultMarkdown(log: Row): string {
  if (typeof log.result?.content === "string" && log.result.content.trim()) return log.result.content;
  const summary = skillResultSummary(log);
  return [`# ${summary.title}`, summary.message,
    ...(summary.counts.length ? [summary.counts.map(item => `- ${item.label}：${item.value}`).join("\n")] : []),
    ...summary.notes].join("\n\n");
}
