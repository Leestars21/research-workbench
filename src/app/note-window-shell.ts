import type { Row } from "../shared/api.ts";
import type { NoteReaderTarget } from "../shared/contracts.ts";
import { noteTabTarget, noteTargetIdentity } from "../shared/note-tabs.ts";

export type NoteWindowState = NoteReaderTarget & { workspaceId: string; windowLabel: string; dirty: boolean; closed: boolean };
export type NoteWindow = { label: string; close(): Promise<void>; setFocus(): Promise<void>; show(): Promise<void>; unminimize?(): Promise<void> };

export async function noteWindowLabel(target: NoteReaderTarget, workspaceId: string): Promise<string> {
  const bytes = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(noteTargetIdentity(target, workspaceId))));
  return "note-reader-" + [...bytes.slice(0, 12)].map(byte => byte.toString(16).padStart(2, "0")).join("");
}

export async function checkedNoteWindowEvent(value: Row): Promise<NoteWindowState | undefined> {
  const target = noteTabTarget(value);
  if (!target || typeof value.workspaceId !== "string" || typeof value.windowLabel !== "string") return undefined;
  try {
    if (value.windowLabel !== await noteWindowLabel(target, value.workspaceId)) return undefined;
  } catch { return undefined; }
  return { ...target, workspaceId: value.workspaceId, windowLabel: value.windowLabel, dirty: value.dirty === true, closed: value.closed === true };
}

async function focusNoteWindow(window: NoteWindow) {
  await window.unminimize?.().catch(() => undefined);
  await window.show().catch(() => undefined);
  await window.setFocus().catch(() => undefined);
}

/** Native close reaches the child's current draft guard; a stale state event cannot approve exit. */
export async function closeNoteWindows(options: {
  list(): Promise<NoteWindow[]>;
  find(label: string): Promise<NoteWindow | null>;
  onlyLabel?: string;
  wait?(milliseconds: number): Promise<void>;
  closed?(label: string): void;
}) {
  const matches = (window: NoteWindow) => /^note-reader-[a-f0-9]{24}$/.test(window.label) && (!options.onlyLabel || window.label === options.onlyLabel);
  const wait = options.wait || (milliseconds => new Promise<void>(resolve => setTimeout(resolve, milliseconds)));
  const windows = (await options.list()).filter(matches);
  for (const window of windows) {
    try { await window.close(); }
    catch (failure) {
      await focusNoteWindow(window);
      throw Error("笔记窗口未能关闭，请在该窗口保存并关闭后重试。" + (failure instanceof Error ? failure.message : ""));
    }
    let remaining: NoteWindow | null = window;
    for (let attempt = 0; attempt < 15; attempt++) {
      remaining = await options.find(window.label);
      if (!remaining) break;
      await wait(80);
    }
    if (remaining) {
      await focusNoteWindow(remaining);
      throw Error("笔记窗口仍有未保存内容或正在处理关闭，请在该窗口完成后再退出或删除。");
    }
    options.closed?.(window.label);
  }
  const remaining = (await options.list()).find(matches);
  if (remaining) {
    await focusNoteWindow(remaining);
    throw Error("仍有笔记窗口打开，请完成后重试；主窗口保持打开。");
  }
}
