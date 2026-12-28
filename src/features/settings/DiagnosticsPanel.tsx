import { useEffect, useRef, useState, type ReactNode } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { call, errorText, type Row } from "../../shared/api";
import {
  latestOnly,
  type ModelRouteOption,
  type SettingsCategory,
  type WorkbenchHost,
} from "../../shared/contracts";
import { Button, Dialog, StatusIndicator } from "../../shared/ui";
import { ActionMenu, StatusSummary } from "../../shared/ui/WorkbenchControls";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import { ConfirmDialog, FactList, Field, StatusBadge } from "./parts";
import { formatTime } from "./format";
import {
  diagnosticCheckIds,
  diagnosticStatusLabels,
  diagnosticStatusNotes,
  type DiagnosticCheckId,
  type DiagnosticStatus,
  type DiagnosticView,
  type Fix,
  type FixAction,
} from "./diagnostics-model";
import {
  agentFingerprint,
  checkTickets,
  exportDiagnostics,
  forgetInference,
  inferenceOutcome,
  inferencePrompt,
  inferencePurpose,
  keepChecks,
  mergeReports,
  observeAgent,
  presentReport,
  recallInference,
  redactTechnical,
  rememberInference,
  statusCounts,
  technicalView,
  type AgentObservation,
  type InferenceResult,
} from "./diagnostics-report";
import { testNotice, type Tone } from "./provider-model";
import { agentStateEvents, watchAgentConnection } from "./useAgentObservation";
import { diagnosticsOrder, moveDiagnosticModule, type DiagnosticModuleId } from "./diagnostics-order";

type Props = {
  host?: WorkbenchHost;
  workspaceId: string;
  agentConnectionPanel?: ReactNode;
  moduleOrder?: unknown;
  onOrderChange?: (order: DiagnosticModuleId[]) => Promise<void>;
  /** Opens a settings category, and a part of it where the category has parts. */
  onNavigate: (category: SettingsCategory, section?: string) => void;
  onAgent: () => void;
  onHelp: (topic: string) => void;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
};
type Pending =
  | { kind: "inference"; option: ModelRouteOption }
  | { kind: "service"; provider: Row }
  | { kind: "repair-index" };

const statusTones: Record<DiagnosticStatus, Tone> = {
  verified: "success",
  partial: "warning",
  "not-run": "idle",
  failed: "error",
};
/**
 * Connection diagnostics. The default view is eight items a user can read and act on; the
 * technical detail is folded away below them. Nothing here is shown as verified unless the
 * thing itself was exercised.
 */
export default function DiagnosticsPanel({
  host,
  workspaceId,
  agentConnectionPanel,
  moduleOrder,
  onOrderChange,
  onNavigate,
  onAgent,
  onHelp,
  onError,
  onNotice,
}: Props) {
  const [report, setReport] = useState<Row>();
  const [agent, setAgent] = useState<AgentObservation>();
  const [inference, setInference] = useState<InferenceResult | undefined>(() =>
    recallInference(workspaceId),
  );
  /** Checks with a request on its way, by the ticket of that request. */
  const [running, setRunning] = useState<Record<string, number>>({});
  const [problems, setProblems] = useState<
    Partial<Record<DiagnosticCheckId, string>>
  >({});
  const [pending, setPending] = useState<Pending>();
  const [inferenceRequest, setInferenceRequest] = useState("");
  const [action, setAction] = useState("");
  const [version, setVersion] = useState<string>();
  const [hidePaths, setHidePaths] = useState(true);
  const [manualCopy, setManualCopy] = useState("");
  const [detailId, setDetailId] = useState<string>();
  const [showRules, setShowRules] = useState(false);
  const tickets = useRef(checkTickets());
  const agentGuard = useRef(latestOnly());
  const alive = useRef(true);
  const [ordering, setOrdering] = useState(false);
  const order = diagnosticsOrder(moduleOrder);
  async function moveModule(id: DiagnosticModuleId, direction: -1 | 1) {
    if (!onOrderChange || ordering) return;
    setOrdering(true);
    try { await onOrderChange(moveDiagnosticModule(order, id, direction)); }
    catch (error) { onError("保存诊断模块顺序 · " + errorText(error)); }
    finally { setOrdering(false); }
  }
  function orderButtons(id: DiagnosticModuleId, title: string) {
    if (!onOrderChange) return null;
    return <ActionMenu label={`${title}顺序`} iconOnly disabled={ordering} actions={[
      { id: "up", label: `上移${title}`, disabled: order.indexOf(id) === 0, run: () => void moveModule(id, -1) },
      { id: "down", label: `下移${title}`, disabled: order.indexOf(id) === order.length - 1, run: () => void moveModule(id, 1) },
    ]} />;
  }

  async function refreshAgent(): Promise<AgentObservation> {
    const ticket = agentGuard.current.next();
    let observed: AgentObservation;
    try {
      observed = observeAgent(await call("agent.state"));
    } catch (e) {
      observed = observeAgent(undefined, errorText(e));
    }
    if (agentGuard.current.isCurrent(ticket)) {
      setAgent(observed);
      // An answer obtained through a connection that has since been closed or replaced
      // says nothing about the current one: it is dropped, not kept for a later match.
      const held = recallInference(workspaceId);
      if (held && held.fingerprint !== agentFingerprint(observed)) {
        rememberInference(workspaceId, undefined);
        setInference(undefined);
      }
    }
    return observed;
  }
  async function runOne(id: DiagnosticCheckId, rescan: boolean) {
    const taken = tickets.current.begin([id]);
    setRunning((old) => ({ ...old, ...Object.fromEntries(taken) }));
    const agentState = id === "models" ? refreshAgent() : undefined;
    try {
      const fresh = await call("diagnostics.run", { only: [id], rescan });
      // A check that was asked for again in the meantime keeps waiting for the newer answer.
      const current = tickets.current.stillCurrent(taken);
      if (current.length) {
        setReport((old) => mergeReports(old, keepChecks(fresh, current)));
        setProblems((old) =>
          Object.fromEntries(
            Object.entries(old).filter(([check]) => check !== id),
          ),
        );
      }
    } catch (e) {
      const message = errorText(e);
      if (tickets.current.stillCurrent(taken).length)
        setProblems((old) => ({ ...old, [id]: message }));
    } finally {
      await agentState;
      if (alive.current)
        setRunning((old) =>
          Object.fromEntries(
            Object.entries(old).filter(
              ([check, ticket]) => taken.get(check) !== ticket,
            ),
          ),
        );
    }
  }
  /**
   * One request per check: a check that has to wait (a Zotero that does not answer, many
   * attachment files) does not hold back the ones that are already known.
   */
  async function run(ids: DiagnosticCheckId[], rescan = false) {
    await Promise.all(ids.map((id) => runOne(id, rescan)));
  }

  useEffect(() => {
    alive.current = true;
    const outstanding = tickets.current;
    const agentTickets = agentGuard.current;
    void run([...diagnosticCheckIds]);
    getVersion()
      .then((value) => {
        if (alive.current) setVersion(value);
      })
      .catch(() => undefined);
    // From now on a remembered inference test is dropped whenever the agent connects or
    // disconnects, also while this page is closed.
    watchAgentConnection();
    // Connecting or signing in from the agent panel changes what this page should say.
    let stop: (() => void) | undefined;
    let cancelled = false;
    listen<Row>("agent-event", ({ payload }) => {
      const kind = String(payload?.kind);
      if (kind === "status") {
        forgetInference();
        setInference(undefined);
      }
      if (agentStateEvents.includes(kind)) void refreshAgent();
    })
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      })
      .catch(() => undefined);
    return () => {
      alive.current = false;
      cancelled = true;
      stop?.();
      outstanding.cancel();
      agentTickets.cancel();
    };
    // Runs once when the page opens; every later check follows a click.
  }, []);

  async function prepareInference() {
    if (!host) return;
    setAction("prepare-inference");
    try {
      const option = (await host.models.routes()).find(
        (candidate) => candidate.route.kind === "agent",
      );
      if (!option) {
        onError("测试推理 · 当前没有 Agent 连接可以测试。");
        return;
      }
      setPending({ kind: "inference", option });
    } catch (e) {
      onError("测试推理 · " + errorText(e));
    } finally {
      setAction("");
    }
  }
  async function runInference() {
    if (!host) return;
    const requestId = `diagnostics-${crypto.randomUUID()}`;
    setInferenceRequest(requestId);
    // The answer only counts for the connection it came through.
    const before = await refreshAgent();
    let outcome: { result?: Row; error?: unknown };
    try {
      outcome = {
        result: await host.models.run({
          origin: { module: "agent", objectId: "diagnostics" },
          route: { kind: "agent" },
          purpose: inferencePurpose,
          prompt: inferencePrompt,
          requestId,
          conversation: "fresh",
        }),
      };
    } catch (error) {
      outcome = { error };
    }
    const result = inferenceOutcome(
      outcome,
      agentFingerprint(before),
      new Date().toISOString(),
    );
    // Kept for the session, also when the user has left this page in the meantime.
    rememberInference(workspaceId, result);
    if (!alive.current) return;
    setInference(result);
    setInferenceRequest("");
    await refreshAgent();
  }
  async function prepareServiceTest(serviceId: string) {
    setAction(`prepare-service:${serviceId}`);
    try {
      const listing = await call("providers.list");
      const provider = (
        Array.isArray(listing?.items) ? (listing.items as Row[]) : []
      ).find((item) => item.id === serviceId);
      if (!provider) {
        onError("连接测试 · 没有找到这项服务，可能已被删除。");
        return;
      }
      setPending({ kind: "service", provider });
    } catch (e) {
      onError("连接测试 · " + errorText(e));
    } finally {
      setAction("");
    }
  }
  async function confirmed(chosen: Pending) {
    setPending(undefined);
    if (chosen.kind === "inference") {
      await runInference();
      return;
    }
    if (chosen.kind === "service") {
      const id = String(chosen.provider.id);
      setAction(`service:${id}`);
      try {
        await call("providers.test", { id });
      } catch (e) {
        onError("连接测试 · " + errorText(e));
      } finally {
        if (alive.current) {
          setAction("");
          // The outcome is read back from Core, which is where it is remembered.
          await run(["models", "translate"]);
        }
      }
      return;
    }
    setAction("repair-index");
    try {
      const result = await call("diagnostics.repair", {
        target: "fulltext-index",
        confirmed: true,
      });
      onNotice(`已重建全文检索索引（${result.chunks} 个原文片段）。`);
    } catch (e) {
      onError("重建检索索引 · " + errorText(e));
    } finally {
      if (alive.current) {
        setAction("");
        await run(["index"]);
      }
    }
  }
  function perform(view: DiagnosticView, chosen: FixAction) {
    switch (chosen.kind) {
      case "settings":
        onNavigate(chosen.category, chosen.section);
        break;
      case "retry":
        void run([view.id]);
        break;
      case "rescan":
        void run([view.id], true);
        break;
      case "agent":
        onAgent();
        break;
      case "help":
        onHelp(chosen.topic);
        break;
      case "test-inference":
        void prepareInference();
        break;
      case "test-service":
        void prepareServiceTest(chosen.serviceId);
        break;
      case "repair-index":
        setPending({ kind: "repair-index" });
        break;
    }
  }

  const observed = agent || observeAgent(undefined, "尚未读取");
  const views = presentReport(report, observed, inference, {
    canTestInference: Boolean(host),
    problems,
  });
  const counts = statusCounts(views);
  const anyRunning = Object.keys(running).length > 0;
  const userProfile = report?.technical?.environment?.userProfile;
  const fullTechnical = technicalView(report, observed, inference, { version });
  const technical = hidePaths
    ? redactTechnical(fullTechnical, userProfile)
    : fullTechnical;
  const busy = Boolean(action) || Boolean(inferenceRequest);

  async function copyReport() {
    const text = exportDiagnostics(views, fullTechnical, {
      generatedAt: report?.generatedAt,
      redactPaths: hidePaths,
      userProfile,
    });
    try {
      await navigator.clipboard.writeText(text);
      setManualCopy("");
      onNotice(
        hidePaths
          ? "诊断报告已复制。其中不含密钥，用户目录已替换为 %USERPROFILE%。"
          : "诊断报告已复制。其中不含密钥，但包含完整路径。",
      );
    } catch {
      // No clipboard access: the text is shown so that it can be selected and copied.
      setManualCopy(text);
    }
  }
  function fixButton(view: DiagnosticView, fix: Fix | undefined) {
    if (!fix?.action || !fix.actionLabel) return null;
    const chosen = fix.action;
    return (
      <Button
        small
        disabled={busy || view.id in running}
        onClick={() => perform(view, chosen)}
      >
        {fix.actionLabel}
      </Button>
    );
  }

  return (
    <div className="diagnostics-panel">
      {report ? <StatusSummary items={(Object.keys(counts) as DiagnosticStatus[]).map(status => ({ id: status, label: diagnosticStatusLabels[status], count: counts[status], tone: statusTones[status] }))} /> : <p role="status">{anyRunning ? "正在检查连接…" : "尚未取得连接检测结果。"}</p>}
      <div className="toolbar">
        <Button
          variant="primary"
          icon="refresh"
          disabled={anyRunning || busy}
          // Asked for explicitly: the cache directories are read again, not taken from
          // the scan of a moment ago.
          onClick={() => void run([...diagnosticCheckIds], true)}
        >
          {anyRunning ? "正在检查…" : "重新检查"}
        </Button>
        <span role="status" aria-live="polite">
          {anyRunning
            ? // Counts would read "未执行" for items that are merely still being checked.
              `正在检查 ${Object.keys(running).length} 项…`
              : (report?.generatedAt
                ? ` · 最近检查 ${formatTime(report.generatedAt)}`
                : "")}
        </span>
      </div>
      <Button variant="ghost" icon="info" onClick={() => setShowRules(true)}>诊断规则</Button>
      {showRules && <Dialog title="诊断规则" onClose={() => setShowRules(false)}>
        <p>只有实际使用并取得结果的连接才显示已验证。目录存在和协议握手不等同于缓存可用或模型能够回答。</p>
        <dl className="settings-facts">
          {(Object.keys(diagnosticStatusNotes) as DiagnosticStatus[]).map(
            (status) => (
              <div key={status}>
                <dt>
                  <StatusBadge
                    tone={statusTones[status]}
                    label={diagnosticStatusLabels[status]}
                  />
                </dt>
                <dd>{diagnosticStatusNotes[status]}</dd>
              </div>
            ),
          )}
        </dl>
      </Dialog>}

      <div className="diagnostic-list">
        {order.map((moduleId) => {
          if (moduleId === "agent-connection") return agentConnectionPanel ? <article key={moduleId} className="diagnostic-card" aria-labelledby="diagnostic-agent-connection">
            <header><h4 id="diagnostic-agent-connection">Agent 连接</h4>{orderButtons(moduleId, "Agent 连接")}</header>
            {agentConnectionPanel}
          </article> : null;
          const view = views.find(item => item.id === moduleId);
          if (!view) return null;
          const checking = view.id in running;
          // Nothing has been reported for this item yet.
          const waiting =
            checking &&
            (view.id === "models" ? !agent : view.code === "pending");
          const testingInference = view.id === "models" && inferenceRequest;
          return (
            <article
              className="diagnostic-card"
              data-status={view.status}
              key={view.id}
              aria-labelledby={`diagnostic-${view.id}`}
            >
              <header>
                <h4 id={`diagnostic-${view.id}`}>{view.title}</h4>
                {orderButtons(moduleId, view.title)}
                {waiting ? (
                  <StatusIndicator status="loading" label="正在检查…" />
                ) : (
                  <>
                    <StatusBadge
                      tone={statusTones[view.status]}
                      label={view.statusLabel}
                    />
                    <span className="diagnostic-headline">{view.headline}</span>
                    {checking && (
                      <StatusIndicator status="loading" label="正在重新检查…" />
                    )}
                  </>
                )}
                <Button
                  small
                  icon="refresh"
                  disabled={checking || busy}
                  onClick={() => perform(view, view.retry)}
                >
                  {view.retryLabel}
                </Button>
              </header>
              {!waiting && view.status === "failed" && <p className="diagnostic-problem" role="status">{view.explanation}</p>}
              {!waiting && <FactList rows={view.facts.filter(fact => !/路径|目录|命令|说明|错误|记录/.test(fact.label)).slice(0, 4)} />}
              {!waiting && view.routes && (
                <ul className="diagnostic-routes">
                  {view.routes.map((route) => (
                    <li key={route.id}>
                      <StatusBadge
                        tone={statusTones[route.status]}
                        label={diagnosticStatusLabels[route.status]}
                      />
                      <div>
                        <strong>{route.label}</strong>
                        <span>{route.summary}</span>
                      </div>
                      {fixButton(view, route.fix)}
                    </li>
                  ))}
                </ul>
              )}
              {testingInference && (
                <p className="settings-note" role="status">
                  <StatusIndicator
                    status="loading"
                    label="已发送测试问题，正在等待模型回答…"
                  />{" "}
                  <Button
                    small
                    onClick={() => void host?.models.cancel(inferenceRequest)}
                  >
                    取消测试
                  </Button>
                </p>
              )}
              {host && view.id === "models" && <SavedModelRunActivity models={host.models} requestId={inferenceRequest || inference?.modelRunId} saved={inferenceRequest ? undefined : inference?.activity} workspaceId={workspaceId} module="agent" objectId="diagnostics" title="模型连接测试执行过程" live={Boolean(inferenceRequest)} />}
              <div className="diagnostic-item-actions">{!waiting && fixButton(view, view.fixes[0])}<Button small variant="ghost" onClick={() => setDetailId(view.id)}>详情</Button></div>
            </article>
          );
        })}
      </div>
      {detailId && (() => { const view = views.find(item => item.id === detailId); return view && <Dialog title={view.title} onClose={() => setDetailId(undefined)}>
        <div className="diagnostic-detail"><StatusBadge tone={statusTones[view.status]} label={view.statusLabel} /><p>{view.explanation}</p>
          <FactList rows={view.facts} />
          {view.causes.length > 0 && <><h4>可能原因</h4><ul>{view.causes.map((cause, index) => <li key={index}>{cause}</li>)}</ul></>}
          {view.fixes.length > 0 && <><h4>处理方式</h4><ol>{view.fixes.map((fix, index) => <li key={index}><span>{fix.text}</span>{fixButton(view, fix)}</li>)}</ol></>}
          {view.hints.map((hint, index) => <p key={index}>{hint}</p>)}
        </div>
      </Dialog>; })()}

      <details className="diagnostic-advanced">
        <summary>
          排查资料与组件信息
        </summary>
        <p className="muted">
          以下内容面向排查问题，不含任何密钥。上面的八项显示完整路径，便于你在本机定位；这里和复制出去的报告默认把用户目录（含
          Windows 用户名）替换为 %USERPROFILE%。
        </p>
        <p className="muted">
          原始数据中仍包含被抽查文献的标题、附件文件名、工作区目录和 Zotero
          实例标识。把报告发给他人之前请先看一遍。
        </p>
        <label className="checkbox-label">
          <input
            type="checkbox"
            checked={hidePaths}
            onChange={(e) => {
              setHidePaths(e.target.checked);
              setManualCopy("");
            }}
          />
          隐藏用户目录中的用户名
        </label>
        <div className="toolbar">
          <Button icon="export" onClick={() => void copyReport()}>
            复制诊断报告
          </Button>
        </div>
        {manualCopy && (
          <Field
            label="诊断报告文本"
            hint="无法访问剪贴板。请在文本框中全选并复制。"
          >
            <textarea readOnly rows={8} value={manualCopy} />
          </Field>
        )}
        <h4>排查记录</h4>
        <p>{technical.errors.length ? `已保留 ${technical.errors.length} 条问题记录。具体原因和可用操作见上方检查项。` : "已完成的检查没有报告错误。"}</p>
        <p>{technical.tests.length ? `已记录 ${technical.tests.length} 项检查结果。需要进一步排查时，可复制完整报告。` : "还没有检查结果。"}</p>
        <h4>组件版本</h4>
        <FactList rows={technical.versions} />
        <h4>脱敏日志</h4>
        <p>{technical.log.length ? `已保留 ${technical.log.length} 条检查记录，可复制诊断报告查看。` : "还没有检查记录。"}</p>
      </details>

      {pending?.kind === "inference" && (
        <ConfirmDialog
          title="测试推理"
          confirmLabel="发送测试问题"
          confirmDisabled={!pending.option.ready}
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>
            将向当前连接的模型发送一个固定的短问题并等待回答，以确认它确实能推理。问题不包含你的文献、笔记或任何个人内容，也不会写入当前对话。
          </p>
          <FactList
            rows={[
              { label: "连接", value: pending.option.label },
              { label: "模型或方式", value: pending.option.detail },
              { label: "费用", value: pending.option.costNote },
            ]}
          />
          <p>
            <strong>这次测试会消耗你的订阅用量或提供方额度。</strong>
            只有你点击“发送测试问题”后才会发出。
          </p>
          {!pending.option.ready && (
            <p className="settings-alert" role="alert">
              当前不能发送：{pending.option.reason || "连接尚未准备好。"}
            </p>
          )}
        </ConfirmDialog>
      )}
      {pending?.kind === "service" && (
        <ConfirmDialog
          title={`测试“${pending.provider.name}”的连接`}
          confirmLabel="发送测试请求"
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>{testNotice(pending.provider)}</p>
          <p className="muted">{pending.provider.costNote}</p>
        </ConfirmDialog>
      )}
      {pending?.kind === "repair-index" && (
        <ConfirmDialog
          title="重建全文检索索引？"
          confirmLabel="重建索引"
          onCancel={() => setPending(undefined)}
          onConfirm={() => void confirmed(pending)}
        >
          <p>
            将根据已入库的原文片段和笔记重新生成检索索引。原文片段、笔记、证据和
            Zotero 都不会被修改。
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
