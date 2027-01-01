import type { Row } from "../shared/api.ts";
import type { ReadingAttemptStatus } from "../shared/contracts.ts";
import { finishAgentStreamActivity, sanitizeAgentStreamActivity, type AgentStreamActivityState } from "../features/agents/agent-stream-activity.ts";
import {
  changedReadingSessionFields, equalReadingSessionValue, readingSessionFieldNames,
  saveReadingSessionFields, readingDraftBackupKey, readingDraftWorkspacePrefix,
  readReadingDraftBackup, writeReadingDraftBackup, clearReadingDraftBackup,
  type ReadingDraftBackup, type ReadingDraftStorage, type ReadingSessionFieldsConflict,
} from "./reading-draft.ts";

export const readingHeader = {
  idle: ["尚未开始", "尚未开始会话"],
  pending: ["会话待保存", "新修改待保存"],
  generating: ["生成中", "生成中"],
  warning: ["保存曾失败", "生成期间保存曾失败，请保留当前窗口，等待最终保存确认"],
  failed: ["会话保存失败", "保存失败，内容仍在当前窗口，请重试保存"],
  unconfirmed: ["保存未确认", "本地记录与当前回答不一致，请先复制回答，再核对历史记录"],
  conflict: ["会话草稿冲突", "草稿冲突待处理 · 副本已保存"],
  saved: ["会话已保存", "会话与输入已保存"],
} as const;

export type ReadingSaveState = {
  header?: keyof typeof readingHeader;
  session?: Row;
  saving: boolean;
  saved: boolean;
  error?: string;
  projection?: Row;
  savedAt?: string;
  draftConflict?: ReadingSessionFieldsConflict & { id: string; version: number };
  draftBackups?: ReadingDraftBackup[];
  backupWarning?: string;
};
export type ReadingSaveConfirmation = {
  confirmed: boolean;
  sessionId: string;
  attemptId?: string;
  sequence?: number;
  currentAttempt?: boolean;
  error?: string;
};
type Packet = Row & { sessionId: string; attemptId: string; sequence: number; text: string; status: ReadingAttemptStatus };
type DraftPacket = ReadingDraftBackup & { text: string; defaults: Row };
type Stream = {
  confirmed?: number;
  writeFailed?: boolean;
  unconfirmed?: boolean;
  receiptFailed?: boolean;
  receiptUnconfirmed?: boolean;
  receiptCurrent?: boolean;
  sessionId: string; messageId: string; sequence: number; text: string; status: ReadingAttemptStatus; generation?: Row; streamActivity?: AgentStreamActivityState; providerBaseline: Row; pending?: Packet; timer?: ReturnType<typeof setTimeout> };
type ReceiptPacket = { sessionId: string; attemptId: string; receipt: Row; generation?: Row; contextRecord?: Row };
const terminal = new Set<ReadingAttemptStatus>(["completed", "failed", "cancelled", "interrupted", "superseded"]);

/** Serializes the desktop's journal writes; the UI snapshot is only a layout cache. */
export function createReadingStore(deps: {
  call(op: string, args?: Row): Promise<Row>;
  changed(state: ReadingSaveState): void;
  restored(detail: Row): void;
  newId?: () => string;
  intervalMs?: number;
  workspaceId?: () => string;
  storage?: ReadingDraftStorage & { keys(): string[] };
}) {
  const newId = deps.newId || (() => crypto.randomUUID());
  const interval = deps.intervalMs ?? 750;
  const writerId = newId();
  const baselines = new Map<string, Row>();
  const inheritedBackups = new Map<string, ReadingDraftBackup[]>();
  let draftVersion = 0;
  let creatingId = "";
  let viewGeneration = 0;
  let state: ReadingSaveState = { saving: false, saved: true };
  let details: Row = {};
  let chain = Promise.resolve();
  let creating: Promise<Row> | undefined;
  let draft: DraftPacket | undefined;
  let draftTimer: ReturnType<typeof setTimeout> | undefined;
  const streams = new Map<string, Stream>();
  const receipts = new Map<string, ReceiptPacket>();
  // Display only. A packet leaves pending before its serialized write even starts.
  const latestAttempt = new Map<string, string>();
  const writingDrafts = new Set<DraftPacket>();
  let draftFailed = false;
  function headerFor(view: ReadingSaveState): keyof typeof readingHeader {
    if (view.draftConflict) return "conflict";
    const id = view.session?.id;
    if (!id) {
      if (draftFailed || view.error && (draft || creatingId)) return "failed";
      return draft || view.saving && creatingId ? "pending" : "idle";
    }
    const operation = latestAttempt.get(id);
    const stream = operation ? streams.get(operation) : undefined;
    if (draftFailed || stream?.receiptFailed) return "failed";
    if (stream?.receiptUnconfirmed) return "unconfirmed";
    if (stream && !terminal.has(stream.status)) return stream.writeFailed ? "warning" : "generating";
    if (stream?.unconfirmed) return "unconfirmed";
    if (stream?.writeFailed) return "failed";
    if (draft || writingDrafts.size || (view.draftBackups?.length || 0) > 1 ||
        (operation && receipts.has(operation)) || (stream && stream.confirmed !== stream.sequence)) return "pending";
    return "saved";
  }
  let resolutionRequest: { args: Row; packet: DraftPacket } | undefined;
  let resolving: Promise<Row | undefined> | undefined;
  function packetStorage(packet: ReadingDraftBackup): ReadingDraftStorage | undefined {
    const storage = deps.storage;
    if (!storage) return;
    const suffix = `:packet:${encodeURIComponent(packet.packetId)}:${packet.version}`;
    return { getItem: key => storage.getItem(key + suffix), setItem: (key, value) => storage.setItem(key + suffix, value), removeItem: key => storage.removeItem(key + suffix) };
  }
  function backup(packet: ReadingDraftBackup) {
    const storage = packetStorage(packet);
    if (!storage) return;
    try {
      const result = writeReadingDraftBackup(storage, packet);
      if (result.written) {
        const prefix = `${readingDraftBackupKey(packet)}:packet:${encodeURIComponent(packet.packetId)}:`;
        for (const key of deps.storage!.keys().filter(key => key.startsWith(prefix))) {
          const version = Number(key.slice(prefix.length));
          if (Number.isSafeInteger(version) && version < packet.version) deps.storage!.removeItem(key);
        }
      }
    }
    catch (error) { change({ backupWarning: "本机草稿副本暂未更新，正在继续保存到数据库。" + String(error) }); }
  }
  function clearBackup(packet: ReadingDraftBackup) {
    const storage = packetStorage(packet);
    if (!storage) return;
    try { clearReadingDraftBackup(storage, packet, { packetId: packet.packetId, version: packet.version, fields: packet.fields }); }
    catch (error) { change({ backupWarning: "数据库已保存，本机草稿副本清理待重试。" + String(error) }); }
  }
  function clearInherited(sessionId: string) {
    for (const value of inheritedBackups.get(sessionId) || []) clearBackup(value);
    inheritedBackups.delete(sessionId);
  }
  function localBackups(sessionId?: string): ReadingDraftBackup[] {
    if (!deps.storage) return [];
    const workspaceId = deps.workspaceId?.() || "default";
    const prefix = sessionId ? readingDraftBackupKey({ workspaceId, sessionId }) + ":packet:" : readingDraftWorkspacePrefix(workspaceId);
    const result: ReadingDraftBackup[] = [];
    for (const key of deps.storage.keys().filter(key => key.startsWith(prefix) && /:packet:[^:]+:\d+$/.test(key))) {
      try {
        const workPrefix = readingDraftWorkspacePrefix(workspaceId);
        const [encodedSession, suffix] = key.slice(workPrefix.length).split(":packet:");
        const [encodedWriter, versionText] = suffix.split(":");
        const value = { workspaceId, sessionId: decodeURIComponent(encodedSession), packetId: decodeURIComponent(encodedWriter), version: Number(versionText) };
        if (sessionId && value.sessionId !== sessionId) continue;
        const storage = packetStorage(value as ReadingDraftBackup)!;
        const read = readReadingDraftBackup(storage, value);
        if (read.state === "ready") result.push(read.backup);
        else if (read.state === "damaged") change({ backupWarning: "一份无法读取的本机草稿已保留原始副本。" });
      } catch (error) { change({ backupWarning: "一份本机草稿读取失败，原副本仍保留。" + String(error) }); }
    }
    return result.sort((a, b) => b.savedAt.localeCompare(a.savedAt) || b.version - a.version);
  }
  function makeDraft(text: string, defaults: Row, sessionId: string, baseline: Row): DraftPacket {
    const desired = Object.fromEntries(Object.entries({ ...defaults, draft: text }).filter(([key, value]) => (readingSessionFieldNames as readonly string[]).includes(key) && value !== undefined));
    const fields = changedReadingSessionFields(baseline, desired);
    // An edited question and its source scope form one input. Scrolling alone never overwrites another window's question.
    if (text !== baseline.draft || text.trim() && fields.scope) {
      for (const key of ["draft", "scope", "readerState"]) if (desired[key] !== undefined) fields[key] = desired[key];
    }
    return { formatVersion: 1, workspaceId: deps.workspaceId?.() || "default", sessionId, packetId: writerId, version: ++draftVersion, baseline: structuredClone(baseline), fields: structuredClone(fields), savedAt: new Date().toISOString(), text, defaults };
  }
  function pendingWrites() {
    return Boolean(draft || state.draftConflict || receipts.size || [...streams.values()].some(stream => stream.pending));
  }
  function operationConfirmation(operationId: string): ReadingSaveConfirmation {
    const stream = streams.get(operationId);
    if (!stream) return { confirmed: false, sessionId: "", attemptId: operationId };
    const currentAttempt = latestAttempt.get(stream.sessionId) === operationId && stream.receiptCurrent !== false;
    return {
      sessionId: stream.sessionId, attemptId: operationId, sequence: stream.sequence, currentAttempt,
      confirmed: currentAttempt && stream.confirmed === stream.sequence && !stream.pending &&
        !stream.unconfirmed && (!stream.writeFailed || !terminal.has(stream.status)) && !stream.receiptFailed &&
        !stream.receiptUnconfirmed && !receipts.has(operationId),
    };
  }
  function currentConfirmation(): ReadingSaveConfirmation {
    const sessionId = state.session?.id || "";
    const operationId = latestAttempt.get(sessionId);
    const result = operationId ? operationConfirmation(operationId) : { confirmed: true, sessionId };
    return { ...result, confirmed: result.confirmed && !draft && !writingDrafts.size &&
      !draftFailed && !state.draftConflict && (state.draftBackups?.length || 0) <= 1 };
  }
  function saved(patch: Partial<ReadingSaveState> = {}) {
    const operationId = latestAttempt.get(state.session?.id || "");
    const stream = operationId ? streams.get(operationId) : undefined;
    const confirmed = !pendingWrites() && (!operationId || operationConfirmation(operationId).confirmed);
    const clearError = !pendingWrites() && !stream?.unconfirmed && !stream?.receiptUnconfirmed && !stream?.receiptFailed;
    change({ ...patch, saving: false, saved: confirmed,
      ...(confirmed ? { savedAt: new Date().toISOString() } : {}), ...(clearError ? { error: undefined } : {}) });
  }
  function change(patch: Partial<ReadingSaveState>) {
    patch.header = headerFor({ ...state, ...patch });
    if (Object.entries(patch).every(([key, value]) => state[key as keyof ReadingSaveState] === value)) return;
    state = { ...state, ...patch };
    deps.changed(state);
  }
  function serial<T>(action: () => Promise<T>): Promise<T> {
    const next = chain.then(action);
    chain = next.then(() => undefined, () => undefined);
    return next;
  }
  function failed(error: unknown) {
    change({ saving: false, saved: false, error: String(error instanceof Error ? error.message : error) });
  }
  function acceptSession(session?: Row) {
    if (!session || (state.session?.id && session.id !== state.session.id)) return;
    if (Number(session.revision) < Number(state.session?.revision || 0)) return;
    details.session = structuredClone(session);
    change({ session: details.session });
  }
  function acceptNote(note?: Row) {
    if (!note || state.session?.noteId && note.id !== state.session.noteId) return;
    if (details.note?.id === note.id && Number(note.revision || 0) < Number(details.note.revision || 0)) return;
    details.note = note;
  }
  async function ensure(defaults: Row = {}) {
    if (state.session?.id) return state.session;
    if (creating) return creating;
    const id = defaults.id || draft?.sessionId || newId();
    creatingId = id;
    creating = serial(async () => {
      change({ saving: true, saved: false });
      const result = await deps.call("reading.create", { ...defaults, id });
      acceptSession(result.session);
      baselines.set(id, structuredClone(result.session));
      saved();
      return result.session;
    }).catch(error => { failed(error); throw error; }).finally(() => { creating = undefined; creatingId = ""; });
    return creating;
  }
  async function flushDraft() {
    if (resolving) await resolving;
    if (draftTimer) clearTimeout(draftTimer);
    draftTimer = undefined;
    const pending = draft;
    if (!pending) return;
    if (!state.session?.id && !pending.text.trim()) {
      draft = undefined;
      clearBackup(pending);
      saved();
      return;
    }
    draft = undefined;
    writingDrafts.add(pending);
    try {
      if (!state.session?.id) await ensure({ ...pending.defaults, id: pending.sessionId });
      await serial(async () => {
        change({ saving: true, saved: false });
        const baseline = baselines.get(pending.sessionId) || pending.baseline;
        if (!equalReadingSessionValue(baseline, pending.baseline)) {
          pending.baseline = structuredClone(baseline);
          pending.version = ++draftVersion;
          backup(pending);
        }
        const result = await saveReadingSessionFields(deps.call, { sessionId: pending.sessionId, baseline, fields: pending.fields });
        if (!result.saved) {
          if (state.draftConflict && !equalReadingSessionValue([state.draftConflict.baseline, state.draftConflict.local, state.draftConflict.remote, state.draftConflict.fields], [result.conflict.baseline, result.conflict.local, result.conflict.remote, result.conflict.fields])) {
            pending.version = ++draftVersion;
            backup(pending);
          }
          const conflict = { ...result.conflict, id: `${pending.packetId}-${pending.version}`, version: pending.version };
          const recorded = await deps.call("reading.draft.conflict", { ...result.conflict, id: conflict.id, expectedRevision: result.conflict.revision });
          acceptSession(recorded.session);
          if (recorded.conflict?.status === "resolved") {
            clearBackup(pending);
            baselines.set(pending.sessionId, structuredClone(recorded.session));
            change({ draftConflict: undefined });
            if (!draft) deps.restored({ ...details, session: recorded.session });
            saved();
            return;
          }
          if (!draft) draft = pending;
          change({ draftConflict: conflict, saved: false, saving: false });
          throw Error("聊天草稿与另一窗口有不同版本，双方和基线已保存，请查看草稿冲突。");
        }
        acceptSession(result.session);
        baselines.set(pending.sessionId, { ...baseline, ...pending.fields, revision: result.session.revision });
        clearBackup(pending);
        clearInherited(pending.sessionId);
        if (state.session?.id === pending.sessionId) change({ draftConflict: undefined });
        saved();
      });
    } catch (error) {
      if (!draft) draft = pending;
      draftFailed = true;
      failed(error);
      throw error;
    } finally {
      writingDrafts.delete(pending);
      if (!draft) draftFailed = false;
      change({});
    }
  }
  async function flushStream(operationId: string) {
    const stream = streams.get(operationId);
    if (!stream?.pending) return;
    if (stream.timer) clearTimeout(stream.timer);
    stream.timer = undefined;
    const packet = stream.pending;
    stream.pending = undefined;
    try {
      await serial(async () => {
        change({ saving: true, saved: false });
        const result = await deps.call("reading.event", packet);
        const attempt = result.attempt;
        const matches = attempt?.id === operationId && attempt.sessionId === packet.sessionId &&
          attempt.sequence === packet.sequence && attempt.text === packet.text && attempt.status === packet.status &&
          result.currentAttempt !== false;
        if (packet.sequence === stream.sequence) {
          // Rust also returns successful IPC responses for ignored/duplicate events.
          stream.unconfirmed = !matches || result.localSaved === false;
          if (!stream.unconfirmed) {
            stream.confirmed = packet.sequence;
            if (terminal.has(packet.status)) stream.writeFailed = false;
          } else {
            stream.writeFailed = true;
            // An IPC response may describe an ignored event rather than this packet.
            if (!stream.pending || stream.pending.sequence < packet.sequence) stream.pending = packet;
          }
        }
        if (matches && packet.sessionId === state.session?.id) acceptSession(result.session);
        if (matches && packet.sessionId === state.session?.id && result.attempt) {
          details.attempts = [...(details.attempts || []).filter((entry: Row) => entry.id !== result.attempt.id), result.attempt];
        }
        if (matches && packet.sessionId === state.session?.id) acceptNote(result.note);
        if (matches && packet.sessionId === state.session?.id && result.projection) details.projection = result.projection;
        saved({ projection: matches && packet.sessionId === state.session?.id ? result.projection || state.projection : state.projection });
      });
    } catch (error) {
      stream.writeFailed = true;
      const queued = streams.get(operationId)?.pending;
      if (!queued || queued.sequence < packet.sequence) stream.pending = packet;
      failed(error);
      throw error;
    }
  }
  async function saveProvider(sessionId: string, providerThreadId: string, historyReplayRequired = false, original?: Row, providerConversation?: Row) {
    if (!sessionId) return;
    return serial(async () => {
      const baseline = original || (state.session?.id === sessionId
        ? state.session
        : (await deps.call("reading.get", { sessionId })).session);
      const result = await saveReadingSessionFields(deps.call, { sessionId, baseline: baseline || {}, fields: { providerThreadId, historyReplayRequired, ...(providerConversation ? { providerConversation } : {}) } });
      if (!result.saved) throw Error("模型会话已被另一窗口改动，原请求回执已保留；请明确重新连接后继续。");
      if (sessionId === state.session?.id) acceptSession(result.session);
      return result.session;
    });
  }
  async function flushReceipt(operationId: string) {
    const packet = receipts.get(operationId);
    if (!packet) return;
    try {
      const result = await serial(() => deps.call("reading.receipt", packet));
      const matches = result.localSaved === true && result.attempt?.id === operationId &&
        result.attempt?.sessionId === packet.sessionId;
      const currentAttempt = matches && result.currentAttempt !== false;
      if (matches && packet.sessionId === state.session?.id) {
        acceptSession(result.session);
        details.attempts = [...(details.attempts || []).filter((entry: Row) => entry.id !== result.attempt.id), result.attempt];
        if (currentAttempt) {
          acceptNote(result.note);
          if (result.projection) details.projection = result.projection;
        }
      }
      const providerThreadId = packet.receipt.threadId || packet.receipt.sessionId;
      if (providerThreadId && currentAttempt) {
        const savedProvider = await saveProvider(packet.sessionId, providerThreadId, packet.sessionId === state.session?.id && Boolean(state.session?.historyReplayRequired), streams.get(operationId)?.providerBaseline, packet.receipt.conversation);
        const stream = streams.get(operationId);
        if (savedProvider && stream) stream.providerBaseline = savedProvider;
      }
      if (receipts.get(operationId) === packet) {
        const owner = streams.get(operationId);
        if (owner) {
          owner.receiptFailed = false;
          owner.receiptUnconfirmed = !currentAttempt;
          owner.receiptCurrent = currentAttempt;
        }
        // A confirmed archived receipt is retained in history, not claimed as current.
        if (matches) receipts.delete(operationId);
      }
      saved({ projection: currentAttempt && packet.sessionId === state.session?.id ? result.projection || state.projection : state.projection });
    } catch (error) {
      const owner = streams.get(operationId);
      if (owner && receipts.get(operationId) === packet) owner.receiptFailed = true;
      failed(error);
      throw error;
    }
  }
  function update(operationId: string, text: string, status?: ReadingAttemptStatus, extra: Row = {}) {
    const stream = streams.get(operationId);
    if (!stream || terminal.has(stream.status)) return false;
    if (extra.generation !== undefined) stream.generation = structuredClone(extra.generation);
    if (extra.streamActivity !== undefined) {
      const activity = sanitizeAgentStreamActivity(extra.streamActivity);
      if (!activity || activity.operationId && activity.operationId !== operationId) throw Error("执行过程记录不属于当前生成请求，原记录保持。");
      stream.streamActivity = activity;
    }
    stream.text = text;
    stream.status = status || "generating";
    if (terminal.has(stream.status)) stream.streamActivity = finishAgentStreamActivity(stream.streamActivity, stream.status, {
      ...(typeof extra.error === "string" ? { error: extra.error } : {}),
      generation: extra.generation || stream.generation, usage: extra.usage,
    });
    stream.sequence += 1;
    stream.pending = {
      ...extra,
      sessionId: stream.sessionId,
      attemptId: operationId,
      eventId: `${operationId}:${stream.sequence}`,
      sequence: stream.sequence,
      text,
      status: stream.status,
      generation: stream.generation,
      ...(stream.streamActivity ? { streamActivity: stream.streamActivity } : {}),
    };
    change({ saved: false });
    // A fixed interval, not a token debounce: continuous output is saved while it arrives.
    if (!stream.timer) stream.timer = setTimeout(() => { stream.timer = undefined; void flushStream(operationId).catch(() => undefined); }, interval);
    return true;
  }
  async function flush(options: { reportUnconfirmed?: boolean } = {}) {
    const report = (confirmation: ReadingSaveConfirmation) => {
      if (!confirmation.confirmed && !options.reportUnconfirmed)
        throw Object.assign(Error("本地保存未确认，请保留当前回答并重试保存。"), { confirmation });
      return confirmation;
    };
    if (resolving) await resolving;
    for (let pass = 0; pass < 8; pass += 1) {
      await flushDraft();
      for (const operationId of streams.keys()) await flushStream(operationId);
      for (const operationId of receipts.keys()) await flushReceipt(operationId);
      await chain;
      const confirmation = currentConfirmation();
      if (!pendingWrites()) {
        if (state.error) throw Error(state.error);
        return report(confirmation);
      }
      // Retain rejected packets for an explicit retry, without eight identical IPC calls.
      if ([...streams.values()].some(stream => stream.unconfirmed || stream.receiptUnconfirmed)) return report(confirmation);
    }
    throw Error("仍有新输入或输出等待保存，请稍后再次保存。");
  }
  async function load(sessionId: string, accept?: (session: Row) => boolean) {
    const generation = ++viewGeneration;
    await flush();
    let result = await deps.call("reading.get", { sessionId });
    await flush();
    if (generation !== viewGeneration) return { ...result, superseded: true };
    if (state.session?.id === sessionId && Number(state.session.revision) > Number(result.session?.revision || 0)) result = await deps.call("reading.get", { sessionId });
    if (generation !== viewGeneration) return { ...result, superseded: true };
    if (state.session?.id === sessionId && Number(state.session.revision) > Number(result.session?.revision || 0)) result.session = state.session;
    if (accept && !accept(result.session)) return { ...result, restoreSkipped: true };
    details = result;
    baselines.set(sessionId, structuredClone(result.session));
    state = { session: result.session, saved: true, saving: false, projection: result.projection };
    const backups = localBackups(sessionId).filter(value => {
      const resolved = result.session?.draftConflicts?.find((entry: Row) => entry.id === `${value.packetId}-${value.version}` && entry.status === "resolved");
      if (resolved || Object.entries(value.fields).every(([key, field]) => equalReadingSessionValue(result.session[key], field))) { clearBackup(value); return false; }
      return true;
    });
    state.draftBackups = backups;
    if (backups.length === 1) {
      const value = backups[0];
      inheritedBackups.set(sessionId, [value]);
      draftVersion = Math.max(draftVersion, value.version);
      const baseline = { ...result.session, ...value.baseline };
      baselines.set(sessionId, baseline);
      draft = { ...value, text: String(value.fields.draft ?? result.session.draft ?? ""), defaults: { ...value.fields } };
      state.saved = false;
      deps.restored({ ...result, session: { ...result.session, ...value.fields } });
    } else {
      deps.restored(result);
      if (backups.length) state.backupWarning = `发现 ${backups.length} 份不同窗口的待保存草稿，请明确选择要恢复的副本。`;
    }
    state.header = headerFor(state);
    deps.changed(state);
    return result;
  }
  return {
    get sessionId(): string { return state.session?.id || ""; },
    get session(): Row | undefined { return state.session; },
    get detail(): Row { return details; },
    operationSessionId(operationId: string): string { return streams.get(operationId)?.sessionId || ""; },
    invalidateView() { viewGeneration += 1; },
    ensure,
    load,
    async restore(workspace: Row, enabled = true, accept?: (session: Row) => boolean) {
      await deps.call("reading.recover", {});
      let history = await deps.call("reading.list", {});
      if (!enabled) return history;
      const known = new Set((history.items || []).map((entry: Row) => entry.id));
      for (const value of localBackups()) if (!known.has(value.sessionId)) {
        const defaults = (value as DraftPacket).defaults || {};
        await deps.call("reading.create", { paperId: defaults.paperId || value.baseline.paperId, sources: defaults.sources || value.baseline.sources, providerThreadId: defaults.providerThreadId || value.baseline.providerThreadId, ...value.fields, id: value.sessionId, title: value.fields.title || defaults.title || "恢复的输入草稿" });
        known.add(value.sessionId);
      }
      history = await deps.call("reading.list", {});
      const preferred = workspace.readingSessionId || history.items?.[0]?.id;
      if (preferred) await load(preferred, accept);
      else if ((workspace.messages || []).length || workspace.prompt?.trim()) {
        const created = await ensure({ title: "恢复的阅读会话", draft: workspace.prompt || "", providerThreadId: workspace.threadId || "", legacyMessages: workspace.messages || [], legacyContext: workspace.context });
        await load(created.id);
      }
      return history;
    },
    draft(text: string, defaults: Row = {}) {
      if (resolving) return;
      if (!state.session?.id && !creatingId && !text.trim()) {
        draftFailed = false;
        if (draft) clearBackup(draft);
        draft = undefined;
        saved();
        return;
      }
      const sessionId = state.session?.id || creatingId || draft?.sessionId || defaults.id || newId();
      const baseline = baselines.get(sessionId) || state.session || { id: sessionId, draft: "" };
      const previous = draft && draft.sessionId === sessionId ? draft.defaults : baseline;
      const requested = defaults;
      const pendingFields = draft && draft.sessionId === sessionId ? draft.fields : {};
      const readerState = defaults.readerState ? { ...previous?.readerState, ...defaults.readerState } : previous?.readerState;
      if (readerState && defaults.readerState?.attachment === undefined && previous?.readerState?.attachment) readerState.attachment = previous.readerState.attachment;
      defaults = { ...previous, ...defaults, readerState };
      // Native receipts own session identity. Preserve only explicit pending edits,
      // so an older layout draft cannot restore stale provider metadata.
      for (const key of ["providerThreadId", "providerConversation", "historyReplayRequired"]) {
        if (requested[key] !== undefined) continue;
        if (pendingFields[key] !== undefined) defaults[key] = pendingFields[key];
        else delete defaults[key];
      }
      if (state.session?.id) { defaults = { ...defaults }; delete defaults.title; }
      if (draft && draft.text === text && equalReadingSessionValue(draft.defaults, defaults)) return;
      draft = makeDraft(text, defaults, sessionId, baseline);
      backup(draft);
      change({ saved: false });
      if (!draftTimer) draftTimer = setTimeout(() => { draftTimer = undefined; void flushDraft().catch(() => undefined); }, interval);
    },
    async begin(operationId: string, args: Row, defaults: Row = {}) {
      await flushDraft();
      const session = await ensure(defaults);
      const result = await serial(() => deps.call("reading.begin", { ...args, sessionId: session.id, attemptId: operationId, requestId: operationId }));
      acceptSession(result.session);
      baselines.set(session.id, structuredClone(result.session));
      latestAttempt.set(session.id, operationId);
      streams.set(operationId, { confirmed: result.attempt.sequence || 0, sessionId: session.id, messageId: result.assistantMessageId || result.attempt.messageId, sequence: result.attempt.sequence || 0, status: result.attempt.status || "generating", text: result.attempt.text || "", generation: result.attempt.generation || args.generation, providerBaseline: structuredClone(result.session) });
      details.messages = result.messages;
      details.attempts = [...(details.attempts || []), result.attempt];
      change({ saved: true, error: undefined, savedAt: new Date().toISOString() });
      return result;
    },
    async receipt(operationId: string, receipt: Row, contextRecord?: Row) {
      const stream = streams.get(operationId);
      if (!stream) return;
      stream.generation = receipt.generation || stream.generation;
      receipts.set(operationId, { sessionId: stream.sessionId, attemptId: operationId, receipt, generation: stream.generation, contextRecord });
      change({ saved: false });
      await flushReceipt(operationId);
      return operationConfirmation(operationId);
    },
    stream(operationId: string, text: string, extra: Row = {}) { return update(operationId, text, undefined, extra); },
    async finish(operationId: string, status: ReadingAttemptStatus, text: string, extra: Row = {}) {
      if (update(operationId, text, status, extra)) await flushStream(operationId);
      else await flushStream(operationId);
      await flushReceipt(operationId);
      return operationConfirmation(operationId);
    },
    flush,
    async bindProvider(providerThreadId: string, historyReplayRequired = false, providerConversation?: Row) {
      if (!state.session?.id) return;
      await saveProvider(state.session.id, providerThreadId, historyReplayRequired, undefined, providerConversation);
    },
    async fresh(defaults: Row = {}) {
      await flush();
      viewGeneration += 1;
      details = {};
      state = { saved: true, saving: false };
      const session = await ensure(defaults);
      deps.restored({ session, messages: [], attempts: [] });
      return session;
    },
    async resetView(defaults: Row = {}) {
      await flush();
      viewGeneration += 1;
      details = {};
      state = { saved: true, saving: false };
      deps.changed(state);
      deps.restored({ session: defaults, messages: [], attempts: [] });
    },
    async forgetDeleted(sessionId: string, receipt: Row) {
      if (receipt?.status !== "deleted" || receipt.sessionId !== sessionId)
        throw Error("尚未收到当前会话已删除的本地回执，阅读状态保持。");
      await chain;
      for (const backup of localBackups(sessionId)) clearBackup(backup);
      clearInherited(sessionId);
      baselines.delete(sessionId);
      latestAttempt.delete(sessionId);
      for (const [id, stream] of streams) if (stream.sessionId === sessionId) {
        if (stream.timer) clearTimeout(stream.timer);
        streams.delete(id);
        receipts.delete(id);
      }
      if (draft?.sessionId === sessionId) {
        if (draftTimer) clearTimeout(draftTimer);
        draftTimer = undefined;
        draft = undefined;
      }
      if (state.session?.id !== sessionId) return;
      viewGeneration++;
      details = {};
      state = { saved: true, saving: false };
      deps.changed(state);
      deps.restored({ messages: [], attempts: [] });
    },
    async note() {
      const generation = viewGeneration;
      const initialSessionId = state.session?.id;
      await flush();
      if (generation !== viewGeneration || initialSessionId && state.session?.id !== initialSessionId) return;
      if (!state.session?.id) await ensure();
      if (generation !== viewGeneration) return;
      const sessionId = state.session!.id;
      const result = await deps.call("reading.get", { sessionId });
      const currentSession = state.session;
      if (generation !== viewGeneration || !currentSession || currentSession.id !== sessionId || result.session?.id !== sessionId) return;
      const incomingRevision = Number(result.session.revision ?? 0);
      if (incomingRevision < Number(currentSession.revision || 0) || result.note === null && !Number.isSafeInteger(result.session.revision)) return details.note;
      const noteId = currentSession.noteId || result.session.noteId;
      if (result.note && noteId && result.note.id !== noteId) return;
      const previousNote = details.note;
      acceptSession(result.session);
      const keepPrevious = result.note && previousNote?.id === noteId && previousNote.id === result.note.id &&
        Number(previousNote.revision || 0) > Number(result.note?.revision || 0);
      details = { ...result, session: state.session, note: keepPrevious ? previousNote : result.note };
      return details.note;
    },
    noteSaved(sessionId: string, result: Row) {
      if (state.session?.id !== sessionId || result.session?.id && result.session.id !== sessionId) return;
      if (result.session && Number(result.session.revision ?? 0) < Number(state.session?.revision || 0)) return;
      if (result.note === null && (!result.session || !Number.isSafeInteger(result.session.revision))) return;
      const noteId = state.session.noteId || result.session?.noteId;
      if (result.note && noteId && result.note.id !== noteId) return;
      if (result.projection?.noteId && noteId && result.projection.noteId !== noteId) return;
      acceptSession(result.session);
      if (result.note === null) {
        details.note = undefined;
        details.projection = undefined;
        change({ projection: undefined });
      }
      else acceptNote(result.note);
      if (result.projection) {
        details.projection = result.projection;
        change({ projection: result.projection });
      }
    },
    async prepareDraftConflict() {
      try { await flushDraft(); } catch (error) { if (!state.draftConflict) throw error; }
      return state.draftConflict;
    },
    async restoreDraftBackup(value: ReadingDraftBackup) {
      if (value.sessionId !== state.session?.id) throw Error("草稿不属于当前会话。");
      const baseline = { ...state.session, ...value.baseline };
      inheritedBackups.set(value.sessionId, [value]);
      baselines.set(value.sessionId, baseline);
      draftVersion = Math.max(draftVersion, value.version);
      draft = { ...value, text: String(value.fields.draft ?? state.session.draft ?? ""), defaults: { ...value.fields } };
      deps.restored({ ...details, session: { ...state.session, ...value.fields } });
      change({ saved: false, draftConflict: undefined });
      try { await flushDraft(); } catch (error) { if (!state.draftConflict) throw error; }
    },
    async resolveDraft(resolution: "local" | "incoming" | "merge", fields?: Row) {
      if (resolving) return resolving;
      await chain;
      const conflict = state.draftConflict;
      const packet = draft;
      if (!conflict || !packet) throw Error("草稿保存或冲突状态已变化，请重新查看当前版本。");
      if (conflict.id !== `${packet.packetId}-${packet.version}`) { await this.prepareDraftConflict(); throw Error("输入草稿已变化，请重新查看双方版本后处理。"); }
      resolving = (async () => {
      if (!resolutionRequest) {
        const latest = await deps.call("reading.get", { sessionId: packet.sessionId });
        resolutionRequest = { packet, args: { sessionId: packet.sessionId, conflictId: conflict.id, operationId: newId(), expectedRevision: latest.session.revision, resolution, ...(fields ? { fields } : {}) } };
      } else if (resolutionRequest.args.resolution !== resolution || !equalReadingSessionValue(resolutionRequest.args.fields, fields)) {
        throw Error("前一次处理结果待确认，请先重试同一选择，避免另一选择覆盖已完成操作。");
      }
      const pending = resolutionRequest;
      let result: Row;
      try { result = await serial(() => deps.call("reading.draft.resolve", pending.args)); }
      catch (error) {
        const latest = await deps.call("reading.get", { sessionId: packet.sessionId }).catch(() => undefined);
        const confirmed = latest?.session?.draftConflicts?.find((entry: Row) => entry.resolution?.operationId === pending.args.operationId);
        if (confirmed) result = { ...latest, conflict: confirmed, resolution: confirmed.resolution, reused: true, resolved: true };
        else {
          if (/修订|版本|重新.*冲突|revision|version/i.test(String(error))) resolutionRequest = undefined;
          throw error;
        }
      }
      acceptSession(result.session);
      baselines.set(packet.sessionId, structuredClone(result.session));
      clearBackup(packet);
      clearInherited(packet.sessionId);
      if (draft === packet) draft = undefined;
      resolutionRequest = undefined;
      draftFailed = false;
      change({ draftConflict: undefined, draftBackups: localBackups(packet.sessionId).filter(value => value.packetId !== packet.packetId || value.version !== packet.version) });
      saved();
      if (!draft) deps.restored({ ...details, session: result.session });
      return result;
      })();
      try { return await resolving; } finally { resolving = undefined; }
    },
    dispose() {
      if (draftTimer) clearTimeout(draftTimer);
      for (const stream of streams.values()) if (stream.timer) clearTimeout(stream.timer);
    },
  };
}
