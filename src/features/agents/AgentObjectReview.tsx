import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { latestOnly, type AgentTaskParser, type ModelRunOrigin, type WorkbenchHost } from "../../shared/contracts";
import { agentObjectDiff, agentObjectProposalPreview, agentObjectRunMatches, readableAgentObject } from "./agent-object-model";
import BusinessTaskResult from "./BusinessTaskResult";
import ModelRunActivity from "./ModelRunActivity";
import "./model-task.css";

type Props = {
  host: WorkbenchHost;
  origin: ModelRunOrigin;
  kind?: AgentTaskParser;
  objectId?: string;
  object?: Row;
  disabled?: boolean;
  onSaved?: (record: Row) => void | Promise<void>;
  onSavingChange?: (saving: boolean) => void;
  artifactDisabled?: boolean;
};
const states: Record<string, string> = { running: "进行中", completed: "已完成", failed: "失败", cancelled: "已取消" };

export function agentProposalSourceMatches(run: Row, object: Row | undefined): boolean {
  const target = run.target;
  if (!target || target.mode === "create") return Boolean(target?.mode === "create");
  if (!object || target.id !== object.id) return false;
  if ("expectedUpdatedAt" in target && (target.expectedUpdatedAt ?? null) !== (object.updatedAt ?? null)) return false;
  if ("expectedVersion" in target && target.expectedVersion !== (object.configVersion ?? object.version ?? 0)) return false;
  if (target.expectedFingerprint && target.expectedFingerprint !== (object.configFingerprint || object.fingerprint)) return false;
  return true;
}

/** Saved proposals are inspected here; all conversation and inference stays in the shell. */
export default function AgentObjectReview({ host, origin, kind, objectId: explicitId, object, disabled = false, onSaved, onSavingChange, artifactDisabled }: Props) {
  const workspaceId = getWorkspaceIdentity() || "";
  const objectId = explicitId || object?.id || origin.objectId;
  const scope = { workspaceId, module: origin.module, objectId, kind };
  const identity = JSON.stringify([workspaceId, origin.module, objectId || "", kind || ""]);
  const sourceIdentity = JSON.stringify([identity, object?.updatedAt ?? null, object?.configVersion ?? object?.version ?? null, object?.configFingerprint || object?.fingerprint || ""]);
  const identityRef = useRef(identity), sourceRef = useRef(sourceIdentity), disabledRef = useRef(disabled), mounted = useRef(true);
  identityRef.current = identity; sourceRef.current = sourceIdentity; disabledRef.current = disabled;
  const loads = useRef(latestOnly()).current, actions = useRef(latestOnly()).current;
  const busyRef = useRef(false);
  const [history, setHistory] = useState<Row[]>([]), [pendingIds, setPendingIds] = useState<string[]>([]);
  const [historyReadFailures, setHistoryReadFailures] = useState(0);
  const [run, setRun] = useState<Row>(), [confirmed, setConfirmed] = useState(false), [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState();
  const active = () => mounted.current && identityRef.current === identity && getWorkspaceIdentity() === workspaceId;
  const current = (ticket: number) => active() && actions.isCurrent(ticket);
  async function refreshHistory() {
    if (!workspaceId) return;
    const ticket = loads.next();
    const [listed, pending] = await Promise.all([
      callInWorkspace(workspaceId, "model.runs.list", { workspaceId, module: origin.module, ...(objectId ? { objectId } : {}), limit: 20 }),
      host.models.pendingSaves?.() || Promise.resolve([]),
    ]);
    if (!active() || !loads.isCurrent(ticket)) return;
    setHistory(entries(listed).filter(item => agentObjectRunMatches(item, scope)));
    setHistoryReadFailures(Array.isArray(listed.readFailures) ? listed.readFailures.length : 0);
    setPendingIds(pending.filter(item => (item.packet || item).workspaceId === workspaceId).map(item => (item.packet || item).id));
  }
  useEffect(() => {
    mounted.current = true; busyRef.current = false;
    setHistory([]); setPendingIds([]); setHistoryReadFailures(0); setRun(undefined); setConfirmed(false); setBusy(""); setError("");
    void refreshHistory().catch(problem => { if (active()) setError("读取任务历史 · " + errorText(problem)); });
    const changed = () => { void refreshHistory().catch(problem => { if (active()) setError("读取任务历史 · " + errorText(problem)); }); };
    const objectSaved = (event: Event) => {
      const detail = (event as CustomEvent).detail;
      if (detail?.workspaceId === workspaceId && detail.module === origin.module && (!objectId || detail.objectId === objectId)) changed();
    };
    window.addEventListener("rwb-model-save-changed", changed);
    window.addEventListener("rwb-agent-object-saved", objectSaved);
    return () => { mounted.current = false; loads.cancel(); actions.cancel(); window.removeEventListener("rwb-model-save-changed", changed); window.removeEventListener("rwb-agent-object-saved", objectSaved); };
  }, [identity]);
  async function openHistory(id: string) {
    if (busyRef.current) return;
    const ticket = actions.next(); busyRef.current = true; setBusy("read"); setError(""); setConfirmed(false);
    try {
      const detail = await callInWorkspace(workspaceId, "model.runs.get", { id, workspaceId });
      if (!current(ticket)) return;
      const saved = detail.run || detail;
      if (saved.id !== id || !agentObjectRunMatches(saved, scope)) throw Error("任务记录与当前对象不匹配，当前内容已保留。");
      setRun(saved);
    } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function retrySave(id: string) {
    if (busyRef.current || !host.models.retrySave) return;
    const ticket = actions.next(); busyRef.current = true; setBusy("retry"); setError("");
    try {
      const receipts = await host.models.retrySave(id);
      if (!current(ticket)) return;
      if (!receipts.some(receipt => receipt.status === "saved" && receipt.workspaceId === workspaceId)) throw Error(receipts[0]?.error || "结果仍等待保存。可以稍后只重试保存。");
      await refreshHistory();
      if (!current(ticket)) return;
      const detail = await callInWorkspace(workspaceId, "model.runs.get", { id, workspaceId });
      if (!current(ticket)) return;
      const saved = detail.run || detail;
      if (saved.id !== id || !agentObjectRunMatches(saved, scope)) throw Error("保存后的任务记录与当前对象不匹配。");
      setRun(saved); setConfirmed(false);
    } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function apply() {
    if (!run?.proposal || run.proposal.applied || !confirmed || busyRef.current || disabledRef.current || !agentProposalSourceMatches(run, object)) return;
    const ticket = actions.next(), sourceAtSave = sourceIdentity;
    const selected = run;
    busyRef.current = true; setBusy("apply"); setError(""); onSavingChange?.(true);
    let lockReleased = false;
    const release = () => { if (!lockReleased) { lockReleased = true; onSavingChange?.(false); } };
    try {
      const saved = await callInWorkspace(workspaceId, "model.runs.proposal.apply", { id: selected.id, workspaceId, expectedRevision: selected.revision, proposalFingerprint: selected.proposal.fingerprint || selected.proposalFingerprint, confirmed: true });
      if (!current(ticket)) return;
      const savedRun = saved.run, savedObject = saved.object;
      if (savedRun?.id !== selected.id || !agentObjectRunMatches(savedRun, scope) || !savedObject?.id || savedObject.id !== selected.target?.id || !savedRun.proposal?.applied)
        throw Error("保存回执没有确认当前对象和修改建议的身份。请重新读取历史核对。");
      setRun(savedRun); setConfirmed(false);
      window.dispatchEvent(new CustomEvent("rwb-agent-object-saved", { detail: { workspaceId, module: origin.module, objectId: savedObject.id, runId: selected.id } }));
      release();
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
      if (current(ticket) && sourceRef.current === sourceAtSave && !disabledRef.current) await onSaved?.(savedObject);
      if (current(ticket)) host.notice("已确认的修改已保存，原内容保留在任务档案中。");
      await refreshHistory();
    } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { release(); if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function review(decision: "rejected" | "continue-requested") {
    if (!run?.proposal || run.proposal.applied || busyRef.current) return;
    const selected = run, ticket = actions.next(); busyRef.current = true; setBusy("review"); setError(""); onSavingChange?.(true);
    try {
      const value = await callInWorkspace(workspaceId, "model.runs.proposal.review", {
        workspaceId, id: selected.id, expectedRevision: selected.revision,
        proposalFingerprint: selected.proposal.fingerprint || selected.proposalFingerprint, decision, confirmed: true,
      });
      if (!current(ticket)) return;
      const saved = value.run || value;
      if (saved.id !== selected.id || !agentObjectRunMatches(saved, scope) || saved.proposal?.reviewDecision !== decision) throw Error("审核回执与当前建议不匹配。");
      setRun(saved); setConfirmed(false); await refreshHistory();
      if (decision === "continue-requested" && current(ticket)) await host.openAgentTaskRun(saved.id);
    } catch (problem) { if (current(ticket)) setError(errorText(problem)); }
    finally { onSavingChange?.(false); if (current(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  const proposal = run?.proposal, reviewKind = kind || run?.target?.kind;
  const before = proposal?.before || object || {};
  const preview = agentObjectProposalPreview(reviewKind, before, proposal?.after), after = preview.after;
  const canReview = Boolean(proposal && !proposal.applied && !["rejected", "continue-requested"].includes(proposal.reviewDecision) && reviewKind);
  const sourceChanged = Boolean(run?.target && !agentProposalSourceMatches(run, object));
  const proposalError = run?.proposalError || run?.result?.proposalError;
  return <section className="agent-object-review" aria-label="Agent 建议与历史">
    {run && <ModelRunActivity models={host.models} requestId={run.id} saved={run.result?.activity || run.error?.activity} text={run.result?.text} />}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {historyReadFailures > 0 && <p role="status">本批{historyReadFailures}条任务历史读取或校验失败，原记录已保留；已核验任务仍可查看。</p>}
    {history.length > 0 && <details className="agent-object-history"><summary>Agent 任务历史 · {history.length}</summary><ul>{history.map(item => <li key={item.id}>
      <button disabled={Boolean(busy)} onClick={() => void openHistory(item.id)}>{item.purpose || "Agent 任务"} · {pendingIds.includes(item.id) ? "保存待重试" : item.proposal?.applied ? "已采纳" : item.proposal?.reviewDecision === "rejected" ? "已拒绝" : item.proposal?.reviewDecision === "continue-requested" ? "继续修改" : item.proposal ? "待审核" : item.state === "running" && item.active === false ? "上次未确认结束" : states[item.state] || item.state} · {item.startedAt || item.createdAt ? new Date(item.startedAt || item.createdAt).toLocaleString("zh-CN") : ""}</button>
      {pendingIds.includes(item.id) && <button disabled={Boolean(busy) || !host.models.retrySave} onClick={() => void retrySave(item.id)}>只重试保存</button>}
    </li>)}</ul></details>}
    {run && <div className="toolbar"><button disabled={Boolean(busy)} onClick={() => void host.openAgentTaskRun(run.id).catch(problem => { if (active()) setError(errorText(problem)); })}>在 Agent 中查看完整回答</button>{proposalError && <p role="alert">{run.proposalRecovery ? "原回答提案解析失败" : "修改建议无法审核"}：{proposalError}</p>}</div>}
    {run?.proposalRecovery && <p role="status">此提案来自本次已保存并通过校验的工具提交回执。原回答和解析失败记录保持在历史中；查看历史没有保存角色，明确审核确认后才应用提案。</p>}
    {run && run.result?.artifacts?.length > 0 && <BusinessTaskResult key={run.id} host={host} workspaceId={workspaceId} runId={run.id} result={run.result} enabled={true} onLink={host.openLink} disabled={Boolean(busy) || (artifactDisabled ?? disabled)} onSavingChange={onSavingChange} onSaved={onSaved} />}
    {canReview && <div className="agent-object-proposal" aria-label="修改建议审核">
      {proposal.explanation && <p>{proposal.explanation}</p>}
      <details><summary>修改前完整内容</summary><pre>{readableAgentObject(reviewKind, before)}</pre></details>
      {reviewKind === "research-graph" && <p>文献题录与引用依据按本次冻结资料展示，保存时由工作站重新核验。</p>}
      {preview.incomplete && <p role="status">新增节点或关系尚无冻结题录或引用依据，此处仅展示提议标识；保存时核验其完整内容。</p>}
      <details><summary>{preview.incomplete ? "修改后内容预览" : "修改后完整内容"}</summary><pre>{readableAgentObject(reviewKind, after)}</pre></details>
      <details open><summary>修改差异</summary><pre className="agent-object-diff">{agentObjectDiff(reviewKind, before, after).lines.map((line, index) => <span key={index} className={`diff-${line.kind}`}>{line.kind === "added" ? "+ " : line.kind === "removed" ? "− " : "  "}{line.text}{"\n"}</span>)}</pre></details>
      {disabled && <p role="status">请先处理当前手工修改，再保存 Agent 建议。</p>}
      {sourceChanged && <p role="status">当前对象已更新。请在 Agent 中读取最新内容后重新提出建议。</p>}
      <label className="agent-object-confirm"><input type="checkbox" checked={confirmed} disabled={Boolean(busy) || disabled || sourceChanged} onChange={event => setConfirmed(event.target.checked)} />我已核对内容，确认保存修改</label>
      <div className="toolbar"><button disabled={!confirmed || Boolean(busy) || disabled || sourceChanged} onClick={() => void apply()}>{busy === "apply" ? "正在保存…" : "确认修改并保存"}</button><button disabled={Boolean(busy)} onClick={() => void review("rejected")}>拒绝建议</button><button disabled={Boolean(busy)} onClick={() => void review("continue-requested")}>继续修改</button></div>
    </div>}
  </section>;
}
