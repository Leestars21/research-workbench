import { useEffect, useMemo, useRef, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { call as coreCall, type Row } from "../../shared/api";
import type { WorkbenchHost } from "../../shared/contracts";
import { Button, Dialog } from "../../shared/ui";
import { managedBlockPresentation } from "../notes/managed-session-note";
import {
  agentZoteroWriteAllowed, createAgentZoteroController,
  type AgentZoteroState, type AgentZoteroTarget,
} from "./agent-zotero-write";
import "./agent-zotero-write.css";

const initial: AgentZoteroState = {
  preview: null, outcome: null, error: "", loading: false,
  busy: false, confirmed: false, targetPaperId: "",
};
const outcomes: Record<string, { title: string; tone: string }> = {
  written: { title: "已保存到 Zotero 子笔记", tone: "ok" },
  duplicate: { title: "本轮回答已经保存", tone: "muted" },
  unknown: { title: "保存结果待核对", tone: "warn" },
  denied: { title: "Zotero 未授权本次保存", tone: "warn" },
  unsupported: { title: "当前 Zotero 暂时无法保存", tone: "warn" },
  "rate-limited": { title: "请稍后再试", tone: "warn" },
  "not-attempted": { title: "本轮尚未发出创建请求", tone: "muted" },
  "not-created": { title: "已核对：没有创建子笔记", tone: "muted" },
  failed: { title: "本次保存未完成", tone: "danger" },
};
export type AgentZoteroWriteDialogProps = AgentZoteroTarget & {
  host: WorkbenchHost;
  call?: (op: string, args?: Row) => Promise<any>;
  onClose(): void;
  onChanged?(result: Row): void;
  onBusyChange?(busy: boolean): void;
};

function PreviewMarkdown({ markdown, host }: { markdown: string; host: WorkbenchHost }) {
  return <ReactMarkdown remarkPlugins={[remarkGfm, remarkMath]} rehypePlugins={[rehypeKatex]}
    urlTransform={(url) => /^(rwb:|https?:|#)/.test(url) ? url : ""}
    components={{
      img: ({ alt }) => <span className="muted">[图片未加载：{alt || "无说明"}]</span>,
      a: ({ href, children }) => <a href={href} onClick={(event) => {
        event.preventDefault();
        if (href) host.openLink(href);
      }}>{children}</a>,
    }}>{markdown}</ReactMarkdown>;
}

export function AgentZoteroWriteDialog({
  host, sessionId, messageId, attemptId, call = coreCall,
  onClose, onChanged, onBusyChange,
}: AgentZoteroWriteDialogProps) {
  const [state, setState] = useState(initial);
  const [query, setQuery] = useState("");
  const savePanel = useRef<HTMLDivElement>(null);
  const callbacks = useRef({ onBusyChange, onChanged });
  callbacks.current = { onBusyChange, onChanged };
  const controller = useMemo(
    () => createAgentZoteroController(
      { sessionId, messageId, attemptId },
      { call, onChange: setState,
        onBusyChange: (busy) => callbacks.current.onBusyChange?.(busy),
        onChanged: (result) => callbacks.current.onChanged?.(result) },
    ),
    [sessionId, messageId, attemptId, call],
  );
  useEffect(() => {
    setState(initial);
    void controller.load();
    return () => controller.dispose();
  }, [controller]);
  const preview = state.preview;
  const target = preview?.target;
  const candidates: Row[] = useMemo(() => {
    const all = [
      ...(preview?.targetCandidates || []), ...(preview?.availableTargets || []),
    ];
    if (target) all.unshift(target);
    const seen = new Set<string>();
    return all.filter((paper: Row) => {
      if (!paper.paperId || seen.has(paper.paperId)) return false;
      seen.add(paper.paperId);
      return paper.paperId === state.targetPaperId || !query ||
        (String(paper.title || "") + " " + String(paper.parentKey || "")).toLowerCase().includes(query.toLowerCase());
    }).slice(0, 80);
  }, [preview, query, target, state.targetPaperId]);
  const outcome = state.outcome;
  useEffect(() => {
    if (outcome) savePanel.current?.closest(".ui-dialog-content")?.scrollTo({ top: 0, behavior: "instant" });
  }, [outcome]);
  const shown = outcome ? outcomes[outcome.status] || outcomes.failed : null;
  const needsVerification = Boolean(preview?.needsVerification || outcome?.needsVerification);
  const markdown = String(preview?.note?.markdown || "");
  const bodyMarker = "\n## 本轮问题、回答和证据\n\n";
  const bodyStart = markdown.indexOf(bodyMarker);
  const documentRecord = bodyStart >= 0 ? markdown.slice(0, bodyStart).trim() : "";
  const documentBody = bodyStart >= 0 ? markdown.slice(bodyStart + bodyMarker.length) : markdown;
  const noteView = managedBlockPresentation({ content: documentBody, baseContent: documentBody });
  return (
    <Dialog title="保存本轮回答到 Zotero" onClose={() => {
      if (!state.busy) onClose();
    }}>
      <div className="agent-zotero-save" ref={savePanel}>
        <p className="muted">核对目标文献和本轮问答，确认后新建一条子笔记。</p>
        {state.error && <p className="agent-zotero-callout" data-tone="danger" role="alert">{state.error}</p>}
        {state.loading && !preview && <p className="muted" role="status">正在准备问答预览…</p>}
        {preview && <>
          {shown && outcome && <div className="agent-zotero-callout" data-tone={shown.tone} role="status">
            <strong>{shown.title}</strong>
            <p>{outcome.message}</p>
            {outcome.noteKey && <p>Zotero 笔记：{outcome.noteKey}</p>}
            {outcome.verified === false && outcome.status === "written" &&
              <p>已收到新笔记标识，重新读取尚未确认；可核对保存结果。</p>}
            {(outcome.warnings || []).map((warning: string) => <p key={warning}>{warning}</p>)}
            {outcome.localKept && <p className="muted">本地问答保持完整。</p>}
          </div>}
          {!outcome && preview.existing?.verifiedNoteKey && <div className="agent-zotero-callout" data-tone="ok" role="status">
            <strong>已核对本轮 Zotero 子笔记</strong>
            <p>Zotero 笔记：{preview.existing.verifiedNoteKey}</p>
          </div>}
          {(preview.blockedReasons || []).map((reason: string) =>
            <p className="agent-zotero-callout" data-tone="warn" role="status" key={reason}>{reason}</p>)}
          <section className="agent-zotero-target">
            <h4>目标文献</h4>
            <label className="ui-field">
              <span>搜索或选择主条目</span>
              <input aria-label="搜索保存目标文献" value={query} placeholder="文献标题或 Zotero 条目 key"
                disabled={state.busy} onChange={(event) => setQuery(event.target.value)} />
            </label>
            <select aria-label="Zotero 保存目标文献" value={state.targetPaperId}
              disabled={state.busy || state.loading}
              onChange={(event) => controller.chooseTarget(event.target.value)}>
              <option value="">请选择目标文献</option>
              {candidates.map((paper) => <option key={paper.paperId} value={paper.paperId}>
                {paper.title || "无标题"} · {paper.parentKey}
              </option>)}
            </select>
            {target && <p className="muted">
              Zotero 条目 {target.parentKey} · {target.confirmedInZotero ? "已在 Zotero 中核对" : "尚未在 Zotero 中核对"}
            </p>}
          </section>
          {preview.note && <section>
            <h4>本轮问题、回答和证据</h4>
            <div className="agent-zotero-note" tabIndex={0} aria-label="本轮 Zotero 子笔记内容">
              <PreviewMarkdown markdown={noteView.before} host={host} />
              {noteView.audit && <details className="agent-zotero-details">
                <summary>生成配置与状态</summary>
                <PreviewMarkdown markdown={noteView.audit} host={host} />
              </details>}
              {noteView.after && <PreviewMarkdown markdown={noteView.after} host={host} />}
            </div>
            {documentRecord && <details className="agent-zotero-details">
              <summary>生成时间与原始记录</summary>
              <PreviewMarkdown markdown={documentRecord} host={host} />
            </details>}
          </section>}
          <details className="agent-zotero-details">
            <summary>保存与授权详情</summary>
            <p className="muted">Zotero {preview.capability?.version || "版本未知"} · 新笔记标签 {preview.note?.tag || "RWB-Agent-QA"}</p>
            <p className="muted">
              {preview.authorizationStored
                ? "本机已保留 Zotero 允许的写入授权。"
                : "确认后，Zotero 会显示授权窗口，请用鼠标选择是否允许。"}
            </p>
            {(preview.risks || []).map((risk: Row) => <p className="muted" key={risk.code}>{risk.message}</p>)}
          </details>
          {state.busy && <p className="agent-zotero-callout" data-tone="warn" role="status">
            正在等待 Zotero 完成保存或核对；如有授权窗口，请切换到 Zotero 用鼠标选择。
          </p>}
          {!needsVerification && <label className="agent-zotero-confirm">
            <input type="checkbox" checked={state.confirmed}
              disabled={!preview.canWrite || state.busy || state.loading}
              onChange={(event) => controller.confirm(event.target.checked)} />
            我已核对目标文献和内容，确认新建这条子笔记
          </label>}
          <div className="toolbar agent-zotero-actions">
            {!needsVerification && <Button variant="primary" disabled={!agentZoteroWriteAllowed(state)}
              onClick={() => void controller.write()}>确认并保存</Button>}
            {(needsVerification || outcome?.status === "written" && outcome.verified === false) &&
              <Button variant="primary" disabled={state.busy || state.loading}
                onClick={() => void controller.reconcile()}>核对保存结果</Button>}
            <Button disabled={state.busy || state.loading} onClick={() => void controller.load(true)}>重新预览</Button>
            {!preview.enabled && <Button disabled={state.busy} onClick={() => {
              onClose(); host.openSettings("summaryTemplates");
            }}>打开保存设置</Button>}
            <Button variant="ghost" disabled={state.busy} onClick={onClose}>关闭</Button>
          </div>
        </>}
        {!preview && state.error && <div className="toolbar">
          <Button onClick={() => void controller.load()}>重新预览</Button>
          <Button variant="ghost" onClick={onClose}>关闭</Button>
        </div>}
      </div>
    </Dialog>
  );
}
