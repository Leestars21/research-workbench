import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { call, paperId, paperTitle, type Row } from "../../shared/api";
import { Button, IconButton, StatusIndicator } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import LibraryColumnSettings from "./LibraryColumnSettings";
import { libraryCell, libraryCitationSource, libraryColumns, libraryColumnWidth, libraryPageSize, visibleLibraryColumns, type LibraryColumnId, type LibrarySortField, type LibraryTablePreferences } from "./table-model";
import "./table.css";

type Props = {
  papers: Row[]; total: number; offset: number; selectedId?: string; checkedIds: string[];
  preferences: LibraryTablePreferences; loading: boolean; saving: boolean; scopeName: string;
  coverageWarning?: string;
  onSelect: (paper: Row) => void; onOpen: (paper: Row) => void; onToggle: (id: string) => void;
  onPage: (offset: number) => void; onPreferences: (preferences: LibraryTablePreferences) => Promise<void>;
  onSummary: () => void; onRefresh: () => void;
};
export default function LibraryTable(props: Props) {
  const [columnDraft, setColumnDraft] = useState<LibraryTablePreferences>();
  const [journals, setJournals] = useState<Record<string, Row>>({});
  const [dragging, setDragging] = useState(false);
  const [availableWidth, setAvailableWidth] = useState(0);
  const scroll = useRef<HTMLDivElement>(null);
  const cancelResize = useRef<(() => void) | undefined>(undefined);
  const generation = useRef(0);
  const columns = visibleLibraryColumns(props.preferences);
  const savedWidth = (id: LibraryColumnId) => props.preferences.widths[id] || libraryColumns.find(column => column.id === id)!.width;
  const minimumWidth = columns.reduce((sum, column) => sum + savedWidth(column.id), 38);
  const fillTitle = columns.some(column => column.id === "title") && savedWidth("title") === libraryColumns.find(column => column.id === "title")!.width;
  const coreWidth = columns.filter(column => ["authors", "year"].includes(column.id)).reduce((sum, column) => sum + savedWidth(column.id), 38);
  const titleWidth = fillTitle && availableWidth > 0
    ? availableWidth >= minimumWidth ? savedWidth("title") + availableWidth - minimumWidth : Math.max(180, Math.min(savedWidth("title"), availableWidth - coreWidth))
    : savedWidth("title");
  const tableWidth = minimumWidth + (fillTitle ? titleWidth - savedWidth("title") : 0);
  const shownWidth = (id: LibraryColumnId) => id === "title" ? titleWidth : savedWidth(id);
  const journalKey = (paper: Row) => `${paper.venue || ""}|${paper.issn || ""}`;
  const showJournals = columns.some(column => column.id === "impactFactor");
  const preferencesLocked = props.saving || Boolean(columnDraft) || dragging;
  useEffect(() => () => cancelResize.current?.(), []);
  useEffect(() => {
    const element = scroll.current;
    if (!element) return;
    const measure = () => { if (!dragging) setAvailableWidth(element.clientWidth); };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    observer?.observe(element);
    window.addEventListener("resize", measure);
    return () => { observer?.disconnect(); window.removeEventListener("resize", measure); };
  }, [dragging]);
  useEffect(() => {
    const request = ++generation.current;
    if (!showJournals) return;
    const unique = new Map(props.papers.filter(paper => paper.venue).map(paper => [journalKey(paper), paper]));
    void Promise.all([...unique].map(async ([key, paper]) => {
      try { return [key, await call("journal.info", { name: paper.venue, issns: paper.issn ? [paper.issn] : [] })] as const; }
      catch { return [key, {}] as const; }
    })).then(records => { if (request === generation.current) setJournals(Object.fromEntries(records)); });
    return () => { generation.current++; };
  }, [props.papers, showJournals]);
  function sort(field: LibrarySortField) {
    void props.onPreferences({ ...props.preferences, sortField: field, sortDirection: props.preferences.sortField === field && props.preferences.sortDirection === "asc" ? "desc" : "asc" }).catch(() => undefined);
  }
  function resize(id: (typeof libraryColumns)[number]["id"], event: ReactPointerEvent<HTMLSpanElement>) {
    if (event.button !== 0 || preferencesLocked) return;
    event.preventDefault(); event.stopPropagation();
    const handle = event.currentTarget, start = event.clientX;
    handle.setPointerCapture(event.pointerId);
    const cell = handle.parentElement as HTMLTableCellElement;
    const table = cell.closest("table")!, col = table.querySelectorAll("col")[cell.cellIndex];
    const width = cell.getBoundingClientRect().width || shownWidth(id);
    const startingTableWidth = table.getBoundingClientRect().width;
    const cellStyle = cell.style.width, colStyle = col?.style.width || "", tableStyle = table.style.width;
    let next = width;
    let ended = false, moved = false;
    const restore = () => { cell.style.width = cellStyle; if (col) col.style.width = colStyle; table.style.width = tableStyle; };
    const cleanup = () => {
      handle.removeEventListener("pointermove", move); handle.removeEventListener("pointerup", finish); handle.removeEventListener("pointercancel", cancel); handle.removeEventListener("lostpointercapture", cancel);
      window.removeEventListener("blur", cancel); window.removeEventListener("keydown", escape);
      if (handle.hasPointerCapture(event.pointerId)) handle.releasePointerCapture(event.pointerId);
      if (cancelResize.current === cancel) cancelResize.current = undefined;
      setDragging(false);
    };
    const move = (moveEvent: PointerEvent) => { if (ended || moveEvent.pointerId !== event.pointerId) return; moved ||= moveEvent.clientX !== start; next = libraryColumnWidth(id, width + moveEvent.clientX - start); cell.style.width = `${next}px`; if (col) col.style.width = `${next}px`; table.style.width = `${startingTableWidth + next - width}px`; };
    const cancel = () => { if (ended) return; ended = true; restore(); cleanup(); };
    const finish = (upEvent: PointerEvent) => { if (ended || upEvent.pointerId !== event.pointerId) return; ended = true; if (!moved) restore(); cleanup(); if (moved) void props.onPreferences({ ...props.preferences, widths: { ...props.preferences.widths, [id]: next } }).catch(restore); };
    const escape = (keyEvent: KeyboardEvent) => { if (keyEvent.key === "Escape") { keyEvent.preventDefault(); cancel(); } };
    cancelResize.current = cancel;
    setDragging(true);
    handle.addEventListener("pointermove", move); handle.addEventListener("pointerup", finish); handle.addEventListener("pointercancel", cancel); handle.addEventListener("lostpointercapture", cancel);
    window.addEventListener("blur", cancel); window.addEventListener("keydown", escape);
  }
  return <section className="library-table-workspace" aria-label="文献列表">
    <div className="library-table-heading"><div><h2>文献列表</h2><span>{props.scopeName} · {props.total} 篇</span></div><HelpTip label="文献列表">单击选择文献，双击标题或使用“查看文献”打开详情。添加与修改时间来自 Zotero；未取得的指标显示为“—”。</HelpTip></div>
    <div className="library-table-toolbar">
      <Button small disabled={!props.papers.some(paper => paperId(paper) === props.selectedId)} onClick={() => { const selected = props.papers.find(paper => paperId(paper) === props.selectedId); if (selected) props.onOpen(selected); }}>查看文献</Button>
      <Button small disabled={!props.checkedIds.length} onClick={props.onSummary}>AI 总结{props.checkedIds.length ? ` (${props.checkedIds.length})` : ""}</Button>
      <Button small disabled={props.saving || dragging} onClick={() => setColumnDraft(columnDraft ? undefined : props.preferences)} aria-expanded={Boolean(columnDraft)}>设置列</Button>
      <select aria-label="文献排序字段" value={props.preferences.sortField} disabled={preferencesLocked || props.loading} onChange={event => void props.onPreferences({ ...props.preferences, sortField: event.target.value as LibrarySortField }).catch(() => undefined)}>
        {libraryColumns.filter(column => column.sortable).map(column => <option key={column.id} value={column.id}>{column.label}</option>)}
      </select>
      <Button small aria-label={`文献排序方向：${props.preferences.sortDirection === "asc" ? "升序" : "降序"}`} disabled={preferencesLocked || props.loading} onClick={() => void props.onPreferences({ ...props.preferences, sortDirection: props.preferences.sortDirection === "asc" ? "desc" : "asc" }).catch(() => undefined)}>{props.preferences.sortDirection === "asc" ? "升序 ↑" : "降序 ↓"}</Button>
      <IconButton label="刷新文献列表" icon="refresh" disabled={props.loading} onClick={props.onRefresh} />
      <span>{props.checkedIds.length ? `${props.checkedIds.length} 篇已选` : ""}</span>
    </div>
    {props.coverageWarning && <p className="library-table-warning" role="status">{props.coverageWarning}</p>}
    {columnDraft && <div className="library-table-columns-panel"><LibraryColumnSettings preferences={columnDraft} onChange={setColumnDraft} disabled={props.saving} /><div className="toolbar"><Button small disabled={props.saving} onClick={() => void props.onPreferences(columnDraft).then(() => setColumnDraft(undefined)).catch(() => undefined)}>保存列设置</Button><Button small disabled={props.saving} onClick={() => setColumnDraft(undefined)}>取消</Button></div></div>}
    {props.loading && <StatusIndicator status="loading" label="正在读取文献…" />}
    <div ref={scroll} className="library-table-scroll" tabIndex={0} aria-label="可水平滚动的文献表格">
      <table className="library-table" style={{ width: tableWidth }}>
        <colgroup><col style={{ width: 38 }} />{columns.map(column => <col key={column.id} data-column={column.id} style={{ width: shownWidth(column.id) }} />)}</colgroup>
        <thead><tr><th scope="col"><span className="sr-only">选择</span></th>{columns.map(column => <th key={column.id} data-column={column.id} scope="col" style={{ width: shownWidth(column.id) }} aria-sort={props.preferences.sortField === column.id ? props.preferences.sortDirection === "asc" ? "ascending" : "descending" : undefined}>
          {column.sortable ? <button type="button" disabled={preferencesLocked || props.loading} onClick={() => sort(column.id as LibrarySortField)}>{column.label}<span aria-hidden="true">{props.preferences.sortField === column.id ? props.preferences.sortDirection === "asc" ? " ↑" : " ↓" : ""}</span></button> : <span>{column.label}</span>}
          <span className="library-column-resizer" role="separator" aria-label={`调整${column.label}列宽`} aria-orientation="vertical" aria-disabled={preferencesLocked || undefined} aria-valuenow={shownWidth(column.id)} aria-valuemin={column.id === "title" ? 180 : 72} aria-valuemax={Math.max(1000, shownWidth(column.id))} tabIndex={0} onPointerDown={event => resize(column.id, event)} onKeyDown={event => { if (!["ArrowLeft", "ArrowRight"].includes(event.key)) return; event.preventDefault(); if (!preferencesLocked) { const width = event.currentTarget.parentElement?.getBoundingClientRect().width || shownWidth(column.id); void props.onPreferences({ ...props.preferences, widths: { ...props.preferences.widths, [column.id]: libraryColumnWidth(column.id, width + (event.key === "ArrowRight" ? 16 : -16)) } }).catch(() => undefined); } }} />
        </th>)}</tr></thead>
        <tbody>{props.papers.map(paper => <tr key={paperId(paper)} aria-selected={props.selectedId === paperId(paper)} data-selected={props.selectedId === paperId(paper)} data-checked={props.checkedIds.includes(paperId(paper))} className={props.selectedId === paperId(paper) ? "selected" : ""} onClick={() => props.onSelect(paper)} onDoubleClick={() => props.onOpen(paper)}>
          <td><input type="checkbox" aria-label={`选择 ${paperTitle(paper)}`} checked={props.checkedIds.includes(paperId(paper))} onClick={event => event.stopPropagation()} onDoubleClick={event => event.stopPropagation()} onChange={() => props.onToggle(paperId(paper))} /></td>
          {columns.map(column => {
            const metric = journals[journalKey(paper)]?.impactFactor;
            const value = column.id === "impactFactor" && typeof metric?.value === "number" ? String(metric.value) : libraryCell(paper, column.id);
            const detail = column.id === "impactFactor" && metric ? `${value} · ${metric.year || "年份未记录"} · ${metric.sourceLabel || "来源未记录"}${metric.sourceUrl ? ` · ${metric.sourceUrl}` : ""}` : column.id === "citationCount" && value !== "—" ? `${value} · ${libraryCitationSource(paper)} · ${paper.citationUpdatedAt || "查询时间未记录"}` : value;
            return <td key={column.id} data-column={column.id} title={detail}>{column.id === "title" ? <button className="library-table-title" type="button" onClick={event => { event.stopPropagation(); props.onSelect(paper); }} onDoubleClick={event => { event.stopPropagation(); props.onOpen(paper); }} onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); props.onOpen(paper); } }}>{value}</button> : value}</td>;
          })}
        </tr>)}</tbody>
      </table>
      {!props.papers.length && !props.loading && <p className="library-table-empty">当前范围没有文献。选择其他分类或修改搜索条件。</p>}
    </div>
    <div className="library-table-pagination"><IconButton label="上一页文献" icon="arrowLeft" disabled={!props.offset || props.loading} onClick={() => props.onPage(Math.max(0, props.offset - libraryPageSize))} /><span>{props.papers.length ? `${props.offset + 1}–${props.offset + props.papers.length}` : "0"} / {props.total}</span><IconButton label="下一页文献" icon="arrowRight" disabled={props.loading || props.offset + props.papers.length >= props.total} onClick={() => props.onPage(props.offset + libraryPageSize)} /></div>
  </section>;
}
