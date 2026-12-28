export type TaskRefreshStatus = { loading: boolean; error: string };
type Timer = ReturnType<typeof setTimeout>;

/** A timeout changes feedback, but retains the slot until the actual query settles. */
export function createTaskRefresh<T>(options: {
  query: () => Promise<T>;
  publish: (value: T) => void;
  status: (value: TaskRefreshStatus) => void;
  isCurrent: () => boolean;
  errorText: (error: unknown) => string;
  timeoutMs?: number;
  setTimer?: (callback: () => void, milliseconds: number) => Timer;
  clearTimer?: (timer: Timer) => void;
}) {
  let active = false, pending = false, inFlight = false, generation = 0;
  let lastError = "";
  const setTimer = options.setTimer || setTimeout;
  const clearTimer = options.clearTimer || clearTimeout;
  const current = (ticket: number) => active && ticket === generation && options.isCurrent();
  async function run() {
    if (!active || !options.isCurrent()) return;
    if (inFlight) { pending = true; return; }
    inFlight = true;
    pending = false;
    const ticket = generation;
    let timedOut = false;
    options.status({ loading: true, error: lastError });
    const timer = setTimer(() => {
      timedOut = true;
      if (current(ticket)) {
        pending = true;
        lastError = "读取记录超时；已有记录保留，等待当前读取结束后重试。";
        options.status({ loading: false, error: lastError });
      }
    }, options.timeoutMs ?? 10000);
    try {
      const value = await options.query();
      if (!timedOut && current(ticket)) {
        options.publish(value);
        lastError = "";
        options.status({ loading: false, error: "" });
      }
    } catch (error) {
      if (!timedOut && current(ticket)) {
        lastError = options.errorText(error);
        options.status({ loading: false, error: lastError });
      }
    } finally {
      clearTimer(timer);
      inFlight = false;
      if (active && pending && options.isCurrent()) void run();
    }
  }
  return {
    refresh: run,
    activate() { active = true; },
    deactivate() { active = false; pending = false; generation++; },
  };
}
