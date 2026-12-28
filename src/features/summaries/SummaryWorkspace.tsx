import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { call, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { TaskOpenTarget } from "../../shared/task-open-receipt";
import {
  latestOnly,
  type AttachmentRef,
  type ModelRouteOption,
  type GenerationConfig,
  type SummaryTarget,
  type WorkbenchHost,
} from "../../shared/contracts";
import { Button, Dialog, EmptyState, Progress, Tabs } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import { SummaryResults } from "./SummaryResults";
import { SummaryMarkdown } from "./SummaryMarkdown";
import SummaryLibrary from "./SummaryLibrary";
import {
  batchProgress,
  routeKey,
  type AttachmentScope,
  type BatchItem,
  type BatchOptions,
  type BatchState,
  type CheckOptions,
} from "./summary-batch.ts";
import {
  describePlan,
  costConfirmationText,
  failureLabel,
  formatTime,
  itemStatusLabels,
  itemTone,
  levelInfo,
  planConfirmationKey,
  retryCallsForItem,
  stepStatusLabels,
  versionTitle,
  type Plan,
} from "./summary-format.ts";
import { summarySession } from "./summary-session.ts";
import GenerationChoice from "../settings/GenerationChoice";
import ModelRunActivity from "../agents/ModelRunActivity";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import { generationChoiceProblem, generationSelection } from "../settings/generation-model";
import "./summaries.css";

export type SummaryWorkspaceProps = {
  host: WorkbenchHost;
  /** What `host.openSummary` was called with. A target with other content re-targets the view. */
  target?: SummaryTarget | null;
  /**
   * Changes on every `host.openSummary` call (a counter or a timestamp), so that opening
   * the same paper again brings the view back to it. Optional.
   */
  requestId?: string | number;
  /** Opens a saved result from the task centre. */
  focusSummaryId?: string;
  /** Loads an unfinished record for review; the user still starts the continuation. */
  continueRunId?: string;
  taskOpenTarget?: TaskOpenTarget;
  view?: "manage" | "generate" | "results";
  onLocationChange?: (location: { view: "manage" | "generate" | "results"; paperId?: string; summaryId?: string; runId?: string }) => void;
  /** Ids of the papers ticked in the library list. */
  checkedPaperIds?: string[];
  /** The collection the library is showing. */
  collection?: { key: string; name?: string } | null;
};

type ScopeChoice = { id: string; label: string; args: Row; key: string; collection: boolean };
type ListFilter = "all" | "attention" | "ready" | "finished" | "existing";

const WITH_REPORT = ["running", "done", "incomplete", "failed", "cancelled"];
const filters: Record<ListFilter, (item: BatchItem) => boolean> = {
  all: () => true,
  attention: (item) => ["needs-attachment", "abstract-only", "unavailable", "failed", "cancelled"].includes(item.status),
  ready: (item) => ["queued", "ready", "running"].includes(item.status),
  finished: (item) => ["done", "incomplete"].includes(item.status),
  existing: (item) => ["existing", "skipped"].includes(item.status),
};
const MAX_ROWS = 300;

/**
 * The AI summary workspace: choose what to summarise (one paper, the ticked papers or a
 * collection), a template and a model route, see what was checked for every paper, run the
 * generation with real progress, and read, edit and reuse the results.
 */
export default function SummaryWorkspace({ host, target, requestId, focusSummaryId: requestedSummaryId, continueRunId, taskOpenTarget, checkedPaperIds, collection, view, onLocationChange }: SummaryWorkspaceProps) {
  const session = useMemo(() => summarySession(host, { call, models: host.models, notice: (message) => host.notice(message) }), [host]);
  const memo = session.memo;
  const [batchState, setBatchState] = useState<BatchState>(() => session.batch.getState());
  const [tab, setTab] = useState<"manage" | "generate" | "results">(memo.tab || (target ? "generate" : "manage"));
  const [templates, setTemplates] = useState<Row[]>([]);
  const [templateId, setTemplateId] = useState<string>(memo.templateId || "");
  const [routes, setRoutes] = useState<ModelRouteOption[]>([]);
  const [routesError, setRoutesError] = useState("");
  const [routeId, setRouteId] = useState<string>(memo.routeId || "");
  const [generation, setGeneration] = useState<GenerationConfig>(memo.generation || {});
  const [attachmentScope, setAttachmentScope] = useState<AttachmentScope>(memo.attachmentScope || "auto");
  const [allowAbstractOnly, setAllowAbstractOnly] = useState<boolean>(memo.allowAbstractOnly === true);
  const [regenerate, setRegenerate] = useState<boolean>(memo.regenerate === true);
  const [researchQuestion, setResearchQuestion] = useState<string>(memo.researchQuestion || "");
  const [language, setLanguage] = useState<string>(memo.language || "");
  const [costConfirmedFor, setCostConfirmedFor] = useState<string>(memo.costConfirmedFor || "");
  const [scopeId, setScopeId] = useState<string>(memo.scopeId || "");
  const [includeSub, setIncludeSub] = useState<boolean>(memo.includeSub ?? target?.includeSubcollections === true);
  const [loadedKey, setLoadedKey] = useState<string>(memo.loadedScopeKey || "");
  const [targetsInfo, setTargetsInfo] = useState<Row>(memo.targetsInfo || {});
  const [loadingTargets, setLoadingTargets] = useState(false);
  const [targetsError, setTargetsError] = useState("");
  const [checkNonce, setCheckNonce] = useState(0);
  const [filter, setFilter] = useState<ListFilter>("all");
  const [progressFocusRunId, setProgressFocusRunId] = useState("");
  const workspaceElement = useRef<HTMLDivElement>(null);
  const [resultPaperId, setResultPaperId] = useState<string>(memo.resultPaperId || "");
  const [focusSummaryId, setFocusSummaryId] = useState("");
  const [recent, setRecent] = useState<Row[] | null>(null);
  const [recentError, setRecentError] = useState("");
  const [promptPreview, setPromptPreview] = useState<Row | null>(null);
  const targetsGuard = useRef(latestOnly());
  const previewGuard = useRef(latestOnly());
  const requestedRunGuard = useRef(latestOnly());
  const libraryRunGuard = useRef(latestOnly());
  const recentGuard = useRef(latestOnly());
  const explicit = useRef(false);
  const pendingCheck = useRef(false);
  const lastPhase = useRef(batchState.phase);

  // What the view should find again when it is reopened.
  Object.assign(memo, { tab, templateId, routeId, generation, attachmentScope, allowAbstractOnly, regenerate, researchQuestion, language, costConfirmedFor, scopeId, includeSub, resultPaperId });

  useEffect(() => {
    setBatchState(session.batch.getState());
    return session.subscribe(setBatchState);
  }, [session]);

  // ---- templates and model routes
  const loadTemplates = useCallback(async () => {
    try {
      const listed = await call("summaries.templates.list");
      const items: Row[] = listed.items || [];
      setTemplates(items);
      setTemplateId((current) => (items.some((template) => template.id === current) ? current : listed.defaultId || items[0]?.id || ""));
    } catch (problem) {
      host.error(errorText(problem));
    }
  }, [host]);
  const loadRoutes = useCallback(async () => {
    try {
      const options = await host.models.routes();
      setRoutes(options);
      setRoutesError("");
      // Only the connected agent is preselected. An API service spends quota and is never chosen for the user.
      setRouteId((current) => {
        if (options.some((option) => routeKey(option.route) === current)) return current;
        const agent = options.find((option) => option.route.kind === "agent" && option.ready);
        return agent ? routeKey(agent.route) : "";
      });
    } catch (problem) {
      setRoutesError(errorText(problem));
    }
  }, [host]);
  useEffect(() => {
    void loadTemplates();
    void loadRoutes();
  }, [loadTemplates, loadRoutes]);

  const template = templates.find((entry) => entry.id === templateId);
  const route = routes.find((option) => routeKey(option.route) === routeId);
  const busy = ["checking", "running", "cancelling"].includes(batchState.phase);
  const progress = batchProgress(batchState);
  const unfinished = progress.failed + progress.cancelled;

  // ---- what to summarise
  const targetKey = useMemo(() => (target ? JSON.stringify([target.papers || [], target.collectionKey || "", target.templateId || "", requestId ?? ""]) : ""), [target, requestId]);
  useEffect(() => {
    if (!target?.templateId || !templates.length) return;
    if (templates.some(item => item.id === target.templateId)) setTemplateId(target.templateId);
    else host.error("关联的总结模板已不存在，请重新选择模板。");
  }, [target?.templateId, requestId, templates, host]);
  useEffect(() => { if (target?.researchQuestion !== undefined) setResearchQuestion(target.researchQuestion); }, [target?.researchQuestion, requestId]);
  useEffect(() => {
    if (!target && !requestedSummaryId && !continueRunId) { setTab("manage"); memo.tab = "manage"; memo.targetKey = ""; }
  }, [target, requestId, requestedSummaryId, continueRunId, memo]);
  const scopes = useMemo(() => {
    const choices: Array<Omit<ScopeChoice, "key">> = [];
    if (memo.adhoc && memo.adhoc.key === loadedKey)
      choices.push({ id: "adhoc", label: memo.adhoc.label, args: memo.adhoc.args, collection: false });
    const papers = target?.papers || [];
    if (papers.length)
      choices.push({ id: "target", label: papers.length === 1 ? "指定的 1 篇文献" : `指定的 ${papers.length} 篇文献`, args: { papers }, collection: false });
    if (target?.collectionKey)
      choices.push({ id: "target-collection", label: "指定的分类", args: { collectionKey: target.collectionKey, includeSubcollections: includeSub }, collection: true });
    if (checkedPaperIds?.length)
      choices.push({ id: "checked", label: `列表中勾选的 ${checkedPaperIds.length} 篇`, args: { papers: checkedPaperIds }, collection: false });
    if (collection?.key && collection.key !== target?.collectionKey)
      choices.push({ id: "collection", label: `当前分类：${collection.name || collection.key}`, args: { collectionKey: collection.key, includeSubcollections: includeSub }, collection: true });
    return choices.map((choice): ScopeChoice => ({ ...choice, key: choice.id === "adhoc" ? memo.adhoc.key : JSON.stringify(choice.args) }));
  }, [memo, target, checkedPaperIds, collection, includeSub, loadedKey]);
  const activeScope = scopes.find((choice) => choice.id === scopeId) || scopes[0];
  const desiredKey = activeScope?.key || "";
  const hasReport = batchState.items.some((item) => WITH_REPORT.includes(item.status));
  const stale = Boolean(desiredKey) && desiredKey !== loadedKey;

  // A target the shell just asked for takes over the view.
  useEffect(() => {
    if (!targetKey || memo.targetKey === targetKey) return;
    memo.targetKey = targetKey;
    explicit.current = true;
    setScopeId(target?.papers?.length ? "target" : "target-collection");
    setTab("generate");
    memo.autoOpenKey = "";
    if (target?.papers?.length === 1 && !view && !requestedSummaryId) {
      const first = target.papers[0];
      setResultPaperId(typeof first === "string" ? first : first.paperId);
      // Asked for one paper: if it turns out to have a summary, that is what gets shown.
      // Only this request does so; choosing the scope by hand later stays on this tab.
      memo.autoOpenKey = JSON.stringify({ papers: target.papers });
    }
  }, [memo, target, targetKey, view, requestedSummaryId]);
  useEffect(() => {
    if (!requestedSummaryId || target?.papers?.length !== 1) return;
    const first = target.papers[0];
    setResultPaperId(typeof first === "string" ? first : first.paperId);
    setFocusSummaryId(requestedSummaryId);
    setTab("results");
    memo.tab = "results";
  }, [requestedSummaryId, requestId, target, memo, session]);
  useEffect(() => {
    if (!view) return;
    setTab(view);
    if (view === "results" && target?.papers?.length === 1) {
      const first = target.papers[0]; setResultPaperId(typeof first === "string" ? first : first.paperId); setFocusSummaryId(requestedSummaryId || "");
    }
  }, [view, targetKey, requestedSummaryId]);

  const loadScope = useCallback(
    async (choice: ScopeChoice) => {
      if (session.batch.isBusy()) return;
      const ticket = targetsGuard.current.next();
      setLoadingTargets(true);
      setTargetsError("");
      try {
        const found = await call("summaries.targets", choice.args);
        if (!targetsGuard.current.isCurrent(ticket) || session.batch.isBusy()) return;
        session.batch.load((found.items || []).map((entry: Row) => ({ paperId: entry.paperId, attachmentKey: entry.attachmentKey || "", title: entry.title })));
        const info = { truncated: found.truncated === true, missing: found.missing || [], warnings: found.warnings || [], scope: found.scope || {} };
        Object.assign(memo, { loadedScopeKey: choice.key, targetsInfo: info });
        setTargetsInfo(info);
        setLoadedKey(choice.key);
        setFilter("all");
        setCheckNonce((count) => count + 1);
      } catch (problem) {
        if (targetsGuard.current.isCurrent(ticket)) setTargetsError(errorText(problem));
      } finally {
        if (targetsGuard.current.isCurrent(ticket)) {
          setLoadingTargets(false);
          // The request of the user has been answered, one way or the other.
          explicit.current = false;
        }
      }
    },
    [memo, session],
  );
  useEffect(() => {
    if (!stale || busy || !activeScope) return;
    // The outcome of a finished run stays on screen until the user asks for another list.
    if (hasReport && !explicit.current) return;
    void loadScope(activeScope);
    // `activeScope` is identified by `desiredKey`.
  }, [stale, busy, desiredKey, hasReport, loadScope]);
  useEffect(() => {
    const requests = [targetsGuard.current, previewGuard.current, recentGuard.current, libraryRunGuard.current];
    return () => requests.forEach((guard) => guard.cancel());
  }, []);

  // ---- checking
  const checkOptions: CheckOptions = useMemo(() => ({ templateId, regenerate, allowAbstractOnly, attachmentScope }), [templateId, regenerate, allowAbstractOnly, attachmentScope]);
  const checkOptionsRef = useRef(checkOptions);
  checkOptionsRef.current = checkOptions;
  const requestCheck = useCallback(
    async (only?: string[]) => {
      if (!checkOptionsRef.current.templateId || !session.batch.getState().items.length) return;
      if (session.batch.isBusy()) {
        pendingCheck.current = true;
        return;
      }
      pendingCheck.current = false;
      try {
        await session.batch.check(checkOptionsRef.current, only);
      } catch (problem) {
        host.error(errorText(problem));
      }
    },
    [host, session],
  );
  useEffect(() => {
    void requestCheck();
  }, [requestCheck, checkOptions, loadedKey, checkNonce]);

  // ---- what happens when a check or a run ends
  useEffect(() => {
    const previous = lastPhase.current;
    lastPhase.current = batchState.phase;
    if (busy) return;
    if ((previous === "running" || previous === "cancelling") && (batchState.phase === "finished" || batchState.phase === "stopped")) {
      // The confirmation was given for the task that just ended. (The session tells the
      // shell how the run ended, also when this view is closed.)
      if (batchState.phase === "finished") setCostConfirmedFor("");
      void loadRoutes();
    }
    if (pendingCheck.current) {
      void requestCheck();
      return;
    }
    // Opened for one paper that already has a summary: show it, once.
    if (batchState.phase === "checked" && memo.autoOpenKey && memo.autoOpenKey === loadedKey) {
      memo.autoOpenKey = "";
      const only = batchState.items.length === 1 ? batchState.items[0] : undefined;
      if (only && only.status === "existing" && only.check?.existing?.count > 0) {
        setResultPaperId(only.paperId);
        setTab("results");
        onLocationChange?.({ view: "results", paperId: only.paperId });
      }
    }
  }, [batchState, busy, loadRoutes, loadedKey, memo, requestCheck]);

  // ---- running
  // A cost confirmation covers this list, route, template and these options. Anything that
  // changes what would be processed asks for it again.
  const confirmationOptions = { loadedKey, routeId, route: route?.route || null, generation, templateId,
    templateVersion: template?.version, templateCalls: template?.calls, regenerate, allowAbstractOnly,
    attachmentScope, includeSub, researchQuestion: researchQuestion.trim(), language: language.trim() };
  const prospectiveTaskKey = planConfirmationKey(batchState, confirmationOptions);
  // The in-flight request keeps the approval it was sent with. A later check must match anew.
  const taskKey = busy && memo.runningCostConfirmedFor ? memo.runningCostConfirmedFor : prospectiveTaskKey;
  const costConfirmed = Boolean(route?.needsCostConfirmation) && costConfirmedFor === taskKey;
  const plan = describePlan(batchState, template, route, costConfirmed);
  const costPlan = busy && memo.runningCostPlan ? memo.runningCostPlan as Plan : plan;
  const templateIssues: Row[] = template?.issues || [];
  function batchOptions(): BatchOptions | undefined {
    if (!route || !templateId) return undefined;
    return { ...checkOptions, commandInvocation: target?.commandInvocation, route: { ...route.route }, generation: generationSelection(generation), routeLabel: route.detail ? `${route.label}（${route.detail}）` : route.label, costConfirmed, researchQuestion: researchQuestion.trim(), language: language.trim() };
  }
  async function launch(kind: "start" | "retry" | "item", key = "") {
    if (session.batch.isBusy()) return;
    const options = batchOptions();
    if (!options) {
      host.error("请先选择模板和模型路线。");
      return;
    }
    const generationProblem = generationChoiceProblem(route, generation);
    if (generationProblem) return host.error(generationProblem);
    const current = session.batch.getState();
    const launchKey = planConfirmationKey(current, confirmationOptions);
    const approved = Boolean(route?.needsCostConfirmation) && costConfirmedFor === launchKey;
    const currentPlan = describePlan(current, template, route, approved);
    const chosen = current.items.find(item => item.key === key);
    const calls = kind === "start" ? currentPlan.calls : kind === "item" ? chosen ? retryCallsForItem(chosen) : null : currentPlan.retryCalls;
    if (calls === null || calls <= 0) {
      host.error("本次操作的模型调用次数尚未确认或没有可继续步骤，请重新检查文献或打开未完成记录。");
      return;
    }
    if (route?.needsCostConfirmation && !approved) {
      host.error("处理计划需要重新核对，请确认本次操作的调用次数与 API 费用后再开始。");
      return;
    }
    options.costConfirmed = approved;
    memo.runningCostConfirmedFor = launchKey;
    memo.runningCostPlan = { ...currentPlan,
      papers: kind === "start" ? currentPlan.papers : 0,
      calls: kind === "start" ? calls : 0,
      retryPapers: kind === "start" ? 0 : kind === "item" ? 1 : currentPlan.retryPapers,
      retryCalls: kind === "start" ? 0 : calls,
    };
    memo.runningCostRouteName = route?.label || "";
    try {
      const outcome = kind === "start" ? await session.batch.start(options) : kind === "retry" ? await session.batch.retryFailed(options) : await session.batch.retryItem(key, options);
      if (!outcome.started) {
        if (outcome.reason) host.error(outcome.reason);
        void loadRoutes();
      }
    } finally {
      if (memo.runningCostConfirmedFor === launchKey) {
        delete memo.runningCostConfirmedFor;
        delete memo.runningCostPlan;
        delete memo.runningCostRouteName;
      }
    }
  }
  async function chooseAttachment(item: BatchItem) {
    let chosen: AttachmentRef | null = null;
    try {
      chosen = await host.pickAttachment(item.paperId, "用于 AI 总结");
    } catch (problem) {
      host.error(errorText(problem));
    }
    if (!chosen) return;
    // A check that started meanwhile finishes first; a run does not start by itself.
    await session.batch.whenIdle();
    session.batch.setAttachment(item.key, chosen.attachmentKey);
    await requestCheck([item.key]);
  }
  async function forceItem(item: BatchItem) {
    session.batch.setForced(item.key, true);
    await requestCheck([item.key]);
  }
  async function adoptRun(item: BatchItem, runId: string) {
    try {
      const found = await call("summaries.run.get", { runId });
      session.batch.adopt(item.key, found.run);
    } catch (problem) {
      host.error(errorText(problem));
    }
  }
  /** Prepares a generation for one paper from the results view. It is started by the user as usual. */
  async function prepareSingle(paperId: string, attachmentKey: string, shownTitle: string, run?: Row, isCurrent = () => true) {
    const phase = session.batch.getState().phase;
    if (phase === "running" || phase === "cancelling") {
      host.error("当前任务仍在生成，请等待它结束或先取消。");
      return;
    }
    // A check under way is short and changes nothing; it is allowed to finish.
    await session.batch.whenIdle();
    if (!isCurrent()) return;
    if (session.batch.isBusy()) {
      host.error("当前任务仍在进行，请等待它结束或先取消。");
      return;
    }
    const known = session.batch.getState().items.find((item) => item.paperId === paperId);
    const title = shownTitle || known?.title || run?.paper?.title || paperId;
    const args = { papers: [attachmentKey ? { paperId, attachmentKey } : paperId] };
    const key = `adhoc:${paperId}:${attachmentKey}:${Date.now()}`;
    targetsGuard.current.cancel();
    session.batch.load([{ paperId, attachmentKey, title }]);
    const itemKey = `${paperId}::${attachmentKey}`;
    if (run) session.batch.adopt(itemKey, run);
    else session.batch.setForced(itemKey, true);
    Object.assign(memo, { adhoc: { label: `单篇：${title}`, args, key }, loadedScopeKey: key, targetsInfo: {}, autoOpenKey: "", preparedRunId: run?.id || "" });
    setTargetsInfo({});
    setLoadedKey(key);
    setScopeId("adhoc");
    setFilter("all");
    setTab("generate");
    setCheckNonce((count) => count + 1);
    if (run?.template?.id) setTemplateId(run.template.id);
    onLocationChange?.({ view: "generate", paperId, runId: run?.id });
  }
  useEffect(() => {
    if (!continueRunId || memo.preparedRunId === continueRunId) return;
    if (session.batch.isBusy()) {
      if (session.batch.getState().items.some(item => item.runId === continueRunId && item.paperId === taskOpenTarget?.paperId)) setTab("generate");
      return;
    }
    const requests = requestedRunGuard.current;
    const ticket = requests.next();
    void call("summaries.run.get", { runId: continueRunId }).then(async found => {
      if (!requests.isCurrent(ticket)) return;
      const run = found.run;
      if (!run?.paperId || run.id !== continueRunId || (taskOpenTarget && run.paperId !== taskOpenTarget.paperId)) throw Error("这次总结的文献或任务身份未能确认，请刷新后重试。");
      await prepareSingle(run.paperId, run.source?.consideredAttachmentKey || run.source?.attachmentKey || "", run.paper?.title || "", run, () => requests.isCurrent(ticket));
    }).catch(problem => { if (requests.isCurrent(ticket)) host.error(errorText(problem)); });
    return () => requests.cancel();
  }, [continueRunId, requestId, session, host, taskOpenTarget]);

  const presentTask = useCallback((summaryId?: string) => {
    if (!taskOpenTarget || getWorkspaceIdentity() !== taskOpenTarget.workspaceId) return;
    if (summaryId && (tab !== "results" || resultPaperId !== taskOpenTarget.paperId || summaryId !== taskOpenTarget.summaryId)) return;
    window.dispatchEvent(new CustomEvent("rwb-summary-task-opened", { detail: taskOpenTarget }));
  }, [taskOpenTarget, tab, resultPaperId]);
  useEffect(() => {
    if (!taskOpenTarget?.runId || taskOpenTarget.summaryId) return;
    setFilter("all"); setProgressFocusRunId(taskOpenTarget.runId);
  }, [taskOpenTarget]);
  useEffect(() => {
    if (!taskOpenTarget?.runId || taskOpenTarget.summaryId || tab !== "generate") return;
    if (!batchState.items.some(item => item.runId === taskOpenTarget.runId && item.paperId === taskOpenTarget.paperId)) return;
    const frame = requestAnimationFrame(() => {
      const row = Array.from(workspaceElement.current?.querySelectorAll<HTMLLIElement>("li[data-run-id]") || [])
        .find(element => element.dataset.runId === taskOpenTarget.runId && element.dataset.paperId === taskOpenTarget.paperId);
      if (!row?.isConnected || !row.getClientRects().length) return;
      row.scrollIntoView({ block: "nearest", behavior: "auto" });
      presentTask();
    });
    return () => cancelAnimationFrame(frame);
  }, [taskOpenTarget, tab, batchState, presentTask, filter, progressFocusRunId]);
  async function showPrompts(item: BatchItem) {
    const ticket = previewGuard.current.next();
    setPromptPreview({ title: item.title, loading: true });
    try {
      const rendered = await call("summaries.templates.preview", { templateId, paperId: item.paperId, attachmentKey: item.attachmentKey, researchQuestion: researchQuestion.trim(), language: language.trim() });
      if (previewGuard.current.isCurrent(ticket)) setPromptPreview({ ...rendered, title: item.title });
    } catch (problem) {
      if (previewGuard.current.isCurrent(ticket)) setPromptPreview({ title: item.title, failed: errorText(problem) });
    }
  }
  function openResults(paperId: string, summaryId = "") {
    session.markViewed();
    setResultPaperId(paperId);
    setFocusSummaryId(summaryId);
    setTab("results");
    onLocationChange?.({ view: "results", paperId, summaryId });
  }

  async function prepareSelected(papers: Row[], chosenTemplate: string) {
    if (session.batch.isBusy()) return;
    const args = { papers: papers.map(paper => paper.paperId) };
    const key = `adhoc:selection:${Date.now()}`;
    targetsGuard.current.cancel();
    session.batch.load(papers.map(paper => ({ paperId: paper.paperId, attachmentKey: "", title: paper.title })));
    Object.assign(memo, { adhoc: { label: `所选 ${papers.length} 篇文献`, args, key }, loadedScopeKey: key, targetsInfo: {}, autoOpenKey: "" });
    setTargetsInfo({});
    setLoadedKey(key);
    setScopeId("adhoc");
    setTab("generate");
    setFilter("all");
    onLocationChange?.({ view: "generate" });
    if (chosenTemplate) setTemplateId(chosenTemplate);
    setCheckNonce(count => count + 1);
  }

  async function continueFromLibrary(paper: Row) {
    const ticket = libraryRunGuard.current.next();
    try {
      const found = await call("summaries.run.get", { runId: paper.runId });
      if (!libraryRunGuard.current.isCurrent(ticket) || session.batch.isBusy()) return;
      const run = found.run;
      await prepareSingle(paper.paperId, run.source?.consideredAttachmentKey || run.source?.attachmentKey || "", paper.title, run, () => libraryRunGuard.current.isCurrent(ticket));
    } catch (problem) { if (libraryRunGuard.current.isCurrent(ticket)) host.error(errorText(problem)); }
  }

  // ---- recent results, for a view opened without any paper
  useEffect(() => {
    if (tab !== "results" || resultPaperId) return;
    const ticket = recentGuard.current.next();
    call("summaries.list", {})
      .then((listed) => {
        if (!recentGuard.current.isCurrent(ticket)) return;
        setRecent(listed.items || []);
        setRecentError("");
      })
      .catch((problem) => {
        if (recentGuard.current.isCurrent(ticket)) setRecentError(errorText(problem));
      });
  }, [tab, resultPaperId, progress.finished]);

  const filtered = batchState.items.filter(filters[filter]);
  const progressFocus = batchState.items.find(item => item.runId === progressFocusRunId && item.paperId === taskOpenTarget?.paperId);
  const visible = progressFocus ? [progressFocus, ...filtered.filter(item => item.key !== progressFocus.key)] : filtered;
  const cacheWarning = batchState.items.find((item) => item.check?.warning)?.check?.warning;
  const current = batchState.current ? batchState.items.find((item) => item.key === batchState.current?.key) : undefined;
  const paperChoices = batchState.items.filter((item, index, all) => all.findIndex((other) => other.paperId === item.paperId) === index);
  return (
    <div className="section summary-ui summary-workspace" ref={workspaceElement}>
      <div className="workspace-heading">
        <div>
          <h2>AI 总结 <HelpTip label="AI 总结">查看全库总结情况，按模板生成，并保留来源、历史版本和人工修改。</HelpTip></h2>
        </div>
        <Button onClick={() => host.openSettings("summaryTemplates")}>管理总结模板</Button>
      </div>
      <Tabs
        label="AI 总结视图"
        active={tab}
        onChange={(id) => { const next = id as "manage" | "generate" | "results"; setTab(next); onLocationChange?.({ view: next, ...(next === "results" ? { paperId: resultPaperId, summaryId: focusSummaryId } : {}) }); }}
        items={[
          { id: "manage", label: "全库管理" },
          { id: "generate", label: "生成" },
          { id: "results", label: "结果与历史" },
        ]}
      />

      {tab === "manage" && <SummaryLibrary host={host} templates={templates} state={batchState} onOpen={openResults} onPrepare={(papers, chosenTemplate) => void prepareSelected(papers, chosenTemplate)} onContinue={paper => void continueFromLibrary(paper)} onCancel={() => void session.batch.cancel()} />}

      {tab === "generate" && (
        <>
          <section aria-label="总结范围">
            <h3>范围</h3>
            {scopes.length ? (
              <div className="summary-scope" role="radiogroup" aria-label="要总结的文献">
                {scopes.map((choice) => (
                  <button
                    key={choice.id}
                    type="button"
                    role="radio"
                    aria-checked={choice.id === activeScope?.id}
                    disabled={busy}
                    title={choice.label}
                    onClick={() => {
                      explicit.current = true;
                      setScopeId(choice.id);
                    }}
                  >
                    {choice.label}
                  </button>
                ))}
                {activeScope?.collection && (
                  <label className="summary-check">
                    <input
                      type="checkbox"
                      checked={includeSub}
                      disabled={busy}
                      onChange={(event) => {
                        explicit.current = true;
                        setIncludeSub(event.target.checked);
                      }}
                    />
                    包含子分类
                  </label>
                )}
              </div>
            ) : (
              <EmptyState icon="sparkles" title="还没有选择要总结的文献" description="在文献详情页点“AI 总结”，或在文献列表勾选文献、选中一个分类后再打开这里。已有的总结可以在“结果与历史”中查看。" />
            )}
            {stale && !loadingTargets && (busy || hasReport) && (
              <div className="summary-callout" data-tone="warn" role="status">
                <p>{busy ? "当前任务结束后才能更换范围。" : `范围已变为“${activeScope?.label}”。下面仍是上一次任务的结果。`}</p>
                {!busy && activeScope && (
                  <Button small onClick={() => void loadScope(activeScope)}>
                    载入新的范围
                  </Button>
                )}
              </div>
            )}
            {loadingTargets && (
              <p className="muted" role="status">
                正在读取文献列表…
              </p>
            )}
            {targetsError && (
              <div className="summary-callout" data-tone="danger" role="alert">
                <p>{targetsError}</p>
                {activeScope && (
                  <Button small icon="refresh" onClick={() => void loadScope(activeScope)}>
                    重试
                  </Button>
                )}
              </div>
            )}
            {!loadingTargets && !targetsError && !stale && Boolean(loadedKey) && batchState.items.length === 0 && (
              <p className="summary-callout" data-tone="muted" role="status">
                这个范围内没有可以总结的文献。
              </p>
            )}
            {targetsInfo.truncated && (
              <p className="summary-callout" data-tone="warn">
                这个分类的文献超过 2000 篇，只载入了前 2000 篇。
              </p>
            )}
            {(targetsInfo.warnings || []).length > 0 && (
              <p className="summary-callout" data-tone="warn">
                读取分类时 Zotero 没有完整响应，列表可能来自工作站缓存：{String(targetsInfo.warnings[0]?.warning || "")}
              </p>
            )}
            {(targetsInfo.missing || []).length > 0 && (
              <p className="summary-callout" data-tone="warn">
                有 {targetsInfo.missing.length} 篇文献在工作站中没有记录，未列入。
              </p>
            )}
          </section>

          {batchState.items.length > 0 && (
            <>
              <section aria-label="生成设置">
                <h3>设置</h3>
                <div className="summary-options">
                  <label className="summary-field">
                    <span>模板</span>
                    <select value={templateId} disabled={busy} onChange={(event) => setTemplateId(event.target.value)}>
                      {templates.map((entry) => (
                        <option key={entry.id} value={entry.id}>
                          {entry.name}（{entry.modeLabel}
                          {entry.builtin ? (entry.overridden ? "，已修改" : "") : "，自定义"}）
                        </option>
                      ))}
                    </select>
                    <small className="muted">
                      {template ? `${template.description || ""} 每篇 ${template.calls} 次模型调用；模板版本 v${template.version}。` : "正在读取模板…"}
                    </small>
                  </label>
                  <label className="summary-field">
                    <span>模型路线</span>
                    <select value={routeId} disabled={busy} onChange={(event) => { setRouteId(event.target.value); setGeneration({}); }}>
                      <option value="">请选择…</option>
                      {routes.map((option) => (
                        <option key={routeKey(option.route)} value={routeKey(option.route)}>
                          {option.label}
                          {option.detail ? `（${option.detail}）` : ""}
                          {option.ready ? "" : " · 未就绪"}
                          {option.route.kind === "provider" ? " · 消耗 API 额度" : ""}
                        </option>
                      ))}
                    </select>
                    <small className="muted">
                      {route ? `${route.costNote}${route.ready ? "" : ` ${route.reason || "尚未就绪。"}`}` : routes.length ? "API 服务不会被自动选用。" : "没有可用的模型路线：请连接 Agent，或在设置中配置 API 服务。"}
                    </small>
                  </label>
                  {route && <GenerationChoice option={route} value={generation} disabled={busy} onChange={setGeneration} />}
                  <label className="summary-field">
                    <span>附件范围</span>
                    <select value={attachmentScope} disabled={busy} onChange={(event) => setAttachmentScope(event.target.value as AttachmentScope)}>
                      <option value="auto">首选或唯一的 PDF；有多个时逐篇选择</option>
                      <option value="original">标注为“原文”的附件</option>
                      <option value="translation">标注为“译文”的附件</option>
                    </select>
                    <small className="muted">有多个 PDF 的文献不会被任选一个：没有首选附件或对应角色时需要你来选择。</small>
                  </label>
                  <label className="summary-field">
                    <span>研究问题（可选）</span>
                    <input value={researchQuestion} disabled={busy} maxLength={600} placeholder="留空则使用设置中的研究主题" onChange={(event) => setResearchQuestion(event.target.value)} />
                  </label>
                  <label className="summary-field">
                    <span>输出语言（可选）</span>
                    <input value={language} disabled={busy} maxLength={40} placeholder="留空则使用模板或设置中的语言，默认简体中文" onChange={(event) => setLanguage(event.target.value)} />
                  </label>
                </div>
                <div className="toolbar">
                  <Button small icon="refresh" disabled={busy} onClick={() => void loadRoutes()}>
                    刷新模型路线
                  </Button>
                  <Button small disabled={busy} onClick={() => host.openSettings("models")}>
                    配置 API 服务
                  </Button>
                </div>
                {routesError && (
                  <p className="summary-callout" data-tone="danger" role="alert">
                    无法读取模型路线：{routesError}
                  </p>
                )}
                {templateIssues.length > 0 && (
                  <p className="summary-callout" data-tone="danger" role="alert">
                    这个模板有未解决的问题，不能使用：{templateIssues.map((issue) => issue.message).join("；")}
                  </p>
                )}
                <label className="summary-check">
                  <input type="checkbox" checked={allowAbstractOnly} disabled={busy} onChange={(event) => setAllowAbstractOnly(event.target.checked)} />
                  没有全文的文献仅依据摘要生成（结果会明确标为“仅依据摘要”，不作为全文总结）
                </label>
                <label className="summary-check">
                  <input type="checkbox" checked={regenerate} disabled={busy} onChange={(event) => setRegenerate(event.target.checked)} />
                  已有总结的文献也重新生成（保存为新版本；已有版本和人工修改都保留）
                </label>
              </section>

              <section className="summary-plan" aria-label="处理计划">
                <h3>处理计划</h3>
                {plan.lines.map((line) => (
                  <p key={line}>{line}</p>
                ))}
                {route?.needsCostConfirmation && (
                  <label className="summary-check">
                    <input type="checkbox" checked={costConfirmed} disabled={busy || !route.ready || !((plan.papers > 0 && plan.calls !== null && plan.calls > 0) || (plan.retryPapers > 0 && plan.retryCalls !== null && plan.retryCalls > 0))} onChange={(event) => setCostConfirmedFor(event.target.checked ? taskKey : "")} />
                    {costConfirmationText(costPlan, busy && memo.runningCostRouteName ? memo.runningCostRouteName : route.label)}
                  </label>
                )}
                {plan.blocked && !busy && !(plan.papers === 0 && unfinished > 0 && route?.ready) && <p className="muted">{plan.blocked}</p>}
                <div className="toolbar">
                  {batchState.phase !== "running" && batchState.phase !== "cancelling" && (plan.papers > 0 || unfinished === 0) && (
                    <Button variant="primary" icon="play" disabled={!plan.canStart || templateIssues.length > 0} onClick={() => void launch("start")}>
                      {progress.finished > 0 ? `继续生成（${plan.papers} 篇）` : `开始生成（${plan.papers} 篇）`}
                    </Button>
                  )}
                  {(batchState.phase === "running" || batchState.phase === "cancelling") && (
                    <Button icon="stop" disabled={batchState.phase === "cancelling"} onClick={() => void session.batch.cancel()}>
                      {batchState.phase === "cancelling" ? "正在取消…" : "取消"}
                    </Button>
                  )}
                  {!busy && unfinished > 0 && (
                    <Button variant={plan.papers > 0 ? "secondary" : "primary"} icon="refresh" disabled={!plan.canRetry} onClick={() => void launch("retry")}>
                      继续未完成的 {unfinished} 篇{plan.retryCalls === null ? "（调用数待核对）" : `（${plan.retryCalls} 次调用）`}
                    </Button>
                  )}
                  <Button disabled={busy} onClick={() => void requestCheck()}>
                    重新检查
                  </Button>
                </div>
                {batchState.phase === "checking" && (
                  <div role="status">
                    <Progress label="正在检查文献" />
                    <p className="muted">
                      正在检查：已有总结、附件、全文与解析缓存（{progress.total - progress.unchecked}/{progress.total}）
                    </p>
                  </div>
                )}
                {(batchState.phase === "running" || batchState.phase === "cancelling" || progress.finished > 0) && (
                  <div role="status">
                    <Progress label="生成进度" value={progress.percent} />
                    <p className="muted">
                      已生成 {progress.done}/{progress.planned} 篇
                      {progress.incomplete ? `（其中 ${progress.incomplete} 篇输出不完整）` : ""}；失败 {progress.failed}，取消 {progress.cancelled}，等待 {progress.waiting}。
                      {current && batchState.current ? ` 正在生成《${current.title}》，第 ${batchState.current.stepIndex + 1}/${batchState.current.stepCount} 步：${batchState.current.stepTitle}。` : ""}
                    </p>
                    <ModelRunActivity models={host.models} requestId={batchState.current?.modelRunId} title="当前总结步骤执行过程" />
                  </div>
                )}
                {batchState.stopReason && !busy && (
                  <p className="summary-callout" data-tone="warn" role="status">
                    {batchState.stopReason}
                  </p>
                )}
              </section>

              <section aria-label="文献与检查结果">
                <div className="summary-list-heading">
                  <h3>文献（{batchState.items.length}）</h3>
                  <label className="summary-field inline">
                    <span>显示</span>
                    <select value={filter} onChange={(event) => { setProgressFocusRunId(""); setFilter(event.target.value as ListFilter); }}>
                      <option value="all">全部</option>
                      <option value="attention">需要处理（{progress.needsAttachment + progress.abstractOnly + progress.unavailable + progress.failed + progress.cancelled}）</option>
                      <option value="ready">待生成（{progress.waiting + progress.unchecked + progress.running}）</option>
                      <option value="finished">已生成（{progress.done}）</option>
                      <option value="existing">已有总结或已跳过（{progress.existing + progress.skipped}）</option>
                    </select>
                  </label>
                </div>
                {cacheWarning && (
                  <p className="summary-callout" data-tone="warn" role="status">
                    没有从 Zotero 取得最新的附件与笔记列表，以下检查依据工作站缓存：{String(cacheWarning)}
                  </p>
                )}
                <ul className="summary-list">
                  {visible.slice(0, MAX_ROWS).map((item) => {
                    const check: Row = item.check || {};
                    const attachment: Row = check.attachment || {};
                    const level = item.summary ? levelInfo(item.summary.sourceLevel) : check.expectedLevel ? levelInfo(check.expectedLevel) : undefined;
                    const pending: Row | undefined = !item.runId && !["running", "done", "incomplete"].includes(item.status) ? check.pendingRun : undefined;
                    const usedAttachment = item.summary ? item.summary.source?.attachmentFilename : attachment.label || attachment.filename;
                    const retryCalls = retryCallsForItem(item);
                    return (
                      <li key={item.key} data-status={item.status} data-run-id={item.runId} data-paper-id={item.paperId}>
                        <div className="summary-row">
                          <button type="button" className="summary-title" title={item.title} onClick={() => host.openPaper(item.paperId)}>
                            {item.title}
                          </button>
                          <span className="summary-badge" data-tone={itemTone(item.status)}>
                            {itemStatusLabels[item.status]}
                          </span>
                          {level && (
                            <span className="summary-badge" data-tone={level.tone} title={item.summary ? "实际读取的来源等级" : "预计的来源等级，以生成时实际读取为准"}>
                              {item.summary ? "" : "预计："}
                              {level.label}
                            </span>
                          )}
                        </div>
                        <p className="muted">
                          {usedAttachment ? `附件：${usedAttachment}。` : ""}
                          {item.message}
                          {item.status === "abstract-only" ? " 勾选上面的“仅依据摘要生成”后可以处理。" : ""}
                        </p>
                        {item.steps.length > 0 && (
                          <ol className="summary-steps">
                            {item.steps.map((step) => (
                              <li key={step.id} data-status={step.status}>
                                {step.title}：{stepStatusLabels[step.status] || step.status}
                                {step.truncated ? "（输出被截断）" : ""}
                                {step.error ? `（${failureLabel(step.category)}：${step.error}）` : ""}
                                <SavedModelRunActivity models={host.models} requestId={step.modelRunId} saved={step.activity} text={step.text} module="summaries" objectId={item.runId || ""} title="总结步骤执行过程" />
                                {step.text && ["failed", "cancelled"].includes(step.status) && <details><summary>本步骤返回的未完成正文</summary><SummaryMarkdown text={step.text} onLink={href => host.openLink(href)} /></details>}
                              </li>
                            ))}
                          </ol>
                        )}
                        <div className="toolbar">
                          {item.status === "needs-attachment" && (
                            <Button small variant="primary" disabled={busy} onClick={() => void chooseAttachment(item)}>
                              选择附件
                            </Button>
                          )}
                          {["ready", "queued"].includes(item.status) && attachment.by && attachment.by !== "only-pdf" && (
                            <Button small disabled={busy} onClick={() => void chooseAttachment(item)}>
                              更换附件
                            </Button>
                          )}
                          {item.status === "existing" && (
                            <>
                              <Button small onClick={() => openResults(item.paperId)}>
                                查看已有总结
                              </Button>
                              <Button small disabled={busy} onClick={() => void forceItem(item)}>
                                仍要重新生成
                              </Button>
                            </>
                          )}
                          {(item.status === "done" || item.status === "incomplete") && (
                            <Button small onClick={() => openResults(item.paperId, item.summary?.id || "")}>
                              查看结果
                            </Button>
                          )}
                          {(item.status === "failed" || item.status === "cancelled") && (
                            <Button small disabled={busy || !route?.ready || retryCalls === null || retryCalls === 0 || (route.needsCostConfirmation && !costConfirmed)} onClick={() => void launch("item", item.key)}>
                              {item.runId ? "继续" : "重试"}{retryCalls === null ? "（调用数待核对）" : `（${retryCalls} 次调用，只重做未完成步骤）`}
                            </Button>
                          )}
                          {pending && (
                            <Button small disabled={busy} onClick={() => void adoptRun(item, pending.runId)} title={`上次更新于 ${formatTime(pending.updatedAt)}`}>
                              接续上次未完成的生成（{pending.stepsDone}/{pending.stepsTotal} 步）
                            </Button>
                          )}
                          {["ready", "queued", "existing", "needs-attachment", "abstract-only"].includes(item.status) && (
                            <>
                              <Button small variant="ghost" disabled={!templateId} onClick={() => void showPrompts(item)}>
                                预览提示词
                              </Button>
                              <Button small variant="ghost" disabled={busy} onClick={() => session.batch.skip(item.key)}>
                                跳过
                              </Button>
                            </>
                          )}
                          {item.status === "skipped" && (
                            <Button small variant="ghost" disabled={busy} onClick={() => { session.batch.unskip(item.key); void requestCheck([item.key]); }}>
                              恢复
                            </Button>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ul>
                {visible.length > MAX_ROWS && <p className="muted">列表较长，只显示前 {MAX_ROWS} 篇；可用上面的“显示”筛选。全部 {visible.length} 篇都会被处理。</p>}
                {!visible.length && <p className="muted">没有符合筛选条件的文献。</p>}
              </section>
            </>
          )}
        </>
      )}

      {tab === "results" && (
        <>
          <div className="toolbar">
            {paperChoices.length > 1 && (
              <label className="summary-field inline">
                <span>文献</span>
                <select value={resultPaperId} onChange={(event) => { setResultPaperId(event.target.value); setFocusSummaryId(""); }}>
                  <option value="">最近生成的总结…</option>
                  {paperChoices.map((item) => (
                    <option key={item.paperId} value={item.paperId}>
                      {item.title}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {resultPaperId && (
              <Button small variant="ghost" icon="history" onClick={() => { setResultPaperId(""); setFocusSummaryId(""); }}>
                最近生成的总结
              </Button>
            )}
          </div>
          {resultPaperId ? (
            <SummaryResults
              host={host}
              paperId={resultPaperId}
              focusSummaryId={focusSummaryId}
              focusRequestId={requestId}
              onPresented={presentTask}
              refreshToken={`${progress.finished}:${batchState.phase}:${requestId ?? ""}`}
              activeRunIds={batchState.items.filter((item) => item.status === "running" && item.runId).map((item) => item.runId as string)}
              onRegenerate={(paperId, attachmentKey, title) => void prepareSingle(paperId, attachmentKey, title)}
              onContinueRun={(paperId, run, title) => void prepareSingle(paperId, run.source?.consideredAttachmentKey || run.source?.attachmentKey || "", title, run)}
            />
          ) : recentError ? (
            <p className="summary-callout" data-tone="danger" role="alert">
              无法读取最近的总结：{recentError}
            </p>
          ) : recent === null ? (
            <p className="muted" role="status">
              正在读取最近的总结…
            </p>
          ) : recent.length ? (
            <ul className="summary-list">
              {recent.map((summary) => (
                <li key={summary.id}>
                  <div className="summary-row">
                    <button type="button" className="summary-title" title={summary.paper?.title || summary.paperId} onClick={() => openResults(summary.paperId, summary.id)}>
                      {summary.paper?.title || summary.paperId}
                    </button>
                    <span className="summary-badge" data-tone={levelInfo(summary.sourceLevel).tone}>
                      {levelInfo(summary.sourceLevel).label}
                    </span>
                  </div>
                  <p className="muted">
                    {versionTitle(summary)} · {formatTime(summary.createdAt)} · {summary.model || "模型未报告"}
                    {summary.edited ? " · 已人工修改" : ""}
                    {summary.status === "incomplete" ? " · 不完整" : ""}
                  </p>
                </li>
              ))}
            </ul>
          ) : (
            <EmptyState icon="sparkles" title="还没有生成过总结" description="在“生成”中选择文献、模板和模型路线后开始。" />
          )}
        </>
      )}

      {promptPreview && (
        <Dialog title={`提示词预览：${promptPreview.title}`} onClose={() => { previewGuard.current.cancel(); setPromptPreview(null); }}>
          <div className="summary-prompts">
            {promptPreview.loading && (
              <p className="muted" role="status">
                正在读取这篇文献并渲染提示词…
              </p>
            )}
            {promptPreview.failed && (
              <p className="summary-callout" data-tone="danger" role="alert">
                {promptPreview.failed}
              </p>
            )}
            {promptPreview.ok === false && (
              <p className="summary-callout" data-tone="danger" role="alert">
                模板有问题：{(promptPreview.errors || []).map((issue: Row) => issue.message).join("；")}
              </p>
            )}
            {promptPreview.ok && (
              <>
                <p className="muted">
                  来源等级：{promptPreview.levelLabel}
                  {promptPreview.source?.attachmentFilename ? `；附件：${promptPreview.source.attachmentFilename}` : ""}。 共 {promptPreview.calls} 次模型调用。证据原文作为结构化数据随请求发送，不写在提示词里；这里显示的是实际发送的提示词。
                </p>
                {promptPreview.attachmentNote && (
                  <p className="summary-callout" data-tone="warn">
                    {promptPreview.attachmentNote}
                  </p>
                )}
                {(promptPreview.steps || []).map((step: Row, index: number) => (
                  <details key={step.id} open={index === 0}>
                    <summary>
                      {index + 1}. {step.title}（{step.kind === "merge" ? "整合，读取各阶段结果" : `证据 ${(step.references || []).length} 条，${step.evidenceCharacters} 个字符`}）
                    </summary>
                    <pre tabIndex={0}>{step.prompt}</pre>
                  </details>
                ))}
              </>
            )}
          </div>
        </Dialog>
      )}
    </div>
  );
}
