import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { Row } from "../../shared/api";
import { errorText, getWorkspaceIdentity } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { useModelRoutes } from "../research/use-model-routes";
import { Button, Dialog, Tabs } from "../../shared/ui";
import { Field } from "../settings/parts";
import GenerationChoice from "../settings/GenerationChoice";

const lines = (value: unknown) => Array.isArray(value) ? value.join("\n") : "";
const terms = (value: string) => [...new Set(value.split("\n").map(line => line.trim()).filter(Boolean))];

/** A role's policy is edited locally; only the explicit save button changes its defaults. */
export default function ResearchRoleEditor({
  role, host, onClose, onApply, onSave, embedded = false,
}: { role: Row; host?: WorkbenchHost; onClose: () => void; onApply: (role: Row) => void; onSave: (role: Row) => Promise<void>; embedded?: boolean }) {
  const [view, setView] = useState("topic");
  const [draft, setDraft] = useState<Row>(() => structuredClone(role));
  const [saving, setSaving] = useState(false);
  const [error, setError, errorOrigin] = useFeedbackState();
  const { options, error: routeError } = useModelRoutes(host?.models, String(role.id || "new"), getWorkspaceIdentity() || "");
  const agent = options.find(option => option.route.kind === "agent");
  const change = (field: string, value: unknown) => setDraft(current => ({ ...current, [field]: value }));
  const nested = (field: string, key: string, value: unknown) => setDraft(current => ({ ...current, [field]: { ...current[field], [key]: value } }));
  const kind = agent?.agentKind || "codex";
  const generation = draft.generationByAgent?.[kind] || (kind === "codex" ? draft.generation : undefined) || {};
  const agentName = kind === "claude-code" ? "Claude Code" : "Codex";
  async function chooseInput(index: number) {
    const selected = await open({ title: "选择本次实际读取的科研资料", multiple: false });
    if (typeof selected === "string") setDraft(current => ({ ...current, workflowInputs: (current.workflowInputs || []).map((file: Row, i: number) => i === index ? { ...file, path: selected } : file) }));
  }
  async function save() {
    setSaving(true); setError("");
    try { await onSave(draft); onClose(); }
    catch (failure) { setError(errorText(failure)); }
    finally { setSaving(false); }
  }

  const content = <>
    <div className="research-role-editor">
      <p className="muted">这些规则用于当前角色。点击“仅用于本次”只改变下一次任务；点击“保存为角色默认”才更新角色，已有任务和结果保持启动时的配置。</p>
      <Tabs label="调研规则设置" active={view} onChange={setView} items={[{ id: "topic", label: "主题" }, { id: "queries", label: "查询" }, { id: "budget", label: "窗口与预算" }, { id: "journals", label: "期刊" }, { id: "quota", label: "评分与配额" }, { id: "sources", label: "资料" }, { id: "report", label: "分析与报告" }]} />
      <section hidden={view !== "topic"}>
        <Field label="角色名称"><input value={draft.name || ""} onChange={event => change("name", event.target.value)} /></Field>
        <Field label="研究问题"><textarea rows={3} value={draft.question || ""} onChange={event => change("question", event.target.value)} /></Field>
        <Field label="研究背景"><textarea rows={4} value={draft.background || ""} onChange={event => change("background", event.target.value)} /></Field>
        <Field label="当前研究阶段"><select value={draft.primaryStage || ""} onChange={event => change("primaryStage", event.target.value)}>{(draft.stages || []).map((stage: Row) => <option key={stage.id} value={stage.id}>{stage.label}</option>)}</select></Field>
        <Field label="纳入词" hint="每行一项；留空按角色领域判断，填写后至少命中一项。"><textarea rows={2} value={lines(draft.requiredTerms)} onChange={event => change("requiredTerms", terms(event.target.value))} /></Field>
        <Field label="排除词" hint="每行一项，按题名和摘要中的实际文字匹配。"><textarea rows={2} value={lines(draft.excludedTerms)} onChange={event => change("excludedTerms", terms(event.target.value))} /></Field>
        <label className="research-role-check"><input type="checkbox" checked={draft.includeConferences !== false} onChange={event => change("includeConferences", event.target.checked)} />纳入会议论文</label>
        <label className="research-role-check"><input type="checkbox" checked={draft.includePreprints !== false} onChange={event => change("includePreprints", event.target.checked)} />纳入预印本</label>
      </section>
      <section hidden={view !== "queries"}>
        {(draft.queryGroups || []).map((group: Row, index: number) => <div className="research-role-group" key={group.id}>
          <Field label="查询组名称"><input value={group.label || ""} onChange={event => change("queryGroups", draft.queryGroups.map((item: Row, i: number) => i === index ? { ...item, label: event.target.value } : item))} /></Field>
          <label className="research-role-check"><input type="checkbox" checked={group.enabled === true} onChange={event => change("queryGroups", draft.queryGroups.map((item: Row, i: number) => i === index ? { ...item, enabled: event.target.checked } : item))} />{group.label}</label>
          <Field label={`${group.label}查询`} hint="每行一条英文关键词查询；每次扩窗轮换本组词项。"><textarea rows={4} value={lines(group.terms)} onChange={event => change("queryGroups", draft.queryGroups.map((item: Row, i: number) => i === index ? { ...item, terms: terms(event.target.value) } : item))} /></Field>
          <div className="research-role-fields">
            <Field label="查询组权重"><input type="number" min={0} max={5} step={0.05} value={group.weight ?? 1} onChange={event => change("queryGroups", draft.queryGroups.map((item: Row, i: number) => i === index ? { ...item, weight: Number(event.target.value) } : item))} /></Field>
            {["OpenAlex", "Crossref"].map(source => <Field key={source} label={`${source}每窗查询数`}><input type="number" min={0} max={group.terms?.length || 0} value={group.minimumQueries?.[source] ?? 0} onChange={event => change("queryGroups", draft.queryGroups.map((item: Row, i: number) => i === index ? { ...item, minimumQueries: { ...item.minimumQueries, [source]: Number(event.target.value) } } : item))} /></Field>)}
          </div>
          <Button small onClick={() => change("queryGroups", draft.queryGroups.filter((_: Row, i: number) => i !== index))}>移除查询组</Button>
        </div>)}
        <Button small onClick={() => change("queryGroups", [...(draft.queryGroups || []), { id: crypto.randomUUID(), label: "新查询组", enabled: true, terms: [], weight: 1, minimumQueries: { OpenAlex: 0, Crossref: 0 } }])}>添加查询组</Button>
      </section>
      <section hidden={view !== "budget"}>
        <Field label="依次扩大的检索窗口（天）" hint="例如365、730、1095、1825。未达到本轨目标时，按这些窗口扩展；来源预算在整个任务共享。"><input value={(draft.lookbackDays || []).join("、")} onChange={event => change("lookbackDays", event.target.value.split(/[,，、\s]+/).filter(Boolean).map(Number))} /></Field>
        <Field label="历年检索范围" hint="按实际运行日期回溯，包含闰日；留空沿用上方天数窗口。"><input type="number" min={1} max={100} value={draft.calendarYears || ""} onChange={event => change("calendarYears", event.target.value ? Number(event.target.value) : undefined)} /></Field>
        {(draft.earlyPaperExceptions || []).map((paper: Row, index: number) => <div className="research-role-group" key={index}>
          <Field label="早期方法例外 DOI"><input value={paper.doi || ""} onChange={event => change("earlyPaperExceptions", draft.earlyPaperExceptions.map((item: Row, i: number) => i === index ? { ...item, doi: event.target.value } : item))} /></Field>
          <Field label="论文标题"><input value={paper.title || ""} onChange={event => change("earlyPaperExceptions", draft.earlyPaperExceptions.map((item: Row, i: number) => i === index ? { ...item, title: event.target.value } : item))} /></Field>
          <Field label="纳入的方法学理由"><textarea rows={2} value={paper.reason || ""} onChange={event => change("earlyPaperExceptions", draft.earlyPaperExceptions.map((item: Row, i: number) => i === index ? { ...item, reason: event.target.value } : item))} /></Field>
          <Button small onClick={() => change("earlyPaperExceptions", draft.earlyPaperExceptions.filter((_: Row, i: number) => i !== index))}>移除例外</Button>
        </div>)}
        <Button small onClick={() => change("earlyPaperExceptions", [...(draft.earlyPaperExceptions || []), { title: "", doi: "", reason: "" }])}>添加早期方法例外</Button>
        <div className="research-role-fields">
          {[ ["maxSourceRequests", "最多来源查询", 1, 200], ["perQuery", "每次取回数量", 1, 100], ["maxCandidates", "累计候选上限", 1, 1000], ["maxReadingTasks", "全文阅读请求预算", 0, 10], ["readingCharacters", "每篇正文字符预算", 2000, 100000] ].map(([field, label, min, max]) => <Field key={field} label={String(label)}><input type="number" min={Number(min)} max={Number(max)} value={draft[String(field)] ?? 0} onChange={event => change(String(field), Number(event.target.value))} /></Field>)}
        </div>
      </section>
      <section hidden={view !== "journals"}>
        <p className="muted">单本期刊的JIF、年份、来源和官网由期刊信息设置统一维护，调研使用任务启动时的快照。</p>
        <Field label="影响因子使用方式"><select value={draft.impactFactorPolicy?.mode || "advisory"} onChange={event => nested("impactFactorPolicy", "mode", event.target.value)}><option value="advisory">仅作参考</option><option value="prefer-high">优先较高JIF</option><option value="strict">最低JIF门槛</option></select></Field>
        {draft.impactFactorPolicy?.mode === "strict" && <div className="research-role-fields">
          <Field label="最低JIF"><input type="number" min={0} max={500} step={0.1} value={draft.impactFactorPolicy?.minimum ?? ""} onChange={event => nested("impactFactorPolicy", "minimum", event.target.value === "" ? null : Number(event.target.value))} /></Field>
          <Field label="未知JIF"><select value={draft.impactFactorPolicy?.unknownAction || "keep"} onChange={event => nested("impactFactorPolicy", "unknownAction", event.target.value)}><option value="keep">保留待核</option><option value="exclude">排除</option></select></Field>
        </div>}
        {[ ["high", "优先期刊"], ["medium", "关注期刊"], ["additional", "补充期刊"] ].map(([field, label]) => <Field key={field} label={label} hint="每行一本期刊。"><textarea rows={3} value={lines(draft.journalPreferences?.[field])} onChange={event => nested("journalPreferences", field, terms(event.target.value))} /></Field>)}
        {host && <Button small variant="ghost" onClick={() => host.openSettings("journals")}>打开期刊信息设置</Button>}
      </section>
      <section hidden={view !== "quota"}>
        {draft.track === "main" && <div className="research-role-fields">{[ ["keyword", "关键词"], ["reading_value", "阅读价值"], ["research_fit", "研究适配"] ].map(([field, label]) => <Field key={field} label={`${label}（%）`}><input type="number" min={0} max={100} value={Math.round((draft.weights?.[field] ?? 0) * 100)} onChange={event => nested("weights", field, Number(event.target.value) / 100)} /></Field>)}</div>}
        <div className="research-role-fields">
          <Field label="首页候选总上限"><input type="number" min={1} max={20} value={draft.maximumTotalDisplay || 6} onChange={event => change("maximumTotalDisplay", Number(event.target.value))} /></Field>
          <Field label="待核查文献最多展示"><input type="number" min={0} max={20} value={draft.maximumManualDisplay ?? 5} onChange={event => change("maximumManualDisplay", Number(event.target.value))} /></Field>
          {Object.entries(draft.maximumDisplay || {}).map(([grade, maximum]) => <Field key={grade} label={`${grade}分档上限`}><input type="number" min={0} max={20} value={Number(maximum)} onChange={event => nested("maximumDisplay", grade, Number(event.target.value))} /></Field>)}
          {Object.entries(draft.minimumTargets || {}).map(([grade, minimum]) => <Field key={grade} label={`${grade}最低目标`}><input type="number" min={0} max={20} value={Number(minimum)} onChange={event => nested("minimumTargets", grade, Number(event.target.value))} /></Field>)}
          {draft.track === "main" && <Field label="核心A最低研究适配"><input type="number" min={0} max={10} step={0.1} value={draft.minimumCoreFit ?? 7} onChange={event => change("minimumCoreFit", Number(event.target.value))} /></Field>}
        </div>
      </section>
      <section hidden={view !== "sources"}>
        <p>下方资料在预览和执行前实际读取，并保存来源指纹。索引与历史仅作为知识和排除依据；新文献仍须查询当前 Zotero 全库。</p>
        {(draft.workflowInputs || []).map((file: Row, index: number) => <div className="research-role-group" key={file.id}>
          <Field label="资料名称"><input value={file.label || ""} onChange={event => change("workflowInputs", draft.workflowInputs.map((item: Row, i: number) => i === index ? { ...item, label: event.target.value } : item))} /></Field>
          <Field label="用途"><select value={file.kind || "context"} onChange={event => change("workflowInputs", draft.workflowInputs.map((item: Row, i: number) => i === index ? { ...item, kind: event.target.value } : item))}><option value="profile">科研画像</option><option value="rules">专项规则</option><option value="history">历史推荐或排除记录</option><option value="context">研究背景资料</option><option value="readable-index">AI 可读文献索引</option></select></Field>
          <Button small onClick={() => void chooseInput(index)}>选择资料文件</Button><p className="muted">{file.path || "尚未选择文件"}</p>
          <label className="research-role-check"><input type="checkbox" checked={file.required === true} onChange={event => change("workflowInputs", draft.workflowInputs.map((item: Row, i: number) => i === index ? { ...item, required: event.target.checked } : item))} />缺失时停止本次调研</label>
          <Button small onClick={() => change("workflowInputs", draft.workflowInputs.filter((_: Row, i: number) => i !== index))}>移除资料入口</Button>
        </div>)}
        <Button small onClick={() => change("workflowInputs", [...(draft.workflowInputs || []), { id: crypto.randomUUID(), label: "新资料", path: "", kind: "context", required: false }])}>添加实际读取资料</Button>
        <Field label="原调研资料目录" hint="只读配置和已有用户决定；不运行原脚本，不改变旧任务。"><input value={draft.sourceWorkspace || ""} onChange={event => change("sourceWorkspace", event.target.value)} /></Field>
        <Field label="阅读日记"><input value={draft.diaryPath || ""} onChange={event => change("diaryPath", event.target.value)} /></Field>
        <Field label="本地参考资料" hint="每行一个文件或目录，作为资料入口；存在文件不等于已完成阅读。"><textarea rows={3} value={lines(draft.localResources)} onChange={event => change("localResources", terms(event.target.value))} /></Field>
        <Field label="Zotero阅读范围" hint="每行一个分类路径，子分类一并保留；实时去重仍核对全库。"><textarea rows={3} value={(draft.libraryScopes || []).map((scope: Row) => scope.path).join("\n")} onChange={event => change("libraryScopes", terms(event.target.value).map(path => ({ path, include_descendants: true })))} /></Field>
      </section>
      <section hidden={view !== "report"}>
        <Field label="分析重点"><textarea rows={4} value={draft.analysisFocus || ""} onChange={event => change("analysisFocus", event.target.value)} /></Field>
        <Field label="报告要求"><textarea rows={4} value={draft.reportTemplate || ""} onChange={event => change("reportTemplate", event.target.value)} /></Field>
        <p className="muted">角色默认模型与思考程度 · {agentName}</p>
        <GenerationChoice option={agent} value={generation} onChange={next => change("generationByAgent", { ...(draft.generationByAgent || {}), [kind]: next })} />
      </section>
      {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}
      {routeError && <p role="alert" className="error">{routeError}</p>}
      <div className="research-role-actions">
        <Button disabled={saving} onClick={onClose}>取消修改</Button>
        <Button disabled={saving} onClick={() => { onApply(draft); onClose(); }}>仅用于本次</Button>
        <Button variant="primary" disabled={saving} onClick={() => void save()}>{saving ? "正在保存…" : "保存为角色默认"}</Button>
      </div>
    </div>
  </>;
  return embedded ? content : <Dialog title={`编辑调研规则 · ${draft.name}`} onClose={onClose}>{content}</Dialog>;
}
