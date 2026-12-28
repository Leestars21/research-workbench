import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { call, errorText, type Row } from "../../shared/api";
import { latestOnly } from "../../shared/contracts";
import {
  forgetInference,
  observeAgent,
  type AgentObservation,
} from "./diagnostics-report";

/** Events of the agent runtime after which its connection state may have changed. */
export const agentStateEvents = [
  "status",
  "authState",
  "loginCompleted",
  "loginCancelled",
];

let watching = false;
/**
 * From the first call on, for the rest of the session: whenever the agent connects or
 * disconnects (`status` events), the remembered inference test is dropped. It runs whether
 * or not the diagnostics page is open, so that an answer given by an earlier connection is
 * never shown as proof for a later one.
 */
export function watchAgentConnection(): void {
  if (watching) return;
  watching = true;
  listen<Row>("agent-event", ({ payload }) => {
    if (payload?.kind === "status") forgetInference();
  }).catch(() => {
    watching = false;
  });
}

/**
 * The agent connection as the desktop shell reports it, kept current while `active`:
 * connecting or signing in from the agent panel must not leave an older state on screen.
 * `undefined` until the first answer.
 */
export function useAgentObservation(
  active: boolean,
): AgentObservation | undefined {
  const [observed, setObserved] = useState<AgentObservation>();
  const guard = useRef(latestOnly());
  useEffect(() => {
    if (!active) return;
    const tickets = guard.current;
    const refresh = () => {
      const ticket = tickets.next();
      call("agent.state")
        .then((state: Row) => {
          if (tickets.isCurrent(ticket)) setObserved(observeAgent(state));
        })
        .catch((e) => {
          if (tickets.isCurrent(ticket))
            setObserved(observeAgent(undefined, errorText(e)));
        });
    };
    refresh();
    let stop: (() => void) | undefined;
    let cancelled = false;
    listen<Row>("agent-event", ({ payload }) => {
      if (agentStateEvents.includes(String(payload?.kind))) refresh();
    })
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      stop?.();
      tickets.cancel();
    };
  }, [active]);
  return observed;
}
