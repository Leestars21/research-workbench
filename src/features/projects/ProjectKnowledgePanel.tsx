import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { ProjectContextBundle, ProjectKnowledgeScope, WorkbenchHost } from "../../shared/contracts";
import { Markdown } from "../notes/Markdown";
import { PathField } from "../settings/parts";
import { projectKnowledgeTask } from "../agents/research-agent-tasks";
import { GenerationRecord } from "../agents/ReadingSessionBar";
import SavedModelRunActivity from "../agents/SavedModelRunActivity";
import ProjectContextSources, { projectSourceLabels } from "./ProjectContextSources";
import { annotateProjectAnswer, projectCitationPrefix, projectFileStatus, projectFileLocation, projectScopeMatches, repositoryFailure } from "./project-knowledge";
import ContextAnalysisPanel from "../context-analysis/ContextAnalysisPanel";
import { Dialog } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";

const modeLabels = { auto: "按问题检索当前项目", all: "检索项目全部知识", selected: "手动选择项目资料", papers: "仅关联文献", notes: "仅项目笔记" };
const emptySelection = () => ({ paperIds: [] as string[], noteIds: [] as string[], sessionIds: [] as string[], messageIds: [] as string[], fileIds: [] as string[] });

export default function ProjectKnowledgePanel({ host, project, view = "query", disabled = false, pickPath, onSavingChange, onProjectUpdated }: {
  host: WorkbenchHost; project: Row; view?: "materials" | "query" | "history"; disabled?: boolean; pickPath: (directory: boolean) => Promise<string | undefined>; onSavingChange?: (saving: boolean) => void; onProjectUpdated?: () => Promise<void>;
}) {
  const workspaceId = getWorkspaceIdentity() || "", identity = JSON.stringify([workspaceId, project.id, project.updatedAt]);
  const [catalog, setCatalog] = useState<Row[]>([]), [files, setFiles] = useState<Row[]>([]);
  const [path, setPath] = useState(""), [importPreview, setImportPreview] = useState<Row>(), [importConfirmed, setImportConfirmed] = useState(false);
  const [repository, setRepository] = useState(""), [repositoryPaper, setRepositoryPaper] = useState("");
  const [repositoryPreview, setRepositoryPreview] = useState<Row>(), [repositoryConfirmed, setRepositoryConfirmed] = useState(false), [repositoryResult, setRepositoryResult] = useState<Row>();
  const [fileView, setFileView] = useState<Row>(), [question, setQuestion] = useState(String(project.question || ""));
  const [mode, setMode] = useState<ProjectKnowledgeScope["mode"]>("auto"), [selection, setSelection] = useState(emptySelection);
  const [prepared, setPrepared] = useState<ProjectContextBundle>(), [answer, setAnswer] = useState<Row>(), [answerContext, setAnswerContext] = useState<ProjectContextBundle>();
  const [history, setHistory] = useState<Row[]>([]), [pending, setPending] = useState<Row[]>([]);
  const [historyError, setHistoryError] = useState("");
  const [busy, setBusy] = useState(""), [error, setError, errorOrigin] = useFeedbackState();
  const [analysisBusy, setAnalysisBusy] = useState(false);
  const [analysisOpen, setAnalysisOpen] = useState(false);
  const [reveal, setReveal] = useState<{ reference: string; at: number }>();
  const alive = useRef(false), sequence = useRef(0), refreshSequence = useRef(0), active = useRef(0);
  const latestIdentity = useRef(identity), latestDisabled = useRef(disabled), savingCallback = useRef(onSavingChange), saving = useRef(false);
  const disabledRevision = useRef(0), savingTicket = useRef(0);
  const savingSources = useRef({ single: false, analysis: false }), analysisBusyRef = useRef(false);
  if (disabled && !latestDisabled.current) disabledRevision.current++;
  const readyRevision = disabledRevision.current;
  latestIdentity.current = identity; latestDisabled.current = disabled; savingCallback.current = onSavingChange;
  const scopeIdentity = JSON.stringify([identity, question.trim(), mode, selection]);
  const latestScope = useRef(scopeIdentity); latestScope.current = scopeIdentity;
  const questionEdited = useRef(false), previousProject = useRef(JSON.stringify([workspaceId, project.id]));
  const current = (ticket: number) => alive.current && sequence.current === ticket && latestIdentity.current === identity && getWorkspaceIdentity() === workspaceId;
  const currentScope = (ticket: number) => current(ticket) && latestScope.current === scopeIdentity && !latestDisabled.current && disabledRevision.current === readyRevision;
  const locked = Boolean(busy) || disabled || analysisBusy;
  const core = (op: string, args: Row = {}) => callInWorkspace(workspaceId, op, { ...args, ...(op.startsWith("projects.knowledge") || op.startsWith("context.project") ? { projectId: project.id } : {}) });
  function markSavingSource(source: keyof typeof savingSources.current, value: boolean) {
    savingSources.current[source] = value;
    const combined = Object.values(savingSources.current).some(Boolean);
    if (saving.current !== combined) { saving.current = combined; savingCallback.current?.(combined); }
  }
  function markSaving(value: boolean) { markSavingSource("single", value); }

  async function refresh(ticket?: number) {
    const refreshTicket = ++refreshSequence.current;
    const valid = () => alive.current && latestIdentity.current === identity && getWorkspaceIdentity() === workspaceId && refreshSequence.current === refreshTicket && (ticket === undefined || current(ticket));
    const [listed, runs, queue] = await Promise.allSettled([core("projects.knowledge.list"), core("model.runs.list", { workspaceId, module: "projects", objectId: project.id, limit: 20 }), host.models.pendingSaves ? host.models.pendingSaves() : Promise.resolve([])]);
    if (!valid()) return;
    if (listed.status === "rejected") throw listed.reason;
    setFiles(entries(listed.value)); setCatalog(Array.isArray(listed.value.sources) ? listed.value.sources : []);
    const failures: string[] = [];
    const saved: Row[] = [];
    if (runs.status === "rejected") failures.push(`历史任务列表：${errorText(runs.reason)}`);
    if (runs.status === "fulfilled" && runs.value.readFailures?.length) failures.push(`${runs.value.readFailures.length}条历史任务读取或校验失败，原记录已保留`);
    for (const summary of runs.status === "fulfilled" ? entries(runs.value) : []) {
      if (!valid()) return;
      try {
        const response = await core("model.runs.get", { workspaceId, id: summary.id });
        if (!valid()) return;
        const run = response.run;
        if (run?.workspaceId === workspaceId && run.origin?.module === "projects" && run.origin?.objectId === project.id && run.request?.context?.bundleKind === "project" && run.request.context.projectId === project.id) saved.push(run);
      } catch (failure) {
        if (!valid()) return;
        failures.push(`历史任务 ${summary.id}：${errorText(failure)}`);
      }
    }
    if (queue.status === "rejected") failures.push(`待保存记录：${errorText(queue.reason)}`);
    if (valid()) {
      if (runs.status === "fulfilled") setHistory(saved);
      if (runs.status === "fulfilled" && queue.status === "fulfilled") setPending(queue.value.filter(entry => entry.packet?.workspaceId === workspaceId && saved.some(run => run.id === entry.packet.id)));
      setHistoryError(failures.join("；"));
    }
  }
  useEffect(() => {
    alive.current = true; sequence.current++; active.current = 0;
    setBusy(""); setError(""); setPrepared(undefined); setAnswer(undefined); setAnswerContext(undefined); setReveal(undefined);
    setImportPreview(undefined); setImportConfirmed(false); setFileView(undefined); setCatalog([]); setFiles([]); setHistory([]); setPending([]); setHistoryError("");
    setRepositoryPreview(undefined); setRepositoryConfirmed(false);
    const projectKey = JSON.stringify([workspaceId, project.id]);
    if (previousProject.current !== projectKey) { questionEdited.current = false; setPath(""); setSelection(emptySelection()); setMode("auto"); }
    if (!questionEdited.current) setQuestion(String(project.question || ""));
    previousProject.current = projectKey;
    void refresh().catch(failure => { if (alive.current && latestIdentity.current === identity) setError(errorText(failure)); });
    return () => { alive.current = false; sequence.current++; refreshSequence.current++; active.current = 0; savingTicket.current = 0; markSaving(false); };
  }, [identity]);
  useEffect(() => {
    const saved = (event: Event) => {
      if (getWorkspaceIdentity() !== workspaceId || !alive.current || latestIdentity.current !== identity) return;
      void refresh().catch(failure => { if (alive.current && latestIdentity.current === identity) setError(errorText(failure)); });
    };
    window.addEventListener("rwb-model-save-changed", saved);
    return () => window.removeEventListener("rwb-model-save-changed", saved);
  }, [identity]);
  useEffect(() => { setPrepared(undefined); }, [scopeIdentity]);

  async function operate(label: string, action: (ticket: number) => Promise<void>) {
    if (active.current || latestDisabled.current || analysisBusyRef.current) return;
    const ticket = ++sequence.current; active.current = ticket; setBusy(label); setError("");
    try { await action(ticket); } catch (failure) { if (current(ticket)) setError(errorText(failure)); }
    finally { if (active.current === ticket) { active.current = 0; if (current(ticket)) setBusy(""); } }
  }
  function chooseSource(source: Row, checked: boolean) {
    const kind = source.selectionKind as keyof ReturnType<typeof emptySelection>;
    if (locked || !Object.hasOwn(emptySelection(), kind)) return;
    setSelection(value => ({ ...value, [kind]: checked ? [...new Set([...value[kind], source.id])] : value[kind].filter(id => id !== source.id) }));
  }
  async function prepare(ticket: number) {
    const query = question.trim(); if (!query) throw Error("请输入本次项目问题。");
    const scope: ProjectKnowledgeScope = { kind: "project", projectId: project.id, mode, ...(mode === "selected" ? { selected: selection } : {}) };
    const bundle = await core("context.project.build", { question: query, scope });
    if (!currentScope(ticket)) return;
    if (bundle.bundleKind !== "project" || bundle.projectId !== project.id || bundle.question !== query || !projectScopeMatches(bundle.scope, scope)) throw Error("项目资料回执与本次问题不一致，尚未发送模型任务。");
    setPrepared(bundle);
  }
  async function send(ticket: number) {
    if (!prepared?.items.length || prepared.question !== question.trim()) throw Error("请先检索并查看本次项目资料。");
    const bundle = prepared, query = question.trim();
    await core("context.project.verify", { bundle, question: query }); if (!currentScope(ticket)) return;
    await host.openAgentTask(projectKnowledgeTask(workspaceId, project, bundle));
  }
  function showRun(run: Row, queue: Row[] = pending) {
    if (run.workspaceId !== workspaceId || run.origin?.module !== "projects" || run.origin.objectId !== project.id || run.request?.context?.bundleKind !== "project" || run.request.context.projectId !== project.id) throw Error("该任务的项目或工作区身份与当前项目不一致。");
    const packet = queue.find(entry => entry.packet?.workspaceId === workspaceId && entry.packet.id === run.id)?.packet;
    const persistence = packet ? { status: "pending", workspaceId, durable: true } : ["completed", "failed", "cancelled"].includes(run.state) ? { status: "saved", workspaceId, revision: run.revision, durable: true } : undefined;
    const result = packet?.result || run.result;
    setAnswer(result ? { ...result, runId: run.id, persistence } : { failed: true, text: packet?.error?.message || run.error?.message || "上次任务尚未确认结束，原记录已保留。", activity: packet?.error?.activity || run.error?.activity, runId: run.id, persistence }); setAnswerContext(run.request.context); setReveal(undefined);
  }
  async function openRun(ticket: number, id: string) { const [response, queue] = await Promise.all([core("model.runs.get", { workspaceId, id }), host.models.pendingSaves ? host.models.pendingSaves() : Promise.resolve([])]); if (current(ticket)) showRun(response.run, queue); }
  async function retrySave(ticket: number, id: string) {
    if (!id || !host.models.retrySave) return;
    const receipts = await host.models.retrySave(id); if (!current(ticket)) return;
    const saved = receipts.find(receipt => receipt.status === "saved" && receipt.workspaceId === workspaceId); if (!saved) throw Error(receipts[0]?.error || "任务档案仍等待保存；没有再次请求模型。");
    await openRun(ticket, id); await refresh(ticket); if (current(ticket)) host.notice("原任务档案已保存，本次没有再次请求模型。");
  }
  async function pick(ticket: number, directory: boolean) { const selected = await pickPath(directory); if (current(ticket) && !latestDisabled.current && selected) { setPath(selected); setImportPreview(undefined); setImportConfirmed(false); } }
  async function confirmImport(ticket: number) {
    if (!importPreview || !importConfirmed || !current(ticket) || latestDisabled.current) return;
    savingTicket.current = ticket; markSaving(true);
    try { const response = await core("projects.knowledge.import.confirm", { preview: importPreview, confirmed: true }); if (!current(ticket)) return; if (response.file?.projectId !== project.id || response.originalModified !== false || response.versionPreserved !== true) throw Error("资料保存回执不完整，请重新读取当前项目资料。"); setImportPreview(undefined); setImportConfirmed(false); setPrepared(undefined); setFileView(undefined); await refresh(ticket); if (current(ticket)) host.notice(response.reused ? "资料与当前版本一致，已复用保存的副本。" : "项目资料副本已保存，原版本与来源文件保留。"); }
    finally { if (savingTicket.current === ticket) { savingTicket.current = 0; markSaving(false); } }
  }
  async function previewRepository(ticket: number) {
    const response = await core("projects.repository.preview", { projectId: project.id, repository: repository.trim(), ...(repositoryPaper ? { paperId: repositoryPaper } : {}) });
    if (current(ticket)) { setRepositoryPreview(response.preview); setRepositoryConfirmed(false); setRepositoryResult(undefined); }
  }
  async function cloneRepository(ticket: number) {
    if (!repositoryPreview || !repositoryConfirmed || !current(ticket)) return;
    savingTicket.current = ticket; markSaving(true);
    let cloneResult: Row | undefined;
    try {
      const response = await core("projects.repository.clone", { preview: repositoryPreview, confirmed: true });
      if (!current(ticket)) return;
      const completedResult: Row = { ...response.repository, metadataSaved: response.metadataSaved === true, metadataError: response.metadataError };
      cloneResult = completedResult;
      setRepositoryResult(cloneResult); setRepositoryPreview(undefined); setRepositoryConfirmed(false);
      if (!response.cloned) throw Error(repositoryFailure(response.repository?.error) || "仓库未完成克隆，请检查保存的来源记录。");
      // The same explicit action authorizes a managed copy of the newly cloned source.
      setBusy("保存代码资料副本");
      const imported = await core("projects.knowledge.import.preview", { path: response.importPath || response.repository.targetPath });
      if (!current(ticket)) return;
      await core("projects.knowledge.import.confirm", { preview: imported.preview, confirmed: true });
      if (!current(ticket)) return;
      await refresh(ticket);
      setRepositoryResult({ ...cloneResult, managedCopyStatus: "saved" });
      host.notice(completedResult.metadataSaved ? "仓库与资料副本已保存，可在右侧直接提问。" : `仓库与资料副本已保存，来源登记未完成：${completedResult.metadataError || "请重新读取项目来源"}。克隆目录已保留。`);
    } catch (failure) {
      if (current(ticket) && cloneResult?.state === "completed") {
        const message = `仓库已克隆到 ${cloneResult.targetPath}，资料副本保存失败：${errorText(failure)}。可在下方选择该目录并重试导入，无需再次克隆。`;
        setRepositoryResult({ ...cloneResult, managedCopyStatus: "failed", managedCopyError: message });
        throw Error(message);
      }
      throw failure;
    } finally {
      if (savingTicket.current === ticket) { savingTicket.current = 0; markSaving(false); }
      if (current(ticket)) await onProjectUpdated?.();
    }
  }
  function answerLink(href: string) { if (!href.startsWith(projectCitationPrefix)) { host.openLink(href); return; } const reference = href.slice(projectCitationPrefix.length); if (!answerContext?.items.some(item => item.reference === reference)) { setError("此引用未出现在本次任务的实际资料中。"); return; } setReveal({ reference, at: Date.now() }); }
  const fileInventory: Row[] = fileView?.file?.files || fileView?.files || [], previewEntries: Row[] = importPreview?.manifest?.entries || [], previewWarnings: Row[] = importPreview?.warnings || [];

  return <section className="project-knowledge-panel projects-group" aria-label="项目知识检索与分析">
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {historyError && <p className="error" role="alert">部分项目历史未能读取：{historyError}。已核对的项目资料仍可选择；未读取的历史不计为已核验记录。</p>}
    <section hidden={view !== "materials"} className="project-materials"><h3>项目资料 · {files.length}</h3>
      <details><summary>公开代码来源</summary>
        <label>GitHub 仓库<input aria-label="项目 GitHub 仓库" placeholder="owner/repository" value={repository} disabled={locked} onChange={event => { setRepository(event.target.value); setRepositoryPreview(undefined); setRepositoryConfirmed(false); }} /></label>
        <label>对应论文<select aria-label="仓库对应论文" value={repositoryPaper} disabled={locked} onChange={event => { setRepositoryPaper(event.target.value); setRepositoryPreview(undefined); setRepositoryConfirmed(false); }}><option value="">仅登记代码来源</option>{catalog.filter(source => source.sourceKind === "paper" && source.selectionKind === "paperIds").map(source => <option key={source.id} value={source.id}>{source.title || source.id}</option>)}</select></label>
        <button disabled={locked || !repository.trim()} onClick={() => void operate("核对仓库", previewRepository)}>核对仓库并预览</button>
        {busy && <p role="status">{busy}…</p>}
        {repositoryPreview && <div aria-label="项目仓库克隆预览"><p>{repositoryPreview.repository} · commit <code>{repositoryPreview.commit}</code></p><p>论文对应关系：{repositoryPreview.association?.status === "matched" ? "已找到直接依据" : repositoryPreview.association?.status === "not-requested" ? "未选择对应论文" : "尚未核实"} · {(repositoryPreview.association?.basis || repositoryPreview.association?.message)}</p><p>保存到：{repositoryPreview.targetPath}</p><p>只获取公开仓库并保存受管资料副本；不执行代码、安装依赖或覆盖已有目录。外部仓库目录需另行备份。</p><label><input type="checkbox" checked={repositoryConfirmed} disabled={locked} onChange={event => setRepositoryConfirmed(event.target.checked)} />确认本次网络读取、克隆及资料副本保存</label><button disabled={locked || !repositoryConfirmed} onClick={() => void operate("克隆并保存代码资料", cloneRepository)}>确认克隆并保存资料</button><button disabled={locked} onClick={() => { setRepositoryPreview(undefined); setRepositoryConfirmed(false); }}>取消</button></div>}
        {repositoryResult && <p role="status">{repositoryResult.state === "completed" ? "克隆完成" : "克隆未完成"} · {repositoryResult.repository} · {repositoryResult.targetPath}{repositoryResult.managedCopyStatus === "saved" ? " · 资料副本已保存" : ""}{repositoryResult.metadataSaved === false ? ` · 来源登记未完成：${repositoryResult.metadataError || "请重新读取项目"}` : ""}{repositoryResult.managedCopyError ? ` · ${repositoryResult.managedCopyError}` : repositoryResult.error ? ` · ${repositoryFailure(repositoryResult.error)}` : ""}{repositoryResult.state === "completed" ? " · submodule 和 LFS 资料未自动下载" : ""}</p>}
        {(project.repositorySources || []).map((source: Row, index: number) => <p key={`${source.repository}:${source.commit}:${index}`}>{source.repository} · <code>{source.commit}</code> · {source.state === "completed" ? "已克隆" : "未完成"} · {source.targetPath}{source.association?.status !== "matched" ? " · 论文对应关系待核实" : ""}{source.error ? ` · ${repositoryFailure(source.error)}` : ""}</p>)}
      </details>
      <PathField label="资料文件或文件夹" value={path} onChange={value => { setPath(value); setImportPreview(undefined); setImportConfirmed(false); }} disabled={locked} optional />
      <div className="toolbar"><button disabled={locked} onClick={() => void operate("选择文件", ticket => pick(ticket, false))}>选择文件</button><button disabled={locked} onClick={() => void operate("选择目录", ticket => pick(ticket, true))}>选择文件夹</button><button disabled={locked || !path.trim()} onClick={() => void operate("预览导入", async ticket => { const response = await core("projects.knowledge.import.preview", { path: path.trim() }); if (!current(ticket) || latestDisabled.current) return; if (response.preview?.projectId !== project.id) throw Error("导入预览不属于当前项目。"); setImportPreview(response.preview); setImportConfirmed(false); })}>查看导入预览</button></div>
      {importPreview && <div className="project-import-review" aria-label="项目资料导入预览"><h4>{importPreview.name}</h4><p>{importPreview.sourceKind === "directory" ? "目录" : "文件"} · {previewEntries.filter(entry => entry.kind === "file").length} 个文件{previewWarnings.some(warning => warning.code === "not-searchable-text") ? " · 包含尚无可检索文字的文件" : " · 将按支持的文字格式检索"}</p>{importPreview.existing ? <p>当前项目已有同名资料 v{importPreview.expectedVersion}。内容变化后会保存新版本，旧版本保留；内容相同时复用已有版本。</p> : <p>将保存为当前项目的新资料副本。</p>}<ul>{previewEntries.map(entry => <li key={entry.relativePath}><code>{entry.relativePath}</code> · {entry.kind === "directory" ? "目录" : `${entry.bytes} 字节`}</li>)}</ul>{previewWarnings.map((warning, index) => <p key={index}>{warning.path ? `${warning.path}：` : ""}{warning.message || warning.reason || String(warning)}</p>)}<label><input type="checkbox" checked={importConfirmed} disabled={locked} onChange={event => setImportConfirmed(event.target.checked)} />我已核对文件清单和版本处理，确认导入资料副本</label><div className="toolbar"><button disabled={locked || !importConfirmed} onClick={() => void operate("保存资料", confirmImport)}>确认导入资料副本</button><button disabled={locked} onClick={() => { setImportPreview(undefined); setImportConfirmed(false); }}>取消导入</button></div></div>}
      <ul className="projects-records">{files.map(file => <li key={file.id}><button disabled={locked} onClick={() => void operate("读取资料", async ticket => { const view = await core("projects.knowledge.read", { id: file.id }); if (current(ticket)) setFileView(view); })}>{file.name || file.id} · v{file.version}</button><span>{projectFileStatus(file)}</span></li>)}</ul>
      {fileView && <div className="project-file-view" aria-label="项目资料内容"><h4>{fileView.file?.name || "资料内容"} · v{fileView.file?.version}</h4>{typeof fileView.text === "string" ? <><p>已显示 {fileView.characters} / {fileView.totalCharacters} 字符{fileView.truncated ? " · 内容已截断" : " · 本文件完整文本"}</p>{fileView.truncated && <p role="status">当前阅读上限为 24,000 字符；资料副本保留完整原字节。检索使用本次预算内的实际片段。</p>}{Array.isArray(fileView.cells) ? fileView.cells.map((cell: Row, index: number) => <section key={index}><p>{projectFileLocation(cell.locator)}</p><pre>{cell.text}</pre></section>) : <><p>{projectFileLocation(fileView.locator)}</p><pre>{fileView.text}</pre></>}</> : <p>{fileView.reason || "请选择资料内的一个文件；没有可检索文字的文件保留原字节。"}</p>}<div className="toolbar" aria-label="资料内文件列表">{fileInventory.map(file => <button key={file.path} disabled={locked} onClick={() => void operate("读取文件", async ticket => { const view = await core("projects.knowledge.read", { id: fileView.file.id, path: file.path }); if (current(ticket)) setFileView(view); })}>{file.path} · {file.searchable ? "可检索文字" : "原字节"}</button>)}</div></div>}
    </section>
    <section hidden={view !== "query"} className="project-query"><div className="projects-heading"><h3>讨论项目资料</h3><ActionMenu label="分析更多操作" iconOnly disabled={locked} actions={[{ id: "analysis", label: "分阶段分析", icon: "agent", run: () => setAnalysisOpen(true) }]} /></div>
    <label>项目检索问题<input aria-label="项目检索问题" value={question} disabled={locked} onChange={event => { questionEdited.current = true; setQuestion(event.target.value); }} /></label><label>本次任务资料<select aria-label="本次任务资料" value={mode} disabled={locked} onChange={event => setMode(event.target.value as ProjectKnowledgeScope["mode"])}>{Object.entries(modeLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
    {mode === "selected" && <fieldset><legend>明确选择项目内资料</legend>{catalog.filter(source => source.selectionKind).map(source => <label key={source.sourceKey}><input type="checkbox" disabled={locked} checked={selection[source.selectionKind as keyof typeof selection]?.includes(source.id) || false} onChange={event => chooseSource(source, event.target.checked)} />{projectSourceLabels[source.sourceKind]} · {source.title}</label>)}{!catalog.some(source => source.selectionKind) && <p>当前项目没有可选择的关联资料。</p>}</fieldset>}
    {pending.length > 0 && <p role="status">当前项目有 {pending.length} 个任务档案等待保存。请先恢复原任务保存。</p>}<div className="toolbar"><button disabled={locked || !question.trim()} onClick={() => void operate("检索资料", prepare)}>检索并查看资料</button><button disabled={locked || pending.length > 0 || !prepared?.items.length} onClick={() => void operate("打开 Agent", send)}>与 Agent 讨论已查看资料</button>{busy && <span role="status">{busy}…</span>}</div>
    {prepared && <ProjectContextSources bundle={prepared} host={host} />}
    {answer && <div aria-label="项目知识分析结果">{answerContext?.question && <p>任务问题：{answerContext.question}</p>}<SavedModelRunActivity models={host.models} requestId={answer.runId} saved={answer.activity} text={answer.failed ? undefined : answer.text} workspaceId={workspaceId} module="projects" objectId={project.id} title="项目知识任务执行过程" /><GenerationRecord audit={answer.generation} /><Markdown text={annotateProjectAnswer(answer.text || "", answerContext)} onLink={answerLink} />{answer.truncated && <p role="status">回答达到输出上限，正文未完整返回。</p>}{answer.persistence?.status === "pending" && <p role="status">{answer.failed ? "任务失败或取消，原任务档案保存待重试。" : "回答已完成，任务档案保存待重试。"}<button disabled={locked || !host.models.retrySave} onClick={() => void operate("重试保存", ticket => retrySave(ticket, answer.runId))}>只重试保存</button></p>}{answerContext && <details><summary>回答使用的项目来源</summary><ProjectContextSources bundle={answerContext} host={host} historical reveal={reveal} workspaceId={workspaceId} projectId={project.id} /></details>}</div>}
    </section>
    <section hidden={view !== "history"}><h3>项目知识任务历史 · {history.length}</h3><ul className="projects-records">{history.map(run => <li key={run.id}><button disabled={locked} onClick={() => void operate("读取历史", async ticket => { await openRun(ticket, run.id); })}>{run.purpose} · {run.state === "completed" ? "已完成" : run.state === "running" ? "上次任务尚未确认结束" : "未完成"} · {run.startedAt ? new Date(run.startedAt).toLocaleString("zh-CN") : ""}</button>{pending.some(entry => entry.packet.id === run.id) && <button disabled={locked || !host.models.retrySave} onClick={() => void operate("重试保存", ticket => retrySave(ticket, run.id))}>只重试保存原任务</button>}</li>)}</ul>{!history.length && <p>此项目尚无已保存的知识任务。</p>}{answer && <div><SavedModelRunActivity models={host.models} requestId={answer.runId} saved={answer.activity} text={answer.failed ? undefined : answer.text} workspaceId={workspaceId} module="projects" objectId={project.id} title="项目知识任务执行过程" /><GenerationRecord audit={answer.generation} /><Markdown text={annotateProjectAnswer(answer.text || "", answerContext)} onLink={answerLink} />{answerContext && <ProjectContextSources bundle={answerContext} host={host} historical reveal={reveal} workspaceId={workspaceId} projectId={project.id} />}</div>}</section>
    {analysisOpen && <Dialog title="项目分阶段分析" onClose={() => { if (!analysisBusy) setAnalysisOpen(false); }}><ContextAnalysisPanel host={host} workspaceId={workspaceId} input={{ question: question.trim(), scope: { kind: "project", projectId: project.id, mode, ...(mode === "selected" ? { selected: selection } : {}) }, maxStepCharacters: 16_000 }} origin={{ module: "projects", objectId: project.id, projectId: project.id }} disabled={disabled || Boolean(busy)} onSavingChange={value => markSavingSource("analysis", value)} onBusyChange={value => { analysisBusyRef.current = value; setAnalysisBusy(value); }} /></Dialog>}
  </section>;
}
