import type { Row } from "../shared/api.ts";

export const readingSessionFieldNames = [
  "draft",
  "scope",
  "readerState",
  "title",
  "providerThreadId",
  "providerConversation",
  "historyReplayRequired",
] as const;
export type ReadingSessionField = (typeof readingSessionFieldNames)[number];
export type ReadingSessionFieldsConflict = {
  sessionId: string;
  baseline: Row;
  local: Row;
  remote: Row;
  fields: ReadingSessionField[];
  revision: number;
};
export type ReadingFieldsSaveResult =
  | { saved: true; session: Row; unchanged?: boolean }
  | { saved: false; session: Row; conflict: ReadingSessionFieldsConflict };
type Call = (op: string, args?: Row) => Promise<Row>;

function ordered(value: any): any {
  if (Array.isArray(value)) return value.map(ordered);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, ordered(value[key])]),
    );
  return value;
}
function same(a: any, b: any) {
  if (a === undefined || b === undefined) return a === b;
  return (
    JSON.stringify(ordered(JSON.parse(JSON.stringify(a)))) ===
    JSON.stringify(ordered(JSON.parse(JSON.stringify(b))))
  );
}
function cleanFields(fields: Row): Row {
  const entries = Object.entries(fields).filter(
    ([, value]) => value !== undefined,
  );
  for (const [name] of entries)
    if (!(readingSessionFieldNames as readonly string[]).includes(name))
      throw Error(`阅读草稿：不支持保存字段 ${name}`);
  return structuredClone(Object.fromEntries(entries));
}

export function changedReadingSessionFields(baseline: Row, fields: Row) {
  return Object.fromEntries(Object.entries(cleanFields(fields)).filter(([key, value]) => !same(baseline[key], value)));
}
export { same as equalReadingSessionValue };
function pick(row: Row, keys: string[]) {
  return Object.fromEntries(keys.map((key) => [key, row[key]]));
}
function sessionFrom(result: Row, sessionId: string) {
  if (
    !result?.session ||
    result.session.id !== sessionId ||
    !Number.isSafeInteger(result.session.revision)
  )
    throw Error("阅读草稿：未读到当前会话的有效修订，未覆盖其他会话。");
  return structuredClone(result.session);
}
function fieldConflict(
  sessionId: string,
  baseline: Row,
  fields: Row,
  latest: Row,
): ReadingSessionFieldsConflict | undefined {
  const keys = Object.keys(fields);
  const changed = keys.filter(
    (key) =>
      !same(latest[key], fields[key]) && !same(latest[key], baseline[key]),
  );
  if (!changed.length) return;
  return {
    sessionId,
    baseline: pick(baseline, keys),
    local: structuredClone(fields),
    remote: pick(latest, keys),
    fields: changed as ReadingSessionField[],
    revision: latest.revision,
  };
}
function revisionConflict(error: unknown) {
  const value = error as { code?: string; message?: string };
  return (
    value?.code === "session_revision_conflict" ||
    value?.code === "revision_conflict" ||
    /其他窗口已更新该会话|会话修订.*冲突|revision conflict|session.*revision.*conflict/i.test(
      typeof error === "string" ? error : value?.message || "",
    )
  );
}

/** Compares only requested fields. Metadata-only revisions do not discard the user's draft. */
export async function saveReadingSessionFields(
  call: Call,
  request: { sessionId: string; baseline: Row; fields: Row },
): Promise<ReadingFieldsSaveResult> {
  const { sessionId } = request;
  if (!sessionId || (request.baseline.id && request.baseline.id !== sessionId))
    throw Error("阅读草稿：保存对象与编辑基线不一致。");
  const baseline = structuredClone(request.baseline),
    fields = cleanFields(request.fields);
  const read = async () =>
    sessionFrom(await call("reading.get", { sessionId }), sessionId);
  let latest = await read();
  for (let attempt = 0; attempt < 2; attempt++) {
    const conflict = fieldConflict(sessionId, baseline, fields, latest);
    if (conflict) return { saved: false, session: latest, conflict };
    if (Object.keys(fields).every((key) => same(latest[key], fields[key])))
      return { saved: true, session: latest, unchanged: true };
    try {
      const session = sessionFrom(
        await call("reading.save", {
          sessionId,
          expectedRevision: latest.revision,
          ...fields,
        }),
        sessionId,
      );
      if (!Object.keys(fields).every((key) => same(session[key], fields[key])))
        throw Error("阅读草稿：服务没有确认全部待保存字段，原草稿仍保留。");
      return { saved: true, session };
    } catch (error) {
      if (!revisionConflict(error)) throw error;
      latest = await read();
      if (attempt === 1) {
        const conflict = fieldConflict(sessionId, baseline, fields, latest);
        if (conflict) return { saved: false, session: latest, conflict };
        if (Object.keys(fields).every((key) => same(latest[key], fields[key])))
          return { saved: true, session: latest, unchanged: true };
        throw error;
      }
    }
  }
  throw Error("阅读草稿：保存尚未确认。");
}

export type ReadingDraftScope = { workspaceId: string; sessionId: string };
export type ReadingDraftStorage = {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
};
export type ReadingDraftBackup = ReadingDraftScope & {
  formatVersion: 1;
  packetId: string;
  version: number;
  baseline: Row;
  fields: Row;
  savedAt: string;
  conflict?: ReadingSessionFieldsConflict;
};
export type ReadingDraftBackupRead =
  | { state: "missing" }
  | { state: "ready"; backup: ReadingDraftBackup }
  | { state: "damaged"; preservedKey: string };
export type ReadingDraftBackupWrite =
  | { written: true; backup: ReadingDraftBackup; unchanged?: boolean }
  | {
      written: false;
      current: ReadingDraftBackup;
      incoming: ReadingDraftBackup;
      preservedKey: string;
    };

export function readingDraftBackupKey(scope: ReadingDraftScope) {
  if (
    typeof scope.workspaceId !== "string" ||
    !scope.workspaceId ||
    typeof scope.sessionId !== "string" ||
    !scope.sessionId
  )
    throw Error("阅读草稿副本：缺少工作区或会话身份。");
  return `${readingDraftWorkspacePrefix(scope.workspaceId)}${encodeURIComponent(scope.sessionId)}`;
}
export function readingDraftWorkspacePrefix(workspaceId: string) {
  if (!workspaceId) throw Error("阅读草稿副本：缺少工作区身份。");
  return `rwb.reading.draft.v1:${encodeURIComponent(workspaceId)}:`;
}
function parseBackup(
  raw: string,
  scope: ReadingDraftScope,
): ReadingDraftBackup | undefined {
  try {
    const value = JSON.parse(raw);
    if (
      value.formatVersion !== 1 ||
      value.workspaceId !== scope.workspaceId ||
      value.sessionId !== scope.sessionId ||
      !value.packetId ||
      typeof value.packetId !== "string" ||
      !Number.isSafeInteger(value.version) ||
      value.version < 1 ||
      !value.baseline ||
      Array.isArray(value.baseline) ||
      typeof value.baseline !== "object" ||
      !value.fields ||
      Array.isArray(value.fields) ||
      typeof value.fields !== "object" ||
      typeof value.savedAt !== "string"
    )
      return;
    if (value.baseline.id && value.baseline.id !== scope.sessionId) return;
    if (
      value.conflict &&
      (value.conflict.sessionId !== scope.sessionId ||
        !Number.isSafeInteger(value.conflict.revision) ||
        !Array.isArray(value.conflict.fields) ||
        !value.conflict.fields.every((field: string) =>
          (readingSessionFieldNames as readonly string[]).includes(field),
        ) ||
        !["baseline", "local", "remote"].every(
          (field) =>
            value.conflict[field] &&
            typeof value.conflict[field] === "object" &&
            !Array.isArray(value.conflict[field]),
        ))
    )
      return;
    cleanFields(value.fields);
    return value;
  } catch {
    return;
  }
}
function preserve(
  storage: ReadingDraftStorage,
  key: string,
  raw: string,
  kind: string,
) {
  const base = `${key}:preserved:${kind}`,
    previous = storage.getItem(base);
  if (previous === raw) return base;
  if (previous !== null)
    storage.setItem(
      `${base}:${Date.now()}:${Math.random().toString(16).slice(2)}`,
      previous,
    );
  storage.setItem(base, raw);
  return base;
}

export function readReadingDraftBackup(
  storage: ReadingDraftStorage,
  scope: ReadingDraftScope,
): ReadingDraftBackupRead {
  const key = readingDraftBackupKey(scope),
    raw = storage.getItem(key);
  if (raw === null) return { state: "missing" };
  const backup = parseBackup(raw, scope);
  if (backup) return { state: "ready", backup };
  return {
    state: "damaged",
    preservedKey: preserve(storage, key, raw, "damaged"),
  };
}

export function writeReadingDraftBackup(
  storage: ReadingDraftStorage,
  incoming: ReadingDraftBackup,
): ReadingDraftBackupWrite {
  const key = readingDraftBackupKey(incoming);
  const normalized = {
    ...structuredClone(incoming),
    fields: cleanFields(incoming.fields),
  };
  if (!parseBackup(JSON.stringify(normalized), incoming))
    throw Error("阅读草稿副本：输入副本格式无效。");
  const raw = storage.getItem(key),
    current = raw === null ? undefined : parseBackup(raw, incoming);
  if (raw !== null && !current) preserve(storage, key, raw, "damaged");
  if (current) {
    const keys = Object.keys(normalized.fields);
    const identical =
      current.packetId === normalized.packetId &&
      current.version === normalized.version &&
      same(current.fields, normalized.fields) &&
      same(pick(current.baseline, keys), pick(normalized.baseline, keys)) &&
      same(current.conflict, normalized.conflict);
    if (identical) return { written: true, backup: current, unchanged: true };
    if (current.version >= normalized.version)
      return {
        written: false,
        current,
        incoming: normalized,
        preservedKey: preserve(
          storage,
          key,
          JSON.stringify(normalized),
          "incoming-conflict",
        ),
      };
    if (current.conflict) preserve(storage, key, raw!, "resolved-conflict");
  }
  storage.setItem(key, JSON.stringify(normalized));
  return { written: true, backup: normalized };
}

/** Acknowledgement of one packet never clears a newer packet or another workspace's draft. */
export function clearReadingDraftBackup(
  storage: ReadingDraftStorage,
  scope: ReadingDraftScope,
  confirmation: { packetId: string; version: number; fields?: Row },
) {
  const key = readingDraftBackupKey(scope),
    raw = storage.getItem(key);
  if (raw === null) return false;
  const current = parseBackup(raw, scope);
  if (!current) {
    preserve(storage, key, raw, "damaged");
    return false;
  }
  if (
    current.packetId !== confirmation.packetId ||
    current.version !== confirmation.version ||
    (confirmation.fields &&
      !same(current.fields, cleanFields(confirmation.fields)))
  )
    return false;
  if (current.conflict) preserve(storage, key, raw, "resolved-conflict");
  storage.removeItem(key);
  return true;
}
