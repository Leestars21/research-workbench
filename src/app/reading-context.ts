import type { Row } from "../shared/api.ts";

export function attachmentForSessionNote(session: Row | undefined, noteId: string | undefined) {
  if (!noteId || session?.noteId !== noteId) return;
  const ref = session.readerState?.attachment;
  if (!ref || typeof ref.paperId !== "string" || !ref.paperId || typeof ref.attachmentKey !== "string" || !ref.attachmentKey) return;
  return { paperId: ref.paperId, attachmentKey: ref.attachmentKey, title: typeof ref.title === "string" ? ref.title : undefined };
}
