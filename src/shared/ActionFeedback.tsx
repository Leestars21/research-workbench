import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { getWorkspaceIdentity } from "./api";
import { feedbackKind, feedbackOrigin, feedbackOriginVisible, feedbackPosition, feedbackSourceKey, shortSuccess, type FeedbackKind, type FeedbackOrigin } from "./feedback-origin";
import { feedbackDuration, startFeedbackClock } from "./feedback-lifetime";
import "./action-feedback.css";

const visible = new Map<string, symbol>();
const workspaceFeedback = new Map<string, WorkspaceFeedback>();
const published = new Set<string>();
let workspaceRevision = 0;
const changed = "rwb-workspace-feedback";

export type WorkspaceFeedbackOptions = { id: string; workspaceId?: string; kind?: FeedbackKind; persistent?: boolean; label?: string };
type WorkspaceFeedback = WorkspaceFeedbackOptions & { key: string; message: string; kind: FeedbackKind; revision: number };

/** Publish from the task owner even when its originating page has unmounted. */
export function publishWorkspaceFeedback(message: string, options: WorkspaceFeedbackOptions) {
  if (!message.trim() || !options.id.trim()) return;
  const workspaceId = options.workspaceId ?? getWorkspaceIdentity();
  const key = `${workspaceId || "standalone"}:${options.id}`, kind = options.kind || feedbackKind(message);
  const signature = `${key}:${kind}:${message}`;
  if (published.has(signature)) return key;
  published.add(signature);
  if (published.size > 256) published.delete(published.values().next().value!);
  const revision = ++workspaceRevision;
  workspaceFeedback.set(key, { ...options, workspaceId, key, message, kind, revision, persistent: options.persistent ?? kind === "attention" });
  window.dispatchEvent(new Event(changed));
  return key;
}

function dismissWorkspaceFeedback(key: string, revision: number) {
  if (workspaceFeedback.get(key)?.revision !== revision) return;
  if (workspaceFeedback.delete(key)) window.dispatchEvent(new Event(changed));
}

function stackElement() {
  let stack = document.getElementById("rwb-notification-stack");
  if (!stack) {
    stack = document.createElement("div");
    stack.id = "rwb-notification-stack";
    stack.className = "workbench-notification-stack standalone-notification-stack";
    stack.setAttribute("aria-label", "工作区任务通知");
    document.body.appendChild(stack);
  }
  return stack;
}

function positionStack(stack: HTMLElement) {
  const root = stack.closest("main"), bounds = root?.getBoundingClientRect();
  const originTop = bounds?.top || 0, bottom = Math.min(bounds?.bottom || innerHeight, innerHeight);
  const width = stack.offsetWidth, height = stack.offsetHeight;
  const left = (bounds?.right || innerWidth) - width - 12, right = left + width;
  const controls = [...(root || document.body).querySelectorAll<HTMLElement>("button, input, select, textarea, summary, a[href], [role=button]")]
    .filter(element => !element.closest(".action-feedback") && element.getClientRects().length)
    .map(element => element.getBoundingClientRect()).filter(box => box.width && box.height && box.right > left && box.left < right)
    .sort((a, b) => a.top - b.top);
  let top = originTop + 80;
  for (const box of controls) if (box.bottom > top && box.top < top + height) top = box.bottom + 8;
  if (top + height > bottom - 12) top = originTop + 80;
  const desired = `${Math.max(0, top - originTop)}px`;
  if (stack.style.top !== desired) stack.style.top = desired;
}

/** Keep a visible operation's feedback beside its control; otherwise use the workspace stack. */
export function ActionFeedback({ message, kind = feedbackKind(message), origin, children, onDismiss, notificationId, persistent, label }: {
  message: string; kind?: FeedbackKind; origin?: FeedbackOrigin | null; children?: ReactNode; onDismiss?: () => void; notificationId?: string; persistent?: boolean; label?: string;
}) {
  const instance = useId();
  const bubble = useRef<HTMLDivElement>(null);
  const release = useRef<() => void>(() => {});
  const dismiss = useRef(onDismiss);
  dismiss.current = onDismiss;
  const source = useMemo(() => origin === undefined ? feedbackOrigin() : origin || undefined, [message, origin]);
  const [hidden, setHidden] = useState(false), [claimed, setClaimed] = useState(false);
  const [local, setLocal] = useState(false), [portal, setPortal] = useState<HTMLElement>();
  const [position, setPosition] = useState<{ left: number; top: number }>();
  useLayoutEffect(() => {
    const key = `${notificationId || (source ? feedbackSourceKey(source) : instance)}:${kind}:${message}`;
    const owner = Symbol();
    setHidden(false);
    if (!message || visible.has(key)) { setClaimed(false); return; }
    visible.set(key, owner); setClaimed(true);
    const relinquish = () => { if (visible.get(key) === owner) visible.delete(key); };
    release.current = relinquish;
    return relinquish;
  }, [message, kind, source, instance, notificationId]);
  useLayoutEffect(() => {
    if (!claimed || hidden) return;
    const place = () => {
      const adjacent = feedbackOriginVisible(source);
      setLocal(adjacent);
      setPortal(adjacent ? source!.element.closest<HTMLElement>(".modal, [role=dialog]") || document.body : stackElement());
      if (!adjacent) { setPosition(undefined); return; }
      const size = bubble.current?.getBoundingClientRect();
      if (!size) return;
      const next = feedbackPosition(source!.element.getBoundingClientRect(), size.width, size.height, { width: innerWidth, height: innerHeight });
      setPosition(current => current?.left === next.left && current.top === next.top ? current : next);
    };
    place();
    window.addEventListener("resize", place); window.addEventListener("scroll", place, true);
    const observer = new MutationObserver(place);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden", "style", "class"] });
    return () => { observer.disconnect(); window.removeEventListener("resize", place); window.removeEventListener("scroll", place, true); };
  }, [claimed, hidden, source, message, kind, portal]);
  const duration = feedbackDuration(kind, persistent);
  const close = () => { release.current(); setHidden(true); dismiss.current?.(); };
  useLayoutEffect(() => {
    if (!claimed || hidden || !bubble.current || !duration) return;
    return startFeedbackClock(bubble.current, duration, close);
  }, [claimed, hidden, portal, duration, source, message, kind, notificationId]);
  if (!message || hidden || !claimed || !portal) return null;
  return createPortal(<div ref={bubble} className={`action-feedback action-feedback-${kind} ${local ? "action-feedback-local" : "action-feedback-card"}`} style={local ? { ...position, visibility: position ? "visible" : "hidden" } : undefined} role={kind === "error" ? "alert" : "status"} aria-label={`${label || source?.label || "任务"}反馈`}>
    <span title={message}>{local && kind === "success" ? shortSuccess(message) : message}</span>
    {children}
    <button type="button" className="feedback-dismiss" aria-label="关闭操作反馈" onClick={close}>×</button>
  </div>, portal);
}

export function NotificationStack() {
  const [, refresh] = useState(0);
  const container = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const update = () => {
      for (const [key, item] of workspaceFeedback) {
        if (item.workspaceId !== getWorkspaceIdentity() && feedbackDuration(item.kind, item.persistent)) workspaceFeedback.delete(key);
      }
      refresh(value => value + 1);
    };
    window.addEventListener(changed, update); window.addEventListener("rwb-feedback-workspace-changed", update);
    update();
    return () => { window.removeEventListener(changed, update); window.removeEventListener("rwb-feedback-workspace-changed", update); };
  }, []);
  const workspaceId = getWorkspaceIdentity();
  useLayoutEffect(() => {
    if (!container.current) return;
    const place = () => { if (container.current) positionStack(container.current); };
    place(); window.addEventListener("resize", place); window.addEventListener("scroll", place, true);
    const observer = new MutationObserver(place);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden", "style", "class"] });
    return () => { observer.disconnect(); window.removeEventListener("resize", place); window.removeEventListener("scroll", place, true); };
  }, [workspaceId]);
  return <div ref={container} id="rwb-notification-stack" className="workbench-notification-stack" aria-label="工作区任务通知">
    {[...workspaceFeedback.values()].filter(item => item.workspaceId === workspaceId).map(item => <ActionFeedback key={`${item.key}:${item.revision}`} notificationId={item.key} message={item.message} kind={item.kind} origin={null} label={item.label} persistent={item.persistent} onDismiss={() => dismissWorkspaceFeedback(item.key, item.revision)} />)}
  </div>;
}
