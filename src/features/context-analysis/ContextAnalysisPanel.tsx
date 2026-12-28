import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { GenerationConfig, ModelRouteOption, ModelRunOrigin, WorkbenchHost } from "../../shared/contracts";
import { Markdown } from "../notes/Markdown";
import { GenerationRecord } from "../agents/ReadingSessionBar";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import GenerationChoice from "../settings/GenerationChoice";
import { generationChoiceProblem } from "../settings/generation-model";
import { analysisCoverageSummary, analysisCoverageText, analysisItems, analysisReferenceLabels, analysisRun, analysisSource, analysisStateLabel, analysisStepReferences, sameAnalysisScope, sentAnalysisReferences, unresolvedAnalysisTextReferences, type AnalysisPrepared, type AnalysisRun, type AnalysisStep } from "./context-analysis-model";
import { createContextAnalysisWorkflow } from "./context-analysis-workflow";
import "./context-analysis.css";

export type ContextAnalysisPanelProps = {
  host: WorkbenchHost; workspaceId: string; input?: Row; inputProblem?: string; origin: ModelRunOrigin;
  disabled?: boolean; cwd?: string; generation?: GenerationConfig; onSavingChange?: (saving: boolean) => void;
  onBusyChange?: (busy: boolean) => void; compact?: boolean;
};
const levelLabels: Record<string, string> = { "fulltext-mineru": "MinerU 原文提取", "fulltext-pdf-text": "PDF 文本提取", "metadata-abstract": "仅题录与摘要", "user-selection": "用户选区", "local-user-content": "本地用户内容", "saved-discussion": "保存的讨论", excluded: "已排除", none: "未取得正文" };
const sourceName = (source: Row) => source.title || source.paperTitle || source.heading || source.sourceKey || source.paperId || "资料来源";

function SourcePassage({ item, host }: { item: Row; host: WorkbenchHost }) {
  item = { ...item.sourceReference, ...item, locator: item.locator || item.sourceReference?.locator };
  const verifiedPage = item.pageLinkable === true && Number.isInteger(item.page) && item.page > 0;
  return <article data-analysis-reference={item.reference}>
    <strong>[{item.reference}] {item.section || item.heading || sourceName(item)}</strong>
    <p className="context-analysis-quote">{item.quote}</p>
    {item.sourceKind === "discussion" && <p>{item.locator?.role === "assistant" ? "历史 AI 回答" : "保存的讨论"}</p>}
    {["analysis-result", "saved-model-analysis"].includes(item.sourceKind) && <p>前序保存的分析结果，原文来源见对应阅读步骤。</p>}
    {item.locator?.relativePath && <p>文件：{item.locator.relativePath}{item.locator.lineStart ? ` · 第 ${item.locator.lineStart} 行` : ""}</p>}
    {item.paperId && item.attachmentKey ? <button onClick={() => host.openAttachment({ paperId: item.paperId, attachmentKey: item.attachmentKey }, verifiedPage ? { page: item.page, quote: item.quote } : undefined)}>
      {sourceName(item)} · {verifiedPage ? `PDF 物理第 ${item.page} 页` : "PDF 物理页未核验"}
    </button> : item.sourceKind === "note" && item.sourceId ? <button onClick={() => host.openNote(item.sourceId)}>打开来源笔记</button> : <p>{item.paperId ? "PDF 物理页未核验" : "本地资料，无 PDF 页码"}</p>}
  </article>;
}

export default function ContextAnalysisPanel({ host, workspaceId, input, inputProblem, origin, disabled = false, cwd = "", generation, onSavingChange, onBusyChange, compact = false }: ContextAnalysisPanelProps) {
  const [prepared, setPrepared] = useState<AnalysisPrepared>(), [run, setRun] = useState<AnalysisRun>(), [history, setHistory] = useState<Row[]>([]);
  const [agentOption, setAgentOption] = useState<ModelRouteOption>(), [localGeneration, setLocalGeneration] = useState<GenerationConfig>({});
  const [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState(), [routeError, setRouteError] = useState("");
  const section = useRef<HTMLElement>(null), live = useRef(false), ticket = useRef(0), active = useRef(0);
  const routeRefresh = useRef(0);
  const identity = JSON.stringify([workspaceId, origin.module, origin.objectId || "", origin.projectId || ""]);
  const inputKey = JSON.stringify([identity, input || null]);
  const latest = useRef({ identity, inputKey, disabled, onSavingChange, onBusyChange });
  latest.current = { identity, inputKey, disabled, onSavingChange, onBusyChange };
  const counts = useRef({ operation: 0, workflow: 0 });
  const flow = useRef<ReturnType<typeof createContextAnalysisWorkflow> | undefined>(undefined);
  const config = generation || localGeneration, locked = disabled || Boolean(busy);
  const current = (value: number, scope = false) => live.current && ticket.current === value && latest.current.identity === identity && getWorkspaceIdentity() === workspaceId && (!scope || latest.current.inputKey === inputKey);
  const core = (op: string, args: Row = {}) => callInWorkspace(workspaceId, op, { workspaceId, ...args });
  function markSaving(source: keyof typeof counts.current, saving: boolean) {
    const before = Object.values(counts.current).some(count => count > 0);
    counts.current[source] = Math.max(0, counts.current[source] + (saving ? 1 : -1));
    const after = Object.values(counts.current).some(count => count > 0);
    if (before !== after) latest.current.onSavingChange?.(after);
  }
  async function refresh(value: number) {
    const response = await core("context-analysis.run.list", { origin, limit: 20 });
    if (current(value)) setHistory(entries(response));
  }
  useEffect(() => {
    live.current = true; const value = ++ticket.current;
    setPrepared(undefined); setRun(undefined); setHistory([]); setError("");
    void refresh(value).catch(failure => { if (current(value)) setError(errorText(failure)); });
    return () => { live.current = false; ticket.current++; void flow.current?.stopLocal().catch(() => {}); };
  }, [identity, host]);
  useEffect(() => {
    let alive = true;
    const load = async () => {
      const request = ++routeRefresh.current;
      const valid = () => alive && live.current && latest.current.identity === identity && getWorkspaceIdentity() === workspaceId && request === routeRefresh.current;
      try {
        const options = await host.models.routes();
        if (valid()) { setAgentOption(options.find(option => option.route.kind === "agent")); setRouteError(""); }
      } catch (failure) { if (valid()) setRouteError(errorText(failure)); }
    };
    setAgentOption(undefined);
    setRouteError("");
    void load();
    const changed = () => { void load(); };
    window.addEventListener("rwb-model-routes-changed", changed);
    return () => { alive = false; routeRefresh.current++; window.removeEventListener("rwb-model-routes-changed", changed); };
  }, [identity, host]);
  useEffect(() => { setPrepared(undefined); }, [inputKey]);
  async function operate(label: string, action: (value: number) => Promise<void>) {
    if (active.current || latest.current.disabled) return;
    const value = ++ticket.current; active.current = value; setBusy(label); setError("");
    latest.current.onBusyChange?.(true); markSaving("operation", true);
    try { await action(value); }
    catch (failure) { if (current(value)) setError(errorText(failure)); }
    finally { markSaving("operation", false); if (active.current === value) { active.current = 0; latest.current.onBusyChange?.(false); if (live.current) setBusy(""); } }
  }
  function runner(value: number, scope = false) {
    const instance = createContextAnalysisWorkflow({ workspaceId, call: core, models: host.models, isCurrent: () => current(value, scope) && !latest.current.disabled, onSaving: saving => markSaving("workflow", saving), onRun: saved => { if (current(value, scope)) setRun(saved); } });
    flow.current = instance; return instance;
  }
  async function preview(value: number) {
    if (!input?.scope || !input.question?.trim()) throw Error(inputProblem || "请输入问题并选择本次资料范围。");
    const result = await runner(value, true).prepare(input);
    if (current(value, true) && !latest.current.disabled) { setPrepared(result); setRun(undefined); }
  }
  async function start(value: number) {
    if (!prepared || !input || prepared.question !== input.question.trim() || !sameAnalysisScope(prepared.scope, input.scope)) throw Error("资料范围或问题已改变，请重新查看分批计划。");
    const routeRequest = ++routeRefresh.current;
    const options = await host.models.routes(); if (!current(value, true) || latest.current.disabled) return;
    const option = options.find(item => item.route.kind === "agent"); if (routeRequest === routeRefresh.current) setAgentOption(option);
    if (!option?.ready) throw Error(option?.reason || "Agent 尚未连接，请先检查连接。");
    const problem = generationChoiceProblem(option, config); if (problem) throw Error(problem);
    const instance = runner(value, true), saved = await instance.start(prepared, { id: `context-analysis-${crypto.randomUUID()}`, origin, route: option.route, cwd: cwd.trim() || undefined, generation: config });
    if (!current(value, true)) return;
    await instance.execute(saved.id); await refresh(value);
  }
  async function openHistory(value: number, id: string) {
    const saved = analysisRun(await core("context-analysis.run.get", { id }), workspaceId, id);
    if (saved.origin.module !== origin.module || (origin.objectId && saved.origin.objectId !== origin.objectId) || (origin.projectId && saved.origin.projectId !== origin.projectId)) throw Error("此历史记录不属于当前资料入口，原记录已保留。");
    if (current(value)) { setRun(saved); setPrepared(undefined); }
  }
  function reveal(reference: string) {
    const element = Array.from(section.current?.querySelectorAll<HTMLElement>("[data-analysis-reference]") || []).find(item => item.dataset.analysisReference === reference);
    if (!element) { host.notice("此引用尚未定位到已保存的来源片段。"); return; }
    for (let parent = element.parentElement; parent; parent = parent.parentElement) if (parent instanceof HTMLDetailsElement) parent.open = true;
    element.scrollIntoView({ block: "nearest" });
  }
  function resultText(text: string, references: string[]) { return text.replace(/\[([A-Za-z0-9_-]+)\](?!\()/g, (whole, ref) => references.includes(ref) ? `[${ref}](rwb://analysis-source/${ref})` : whole); }
  function resultLink(href: string) { if (href.startsWith("rwb://analysis-source/")) reveal(href.slice("rwb://analysis-source/".length)); else host.openLink(href); }
  const planSteps = prepared?.steps || run?.steps || [], sources = prepared?.sources || run?.sources || run?.prepared?.sources || [];
  const problem = generationChoiceProblem(agentOption, config);
  const finalSources = run ? analysisReferenceLabels(run, run.result?.sourceReferences) : { references: [], unresolved: 0 };
  const readSources = run ? analysisReferenceLabels(run, run.result?.readingSourceReferences) : { references: [], unresolved: 0 };
  const synthesis = run?.steps.find(step => step.kind === "synthesis" && step.modelRunId === run.result?.sourceModelRunId);
  const finalLinks = [...new Set([...finalSources.references, ...(synthesis ? sentAnalysisReferences(synthesis) : [])])];
  const unresolvedFinalText = unresolvedAnalysisTextReferences(run?.result?.text || "", finalLinks);
  return <section className="context-analysis-panel" data-compact={compact || undefined} aria-label="分阶段阅读与分析" ref={section}>
    <div className="context-analysis-content">
      {!compact && <h3>分阶段阅读与分析{run ? ` · ${analysisStateLabel(run.state)}` : ""}</h3>}
      {inputProblem && <p role="status">{inputProblem}</p>}{error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
      {routeError && <p role="alert" className="error">{routeError}</p>}
      {!generation && <GenerationChoice option={agentOption} value={localGeneration} onChange={setLocalGeneration} disabled={locked} compact />}
      <div className="toolbar"><button disabled={locked || !input?.scope || !input.question?.trim()} onClick={() => void operate("查看分批计划", preview)}>查看分批计划与来源</button><button disabled={locked || !prepared?.canRun || !agentOption?.ready || Boolean(problem)} onClick={() => void operate("分阶段分析", start)}>开始分阶段分析</button>{busy && <span role="status">{busy}…</span>}</div>
      {(prepared || run) && <section aria-label="分阶段资料计划"><h4>来源与分批计划 · {sources.length} 个来源 · {planSteps.length} 步</h4><p>{prepared?.question || run?.request.question}</p>
        <ul>{sources.map((source: Row, index: number) => <li key={source.sourceKey || `${source.paperId}-${index}`}><strong>{sourceName(source)}</strong> · {levelLabels[source.level] || source.level || "已准备资料"}{source.reason && <p>{source.reason}</p>}{(source.truncated || source.omittedCharacters > 0) && <p>部分读取，缺口保留。</p>}</li>)}</ul>
        <ol>{planSteps.map((step: AnalysisStep) => <li key={step.id}>{step.purpose || step.title || (step.kind === "read" ? "分批阅读" : "综合前序结果")} · {step.kind !== "read" ? "使用前序保存的分析与实际引用" : `${Array.isArray(step.context?.items) ? step.context.items.length : 0} 个来源片段`}</li>)}</ol>
        {(prepared?.issues || run?.issues || []).map((issue: Row | string, index: number) => <p key={index} role="status">{typeof issue === "string" ? issue : issue.message || issue.reason || "部分资料未能读取"}</p>)}
        <details aria-label="高级读取详情"><summary>高级读取详情</summary>{Number.isSafeInteger(prepared?.request?.maxStepCharacters || run?.request.maxStepCharacters) && <p>每个阅读步骤最多 {prepared?.request?.maxStepCharacters || run?.request.maxStepCharacters} 字符；较长资料按顺序分批读取。</p>}{sources.map((source: Row, index: number) => typeof source.plannedCharacters === "number" && <p key={source.sourceKey || index}>{sourceName(source)} · 计划读取 {source.plannedCharacters} / {source.totalCharacters ?? "未知"} 字符{typeof source.omittedCharacters === "number" ? ` · 未纳入计划 ${source.omittedCharacters} 字符` : ""}</p>)}{run && <><p>整体 · {analysisCoverageText(run.coverage)}</p>{run.steps.map(step => <p key={step.id}>{step.purpose} · {analysisCoverageText(step.coverage)}</p>)}{run.coverage?.synthesis && <p>最终综合 · {analysisCoverageText(run.coverage.synthesis)}{typeof run.coverage.synthesis.readingRecordOmittedCharacters === "number" ? ` · 前序结果有 ${run.coverage.synthesis.readingRecordOmittedCharacters} 字符未提供给综合` : ""}</p>}</>}</details>
        <details><summary>查看计划中准备的原文</summary>{analysisItems(planSteps).map((item, index) => <SourcePassage key={`${item.reference}-${index}`} item={item} host={host} />)}</details>
      </section>}
      {run && <><div className="toolbar"><button disabled={locked || ["completed", "cancelled", "needs-attention"].includes(run.state) || !run.steps.some(step => !["completed", "failed", "cancelled"].includes(step.state || "ready"))} onClick={() => void operate("继续分阶段分析", async value => { await runner(value).execute(run.id); await refresh(value); })}>继续未完成步骤</button><button disabled={disabled || ["completed", "cancelled"].includes(run.state)} onClick={() => {
          if (busy && flow.current) void flow.current.cancel(run.id).catch(failure => setError(errorText(failure)));
          else void operate("停止后续步骤", async value => { await runner(value).cancel(run.id); await refresh(value); });
        }}>停止后续步骤</button><button disabled={locked} onClick={() => { setRun(undefined); setPrepared(undefined); }}>准备另一项分析</button></div>
        <p>本次分析保存在本模块。各步骤的原模型任务与实际来源保留；打开结果不会接续或改写原阅读会话。</p>
        <ol className="context-analysis-steps" aria-label="分阶段分析进度">{run.steps.map(step => <li key={step.id}><strong>{step.purpose || step.title || (step.kind === "synthesis" ? "最终综合" : "分批阅读")}</strong><span>{analysisStateLabel(step.state)}</span>
          <p>{analysisCoverageSummary(step.coverage)}</p>{step.error && <p className="error">{errorText(step.error)}</p>}
          {(step.requestFingerprint || step.sourceModelRunId) && <SavedModelRunActivity models={host.models} requestId={step.modelRunId} workspaceId={workspaceId} module={run.origin.module} objectId={run.id} title="本步骤执行过程" live={locked && ["claimed", "running"].includes(step.state || "")} />}
          {Array.isArray(step.attempts) && step.attempts.some((attempt: Row) => attempt.modelRunId && (attempt.requestFingerprint || attempt.sourceModelRunId)) && <details><summary>此前步骤尝试的执行过程</summary>{step.attempts.filter((attempt: Row) => attempt.modelRunId && (attempt.requestFingerprint || attempt.sourceModelRunId)).map((attempt: Row) => <SavedModelRunActivity key={attempt.modelRunId} models={host.models} requestId={attempt.modelRunId} workspaceId={workspaceId} module={run.origin.module} objectId={run.id} title={`第 ${attempt.attempt || "历史"} 次尝试`} />)}</details>}
          {step.resultText && <details open><summary>已保存的步骤结果</summary><GenerationRecord audit={step.generation} /><Markdown text={resultText(step.resultText, analysisStepReferences(run, step))} onLink={resultLink} /></details>}
          {step.resultText && unresolvedAnalysisTextReferences(step.resultText, analysisStepReferences(run, step)).length > 0 && <p role="status">正文中的引用 {unresolvedAnalysisTextReferences(step.resultText, analysisStepReferences(run, step)).join("、")} 未能定位到本次保存的来源。</p>}
          {step.evidenceReceipt && <p>实际送达的引用：{sentAnalysisReferences(step).join("、") || "回执未列出引用"}</p>}
          {step.evidenceReceipt?.readingBudget?.omittedReferences?.length > 0 && <p>本步骤未发送的引用：{step.evidenceReceipt?.readingBudget?.omittedReferences?.join("、")}</p>}
          {step.evidenceReceipt?.readingBudget?.omittedPassageReferences?.length > 0 && <p>本步骤部分截取的引用：{step.evidenceReceipt?.readingBudget?.omittedPassageReferences?.join("、")}</p>}
          {step.modelRunId && ["claimed", "needs-attention"].includes(step.state || "") && <div><p>先核对本步骤的原结果和保存包。分析已停止时仍可恢复保存，后续步骤保持停止。</p><button disabled={locked} onClick={() => void operate("核对原结果", async value => { await runner(value).recoverSaved(run.id, step.id); await refresh(value); })}>只重试保存 / 核对原结果</button></div>}
          {["failed", "cancelled"].includes(step.state || "") && <button disabled={locked || run.state === "cancelled"} onClick={() => void operate("准备重试此步骤", async value => { await runner(value).retry(run.id, step.id); await refresh(value); })}>确认重新执行此步骤</button>}
        </li>)}</ol>
        <section aria-label="分阶段实际覆盖"><h4>实际阅读与综合覆盖</h4><p>{analysisCoverageSummary(run.coverage)}</p>{(run.coverage?.sources || run.coverage?.papers || []).map((coverage: Row, index: number) => <p key={coverage.sourceKey || `${coverage.paperId}-${index}`}>{sourceName(coverage)} · {analysisCoverageSummary(coverage)}</p>)}{run.coverage?.synthesis && <p>最终综合 · {analysisCoverageSummary(run.coverage.synthesis)}</p>}</section>
        {["partial", "failed", "needs-attention", "cancelled"].includes(run.state) && <p role="status">{run.state === "needs-attention" ? "原模型任务终态尚未确认，先核对原结果；本模块不会自动重复生成。" : run.state === "cancelled" ? "后续步骤已停止，已保存结果和来源仍可查看。" : "本分析部分完成或有失败步骤，已保存结果与读取缺口保留。"}</p>}
        {run.result?.text && <section aria-label="分阶段综合结果"><h4>综合结果</h4><Markdown text={resultText(run.result.text, finalLinks)} onLink={resultLink} /><p>综合采用的完整原文来源引用：{finalSources.references.join("、") || "未取得可确认的完整原文引用"}</p>{finalSources.unresolved > 0 && <p>有 {finalSources.unresolved} 条综合来源尚未定位到保存的原文片段。</p>}{finalSources.references.map(reference => { const item = analysisSource(run, reference)!; return <button key={reference} onClick={() => reveal(reference)}>[{reference}] {sourceName(item)}</button>; })}<p>前序已完整读取的原文来源引用：{readSources.references.join("、") || "未取得可确认的完整原文引用"}</p>{readSources.unresolved > 0 && <p>有 {readSources.unresolved} 条阅读来源尚未定位到保存的原文片段。</p>}{readSources.references.some(reference => !finalSources.references.includes(reference)) && <p>前序已读取但未完整提供给最终综合：{readSources.references.filter(reference => !finalSources.references.includes(reference)).join("、")}</p>}</section>}
      </>}
      {unresolvedFinalText.length > 0 && <p role="status">综合正文中的引用 {unresolvedFinalText.join("、")} 未能定位到本次保存的来源。</p>}
      <details><summary>分阶段分析历史 · {history.length}</summary><ul>{history.map(item => <li key={item.id}><button disabled={locked} onClick={() => void operate("读取分析历史", value => openHistory(value, item.id))}>{item.question || item.title || "分阶段分析"} · {analysisStateLabel(item.state)}{item.updatedAt ? ` · ${new Date(item.updatedAt).toLocaleString("zh-CN")}` : ""}</button></li>)}</ul></details>
    </div>
  </section>;
}
