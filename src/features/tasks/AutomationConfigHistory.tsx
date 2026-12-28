import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { agentObjectDiff, readableAgentObject } from "../agents/agent-object-model";

export default function AutomationConfigHistory({ host, task, disabled, onSaved, onSavingChange }: {
  host: WorkbenchHost; task: Row; disabled: boolean; onSaved: () => Promise<void>; onSavingChange: (saving: boolean) => void;
}) {
  const workspaceId = getWorkspaceIdentity() || "";
  const identity = JSON.stringify([workspaceId, task.id, task.configVersion ?? 0, task.configFingerprint, task.updatedAt]);
  const latest = useRef(identity); latest.current = identity;
  const locked = useRef(disabled); locked.current = disabled;
  const alive = useRef(true), sequence = useRef(0);
  const [rows, setRows] = useState<Row[]>([]), [selected, setSelected] = useState(""), [confirmed, setConfirmed] = useState(false), [busy, setBusy] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const current = () => alive.current && latest.current === identity && getWorkspaceIdentity() === workspaceId;
  useEffect(() => {
    alive.current = true;
    const ticket = ++sequence.current;
    setRows([]); setSelected(""); setConfirmed(false); setError("");
    if (workspaceId) void callInWorkspace(workspaceId, "tasks.history.config", { id: task.id }).then(result => {
      if (!current() || sequence.current !== ticket) return;
      const items = entries(result);
      if (items.some(item => !item.id || item.kind !== "automation-task" || item.objectId !== task.id || item.configuration?.id !== task.id)) throw Error("配置历史与当前任务不匹配，原记录已保留。");
      setRows(items);
    }).catch(problem => { if (current() && sequence.current === ticket) setError(errorText(problem)); });
    return () => { alive.current = false; sequence.current++; };
  }, [identity]);
  const entry = rows.find(item => item.id === selected);
  async function restore() {
    if (!entry || !confirmed || busy || locked.current) return;
    const ticket = ++sequence.current; setBusy(true); setError(""); onSavingChange(true);
    let released = false;
    const release = () => { if (!released) { released = true; onSavingChange(false); } };
    try {
      const saved = await callInWorkspace(workspaceId, "tasks.restore", { id: task.id, historyId: entry.id, confirmed: true, expectedVersion: task.configVersion ?? 0, expectedFingerprint: task.configFingerprint, expectedUpdatedAt: task.updatedAt });
      if (!current() || sequence.current !== ticket) return;
      if (saved.id !== task.id) throw Error("配置恢复回执与当前任务不匹配，请重新读取任务。");
      setSelected(""); setConfirmed(false); release();
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
      if (current() && !locked.current) await onSaved();
      if (current()) host.notice("任务配置已恢复，恢复前版本已保留。");
    } catch (problem) { if (current() && sequence.current === ticket) setError(errorText(problem)); }
    finally { release(); if (current()) setBusy(false); }
  }
  const diff = entry ? agentObjectDiff("automation-task", task, entry.configuration) : undefined;
  return <details aria-label="自动化配置版本历史"><summary>配置版本历史 · {rows.length}</summary>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {rows.length > 0 && <label>历史配置<select aria-label="自动化历史配置" disabled={disabled || busy} value={selected} onChange={event => { setSelected(event.target.value); setConfirmed(false); }}><option value="">选择要恢复的版本</option>{rows.map(item => <option key={item.id} value={item.id}>v{item.configuration.configVersion ?? 0} · {item.savedAt ? new Date(item.savedAt).toLocaleString("zh-CN") : "历史配置"}</option>)}</select></label>}
    {entry && diff && <div aria-label="自动化配置恢复审核"><details><summary>恢复前完整配置</summary><pre>{readableAgentObject("automation-task", task)}</pre></details><details><summary>恢复后完整配置</summary><pre>{readableAgentObject("automation-task", entry.configuration)}</pre></details><pre className="agent-object-diff">{diff.lines.map((line, index) => <span key={index} className={`diff-${line.kind}`}>{line.kind === "added" ? "+ " : line.kind === "removed" ? "− " : "  "}{line.text}{"\n"}</span>)}</pre>
      <label><input type="checkbox" checked={confirmed} disabled={disabled || busy} onChange={event => setConfirmed(event.target.checked)} />我已核对配置差异，确认恢复</label><div className="toolbar"><button disabled={disabled || busy || !confirmed} onClick={() => void restore()}>确认恢复任务配置</button><button disabled={busy} onClick={() => { setSelected(""); setConfirmed(false); }}>取消恢复</button></div>
    </div>}
  </details>;
}
