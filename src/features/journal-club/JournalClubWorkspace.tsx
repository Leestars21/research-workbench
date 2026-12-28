import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useMemo, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, paperId, paperTitle, type Row } from "../../shared/api";
import type { GenerationConfig, WorkbenchHost } from "../../shared/contracts";
import { useModelRoutes } from "../research/use-model-routes";
import GenerationChoice from "../settings/GenerationChoice";
import { generationChoiceProblem } from "../settings/generation-model";
import { PathField } from "../settings/parts";
import { getJournalClubExecution } from "./journal-club-workflow";
import { journalClubCoverageText, journalClubHistoryPlan, journalClubRecoveryAction, journalClubStateLabel, savedJournalClub, type JournalClubPrepared, type JournalClubRun } from "./journal-club-model";
import JournalClubFigures from "./JournalClubFigures";
import JournalClubReport from "./JournalClubReport";
import { Markdown } from "../notes/Markdown";
import AgentObjectReview from "../agents/AgentObjectReview";
import { researchArtifactTask } from "../agents/research-agent-tasks";
import type { JournalClubExportPayload } from "./journal-club-export";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import { Tabs } from "../../shared/ui";
import "./journal-club.css";

export type JournalClubWorkspaceProps = {
  host: WorkbenchHost; workspaceId: string; skill: Row; allPapers: Row[]; selectedPaperIds: string[];
  activeProject?: Row; projects?: Row[]; disabled?: boolean; onSavingChange?: (saving: boolean) => void;
  onExport?: (payload: JournalClubExportPayload) => Promise<void>;
  openTarget?: { workspaceId: string; runId: string; requestId: number };
};

export default function JournalClubWorkspace({ host, workspaceId, skill, allPapers, selectedPaperIds, activeProject, projects = [], disabled = false, onSavingChange, onExport, openTarget }: JournalClubWorkspaceProps) {
  const execution = useMemo(() => getJournalClubExecution({ workspaceId, models: host.models,
    call: (op, args) => callInWorkspace(workspaceId, op, args), isCurrent: () => getWorkspaceIdentity() === workspaceId }), [workspaceId, host.models]);
  const [executionState, setExecutionState] = useState(execution.getSnapshot);
  const [chosen, setChosen] = useState<string[]>(selectedPaperIds), [projectId, setProjectId] = useState(activeProject?.id || "");
  const [metadataOnly, setMetadataOnly] = useState<string[]>([]);
  const [focus, setFocus] = useState(""), [cwd, setCwd] = useState(""), [search, setSearch] = useState("");
  const [generation, setGeneration] = useState<GenerationConfig>({});
  const { options, error: routeError, refresh: refreshRoutes } = useModelRoutes(host.models, workspaceId, workspaceId);
  const agentOption = options.find(option => option.route.kind === "agent");
  const [prepared, setPrepared] = useState<JournalClubPrepared>(), [run, setRun] = useState<JournalClubRun>(), [history, setHistory] = useState<Row[]>([]);
  const [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState();
  const [view, setView] = useState("prepare"), [agentSaving, setAgentSaving] = useState(false);
  const live = useRef(false), ticket = useRef(0), identity = useRef(workspaceId), savingCallback = useRef(onSavingChange), latestDisabled = useRef(disabled);
  const workflow = useRef(execution.flow), executionSaving = useRef(false);
  const rendered = useRef<HTMLElement>(null), latestOpenTarget = useRef(openTarget), openedRequest = useRef<number | undefined>(undefined);
  const operating = useRef(false);
  const savingSources = useRef({ operation: 0, workflow: 0, figures: 0, agent: 0 });
  identity.current = workspaceId; savingCallback.current = onSavingChange; latestDisabled.current = disabled;
  workflow.current = execution.flow; latestOpenTarget.current = openTarget;
  const current = (value: number) => live.current && identity.current === workspaceId && getWorkspaceIdentity() === workspaceId && ticket.current === value;
  const core = (op: string, args: Row = {}) => callInWorkspace(workspaceId, op, { ...args, workspaceId });
  const visibleBusy = busy || (executionState.runningRunId ? "生成汇报" : "");
  const locked = disabled || Boolean(visibleBusy) || agentSaving;
  const refresh = async (value: number) => { const listed = await core("journal-club.run.list"); if (current(value)) setHistory(entries(listed)); };
  function changeSaving(source: keyof typeof savingSources.current, saving: boolean) {
    if (!live.current) return;
    const counts = savingSources.current;
    const before = Object.values(counts).some(count => count > 0);
    counts[source] = Math.max(0, counts[source] + (saving ? 1 : -1));
    const after = Object.values(counts).some(count => count > 0);
    if (before !== after) savingCallback.current?.(after);
  }

  useEffect(() => {
    live.current = true; const value = ++ticket.current;
    setPrepared(undefined); setRun(undefined); setBusy(""); setError(""); setHistory([]);
    setChosen(selectedPaperIds); setMetadataOnly([]); setProjectId(activeProject?.id || "");
    void refresh(value).catch(failure => { if (current(value)) setError(errorText(failure)); });
    return () => {
      live.current = false; ticket.current++;
      if (Object.values(savingSources.current).some(count => count > 0)) savingCallback.current?.(false);
      savingSources.current = { operation: 0, workflow: 0, figures: 0, agent: 0 };
    };
  }, [workspaceId, host]);
  useEffect(() => {
    let previousRun: JournalClubRun | undefined;
    let previousError = "";
    const apply = () => {
      if (!live.current || identity.current !== workspaceId || getWorkspaceIdentity() !== workspaceId) return;
      const snapshot = execution.getSnapshot();
      setExecutionState(snapshot);
      if (snapshot.run && snapshot.run !== previousRun) {
        previousRun = snapshot.run; setRun(snapshot.run); setPrepared(journalClubHistoryPlan(snapshot.run));
        if (snapshot.run.report && snapshot.runningRunId === snapshot.run.id) setView("report");
      }
      if (snapshot.error !== previousError) { previousError = snapshot.error; setError(snapshot.error); }
      if (executionSaving.current !== snapshot.saving) { executionSaving.current = snapshot.saving; changeSaving("workflow", snapshot.saving); }
    };
    apply();
    const snapshot = execution.getSnapshot();
    if (snapshot.run) setView(snapshot.run.report ? "report" : "progress");
    return execution.subscribe(apply);
  }, [execution, workspaceId, host]);
  useEffect(() => {
    if (!openTarget || openTarget.workspaceId !== workspaceId) return;
    let subscribed = true;
    const target = openTarget;
    void execution.flow.read(target.runId).then(saved => {
      if (!subscribed || !live.current || latestOpenTarget.current?.requestId !== target.requestId || getWorkspaceIdentity() !== workspaceId) return;
      setRun(saved); setPrepared(journalClubHistoryPlan(saved)); setView(saved.report ? "report" : "progress");
    }).catch(failure => {
      if (!subscribed || !live.current || latestOpenTarget.current?.requestId !== target.requestId || getWorkspaceIdentity() !== workspaceId) return;
      setError(errorText(failure));
      window.dispatchEvent(new CustomEvent("rwb-journal-club-run-opened", { detail: { ...target, error: errorText(failure) } }));
    });
    return () => { subscribed = false; };
  }, [execution, workspaceId, openTarget?.workspaceId, openTarget?.runId, openTarget?.requestId]);
  useEffect(() => {
    if (!openTarget || openTarget.workspaceId !== workspaceId || run?.id !== openTarget.runId || openedRequest.current === openTarget.requestId || view !== (run.report ? "report" : "progress")) return;
    const target = openTarget;
    const frame = requestAnimationFrame(() => {
      if (!live.current || getWorkspaceIdentity() !== workspaceId || latestOpenTarget.current?.requestId !== target.requestId || rendered.current?.dataset.runId !== target.runId || !rendered.current.isConnected) return;
      openedRequest.current = target.requestId;
      window.dispatchEvent(new CustomEvent("rwb-journal-club-run-opened", { detail: target }));
    });
    return () => cancelAnimationFrame(frame);
  }, [workspaceId, openTarget, run?.id, Boolean(run?.report), view]);
  useEffect(() => {
    const id = run?.id;
    const changed = (event: Event) => {
      const detail = (event as CustomEvent).detail, value = ticket.current;
      if (!id || detail?.workspaceId !== workspaceId || detail.kind !== "journal-club" || detail.objectId !== id || !current(value)) return;
      void core("journal-club.run.get", { id }).then(result => { if (current(value)) setRun(savedJournalClub(result, workspaceId, id)); }).catch(failure => { if (current(value)) setError(errorText(failure)); });
    };
    window.addEventListener("rwb-business-artifact-saved", changed);
    return () => window.removeEventListener("rwb-business-artifact-saved", changed);
  }, [workspaceId, run?.id]);

  async function operate(label: string, action: (value: number) => Promise<void>) {
    if (locked || operating.current) return;
    operating.current = true;
    const value = ++ticket.current; setBusy(label); setError("");
    changeSaving("operation", true);
    try { await action(value); }
    catch (failure) { if (current(value)) setError(errorText(failure)); }
    finally { operating.current = false; changeSaving("operation", false); if (current(value)) setBusy(""); }
  }
  async function exportReport(payload: JournalClubExportPayload) {
    if (locked || !onExport || !run || payload.runId !== run.id || payload.workspaceId !== workspaceId || getWorkspaceIdentity() !== workspaceId)
      throw Error("汇报对象或工作区已变化，请重新预览后导出。");
    const value = ++ticket.current; setBusy("导出图文 PPTX"); setError(""); changeSaving("operation", true);
    try { if (!current(value) || latestDisabled.current) throw Error("当前工作区正在切换，未导出旧汇报。"); await onExport(payload); }
    finally { changeSaving("operation", false); if (current(value)) setBusy(""); }
  }
  function runner(_value: number) { return execution.flow; }
  async function prepare(value: number) {
    setPrepared(undefined);
    const papers: Row[] = [];
    for (const id of chosen) {
      if (metadataOnly.includes(id)) { papers.push({ paperId: id, metadataOnly: true }); continue; }
      const attachment = await host.pickAttachment(id, "用于组会汇报");
      if (!current(value) || latestDisabled.current) return;
      if (!attachment) throw Error(`尚未选定“${paperTitle(allPapers.find(paper => paperId(paper) === id) || { id })}”的 PDF，本次阅读计划没有创建。可重新选择附件，或明确勾选仅读取题录与摘要。`);
      papers.push(attachment);
    }
    const result = await runner(value).prepare({ skillId: skill.id, papers, projectId: projectId || undefined, focus: focus.trim() });
    if (current(value) && !latestDisabled.current) { setPrepared(result); setRun(undefined); }
  }
  async function start(value: number) {
    if (!prepared) throw Error("请先查看资料并确认执行 Agent。");
    const routes = await refreshRoutes(); if (!routes || !current(value) || latestDisabled.current) return;
    const option = routes.find(item => item.route.kind === "agent");
    if (!option?.ready) throw Error(option?.reason || "Agent 尚未连接，请先检查连接。");
    const problem = generationChoiceProblem(option, generation); if (problem) throw Error(problem);
    const flow = runner(value), saved = await flow.start(prepared, { id: crypto.randomUUID(), route: option.route, cwd: cwd.trim() || undefined, generation });
    if (current(value)) { setRun(saved); setView("progress"); }
    const completed = await flow.execute(saved.id);
    if (current(value)) await refresh(value);
    if (current(value) && completed?.report) setView("report");
  }
  async function openHistory(value: number, id: string) { const saved = savedJournalClub(await core("journal-club.run.get", { id }), workspaceId, id); if (current(value)) { setRun(saved); setPrepared(journalClubHistoryPlan(saved)); setView(saved.report ? "report" : "progress"); } }
  async function retryStep(value: number, stepId: string) {
    if (!run) return;
    const flow = runner(value);
    await flow.retry(run.id, stepId, run.revision, { resumeCancelled: run.state === "cancelled", resultUnknownConfirmed: true });
    const completed = await flow.execute(run.id);
    await refresh(value);
    if (current(value) && completed?.report) setView("report");
  }
  async function recoverReport(value: number) {
    if (!run) return;
    await runner(value).recoverReport(run.id, run.revision);
    await refresh(value);
    if (current(value)) host.notice("已保存汇报的采用登记已核对完成。");
  }
  const visiblePapers = allPapers.filter(paper => !search.trim() || paperTitle(paper).toLowerCase().includes(search.trim().toLowerCase()));
  const problem = generationChoiceProblem(agentOption, generation);
  const reportProjectId = run ? run.request?.projectId : projectId;
  const reportPaperIds = run ? (run.request?.papers || []).map((paper: Row) => paper.paperId) : chosen;

  return <section ref={rendered} className="journal-club-workspace" aria-label="组会汇报工作流" data-run-id={run?.id}>
    <div className="journal-club-heading"><h3>{run?.reviewedReport?.title || run?.report?.title || "组会汇报"}</h3>{run && <span role="status">{journalClubStateLabel(run.executionState || run.state)}</span>}<button disabled={locked || !chosen.length && !run} onClick={() => void host.openAgentTask(researchArtifactTask(workspaceId, { module: "journal-club", objectId: run?.id || "journal-club-plan", ...(reportProjectId ? { projectId: reportProjectId } : {}) }, run?.report ? "组会汇报 · 讨论与完善" : "组会汇报 · 结构与重点", { run, prepared, chosen: reportPaperIds, focus, projectId: reportProjectId, skill }, "与用户调整组会汇报的结构、重点、表述和图片用途。保留实际阅读覆盖与来源；区分原文图片、生成或重绘的示意和已有项目结果。只建议已保存成果的改进，不修改原报告、图片或执行记录；批量阅读与正式生成由汇报工作流执行。", { question: focus || undefined, scope: { kind: "papers", items: reportPaperIds }, cwd: cwd.trim() || undefined })).catch(failure => setError(errorText(failure)))}>与 Agent 调整汇报</button><ActionMenu label="组会更多操作" iconOnly disabled={locked} actions={[{ id: "new", label: "新建另一份汇报", run: () => { setRun(undefined); setPrepared(undefined); setView("prepare"); } }, { id: "history", label: "汇报历史", run: () => setView("review") }]} /></div>
    <Tabs label="组会对象页面" active={view} onChange={setView} items={[{ id: "prepare", label: "资料与计划" }, { id: "report", label: "汇报文字" }, { id: "figures", label: "图片与用途" }, { id: "progress", label: "步骤与覆盖" }, { id: "review", label: "审核与历史" }]} />
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {routeError && <p className="error" role="alert">{routeError}</p>}
    {run && ["interrupted", "needs-attention"].includes(run.executionState || run.state) && <p role="status">上次执行的结果待核对。请在“步骤与覆盖”核对原结果或重试保存；原请求、旧尝试和已保存正文保留。</p>}
    {run && run.sourceChanges?.length > 0 && <div role="status"><p>资料或输入版本已变化，受影响步骤需要重新准备。</p><ul>{run.sourceChanges.map((change: Row, index: number) => <li key={index}>{change.paperId || "本任务输入"} · {change.reason} · {(change.stepIds || []).join("、")}</li>)}</ul><button disabled={locked || run.active !== false} onClick={() => void operate("重新准备变化资料", async value => { await runner(value).reprepare(run.id, run.revision, run.state === "cancelled"); await refresh(value); })}>只重新准备变化资料与依赖步骤</button></div>}
    <section hidden={view !== "prepare"}><p>逐篇阅读所选文献，再整合汇报文字与有来源的图片候选。</p><section className="journal-club-selection" aria-label="选择文献与本次要求"><h4>选择文献与本次要求 · {chosen.length} 篇</h4>
      <label>检索文献<input value={search} disabled={locked} onChange={event => setSearch(event.target.value)} /></label>
      <div className="journal-club-paper-list" aria-label="汇报文献选择">{visiblePapers.map(paper => { const id = paperId(paper), title = paperTitle(paper); return <div key={id}><label><input type="checkbox" checked={chosen.includes(id)} disabled={locked} onChange={event => { setChosen(previous => event.target.checked ? [...previous, id] : previous.filter(value => value !== id)); setPrepared(undefined); }} />{title}</label>{chosen.includes(id) && <label className="journal-club-abstract-choice"><input type="checkbox" checked={metadataOnly.includes(id)} disabled={locked} onChange={event => { setMetadataOnly(previous => event.target.checked ? [...previous, id] : previous.filter(value => value !== id)); setPrepared(undefined); }} />仅读取题录与摘要 · {title}</label>}</div>; })}{!visiblePapers.length && <p>没有匹配的文献。可先在文献库选择或导入文献。</p>}</div>
      <label>关联科研项目<select value={projectId} disabled={locked} onChange={event => { setProjectId(event.target.value); setPrepared(undefined); }}><option value="">仅使用所选文献</option>{projects.map(project => <option key={project.id} value={project.id}>{project.name || project.id}</option>)}</select></label>
      <label>汇报重点<textarea rows={3} value={focus} disabled={locked} onChange={event => { setFocus(event.target.value); setPrepared(undefined); }} /></label>
      <PathField label="本次临时工作目录" value={cwd} onChange={setCwd} optional disabled={locked} placeholder="留空继承项目或全局目录" />
      <GenerationChoice option={agentOption} value={generation} onChange={setGeneration} disabled={locked} compact />
      <div className="toolbar"><button disabled={locked || !chosen.length || skill.enabled === false || skill.validation?.ok === false} onClick={() => void operate("准备资料", prepare)}>查看阅读计划与来源</button><button disabled={locked || !prepared?.canRun || !agentOption?.ready || Boolean(problem)} onClick={() => void operate("生成汇报", start)}>开始生成汇报</button></div>
    </section>
    {prepared && <details open aria-label="组会阅读计划"><summary>本次阅读计划 · {prepared.papers.length} 篇 · {prepared.steps.length} 步</summary><p>Skill：{prepared.skill.name || skill.name} · v{prepared.skill.revision}。下面是准备的资料范围，实际发送和完成情况记录在各步骤。</p>{prepared.papers.map(paper => <div key={`${paper.paperId}-${paper.attachmentKey}`}><strong>{paper.title || paper.paperId}</strong><p>{paper.level === "metadata-abstract" ? "仅摘要" : paper.level?.startsWith("fulltext") ? "已准备正文" : "正文不可用"}</p><ul>{(paper.sections || []).map((section: Row) => <li key={section.id || section.sectionId}>{section.heading || section.title || section.id} · {section.characters || section.totalCharacters || 0} 字符{section.complete === false ? " · 部分读取" : ""}</li>)}</ul></div>)}{prepared.issues?.length > 0 && <ul>{prepared.issues.map((issue, index) => <li key={index}>{typeof issue === "string" ? issue : issue.message || issue.reason || "部分资料未能读取"}</li>)}</ul>}</details>}
    </section>
    {run && <><section hidden={view !== "progress"}><div className="toolbar"><button disabled={locked || run.active === true || ["completed", "cancelled"].includes(run.state) || run.steps.some(step => step.state === "cancelled")} onClick={() => void operate("继续汇报", async value => { const completed = await runner(value).execute(run.id, true); await refresh(value); if (current(value) && completed?.report) setView("report"); })}>{run.steps.some(step => step.state === "failed") ? "跳过已知失败，继续其余步骤" : "继续未完成步骤"}</button><button disabled={locked} onClick={() => void operate("核对任务状态", value => openHistory(value, run.id))}>核对任务状态</button>{executionState.runningRunId === run.id ? <button onClick={() => void workflow.current.cancel(run.id).catch(failure => setError(errorText(failure)))}>停止后续步骤</button> : null}</div>
      {run.recoveryBudget && <p>任务准备输入预算：已登记尝试 {run.recoveryBudget.reservedAttempts} / {run.recoveryBudget.maxAttempts}，累计准备 {run.recoveryBudget.preparedInputCharacters} / {run.recoveryBudget.maxPreparedInputCharacters} Unicode 字符。实际 Token 与费用未取得时保持未知。</p>}
      <ol className="journal-club-steps" aria-label="逐篇阅读与整合进度">{run.steps.map(step => <li key={step.id}>
        <strong>{step.kind === "synthesis" ? "综合汇报" : step.title || `阅读 ${step.paperId || "文献"}`}</strong><span>{journalClubStateLabel(step.active === true || Boolean(executionState.activeModelRunId) && executionState.activeModelRunId === step.modelRunId ? "active" : step.state)}</span>
        <p>{journalClubRecoveryAction(executionState.activeModelRunId && executionState.activeModelRunId === step.modelRunId ? { ...step, active: true } : step, run)}</p>
        {step.coverage && <p>{journalClubCoverageText(step.coverage)}</p>}{step.error && <p className="error" role="alert">{errorText(step.error)}</p>}
        {step.resultText && <details><summary>本步骤已保存结果</summary><Markdown text={step.resultText} onLink={host.openLink} /></details>}
        {["failed", "cancelled"].includes(step.state || "") && <button disabled={locked || step.active === true} onClick={() => void operate("重试步骤并继续", value => retryStep(value, step.id))}>重试此步骤并继续</button>}
        {step.modelRunId && ["claimed", "needs-attention"].includes(step.state || "") && <div><button disabled={locked || step.active === true} onClick={() => void operate("核对原结果", async value => { await runner(value).recoverSaved(run.id, step.id); await refresh(value); })}>只重试保存 / 核对原结果</button>
          {step.active === null && <div><p>请先确认原执行程序已结束。此操作只保存已有结果包，不启动新模型尝试。</p><button disabled={locked} onClick={() => void operate("确认旧结果保存", async value => { await runner(value).recoverSaved(run.id, step.id, true); await refresh(value); })}>确认原执行已结束，仅保存原结果</button></div>}
          {step.active === false && step.nextAction === "needs-attention" && <button disabled={locked} onClick={() => void operate("重试步骤并继续", value => retryStep(value, step.id))}>确认结果无法恢复，运行新尝试</button>}
        </div>}
        {step.unconfirmedToolCalls > 0 && <div><p>{step.unconfirmedToolCalls} 次工具调用的原结果待核对。</p><button disabled={locked || step.active !== false} onClick={() => void operate("核对工具结果", async value => { await runner(value).reconcileTools(run.id, step.id); await refresh(value); })}>核对未确认工具结果</button></div>}
        <details><summary>步骤身份与尝试记录</summary><p>步骤：{step.id} · 当前模型尝试：{step.modelRunId || "尚未创建"} · 尝试 {step.attempt || 1}</p>
          {step.checkpoint && <p>输入指纹：{step.checkpoint.inputFingerprint || "未取得"} · 来源指纹：{step.checkpoint.sourceFingerprint || "未取得"} · 结果指纹：{step.checkpoint.resultFingerprint || "未取得"}</p>}
          {(step.attempts || []).map((attempt: Row, index: number) => <p key={attempt.modelRunId || index}>旧尝试 {attempt.attempt || index + 1} · {attempt.modelRunId || attempt.id} · {journalClubStateLabel(attempt.state)}{attempt.error ? ` · ${errorText(attempt.error)}` : ""}</p>)}
        </details>
      </li>)}</ol>
      {run.steps.some(step => step.state === "failed") && <p role="status">失败步骤和原回答已保留。确认重试选定的失败步骤后继续执行，已经完成的步骤复用原结果。</p>}
      {run.coverage && <section aria-label="实际阅读与发送覆盖"><h4>实际阅读与发送覆盖</h4>{(Array.isArray(run.coverage.papers) ? run.coverage.papers : []).map((coverage: Row) => <p key={coverage.paperId}><strong>{coverage.title || coverage.paperId}</strong> · {journalClubCoverageText(coverage)}</p>)}{run.coverage.synthesis && <div aria-label="综合步骤实际发送覆盖"><p><strong>综合汇报步骤</strong> · {journalClubCoverageText(run.coverage.synthesis)}</p><p>已保存阅读记录截取：{typeof run.coverage.synthesis.readingRecordOmittedCharacters === "number" ? `${run.coverage.synthesis.readingRecordOmittedCharacters} 字符未纳入综合请求` : "尚未确认本次综合请求"}。综合步骤的原文发送范围与逐篇阅读分别记录。</p></div>}{run.coverage.partial && <p role="status">本汇报资料覆盖不完整；已保存正文和缺口保留。</p>}</section>}
      </section><section hidden={view !== "report"}>{run.report && <JournalClubReport run={run} prepared={prepared} host={host} disabled={locked} onRunChange={setRun} onSavingChange={saving => changeSaving("operation", saving)} onRecover={() => operate("恢复成果登记", recoverReport)} onExport={onExport ? exportReport : undefined} onError={failure => setError(errorText(failure))} />}{!run.report && <p>本汇报尚未保存完整文字，请在步骤页查看实际进度。</p>}
        {(run.reportHistory || []).map((previous: Row, index: number) => <details key={index}><summary>旧输入成果 {index + 1} · 保留供核对</summary><Markdown text={previous.reviewedReport?.text || previous.report?.text || "原成果正文保留在历史任务记录中。"} onLink={host.openLink} /></details>)}
      </section>
    </>}
    {!run && ["report", "progress"].includes(view) && <p>请先准备资料或打开一份已保存汇报。</p>}
    <section hidden={view !== "figures"}>{(prepared || run) ? <JournalClubFigures workspaceId={workspaceId} host={host} prepared={prepared} run={run} disabled={locked} onSavingChange={saving => changeSaving("figures", saving)} onRunChange={setRun} /> : <p>准备资料后可查看真实图片候选与用途。</p>}</section>
    {visibleBusy && <p role="status">{visibleBusy}…</p>}
    <section hidden={view !== "review"}><AgentObjectReview host={host} origin={{ module: "journal-club", objectId: run?.id || "journal-club-plan" }} disabled={locked} onSavingChange={saving => { setAgentSaving(saving); changeSaving("agent", saving); }} onSaved={async record => { if (run && record.id === run.id && getWorkspaceIdentity() === workspaceId) { setRun(savedJournalClub(record, workspaceId, run.id)); await refresh(ticket.current); } }} /><details><summary>汇报历史 · {history.length}</summary><ul>{history.map(item => <li key={item.id}><button disabled={locked} onClick={() => void operate("读取历史", value => openHistory(value, item.id))}>{item.title || item.focus || "组会汇报"} · {journalClubStateLabel(item.state)}{item.updatedAt ? ` · ${new Date(item.updatedAt).toLocaleString("zh-CN")}` : ""}</button></li>)}</ul></details></section>
  </section>;
}
