import { useEffect, useRef, useState } from "react";
import type { Row } from "../../shared/api";
import { Button } from "../../shared/ui";
import HelpTip from "../../shared/ui/HelpTip";
import { Markdown } from "./Markdown";
import { ManagedAttemptHistory } from "./ManagedAttemptHistory";
import { ReadingSummaryAssistant } from "./ReadingSummaryAssistant";
import {
  createManagedSessionHumanAppender,
  type SessionHumanAppend,
} from "./session-human-content";
import {
  createManagedNoteController,
  managedBlockPresentation,
  managedBlockQuestion,
  managedConflicts,
  type ManagedNoteState,
} from "./managed-session-note";
import "./notes.css";
import "./managed-session-note.css";

export type ManagedSessionNoteProps = {
  sessionId: string;
  workspaceId: string;
  call(op: string, args?: Row): Promise<any>;
  onLink(href: string): void;
  onDirty(dirty: boolean): void;
  onSaved(result: Row, stillDirty: boolean): void;
  registerFlush(fn: (() => Promise<boolean>) | undefined): void;
  registerDraftPreserver?: (fn: (() => boolean) | undefined) => void;
  onError(message: string): void;
  onRegisterHumanAppend?: (append: SessionHumanAppend) => () => void;
  onOpenResearchNote?: () => void;
  onDelete?: () => void | Promise<unknown>;
  deleteDisabled?: boolean;
};

function Versions({
  base,
  local,
  incoming,
}: {
  base: string;
  local: string;
  incoming: string;
}) {
  return (
    <div className="managed-note-versions">
      {[
        ["共同基线", base],
        ["本地内容", local],
        ["新版本", incoming],
      ].map(([label, value]) => (
        <label key={label}>
          <span>{label}</span>
          <textarea aria-label={label} value={value || ""} readOnly rows={5} />
        </label>
      ))}
    </div>
  );
}

export function BlockPreview({
  block,
  attempts,
  latest,
  onLink,
}: {
  block: Row;
  attempts?: unknown;
  latest: boolean;
  onLink(href: string): void;
}) {
  const [open, setOpen] = useState(latest);
  const presentation = managedBlockPresentation(block);
  const question = managedBlockQuestion(block);
  const shortQuestion = Array.from(question).slice(0, 48).join("");
  const status =
    (
      {
        completed: "已完成",
        generating: "生成中",
        cancelled: "已取消",
        interrupted: "已中断",
        failed: "生成失败",
        superseded: "已替代",
      } as Record<string, string>
    )[block.status] || "状态未确认";
  return (
    <section className="managed-note-block">
      <button
        type="button"
        className="managed-note-block-toggle"
        onClick={() => setOpen(!open)}
        aria-expanded={open}
      >
        <span className="managed-note-block-heading">
          <span>问答 · {status}</span>
          {!open && question && <span className="managed-note-block-question" title={question}>{shortQuestion}{Array.from(question).length > 48 ? "…" : ""}</span>}
        </span>
        <span>{open ? "收起" : "展开"}</span>
      </button>
      {open && (
        <article className="note-markdown">
          <Markdown text={presentation.before} onLink={onLink} />
          {presentation.audit && <details className="managed-note-audit">
            <summary>生成配置与状态</summary>
            <Markdown text={presentation.audit} onLink={onLink} />
          </details>}
          {presentation.after && <Markdown text={presentation.after} onLink={onLink} />}
          <ManagedAttemptHistory block={block} attempts={attempts} onLink={onLink} />
        </article>
      )}
    </section>
  );
}

export default function ManagedSessionNote(props: ManagedSessionNoteProps) {
  const callbacks = useRef(props);
  callbacks.current = props;
  const controller = useRef<
    ReturnType<typeof createManagedNoteController> | undefined
  >(undefined);
  const [state, setState] = useState<ManagedNoteState>();
  const [appending, setAppending] = useState(false);
  const humanAppend = useRef<SessionHumanAppend | undefined>(undefined);
  const aiContent = useRef<HTMLElement>(null);
  const humanContent = useRef<HTMLElement>(null);
  const header = useRef<HTMLElement>(null);
  useEffect(() => {
    const element = header.current;
    if (!element) return;
    const update = () => element.parentElement?.style.setProperty("--managed-note-header-height", `${Math.ceil(element.getBoundingClientRect().height) + 16}px`);
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, [props.sessionId, props.workspaceId]);
  useEffect(() => {
    let active = true;
    let saveTimer: ReturnType<typeof setTimeout> | undefined;
    setState(undefined);
    setAppending(false);
    let pendingAppends = 0;
    if (!props.workspaceId || !props.sessionId) return;
    const current = createManagedNoteController(
      { workspaceId: props.workspaceId, sessionId: props.sessionId },
      {
        call: (op, args) => callbacks.current.call(op, args),
        storage: {
          getItem: (key) => localStorage.getItem(key),
          setItem: (key, value) => localStorage.setItem(key, value),
          removeItem: (key) => localStorage.removeItem(key),
        },
        onChange: (value) => {
          if (!active) return;
          setState(value);
          const humanDirty = value.loaded && value.draft !== value.baseline;
          if (
            (!humanDirty || value.humanConflict || value.error) &&
            saveTimer
          ) {
            clearTimeout(saveTimer);
            saveTimer = undefined;
          }
          if (
            humanDirty &&
            !value.humanConflict &&
            !value.error &&
            !value.saving &&
            !value.resolvingHuman &&
            !saveTimer
          )
            saveTimer = setTimeout(() => {
              saveTimer = undefined;
              void current.save();
            }, 900);
        },
        onDirty: (dirty) => {
          if (active) callbacks.current.onDirty(dirty || pendingAppends > 0);
        },
        onSaved: (result, dirty) => {
          if (active) callbacks.current.onSaved(result, dirty || pendingAppends > 0);
        },
        onError: (message) => {
          if (active) callbacks.current.onError(message);
        },
      },
    );
    controller.current = current;
    const append = createManagedSessionHumanAppender(current, {
      isActive: () => active,
    });
    const registeredAppend: SessionHumanAppend = async (text) => {
      if (!active) throw new Error("会话已切换，未继续追加人工补充。");
      pendingAppends++;
      setAppending(true);
      callbacks.current.onDirty(true);
      try {
        return await append(text);
      } finally {
        pendingAppends--;
        if (active) {
          setAppending(pendingAppends > 0);
          callbacks.current.onDirty(current.snapshot().dirty || pendingAppends > 0);
        }
      }
    };
    humanAppend.current = registeredAppend;
    callbacks.current.registerFlush(() => append.flush());
    callbacks.current.registerDraftPreserver?.(() => current.preserveDraft());
    void current.refresh();
    const poll = setInterval(() => {
      if (
        !document.hidden &&
        !current.snapshot().saving &&
        !current.snapshot().resolvingHuman
      )
        void current.refresh();
    }, 2500);
    return () => {
      active = false;
      clearInterval(poll);
      if (saveTimer) clearTimeout(saveTimer);
      current.dispose();
      if (controller.current === current) controller.current = undefined;
      if (humanAppend.current === registeredAppend) humanAppend.current = undefined;
      callbacks.current.registerFlush(undefined);
      callbacks.current.registerDraftPreserver?.(undefined);
    };
  }, [props.sessionId, props.workspaceId]);

  useEffect(() => {
    const append = humanAppend.current;
    if (!append || !props.onRegisterHumanAppend) return;
    return props.onRegisterHumanAppend(append);
  }, [props.sessionId, props.workspaceId, props.onRegisterHumanAppend]);

  const conflicts = managedConflicts(state?.note);
  const conflictKeys = new Set(conflicts.map((item) => item.key));
  if (state?.humanConflict) conflictKeys.add("human");
  const orphanDrafts = Object.entries(state?.mergeDrafts || {}).filter(
    ([key]) => !conflictKeys.has(key),
  );
  const blocks: Row[] = state?.note?.blocks || state?.note?.managedBlocks || [];
  const busy = Boolean(state?.saving || state?.resolvingHuman || appending);
  const status = !state?.loaded
    ? "正在读取会话笔记…"
    : state.humanConflict
      ? "人工补充冲突待处理"
      : state.saving || appending
        ? "正在保存人工补充…"
        : state.dirty
          ? "人工草稿待保存"
          : "人工补充已保存到本地";

  return (
    <div className="managed-session-note" data-session-id={props.sessionId}>
      <header className="managed-note-head" ref={header}>
        <div>
          <h2 title={state?.note?.title || "会话笔记"}>{state?.note?.title || "会话笔记"}</h2>
        </div>
        <div className="managed-note-actions">
          {props.onOpenResearchNote && <Button small onClick={props.onOpenResearchNote} disabled={busy}>查看研究笔记</Button>}
          <Button small disabled={!state?.loaded} onClick={() => humanContent.current?.scrollIntoView({ block: "start", behavior: "auto" })}>人工补充</Button>
          <Button small disabled={!blocks.length} onClick={() => aiContent.current?.querySelector(".managed-note-block:last-child")?.scrollIntoView({ block: "start", behavior: "auto" })}>最新回答</Button>
          <Button
            small
            onClick={() => void controller.current?.refresh()}
            disabled={busy}
          >
            刷新
          </Button>
          {props.onDelete && (
            <Button
              small
              disabled={props.deleteDisabled || !state?.loaded || busy || Boolean(state.humanConflict) || conflicts.length > 0 || orphanDrafts.length > 0}
              onClick={() => void props.onDelete?.()}
              title="将这条工作站笔记移入本地回收站，可恢复"
            >
              移入回收站
            </Button>
          )}
        </div>
      </header>
      {state?.error && (
        <p className="managed-note-error" role="alert">
          {state.error}
        </p>
      )}
      {state?.backupError && (
        <p className="managed-note-error">{state.backupError}</p>
      )}
      {state?.recovery && <p className="muted">{state.recovery}</p>}
      {state?.loaded && (
        <>
          <section className="managed-note-human" ref={humanContent}>
            <div className="managed-note-human-heading">
              <h3>人工补充</h3>
              <HelpTip label="会话笔记说明">
                人工补充记录你的理解、疑问和研究想法，编辑后自动保存到本地。AI 问答自动归档在下方，只读；研究笔记可单独整理这篇论文。
              </HelpTip>
              <span role="status" aria-live="polite">{status}</span>
              <Button small variant="primary" onClick={() => void controller.current?.save()} disabled={!state.loaded || busy || Boolean(state.humanConflict) || state.draft === state.baseline}>保存人工补充</Button>
            </div>
            <ReadingSummaryAssistant
              value={state.draft}
              disabled={busy || Boolean(state.humanConflict)}
              onChange={(value) => controller.current?.edit(value)}
            />
            <textarea
              aria-label="会话笔记人工补充"
              value={state.draft}
              disabled={state.resolvingHuman || appending}
              rows={4}
              onChange={(event) => controller.current?.edit(event.target.value)}
              onKeyDown={(event) => {
                if (
                  (event.ctrlKey || event.metaKey) &&
                  event.key.toLowerCase() === "s"
                ) {
                  event.preventDefault();
                  void controller.current?.flush();
                }
              }}
            />
          </section>
          {state.humanConflict && (
            <section className="managed-note-conflict">
              <h3>人工补充与另一窗口有不同版本</h3>
              <Versions
                base={state.humanConflict.base}
                local={state.draft}
                incoming={state.humanConflict.remote}
              />
              <label className="managed-note-merge">
                <span>人工合并</span>
                <textarea
                  aria-label="人工补充冲突合并"
                  rows={5}
                  disabled={busy}
                  value={state.mergeDrafts.human ?? state.draft}
                  onChange={(event) =>
                    controller.current?.setMerge("human", event.target.value)
                  }
                />
              </label>
              <div className="managed-note-actions">
                <Button
                  small
                  disabled={busy}
                  onClick={() => void controller.current?.resolveHuman("local")}
                >
                  保留我的补充
                </Button>
                <Button
                  small
                  disabled={busy}
                  onClick={() =>
                    void controller.current?.resolveHuman("remote")
                  }
                >
                  采用数据库补充
                </Button>
                <Button
                  small
                  variant="primary"
                  disabled={busy}
                  onClick={() =>
                    void controller.current?.resolveHuman(
                      "merge",
                      state.mergeDrafts.human ?? state.draft,
                    )
                  }
                >
                  合并后保存
                </Button>
              </div>
              <p className="muted">选择后会保留冲突双方的本机副本。</p>
            </section>
          )}
          {conflicts.map(({ key, title, conflict }) => (
            <section className="managed-note-conflict" key={key}>
              <h3>{title}更新冲突</h3>
              <Versions
                base={conflict.base}
                local={conflict.local}
                incoming={conflict.incoming}
              />
              <label className="managed-note-merge">
                <span>人工合并</span>
                <textarea
                  aria-label={`${title}冲突合并`}
                  rows={5}
                  disabled={busy}
                  value={state.mergeDrafts[key] ?? conflict.local ?? ""}
                  onChange={(event) =>
                    controller.current?.setMerge(key, event.target.value)
                  }
                />
              </label>
              <div className="managed-note-actions">
                <Button
                  small
                  disabled={busy}
                  onClick={() =>
                    void controller.current?.resolveManaged(
                      key,
                      conflict,
                      "local",
                    )
                  }
                >
                  保留本地内容
                </Button>
                <Button
                  small
                  disabled={busy}
                  onClick={() =>
                    void controller.current?.resolveManaged(
                      key,
                      conflict,
                      "incoming",
                    )
                  }
                >
                  采用新生成内容
                </Button>
                <Button
                  small
                  variant="primary"
                  disabled={busy}
                  onClick={() =>
                    void controller.current?.resolveManaged(
                      key,
                      conflict,
                      "merge",
                      state.mergeDrafts[key] ?? conflict.local ?? "",
                    )
                  }
                >
                  合并后保存
                </Button>
              </div>
            </section>
          ))}
          {orphanDrafts.map(([key, content]) => (
            <section className="managed-note-conflict" key={key}>
              <h3>尚未提交的合并草稿</h3>
              <p className="muted">对应冲突已处理，草稿仍保留。</p>
              <textarea
                aria-label="尚未提交的合并草稿"
                rows={5}
                value={content}
                onChange={(event) =>
                  controller.current?.setMerge(key, event.target.value)
                }
              />
              <div className="managed-note-actions">
                <Button
                  small
                  onClick={() => controller.current?.keepMergeAsHuman(key)}
                >
                  将草稿加入人工补充
                </Button>
                <Button
                  small
                  onClick={() => controller.current?.closeMerge(key)}
                >
                  收起并保留副本
                </Button>
              </div>
            </section>
          ))}
          <section className="managed-note-ai" ref={aiContent}>
            <h3>AI 管理正文 · {blocks.length} 条问答 · 只读</h3>
            {!blocks.length ? (
              <p className="muted">完成问答后，正文与证据会持续保存到这里。</p>
            ) : (
              blocks.map((block, index) => (
                <BlockPreview
                  key={block.id}
                  block={block}
                  attempts={state.note?.attempts}
                  latest={index === blocks.length - 1}
                  onLink={props.onLink}
                />
              ))
            )}
          </section>
          {state.history.length > 0 && (
            <details className="managed-note-history">
              <summary>已处理冲突与草稿副本 ({state.history.length})</summary>
              {state.history.map((record, index) => (
                <section key={index}>
                  {record.kind === "merge-draft" ? (
                    <textarea
                      readOnly
                      rows={5}
                      aria-label="保留的合并草稿副本"
                      value={record.content || ""}
                    />
                  ) : (
                    <Versions
                      base={record.base || ""}
                      local={record.local || ""}
                      incoming={record.remote || record.incoming || ""}
                    />
                  )}
                </section>
              ))}
            </details>
          )}
          {state.note?.projectionStatus &&
            state.note.projectionStatus !== "saved" && (
              <p className="muted">
                人工内容以本地数据库为准。Markdown 文件状态：
                {(
                  {
                    pending: "待更新",
                    failed: "待重试",
                    conflict: "存在独立文件修改",
                  } as Record<string, string>
                )[state.note.projectionStatus] || state.note.projectionStatus}
              </p>
            )}
        </>
      )}
    </div>
  );
}
