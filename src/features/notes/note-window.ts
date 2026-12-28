import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { invoke } from "@tauri-apps/api/core";
import { emitTo } from "@tauri-apps/api/event";
import {
  checkedNoteTarget,
  noteReaderIdentity,
  noteReaderUrl,
  type NoteReaderTarget,
} from "./note-reader-state";

export async function openNoteReader(
  target: NoteReaderTarget,
  workspaceId: string,
  appearance: unknown,
  fontSize: unknown,
  appearanceConfig?: unknown,
): Promise<void> {
  target = checkedNoteTarget(target);
  const url = noteReaderUrl(target, workspaceId, appearance, fontSize);
  const identity = noteReaderIdentity(target, workspaceId);
  const bytes = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(identity)),
  );
  const label =
    "note-reader-" +
    [...bytes.slice(0, 12)]
      .map((byte) => byte.toString(16).padStart(2, "0"))
      .join("");
  const existing = await WebviewWindow.getByLabel(label);
  if (existing) {
    await existing.unminimize();
    await existing.show();
    await existing.setFocus();
    await emitTo(label, "note-reader-appearance", {
      workspaceId,
      appearance,
      fontSize,
      ...(appearanceConfig === undefined ? {} : { appearanceConfig }),
    });
    return;
  }
  const width = Math.min(1000, Math.max(620, screen.availWidth - 64));
  const height = Math.min(800, Math.max(440, screen.availHeight - 64));
  await invoke("note_window_open", { workspaceId, label, url, width, height });
}
