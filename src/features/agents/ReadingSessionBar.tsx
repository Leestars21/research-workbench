import { Fragment, useEffect, useRef } from "react";
import type { Row } from "../../shared/api";
import type { ReadingSaveState } from "../../app/reading-store";
import { readingAnswerExcerpt, readingHistoryMetadata, readingTurns } from "./reading-navigation";
import "./reading.css";

export default function ReadingSessionBar({ state, history, messages = [], busy, onOpen, onNew, onNote, onNoteReader, onDelete, onSync, onSave, onConflict, onJump, onContinuation, showLatest = false, onLatest, compact = false }: {
  compact?: boolean;
  state: ReadingSaveState;
  history: Row[];
  messages?: Row[];
  busy: boolean;
  onOpen(id: string): void;
  onNew(): void;
  onNote(): void;
  onNoteReader?(): void;
  onDelete?(sessionId: string): void;
  onSync?(): void;
  onSave(): void;
  onConflict(): void;
  onJump?(index: number): void;
  onContinuation?(): void;
  showLatest?: boolean;
  onLatest?(): void;
}) {
  const bar = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const closeOutside = (event: PointerEvent) => {
      if (event.target instanceof Node && !bar.current?.contains(event.target))
        bar.current?.querySelectorAll<HTMLDetailsElement>("details[open]").forEach(details => { details.open = false; });
    };
    document.addEventListener("pointerdown", closeOutside);
    return () => document.removeEventListener("pointerdown", closeOutside);
  }, []);
  useEffect(() => {
    bar.current?.querySelectorAll<HTMLDetailsElement>("details[open]").forEach(details => { details.open = false; });
  }, [state.session?.id]);
  const status = state.draftConflict ? "草稿冲突待处理 · 副本已保存" : state.error ? "保存失败，内容仍在当前窗口" : !state.session?.id ? "尚未开始会话" : state.saving ? "正在保存新修改" : state.saved ? "会话与输入已保存" : "新修改待保存";
  const statusLabel = state.draftConflict ? "会话草稿冲突" : state.error ? "会话保存失败" : !state.session?.id ? "尚未开始" : state.saving ? "正在保存会话" : state.saved ? "会话已保存" : "会话待保存";
  const turns = readingTurns(messages);
  const projectionIssue = state.projection?.status === "failed" || state.projection?.status === "conflict";
  return <div className={compact ? "reading-session-bar reading-session-compact" : "reading-session-bar"} aria-label="阅读会话" ref={bar} onKeyDown={event => {
    if (event.key !== "Escape") return;
    const details = (event.target as HTMLElement).closest<HTMLDetailsElement>("details[open]");
    if (!details) return;
    event.preventDefault();
    details.open = false;
    details.querySelector<HTMLElement>("summary")?.focus();
  }} onToggle={event => {
    const opened = event.target;
    if (!(opened instanceof HTMLDetailsElement) || !opened.open) return;
    bar.current?.querySelectorAll<HTMLDetailsElement>("details[open]").forEach(details => { if (details !== opened) details.open = false; });
  }}>
    <div className="reading-session-heading">
      <strong title={state.session?.title}>{state.session?.title || "连续阅读会话"}</strong>
      <span role="status" aria-label={status} title={status} data-state={state.error ? "failed" : state.saving ? "saving" : !state.session?.id ? "idle" : state.saved ? "saved" : "pending"}>{statusLabel}</span>
    </div>
    <div className="reading-session-actions">
      {!compact && <button disabled={!state.session?.noteId} onClick={onNote}>会话笔记</button>}
      {Boolean(turns.length) && onJump && <details className="reading-turn-navigation">
        <summary aria-label={`定位问题 (${turns.length})`} title={`定位问题 (${turns.length})`}>问题<span className="reading-navigation-count"> ({turns.length})</span></summary>
        <div className="reading-turn-list" aria-label="当前会话的问题">
          {turns.map(({ question, index, answer, hasRecordedAnswers }) => <button key={question.id || index} title={question.text} onClick={event => {
            const details = event.currentTarget.closest("details");
            if (details) details.open = false;
            onJump(index);
          }}>
            <span className="reading-turn-question">{question.text || "未记录问题"}</span>
            <span className="reading-turn-answer" data-status={answer?.status} title={answer?.status === "completed" ? answer.text : undefined}>
              {answer?.status === "completed" ? readingAnswerExcerpt(answer.text) || "已完成 · 未记录正文" : answer || hasRecordedAnswers ? answerStatus(answer?.status) : "尚无回答"}
            </span>
          </button>)}
        </div>
      </details>}
      <details className="reading-history">
        <summary aria-label={`会话历史 (${history.length})`} title={`会话历史 (${history.length})`}>历史<span className="reading-navigation-count"> ({history.length})</span></summary>
        <div className="reading-history-list">
          {history.length ? history.map(session => {
            const metadata = readingHistoryMetadata(session);
            const open = <button disabled={busy} onClick={event => {
            const details = event.currentTarget.closest("details"); if (details) details.open = false;
            onOpen(session.id);
          }}>
            <strong>{session.title || "阅读会话"}</strong>
            <span className="reading-history-paper" title={metadata.paper}>{metadata.paper}</span>
            <small className="reading-history-position">{metadata.turns} · {metadata.page}</small>
            <small>{session.updatedAt ? new Date(session.updatedAt).toLocaleString("zh-CN", { timeZone: "Asia/Shanghai", hour12: false }) : ""}</small>
          </button>;
            return onDelete ? <div className="reading-history-entry" key={session.id}>{open}<button className="reading-history-delete" disabled={busy || (session.id === state.session?.id && (state.saving || !state.saved || Boolean(state.draftConflict)))} aria-label={`将会话“${session.title || "阅读会话"}”移入回收站`} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onDelete(session.id); }}>删除</button></div> : <Fragment key={session.id}>{open}</Fragment>;
          }) : <p>已保存的会话会显示在这里。</p>}
        </div>
      </details>
      <details className="reading-session-more">
        <summary>{compact ? "会话" : "更多"}</summary>
        <div className="reading-session-options">
          {compact && <button disabled={!state.session?.noteId} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onNote(); }}>会话笔记</button>}
          {onNoteReader && <button disabled={!state.session?.noteId} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onNoteReader(); }}>独立阅读笔记</button>}
          <button disabled={busy} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onNew(); }}>新会话</button>
          {onContinuation && <button disabled={busy || !state.session?.id} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onContinuation(); }}>长对话续接</button>}
          {onSync && <button disabled={busy || !state.session?.noteId} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onSync(); }}>Zotero 协同</button>}
          {onDelete && <button disabled={busy || !state.session?.id || state.saving || !state.saved || Boolean(state.draftConflict)} onClick={event => { const details = event.currentTarget.closest("details"); if (details) details.open = false; onDelete(state.session!.id); }}>将本地会话移入回收站</button>}
        </div>
      </details>
      {(state.error || state.draftConflict) && <button onClick={onSave}>{state.draftConflict ? "查看草稿冲突" : "重试保存"}</button>}
      {showLatest && onLatest && <button className="jump-latest" aria-label="回到最新回答" title="定位到最新回答的开头" onClick={() => {
        bar.current?.querySelectorAll<HTMLDetailsElement>("details[open]").forEach(details => { details.open = false; });
        onLatest();
      }}>↓ 最新</button>}
      {Boolean(state.draftBackups?.length) && <button onClick={onSave}>恢复输入副本 ({state.draftBackups!.length})</button>}
      {projectionIssue && <button onClick={onConflict}>{state.projection?.status === "conflict" ? "文件修改待处理" : "文件副本待修复"}</button>}
    </div>
  </div>;
}

export function GenerationRecord({ audit }: { audit?: Row }) {
  if (!audit) return null;
  const fields = [["model", "模型"], ["reasoningEffort", "思考程度"], ["timeoutSeconds", "等待秒数"], ["temperature", "温度"], ["maxTokens", "输出上限"]];
  return <details className="generation-record">
    <summary>生成配置 · {audit.sent?.model || "服务默认模型"}</summary>
    <table><thead><tr><th>项目</th><th>请求</th><th>已发送</th><th>服务端确认</th></tr></thead><tbody>
      {fields.filter(([key]) => key === "model" || audit.requested?.[key] !== undefined || audit.sent?.[key] !== undefined).map(([key, label]) => <tr key={key}>
        <th>{label}</th><td>{audit.requested?.[key] ?? "服务默认"}</td><td>{audit.sent?.[key] ?? "未指定"}</td><td>{audit.confirmed?.[key] ?? "未报告"}</td>
      </tr>)}
    </tbody></table>
  </details>;
}

export function answerStatus(status: string | undefined) {
  return ({ generating: "回答中", completed: "已完成", failed: "部分回答 · 失败", cancelled: "部分回答 · 已取消", interrupted: "部分回答 · 已中断", superseded: "已被新尝试替代", draft: "尚未发送" } as Record<string, string>)[status || ""] || "完成状态待核验";
}
