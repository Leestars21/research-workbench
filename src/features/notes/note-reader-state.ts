import type { Row } from "../../shared/api.ts";
import { parseAppearance } from "../../shared/appearance.ts";
import { parseUiFontSize } from "../../shared/typography.ts";
import { noteCards } from "../library/detail-model.ts";
import { draftStorageKey, parseDraft } from "./note-draft.ts";

export type NoteReaderTarget = {
  source: "workbench" | "zotero";
  noteId?: string;
  noteKey?: string;
  paperId?: string;
};
export type NoteDocument = {
  target: NoteReaderTarget;
  note: Row;
  card?: ReturnType<typeof noteCards>["zotero"][number];
  managedSessionId?: string;
  sessionBusy?: boolean;
};
const validId = (value: unknown): value is string =>
  typeof value === "string" && /^[A-Za-z0-9_-]{1,256}$/.test(value);

export function checkedNoteTarget(target: NoteReaderTarget): NoteReaderTarget {
  if (target.source === "workbench" && validId(target.noteId))
    return {
      source: "workbench",
      noteId: target.noteId,
      ...(validId(target.paperId) ? { paperId: target.paperId } : {}),
    };
  if (
    target.source === "zotero" &&
    validId(target.noteKey) &&
    validId(target.paperId)
  )
    return {
      source: "zotero",
      noteKey: target.noteKey,
      paperId: target.paperId,
    };
  throw Error("笔记身份不完整，请从笔记列表重新打开。");
}

export function noteReaderUrl(
  target: NoteReaderTarget,
  workspaceId: string,
  appearance: unknown,
  fontSize: unknown,
): string {
  if (!validId(workspaceId))
    throw Error("工作区身份未确认，请读取当前工作区后再打开笔记。");
  const selected = checkedNoteTarget(target);
  const query = new URLSearchParams({
    view: "note-reader",
    workspaceId,
    source: selected.source,
    appearance: parseAppearance(appearance),
    fontSize: String(parseUiFontSize(fontSize)),
  });
  for (const key of ["noteId", "noteKey", "paperId"] as const)
    if (selected[key]) query.set(key, selected[key]!);
  return `index.html?${query}`;
}

export function noteReaderIdentity(
  target: NoteReaderTarget,
  workspaceId: string,
): string {
  target = checkedNoteTarget(target);
  if (!validId(workspaceId)) throw Error("工作区身份未确认。");
  return `${workspaceId}\n${target.source}\n${target.noteId || target.noteKey}\n${target.source === "zotero" ? target.paperId : ""}`;
}

export function parseNoteReaderUrl(search: string) {
  const query = new URLSearchParams(search);
  const workspaceId = query.get("workspaceId") || "";
  if (query.get("view") !== "note-reader" || !validId(workspaceId))
    throw Error("笔记窗口未取得有效工作区身份，请从主窗口重新打开。");
  const target = checkedNoteTarget({
    source: query.get("source") as NoteReaderTarget["source"],
    noteId: query.get("noteId") || undefined,
    noteKey: query.get("noteKey") || undefined,
    paperId: query.get("paperId") || undefined,
  });
  return {
    target,
    workspaceId,
    appearance: parseAppearance(query.get("appearance")),
    fontSize: parseUiFontSize(query.get("fontSize")),
  };
}

export async function loadNoteDocument(
  call: (op: string, args?: Row) => Promise<any>,
  target: NoteReaderTarget,
): Promise<NoteDocument> {
  target = checkedNoteTarget(target);
  if (target.source === "workbench") {
    const result = await call("notes.get", { id: target.noteId });
    if (
      !result?.note ||
      result.note.id !== target.noteId ||
      typeof result.note.content !== "string"
    )
      throw Error("没有读到这条工作站笔记，请刷新后重试。");
    return {
      target,
      note: result.note,
      managedSessionId: result.managedSessionId || undefined,
      sessionBusy: result.sessionBusy === true,
    };
  }
  const detail = await call("paper.detail", { paperId: target.paperId });
  const card = noteCards(detail).zotero.find(
    (card) => card.key === target.noteKey,
  );
  if (!card)
    throw Error(
      "这条 Zotero 笔记未在当前文献中找到；可连接 Zotero 后重新读取。",
    );
  return {
    target,
    card,
    note: {
      id: card.key,
      title: card.title,
      content: card.markdown,
      paperId: target.paperId,
      updatedAt: card.dateLabel,
    },
  };
}

/** Every independent-window call remains scoped even if the main window switches. */
export function scopedNoteCall(
  invoke: (command: string, args: Row) => Promise<any>,
  workspaceId: string,
) {
  if (!validId(workspaceId)) throw Error("笔记窗口的工作区身份无效。");
  return (op: string, args: Row = {}) =>
    invoke("execute", { op, args, workspaceId });
}

export function createNoteReadGuard() {
  let requestVersion = 0;
  let editVersion = 0;
  return {
    begin() {
      const request = ++requestVersion;
      const editing = editVersion;
      return () => request === requestVersion && editing === editVersion;
    },
    edited() {
      editVersion++;
    },
    cancel() {
      requestVersion++;
    },
  };
}

export async function closeNoteReaderWindow(
  closeWindow: () => Promise<void>,
  allowClose: { current: boolean },
  report: (closed: boolean) => Promise<unknown>,
): Promise<void> {
  allowClose.current = true;
  await report(true).catch(() => undefined);
  try {
    await closeWindow();
  } catch (failure) {
    allowClose.current = false;
    await report(false).catch(() => undefined);
    throw failure;
  }
}

export function preserveIndependentNoteDraft(
  storage: {
    setItem(key: string, value: string): void;
    getItem(key: string): string | null;
  },
  workspaceId: string,
  noteId: string,
  content: string,
  baseline: string,
): boolean {
  if (!validId(workspaceId) || !validId(noteId))
    throw Error("笔记草稿身份未确认，窗口保持打开。");
  const key = draftStorageKey(`${workspaceId}:independent-note:${noteId}`);
  const value = {
    content,
    baseContent: baseline,
    savedAt: new Date().toISOString(),
  };
  storage.setItem(key, JSON.stringify(value));
  const saved = parseDraft(storage.getItem(key));
  return saved?.content === content && saved.baseContent === baseline;
}
