import type { FeedbackKind } from "./feedback-origin";

export function feedbackDuration(kind: FeedbackKind, persistent = false) {
  return kind === "error" || persistent ? 0 : 5000;
}

/** Each mounted receipt owns one clock. Hover and keyboard focus can overlap. */
export function startFeedbackClock(element: HTMLElement, duration: number, close: () => void) {
  let remaining = duration, started = 0, generation = 0;
  let timer: number | undefined;
  let hover = element.matches(":hover"), focus = element.matches(":focus-within");
  function stop() {
    ++generation;
    if (timer === undefined) return;
    window.clearTimeout(timer);
    timer = undefined;
    remaining = Math.max(0, remaining - (performance.now() - started));
  }
  function sync() {
    if (hover || focus) return stop();
    if (!duration || timer !== undefined) return;
    started = performance.now();
    const ticket = ++generation;
    timer = window.setTimeout(() => {
      if (ticket === generation) close();
    }, remaining);
  }
  function enter() { hover = true; sync(); }
  function leave() { hover = false; sync(); }
  function focusIn() { focus = true; sync(); }
  function focusOut(event: FocusEvent) {
    if (event.relatedTarget instanceof Node && element.contains(event.relatedTarget)) return;
    focus = false; sync();
  }
  element.addEventListener("mouseenter", enter);
  element.addEventListener("mouseleave", leave);
  element.addEventListener("focusin", focusIn);
  element.addEventListener("focusout", focusOut);
  sync();
  return () => {
    stop();
    element.removeEventListener("mouseenter", enter);
    element.removeEventListener("mouseleave", leave);
    element.removeEventListener("focusin", focusIn);
    element.removeEventListener("focusout", focusOut);
  };
}
