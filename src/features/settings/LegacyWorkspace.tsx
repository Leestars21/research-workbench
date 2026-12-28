import { useEffect, useRef, useState } from "react";
import {
  call,
  entries,
  errorText,
  getWorkspaceIdentity,
  type Row,
} from "../../shared/api";
import { Markdown } from "../notes/Markdown";
import { PathField } from "./parts";

type Props = {
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onHelp: (topic: string) => void;
  onLink: (href: string) => void;
};

type DirectoryRequest = {
  id: number;
  workspaceId: ReturnType<typeof getWorkspaceIdentity>;
};

const pathLabels: Record<string, string> = {
  database: "文献调研数据库",
  reports: "来源报告目录",
  queries: "调研检索配置",
  runner: "原调研脚本",
  tasks: "旧任务状态目录",
};
const configLabels: Record<string, string> = {
  "research-profile": "研究主题与规则",
  "query-groups": "检索词组",
  "priority-journals": "优先期刊",
  "extension-reading": "扩展阅读配置",
};
const sourceStatus = (row: Row) =>
  row.status === "recognized"
    ? "已识别"
    : row.status === "missing"
      ? "未找到"
      : row.status === "too-large"
        ? "文件超过读取限制"
        : "未知格式";

/** Read-only connection to an existing research workspace and its history. */
export default function LegacyWorkspace({ onNotice, onHelp, onLink }: Props) {
  const [path, setPath] = useState("");
  const [inspection, setInspection] = useState<Row>();
  const [connections, setConnections] = useState<Row[]>([]);
  const [connection, setConnection] = useState<Row>();
  const [history, setHistory] = useState<Row[]>([]);
  const [report, setReport] = useState<Row>();
  const [validation, setValidation] = useState<Row>();
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const requestId = useRef(0);
  const busyRef = useRef(false);
  const workspace = useRef(getWorkspaceIdentity());

  function isCurrent(request: DirectoryRequest) {
    return (
      mounted.current &&
      request.id === requestId.current &&
      request.workspaceId === getWorkspaceIdentity()
    );
  }
  async function requestCall(
    request: DirectoryRequest,
    op: string,
    args: Row = {},
  ) {
    if (!isCurrent(request)) throw new Error("目录请求已失效");
    const result = await call(op, args);
    if (!isCurrent(request)) throw new Error("目录请求已失效");
    return result;
  }
  async function operate(
    name: string,
    action: (request: DirectoryRequest) => Promise<void>,
  ) {
    if (
      !mounted.current ||
      busyRef.current ||
      workspace.current !== getWorkspaceIdentity()
    )
      return;
    const request = {
      id: ++requestId.current,
      workspaceId: workspace.current,
    };
    busyRef.current = true;
    setBusy(name);
    setError("");
    try {
      await action(request);
    } catch (e) {
      if (isCurrent(request)) {
        const message = name + " · " + errorText(e);
        setError(message);
      }
    } finally {
      if (request.id === requestId.current) {
        busyRef.current = false;
        if (isCurrent(request)) setBusy("");
      }
    }
  }
  async function refreshConnections(request: DirectoryRequest) {
    const rows = entries(
      await requestCall(request, "automation.workspace.list", {
        includeDisconnected: true,
      }),
    );
    if (!isCurrent(request)) throw new Error("目录请求已失效");
    setConnections(rows);
    return rows;
  }
  async function loadConnection(next: Row, request: DirectoryRequest) {
    if (!isCurrent(request)) return;
    setConnection(next);
    setPath(next.path || "");
    setInspection(undefined);
    setHistory([]);
    setReport(undefined);
    setValidation(undefined);
    if (next.disconnectedAt) return;
    const [checked, records] = await Promise.all([
      requestCall(request, "automation.workspace.inspect", { path: next.path }),
      requestCall(request, "automation.workspace.history", {
        connectionId: next.id,
        limit: 50,
      }),
    ]);
    if (!isCurrent(request)) return;
    setInspection(checked);
    setHistory(entries(records));
  }
  useEffect(() => {
    mounted.current = true;
    void operate("读取目录关联", async (request) => {
      const rows = await refreshConnections(request);
      const next = rows.find((row) => !row.disconnectedAt) || rows[0];
      if (next) await loadConnection(next, request);
    });
    return () => {
      mounted.current = false;
      requestId.current += 1;
      busyRef.current = false;
    };
  }, []);

  return (
    <div className="legacy-workspace">
      <h3>旧调研来源目录</h3>
      <button type="button" className="help-link" onClick={() => window.dispatchEvent(new CustomEvent("workbench:help", { detail: { topic: "legacy" } }))}>旧目录与报告位置帮助</button>
      <p>
        只读关联旧配置、任务和历史报告。新报告保存位置在“工作区与数据 →
        数据存储与备份”中单独设置。
      </p>
      {connections.length > 0 && (
        <label>
          已保存的目录关联
          <select
            value={connection?.id || ""}
            disabled={Boolean(busy)}
            onChange={(e) => {
              const next = connections.find((row) => row.id === e.target.value);
              if (next)
                void operate("读取来源目录", (request) =>
                  loadConnection(next, request),
                );
            }}
          >
            <option value="" disabled>
              选择目录…
            </option>
            {connections.map((row) => (
              <option key={row.id} value={row.id}>
                {row.name || row.path} ·{" "}
                {row.disconnectedAt ? "已解除" : "只读关联"}
              </option>
            ))}
          </select>
        </label>
      )}
      {connection && (
        <>
          <dl className="path-summary">
            <div>
              <dt>
                {connection.disconnectedAt ? "之前关联的目录" : "实际读取目录"}
              </dt>
              <dd>{connection.path}</dd>
            </div>
          </dl>
          <div className="toolbar">
            {connection.disconnectedAt ? (
              <button
                disabled={Boolean(busy)}
                onClick={() =>
                  void operate("恢复目录关联", async (request) => {
                    const restored = await requestCall(
                      request,
                      "automation.workspace.restore",
                      { connectionId: connection.id },
                    );
                    await refreshConnections(request);
                    await loadConnection(restored, request);
                    if (isCurrent(request))
                      onNotice("已恢复文献调研来源目录的只读关联。");
                  })
                }
              >
                恢复关联
              </button>
            ) : (
              <>
                <button
                  disabled={Boolean(busy)}
                  onClick={() =>
                    void operate("重新读取来源目录", async (request) => {
                      const rows = await refreshConnections(request);
                      const next = rows.find((row) => row.id === connection.id);
                      if (!next) throw new Error("该目录关联已不存在");
                      await loadConnection(next, request);
                    })
                  }
                >
                  重新读取
                </button>
                <button
                  disabled={Boolean(busy)}
                  onClick={() =>
                    void operate("解除目录关联", async (request) => {
                      const disconnected = await requestCall(
                        request,
                        "automation.workspace.disconnect",
                        { connectionId: connection.id },
                      );
                      await loadConnection(disconnected, request);
                      await refreshConnections(request);
                      if (isCurrent(request))
                        onNotice("已解除目录关联，配置副本和任务记录已保留。");
                    })
                  }
                >
                  解除关联
                </button>
              </>
            )}
          </div>
          {connection.configurationPath && (
            <details>
              <summary>已导入配置记录</summary>
              <dl className="path-summary">
                <div>
                  <dt>配置副本</dt>
                  <dd>{connection.configurationPath}</dd>
                </div>
                <div>
                  <dt>导入时间</dt>
                  <dd>{connection.importedAt || "未记录"}</dd>
                </div>
              </dl>
            </details>
          )}
        </>
      )}
      <PathField
        label="选择旧调研来源目录"
        value={path}
        disabled={Boolean(busy)}
        onChange={(value) => {
          if (
            !mounted.current ||
            busyRef.current ||
            workspace.current !== getWorkspaceIdentity()
          )
            return;
          setPath(value);
          setInspection(undefined);
        }}
      />
      <div className="toolbar">
        <button
          disabled={Boolean(busy) || !path.trim()}
          onClick={() =>
            void operate("检查来源目录", async (request) => {
              setInspection(undefined);
              setInspection(
                await requestCall(request, "automation.workspace.inspect", {
                  path,
                }),
              );
            })
          }
        >
          {busy === "检查来源目录" ? "正在检查…" : "检查目录"}
        </button>
        <button onClick={() => onHelp("legacy")}>使用帮助</button>
      </div>
      {busy && <p role="status">{busy}…</p>}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {inspection && (
        <article>
          <h4>{inspection.name}</h4>
          <p>
            {inspection.compatibility?.readAllowed
              ? "可只读关联"
              : "目录检查未通过"}
            {" · "}已识别历史：{inspection.historyTotal || 0}
            {inspection.historyEnumerationLimited && " · 已达到历史枚举上限，当前列表并非完整归档"}
            {!inspection.compatibility?.readAllowed && (
              <span className="error">
                {" "}
                ·{" "}
                {(inspection.compatibility?.reasons || []).join("；") ||
                  "请检查目录结构与读取权限。"}
              </span>
            )}
          </p>
          <details>
            <summary>目录与配置详情</summary>
            <dl className="path-summary">
              {Object.entries(inspection.paths || {}).map(([key, value]) => (
                <div key={key}>
                  <dt>{pathLabels[key] || "来源路径"}</dt>
                  <dd>{String(value || "未找到")}</dd>
                </div>
              ))}
            </dl>
            <ul>
              {(inspection.configs || []).map((config: Row) => (
                <li key={config.kind}>
                  {configLabels[config.kind] || "调研配置"} ·{" "}
                  {sourceStatus(config)}
                  {config.reason ? `：${config.reason}` : ""}
                </li>
              ))}
              {(inspection.schedules || []).map((schedule: Row) => (
                <li key={schedule.id}>
                  {schedule.name || "调研任务"} ·{" "}
                  {String(schedule.status).toUpperCase() === "PAUSED"
                    ? "暂停"
                    : String(schedule.status).toUpperCase() === "ACTIVE"
                      ? "活动"
                      : "状态未知"}
                </li>
              ))}
              {inspection.database && (
                <li>
                  旧数据库 · {sourceStatus(inspection.database)}
                  {inspection.database.reason
                    ? `：${inspection.database.reason}`
                    : ""}
                </li>
              )}
              {(inspection.tasks || []).map((task: Row) => (
                <li key={task.id}>
                  {task.name || task.id} · {sourceStatus(task)}
                  {task.execution_status
                    ? ` · 原记录状态：${task.execution_status}`
                    : ""}
                  {task.reason ? `：${task.reason}` : ""}
                </li>
              ))}
            </ul>
            {(inspection.unknownFiles || []).length > 0 && (
              <p>
                另有 {inspection.unknownFiles.length}{" "}
                个非报告格式文件，未读取内容。
              </p>
            )}
            <p className="muted">
              {inspection.compatibility?.reasons?.join("；")}
            </p>
          </details>
          <div className="toolbar">
            <button
              disabled={Boolean(busy) || !inspection.compatibility?.readAllowed}
              onClick={() =>
                void operate("保存只读关联", async (request) => {
                  const saved = await requestCall(
                    request,
                    "automation.workspace.connect",
                    {
                      path: inspection.path,
                      mode: "read-only",
                    },
                  );
                  await refreshConnections(request);
                  await loadConnection(saved, request);
                  if (isCurrent(request))
                    onNotice("已保存文献调研来源目录的只读关联。");
                })
              }
            >
              保存只读关联
            </button>
            <button
              disabled={
                Boolean(busy) || !inspection.compatibility?.importAllowed
              }
              onClick={() =>
                void operate("导入配置副本", async (request) => {
                  const result = await requestCall(
                    request,
                    "automation.workspace.import",
                    {
                      path: inspection.path,
                      expectedFingerprint: inspection.fingerprint,
                    },
                  );
                  await refreshConnections(request);
                  await loadConnection(result.connection, request);
                  if (isCurrent(request))
                    onNotice(
                      `已导入配置副本与 ${result.tasks?.length || 0} 项暂停任务。`,
                    );
                })
              }
            >
              导入配置副本
            </button>
            <button disabled title="完整运行一致性与调度所有权尚未通过">
              接管工作流（未开放）
            </button>
          </div>
        </article>
      )}
      {connection && !connection.disconnectedAt && (
        <>
          <h4>历史记录 · {connection.name}</h4>
          <button
            disabled={Boolean(busy)}
            onClick={() =>
              void operate("只读一致性检查", async (request) => {
                setValidation(undefined);
                setValidation(
                  await requestCall(request, "automation.workspace.validate", {
                    connectionId: connection.id,
                  }),
                );
              })
            }
          >
            检查来源一致性
          </button>
          {validation && (
            <p role="status">
              只读检查：{validation.readCompatible ? "通过" : "未通过"} · 来源
              {validation.sourceUnchanged ? "未变化" : "已变化，请重新检查"}
            </p>
          )}
          {history.map((run) => (
            <div className="legacy-history" key={run.id}>
              <span>
                {run.name || run.id} · {run.date || run.createdAt}
                {run.windowDays ? ` · ${run.windowDays} 天窗口` : ""}
                {!run.reportAvailable ? ` · ${sourceStatus(run)}` : ""}
              </span>
              <button
                disabled={Boolean(busy) || !run.reportAvailable}
                onClick={() =>
                  void operate("读取历史报告", async (request) => {
                    setReport(undefined);
                    setReport(
                      await requestCall(
                        request,
                        "automation.workspace.report",
                        {
                          connectionId: connection.id,
                          runId: run.id,
                        },
                      ),
                    );
                  })
                }
              >
                查看报告
              </button>
            </div>
          ))}
          {!busy && !history.length && !error && (
            <p className="muted">此来源目录没有可读取的历史记录。</p>
          )}
        </>
      )}
      {report && (
        <article className="legacy-report">
          <h4>历史报告</h4>
          <p className="source-line">{report.path}</p>
          <Markdown text={report.content || "报告为空"} onLink={onLink} />
        </article>
      )}
    </div>
  );
}
