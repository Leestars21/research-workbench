import type { Row } from "../shared/api.ts";

type RefreshOptions = { force: boolean; reconcile: boolean; manual?: boolean };
type SourceSyncOptions = {
  call: (operation: string, args?: Row) => Promise<Row>;
  changed: (state: Row) => void;
  applied: (result: Row) => Promise<void> | void;
  blocked: () => boolean;
  intervalMs?: number;
};

/** Core owns synchronization, checkpoints, pause and backoff; this owns one UI timer. */
export function createSourceSyncController({
  call,
  changed,
  applied,
  blocked,
  intervalMs = 60_000,
}: SourceSyncOptions) {
  if (!Number.isFinite(intervalMs) || intervalMs <= 0)
    throw new RangeError("来源更新间隔必须为正数");

  let state: Readonly<Row> = Object.freeze({
    status: "uninitialized",
    syncing: false,
  });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let started = false,
    stopped = false,
    initialized = false,
    generation = 0;
  let flight: Promise<void> | undefined, control: Promise<void> | undefined;
  let stopping: Promise<void> | undefined, requestId: string | undefined;
  let active: RefreshOptions | undefined,
    activeGeneration = 0;
  let queued: RefreshOptions | undefined;
  const live = (epoch: number) =>
    !stopped && epoch === generation && !blocked();
  const message = (error: unknown) =>
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : "来源更新失败";

  function clearTimer() {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  }
  function publish(value: Row, epoch: number) {
    if (!live(epoch)) return;
    state = Object.freeze({ ...value });
    try {
      changed(state);
    } catch (error) {
      state = Object.freeze({ ...state, callbackError: message(error) });
    }
  }
  function coreState(result: Row): Row {
    const value =
      result.state && typeof result.state === "object" ? result.state : result;
    return {
      ...value,
      ...(result.libraryIdentity === undefined
        ? {}
        : { libraryIdentity: result.libraryIdentity }),
      ...(result.checkpoint === undefined
        ? {}
        : { checkpoint: result.checkpoint }),
      syncing: false,
    };
  }
  async function readState(epoch: number) {
    const result = await call("zotero.sync.status");
    if (!live(epoch)) return;
    initialized = true;
    publish(coreState(result), epoch);
  }
  function schedule() {
    clearTimer();
    if (!started || stopped || flight || control || state.paused === true)
      return;
    const retryAt =
      typeof state.nextRetryAt === "string"
        ? Date.parse(state.nextRetryAt)
        : NaN;
    const delay = Number.isFinite(retryAt)
      ? Math.max(intervalMs, retryAt - Date.now())
      : intervalMs;
    timer = setTimeout(() => {
      timer = undefined;
      void refresh();
    }, delay);
  }
  async function failed(error: unknown, epoch: number, reread: boolean) {
    if (!live(epoch)) return;
    if (reread) {
      try {
        await readState(epoch);
      } catch {
        /* Preserve the last known Core pause/backoff. */
      }
    }
    publish(
      {
        ...state,
        syncing: false,
        lastResultStatus: "failed",
        lastError: message(error),
      },
      epoch,
    );
  }
  async function runOnce(options: RefreshOptions, epoch: number) {
    let sent = false,
      reread = false;
    try {
      if (!initialized) await readState(epoch);
      if (!live(epoch) || state.paused === true && !options.manual) return;
      // Requests arriving during the first status read can strengthen the same sync.
      if (queued) {
        options.force ||= queued.force;
        options.reconcile ||= queued.reconcile;
        options.manual ||= queued.manual;
        queued = undefined;
      }
      const retryAt =
        typeof state.nextRetryAt === "string"
          ? Date.parse(state.nextRetryAt)
          : NaN;
      if (!options.force && retryAt > Date.now()) return;

      const currentId = "source-sync-" + crypto.randomUUID();
      publish({ ...state, syncing: true }, epoch);
      if (!live(epoch)) return;
      requestId = currentId;
      sent = true;
      let result: Row;
      try {
        result = await call("zotero.sync", {
          requestId: currentId,
          ...options,
        });
      } finally {
        if (requestId === currentId) requestId = undefined;
      }
      if (!live(epoch)) return;
      if (result.state)
        publish(
          { ...coreState(result), lastResultStatus: result.status, lastSummary: result.counts, lastRefreshMode: result.state?.incremental === true ? "incremental" : "reconciled" },
          epoch,
        );
      else {
        reread = true;
        await readState(epoch);
        publish(
          {
            ...state,
            lastResultStatus: result.status,
            ...(result.error ? { lastError: result.error } : {}),
          },
          epoch,
        );
      }
      const committed =
        ["synced", "version-unavailable"].includes(result.status) &&
        result.complete !== false &&
        result.truncated !== true &&
        (!result.state?.status || result.state.status === result.status);
      if (committed && live(epoch) && (state.paused !== true || options.manual)) {
        try {
          await applied(result);
        } catch (error) {
          publish({ ...state, applyError: message(error) }, epoch);
        }
      }
    } catch (error) {
      await failed(error, epoch, sent && !reread);
    }
  }
  async function run(first: RefreshOptions) {
    let next: RefreshOptions | undefined = first;
    while (next && !stopped) {
      if (control) await control;
      if (stopped || blocked()) break;
      active = next;
      activeGeneration = generation;
      await runOnce(next, activeGeneration);
      next = queued;
      queued = undefined;
    }
  }
  function refresh(force = false, reconcile = false, manual = false): Promise<void> {
    if (stopped || blocked()) {
      schedule();
      return Promise.resolve();
    }
    if (control) return control.then(() => refresh(force, reconcile, manual));
    if (flight) {
      if (
        activeGeneration !== generation ||
        (force && !active?.force) ||
        (reconcile && !active?.reconcile) || (manual && !active?.manual)
      )
        queued = {
          force: force || !!queued?.force,
          reconcile: reconcile || !!queued?.reconcile,
          ...(manual || queued?.manual ? { manual: true } : {}),
        };
      return flight;
    }
    if (state.paused === true && !manual) return Promise.resolve();
    clearTimer();
    const pending = run({ force, reconcile, ...(manual ? { manual: true } : {}) }).finally(() => {
      if (flight === pending) flight = undefined;
      active = undefined;
      state = Object.freeze({ ...state, syncing: false });
      schedule();
    });
    flight = pending;
    return pending;
  }
  function setPaused(paused: boolean): Promise<void> {
    if (stopped || blocked()) return Promise.resolve();
    clearTimer();
    const epoch = ++generation;
    queued = undefined;
    const previous = control || Promise.resolve();
    const pending = previous
      .then(async () => {
        if (stopped || blocked()) return;
        try {
          const result = await call(
            paused ? "zotero.sync.pause" : "zotero.sync.resume",
          );
          if (!live(epoch)) return;
          initialized = true;
          publish(coreState(result), epoch);
        } catch (error) {
          await failed(error, epoch, true);
        }
      })
      .finally(() => {
        if (control === pending) control = undefined;
        schedule();
      });
    control = pending;
    return pending;
  }
  function stop(): Promise<void> {
    if (stopping) return stopping;
    stopped = true;
    started = false;
    generation++;
    queued = undefined;
    clearTimer();
    state = Object.freeze({ ...state, syncing: false });
    const pendingFlight = flight,
      pendingControl = control,
      currentId = requestId;
    stopping = (async () => {
      if (currentId) {
        try {
          await call("request.cancel", { requestId: currentId });
        } catch {
          /* The in-flight operation is still awaited if cancellation fails. */
        }
      }
      await Promise.allSettled([pendingFlight, pendingControl]);
    })();
    return stopping;
  }
  return {
    get state(): Readonly<Row> {
      return state;
    },
    start(): Promise<void> {
      if (started || stopped) return flight || Promise.resolve();
      started = true;
      return refresh();
    },
    refresh,
    pause: () => setPaused(true),
    resume: () => setPaused(false).then(() => refresh()),
    stop,
  };
}
