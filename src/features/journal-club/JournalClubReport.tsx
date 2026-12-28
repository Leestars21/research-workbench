import { useEffect, useRef, useState } from "react";
import type { Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { Dialog } from "../../shared/ui";
import { callInWorkspace, getWorkspaceIdentity } from "../../shared/api";
import { Markdown } from "../notes/Markdown";
import { candidateNumberLabel, candidatePageLabel, effectiveJournalClubReport, journalClubSections, journalClubSource, reportText, type JournalClubPrepared, type JournalClubRun } from "./journal-club-model";
import { assertJournalClubExportCurrent, journalClubExportIdentity, previewJournalClubExport, type JournalClubExportPayload, type JournalClubExportPreview } from "./journal-club-export";
import JournalClubDeckEditor, { JournalClubSlideView } from "./JournalClubDeckEditor";
import { loadJournalClubDeckImages } from "./journal-club-deck";

export default function JournalClubReport({ run, prepared, host, onError, onExport, onRecover, onRunChange, onSavingChange, disabled = false }: {
  run: JournalClubRun; prepared?: JournalClubPrepared; host: WorkbenchHost; onError: (failure: unknown) => void;
  onExport?: (payload: JournalClubExportPayload) => Promise<void>; onRecover?: () => Promise<void>; disabled?: boolean;
  onRunChange?: (run: JournalClubRun) => void; onSavingChange?: (saving: boolean) => void;
}) {
  const papers = run.prepared?.papers || prepared?.papers || [];
  const report = effectiveJournalClubReport(run);
  const [preview, setPreview] = useState<JournalClubExportPreview>(), [editing, setEditing] = useState(false);
  const [exporting, setExporting] = useState(false), exportingNow = useRef(false), mounted = useRef(true);
  const identity = journalClubExportIdentity(run);
  const latestIdentity = useRef(identity);latestIdentity.current = identity;
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  useEffect(() => { setPreview(undefined); }, [identity]);
  const prepareExport = async () => {
    if (disabled || exportingNow.current || !run.deckPlan?.reviewedAt) return;
    const owner = identity;exportingNow.current = true;setExporting(true);
    try { const result = previewJournalClubExport(run);result.payload.images = await loadJournalClubDeckImages(result.payload.plan, run, (op, args) => callInWorkspace(run.workspaceId, op, args));if (mounted.current && latestIdentity.current === owner && getWorkspaceIdentity() === run.workspaceId) setPreview(result); }
    catch (failure) { onError(failure); }
    finally { exportingNow.current = false;if (mounted.current) setExporting(false); }
  };
  async function exportConfirmed() {
    if (!preview || !onExport || disabled || exportingNow.current) return;
    exportingNow.current = true; setExporting(true);
    try {
      assertJournalClubExportCurrent(preview, run, run.workspaceId);
      const saved = await callInWorkspace(run.workspaceId, "journal-club.run.get", { workspaceId: run.workspaceId, id: run.id }), current = saved.run || saved;
      assertJournalClubExportCurrent(preview, current, getWorkspaceIdentity() || "");
      await onExport(preview.payload);
      if (mounted.current) setPreview(undefined);
    } catch (failure) { if (mounted.current) onError(failure); }
    finally { exportingNow.current = false; if (mounted.current) setExporting(false); }
  }
  return <section aria-label="组会汇报文字">
    <div className="toolbar">
      <h4>汇报文字</h4>
      <button onClick={() => void navigator.clipboard.writeText(reportText(run)).then(() => host.notice("汇报文字已复制。")).catch(onError)}>复制汇报文字</button>
      {onRunChange && <button disabled={disabled || exporting} onClick={() => setEditing(true)}>编辑与审核页计划</button>}
      {onExport && <button disabled={disabled || exporting || !run.deckPlan?.reviewedAt} onClick={() => void prepareExport()}>{exporting && !preview ? "核验原图…" : "预览与导出 PPTX"}</button>}
    </div>
    {!run.deckPlan?.reviewedAt && onRunChange && <p role="status">先保存已审核页计划，再预览与导出；原报告和模型步骤保留。</p>}
    {editing && <JournalClubDeckEditor run={run} onError={onError} onSavingChange={onSavingChange} onClose={() => setEditing(false)} onSaved={saved => { onRunChange?.(saved);setEditing(false);host.notice("已审核页计划已保存，可直接预览与导出。"); }} />}
    {run.reviewedReport && <p role="status">{run.reportPersistence?.state === "adopted" ? "修订版已保存并完成采用登记。" : run.reportPersistence?.state === "adoption-pending" ? "修订版已保存，采用登记尚未完成。" : run.reportPersistence?.state === "conflict" ? "已保存成果与当前版本存在冲突，请核对人工修改。" : "显示已保存修订版，采用状态待核对。"}原报告与阅读记录保留。</p>}
    {run.reportPersistence?.reason && <p role={run.reportPersistence.state === "conflict" ? "alert" : "status"}>{run.reportPersistence.reason}</p>}
    {run.reportPersistence?.state === "adoption-pending" && onRecover && <button disabled={disabled} onClick={() => void onRecover().catch(onError)}>只恢复保存与采用登记</button>}
    {journalClubSections.map(([id, title]) => {
      const section = report?.sections?.find((item: Row) => item.id === id);
      const selections = (Array.isArray(run.selections) ? run.selections : []).filter((item: Row) => item.selected && item.reportSectionIds?.includes(id));
      const figures = run.figures.filter(candidate => section?.figureIds?.includes(candidate.id) || selections.some((item: Row) => item.candidateId === candidate.id));
      return <section key={id} aria-label={`汇报部分 ${title}`}>
        <h4>{title}</h4>
        <Markdown text={section?.text || "本节尚未生成或保存。"} onLink={host.openLink} />
        {section?.sourceReferences?.length > 0 && <div className="journal-club-report-figures">
          <p>本节原文来源</p>
          {section.sourceReferences.map((reference: string) => {
            const source = journalClubSource(run, reference);
            if (!source?.paperId) return <p key={reference} className="muted">来源片段尚未定位。</p>;
            const verifiedPage = source.pageLinkable === true && Number.isInteger(source.page) && source.page > 0;
            const paper = papers.find(item => item.paperId === source.paperId);
            return <button key={reference} onClick={() => host.openAttachment({ paperId: source.paperId, attachmentKey: source.attachmentKey }, verifiedPage ? { page: source.page } : undefined)}>
              {source.paperTitle || source.title || paper?.title || source.paperId} · {source.section || source.heading || "原文片段"} · {verifiedPage ? `PDF 物理第 ${source.page} 页` : "PDF 物理页未核验"}
            </button>;
          })}
        </div>}
        {figures.length > 0 && <div className="journal-club-report-figures">
          <p>本节图片来源</p>
          {figures.map(candidate => {
            const selected = selections.find((item: Row) => item.candidateId === candidate.id);
            return <div key={candidate.id}><button onClick={() => host.openAttachment({ paperId: candidate.paperId, attachmentKey: candidate.attachmentKey }, candidate.page ? { page: candidate.page } : undefined)}>
              {candidate.paperTitle} · {candidateNumberLabel(candidate)} · {candidatePageLabel(candidate)}
            </button>{selected?.usageNote && <p>展示用途：{selected.usageNote}</p>}</div>;
          })}
        </div>}
      </section>;
    })}
    {preview && <Dialog title="预览组会 PPTX" onClose={() => { if (!exportingNow.current) setPreview(undefined); }}>
      <p>{preview.payload.title} · 共 {preview.pages.length} 页，来自同一已审核页计划。原图等比嵌入，标题、正文和图注可编辑；公式保留 LaTeX 文本。</p>
      <div aria-label="组会 PPTX 正文预览" style={{ maxHeight: "48vh", overflow: "auto" }}>
        {preview.pages.map((page, index) => <JournalClubSlideView key={page.id} page={page} images={preview.payload.images || {}} index={index} total={preview.pages.length} run={run} />)}
      </div>
      <details><summary>来源与导出说明</summary><p style={{ whiteSpace: "pre-wrap" }}>{preview.payload.metadata.description}</p>{preview.payload.metadata.sources?.map((source, index) => <p key={index}>{source.title || source.reference} · {source.page ? `PDF 物理第 ${source.page} 页` : "PDF 物理页未核验"}</p>)}</details>
      <div className="toolbar"><button disabled={exporting} onClick={() => setPreview(undefined)}>取消</button><button disabled={disabled || exporting} onClick={() => void exportConfirmed()}>{exporting ? "正在导出…" : "确认导出 PPTX"}</button></div>
    </Dialog>}
  </section>;
}
