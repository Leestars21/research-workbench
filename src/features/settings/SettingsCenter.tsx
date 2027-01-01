import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { call, callInWorkspace, entries, errorText, type Row } from "../../shared/api";
import {
  latestOnly,
  type SettingsCategory,
  type WorkbenchHost,
} from "../../shared/contracts";
import { Button } from "../../shared/ui";
import { version } from "../../../package.json";
import HelpTip from "../../shared/ui/HelpTip";
import { applyAppearance, appearanceSettingKey, parseAppearance, parseAppearanceConfig } from "../../shared/appearance.ts";
import { applyTypography, parseUiFontSize, uiFontSizeKey, uiFontSizeOptions } from "../../shared/typography";
import ApiServicesPanel from "./ApiServicesPanel";
import NavigationSettings from "./NavigationSettings";
import GenerationSettings from "./GenerationSettings";
import AppearanceSettingsPanel from "./AppearanceSettingsPanel";
import CustomCommandsPanel from "../commands/CustomCommandsPanel";
import AgentQuickPromptsPanel from "./AgentQuickPromptsPanel";
import { agentQuickPromptsKey, parseQuickPrompts, quickPromptProblems } from "../commands/quick-prompts";
import { buildCommandRegistry, type SkillCommandInput } from "../commands/command-registry.ts";
import { agentCommandsKey, commandSettingsProblems, parseCommandSettings, validateCustomCommand } from "../commands/command-settings.ts";
import JournalSettings from "../journals/JournalSettings";
import LibraryColumnSettings from "../library/LibraryColumnSettings";
import { libraryDisplayMode, libraryDisplayModeKey, libraryTablePreferences, libraryTablePreferencesKey } from "../library/table-model";
import "../library/table.css";
import {agentGenerationPreferencesKey,generationConfig,generationProblem,generationDefaultsKey,functionGenerationOverridesKey} from "./generation-model";
import DiagnosticsPanel from "./DiagnosticsPanel";
import { diagnosticsOrderKey } from "./diagnostics-order";
import LegacyWorkspace from "./LegacyWorkspace";
import MineruPanel from "./MineruPanel";
import DirectoriesPanel from "./DirectoriesPanel";
import ExecutionDirectoriesPanel from "./ExecutionDirectoriesPanel";
import SettingsNavigation from "./SettingsNavigation";
import { ConfirmDialog, Field, PathField, StatusBadge } from "./parts";
import { agentModeLabel } from "./diagnostics-report";
import { selectedAgentKind } from "../../app/agent-settings.ts";
import { agentRouteConfirmation, createAgentRouteConfirmationService } from "../../app/agent-route-confirmation.ts";
import { agentRouteDraftNotice, settingsAgentSavePlan, stagedCodexAdapter } from "./settings-agent-route.ts";
import {
  acpArgumentsError,
  bindingView,
  helpTopicFor,
  injectedCategoryNotes,
  resolveSettingsCategory,
  settingsCategories,
  settingsCategoryLabels,
  zoteroAddressError,
} from "./settings-model";
import { useAgentObservation } from "./useAgentObservation";
import "./settings.css";

export { settingsCategories };

type Props = {
  settings: Row;
  workspace?: Row;
  /** A category id; ids of earlier versions (`agent`, `data`, `integrations`) still work. */
  initialCategory?: string;
  externalNavigation?: boolean;
  theme: string;
  onTheme: (value: string) => void;
  onSaved: (next: Row) => void;
  onSwitch: (operation: string, args: Row) => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onAgent: () => void;
  onHelp: (topic: string) => void;
  onLink: (href: string) => void;
  /** Shell services. Without them the inference test is not offered. */
  host?: WorkbenchHost;
  agentConnectionPanel?: ReactNode;
  onRefreshAgentModels?: (agentKind: "codex" | "claude-code") => Promise<Row | undefined>;
  agentModelDirectoryKey?: number;
  /** Existing workspace layout controls save directly through their own workspace service. */
  appearanceLayout?: ReactNode;
  /**
   * Content other modules provide for a category. For 翻译 and AI 总结模板 it is the whole
   * category; for any other category it is shown below the built-in settings.
   */
  panels?: Partial<Record<SettingsCategory, ReactNode>>;
};

/** Directories that can be chosen when a workspace is created. */
const pathLabels: Record<string, string> = {
  databaseDir: "数据库目录",
  vaultDir: "笔记 Vault",
  cacheDir: "论文与解析缓存",
  reportsDir: "报告与默认导出目录",
  backupsDir: "备份目录",
  logsDir: "日志目录",
};
const noPanels: Partial<Record<SettingsCategory, ReactNode>> = {};

export default function SettingsCenter(props: Props) {
  const {
    settings,
    workspace,
    initialCategory = "general",
    externalNavigation = false,
    theme,
    onTheme,
    onSaved,
    onSwitch,
    onError,
    onNotice,
    onAgent,
    onHelp,
    onLink,
    host,
    panels = noPanels,
  } = props;
  const requested = resolveSettingsCategory(initialCategory);
  const [category, setCategory] = useState<SettingsCategory>(
    requested.category,
  );
  const [draft, setDraft] = useState<Row>(settings);
  const [draftTheme, setDraftTheme] = useState(() => parseAppearance(theme));
  const themeDirty = useRef(false);
  const [saving, setSaving] = useState(false);
  const [changed, setChanged] = useState(false);
  const dirtyFields = useRef(new Set<string>());
  const [draftReset, setDraftReset] = useState(0);
  const [commandSkills, setCommandSkills] = useState<SkillCommandInput[]>([]);
  const [commandTemplates, setCommandTemplates] = useState<{ id: string; name?: string }[]>([]);
  const [commandResourcesLoading, setCommandResourcesLoading] = useState(false);
  const [commandResourcesError, setCommandResourcesError] = useState("");
  const commandResourcesGuard = useRef(latestOnly());
  const settingsSaveGuard = useRef(latestOnly());
  const [recent, setRecent] = useState<Row[]>([]);
  const [backups, setBackups] = useState<Row[]>();
  const [binding, setBinding] = useState<Row>();
  const [bindingError, setBindingError] = useState("");
  const [rebinding, setRebinding] = useState(false);
  const [confirmRebind, setConfirmRebind] = useState(false);
  /** The manual MinerU root as last saved from its panel in this visit. */
  const [mineruRoot, setMineruRoot] = useState<string>();
  const [newWorkspace, setNewWorkspace] = useState<Row>({
    path: "",
    name: "科研工作区",
    defaultResearchTopic: "",
    paths: {},
  });
  const bindingGuard = useRef(latestOnly());
  const agent = useAgentObservation(category === "models");
  const savedFontSize = parseUiFontSize(settings[uiFontSizeKey]);
  const previewFontSize = parseUiFontSize(draft[uiFontSizeKey]);
  const savedTheme = parseAppearance(theme);
  const savedAppearanceValue = settings[appearanceSettingKey];
  const draftAppearanceValue = draft[appearanceSettingKey];
  const savedAppearance = useMemo(() => parseAppearanceConfig(savedAppearanceValue), [savedAppearanceValue]);
  const draftAppearance = useMemo(() => parseAppearanceConfig(draftAppearanceValue), [draftAppearanceValue]);
  const savedDisplay = useRef({ theme: savedTheme, config: savedAppearance, fontSize: savedFontSize });
  const workspaceId = String(workspace?.id || settings.dataRoot || "default");
  const draftAgentKind = selectedAgentKind(draft);
  const routeSaveScope = useRef({ workspaceId, kind: draftAgentKind, generation: 0 });
  if (routeSaveScope.current.workspaceId !== workspaceId || routeSaveScope.current.kind !== draftAgentKind)
    routeSaveScope.current = { workspaceId, kind: draftAgentKind, generation: routeSaveScope.current.generation + 1 };
  const savedRoute = agentRouteConfirmation(settings, draftAgentKind);
  const disabledSkills = settings.skillDisabled;
  const availableCommandSkills = useMemo(() => commandSkills.map(skill => ({ ...skill, disabled: Boolean(disabledSkills?.[skill.id]) || skill.disabled })), [commandSkills, disabledSkills]);
  const commandDraft = draft[agentCommandsKey];
  const registeredCommands = useMemo(() => buildCommandRegistry({ skills: availableCommandSkills, templates: commandTemplates, custom: commandDraft, quickPrompts: draft[agentQuickPromptsKey] }).commands, [availableCommandSkills, commandTemplates, commandDraft, draft[agentQuickPromptsKey]]);

  useEffect(() => {
    savedDisplay.current = { theme: savedTheme, config: savedAppearance, fontSize: savedFontSize };
    if (!themeDirty.current) setDraftTheme(savedTheme);
  }, [savedTheme, savedAppearance, savedFontSize]);

  useEffect(() => {
    // A preview changes only this document. The shell receives the mode after Save.
    applyAppearance(document.documentElement, category === "appearance" ? draftTheme : savedTheme, category === "appearance" ? draftAppearance : savedAppearance);
    applyTypography(document.documentElement, { [uiFontSizeKey]: category === "appearance" ? previewFontSize : savedFontSize });
    return () => {
      const saved = savedDisplay.current;
      applyAppearance(document.documentElement, saved.theme, saved.config);
      applyTypography(document.documentElement, { [uiFontSizeKey]: saved.fontSize });
    };
  }, [category, draftTheme, draftAppearance, savedTheme, savedAppearance, previewFontSize, savedFontSize]);

  useEffect(() => {
    const next = resolveSettingsCategory(initialCategory);
    setCategory(next.category);
  }, [initialCategory]);
  useEffect(() => {
    if (dirtyFields.current.size) return;
    // Usage-only refreshes retain the command config object and its active editor.
    setDraft(old => {
      if (JSON.stringify(old) === JSON.stringify(settings)) return old;
      const next = { ...settings };
      for (const key of [agentCommandsKey, agentQuickPromptsKey, appearanceSettingKey])
        if (Object.hasOwn(next, key) && JSON.stringify(old[key]) === JSON.stringify(next[key])) next[key] = old[key];
      return next;
    });
    setChanged(themeDirty.current);
  }, [settings]);
  useEffect(() => {
    dirtyFields.current.clear();
    themeDirty.current = false;
    setDraft(settings);
    setDraftTheme(parseAppearance(theme));
    setChanged(false);
    setSaving(false);
    setDraftReset(value => value + 1);
    setCommandSkills([]);
    setCommandTemplates([]);
    setCommandResourcesError("");
  }, [workspaceId]);
  useEffect(() => {
    const guard = settingsSaveGuard.current;
    return () => guard.cancel();
  }, [workspaceId]);
  useEffect(() => {
    void call("workspaces.list")
      .then((r) => setRecent(entries(r)))
      .catch((e) => onError(errorText(e)));
  }, []);

  async function loadBinding() {
    const ticket = bindingGuard.current.next();
    try {
      const result = await call("library.binding");
      if (!bindingGuard.current.isCurrent(ticket)) return;
      setBinding(result);
      setBindingError("");
    } catch (e) {
      if (bindingGuard.current.isCurrent(ticket)) setBindingError(errorText(e));
    }
  }
  useEffect(() => {
    const bindingTickets = bindingGuard.current;
    if (category === "library") void loadBinding();
    return () => bindingTickets.cancel();
  }, [category]);

  async function loadCommandResources() {
    const ticket = commandResourcesGuard.current.next();
    setCommandResourcesLoading(true);
    const results = await Promise.allSettled([call("skills.list"), call("summaries.templates.list")]);
    if (!commandResourcesGuard.current.isCurrent(ticket)) return;
    const failures: string[] = [];
    if (results[0].status === "fulfilled") setCommandSkills(entries(results[0].value).filter(skill => skill.id && skill.name) as SkillCommandInput[]);
    else failures.push("Skill 登记 · " + errorText(results[0].reason));
    if (results[1].status === "fulfilled") setCommandTemplates(entries(results[1].value).filter(template => template.id).map(template => ({ id: String(template.id), name: template.name })));
    else failures.push("总结模板 · " + errorText(results[1].reason));
    setCommandResourcesError(failures.join("；"));
    setCommandResourcesLoading(false);
  }
  useEffect(() => {
    if (category !== "models") return;
    const guard = commandResourcesGuard.current;
    void loadCommandResources();
    return () => guard.cancel();
  }, [category, workspaceId]);

  /** Opens another category from inside the settings centre. */
  function navigate(next: SettingsCategory, section?: string) {
    const resolved = next === "mineru" && section === "data" ? "dataStorage" : resolveSettingsCategory(next).category;
    setCategory(resolved);
    // The shell keeps its own record of the open category (its sidebar shows it).
    host?.openSettings(resolved);
  }
  function change(key: string, value: unknown) {
    dirtyFields.current.add(key);
    setDraft((old) => ({ ...old, [key]: value }));
    setChanged(true);
  }
  function changeTheme(value: string) {
    const next = parseAppearance(value);
    themeDirty.current = next !== savedTheme;
    setDraftTheme(next);
    setChanged(themeDirty.current || dirtyFields.current.size > 0);
  }
  function cancelSettings() {
    dirtyFields.current.clear();
    themeDirty.current = false;
    setDraft(settings);
    setDraftTheme(savedTheme);
    setChanged(false);
    setDraftReset(value => value + 1);
    applyAppearance(document.documentElement, savedTheme, savedAppearance);
    applyTypography(document.documentElement, { [uiFontSizeKey]: savedFontSize });
  }
  const acpProblem = dirtyFields.current.has("acpArgs")
    ? acpArgumentsError(draft.acpArgs)
    : undefined;
  const zoteroProblem = dirtyFields.current.has("zoteroUrl")
    ? zoteroAddressError(draft.zoteroUrl)
    : undefined;

  async function saveSettings() {
    const ticket = settingsSaveGuard.current.next();
    const generation = routeSaveScope.current.generation;
    const current = () => settingsSaveGuard.current.isCurrent(ticket) && routeSaveScope.current.generation === generation;
    setSaving(true);
    const saved = { ...settings };
    try {
      const plan = settingsAgentSavePlan(settings, draft, dirtyFields.current);
      if (acpProblem && plan.writable.includes("acpArgs")) throw Error(acpProblem);
      if (zoteroProblem) throw Error("Zotero 地址 · " + zoteroProblem);
      if (dirtyFields.current.has(agentQuickPromptsKey) || dirtyFields.current.has(agentCommandsKey)) {
        const problems = quickPromptProblems(draft[agentQuickPromptsKey] ?? parseQuickPrompts(undefined), registeredCommands);
        if (problems.length) throw Error("Agent 快捷提示词 · " + problems.join(" "));
      }
      if (dirtyFields.current.has(agentCommandsKey)) {
        const problems = commandSettingsProblems(draft[agentCommandsKey]);
        const custom = parseCommandSettings(draft[agentCommandsKey]).custom;
        for (const command of custom) problems.push(...validateCustomCommand(command, custom, registeredCommands));
        if (problems.length) throw Error("自定义命令 · " + [...new Set(problems)].join(" "));
      }
      if(dirtyFields.current.has(generationDefaultsKey)){
        const problem=generationProblem(generationConfig(draft[generationDefaultsKey]));
        if(problem)throw Error(problem);
      }
      if(dirtyFields.current.has(functionGenerationOverridesKey)){
        for(const config of Object.values(draft[functionGenerationOverridesKey]||{})){
          const problem=generationProblem(generationConfig(config));if(problem)throw Error(problem);
        }
      }
      if(dirtyFields.current.has(agentGenerationPreferencesKey)){
        for(const preference of Object.values(draft[agentGenerationPreferencesKey]||{}) as Row[]){
          const problem=generationProblem(generationConfig(preference));if(problem)throw Error(problem);
          for(const config of Object.values(preference.functionGenerationOverrides||{})){
            const scopedProblem=generationProblem(generationConfig(config));if(scopedProblem)throw Error(scopedProblem);
          }
        }
      }
      const scopedCall = (op: string, args?: Row) => workspace?.id
        ? callInWorkspace(String(workspace.id), op, args)
        : call(op, args);
      if (!current()) return;
      const latest = await scopedCall("settings.get");
      Object.assign(saved, latest);
      if (!current()) return;
      const savedTransportKeys = new Set<string>();
      // Store this submission's ACP transport before validating the source adapter patch.
      if (selectedAgentKind(settings) === "codex" && plan.preferencePatches.some(patch => patch.kind === "codex" && patch.value.adapter === "acp")) {
        if (selectedAgentKind(latest) !== "codex") throw Error("最新设置中的 Agent 身份已改变，请刷新后重新保存。");
        const sourceRoute = agentRouteConfirmation(latest, "codex");
        if (sourceRoute.status !== "confirmed") throw Error(sourceRoute.message);
        const transportPlan = settingsAgentSavePlan(latest, draft, plan.writable);
        const transportKeys = ["acpCommand", "acpArgs"].filter(key => transportPlan.writable.includes(key));
        const proposed: Row = { ...latest, agentConnectionPreferences: {
          ...latest.agentConnectionPreferences, codex: { ...latest.agentConnectionPreferences?.codex, adapter: "acp" },
        } };
        for (const key of transportKeys) proposed[key] = draft[key];
        const proposedRoute = agentRouteConfirmation(proposed, "codex");
        if (proposedRoute.status !== "confirmed") throw Error(proposedRoute.message);
        for (const key of transportKeys) {
          if (!current()) return;
          await scopedCall("settings.set", { key, value: draft[key] });
          if (!current()) return;
        }
        const transportReadback = await scopedCall("settings.get");
        if (!current()) return;
        if (["acpCommand", "acpArgs"].some(key => transportReadback[key] !== proposed[key]))
          throw Error("ACP 程序与参数已保存，但准确读回未匹配；请刷新后重新保存。");
        for (const key of transportKeys) savedTransportKeys.add(key);
        Object.assign(saved, transportReadback);
      }
      const writePreferencePatch = async (patch: typeof plan.preferencePatches[number]) => {
        const routeWriter = createAgentRouteConfirmationService({
          call: scopedCall,
          scope: () => ({ workspaceId: routeSaveScope.current.workspaceId, kind: patch.kind, generation: routeSaveScope.current.generation }),
        });
        const token = routeWriter.capture();
        if (!token || !current()) return;
        const readback = await routeWriter.patch(token, patch.value);
        if (!current()) return;
        if (patch.kind === "codex" && patch.value.adapter === "acp") {
          const route = agentRouteConfirmation(readback, patch.kind);
          if (route.status !== "confirmed") throw Error(route.message);
        }
        Object.assign(saved, readback);
      };
      const originalKind = selectedAgentKind(saved);
      for (const patch of plan.preferencePatches.filter(value => value.kind === originalKind)) {
        await writePreferencePatch(patch);
        if (!current()) return;
      }
      // Preserve an already confirmed source adapter before saving the newly selected identity.
      if (plan.writable.includes("agentKind")) {
        await scopedCall("settings.set", { key: "agentKind", value: draft.agentKind });
        if (!current()) return;
        saved.agentKind = draft.agentKind;
      }
      for (const patch of plan.preferencePatches.filter(value => value.kind !== originalKind)) {
        await writePreferencePatch(patch);
        if (!current()) return;
      }
      const freshPlan = settingsAgentSavePlan(saved, draft, plan.writable.filter(key => !savedTransportKeys.has(key)));
      const deferred = [...new Set([...plan.deferred, ...freshPlan.deferred])];
      for (const key of freshPlan.writable) {
        if (!current()) return;
        const args = { key, value: draft[key] };
        await scopedCall("settings.set", args);
        saved[key] = draft[key];
      }
      if (!current()) return;
      dirtyFields.current.clear();
      for (const key of deferred) dirtyFields.current.add(key);
      if (themeDirty.current) onTheme(draftTheme);
      themeDirty.current = false;
      savedDisplay.current = { theme: draftTheme, config: parseAppearanceConfig(saved[appearanceSettingKey]), fontSize: parseUiFontSize(saved[uiFontSizeKey]) };
      onSaved(saved);
      setChanged(deferred.length > 0);
      onNotice(
        deferred.length ? agentRouteDraftNotice : category === "pdf"
          ? "设置已保存，阅读器默认值在下一次打开论文时使用。"
          : "设置已保存。",
      );
      if (category === "library") void loadBinding();
    } catch (e) {
      if (!current()) return;
      setChanged(true);
      onError("保存设置 · " + errorText(e));
    } finally {
      if (settingsSaveGuard.current.isCurrent(ticket)) setSaving(false);
    }
  }
  async function backupNow() {
    try {
      const result = await call("backup");
      onNotice("已备份：" + result.path);
      if (backups) setBackups(entries(await call("backup.list")));
    } catch (e) {
      onError(errorText(e));
    }
  }
  async function listBackups() {
    try {
      setBackups(entries(await call("backup.list")));
    } catch (e) {
      onError(errorText(e));
    }
  }
  async function rebind() {
    setConfirmRebind(false);
    setRebinding(true);
    try {
      setBinding(await call("library.binding.rebind", { confirmed: true }));
      onNotice(
        "此工作区已改绑到当前 Zotero 文献库。已有的附件映射与解析索引需要重新核对。",
      );
    } catch (e) {
      onError("改绑文献库 · " + errorText(e));
    } finally {
      setRebinding(false);
    }
  }

  const bound = bindingView(binding);
  const injected = panels[category];
  const shellCategory = requested.category;
  // Without shell services this view cannot tell the shell which category a link inside
  // it opened, so the shell's own list could not follow: it keeps its own navigation.
  const ownNavigation = !externalNavigation || !host;

  return (
    <div className="section settings-center">
      <div className="workspace-heading">
        <div>
          <h2>{settingsCategoryLabels[category]}</h2>
        </div>
        <div className="toolbar">
          <button onClick={() => onHelp(helpTopicFor(category))}>帮助</button>
          <button type="button" disabled={!changed || saving} onClick={cancelSettings}>取消修改</button>
          <button
            disabled={!changed || saving}
            onClick={() => void saveSettings()}
          >
            {saving ? "正在保存…" : "保存"}
          </button>
        </div>
      </div>
      <div
        className={
          "settings-layout " + (ownNavigation ? "" : "external-navigation")
        }
      >
        {ownNavigation && <SettingsNavigation category={category} onSelect={navigate} />}
        <div className="settings-content">
          {!ownNavigation && category !== shellCategory && (
            // Reached through a link inside the settings centre while the shell's own
            // navigation still shows the category the user came from.
            <p className="settings-breadcrumb">
              正在查看“{settingsCategoryLabels[category]}”
              <button onClick={() => navigate(shellCategory)}>
                返回“{settingsCategoryLabels[shellCategory]}”
              </button>
            </p>
          )}
          {category === "navigation" && <NavigationSettings settings={settings} onSaved={onSaved} onError={onError} />}
          {category === "general" && (
            <>
              <label>
                界面语言
                <select value="zh-CN" disabled>
                  <option value="zh-CN">简体中文</option>
                </select>
              </label>
              <label className="checkbox-label">
                <input
                  type="checkbox"
                  checked={draft.restoreWorkspace !== false}
                  onChange={(e) => change("restoreWorkspace", e.target.checked)}
                />
                启动时恢复标签、工作区布局与草稿
              </label>
              <label className="checkbox-label">
                <input
                  type="checkbox"
                  checked={draft.showGettingStarted !== false}
                  onChange={(e) =>
                    change("showGettingStarted", e.target.checked)
                  }
                />
                空工作区显示入门提示
              </label>

              <button onClick={() => navigate("mineru", "data")}>
                管理工作区与数据目录
              </button>
            </>
          )}
          {category === "appearance" && (
            <>
              <h3>外观与布局</h3>
              <AppearanceSettingsPanel mode={draftTheme} config={draftAppearance} onMode={changeTheme} onChange={value => change(appearanceSettingKey, value)} disabled={saving} />
              {props.appearanceLayout}
              <label>
                默认布局
                <select
                  value={draft.defaultLayout || "research"}
                  onChange={(e) => change("defaultLayout", e.target.value)}
                >
                  <option value="reading">专注阅读</option>
                  <option value="research">研究</option>
                  <option value="agent">Agent</option>
                </select>
              </label>
              <label>
                界面字号
                <select
                  aria-label="界面字号"
                  value={previewFontSize}
                  disabled={saving}
                  onChange={(event) => change(uiFontSizeKey, parseUiFontSize(event.target.value))}
                >
                  {uiFontSizeOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
                </select>
              </label>
              <p className="typography-preview" aria-label="界面字号预览">连续阅读、核对依据，记录自己的判断。</p>
              <button type="button" className="btn-ghost" disabled={saving || previewFontSize === savedFontSize} onClick={() => {
                dirtyFields.current.delete(uiFontSizeKey);
                setDraft((old) => ({ ...old, [uiFontSizeKey]: settings[uiFontSizeKey] }));
                setChanged(themeDirty.current || dirtyFields.current.size > 0);
              }}>恢复已保存字号</button>
              <p className="muted">
                主题、配色与字号即时预览，点击“保存”后保留。离开外观页面恢复已保存外观，返回后可继续编辑；“取消修改”清除草稿。
                字号即时预览不改变 PDF 缩放。
              </p>
            </>
          )}
          {category === "library" && (
            <>
              <h3>文献库与 Zotero</h3>
              <Field label="文献库展示方式">
                <select value={libraryDisplayMode(draft[libraryDisplayModeKey])} onChange={event => change(libraryDisplayModeKey, event.target.value)}>
                  <option value="detail">现有文献详情视图</option>
                  <option value="table">Zotero 风格表格视图</option>
                </select>
              </Field>
              <details><summary>文献表格列与顺序</summary><LibraryColumnSettings preferences={libraryTablePreferences(draft[libraryTablePreferencesKey])} onChange={value => change(libraryTablePreferencesKey, value)} disabled={saving} /></details>
              <Field
                label="Zotero Local API 地址"
                hint="只连接本机的 Zotero（127.0.0.1、localhost 或 ::1），只读取，不写入。"
                error={zoteroProblem}
              >
                <input
                  value={draft.zoteroUrl || "http://127.0.0.1:23119"}
                  onChange={(e) => change("zoteroUrl", e.target.value)}
                />
              </Field>
              <PathField
                label="Zotero 数据目录（可选；用于定位附件文件）"
                value={draft.zoteroDataDir || ""}
                onChange={(v) => change("zoteroDataDir", v)}
                optional
                placeholder="留空则自动发现"
              />
              <label className="checkbox-label">
                <input
                  type="checkbox"
                  checked={draft.zoteroProfileDiscovery !== false}
                  onChange={(e) =>
                    change("zoteroProfileDiscovery", e.target.checked)
                  }
                />
                从 Zotero 配置中自动发现数据目录与 MinerU
                缓存目录（只读取路径设置，不读取任何密钥）
              </label>
              <p>支持个人文献库。Collection 刷新与子树勾选位于文献库侧栏。</p>
              <p>
                “暂存回收”和阅读状态仅改变工作站状态。Zotero
                原条目、分类和附件保持只读。
              </p>
              <h4>文献库绑定</h4>
              <p>
                一个工作区只对应一个 Zotero
                文献库，避免附件、解析缓存和证据在不同文献库之间错配。
              </p>
              {bindingError ? (
                <p className="settings-alert" role="alert">
                  无法读取绑定状态：{bindingError}
                </p>
              ) : (
                <p role="status">
                  <StatusBadge
                    tone={
                      bound.canRebind
                        ? "error"
                        : binding?.status === "bound"
                          ? "success"
                          : "idle"
                    }
                    label={binding ? bound.label : "正在读取…"}
                  />
                </p>
              )}
              {bound.note && <p className="muted">{bound.note}</p>}
              {(bound.boundIdentity || bound.currentIdentity) && (
                <dl className="path-summary">
                  {bound.boundIdentity && (
                    <div>
                      <dt>已绑定的文献库</dt>
                      <dd>{bound.boundIdentity}</dd>
                    </div>
                  )}
                  {bound.currentIdentity && (
                    <div>
                      <dt>当前连接的 Zotero</dt>
                      <dd>{bound.currentIdentity}</dd>
                    </div>
                  )}
                </dl>
              )}
              <div className="toolbar">
                <button onClick={() => void loadBinding()}>
                  重新读取绑定状态
                </button>
                {bound.canRebind && (
                  <Button
                    variant="danger"
                    disabled={rebinding}
                    onClick={() => setConfirmRebind(true)}
                  >
                    改绑到当前 Zotero…
                  </Button>
                )}
                <button
                  disabled={changed}
                  title={changed ? "先保存设置再检查" : undefined}
                  onClick={() => navigate("diagnostics")}
                >
                  检查 Zotero 连接与附件
                </button>
              </div>
            </>
          )}
          {category === "pdf" && (
            <>
              <h3>PDF 阅读</h3>
              <label>
                默认滚动模式
                <select
                  value={draft.pdfScrollMode || "continuous"}
                  onChange={(e) => change("pdfScrollMode", e.target.value)}
                >
                  <option value="continuous">连续垂直滚动</option>
                  <option value="single">单页</option>
                </select>
              </label>
              <label>
                默认缩放
                <select
                  value={String(draft.pdfZoom || "page-width")}
                  onChange={(e) =>
                    change(
                      "pdfZoom",
                      e.target.value === "page-width" ||
                        e.target.value === "page-fit"
                        ? e.target.value
                        : Number(e.target.value),
                    )
                  }
                >
                  <option value="page-width">适合宽度</option>
                  <option value="page-fit">适合页面</option>
                  <option value="1">100%</option>
                  <option value="1.25">125%</option>
                  <option value="1.5">150%</option>
                </select>
              </label>
              <p>
                选文使用 PDF.js
                文本层，跨页保留各页来源。单篇已保存的阅读模式和位置优先于默认值。
              </p>
              <button onClick={() => onHelp("pdf")}>阅读操作指南</button>
            </>
          )}
          {category === "translate" && (
            <>
              <h3>翻译</h3>
              {injected ?? (
                <p className="settings-note">
                  {injectedCategoryNotes.translate}
                </p>
              )}
              <div className="toolbar">
                <button onClick={() => navigate("models")}>
                  管理翻译服务与密钥
                </button>
                <button onClick={() => navigate("diagnostics")}>
                  测试翻译服务
                </button>
              </div>
            </>
          )}
          {category === "models" && (
            <>
              <Field label="执行 Agent">
                <select aria-label="设置中的执行 Agent" value={draftAgentKind} onChange={event => {
                  const kind = event.target.value;
                  const adapter = stagedCodexAdapter(settings, draft, draft.agentAdapter === "acp" ? "acp" : "app-server");
                  if (kind === "claude-code" && adapter) change("agentConnectionPreferences", adapter);
                  change("agentKind", kind);
                  change("agentAdapter", kind === "claude-code" ? "claude-cli" : draft.agentConnectionPreferences?.codex?.adapter || "app-server");
                }}>
                  <option value="codex">Codex</option><option value="claude-code">Claude Code</option>
                </select>
              </Field>
              {savedRoute.status !== "confirmed" && <p role="status">{savedRoute.message} 请在连接区明确选择模式并确认保存。此处的连接改动保留为草稿。</p>}
              <p role="status">
                <StatusBadge
                  tone={
                    agent?.connected && !agent.inferenceReady
                      ? "warning"
                      : "idle"
                  }
                  label={
                    !agent
                      ? "正在读取连接状态…"
                      : !agent.available
                        ? "无法读取连接状态"
                        : !agent.connected
                          ? "未连接"
                          : agent.inferenceReady
                            ? `已连接：${agentModeLabel(agent)}`
                            : `已连接但不能推理：${agentModeLabel(agent)}`
                  }
                />{" "}
              </p>
              <div className="toolbar">
                <button onClick={onAgent}>模型选择</button>
                <button onClick={() => navigate("diagnostics")}>连接诊断</button>
              </div>
              <details className="agent-connection-settings">
              <summary>连接设置</summary>
              <p>新请求使用所选 Agent，已有会话保留原 Agent。连接沿用当前登录与提供方；费用在连接诊断中确认，工具请求按实际审批处理。</p>
              <button onClick={() => navigate("workingDirectories")}>管理执行工作目录</button>
              {draftAgentKind === "codex" && <>
              <label>
                默认协议
                <select
                  aria-label="默认协议"
                  value={draft.agentAdapter || "app-server"}
                  onChange={(event) => {
                    change("agentAdapter", event.target.value);
                    const adapter = stagedCodexAdapter(settings, draft, event.target.value);
                    if (adapter) change("agentConnectionPreferences", adapter);
                  }}
                >
                  <option value="app-server">Codex App Server</option>
                  <option value="acp">ACP</option>
                </select>
              </label>
              {draft.agentAdapter !== "acp" && <>
              <label>
                Codex 程序（空白自动匹配 CLI）
                <input
                  value={draft.codexCommand || ""}
                  onChange={(e) => change("codexCommand", e.target.value)}
                />
              </label>
              <PathField
                label="Codex 用户目录（可选）"
                value={draft.codexHome || ""}
                onChange={(v) => change("codexHome", v)}
                optional
                placeholder="留空使用 Codex 自己的默认目录"
              />
              </>}
              {draft.agentAdapter === "acp" && <>
              <label>
                ACP 程序
                <input
                  value={draft.acpCommand || ""}
                  onChange={(e) => change("acpCommand", e.target.value)}
                />
              </label>
              <Field label="ACP 参数（JSON 字符串数组）" error={acpProblem}>
                <input
                  value={draft.acpArgs || "[]"}
                  onChange={(e) => change("acpArgs", e.target.value)}
                />
              </Field>
              </>}
              </>}
              {(draft.agentKind === "claude-code" || draft.agentAdapter === "claude-cli") && <Field label="Claude Code 程序" hint="留空自动匹配已安装的官方 CLI。沿用当前登录和默认配置。">
                <input aria-label="Claude Code 程序" value={draft.claudeCommand || ""} onChange={event => change("claudeCommand", event.target.value)} />
              </Field>}
              <p>需要核对登录、连接或实际推理时，在连接诊断中检查。</p>
              </details>
              <ApiServicesPanel
                key={workspaceId}
                onError={onError}
                onNotice={onNotice}
              />
              <AgentQuickPromptsPanel value={draft[agentQuickPromptsKey]} onChange={value => change(agentQuickPromptsKey, value)} commands={registeredCommands} disabled={saving} />
              <GenerationSettings settings={draft} onChange={change} onRefreshAgentModels={props.onRefreshAgentModels} directoryRevision={props.agentModelDirectoryKey} connectionKey={`${agent?.connected}:${agent?.agentKind}:${agent?.adapter}:${agent?.backendInstance}:${agent?.model}:${agent?.modelCount}`} />
              <CustomCommandsPanel key={`${workspaceId}:${draftReset}`} value={draft[agentCommandsKey]} onChange={value => change(agentCommandsKey, value)} commands={registeredCommands} skills={availableCommandSkills} templates={commandTemplates} disabled={saving || commandResourcesLoading} />
              {commandResourcesError && <p role="alert" className="settings-alert">{commandResourcesError}。已有命令保持原样，请重新读取后核对关联项。</p>}
              <button type="button" disabled={saving || commandResourcesLoading} onClick={() => void loadCommandResources()}>{commandResourcesLoading ? "正在读取 Skill 与模板…" : "重新读取 Skill 与模板"}</button>
            </>
          )}
          {category === "summaryTemplates" && (
            <>
              {injected ?? (
                <p className="settings-note">
                  {injectedCategoryNotes.summaryTemplates}
                </p>
              )}
              <div className="toolbar">
                <button onClick={() => navigate("models")}>设置模型连接</button>
              </div>
            </>
          )}
          {category === "mineru" && (
                <MineruPanel
                  key={workspaceId}
                  manualRoot={mineruRoot ?? String(settings.mineruRoot || "")}
                  onRootSaved={setMineruRoot}
                  onError={onError}
                  onNotice={onNotice}
                  onHelp={onHelp}
                />
          )}
          {category === "workingDirectories" && <ExecutionDirectoriesPanel key={workspaceId} settings={settings} onSaved={onSaved} onError={onError} onNotice={onNotice} />}
          {category === "dataStorage" && (
                <>
                  <DirectoriesPanel workspace={workspace} onSwitch={onSwitch} onError={onError} onNotice={onNotice} onConfigureSource={source => navigate(source === "zotero" ? "library" : source === "research" ? "automation" : "mineru", source === "mineru" ? "mineru" : undefined)} />
                  <div className="toolbar">
                    <button onClick={() => void backupNow()}>立即备份</button>
                    <button onClick={() => void listBackups()}>查看备份</button>
                    <button onClick={() => navigate("diagnostics")}>
                      检查数据库与路径
                    </button>
                  </div>
                  {backups &&
                    (backups.length ? (
                      <ul className="settings-paths" aria-label="备份列表">
                        {backups.map((backup) => (
                          <li key={String(backup.path)}>
                            {String(backup.name)}
                            <small>{String(backup.path)}</small>
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <p className="muted">还没有备份。</p>
                    ))}
                  <h3>打开已有工作站</h3>
                  <button
                    onClick={() =>
                      void open({ directory: true, multiple: false })
                        .then((path) =>
                          typeof path === "string"
                            ? onSwitch("workspaces.open", { path })
                            : undefined,
                        )
                        .catch((e) => onError(errorText(e)))
                    }
                  >
                    选择工作站目录
                  </button>
                  {recent.map((w) => (
                    <div className="recent-workspace" key={w.id}>
                      <span title={w.path}>
                        {w.name} · {w.path}
                      </span>
                      <button
                        disabled={w.id === workspace?.id}
                        onClick={() =>
                          void onSwitch("workspaces.open", {
                            path: w.path,
                          }).catch((e) => onError(errorText(e)))
                        }
                      >
                        打开
                      </button>
                    </div>
                  ))}
                  <h3>创建新科研工作区</h3>
                  <p>
                    独立保存笔记、数据库与输出。选择进阶目录后会在对应位置实际使用。
                  </p>
                  <PathField
                    label="新工作区目录"
                    value={newWorkspace.path}
                    onChange={(path) =>
                      setNewWorkspace({ ...newWorkspace, path })
                    }
                  />
                  <label>
                    名称
                    <input
                      value={newWorkspace.name}
                      onChange={(e) =>
                        setNewWorkspace({
                          ...newWorkspace,
                          name: e.target.value,
                        })
                      }
                    />
                  </label>
                  <label>
                    默认研究主题
                    <input
                      value={newWorkspace.defaultResearchTopic}
                      onChange={(e) =>
                        setNewWorkspace({
                          ...newWorkspace,
                          defaultResearchTopic: e.target.value,
                        })
                      }
                    />
                  </label>
                  <details>
                    <summary>进阶路径</summary>
                    {Object.entries(pathLabels).map(([key, label]) => (
                      <PathField
                        key={key}
                        label={label}
                        value={newWorkspace.paths[key] || ""}
                        onChange={(value) =>
                          setNewWorkspace({
                            ...newWorkspace,
                            paths: { ...newWorkspace.paths, [key]: value },
                          })
                        }
                        optional
                      />
                    ))}
                  </details>
                  <p className="muted">
                    新工作区不注册系统定时任务。之后可在任务页单独配置。
                  </p>
                  <button
                    disabled={!newWorkspace.path}
                    onClick={() =>
                      void onSwitch("workspaces.create", {
                        ...newWorkspace,
                        paths: Object.fromEntries(
                          Object.entries(newWorkspace.paths).filter(
                            ([, v]) => v,
                          ),
                        ),
                      }).catch((e) => onError(errorText(e)))
                    }
                  >
                    创建并打开工作区
                  </button>
                </>
          )}
          {category === "journals" && <JournalSettings onLink={onLink} />}
          {category === "discovery" && !injected && (
            <>
              <h3>文献发现 API</h3>
              <p>
                OpenAlex 与
                Crossref：文献发现及引用扩展已接入，来源失败保留覆盖不足状态。
              </p>
              <p>
                两者都是公开接口，当前不使用密钥。每次检索逐个来源记录成功、失败和返回数量；某个来源失败时结果标为覆盖不足，不会显示为零篇。
              </p>
              <p>Semantic Scholar 与可选外部收费 API：尚未接入。</p>
              <button onClick={() => onHelp("discovery")}>文献发现帮助</button>
            </>
          )}
          {category === "automation" && (
            <>
              <LegacyWorkspace
                onError={onError}
                onNotice={onNotice}
                onHelp={onHelp}
                onLink={onLink}
              />
              <h3>工作站任务与调度</h3>
              <p>
                执行目录在“工作目录”中管理，报告输出位置在“数据存储与备份”中管理。历史报告保留原路径。
              </p>
              <div className="toolbar"><button onClick={() => navigate("workingDirectories")}>配置任务工作目录</button><button onClick={() => navigate("dataStorage")}>配置报告与备份位置</button></div>
              <p>
                Windows Task Scheduler
                首次注册仍需明确操作。完整原工作流接管未通过前保持暂停。
              </p>
              <button onClick={() => onHelp("tasks")}>查看调度使用说明</button>
            </>
          )}
          {category === "diagnostics" && (
            <DiagnosticsPanel
              key={workspaceId}
              host={host}
              agentConnectionPanel={props.agentConnectionPanel}
              moduleOrder={settings[diagnosticsOrderKey]}
              onOrderChange={async order => {
                await call("settings.set", { key: diagnosticsOrderKey, value: order });
                onSaved({ ...settings, [diagnosticsOrderKey]: order });
              }}
              workspaceId={workspaceId}
              onNavigate={navigate}
              onAgent={onAgent}
              onHelp={onHelp}
              onError={onError}
              onNotice={onNotice}
            />
          )}
          {category === "about" && <>
            <p className="settings-version">Research Workbench <strong>{version}</strong></p>
            <p>查看当前版本信息和使用帮助。</p>
            <div className="toolbar"><button onClick={() => onHelp("start")}>使用帮助</button></div>
          </>}
          {injected &&
            category !== "translate" &&
            category !== "summaryTemplates" && (
              <div className="settings-injected">{injected}</div>
            )}
        </div>
      </div>
      {confirmRebind && (
        <ConfirmDialog
          title="改绑到当前 Zotero 文献库？"
          confirmLabel="确认改绑"
          danger
          onCancel={() => setConfirmRebind(false)}
          onConfirm={() => void rebind()}
        >
          <p>
            此工作区将改为对应当前打开的 Zotero 文献库。Zotero 本身不会被修改。
          </p>
          <p>
            已缓存的文献、附件映射、解析索引和证据来自原来的文献库，改绑后需要重新核对；如果只是想临时查看另一个文献库，建议为它新建独立的工作区。
          </p>
          <dl className="path-summary">
            <div>
              <dt>已绑定的文献库</dt>
              <dd>{bound.boundIdentity || "未知"}</dd>
            </div>
            <div>
              <dt>当前连接的 Zotero</dt>
              <dd>{bound.currentIdentity || "未知"}</dd>
            </div>
          </dl>
        </ConfirmDialog>
      )}
    </div>
  );
}
