import type { Row } from "../../shared/api.ts";

export type HumanNoteConflict = {
  base: string;
  local: string;
  remote: string;
  revision: number;
};
export type ManagedNoteState = {
  loaded: boolean;
  note?: Row;
  draft: string;
  baseline: string;
  editVersion: number;
  dirty: boolean;
  saving: boolean;
  resolvingHuman: boolean;
  humanConflict?: HumanNoteConflict;
  mergeDrafts: Record<string, string>;
  history: Row[];
  recovery: string;
  error: string;
  backupError: string;
};
type Scope = { workspaceId: string; sessionId: string };
type Storage = {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
};
type Host = {
  call(op: string, args?: Row): Promise<any>;
  storage: Storage;
  onChange?(state: ManagedNoteState): void;
  onDirty?(dirty: boolean): void;
  onSaved?(result: Row, stillDirty: boolean): void;
  onError?(message: string): void;
};

export function managedNoteDraftKey(scope: Scope) {
  return `rwb.managed-note.v1:${encodeURIComponent(scope.workspaceId)}:${encodeURIComponent(scope.sessionId)}`;
}

function message(error: unknown) {
  return typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : "会话笔记处理失败";
}

export function sameManagedConflict(a: Row | undefined, b: Row | undefined) {
  return Boolean(
    a && b && ["base", "local", "incoming"].every((key) => a[key] === b[key]),
  );
}

/** The question label is a presentation of the saved block, never a neighbouring block. */
export function managedBlockQuestion(block: Row): string {
  const original = typeof block.baseContent === "string"
    ? block.baseContent
    : typeof block.content === "string" ? block.content : "";
  const question = typeof block.question === "string" && block.question.trim()
    ? block.question
    : original.match(/^\*\*问题\*\*[ \t]*\r?\n(?:[ \t]*\r?\n)+([\s\S]*?)(?=\r?\n(?:[ \t]*\r?\n)+\*\*回答（)/)?.[1] || "";
  return question.replace(/\s+/g, " ").trim();
}

/** Attempt order and text come from the journal; only the persisted message identity pairs them. */
export function managedBlockAttempts(block: Row, attempts: unknown): Row[] {
  if (typeof block.messageId !== "string" || !block.messageId || !Array.isArray(attempts)) return [];
  return attempts.filter((attempt): attempt is Row => Boolean(
    attempt && typeof attempt === "object" && attempt.messageId === block.messageId,
  ));
}

/** Only present the last complete Core audit separately; stored text stays untouched. */
export function managedBlockPresentation(block: Row): {
  before: string;
  audit?: string;
  after: string;
} {
  const content = typeof block.content === "string" ? block.content : "";
  const original = { before: content, after: "" };
  if (typeof block.baseContent !== "string" || content !== block.baseContent)
    return original;

  let marker: { start: number; end: number } | undefined;
  let fence: { character: string; length: number } | undefined;
  for (const line of content.matchAll(/^.*(?:\n|$)/gm)) {
    const text = line[0].replace(/\r?\n$/, "");
    const delimiter = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(text);
    if (fence) {
      if (delimiter && delimiter[1][0] === fence.character &&
        delimiter[1].length >= fence.length && /^[ \t]*$/.test(delimiter[2]))
        fence = undefined;
      continue;
    }
    if (delimiter) {
      fence = { character: delimiter[1][0], length: delimiter[1].length };
      continue;
    }
    if (/^\*\*生成配置与状态\*\*[ \t]*$/.test(text))
      marker = { start: line.index!, end: line.index! + line[0].length };
  }
  if (!marker) return original;

  const opening = /^(?:[ \t]*\r?\n)*```json[ \t]*\r?\n/.exec(content.slice(marker.end));
  if (!opening) return original;
  const jsonStart = marker.end + opening[0].length;
  const closing = /^```[ \t]*(?:\r?\n|$)/m.exec(content.slice(jsonStart));
  if (!closing) return original;
  try {
    JSON.parse(content.slice(jsonStart, jsonStart + closing.index));
  } catch {
    return original;
  }
  const end = jsonStart + closing.index + closing[0].length;
  return {
    before: content.slice(0, marker.start),
    audit: content.slice(marker.start, end),
    after: content.slice(end),
  };
}

export function managedConflicts(
  note?: Row,
): Array<{ key: string; title: string; conflict: Row }> {
  const result: Array<{ key: string; title: string; conflict: Row }> = [];
  if (note?.contentConflict && typeof note.contentConflict === "object")
    result.push({
      key: "document",
      title: "整篇会话笔记",
      conflict: note.contentConflict,
    });
  for (const block of note?.blocks || note?.managedBlocks || []) {
    if (block.conflict && typeof block.conflict === "object")
      result.push({
        key: block.id,
        title: managedBlockQuestion(block) ? `问答管理内容 · ${Array.from(managedBlockQuestion(block)).slice(0, 48).join("")}` : "问答管理内容",
        conflict: block.conflict,
      });
  }
  return result;
}

function validNote(result: Row): Row {
  const note = result?.note;
  if (
    !note ||
    typeof note.humanContent !== "string" ||
    !Number.isSafeInteger(note.revision)
  )
    throw Error("尚未读到完整的会话笔记，请稍后重试。");
  return structuredClone(note);
}

/** The component owns presentation; this controller owns draft and SQLite acknowledgement. */
export function createManagedNoteController(scope: Scope, host: Host) {
  const key = managedNoteDraftKey(scope);
  let state: ManagedNoteState = {
    loaded: false,
    draft: "",
    baseline: "",
    editVersion: 0,
    dirty: false,
    saving: false,
    resolvingHuman: false,
    mergeDrafts: {},
    history: [],
    recovery: "",
    error: "",
    backupError: "",
  };
  let disposed = false;
  let lastDirty: boolean | undefined;
  let initialCopy: Row | undefined;
  let pendingSave: { text: string; version: number } | undefined;
  let saving: Promise<boolean> | undefined;
  let resolving: Promise<boolean> | undefined;
  let unreadableCopyProtected = false;

  function notify() {
    state = {
      ...state,
      dirty:
        state.draft !== state.baseline ||
        Object.keys(state.mergeDrafts).length > 0,
    };
    if (disposed) return;
    host.onChange?.(state);
    if (lastDirty !== state.dirty) {
      lastDirty = state.dirty;
      host.onDirty?.(state.dirty);
    }
  }

  function fail(error: unknown) {
    state = { ...state, error: message(error) };
    if (!disposed) host.onError?.(state.error);
    notify();
  }

  function persist() {
    if (disposed) return true;
    if (!state.loaded) return true;
    if (unreadableCopyProtected) return false;
    try {
      if (
        state.draft === state.baseline &&
        !Object.keys(state.mergeDrafts).length &&
        !state.history.length
      )
        host.storage.removeItem(key);
      else
        host.storage.setItem(
          key,
          JSON.stringify({
            version: 1,
            ...scope,
            draft: state.draft,
            baseline: state.baseline,
            mergeDrafts: state.mergeDrafts,
            history: state.history,
            savedAt: new Date().toISOString(),
          }),
        );
      state = { ...state, backupError: "" };
      return true;
    } catch {
      state = {
        ...state,
        backupError: "草稿副本暂时无法保存，请及时保存人工补充。",
      };
      if (!disposed) host.onError?.(state.backupError);
      return false;
    }
  }

  let rawCopy: string | null = null;
  function retainUnreadable(raw: string) {
    try {
      const backupKey =
        host.storage.getItem(key + ":unreadable") === null
          ? key + ":unreadable"
          : key + ":unreadable:" + Date.now();
      host.storage.setItem(backupKey, raw);
    } catch {
      unreadableCopyProtected = true;
    }
  }
  try {
    const raw = (rawCopy = host.storage.getItem(key));
    if (raw) {
      const parsed = JSON.parse(raw);
      if (
        parsed.version === 1 &&
        parsed.workspaceId === scope.workspaceId &&
        parsed.sessionId === scope.sessionId &&
        typeof parsed.draft === "string" &&
        typeof parsed.baseline === "string"
      )
        initialCopy = parsed;
      else retainUnreadable(raw);
    }
  } catch {
    if (rawCopy) retainUnreadable(rawCopy);
    state.backupError = "草稿副本未能读取，数据库内容仍可读取。";
  }

  function applyNote(note: Row) {
    if (disposed || (state.note && note.revision < state.note.revision)) return;
    if (!state.loaded) {
      const draft = state.editVersion
        ? state.draft
        : (initialCopy?.draft ?? note.humanContent);
      const baseline = state.editVersion
        ? note.humanContent
        : (initialCopy?.baseline ?? note.humanContent);
      const merges =
        initialCopy?.mergeDrafts && typeof initialCopy.mergeDrafts === "object"
          ? (Object.fromEntries(
              Object.entries(initialCopy.mergeDrafts).filter(
                ([, value]) => typeof value === "string",
              ),
            ) as Record<string, string>)
          : {};
      state = {
        ...state,
        loaded: true,
        note,
        draft,
        baseline,
        mergeDrafts: merges,
        history: Array.isArray(initialCopy?.history) ? initialCopy.history : [],
        recovery:
          initialCopy && draft !== note.humanContent
            ? "已恢复上次尚未保存的人工草稿。"
            : "",
      };
    } else state = { ...state, note };
    if (note.humanContent === state.baseline)
      state = { ...state, humanConflict: undefined };
    else if (
      note.humanContent === state.draft ||
      pendingSave?.text === note.humanContent
    ) {
      state = {
        ...state,
        baseline: note.humanContent,
        humanConflict: undefined,
      };
    } else if (state.draft === state.baseline) {
      state = {
        ...state,
        draft: note.humanContent,
        baseline: note.humanContent,
        humanConflict: undefined,
      };
    } else
      state = {
        ...state,
        humanConflict: {
          base: state.baseline,
          local: state.draft,
          remote: note.humanContent,
          revision: note.revision,
        },
      };
    persist();
    notify();
  }

  async function readLatest() {
    const result = await host.call("reading.get", {
      sessionId: scope.sessionId,
    });
    const note = validNote(result);
    if (note.sessionId && note.sessionId !== scope.sessionId)
      throw Error("读回的笔记不属于当前会话，未替换当前草稿。");
    applyNote(note);
    return {
      ...result,
      note:
        state.note && state.note.revision > note.revision ? state.note : note,
    };
  }

  function saved(result: Row) {
    if (disposed) return;
    applyNote(validNote(result));
    if (result.projection?.status && state.note)
      state = {
        ...state,
        note: { ...state.note, projectionStatus: result.projection.status },
      };
    persist();
    notify();
    if (!disposed) host.onSaved?.(result, state.dirty);
  }

  async function saveHuman(): Promise<boolean> {
    if (saving) return saving;
    if (disposed || !state.loaded) return false;
    if (state.draft === state.baseline) return true;
    state = { ...state, saving: true, error: "" };
    notify();
    saving = (async () => {
      try {
        for (let retry = 0; retry < 2; retry++) {
          const latest = await readLatest();
          if (disposed) return false;
          if (state.humanConflict) {
            fail("其他窗口已修改人工补充，双方草稿已保留，请选择处理方式。");
            return false;
          }
          if (state.draft === state.baseline) return true;
          pendingSave = { text: state.draft, version: state.editVersion };
          try {
            const result = await host.call("reading.note.update", {
              sessionId: scope.sessionId,
              humanContent: pendingSave.text,
              expectedRevision: latest.note.revision,
              ...(typeof latest.note.updatedAt === "string"
                ? { expectedUpdatedAt: latest.note.updatedAt }
                : {}),
            });
            if (validNote(result).humanContent !== pendingSave.text)
              throw Error("人工补充的保存结果未确认，草稿已保留。");
            saved(result);
            return true;
          } catch (error) {
            const attempted = pendingSave;
            const after = await readLatest().catch(() => undefined);
            if (
              after &&
              attempted &&
              after.note.humanContent === attempted.text
            ) {
              saved(after);
              return true;
            }
            pendingSave = undefined;
            if (
              retry === 0 &&
              after &&
              !state.humanConflict &&
              /其他窗口|更新此笔记/.test(message(error))
            )
              continue;
            fail(error);
            return false;
          }
        }
        return false;
      } catch (error) {
        fail(error);
        return false;
      } finally {
        pendingSave = undefined;
        state = { ...state, saving: false };
        persist();
        notify();
      }
    })();
    try {
      return await saving;
    } finally {
      saving = undefined;
    }
  }

  async function flush() {
    if (resolving && !(await resolving)) return false;
    if (!state.loaded) return !state.dirty;
    while (state.draft !== state.baseline) {
      if (!(await saveHuman())) return false;
    }
    if (Object.keys(state.mergeDrafts).length) {
      fail(
        "合并草稿尚未确认，内容已保留；请保存合并或将草稿加入人工补充后再切换。",
      );
      return false;
    }
    return true;
  }

  function archive(record: Row) {
    state = {
      ...state,
      history: [
        ...state.history,
        { ...record, savedAt: new Date().toISOString() },
      ],
    };
    return persist();
  }

  return {
    snapshot: () => state,
    async refresh() {
      try {
        await readLatest();
        return true;
      } catch (error) {
        if (!disposed) fail(error);
        return false;
      }
    },
    edit(value: string) {
      if (disposed) return;
      state = {
        ...state,
        draft: value,
        editVersion: state.editVersion + 1,
        error: "",
        humanConflict: state.humanConflict
          ? { ...state.humanConflict, local: value }
          : undefined,
      };
      persist();
      notify();
    },
    setMerge(key: string, content: string) {
      if (disposed) return;
      state = {
        ...state,
        mergeDrafts: { ...state.mergeDrafts, [key]: content },
        error: "",
      };
      persist();
      notify();
    },
    keepMergeAsHuman(key: string) {
      if (disposed) return;
      const content = state.mergeDrafts[key];
      if (content === undefined) return;
      const merges = { ...state.mergeDrafts };
      delete merges[key];
      const draft = state.draft + (state.draft.trim() ? "\n\n" : "") + content;
      state = {
        ...state,
        mergeDrafts: merges,
        draft,
        humanConflict: state.humanConflict
          ? { ...state.humanConflict, local: draft }
          : undefined,
        editVersion: state.editVersion + 1,
        error: "",
      };
      persist();
      notify();
    },
    closeMerge(key: string) {
      if (disposed) return;
      if (
        !archive({ kind: "merge-draft", key, content: state.mergeDrafts[key] })
      ) {
        notify();
        return;
      }
      const merges = { ...state.mergeDrafts };
      delete merges[key];
      state = { ...state, mergeDrafts: merges };
      persist();
      notify();
    },
    resolveHuman(choice: "local" | "remote" | "merge", merged?: string) {
      if (resolving) return resolving;
      const work = (async () => {
        const preview = state.humanConflict;
        if (!preview) return false;
        state = { ...state, resolvingHuman: true, error: "" };
        notify();
        try {
          const latest = await readLatest();
          if (disposed) return false;
          if (latest.note.humanContent !== preview.remote) {
            fail("另一窗口又更新了人工补充，请核对新版本后重新选择。");
            return false;
          }
          if (
            !archive({
              kind: "human-conflict",
              ...preview,
              resolution: choice,
              merged,
              mergeDraft: state.mergeDrafts.human,
            })
          ) {
            notify();
            return false;
          }
          const merges = { ...state.mergeDrafts };
          delete merges.human;
          state = {
            ...state,
            mergeDrafts: merges,
            baseline: preview.remote,
            draft:
              choice === "remote"
                ? preview.remote
                : choice === "merge"
                  ? (merged ?? preview.local)
                  : preview.local,
            humanConflict: undefined,
            editVersion: state.editVersion + 1,
          };
          persist();
          notify();
          if (choice === "remote") {
            if (!disposed) host.onSaved?.(latest, state.dirty);
            return true;
          }
          return await saveHuman();
        } catch (error) {
          fail(error);
          return false;
        } finally {
          state = { ...state, resolvingHuman: false };
          notify();
        }
      })();
      resolving = work;
      return work.finally(() => {
        if (resolving === work) resolving = undefined;
      });
    },
    resolveManaged(
      key: string,
      preview: Row,
      resolution: "local" | "incoming" | "merge",
      content?: string,
    ) {
      if (resolving) return resolving;
      const work = (async () => {
        if (!(await saveHuman())) return false;
        if (disposed) return false;
        state = { ...state, saving: true, error: "" };
        notify();
        try {
          const latest = await readLatest();
          if (disposed) return false;
          const conflict = managedConflicts(latest.note).find(
            (item) => item.key === key,
          )?.conflict;
          if (!sameManagedConflict(preview, conflict)) {
            fail("管理内容已有新版本，合并草稿已保留，请核对后重新选择。");
            return false;
          }
          const result = await host.call("reading.note.update", {
            sessionId: scope.sessionId,
            expectedRevision: latest.note.revision,
            ...(typeof latest.note.updatedAt === "string"
              ? { expectedUpdatedAt: latest.note.updatedAt }
              : {}),
            ...(key === "document" ? {} : { blockId: key }),
            resolution,
            ...(resolution === "merge" ? { content } : {}),
          });
          if (disposed) return true;
          archive({
            kind: "managed-conflict",
            key,
            ...preview,
            resolution,
            content,
          });
          const merges = { ...state.mergeDrafts };
          delete merges[key];
          state = { ...state, mergeDrafts: merges };
          saved(result);
          return true;
        } catch (error) {
          fail(error);
          return false;
        } finally {
          state = { ...state, saving: false };
          persist();
          notify();
        }
      })();
      resolving = work;
      return work.finally(() => {
        if (resolving === work) resolving = undefined;
      });
    },
    save: saveHuman,
    preserveDraft() { const preserved = persist(); notify(); return preserved; },
    flush,
    dispose() {
      persist();
      disposed = true;
    },
  };
}
