import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { Button, Dialog } from "../../shared/ui";
import { ActionMenu, ToggleRow } from "../../shared/ui/WorkbenchControls";

const kinds: Record<string, string> = { openalex: "OpenAlex 学术检索", crossref: "Crossref 元数据与 DOI", "json-web": "网页 JSON 接口" };
const channels: Record<string, string> = { web: "网页", scholarly: "学术", metadata: "元数据", doi: "DOI", oa: "开放获取线索", local: "本地资料" };

export default function SearchServicesPanel({ workspaceId }: { workspaceId: string }) {
  const [services, setServices] = useState<Row[]>([]), [editor, setEditor] = useState<Row>(), [key, setKey] = useState("");
  const [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState(), [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [checks, setChecks] = useState<Record<string, Row>>({});
  const sequence = useRef(0), mounted = useRef(false), busyRef = useRef(false);
  const active = (ticket: number) => mounted.current && sequence.current === ticket && getWorkspaceIdentity() === workspaceId;
  async function load(ticket = sequence.current) {
    const value = await callInWorkspace(workspaceId, "research.search.services.list");
    if (active(ticket)) setServices(entries(value));
  }
  useEffect(() => {
    mounted.current = true; const ticket = ++sequence.current; setServices([]); setEditor(undefined); setKey(""); setChecks({}); setError(""); setNotice("");
    void load(ticket).catch(problem => { if (active(ticket)) setError(errorText(problem)); });
    return () => { mounted.current = false; sequence.current++; };
  }, [workspaceId]);
  async function action(name: string, task: (ticket: number) => Promise<void>) {
    if (busyRef.current || getWorkspaceIdentity() !== workspaceId) return;
    busyRef.current = true; const ticket = ++sequence.current; setBusy(name); setError(""); setNotice("");
    try { await task(ticket); } catch (problem) { if (active(ticket)) setError(errorText(problem)); }
    finally { if (active(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  const record = (service: Row) => ({ id: service.id, name: service.name, kind: service.kind, url: service.url, enabled: service.enabled !== false });
  async function save() {
    if (!editor) return;
    const selected = record(editor), secret = key;
    await action("save", async ticket => {
      const saved = await callInWorkspace(workspaceId, "research.search.services.save", { service: selected });
      if (!active(ticket)) return;
      if (saved.service?.id !== selected.id || saved.localSaved !== true) throw Error("搜索服务保存回执不匹配。");
      if (secret) await callInWorkspace(workspaceId, "research.search.services.secret.set", { id: selected.id, key: secret });
      if (!active(ticket)) return;
      setKey(""); setEditor(undefined); await load(ticket); if (active(ticket)) setNotice("搜索服务已保存。");
    });
  }
  async function check(service: Row) {
    await action(service.id, async ticket => {
      const result = await callInWorkspace(workspaceId, "research.search.services.check", { id: service.id });
      if (active(ticket)) setChecks(current => ({ ...current, [service.id]: result }));
    });
  }
  return <section className="search-services-panel" aria-label="搜索服务">
    <div className="toolbar"><p>为研究任务提供学术、网页和元数据检索。检索回执保留实际来源、请求数量与失败原因。</p><Button icon="plus" disabled={!!busy} onClick={() => { setKey(""); setEditor({ id: "", name: "", kind: "json-web", url: "", enabled: true }); }}>添加服务</Button></div>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    <div className="search-service-list">{services.map(service => <article key={service.id} className="search-service-row">
      <div><h3>{service.name || service.id}</h3><p>{(service.channels || []).map((value: string) => channels[value] || value).join(" · ")}</p><p className="muted">{service.hasKey ? "已保存密钥" : "未保存密钥"} · 费用未核验</p></div>
      <ToggleRow label={`启用 ${service.name || service.id}`} className="search-service-toggle" checked={service.enabled !== false} disabled={!!busy} onChange={() => void action("toggle", async ticket => { await callInWorkspace(workspaceId, "research.search.services.save", { service: { ...record(service), enabled: service.enabled === false } }); await load(ticket); })} />
      <Button disabled={!!busy || !service.enabled} onClick={() => void check(service)}>{busy === service.id ? "正在检测…" : "检测"}</Button>
      <ActionMenu label={`${service.name || service.id}更多操作`} iconOnly disabled={!!busy} actions={[
        { id: "edit", label: "编辑配置", icon: "settings", run: () => { setKey(""); setEditor(record(service)); } },
        { id: "clear", label: "清除密钥", icon: "trash", disabled: !service.hasKey, run: () => void action("clear", async ticket => { await callInWorkspace(workspaceId, "research.search.services.secret.clear", { id: service.id }); await load(ticket); if (active(ticket)) setNotice("密钥已清除。"); }) },
      ]} />
      {checks[service.id] && <div className="search-service-check" role="status"><span>{checks[service.id].connected ? "可检索" : "连接未通过"}</span><span>实际请求 {checks[service.id].result?.usage?.actualRequests ?? 0} 次</span>{(checks[service.id].result?.failures || []).map((failure: Row, index: number) => <p key={index}>{failure.message || failure.error?.message || "来源未完成"}</p>)}<p>此次检测未取得全文。</p></div>}
    </article>)}</div>
    <p className="muted">可检索、可取得全文与付费权限分别记录。费用未知时保留未知；服务不会自动导入文献或改写研究笔记。</p>
    {editor && <Dialog title={editor.id && services.some(service => service.id === editor.id) ? "编辑搜索服务" : "添加搜索服务"} onClose={() => { if (!busy) { setEditor(undefined); setKey(""); } }}><div className="search-service-editor">
      <label>名称<input value={editor.name} disabled={!!busy} onChange={event => setEditor({ ...editor, name: event.target.value })} /></label>
      <label>接口地址<input value={editor.url} disabled={!!busy} placeholder="https://…" onChange={event => setEditor({ ...editor, url: event.target.value })} /></label>
      <label>密钥<input type="password" autoComplete="new-password" value={key} disabled={!!busy} placeholder="留空保留现有密钥" onChange={event => setKey(event.target.value)} /></label>
      <ToggleRow label="启用" checked={editor.enabled !== false} disabled={!!busy} onChange={event => setEditor({ ...editor, enabled: event.target.checked })} />
      <details><summary>高级配置</summary><label>服务标识<input value={editor.id} disabled={!!busy || services.some(service => service.id === editor.id)} onChange={event => setEditor({ ...editor, id: event.target.value })} /></label><label>适配器<select value={editor.kind} disabled={!!busy} onChange={event => setEditor({ ...editor, kind: event.target.value })}>{Object.entries(kinds).map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></label></details>
      {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}<div className="toolbar"><Button variant="primary" disabled={!!busy || !editor.id.trim() || !editor.name.trim() || !editor.url.trim()} onClick={() => void save()}>保存</Button><Button disabled={!!busy} onClick={() => { setEditor(undefined); setKey(""); }}>取消</Button></div>
    </div></Dialog>}
  </section>;
}
