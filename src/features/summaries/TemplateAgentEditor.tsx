import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { Button } from "../../shared/ui";
import AgentObjectReview from "../agents/AgentObjectReview";
import { createObjectAgentTask } from "../agents/agent-object-model";
import { readableTemplate, templateHistoryRecords, templateProposalDiff, templateVersionGuard } from "./template-agent-edit";

type RestoreProposal = { explanation: string; template: Row; original: Row; validation: Row; historyId: string };

export default function TemplateAgentEditor({ host, template, disabled, onSaved, onSavingChange }: { host: WorkbenchHost; template: Row; disabled: boolean; onSaved: (id: string) => Promise<void>; onSavingChange: (saving: boolean) => void }) {
  const workspaceId = getWorkspaceIdentity() || "";
  const identity = JSON.stringify([workspaceId, template.id, template.version, template.fingerprint]);
  const latest = useRef(identity); latest.current = identity;
  const locked = useRef(disabled); locked.current = disabled;
  const alive = useRef(true), sequence = useRef(0), historySequence = useRef(0), busyRef = useRef(false);
  const [proposal, setProposal] = useState<RestoreProposal>(), [history, setHistory] = useState<Row[]>([]), [historyId, setHistoryId] = useState("");
  const [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState(), [confirmed, setConfirmed] = useState(false);
  const active = () => alive.current && latest.current === identity && getWorkspaceIdentity() === workspaceId;
  const current = (ticket: number) => active() && sequence.current === ticket;
  async function readHistory() {
    if (!workspaceId) return;
    const ticket = ++historySequence.current;
    const detail = await callInWorkspace(workspaceId, "summaries.templates.get", { id: template.id });
    if (!active() || historySequence.current !== ticket) return;
    if ((detail.template || detail).id !== template.id) throw Error("模板历史与当前对象不匹配。");
    setHistory(templateHistoryRecords(detail.history, template.id));
    if (detail.historyError) setError(detail.historyError);
  }
  useEffect(() => {
    alive.current = true;
    const changed = (event: Event) => {
      const detail = (event as CustomEvent).detail;
      if (detail?.workspaceId === workspaceId && detail.module === "templates" && detail.objectId === template.id)
        void readHistory().catch(problem => { if (active()) setError(errorText(problem)); });
    };
    void readHistory().catch(problem => { if (active()) setError(errorText(problem)); });
    window.addEventListener("rwb-agent-object-saved", changed);
    return () => { alive.current = false; sequence.current++; historySequence.current++; window.removeEventListener("rwb-agent-object-saved", changed); };
  }, [identity]);
  async function openAgent(intent: "discuss" | "update") {
    if (busyRef.current || locked.current) return;
    if (!workspaceId) { setError("尚未确认当前工作区。"); return; }
    const ticket = ++sequence.current; busyRef.current = true; setBusy("open"); setError("");
    try { await host.openAgentTask(createObjectAgentTask({ workspaceId, origin: { module: "templates", objectId: template.id }, object: template, kind: "template", intent })); }
    catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function previewHistory() {
    const entry = history.find(item => item.id === historyId);
    if (!entry || busyRef.current || locked.current) return;
    const ticket = ++sequence.current; busyRef.current = true; setBusy("preview"); setError("");
    try {
      const candidate = structuredClone(entry.template);
      const validation = await callInWorkspace(workspaceId, "summaries.templates.validate", { template: candidate });
      if (!current(ticket) || locked.current) return;
      if (candidate.id !== template.id || !validation.template || typeof validation.template !== "object" || Array.isArray(validation.template) || (validation.template.id !== undefined && validation.template.id !== template.id)) throw Error("历史模板校验返回了不同对象。");
      // Core returns validated configuration fields; the saved history owns its identity.
      setProposal({ original: structuredClone(template), template: { ...validation.template, id: template.id }, explanation: `恢复到原版本 v${entry.template.version || 1}。当前版本会先保留到历史记录。`, validation, historyId: entry.id });
      setConfirmed(false);
    } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function saveRestore() {
    if (!proposal || !confirmed || locked.current || busyRef.current || !proposal.validation.ok) return;
    const ticket = ++sequence.current; busyRef.current = true; setBusy("save"); setError(""); onSavingChange(true);
    let released = false;
    const release = () => { if (!released) { released = true; onSavingChange(false); } };
    try {
      const saved = await callInWorkspace(workspaceId, "summaries.templates.save", { template: proposal.template, ...templateVersionGuard(proposal.original), confirmed: true, id: template.id, restoreHistoryId: proposal.historyId });
      if (!current(ticket)) return;
      if (saved.id !== template.id) throw Error("恢复回执与当前模板不匹配，原记录仍可核对。");
      setProposal(undefined); setConfirmed(false); release();
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
      if (current(ticket) && !locked.current) await onSaved(saved.id);
      if (current(ticket)) host.notice("模板已恢复，恢复前的完整版本已保留。");
    } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { release(); if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  const diff = proposal ? templateProposalDiff(proposal.original, proposal.template) : undefined;
  return <section className="summary-step" aria-label="模板 Agent 与历史">
    <div className="toolbar"><Button disabled={disabled || Boolean(busy)} onClick={() => void openAgent("discuss")}>与 Agent 讨论</Button><Button disabled={disabled || Boolean(busy)} onClick={() => void openAgent("update")}>使用 Agent 修改</Button></div>
    {disabled && <p role="status">先保存或放弃当前手工修改，再使用 Agent。</p>}
    <AgentObjectReview host={host} origin={{ module: "templates", objectId: template.id }} object={template} kind="template" disabled={disabled || Boolean(busy)} onSavingChange={onSavingChange} onSaved={record => onSaved(record.id)} />
    {history.length > 0 && <details><summary>模板版本历史 · {history.length}</summary><div className="toolbar"><label>历史版本<select aria-label="模板历史版本" value={historyId} disabled={disabled || Boolean(busy)} onChange={event => { setHistoryId(event.target.value); setProposal(undefined); setConfirmed(false); }}><option value="">选择要恢复的版本</option>{history.map(entry => <option key={entry.id} value={entry.id}>v{entry.template?.version || 1} · {entry.savedAt ? new Date(entry.savedAt).toLocaleString("zh-CN") : "历史版本"}</option>)}</select></label><Button disabled={disabled || Boolean(busy) || !historyId} onClick={() => void previewHistory()}>预览恢复差异</Button></div></details>}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {proposal && diff && <div aria-label="模板恢复审核">
      <p>{proposal.explanation}</p><p>新增 {diff.added} 行，移除 {diff.removed} 行。{diff.unaligned ? "长文本按完整删除和新增展示。" : ""}</p>
      <details><summary>修改前的完整内容</summary><pre>{readableTemplate(proposal.original)}</pre></details>
      <details><summary>修改后的完整内容</summary><pre>{readableTemplate(proposal.template)}</pre></details>
      <details open><summary>逐行修改差异</summary><pre className="agent-object-diff">{diff.lines.map((line, index) => <span key={index} className={`diff-${line.kind}`}>{line.kind === "added" ? "+ " : line.kind === "removed" ? "− " : "  "}{line.text}{"\n"}</span>)}</pre></details>
      {(proposal.validation.errors || []).length > 0 && <ul role="alert">{proposal.validation.errors.map((issue: Row, index: number) => <li key={index}>{issue.message}</li>)}</ul>}
      {(proposal.validation.warnings || []).length > 0 && <ul>{proposal.validation.warnings.map((issue: Row, index: number) => <li key={index}>{issue.message}</li>)}</ul>}
      <label><input type="checkbox" checked={confirmed} disabled={disabled || Boolean(busy) || !proposal.validation.ok} onChange={event => setConfirmed(event.target.checked)} />我已核对修改前后内容，确认恢复此版本</label>
      <div className="toolbar"><Button disabled={disabled || Boolean(busy) || !confirmed || !proposal.validation.ok} onClick={() => void saveRestore()}>{busy === "save" ? "正在保存…" : "确认恢复并保存"}</Button><Button disabled={Boolean(busy)} onClick={() => { setProposal(undefined); setConfirmed(false); }}>取消恢复</Button></div>
    </div>}
  </section>;
}
