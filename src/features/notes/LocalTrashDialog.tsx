import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { errorText, type Row } from "../../shared/api";
import { Dialog } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import { completeTrashIds, operationPreview, purgeIsPartial, trashKindLabel, validatePurgeOperation, validatePurgePreview,
  type TrashPurgeOperation, type TrashPurgePreview } from "./local-trash-purge";
import "./local-trash-dialog.css";

export type { TrashPurgeOperation, TrashPurgePreview } from "./local-trash-purge";

type Props = {
  records: Row[];
  workspaceId: string;
  disabled: boolean;
  call(op: string, args: Row): Promise<Row>;
  onRestore(record: Row): Promise<void>;
  onPurged(result: TrashPurgeOperation): Promise<void> | void;
  onClose(): void;
  sourceLabel?(record: Row): string;
  title?: string;
  initialKind?: string;
  withPurge(preview: TrashPurgePreview, action: () => Promise<TrashPurgeOperation>): Promise<TrashPurgeOperation>;
};

const rememberedKey = (workspaceId: string) => `rwb.local-trash.purge.${encodeURIComponent(workspaceId)}`;
function remember(workspaceId: string, operationId: string) {
  try { if (operationId) localStorage.setItem(rememberedKey(workspaceId), operationId); else localStorage.removeItem(rememberedKey(workspaceId)); }
  catch { /* The ledger remains in Core when browser storage is unavailable. */ }
}
function remembered(workspaceId: string): string {
  try { return localStorage.getItem(rememberedKey(workspaceId)) || ""; } catch { return ""; }
}
const fileName = (file: Row) => file.relativePath || file.path || "受管理文件";
const fileLabels: Record<string, string> = { removed: "已清理", deleted: "已清理", missing: "文件已不存在", retained: "已保留", shared: "由其他记录共享，已保留", pending: "尚未清理" };
const fileStatus = (file: Row) => fileLabels[String(file.status)] || file.message || "已核对";
const retainedLabels: Record<string, string> = { backup: "历史备份", zotero: "Zotero 来源", "provider-conversation": "供应商会话", external: "外部文件" };

export default function LocalTrashDialog(props: Props) {
  const { workspaceId, records, sourceLabel } = props;
  const [kind, setKind] = useState(props.initialKind || ""), [search, setSearch] = useState("");
  const [selected, setSelected] = useState<string[]>([]), [removed, setRemoved] = useState<string[]>([]);
  const [preview, setPreview] = useState<TrashPurgePreview>(), [previewAll, setPreviewAll] = useState(false);
  const [confirmed, setConfirmed] = useState(false), [result, setResult] = useState<TrashPurgeOperation>();
  const [pendingOperation, setPendingOperation] = useState(""), [busy, setBusy] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const latest = useRef(props); latest.current = props;
  const epoch = useRef(0), pending = useRef(false), mounted = useRef(true);
  const available = records.filter(record => typeof record?.id === "string" && (!record.workspaceId || record.workspaceId === workspaceId) && !removed.includes(record.id));
  const visible = available.filter(record => (!kind || record.kind === kind) && String(record.title || "").toLocaleLowerCase().includes(search.trim().toLocaleLowerCase()));
  const locked = busy || props.disabled;
  const current = (owner: string, ticket: number) => mounted.current && latest.current.workspaceId === owner && epoch.current === ticket;

  useEffect(() => { mounted.current = true; return () => { mounted.current = false; epoch.current++; }; }, []);
  useEffect(() => {
    epoch.current++; pending.current = false; setBusy(false); setSelected([]); setRemoved([]); setPreview(undefined); setConfirmed(false); setResult(undefined); setError("");
    setKind(latest.current.initialKind || ""); setSearch("");
    const id = remembered(workspaceId); setPendingOperation(id);
    if (id) void recover(id);
  }, [workspaceId]);

  async function notify(value: TrashPurgeOperation, owner: string, ticket: number) {
    if (!current(owner, ticket)) return;
    setResult(value); setPreview(undefined); setConfirmed(false); setSelected([]);
    setRemoved(previous => [...new Set([...previous, ...value.trashIds])]);
    const incomplete = purgeIsPartial(value);
    setPendingOperation(incomplete ? value.operationId : ""); remember(owner, incomplete ? value.operationId : "");
    try { await latest.current.onPurged(value); }
    catch (failure) { if (current(owner, ticket)) setError("执行结果已保存；界面刷新失败：" + errorText(failure)); }
  }

  async function prepare(ids: string[], all = false) {
    if (pending.current || latest.current.disabled || !workspaceId || pendingOperation) return;
    const owner = workspaceId, ticket = ++epoch.current;
    pending.current = true; setBusy(true); setError(""); setConfirmed(false); setResult(undefined);
    try {
      const frozenIds = all ? completeTrashIds(await latest.current.call("local.trash.list", { workspaceId: owner }), owner) : [...new Set(ids)].sort();
      if (!current(owner, ticket)) return;
      if (!frozenIds.length) { setError(all ? "回收站已经为空。" : "请先选择需要永久删除的记录。"); return; }
      const found = await latest.current.call("local.trash.purge.preview", { workspaceId: owner, trashIds: frozenIds });
      if (!current(owner, ticket)) return;
      setPreview(validatePurgePreview(found, owner, frozenIds)); setPreviewAll(all);
    } catch (failure) { if (current(owner, ticket)) setError(errorText(failure)); }
    finally { if (current(owner, ticket)) { pending.current = false; setBusy(false); } }
  }

  async function purge() {
    if (!preview || !confirmed || pending.current || latest.current.disabled || preview.workspaceId !== workspaceId) return;
    const frozen = structuredClone(preview), owner = workspaceId, ticket = ++epoch.current, operationId = crypto.randomUUID();
    pending.current = true; setBusy(true); setError("");
    let submitted = false;
    try {
      await latest.current.withPurge(frozen, async () => {
        if (!current(owner, ticket)) throw Error("工作区已变化，本次永久删除未提交。");
        submitted = true; remember(owner, operationId); setPendingOperation(operationId);
        const found = await latest.current.call("local.trash.purge", { workspaceId: owner, trashIds: frozen.trashIds, fingerprint: frozen.fingerprint, operationId, confirmed: true });
        const value = validatePurgeOperation(found, owner, operationId, frozen);
        await notify(value, owner, ticket);
        return value;
      });
    } catch (failure) { if (current(owner, ticket)) {
      setError((submitted ? "本次操作结果尚未核对，请使用下方入口核对原操作。" : "本次永久删除未提交。") + errorText(failure));
    } }
    finally { if (current(owner, ticket)) { pending.current = false; setBusy(false); } }
  }

  async function recover(operationId = pendingOperation) {
    if (!operationId || pending.current || !workspaceId) return;
    const owner = workspaceId, ticket = ++epoch.current;
    pending.current = true; setBusy(true); setError("");
    try {
      const found = await latest.current.call("local.trash.purge.get", { workspaceId: owner, operationId });
      if (!current(owner, ticket)) return;
      if (found?.found === false) {
        if (found.workspaceId !== owner || found.operationId !== operationId) throw Error("操作核对的工作区或标识不一致。");
        setPendingOperation(""); remember(owner, ""); setPreview(undefined); setConfirmed(false);
        setError("本次尚未创建永久删除操作，可重新选择并预览。");
        return;
      }
      const value = validatePurgeOperation(found, owner, operationId);
      await latest.current.withPurge(operationPreview(value), async () => { await notify(value, owner, ticket); return value; });
    } catch (failure) { if (current(owner, ticket)) setError("本次执行结果尚未核对：" + errorText(failure)); }
    finally { if (current(owner, ticket)) { pending.current = false; setBusy(false); } }
  }

  async function retry() {
    if (!result || !purgeIsPartial(result) || pending.current || latest.current.disabled) return;
    const frozen = structuredClone(result), owner = workspaceId, ticket = ++epoch.current;
    pending.current = true; setBusy(true); setError("");
    try {
      await latest.current.withPurge(operationPreview(frozen), async () => {
        if (!current(owner, ticket)) throw Error("工作区已变化，尚未重试文件清理。");
        const found = await latest.current.call("local.trash.purge.retry", { workspaceId: owner, operationId: frozen.operationId });
        const value = validatePurgeOperation(found, owner, frozen.operationId, operationPreview(frozen));
        await notify(value, owner, ticket);
        return value;
      });
    } catch (failure) { if (current(owner, ticket)) setError("尚未完成本次文件清理：" + errorText(failure)); }
    finally { if (current(owner, ticket)) { pending.current = false; setBusy(false); } }
  }

  async function restore(record: Row) {
    if (pending.current || latest.current.disabled || pendingOperation) return;
    const owner = workspaceId, ticket = ++epoch.current, frozen = structuredClone(record);
    pending.current = true; setBusy(true); setError("");
    try { await latest.current.onRestore(frozen); if (current(owner, ticket)) { setRemoved(previous => [...previous, frozen.id]); setSelected(previous => previous.filter(id => id !== frozen.id)); } }
    catch (failure) { if (current(owner, ticket)) setError(errorText(failure)); }
    finally { if (current(owner, ticket)) { pending.current = false; setBusy(false); } }
  }

  return <Dialog title={props.title || "本地回收站"} onClose={() => { if (!busy) props.onClose(); }}>
    <div className="local-trash-dialog">
      {busy && <p role="status">正在核对或保存回收记录…</p>}
      {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
      {pendingOperation && !result && <section aria-label="待核对的永久删除操作"><p>本次执行结果尚未核对。请核对原操作后继续处理回收记录。</p><p>操作编号：<span className="local-trash-operation-id">{pendingOperation}</span></p><button disabled={locked} onClick={() => void recover()}>核对本次执行结果</button></section>}
      {result && <section aria-label="永久删除结果" className="local-trash-result">
        <h3>{purgeIsPartial(result) ? "记录已永久删除，部分文件尚未清理" : "永久删除已完成"}</h3>
        <p>已永久删除 {result.objects.length} 条本地回收记录及预览列出的关联数据。</p>
        {purgeIsPartial(result) && <><p>还有 {result.pendingFiles} 个受管理文件待清理。重试沿用本次操作的原范围，数据库记录不会再次删除。</p><button disabled={locked} onClick={() => void retry()}>重试未清理文件</button></>}
        <p>操作编号：<span className="local-trash-operation-id">{result.operationId}</span></p>
        {!!result.files.length && <details><summary>查看 {result.files.length} 个文件的清理结果</summary><ul className="local-trash-file-list">{result.files.map((file, index) => <li key={index}><strong>{fileName(file)}</strong><span>{fileStatus(file)}{file.message ? ` · ${file.message}` : ""}</span></li>)}</ul></details>}
        {!!result.retainedExternal.length && <details><summary>查看保留的外部资料与备份</summary><Retained items={result.retainedExternal} /></details>}
        {!!result.warnings.length && <ul>{result.warnings.map((warning, index) => <li key={index}>{warning}</li>)}</ul>}
        {!purgeIsPartial(result) && <button disabled={locked} onClick={() => { setResult(undefined); setError(""); }}>继续查看回收站</button>}
      </section>}
      {preview && !pendingOperation && <section aria-label="永久删除预览" className="local-trash-preview">
        <h3>{previewAll ? "清空整个回收站的预览" : "永久删除所选记录的预览"}</h3>
        {previewAll && <p>范围为此工作区完整回收站的 {preview.objects.length} 项，包含当前筛选未显示的记录。</p>}
        <ul className="local-trash-impact"><li>永久删除 {preview.counts.objects} 条本地记录</li><li>清理 {preview.counts.relations} 条关联记录</li><li>清理 {preview.counts.versions} 个资料版本</li><li>核对 {preview.counts.managedFiles} 个受管理文件</li></ul>
        <ul aria-label="本次永久删除的固定选择" className="local-trash-object-list">{preview.objects.map(object => <li key={object.trashId}><strong>{object.title || "本地记录"}</strong><span>{trashKindLabel(object.kind)}</span></li>)}</ul>
        <p>未选中的独立研究笔记保留。Zotero 条目、原始 PDF、外部资料与历史备份保留；本次删除仅处理预览列出的本地数据。</p>
        {!!preview.managedFiles.length && <details><summary>查看受管理文件</summary><ul className="local-trash-file-list">{preview.managedFiles.map((file, index) => <li key={index}><strong>{fileName(file)}</strong><span>{file.reason || "按已确认范围核对清理"}</span></li>)}</ul></details>}
        {!!preview.retainedExternal.length && <details><summary>查看保留的外部资料与备份</summary><Retained items={preview.retainedExternal} /></details>}
        {!!preview.warnings.length && <ul>{preview.warnings.map((warning, index) => <li key={index}>{warning}</li>)}</ul>}
        <label className="local-trash-confirm"><input type="checkbox" checked={confirmed} disabled={locked} onChange={event => setConfirmed(event.target.checked)} />我已核对以上固定选择，确认永久删除，无法从回收站恢复</label>
        <div className="local-trash-actions"><button disabled={locked} onClick={() => { setPreview(undefined); setConfirmed(false); }}>返回选择</button><button className="btn-danger" disabled={locked || !confirmed} onClick={() => void purge()}>确认永久删除 {preview.objects.length} 项</button></div>
      </section>}
      {!preview && !result && !pendingOperation && <>
        <div className="local-trash-filters"><label>对象类型<select aria-label="回收站对象类型" value={kind} disabled={locked} onChange={event => setKind(event.target.value)}><option value="">全部</option><option value="note">笔记</option><option value="project">科研项目</option><option value="session">阅读会话</option></select></label><label>搜索记录<input aria-label="搜索回收站记录" value={search} disabled={locked} onChange={event => setSearch(event.target.value)} placeholder="搜索标题" /></label></div>
        <div className="local-trash-selection-bar"><span role="status">已选 {selected.length} 项 · 显示 {visible.length} / {available.length} 项</span><div className="local-trash-actions"><button disabled={locked || !visible.length} onClick={() => setSelected(previous => [...new Set([...previous, ...visible.map(record => record.id)])])}>选择当前显示的 {visible.length} 项</button><button disabled={locked || !selected.length} onClick={() => setSelected([])}>取消选择</button></div></div>
        {visible.length ? <ul className="local-trash-records">{visible.map(record => <li key={record.id}><label className="local-trash-record-select"><input type="checkbox" aria-label={`选择 ${record.title || "本地记录"}`} checked={selected.includes(record.id)} disabled={locked} onChange={event => setSelected(previous => event.target.checked ? [...new Set([...previous, record.id])] : previous.filter(id => id !== record.id))} /><span><strong>{record.title || "本地记录"}</strong><small>{trashKindLabel(record.kind)}{record.deletedAt ? ` · ${new Date(record.deletedAt).toLocaleString("zh-CN", { timeZone: "Asia/Shanghai", hour12: false })}` : ""}{record.noteRetained ? " · 研究笔记已保留" : ""}</small>{sourceLabel && <small>来源：{sourceLabel(record)}</small>}</span></label><div className="local-trash-actions"><button disabled={locked} aria-label={`恢复 ${record.title || "本地记录"}`} onClick={() => void restore(record)}>恢复</button><ActionMenu label={`回收记录操作 ${record.title || "本地记录"}`} iconOnly disabled={locked} actions={[{ id: "purge", label: `预览永久删除 ${record.title || "本地记录"}`, icon: "trash", run: () => void prepare([record.id]) }]} /></div></li>)}</ul> : <p>{available.length ? "当前筛选没有回收记录。" : "回收站为空。"}</p>}
        <div className="local-trash-actions local-trash-footer"><button disabled={locked || !selected.length} onClick={() => void prepare(selected)}>预览永久删除所选 {selected.length} 项</button><ActionMenu label="回收站操作" disabled={locked} actions={[{ id: "clear", label: "预览清空整个回收站", icon: "trash", disabled: !available.length, run: () => void prepare([], true) }]} /></div>
      </>}
    </div>
  </Dialog>;
}

function Retained({ items }: { items: Row[] }) {
  return <ul className="local-trash-file-list">{items.map((item, index) => <li key={index}><strong>{item.path || retainedLabels[String(item.kind)] || "外部资料"}</strong><span>{item.reason || "保留"}</span></li>)}</ul>;
}
