import { useEffect, useRef, useState } from "react";
import { EditorView, keymap } from "@codemirror/view";
import { Compartment, EditorState, Transaction, type Extension } from "@codemirror/state";
import { markdown } from "@codemirror/lang-markdown";
import { basicSetup } from "codemirror";
import { undo, redo } from "@codemirror/commands";
import { openSearchPanel } from "@codemirror/search";
import { Markdown } from "./Markdown";
import { summaryReadingView, updateSummaryBody } from "../../shared/summary-reading.ts";
import { appearanceScheme } from "../../shared/appearance";
import { ActionMenu } from "../../shared/ui/WorkbenchControls";
export { Markdown } from "./Markdown";
import {
  draftStorageKey,
  loadDraft,
  parseDraft,
  recoverDraft,
  type NoteDraft,
} from "./note-draft";
import "./notes.css";
let recentlyActiveEditor: EditorView | undefined;

export default function NoteEditor({
  id,
  content,
  onChange,
  onLink,
  draftKey = id,
  legacyDraftKey,
  onSave,
  saveState,
  onDelete,
  deleteDisabled = false,
  startInEdit = false,
}: {
  id: string;
  content: string;
  onChange: (value: string) => void;
  onLink: (href: string) => void;
  draftKey?: string;
  legacyDraftKey?: string;
  onSave?: () => void | Promise<unknown>;
  saveState?: "pending" | "saved" | "saving" | "error";
  onDelete?: () => void | Promise<unknown>;
  deleteDisabled?: boolean;
  startInEdit?: boolean;
}) {
  const parent = useRef<HTMLDivElement>(null),
    callback = useRef(onChange);
  const editor = useRef<EditorView | undefined>(undefined);
  const editorExtensions = useRef<Extension[]>([]);
  const editorMode = useRef<"read" | "body" | "raw">("body");
  const [preview, setPreview] = useState(false);
  const [mode, setMode] = useState<"read" | "body" | "raw">(() => !startInEdit && summaryReadingView(content).metadata ? "read" : "body");
  const modeRef = useRef<"read" | "body" | "raw">(mode);
  modeRef.current = mode;
  const [recovery, setRecovery] = useState<NoteDraft>();
  const [draftStatus, setDraftStatus] = useState("");
  const recoveredContent = useRef<string | undefined>(undefined),
    syncing = useRef(false);
  const save = useRef(onSave),
    contentRef = useRef(content),
    baseContent = useRef(content);
  save.current = onSave;
  contentRef.current = content;
  callback.current = onChange;
  const storageKey = draftStorageKey(draftKey);
  useEffect(() => {
    if (!parent.current) return;
    let initial = contentRef.current;
    baseContent.current = initial;
    setRecovery(undefined);
    setDraftStatus("");
    recoveredContent.current = undefined;
    try {
      const loaded = loadDraft(
        (key) => localStorage.getItem(key),
        (key, value) => localStorage.setItem(key, value),
        draftKey,
        legacyDraftKey,
      );
      const draft = loaded.draft;
      const decision = recoverDraft(draft, initial);
      if (decision.state === "restore") {
        initial = decision.content;
        recoveredContent.current = initial;
        setDraftStatus(
          loaded.migrated
            ? "已恢复原工作区草稿；原草稿仍保留"
            : "已恢复上次未保存的草稿",
        );
        callback.current(initial);
      } else if (decision.state === "conflict") setRecovery(draft);
    } catch {
      setDraftStatus("本机草稿存储不可用，请及时保存");
    }
    const initialMode = !startInEdit && summaryReadingView(initial).metadata ? "read" : "body";
    modeRef.current = initialMode;
    setMode(initialMode);
    setPreview(false);
    const theme = new Compartment();
    const editorTheme = () =>
      EditorView.theme(
        {
          "&": {
            height: "100%",
            color: "var(--text, inherit)",
            backgroundColor: "var(--surface)",
          },
          ".cm-content": {
            caretColor: "var(--accent, #386789)",
            padding: "14px 0",
            fontFamily: "var(--font-ui)",
            fontSize: "var(--text-base)",
            lineHeight: "1.7",
          },
          ".cm-line": { padding: "0 16px" },
          ".cm-gutters": {
            backgroundColor: "var(--panel)",
            color: "var(--muted)",
            borderRight: "1px solid var(--border)",
          },
          ".cm-activeLine, .cm-activeLineGutter": {
            backgroundColor: "var(--active)",
          },
          ".cm-selectionBackground, &.cm-focused .cm-selectionBackground": {
            backgroundColor: "var(--selection, #38678940)",
          },
          ".cm-cursor": { borderLeftColor: "var(--accent, #386789)" },
        },
        { dark: appearanceScheme(document.documentElement.dataset.theme) === "dark" },
      );
    const extensions: Extension[] = [
          basicSetup,
          markdown(),
          EditorView.lineWrapping,
          EditorView.domEventHandlers({
            focus: (_event, activeView) => {
              recentlyActiveEditor = activeView;
              return false;
            },
            pointerdown: (_event, activeView) => {
              recentlyActiveEditor = activeView;
              return false;
            },
          }),
          theme.of(editorTheme()),
          keymap.of([
            {
              key: "Mod-s",
              run: () => {
                void save.current?.();
                return true;
              },
            },
          ]),
          EditorView.updateListener.of((u) => {
            if (!u.docChanged || syncing.current) return;
            const value = modeRef.current === "raw" ? u.state.doc.toString() : updateSummaryBody(contentRef.current, u.state.doc.toString());
            callback.current(value);
            try {
              localStorage.setItem(
                storageKey,
                JSON.stringify({
                  content: value,
                  baseContent: baseContent.current,
                  savedAt: new Date().toISOString(),
                }),
              );
            } catch {
              setDraftStatus("草稿存储空间不足，请立即保存笔记");
            }
          }),
    ];
    editorExtensions.current = extensions;
    editorMode.current = "body";
    const view = new EditorView({
      parent: parent.current,
      state: EditorState.create({
        doc: summaryReadingView(initial).body,
        extensions,
      }),
    });
    editor.current = view;
    const nativeCommand = (event: Event) => {
      if (modeRef.current === "read") return;
      const command = (event as CustomEvent<string>).detail;
      if (!["edit.undo", "edit.redo", "edit.find"].includes(command)) return;
      const focused = document.activeElement;
      const otherInput =
        focused instanceof HTMLElement &&
        !view.dom.contains(focused) &&
        (focused.matches("input, textarea") || focused.isContentEditable);
      if (!view.hasFocus && (recentlyActiveEditor !== view || otherInput))
        return;
      event.stopImmediatePropagation();
      view.focus();
      const handled =
        command === "edit.undo"
          ? undo(view)
          : command === "edit.redo"
            ? redo(view)
            : openSearchPanel(view);
      if (handled) event.preventDefault();
    };
    const updateActiveEditor = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      const noteSurface = parent.current?.closest(".notes");
      if (noteSurface?.contains(target)) recentlyActiveEditor = view;
      else if (recentlyActiveEditor === view) recentlyActiveEditor = undefined;
    };
    window.addEventListener("workbench-editor-command", nativeCommand);
    document.addEventListener("pointerdown", updateActiveEditor);
    const observer = new MutationObserver(() =>
      view.dispatch({ effects: theme.reconfigure(editorTheme()) }),
    );
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-scheme"],
    });
    return () => {
      window.removeEventListener("workbench-editor-command", nativeCommand);
      document.removeEventListener("pointerdown", updateActiveEditor);
      if (recentlyActiveEditor === view) recentlyActiveEditor = undefined;
      observer.disconnect();
      editor.current = undefined;
      view.destroy();
    };
  }, [draftKey, legacyDraftKey]);
  useEffect(() => {
    if (saveState !== "saved") return;
    baseContent.current = content;
    try {
      const draft = parseDraft(localStorage.getItem(storageKey));
      if (draft?.content === content) localStorage.removeItem(storageKey);
    } catch {
      /* The saved database copy remains authoritative. */
    }
  }, [saveState, content, storageKey]);
  useEffect(() => {
    const view = editor.current;
    if (recoveredContent.current && content === baseContent.current) return;
    recoveredContent.current = undefined;
    const shownContent = mode === "raw" ? content : summaryReadingView(content).body;
    const nextEditorMode = mode === "raw" ? "raw" : "body";
    if (view && editorMode.current !== nextEditorMode) {
      editorMode.current = nextEditorMode;
      view.setState(EditorState.create({ doc: shownContent, extensions: editorExtensions.current }));
    } else if (view && view.state.doc.toString() !== shownContent) {
      syncing.current = true;
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: shownContent },
        annotations: Transaction.addToHistory.of(false),
      });
      syncing.current = false;
    }
    if (mode !== "read") view?.requestMeasure();
  }, [content, mode]);
  return (
    <div className="notes">
      <div className="toolbar">
        <span>
          {saveState === "saving"
            ? "正在保存…"
            : saveState === "error"
              ? "保存失败，请重试"
              : saveState === "pending"
                ? "有未保存的修改"
                : saveState === "saved"
                  ? "已保存"
                  : "Markdown 笔记"}{" "}

        </span>
        {onSave && (
          <button
            disabled={saveState === "saving"}
            onClick={() => void onSave()}
            title="保存笔记 · Ctrl+S"
          >
            保存
          </button>
        )}
        <button aria-pressed={mode === "read"} onClick={() => setMode("read")}>阅读</button>
        <button aria-pressed={mode === "body"} onClick={() => setMode("body")}>编辑正文</button>
        <ActionMenu label="笔记编辑更多操作" iconOnly actions={[
          { id: "markdown", label: "完整原始 Markdown", icon: "file", run: () => setMode("raw") },
          { id: "preview", label: preview ? "关闭预览" : "预览", icon: "reading", disabled: mode === "read", run: () => setPreview(value => !value) },
        ]} />
        {onDelete && <button type="button" disabled={deleteDisabled || saveState === "saving" || Boolean(recovery)} onClick={() => void onDelete()}>移入回收站</button>}
      </div>
      {draftStatus && (
        <div className="note-draft-status" role="status">
          {draftStatus}
        </div>
      )}
      {recovery && (
        <div className="note-draft-status" role="status">
          <span>发现上次草稿，已保存版本也有变化。请选择需要保留的内容。</span>
          <button
            onClick={() => {
              callback.current(recovery.content);
              setRecovery(undefined);
              setDraftStatus("已恢复草稿，请检查后保存");
            }}
          >
            恢复草稿
          </button>
          <button
            onClick={() => {
              try {
                localStorage.removeItem(storageKey);
              } catch {}
              setRecovery(undefined);
            }}
          >
            保留已保存版本
          </button>
        </div>
      )}
      <div className={"note-grid " + (mode === "read" ? "reading-only" : preview ? "with-preview" : "")}>
        <div
          className="note-editor"
          ref={parent}
          aria-label={mode === "raw" ? "完整原始 Markdown 编辑器" : "Markdown 笔记编辑器"}
          style={mode === "read" ? { display: "none" } : undefined}
        />
        {(mode === "read" || preview) && (
          <article>
            <Markdown text={content} onLink={onLink} />
          </article>
        )}
      </div>
    </div>
  );
}
