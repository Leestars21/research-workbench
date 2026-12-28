import type { ContextItem, GenerationAudit } from "../../shared/contracts.ts";
import { paperLink } from "../../shared/attachments.ts";
import { describeContext } from "./context-view.ts";
import { annotateAnswer, auditCitations, citePrefix, resolveCitation } from "./citations.ts";
import type { ContextRecord, CoreCall } from "./agent-context.ts";
import { snapshotForAttachment } from "../../shared/source-version.ts";
import { proseParts } from "../research/model-output.ts";
import { projectReadEvidenceRecord } from "../projects/project-read-evidence.ts";
import { projectFileTarget, projectFileLink } from "../projects/project-source.ts";
import { associateProjectRecords } from "../projects/project-model.ts";

export type AgentAnswerNoteInput = {
  record: ContextRecord;
  text: string;
  earlier?: ContextRecord[];
  model?: string;
  truncated?: boolean;
  answeredAt?: string;
  generation?: GenerationAudit;
};

const oneLine = (value: unknown, limit = 160) => String(value ?? "").replace(/\s+/g, " ").trim().slice(0, limit);
const quote = (value: unknown) => String(value ?? "").split("\n").map(line => `> ${line}`).join("\n");
const sourceLabels: Record<string, string> = {
  "project-metadata": "项目目标与结论", paper: "文献原文", note: "项目笔记", discussion: "保存的讨论", "user-file": "项目资料",
};

/** Builds from the answer's frozen record; it never retrieves or rewrites source history. */
export function agentAnswerNote(input: AgentAnswerNoteInput): { title: string; content: string } {
  if (!input.text.trim()) throw new Error("这条回答没有可保存的内容。");
  const record = projectReadEvidenceRecord(input.record);
  const earlier = (input.earlier || []).map(owner => projectReadEvidenceRecord(owner));
  const audit = auditCitations(input.text, record, earlier);
  const items = record.context?.items ?? [];
  const sources = record.context?.sources ?? [];
  const retained: Array<{ owner: ContextRecord; item: ContextItem }> = [];
  const add = (owner: ContextRecord, item: ContextItem) => {
    if (!retained.some(entry => entry.owner === owner && entry.item === item)) retained.push({ owner, item });
  };
  for (const reference of audit.cited) {
    const item = items.find(entry => entry.reference === reference);
    if (item) add(record, item);
  }
  const records = [record, ...[...earlier].reverse()];
  for (const part of proseParts(input.text)) if (!part.code) {
    for (const match of part.text.matchAll(/\[[^\]\n]*\]\((rwb:\/\/paper\/[^)\s]+)\)/g)) {
      const target = resolveCitation(match[1], record, earlier);
      if (target.kind !== "page" || !target.ref) continue;
      for (const owner of records) {
        const item = owner.context?.items.find(entry => entry.reference === target.reference && entry.paperId === target.paperId && entry.page === target.page && entry.quote === target.quote && entry.attachmentKey === target.ref!.attachmentKey);
        if (!item) continue;
        const snapshot = snapshotForAttachment(owner, target.ref);
        if (target.sourceSnapshot && (snapshot?.contentSha256 !== target.sourceSnapshot.contentSha256 || snapshot?.libraryIdentity !== target.sourceSnapshot.libraryIdentity)) continue;
        add(owner, item); break;
      }
    }
  }
  const body = proseParts(annotateAnswer(input.text, record, earlier)).map(part => part.code ? part.text : part.text.replace(/\[([^\]\n]*)\]\((rwb:\/\/(?:cite|paper)\/[^)\s]+)\)/g, (_whole, label: string, href: string) => {
    const target = resolveCitation(href, record, earlier);
    const code = (target.kind === "passage" || target.kind === "page") && retained.find(entry => entry.item.reference === target.reference && entry.item.sourceKind === "user-file");
    const codeTarget = code && projectFileTarget(code.item);
    if (codeTarget) return `[${label}](${projectFileLink(codeTarget)})`;
    if ((target.kind === "passage" || target.kind === "page") && target.page && target.ref) {
      const snapshot = target.sourceSnapshot;
      const display = label || `PDF 第 ${target.page} 页`;
      return snapshot?.contentSha256 && snapshot.libraryIdentity
        ? `[${display}](${paperLink(target.paperId, target.page, target.ref.attachmentKey, { contentSha256: snapshot.contentSha256, libraryIdentity: snapshot.libraryIdentity })})`
        : `[${display}]（留存页码缺少内容版本，待核对）`;
    }
    return `[${label}]`;
  })).join("");
  const model = input.generation?.confirmed.model || input.model || "未确认";
  const lines = [
    `# ${oneLine(record.question || record.purpose, 80)}`,
    "", `> 问题：${oneLine(record.question, 1000)}`, `> 范围：${oneLine(record.scopeLabel, 1000) || "未记录"}`,
    `> 回答时间：${input.answeredAt || "未记录"} · 模型：${oneLine(model)}`,
    ...(record.sessionId || record.modelRunId ? [`> 会话：${oneLine(record.sessionId) || "未记录"} · 运行：${oneLine(record.modelRunId) || "未记录"}`] : []),
    "", "## 回答", "", body.trim(), "",
  ];
  if (input.truncated) lines.push("> 回答未完整生成，保留当前已生成内容。", "");
  lines.push("## 回答引用的留存依据", "");
  if (!retained.length) lines.push("回答没有引用可定位的留存资料。", "");
  for (const { owner, item } of retained) {
    const reference = item.reference;
    const source = owner.context?.sources.find(entry => item.sourceKey ? entry.sourceKey === item.sourceKey : entry.paperId === item.paperId && (entry.attachmentKey ?? "") === (item.attachmentKey ?? ""));
    const target = resolveCitation(`${citePrefix}${reference}`, owner);
    const codeTarget = projectFileTarget(item);
    const location = codeTarget ? `[代码第 ${codeTarget.lineStart}–${codeTarget.lineEnd} 行](${projectFileLink(codeTarget)})` : target.kind === "passage" && target.page && target.ref
      ? target.sourceSnapshot?.contentSha256 && target.sourceSnapshot.libraryIdentity
        ? `[PDF 第 ${target.page} 页](${paperLink(target.paperId, target.page, target.ref.attachmentKey, { contentSha256: target.sourceSnapshot.contentSha256, libraryIdentity: target.sourceSnapshot.libraryIdentity })})`
        : `留存 PDF 第 ${target.page} 页（缺少内容版本，待核对）`
      : item.sourceKind && item.sourceKind !== "paper" ? "本地记录来源，无 PDF 页码" : "PDF 页码未核对或未知";
    const locator = item.locator || source?.locator || {};
    const facts = [
      sourceLabels[String(item.sourceKind || source?.sourceKind || "")] || (item.level === "metadata-abstract" ? "仅摘要" : "提供的文献资料"),
      oneLine(item.paperTitle || item.title || source?.title || item.paperId || item.sourceKey),
      oneLine(item.attachmentLabel || source?.attachmentLabel), oneLine(item.section || item.heading), location,
      locator.relativePath ? `文件 ${oneLine(locator.relativePath, 500)}${locator.lineStart ? ` · 第 ${locator.lineStart}–${locator.lineEnd || locator.lineStart} 行` : ""}` : "",
      item.sourceKey ? `来源 ${oneLine(item.sourceKey)}` : "", codeTarget ? `资料版本 ${codeTarget.revision} · 快照 ${codeTarget.treeHash}` : ["string", "number"].includes(typeof (item.version || source?.version)) ? `版本 ${item.version || source?.version}` : "",
      owner !== record ? `前轮依据 · ${oneLine(owner.question, 160)} · ${oneLine(owner.receipt?.sentAt || owner.preparedAt)}` : "",
    ].filter(Boolean);
    lines.push(`- **${reference}** ${facts.join(" · ")}`, quote(item.quote || item.text || ""));
    if (item.quoteShortened) lines.push("> 原记录仅留存片段开头；未重新读取或补全。 ");
    lines.push("");
  }
  lines.push("## 覆盖与引用检查", "");
  if (record.context?.bundleKind === "project") {
    lines.push(`- 项目记录保留 ${sources.length} 个来源、${items.length} 段资料。`, `- ${record.context.stats?.complete === true ? "项目检索记录报告资料完整提供。" : "部分项目资料未完整提供；以各来源记录为准。"}`);
  } else {
    const view = describeContext(record);
    lines.push(`- ${view.headline}`);
    for (const notice of view.notices) lines.push(`- ${notice.text}`);
  }
  const budget = record.receipt?.readingBudget;
  if (budget) {
    lines.push(`- 本轮实际发送科学正文 ${budget.scientificCharacters} / ${budget.limitCharacters} 字符；预算省略 ${budget.omittedPassages} 段、${budget.omittedCharacters} 字符。`);
    if (budget.omittedReferences?.length) lines.push(`- 完全未发送正文的标识：${budget.omittedReferences.join("、")}。`);
    if (budget.omittedPassageReferences?.length) lines.push(`- 有原文段落未发送的标识：${budget.omittedPassageReferences.join("、")}。`);
  }
  if (audit.unknown.length) lines.push(`- 未提供的引用标识：${audit.unknown.join("、")}。`);
  if (audit.uncitedClaims) lines.push(`- ${audit.uncitedClaims} 段实质内容没有标注依据。`);
  if (audit.abstractLabels.length) lines.push(`- ${audit.abstractLabels.join("、")} 仅为摘要，不能代表全文结论。`);
  if (audit.unconfirmedPages) lines.push(`- ${audit.unconfirmedPages} 个页码链接没有已核对来源。`);
  if (retained.some(entry => entry.owner !== record)) lines.push("- 本回答明确引用的前轮依据已按原记录留存；没有重新检索或补写原文。");
  lines.push("- 没有出现在提供资料中的内容，不能解释为原论文没有报告。", "");
  return { title: `Agent 回答：${oneLine(record.question || record.purpose, 60)}`, content: lines.join("\n") };
}

/** The caller owns session/workspace locking and provides an already scoped Core call. */
export async function saveAgentAnswerNote(call: CoreCall, input: AgentAnswerNoteInput, paperId = ""): Promise<string> {
  const note = agentAnswerNote(input);
  const projectId = input.record.context?.bundleKind === "project" ? input.record.context.projectId : undefined;
  let stableId: string | undefined;
  if (projectId) {
    const identity = JSON.stringify([input.record.workspaceId, projectId, input.record.modelRunId, input.record.sessionId, input.text]);
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(identity));
    stableId = "answer-" + Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, "0")).join("");
  }
  const existing = stableId ? (await call("notes.list", {})).items?.find((row: { id: string }) => row.id === stableId) : undefined;
  if (existing && existing.content !== note.content) throw Error("此前保存的项目笔记已有人工修改，未覆盖该笔记。请从笔记中继续编辑。");
  const saved = existing ? { note: existing } : await call("notes.save", { ...note, ...(stableId ? { id: stableId, createOnly: true } : {}), paperId, generation: input.generation });
  const id = saved?.note?.id;
  if (typeof id !== "string" || !id) throw new Error("笔记保存后没有返回标识");
  if (projectId) {
    const { project } = await call("projects.get", { id: projectId });
    await call("projects.save", { id: projectId, expectedUpdatedAt: project.updatedAt, noteIds: associateProjectRecords(project.noteIds, [id]) });
  }
  return id;
}
