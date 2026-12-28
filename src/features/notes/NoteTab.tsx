import { useEffect, useState } from "react";
import type { Row } from "../../shared/api";
import { errorText } from "../../shared/api";
import { Button } from "../../shared/ui";
import NoteDocument from "./NoteDocument";
import {
  loadNoteDocument,
  type NoteDocument as Document,
  type NoteReaderTarget,
} from "./note-reader-state";

/** A note has its own tab identity; the shell owns navigation and editing. */
export default function NoteTab({
  target,
  workspaceId,
  call,
  onLink,
  onEdit,
  onOpenWindow,
  onDelete,
}: {
  target: NoteReaderTarget;
  workspaceId: string;
  call(op: string, args?: Row): Promise<any>;
  onLink(href: string): void;
  onEdit?(): void;
  onOpenWindow?(): void;
  onDelete?(): void;
}) {
  const [document, setDocument] = useState<Document>();
  const [error, setError] = useState("");
  const [reload, setReload] = useState(0);
  useEffect(() => {
    let active = true;
    setDocument(undefined);
    setError("");
    void loadNoteDocument(call, target).then(
      (value) => {
        if (active) setDocument(value);
      },
      (failure) => {
        if (active) setError(errorText(failure));
      },
    );
    return () => {
      active = false;
    };
  }, [
    workspaceId,
    target.source,
    target.noteId,
    target.noteKey,
    target.paperId,
    reload,
    call,
  ]);
  return (
    <section className="note-reader-tab">
      <header className="note-reader-toolbar">
        <div>
          <h2>{document?.note.title || "笔记"}</h2>
          <p>
            {target.source === "zotero" ? "Zotero 笔记 · 只读" : "工作站笔记"}
          </p>
        </div>
        <div className="toolbar">
          <Button
            small
            icon="refresh"
            onClick={() => setReload((value) => value + 1)}
          >
            重新读取
          </Button>
          {onOpenWindow && (
            <Button small onClick={onOpenWindow}>
              独立打开
            </Button>
          )}
          {target.source === "workbench" && onEdit && (
            <Button small onClick={onEdit}>
              编辑笔记
            </Button>
          )}
          {target.source === "workbench" && onDelete && (
            <Button small disabled={!document || document.sessionBusy} onClick={onDelete}>
              移入回收站
            </Button>
          )}
        </div>
      </header>
      {error && (
        <p className="note-reader-message" role="alert">
          {error}
        </p>
      )}
      {!document && !error && (
        <p className="note-reader-message" role="status">
          正在读取笔记……
        </p>
      )}
      {document && (
        <div className="note-reader-page">
          <NoteDocument document={document} call={call} onLink={onLink} />
        </div>
      )}
    </section>
  );
}
