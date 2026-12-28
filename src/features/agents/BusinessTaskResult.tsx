import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { callInWorkspace, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { Button, Dialog, Tabs } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import { Markdown } from "../notes/Markdown";
import type { WorkbenchHost } from "../../shared/contracts";
import { associateProjectRecords } from "../projects/project-model";
import { artifactValuesMatch, prepareArtifactAdoption, saveModuleArtifact, type ArtifactAdoptionPlan } from "./business-artifact-adoption";
import { effectiveJournalClubReport } from "../journal-club/journal-club-model";

const labels: Record<string, string> = { "skill-discovery": "Skill 发现", "deep-research": "Deep Research", report: "研究报告", "literature-qa": "文献问答", "literature-review": "文献综述", "evidence-matrix": "证据矩阵", "research-graph": "研究关系图", "journal-club": "组会汇报", "project-report": "项目报告" };
const textOf = (value: unknown): string => typeof value === "string" ? value : value && typeof value === "object" ? String((value as Row).text || (value as Row).summary || (value as Row).finding || (value as Row).description || (value as Row).title || "") : "";

/** Displays only the actual persisted runtime receipts and validated business artifacts. */
export default function BusinessTaskResult({ runId, workspaceId, result: supplied, enabled, onLink, host, children, disabled = false, onSavingChange, onSaved }: {
  runId?: string; workspaceId: string; result?: Row; enabled: boolean; onLink: (url: string) => void; host?: WorkbenchHost; children?: ReactNode;
  disabled?: boolean; onSavingChange?: (saving: boolean) => void; onSaved?: (record: Row) => void | Promise<void>;
}) {
  const [result, setResult] = useState<Row>(), [error, setError, errorOrigin] = useFeedbackState(), [view, setView] = useState("artifact");
  const [review, setReview] = useState<Row>(), [confirmed, setConfirmed] = useState(false), [saving, setSaving] = useState(false), [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [decision, setDecision] = useState<"accepted" | "rejected" | "continue-requested">("accepted");
  const [reviews, setReviews] = useState<Row[]>([]);
  const [plan, setPlan] = useState<ArtifactAdoptionPlan>(), [preparing, setPreparing] = useState(false);
  const sequence = useRef(0);
  useEffect(() => {
    const ticket = ++sequence.current; setResult(supplied); setError(""); setReview(undefined); setConfirmed(false); setSaving(false); setNotice(""); setReviews([]); setPlan(undefined); setPreparing(false);
    if (!enabled || !runId) return;
    let reading = 0;
    const refresh = () => {
      const request = ++reading;
      void callInWorkspace(workspaceId, "model.runs.get", { id: runId, workspaceId }).then(value => {
        if (ticket !== sequence.current || request !== reading || workspaceId !== getWorkspaceIdentity()) return;
        const run = value.run || value;
        if (run.id !== runId || run.workspaceId !== workspaceId) throw Error("业务结果与当前任务不匹配。");
        setResult(run.result);
        setReviews(run.artifactReviews || []);
        setError("");
      }).catch(problem => { if (ticket === sequence.current && request === reading && workspaceId === getWorkspaceIdentity()) setError(errorText(problem)); });
    };
    // The reading answer finishes before ModelRunner validates and saves its artifacts.
    window.addEventListener("rwb-model-save-changed", refresh);
    refresh();
    return () => { sequence.current++; reading++; window.removeEventListener("rwb-model-save-changed", refresh); };
  }, [enabled, runId, workspaceId, supplied]);
  const artifacts: Row[] = result?.artifacts || [], trace: Row[] = result?.toolTrace || [];
  const latestReview = (artifact: Row) => [...reviews].reverse().find(item => item.artifactFingerprint === artifact.fingerprint && !item.candidateId);
  async function openReview(artifact: Row, next: typeof decision) {
    if (saving || preparing || disabled || !runId) return;
    const ticket = sequence.current;
    const active = () => ticket === sequence.current && workspaceId === getWorkspaceIdentity();
    setReview(artifact); setDecision(next); setConfirmed(false); setError(""); setPlan(undefined);
    if (next !== "accepted") return;
    setPreparing(true);
    try {
      const call = async (operation: string, args: Row = {}) => { if (!active()) throw Error("工作区已切换，未继续旧成果审核。"); const value = await callInWorkspace(workspaceId, operation, { ...args, workspaceId }); if (!active()) throw Error("工作区已切换，旧成果预览已停止。"); return value; };
      const loaded = await call("model.runs.get", { id: runId }), run = loaded.run || loaded;
      const value = await prepareArtifactAdoption(call, run, artifact);
      if (active()) setPlan(value);
    } catch (problem) { if (active()) setError(errorText(problem)); }
    finally { if (active()) setPreparing(false); }
  }
  function confirmReceipt(response: Row, artifact: Row, expected: typeof decision, target?: Row) {
    const run = response.run, receipt = response.review;
    if (response.localSaved !== true || run?.id !== runId || run.workspaceId !== workspaceId || receipt?.artifactFingerprint !== artifact.fingerprint || receipt.decision !== expected ||
      target && (!artifactValuesMatch(receipt.target, target) || receipt.receipt?.kind !== target.kind)) throw Error("成果审核回执未确认当前决定和保存对象，请重新读取任务记录。");
    setReviews(run.artifactReviews || []);
    window.dispatchEvent(new Event("rwb-model-save-changed"));
  }
  async function reviewArtifact() {
    if (decision === "accepted") return saveArtifact();
    if (!review || !runId || !confirmed || saving || disabled) return;
    const ticket = sequence.current, artifact = review;
    const active = () => ticket === sequence.current && workspaceId === getWorkspaceIdentity();
    setSaving(true); setError(""); onSavingChange?.(true);
    try {
      const loaded = await callInWorkspace(workspaceId, "model.runs.get", { id: runId, workspaceId }), run = loaded.run || loaded;
      if (!active()) return;
      if (run.id !== runId || run.workspaceId !== workspaceId || !run.result?.artifacts?.some((item: Row) => item.fingerprint === artifact.fingerprint)) throw Error("成果版本已变化，请重新审核。");
      const response = await callInWorkspace(workspaceId, "model.runs.artifact.review", { workspaceId, id: runId, expectedRevision: run.revision, artifactFingerprint: artifact.fingerprint, decision, confirmed: true });
      if (!active()) return;
      confirmReceipt(response, artifact, decision); setReview(undefined); setConfirmed(false);
      setNotice(decision === "rejected" ? "已记录拒绝，成果和来源历史保留。" : "已记录继续完善请求。请在原任务中继续讨论。");
      if (decision === "continue-requested") await host?.openAgentTaskRun(runId);
    } catch (problem) { if (active()) setError(errorText(problem)); }
    finally { onSavingChange?.(false); if (active()) setSaving(false); }
  }
  async function saveArtifact() {
    if (!confirmed || !review || !runId || saving || !plan || disabled) return;
    const ticket = sequence.current, artifact = review;
    const active = () => ticket === sequence.current && workspaceId === getWorkspaceIdentity();
    setSaving(true); setError(""); onSavingChange?.(true);
    try {
      const loaded = await callInWorkspace(workspaceId, "model.runs.get", { workspaceId, id: runId }), run = loaded.run || loaded;
      if (!active()) return;
      if (run.id !== runId || run.workspaceId !== workspaceId || !run.result?.artifacts?.some((item: Row) => item.fingerprint === artifact.fingerprint)) throw Error("成果审核版本已变化，请重新读取。");
      if (plan.kind !== "note") {
        const call = async (operation: string, args: Row = {}) => { if (!active()) throw Error("工作区已切换，未继续旧成果保存。"); const value = await callInWorkspace(workspaceId, operation, { ...args, workspaceId }); if (!active()) throw Error("旧工作区成果已保存至原工作区，请回到原任务核对。"); return value; };
        const saved = await saveModuleArtifact(call, run, artifact, plan);
        if (!active()) return;
        setNotice(saved.notice + "采用状态正在登记。");
        await onSaved?.(saved.object);
        window.dispatchEvent(new CustomEvent("rwb-business-artifact-saved", { detail: { workspaceId, module: run.origin?.module, kind: plan.kind, objectId: saved.target.id || run.origin?.objectId, runId } }));
        const latest = await call("model.runs.get", { id: runId }), currentRun = latest.run || latest;
        const response = await call("model.runs.artifact.review", { id: runId, expectedRevision: currentRun.revision, artifactFingerprint: artifact.fingerprint, decision: "accepted", confirmed: true, target: saved.target });
        confirmReceipt(response, artifact, "accepted", saved.target); setReview(undefined); setConfirmed(false); setNotice(saved.notice + "已记录采用状态。"); host?.notice(saved.notice);
        return;
      }
      const title = artifact.data.title || labels[artifact.kind] || "研究成果", content = artifact.data.content;
      if (typeof content !== "string" || !content.trim() || !artifact.fingerprint) throw Error("成果缺少完整 Markdown 正文或审核指纹，不能保存为报告。");
      const noteId = `artifact-${runId}-${artifact.fingerprint.slice(0, 12)}`;
      const listed = await callInWorkspace(workspaceId, "notes.list");
      if (!active()) return;
      const existing = (listed.items || []).find((note: Row) => note.id === noteId);
      if (existing && (existing.content !== content || existing.title !== title)) throw Error("已有成果笔记包含后续修改，当前内容已保留。请先在笔记中核对。");
      const saved = existing ? { note: existing } : await callInWorkspace(workspaceId, "notes.save", { id: noteId, title, content });
      if (!active()) return;
      const note = saved.note || saved;
      if (note.id !== noteId || note.content !== content || note.title !== title) throw Error("笔记回执没有确认当前完整成果。");
      if (run.origin?.projectId) {
        const loadedProject = await callInWorkspace(workspaceId, "projects.get", { id: run.origin.projectId }), project = loadedProject.project || loadedProject;
        if (!active()) return;
        if (project.id !== run.origin.projectId) throw Error("成果所属项目已变化；研究笔记已保存，尚未标记项目采用。");
        if (!(project.noteIds || []).includes(note.id)) await callInWorkspace(workspaceId, "projects.save", { id: project.id, expectedUpdatedAt: project.updatedAt, noteIds: associateProjectRecords(project.noteIds, [note.id]) });
      }
      if (!active()) return;
      window.dispatchEvent(new CustomEvent("rwb-notes-changed", { detail: { workspaceId, noteId: note.id, paperId: note.paperId, projectId: run.origin?.projectId } }));
      await onSaved?.(note);
      if (!active()) return;
      const response = await callInWorkspace(workspaceId, "model.runs.artifact.review", { workspaceId, id: run.id, expectedRevision: run.revision, artifactFingerprint: artifact.fingerprint,
        decision: "accepted", confirmed: true, target: { kind: "note", id: note.id, expectedUpdatedAt: note.updatedAt, ...(run.origin?.projectId ? { projectId: run.origin.projectId } : {}) } });
      if (active()) { confirmReceipt(response, artifact, "accepted"); setReview(undefined); setConfirmed(false); setNotice(run.origin?.projectId ? "成果已保存为项目笔记，并记录采用状态。" : "成果已保存为研究笔记，并记录采用状态。"); host?.notice("成果已保存。已有来源和运行记录保留。"); }
    } catch (problem) { if (active()) setError(errorText(problem)); }
    finally { onSavingChange?.(false); if (active()) setSaving(false); }
  }
  if (!enabled || (!artifacts.length && !trace.length && !result?.artifactError && !error)) return <>{children}</>;
  const sources: Row[] = [...new Map<string, Row>(artifacts.flatMap(artifact => artifact.sources || []).map((source: Row) => [source.id || source.url, source])).values()];
  return <div className="business-task-result">
    {!artifacts.length && children}
    {error && <p role="alert">业务成果 · {error}</p>}
    {notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    {result?.artifactError && <p role="alert">成果尚未通过来源核验 · {result.artifactError}</p>}
    <Tabs label="业务任务记录" active={view} onChange={setView} items={[{ id: "artifact", label: "成果" }, { id: "process", label: `过程 · ${trace.length}` }, { id: "sources", label: `来源 · ${sources.length}` }]} />
    <section hidden={view !== "artifact"}>{artifacts.map(artifact => {
      const data = artifact.data || {};
      const receipt = latestReview(artifact), accepted = receipt?.decision === "accepted";
      return <article key={`${artifact.kind}-${artifact.runId}`}>
        <h4>{data.title || labels[artifact.kind] || "业务成果"}</h4>
        {receipt && <p role="status">审核状态：{accepted ? "已采用" : receipt.decision === "rejected" ? "已拒绝" : receipt.decision === "continue-requested" ? "待继续完善" : receipt.decision}{receipt.reviewedAt ? ` · ${new Date(receipt.reviewedAt).toLocaleString("zh-CN")}` : ""}</p>}
        {(data.content || data.report || data.summary) && <Markdown text={textOf(data.content || data.report || data.summary)} onLink={onLink} />}
        {Array.isArray(data.plan) && data.plan.length > 0 && <><h5>研究计划</h5><ol>{data.plan.map((item: unknown, index: number) => <li key={index}>{textOf(item)}</li>)}</ol></>}
        {Array.isArray(data.findings) && data.findings.length > 0 && <><h5>研究发现</h5><ul>{data.findings.map((item: unknown, index: number) => <li key={index}>{textOf(item)}</li>)}</ul></>}
        {Array.isArray(data.candidates) && <p>已核验 {data.candidates.length} 个候选。可在 Skills 发现工作区对比来源与兼容性，并获取完整包进入导入审核。</p>}
        {Array.isArray(data.unresolved) && data.unresolved.length > 0 && <><h5>待解决问题</h5><ul>{data.unresolved.map((item: unknown, index: number) => <li key={index}>{textOf(item)}</li>)}</ul></>}
        {Array.isArray(data.limitations) && <ul>{data.limitations.map((item: unknown, index: number) => <li key={index}>{textOf(item)}</li>)}</ul>}
        {data.coverage && <p>覆盖：{textOf(data.coverage) || "详细范围保留在来源记录中"}</p>}
        {artifact.kind !== "skill-discovery" && <div className="toolbar">{typeof data.content === "string" && data.content.trim() ? <Button disabled={saving || preparing || disabled || !artifact.fingerprint || accepted} onClick={() => void openReview(artifact, "accepted")}>{accepted ? "已保存并采用" : "审核并保存成果"}</Button> : <p role="status">成果未提供完整 Markdown 报告，回答与来源记录已保留。</p>}<ActionMenu label="成果审核更多操作" iconOnly disabled={saving || preparing || disabled || !artifact.fingerprint || accepted} actions={[{ id: "reject", label: "拒绝此成果", run: () => void openReview(artifact, "rejected") }, { id: "continue", label: "继续完善", disabled: !host, run: () => void openReview(artifact, "continue-requested") }]} /></div>}
      </article>;
    })}{!artifacts.length && <p>当前任务尚无通过核验的结构化成果。</p>}{artifacts.length > 0 && children && <details><summary>原始回复</summary>{children}</details>}</section>
    <section hidden={view !== "process"}><ol className="business-tool-trace">{trace.map(receipt => <li key={receipt.callId} data-state={receipt.state}><span>{receipt.toolId}</span><span>{receipt.state === "completed" ? "已完成" : "失败"}</span>{receipt.error?.message && <p role="alert">{receipt.error.message}</p>}{Array.isArray(receipt.result?.items) && <p>实际返回 {receipt.result.items.length} 项</p>}<time>{receipt.completedAt ? new Date(receipt.completedAt).toLocaleString("zh-CN") : ""}</time></li>)}</ol>{!trace.length && <p>此记录没有业务工具执行回执。</p>}</section>
    <section hidden={view !== "sources"}><ul className="business-source-list">{sources.map(source => <li key={source.id || source.url}><span>{source.title || source.url || source.id}</span><span>{source.verification === "retrieved" ? "实际取得" : "尚未核验"}</span>{source.url && <button onClick={() => onLink(source.url)}>查看来源</button>}{source.detail && <p>{source.detail}</p>}</li>)}</ul>{!sources.length && <p>尚无经任务回执确认的来源。</p>}</section>
    {review && <Dialog title="审核研究成果" onClose={() => { if (!saving && !preparing) setReview(undefined); }}><p>{review.data.title || labels[review.kind]}</p>{preparing && <p role="status">正在读取实际保存对象与差异…</p>}<Markdown text={review.data.content || textOf(review.data.summary)} onLink={onLink} />
      {decision === "accepted" && plan?.kind === "evidence-matrix" && <><p>采用后更新字段模板，并新增独立待核验候选；原单元格保留。候选的页码与摘录仍需对照原文。</p><details open><summary>字段模板：当前与候选</summary><div className="skill-file-comparison"><ul aria-label="当前矩阵字段">{(plan.before?.fields || []).map((field: Row) => <li key={field.name}>{field.name} · {field.description} · {field.query}</li>)}</ul><ul aria-label="候选矩阵字段">{(review.data.fields || []).map((field: Row) => <li key={field.name}>{field.name} · {field.description} · {field.query}</li>)}</ul></div>{!review.data.fields?.length && <p>本成果不修改字段模板。</p>}</details><div className="table-scroll"><table aria-label="矩阵候选单元格"><thead><tr><th>文献</th><th>字段</th><th>候选值</th><th>原文摘录</th><th>物理页</th></tr></thead><tbody>{(review.data.cells || []).map((cell: Row, index: number) => <tr key={index}><td>{cell.paperId}</td><td>{cell.field}</td><td>{cell.value}</td><td>{cell.quote}</td><td>{cell.page || "未知"}</td></tr>)}</tbody></table></div></>}
      {decision === "accepted" && plan?.kind === "research-graph" && <><p>另存为“{review.data.title}”成果视图，包含{review.data.nodes?.length || 0}篇真实文献、{review.data.edges?.length || 0}条引用边。原图谱和当前编辑草稿保留。</p><ul>{(review.data.nodes || []).map((node: Row) => <li key={node.id}>{node.id}{node.position ? ` · 位置 ${node.position.x}, ${node.position.y}` : ""}</li>)}</ul><ul>{(review.data.edges || []).map((edge: Row) => <li key={`${edge.source}-${edge.target}`}>{edge.source} → {edge.target}</li>)}</ul></>}
      {decision === "accepted" && plan?.kind === "journal-club" && <><p>采用到当前组会汇报的独立修订版；原报告、逐篇阅读步骤和实际覆盖记录保留。</p><details><summary>采用前完整报告</summary><Markdown text={effectiveJournalClubReport(plan.before || {})?.text || "尚无完整正文"} onLink={onLink} /></details></>}
      {disabled && !saving && <p role="status">请先处理当前手工修改，再保存成果。</p>}<label className="skill-confirm"><input type="checkbox" checked={confirmed} disabled={saving || preparing || disabled || decision === "accepted" && !plan} onChange={event => setConfirmed(event.target.checked)} />{decision === "accepted" ? `我已核对正文、来源与保存范围，确认${plan?.label || "保存"}` : decision === "rejected" ? "我已核对成果，确认记录拒绝" : "我已核对成果，确认继续完善"}</label>{error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}<div className="toolbar"><Button variant="primary" disabled={!confirmed || saving || preparing || disabled || decision === "accepted" && !plan} onClick={() => void reviewArtifact()}>{saving ? "正在保存…" : decision === "accepted" ? "确认保存" : decision === "rejected" ? "确认拒绝" : "确认继续完善"}</Button><Button disabled={saving || preparing} onClick={() => setReview(undefined)}>取消</Button></div></Dialog>}
  </div>;
}
