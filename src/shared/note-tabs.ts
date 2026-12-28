import type { NoteReaderTarget } from "./contracts.ts";

const validId = (value: unknown): value is string => typeof value === "string" && /^[A-Za-z0-9_-]{1,256}$/.test(value);

export function noteTabTarget(value: unknown): NoteReaderTarget | undefined {
  if (!value || typeof value !== "object") return undefined;
  const target = value as NoteReaderTarget;
  if (target.source === "workbench" && validId(target.noteId))
    return { source: "workbench", noteId: target.noteId, ...(validId(target.paperId) ? { paperId: target.paperId } : {}) };
  if (target.source === "zotero" && validId(target.noteKey) && validId(target.paperId))
    return { source: "zotero", noteKey: target.noteKey, paperId: target.paperId };
  return undefined;
}

export function noteTabId(value: NoteReaderTarget): string {
  const target = noteTabTarget(value);
  if (!target) throw Error("笔记身份不完整，请从列表重新打开。");
  return target.source === "workbench" ? `note-${target.noteId}` : `zotero-note-${target.paperId}:${target.noteKey}`;
}

export function noteTargetIdentity(value: NoteReaderTarget, workspaceId: string): string {
  const target = noteTabTarget(value);
  if (!target || !validId(workspaceId)) throw Error("笔记或工作区身份未确认。");
  return `${workspaceId}\n${target.source}\n${target.noteId || target.noteKey}\n${target.source === "zotero" ? target.paperId : ""}`;
}

export function isNoteReadingTab(tab: { kind: string; noteTarget?: NoteReaderTarget; noteMode?: string } | undefined): boolean {
  return tab?.kind === "note" && Boolean(noteTabTarget(tab.noteTarget)) && tab.noteMode !== "edit";
}

export function isLocalNoteTab(tab: { id: string; kind: string; noteTarget?: NoteReaderTarget }, noteId: string): boolean {
  return tab.kind === "note" && (tab.noteTarget
    ? tab.noteTarget.source === "workbench" && tab.noteTarget.noteId === noteId
    : tab.id === `note-${noteId}`);
}
