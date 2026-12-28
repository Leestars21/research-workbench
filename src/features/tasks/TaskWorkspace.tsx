import { useEffect, useRef, useState } from "react";
import { call, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import AgentObjectReview from "../agents/AgentObjectReview";
import { createObjectAgentTask } from "../agents/agent-object-model";
import AutomationConfigHistory from "./AutomationConfigHistory";
import {
  Button,
  Dialog,
  EmptyState,
  ErrorState,
  Icon,
  StatusIndicator,
  Tabs,
} from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import { Markdown } from "../notes/Markdown";
import HelpTip from "../../shared/ui/HelpTip";

type Props = {
  initialName?: string;
  query: string;
  onQuery: (value: string) => void;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onTasksChange?: (tasks: Row[]) => void;
  selectedTaskId?: string;
  agentHost?: WorkbenchHost;
  externalNavigation?: boolean;
  onSelectTask?: (id: string) => void;
};
const states: Record<string, string> = {
  ready: "可手动运行",
  running: "正在检索",
  paused: "已暂停",
  cancelled: "已取消",
  interrupted: "已中断",
  completed: "已完成",
  partial: "部分来源成功",
  failed: "运行失败",
};
function time(value: string) {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString("zh-CN");
}

export default function TaskWorkspace({
  initialName = "",
  query,
  onQuery,
  onError,
  onNotice,
  onTasksChange,
  selectedTaskId,
  agentHost,
  externalNavigation = false,
  onSelectTask,
}: Props) {
  const [tasks, setTasks] = useState<Row[]>([]),
    [name, setName] = useState(initialName),
    [schedule, setSchedule] = useState("weekly"),
    [days, setDays] = useState(365);
  const [variants, setVariants] = useState(""),
    [limit, setLimit] = useState(12),
    [creating, setCreating] = useState(false),
    [error, setError] = useState("");
  const [pendingRuns, setPendingRuns] = useState<string[]>([]),
    [expanded, setExpanded] = useState(""),
    [histories, setHistories] = useState<Record<string, Row[]>>({});
  const [report, setReport] = useState<Row>(),
    [reportLoading, setReportLoading] = useState("");
  const [agentReviewId, setAgentReviewId] = useState(""), [agentOpening, setAgentOpening] = useState(false), [agentSaving, setAgentSaving] = useState(false);
  const agentLock = useRef(false);
  const [createOpen, setCreateOpen] = useState(false), [view, setView] = useState("overview");
  const changeAgentSaving = (saving: boolean) => { agentLock.current = saving; setAgentSaving(saving); };
  const alive = useRef(true),
    polling = useRef(false);
  const active =
    tasks.some((task) => task.status === "running") || pendingRuns.length > 0;
  const requestedTaskId = selectedTaskId || expanded;
  const currentTaskId = tasks.some(task => task.id === requestedTaskId) ? requestedTaskId : tasks[0]?.id;
  useEffect(() => {
    onTasksChange?.(tasks);
  }, [tasks, onTasksChange]);
  useEffect(() => { if (initialName) setName(previous => previous.trim() ? previous : initialName); }, [initialName]);
  useEffect(() => {
    if (selectedTaskId) {
      setExpanded(selectedTaskId);
      setView("overview");
      void history(selectedTaskId).catch(fail);
    }
  }, [selectedTaskId]);

  function fail(failure: unknown) {
    if (!alive.current) return;
    const message = errorText(failure);
    setError(message);
    onError(message);
  }
  async function refresh() {
    const next = entries(await call("tasks.list"));
    if (alive.current) setTasks(next);
  }
  async function openAgent(intent: "create" | "update" | "discuss", task?: Row) {
    if (!agentHost || agentOpening || agentLock.current) return;
    const workspaceId = getWorkspaceIdentity();
    if (!workspaceId) { fail(Error("尚未确认当前工作区。")); return; }
    setAgentOpening(true);
    try {
      const frozen = createObjectAgentTask({ workspaceId, origin: { module: "automation", ...(task ? { objectId: task.id } : {}) }, object: task, kind: "automation-task", intent });
      setAgentReviewId(task?.id || "new");
      await agentHost.openAgentTask(frozen);
    } catch (failure) { if (getWorkspaceIdentity() === workspaceId) fail(failure); }
    finally { if (alive.current) setAgentOpening(false); }
  }
  async function history(taskId: string) {
    const items = entries(await call("tasks.history", { taskId }));
    if (alive.current)
      setHistories((previous) => ({ ...previous, [taskId]: items }));
  }
  useEffect(() => {
    alive.current = true;
    void refresh().catch(fail);
    return () => {
      alive.current = false;
    };
  }, []);
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => {
      if (polling.current) return;
      polling.current = true;
      void refresh()
        .then(() => (expanded ? history(expanded) : undefined))
        .catch(fail)
        .finally(() => {
          polling.current = false;
        });
    }, 1800);
    return () => clearInterval(timer);
  }, [active, expanded]);

  async function create() {
    if (!name.trim() || !query.trim() || creating || agentLock.current) return;
    setCreating(true);
    setError("");
    try {
      const saved = await call("tasks.create", {
        name: name.trim(),
        query: query.trim(),
        schedule,
        windowDays: days,
        days,
        limit,
        queries: [
          ...new Set(
            variants
              .split("\n")
              .map((value) => value.trim())
              .filter(Boolean),
          ),
        ].slice(0, 3),
      });
      await refresh();
      if (alive.current) {
        setName("");
        setCreateOpen(false);
        const id = saved.task?.id || saved.id;
        if (id) { setExpanded(id); onSelectTask?.(id); }
        onNotice("任务已保存，可立即手动运行；系统日程尚未注册。");
      }
    } catch (failure) {
      fail(failure);
    } finally {
      if (alive.current) setCreating(false);
    }
  }
  async function operate(task: Row, operation: string) {
    if (agentLock.current) return;
    setError("");
    if (operation === "run") {
      if (pendingRuns.includes(task.id)) return;
      setPendingRuns((previous) => [...previous, task.id]);
      setTasks((previous) =>
        previous.map((item) =>
          item.id === task.id ? { ...item, status: "running" } : item,
        ),
      );
    }
    try {
      const output = await call("tasks." + operation, { taskId: task.id });
      if (!alive.current) return;
      await refresh();
      await history(task.id);
      if (operation === "run") {
        setExpanded(task.id);
        onNotice(
          `${task.name}：${states[output.state] || output.state || "运行结果已保存"}`,
        );
      } else
        onNotice(`${task.name}：${states[output.status] || output.status}`);
    } catch (failure) {
      fail(failure);
      await refresh().catch(fail);
    } finally {
      if (alive.current && operation === "run")
        setPendingRuns((previous) => previous.filter((id) => id !== task.id));
    }
  }
  async function preview(run: Row) {
    setReportLoading(run.id);
    setError("");
    try {
      const output = await call("report", {
        runId: run.result?.runId || run.id,
      });
      if (alive.current) setReport(output);
    } catch (failure) {
      fail(failure);
    } finally {
      if (alive.current) setReportLoading("");
    }
  }

  return (
    <div className="section task-workspace">
      <div className="workspace-heading">
        <div>
          <h2>{tasks.find(task => task.id === (selectedTaskId || expanded))?.name || "文献检索"} <HelpTip label="文献检索任务">保存研究主题，手动运行公开检索，并查看每次结果与来源记录。</HelpTip></h2>
        </div>
        <div className="toolbar"><Button icon="plus" disabled={creating || agentSaving} onClick={() => setCreateOpen(true)}>新建任务</Button><ActionMenu label="任务更多操作" iconOnly actions={[{ id: "refresh", label: "刷新任务", icon: "refresh", run: () => void refresh().catch(fail) }, { id: "create-agent", label: "使用 Agent 创建", icon: "agent", disabled: !agentHost || creating || agentSaving || agentOpening, run: () => void openAgent("create") }, { id: "new-review", label: "新建任务建议审核", icon: "file", disabled: agentSaving, run: () => setAgentReviewId("new") }]} /></div>
      </div>
      {createOpen && <Dialog title="新建文献检索任务" onClose={() => { if (!creating && !agentSaving) setCreateOpen(false); }}><div className="task-create">
        <div className="task-form-grid">
          <label>
            任务名称
            <input
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="例如：研究进展周报"
              disabled={creating || agentSaving}
            />
          </label>
          <label>
            计划频率
            <select
              value={schedule}
              onChange={(event) => setSchedule(event.target.value)}
              disabled={creating || agentSaving}
            >
              <option value="weekly">每周</option>
              <option value="daily">每天</option>
              <option value="manual">仅手动</option>
            </select>
          </label>
        </div>
        <label>
          研究主题
          <textarea
            value={query}
            onChange={(event) => onQuery(event.target.value)}
            rows={2}
            placeholder="输入研究问题或检索关键词"
            disabled={creating || agentSaving}
          />
        </label>
        <details>
          <summary>高级设置：查询变体与来源预算</summary>
          <div className="task-form-grid">
            <label>
              检索窗口
              <select
                value={days}
                onChange={(event) => setDays(Number(event.target.value))}
                disabled={creating || agentSaving}
              >
                <option value={365}>近 365 天</option>
                <option value={730}>近 730 天</option>
                <option value={1825}>近 1825 天</option>
              </select>
            </label>
            <label>
              每轮每来源上限
              <select
                value={limit}
                onChange={(event) => setLimit(Number(event.target.value))}
                disabled={creating || agentSaving}
              >
                <option value={12}>12 篇</option>
                <option value={20}>20 篇</option>
                <option value={40}>40 篇</option>
              </select>
            </label>
          </div>
          <label>
            查询变体（每行一项，最多 3 项）
            <textarea
              rows={2}
              value={variants}
              onChange={(event) => setVariants(event.target.value)}
              disabled={creating || agentSaving}
            />
          </label>
        </details>
        <div className="toolbar">
          <Button
            variant="primary"
            icon="plus"
            disabled={!name.trim() || !query.trim() || creating || agentSaving}
            onClick={() => void create()}
          >
            {creating ? "正在保存…" : "保存任务"}
          </Button>
          <span>检索来源：OpenAlex · Crossref</span>
        </div>
        <p className="muted">
          计划频率随任务保存。应用关闭后运行需要显式配置 Windows
          日程；此处保存任务不会注册系统任务，也不会自动调用 Agent。
        </p>
      </div></Dialog>}
      {error && <ErrorState message={error} />}
      {agentHost && agentReviewId === "new" && <AgentObjectReview host={agentHost} origin={{ module: "automation" }} kind="automation-task" disabled={creating || agentOpening} onSavingChange={changeAgentSaving} onSaved={async record => { await refresh(); if (alive.current) { setAgentReviewId(record.id); setExpanded(record.id); setView("overview"); onSelectTask?.(record.id); } }} />}
      {!externalNavigation && tasks.length > 1 && <label className="task-object-picker">当前任务<select aria-label="选择检索任务" value={currentTaskId || ""} disabled={agentSaving || creating} onChange={event => { setExpanded(event.target.value); setView("overview"); onSelectTask?.(event.target.value); }}>
        {tasks.map(task => <option key={task.id} value={task.id}>{task.name}</option>)}
      </select></label>}
      <div className="task-list">
        {tasks.filter(task => task.id === currentTaskId).map((task) => {
          const isRunning =
              task.status === "running" || pendingRuns.includes(task.id),
            disabled = task.status === "paused" || task.status === "cancelled";
          const runs = histories[task.id] || [];
          return (
            <article className="task-item" key={task.id}>
              <Tabs label="检索任务对象页面" active={view} onChange={next => { setView(next); if (next === "history") { setExpanded(task.id); void history(task.id).catch(fail); } if (next === "review") setAgentReviewId(task.id); }} items={[{ id: "overview", label: "概览" }, { id: "history", label: "运行历史与报告" }, { id: "review", label: "配置审核" }]} />
              <div hidden={view !== "overview"}>
              <div className="run-heading">
                <h3>{task.name}</h3>
                <StatusIndicator
                  status={isRunning ? "loading" : disabled ? "warning" : "idle"}
                  label={
                    isRunning && disabled
                      ? "正在停止本次检索"
                      : states[task.status] || task.status
                  }
                />
              </div>
              <p>{task.query}</p>
              <div className="task-meta">
                <span>
                  <Icon name="history" size={13} />
                  {task.schedule === "daily"
                    ? "计划每天"
                    : task.schedule === "manual"
                      ? "仅手动"
                      : "计划每周"}
                </span>
                <span>近 {task.windowDays || task.days || 365} 天</span>
                <span>
                  {task.systemScheduleRegistered
                    ? "系统日程已注册"
                    : "系统日程未注册"}
                </span>
              </div>
              <div className="toolbar">
                <Button variant="primary" icon={isRunning ? "stop" : "play"} disabled={agentSaving || (isRunning ? task.status === "cancelled" : disabled)} onClick={() => void operate(task, isRunning ? "cancel" : "run")}>{isRunning ? "停止本次检索" : "立即运行"}</Button>
                {agentHost && <Button disabled={agentOpening || agentSaving || isRunning} onClick={() => void openAgent("discuss", task)}>与 Agent 讨论</Button>}
                <ActionMenu label="当前任务更多操作" iconOnly disabled={agentSaving} actions={[
                  { id: "state", label: disabled ? "恢复任务" : "暂停任务", icon: "refresh", disabled: isRunning, run: () => void operate(task, disabled ? "resume" : "pause") },
                  { id: "update", label: "使用 Agent 修改", icon: "agent", disabled: !agentHost || agentOpening || isRunning, run: () => void openAgent("update", task) },
                ]} />
              </div>
              </div>
              {agentHost && agentReviewId === task.id && <div hidden={view !== "review"} className="module-model-task"><AgentObjectReview host={agentHost} origin={{ module: "automation", objectId: task.id }} kind="automation-task" object={task} disabled={isRunning || agentOpening} onSavingChange={changeAgentSaving} onSaved={async () => { await refresh(); }} /><AutomationConfigHistory host={agentHost} task={task} disabled={isRunning || agentSaving} onSavingChange={changeAgentSaving} onSaved={refresh} /></div>}
              {view === "history" && expanded === task.id && (
                <div className="task-history">
                  {runs.length === 0 ? (
                    <p className="muted">
                      尚无运行记录。手动运行后，结果与错误会保存到此处。
                    </p>
                  ) : (
                    runs.map((run) => (
                      <div className="task-run" key={run.id}>
                        <div>
                          <StatusIndicator
                            status={
                              run.state === "running"
                                ? "loading"
                                : run.state === "failed"
                                  ? "error"
                                  : run.state === "completed"
                                    ? "success"
                                    : "warning"
                            }
                            label={states[run.state] || run.state}
                          />
                          <small>
                            {time(run.startedAt)}
                            {run.completedAt
                              ? ` → ${time(run.completedAt)}`
                              : ""}
                          </small>
                          <p>
                            {run.result?.error ||
                              `${entries(run.result).length} 篇候选${run.result?.partialCoverage ? " · 覆盖不完整" : ""}`}
                          </p>
                        </div>
                        {run.result?.reportPath && (
                          <Button
                            small
                            icon="file"
                            disabled={reportLoading === run.id}
                            onClick={() => void preview(run)}
                          >
                            {reportLoading === run.id
                              ? "正在读取…"
                              : "查看报告"}
                          </Button>
                        )}
                        {run.state === "failed" && !isRunning && !disabled && (
                          <Button
                            small
                            icon="refresh"
                            onClick={() => void operate(task, "run")}
                          >
                            重试任务
                          </Button>
                        )}
                      </div>
                    ))
                  )}
                </div>
              )}
            </article>
          );
        })}
      </div>
      {!tasks.length && (
        <EmptyState
          icon="tasks"
            title="还没有检索任务"
          description="点击“新建任务”保存检索主题，再手动运行一次并查看来源记录。"
        />
      )}
      {report && (
        <Dialog title="检索报告预览" onClose={() => setReport(undefined)}>
          <div className="report-preview">
            <Markdown text={report.content || "报告未提供正文"} />
            <p className="source-line">已保存：{report.path}</p>
          </div>
        </Dialog>
      )}
    </div>
  );
}
