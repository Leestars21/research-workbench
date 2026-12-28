import type { Row } from "../../shared/api.ts";

export type ReadingTurn = {
  question: Row;
  index: number;
  answer?: Row;
  hasRecordedAnswers: boolean;
};

/** Missing or ambiguous identities never fall back to the neighbouring question. */
export function readingQuestionIndex(messages: Row[], answer: Row): number {
  const parent = answer.parentMessageId ?? answer.parentId;
  const hasParent = parent !== undefined && parent !== null && parent !== "";
  const operation = answer.uiOperationId;
  if (!hasParent && !operation) return -1;
  const candidates = messages.flatMap((question, index) => {
    if (question.role !== "user") return [];
    const matches = hasParent
      ? Boolean(question.id) && question.id === parent
      : Boolean(question.uiOperationId) && question.uiOperationId === operation;
    return matches ? [index] : [];
  });
  return candidates.length === 1 ? candidates[0] : -1;
}

/** Pair by persisted identity, never by whichever answer happens to follow a question. */
export function readingTurns(messages: Row[]): ReadingTurn[] {
  const answers = messages.filter(message => message.role === "assistant");
  const questionIndices = new Map(answers.map(answer => [answer, readingQuestionIndex(messages, answer)]));
  const currentAttempts = new Map<string, Set<string>>();
  for (const message of answers) {
    if (!message.id || !message.currentAttemptId) continue;
    const ids = currentAttempts.get(message.id) ?? new Set<string>();
    ids.add(message.currentAttemptId);
    currentAttempts.set(message.id, ids);
  }
  return messages.flatMap((question, index) => {
    if (question.role !== "user") return [];
    const candidates = answers.filter(answer => questionIndices.get(answer) === index);
    const current = candidates.filter(answer => {
      const ids = currentAttempts.get(answer.id);
      if (!ids?.size) return true;
      if (ids.size !== 1) return false;
      const attempt = answer.attemptId || answer.currentAttemptId;
      return Boolean(attempt) && ids.has(attempt);
    });
    const live = current.filter(answer => answer.status !== "superseded");
    return [{ question, index, answer: (live.length ? live : current).at(-1), hasRecordedAnswers: candidates.length > 0 }];
  });
}

export function readingAnswerExcerpt(value: unknown, limit = 35): string {
  const text = typeof value === "string" ? value.replace(/\[([^\]\n]+)\]\([^\s)]+\)/g, "$1").replace(/\s+/g, " ").trim() : "";
  const characters = Array.from(text);
  return characters.length > limit ? characters.slice(0, limit).join("") + "…" : text;
}

export function readingHistoryMetadata(session: Row) {
  const title = typeof session.paperTitle === "string" ? session.paperTitle.trim() : "";
  const paper = title || (session.paperId ? `关联文献：${session.paperId}` : "所属文献未知");
  const turns = Number.isInteger(session.turnCount) && session.turnCount >= 0 ? `${session.turnCount} 轮` : "轮次数未知";
  const lastPage = session.lastPage === undefined ? session.readerState?.page : session.lastPage;
  const page = Number.isInteger(lastPage) && lastPage > 0 ? `上次第 ${lastPage} 页` : "上次页码未知";
  return { paper, turns, page };
}
