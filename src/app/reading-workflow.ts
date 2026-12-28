import type { Row } from "../shared/api.ts";
import { restoreContextValue } from "../features/agents/agent-context.ts";

export function readingSessionPaperId(session?: Row): string {
  return String(session?.paperId || session?.readerState?.attachment?.paperId || "");
}

/** Automatic reopening preserves the current workspace; manual history opening remains explicit. */
export function workspaceReadingSessionMatches(workspace: Row, session: Row): boolean {
  const projectId = session.scope?.scope?.scope?.projectId || session.scope?.projectId || session.scope?.scope?.projectId;
  if (workspace.activity === "projects") return Boolean(workspace.currentProject && projectId === workspace.currentProject);
  const tab = (Array.isArray(workspace.tabs) ? workspace.tabs : []).find((item: Row) => item.id === workspace.active);
  const paperId = tab?.paper?.id || (workspace.activity !== "projects" ? workspace.selected?.id : undefined);
  if (paperId && readingSessionPaperId(session) !== paperId) return false;
  const attachment = session.readerState?.attachment;
  if (tab?.kind === "pdf" && tab.source?.attachmentKey && attachment?.attachmentKey && tab.source.attachmentKey !== attachment.attachmentKey) return false;
  return true;
}

export function readingPaperMismatch(session: Row | undefined, paperId?: string): boolean {
  const associated = readingSessionPaperId(session);
  return Boolean(session?.id && associated && paperId && associated !== paperId);
}

/** Looking at another paper does not move the current session's saved reading anchor. */
export function sessionReadingInput(session: Row | undefined, next: Row, fallbackBudget?: unknown): Row {
  const paperId = next.readerState?.attachment?.paperId || next.paperId;
  const mismatch = readingPaperMismatch(session, paperId);
  const readerState = session?.id && !next.readerState?.attachment?.paperId && session.readerState?.attachment
    ? { ...session.readerState, ...next.readerState, attachment: session.readerState.attachment, page: session.readerState.page }
    : next.readerState;
  // Opening an old session uses modern controls without migrating its saved selection.
  const keepLegacyScope = session?.id && session.scope?.kind &&
    JSON.stringify(restoreContextValue(session.scope, fallbackBudget)) === JSON.stringify(next.scope);
  return {
    ...next,
    ...(keepLegacyScope ? { scope: structuredClone(session.scope) } : {}),
    title: session?.id ? session.title || next.title : next.title,
    paperId: session?.id ? readingSessionPaperId(session) || next.paperId : next.paperId,
    ...(session?.id && typeof session.providerThreadId === "string" ? { providerThreadId: session.providerThreadId } : {}),
    readerState: mismatch ? session?.readerState ?? null : readerState,
  };
}

export function sessionForNote(noteId: string | undefined, history: Row[], current?: Row): Row | undefined {
  if (!noteId || noteId === "scratch") return;
  if (current?.noteId === noteId) return current;
  return history.find(session => session.noteId === noteId);
}

export function visibleSessionNote({ note, visible, paperId, history, current }: {
  note: Row;
  visible: boolean;
  paperId?: string;
  history: Row[];
  current?: Row;
}): Row | undefined {
  if (!visible || !paperId || note.paperId !== paperId) return;
  const session = sessionForNote(note.id, history, current);
  if (!session || readingSessionPaperId(session) !== paperId) return;
  return session;
}

/** General excerpts never overwrite a generated session note through notes.save. */
export function researchNoteForPaper(notes: Row[], history: Row[], current?: Row): Row | undefined {
  const managedIds = new Set([...history, ...(current ? [current] : [])].map(session => session.noteId));
  return notes.find(note => !note.sessionId && !managedIds.has(note.id));
}

export function readingHistoryTitles(history: Row[], papers: Row[]): Row[] {
  return history.map(session => {
    const id = readingSessionPaperId(session);
    const paper = papers.find(row => row?.id === id);
    return { ...session, paperTitle: paper?.title || paper?.data?.title || session.paperTitle || id || "未关联文献" };
  });
}

export type ReadingResumeClue = {
  sessionId: string;
  page?: number;
  humanPreview: string;
  attachment?: Row;
};

export function readingResumeClue(detail: Row): ReadingResumeClue | undefined {
  if (!detail.session?.id) return;
  const reader = detail.session.readerState;
  const savedPage = reader?.page;
  const page = typeof savedPage === "number" && Number.isSafeInteger(savedPage) && savedPage > 0 ? savedPage : undefined;
  const content = String(detail.note?.humanContent || "").replace(/\s+/g, " ").trim();
  const humanPreview = Array.from(content).slice(0, 40).join("") + (Array.from(content).length > 40 ? "…" : "");
  if (!page && !humanPreview) return;
  return { sessionId: detail.session.id, page, humanPreview, attachment: reader?.attachment };
}
