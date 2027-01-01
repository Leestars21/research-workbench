import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { errorText, getWorkspaceIdentity } from "../../shared/api";
import { Button, EmptyState, ErrorState, IconButton, SearchBox, Select } from "../../shared/ui";
import { libraryCell } from "./table-model";
import { localAuthors, localLibrary, type Filters, type Group, type Library } from "./local-library-service";
import ExportView, { exportFormats, type ExportFormat } from "./csl/ExportView";
import { GroupEditor, RecordEditor, groupPaths } from "./LocalLibraryEditors";
import ZoteroFileImport from "./ZoteroFileImport";
import type { Row } from "../../shared/api";
import "./table.css";
import "./local-library.css";

function subscribe(change: () => void) {
  window.addEventListener("rwb-feedback-workspace-changed", change);
  return () => window.removeEventListener("rwb-feedback-workspace-changed", change);
}

type PanelProps = { workspaceId: string; onOpenPaper: (id: string) => void; onPdf: (paper: Row) => void };
export default function LocalLibraryPanel({ workspaceId, onOpenPaper, onPdf }: PanelProps) {
  const current = useSyncExternalStore(subscribe, getWorkspaceIdentity);
  if (!workspaceId || current !== workspaceId) return <p role="status">正在切换工作区…</p>;
  return <WorkspaceLibrary key={workspaceId} workspaceId={workspaceId} onOpenPaper={onOpenPaper} onPdf={onPdf} />;
}

// Hide a previous result during the render that changes its inputs, including A → B → A.
function useRead<T>(load: () => Promise<T>, delay = 0): { value?: T; error?: string } {
  const [result, set] = useState<{ load: typeof load; value?: T; error?: string }>();
  useEffect(() => {
    let live = true;
    const timer = window.setTimeout(() => {
      load().then(value => { if (live) set({ load, value }); },
        reason => { if (live) set({ load, error: errorText(reason) }); });
    }, delay);
    return () => { live = false; clearTimeout(timer); };
  }, [load, delay]);
  return result?.load === load ? result : {};
}

type Pane = { kind: "groups" } | { kind: "record"; id: string } | { kind: "preview"; ids: string[] };
const initial: Filters = { query: "", tagId: "", groupId: "", includeDescendants: false, offset: 0 };

function WorkspaceLibrary({ workspaceId, onOpenPaper, onPdf }: PanelProps) {
  const [importing, setImporting] = useState(false);
  const library = useMemo(() => localLibrary(workspaceId), [workspaceId]);
  const [filters, setFilters] = useState(initial);
  const [version, setVersion] = useState(0);
  const [pane, setPane] = useState<Pane>();
  const [selected, setSelected] = useState<string[]>([]);
  const [format, setFormat] = useState<ExportFormat>("ris");
  const [locked, setLocked] = useState(false);
  const [notice, setNotice] = useState("");
  const groups = useRead(useCallback(() => library.groups(), [library, version]));
  const tags = useRead(useCallback(() => library.tags(), [library, version]));
  const page = useRead(useCallback(() => library.list(filters), [library, filters, version]), filters.query ? 160 : 0);
  const paths = useMemo(() => groupPaths(groups.value ?? []), [groups.value]);
  const rows = page.value?.items ?? [];
  const { tagId, groupId, includeDescendants, offset, query } = filters;

  function search(change: Partial<Filters>) {
    setFilters({ ...filters, offset: 0, ...change });
    setPane(undefined);
    setSelected([]);
    setNotice("");
  }
  function refresh(message = "", keepRecord = false) {
    setLocked(false);
    setNotice(message);
    setSelected([]);
    if (!keepRecord) setPane(undefined);
    setVersion(n => n + 1);
  }
  function select(ids: string[]) {
    setSelected(ids);
    if (pane?.kind === "preview") setPane(undefined);
  }
  function open(next: Pane) {
    setNotice("");
    setPane(next);
  }
  function lock(value: boolean) {
    if (value) setNotice("");
    setLocked(value);
  }
  const total = page.value?.total ?? 0;
  const end = offset + rows.length;
  if (importing) return <ZoteroFileImport workspaceId={workspaceId} onFinish={(message, changed) => {
    setImporting(false);
    if (changed) { setFilters(initial); refresh(message); }
  }} />;
  return <section className="local-library library-table-workspace" aria-label="本地文献库">
    <div className="ll-line ll-filters">
      <h2>本地文献库</h2>
      <Button small disabled={locked} onClick={() => { setPane(undefined); setImporting(true); }}>导入文献文件</Button>
      <SearchBox label="搜索本地文献" placeholder="标题、作者、DOI、摘要或标签" maxLength={256} value={query}
        disabled={locked} onChange={e => search({ query: e.target.value })} onClear={!locked ? () => search({ query: "" }) : undefined} />
      <Select label="标签筛选" value={tagId} disabled={locked || (!tags.value && !tagId)} onChange={e => search({ tagId: e.target.value })}>
        <option value="">全部标签</option>
        {tagId && !tags.value?.some(t => t.id === tagId) && <option value={tagId}>当前标签</option>}
        {tags.value?.map(t => <option key={t.id} value={t.id}>{t.name}</option>)}
      </Select>
      <Select label="分组筛选" value={groupId} disabled={locked || (!groups.value && !groupId)} onChange={e => search({ groupId: e.target.value, includeDescendants: false })}>
        <option value="">全部分组</option>
        {groupId && !groups.value?.some(g => g.id === groupId) && <option value={groupId}>当前分组</option>}
        {groups.value?.map(g => <option key={g.id} value={g.id}>{paths.get(g.id)}</option>)}
      </Select>
      {groupId && <label><input type="checkbox" checked={includeDescendants} disabled={locked}
        onChange={e => search({ includeDescendants: e.target.checked })} /> 包含子组</label>}
      <Button small disabled={locked || !groups.value} onClick={() => open({ kind: "groups" })}>管理分组</Button>
      <IconButton icon="refresh" label="刷新本地库" disabled={locked} onClick={() => refresh()} />
    </div>
    {(tags.error || groups.error) && <div role="alert">{tags.error && "标签目录不可用。"}{groups.error && "分组目录不可用。"}请刷新本地库重试。</div>}
    {notice && <div role="status">{notice}</div>}
    <div className="ll-content">
      <div className="ll-results">
        <div className="library-table-scroll" aria-busy={!page.value && !page.error}>
          {page.error ? <ErrorState message={page.error} onRetry={locked ? undefined : () => search({ offset })} /> : !page.value ? <p role="status">正在查询…</p>
            : !rows.length ? <EmptyState title={query || tagId || groupId || offset ? "没有匹配的文献" : "本地库暂无文献"}
              action={(query || tagId || groupId || offset) && <Button disabled={locked} onClick={() => search(initial)}>重置筛选</Button>} />
            : <table aria-label="本地文献列表" className="library-table">
              <thead><tr><th><input aria-label="全选当前页" type="checkbox" disabled={locked} checked={selected.length === rows.length}
                onChange={e => select(e.target.checked ? rows.map(r => r.id) : [])} /></th><th>标题</th><th>作者</th><th>年份</th></tr></thead>
              <tbody>{rows.map(row => {
                const active = pane?.kind === "record" && pane.id === row.id;
                const authors = localAuthors(row.authors);
                return <tr key={row.id} className={active ? "selected" : ""}>
                  <td><input type="checkbox" aria-label={"选择 " + row.title + " · " + row.id} checked={selected.includes(row.id)} disabled={locked}
                    onChange={e => select(e.target.checked ? [...selected, row.id] : selected.filter(id => id !== row.id))} /></td>
                  <td><button type="button" className="library-table-title" title={row.title + " · " + row.id} disabled={locked}
                    aria-pressed={active} onClick={() => open({ kind: "record", id: row.id })}>{row.title}</button></td>
                  <td title={authors}>{authors || "—"}</td><td>{libraryCell(row, "year")}</td>
                </tr>;
              })}</tbody>
            </table>}
        </div>
        <div className="ll-line ll-bottom">
          <span>{selected.length ? "已选 " + selected.length + " 篇" : "勾选后预览"}</span>
          <Select label="导出格式" disabled={locked} value={format} onChange={e => setFormat(e.target.value as ExportFormat)}>
            {Object.entries(exportFormats).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </Select>
          <Button small disabled={locked || !selected.length} onClick={() => open({ kind: "preview", ids: [...selected] })}>
            {pane?.kind === "preview" ? "刷新预览" : "导出预览"}
          </Button>
          <div className="ll-line ll-page">
            {page.value && <span>{rows.length ? (offset + 1) + "–" + end + " / " : "共 "}{total} 篇</span>}
            <Button small disabled={locked || !offset || !page.value} onClick={() => search({ offset: Math.max(0, offset - page.value!.limit) })}>上一页</Button>
            <Button small disabled={locked || !rows.length || end >= total || end > 1000000} onClick={() => search({ offset: end })}>下一页</Button>
          </div>
        </div>
      </div>
      {pane && <aside className="ll-pane" aria-label="本地文献操作">
        <div className="ll-line"><h3>{pane.kind === "groups" ? "管理分组" : pane.kind === "preview" ? "导出预览" : "整理文献"}</h3>
          {pane.kind === "record" && <Button small disabled={locked} onClick={() => onOpenPaper(pane.id)}>查看详情与附件</Button>}
          <IconButton icon="close" label="关闭操作栏" disabled={locked} onClick={() => setPane(undefined)} /></div>
        {pane.kind === "preview" && <ExportView workspaceId={workspaceId} library={library} ids={pane.ids} format={format} rows={rows} />}
        {pane.kind === "groups" && groups.value && <GroupEditor library={library} groups={groups.value} paths={paths} lock={lock} refresh={refresh} />}
        {pane.kind === "record" && <RecordView key={JSON.stringify([pane.id, version])} library={library} id={pane.id} onPdf={onPdf} locked={locked}
          groups={groups.value} paths={paths} lock={lock} refresh={refresh} />}
      </aside>}
    </div>
  </section>;
}

function RecordView(props: { onPdf: PanelProps["onPdf"]; locked: boolean; library: Library; id: string; groups?: Group[]; paths: Map<string, string>;
  lock: (value: boolean) => void; refresh: (message?: string, keepRecord?: boolean) => void }) {
  const { library, id } = props;
  const detail = useRead(useCallback(() => library.get(id), [library, id]));
  if (detail.error) return <ErrorState message={detail.error} onRetry={() => props.refresh("", true)} />;
  return detail.value ? <>
    <Button small disabled={props.locked} onClick={() => props.onPdf(detail.value!.metadata)}>为此文献添加 PDF</Button>
    <RecordEditor {...props} record={detail.value} />
  </> : <p role="status">正在读取文献…</p>;
}
