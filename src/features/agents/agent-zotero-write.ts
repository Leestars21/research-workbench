import type { Row } from "../../shared/api.ts";

export type AgentZoteroTarget = {
  sessionId: string;
  messageId: string;
  attemptId?: string;
};
export type AgentZoteroState = {
  preview: Row | null;
  outcome: Row | null;
  error: string;
  loading: boolean;
  busy: boolean;
  confirmed: boolean;
  targetPaperId: string;
};
type Host = {
  call(op: string, args?: Row): Promise<any>;
  onChange?(state: AgentZoteroState): void;
  onBusyChange?(busy: boolean): void;
  onChanged?(result: Row): void;
};
const message = (error: unknown) =>
  typeof error === "string"
    ? error
    : error instanceof Error
      ? error.message
      : "暂时无法确认保存结果。";

export function agentZoteroWriteAllowed(state: AgentZoteroState) {
  return Boolean(
    !state.loading && !state.busy && !state.error && state.confirmed &&
    state.preview?.canWrite && !state.preview?.needsVerification &&
    !state.preview?.duplicate && state.preview?.fingerprint &&
    state.preview?.target?.paperId,
  );
}

/** Holds confirmation for one immutable turn preview and prevents concurrent creates. */
export function createAgentZoteroController(target: AgentZoteroTarget, host: Host) {
  let state: AgentZoteroState = {
    preview: null, outcome: null, error: "", loading: false,
    busy: false, confirmed: false, targetPaperId: "",
  };
  let disposed = false;
  let ticket = 0;
  let operation: Promise<Row | null> | undefined;
  const notify = () => {
    if (!disposed) host.onChange?.({ ...state });
  };
  function busy(value: boolean) {
    state = { ...state, busy: value };
    if (!disposed) host.onBusyChange?.(value);
    notify();
  }
  function args(preview = state.preview): Row {
    return {
      ...target,
      attemptId: preview?.attemptId || target.attemptId,
      targetPaperId: preview?.target?.paperId || state.targetPaperId,
    };
  }
  async function load(keep = false) {
    if (disposed) return false;
    const current = ++ticket;
    state = {
      ...state, loading: true, confirmed: false, error: "",
      preview: keep ? state.preview : null,
    };
    notify();
    try {
      const result = await host.call("reading.zotero.preview", {
        ...target, targetPaperId: state.targetPaperId,
      });
      if (disposed || ticket !== current) return false;
      if (
        result?.sessionId !== target.sessionId ||
        result?.messageId !== target.messageId ||
        (target.attemptId && result?.attemptId !== target.attemptId)
      ) throw Error("预览不属于所选回答，未使用其他会话的内容。");
      state = {
        ...state, preview: result,
        targetPaperId: result.target?.paperId || state.targetPaperId,
      };
      return true;
    } catch (error) {
      if (!disposed && ticket === current) {
        const old = keep ? state.preview : null;
        state = { ...state, error: message(error), preview:
          old?.target?.paperId && old.target.paperId !== state.targetPaperId
            ? { ...old, target: null, note: null, canWrite: false }
            : old };
      }
      return false;
    } finally {
      if (!disposed && ticket === current) {
        state = { ...state, loading: false };
        notify();
      }
    }
  }
  function received(result: Row) {
    if (["sessionId", "messageId", "attemptId"].some((key) =>
      result[key] !== undefined && result[key] !== args()[key],
    )) result = {
      status: "unknown", localKept: true, needsVerification: true,
      message: "保存回执不属于所选回答，未使用其他会话的结果。请核对保存状态。",
    };
    state = { ...state, outcome: result, confirmed: false };
    if (!disposed && ["written", "duplicate"].includes(result.status))
      host.onChanged?.(result);
    notify();
  }
  async function reconcile() {
    if (disposed || state.loading) return null;
    if (operation) return operation;
    const preview = state.preview;
    if (!preview?.target?.paperId) return null;
    busy(true);
    operation = (async () => {
      try {
        const result = await host.call("reading.zotero.reconcile", args(preview));
        if (!disposed) received(result);
        return result;
      } catch (error) {
        const result = {
          status: "unknown", localKept: true, needsVerification: true,
          message: message(error),
        };
        if (!disposed) received(result);
        return result;
      } finally {
        if (!disposed) await load(true);
        busy(false);
      }
    })();
    try { return await operation; } finally { operation = undefined; }
  }
  async function write() {
    if (operation) return operation;
    if (disposed || !agentZoteroWriteAllowed(state)) return null;
    const preview = state.preview!;
    state = { ...state, confirmed: false, outcome: null, error: "" };
    busy(true);
    operation = (async () => {
      let result: Row;
      try {
        result = await host.call("reading.zotero.write", {
          ...args(preview), confirmed: true, fingerprint: preview.fingerprint,
        });
      } catch (error) {
        // A lost app acknowledgement never authorizes a second create. Only read back.
        result = await host.call("reading.zotero.reconcile", args(preview)).catch(() => ({
          status: "unknown", localKept: true, needsVerification: true,
          message: message(error),
        }));
      }
      if (!disposed) received(result);
      return result;
    })().finally(async () => {
      if (!disposed) await load(true);
      busy(false);
    });
    try { return await operation; } finally { operation = undefined; }
  }
  return {
    snapshot: () => ({ ...state }),
    load,
    confirm(value: boolean) {
      if (disposed || state.busy || state.loading || state.error) return;
      state = { ...state, confirmed: value };
      notify();
    },
    chooseTarget(paperId: string) {
      if (disposed || state.busy) return;
      state = { ...state, targetPaperId: paperId, confirmed: false, outcome: null };
      void load(true);
    },
    write,
    reconcile,
    dispose() {
      disposed = true;
      ticket++;
    },
  };
}
