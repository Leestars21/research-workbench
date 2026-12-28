import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { call, entries, errorText, type Row } from "../../shared/api";
import { Button } from "../../shared/ui";
import { Field } from "../settings/parts";
import { impactFactorText, journalDate, journalIsStale } from "./journal-info";
import JournalCandidates from "./JournalCandidates";

export default function JournalSettings({ onLink }: { onLink(href: string): void }) {
  const [items, setItems] = useState<Row[]>([]);
  const [draft, setDraft] = useState<Row>();
  const [busy, setBusy] = useState(false);
  const [selection, setSelection] = useState<{ record:Row; candidates:Row[] }>();
  const [message, setMessage, messageOrigin] = useFeedbackState();
  const [problem, setProblem] = useState("");
  const [query, setQuery] = useState("");
  const [factor, setFactor] = useState("");
  const [year, setYear] = useState("");
  const [source, setSource] = useState("");
  const [notApplicable, setNotApplicable] = useState(false);
  const [changed, setChanged] = useState(false);
  const savedDraft = useRef<Row | undefined>(undefined);
  const stopped = useRef(false);
  const alive = useRef(true);
  function edit(record: Row) {
    savedDraft.current = record; setChanged(false);
    setDraft(record); setFactor(record.impactFactor?.value === undefined ? "" : String(record.impactFactor.value));
    setYear(record.impactFactor?.year ? String(record.impactFactor.year) : "");
    setSource(record.impactFactor?.sourceUrl || ""); setNotApplicable(record.impactFactorStatus === "not-applicable");
    setProblem(""); setMessage("");
  }
  async function load() { const found = entries(await call("journal.list")); if (alive.current) setItems(found); return found; }
  useEffect(() => { alive.current = true; void load().catch(failure => setProblem(errorText(failure))); return () => { alive.current = false; stopped.current = true; }; }, []);
  async function save() {
    if (!draft) return;
    setBusy(true); setProblem("");
    try {
      const changedMetric = notApplicable !== (draft.impactFactorStatus === "not-applicable") ||
        factor.trim() !== (draft.impactFactor?.value === undefined ? "" : String(draft.impactFactor.value)) ||
        year.trim() !== (draft.impactFactor?.year ? String(draft.impactFactor.year) : "") ||
        source.trim() !== (draft.impactFactor?.sourceUrl || "");
      const { impactFactor: previousImpact, ...fields } = draft;
      const result = await call("journal.save", { ...fields, expectedUpdatedAt: draft.updatedAt || "", notApplicable,
        ...(changedMetric ? { impactFactor: notApplicable || !factor.trim() ? null : { value: Number(factor), year: Number(year), sourceUrl: source, sourceLabel: "用户填写", yearKind: "metric-year" } } : {}) });
      if (alive.current) { edit(result.record); setMessage("期刊信息已保存，文献详情与新调研任务共用该记录。"); await load(); }
    } catch (failure) { if (alive.current) setProblem(errorText(failure)); }
    finally { if (alive.current) setBusy(false); }
  }
  async function update(records: Row[]) {
    if (changed) { setMessage("请先保存期刊信息，或撤销未保存修改，再更新在线来源。"); return; }
    stopped.current = false; setBusy(true); setProblem(""); let updated = 0, failed = 0;
    try {
      for (let index = 0; index < records.length && !stopped.current; index++) {
        setMessage(`正在更新 ${index + 1}/${records.length}：${records[index].name}`);
        const result = await call("journal.update", records[index]);
        if (result.status === "needs-selection") { setSelection({record:result.record,candidates:result.candidates}); }
        if (result.status === "updated") { updated++; setSelection(current => current?.record.id === result.record?.id ? undefined : current); } else failed++;
        if (!alive.current) break;
        if (draft?.id === result.record?.id) edit(result.record);
        if (result.status === "failed") setProblem(result.message || "在线核对未完成，请保留当前值后重试。");
        await load();
        // Keep the unresolved journal reachable before continuing a batch.
        if (result.status === "needs-selection") { stopped.current = true; break; }
      }
      if (alive.current) setMessage(`${stopped.current ? "已停止后续更新" : "期刊更新完成"}：更新 ${updated}，未完成 ${failed}。未取得新值的记录保留原值与日期。`);
    } catch (failure) { if (alive.current) setProblem(errorText(failure)); }
    finally { if (alive.current) setBusy(false); }
  }
  const filtered = items.filter(record => `${record.name} ${(record.issns || []).join(" ")}`.toLowerCase().includes(query.toLowerCase()));
  return <section aria-label="期刊信息设置">
    <h3>期刊信息</h3>
    <p>文献详情与调研筛选共用当前工作区的期刊记录。自动更新核对科研通公开期刊页；指标按来源标注年份保存，用户填写的值默认保留。</p>
    <div className="toolbar">
      <input aria-label="搜索期刊名称或 ISSN" placeholder="期刊名称或 ISSN" value={query} onChange={event => setQuery(event.target.value)} />
      <Button small disabled={busy || changed} onClick={() => edit({ name: "", issns: [], impactFactor: null, updatedAt: null })}>添加期刊</Button>
      <Button small disabled={busy || changed} onClick={() => void update(items.filter(record => journalIsStale(record)).slice(0, 20))}>更新过期记录（每次最多 20 本）</Button>
      {busy && <Button small onClick={() => { stopped.current = true; }}>停止后续更新</Button>}
    </div>
    <Field label="期刊记录">
      <select aria-label="选择期刊记录" value={draft?.id || ""} disabled={busy || changed} onChange={event => { const found = items.find(record => record.id === event.target.value); if (found) edit(found); }}>
        <option value="">选择期刊查看或编辑</option>
        {filtered.map(record => <option key={record.id} value={record.id}>{record.name} · JIF {impactFactorText(record)}</option>)}
      </select>
    </Field>
    {draft && <>
      <Field label="期刊名称"><input aria-label="期刊名称" value={draft.name || ""} disabled={busy || Boolean(draft.id)} onChange={event => { setChanged(true); setDraft({ ...draft, name: event.target.value }); }} /></Field>
      <Field label="ISSN / eISSN"><input aria-label="期刊 ISSN" value={(draft.issns || []).join(", ")} disabled={busy} onChange={event => { setChanged(true); setDraft({ ...draft, issns: event.target.value.split(/[,，;；\s]+/).filter(Boolean) }); }} /></Field>
      <Field label="期刊官方网站"><input aria-label="期刊官方网站" type="url" value={draft.officialUrl || ""} disabled={busy} onChange={event => { setChanged(true); setDraft({ ...draft, officialUrl: event.target.value }); }} /></Field>
      <Field label="科研通期刊页或搜索入口"><input aria-label="科研通期刊链接" type="url" value={draft.ablesciUrl || ""} disabled={busy} onChange={event => { setChanged(true); setDraft({ ...draft, ablesciUrl: event.target.value }); }} /></Field>
      <Field label="影响因子（JIF）" hint="未知请留空。不把 CiteScore 等指标填为 JIF。">
        <input aria-label="期刊影响因子" type="number" min="0" max="1000" step="any" value={factor} disabled={busy || notApplicable} onChange={event => { setChanged(true); setFactor(event.target.value); }} />
      </Field>
      <Field label="指标年份"><input aria-label="影响因子年份" type="number" min="1900" max="2100" value={year} disabled={busy || notApplicable} onChange={event => { setChanged(true); setYear(event.target.value); }} /></Field>
      <Field label="指标来源网址"><input aria-label="影响因子来源" type="url" value={source} disabled={busy || notApplicable} onChange={event => { setChanged(true); setSource(event.target.value); }} /></Field>
      <label><input type="checkbox" checked={notApplicable} disabled={busy} onChange={event => { setChanged(true); setNotApplicable(event.target.checked); }} />该期刊 / 出版物不适用 JIF</label>
      <p>记录更新于 {journalDate(draft.updatedAt)}，最近核对 {journalDate(draft.checkedAt)}。{draft.impactFactor?.userEntered ? "当前值由用户填写。" : ""}</p>
      <div className="toolbar">
        <Button disabled={busy || !draft.name?.trim()} onClick={() => void save()}>保存期刊信息</Button>
        <Button disabled={busy || changed || !draft.id} onClick={() => void update([draft])}>更新当前期刊</Button>
        {changed && <Button small variant="ghost" disabled={busy} onClick={() => { if (savedDraft.current) edit(savedDraft.current); }}>撤销未保存修改</Button>}
        {draft.officialUrl && <Button small variant="ghost" onClick={() => onLink(draft.officialUrl)}>打开官网</Button>}
        {draft.ablesciUrl && <Button small variant="ghost" onClick={() => onLink(draft.ablesciUrl)}>打开科研通</Button>}
      </div>
      {changed && <p role="status">有未保存修改。保存后可更新在线来源；当前输入已保留。</p>}
    </>}
    {!items.length && !draft && <p>文献缓存中尚无期刊记录。可以添加期刊，或先刷新文献库。</p>}
    {message && <ActionFeedback message={message} origin={messageOrigin} />}
    {selection && <><p>{selection.record.name}：需要选择对应期刊。</p><JournalCandidates candidates={selection.candidates} busy={busy} onSelect={url => { void update([{...selection.record,selectedUrl:url}]); }} /></>}
    {problem && <p className="error" role="alert">{problem}</p>}
  </section>;
}
