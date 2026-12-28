import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { call, entries, errorText, getWorkspaceIdentity, paperTitle, type Row } from "../../shared/api";
import { Dialog, Tabs } from "../../shared/ui";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
import { PathField } from "../settings/parts";
import { open } from "@tauri-apps/plugin-dialog";
import ModelTaskPanel from "../agents/ModelTaskPanel";
import { openProjectKnowledgeTask } from "../agents/research-agent-tasks";
import ProjectKnowledgePanel from "./ProjectKnowledgePanel";
import type { WorkbenchHost } from "../../shared/contracts";
import HelpTip from "../../shared/ui/HelpTip";
import { projectLinks, associateProjectRecords } from "./project-model";
import { projectFormSaveArgs } from "./project-knowledge";
import "./projects.css";

type Props = {
  projects: Row[];
  host?: WorkbenchHost;
  externalNavigation?: boolean;
  currentProject: string;
  checkedPaperIds: string[];
  notes: Row[];
  sessions: Row[];
  onProjects: (projects: Row[]) => void;
  onKnowledgeSavingChange?: (saving: boolean) => void;
  onSelect: (project?: Row) => void;
  onOpenPaper: (id: string) => void;
  onOpenNote: (id: string) => void;
  onOpenSession: (id: string) => void;
  onAsk: (project: Row) => void;
  onReview: (project: Row) => void;
  onTask: (project: Row) => void;
  onNotice: (message: string) => void;
  onError: (message: string) => void;
};

export default function ProjectsView(props: Props) {
  const { projects, currentProject, checkedPaperIds, notes, sessions, onProjects, onSelect, onOpenPaper, onOpenNote, onOpenSession, onAsk, onReview, onTask, onNotice, onError } = props;
  const [detail, setDetail] = useState<Row>();
  const [form, setForm] = useState<Row>();
  const [deleting, setDeleting] = useState(false);
  const [trash, setTrash] = useState<Row[] | undefined>();
  const [busy, setBusy] = useState(false);
  const [knowledgeSaving, setKnowledgeSaving] = useState(false);
  const knowledgeSavingRef = useRef(false);
  const locked = busy || knowledgeSaving;
  function knowledgeSavingChanged(saving: boolean) { knowledgeSavingRef.current = saving; setKnowledgeSaving(saving); props.onKnowledgeSavingChange?.(saving); }
  const [error, setError, errorOrigin] = useFeedbackState();
  const [linkMode, setLinkMode] = useState<"noteIds" | "sessionIds">();
  const [search, setSearch] = useState("");
  const [noteTitle, setNoteTitle] = useState("");
  const [view, setView] = useState("overview");
  const request = useRef(0);
  const selectedProject = useRef(currentProject);
  selectedProject.current = currentProject;
  const project = detail?.project?.id === currentProject ? detail.project : projects.find(item => item.id === currentProject);

  useEffect(() => {
    const ticket = ++request.current;
    setDetail(undefined); setError("");
    if (!currentProject) return;
    void call("projects.get", { id: currentProject }).then(result => { if (ticket === request.current) setDetail(result); }).catch(failure => { if (ticket === request.current) setError(errorText(failure)); });
    return () => { request.current++; };
  }, [currentProject, projects]);

  async function refresh() { onProjects(entries(await call("projects.list"))); }
  async function operate(action: () => Promise<void>) {
    if (busy || knowledgeSavingRef.current) return;
    setBusy(true); setError("");
    try { await action(); } catch (failure) { const message = errorText(failure); setError(message); onError(message); } finally { setBusy(false); }
  }
  async function update(changes: Row) {
    if (!project) return;
    const saved = await call("projects.save", { id: project.id, expectedUpdatedAt: project.updatedAt, ...changes });
    setDetail(await call("projects.get", { id: saved.id }));
    await refresh();
  }
  function openForm(record?: Row) { if (knowledgeSavingRef.current) return; setForm(record ? { ...record } : { name: "", description: "", question: "", paperIds: checkedPaperIds, noteIds: [], sessionIds: [] }); }
  const counts = detail?.counts || { papers: project?.paperIds?.length || 0, notes: project?.noteIds?.length || 0, sessions: project?.sessionIds?.length || 0 };

  return <div className="section projects-view">
    <div className="projects-heading"><h2 className={props.externalNavigation && !project ? "sr-only" : undefined}>{project?.name || "科研项目"}</h2><HelpTip label="科研项目说明">项目围绕一个研究主题关联文献、笔记和讨论。资料只有明确关联后才属于当前项目。</HelpTip><div className="toolbar"><button disabled={locked} onClick={() => openForm()}>新建项目</button><ActionMenu label="项目更多操作" iconOnly disabled={locked} actions={[
      ...(project ? [{ id: "edit", label: "编辑项目", icon: "file" as const, run: () => openForm(project) }, { id: "delete", label: "移入回收站", icon: "trash" as const, run: () => setDeleting(true) }] : []),
      { id: "trash", label: "项目回收站", icon: "trash", run: () => void operate(async () => setTrash(entries(await call("local.trash.list", { kind: "project" })))) },
    ]} /></div></div>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
    {!projects.length && <div className="projects-empty"><h3>从一个研究主题开始</h3><p>创建项目，关联文献，再整理笔记和讨论。</p><button disabled={locked} onClick={() => openForm()}>创建第一个项目</button></div>}
    {!props.externalNavigation && projects.length > 0 && <label className="projects-switcher">当前项目<select aria-label="切换当前项目" value={currentProject} disabled={locked} onChange={event => { if (!knowledgeSavingRef.current) onSelect(projects.find(item => item.id === event.target.value)); }}><option value="">选择项目</option>{projects.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}</select></label>}
    {!project && projects.length > 0 && <p>选择一个项目查看关联资料，或创建新的研究主题。</p>}
    {project && <>
      <Tabs label="项目对象页面" active={view} onChange={setView} items={[{ id: "overview", label: "概览" }, { id: "materials", label: "资料" }, { id: "papers", label: `文献 · ${counts.papers}` }, { id: "notes", label: `笔记 · ${counts.notes}` }, { id: "discussion", label: `讨论 · ${counts.sessions}` }, { id: "review", label: "审核与历史" }]} />
      <section hidden={view !== "overview"} className="project-overview">
      {project.description && <p className="projects-description">{project.description}</p>}
      {project.question && <div className="projects-goal"><strong>研究目标</strong><p>{project.question}</p></div>}
      {typeof project.conclusions === "string" && project.conclusions && <div className="projects-goal"><strong>研究结论</strong><p>{project.conclusions}</p></div>}
      <p className="project-record-counts">{counts.papers} 篇关联文献 · {counts.notes} 条项目笔记 · {counts.sessions} 个已保存讨论</p>
      </section>
      {props.host && <div hidden={!["materials", "discussion", "review"].includes(view)}><ProjectKnowledgePanel key={`${getWorkspaceIdentity()}:${project.id}`} host={props.host} project={project} view={view === "materials" ? "materials" : view === "discussion" ? "query" : "history"} disabled={busy} onSavingChange={knowledgeSavingChanged} onProjectUpdated={refresh} pickPath={async directory => { const path = await open({ directory, multiple: false }); return typeof path === "string" ? path : undefined; }} /></div>}
      {props.host && <section hidden={view !== "review"} className="project-config-review"><h3>项目配置建议</h3><ModelTaskPanel key={project.id} host={props.host} origin={{ module: "projects", projectId: project.id }} object={project} kind="project" disabled={locked} onSaved={async () => {
        const workspaceId = getWorkspaceIdentity(), ticket = request.current;
        const current = () => workspaceId === getWorkspaceIdentity() && ticket === request.current && selectedProject.current === project.id;
        const detail = await call("projects.get", { id: project.id });
        if (!current()) return;
        setDetail(detail);
        const listed = await call("projects.list");
        if (current()) onProjects(entries(listed));
      }} /></section>}
      <div hidden={view !== "overview"} className="project-next-actions"><button disabled={locked} onClick={() => onAsk(project)}>与 Agent 讨论项目</button><ActionMenu label="项目研究操作" disabled={locked} actions={[
        { id: "plan", label: "制定研究计划", icon: "agent", disabled: !props.host, run: () => void operate(() => openProjectKnowledgeTask(props.host!, getWorkspaceIdentity() || "", project, project.question || "制定当前项目的研究计划", "依据项目目标、结论、文献、笔记、讨论与导入资料制定可执行的研究计划。说明各阶段的问题、所需数据、验证方式和交付物，保留当前证据的实际限制；在侧栏继续调整计划，项目资料修改另经审核。")) },
        { id: "review", label: "整理综述", icon: "file", run: () => onReview(project) }, { id: "task", label: "创建调研任务", icon: "tasks", run: () => onTask(project) },
      ]} /></div>
      <section hidden={view !== "papers"} className="projects-group"><div className="projects-heading"><h3>关联文献</h3><button disabled={locked || !checkedPaperIds.length} onClick={() => void operate(async () => { await update({ paperIds: associateProjectRecords(project.paperIds, checkedPaperIds) }); onNotice("勾选文献已关联到当前项目。"); })}>关联勾选文献</button></div>
        {!detail?.papers?.length && <p>在文献库勾选文献，再回到这里添加。</p>}
        <ul className="projects-records">{(detail?.papers || []).map((paper: Row) => <li key={paper.id}><button className="projects-record-link" title={paperTitle(paper)} onClick={() => onOpenPaper(paper.id)}>{paperTitle(paper)}</button><button disabled={locked} aria-label={`解除关联：${paperTitle(paper)}`} onClick={() => void operate(() => update({ paperIds: projectLinks(project as any,"paperIds").filter(id => id !== paper.id) }))}>解除关联</button></li>)}</ul>
      </section>
      <section hidden={view !== "notes"} className="projects-group"><div className="projects-heading"><h3>项目笔记</h3><button disabled={locked} onClick={() => { setLinkMode("noteIds"); setSearch(""); }}>关联已有笔记</button></div>
        <div className="toolbar"><input disabled={locked} aria-label="新项目笔记标题" placeholder="新笔记标题" value={noteTitle} onChange={event => setNoteTitle(event.target.value)} /><button disabled={locked || !noteTitle.trim()} onClick={() => void operate(async () => { const saved = await call("notes.save",{ title: noteTitle.trim(), content: "" }); const note = saved.note || saved; await update({ noteIds: associateProjectRecords(project.noteIds,[note.id]) }); setNoteTitle(""); onOpenNote(note.id); })}>新建项目笔记</button></div>
        <ul className="projects-records">{(detail?.notes || []).map((note: Row) => <li key={note.id}><button className="projects-record-link" title={note.title} onClick={() => onOpenNote(note.id)}>{note.title}</button><button disabled={locked} onClick={() => void operate(() => update({ noteIds: projectLinks(project as any,"noteIds").filter(id => id !== note.id) }))}>解除关联</button></li>)}</ul>
        {!detail?.notes?.length && <p>创建笔记或明确关联已有笔记，保留独立的研究记录。</p>}
      </section>
      <section hidden={view !== "discussion"} className="projects-group"><div className="projects-heading"><h3>已保存讨论</h3><button disabled={locked} onClick={() => { setLinkMode("sessionIds"); setSearch(""); }}>关联已有讨论</button></div><ul className="projects-records">{(detail?.sessions || []).map((session: Row) => <li key={session.id}><button className="projects-record-link" title={session.title} onClick={() => onOpenSession(session.id)}>{session.title || "阅读讨论"}</button><button disabled={locked} onClick={() => void operate(() => update({ sessionIds: projectLinks(project as any,"sessionIds").filter(id => id !== session.id) }))}>解除关联</button></li>)}</ul>{!detail?.sessions?.length && <p>保存 Agent 讨论后，可将它关联到当前主题。</p>}</section>
    </>}
    {form && <Dialog title={form.id ? "编辑科研项目" : "新建科研项目"} onClose={() => { if (!locked) setForm(undefined); }}><div className="projects-form"><label>项目名称<input autoFocus value={form.name || ""} maxLength={200} onChange={event => setForm({ ...form,name:event.target.value })} /></label><label>项目简介<textarea value={form.description || ""} onChange={event => setForm({ ...form,description:event.target.value })} /></label><label>研究目标<textarea value={form.question || ""} onChange={event => setForm({ ...form,question:event.target.value })} /></label><label>研究结论<textarea value={typeof form.conclusions === "string" ? form.conclusions : ""} maxLength={100000} onChange={event => setForm({ ...form,conclusions:event.target.value })} /></label>{form.conclusions !== undefined && typeof form.conclusions !== "string" && <p>旧版研究结论保留；填写本栏后将保存为文本结论。</p>}<PathField label="项目 Agent 工作目录" value={form.workingDirectory || ""} onChange={value => setForm({ ...form, workingDirectory:value })} optional placeholder="留空继承全局 Agent 默认目录" disabled={locked} /><p>用于项目新任务；已有讨论沿用各自记录的目录。</p>{!form.id && checkedPaperIds.length>0 && <p>将关联文献库中勾选的 {checkedPaperIds.length} 篇文献。</p>}<div className="toolbar"><button disabled={locked} onClick={() => setForm(undefined)}>取消</button><button disabled={locked || !form.name?.trim()} onClick={() => void operate(async () => { const saved=await call("projects.save",projectFormSaveArgs(form)); await refresh(); setForm(undefined); onSelect(saved); onNotice("科研项目已保存。"); })}>{busy ? "保存中…" : "保存项目"}</button></div></div></Dialog>}
    {deleting && project && <Dialog title="将项目移入回收站？" onClose={() => { if (!locked) setDeleting(false); }}><p>《{project.name}》关联 {counts.papers} 篇文献、{counts.notes} 条笔记、{counts.sessions} 个讨论。</p><p>项目和关联关系可恢复。文献、原始 PDF、全局笔记、项目笔记和讨论全部保留。</p><div className="toolbar"><button disabled={locked} onClick={() => setDeleting(false)}>取消</button><button disabled={locked} onClick={() => void operate(async () => { await call("projects.delete",{ id:project.id,expectedUpdatedAt:project.updatedAt,confirmed:true }); await refresh(); onSelect(undefined); setDeleting(false); onNotice("项目已移入回收站，关联资料已保留。"); })}>移入回收站</button></div></Dialog>}
    {trash && <Dialog title="项目回收站" onClose={() => { if (!locked) setTrash(undefined); }}><ul className="projects-records">{trash.map(record => <li key={record.id}><span>{record.title}</span><button disabled={locked} onClick={() => void operate(async () => { await call("local.trash.restore",{ trashId:record.id,confirmed:true }); setTrash(entries(await call("local.trash.list",{kind:"project"}))); await refresh(); onNotice("项目已恢复，原关联资料保留。"); })}>恢复项目</button></li>)}</ul>{!trash.length && <p>没有已删除项目。</p>}</Dialog>}
    {linkMode && project && <Dialog title={linkMode === "noteIds" ? "关联已有笔记" : "关联已有讨论"} onClose={() => { if (!locked) setLinkMode(undefined); }}><input aria-label="搜索关联记录" placeholder="搜索标题" value={search} onChange={event => setSearch(event.target.value)} /><ul className="projects-records">{(linkMode === "noteIds" ? notes : sessions).filter(record => String(record.title || "").toLocaleLowerCase().includes(search.toLocaleLowerCase())).map(record => <li key={record.id}><span>{record.title || "阅读讨论"}</span><button disabled={locked || projectLinks(project as any,linkMode).includes(record.id)} onClick={() => void operate(async () => { await update({ [linkMode]:associateProjectRecords(project[linkMode],[record.id]) }); onNotice("记录已关联到当前项目。"); })}>{projectLinks(project as any,linkMode).includes(record.id) ? "已关联" : "关联"}</button></li>)}</ul></Dialog>}
  </div>;
}
