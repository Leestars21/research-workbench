export type FeedbackKind = "success" | "attention" | "error";
export type FeedbackOrigin = { element: HTMLElement; label: string; id?: string };
let action: FeedbackOrigin | undefined;
let actionSequence = 0;
const elementIds = new WeakMap<HTMLElement, number>();
let elementSequence = 0;

export function installFeedbackCapture() {
  const capture = (event: Event) => {
    const element = (event.target as HTMLElement)?.closest<HTMLElement>("button, [role=button], input[type=submit]");
    if (!element || element.classList.contains("feedback-dismiss")) { action = undefined; return; }
    const captured = { element, label: element.getAttribute("aria-label") || element.textContent?.trim() || "当前操作", id: `action-${++actionSequence}` };
    action = captured;
    // React's bubbling handler must still see this capture in the same browser event turn.
    window.setTimeout(() => { if (action === captured) action = undefined; }, 0);
  };
  document.addEventListener("click", capture, true);
  return () => document.removeEventListener("click", capture, true);
}
export function captureFeedbackOrigin(): FeedbackOrigin | undefined {
  return action;
}
export function feedbackOrigin(): FeedbackOrigin | undefined {
  return captureFeedbackOrigin();
}
export function feedbackSourceKey(origin?: FeedbackOrigin) {
  if (!origin) return "workspace";
  if (origin.id) return origin.id;
  if (!elementIds.has(origin.element)) elementIds.set(origin.element, ++elementSequence);
  return `element-${elementIds.get(origin.element)}`;
}
export function feedbackOriginVisible(origin?: FeedbackOrigin) {
  if (!origin?.element.isConnected || !origin.element.getClientRects().length) return false;
  const box = origin.element.getBoundingClientRect(), style = getComputedStyle(origin.element);
  return style.visibility !== "hidden" && style.visibility !== "collapse" && box.width > 0 && box.height > 0 && box.right > 0 && box.left < innerWidth && box.bottom > 0 && box.top < innerHeight;
}
export function feedbackKind(message: string): FeedbackKind {
  if (/失败|错误|未完成|无法|不可用|error|timeout|denied|failed|invalid/i.test(message)) return "error";
  if (/请|需要|待|尚未|未保存|不足|只能|确认|正在/.test(message)) return "attention";
  return /已|成功|完成/.test(message) ? "success" : "attention";
}
export function shortSuccess(message: string) {
  return /保存/.test(message) ? "✓ 已保存" : /刷新|更新/.test(message) ? "✓ 已更新" : "✓ 已完成";
}
export function feedbackPosition(anchor: { left: number; top: number; right: number; bottom: number }, width: number, height: number, viewport: { width: number; height: number }) {
  const leftOfButton = anchor.left - width - 8;
  return {
    left: Math.max(8, Math.min(viewport.width - width - 8, leftOfButton >= 8 ? leftOfButton : anchor.left)),
    top: Math.max(8, Math.min(viewport.height - height - 8, leftOfButton >= 8 ? anchor.top : anchor.bottom + 8)),
  };
}
