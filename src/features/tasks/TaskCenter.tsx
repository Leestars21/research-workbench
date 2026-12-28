import { useCallback, useEffect, useMemo, useRef, useState, type ComponentProps } from "react";
import { call, callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { type WorkbenchHost } from "../../shared/contracts";
import { Button, EmptyState, Tabs } from "../../shared/ui";
import { activitySummary, summarySession, type SummaryActivity } from "../summaries/summary-session.ts";
import { formatTime } from "../summaries/summary-format.ts";
import TaskWorkspace from "./TaskWorkspace";
import { summaryActivityLabels, summaryActivityState, summaryCurrentText, summaryNotificationVersion, summaryTaskElapsed, summaryTaskUnread, summaryTasks } from "./task-summary.ts";
import { roleTaskStage, roleTaskState, roleTaskUnread, roleTaskVersion } from "./research-task.ts";
import { getJournalClubExecution } from "../journal-club/journal-club-workflow.ts";
import { journalClubStateLabel } from "../journal-club/journal-club-model.ts";
import { createTaskRefresh, type TaskRefreshStatus } from "./task-refresh.ts";
import { createTaskOpener, readTaskViewed } from "./task-open.ts";
import { journalClubTasks, journalClubTaskRunning, journalClubTaskUnread, journalClubTaskVersion } from "./journal-club-task.ts";
import "./task-center.css";

export type TaskCenterActivity = SummaryActivity & { runningCount: number; unreadCount: number; items: Row[] };
export type TaskCenterProps = ComponentProps<typeof TaskWorkspace> & {
  host: WorkbenchHost;
  workspaceId?: string;
  onOpenSummary?: (paperId: string, summaryId?: string, runId?: string) => boolean | Promise<boolean>;
  onOpenResearchRun?: (runId: string) => boolean | Promise<boolean>;
  onOpenJournalClubRun?: (runId: string) => boolean | Promise<boolean>;
  onSummaryActivityChange?: (activity: TaskCenterActivity) => void;
};

function readViewed(key: string): Record<string, string> {
  return typeof localStorage === "undefined" ? {} : readTaskViewed(localStorage, key);
}

/** Recent summary activity and the existing retrieval tasks share one simple entry. */
export default function TaskCenter({ host, workspaceId, onOpenSummary, onOpenResearchRun, onOpenJournalClubRun, onSummaryActivityChange, ...taskProps }: TaskCenterProps) {
  const session = useMemo(() => summarySession(host, { call, models: host.models, notice: host.notice }), [host]);
  const [state, setState] = useState(() => session.batch.getState());
  const [stored, setStored] = useState<Row[]>([]);
  const [researchRuns, setResearchRuns] = useState<Row[]>([]);
  const [journalRuns, setJournalRuns] = useState<Row[]>([]);
  const [summaryStatus, setSummaryStatus] = useState<TaskRefreshStatus>({ loading: false, error: "" });
  const [researchStatus, setResearchStatus] = useState<TaskRefreshStatus>({ loading: false, error: "" });
  const [journalStatus, setJournalStatus] = useState<TaskRefreshStatus>({ loading: false, error: "" });
  const [tab, setTab] = useState(taskProps.selectedTaskId ? "retrieval" : "summaries");
  const [now, setNow] = useState(Date.now);
  const [stopping, setStopping] = useState(false);
  const [openErrors, setOpenErrors] = useState<Record<string, string>>({});
  const taskOpener = useRef(createTaskOpener());
  const previousPhase = useRef(state.phase);
  const identity = workspaceId || getWorkspaceIdentity() || "";
  const journalExecution = useMemo(() => identity ? getJournalClubExecution({ workspaceId: identity, models: host.models,
    call: (op, args) => callInWorkspace(identity, op, args), isCurrent: () => getWorkspaceIdentity() === identity }) : undefined, [identity, host.models]);
  const [journalSnapshot, setJournalSnapshot] = useState(() => journalExecution?.getSnapshot());
  const viewedKey = identity ? `rwb-summary-viewed:${identity}` : "";
  const [viewed, setViewed] = useState(() => readViewed(viewedKey));
  const rows = useMemo(() => summaryTasks(stored, state), [stored, state]);
  const live = activitySummary(session, now);
  const journals = useMemo(() => journalClubTasks(journalRuns, journalSnapshot), [journalSnapshot, journalRuns]);
  const currentRows = useRef({ rows, researchRuns, journals });
  currentRows.current = { rows, researchRuns, journals };
  const runningCount = rows.filter(row => summaryActivityState(row) === "running").length + researchRuns.filter(row => row.state === "running").length
    + journals.filter(run => journalClubTaskRunning(run) || journalSnapshot?.runningRunId === run.id).length;
  const unreadCount = rows.filter(row => summaryTaskUnread(row, viewed)).length + researchRuns.filter(row => roleTaskUnread(row, viewed)).length
    + journals.filter(run => journalClubTaskUnread(run, viewed) && journalSnapshot?.runningRunId !== run.id).length;
  const active = live.active || runningCount > 0;
  const refreshActive = active || journalRuns.some(run => run.state === "running");

  const refreshers = useMemo(() => {
    const isCurrent = () => getWorkspaceIdentity() === identity;
    const scoped = (op: string, args: Row = {}) => callInWorkspace(identity, op, args);
    return {
      summaries: createTaskRefresh({ query: () => scoped("summaries.activity", { limit: 50 }), publish: value => setStored(entries(value)), status: setSummaryStatus, isCurrent, errorText }),
      roles: createTaskRefresh({ query: () => scoped("discovery.history", { summary: true }), publish: value => setResearchRuns(entries(value).filter(row => row.mode === "role")), status: setResearchStatus, isCurrent, errorText }),
      journals: createTaskRefresh({ query: () => scoped("journal-club.run.list", { workspaceId: identity }), publish: value => setJournalRuns(entries(value)), status: setJournalStatus, isCurrent, errorText }),
    };
  }, [identity]);
  const refresh = useCallback(() => { for (const source of Object.values(refreshers)) void source.refresh(); }, [refreshers]);
  useEffect(() => {
    setState(session.batch.getState());
    return session.subscribe(setState);
  }, [session]);
  useEffect(() => {
    setStored([]); setResearchRuns([]); setJournalRuns([]); setOpenErrors({});
    setSummaryStatus({ loading: false, error: "" }); setResearchStatus({ loading: false, error: "" }); setJournalStatus({ loading: false, error: "" });
    for (const source of Object.values(refreshers)) source.activate();
    refresh();
    return () => { for (const source of Object.values(refreshers)) source.deactivate(); };
  }, [refresh, refreshers]);
  useEffect(() => {
    setJournalSnapshot(journalExecution?.getSnapshot());
    return journalExecution?.subscribe(() => setJournalSnapshot(journalExecution.getSnapshot()));
  }, [journalExecution]);
  useEffect(() => {
    if (previousPhase.current === state.phase) return;
    previousPhase.current = state.phase;
    void refreshers.summaries.refresh();
  }, [state.phase, refreshers]);
  useEffect(() => {
    if (!refreshActive) return;
    const timer = window.setInterval(() => { setNow(Date.now()); refresh(); }, 1800);
    return () => window.clearInterval(timer);
  }, [refreshActive, refresh]);
  useEffect(() => {
    onSummaryActivityChange?.({ ...live, active, runningCount, unreadCount, items: [...rows, ...researchRuns, ...journals] });
  }, [state, now, active, runningCount, unreadCount, rows, researchRuns, journals, onSummaryActivityChange, session]);
  useEffect(() => {
    const researchChanged = (event: Event) => { const detail = (event as CustomEvent<Row>).detail; if (!detail?.workspaceId || detail.workspaceId === identity) void refreshers.roles.refresh(); };
    const journalChanged = (event: Event) => { const detail = (event as CustomEvent<Row>).detail; if (detail?.workspaceId === identity) void refreshers.journals.refresh(); };
    const focused = () => refresh();
    window.addEventListener("rwb-research-role-activity", researchChanged);
    window.addEventListener("rwb-journal-club-execution-changed", journalChanged);
    window.addEventListener("focus", focused);
    return () => { window.removeEventListener("rwb-research-role-activity", researchChanged); window.removeEventListener("rwb-journal-club-execution-changed", journalChanged); window.removeEventListener("focus", focused); };
  }, [refresh, refreshers, identity]);
  useEffect(() => {
    setViewed(readViewed(viewedKey));
    const changed = (event: StorageEvent) => { if (event.key === viewedKey) setViewed(readViewed(viewedKey)); };
    window.addEventListener("storage", changed);
    return () => window.removeEventListener("storage", changed);
  }, [viewedKey]);
  useEffect(() => { if (taskProps.selectedTaskId) setTab("retrieval"); }, [taskProps.selectedTaskId]);

  async function openTask(id: string, version: string, currentVersion: () => string | undefined, navigate: () => unknown | Promise<unknown>, label: string) {
    try {
      const opened = await taskOpener.current({ id, workspaceId: identity, version, currentWorkspace: getWorkspaceIdentity, currentVersion, open: navigate,
        read: () => readViewed(viewedKey), write: next => {
          if (viewedKey) { try { localStorage.setItem(viewedKey, JSON.stringify(next)); } catch { host.notice(`${label}已经打开，但本机未能保存已查看标记。`); } }
          setViewed(current => ({ ...current, ...next }));
        } });
      if (getWorkspaceIdentity() === identity) setOpenErrors(current => ({ ...current, [id]: opened ? "" : "尚未确认目标记录已呈现，待查看标记保留。" }));
      return opened;
    } catch (problem) { if (getWorkspaceIdentity() === identity) setOpenErrors(current => ({ ...current, [id]: errorText(problem) })); return false; }
  }
  async function open(row: Row) {
    const opened = await openTask(row.id, summaryNotificationVersion(row), () => {
      const current = currentRows.current.rows.find(item => item.id === row.id);
      return current && summaryNotificationVersion(current);
    }, () => onOpenSummary ? onOpenSummary(row.paperId, row.summaryId || undefined, row.id)
      : host.openSummary({ papers: [row.attachmentKey ? { paperId: row.paperId, attachmentKey: row.attachmentKey } : row.paperId] }), "总结");
    return opened;
  }
  async function openResearch(row: Row) {
    if (!onOpenResearchRun) return;
    await openTask(row.runId, roleTaskVersion(row), () => {
      const current = currentRows.current.researchRuns.find(item => item.runId === row.runId);
      return current && roleTaskVersion(current);
    }, () => onOpenResearchRun(row.runId), "调研记录");
  }
  async function openJournal(row: Row) {
    if (!onOpenJournalClubRun) return;
    await openTask(row.id, journalClubTaskVersion(row), () => {
      const current = currentRows.current.journals.find(item => item.id === row.id);
      return current && journalClubTaskVersion(current);
    }, () => onOpenJournalClubRun(row.id), "组会汇报");
  }
  async function stopJournal(id: string) {
    if (stopping || !journalExecution) return;
    setStopping(true);
    try { await journalExecution.flow.cancel(id); void refreshers.journals.refresh(); }
    catch (problem) { setOpenErrors(current => ({ ...current, [id]: errorText(problem) })); }
    finally { setStopping(false); }
  }

  async function stop() {
    if (stopping || !session.batch.isBusy()) return;
    setStopping(true);
    try { await session.batch.cancel(); }
    catch (problem) { host.error(errorText(problem)); }
    finally { setStopping(false); }
  }

  return <div className="task-center">
    <header className="task-center-heading">
      <h2>任务中心</h2>
      <span>{runningCount ? `${runningCount} 项正在进行` : ""}{runningCount && unreadCount ? " · " : ""}{unreadCount > 0 && <Button small onClick={() => {
        const unread = researchRuns.find(row => roleTaskUnread(row, viewed));
        setTab(unread ? "roles" : journals.some(run => journalClubTaskUnread(run, viewed)) ? "journals" : "summaries");
        requestAnimationFrame(() => document.querySelector('.task-center-pane:not([hidden]) .task-summary-unread')?.closest('li')?.scrollIntoView({ block: "center" }));
      }}>{unreadCount} 项待查看</Button>}</span>
    </header>
    <Tabs label="任务类型" active={tab} onChange={setTab} items={[{ id: "summaries", label: "AI 总结" }, { id: "roles", label: "文献调研" }, { id: "journals", label: "组会汇报" }, { id: "retrieval", label: "文献检索" }]} />
    <div className="task-center-pane" hidden={tab !== "summaries"}>
      <div className="task-summary-heading">
        <h3>正在进行与近期结果</h3>
        <Button small disabled={summaryStatus.loading} onClick={() => void refreshers.summaries.refresh()}>{summaryStatus.loading ? "正在读取…" : "刷新记录"}</Button>
      </div>
      {live.active && <div className="task-summary-current" role="status">
        <p>{summaryCurrentText(state)}</p>
        {live.current && <p className="muted">《{live.title}》 · 第 {live.current.stepIndex + 1}/{live.current.stepCount} 步：{live.current.stepTitle}</p>}
        <div className="toolbar">
          <Button small onClick={() => host.openSummary({ papers: state.items.map(item => ({ paperId: item.paperId, attachmentKey: item.attachmentKey })) })}>回到总结进度</Button>
          <Button small icon="stop" disabled={stopping || state.phase === "cancelling"} onClick={() => void stop()}>{state.phase === "cancelling" ? "正在停止…" : "停止本次总结"}</Button>
          {live.startedAt && ["checking", "running", "cancelling"].includes(state.phase) && <span className="muted">已用时 {Math.floor(live.elapsedMs / 1000)} 秒</span>}
        </div>
      </div>}
      {summaryStatus.error && <p className="task-summary-error" role="alert">总结记录读取失败：{summaryStatus.error}。已显示的记录保留，可以刷新重试。</p>}
      {rows.length > 0 ? <ul className="task-summary-list">
        {rows.map(row => {
          const activity = summaryActivityState(row);
          const unread = summaryTaskUnread(row, viewed);
          return <li key={row.id}>
            <div className="task-summary-row">
              <button type="button" className="task-summary-title" title={row.title} onClick={() => host.openPaper(row.paperId)}>{row.title}</button>
              <span className="task-summary-state" data-state={activity}>{summaryActivityLabels[activity] || "状态待核对"}</span>
              {unread && <span className="task-summary-unread">待查看</span>}
            </div>
            <p className="muted">{row.template?.name || "AI 总结"} · {row.stepCount ? `已完成 ${row.completedSteps || 0}/${row.stepCount} 步 · ` : ""}{summaryTaskElapsed(row, now)}{row.updatedAt ? ` · ${formatTime(row.updatedAt)}` : ""}</p>
            {row.currentStep && activity === "running" && <p className="muted">当前步骤：{row.currentStep.title || row.currentStep.stepTitle}</p>}
            {(row.reason || row.error) && <p className="task-summary-reason">{row.reason || (typeof row.error === "string" ? row.error : row.error.message || "上次生成未完成，打开记录查看原因。")}</p>}
            <div className="toolbar">
              <Button small onClick={() => void open(row)}>{activity === "running" ? "查看进度" : row.summaryId ? "查看总结" : row.canResume ? "查看并继续未完成部分" : "查看记录"}</Button>
              {host.openSummaryConversation && activity !== "running" && Number(row.completedSteps) > 0 && <Button small onClick={() => host.openSummaryConversation?.(row.id)}>查看总结对话</Button>}
            </div>
            {openErrors[row.id] && <p className="task-summary-reason" role="alert">{openErrors[row.id]}</p>}
          </li>;
        })}
      </ul> : !summaryStatus.loading && !summaryStatus.error && <EmptyState icon="tasks" title="还没有总结任务" description="从文献详情页生成 AI 总结后，进度与结果会显示在这里。" />}
    </div>
    <div className="task-center-pane" hidden={tab !== "roles"}>
      <div className="task-summary-heading"><h3>调研进度与近期报告</h3><Button small disabled={researchStatus.loading} onClick={() => void refreshers.roles.refresh()}>{researchStatus.loading ? "正在读取…" : "刷新记录"}</Button></div>
      {researchStatus.error && <p className="task-summary-error" role="alert">调研记录读取失败：{researchStatus.error}。已有记录保留，可以刷新重试。</p>}
      {researchRuns.length ? <ul className="task-summary-list">{researchRuns.map(row => <li key={row.runId}>
        <div className="task-summary-row"><strong>{row.roleName || "文献调研"}</strong><span className="task-summary-state" data-state={row.state}>{roleTaskState(row)}</span>{roleTaskUnread(row, viewed) && <span className="task-summary-unread">待查看</span>}</div>
        <p className="muted">规则版本 {row.configVersion || "未记录"} · {row.updatedAt ? formatTime(row.updatedAt) : ""}</p>
        <p>{roleTaskStage(row)}</p>
        <p className="muted">{(row.steps || []).filter((step: Row) => step.status === "completed").length}/{(row.steps || []).length} 个阶段完成{Number.isInteger(row.candidateCount) ? ` · ${row.candidateCount} 篇候选` : ""}</p>
        {row.error && <p className="task-summary-reason">{typeof row.error === "string" ? row.error : row.error.message || "打开记录查看未完成原因。"}</p>}
        <Button small disabled={!onOpenResearchRun} onClick={() => void openResearch(row)}>{row.state === "running" ? "查看进度" : "查看调研记录"}</Button>
        {openErrors[row.runId] && <p className="task-summary-reason" role="alert">{openErrors[row.runId]}</p>}
      </li>)}</ul> : !researchStatus.loading && !researchStatus.error && <EmptyState icon="discover" title="还没有调研任务" description="选择调研角色并手动运行后，真实阶段、筛选与报告记录会显示在这里。" />}
    </div>
    <div className="task-center-pane" hidden={tab !== "journals"}>
      <div className="task-summary-heading task-summary-actions"><Button small disabled={journalStatus.loading} onClick={() => void refreshers.journals.refresh()}>{journalStatus.loading ? "正在读取…" : "刷新记录"}</Button></div>
      {journalStatus.error && <p className="task-summary-error" role="alert">组会记录读取失败：{journalStatus.error}。已有记录保留，可以刷新重试。</p>}
      {journals.length ? <ul className="task-summary-list">{journals.map(run => {
        const running = journalClubTaskRunning(run) || journalSnapshot?.runningRunId === run.id;
        const step = (run.steps || []).find((item: Row) => item.active === true || item.state === "running" || item.state === "claimed");
        return <li key={run.id}>
          <div className="task-summary-row"><strong>{run.reviewedReport?.title || run.report?.title || run.focus || "组会汇报"}</strong><span className="task-summary-state" data-state={running ? "running" : run.state}>{running ? "正在执行" : journalClubStateLabel(run.executionState || (run.state === "running" ? "interrupted" : run.state))}</span>{!running && journalClubTaskUnread(run, viewed) && <span className="task-summary-unread">待查看</span>}</div>
          <p>{Array.isArray(run.steps) ? `${run.steps.filter((item: Row) => item.state === "completed").length}/${run.steps.length} 个步骤已保存` : `${run.paperCount || 0} 篇文献${run.hasReport ? " · 汇报已保存" : ""}`}{step ? ` · ${step.kind === "synthesis" ? "综合汇报" : step.title || "阅读文献"}` : ""}</p>
          {run.updatedAt && <p className="muted">{formatTime(run.updatedAt)}</p>}
          {run.error && <p className="task-summary-reason">{errorText(run.error)}</p>}
          <div className="toolbar"><Button small disabled={!onOpenJournalClubRun} onClick={() => void openJournal(run)}>{running ? "查看进度" : run.report || run.hasReport ? "查看汇报" : "查看记录"}</Button>{running && <Button small icon="stop" disabled={stopping} onClick={() => void stopJournal(run.id)}>{stopping ? "正在停止…" : "停止后续步骤"}</Button>}</div>
          {openErrors[run.id] && <p className="task-summary-reason" role="alert">{openErrors[run.id]}</p>}
        </li>;
      })}</ul> : !journalStatus.loading && !journalStatus.error && <EmptyState icon="tasks" title="还没有组会任务" description="开始组会汇报后，可以在这里查看进度并返回原任务。" />}
    </div>
    <div className="task-center-pane" hidden={tab !== "retrieval"}><TaskWorkspace {...taskProps} agentHost={host} /></div>
  </div>;
}
