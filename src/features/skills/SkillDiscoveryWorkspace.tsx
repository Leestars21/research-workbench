import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useRef, useState } from "react";
import { callInWorkspace, entries, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { createSkillDiscoveryTask, skillCandidateReview, skillDiscoveryFromRun, type SkillCandidate, type SkillDiscoveryArtifact } from "./skill-discovery";

export type SkillDiscoveryWorkspaceProps = {
  host: WorkbenchHost; workspaceId: string;
  onImportCandidate: (candidate: SkillCandidate, runId: string) => Promise<{ state: "review" | "installed"; skillId?: string; message?: string }>;
  onViewSource?: (url: string) => void;
};
const compatibility = { "direct-use": "指令可复用", "needs-adaptation": "需要适配", "external-dependencies": "外部依赖", "not-applicable": "暂不适用", unverified: "尚未验证" };
const reviewLabels = { "import-reviewed": "已审核导入", imported: "已导入", rejected: "已拒绝", "continue-requested": "等待继续分析", accepted: "已采用" };
export default function SkillDiscoveryWorkspace({ host, workspaceId, onImportCandidate, onViewSource }: SkillDiscoveryWorkspaceProps) {
  const [query, setQuery] = useState(""), [filter, setFilter] = useState(""), [history, setHistory] = useState<Row[]>([]);
  const [run, setRun] = useState<Row>(), [artifact, setArtifact] = useState<SkillDiscoveryArtifact>();
  const [selected, setSelected] = useState(""), [comparison, setComparison] = useState<string[]>([]);
  const [error, setError, errorOrigin] = useFeedbackState(), [busy, setBusy] = useState(""), [notice, setNotice, noticeOrigin] = useFeedbackState();
  const sequence = useRef(0), alive = useRef(false), busyRef = useRef(false);
  const refreshSequence = useRef(0);
  const runRef = useRef(run); runRef.current = run;
  const active = (ticket: number) => alive.current && sequence.current === ticket && getWorkspaceIdentity() === workspaceId;
  async function refresh() {
    const ticket = sequence.current;
    const refreshTicket = ++refreshSequence.current;
    const id = runRef.current?.id;
    const [result, detail] = await Promise.all([
      callInWorkspace(workspaceId, "model.runs.list", { workspaceId, module: "skills", objectId: "skill-discovery", limit: 100 }),
      id ? callInWorkspace(workspaceId, "model.runs.get", { workspaceId, id }) : Promise.resolve(undefined),
    ]);
    if (!active(ticket) || refreshSequence.current !== refreshTicket) return;
    setHistory(entries(result));
    if (detail && runRef.current?.id === id) {
      const saved = detail.run || detail;
      if (saved.workspaceId !== workspaceId || saved.id !== id || saved.origin?.module !== "skills" || saved.origin?.objectId !== "skill-discovery") throw Error("发现任务与当前工作区不匹配。");
      setRun(saved); setArtifact(skillDiscoveryFromRun(saved));
    }
  }
  useEffect(() => {
    alive.current = true; sequence.current++; runRef.current = undefined; setRun(undefined); setArtifact(undefined); setSelected(""); setComparison([]); setHistory([]); setError(""); busyRef.current = false; setBusy("");
    void refresh().catch(problem => { if (alive.current) setError(errorText(problem)); });
    const changed = (event: Event) => { if ((event as CustomEvent).detail?.workspaceId && (event as CustomEvent).detail.workspaceId !== workspaceId) return; void refresh().catch(problem => { if (alive.current) setError(errorText(problem)); }); };
    window.addEventListener("rwb-model-save-changed", changed);
    window.addEventListener("rwb-skill-discovery-reviewed", changed);
    return () => { alive.current = false; sequence.current++; window.removeEventListener("rwb-model-save-changed", changed); window.removeEventListener("rwb-skill-discovery-reviewed", changed); };
  }, [workspaceId]);
  async function load(id: string) {
    if (busyRef.current) return;
    const ticket = ++sequence.current; busyRef.current = true; setBusy("read"); setError(""); setNotice("");
    try {
      const result = await callInWorkspace(workspaceId, "model.runs.get", { workspaceId, id });
      if (!active(ticket)) return;
      const saved = result.run || result;
      if (saved.workspaceId !== workspaceId || saved.id !== id || saved.origin?.module !== "skills" || saved.origin?.objectId !== "skill-discovery") throw Error("发现任务与当前工作区不匹配。");
      setRun(saved); setArtifact(skillDiscoveryFromRun(saved)); setSelected(""); setComparison([]);
    } catch (problem) { if (active(ticket)) setError(errorText(problem)); }
    finally { if (active(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function discover() {
    if (!query.trim() || busyRef.current) return;
    const ticket = ++sequence.current; busyRef.current = true; setBusy("prepare"); setError(""); setNotice("");
    try { await host.openAgentTask(createSkillDiscoveryTask({ workspaceId, query: query.trim() })); if (active(ticket)) setNotice("在 Agent 中确认需求并发送，真实候选会保存到发现历史。"); }
    catch (problem) { if (active(ticket)) setError(errorText(problem)); }
    finally { if (active(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  async function importCandidate(candidate: SkillCandidate) {
    if (!run || busyRef.current) return;
    const ticket = ++sequence.current; busyRef.current = true; setBusy("import"); setError(""); setNotice("");
    try {
      const result = await onImportCandidate(candidate, run.id);
      if (!active(ticket)) return;
      if (result.state === "installed" && !result.skillId) throw Error("导入回执缺少已安装Skill身份，请重新核对。");
      setNotice(result.message || (result.state === "installed" ? "审核导入已完成。" : "完整包导入预览已打开，请审核后确认。"));
      await refresh();
    } catch (problem) { if (active(ticket)) setError(errorText(problem)); }
    finally { if (active(ticket)) { busyRef.current = false; setBusy(""); } }
  }
  const candidates = artifact?.data.candidates || [];
  const shown = candidates.filter(candidate => (candidate.name + " " + candidate.repository + " " + candidate.match.reason).toLowerCase().includes(filter.toLowerCase()));
  const candidate = candidates.find(item => item.id === selected), compared = candidates.filter(item => comparison.includes(item.id));
  const candidateReview = candidate ? skillCandidateReview(run, artifact, candidate.id) : undefined;
  const reviewText = (id: string) => { const review = skillCandidateReview(run, artifact, id); return review ? reviewLabels[review.decision] : "待审核"; };
  const source = (item: SkillCandidate) => onViewSource ? <button onClick={() => onViewSource(item.url)}>查看来源</button> : <a href={item.url} target="_blank" rel="noreferrer">查看来源</a>;
  return <section className="skill-discovery-workspace" aria-label="Skill 发现">
    <div className="toolbar"><h2>Skill 发现</h2><button disabled={!!busy} onClick={() => void refresh().catch(problem => setError(errorText(problem)))}>刷新历史</button></div>
    <form onSubmit={event => { event.preventDefault(); void discover(); }}><label>寻找需求<input aria-label="寻找 Skill 的需求" value={query} disabled={!!busy} onChange={event => setQuery(event.target.value)} placeholder="例如：根据文献生成组会汇报" /></label><button disabled={!query.trim() || !!busy}>使用 Agent 寻找</button></form>
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    <nav aria-label="Skill 发现历史"><select aria-label="选择发现任务" value={run?.id || ""} disabled={!!busy} onChange={event => { if (event.target.value) void load(event.target.value); }}><option value="">选择发现任务</option>{history.map(item => <option key={item.id} value={item.id}>{item.purpose} · {item.state === "completed" ? "已完成" : item.state === "running" ? "进行中" : item.state === "failed" ? "失败" : "已取消"} · {item.startedAt}</option>)}</select></nav>
    {run && <div className="toolbar"><button disabled={!!busy} onClick={() => void host.openAgentTaskRun(run.id).catch(problem => setError(errorText(problem)))}>继续分析</button>{run.result?.artifactError && <p role="alert">{run.result.artifactError}</p>}{run.error?.message && <p role="alert">{run.error.message}</p>}</div>}
    {artifact && <><p>{artifact.data.query}</p><label>筛选候选<input aria-label="筛选候选 Skill" value={filter} onChange={event => setFilter(event.target.value)} /></label>
      <table><thead><tr><th>对比</th><th>候选</th><th>版本</th><th>兼容性</th><th>审核状态</th><th>操作</th></tr></thead><tbody>{shown.map(item => <tr key={item.id} aria-selected={selected === item.id}><td><input aria-label={"对比 " + item.name} type="checkbox" checked={comparison.includes(item.id)} disabled={!comparison.includes(item.id) && comparison.length >= 3} onChange={event => setComparison(event.target.checked ? [...comparison, item.id] : comparison.filter(id => id !== item.id))} /></td><td><button onClick={() => setSelected(item.id)}>{item.name}</button><div>{item.repository} · {item.skillPath || "仓库根目录"}</div></td><td>{item.version || "未知"}<div>{item.commit.slice(0, 12)}</div></td><td>{compatibility[item.compatibility.status]}</td><td>{reviewText(item.id)}</td><td><button disabled={!!busy || skillCandidateReview(run, artifact, item.id)?.decision === "imported"} onClick={() => void importCandidate(item)}>导入审核</button></td></tr>)}</tbody></table>
      {artifact.data.limitations.length > 0 && <ul>{artifact.data.limitations.map((text, index) => <li key={index}>{text}</li>)}</ul>}
      {compared.length > 1 && <table aria-label="候选对比"><thead><tr><th>项目</th>{compared.map(item => <th key={item.id}>{item.name}</th>)}</tr></thead><tbody>{[["匹配依据", (item: SkillCandidate) => item.match.reason], ["兼容性", (item: SkillCandidate) => item.compatibility.reason], ["依赖", (item: SkillCandidate) => item.dependencies.join("、") || "未确认"], ["权限", (item: SkillCandidate) => item.permissions.join("、") || "未确认"], ["重叠", (item: SkillCandidate) => item.overlap.join("、") || "未确认"]] .map(([label, value]) => <tr key={String(label)}><th>{String(label)}</th>{compared.map(item => <td key={item.id}>{(value as (item: SkillCandidate) => string)(item)}</td>)}</tr>)}</tbody></table>}
      {candidate && <section aria-label="候选详情"><h3>{candidate.name}</h3><p>{candidate.description}</p><dl><dt>作者</dt><dd>{candidate.author || "未知"}</dd><dt>审核状态</dt><dd>{reviewText(candidate.id)}{candidateReview?.reviewedAt && " · " + candidateReview.reviewedAt}</dd><dt>匹配依据</dt><dd>{candidate.match.reason}</dd><dt>兼容性</dt><dd>{candidate.compatibility.reason} · 执行尚未验证</dd><dt>许可证</dt><dd>{candidate.license.metadata?.spdx_id || candidate.license.status || "未知"}</dd><dt>维护</dt><dd>{candidate.maintenance.pushedAt || "未知"}{candidate.maintenance.archived === true ? " · 已归档" : ""}</dd><dt>适配建议</dt><dd>{candidate.adaptation || "未提供"}</dd></dl>{source(candidate)}
        <h4>文件包</h4><ul>{candidate.inventory.map((file, index) => <li key={index}>{file.path} · {candidate.inspectedFiles.includes(file.path) ? "已读取正文" : "只读目录元数据"}</li>)}</ul>
        {candidate.uninspectedFiles.length > 0 && <p>还有 {candidate.uninspectedFiles.length} 个文件未读取正文；安装前将获取和审核完整包。</p>}
        {candidate.risks.length > 0 && <ul>{candidate.risks.map((risk, index) => <li key={index}>{risk}</li>)}</ul>}
        <button disabled={!!busy || candidateReview?.decision === "imported"} onClick={() => void importCandidate(candidate)}>获取完整包并进入导入审核</button>
      </section>}
    </>}
    {!run && <p>提出需求后，在统一 Agent 中执行检索；未安装的候选保存在此工作区。</p>}
  </section>;
}
