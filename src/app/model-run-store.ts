import type { Row } from "../shared/api.ts";
import { ModelError, type ModelRunOrigin, type ModelRunPersistence, type ModelRunSaveOptions, type ModelRunSaveObservation, type ModelRunSaveSource } from "../shared/contracts.ts";

export type ModelRunWorkspace = { id: string; path?: string };
export type ModelRunBeginPacket = { id: string; workspaceId: string; origin: ModelRunOrigin; purpose: string; request: Row; target?: Row };
export type ModelRunBegin = { run: Row; reused: boolean; inferenceAllowed: boolean };
export type ModelRunFinishPacket = { id: string; workspaceId: string; expectedRevision: number; state: "completed" | "failed" | "cancelled"; inferenceStarted?: boolean; result?: Row; error?: Row; proposal?: Row };
export type PendingModelRunFinish = { formatVersion: 1; packet: ModelRunFinishPacket; queuedAt: string };
export type ModelRunStorage = {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
  keys?(): string[];
  key?(index: number): string | null;
  readonly length?: number;
};

export function modelRunQueuePrefix(workspaceId: string): string {
  return `rwb.model-runs.finish.v1:${encodeURIComponent(workspaceId)}:`;
}
export function modelRunQueueKey(workspaceId: string, id: string): string {
  return modelRunQueuePrefix(workspaceId) + encodeURIComponent(id);
}
function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
function copy<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}
function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") return `{${Object.keys(value).sort().map(key => `${JSON.stringify(key)}:${canonical((value as Row)[key])}`).join(",")}}`;
  return JSON.stringify(value) ?? "null";
}
function samePacket(first: ModelRunFinishPacket, second: ModelRunFinishPacket): boolean {
  return canonical(first) === canonical(second);
}
async function packetFingerprint(canonicalPacket: string): Promise<string> {
  const bytes = new TextEncoder().encode(canonicalPacket);
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].map(value => value.toString(16).padStart(2, "0")).join("");
}
function validEntry(entry: PendingModelRunFinish, workspaceId: string): boolean {
  const packet = entry?.packet;
  return entry?.formatVersion === 1 && Boolean(packet?.id) && packet.workspaceId === workspaceId &&
    Number.isSafeInteger(packet.expectedRevision) && ["completed", "failed", "cancelled"].includes(packet.state) &&
    typeof entry.queuedAt === "string" && Number.isFinite(Date.parse(entry.queuedAt));
}

/** Owns only its versioned queue namespace. Older reading, project and Skill keys stay intact. */
export function createModelRunStore(deps: {
  call(op: string, args?: Row): Promise<any>;
  workspace(): ModelRunWorkspace | Promise<ModelRunWorkspace>;
  storage?: ModelRunStorage;
  onChanged?: () => void;
  onSaveObservation?: (event: ModelRunSaveObservation) => void;
}) {
  const volatile = new Map<string, PendingModelRunFinish>();
  const saving = new Map<string, Promise<ModelRunPersistence>>();
  const saveAttempts = new Map<string, { attemptId: string; source: ModelRunSaveSource }>();
  const references = new Map<string, string>();
  let observerId = "", observationSequence = 0, saveSequence = 0;
  function saveSource(options: ModelRunSaveOptions): ModelRunSaveSource {
    return ["mount", "retry-button", "recheck-button"].includes(options.source || "") ? options.source! : "other";
  }
  function observe(options: ModelRunSaveOptions, event: ModelRunSaveObservation["event"], packet: ModelRunFinishPacket,
    attempt: { attemptId: string; source: ModelRunSaveSource }, outcome?: ModelRunSaveObservation["outcome"],
    disposition: ModelRunSaveObservation["disposition"] = "owner") {
    if (!deps.onSaveObservation) return;
    try {
      observerId ||= crypto.randomUUID();
      const reference = (kind: string, id: string) => {
        const key = JSON.stringify([kind, id]);
        if (!references.has(key)) references.set(key, kind + "-" + (references.size + 1));
        return references.get(key)!;
      };
      const invocationId = typeof options.invocationId === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(options.invocationId) ? options.invocationId : undefined;
      deps.onSaveObservation({ event, source: saveSource(options), observerId, sequence: ++observationSequence,
        ...(invocationId ? { invocationId } : {}), workspaceRef: reference("workspace", packet.workspaceId),
        runRef: reference("run", JSON.stringify([packet.workspaceId, packet.id])), attemptId: attempt.attemptId,
        saveSource: attempt.source, disposition, ...(outcome ? { outcome } : {}) });
    } catch { /* Observation never changes save results or queue cleanup. */ }
  }
  function storage(): ModelRunStorage {
    const value = deps.storage || (typeof localStorage === "undefined" ? undefined : localStorage);
    if (!value) throw new ModelError("not-ready", "本机运行保存队列不可用，请恢复工作区存储后再开始任务。");
    return value;
  }
  async function workspace(): Promise<ModelRunWorkspace> {
    const value = await deps.workspace();
    if (!value?.id?.trim()) throw new ModelError("not-ready", "尚未确认当前工作区身份，不能开始或保存模型任务。");
    return { id: value.id, ...(value.path ? { path: value.path } : {}) };
  }
  async function active(id: string): Promise<void> {
    if ((await workspace()).id !== id)
      throw new ModelError("config", "工作区已改变，原运行结果仍保留。请回到原工作区重试保存。");
  }
  function keys(value: ModelRunStorage): string[] {
    if (value.keys) return value.keys();
    if (value.key && typeof value.length === "number") {
      return Array.from({ length: value.length }, (_, index) => value.key!(index)).filter((key): key is string => key !== null);
    }
    throw new ModelError("not-ready", "本机运行保存队列无法列出历史保存包。");
  }
  function read(workspaceId: string): PendingModelRunFinish[] {
    const value = storage(), prefix = modelRunQueuePrefix(workspaceId);
    const entries = new Map<string, PendingModelRunFinish>();
    for (const key of keys(value).filter(key => key.startsWith(prefix))) {
      const raw = value.getItem(key);
      if (raw === null) continue;
      let entry: PendingModelRunFinish;
      try { entry = JSON.parse(raw); }
      catch { throw new ModelError("config", "一份本机运行保存包无法读取，原始副本已保留。请修复保存队列后再开始任务。"); }
      const packet = entry?.packet;
      if (!validEntry(entry, workspaceId) || modelRunQueueKey(workspaceId, packet.id) !== key)
        throw new ModelError("config", "一份本机运行保存包版本或身份不匹配，原始副本已保留。");
      entries.set(key, entry);
    }
    for (const [key, entry] of volatile) if (entry.packet.workspaceId === workspaceId && !entries.has(key)) entries.set(key, entry);
    return [...entries.values()].map(copy);
  }
  async function list(workspaceId: string): Promise<PendingModelRunFinish[]> {
    await active(workspaceId);
    const local = read(workspaceId);
    const native = await deps.call("model.runs.pending.list", { workspaceId });
    await active(workspaceId);
    if (!Array.isArray(native?.items)) throw new ModelError("config", "原生运行保存队列未返回有效列表，原结果已保留。");
    const merged = new Map(local.map(entry => [entry.packet.id, entry]));
    for (const entry of native.items as PendingModelRunFinish[]) {
      if (!validEntry(entry, workspaceId)) throw new ModelError("config", "原生运行保存包版本或身份不匹配，原始副本已保留。");
      const previous = merged.get(entry.packet.id);
      if (previous && !samePacket(previous.packet, entry.packet))
        throw new ModelError("config", "本机与原生队列含相同运行的不同结果，两份原始保存包均保留；请核对后重试。");
      if (!previous) merged.set(entry.packet.id, copy(entry));
    }
    return [...merged.values()].map(copy);
  }
  function queue(packet: ModelRunFinishPacket): PendingModelRunFinish {
    const key = modelRunQueueKey(packet.workspaceId, packet.id);
    const existing = read(packet.workspaceId).find(entry => entry.packet.id === packet.id);
    if (existing && !samePacket(existing.packet, packet))
      throw new ModelError("config", "相同运行已有不同的待保存结果，原保存包已保留，不能覆盖。");
    const entry = existing || { formatVersion: 1 as const, packet: copy(packet), queuedAt: new Date().toISOString() };
    volatile.set(key, entry);
    storage().setItem(key, JSON.stringify(entry));
    return entry;
  }
  async function finish(packet: ModelRunFinishPacket, options: ModelRunSaveOptions = {}, retained?: PendingModelRunFinish): Promise<ModelRunPersistence> {
    packet = copy(packet);
    const key = modelRunQueueKey(packet.workspaceId, packet.id);
    const current = saving.get(key);
    if (current) {
      const attempt = saveAttempts.get(key)!;
      const pending = volatile.get(key);
      if (pending && !samePacket(pending.packet, packet)) {
        observe(options, "run-attempt-started", packet, attempt, undefined, "conflict");
        observe(options, "save-conflict", packet, attempt, undefined, "conflict");
        observe(options, "run-attempt-ended", packet, attempt, "pending", "conflict");
        return { status: "pending", workspaceId: packet.workspaceId, durable: false, error: "相同运行正在保存不同结果，原保存包已保留。" };
      }
      observe(options, "run-attempt-started", packet, attempt, undefined, "joined");
      observe(options, "save-joined", packet, attempt, undefined, "joined");
      try {
        const result = await current;
        observe(options, "run-attempt-ended", packet, attempt, result.status, "joined");
        return result;
      } catch (error) {
        observe(options, "run-attempt-ended", packet, attempt, "rejected", "joined");
        throw error;
      }
    }
    const attempt = { attemptId: "save-" + ++saveSequence, source: saveSource(options) };
    saveAttempts.set(key, attempt);
    const operation = (async (): Promise<ModelRunPersistence> => {
      let durable = false, queueError = "";
      let pending: PendingModelRunFinish | undefined;
      try { pending = queue(packet); durable = true; }
      catch (error) {
        queueError = message(error);
        if (!volatile.has(key)) volatile.set(key, { formatVersion: 1, packet, queuedAt: new Date().toISOString() });
        if (error instanceof ModelError && error.category === "config")
          return { status: "pending", workspaceId: packet.workspaceId, durable: false, error: queueError };
      }
      try {
        await active(packet.workspaceId);
        const previous = (await list(packet.workspaceId)).find(entry => entry.packet.id === packet.id);
        if (previous && !samePacket(previous.packet, packet))
          throw new ModelError("config", "原生队列已保存该运行的不同结果，两份原始保存包均保留。");
        const result = options.executionEndedConfirmed === true
          ? await deps.call("model.runs.finish.recover", { id: packet.id, workspaceId: packet.workspaceId,
            expectedRevision: packet.expectedRevision, confirmed: true, executionEndedConfirmed: true,
            pending: retained || previous || pending || volatile.get(key) })
          : await deps.call("model.runs.finish", packet);
        const run = result?.run;
        if (run?.id !== packet.id || run?.workspaceId !== packet.workspaceId || run?.state !== packet.state || !Number.isSafeInteger(run.revision))
          throw new Error("数据库未确认本次运行结果的身份与状态。");
        let cleanupError = typeof result.pendingCleanupError === "string" ? result.pendingCleanupError : "";
        try { storage().removeItem(key); volatile.delete(key); }
        catch (error) { cleanupError = [cleanupError, "数据库已保存，本机保存包清理待重试。" + message(error)].filter(Boolean).join("；"); }
        return { status: "saved", workspaceId: packet.workspaceId, revision: Number(run.revision), durable: true,
          ...(typeof run.result?.proposalError === "string" ? { proposalError: run.result.proposalError } : {}), ...(cleanupError ? { error: cleanupError } : {}) };
      } catch (error) {
        let handoffError = "";
        const handoffPacket = pending || volatile.get(key);
        if (!options.executionEndedConfirmed && handoffPacket && !(error instanceof ModelError && error.category === "config")) {
          try {
            await active(packet.workspaceId);
            const receipt = await deps.call("model.runs.finish.handoff", {
              id: packet.id, workspaceId: packet.workspaceId, expectedRevision: packet.expectedRevision,
              inferenceFinished: true, pending: handoffPacket,
            });
            if (receipt?.id !== packet.id || receipt?.workspaceId !== packet.workspaceId ||
                receipt?.expectedRevision !== packet.expectedRevision || receipt?.active !== false || receipt?.durable !== true ||
                receipt?.inferenceFinished !== true || typeof receipt?.canonicalPacket !== "string" ||
                !samePacket(JSON.parse(receipt.canonicalPacket), packet) ||
                receipt.pendingFingerprint !== await packetFingerprint(receipt.canonicalPacket))
              throw Error("原生层未确认完整保存包已接管，任务活动状态仍需核验。");
            durable = true;
          } catch (failure) { handoffError = "原生保存接管未确认：" + message(failure); }
        }
        return { status: "pending", workspaceId: packet.workspaceId, durable, error: [message(error), queueError, handoffError].filter(Boolean).join("；") };
      }
    })();
    saving.set(key, operation);
    observe(options, "run-attempt-started", packet, attempt);
    observe(options, "save-started", packet, attempt);
    let result: ModelRunPersistence | undefined;
    try { result = await operation; return result; }
    finally {
      if (saving.get(key) === operation) { saving.delete(key); saveAttempts.delete(key); }
      observe(options, "save-ended", packet, attempt, result?.status || "rejected");
      observe(options, "run-attempt-ended", packet, attempt, result?.status || "rejected");
      try { deps.onChanged?.(); } catch { /* UI notification never changes the database result. */ }
    }
  }
  return {
    workspace,
    async get(id: string): Promise<Row | undefined> {
      const current = await workspace();
      // A damaged local packet must stop preparation before any native call.
      read(current.id);
      let reply: Row;
      try { reply = await deps.call("model.runs.get", { id, workspaceId: current.id }); }
      catch (error) {
        if (message(error).includes("没有找到这次任务")) return undefined;
        throw error;
      }
      await active(current.id);
      if (reply?.run?.id !== id || reply.run.workspaceId !== current.id)
        throw new ModelError("config", "历史运行读取身份不匹配，原请求未修改。");
      return reply.run;
    },
    async begin(packet: ModelRunBeginPacket): Promise<ModelRunBegin> {
      await active(packet.workspaceId);
      const pending = await list(packet.workspaceId);
      if (pending.some(entry => entry.packet.id !== packet.id))
        throw new ModelError("busy", "当前工作区仍有任务结果等待保存，请先重试保存再开始新任务。");
      // Check durable storage before inference, using an isolated key that cannot be an older save packet.
      const key = `rwb.model-runs.health.v1:${encodeURIComponent(packet.workspaceId)}`;
      const value = storage(), old = value.getItem(key);
      try { value.setItem(key, "1"); }
      finally { if (old === null) value.removeItem(key); else value.setItem(key, old); }
      await active(packet.workspaceId);
      const reply = await deps.call("model.runs.begin", copy(packet));
      if (reply?.run?.id !== packet.id || reply?.run?.workspaceId !== packet.workspaceId || !Number.isSafeInteger(reply.run.revision))
        throw new ModelError("config", "数据库未确认本次模型运行，任务尚未发送。");
      return { run: reply.run, reused: reply.reused === true, inferenceAllowed: reply.inferenceAllowed === true };
    },
    finish,
    async list(): Promise<PendingModelRunFinish[]> { return list((await workspace()).id); },
    async retrySave(runId?: string, options: ModelRunSaveOptions = {}): Promise<ModelRunPersistence[]> {
      if (options.executionEndedConfirmed && !runId) throw new ModelError("config", "原执行结束确认只适用于选定的一次组会结果，不能批量确认。");
      const id = (await workspace()).id;
      const entries = (await list(id)).filter(entry => !runId || entry.packet.id === runId);
      const results: ModelRunPersistence[] = [];
      for (const entry of entries) results.push(await finish(entry.packet, options, entry));
      return results;
    },
  };
}
export type ModelRunStore = Omit<ReturnType<typeof createModelRunStore>, "get"> & { get?: (id: string) => Promise<Row | undefined> };
