import { useCallback, useEffect, useMemo, useRef, useState, type ChangeEvent, type SyntheticEvent } from "react";
import { call, callInWorkspace, errorText, getWorkspaceIdentity, type Row } from "../../shared/api";
import { latestOnly, type WorkbenchHost } from "../../shared/contracts";
import { Button, Dialog, Tabs } from "../../shared/ui";
import { ActionMenu, ToggleRow } from "../../shared/ui/WorkbenchControls";
import HelpTip from "../../shared/ui/HelpTip";
import { copyText, saveTextFile } from "./desktop-io.ts";
import TemplateAgentEditor from "./TemplateAgentEditor";
import AgentObjectReview from "../agents/AgentObjectReview";
import { createObjectAgentTask } from "../agents/agent-object-model";
import { templateVersionGuard } from "./template-agent-edit";
import "./summaries.css";

type StepDraft = { id: string; title: string; prompt: string; focus: string[] };
type Draft = {
  id: string;
  name: string;
  description: string;
  mode: string;
  language: string;
  maxCharacters: string;
  steps: StepDraft[];
  merge: { title: string; prompt: string };
};

const NEW = "(new)";
const STARTER_STEP = "请总结文献《{{title}}》（{{authors}}，{{year}}）。\n\n{{evidence}}\n\n请写出研究问题、方法、主要结果和局限。";
const STARTER_MERGE = "下面是对文献《{{title}}》分阶段阅读得到的结果：\n\n{{stageResults}}\n\n请把它们整合成一份完整、不重复的总结。";

function toDraft(template: Row): Draft {
  return {
    id: template.id || "",
    name: template.name || "",
    description: template.description || "",
    mode: template.mode || "single",
    language: template.language || "",
    maxCharacters: template.maxCharacters ? String(template.maxCharacters) : "",
    steps: ((template.steps as Row[]) || []).map((step) => ({ id: step.id || "", title: step.title || "", prompt: step.prompt || "", focus: [...(step.focus || [])] })),
    merge: { title: template.merge?.title || "整合", prompt: template.merge?.prompt || STARTER_MERGE },
  };
}
function fromDraft(draft: Draft): Row {
  const budget = draft.maxCharacters.trim();
  return {
    id: draft.id,
    name: draft.name,
    description: draft.description,
    mode: draft.mode,
    language: draft.language,
    // Anything that is not a whole number is passed on as typed, so Core reports it.
    maxCharacters: budget ? (/^\d+$/.test(budget) ? Number(budget) : budget) : null,
    steps: draft.steps,
    merge: draft.mode === "staged-merge" ? draft.merge : null,
  };
}
const blank = (): Draft => ({ id: "", name: "", description: "", mode: "single", language: "", maxCharacters: "", steps: [{ id: "", title: "总结", prompt: STARTER_STEP, focus: [] }], merge: { title: "整合", prompt: STARTER_MERGE } });

/**
 * Settings panel for summary templates: create, edit, duplicate, delete, choose the
 * default, import and export as JSON, preview the substituted prompts and restore the
 * built-in templates. It also holds the defaults of the summary feature and the switch for
 * saving summaries to Zotero, which is off unless the user turns it on here.
 */
export default function SummaryTemplatesPanel({ host }: { host: WorkbenchHost }) {
  const [listing, setListing] = useState<Row | null>(null);
  const [selectedId, setSelectedId] = useState("");
  const [draft, setDraft] = useState<Draft>(blank);
  const [saved, setSaved] = useState("");
  const [validation, setValidation] = useState<Row | null>(null);
  const [preview, setPreview] = useState<Row | null>(null);
  const [armed, setArmed] = useState("");
  const [working, setWorking] = useState("");
  const [aiSaving, setAiSaving] = useState(false);
  const [agentCreationVisible, setAgentCreationVisible] = useState(false);
  const [page, setPage] = useState("content"), [importOpen, setImportOpen] = useState(false);
  const [templateQuery, setTemplateQuery] = useState("");
  const aiSavingRef = useRef(false);
  const changeAiSaving = useCallback((saving: boolean) => { aiSavingRef.current = saving; setAiSaving(saving); }, []);
  const [importConflict, setImportConflict] = useState("rename");
  const [importResult, setImportResult] = useState<Row | null>(null);
  const [zotero, setZotero] = useState<Row | null>(null);
  const [defaults, setDefaults] = useState({ language: "", maxCharacters: "" });
  const validateGuard = useRef(latestOnly());
  const previewGuard = useRef(latestOnly());
  /** The prompt field the user was in last; variables are inserted at its caret. */
  const lastField = useRef<{ where: number | "merge"; element: HTMLTextAreaElement } | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);

  const templates: Row[] = useMemo(() => listing?.items || [], [listing]);
  const current = templates.find((template) => template.id === selectedId);
  const serialised = JSON.stringify(fromDraft(draft));
  const dirty = serialised !== saved;
  const editorState = useRef({ workspaceId: getWorkspaceIdentity(), selectedId, serialised, dirty });
  editorState.current = { workspaceId: getWorkspaceIdentity(), selectedId, serialised, dirty };
  const agentReloadGuard = useRef(latestOnly()).current;
  const mounted = useRef(true);
  const errors: Row[] = validation?.errors || [];
  const warnings: Row[] = validation?.warnings || [];

  const open = useCallback((template: Row | undefined) => {
    const next = template ? toDraft(template) : blank();
    setSelectedId(template ? template.id : NEW);
    setDraft(next);
    setSaved(template ? JSON.stringify(fromDraft(next)) : "");
    setValidation(null);
    setPreview(null);
    setArmed("");
    lastField.current = null;
  }, []);
  const reload = useCallback(
    async (select?: string) => {
      const listed = await call("summaries.templates.list");
      setListing(listed);
      window.dispatchEvent(new CustomEvent("rwb-summary-templates-changed"));
      const items: Row[] = listed.items || [];
      const wanted = select ?? selectedId;
      if (select !== undefined || !selectedId) open(items.find((template) => template.id === wanted) || items.find((template) => template.isDefault) || items[0]);
      return listed;
    },
    [open, selectedId],
  );
  async function reloadAgentSaved(id: string, selectNew = false) {
    const before = { ...editorState.current }, ticket = agentReloadGuard.next();
    if (!before.workspaceId) return;
    const listed = await callInWorkspace(before.workspaceId, "summaries.templates.list");
    const now = editorState.current;
    if (!mounted.current || !agentReloadGuard.isCurrent(ticket) || getWorkspaceIdentity() !== before.workspaceId || now.workspaceId !== before.workspaceId) return;
    setListing(listed);
    window.dispatchEvent(new CustomEvent("rwb-summary-templates-changed"));
    if (now.selectedId === before.selectedId && (now.selectedId === id || selectNew) && now.serialised === before.serialised && !now.dirty)
      open((listed.items || []).find((template: Row) => template.id === id));
  }
  const loadZotero = useCallback(async () => {
    try {
      setZotero(await call("summaries.zotero.status"));
    } catch (problem) {
      setZotero({ supported: false, message: errorText(problem), enabled: false });
    }
  }, []);
  useEffect(() => {
    mounted.current = true;
    reload().catch((problem) => host.error(errorText(problem)));
    void loadZotero();
    call("settings.get")
      .then((settings) => setDefaults({ language: settings.summaryLanguage || "", maxCharacters: settings.summaryMaxCharacters ? String(settings.summaryMaxCharacters) : "" }))
      .catch((problem) => host.error(errorText(problem)));
    const guards = [validateGuard.current, previewGuard.current];
    return () => { mounted.current = false; agentReloadGuard.cancel(); guards.forEach((guard) => guard.cancel()); };
    // Loaded once when the panel opens.
  }, []);

  // Every change is checked by Core after a short pause; the editor shows what it reports.
  useEffect(() => {
    if (!selectedId) return;
    const ticket = validateGuard.current.next();
    const timer = setTimeout(() => {
      call("summaries.templates.validate", { template: JSON.parse(serialised) })
        .then((result) => {
          if (validateGuard.current.isCurrent(ticket)) setValidation(result);
        })
        .catch((problem) => {
          if (validateGuard.current.isCurrent(ticket)) setValidation({ ok: false, errors: [{ code: "core", message: errorText(problem) }], warnings: [] });
        });
    }, 350);
    return () => clearTimeout(timer);
  }, [serialised, selectedId]);

  async function act(name: string, action: () => Promise<void>) {
    if (working || aiSavingRef.current) return;
    setWorking(name);
    try {
      await action();
    } catch (problem) {
      host.error(errorText(problem));
    } finally {
      setWorking("");
      setArmed("");
    }
  }
  function choose(template: Row | undefined) {
    if (aiSavingRef.current) return;
    const id = template ? template.id : NEW;
    if (dirty && id !== selectedId) {
      setArmed("switch:" + id);
      return;
    }
    open(template);
  }
  const setStep = (index: number, patch: Partial<StepDraft>) => setDraft({ ...draft, steps: draft.steps.map((step, at) => (at === index ? { ...step, ...patch } : step)) });
  function setMode(mode: string) {
    const steps = mode !== "single" && draft.steps.length < 2 ? [...draft.steps, { id: "", title: `阶段 ${draft.steps.length + 1}`, prompt: STARTER_STEP, focus: [] }] : draft.steps;
    setDraft({ ...draft, mode, steps });
  }
  function moveStep(index: number, by: number) {
    lastField.current = null;
    const steps = [...draft.steps];
    const [step] = steps.splice(index, 1);
    steps.splice(index + by, 0, step);
    setDraft({ ...draft, steps });
  }
  function insertVariable(name: string) {
    const at = lastField.current;
    if (!at || !at.element.isConnected) {
      host.notice("先点击要插入变量的提示词，再点变量。");
      return;
    }
    // A text field keeps its selection after losing focus, so it is read when it is needed.
    const { selectionStart: start, selectionEnd: end } = at.element;
    const token = `{{${name}}}`;
    const splice = (text: string) => text.slice(0, start) + token + text.slice(end);
    if (at.where === "merge") setDraft({ ...draft, merge: { ...draft.merge, prompt: splice(draft.merge.prompt) } });
    else setStep(at.where, { prompt: splice(draft.steps[at.where]?.prompt || "") });
    const caret = start + token.length;
    requestAnimationFrame(() => {
      if (!at.element.isConnected) return;
      at.element.focus();
      at.element.setSelectionRange(caret, caret);
    });
  }
  const remember = (where: number | "merge") => (event: SyntheticEvent<HTMLTextAreaElement>) => {
    lastField.current = { where, element: event.currentTarget };
  };

  const save = () =>
    act("save", async () => {
      const stored = await call("summaries.templates.save", { template: fromDraft(draft), ...(current ? templateVersionGuard(current) : {}) });
      host.notice(stored.builtin && !stored.overridden ? "内容与内置模板相同，没有改动" : `已保存模板“${stored.name}”（v${stored.version}）`);
      await reload(stored.id);
    });
  const showPreview = () =>
    act("preview", async () => {
      const ticket = previewGuard.current.next();
      const rendered = await call("summaries.templates.preview", { template: fromDraft(draft) });
      if (previewGuard.current.isCurrent(ticket)) { setPreview(rendered); setPage("preview"); }
    });
  const duplicate = () =>
    act("duplicate", async () => {
      const copy = await call("summaries.templates.duplicate", { id: selectedId });
      host.notice(`已复制为“${copy.name}”`);
      await reload(copy.id);
    });
  const makeDefault = () =>
    act("default", async () => {
      await call("summaries.templates.default", { id: selectedId });
      host.notice("已设为默认模板");
      await reload(selectedId);
    });
  const remove = () =>
    act("delete", async () => {
      await call("summaries.templates.delete", { id: selectedId });
      host.notice("已删除模板。用它生成过的总结保留各自的模板名称与版本。");
      await reload("");
    });
  const reset = (all: boolean) =>
    act("reset", async () => {
      const result = await call("summaries.templates.reset", all ? { all: true } : { id: selectedId });
      host.notice(result.restored ? `已恢复 ${result.restored} 个内置模板；自定义模板没有改动` : "内置模板没有被修改过");
      // A restored built-in is shown again; a template of the user's own keeps its unsaved edits.
      await reload(current?.builtin ? selectedId : undefined);
    });
  const exportTemplates = (ids?: string[]) =>
    act("export", async () => {
      const exported = await call("summaries.templates.export", ids ? { ids } : {});
      if (!exported.count) {
        host.notice("没有自定义或修改过的模板可以导出。内置模板不需要导出。");
        return;
      }
      const path = await saveTextFile("summary-templates.json", exported.text, "json");
      if (path) host.notice(`已导出 ${exported.count} 个模板：${path}`);
    });
  const copyTemplates = () =>
    act("copy", async () => {
      const exported = await call("summaries.templates.export", selectedId && selectedId !== NEW ? { ids: [selectedId] } : {});
      await copyText(exported.text);
      host.notice("已复制模板 JSON（不含任何密钥）");
    });
  async function importFile(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    await act("import", async () => {
      if (file.size > 512 * 1024) throw new Error("总结模板导入：文件超过 512KB");
      const result = await call("summaries.templates.import", { text: await file.text(), onConflict: importConflict });
      setImportResult(result);
      await reload(result.imported?.[0]?.id);
    });
  }
  const setZoteroEnabled = (enabled: boolean) =>
    act("zotero", async () => {
      await call("settings.set", { key: "summaryZoteroWriteEnabled", value: enabled });
      host.notice(enabled ? "已开启“保存到 Zotero”。每次写入前仍需预览并确认。" : "已关闭“保存到 Zotero”");
      await loadZotero();
    });
  const forgetZotero = () =>
    act("forget", async () => {
      const result = await call("summaries.zotero.forget");
      host.notice(result.note || "已清除本机保存的授权");
      await loadZotero();
    });
  const saveDefaults = () =>
    act("defaults", async () => {
      const budget = defaults.maxCharacters.trim();
      const limits = listing?.limits || {};
      if (budget && (!/^\d+$/.test(budget) || Number(budget) < limits.minEvidenceCharacters || Number(budget) > limits.maxEvidenceCharacters))
        throw new Error(`证据篇幅上限需要是 ${limits.minEvidenceCharacters} 到 ${limits.maxEvidenceCharacters} 之间的整数`);
      await call("settings.set", { key: "summaryLanguage", value: defaults.language.trim() || null });
      await call("settings.set", { key: "summaryMaxCharacters", value: budget ? Number(budget) : null });
      host.notice("已保存默认设置");
    });

  if (!listing) return <p className="muted" role="status">正在读取总结模板…</p>;
  const limits: Row = listing.limits || {};
  const staged = draft.mode !== "single";
  const pendingSwitch = armed.startsWith("switch:") ? armed.slice(7) : "";
  return (
    <div className="summary-ui summary-panel">
      <div className="summary-template-help"><HelpTip label="总结模板">
        模板决定 AI 总结分几步、每一步读取哪些章节、对模型提出什么要求。证据与写作规则（区分原文、综合判断、AI 建议和未找到的信息，不得捏造数据）由工作站附加在每个提示词之后，模板无法去掉它们。
      </HelpTip></div>
      <Tabs label="总结模板页面" active={page} onChange={setPage} items={[{ id: "content", label: "内容" }, { id: "config", label: "运行配置" }, { id: "preview", label: "预览" }, { id: "review", label: "审核与历史" }, { id: "defaults", label: "默认设置" }]} />
      <section hidden={page !== "review"}>
        <div className="toolbar"><Button disabled={Boolean(working) || aiSaving} onClick={() => void act("agent-create", async () => { const workspaceId = getWorkspaceIdentity(); if (!workspaceId) throw Error("尚未确认当前工作区。"); await host.openAgentTask(createObjectAgentTask({ workspaceId, origin: { module: "templates" }, kind: "template", intent: "create" })); setAgentCreationVisible(true); })}>使用 Agent 创建模板</Button><Button disabled={aiSaving} onClick={() => setAgentCreationVisible(!agentCreationVisible)}>{agentCreationVisible ? "收起新建建议" : "查看新建模板建议"}</Button></div>
        {agentCreationVisible && <AgentObjectReview host={host} origin={{ module: "templates" }} kind="template" disabled={Boolean(working) || aiSaving} onSavingChange={changeAiSaving} onSaved={record => reloadAgentSaved(record.id, true)} />}
      </section>
      <fieldset disabled={aiSaving} aria-busy={aiSaving || undefined} aria-label="总结模板编辑区域" style={{ border: 0, padding: 0, margin: 0, minWidth: 0 }}>
      <div className="summary-templates" hidden={page === "defaults"}>
        <aside className="summary-template-list" aria-label="模板列表">
          <div className="toolbar">
            <Button small icon="plus" onClick={() => choose(undefined)}>
              新建
            </Button>
            <Button small disabled={Boolean(working)} onClick={() => setImportOpen(true)}>
              导入…
            </Button>
            <ActionMenu label="模板库更多操作" iconOnly disabled={Boolean(working)} actions={[{ id: "export", label: "导出全部模板", icon: "export", run: () => exportTemplates() }, { id: "reset-all", label: "恢复全部内置模板", disabled: !templates.some(template => template.overridden), run: () => setArmed("reset-all") }]} />
          </div>
          <input ref={fileInput} type="file" accept=".json,application/json" hidden aria-label="选择要导入的模板文件" onChange={importFile} />
          <input aria-label="搜索总结模板" placeholder="搜索模板" value={templateQuery} onChange={event => setTemplateQuery(event.target.value)} />
          <select className="summary-template-picker" aria-label="选择总结模板" value={selectedId} onChange={event => choose(event.target.value === NEW ? undefined : templates.find(template => template.id === event.target.value))}>
            <option value={NEW}>新模板</option>
            {templates.map(template => <option key={template.id} value={template.id}>{template.name}{template.isDefault ? " · 默认" : ""}</option>)}
          </select>
          {importOpen && <Dialog title="导入总结模板" onClose={() => setImportOpen(false)}>
          <label className="summary-field">
            <span>导入时遇到相同的模板</span>
            <select value={importConflict} onChange={(event) => setImportConflict(event.target.value)}>
              <option value="rename">保留两者（导入的改名）</option>
              <option value="skip">跳过已有的</option>
              <option value="replace">用导入的替换我的同名模板</option>
            </select>
          </label>
          <div className="toolbar"><Button disabled={Boolean(working)} onClick={() => fileInput.current?.click()}>选择 JSON 文件</Button><Button disabled={Boolean(working)} onClick={() => setImportOpen(false)}>关闭</Button></div>
          </Dialog>}
          {importResult && (
            <div className="summary-callout" data-tone={(importResult.rejected || []).length ? "warn" : "ok"} role="status">
              <p>
                导入 {importResult.imported?.length || 0} 个，跳过 {importResult.skipped?.length || 0} 个，未通过校验 {importResult.rejected?.length || 0} 个。导入的模板都是自定义模板，不会替换内置模板。
              </p>
              {(importResult.rejected || []).map((rejected: Row, index: number) => (
                <p key={index}>
                  “{rejected.name}”：{(rejected.errors || []).map((issue: Row) => issue.message).join("；")}
                </p>
              ))}
              <Button small variant="ghost" onClick={() => setImportResult(null)}>
                知道了
              </Button>
            </div>
          )}
          <ul>
            {selectedId === NEW && (
              <li>
                <button type="button" className="summary-version" aria-current="true">
                  <strong>{draft.name || "新模板"}</strong>
                  <span className="muted">尚未保存</span>
                </button>
              </li>
            )}
            {templates.filter(template => `${template.name} ${template.description || ""}`.toLocaleLowerCase().includes(templateQuery.trim().toLocaleLowerCase())).map((template) => (
              <li key={template.id}>
                <button type="button" className="summary-version" aria-current={template.id === selectedId ? "true" : undefined} onClick={() => choose(template)}>
                  <strong title={template.name}>{template.name}</strong>
                  <span className="muted">
                    {template.modeLabel} · {template.calls} 次调用 · v{template.version}
                  </span>
                  <span className="summary-flags">
                    <span className="summary-badge">{template.builtin ? (template.overridden ? "内置（已修改）" : "内置") : "自定义"}</span>
                    {template.isDefault && (
                      <span className="summary-badge" data-tone="ok">
                        默认
                      </span>
                    )}
                    {template.builtinUpdateAvailable && (
                      <span className="summary-badge" data-tone="warn" title="内置模板已更新；恢复默认可以取得新的写法">
                        内置版本有更新
                      </span>
                    )}
                    {(template.issues || []).length > 0 && (
                      <span className="summary-badge" data-tone="danger">
                        有问题
                      </span>
                    )}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </aside>

        <div className="summary-editor">
          {pendingSwitch && (
            <div className="summary-callout" data-tone="warn" role="alert">
              <p>当前模板有未保存的修改。</p>
              <div className="toolbar">
                <Button small variant="danger" onClick={() => open(pendingSwitch === NEW ? undefined : templates.find((template) => template.id === pendingSwitch))}>
                  放弃修改并切换
                </Button>
                <Button small onClick={() => setArmed("")}>
                  继续编辑
                </Button>
              </div>
            </div>
          )}
          {current?.builtin && page === "content" && (
            <p className="summary-callout" data-tone="muted">
              {current.overridden
                ? `这是你修改过的内置模板（基于内置版本 v${current.builtinVersion}）。“恢复默认”会换回内置的写法。`
                : "这是内置模板。修改并保存后会以你的版本为准，随时可以“恢复默认”；也可以“复制”后在副本上修改。"}
            </p>
          )}
          <div className="summary-editor-grid" hidden={page !== "content" && page !== "config"}>
            <label className="summary-field" hidden={page !== "content"}>
              <span>名称</span>
              <input value={draft.name} maxLength={80} onChange={(event) => setDraft({ ...draft, name: event.target.value })} />
            </label>
            <label className="summary-field" hidden={page !== "config"}>
              <span>总结模式</span>
              <select value={draft.mode} onChange={(event) => setMode(event.target.value)}>
                {((listing.modes as Row[]) || []).map((mode) => (
                  <option key={mode.id} value={mode.id}>
                    {mode.label}
                    {mode.id === "single" ? "：一次调用" : mode.id === "staged" ? "：每个阶段一次调用，结果按阶段拼接" : "：各阶段之后再整合一次"}
                  </option>
                ))}
              </select>
            </label>
            <label className="summary-field" hidden={page !== "content"}>
              <span>说明</span>
              <input value={draft.description} maxLength={400} onChange={(event) => setDraft({ ...draft, description: event.target.value })} />
            </label>
            <label className="summary-field" hidden={page !== "config"}>
              <span>输出语言（可选）</span>
              <input value={draft.language} maxLength={40} placeholder={`留空使用默认设置（${defaults.language || "简体中文"}）`} onChange={(event) => setDraft({ ...draft, language: event.target.value })} />
            </label>
            <label className="summary-field" hidden={page !== "config"}>
              <span>证据篇幅上限（字符，可选）</span>
              <input value={draft.maxCharacters} inputMode="numeric" placeholder={`留空使用默认设置（${defaults.maxCharacters || limits.defaultEvidenceCharacters}）`} onChange={(event) => setDraft({ ...draft, maxCharacters: event.target.value })} />
              <small className="muted">
                每篇文献最多读取这么多字符的全文（{limits.minEvidenceCharacters}–{limits.maxEvidenceCharacters}）。超出时正文优先、附录靠后，被截取的章节会在结果中标明。
              </small>
            </label>
          </div>

          <section hidden={page !== "content"} className="summary-template-content">
          <div>
            <h4>可用变量（点击插入到光标处）</h4>
            <div className="summary-variables">
              {((listing.variables as Row[]) || []).map((variable) => (
                <button key={variable.name} type="button" title={variable.label} onClick={() => insertVariable(variable.name)}>
                  {`{{${variable.name}}}`}
                  {variable.required ? " *" : ""}
                </button>
              ))}
              {draft.mode === "staged-merge" && (
                <button type="button" title={listing.mergeVariable?.label} onClick={() => insertVariable(listing.mergeVariable?.name || "stageResults")}>
                  {`{{${listing.mergeVariable?.name || "stageResults"}}}`} *
                </button>
              )}
            </div>
            <small className="muted">
              带 * 的变量必填：每个阶段的提示词都要有 {"{{evidence}}"}（它列出本次提供的证据编号与章节；证据原文作为结构化数据随请求发送）。
              {draft.mode === "staged-merge" ? " 整合提示词要有 {{stageResults}}。" : ""}
            </small>
          </div>

          {draft.steps.map((step, index) => (
            <fieldset className="summary-step" key={index}>
              <legend>{staged ? `阶段 ${index + 1}` : "提示词"}</legend>
              {staged && (
                <label className="summary-field">
                  <span>阶段标题（会作为结果中的小节标题）</span>
                  <input value={step.title} maxLength={60} onChange={(event) => setStep(index, { title: event.target.value })} />
                </label>
              )}
              <div>
                <small className="muted">这一步读取的章节（不选表示全部章节）</small>
                <div className="summary-focus">
                  {((listing.focusRoles as Row[]) || []).map((role) => (
                    <label className="summary-check" key={role.id}>
                      <input
                        type="checkbox"
                        checked={step.focus.includes(role.id)}
                        onChange={(event) => setStep(index, { focus: event.target.checked ? [...step.focus, role.id] : step.focus.filter((id) => id !== role.id) })}
                      />
                      {role.label}
                    </label>
                  ))}
                </div>
              </div>
              <label className="summary-field">
                <span>提示词</span>
                <textarea value={step.prompt} spellCheck={false} onChange={(event) => setStep(index, { prompt: event.target.value })} onFocus={remember(index)} />
                <small className="muted">
                  {step.prompt.length}/{limits.promptCharacters} 个字符
                </small>
              </label>
              {staged && (
                <div className="toolbar">
                  <Button small variant="ghost" disabled={index === 0} onClick={() => moveStep(index, -1)}>
                    上移
                  </Button>
                  <Button small variant="ghost" disabled={index === draft.steps.length - 1} onClick={() => moveStep(index, 1)}>
                    下移
                  </Button>
                  <Button
                    small
                    variant="ghost"
                    disabled={draft.steps.length <= 2}
                    onClick={() => {
                      lastField.current = null;
                      setDraft({ ...draft, steps: draft.steps.filter((_, at) => at !== index) });
                    }}
                  >
                    删除这个阶段
                  </Button>
                </div>
              )}
            </fieldset>
          ))}
          {staged && (
            <div className="toolbar">
              <Button small icon="plus" disabled={draft.steps.length >= (limits.steps || 8)} onClick={() => setDraft({ ...draft, steps: [...draft.steps, { id: "", title: `阶段 ${draft.steps.length + 1}`, prompt: STARTER_STEP, focus: [] }] })}>
                添加阶段
              </Button>
              <span>{listing.focusNote}</span>
            </div>
          )}
          {!staged && draft.steps.length > 1 && (
            <div className="toolbar">
              <Button small onClick={() => setDraft({ ...draft, steps: draft.steps.slice(0, 1) })}>只保留第一个步骤</Button>
              <span>单轮模式只能有一个步骤。</span>
            </div>
          )}
          {draft.mode === "staged-merge" && (
            <fieldset className="summary-step">
              <legend>整合</legend>
              <label className="summary-field">
                <span>整合提示词（读取各阶段的结果，不再读取文献）</span>
                <textarea value={draft.merge.prompt} spellCheck={false} onChange={(event) => setDraft({ ...draft, merge: { ...draft.merge, prompt: event.target.value } })} onFocus={remember("merge")} />
              </label>
            </fieldset>
          )}
          </section>

          {errors.length > 0 && (
            <div className="summary-callout" data-tone="danger" role="alert">
              <p>需要修正后才能保存：</p>
              <ul className="summary-issues">
                {errors.map((issue, index) => (
                  <li key={index}>{issue.message}</li>
                ))}
              </ul>
            </div>
          )}
          {errors.length === 0 && warnings.length > 0 && (
            <div className="summary-callout" data-tone="warn" role="status">
              <ul className="summary-issues">
                {warnings.map((issue, index) => (
                  <li key={index}>{issue.message}</li>
                ))}
              </ul>
            </div>
          )}

          <section hidden={page !== "review"}>{current ? <TemplateAgentEditor key={`${current.id}:${current.version}:${current.fingerprint}`} host={host} template={current} disabled={dirty || Boolean(working)} onSavingChange={changeAiSaving} onSaved={async id => { await reloadAgentSaved(id); }} /> : <p className="muted">新模板保存后可查看版本历史；Agent 新建建议在上方审核。</p>}</section>

          <div className="toolbar">
            <Button variant="primary" icon="save" disabled={!dirty || errors.length > 0 || !validation || Boolean(working)} onClick={save}>
              {selectedId === NEW ? "保存为新模板" : "保存"}
            </Button>
            <Button disabled={errors.length > 0 || !validation || Boolean(working)} onClick={showPreview}>
              预览变量替换
            </Button>
            {current && (
              <ActionMenu label="当前模板更多操作" iconOnly disabled={Boolean(working)} actions={[
                { id: "copy", label: "复制为新模板", disabled: dirty, run: duplicate },
                { id: "default", label: current.isDefault ? "已是默认模板" : "设为默认", disabled: dirty || current.isDefault || (current.issues || []).length > 0, run: makeDefault },
                { id: "json", label: "复制 JSON", run: copyTemplates },
                { id: "export", label: "导出此模板", icon: "export", disabled: dirty, run: () => exportTemplates([current.id]) },
                ...(dirty ? [{ id: "discard", label: "放弃修改", run: () => open(current) }] : []),
                ...(current.builtin && current.overridden ? [{ id: "reset", label: "恢复内置写法", run: () => setArmed("reset") }] : []),
                ...(!current.builtin ? [{ id: "delete", label: "删除自定义模板", icon: "trash" as const, run: () => setArmed("delete") }] : []),
              ]} />
            )}
            {current?.isDefault && <span className="muted">默认模板</span>}
            {dirty && <span role="status" className="muted">有未保存的修改</span>}
          </div>

          <section hidden={page !== "preview"}>
          {!preview && <p className="muted">点击“预览变量替换”，核对示例文献中的实际提示词。</p>}
          {preview && (
            <div className="summary-preview" aria-label="变量替换预览">
              <h4>预览（使用示例文献；变量已替换，以下是实际会发送的提示词）</h4>
              {preview.ok === false ? (
                <p className="summary-callout" data-tone="danger">
                  {(preview.errors || []).map((issue: Row) => issue.message).join("；")}
                </p>
              ) : (
                <>
                  <div className="table-scroll">
                    <table>
                      <tbody>
                        {Object.entries((preview.variables as Row) || {}).map(([name, value]) => (
                          <tr key={name}>
                            <td>{`{{${name}}}`}</td>
                            <td>{String(value)}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                  {((preview.steps as Row[]) || []).map((step, index) => (
                    <details key={step.id} open={index === 0}>
                      <summary>
                        {index + 1}. {step.title}（{step.characters} 个字符）
                      </summary>
                      <pre tabIndex={0}>{step.prompt}</pre>
                    </details>
                  ))}
                  <Button small variant="ghost" onClick={() => setPreview(null)}>
                    收起预览
                  </Button>
                </>
              )}
            </div>
          )}
          </section>
        </div>
      </div>

      </fieldset>
      {["reset-all", "reset", "delete"].includes(armed) && <Dialog title={armed === "delete" ? "删除自定义模板" : "恢复内置模板"} onClose={() => { if (!working && !aiSaving) setArmed(""); }}>
        <p>{armed === "delete" ? `确认删除“${current?.name || "当前模板"}”？已有总结与版本历史保留。` : armed === "reset-all" ? "确认恢复全部内置模板的默认写法？" : `确认恢复“${current?.name || "当前模板"}”的内置写法？`}</p>
        <div className="toolbar"><Button variant="danger" disabled={Boolean(working) || aiSaving} onClick={() => armed === "delete" ? remove() : reset(armed === "reset-all")}>确认{armed === "delete" ? "删除" : "恢复"}</Button><Button disabled={Boolean(working) || aiSaving} onClick={() => setArmed("")}>取消</Button></div>
      </Dialog>}
      <section hidden={page !== "defaults"}>
      <h3>默认设置</h3>
      <div className="summary-editor-grid">
        <label className="summary-field">
          <span>默认输出语言</span>
          <input value={defaults.language} maxLength={40} placeholder="简体中文" onChange={(event) => setDefaults({ ...defaults, language: event.target.value })} />
        </label>
        <label className="summary-field">
          <span>默认证据篇幅上限（字符）</span>
          <input value={defaults.maxCharacters} inputMode="numeric" placeholder={String(limits.defaultEvidenceCharacters || "")} onChange={(event) => setDefaults({ ...defaults, maxCharacters: event.target.value })} />
        </label>
      </div>
      <div className="toolbar">
        <Button small disabled={Boolean(working)} onClick={saveDefaults}>
          保存默认设置
        </Button>
        <span>模板里填写的语言和篇幅优先于这里的默认值。</span>
      </div>

      <h3>保存到 Zotero</h3>
      <p className="muted">默认关闭。开启后，可以把 Agent 问答或总结手动保存为对应文献的新子笔记。</p>
      {zotero ? (
        <>
          <ToggleRow label="允许手动保存问答和总结到 Zotero" checked={zotero.enabled === true} disabled={Boolean(working)} onChange={event => setZoteroEnabled(event.target.checked)}><small className="muted">每次需预览并确认</small></ToggleRow>
          <p className="summary-callout" data-tone={zotero.supported ? "muted" : "warn"}>
            {zotero.supported ? `当前 Zotero ${zotero.version} 支持本地写入授权。` : `现在无法写入：${zotero.message}`} 写入请求只在你确认之后由工作站发出；未确认时不会向 Zotero 发送任何写入或授权请求。
          </p>
          {((zotero.risks as Row[]) || []).map((risk) => (
            <p className="summary-callout" data-tone="warn" key={risk.code}>
              {risk.message}
            </p>
          ))}
          <div className="toolbar">
            <Button small disabled={Boolean(working) || !zotero.authorizationStored} onClick={forgetZotero}>
              清除本机保存的 Zotero 授权
            </Button>
            <Button small variant="ghost" icon="refresh" disabled={Boolean(working)} onClick={() => void loadZotero()}>
              重新检测
            </Button>
            <span>
              {zotero.authorizationStored
                ? "本机保存了一个“始终允许”的授权（在系统凭据管理器中，不在工作区数据库里）。"
                : "本机没有保存 Zotero 授权。选择“允许”的单次授权用完即弃。"}
            </span>
          </div>
        </>
      ) : (
        <p className="muted" role="status">
          正在检测 Zotero…
        </p>
      )}
      </section>
    </div>
  );
}
