import { useEffect, useRef, useState } from "react";
import { call as coreCall, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { Button, EmptyState, ErrorState, Icon, Progress, StatusIndicator } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import AgentObjectReview from "../agents/AgentObjectReview";
import { researchArtifactTask } from "../agents/research-agent-tasks";
import type { CoreCall } from "../research/types.ts";
import {
  attemptRows,
  candidateOrigin,
  clampBudget,
  coverageNotes,
  defaultBudget,
  editedPlan,
  executedRounds,
  filterCandidates,
  isIterative,
  nextStepText,
  openRunActions,
  parsePlan,
  planMethodLabel,
  planPrompt,
  planQueryText,
  resumeDiscovery,
  roundSummary,
  runDiscovery,
  runKind,
  runStates,
  singleWindowDays,
  tierLabel,
  type Budget,
  type CandidateFilter,
  type DiscoveryView,
  type Plan,
} from "./discovery-run.ts";
import "./discovery.css";
import ResearchRoleWorkspace from "../research-roles/ResearchRoleWorkspace";

type Props = {
  externalNavigation?: boolean;
  selectedRoleId?: string;
  onRolesChange?: (roles: Row[]) => void;
  onRoleChange?: (id: string) => void;
  onRoleLockedChange?: (locked: boolean) => void;
  initialRoleRunId?: string;
  roleRunRequestId?: number;
  /** The research question; kept by the shell so it survives switching views. */
  query: string;
  onQuery: (value: string) => void;
  /** Model access for decomposing the question, opening papers and settings. */
  host?: WorkbenchHost;
  /** Open a candidate. Without `host`, this is the only way to look at one. */
  onSelectPaper?: (paper: Row) => void | Promise<void>;
  /** Adds a candidate to the workbench reading list. Defaults to a `triage.set`. */
  onReadingList?: (paper: Row) => void | Promise<void>;
  /** Shows the citations of a candidate in the research graph. */
  onGraph?: (paper: Row) => void | Promise<void>;
  /** Core access; defaults to the desktop bridge. */
  call?: CoreCall;
};

type Mode = "single" | "iterative";
/**
 * How the active run is followed: `single` and `watch` poll the run record (the work is
 * done by one Core call, or by a round started elsewhere); `iterative` drives the rounds.
 */
type Following = "single" | "iterative" | "watch";

function uniquePapers(papers: Row[]) {
  const seen = new Set<string>();
  return papers.filter((paper) => {
    const key =
      paper.id ||
      paper.doi?.toLowerCase().replace(/^https?:\/\/(dx\.)?doi\.org\//, "") ||
      `${paper.title}:${paper.year || ""}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}
function formatDate(value: string | undefined) {
  if (!value) return "时间未记录";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString("zh-CN");
}
const WINDOWS: Array<[number, string]> = [
  [0, "不限年份"],
  [365, "近 1 年"],
  [730, "近 2 年"],
  [1825, "近 5 年"],
  [3650, "近 10 年"],
];

/**
 * Literature discovery over OpenAlex and Crossref. A single pass searches the question and
 * up to three variants once. A multi-round run follows a plan of queries through several
 * rounds of keyword search and citation expansion; what is shown is what was executed.
 * Candidates are never imported into Zotero.
 */
export default function DiscoveryWorkspace(props: Props) {
  return <div className="discovery-role-workspace">
    <ResearchRoleWorkspace call={props.call || coreCall} host={props.host} initialRoleRunId={props.initialRoleRunId} roleRunRequestId={props.roleRunRequestId}
      externalNavigation={props.externalNavigation} selectedRoleId={props.selectedRoleId} onRolesChange={props.onRolesChange} onRoleChange={props.onRoleChange} onLockedChange={props.onRoleLockedChange} />
    <details className="discovery-legacy-tools">
      <summary>其他检索工具</summary>
      <LegacyDiscoveryWorkspace {...props} />
    </details>
  </div>;
}

function LegacyDiscoveryWorkspace({
  query,
  onQuery,
  host,
  onSelectPaper,
  onReadingList,
  onGraph,
  call = coreCall,
}: Props) {
  const [mode, setMode] = useState<Mode>("iterative");
  const [variants, setVariants] = useState("");
  const [days, setDays] = useState(1825);
  const [limit, setLimit] = useState(12);
  const [budget, setBudget] = useState<Budget>(defaultBudget);
  const [expandCitations, setExpandCitations] = useState(true);
  const [plan, setPlan] = useState<Plan>();
  const [planQuestion, setPlanQuestion] = useState("");
  const [planText, setPlanText] = useState("");
  const [planning, setPlanning] = useState("");
  const [history, setHistory] = useState<Row[]>([]);
  const [result, setResult] = useState<Row>();
  const [live, setLive] = useState<DiscoveryView>();
  const [activeRun, setActiveRun] = useState("");
  const [activeMode, setActiveMode] = useState<Following>("single");
  const [cancelPending, setCancelPending] = useState(false);
  const [error, setError] = useState("");
  const [actionId, setActionId] = useState("");
  const [visibleCount, setVisibleCount] = useState(40);
  const [filter, setFilter] = useState<CandidateFilter>({ tier: "all", origin: "all", library: "all", text: "" });
  const alive = useRef(true);
  const latestPlanDraft = useRef({ question: query.trim(), text: planText });
  latestPlanDraft.current = { question: query.trim(), text: planText };
  const generation = useRef(0);
  const stopRequested = useRef(false);
  /** The view was left while a run was going: the run is left waiting, not closed. */
  const abandoned = useRef(false);
  const running = Boolean(activeRun);

  async function reloadHistory(resume = false) {
    try {
      const rows = (((await call("discovery.history", { summary: true }))?.items || []) as Row[]).filter(item => item.mode !== "role");
      if (!alive.current) return;
      setHistory(rows);
      if (!resume) return;
      const latest = rows.find((item) => item.state === "running") || rows[0];
      if (!latest) return;
      const full = (await call("discovery.status", { runId: latest.runId })) as Row;
      if (!alive.current) return;
      show(full);
    } catch (failure) {
      if (alive.current) setError("读取检索历史：" + errorText(failure));
    }
  }
  /**
   * Shows a stored run. One that is executing right now (a single pass, or a round that was
   * started before the view was left) is followed until it stops. A multi-round run that
   * waits between rounds is never continued without the user asking for it.
   */
  function show(run: Row) {
    setResult(run);
    setLive(undefined);
    if (run.state === "running") {
      setActiveMode(isIterative(run) ? "watch" : "single");
      setActiveRun(String(run.runId));
    }
  }
  useEffect(() => {
    alive.current = true;
    abandoned.current = false;
    void reloadHistory(true);
    return () => {
      alive.current = false;
      // Leaving the view lets the round in flight finish; the run then waits and can be
      // continued from here later. It is not closed on the user's behalf.
      abandoned.current = true;
      stopRequested.current = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A run this view does not drive reports its progress through the run record.
  useEffect(() => {
    if (!activeRun || activeMode === "iterative") return;
    let disposed = false;
    let inFlight = false;
    const poll = async () => {
      if (disposed || inFlight) return;
      inFlight = true;
      try {
        const status = await call("discovery.status", { runId: activeRun });
        if (disposed) return;
        setResult(status);
        if (status.state !== "running") {
          setActiveRun("");
          setCancelPending(false);
          void reloadHistory();
        }
      } catch (failure) {
        // The run is inserted by the search command itself; the first poll may come too early.
        if (!disposed && !/不存在|未找到|无此|no rows|not found/i.test(errorText(failure)))
          setError("读取检索进度：" + errorText(failure));
      } finally {
        inFlight = false;
      }
    };
    const timer = setInterval(() => void poll(), 1200);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeRun, activeMode]);

  /* -------------------------------------------------------------------------- plan */

  function adoptPlan(next: Plan, question: string) {
    setPlan(next);
    setPlanQuestion(question);
    setPlanText(planQueryText(next));
  }
  async function rulePlan() {
    const question = query.trim();
    if (!question) return;
    setPlanning("rule");
    setError("");
    try {
      adoptPlan((await call("discovery.plan", { question })) as Plan, question);
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      if (alive.current) setPlanning("");
    }
  }
  async function modelPlan() {
    const question = query.trim();
    if (!question || !host) return;
    setPlanning("model");
    setError("");
    try {
      await host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "discovery", objectId: "discovery-planning" }, "文献发现 · 检索策略", { question, plan, days, limit, budget, expandCitations, variants }, planPrompt(question) + "\n先与用户讨论检索策略；准备采纳时按上述结构返回完整JSON。工作站只在用户明确载入并审核后采用关键词，不自动启动检索。", { question }));
    } catch (failure) {
      if (alive.current) setError("问题拆解：" + errorText(failure));
    } finally {
      if (alive.current) {
        setPlanning("");
      }
    }
  }
  async function loadAgentPlan() {
    if (!host || !query.trim() || running) return;
    setPlanning("load"); setError("");
    const workspaceId = getWorkspaceIdentity(), expectedQuestion = query.trim(), expectedPlanText = planText;
    try {
      const listed = await call("model.runs.list", { module: "discovery", objectId: "discovery-planning", limit: 20 });
      for (const item of listed.items || []) {
        const response = await call("model.runs.get", { id: item.id });
        const task = response.run?.request?.contextRecord?.agentTask;
        if (task?.question !== expectedQuestion || !response.run?.result?.text) continue;
        const parsed = parsePlan(response.run.result.text, response.run.result.model);
        if ("error" in parsed) continue;
        if (!alive.current || getWorkspaceIdentity() !== workspaceId || latestPlanDraft.current.question !== expectedQuestion || latestPlanDraft.current.text !== expectedPlanText) return;
        adoptPlan(parsed.plan, expectedQuestion); host.notice("Agent 的关键词建议已载入编辑区，请核对后再开始检索。"); return;
      }
      throw Error("没有找到当前问题可载入的结构化建议。请在侧栏让 Agent 按检索计划格式返回完整 JSON。");
    } catch (failure) { if (alive.current && getWorkspaceIdentity() === workspaceId) setError(errorText(failure)); }
    finally { if (alive.current) setPlanning(""); }
  }

  /* --------------------------------------------------------------------------- run */

  async function single() {
    const question = query.trim();
    if (!question || running) return;
    setError("");
    setCancelPending(false);
    setVisibleCount(40);
    setLive(undefined);
    const runId = "discovery-" + crypto.randomUUID();
    const ticket = ++generation.current;
    const queries = [...new Set(variants.split("\n").map((value) => value.trim()).filter(Boolean))].slice(0, 3);
    setResult({ runId, query: question, state: "running", stage: "准备检索", completedSources: 0, totalSources: (queries.length + 1) * 2, items: [] });
    setActiveMode("single");
    setActiveRun(runId);
    try {
      const output = await call("discovery.search", { runId, query: question, queries, windowDays: singleWindowDays(days), limit });
      if (!alive.current || ticket !== generation.current) return;
      setResult(output);
    } catch (failure) {
      if (!alive.current || ticket !== generation.current) return;
      setError(errorText(failure));
      setResult((previous) => ({ ...previous, state: "failed" }));
    } finally {
      if (alive.current && ticket === generation.current) {
        setActiveRun("");
        setCancelPending(false);
        void reloadHistory();
      }
    }
  }
  async function iterate(resume?: Row) {
    const question = query.trim();
    if ((!question && !resume) || running) return;
    setError("");
    setCancelPending(false);
    setVisibleCount(40);
    stopRequested.current = false;
    const ticket = ++generation.current;
    const runId = resume ? String(resume.runId) : "discovery-" + crypto.randomUUID();
    const current = planQuestion === question ? editedPlan(plan, planText) : undefined;
    const onUpdate = (view: DiscoveryView) => {
      if (alive.current && ticket === generation.current) setLive(view);
    };
    setLive({ runId, rounds: (resume?.rounds || []) as Row[], items: (resume?.items || []) as Row[], usage: resume?.usage || {}, next: resume?.next, executing: false });
    setResult(resume || { runId, mode: "iterative", query: question, state: "waiting", rounds: [], items: [] });
    setActiveMode("iterative");
    setActiveRun(runId);
    try {
      const finished = resume
        ? await resumeDiscovery(call, resume, { onUpdate, shouldStop: () => stopRequested.current, leaveOpen: () => abandoned.current })
        : await runDiscovery(call, {
            question,
            plan: current,
            budget: clampBudget(budget),
            windowDays: days || undefined,
            expandCitations,
            runId,
            onUpdate,
            shouldStop: () => stopRequested.current,
            leaveOpen: () => abandoned.current,
          });
      if (!alive.current || ticket !== generation.current) return;
      setResult(finished);
      if (finished.roundError) setError("这一轮没有完成：" + finished.roundError);
    } catch (failure) {
      if (alive.current && ticket === generation.current) setError(errorText(failure));
    } finally {
      if (alive.current && ticket === generation.current) {
        setLive(undefined);
        setActiveRun("");
        setCancelPending(false);
        void reloadHistory();
      }
    }
  }
  async function cancel() {
    if (!activeRun || cancelPending) return;
    setCancelPending(true);
    stopRequested.current = true;
    try {
      await call("discovery.cancel", { runId: activeRun });
    } catch (failure) {
      setError(errorText(failure));
      setCancelPending(false);
    }
  }
  async function openHistory(item: Row) {
    setError("");
    try {
      const full = (await call("discovery.status", { runId: item.runId })) as Row;
      if (!alive.current) return;
      show(full);
      onQuery(String(full.query || ""));
      setVisibleCount(40);
    } catch (failure) {
      setError("读取检索记录：" + errorText(failure));
    }
  }
  async function closeRun(run: Row) {
    setError("");
    try {
      setResult((await call("discovery.iterative.finish", { runId: run.runId })) as Row);
      void reloadHistory();
    } catch (failure) {
      setError(errorText(failure));
    }
  }
  async function paperAction(paper: Row, action: (paper: Row) => void | Promise<void>) {
    setActionId(String(paper.id || paper.doi || paper.title));
    setError("");
    try {
      await action(paper);
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      if (alive.current) setActionId("");
    }
  }
  const readLater =
    onReadingList ||
    (async (paper: Row) => {
      await call("triage.set", { paperId: paper.id, status: "To Read" });
      host?.notice("已加入工作站的待阅读清单（没有导入 Zotero）。");
    });
  const openPaper = (paper: Row) => (onSelectPaper ? onSelectPaper(paper) : host?.openPaper(String(paper.id)));

  /* ------------------------------------------------------------------------- render */

  const shownRun: Row | undefined = live
    ? { ...(result || {}), mode: "iterative", rounds: live.rounds, items: live.items, usage: live.usage, next: live.next }
    : result;
  const iterative = isIterative(shownRun);
  const state = running ? "running" : String(shownRun?.state || "");
  const allPapers = uniquePapers(((shownRun?.items || []) as Row[]));
  const papers = iterative ? filterCandidates(allPapers, filter) : allPapers;
  const attempts = iterative ? attemptRows(shownRun) : [];
  const notes = !running && iterative ? coverageNotes(shownRun) : [];
  const question = query.trim();
  const planStale = !!plan && planQuestion !== question;
  const planned = plan && !planStale ? editedPlan(plan, planText) : undefined;
  const limits = clampBudget(budget);
  const open = openRunActions(shownRun);
  const statusLabel = cancelPending
    ? "正在停止：当前请求结束后不再继续"
    : running
      ? live?.executing || activeMode === "watch"
        ? `正在执行第 ${executedRounds(shownRun) + 1} 轮`
        : String(shownRun?.stage || "正在检索")
      : runStates[state] || state || "状态未记录";

  return (
    <div className="section discovery-workspace">
      <div className="workspace-heading">
        <div>
          <div className="discovery-title">
            <h3>关键词与引用检索</h3>
            <HelpTip label="文献发现">在 OpenAlex 与 Crossref 中检索，保留每次请求的查询、来源与结果。候选只按题名与摘要筛选，不会导入 Zotero。</HelpTip>
          </div>
        </div>
        <Button small icon="history" onClick={() => void reloadHistory()}>
          刷新历史
        </Button>
      </div>

      <div className="discovery-form">
        <label htmlFor="discovery-question">研究问题</label>
        <textarea
          id="discovery-question"
          value={query}
          onChange={(event) => onQuery(event.target.value)}
          placeholder="例如：How do different study designs affect the reliability of research findings?"
          rows={3}
          disabled={running}
        />
        <div className="discovery-mode" role="radiogroup" aria-label="检索方式">
          <div className="discovery-mode-option" data-selected={mode === "iterative"}>
            <label htmlFor="discovery-mode-iterative">
              <input id="discovery-mode-iterative" type="radio" name="discovery-mode" checked={mode === "iterative"} disabled={running} onChange={() => setMode("iterative")} />
              多轮检索
            </label>
            <HelpTip label="多轮检索">按检索计划逐轮执行：关键词检索、从高相关候选扩展引用关系、用新出现的术语再检索；达到预算或不再有新增时停止。</HelpTip>
          </div>
          <div className="discovery-mode-option" data-selected={mode === "single"}>
            <label htmlFor="discovery-mode-single">
              <input id="discovery-mode-single" type="radio" name="discovery-mode" checked={mode === "single"} disabled={running} onChange={() => setMode("single")} />
              单轮检索
            </label>
            <HelpTip label="单轮检索">把问题和最多 3 个变体各检索一次，不做后续轮次。</HelpTip>
          </div>
        </div>

        {mode === "iterative" ? (
          <div className="discovery-plan">
            <div className="toolbar">
              <Button small disabled={running || !!planning || !question} onClick={() => void rulePlan()}>
                {planning === "rule" ? "正在生成…" : "按规则生成检索计划"}
              </Button>
              {host && (
                <Button small icon="sparkles" disabled={running || !!planning || !question} onClick={() => void modelPlan()}>
                  {planning === "model" ? "正在打开…" : "与 Agent 制定检索策略"}
                </Button>
              )}
              <HelpTip label="生成检索计划">不生成计划直接开始时，由规则自动生成。可先生成并修改关键词查询，再开始检索。</HelpTip>
            </div>
            {host && <><Button small disabled={running || !!planning || !question} onClick={() => void loadAgentPlan()}>载入并审核 Agent 关键词建议</Button><AgentObjectReview host={host} origin={{ module: "discovery", objectId: "discovery-planning" }} disabled={running || !!planning} /></>}
            {plan && (
              <div className="plan-box">
                <p className="muted">
                  检索计划 · {planMethodLabel(planned || plan)}
                  {planStale ? " · 问题已修改，这份计划不会被使用；请重新生成" : ""}
                </p>
                {plan.subQuestions.length > 0 && (
                  <ul>
                    {plan.subQuestions.map((sub) => (
                      <li key={sub}>{sub}</li>
                    ))}
                  </ul>
                )}
                <div className="discovery-label">
                  <label htmlFor="discovery-plan-queries">查询</label>
                  <HelpTip label="计划查询">每行一条英文关键词查询，可以修改。</HelpTip>
                </div>
                <textarea
                  id="discovery-plan-queries"
                  rows={Math.min(8, Math.max(3, planText.split("\n").length))}
                  value={planText}
                  disabled={running || planStale}
                  spellCheck={false}
                  onChange={(event) => setPlanText(event.target.value)}
                />
                {(plan.notes || []).map((note) => (
                  <p className="muted" key={note}>
                    {note}
                  </p>
                ))}
              </div>
            )}
            <div className="discovery-budget">
              <div className="discovery-field">
                <div className="discovery-label"><label htmlFor="discovery-max-rounds">最多轮数</label><HelpTip label="最多轮数">达到轮数上限后停止。只设 1 轮时就是一次单轮检索，结果不会显示为多轮。</HelpTip></div>
                <select id="discovery-max-rounds" value={budget.maxRounds} disabled={running} onChange={(event) => setBudget({ ...budget, maxRounds: Number(event.target.value) })}>
                  {[1, 2, 3, 4, 5, 6].map((n) => (
                    <option key={n} value={n}>
                      {n} 轮
                    </option>
                  ))}
                </select>
              </div>
              <div className="discovery-field">
                <div className="discovery-label"><label htmlFor="discovery-max-requests">最多请求数</label><HelpTip label="最多请求数">全部轮次共用的请求预算；向每个来源发出的关键词查询或引用关系查询都会计入。达到预算后停止。</HelpTip></div>
                <select id="discovery-max-requests" value={budget.maxRequests} disabled={running} onChange={(event) => setBudget({ ...budget, maxRequests: Number(event.target.value) })}>
                  {[8, 16, 24, 40, 80].map((n) => (
                    <option key={n} value={n}>
                      {n} 次
                    </option>
                  ))}
                </select>
              </div>
              <div className="discovery-field">
                <div className="discovery-label"><label htmlFor="discovery-max-candidates">候选上限</label><HelpTip label="候选上限">本次检索累计保留的去重候选数量上限；达到后停止继续扩展。</HelpTip></div>
                <select id="discovery-max-candidates" value={budget.maxCandidates} disabled={running} onChange={(event) => setBudget({ ...budget, maxCandidates: Number(event.target.value) })}>
                  {[40, 80, 120, 200, 400].map((n) => (
                    <option key={n} value={n}>
                      {n} 篇
                    </option>
                  ))}
                </select>
              </div>
              <div className="discovery-field">
                <div className="discovery-label"><label htmlFor="discovery-per-query">每次请求取回</label><HelpTip label="每次请求取回">每次向来源查询时最多取回的候选数，实际返回数量也取决于来源中的匹配结果。</HelpTip></div>
                <select id="discovery-per-query" value={budget.perQuery} disabled={running} onChange={(event) => setBudget({ ...budget, perQuery: Number(event.target.value) })}>
                  {[10, 15, 25, 40].map((n) => (
                    <option key={n} value={n}>
                      {n} 篇
                    </option>
                  ))}
                </select>
              </div>
              <div className="discovery-field">
                <div className="discovery-label"><label htmlFor="discovery-keyword-days">时间范围</label><HelpTip label="关键词时间范围">限制关键词检索中文献的发表时间；引用关系扩展不受这个年份窗口限制。</HelpTip></div>
                <select id="discovery-keyword-days" value={days} disabled={running} onChange={(event) => setDays(Number(event.target.value))}>
                  {WINDOWS.map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </select>
              </div>
              <div className="discovery-check">
                <label htmlFor="discovery-expand-citations"><input id="discovery-expand-citations" type="checkbox" checked={expandCitations} disabled={running} onChange={(event) => setExpandCitations(event.target.checked)} />扩展引用关系</label>
                <HelpTip label="引用关系扩展">从高相关候选的引用与被引关系继续寻找文献。扩展请求也计入本次最多请求数。</HelpTip>
              </div>
            </div>
            <p className="muted">
              本次上限：{limits.maxRounds} 轮 · {limits.maxRequests} 次请求 · {limits.maxCandidates} 篇候选。
            </p>
          </div>
        ) : (
          <div className="discovery-advanced">
            <div className="discovery-field">
              <div className="discovery-label"><label htmlFor="discovery-variants">同义词或主题变体</label><HelpTip label="主题变体">每行一项，最多 3 项。每个变体会分别查询 OpenAlex 与 Crossref。</HelpTip></div>
              <textarea id="discovery-variants" value={variants} onChange={(event) => setVariants(event.target.value)} rows={3} disabled={running} placeholder="每行一个变体" />
            </div>
            <div className="discovery-field">
              <div className="discovery-label"><label htmlFor="discovery-single-days">检索窗口</label><HelpTip label="单轮检索窗口">单轮关键词检索支持近 1 年、近 2 年或近 5 年。</HelpTip></div>
              <select id="discovery-single-days" value={singleWindowDays(days)} onChange={(event) => setDays(Number(event.target.value))} disabled={running}>
                <option value={365}>近 1 年</option>
                <option value={730}>近 2 年</option>
                <option value={1825}>近 5 年</option>
              </select>
            </div>
            <div className="discovery-field">
              <div className="discovery-label"><label htmlFor="discovery-single-limit">候选上限</label><HelpTip label="单轮候选上限">每个来源、每个查询分别采用这个候选数上限；合并后会去重。</HelpTip></div>
              <select id="discovery-single-limit" value={limit} onChange={(event) => setLimit(Number(event.target.value))} disabled={running}>
                <option value={12}>12 篇</option>
                <option value={20}>20 篇</option>
                <option value={40}>40 篇</option>
              </select>
            </div>
          </div>
        )}

        <div className="toolbar">
          <Button variant="primary" icon="search" disabled={!question || running} onClick={() => void (mode === "iterative" ? iterate() : single())}>
            {running ? "正在检索" : mode === "iterative" ? "开始多轮检索" : "开始检索"}
          </Button>
          {running && (
            <Button icon="stop" disabled={cancelPending} onClick={() => void cancel()}>
              {cancelPending ? "正在停止…" : activeMode === "single" ? "取消检索" : "在本轮结束后停止"}
            </Button>
          )}
          <span>OpenAlex · Crossref</span>
        </div>
      </div>

      {error && <ErrorState message={error} />}

      {shownRun && (
        <div className="discovery-run">
          <div className="run-heading">
            <StatusIndicator
              status={running ? "loading" : state === "failed" ? "error" : state === "completed" ? "success" : "warning"}
              label={statusLabel}
            />
            <span>
              {runKind(shownRun)} · {allPapers.length} 篇候选
              {iterative
                ? ` · 已发出 ${shownRun.usage?.requests ?? 0} 次请求`
                : ` · 已执行 ${shownRun.completedSources || 0} / ${shownRun.totalSources || 0} 项来源查询`}
            </span>
          </div>
          {running && <Progress label={statusLabel} />}
          {running && !iterative && (
            <p className="muted">
              {shownRun.activeSource ? `${shownRun.activeSource}` : ""}
              {shownRun.activeQuery ? ` · ${shownRun.activeQuery}` : ""}
              {cancelPending ? "。已发出的请求结束后停止，最多等待 18 秒。" : ""}
            </p>
          )}
          {iterative && live && <p className="muted">{nextStepText(live.next)}</p>}
          {!running && shownRun.stopCondition && <p className="muted">停止原因：{String(shownRun.stopCondition)}</p>}
          {!running && open.close && (
            <div className="coverage-warning">
              <Icon name="warning" size={15} />
              <span>
                {state === "waiting"
                  ? `这次多轮检索停在第 ${executedRounds(shownRun)} 轮之后，尚未结束。${nextStepText(shownRun.next)}`
                  : state === "interrupted"
                    ? `程序在一轮进行中退出。此前 ${executedRounds(shownRun)} 轮的结果已保留。`
                    : `检索已取消，尚未生成报告。此前 ${executedRounds(shownRun)} 轮的结果已保留。`}
              </span>
              {open.resume && (
                <Button small onClick={() => void iterate(shownRun)}>
                  继续执行
                </Button>
              )}
              <Button small onClick={() => void closeRun(shownRun)}>
                {open.resume ? "就此结束并生成报告" : "结束并生成报告"}
              </Button>
            </div>
          )}
          {!running && !["completed", "waiting"].includes(state) && state && notes.length === 0 && !open.close && (
            <p className="coverage-warning">
              <Icon name="warning" size={15} />
              {state === "cancelled" ? "检索已取消；已取得的候选仍可阅读与复查。" : "本次覆盖不完整；来源失败不能解释为没有相关文献。"}
            </p>
          )}
          {notes.length > 0 && (
            <ul className="coverage-notes">
              {notes.map((note) => (
                <li key={note}>
                  <Icon name="warning" size={14} /> {note}
                </li>
              ))}
            </ul>
          )}
          {!running && iterative && shownRun.coverageLimit && <p className="muted">{String(shownRun.coverageLimit)}</p>}

          {iterative && ((shownRun.rounds || []) as Row[]).length > 0 && (
            <div className="discovery-rounds">
              {((shownRun.rounds || []) as Row[]).map((round) => (
                <details key={String(round.round)} open={((shownRun.rounds || []) as Row[]).length <= 2}>
                  <summary>{roundSummary(round)}</summary>
                  <div className="table-scroll">
                    <table>
                      <thead>
                        <tr>
                          {["查询或扩展起点", "来源", "状态", "命中", "新增", "重复", "说明"].map((heading) => (
                            <th scope="col" key={heading}>
                              {heading}
                            </th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {attempts
                          .filter((attempt) => attempt.round === Number(round.round))
                          .map((attempt, index) => (
                            <tr key={index} data-status={attempt.status}>
                              <td title={attempt.subject}>{attempt.subject}</td>
                              <td>{attempt.source}</td>
                              <td>
                                <StatusIndicator status={attempt.status === "failed" ? "error" : attempt.status === "empty" ? "idle" : "success"} label={attempt.statusLabel} />
                              </td>
                              <td>{attempt.hits}</td>
                              <td>{attempt.added}</td>
                              <td>{attempt.duplicates}</td>
                              <td>{attempt.note}</td>
                            </tr>
                          ))}
                      </tbody>
                    </table>
                  </div>
                </details>
              ))}
            </div>
          )}
          {iterative && shownRun.plan && !running && (
            <details>
              <summary>检索计划（{planMethodLabel(shownRun.plan as Row)}）</summary>
              <ul className="plan-list">
                {((shownRun.plan.subQuestions || []) as string[]).map((sub) => (
                  <li key={sub}>子问题：{sub}</li>
                ))}
                {((shownRun.plan.queries || []) as Row[]).map((entry) => (
                  <li key={String(entry.query)}>
                    {String(entry.query)}
                    {entry.basis ? <span className="muted"> — {String(entry.basis)}</span> : null}
                  </li>
                ))}
              </ul>
            </details>
          )}

          {!iterative && Array.isArray(shownRun.sources) && shownRun.sources.length > 0 && (
            <div className="source-attempts">
              {shownRun.sources.map((source: Row, index: number) => (
                <div key={`${source.source}-${index}`}>
                  <StatusIndicator status={source.status === "failed" ? "error" : "success"} label={source.source} />
                  <span className="source-query" title={source.query}>
                    {source.query}
                  </span>
                  <span>{source.status === "failed" ? "失败 · 数量未知" : `${source.count ?? 0} 篇`}</span>
                </div>
              ))}
            </div>
          )}
          {!iterative && shownRun.failures?.length > 0 && (
            <details>
              <summary>查看来源错误 ({shownRun.failures.length})</summary>
              {shownRun.failures.map((failure: Row, index: number) => (
                <p className="muted" key={index}>
                  {failure.source} · {failure.query}：{failure.error}
                </p>
              ))}
            </details>
          )}
          <p className="source-line">
            {shownRun.retrievedAt && <>检索时间：{formatDate(shownRun.retrievedAt)} · </>}
            候选基于元数据和摘要；全文适用性需阅读核验。
            {shownRun.reportPath && <span title={String(shownRun.reportPath)}> 报告已保存：{String(shownRun.reportPath)}</span>}
          </p>
        </div>
      )}

      {iterative && allPapers.length > 0 && (
        <div className="discovery-filter toolbar">
          <select aria-label="按词面相关度筛选" value={filter.tier} onChange={(event) => setFilter({ ...filter, tier: event.target.value })}>
            <option value="all">全部相关度</option>
            <option value="high">词面相关度高</option>
            <option value="medium">词面相关度中</option>
            <option value="low">词面相关度低</option>
          </select>
          <select aria-label="按来源方式筛选" value={filter.origin} onChange={(event) => setFilter({ ...filter, origin: event.target.value })}>
            <option value="all">全部来源方式</option>
            <option value="search">关键词检索</option>
            <option value="citation">引用扩展</option>
          </select>
          <select aria-label="按是否在 Zotero 中筛选" value={filter.library} onChange={(event) => setFilter({ ...filter, library: event.target.value })}>
            <option value="all">全部</option>
            <option value="new">尚未在 Zotero 中</option>
            <option value="library">已在 Zotero 中</option>
          </select>
          <input aria-label="在候选中查找" placeholder="在候选中查找" value={filter.text} onChange={(event) => setFilter({ ...filter, text: event.target.value })} />
          <span>
            显示 {papers.length} / {allPapers.length} 篇
          </span>
        </div>
      )}

      {papers.length > 0 ? (
        <>
          <div className="paper-list">
            {papers.slice(0, visibleCount).map((paper) => {
              const key = String(paper.id || paper.doi || paper.title);
              return (
                <div className="paper-row" key={key}>
                  <div>
                    <button className="paper-title-button" onClick={() => void paperAction(paper, async (p) => { await openPaper(p); })}>
                      {String(paper.title || paper.id)}
                    </button>
                    <p>
                      {paper.year || "年份未提供"} · {paper.source || "公开学术来源"} · {paper.evidenceLevel === "title" ? "仅题名" : "题名与摘要"}
                      {iterative && tierLabel(paper) ? ` · ${tierLabel(paper)}` : ""}
                      {paper.inLibrary ? " · 已在 Zotero 中" : ""}
                    </p>
                    {iterative && candidateOrigin(paper) && <p title={candidateOrigin(paper)}>{candidateOrigin(paper)}</p>}
                    {paper.abstract && (
                      <p className="discovery-abstract">
                        {String(paper.abstract).slice(0, 430)}
                        {String(paper.abstract).length > 430 ? "…" : ""}
                      </p>
                    )}
                    <small>{paper.doi || paper.openalexId || "来源未提供 DOI"}</small>
                  </div>
                  <div className="paper-actions">
                    <Button small icon="plus" disabled={actionId === key} onClick={() => void paperAction(paper, readLater)}>
                      待阅读
                    </Button>
                    {onGraph && (
                      <Button small icon="graph" disabled={!paper.doi && !paper.openalexId} onClick={() => void paperAction(paper, onGraph)}>
                        引用
                      </Button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
          {papers.length > visibleCount && (
            <div className="toolbar">
              <Button small onClick={() => setVisibleCount((value) => value + 40)}>
                显示更多 ({visibleCount} / {papers.length})
              </Button>
            </div>
          )}
        </>
      ) : (
        !running && (
          <EmptyState
            icon="discover"
            title={shownRun ? (allPapers.length ? "没有符合筛选条件的候选" : "本次没有可显示的候选") : "从一个具体问题开始"}
            description={
              state === "failed"
                ? "所有来源请求都失败了，数量未知。查看各轮记录中的错误后重试。"
                : allPapers.length
                  ? "调整上方的筛选条件。"
                  : "输入研究问题，查看各来源返回的文献，并把相关候选加入待阅读清单。"
            }
          />
        )
      )}

      {history.length > 0 && (
        <details className="discovery-history">
          <summary>检索历史 ({history.length})</summary>
          {history.map((item) => (
            <button key={String(item.runId)} disabled={running} onClick={() => void openHistory(item)}>
              <span>{item.query || "研究问题未记录"}</span>
              <small>
                {runStates[String(item.state)] || String(item.state)} ·{" "}
                {item.mode === "iterative" ? (Number(item.rounds) >= 2 ? `多轮（${item.rounds} 轮）` : `${item.rounds || 0} 轮`) : "单轮"} · {item.candidateCount ?? 0} 篇 ·{" "}
                {formatDate(item.retrievedAt || item.updatedAt || item.startedAt)}
              </small>
            </button>
          ))}
        </details>
      )}
    </div>
  );
}
