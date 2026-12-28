import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { errorText, type Row } from "../../shared/api";
import { applyAppearance, observeSystemAppearance, parseAppearanceConfig } from "../../shared/appearance";
import { applyTypography } from "../../shared/typography";
import { Button, Dialog } from "../../shared/ui";
import NoteEditor from "./NoteEditor";
import ManagedSessionNote from "./ManagedSessionNote";
import NoteDocument from "./NoteDocument";
import {
  closeNoteReaderWindow,
  createNoteReadGuard,
  loadNoteDocument,
  parseNoteReaderUrl,
  preserveIndependentNoteDraft,
  scopedNoteCall,
  type NoteDocument as Document,
} from "./note-reader-state";

export default function NoteReaderWindow() {
  const [config] = useState(() => {
    try {
      return { ...parseNoteReaderUrl(location.search), error: "" };
    } catch (failure) {
      return { error: errorText(failure) };
    }
  });
  if (!("target" in config))
    return (
      <p className="note-reader-message" role="alert">
        {config.error}
      </p>
    );
  return <Reader config={config} />;
}

function Reader({ config }: { config: ReturnType<typeof parseNoteReaderUrl> }) {
  const [call] = useState(() => scopedNoteCall(invoke, config.workspaceId));
  const [document, setDocument] = useState<Document>();
  const [mode, setMode] = useState<"read" | "edit">("read");
  const [wholeDocument, setWholeDocument] = useState(false);
  const [draft, setDraft] = useState("");
  const [baseline, setBaseline] = useState("");
  const [managedDirty, setManagedDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [trash, setTrash] = useState<Row>();
  const [dialog, setDialog] = useState<"close" | "delete" | null>(null);
  const managedFlush = useRef<(() => Promise<boolean>) | undefined>(undefined);
  const managedDraftPreserver = useRef<(() => boolean) | undefined>(undefined);
  const allowClose = useRef(false);
  const dirty =
    managedDirty ||
    (mode === "edit" &&
      (wholeDocument || !document?.managedSessionId) &&
      draft !== baseline);
  const state = useRef({ dirty, saving, document, draft, baseline });
  state.current = { dirty, saving, document, draft, baseline };
  const [readGuard] = useState(createNoteReadGuard);
  const savingPromise = useRef<Promise<boolean> | undefined>(undefined);
  const label = getCurrentWindow().label;
  const appearancePreferences = useRef<unknown>(undefined);
  const appearanceMode = useRef<unknown>(config.appearance);
  const appearanceRevision = useRef(0);

  async function tellMain(event: string, extra: Row = {}) {
    await emitTo("main", event, {
      workspaceId: config.workspaceId,
      noteId: config.target.noteId,
      noteKey: config.target.noteKey,
      paperId: state.current.document?.note.paperId || config.target.paperId,
      source: config.target.source,
      windowLabel: label,
      ...extra,
    });
  }
  function beginRead() {
    const current = readGuard.begin();
    return () => current() && !state.current.dirty && !state.current.saving;
  }
  async function load() {
    if (state.current.dirty || state.current.saving) {
      setNotice("当前有未保存的修改，请先保存；原文与输入保持。");
      return;
    }
    const canApply = beginRead();
    setError("");
    try {
      const loaded = await loadNoteDocument(call, config.target);
      if (!canApply()) {
        setNotice("读取期间已有新的编辑，当前输入保留，请保存后重新读取。");
        return;
      }
      setDocument(loaded);
      setDraft(loaded.note.content);
      setBaseline(loaded.note.content);
      setWholeDocument(loaded.note.manualDocument === true);
      setTrash(undefined);
      void getCurrentWindow()
        .setTitle(`${loaded.note.title || "笔记"} · Research Workbench`)
        .catch(() => undefined);
    } catch (failure) {
      if (!canApply()) return;
      setError(errorText(failure));
      if (config.target.source === "workbench") {
        try {
          const deleted = await call("local.trash.list", { kind: "note" });
          if (!canApply()) return;
          const record = deleted.items?.find(
            (item: Row) => item.objectId === config.target.noteId,
          );
          setTrash(record);
          if (record && !state.current.dirty) setDocument(undefined);
        } catch {
          /* The actual read error remains visible. */
        }
      }
    }
  }
  useEffect(() => {
    applyAppearance(window.document.documentElement, config.appearance, appearancePreferences.current);
    const offSystemAppearance = observeSystemAppearance(window.document.documentElement);
    applyTypography(window.document.documentElement, {
      uiFontSize: config.fontSize,
    });
    void load();
    let offClose: (() => void) | undefined;
    let offSaved: (() => void) | undefined;
    let offAppearance: (() => void) | undefined;
    let active = true;
    const expectedAppearanceRevision = appearanceRevision.current;
    void call("settings.get").then((settings) => {
      if (!active || expectedAppearanceRevision !== appearanceRevision.current) return;
      appearancePreferences.current = parseAppearanceConfig(settings.appearance);
      applyAppearance(window.document.documentElement, appearanceMode.current, appearancePreferences.current);
    }).catch(() => { /* URL appearance remains usable when settings cannot be read. */ });
    void getCurrentWindow()
      .onCloseRequested((event) => {
        event.preventDefault();
        if (allowClose.current) return;
        if (state.current.dirty || state.current.saving) {
          setDialog("close");
        } else void close(false);
      })
      .then((off) => {
        if (active) offClose = off;
        else off();
      });
    void listen<Row>("note-reader-saved", (event) => {
      const value = event.payload;
      if (
        value.workspaceId !== config.workspaceId ||
        value.noteId !== config.target.noteId ||
        value.windowLabel === label
      )
        return;
      if (state.current.dirty || state.current.saving)
        setNotice("其他窗口更新了这条笔记。当前草稿保留，保存时会核对版本。");
      else void load();
    }).then((off) => {
      if (active) offSaved = off;
      else off();
    });
    void listen<Row>("note-reader-appearance", (event) => {
      if (event.payload.workspaceId !== config.workspaceId) return;
      appearanceRevision.current++;
      appearanceMode.current = event.payload.appearance;
      if (event.payload.appearanceConfig !== undefined) appearancePreferences.current = parseAppearanceConfig(event.payload.appearanceConfig);
      applyAppearance(
        window.document.documentElement,
        appearanceMode.current,
        appearancePreferences.current,
      );
      applyTypography(window.document.documentElement, {
        uiFontSize: event.payload.fontSize,
      });
    }).then((off) => {
      if (active) offAppearance = off;
      else off();
    });
    return () => {
      active = false;
      readGuard.cancel();
      offClose?.();
      offSaved?.();
      offAppearance?.();
      offSystemAppearance();
    };
  }, [call, config]);
  useEffect(() => {
    void tellMain("note-reader-state", {
      dirty: dirty || saving,
      closed: false,
    }).catch(() => undefined);
  }, [dirty, saving]);

  function openLink(href: string) {
    void tellMain("note-reader-open-link", { href }).catch((failure) =>
      setError("打开链接失败 · " + errorText(failure)),
    );
  }
  function save(): Promise<boolean> {
    if (savingPromise.current) return savingPromise.current;
    if (document?.managedSessionId && !wholeDocument)
      return managedFlush.current?.() || Promise.resolve(!state.current.dirty);
    if (!state.current.document || config.target.source !== "workbench")
      return Promise.resolve(true);
    const current = state.current.document;
    const content = state.current.draft;
    const promise = (async () => {
      setSaving(true);
      setError("");
      try {
        const result = await call("notes.save", {
          id: current.note.id,
          paperId: current.note.paperId,
          title: current.note.title,
          content,
          expectedUpdatedAt: current.note.updatedAt,
        });
        setDocument({ ...current, note: result.note });
        setBaseline(content);
        setNotice("笔记已保存。");
        await tellMain("note-reader-saved", { noteId: result.note.id }).catch(
          () => undefined,
        );
        return state.current.draft === content;
      } catch (failure) {
        setError(errorText(failure));
        return false;
      } finally {
        setSaving(false);
        savingPromise.current = undefined;
      }
    })();
    savingPromise.current = promise;
    return promise;
  }
  async function readMode() {
    if (state.current.dirty && !(await save())) return;
    setMode("read");
  }
  async function editWholeDocument() {
    if (state.current.dirty && !(await save())) return;
    const canApply = beginRead();
    try {
      const latest = await loadNoteDocument(call, config.target);
      if (!canApply()) {
        setNotice(
          "读取期间已有新的编辑，当前草稿保留，请保存后再编辑整份笔记。",
        );
        return;
      }
      setDocument(latest);
      setDraft(latest.note.content);
      setBaseline(latest.note.content);
      setManagedDirty(false);
      setWholeDocument(true);
      setNotice(
        "整份笔记的人工编辑会保留，后续生成不会覆盖；需要时会显示版本冲突。",
      );
    } catch (failure) {
      if (canApply()) setError(errorText(failure));
    }
  }
  async function close(saveFirst: boolean) {
    if (saveFirst && !(await save())) return;
    if (!saveFirst && state.current.dirty) {
      try {
        const preserved =
          document?.managedSessionId && !wholeDocument
            ? managedDraftPreserver.current?.() === true
            : preserveIndependentNoteDraft(
                localStorage,
                config.workspaceId,
                config.target.noteId!,
                state.current.draft,
                state.current.baseline,
              );
        if (!preserved) {
          setError("草稿副本尚未确认保存，窗口保持打开；请保存后关闭。");
          return;
        }
      } catch {
        setError("本机草稿无法保存，窗口保持打开；请先保存笔记。");
        return;
      }
    }
    try {
      await closeNoteReaderWindow(
        () => invoke<void>("note_window_self_close"),
        allowClose,
        (closed) =>
          tellMain("note-reader-state", {
            closed,
            dirty: !closed && (state.current.dirty || state.current.saving),
          }),
      );
    } catch (failure) {
      setError("窗口未能关闭，当前笔记和输入保持打开 · " + errorText(failure));
    }
  }
  async function requestDelete() {
    if (!state.current.document || config.target.source !== "workbench" || state.current.saving || state.current.document.sessionBusy) return;
    if (state.current.dirty && !(await save())) return;
    setDialog("delete");
  }
  async function remove() {
    if (!document || config.target.source !== "workbench" || state.current.dirty || state.current.saving || state.current.document?.sessionBusy) return;
    setSaving(true);
    setError("");
    try {
      const result = await call("notes.delete", {
        id: document.note.id,
        confirmed: true,
        expectedUpdatedAt: document.note.updatedAt,
      });
      setTrash(result.trash);
      setDocument(undefined);
      setDialog(null);
      setMode("read");
      setManagedDirty(false);
      setNotice("笔记已移入本地回收站，可恢复。");
      await tellMain("note-reader-saved", { deleted: true }).catch(
        () => undefined,
      );
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      setSaving(false);
    }
  }
  async function restore() {
    if (!trash) return;
    setSaving(true);
    setError("");
    try {
      await call("local.trash.restore", { trashId: trash.id, confirmed: true });
      setSaving(false);
      state.current.saving = false;
      await load();
      await tellMain("note-reader-saved", { restored: true }).catch(
        () => undefined,
      );
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      setSaving(false);
    }
  }
  return (
    <main
      className="note-reader-window"
      data-workspace-id={config.workspaceId}
      data-note-id={config.target.noteId || config.target.noteKey}
    >
      <header className="note-reader-toolbar">
        <div>
          <h1 title={document?.note.title}>
            {document?.note.title || trash?.title || "笔记"}
          </h1>
          <p>
            {config.target.source === "zotero"
              ? "Zotero 笔记 · 只读"
              : "工作站笔记"}
            {dirty
              ? " · 有未保存的修改"
              : saving
                ? " · 正在保存"
                : document
                  ? " · 已保存"
                  : ""}
          </p>
        </div>
        <div className="toolbar">
          <Button
            small
            icon="refresh"
            disabled={dirty || saving}
            onClick={() => void load()}
          >
            重新读取
          </Button>
          {config.target.source === "workbench" && document && (
            <>
              <Button
                small
                disabled={saving}
                onClick={() =>
                  mode === "edit" ? void readMode() : setMode("edit")
                }
              >
                {mode === "edit" ? "阅读" : "编辑"}
              </Button>
              {mode === "edit" && (
                <Button
                  small
                  icon="save"
                  disabled={saving}
                  onClick={() => void save()}
                >
                  保存
                </Button>
              )}
              {mode === "edit" &&
                document.managedSessionId &&
                !wholeDocument && (
                  <Button
                    small
                    disabled={saving || document.sessionBusy}
                    onClick={() => void editWholeDocument()}
                  >
                    编辑整份笔记
                  </Button>
                )}
              <Button
                small
                disabled={saving || document.sessionBusy}
                onClick={() => void requestDelete()}
                title={dirty ? "先保存当前修改，再确认移入回收站" : "将这条工作站笔记移入本地回收站，可恢复"}
              >
                移入回收站
              </Button>
            </>
          )}
          <Button
            small
            onClick={() =>
              void tellMain("note-reader-open-note").catch((failure) =>
                setError(errorText(failure)),
              )
            }
          >
            在主窗口打开
          </Button>
        </div>
      </header>
      {(notice || error) && (
        <div className="note-reader-message" role={error ? "alert" : "status"}>
          {error || notice}
        </div>
      )}
      {document?.sessionBusy && (
        <p className="note-reader-message" role="status">
          关联会话仍在生成，结束后可移入回收站。
        </p>
      )}
      {trash && (
        <section className="note-reader-message">
          <p>这条工作站笔记已在本地回收站。Zotero 与外部 Agent 记录保留。</p>
          <Button disabled={saving} onClick={() => void restore()}>
            恢复笔记
          </Button>
        </section>
      )}
      {!document && !error && !trash && (
        <p className="note-reader-message" role="status">
          正在读取笔记……
        </p>
      )}
      {document &&
        (mode === "edit" && config.target.source === "workbench" ? (
          <section className="note-reader-editor">
            {document.managedSessionId && !wholeDocument ? (
              <ManagedSessionNote
                sessionId={document.managedSessionId}
                workspaceId={config.workspaceId}
                call={call}
                onLink={openLink}
                onDirty={(value) => {
                  if (value) readGuard.edited();
                  state.current.dirty = value || draft !== baseline;
                  setManagedDirty(value);
                }}
                onSaved={(result, stillDirty) => {
                  setManagedDirty(stillDirty);
                  if (result.note)
                    setDocument((current) =>
                      current ? { ...current, note: result.note } : current,
                    );
                  void tellMain("note-reader-saved").catch(() => undefined);
                }}
                registerFlush={(flush) => {
                  managedFlush.current = flush;
                }}
                registerDraftPreserver={(preserve) => {
                  managedDraftPreserver.current = preserve;
                }}
                onError={setError}
                onDelete={requestDelete}
                deleteDisabled={saving || document.sessionBusy}
              />
            ) : (
              <NoteEditor
                startInEdit
                id={document.note.id}
                content={draft}
                draftKey={`${config.workspaceId}:independent-note:${document.note.id}`}
                onChange={(value) => {
                  readGuard.edited();
                  state.current.draft = value;
                  state.current.dirty = value !== state.current.baseline;
                  setDraft(value);
                }}
                onLink={openLink}
                onSave={save}
                onDelete={requestDelete}
                deleteDisabled={document.sessionBusy}
                saveState={
                  saving
                    ? "saving"
                    : error
                      ? "error"
                      : dirty
                        ? "pending"
                        : "saved"
                }
              />
            )}
          </section>
        ) : (
          <div className="note-reader-page">
            <NoteDocument document={document} call={call} onLink={openLink} />
          </div>
        ))}
      {dialog === "delete" && (
        <Dialog title="将笔记移入本地回收站" onClose={() => setDialog(null)}>
          <p>
            “{document?.note.title}
            ”会从工作站列表中移除，正文、人工补充和关联信息保留，可恢复。
          </p>
          <p>Zotero 笔记和外部 Agent 会话保留。</p>
          <div className="toolbar">
            <Button onClick={() => setDialog(null)}>取消</Button>
            <Button disabled={dirty || saving || document?.sessionBusy} onClick={() => void remove()}>
              移入回收站
            </Button>
          </div>
        </Dialog>
      )}
      {dialog === "close" && (
        <Dialog title="关闭笔记前保存修改" onClose={() => setDialog(null)}>
          <p>
            当前笔记有未保存的修改。保存失败时保持窗口和输入；也可以保留本机草稿后关闭。
          </p>
          <div className="toolbar">
            <Button onClick={() => setDialog(null)}>继续编辑</Button>
            <Button disabled={saving} onClick={() => void close(false)}>
              保留草稿并关闭
            </Button>
            <Button disabled={saving} onClick={() => void close(true)}>
              保存并关闭
            </Button>
          </div>
        </Dialog>
      )}
    </main>
  );
}
