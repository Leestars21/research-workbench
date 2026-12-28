import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback, publishWorkspaceFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { GenerationConfig, WorkbenchHost } from "../../shared/contracts";
import { Button, Dialog, Progress, Tabs } from "../../shared/ui";
import { ToggleRow } from "../../shared/ui/WorkbenchControls";
import type { CoreCall } from "../research/types";
import { noRoute, resolveRoute, RoutePicker, type RouteChoice } from "../research/RoutePicker";
import { SummaryMarkdown } from "../summaries/SummaryMarkdown";
import { createTextIndexer, type TextIndexProgress } from "../reader/text-index";
import type { TextDocumentLike } from "../reader/text-extract";
import ResearchRoleEditor from "./ResearchRoleEditor";
import AgentObjectReview from "../agents/AgentObjectReview";
import { researchAgentTask, researchArtifactTask } from "../agents/research-agent-tasks";
import { bindRoleGeneration, canRetryRoleReview, latestRoleRead, previewResearchRole, readRoleCandidate, retryRoleReview, roleStageLabel, roleStepLabel, roleSummary, runResearchRole } from "./role-run";
import ResearchRunPreview from "./ResearchRunPreview";
import ResearchRunOutputs from "./ResearchRunOutputs";
import ResearchRunActivity, { useResearchModelProofs } from "./ResearchRunActivity";
import ResearchCandidates from "./ResearchCandidates";
import { inventoryProof, normalizedCandidateDoi } from "./candidate-view";
import { redactAgentExecutionText } from "../agents/agent-stream-activity";
import "./research-roles.css";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

function ResearchRunInventory({ run }: { run: Row }) {
  const [clock, setClock] = useState(Date.now);
  useEffect(() => { const timer = setInterval(() => setClock(Date.now()), 30000);return () => clearInterval(timer); }, []);
  useEffect(() => { setClock(Date.now()); }, [run.librarySnapshot?.checkedAt, run.libraryAudit?.finalVersionCheck?.checkedAt]);
  const snapshot = run.librarySnapshot || {};
  const finalCheck = run.libraryAudit?.finalVersionCheck;
  const scannedAt = Date.parse(snapshot.checkedAt || run.libraryAudit?.checkedAt || "");
  const finalAt = Date.parse(finalCheck?.checkedAt || "");
  const latestCheck = Number.isFinite(finalAt) && (!Number.isFinite(scannedAt) || finalAt >= scannedAt) ? finalCheck : undefined;
  const proof = inventoryProof(run, clock);
  const verified = proof.verified;
  const failure = latestCheck?.verified === false ? latestCheck.error : snapshot.error || run.libraryAudit?.error;
  const message = failure ? redactAgentExecutionText(errorText(failure)) : "";
  const checkedAt = latestCheck?.checkedAt || snapshot.checkedAt || run.libraryAudit?.checkedAt;
  return <div aria-label="当前 Zotero 库存核验">
    <p role="status">{verified ? "当前 Zotero 库存已核实。" : "库存未核实：已有检索与候选保留，尚不能作为已完成查重的新发现。"}</p>
    {!proof.fresh && proof.checkedAt && <p role="status">库存核验已过期，请重新查询；历史记录和人工决定保留。</p>}
    {!verified && message && <p className="error" role="alert">最新库存核验失败：{message}</p>}
    <p className="muted">核验时间：{Number.isFinite(Date.parse(checkedAt || "")) ? new Date(checkedAt).toLocaleString("zh-CN") : "未记录"} · 扫描记录的文献库版本：{Number.isSafeInteger(snapshot.libraryVersion) ? snapshot.libraryVersion : "未确认"}</p>
    {!verified && <p className="muted">可重新查询 Zotero 并核对候选；连接或库身份问题可在设置的“文献库与 Zotero”中查看。</p>}
  </div>;
}

// Earlier saved role records may omit enabled; only true or that legacy absence is usable.
function roleCanRun(item: Row | undefined): boolean {
  return Boolean(item && typeof item.id === "string" && item.id.trim().length > 0
    && (item.enabled === true || item.enabled === undefined));
}

export default function ResearchRoleWorkspace({ call, host, initialRoleRunId, roleRunRequestId, externalNavigation = false, selectedRoleId, onRolesChange, onRoleChange, onLockedChange }: {
  call: CoreCall; host?: WorkbenchHost; initialRoleRunId?: string; roleRunRequestId?: number; externalNavigation?: boolean;
  selectedRoleId?: string; onRolesChange?: (roles: Row[]) => void; onRoleChange?: (id: string) => void; onLockedChange?: (locked: boolean) => void;
}) {
  const [view, setView] = useState("results");
  const [managing, setManaging] = useState(false);
  const [resultPage, setResultPage] = useState("candidates");
  const [roles, setRoles] = useState<Row[]>([]);
  const [roleListScope, setRoleListScope] = useState<{ workspaceId: ReturnType<typeof getWorkspaceIdentity> }>();
  const [selected, setLocalSelected] = useState(selectedRoleId || "");
  const historyRequest = useRef(0);
  const [historyPending, setHistoryPending] = useState(false);
  function setSelected(id: string) {
    setLocalSelected(id);
    onRoleChange?.(id);
  }
  const [temporary, setTemporary] = useState<Row>();
  const [editing, setEditing] = useState(false);
  const [run, setRun] = useState<Row>();
  const modelProofs = useResearchModelProofs(call, run);
  const [busy, setBusy] = useState("");
  const locked = useRef(false);
  locked.current = Boolean(busy) || editing;
  const [openedRequest, setOpenedRequest] = useState<{ runId: string; requestId?: number; workspaceId: string | undefined }>();
  const [error, setError, errorOrigin] = useFeedbackState();
  const [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [reviewScope, setReviewScope] = useState<"current" | "create">("current");
  const [modelAnalysis, setModelAnalysis] = useState(true);
  const [choice, setChoice] = useState<RouteChoice & { generation?: GenerationConfig }>(noRoute);
  const [linking, setLinking] = useState<Row>();
  const [available, setAvailable] = useState<Row[]>([]);
  const [projectCandidate, setProjectCandidate] = useState<Row>();
  const [availableProjects, setAvailableProjects] = useState<Row[]>([]);
  const [sourceId, setSourceId] = useState("");
  const [sourceConfirmed, setSourceConfirmed] = useState(false);
  const [pendingPdf, setPendingPdf] = useState<string>();
  const [confirmImport, setConfirmImport] = useState(false);
  const [preview, setPreview] = useState<Row>();
  const [activeModelRequest, setActiveModelRequest] = useState("");
  function chooseRole(id: string) {
    ++historyRequest.current;
    setHistoryPending(false);
    setSelected(id); setTemporary(undefined); setRun(undefined); setPreview(undefined);
    setView("results"); setNotice(""); setError("");
  }
  const [deleteRole, setDeleteRole] = useState<Row>();
  const alive = useRef(true), stopping = useRef(false), left = useRef(false), request = useRef("");
  const roleListReady = roleListScope !== undefined && roleListScope.workspaceId === getWorkspaceIdentity();
  const savedRole = roleListReady ? roles.find(role => role.id === selected) : undefined;
  const role = temporary || savedRole || (run?.roleId === selected ? run.configSnapshot : undefined);
  const canStartNew = Boolean(savedRole && role && role.id === savedRole.id && roleCanRun(savedRole) && roleCanRun(role));
  useEffect(() => { setPreview(undefined); }, [selected, temporary, choice.key, choice.generation, modelAnalysis, savedRole?.configVersion]);
  useEffect(() => { setResultPage("candidates"); }, [run?.runId]);
  const visibleReviewScope = savedRole ? reviewScope : "create";
  useEffect(() => { if (selectedRoleId && selectedRoleId !== selected && !busy && !editing) chooseRole(selectedRoleId); }, [selectedRoleId, selected, busy, editing]);
  useEffect(() => {
    if (!roleListReady || selected || selectedRoleId || busy || editing || run || initialRoleRunId || openedRequest || historyPending) return;
    const firstEnabled = roles.find(roleCanRun);
    if (firstEnabled) chooseRole(firstEnabled.id);
  }, [roleListReady, roles, selected, selectedRoleId, busy, editing, run, initialRoleRunId, openedRequest, historyPending]);
  useEffect(() => { onLockedChange?.(Boolean(busy) || editing); return () => onLockedChange?.(false); }, [busy, editing]);
  const activity = (runId: string, workspaceId = getWorkspaceIdentity()) => window.dispatchEvent(new CustomEvent("rwb-research-role-activity", { detail: { workspaceId, runId } }));
  const announcedNotes = useRef(new Set<string>());
  function notesChanged(result: Row, workspaceId = getWorkspaceIdentity()) {
    for (const read of result.reads || []) if (read.noteId && !announcedNotes.current.has(read.noteId)) {
      announcedNotes.current.add(read.noteId);
      window.dispatchEvent(new CustomEvent("rwb-notes-changed", { detail: { workspaceId, noteId: read.noteId, paperId: read.notePaperId || read.paperId } }));
    }
  }

  async function load() {
    const workspaceId = getWorkspaceIdentity();
    try {
      const listed = await call("research.roles.list");
      if (!alive.current || workspaceId !== getWorkspaceIdentity()) return;
      setRoles(listed.items || []);
      setRoleListScope({ workspaceId });
      onRolesChange?.(listed.items || []);
    } catch (failure) {
      if (alive.current && workspaceId === getWorkspaceIdentity()) {
        setRoleListScope(undefined);
        setRoles([]);
        onRolesChange?.([]);
        setError(errorText(failure));
      }
    }
  }
  async function agentRole(intent: "create" | "update") {
    if (!host || busy || editing) return;
    const saved = roles.find(item => item.id === selected);
    if (intent === "update" && !saved) return;
    try {
      await host.openAgentTask(researchAgentTask({
        workspaceId: getWorkspaceIdentity() || "", origin: { module: "discovery", ...(saved && intent === "update" ? { objectId: saved.id } : {}) },
        title: intent === "create" ? "创建调研角色" : `修改调研角色 · ${saved!.name}`, intent,
        sourceVersion: intent === "create" ? `new-role:${crypto.randomUUID()}` : JSON.stringify([saved!.configVersion, saved!.configFingerprint]),
        parser: "research-role", target: intent === "create" ? { kind: "research-role", mode: "create" } : { kind: "research-role", mode: "update", id: saved!.id, expectedVersion: saved!.configVersion, expectedUpdatedAt: saved!.updatedAt, expectedFingerprint: saved!.configFingerprint },
        instructions: `与用户讨论研究方向、问题、关键词、年份窗口、来源筛选、优先级、全文预算和报告规则。修改建议只输出标准 JSON，例如：${JSON.stringify({ kind: "research-role", mode: intent, after: { name: "角色名称", question: "研究问题", queryGroups: [{ id: "core", label: "核心方法", terms: ["calibration independent validation"], weight: 1, minimumQueries: { OpenAlex: 0, Crossref: 0 } }] }, explanation: "中文说明" })}。after 提供需要修改的配置字段，禁止顶层 after.id、版本、updatedAt、origin、sourceSchedule 与运行状态；queryGroups[].id 是必填的检索组标识。创建至少提供 name、question 和有效 queryGroups。保存必须经差异审核，不启动调研或注册日程。`,
        contextRecord: { role: intent === "update" ? saved : undefined, referenceRole: role, temporaryRules: temporary },
      }));
    } catch (failure) { if (alive.current) setError(errorText(failure)); }
  }
  async function openRun(runId: string, requestId?: number) {
    if (locked.current) {
      const error = "请先完成当前配置编辑或调研，再打开历史记录。";
      setError(error);
      window.dispatchEvent(new CustomEvent("rwb-role-run-opened", { detail: { runId, requestId, workspaceId:getWorkspaceIdentity(), error } }));
      return;
    }
    const epoch = ++historyRequest.current, workspaceId = getWorkspaceIdentity();
    setHistoryPending(true);
    setView("results");
    try {
      const saved = await call("research.roles.run.status", { runId });
      if (!alive.current || epoch !== historyRequest.current || workspaceId !== getWorkspaceIdentity()) return;
      if (saved.runId !== runId || saved.mode !== "role" || typeof saved.roleId !== "string" || !saved.roleId.trim()
        || (saved.configSnapshot !== undefined && saved.configSnapshot?.id !== saved.roleId)) throw Error("这一次调研记录的身份无法确认，请刷新历史后重试。");
      setRun(saved); setTemporary(undefined); setSelected(saved.roleId); setError("");
      setOpenedRequest({ runId, requestId, workspaceId });
    } catch (failure) {
      if (alive.current && epoch === historyRequest.current && workspaceId === getWorkspaceIdentity()) {
        setError(errorText(failure));
        window.dispatchEvent(new CustomEvent("rwb-role-run-opened", { detail: { runId, requestId, workspaceId, error: errorText(failure) } }));
      }
    } finally {
      if (alive.current && epoch === historyRequest.current && workspaceId === getWorkspaceIdentity()) setHistoryPending(false);
    }
  }
  useEffect(() => {
    if (run && view === "results" && openedRequest?.runId === run.runId) window.dispatchEvent(new CustomEvent("rwb-role-run-opened", { detail: openedRequest }));
  }, [run, view, openedRequest]);
  useEffect(() => {
    alive.current = true; left.current = false; setHistoryPending(false); setRoleListScope(undefined); setRoles([]); onRolesChange?.([]); void load();
    const open = (event: Event) => { const id = (event as CustomEvent).detail?.runId; if (id) void openRun(id); };
    window.addEventListener("rwb-open-role-run", open);
    return () => { ++historyRequest.current; alive.current = false; left.current = true; stopping.current = true; window.removeEventListener("rwb-open-role-run", open); };
  }, [call]);
  useEffect(() => { if (initialRoleRunId) void openRun(initialRoleRunId, roleRunRequestId); }, [initialRoleRunId, roleRunRequestId, call]);

  async function start(resume?: Row, retryReview = false) {
    if (!alive.current || busy || editing || (!resume && (!role || !canStartNew))
      || (resume && !retryReview && (!role || !resume.runId || resume.roleId !== selected || role.id !== resume.roleId))) return;
    const epoch = ++historyRequest.current;
    const taskWorkspaceId = getWorkspaceIdentity();
    const current = () => alive.current && epoch === historyRequest.current && getWorkspaceIdentity() === taskWorkspaceId;
    let runStarted = false;
    const handedOff = () => runStarted && !alive.current && left.current && historyRequest.current === epoch + 1 && getWorkspaceIdentity() === taskWorkspaceId;
    setHistoryPending(false);
    setBusy("run"); setError(""); setNotice(""); stopping.current = false;
    if (!resume) setRun(undefined);
    try {
      if (resume && (typeof resume.runId !== "string" || !resume.runId.trim() || typeof resume.roleId !== "string" || !resume.roleId.trim()
        || (resume.mode !== undefined && resume.mode !== "role")
        || (resume.configSnapshot !== undefined && resume.configSnapshot?.id !== resume.roleId))) throw Error("历史调研身份不一致，请重新打开原任务后再继续。");
      if (retryReview && (!resume || !host || !resume.generationRequest?.route || !resume.route)) throw Error("重试须使用原任务已保存的模型请求与路线，请先核对原任务。");
      const resolved = !retryReview && !preview?.packet?.generationRequest && !resume?.generationRequest?.route && host && modelAnalysis ? await resolveRoute(host.models, choice) : undefined;
      if (!current()) return;
      if (resolved && "problem" in resolved) throw Error(resolved.problem);
      let continuing = retryReview ? await retryRoleReview(call, resume!) : resume;
      if (!current()) return;
      if (resume && host && modelAnalysis && resolved && "route" in resolved && !resume.generationRequest?.route) continuing = await bindRoleGeneration(call, host.models, resume, resolved.route, resolved.generation, choice.costConfirmed);
      if (!current()) return;
      if (resume && (!continuing || continuing.runId !== resume.runId || continuing.roleId !== resume.roleId
        || (continuing.configSnapshot !== undefined && continuing.configSnapshot?.id !== resume.roleId)
        || (retryReview && ["configSnapshot", "configFingerprint", "configurationSnapshot", "query", "route", "generation", "generationRequest", "roleGeneration"].some(key => JSON.stringify(continuing[key]) !== JSON.stringify(resume[key]))))) {
        throw Error("历史调研身份不一致，请重新打开原任务后再继续。");
      }
      runStarted = true;
      const result = await runResearchRole(call, host?.models, {
        roleId: resume ? resume.roleId : role!.id, overrides: retryReview ? undefined : temporary, question: retryReview ? resume!.query : role!.question,
        route: retryReview ? resume!.route : resolved && "route" in resolved ? resolved.route : undefined,
        generation: retryReview ? resume!.generation : resolved && "generation" in resolved ? resolved.generation : choice.generation,
        costConfirmed: retryReview ? resume!.generationRequest?.costConfirmed === true : choice.costConfirmed,
        modelAnalysis: Boolean(host && (retryReview || modelAnalysis)),
        prepared: resume ? undefined : preview,
        onUpdate: result => { if (current() || handedOff()) { if (resume && (result.runId !== resume.runId || result.roleId !== resume.roleId)) throw Error("历史调研身份不一致，请重新打开原任务后再继续。"); activity(result.runId, taskWorkspaceId); notesChanged(result, taskWorkspaceId); if (current()) setRun(result); } },
        onModelRequest: id => { if (current()) { request.current = id; setActiveModelRequest(id); } },
        shouldStop: () => stopping.current || !current(), leaveOpen: () => left.current || !current(),
      }, continuing);
      if (!current() && !handedOff()) return;
      if (resume && (result.runId !== resume.runId || result.roleId !== resume.roleId)) throw Error("历史调研身份不一致，请重新打开原任务后再继续。");
      activity(result.runId, taskWorkspaceId); notesChanged(result, taskWorkspaceId);
      if (current()) { setRun(result); setNotice(result.state === "waiting" ? "已保存调研检查点，可继续本次任务。" : "调研结果已保存，待全文与覆盖详情在结果中保留。"); }
      else publishWorkspaceFeedback(result.state === "completed" ? "调研结果已保存。" : "调研已保存现有成果，请回到过程与成果查看覆盖缺口或继续任务。", { id: `${result.runId}:${result.state}`, workspaceId: taskWorkspaceId, kind: result.state === "completed" ? "success" : "attention", label: "文献调研" });
    } catch (failure) {
      if (current()) setError(errorText(failure));
      else if (handedOff()) publishWorkspaceFeedback(errorText(failure), { id: `research:${resume?.runId || role!.id}:failed`, workspaceId: taskWorkspaceId, kind: "error", label: "文献调研" });
    }
    finally { if (current()) { setBusy(""); void load(); } }
  }
  async function stop() {
    stopping.current = true;
    try {
      if (request.current && host) await host.models.cancel(request.current);
      if (run) await call("research.roles.run.cancel", { runId: run.runId });
      if (run) activity(run.runId);
      setNotice("正在停止，已经取得的文献与分析将保留。");
    } catch (failure) { setError(errorText(failure)); }
  }
  async function saveRole(draft: Row) {
    const answer = await call("research.roles.save", { role: draft, expectedVersion: draft.configVersion });
    setRoles(current => current.map(role => role.id === draft.id ? answer.role : role)); setTemporary(undefined); setPreview(undefined); setNotice("已保存角色默认规则，新任务采用更新后的版本。");
    onRolesChange?.(roles.map(role => role.id === draft.id ? answer.role : role));
  }
  async function previewRun() {
    if (!savedRole || !role || !canStartNew || busy || editing) return;
    ++historyRequest.current;
    setView("configuration"); setBusy("preview"); setError(""); setPreview(undefined);
    const workspace = getWorkspaceIdentity();
    try {
      const resolved = host && modelAnalysis ? await resolveRoute(host.models, choice) : undefined;
      if (resolved && "problem" in resolved) throw Error(resolved.problem);
      const value = await previewResearchRole(call, host?.models, { roleId: role.id, overrides: temporary, question: role.question,
        route: resolved && "route" in resolved ? resolved.route : undefined, generation: resolved && "generation" in resolved ? resolved.generation : undefined,
        costConfirmed: choice.costConfirmed, modelAnalysis: Boolean(host && modelAnalysis) });
      if (alive.current && workspace === getWorkspaceIdentity()) setPreview(value);
    } catch (failure) { if (alive.current && workspace === getWorkspaceIdentity()) setError(errorText(failure)); }
    finally { if (alive.current && workspace === getWorkspaceIdentity()) setBusy(""); }
  }
  async function manageRole(action: "copy" | "toggle" | "delete", record: Row) {
    if (busy || editing) return;
    setBusy("role"); setError("");
    try {
      if (action === "copy") {
        const result = await call("research.roles.copy", { id: record.id });
        chooseRole(result.role.id); setManaging(false); setView("rules"); setEditing(true);
        setNotice("已创建独立角色副本，可以修改主题和规则。旧角色与历史任务保持。");
      } else if (action === "toggle") {
        await call("research.roles.save", { role: { ...record, enabled: record.enabled === false }, expectedVersion: record.configVersion });
        setNotice(record.enabled === false ? "角色已启用。" : "角色已停用，历史成果仍可查看。");
      } else {
        await call("research.roles.delete", { id: record.id, expectedVersion: record.configVersion, confirmed: true });
        setDeleteRole(undefined); setTemporary(undefined); setNotice("角色已移出角色库，历史运行配置与成果保留。");
      }
      await load();
    } catch (failure) { if (alive.current) setError(errorText(failure)); }
    finally { if (alive.current) setBusy(""); }
  }
  async function importSource(replaceSaved = false) {
    if (!role) return;
    if (!replaceSaved && roles.some(role => role.configVersion > 1)) { setConfirmImport(true); return; }
    setBusy("import"); setError("");
    try { const answer = await call("research.roles.import", { path: role.sourceWorkspace, replaceSaved }); setRoles(answer.items); setTemporary(undefined); setConfirmImport(false); setNotice("已读取原资料目录的当前规则，旧资料和暂停任务保持原状。"); }
    catch (failure) { setError(errorText(failure)); }
    finally { setBusy(""); }
  }
  async function prepareLink(paper: Row) {
    setLinking(paper); setSourceId(""); setSourceConfirmed(false); setPendingPdf(undefined); setError("");
    try {
      const items = await call("papers", { limit: 100, query: "" });
      setAvailable((items.items || []).filter((item: Row) => item.id?.startsWith("local-pdf-") || item.key));
    } catch (failure) { setError(errorText(failure)); }
  }
  async function decideCandidate(paper: Row, action: string) {
    if (!run || busy) return;const owner = getWorkspaceIdentity(), runId = run.runId;
    setBusy("decision");setError("");
    try { const current = await call("research.roles.run.status", { runId });const before = current.items?.find((item: Row) => item.id === paper.id);
      if (!alive.current || owner !== getWorkspaceIdentity()) return;
      if (JSON.stringify(before?.userDecision) !== JSON.stringify(paper.userDecision)) throw Error("这条候选的人工决定已变化，请重新打开该次调研后筛选。");
      const result = await call("research.roles.run.decision", { runId, paperId: paper.id, action, expectedUpdatedAt: current.candidateRevision });if (alive.current && owner === getWorkspaceIdentity()) { setRun(result);activity(runId, owner); } }
    catch (failure) { if (alive.current && owner === getWorkspaceIdentity()) setError(errorText(failure)); }
    finally { if (alive.current && owner === getWorkspaceIdentity()) setBusy(""); }
  }
  async function prepareProject(paper: Row) {
    if (busy || !paper.inLibrary) return;const owner = getWorkspaceIdentity();setBusy("project");setError("");
    try { const result = await call("projects.list", {});if (alive.current && owner === getWorkspaceIdentity()) { setAvailableProjects(result.items || []);setProjectCandidate(paper); } }
    catch (failure) { if (alive.current && owner === getWorkspaceIdentity()) setError(errorText(failure)); }
    finally { if (alive.current && owner === getWorkspaceIdentity()) setBusy(""); }
  }
  async function candidatePaperId(candidate: Row, libraryOnly = false): Promise<string> {
    const owner = getWorkspaceIdentity();
    const expectedLibrary = run?.librarySnapshot?.libraryIdentity;
    const verifyDoi = (paper: Row, original?: Row) => {
      const dois = [candidate.doi, original?.doi, paper.doi].map(normalizedCandidateDoi).filter(Boolean);
      if (new Set(dois).size > 1) throw Error("文献 DOI 与原候选或库存不同，来源尚未核实。");
    };
    if (!libraryOnly && candidate.readingSource?.paperId) {
      const source = await call("paper.get", { paperId: candidate.readingSource.paperId });
      if (owner !== getWorkspaceIdentity()) throw Error("工作区已变化，候选来源查询已停止。");
      if (source.id !== candidate.readingSource.paperId) throw Error("已关联文献身份尚未核实，原来源保留。");
      verifyDoi(source);
      if (source.key && (!expectedLibrary || expectedLibrary === "zotero:unknown-instance:user" || source.libraryIdentity !== expectedLibrary)) throw Error("已关联文献的库身份尚未核实，原来源保留。");
      return source.id;
    }
    if (candidate.matchedZoteroKey) {
      const original = run?.librarySnapshot?.items?.find((row: Row) => row.key === candidate.matchedZoteroKey);
      if (!expectedLibrary || expectedLibrary === "zotero:unknown-instance:user" || !original) throw Error("原库存的文献库身份或条目尚未核实，请先重新核对库存。");
      let paper: Row | undefined;
      try { paper = await call("paper.get", { paperId: candidate.matchedZoteroKey }); }
      catch (failure) { if (!/Query returned no rows/.test(errorText(failure))) throw failure; }
      if (owner !== getWorkspaceIdentity()) throw Error("工作区已变化，候选来源查询已停止。");
      if (!paper) {
        const found = await call("library.search", { query: candidate.title, limit: 100 });
        if (owner !== getWorkspaceIdentity()) throw Error("工作区已变化，候选来源查询已停止。");
        if (found.libraryIdentity !== expectedLibrary) throw Error("当前文献库与原库存不同，来源尚未核实。");
        paper = found.items?.find((row: Row) => row.key === candidate.matchedZoteroKey || row.zoteroKey === candidate.matchedZoteroKey);
      }
      if (!paper?.id || paper.libraryIdentity !== expectedLibrary || ![paper.key, paper.zoteroKey].includes(candidate.matchedZoteroKey)) throw Error("库内文献身份尚未核实，原候选保留。");
      verifyDoi(paper, original);
      return paper.id;
    }
    if (!libraryOnly) {
      const paper = await call("paper.get", { paperId: candidate.id });
      if (owner !== getWorkspaceIdentity()) throw Error("工作区已变化，候选来源查询已停止。");
      verifyDoi(paper);
      if (paper.id === candidate.id) return paper.id;
    }
    throw Error("候选的本地文献身份尚未核实，请关联实际全文后再打开；原候选与筛选记录保留。");
  }
  async function openCandidate(candidate: Row) {
    if (!host || busy) return;const owner = getWorkspaceIdentity();setBusy("paper");setError("");
    try { const id = await candidatePaperId(candidate);if (alive.current && owner === getWorkspaceIdentity()) await host.openPaper(id); }
    catch (failure) { if (alive.current && owner === getWorkspaceIdentity()) setError(errorText(failure)); }
    finally { if (alive.current && owner === getWorkspaceIdentity()) setBusy(""); }
  }
  async function associateCandidate(project: Row) {
    if (!projectCandidate || busy) return;const owner = getWorkspaceIdentity(), candidate = projectCandidate;setBusy("project");setError("");
    try {
      const paperId = await candidatePaperId(candidate, true);
      if (!alive.current || owner !== getWorkspaceIdentity()) return;
      const paper = await call("paper.get", { paperId });
      if (!alive.current || owner !== getWorkspaceIdentity()) return;
      const original = run?.librarySnapshot?.items?.find((row: Row) => row.key === candidate.matchedZoteroKey);
      const dois = [candidate.doi, original?.doi, paper.doi].map(normalizedCandidateDoi).filter(Boolean);
      if (paper?.id !== paperId || paper.libraryIdentity !== run?.librarySnapshot?.libraryIdentity || candidate.matchedZoteroKey && ![paper.key, paper.zoteroKey].includes(candidate.matchedZoteroKey)
        || new Set(dois).size > 1) throw Error("库内文献身份尚未核实，未关联项目。");
      const current = (await call("projects.get", { id: project.id })).project;
      if (!alive.current || owner !== getWorkspaceIdentity()) return;
      await call("projects.save", { id: current.id, expectedUpdatedAt: current.updatedAt, paperIds: [...new Set([...(current.paperIds || []), paper.id])] });
      if (alive.current && owner === getWorkspaceIdentity()) { setProjectCandidate(undefined);setNotice(`已关联项目：${current.name}`); }
    } catch (failure) { if (alive.current && owner === getWorkspaceIdentity()) setError(errorText(failure)); }
    finally { if (alive.current && owner === getWorkspaceIdentity()) setBusy(""); }
  }
  async function choosePdf() {
    try { const path = await open({ title: `关联全文 · ${linking?.title || "论文"}`, filters: [{ name: "PDF论文", extensions: ["pdf"] }] }); if (typeof path === "string") { setPendingPdf(path); setSourceId(""); setSourceConfirmed(false); } }
    catch (failure) { setError(errorText(failure)); }
  }
  async function indexPdf(loaded: Row) {
    const data = Uint8Array.from(atob(loaded.base64), char => char.charCodeAt(0));
    const loading = pdfjs.getDocument({ data });
    const document = await loading.promise;
    try {
      const indexer = createTextIndexer(call);
      const source = { namespace: getWorkspaceIdentity() || "role-reading", paperId: loaded.paperId, attachmentKey: loaded.attachmentKey, sha256: loaded.sha256, document: document as unknown as TextDocumentLike, known: loaded.textIndex, isCancelled: () => !alive.current };
      await indexer.observe(source);
      const progress = (progress: TextIndexProgress) => { if (alive.current && progress.stage === "extracting") setNotice(`读取PDF文本 ${progress.done}/${progress.total}页`); };
      let indexed = await indexer.ensure({ ...source, onProgress: progress });
      if (indexed.status === "current" && indexed.partialPages) {
        indexer.forget(source);
        indexed = await indexer.ensure({ ...source, known: { ...loaded.textIndex, current: false }, onProgress: progress });
      }
      if (indexed.status === "failed") throw Error(indexed.message);
      if (indexed.status === "no-text-layer") throw Error("这个PDF没有文本层，请先提供可读解析；尚未把它记为完成精读。");
      if (indexed.status === "cancelled") throw Error("全文准备已停止，尚未建立完整文本索引。");
      return (indexed.status === "indexed" && indexed.truncated) || (indexed.status === "current" && indexed.partialPages) ? "这个PDF还有页面未纳入文本索引，阅读会保留实际覆盖缺口。" : "可以继续这个候选的全文阅读。";
    } finally { await loading.destroy(); }
  }
  async function linkSource() {
    if (!run || !linking || !sourceConfirmed || !host) return;
    setBusy("link"); setError("");
    try {
      let paperId = sourceId, attachmentKey = "";
      let coverageNotice = "";
      if (pendingPdf) {
        const loaded = await call("reader.load", { path: pendingPdf });
        paperId = loaded.paperId; attachmentKey = loaded.attachmentKey;
        coverageNotice = await indexPdf(loaded);
      } else {
        const chosen = await host.pickAttachment(paperId, "为调研候选关联全文");
        if (!chosen) return;
        attachmentKey = chosen.attachmentKey;
        const loaded = await call("reader.load", { paperId, attachmentKey });
        coverageNotice = await indexPdf(loaded);
      }
      const answer = await call("research.roles.run.link", { runId: run.runId, paperId: linking.id, sourcePaperId: paperId, attachmentKey, identityConfirmed: true });
      setRun(answer.run); activity(answer.run.runId); setLinking(undefined); setNotice(`已关联实际论文。${coverageNotice}`);
    } catch (failure) { setError(errorText(failure)); }
    finally { setBusy(""); }
  }
  async function read(paper: Row) {
    if (!run || !host || busy) return;
    const taskWorkspaceId = getWorkspaceIdentity();
    setBusy("read"); setError("");
    try {
      let current = run;
      if (!current.route) {
        const selected = await resolveRoute(host.models, choice);
        if ("problem" in selected) throw Error(selected.problem);
        current = await bindRoleGeneration(call, host.models, current, selected.route, selected.generation, choice.costConfirmed);
        setRun(current);
      }
      if (current.route?.kind === "provider" && choice.costConfirmed !== true) throw Error("继续全文阅读会使用这个任务原先的API服务，请先确认本次调用费用。");
      const result = await readRoleCandidate(call, host.models, current, paper.id, { costConfirmed: choice.costConfirmed, onRequest: id => { request.current = id; if (alive.current && getWorkspaceIdentity() === taskWorkspaceId) setActiveModelRequest(id); if (id) activity(run.runId, taskWorkspaceId); } });
      activity(result.runId, taskWorkspaceId); notesChanged(result, taskWorkspaceId);
      if (alive.current && getWorkspaceIdentity() === taskWorkspaceId) { setRun(result); if (result.actionNotice) setNotice(result.actionNotice); }
      if (alive.current && getWorkspaceIdentity() === taskWorkspaceId) void load();
    } catch (failure) { if (alive.current && getWorkspaceIdentity() === taskWorkspaceId) setError(errorText(failure)); }
    finally { if (alive.current && getWorkspaceIdentity() === taskWorkspaceId) setBusy(""); }
  }
  const latestReads: Row[] = [...new Map<string, Row>((run?.reads || []).map((read: Row) => [read.paperId, read])).values()];
  const chosen = (run?.items || []).filter((paper: Row) => paper.selected === true);
  const pending = (run?.items || []).filter((paper: Row) => !paper.selected);
  const viewingRun = view === "results" && Boolean(run);

  return <section className="research-roles" aria-label="文献调研角色" data-run-id={viewingRun ? run?.runId : undefined}>
    <div className="research-role-toolbar">
      {externalNavigation ? <h2 className={!viewingRun && !role ? "sr-only" : undefined}>{viewingRun ? run?.roleName || "历史调研" : role?.name || "文献发现"}</h2> : <label>{viewingRun ? "新调研角色" : "调研角色"}<select value={savedRole ? selected : ""} disabled={!roleListReady || Boolean(busy) || editing} onChange={event => chooseRole(event.target.value)}><option value="" disabled>请选择角色</option>{roles.map(role => <option value={role.id} key={role.id}>{role.name}</option>)}</select></label>}
      <Button small disabled={!savedRole || Boolean(busy)} onClick={() => { setView("rules"); setEditing(true); }}>编辑配置</Button>
      <Button small disabled={Boolean(busy) || editing} onClick={() => setManaging(true)}>管理角色库</Button>
      <Button variant="primary" disabled={!canStartNew || Boolean(busy) || editing} onClick={() => void previewRun()}>{busy === "run" ? "正在调研…" : "发起调研"}</Button>
      {busy === "run" && <Button small onClick={() => void stop()}>停止</Button>}
    </div>
    {(view === "results" || view === "configuration") && role && <div className="research-role-intro"><p>{viewingRun ? run?.configSnapshot?.question || run?.question || "历史问题未记录" : role.question || role.background || "配置调研主题后即可发起调研。"}</p>{role.enabled === false && <p className="error" role="status">当前角色已停用。可在管理角色库中启用；历史成果仍可查看。</p>}</div>}
    {run && !savedRole && <p role="status">该角色已移出角色库。此处保留当次运行的配置与成果；新调研请从“管理角色库”创建角色。</p>}
    {(view === "rules" || view === "review") && <div className="toolbar"><Button small onClick={() => { setEditing(false); setView("results"); }}>返回调研</Button><Button small disabled={!host || Boolean(busy) || editing} title={editing ? "保存或取消手动编辑后，可用 Agent 修改已保存配置" : undefined} onClick={() => void agentRole("update")}>用 Agent 修改配置</Button><Button small onClick={() => { setView(view === "review" ? "rules" : "review"); setEditing(false); }}>设计与审核</Button></div>}
    {managing && <Dialog title="管理角色库" onClose={() => setManaging(false)}><div className="toolbar"><Button variant="primary" disabled={!host || Boolean(busy)} onClick={() => { setManaging(false); setView("review"); setReviewScope("create"); void agentRole("create"); }}>新建角色</Button>{role?.sourceWorkspace && <Button small onClick={() => void importSource()}>读取原目录当前规则</Button>}</div><section aria-label="正式调研角色库" className="research-role-management">
      {roles.map(record => <div className="research-role-management-row" key={record.id}><div><strong>{record.name}</strong><p>{record.question}{record.enabled === false ? " · 已停用" : ""}</p></div><div className="research-role-actions">
        <Button small disabled={Boolean(busy) || editing} onClick={() => { chooseRole(record.id); setManaging(false); }}>选择</Button>
        <Button small disabled={Boolean(busy) || editing} onClick={() => { chooseRole(record.id); setManaging(false); setView("rules"); setEditing(true); }}>编辑配置</Button>
        <Button small disabled={Boolean(busy) || editing} onClick={() => void manageRole("copy", record)}>复制</Button>
        <Button small disabled={Boolean(busy) || editing} onClick={() => void manageRole("toggle", record)}>{record.enabled === false ? "启用" : "停用"}</Button>
        <Button small disabled={Boolean(busy) || editing} onClick={() => setDeleteRole(record)}>移出角色库</Button>
      </div></div>)}
      {!roles.length && <p className="empty-state">尚无正式角色。使用“创建角色”，在 Agent 提案中预览、确认并保存。</p>}
    </section></Dialog>}
    {role && !editing && <section className="research-role-details" hidden={view !== "rules"}>
      <p className="research-role-summary">{roleSummary(role)}{temporary ? " · 本次临时规则" : ` · 配置v${role.configVersion}`}</p>
      <dl className="settings-facts"><div><dt>研究问题</dt><dd>{role.question || "未填写"}</dd></div><div><dt>背景</dt><dd>{role.background || "未填写"}</dd></div><div><dt>当前阶段</dt><dd>{(role.stages || []).find((stage: Row) => stage.id === role.primaryStage)?.label || role.primaryStage || "未设置"}</dd></div><div><dt>查询组</dt><dd>{(role.queryGroups || []).filter((group: Row) => group.enabled).map((group: Row) => group.label).join("、") || "未启用"}</dd></div><div><dt>全文阅读</dt><dd>{role.analysisFocus || "按角色默认规则"}</dd></div></dl>
      {role.sourceWorkspace && <p className="research-role-directory">资料源目录：{role.sourceWorkspace}</p>}
    </section>}
    <section className="research-role-options" hidden={view !== "configuration"}>
      <ToggleRow label="模型分析候选与已有全文" checked={modelAnalysis && Boolean(host)} disabled={!host || Boolean(busy)} onChange={event => setModelAnalysis(event.target.checked)} />
      {host && <RoutePicker models={host.models} value={choice} onChange={setChoice} disabled={Boolean(busy)} task="候选分析1次；全文按角色设定的阅读预算逐篇执行。" onOpenSettings={() => host.openSettings("models")} />}
      {!preview && <Button disabled={!canStartNew || Boolean(busy) || editing} onClick={() => void previewRun()}>{busy === "preview" ? "正在核对…" : "核对本次实际配置"}</Button>}
      {preview && <ResearchRunPreview preview={preview} busy={Boolean(busy)} onRefresh={() => void previewRun()} onStart={() => { setView("results"); void start(); }} />}
    </section>
    {notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {host && <section className="research-role-agent-records" hidden={view !== "review"}>
      <label className="research-role-record-scope">记录范围<select aria-label="调研 Agent 记录范围" value={visibleReviewScope} disabled={Boolean(busy) || editing} onChange={event => setReviewScope(event.target.value as "current" | "create")}><option value="current" disabled={!savedRole}>当前角色{savedRole ? ` · ${savedRole.name}` : ""}</option><option value="create">角色创建与发现记录</option></select></label>
      {savedRole && <section hidden={visibleReviewScope !== "current"} aria-label="当前角色修改记录"><AgentObjectReview host={host} origin={{ module: "discovery", objectId: savedRole.id }} objectId={savedRole.id} kind="research-role" object={savedRole} disabled={Boolean(busy) || editing || Boolean(temporary)} onSaved={async record => { if (!alive.current) return; setSelected(record.id); setTemporary(undefined); await load(); }} /></section>}
      <section hidden={visibleReviewScope !== "create"} aria-label="角色创建与发现记录"><AgentObjectReview host={host} origin={{ module: "discovery" }} kind="research-role" disabled={Boolean(busy) || editing || Boolean(temporary)} onSaved={async record => { if (!alive.current) return; setSelected(record.id); await load(); }} /></section>
    </section>}
    {run && <div className="research-role-result" hidden={view !== "results"}>
      {host && <ResearchRunActivity models={host.models} run={run} requestId={activeModelRequest || undefined} proofs={modelProofs} />}
      <div className="research-role-result-title"><span>{roleStageLabel(run)}{run.startedAt ? ` · ${new Date(run.startedAt).toLocaleString("zh-CN")}` : ""}</span>{host && <Button small disabled={Boolean(busy)} onClick={() => void host.openAgentTask(researchArtifactTask(getWorkspaceIdentity() || "", { module: "discovery", objectId: run.runId }, `讨论调研结果 · ${run.roleName}`, run, "解释本次调研的候选、来源覆盖、全文阅读、推荐理由、研究适配与失败原因。只依据已保存结果和实际发送的内容，保留未完成步骤；调整角色规则时另开配置修改任务并经审核。" )).catch(failure => setError(errorText(failure)))}>与 Agent 讨论结果</Button>}</div>
      {busy === "run" && <Progress label={roleStageLabel(run)} value={run.next === "search" && run.totalSources ? 100 * run.completedSources / run.totalSources : undefined} />}
      <ol className="research-role-steps">{(run.steps || []).map((step: Row, i: number) => {
        const label = roleStepLabel(run, step, modelProofs), status = step.status === "completed" && /尚未核实|尚未完成|仍有缺口/.test(label) ? "partial" : step.status;
        return <li key={i} data-status={status}>{step.label}<span>{label}</span></li>;
      })}</ol>
      <div className="research-run-next">{run.review?.message && <p role="status">候选分析：{redactAgentExecutionText(errorText(run.review.message))}</p>}
      {["waiting", "interrupted", "cancelled"].includes(run.state) && !busy && <Button small onClick={() => void start(run)}>继续这个任务</Button>}
      {host && canRetryRoleReview(run) && !busy && <Button small onClick={() => void start(run, true)}>重新分析已有候选</Button>}</div>
      {run.reviewHistory?.length > 0 && <details><summary>此前候选分析尝试（{run.reviewHistory.length}次）</summary>{run.reviewHistory.map((review: Row, index: number) => <p key={index}>{review.finishedAt || review.preparedAt || "未记录时间"}：{review.status === "completed" ? "已有分析仍有成果或库存缺口" : "此前分析未完成"}{review.message ? ` · ${redactAgentExecutionText(errorText(review.message))}` : ""}</p>)}</details>}
      <Tabs label="调研结果内容" active={resultPage} onChange={setResultPage} items={[
        { id: "candidates", label: `候选 ${chosen.length + pending.length}` },
        { id: "report", label: "调研报告" },
        { id: "coverage", label: "覆盖与来源" },
        { id: "outputs", label: "成果文件" },
      ]} />
      <section className="research-role-result-page" role="tabpanel" aria-label="调研候选" hidden={resultPage !== "candidates"}>
      <ResearchCandidates run={run} busy={Boolean(busy)} onDecision={(paper, action) => void decideCandidate(paper, action)} onProject={paper => void prepareProject(paper)} onOpen={paper => void openCandidate(paper)} actions={paper => {
        const reading = latestRoleRead(run, paper);
        const completed = reading?.status === "completed";
        return <>
            {paper.journalInfo?.officialUrl && <Button small variant="ghost" onClick={() => host?.openLink(paper.journalInfo.officialUrl)}>期刊官网</Button>}
            {paper.journalInfo?.ablesciUrl && <Button small variant="ghost" onClick={() => host?.openLink(paper.journalInfo.ablesciUrl)}>ablesci</Button>}
            <Button small disabled={!host || Boolean(busy)} onClick={() => void prepareLink(paper)}>关联全文</Button>
            {(paper.readingSource || paper.inLibrary) && (!completed || reading?.truncated) && <Button small disabled={!host || Boolean(busy)} onClick={() => void read(paper)}>阅读这篇全文</Button>}
            {paper.readingSource && <Button small variant="ghost" onClick={() => host?.openAttachment({ paperId: paper.readingSource.paperId, attachmentKey: paper.readingSource.attachmentKey })}>打开关联PDF</Button>}
            {completed && <span className="muted">{reading.truncated ? "已读本次提供正文，仍有覆盖缺口" : reading.noteSaveError ? "本次正文已读，独立笔记尚未完整保存" : "本次正文阅读完成"}</span>}
            {reading?.noteId && <Button small variant="ghost" onClick={() => host?.openNote(reading.noteId)}>打开阅读笔记</Button>}
        </>;
      }} />
      </section>
      <section className="research-role-result-page research-role-report" role="tabpanel" aria-label="调研报告" hidden={resultPage !== "report"}>
        {run.state === "partial" && <p role="status">本次调研部分完成；原报告与成果保留，章节、推荐核验和来源覆盖的缺口仍需处理。</p>}
        {run.report ? <SummaryMarkdown text={run.report} onLink={href => host?.openLink(href)} /> : <p className="empty-state">本次尚未保存调研报告。</p>}
      </section>
      <section className="research-role-result-page" role="tabpanel" aria-label="调研覆盖与来源" hidden={resultPage !== "coverage"}>
        <Button small disabled={Boolean(busy)} onClick={() => { setBusy("library"); setError(""); void call("research.roles.run.library.refresh", { runId: run.runId }).then(result => { if (alive.current) setRun(result); }).catch(failure => { if (alive.current) setError(errorText(failure)); }).finally(() => { if (alive.current) setBusy(""); }); }}>重新查询 Zotero 并核对候选</Button>
        <ResearchRunInventory run={run} />
        {run.review?.promptCoverage && <p className="muted">候选分析输入：{run.review.promptCoverage.promptBytes}字节，预算{run.review.promptCoverage.budgetBytes}字节；摘要截取{(run.review.promptCoverage.abstracts || []).filter((item: Row) => item.truncated).length}篇，资料截取或省略{(run.review.promptCoverage.inputFiles || []).filter((item: Row) => item.truncated).length}份。完整角色规则与候选身份已保留，历史与可读索引只用于去重，完整输入继续保存在原任务快照。</p>}
        {run.warnings?.length > 0 && <details><summary>已有任务警告</summary>{run.warnings.map((warning: string, i: number) => <p key={i}>{warning}</p>)}</details>}
        {(run.quota?.missing || []).map((gap: Row) => <p key={gap.grade}>{gap.grade}目标{gap.required}篇，实际{gap.actual}篇；缺口保留。</p>)}
        {latestReads.filter((read: Row) => read.status !== "completed" || read.truncated || read.noteSaveError).map((read: Row) => <p key={read.paperId}>{read.title}：{read.noteSaveError || read.message || "尚未完成全文阅读"}</p>)}
        {(run.sources || []).map((source: Row, index: number) => <p key={index}>{source.source} · {source.query} · {source.status === "ok" ? `返回${source.count}篇` : "未完成"}</p>)}
        {(run.candidates || []).filter((paper: Row) => paper.inLibrary || paper.libraryStatus === "unverified" || paper.screeningStatus === "already-in-library" || paper.possibleDuplicate).map((paper: Row) => <details key={paper.id}><summary>{paper.title} · {paper.inLibrary ? "已收录" : paper.possibleDuplicate ? "疑似重复" : "库存未核实"}</summary><p>{paper.screeningReason || paper.novelty?.reason}</p>{(paper.libraryMatches || paper.novelty?.matches || []).map((match: Row, index: number) => <p key={index}>{match.title || match.itemKey} · {match.basis || match.matchType}</p>)}</details>)}
        <details><summary>任务快照与去重规则</summary><p>日记记录仅用于避免重复推荐。所有结果保留任务启动时的角色、生成参数和期刊信息快照。</p></details>
      </section>
      <section className="research-role-result-page" role="tabpanel" aria-label="调研成果文件" hidden={resultPage !== "outputs"}><ResearchRunOutputs call={call} host={host} run={run} /></section>
    </div>}
    {!run && view === "results" && <p className="empty-state">开始调研或从左侧打开历史任务，在此查看候选与来源覆盖。</p>}
    {editing && savedRole && role && <section hidden={view !== "rules"}><ResearchRoleEditor embedded role={role} host={host} onClose={() => { setEditing(false); setView("results"); }} onApply={draft => { setTemporary(draft); setNotice("已用于下次任务，角色默认规则尚未改动。"); }} onSave={saveRole} /></section>}
    {deleteRole && <Dialog title="移出调研角色" onClose={() => { if (!busy) setDeleteRole(undefined); }}><p>将“{deleteRole.name}”移出正式角色库。此前运行的配置快照、候选与成果继续保留。</p><div className="research-role-actions"><Button disabled={Boolean(busy)} onClick={() => setDeleteRole(undefined)}>取消</Button><Button disabled={Boolean(busy)} onClick={() => void manageRole("delete", deleteRole)}>确认移出</Button></div></Dialog>}
    {projectCandidate && <Dialog title="关联已收录文献到项目" onClose={() => { if (!busy) setProjectCandidate(undefined); }}><p>{projectCandidate.title}</p>{availableProjects.map(project => <Button key={project.id} disabled={Boolean(busy)} onClick={() => void associateCandidate(project)}>{project.name}</Button>)}{!availableProjects.length && <p>尚无项目，请先在科研项目页创建。</p>}</Dialog>}
    {confirmImport && <Dialog title="读取原目录当前规则" onClose={() => setConfirmImport(false)}><p>已经保存了角色配置。可以保留目前的自定义规则，也可以把两个角色替换为原目录中的当前规则。旧任务与历史结果继续使用原快照。</p><div className="research-role-actions"><Button disabled={busy === "import"} onClick={() => setConfirmImport(false)}>保留当前规则</Button><Button variant="primary" disabled={busy === "import"} onClick={() => void importSource(true)}>{busy === "import" ? "正在读取…" : "替换为原目录规则"}</Button></div></Dialog>}
    {linking && <Dialog title="关联候选的实际全文" onClose={() => { if (busy !== "link") setLinking(undefined); }}>
      <p>{linking.title}</p>
      <Button small disabled={busy === "link"} onClick={() => void choosePdf()}>选择本地PDF</Button>
      {pendingPdf && <p className="muted">已选择：{pendingPdf}</p>}
      <label className="research-role-link-source">或选择已保存的文献<select value={sourceId} disabled={busy === "link"} onChange={event => { setSourceId(event.target.value); setPendingPdf(undefined); setSourceConfirmed(false); }}><option value="">请选择</option>{available.map(paper => <option key={paper.id} value={paper.id}>{paper.title}</option>)}</select></label>
      <label className="research-role-check"><input type="checkbox" checked={sourceConfirmed} onChange={event => setSourceConfirmed(event.target.checked)} />我已核对所选全文就是这篇候选论文。</label>
      <p className="muted">本地PDF保留原文件，工作站读取文本与来源指纹；已存在Zotero的文献可补充背景阅读，不计入新候选配额。</p>
      <Button variant="primary" disabled={(!pendingPdf && !sourceId) || !sourceConfirmed || busy === "link"} onClick={() => void linkSource()}>{busy === "link" ? "正在准备全文…" : "确认关联"}</Button>
    </Dialog>}
  </section>;
}
