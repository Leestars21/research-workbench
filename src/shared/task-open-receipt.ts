export type TaskOpenTarget = {
  workspaceId: string;
  requestId: number;
  runId?: string;
  paperId?: string;
  summaryId?: string;
};

export function matchesTaskPresentation(target: TaskOpenTarget, actual: TaskOpenTarget) {
  return ["workspaceId", "requestId", "runId", "paperId", "summaryId"].every(key =>
    actual?.[key as keyof TaskOpenTarget] === target[key as keyof TaskOpenTarget]);
}

/** Navigation acceptance alone does not establish that the requested content was shown. */
export function waitForTaskPresentation({ target, eventName, navigate, isCurrent,
  events = window, timeoutMs = 10000,
}: {
  target: TaskOpenTarget;
  eventName: string;
  navigate: () => Promise<boolean>;
  isCurrent: () => boolean;
  events?: EventTarget;
  timeoutMs?: number;
}): Promise<boolean> {
  return new Promise(resolve => {
    let settled = false, navigationAccepted = false;
    let presented: boolean | undefined;
    const finish = (shown: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      events.removeEventListener(eventName, opened);
      events.removeEventListener("rwb-feedback-workspace-changed", workspaceChanged);
      resolve(shown);
    };
    const opened = (event: Event) => {
      const actual = (event as CustomEvent).detail;
      if (!matchesTaskPresentation(target, actual)) return;
      presented = isCurrent() && !actual.error;
      if (!presented || navigationAccepted) finish(presented);
    };
    const workspaceChanged = () => { if (!isCurrent()) finish(false); };
    const timer = setTimeout(() => finish(false), timeoutMs);
    events.addEventListener(eventName, opened);
    events.addEventListener("rwb-feedback-workspace-changed", workspaceChanged);
    void Promise.resolve().then(navigate).then(accepted => {
      if (!accepted || !isCurrent()) { finish(false); return; }
      navigationAccepted = true;
      if (presented !== undefined) finish(presented);
    }).catch(() => finish(false));
  });
}
