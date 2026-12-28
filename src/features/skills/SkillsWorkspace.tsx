import { useEffect, useRef, useState, type ReactNode } from "react";
import { errorText, type Row } from "../../shared/api";
import type { GenerationConfig, ModelRouteOption } from "../../shared/contracts";
import { GenerationRecord } from "../agents/ReadingSessionBar";
import { skillResultSummary } from "./skill-result";
import { Markdown } from "../notes/Markdown";
import { Button, EmptyState, Tabs } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import SkillManagerPanel from "./SkillManagerPanel";
import { createSkillAgentTask, readSkillPackage, type SkillManagement } from "./skill-management";
import { isDeepResearchAdaptation, prepareDeepResearchTask } from "./deep-research";
export type { SkillManagement } from "./skill-management";
import "./skills.css";

function SkillResultContent({ log }: { log: Row }) {
  const result = skillResultSummary(log);
  return <div className="skill-result-summary">
    <h4>{result.title}</h4>
    <p>{result.message}</p>
    {result.counts.length > 0 && <dl>{result.counts.map((count) => <div key={count.label}><dt>{count.label}</dt><dd>{count.value}</dd></div>)}</dl>}
    {result.notes.length > 0 && <ul>{result.notes.map((note, index) => <li key={index}>{note}</li>)}</ul>}
  </div>;
}

export type SkillInput = {
  question: string;
  fields: string;
  name: string;
  limit: number;
  generation?: GenerationConfig;
  cwd?: string;
};
export const skillStatusLabels: Record<string, string> = {
  Available: "可执行",
  Running: "运行中",
  Completed: "已完成",
  Failed: "失败",
  Unavailable: "需要配置",
  Partial: "部分完成",
  Cancelled: "已取消",
};
export function skillAvailability(
  skill: Row,
  disabled: boolean,
  agentReady: boolean,
  paperCount: number,
  agentBusy = false,
) {
  if (skill.validation?.ok === false || ["invalid", "damaged", "unreadable"].includes(skill.status)) return "此 Skill 文件包未通过校验，请在文件管理中检查后再运行";
  if (disabled || skill.enabled === false) return "此 Skill 已停用";
  if (!["core", "agent"].includes(skill.route?.type)) return "执行接口尚未实现";
  if (skill.route.type === "agent" && agentBusy)
    return "Agent 正在准备或执行任务，请结束后再运行";
  if (skill.requiresAgent && !agentReady)
    return "请在诊断页检查 Agent 连接，连接就绪后可运行";
  if (
    (skill.parameters || []).some((key: string) =>
      ["paperId", "paperIds"].includes(key),
    ) &&
    !paperCount
  )
    return "请打开论文或在文献库勾选论文";
  return "";
}

export type SkillUseRequest = { workspaceId: string; skillId: string; serial: number };

export default function SkillsWorkspace({
  skills,
  selectedId,
  disabled,
  logs,
  runningId,
  agentReady,
  agentBusy = false,
  agentOption,
  papers,
  activePaper,
  externalNavigation = false,
  question,
  onRun,
  onToggle,
  onOpenResult,
  onSaveResult,
  onConnect,
  onHelp,
  onLink,
  management,
  workflow,
  onShowList,
  actionRequest,
  useRequest,
  onUseRequestHandled,
}: {
  skills: Row[];
  selectedId: string;
  disabled: Row;
  logs: Row[];
  runningId: string;
  agentReady: boolean;
  agentBusy?: boolean;
  agentOption?: ModelRouteOption;
  papers: Row[];
  activePaper?: Row;
  externalNavigation?: boolean;
  question: string;
  onRun: (skill: Row, input: SkillInput) => void;
  onToggle: (skill: Row) => void;
  onOpenResult: (log: Row) => void;
  onSaveResult: (log: Row) => void;
  onConnect: () => void;
  onHelp: () => void;
  onLink: (href: string) => void;
  management?: SkillManagement;
  workflow?: ReactNode;
  onShowList?: () => void;
  actionRequest?: { skillId: string; kind: "edit" | "update" | "remove"; serial: number };
  useRequest?: SkillUseRequest;
  onUseRequestHandled?: (request: SkillUseRequest) => void;
}) {
  const [view, setView] = useState("overview");
  const [input, setInput] = useState<SkillInput>({
    question,
    fields: "研究对象,方法,验证,局限",
    name: "每周文献检索",
    limit: 12,
  });
  const [expanded, setExpanded] = useState("");
  const [copied, setCopied] = useState("");
  const [managementSaving, setManagementSaving] = useState(false);
  const [openingAgent, setOpeningAgent] = useState(false), [agentError, setAgentError] = useState("");
  const opening = useRef(false);
  const skill = skills.find((s) => s.id === selectedId) || skills[0];
  const identity = JSON.stringify([management?.workspaceId, management?.projectId || "", skill?.id, skill?.revision, skill?.treeHash]);
  const latestIdentity = useRef(identity); latestIdentity.current = identity;
  const mounted = useRef(true);
  const handledUseRequest = useRef("");
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  useEffect(() => {
    if (!useRequest || useRequest.workspaceId !== management?.workspaceId ||
        useRequest.skillId !== selectedId || useRequest.skillId !== skill?.id) return;
    const key = JSON.stringify([useRequest.workspaceId, useRequest.skillId, useRequest.serial]);
    if (handledUseRequest.current === key) return;
    handledUseRequest.current = key;
    setView("use");
    onUseRequestHandled?.(useRequest);
  }, [useRequest, management?.workspaceId, selectedId, skill?.id, onUseRequestHandled]);
  const manager = management && <SkillManagerPanel management={management} skill={skill} view={view} onNavigate={setView} actionRequest={actionRequest} onLink={onLink} onSavingChange={setManagementSaving} />;
  if (!skill)
    return (
      <div className="section skills-workspace">{manager}
      <EmptyState
        icon="skills"
        title="尚未找到已安装的 Skills"
        description={management ? "可先创建或从目录导入 Skill；导入和文件建议都需审核后保存。" : "请在诊断中检查应用资源目录。"}
        action={<div className="toolbar">{!externalNavigation && onShowList && <Button icon="panel" onClick={onShowList}>显示 Skills 与导入入口</Button>}<button onClick={onHelp}>查看帮助</button></div>}
      />
      </div>
    );
  const skillPapers = (skill.parameters || []).includes("paperIds")
    ? papers
    : (skill.parameters || []).includes("paperId")
      ? activePaper || papers[0]
        ? [activePaper || papers[0]]
        : []
      : [];
  const reason = skillAvailability(
    skill,
    Boolean(disabled[skill.id]),
    agentReady,
    skillPapers.length,
    agentBusy,
  );
  async function openSkillAgent() {
    if (opening.current || managementSaving || reason) return;
    if (!management?.openAgentTask) { setAgentError("统一 Agent 入口尚未就绪，请检查应用连接。"); return; }
    const selected = structuredClone(skill), selectedPapers = structuredClone(skillPapers);
    opening.current = true; setOpeningAgent(true); setAgentError("");
    try {
      const bundle = await readSkillPackage(management, selected.id);
      if (!mounted.current || latestIdentity.current !== identity) return;
      if (bundle.detail.skill.revision !== selected.revision || bundle.detail.skill.treeHash !== selected.treeHash) throw Error("Skill 已变化，请重新读取后打开 Agent。");
      const task = isDeepResearchAdaptation(selected) ? await prepareDeepResearchTask(management.call, {
        workspaceId: management.workspaceId, skillId: selected.id, question: input.question.trim() || "开展 Deep Research",
        projectId: management.projectId, paperIds: selectedPapers.map(paper => paper.id), allowNetwork: true,
        expectedRevision: selected.revision, expectedTreeHash: selected.treeHash,
      }) : createSkillAgentTask({ workspaceId: management.workspaceId, projectId: management.projectId, skillId: selected.id, mode: "execute", bundle, question: input.question.trim() || undefined, ...(selectedPapers.length ? { scope: { kind: "papers", items: selectedPapers.map(paper => paper.id) } as const } : {}) });
      await management.openAgentTask(task);
    } catch (failure) { if (mounted.current && latestIdentity.current === identity) setAgentError(errorText(failure)); }
    finally { opening.current = false; if (mounted.current) setOpeningAgent(false); }
  }
  const latest = logs.find((entry) => entry.skillId === skill.id);
  const status =
    runningId === skill.id
      ? "Running"
      : reason
        ? "Unavailable"
        : latest?.status || "Available";
  return (
    <div className="section skills-workspace">
      <div className="workspace-heading">
        <div>
          <h2>{skill.name}</h2>
        </div>
        <div className="toolbar">{!externalNavigation && onShowList && <Button icon="panel" onClick={onShowList}>显示 Skills</Button>}<button onClick={onHelp}>帮助</button></div>
      </div>
      <Tabs label="Skill 功能" active={view} onChange={setView} items={[
        { id: "overview", label: "概览" }, { id: "use", label: workflow ? "组会汇报" : "使用" },
        { id: "files", label: "文件" }, { id: "versions", label: "版本" }, { id: "adaptation", label: "适配" }, { id: "review", label: "审核与历史" },
      ]} />
      {manager}
      {workflow && view === "use" && workflow}
      <article className="skill-detail" hidden={view !== "use" || Boolean(workflow)}>
        <div className="skill-title">
          <h3>使用与执行 <HelpTip label="执行方式">{skill.route?.type === "agent" ? `由当前 ${agentOption?.label || "Agent"} 连接执行，结果记录本次实际选入的资料。` : "由工作站执行，结果记录在当前工作区。"}</HelpTip></h3>
          <span className={"skill-status " + status.toLowerCase()}>
            {skillStatusLabels[status] || "状态待确认"}
          </span>
        </div>
        <details>
          <summary>说明与所需资料</summary>
          <p>{skill.description}</p>
          <p>
            所需资料：{(skill.parameters || []).map((key: string) => ({ paperId: "一篇论文", paperIds: "选中的论文", query: "检索词", question: "研究问题", fields: "提取字段", name: "任务名称", frequency: "运行频率" } as Record<string, string>)[key] || "技能设置").join("、") || "无额外输入"}
          </p>
          <p>
            执行环境：
            {skill.requiresAgent
              ? "已连接的执行 Agent"
              : "本机工作站"}
            。
          </p>
        </details>
        {(skill.parameters || []).some((key: string) =>
          ["paperId", "paperIds"].includes(key),
        ) && (
          <div className="skill-paper-input">
            <strong>当前论文（{skillPapers.length}）</strong>
            {skillPapers.map((p) => (
              <p key={p.id}>{p.title || p.id}</p>
            ))}
          </div>
        )}
        {skill.route?.type !== "agent" && (skill.parameters || []).some((key: string) =>
          ["query", "question"].includes(key),
        ) && (
          <label>
            {skill.route?.type === "agent" ? "任务要求 / 研究问题" : "研究问题 / 检索词"}
            <textarea
              rows={3}
              value={input.question}
              disabled={managementSaving}
              onChange={(e) => setInput({ ...input, question: e.target.value })}
            />
          </label>
        )}
        {skill.route?.type !== "agent" && (skill.parameters || []).includes("fields") && (
          <label>
            提取字段（逗号分隔）
            <input
              value={input.fields}
              disabled={managementSaving}
              onChange={(e) => setInput({ ...input, fields: e.target.value })}
            />
          </label>
        )}
        {skill.route?.type !== "agent" && (skill.parameters || []).includes("name") && (
          <label>
            任务名称
            <input
              value={input.name}
              disabled={managementSaving}
              onChange={(e) => setInput({ ...input, name: e.target.value })}
            />
          </label>
        )}
        {skill.id === "literature-discovery" && (
          <label>
            每个来源的候选上限
            <input
              type="number"
              min={1}
              max={30}
              value={input.limit}
              disabled={managementSaving}
              onChange={(e) =>
                setInput({ ...input, limit: Number(e.target.value) })
              }
            />
          </label>
        )}
        {agentError && <p role="alert" className="error">{agentError}</p>}
        {reason && (
          <p className="skill-requirement" role="status">
            {reason}{" "}
            {skill.requiresAgent && !agentReady && (
              <button onClick={onConnect}>打开 Agent 连接</button>
            )}
          </p>
        )}
        <div className="toolbar">
          <button
            disabled={Boolean(reason) || Boolean(runningId) || managementSaving || openingAgent || Boolean(skill.route?.type === "agent" && !management?.openAgentTask)}
            onClick={() => skill.route?.type === "agent" ? void openSkillAgent() : onRun(skill, input)}
          >
            {skill.route?.type === "agent" ? openingAgent ? "正在准备…" : "在 Agent 中使用 Skill" : runningId === skill.id ? "正在执行…" : "运行 Skill"}
          </button>
          <button
            disabled={runningId === skill.id || managementSaving}
            onClick={() => onToggle(skill)}
          >
            {disabled[skill.id] ? "启用" : "停用"}
          </button>
        </div>
      </article>
      <section className="skill-execution-history" hidden={Boolean(workflow) || (view !== "review" && view !== "use")}>
      <h3>执行日志与结果</h3>
      {logs
        .filter((entry) => entry.skillId === skill.id)
        .map((log) => (
          <article className="skill-run" key={log.id || log.time}>
            <div className="skill-title">
              <strong>{skillStatusLabels[log.status] || log.status}</strong>
              <time>{new Date(log.time).toLocaleString("zh-CN")}</time>
            </div>
            <ol>
              {(log.steps || []).map((step: string, i: number) => (
                <li key={i}>{step}</li>
              ))}
            </ol>
            {log.error && (
              <p className="error" role="alert">
                {log.error}
              </p>
            )}
            {["Completed", "Partial", "Cancelled"].includes(log.status) &&
              log.result && (
                <>
                  <div className="toolbar">
                    <button
                      onClick={() =>
                        setExpanded(expanded === log.id ? "" : log.id)
                      }
                    >
                      {expanded === log.id ? "收起结果" : "查看结果"}
                    </button>
                    <button onClick={() => onOpenResult(log)}>打开结果</button>
                    <button onClick={() => onSaveResult(log)}>{log.result?.content ? "导出笔记" : "导出原始记录"}</button>
                    {!log.result?.content && <button onClick={() => {
                      void (async () => {
                        try { await navigator.clipboard.writeText(JSON.stringify(log.result, null, 2)); setCopied(log.id); }
                        catch { setCopied("failed"); }
                      })();
                    }}>{copied === log.id ? "原始记录已复制" : "复制原始记录"}</button>}
                  </div>
                  {expanded === log.id &&
                    (log.result?.content ? (
                      <Markdown text={log.result.content} onLink={onLink} />
                    ) : (
                      <SkillResultContent log={log} />
                    ))}
                  <GenerationRecord audit={log.generation || log.result.generation} />
                </>
              )}
          </article>
        ))}
      {!latest && (
        <p className="muted">
          尚未执行此 Skill。运行后可在这里查看日志、错误与输出。
        </p>
      )}
      {copied === "failed" && <p className="muted" role="status">无法复制原始记录，可使用导出保存。</p>}
      </section>
    </div>
  );
}
