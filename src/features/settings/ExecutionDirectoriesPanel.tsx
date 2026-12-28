import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { call, entries, errorText, type Row } from "../../shared/api";
import { latestOnly } from "../../shared/contracts";
import { Dialog } from "../../shared/ui";
import { PathField } from "./parts";
import { HelpLink } from "../help/HelpLink";
import "./directories.css";

const sources: Record<string, string> = { configured: "已保存设置", global: "全局默认", workspace: "当前工作区" };

export default function ExecutionDirectoriesPanel({ settings, onSaved }: {
  settings: Row;
  onSaved(next: Row): void;
  onError(message: string): void;
  onNotice(message: string): void;
}) {
  const [inventory, setInventory] = useState<Row>();
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [checks, setChecks] = useState<Record<string, Row>>({});
  const [projects, setProjects] = useState<Row[]>([]);
  const [busy, setBusy] = useState("");
  const [error, setError, errorOrigin] = useFeedbackState();
  const [notice, setNotice, noticeOrigin] = useFeedbackState();
  const [create, setCreate] = useState<Row>();
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const guard = useRef(latestOnly());
  const busyRef = useRef(false);

  function loaded(result: Row, savedKey?: string) {
    setInventory(result);
    const next = entries(result);
    setDrafts(current => savedKey
      ? { ...current, [savedKey]: String(next.find(row => row.key === savedKey)?.configuredPath || "") }
      : Object.fromEntries(next.map(row => [row.key, String(row.configuredPath || "")])));
    setChecks(current => { const copy = { ...current }; if (savedKey) delete copy[savedKey]; else return {}; return copy; });
  }
  useEffect(() => {
    const tickets = guard.current;
    const ticket = tickets.next();
    void Promise.allSettled([call("directories.execution.get"), call("projects.list")]).then(([directories, projectList]) => {
      if (!tickets.isCurrent(ticket)) return;
      if (directories.status === "fulfilled") loaded(directories.value);
      else setError(errorText(directories.reason));
      if (projectList.status === "fulfilled") setProjects(entries(projectList.value));
      else setError(errorText(projectList.reason));
    }).catch(problem => { if (tickets.isCurrent(ticket)) setError(errorText(problem)); });
    return () => tickets.cancel();
  }, []);

  async function operate(key: string, action: (current: () => boolean) => Promise<void>) {
    if (busyRef.current) return;
    busyRef.current = true;
    const ticket = guard.current.next();
    const current = () => guard.current.isCurrent(ticket);
    setBusy(key);
    setError("");
    setNotice("");
    try { await action(current); }
    catch (problem) { if (current()) setError(errorText(problem)); }
    finally { busyRef.current = false; if (current()) setBusy(""); }
  }
  async function save(row: Row, path: string, current: () => boolean, initialize = false) {
    const result = await call(initialize ? "directories.execution.initialize" : "directories.execution.set", { kind: row.key, path, ...(initialize ? { confirmed: true } : {}) });
    if (!current()) return;
    loaded(result, row.key);
    onSaved({ ...settingsRef.current, ...result.settings });
    setNotice(`${row.label}已保存，新任务使用此设置。`);
    setCreate(undefined);
  }
  return <section className="execution-directories">
    {notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    <HelpLink topic="agentSessions">会话与工作目录帮助</HelpLink>
    <p className="directory-intro">新任务按本次指定、项目、功能、全局默认依次选择目录。历史会话保留原目录。</p>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {!inventory && !error && <p role="status">正在读取目录…</p>}
    {entries(inventory).map(row => <section className="execution-directory" key={row.key} aria-label={row.label}>
      <PathField label={row.label} value={drafts[row.key] || ""} optional disabled={Boolean(busy)} placeholder={`当前：${row.path}`} onChange={path => {
        setDrafts(current => ({ ...current, [row.key]: path }));
        setChecks(current => { const next = { ...current }; delete next[row.key]; return next; });
      }} />
      <p className="source-line" title={row.path}>当前生效：{row.path} <span className="muted">（{sources[row.source] || row.source}）</span></p>
      <div className="toolbar">
        <button disabled={Boolean(busy)} onClick={() => { setDrafts(current => ({ ...current, [row.key]: row.recommendedPath })); setChecks(current => { const next = { ...current }; delete next[row.key]; return next; }); }}>使用推荐目录</button>
        <button disabled={Boolean(busy)} onClick={() => void operate(row.key, async current => {
          const result = await call("directories.execution.check", { path: (drafts[row.key] || row.path).trim() });
          if (current()) setChecks(old => ({ ...old, [row.key]: result }));
        })}>检查目录</button>
        <button disabled={Boolean(busy)} onClick={() => void operate(row.key, async current => {
          const path = (drafts[row.key] || "").trim();
          if (path) {
            const result = await call("directories.execution.check", { path });
            if (!current()) return;
            setChecks(old => ({ ...old, [row.key]: result }));
            if (!result.exists) { setCreate({ ...row, selectedPath: path }); return; }
          }
          await save(row, path, current);
        })}>保存目录</button>
        <button disabled={Boolean(busy) || !row.configuredPath && !drafts[row.key]} onClick={() => void operate(row.key, current => save(row, "", current))}>恢复继承</button>
        <button disabled={Boolean(busy) || !row.path} onClick={() => void operate(row.key, async () => { await call("directories.open", { path: row.path }); })}>打开当前目录</button>
      </div>
      {checks[row.key] && <p role="status">{checks[row.key].exists ? checks[row.key].readable && checks[row.key].writable ? "可读取和写入" : "无法读取或写入" : "目录不存在，保存时可确认创建"}{checks[row.key].error ? ` · ${checks[row.key].error}` : ""}</p>}
    </section>)}
    <section className="execution-directory">
      <h3>项目工作目录</h3>
      {projects.length ? <ul className="directories-paths">{projects.map(project => <li key={project.id}><div><strong>{project.name}</strong><p>{project.workingDirectory || "未指定，任务继续使用功能或全局默认"}</p></div>{project.workingDirectory && <button disabled={Boolean(busy)} onClick={() => void operate(project.id, async () => { await call("directories.open", { path: project.workingDirectory }); })}>打开目录</button>}</li>)}</ul> : <p className="muted">尚未创建项目。</p>}
      <p>在项目编辑器中设置或修改该项目的工作目录。</p>
    </section>
    {inventory && <section className="execution-directory"><h3>Skill 文件管理</h3><p className="source-line">受管版本目录：{inventory.managedSkillDirectory}</p><p>内置 Skill 从应用资源读取；用户保存的完整版本由工作区管理。导出位置在“数据存储与备份”中设置。</p></section>}
    {create && <Dialog title="创建并使用执行目录？" onClose={() => { if (!busy) setCreate(undefined); }}>
      <p className="source-line">{create.selectedPath}</p><p>创建所需文件夹并保存目录选择，已有文件与规则保留。</p>
      <div className="toolbar"><button disabled={Boolean(busy)} onClick={() => setCreate(undefined)}>取消</button><button disabled={Boolean(busy)} onClick={() => void operate(create.key, current => save(create, create.selectedPath, current, true))}>创建并保存</button></div>
    </Dialog>}
  </section>;
}
