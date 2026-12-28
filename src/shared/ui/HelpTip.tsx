import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import "./help-tip.css";

type Rect = { left: number; top: number; bottom: number };
type Size = { width: number; height: number };
type Position = { left: number; top: number; width: number; maxHeight: number; side: "above" | "below" };

/** Position against the real trigger, keeping long help inside the current viewport. */
export function helpTipPosition(anchor: Rect, size: Size, viewport: Size): Position {
  const marginX = Math.min(8, Math.max(0, viewport.width / 2));
  const marginY = Math.min(8, Math.max(0, viewport.height / 2));
  const gap = 6;
  const width = Math.min(320, Math.max(0, size.width), Math.max(0, viewport.width - marginX * 2));
  const availableHeight = Math.max(0, viewport.height - marginY * 2);
  const desiredHeight = Math.min(360, Math.max(0, size.height), availableHeight);
  const below = Math.max(0, viewport.height - marginY - anchor.bottom - gap);
  const above = Math.max(0, anchor.top - marginY - gap);
  const side = below >= desiredHeight || below >= above ? "below" : "above";
  const space = side === "below" ? below : above;
  const maxHeight = Math.min(360, space || availableHeight, availableHeight);
  const height = Math.min(desiredHeight, maxHeight);
  const targetTop = side === "below" ? anchor.bottom + gap : anchor.top - gap - height;
  return {
    left: Math.max(marginX, Math.min(anchor.left, viewport.width - marginX - width)),
    top: Math.max(marginY, Math.min(targetTop, viewport.height - marginY - height)),
    width,
    maxHeight,
    side,
  };
}

type Props = { label: string; children: ReactNode; className?: string };

/** Hover/focus previews help; clicking keeps it open until another click or dismissal. */
export default function HelpTip({ label, children, className = "" }: Props) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const [position, setPosition] = useState<Position>();
  const trigger = useRef<HTMLButtonElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const pinned = useRef(false);
  const focused = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const clearTimer = () => { clearTimeout(timer.current); timer.current = undefined; };
  const show = () => { clearTimer(); if (!open) setPosition(undefined); setOpen(true); };
  const close = () => { clearTimer(); pinned.current = false; setOpen(false); };
  const leave = () => {
    clearTimer();
    if (!pinned.current && !focused.current) timer.current = setTimeout(() => setOpen(false), 160);
  };

  useLayoutEffect(() => {
    if (!open || !trigger.current || !content.current) return;
    const update = () => {
      if (!trigger.current || !content.current) return;
      const anchor = trigger.current.getBoundingClientRect();
      if (anchor.bottom <= 0 || anchor.top >= innerHeight || anchor.right <= 0 || anchor.left >= innerWidth) { close(); return; }
      content.current.style.width = `${Math.max(0, Math.min(320, innerWidth - 16))}px`;
      const box = content.current.getBoundingClientRect();
      const next = helpTipPosition(anchor, { width: box.width, height: content.current.scrollHeight + 2 }, { width: innerWidth, height: innerHeight });
      setPosition(current => current && current.left === next.left && current.top === next.top && current.width === next.width && current.maxHeight === next.maxHeight && current.side === next.side ? current : next);
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(content.current);
    observer.observe(trigger.current);
    // Text beside a fixed-size question mark can move its anchor when typography changes.
    if (trigger.current.parentElement) observer.observe(trigger.current.parentElement);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => { observer.disconnect(); window.removeEventListener("resize", update); window.removeEventListener("scroll", update, true); };
  }, [open, children]);

  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!trigger.current?.contains(target) && !content.current?.contains(target)) close();
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close(); }
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape);
    return () => { document.removeEventListener("pointerdown", outside, true); document.removeEventListener("keydown", escape); };
  }, [open]);
  useEffect(() => () => clearTimer(), []);

  return <>
    <button ref={trigger} type="button" className={`help-tip-trigger ${className}`.trim()}
      data-tauri-drag-region="false" aria-label={`${label}说明`} aria-expanded={open}
      aria-controls={open ? id : undefined} aria-describedby={open ? id : undefined}
      onMouseEnter={show} onMouseLeave={leave}
      onFocus={() => { focused.current = true; show(); }} onBlur={() => { focused.current = false; leave(); }}
      onClick={(event) => { event.stopPropagation(); if (pinned.current) close(); else { pinned.current = true; show(); } }}>
      <span aria-hidden="true">?</span>
    </button>
    {open && typeof document !== "undefined" && createPortal(
      <div ref={content} id={id} role="tooltip" className="help-tip-popover" data-side={position?.side}
        style={position ? { left: position.left, top: position.top, width: position.width, maxHeight: position.maxHeight } : { visibility: "hidden" }}
        onMouseEnter={show} onMouseLeave={leave}>
        {children}
      </div>, document.body,
    )}
  </>;
}
