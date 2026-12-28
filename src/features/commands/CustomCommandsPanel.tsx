import { useFeedbackState } from "../../shared/use-feedback-state";
import { ActionFeedback } from "../../shared/ActionFeedback";
import { useEffect, useState } from "react";
import { availableCommandName, commandSettingsProblems, commandWorkflows, copyCustomCommand, customCommandScopes, exportCommandSettings, parseCommandSettings, previewCommandImport, validateCustomCommand, type CommandSettings, type CustomCommand, type CustomCommandScope } from "./command-settings.ts";
import type { CommandDefinition, CommandWorkflow, SkillCommandInput } from "./command-registry.ts";
import "./commands.css";

export type CustomCommandsPanelProps = {
  value: unknown; onChange: (value: CommandSettings) => void; commands?: CommandDefinition[];
  skills?: SkillCommandInput[]; templates?: { id: string; name?: string }[]; disabled?: boolean;
};
const scopeLabels: Record<CustomCommandScope, string> = { auto: "当前资料范围", none: "不附加文献", selection: "当前选区", "current-paper": "当前文献", checked: "已勾选文献", project: "当前项目", collection: "当前分类", library: "已建索引文献库" };
const workflowLabels: Record<CommandWorkflow, string> = { summarize: "总结文献", translate: "翻译选区", explain: "解释内容", compare: "比较文献", qa: "文献问答", review: "文献综述", discover: "文献发现", matrix: "证据矩阵", graph: "研究关系图", report: "组会汇报", note: "科研笔记", plan: "项目计划", "find-skill": "寻找 Skill" };
/** Changes remain in the settings draft until the host's normal Save action. */
export default function CustomCommandsPanel({ value, onChange, commands = [], skills = [], templates = [], disabled = false }: CustomCommandsPanelProps) {
  const settings = parseCommandSettings(value), malformed = commandSettingsProblems(value);
  const [editor, setEditor] = useState<CustomCommand>(), [dirty, setDirty] = useState(false), [error, setError, errorOrigin] = useFeedbackState();
  const [aliasesText, setAliasesText] = useState("");
  const [notice, setNotice, noticeOrigin] = useFeedbackState(), [deleteId, setDeleteId] = useState("");
  const [transfer, setTransfer] = useState<"import" | "export">(), [transferText, setTransferText] = useState("");
  const [preview, setPreview] = useState<ReturnType<typeof previewCommandImport>>(), [renameConflicts, setRenameConflicts] = useState(false);
  const locked = disabled || malformed.length > 0;
  const editorId = editor?.id;
  useEffect(() => {
    if (dirty) return;
    const next = editorId ? parseCommandSettings(value).custom.find(command => command.id === editorId) : undefined;
    setEditor(next); setAliasesText(next?.aliases.join(", ") || "");
  }, [value, dirty, editorId]);
  function edit(patch: Partial<CustomCommand>) { if (!editor) return; setEditor({ ...editor, ...patch }); setDirty(true); setError(""); }
  function choose(command: CustomCommand) { if (dirty) { setError("请先应用当前命令编辑或取消编辑，再切换对象。"); return; } setEditor(structuredClone(command)); setAliasesText(command.aliases.join(", ")); setError(""); setDeleteId(""); }
  function create() {
    if (dirty) { setError("请先应用当前命令编辑或取消编辑。"); return; }
    const now = new Date().toISOString();
    setEditor({ id: crypto.randomUUID(), revision: 1, name: availableCommandName("custom-command", [...commands, ...settings.custom]), aliases: [], description: "", enabled: true, scope: "auto", parameters: [], action: { kind: "prompt", prompt: "请结合当前资料完成研究任务。" }, createdAt: now, updatedAt: now });
    setAliasesText(""); setDirty(true); setError("");
  }
  function apply() {
    if (!editor || locked) return;
    const problems = validateCustomCommand(editor, settings.custom, commands);
    if (problems.length) { setError(problems.join(" ")); return; }
    const previous = settings.custom.find(command => command.id === editor.id);
    const next = { ...editor, revision: previous ? previous.revision + 1 : 1, updatedAt: new Date().toISOString() };
    onChange({ formatVersion: 1, custom: [...settings.custom.filter(command => command.id !== next.id), next] });
    setEditor(next); setDirty(false); setNotice("已应用到设置草稿，请使用设置页面的保存按钮持久化。");
  }
  function duplicate(command: CustomCommand) {
    const copy = copyCustomCommand(command, crypto.randomUUID(), new Date().toISOString(), [...commands, ...settings.custom]);
    onChange({ formatVersion: 1, custom: [...settings.custom, copy] }); setEditor(copy); setAliasesText(""); setNotice("已复制命令，请保存设置。");
  }
  function cancelEdit() {
    const previous = settings.custom.find(command => command.id === editor?.id);
    setEditor(previous ? structuredClone(previous) : undefined); setAliasesText(previous?.aliases.join(", ") || "");
    setDirty(false); setError("");
  }
  function addParameter() {
    if (!editor) return;
    const used = new Set(editor.parameters.map(parameter => parameter.id));
    let suffix = 1;
    while (used.has(`parameter${suffix}`)) suffix += 1;
    edit({ parameters: [...editor.parameters, { id: `parameter${suffix}`, name: { zh: "任务参数", en: "Task parameter" }, type: "text" }] });
  }
  function previewImport() { setPreview(previewCommandImport(transferText, settings.custom, commands, () => crypto.randomUUID(), new Date().toISOString())); setRenameConflicts(false); }
  function importPreview() {
    if (!preview || preview.errors.length || locked) return;
    const additions = [...preview.additions];
    if (renameConflicts) for (const conflicting of preview.conflicts) additions.push({ ...conflicting, name: availableCommandName(conflicting.name, [...commands, ...settings.custom, ...additions]), aliases: [] });
    if (settings.custom.length + additions.length > 200) { setError("自定义命令最多 200 个，请减少导入范围。"); return; }
    onChange({ formatVersion: 1, custom: [...settings.custom, ...additions] });
    setTransfer(undefined); setPreview(undefined); setNotice(`已加入 ${additions.length} 个命令到设置草稿${renameConflicts && preview.conflicts.length ? "，重名项已更名并移除冲突别名" : ""}，请保存设置。`);
  }
  function download() {
    const url = URL.createObjectURL(new Blob([transferText], { type: "application/json;charset=utf-8" }));
    const anchor = document.createElement("a"); anchor.href = url; anchor.download = "research-workbench-commands.json"; anchor.click(); URL.revokeObjectURL(url);
  }
  return <section className="custom-commands-panel" aria-label="自定义 Agent 命令">
    <h3>自定义命令</h3><p>为常用科研任务设置快捷名称。选择命令后先准备任务，再由你确认发送。</p>
    <div className="toolbar"><button type="button" disabled={locked || settings.custom.length >= 200} onClick={create}>新建命令</button><button type="button" disabled={locked || dirty} onClick={() => { setTransfer("import"); setTransferText(""); setPreview(undefined); }}>导入</button><button type="button" onClick={() => { setTransfer("export"); setTransferText(malformed.length ? JSON.stringify(value, null, 2) : exportCommandSettings(settings.custom)); }}>导出</button></div>
    {malformed.length > 0 && <p role="alert" className="command-error">{malformed.join(" ")} 请导出保留原配置后检查格式，当前配置保持原样。</p>}
    {error && <ActionFeedback message={error} origin={errorOrigin} kind="error" />}{notice && <ActionFeedback message={notice} origin={noticeOrigin} />}
    <div className="custom-command-layout">
      <nav className="custom-command-list" aria-label="自定义命令列表">{settings.custom.map(command => <button type="button" key={command.id} aria-current={editor?.id === command.id || undefined} onClick={() => choose(command)}><strong>/{command.name}</strong><small>{command.enabled ? "启用" : "停用"} · {command.description || "暂无说明"}</small></button>)}{!settings.custom.length && <p>尚未创建自定义命令。</p>}</nav>
      {editor ? <div className="custom-command-editor">
        <label>命令名称<input aria-label="自定义命令名称" disabled={locked} value={editor.name} onChange={event => edit({ name: event.target.value })} placeholder="例如 paper-note" /></label>
        <label>别名（逗号分隔）<input aria-label="自定义命令别名" disabled={locked} value={aliasesText} onChange={event => { setAliasesText(event.target.value); edit({ aliases: event.target.value.split(/[,，]/).map(alias => alias.trim()).filter(Boolean) }); }} /></label>
        <label>简短描述<input aria-label="自定义命令描述" disabled={locked} maxLength={240} value={editor.description} onChange={event => edit({ description: event.target.value })} /></label>
        <label className="command-checkbox"><input type="checkbox" disabled={locked} checked={editor.enabled} onChange={event => edit({ enabled: event.target.checked })} />启用此命令</label>
        <label>资料范围<select aria-label="自定义命令资料范围" disabled={locked} value={editor.scope} onChange={event => edit({ scope: event.target.value as CustomCommandScope })}>{customCommandScopes.map(scope => <option key={scope} value={scope}>{scopeLabels[scope]}</option>)}</select></label>
        <label>执行方式<select aria-label="自定义命令执行方式" disabled={locked} value={editor.action.kind} onChange={event => edit({ action: event.target.value === "prompt" ? { kind: "prompt", prompt: "请结合当前资料完成研究任务。" } : { kind: "workflow", workflow: "summarize" } })}><option value="prompt">准备提示词任务</option><option value="workflow">打开已有科研工作流</option></select></label>
        {editor.action.kind === "prompt" ? <>
          <label>提示词<textarea aria-label="自定义命令提示词" disabled={locked} rows={7} value={editor.action.prompt} onChange={event => { if (editor.action.kind === "prompt") edit({ action: { ...editor.action, prompt: event.target.value } }); }} /></label>
          <p className="custom-command-variables">可用变量：{"{{currentPaper.title}}"}、{"{{selectedText}}"}、{"{{currentProject.name}}"}、{"{{currentNote.title}}"}、{"{{arguments}}"}。参数使用 {"{{parameter.参数ID}}"}；缺少对应资料时不会发送。</p>
          <label>关联 Skill（可选）<select aria-label="自定义命令关联 Skill" disabled={locked} value={editor.action.skillId || ""} onChange={event => { if (editor.action.kind === "prompt") edit({ action: { ...editor.action, skillId: event.target.value || undefined } }); }}><option value="">不关联</option>{editor.action.skillId && !skills.some(skill => skill.id === (editor.action as { skillId?: string }).skillId) && <option value={editor.action.skillId}>原 Skill 已不存在</option>}{skills.map(skill => <option key={skill.id} value={skill.id}>{skill.name}{skill.disabled || skill.enabled === false ? "（已停用）" : ""}</option>)}</select></label>
        </> : <>
          <label>科研工作流<select aria-label="自定义命令工作流" disabled={locked} value={editor.action.workflow} onChange={event => edit({ action: { kind: "workflow", workflow: event.target.value as CommandWorkflow } })}>{commandWorkflows.map(workflow => <option key={workflow} value={workflow}>{workflowLabels[workflow]}</option>)}</select></label>
          {editor.action.workflow === "summarize" && <label>关联模板（可选）<select aria-label="自定义命令关联模板" disabled={locked} value={editor.action.templateId || ""} onChange={event => { if (editor.action.kind === "workflow") edit({ action: { ...editor.action, templateId: event.target.value || undefined } }); }}><option value="">使用任务配置</option>{editor.action.templateId && !templates.some(template => template.id === (editor.action as { templateId?: string }).templateId) && <option value={editor.action.templateId}>原模板已不存在</option>}{templates.map(template => <option key={template.id} value={template.id}>{template.name || template.id}</option>)}</select></label>}
        </>}
        <div><strong>任务参数</strong>{editor.parameters.map((parameter, index) => <div key={index} className="custom-command-parameter">
          <label>ID<input aria-label={`参数 ${index + 1} ID`} disabled={locked} value={parameter.id} onChange={event => edit({ parameters: editor.parameters.map((item, at) => at === index ? { ...item, id: event.target.value } : item) })} /></label>
          <label>名称<input aria-label={`参数 ${index + 1} 名称`} disabled={locked} value={parameter.name.zh} onChange={event => edit({ parameters: editor.parameters.map((item, at) => at === index ? { ...item, name: { zh: event.target.value, en: event.target.value } } : item) })} /></label>
          <button type="button" disabled={locked} aria-label={`删除参数 ${index + 1}`} onClick={() => edit({ parameters: editor.parameters.filter((_item, at) => at !== index) })}>删除</button>
          <label>默认值<input aria-label={`参数 ${index + 1} 默认值`} disabled={locked} value={parameter.defaultValue || ""} onChange={event => edit({ parameters: editor.parameters.map((item, at) => at === index ? { ...item, defaultValue: event.target.value } : item) })} /></label>
          <label className="command-checkbox"><input type="checkbox" disabled={locked} checked={Boolean(parameter.required)} onChange={event => edit({ parameters: editor.parameters.map((item, at) => at === index ? { ...item, required: event.target.checked } : item) })} />必填</label>
        </div>)}<button type="button" disabled={locked || editor.parameters.length >= 16} onClick={addParameter}>添加文本参数</button></div>
        <div className="toolbar"><button type="button" disabled={locked || !dirty} onClick={apply}>应用命令编辑</button><button type="button" disabled={disabled || !dirty} onClick={cancelEdit}>取消编辑</button><button type="button" disabled={locked || dirty || !settings.custom.some(command => command.id === editor.id)} onClick={() => duplicate(editor)}>复制命令</button><button type="button" disabled={locked || dirty || !settings.custom.some(command => command.id === editor.id)} onClick={() => setDeleteId(editor.id)}>删除命令</button></div>
        {deleteId === editor.id && <div role="region" aria-label="确认删除自定义命令"><p>删除 /{editor.name} 后，已有任务调用历史仍保留。</p><button type="button" disabled={locked} onClick={() => { onChange({ formatVersion: 1, custom: settings.custom.filter(command => command.id !== editor.id) }); setEditor(undefined); setDeleteId(""); setNotice("删除已加入设置草稿，请保存设置。"); }}>确认删除此命令</button><button type="button" onClick={() => setDeleteId("")}>保留命令</button></div>}
      </div> : <p>选择一个命令进行编辑，或新建常用任务。</p>}
    </div>
    {transfer && <div className="custom-command-import" role="region" aria-label={transfer === "import" ? "导入自定义命令" : "导出自定义命令"}>
      <label>{transfer === "import" ? "粘贴命令导出文件内容" : "命令导出内容"}<textarea aria-label="命令 JSON 内容" readOnly={transfer === "export"} value={transferText} onChange={event => { setTransferText(event.target.value); setPreview(undefined); }} /></label>
      {transfer === "import" ? <><label>选择命令 JSON 文件<input type="file" accept=".json,application/json" disabled={locked} onChange={event => { const file = event.target.files?.[0]; if (file) void file.text().then(text => { setTransferText(text); setPreview(undefined); }).catch(problem => setError(String(problem))); }} /></label><button type="button" disabled={locked || !transferText.trim()} onClick={previewImport}>检查导入内容</button></> : <div className="toolbar"><button type="button" onClick={download}>下载 JSON</button><button type="button" onClick={() => void navigator.clipboard.writeText(transferText).then(() => setNotice("导出内容已复制。")).catch(() => setError("复制失败，可选中导出内容后手动复制。"))}>复制</button></div>}
      {preview && <><p>{preview.errors.length ? preview.errors.join(" ") : `可导入 ${preview.additions.length} 个，重名 ${preview.conflicts.length} 个。`}</p>{preview.conflicts.length > 0 && <><p>重名项：{preview.conflicts.map(command => `/${command.name}`).join("、")}</p><label><input type="checkbox" checked={renameConflicts} onChange={event => setRenameConflicts(event.target.checked)} />为重名项自动分配新名称并移除冲突别名（未选中时跳过）</label></>}<button type="button" disabled={locked || preview.errors.length > 0 || !preview.additions.length && !renameConflicts} onClick={importPreview}>将已预览命令加入设置草稿</button></>}
      <button type="button" onClick={() => { setTransfer(undefined); setPreview(undefined); }}>关闭</button>
    </div>}
  </section>;
}
