import { useEffect, useRef, useState } from "react";
import { call as sharedCall, getWorkspaceIdentity } from "../../shared/api";
import { Button } from "../../shared/ui";
import { Markdown } from "./Markdown";
import {
  createNoteSyncController,
  noteSyncCanResolve,
  noteSyncConflictMessage,
  noteSyncHtmlText,
  noteSyncStatusLabel,
  type NoteSyncCall,
  type NoteSyncPanelState,
} from "./note-sync-state";
import "./notes.css";
import "./note-sync-panel.css";

export type NoteSyncPanelProps = {
  sessionId: string;
  workspaceId?: string;
  call?: NoteSyncCall;
  paperTitle?: string;
  onLink?(href: string): void;
  onChanged?(): void;
  onClose?(): void;
  onDirty?(dirty: boolean): void;
  registerFlush?(fn: (() => Promise<boolean>) | undefined): void;
};

function RemoteComparison({ remote }: { remote: Record<string, any> | null }) {
  if (!remote || remote.notFound)
    return <p className="muted">尚未读到这个远端版本。</p>;
  if (typeof remote.markdown === "string") {
    return (
      <textarea
        readOnly
        value={remote.markdown}
        aria-label="Zotero 当前内容"
        rows={7}
      />
    );
  }
  return (
    <>
      <p className="muted">文字对照；完整格式、图片和公式保留在原 HTML 中。</p>
      <textarea
        readOnly
        value={noteSyncHtmlText(remote.html || "")}
        aria-label="Zotero 富文本的文字对照"
        rows={7}
      />
      {typeof remote.html === "string" && (
        <Button small variant="ghost" onClick={() => void navigator.clipboard.writeText(remote.html)}>复制原格式供排查</Button>
      )}
    </>
  );
}

export default function NoteSyncPanel(props: NoteSyncPanelProps) {
  const callbacks = useRef(props);
  callbacks.current = props;
  const controller = useRef<
    ReturnType<typeof createNoteSyncController> | undefined
  >(undefined);
  const workspaceId = props.workspaceId ?? getWorkspaceIdentity() ?? "";
  const [state, setState] = useState<NoteSyncPanelState>();
  const [closing, setClosing] = useState(false);
  useEffect(() => {
    let active = true;
    const scope = { workspaceId, sessionId: props.sessionId };
    setState(undefined);
    setClosing(false);
    const current = createNoteSyncController(scope, {
      call: (op, args) => (callbacks.current.call || sharedCall)(op, args),
      storage: {
        get length() {
          return localStorage.length;
        },
        key: (index) => localStorage.key(index),
        getItem: (key) => localStorage.getItem(key),
        setItem: (key, value) => localStorage.setItem(key, value),
        removeItem: (key) => localStorage.removeItem(key),
      },
      isActive: () =>
        active &&
        callbacks.current.sessionId === scope.sessionId &&
        (callbacks.current.workspaceId ?? getWorkspaceIdentity() ?? "") ===
          workspaceId,
      paperTitle: props.paperTitle,
      onState: (value) => {
        if (!active) return;
        setState(value);
        callbacks.current.onDirty?.(
          !!value.pending || !!Object.keys(value.drafts).length,
        );
      },
      onChanged: () => callbacks.current.onChanged?.(),
    });
    controller.current = current;
    callbacks.current.registerFlush?.(() => current.flush());
    void current.refresh();
    return () => {
      active = false;
      current.dispose();
      if (controller.current === current) controller.current = undefined;
      callbacks.current.registerFlush?.(undefined);
      callbacks.current.onDirty?.(false);
    };
  }, [props.sessionId, workspaceId]);

  const close = async () => {
    if (closing) return;
    const current = controller.current;
    setClosing(true);
    const saved = await current?.flush();
    if (controller.current !== current) return;
    setClosing(false);
    if (saved) callbacks.current.onClose?.();
  };
  const busy = !!state?.busy || closing;
  const view = state?.view;
  const binding = view?.binding;
  const preview = state?.preview;
  const conflict = binding?.conflict;
  const currentDraft = conflict ? state?.drafts[conflict.id] : undefined;
  const canPrepare = noteSyncCanResolve(view || null);
  const canResolve = canPrepare && !state?.pending;
  const localContent =
    view?.local?.markdown ?? state?.reading?.note?.content ?? "";
  const plan = binding || preview;
  const drafts = state
    ? [
        ...state.recoveredDrafts,
        ...Object.entries(state.drafts).map(([conflictId, draft]) => ({
          ...draft,
          conflictId,
        })),
      ].filter(
        (draft, index, all) =>
          (draft.conflictId !== conflict?.id ||
            draft.content !== currentDraft?.content) &&
          all.findIndex(
            (other) =>
              other.conflictId === draft.conflictId &&
              other.content === draft.content,
          ) === index,
      )
    : [];

  return (
    <section
      className="note-sync-panel"
      aria-label="Zotero 笔记协同"
      aria-busy={busy}
    >
      <header className="note-sync-head">
        <div>
          <h2>Zotero 笔记协同</h2>
          <p>{state?.reading?.session?.title || "当前阅读会话"}</p>
        </div>
        {props.onClose && (
          <Button small onClick={() => void close()} disabled={closing}>
            {closing ? "等待保存…" : "关闭"}
          </Button>
        )}
      </header>
      <div className="note-sync-status" role="status" aria-live="polite">
        <span className={state?.loaded ? "note-sync-saved" : "muted"}>
          {state?.loaded ? "本地笔记已保存" : "正在读取本地笔记"}
        </span>
        <span className="note-sync-disabled">Zotero 持续写入未启用</span>
        <span>{state?.busy || noteSyncStatusLabel(view || null)}</span>
      </div>
      <p className="note-sync-intro">
        当前 Zotero
        接口还不能可靠保护并发编辑，暂时只保存本地同步计划和待同步内容。阅读与本地笔记保存继续正常运行。
      </p>
      {state?.error && (
        <p className="note-sync-error" role="alert">
          {state.error}
        </p>
      )}
      {state?.storageError && (
        <div className="note-sync-error" role="alert">
          <p>{state.storageError}</p>
          <p>SQLite 中已保存的笔记仍保留；当前合并输入尚未获得本机副本确认。</p>
          <Button
            small
            disabled={busy}
            onClick={() => void controller.current?.flush()}
          >
            重试保存草稿副本
          </Button>
        </div>
      )}
      {state?.warnings.map((warning) => (
        <p className="note-sync-notice" key={warning}>
          {warning}
        </p>
      ))}
      {state?.message && (
        <p className="note-sync-message" role="status">
          {state.message}
        </p>
      )}
      {binding?.systemPauseReason === "local-content-too-large" && (
        <p className="note-sync-notice">
          完整会话笔记已保存在本地，正文超过当前远端单次容量，计划保持暂停。
        </p>
      )}
      {binding?.invalidBinding && (
        <p className="note-sync-notice">
          同步计划记录尚不能核对，原绑定和操作记录已保留并暂停。本地笔记继续保存。
        </p>
      )}

      {state?.loaded && (
        <>
          <dl className="note-sync-plan">
            <dt>目标文献</dt>
            <dd>{state.paperTitle || "目标题录暂未读到，请刷新后核对"}</dd>
            <dt>笔记对象</dt>
            <dd>
              {binding?.invalidBinding
                ? "原绑定需要修复，当前保留本地笔记和计划证据"
                : binding?.baseline?.existence === "present"
                  ? "已绑定的管理笔记"
                  : "拟新建专用会话笔记，当前尚未创建远端对象"}
            </dd>
            <dt>管理内容</dt>
            <dd>
              本地会话笔记全文，包含问答、证据与人工补充；仅更新明确确认的远端范围。
            </dd>
            <dt>计划方向</dt>
            <dd>本地与 Zotero 管理范围双向核对，当前仅保存本地计划。</dd>
            <dt>触发与暂停</dt>
            <dd>笔记保存后整理待同步修订；暂停计划后，本地阅读和保存继续。</dd>
            <dt>人工保护</dt>
            <dd>
              保留独立人工前后缀；双方修改冲突或富文本无法完整保留时暂停。
            </dd>
          </dl>
          <details className="note-sync-content" open={!!preview && !binding}>
            <summary>{plan ? "管理内容预览" : "已保存的会话笔记"}</summary>
            <article className="note-markdown">
              <Markdown
                text={
                  preview && !binding ? preview.local.markdown : localContent
                }
                onLink={props.onLink}
              />
            </article>
          </details>

          {state.pending ? (
            <div className="note-sync-notice">
              <p>
                {state.storageError
                  ? "本地处理尚未提交，请先保存草稿副本；原输入保持在当前窗口。"
                  : "本地处理结果待确认。原请求和输入已保留，先读回本地记录或重试同一请求。"}
              </p>
              <div className="note-sync-actions">
                <Button
                  small
                  disabled={busy}
                  onClick={() => void controller.current?.refresh()}
                >
                  核对保存结果
                </Button>
                <Button
                  small
                  disabled={busy || !!binding?.invalidBinding}
                  onClick={() => void controller.current?.retryPending()}
                >
                  重试原本地请求
                </Button>
              </div>
            </div>
          ) : !binding ? (
            <div className="note-sync-actions">
              <Button
                disabled={busy}
                onClick={() => void controller.current?.preview()}
              >
                {preview ? "更新预览" : "预览同步计划"}
              </Button>
              {preview && (
                <Button
                  variant="primary"
                  disabled={busy || state.previewStale || !!state.storageError}
                  onClick={() => void controller.current?.savePlan()}
                >
                  保存同步计划
                </Button>
              )}
              {preview && (
                <p>
                  点击保存同步计划，确认此文献和上述管理范围；当前只保存到本地。
                </p>
              )}
            </div>
          ) : (
            <div className="note-sync-actions">
              <Button
                small
                disabled={busy}
                onClick={() => void controller.current?.refresh()}
              >
                刷新本地状态
              </Button>
              <Button
                small
                disabled={busy}
                onClick={() => void controller.current?.run()}
              >
                整理待同步内容
              </Button>
              <Button
                small
                disabled={busy || !!binding.invalidBinding}
                onClick={() => void controller.current?.reconcile()}
              >
                只读核对 Zotero
              </Button>
              {binding.userPaused ? (
                <Button
                  small
                  disabled={busy || !!binding.invalidBinding}
                  onClick={() => void controller.current?.resume()}
                >
                  恢复计划
                </Button>
              ) : (
                <Button
                  small
                  disabled={busy || !!binding.invalidBinding}
                  onClick={() => void controller.current?.pause()}
                >
                  暂停计划
                </Button>
              )}
              <p>待处理 {view?.pendingCount || 0} 项；当前持续写入未启用。</p>
            </div>
          )}

          {conflict && (
            <section className="note-sync-conflict">
              <h3>核对共同基线与双方内容</h3>
              <p>{noteSyncConflictMessage(conflict)}</p>
              <div className="note-sync-versions">
                <label>
                  <span>共同基线</span>
                  <textarea
                    readOnly
                    value={conflict.base?.markdown || ""}
                    aria-label="同步共同基线"
                    rows={7}
                  />
                </label>
                <label>
                  <span>本地当前内容</span>
                  <textarea
                    readOnly
                    value={conflict.local?.markdown || ""}
                    aria-label="同步本地当前内容"
                    rows={7}
                  />
                </label>
                <div>
                  <span>
                    Zotero 当前版本 {conflict.remote?.version ?? "未知"}
                  </span>
                  <RemoteComparison remote={conflict.remote} />
                </div>
              </div>
              {canPrepare ? (
                <>
                  <div className="note-sync-actions">
                    <Button
                      small
                      disabled={busy || !!state.pending}
                      aria-pressed={state.choice === "local"}
                      onClick={() => controller.current?.select("local")}
                    >
                      保留本地
                    </Button>
                    <Button
                      small
                      disabled={busy || !!state.pending}
                      aria-pressed={state.choice === "remote"}
                      onClick={() => controller.current?.select("remote")}
                    >
                      采用 Zotero 版本
                    </Button>
                    <Button
                      small
                      disabled={busy || !!state.pending}
                      aria-pressed={state.choice === "merge"}
                      onClick={() => controller.current?.select("merge")}
                    >
                      人工合并
                    </Button>
                  </div>
                  {state.choice && (
                    <div className="note-sync-choice">
                      <h4>
                        {state.choice === "merge"
                          ? "确认人工合并结果"
                          : state.choice === "local"
                            ? "确认保留本地全文"
                            : "确认采用 Zotero 全文"}
                      </h4>
                      {state.choice === "merge" ? (
                        <textarea
                          value={currentDraft?.content || ""}
                          aria-label="同步人工合并输入"
                          rows={9}
                          onChange={(event) =>
                            controller.current?.editMerge(event.target.value)
                          }
                        />
                      ) : (
                        <article className="note-markdown">
                          <Markdown
                            text={
                              state.choice === "local"
                                ? conflict.local.markdown
                                : conflict.remote.markdown
                            }
                            onLink={props.onLink}
                          />
                        </article>
                      )}
                      <p>
                        保存后保留共同基线和双方原文。结果先存到本地，当前不发送到
                        Zotero。
                      </p>
                      {state.pending?.kind === "resolve" &&
                        state.choice === "merge" && (
                          <p>正在保存选中的一版；继续输入会保留为新草稿。</p>
                        )}
                      <Button
                        variant="primary"
                        disabled={
                          busy || !!state.pending || !!state.storageError
                        }
                        onClick={() => void controller.current?.resolve()}
                      >
                        保存明确处理结果
                      </Button>
                    </div>
                  )}
                </>
              ) : (
                <p className="note-sync-notice">
                  当前范围、富文本或未知结果尚不能可靠处理，请先核对原目标；本地与原
                  HTML 均保留。
                </p>
              )}
            </section>
          )}
          {!conflict && binding?.lastObservedRemote && (
            <details className="note-sync-content">
              <summary>最近读回的 Zotero 内容</summary>
              <RemoteComparison remote={binding.lastObservedRemote} />
            </details>
          )}
          {drafts.length > 0 && (
            <details className="note-sync-content">
              <summary>保留的其他合并草稿（{drafts.length}）</summary>
              {drafts.map((draft, index) => (
                <div
                  className="note-sync-recovered"
                  key={`${draft.conflictId}:${index}`}
                >
                  <label>
                    <span>保留草稿 {index + 1}</span>
                    <textarea
                      readOnly
                      value={draft.content}
                      aria-label={`保留的同步合并草稿 ${index + 1}`}
                      rows={5}
                    />
                  </label>
                  {canResolve && (
                    <Button
                      small
                      disabled={busy}
                      onClick={() => {
                        controller.current?.select("merge");
                        controller.current?.editMerge(draft.content);
                      }}
                    >
                      带入当前人工合并
                    </Button>
                  )}
                </div>
              ))}
            </details>
          )}
        </>
      )}
      {!state?.loaded && state?.error && (
        <Button
          disabled={busy}
          onClick={() => void controller.current?.refresh()}
        >
          重新读取本地计划
        </Button>
      )}
    </section>
  );
}
