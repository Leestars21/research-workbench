import { useEffect, useMemo, useState } from "react";
import type { WorkbenchHost } from "../../shared/contracts";
import type { Row } from "../../shared/api";
import { GenerationRecord } from "./ReadingSessionBar";
import type { ContextRecord } from "./agent-context";
import { auditCitations, auditLine } from "./citations";
import ContextSources, { type SectionRequest } from "./ContextSources";
import { answerEvidenceWarnings, type SourceAction } from "./context-view";
import { projectReadEvidenceRecord } from "../projects/project-read-evidence";
import { answerPageCitations } from "./answer-page-citations";
import "./agent-context.css";

type Props = {
  /** The record of the question this answer belongs to. */
  record: ContextRecord;
  /** Text of the answer; when given, the record also says how the answer used its evidence. */
  answer?: string;
  /** Records of the turns before this one, oldest first (pages they confirmed stay valid). */
  earlier?: ContextRecord[];
  host: Pick<WorkbenchHost, "openAttachment" | "openPaper" | "openLink">;
  /** Kept for shell compatibility; historical evidence never changes the next question. */
  onAction?: (action: SourceAction) => void;
  onReadSections?: (request: SectionRequest) => void;
  /** A citation mark of this answer to bring into view; opens the record. */
  reveal?: { reference: string; at: number };
  disabled?: boolean;
  generation?: Row;
};

const time = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? "" : date.toLocaleString("zh-CN", { hour12: false });
};

/**
 * The outbound receipt and the complete local source record for one answer.
 */
export default function AgentContextUsed({
  record,
  answer,
  earlier,
  host,
  reveal,
  generation,
}: Props) {
  const [open, setOpen] = useState(Boolean(reveal));
  useEffect(() => {
    if (reveal) setOpen(true);
  }, [reveal]);
  const evidence = useMemo(() => projectReadEvidenceRecord(record), [record]);
  const progressive = record.context?.bundleKind === "project" && record.context.readingMode === "progressive";
  const provided = evidence.context?.items.length ?? 0;
  const budget = record.receipt?.readingBudget;
  const count = (value: number) => value.toLocaleString("en-US");
  const audit = useMemo(
    () => (answer?.trim() ? auditCitations(answer, record, earlier) : undefined),
    [answer, record, earlier],
  );
  const pageCitations = useMemo(() => answerPageCitations(answer, record, earlier), [answer, record, earlier]);
  const meta = [
    record.receipt?.sentAt ? budget ? "本轮请求已发送" : "本轮已发送资料" : "资料记录 · 发送状态未确认",
    record.scopeLabel && `范围：${record.scopeLabel}`,
    time(record.receipt?.sentAt || record.preparedAt),
  ].filter(Boolean);
  const warnings = useMemo(() => {
    const items = answerEvidenceWarnings(record);
    if (audit?.unknown.length) items.push(`引用 ${audit.unknown.join("、")} 未在本轮资料中找到`);
    if (audit?.unconfirmedPages) items.push("回答中部分页码没有已核对来源，无法回跳");
    if (audit?.uncitedClaims) items.push(`回答中有 ${audit.uncitedClaims} 段实质内容没有标注依据`);
    if (audit?.abstractLabels.length) items.push(`回答引用的 ${audit.abstractLabels.join("、")} 仅为摘要，不能代表全文结论`);
    return items;
  }, [record, audit]);
  return (
    <div className="acx-used-record">
      {pageCitations.length > 0 && <div className="acx-inline-citations" role="group" aria-label="回答引用的原文">
        {pageCitations.map(citation => <button type="button" key={citation.reference}
          title={`${citation.reference} · 第 ${citation.page} 页：${citation.quote}`}
          onClick={() => host.openAttachment(citation.ref, { page: citation.page, quote: citation.quote, sourceSnapshot: citation.sourceSnapshot })}>
          {citation.reference} · 第 {citation.page} 页
        </button>)}
      </div>}
      <details
        className="acx-used"
        open={open}
        onToggle={(event) => setOpen(event.currentTarget.open)}
        onKeyDown={(event) => {
          if (event.key !== "Escape" || !open) return;
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
          event.currentTarget.querySelector<HTMLElement>("summary")?.focus();
        }}
      >
        <summary>查看依据</summary>
        {open && (
          <div className="acx-used-content">
            <div className="acx-used-meta">{meta.join(" · ")}</div>
            {progressive && <p role="status">初始请求仅提供项目目录；本任务随后实际读取 {provided} 段资料、{evidence.context?.characters || 0} 字符。下方引用仅核对这些实读来源。</p>}
            {record.commandInvocation && <section className="agent-command-receipt" aria-label="命令调用记录">
              <strong>/{record.commandInvocation.name}</strong>
              <p>{record.commandInvocation.source.kind === "skill" ? `Skill ${record.commandInvocation.source.skillId} · 版本 ${record.commandInvocation.source.revision ?? "未记录"}` : record.commandInvocation.source.kind === "custom" ? `自定义命令 · 修订 ${record.commandInvocation.source.revision}` : "内置命令"} · {record.commandInvocation.commandId}</p>
              <p>任务：{record.commandInvocation.operationId || "未记录"} · 模型：{record.commandInvocation.generation?.model || "未报告"}</p>
              {record.commandInvocation.cwd && <p>工作目录：{record.commandInvocation.cwd}</p>}
            </section>}
            {budget && <section className="acx-sent-budget" aria-label="本轮资料发送预算">
              <dl>
                <div><dt>科学正文</dt><dd>{count(budget.scientificCharacters)} / {count(budget.limitCharacters)} 字符</dd></div>
                <div><dt>完整请求（含问题与历史）</dt><dd>{count(budget.promptCharacters ?? record.receipt!.promptCharacters)}{budget.promptLimitCharacters !== undefined && ` / ${count(budget.promptLimitCharacters)}`} 字符</dd></div>
                <div><dt>预算省略的周边原文</dt><dd>{count(budget.omittedPassages)} 段 · {count(budget.omittedCharacters)} 字符</dd></div>
              </dl>
              <p>{budget.omittedPassages > 0
                ? "下方保留发送前的完整来源记录，供核对原文；其中被预算省略的段落没有发送给 Agent。"
                : "本次没有因发送预算省略原文段落；下方保留完整来源记录，供核对原文。"}</p>
              {Boolean(budget.providedReferences?.length) && <p>已提供正文或公式：{budget.providedReferences!.join("、")}。</p>}
              {Boolean(budget.omittedPassageReferences?.length) && <p>其中有原文段落未发送：{budget.omittedPassageReferences!.join("、")}。</p>}
              {Boolean(budget.omittedReferences?.length) && <p>完全未发送正文的资料标识：{budget.omittedReferences!.join("、")}。</p>}
            </section>}
            {warnings.length > 0 && <ul className="acx-evidence-warnings" aria-label="来源与页码限制">
              {warnings.map((warning, index) => <li key={`${index}:${warning}`}>{warning}</li>)}
            </ul>}
            {audit && (
              <div
                className="acx-audit"
                data-tone={audit.unknown.length || audit.unconfirmedPages || audit.uncitedClaims ? "warn" : undefined}
              >
                {budget && budget.omittedPassages > 0
                  ? `回答在本地来源记录中引用了 ${audit.cited.length} 条；部分原文未随本轮请求发送，实际发送范围受上方预算约束。`
                  : auditLine(audit, provided)}
              </div>
            )}
            <ContextSources record={record} host={host} reveal={reveal} mode="answer" citedReferences={audit?.cited} />
            {generation && <GenerationRecord audit={generation} />}
          </div>
        )}
      </details>
    </div>
  );
}
