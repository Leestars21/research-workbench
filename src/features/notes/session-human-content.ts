import type { Row } from "../../shared/api.ts";
import type { ManagedNoteState } from "./managed-session-note.ts";

export type HumanNoteCall = (op: string, args?: Row) => Promise<any>;
export type HumanAppendOptions = { isActive?: () => boolean };
export type SessionHumanAppend = (text: string) => Promise<Row>;

export class SessionHumanAppendError extends Error {
  code: "inactive" | "conflict" | "unconfirmed";

  constructor(message: string, code: SessionHumanAppendError["code"]) {
    super(message);
    this.name = "SessionHumanAppendError";
    this.code = code;
  }
}

function assertActive(options: HumanAppendOptions) {
  if (options.isActive && !options.isActive())
    throw new SessionHumanAppendError(
      "人工补充：会话或工作区已切换，未继续写入。",
      "inactive",
    );
}

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function insideFence(content: string) {
  let fence: { character: string; length: number } | undefined;
  for (const line of content.split("\n")) {
    const delimiter = /^ {0,3}(\x60{3,}|~{3,})(.*)$/.exec(line);
    if (!delimiter) continue;
    if (!fence) {
      fence = { character: delimiter[1][0], length: delimiter[1].length };
    } else if (
      delimiter[1][0] === fence.character &&
      delimiter[1].length >= fence.length &&
      /^[ \t]*$/.test(delimiter[2])
    ) {
      fence = undefined;
    }
  }
  return Boolean(fence);
}

/** Compare complete Markdown excerpts, never a short thought inside a sentence. */
export function containsSessionExcerpt(content: string, excerpt: string) {
  const text = excerpt.replace(/\r\n/g, "\n").replace(/^\n+|\n+$/g, "");
  if (!text.trim()) return false;
  const normalized = content.replace(/\r\n/g, "\n");
  let from = 0;
  for (;;) {
    const at = normalized.indexOf(text, from);
    if (at < 0) return false;
    const before = normalized.slice(0, at);
    const after = normalized.slice(at + text.length);
    const startsParagraph =
      at === 0 || /^(?:[ \t]*\n)+$/.test(before) || /\n[ \t]*\n$/.test(before);
    const endsParagraph =
      !after || /^(?:\n[ \t]*)+$/.test(after) || /^\n[ \t]*\n/.test(after);
    if (startsParagraph && endsParagraph && !insideFence(before)) return true;
    from = at + 1;
  }
}

/** Keep existing and incoming bytes, including equations, links and page labels. */
export function appendSessionExcerpt(content: string, excerpt: string) {
  if (!excerpt.trim() || containsSessionExcerpt(content, excerpt)) return content;
  const newline = content.includes("\r\n") ? "\r\n" : "\n";
  const separator = !content
    ? ""
    : content.endsWith(newline + newline)
      ? ""
      : content.endsWith(newline)
        ? newline
        : newline + newline;
  return content + separator + excerpt;
}

function noteFrom(result: Row, sessionId: string) {
  const note = result?.note;
  if (
    !note ||
    typeof note.humanContent !== "string" ||
    !Number.isSafeInteger(note.revision) ||
    note.revision < 0
  )
    throw new SessionHumanAppendError(
      "尚未读到完整的会话人工补充，摘录已保留，请稍后重试。",
      "unconfirmed",
    );
  if (note.sessionId && note.sessionId !== sessionId)
    throw new SessionHumanAppendError(
      "读回的笔记不属于当前会话，未追加摘录。",
      "inactive",
    );
  return note;
}

function savedRead(result: Row, deduplicated: boolean) {
  return {
    ...result,
    localSaved: true,
    humanAppendSaved: true,
    deduplicated,
  };
}

const appendQueues = new WeakMap<HumanNoteCall, Map<string, Promise<void>>>();

/** A closed editor reads the latest human baseline and always writes with CAS. */
export function appendSessionHumanContent(
  call: HumanNoteCall,
  sessionId: string,
  text: string,
  options: HumanAppendOptions = {},
): Promise<Row> {
  let queues = appendQueues.get(call);
  if (!queues) {
    queues = new Map();
    appendQueues.set(call, queues);
  }
  const previous = queues.get(sessionId) || Promise.resolve();
  const operation = previous.catch(() => undefined).then(async () => {
    assertActive(options);
    if (!sessionId || !text.trim())
      throw new Error("请先写下要保存的想法或摘录。");
    const read = async () => {
      assertActive(options);
      const result = await call("reading.get", { sessionId });
      assertActive(options);
      noteFrom(result, sessionId);
      return result as Row;
    };
    let latest = await read();
    for (let retry = 0; retry < 2; retry++) {
      const note = noteFrom(latest, sessionId);
      const before = note.humanContent;
      const desired = appendSessionExcerpt(before, text);
      if (desired === before) return savedRead(latest, true);
      assertActive(options);
      try {
        const result = await call("reading.note.update", {
          sessionId,
          humanContent: desired,
          expectedRevision: note.revision,
          ...(typeof note.updatedAt === "string"
            ? { expectedUpdatedAt: note.updatedAt }
            : {}),
        });
        assertActive(options);
        if (noteFrom(result, sessionId).humanContent !== desired)
          throw new Error("人工补充的保存回执与内容不一致。");
        return savedRead(result, false);
      } catch (error) {
        assertActive(options);
        const after = await read().catch((readError) => {
          if (readError instanceof SessionHumanAppendError &&
            readError.code === "inactive") throw readError;
          return undefined;
        });
        assertActive(options);
        if (after && containsSessionExcerpt(after.note.humanContent, text))
          return { ...savedRead(after, false), verifiedByReadBack: true };
        if (after && after.note.humanContent !== before)
          throw new SessionHumanAppendError(
            "另一窗口已修改人工补充，想法已保留；请打开会话笔记核对后再保存。",
            "conflict",
          );
        if (
          retry === 0 &&
          after &&
          after.note.revision > note.revision &&
          /其他窗口或生成已更新此笔记/.test(errorMessage(error))
        ) {
          latest = after;
          continue;
        }
        throw new SessionHumanAppendError(
          "人工补充保存尚未确认，草稿已保留。请先刷新会话笔记核对，再重试。",
          "unconfirmed",
        );
      }
    }
    throw new SessionHumanAppendError(
      "笔记仍在更新，想法已保留，请稍后重试。",
      "conflict",
    );
  });
  const completion = operation.then(() => undefined, () => undefined);
  queues.set(sessionId, completion);
  void completion.then(() => {
    if (queues?.get(sessionId) === completion) queues.delete(sessionId);
  });
  return operation;
}

type HumanEditorController = {
  snapshot(): ManagedNoteState;
  refresh(): Promise<boolean>;
  edit(value: string): void;
  flush(): Promise<boolean>;
};
export type ManagedSessionHumanAppender = SessionHumanAppend & {
  flush(): Promise<boolean>;
};

/** An open editor owns the entire append, including any unsaved human draft. */
export function createManagedSessionHumanAppender(
  controller: HumanEditorController,
  options: HumanAppendOptions = {},
): ManagedSessionHumanAppender {
  let tail = Promise.resolve();
  const pending = new Set<Promise<Row>>();
  const append: SessionHumanAppend = (text) => {
    const operation = tail.catch(() => undefined).then(async () => {
      assertActive(options);
      if (!text.trim()) throw new Error("请先写下要保存的想法或摘录。");
      if (!controller.snapshot().loaded) {
        const loaded = await controller.refresh();
        assertActive(options);
        if (!loaded)
          throw new Error(controller.snapshot().error || "会话笔记尚未读到。");
      }
      assertActive(options);
      const flushed = await controller.flush();
      assertActive(options);
      if (!flushed)
        throw new SessionHumanAppendError(
          controller.snapshot().error || "当前人工草稿未能保存，摘录已保留。",
          "conflict",
        );
      assertActive(options);
      const refreshed = await controller.refresh();
      assertActive(options);
      if (!refreshed)
        throw new SessionHumanAppendError(
          controller.snapshot().error || "无法核对人工补充，摘录已保留。",
          "unconfirmed",
        );
      assertActive(options);
      const current = controller.snapshot();
      if (current.humanConflict || current.draft !== current.baseline)
        throw new SessionHumanAppendError(
          "人工补充有未处理的新版本，双方草稿与摘录已保留。",
          "conflict",
        );
      const desired = appendSessionExcerpt(current.draft, text);
      if (desired === current.draft)
        return savedRead({ note: structuredClone(current.note) }, true);
      assertActive(options);
      controller.edit(desired);
      const appended = await controller.flush();
      assertActive(options);
      if (!appended)
        throw new SessionHumanAppendError(
          controller.snapshot().error || "摘录尚未保存，完整人工草稿已保留。",
          "unconfirmed",
        );
      assertActive(options);
      const saved = controller.snapshot();
      if (!containsSessionExcerpt(saved.baseline, text))
        throw new SessionHumanAppendError(
          "人工补充已变化，请先在会话笔记核对摘录，草稿已保留。",
          "unconfirmed",
        );
      return savedRead({
        note: structuredClone(saved.note),
        ...(saved.note?.projectionStatus
          ? { projection: { status: saved.note.projectionStatus } }
          : {}),
      }, false);
    });
    tail = operation.then(() => undefined, () => undefined);
    pending.add(operation);
    void operation.then(
      () => pending.delete(operation),
      () => pending.delete(operation),
    );
    return operation;
  };
  return Object.assign(append, {
    async flush() {
      for (;;) {
        if (options.isActive && !options.isActive()) return false;
        if (pending.size) {
          const results = await Promise.allSettled([...pending]);
          if (results.some((result) => result.status === "rejected")) return false;
        }
        if (options.isActive && !options.isActive()) return false;
        const before = tail;
        if (!(await controller.flush())) return false;
        if (options.isActive && !options.isActive()) return false;
        if (!pending.size && before === tail) return true;
      }
    },
  });
}
