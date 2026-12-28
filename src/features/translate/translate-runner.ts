// One translation at a time for one window. Starting a new request, or cancelling, makes
// every earlier request stale: its answer is never handed to the view, and Core is told to
// stop it. `call` is injected so the behaviour can be tested without a desktop.
import type { Row } from "../../shared/api.ts";
import { latestOnly } from "../../shared/contracts.ts";
import type { GenerationConfig, SourceSnapshot } from "../../shared/contracts.ts";
import {
  describeFailure,
  failureFromError,
  resultView,
  type ResultView,
  type TranslationFailure,
} from "./translate-state.ts";

export type CoreCall = (op: string, args?: Row) => Promise<any>;

export type TranslationRequest = {
  text: string;
  /** A service chosen for this request; otherwise Core uses the default from the settings. */
  provider?: string;
  /** Ask the service again instead of using a cached translation. */
  force?: boolean;
  sourceSnapshot?: SourceSnapshot;
  generation?: GenerationConfig;
  configurationSource?: string;
};
export type TranslationOutcome =
  /** `translate.run` finished: `status` is `completed` or `partial`. */
  | { kind: "success"; result: Row }
  | { kind: "failed"; failure: TranslationFailure }
  /** Core stopped the request although this window still waited for it. */
  | { kind: "cancelled" }
  /** A newer request or a cancellation replaced this one. Never show it. */
  | { kind: "stale" };

/** What the translation window shows: waiting for the user, asking, an answer or a failure. */
export type WindowState =
  | { phase: "idle" }
  | { phase: "loading"; provider: string }
  | { phase: "done"; view: ResultView }
  | { phase: "failed"; failure: TranslationFailure };

/** Shown when a request was stopped, by the user or by Core. */
export const CANCELLED_FEEDBACK = "已取消";

/**
 * What the window shows once its request has ended, and the line of feedback next to its
 * buttons. `undefined` for a stale outcome: the window has moved on and stays as it is.
 * A cancelled request ends as cancelled, not as a failure and never with a translation.
 * An answer that holds neither a translation nor a dictionary entry is a failure: showing
 * it as a result would be an empty window.
 */
export function windowAfter(
  outcome: TranslationOutcome,
): { state: WindowState; feedback: string } | undefined {
  if (outcome.kind === "stale") return undefined;
  if (outcome.kind === "cancelled")
    return { state: { phase: "idle" }, feedback: CANCELLED_FEEDBACK };
  if (outcome.kind === "failed")
    return {
      state: { phase: "failed", failure: outcome.failure },
      feedback: "",
    };
  const view = resultView(outcome.result);
  if (!view.translated && !view.dictionary)
    return {
      state: {
        phase: "failed",
        failure: describeFailure({
          category: "unknown",
          message: "核心服务没有返回译文。",
          provider: outcome.result.provider,
          warnings: outcome.result.warnings,
        }),
      },
      feedback: "",
    };
  return { state: { phase: "done", view }, feedback: "" };
}

let sequence = 0;
function requestId() {
  sequence += 1;
  return `translate-${Date.now().toString(36)}-${sequence}-${Math.random().toString(36).slice(2, 8)}`;
}

export function createTranslationRunner(call: CoreCall) {
  const guard = latestOnly();
  let pending: { id: string; settled: boolean } | undefined;

  /** Invalidates the request in flight, if any, and asks Core to stop it. */
  function cancel() {
    guard.cancel();
    const request = pending;
    pending = undefined;
    // A request that already returned has nothing to stop; a late mark would only linger.
    if (request && !request.settled)
      void call("request.cancel", { requestId: request.id }).catch(() => {});
  }

  async function run(request: TranslationRequest): Promise<TranslationOutcome> {
    cancel();
    const ticket = guard.next();
    const current = { id: requestId(), settled: false };
    pending = current;
    const args: Row = {
      text: request.text,
      requestId: current.id,
      failureDetail: true,
    };
    if (request.provider) args.provider = request.provider;
    if (request.force) args.force = true;
    if (request.sourceSnapshot) args.sourceSnapshot = structuredClone(request.sourceSnapshot);
    if (request.generation) Object.assign(args, request.generation);
    if (request.configurationSource) args.configurationSource = request.configurationSource;
    let outcome: TranslationOutcome;
    try {
      const result: Row = (await call("translate.run", args)) || {};
      if (result.status === "cancelled") outcome = { kind: "cancelled" };
      else if (result.status === "failed")
        outcome = { kind: "failed", failure: describeFailure(result) };
      else outcome = { kind: "success", result };
    } catch (error) {
      outcome = { kind: "failed", failure: failureFromError(error) };
    } finally {
      current.settled = true;
    }
    if (!guard.isCurrent(ticket)) return { kind: "stale" };
    pending = undefined;
    return outcome;
  }

  return {
    run,
    cancel,
    /** True while a request that may still be shown is in flight. */
    get busy() {
      return Boolean(pending && !pending.settled);
    },
  };
}
export type TranslationRunner = ReturnType<typeof createTranslationRunner>;
