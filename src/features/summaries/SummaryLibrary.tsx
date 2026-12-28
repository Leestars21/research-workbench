import { useEffect, useRef, useState } from "react";
import { call, errorText, type Row } from "../../shared/api";
import { Button, EmptyState, Progress } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import HelpTip from "../../shared/ui/HelpTip";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { batchProgress, type BatchState } from "./summary-batch.ts";
import { formatTime, itemStatusLabels, levelInfo } from "./summary-format.ts";

const statusLabels: Record<string, string> = { none: "尚无总结", existing: "已有总结", running: "正在生成", failed: "生成失败", incomplete: "输出不完整", interrupted: "已中断", cancelled: "已取消" };

export default function SummaryLibrary({ host, templates, state, onOpen, onPrepare, onContinue, onCancel }: {
  host: WorkbenchHost;
  templates: Row[];
  state: BatchState;
  onOpen: (paperId: string, summaryId?: string) => void;
  onPrepare: (papers: Row[], templateId: string) => void;
  onContinue: (paper: Row) => void;
  onCancel: () => void;
}) {
  const [data, setData] = useState<Row | null>(null);
  const [problem, setProblem] = useState("");
  const [loading, setLoading] = useState(false);
  const [query, setQuery] = useState("");
  const [collection, setCollection] = useState("");
  const [includeSub, setIncludeSub] = useState(true);
  const [status, setStatus] = useState("");
  const [templateId, setTemplateId] = useState("");
  const [sort, setSort] = useState("title");
  const [direction, setDirection] = useState("asc");
  const [offset, setOffset] = useState(0);
  const [refresh, setRefresh] = useState(0);
  const [selected, setSelected] = useState<Record<string, Row>>({});
  const [syncing, setSyncing] = useState(false);
  const [syncError, setSyncError] = useState("");
  const guard = useRef(latestOnly());
  const syncGuard = useRef(latestOnly());
  const syncRequest = useRef("");
  const progress = batchProgress(state);
  const busy = ["checking", "running", "cancelling"].includes(state.phase);
  const limit = 100;
  const signature = JSON.stringify([query, collection, includeSub, status, templateId, sort, direction, offset]);
  useEffect(() => {
    const ticket = guard.current.next();
    setLoading(true);
    const timer = setTimeout(() => {
      void call("summaries.library", { query, collectionKey: collection, includeSubcollections: includeSub, status, templateId, sort, direction, offset, limit })
        .then(found => { if (guard.current.isCurrent(ticket)) { setData(found); setProblem(""); } })
        .catch(error => { if (guard.current.isCurrent(ticket)) setProblem(errorText(error)); })
        .finally(() => { if (guard.current.isCurrent(ticket)) setLoading(false); });
    }, query ? 180 : 0);
    return () => { clearTimeout(timer); guard.current.cancel(); };
  }, [signature, refresh, state.phase, progress.finished]);
  // Refresh persisted per-step activity while a run owns the workspace.
  useEffect(() => {
    if (!busy) return;
    const timer = setInterval(() => setRefresh(value => value + 1), 3000);
    return () => clearInterval(timer);
  }, [busy]);
  useEffect(() => () => {
    syncGuard.current.cancel();
    if (syncRequest.current) void call("request.cancel", { requestId: syncRequest.current }).catch(() => undefined);
  }, []);
  const items: Row[] = data?.items || [];
  const stats: Row = data?.statistics || {};
  const coverage: Row = data?.coverage || {};
  const templateOptions = [...new Map<string, Row>([...(data?.historyTemplates || []), ...templates].map((template: Row) => [String(template.id), template] as const)).values()];
  const historicalTemplate = Boolean(templateId) && !templates.some(template => template.id === templateId);
  const selectedItems = Object.values(selected);
  async function synchronizeLibrary() {
    if (syncing || busy) return;
    const ticket = syncGuard.current.next();
    const requestId = `summary-library-sync-${crypto.randomUUID()}`;
    syncRequest.current = requestId;
    setSyncing(true);
    setSyncError("");
    try {
      const result = await call("zotero.sync", { requestId, manual: true, force: true, reconcile: true });
      if (!syncGuard.current.isCurrent(ticket)) return;
      if (!["synced", "version-unavailable"].includes(result.status) || result.complete === false || result.truncated === true)
        throw new Error(result.error || (result.status === "superseded" ? "另一项文献同步正在处理，请稍后刷新状态。" : "未完成文献库同步，原缓存已保留。"));
      setRefresh(value => value + 1);
      host.notice("文献库缓存已同步；未调用模型或写入 Zotero。");
    } catch (error) {
      if (syncGuard.current.isCurrent(ticket)) { setSyncError(errorText(error)); setRefresh(value => value + 1); }
    } finally {
      if (syncRequest.current === requestId) syncRequest.current = "";
      if (syncGuard.current.isCurrent(ticket)) setSyncing(false);
    }
  }
  const change = (setter: (value: string) => void, value: string) => { setter(value); setOffset(0); };
  const toggle = (paper: Row, checked: boolean) => setSelected(current => {
    const next = { ...current };
    if (checked) next[paper.paperId] = paper; else delete next[paper.paperId];
    return next;
  });
  const sortBy = (field: string) => {
    if (sort === field) setDirection(current => current === "asc" ? "desc" : "asc");
    else { setSort(field); setDirection("asc"); }
    setOffset(0);
  };
  const column = (field: string, label: string) => <th aria-sort={sort === field ? direction === "asc" ? "ascending" : "descending" : "none"}><button onClick={() => sortBy(field)}>{label}{sort === field ? direction === "asc" ? " ↑" : " ↓" : ""}</button></th>;
  return <section className="summary-library" aria-label="全库总结管理">
    <div className="summary-library-heading">
      <span>当前工作区 <HelpTip label="总结清单">查看当前工作区已同步的全部文献，包括尚无总结的文献。统计来自本地记录，扫描不会调用模型；文献库刷新后可更新此清单。</HelpTip></span>
      <div className="toolbar"><Button small icon="refresh" disabled={syncing || busy} onClick={() => void synchronizeLibrary()}>{syncing ? "正在同步文献库…" : "同步全库并刷新"}</Button><ActionMenu label="总结管理更多操作" iconOnly actions={[{ id: "refresh", label: "刷新本地状态", icon: "refresh", disabled: loading || syncing, run: () => setRefresh(value => value + 1) }]} /></div>
    </div>
    {data && <p className="summary-callout" data-tone={coverage.partial ? "warn" : "muted"} role="status">
      {coverage.completeSnapshot ? `当前统计依据 ${formatTime(coverage.lastSyncedAt)} 的文献库缓存。` : "仅统计当前已同步文献，尚未确认全库覆盖。"}
      {coverage.partial ? "尚未同步的文献或插件笔记不会计入；点击“同步全库并刷新”核对。" : "本地 PDF 也计入当前工作区；扫描状态不调用模型。"}
      {coverage.error ? `上次同步问题：${String(coverage.error)}` : ""}
      {coverage.paused ? "自动同步已暂停，此处手动同步不会改变暂停设置。" : ""}
    </p>}
    {syncError && <p className="summary-callout" data-tone="danger" role="alert">同步未完成：{syncError} 原缓存保留，可再次同步。</p>}
    <dl className="summary-statistics" aria-label="总结统计">
      {[["total", "文献总数"], ["withSummary", "已有总结"], ["withoutSummary", "尚无总结"], ["running", "正在生成"], ["failed", "生成失败"]].map(([key, label]) => <div key={key}><dt>{label}</dt><dd>{data ? stats[key] ?? "—" : "—"}</dd></div>)}
    </dl>
    <div className="summary-library-filters">
      <input aria-label="搜索总结文献" placeholder="搜索标题、作者或 DOI" value={query} onChange={event => change(setQuery, event.target.value)} />
      <select aria-label="按文献分类筛选总结" value={collection} onChange={event => change(setCollection, event.target.value)}>
        <option value="">全部分类</option>{(data?.collections || []).map((entry: Row) => <option key={entry.key} value={entry.key}>{entry.name || entry.key}</option>)}
      </select>
      {collection && <label className="summary-check"><input type="checkbox" checked={includeSub} onChange={event => { setIncludeSub(event.target.checked); setOffset(0); }} />包含子分类</label>}
      <select aria-label="按总结状态筛选" value={status} onChange={event => change(setStatus, event.target.value)}><option value="">全部状态</option>{Object.entries(statusLabels).map(([key,label]) => <option key={key} value={key}>{label}</option>)}</select>
      <select aria-label="按总结模板筛选" value={templateId} onChange={event => { change(setTemplateId, event.target.value); setSelected({}); }}><option value="">全部模板</option>{templateOptions.map(template => <option key={template.id} value={template.id}>{template.name || template.id}{templates.some(current => current.id === template.id) ? "" : "（仅历史）"}</option>)}</select>
    </div>
    {historicalTemplate && <p className="summary-callout" data-tone="muted">所选模板已删除，历史内容仍可查看。需要生成或重试时，先切换到当前可用模板。</p>}
    <div className="toolbar summary-library-actions">
      <Button variant="primary" disabled={busy || syncing || historicalTemplate || !selectedItems.length} onClick={() => onPrepare(selectedItems, templateId)}>检查并准备所选 {selectedItems.length || ""} 篇</Button>
      <Button small disabled={busy || !items.length} onClick={() => setSelected(current => ({ ...current, ...Object.fromEntries(items.filter(paper => !paper.hasSummary).map(paper => [paper.paperId,paper])) }))}>选择本页未总结文献</Button>
      {selectedItems.length > 0 && <Button small variant="ghost" onClick={() => setSelected({})}>清除选择</Button>}
      <HelpTip label="批量生成">先检查附件、来源覆盖与模型路线，再在生成页确认开始。已有总结默认跳过；重新生成保留历史版本和人工修改。</HelpTip>
    </div>
    {(busy || progress.planned > 0) && <div className="summary-library-progress" role="status">
      <Progress label="当前总结任务" value={progress.percent} />
      <span>已完成 {progress.done}/{progress.planned} · 等待 {progress.waiting} · 失败 {progress.failed} · 取消 {progress.cancelled}</span>
      {state.current && <span>{state.items.find(item => item.key === state.current?.key)?.title} · {state.current.stepTitle}</span>}
      {busy && <Button small icon="stop" disabled={state.phase === "cancelling"} onClick={onCancel}>取消当前任务</Button>}
    </div>}
    {problem && <p className="summary-callout" data-tone="danger" role="alert">{problem}</p>}
    {loading && <p role="status" className="muted">正在读取总结状态…</p>}
    {!loading && data && !items.length ? <EmptyState icon="sparkles" title="没有符合条件的文献" description="调整搜索、分类或状态筛选。尚未同步文献时，请先刷新文献库。" /> : <div className="table-scroll summary-library-table">
      <table><thead><tr><th aria-label="选择文献"><input aria-label="选择本页全部文献" type="checkbox" disabled={!items.length || loading} checked={items.length > 0 && items.every(paper => Boolean(selected[paper.paperId]))} onChange={event => {
        const checked = event.target.checked;
        setSelected(current => { const next = { ...current }; for (const paper of items) { if (checked) next[paper.paperId]=paper; else delete next[paper.paperId]; } return next; });
      }} /></th>{column("title","文献标题")}<th>作者</th>{column("year","年份")}{column("status","总结状态")}<th>模板</th>{column("generatedAt","最近生成")}<th>来源等级</th><th>操作</th></tr></thead>
      <tbody>{items.map(paper => {
        const live = state.items.find(item => item.paperId === paper.paperId
          && (!templateId || (item.templateId || state.template?.id) === templateId)
          && ["ready","queued","running"].includes(item.status));
        const label = busy && live ? itemStatusLabels[live.status] : statusLabels[paper.status] || paper.status;
        return <tr key={paper.paperId} data-status={paper.status}><td><input type="checkbox" aria-label={`选择 ${paper.title}`} checked={Boolean(selected[paper.paperId])} onChange={event => toggle(paper,event.target.checked)} /></td>
          <td><button className="summary-title" title={paper.title} onClick={() => host.openPaper(paper.paperId)}>{paper.title}</button></td>
          <td title={(paper.authors || []).join("、")}><span className="summary-authors">{(paper.authors || []).slice(0,2).join("、") || "—"}{(paper.authors || []).length > 2 ? " 等" : ""}</span></td><td>{paper.year || "—"}</td><td>{label}{paper.runId && paper.totalSteps ? <small>{paper.completedSteps}/{paper.totalSteps} 步</small> : null}</td><td title={paper.templateName}>{paper.templateName || "—"}</td><td>{formatTime(paper.generatedAt) || "—"}</td><td>{paper.sourceLevel ? levelInfo(paper.sourceLevel).label : paper.pluginNoteKey ? "插件来源未记录" : "—"}</td>
          <td><div className="summary-row-actions">{(paper.hasSummary || paper.runId) && <Button small onClick={() => onOpen(paper.paperId,paper.summaryId)}>{paper.hasSummary ? "查看总结" : "查看记录"}</Button>}{paper.runId && ["failed","cancelled","interrupted"].includes(paper.runStatus) && <Button small title={templates.some(template => template.id === paper.runTemplateId) ? undefined : "原模板已删除，历史步骤仍保留；请选择现有模板重新生成。"} disabled={busy || syncing || !templates.some(template => template.id === paper.runTemplateId)} onClick={() => onContinue(paper)}>继续 / 重试</Button>}{!paper.hasSummary && !paper.runId && <Button small disabled={busy || syncing || historicalTemplate} onClick={() => onPrepare([paper],templateId)}>准备生成</Button>}</div></td>
        </tr>;
      })}</tbody></table>
    </div>}
    <div className="summary-library-pagination"><span>共 {data?.total ?? "—"} 篇{data?.total ? ` · ${offset+1}–${Math.min(offset+limit,data.total)}` : ""}</span><Button small disabled={loading || offset === 0} onClick={() => setOffset(value => Math.max(0,value-limit))}>上一页</Button><Button small disabled={loading || !data || offset+limit >= data.total} onClick={() => setOffset(value => value+limit)}>下一页</Button></div>
  </section>;
}
