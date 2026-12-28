import type { Row } from "../../shared/api.ts";
import type { ReadingAttempt, ReadingAttemptStatus } from "../../shared/contracts.ts";

export type ReadingEvent = Row & {
  sessionId: string;
  attemptId: string;
  messageId?: string;
  text: string;
  sequence?: number;
  eventId?: string;
  status?: ReadingAttemptStatus;
};

export function readingTerminal(status: string | undefined) {
  return ["completed", "failed", "cancelled", "interrupted", "superseded"].includes(status || "");
}

export function readingStatusLabel(status: string | undefined) {
  return ({
    draft: "草稿", generating: "生成中，内容已持续保存", completed: "已完成",
    failed: "生成失败，已有内容已保留", cancelled: "已取消，已有内容已保留",
    interrupted: "已中断，可继续或重试", superseded: "已被后续尝试替代",
  } as Record<string, string>)[status || ""] || "状态未确认";
}

type Call = (op: string, args?: Row) => Promise<any>;
type Entry = { op: string; args: Row };
type Options = {
  delayMs?: number;
  schedule?: (run: () => void, wait: number) => unknown;
  clear?: (handle: unknown) => void;
  onSaved?: (result: Row, args: Row) => void;
  onError?: (error: unknown) => void;
};

/** Coalesces cumulative text, retaining failed writes for a safe retry with the same identity. */
export function createReadingWriter(call: Call, options: Options = {}) {
  const pending = new Map<string, Entry>();
  const sequences = new Map<string, number>();
  const terminal = new Set<string>();
  const seen = new Map<string, Set<string>>();
  const current = new Map<string, string>();
  const schedule = options.schedule || ((run, wait) => setTimeout(run, wait));
  const clear = options.clear || ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>));
  let timer: unknown;
  let scheduled = false;
  let active: Promise<void> | undefined;
  let stopped = false;

  function scheduleSave() {
    // A fixed interval from the first change keeps a long stream from postponing every save.
    if (scheduled || stopped) return;
    scheduled = true;
    timer = schedule(() => {
      scheduled = false;
      void flush().catch((error) => options.onError?.(error));
    }, Math.max(0, options.delayMs ?? 750));
  }

  async function flush(): Promise<void> {
    if (scheduled) { clear(timer); scheduled = false; }
    if (active) {
      await active;
      if (pending.size) return flush();
      return;
    }
    active = (async () => {
      while (pending.size) {
        const [key, entry] = pending.entries().next().value!;
        const result = await call(entry.op, entry.args);
        if (pending.get(key) === entry) pending.delete(key);
        options.onSaved?.(result, entry.args);
      }
    })();
    try { await active; } finally { active = undefined; }
  }

  return {
    bind(attempt: ReadingAttempt) {
      sequences.set(attempt.id, attempt.sequence || 0);
      current.set(`${attempt.sessionId}:${attempt.messageId}`, attempt.id);
      if (readingTerminal(attempt.status)) terminal.add(attempt.id);
    },
    event(value: ReadingEvent) {
      if (stopped || terminal.has(value.attemptId)) return false;
      if (value.messageId && current.get(`${value.sessionId}:${value.messageId}`) !== value.attemptId) return false;
      const ids = seen.get(value.attemptId) || new Set<string>();
      if (value.eventId && ids.has(value.eventId)) return false;
      const sequence = value.sequence ?? (sequences.get(value.attemptId) || 0) + 1;
      if (!Number.isSafeInteger(sequence) || sequence <= (sequences.get(value.attemptId) || 0)) return false;
      if (value.eventId) ids.add(value.eventId);
      seen.set(value.attemptId, ids);
      sequences.set(value.attemptId, sequence);
      const args = structuredClone({ ...value, sequence, eventId: value.eventId || `${value.attemptId}:${sequence}` });
      pending.set(`event:${value.attemptId}`, { op: "reading.event", args });
      if (readingTerminal(value.status)) {
        terminal.add(value.attemptId);
        void flush().catch((error) => options.onError?.(error));
      } else scheduleSave();
      return true;
    },
    saveDraft(value: { sessionId: string; draft: string; [key: string]: unknown }) {
      if (stopped) return;
      pending.set(`draft:${value.sessionId}`, { op: "reading.save", args: structuredClone(value) });
      scheduleSave();
    },
    async cancel(sessionId: string, attemptId: string, reason?: string) {
      // Lateness is blocked as soon as the user clicks Stop, including while saving takes time.
      terminal.add(attemptId);
      await flush();
      const args = { sessionId, attemptId, reason };
      const result = await call("reading.cancel", args);
      options.onSaved?.(result, args);
      return result;
    },
    flush,
    pending: () => pending.size,
    async close() {
      stopped = true;
      if (scheduled) { clear(timer); scheduled = false; }
      await flush();
    },
  };
}
