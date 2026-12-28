import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import "./reading-menu.css";

type Props = {
  title: string;
  label?: string;
  className?: string;
  children: ReactNode;
};

/** Low-frequency reading actions, with native disclosure and ordinary tab navigation. */
export default function ReadingMenu({ title, label = "更多", className = "", children }: Props) {
  const menu = useRef<HTMLDetailsElement>(null);
  const trigger = useRef<HTMLElement>(null);

  function position() {
    const element = menu.current;
    const panel = element?.querySelector<HTMLElement>(".reading-menu-panel");
    if (!element?.open || !panel) return;
    const boundary = element.closest<HTMLElement>(".reader") || element.closest<HTMLElement>("main");
    const bounds = boundary?.getBoundingClientRect() || { left: 0, right: window.innerWidth };
    panel.style.left = "";
    panel.style.right = "";
    panel.style.maxWidth = `${Math.max(0, bounds.right - bounds.left - 16)}px`;
    const rect = panel.getBoundingClientRect();
    const left = Math.max(bounds.left + 8, Math.min(rect.left, bounds.right - 8 - rect.width));
    panel.style.left = `${left - element.getBoundingClientRect().left}px`;
    panel.style.right = "auto";
  }

  function close(focus = false) {
    if (!menu.current?.open) return;
    menu.current.open = false;
    if (focus) trigger.current?.focus({ preventScroll: true });
  }

  useEffect(() => {
    const outside = (event: Event) => {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) close();
    };
    const escape = (event: globalThis.KeyboardEvent) => {
      // Reader controls preserve the native text selection on pointer-down, so a menu
      // opened with the mouse may not own keyboard focus yet.
      if (event.key !== "Escape" || event.defaultPrevented || !menu.current?.open) return;
      event.preventDefault();
      event.stopPropagation();
      close(true);
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside);
    document.addEventListener("keydown", escape, true);
    window.addEventListener("resize", position);
    const boundary = menu.current?.closest(".reader") || menu.current?.closest("main");
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(position);
    if (boundary) observer?.observe(boundary);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside);
      document.removeEventListener("keydown", escape, true);
      window.removeEventListener("resize", position);
      observer?.disconnect();
    };
  }, []);

  function navigate(event: KeyboardEvent<HTMLDetailsElement>) {
    const element = menu.current;
    if (!element) return;
    if (event.key === "Escape" && element.open) {
      event.preventDefault();
      event.stopPropagation();
      close(true);
      return;
    }
    if (!event.target || !(event.target instanceof HTMLElement)) return;
    // Selects keep their own arrow-key behaviour; buttons can be traversed as a menu.
    if (!event.target.matches("summary, button, a")) return;
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const items = Array.from(element.querySelectorAll<HTMLElement>(
      ".reading-menu-panel button:not(:disabled), .reading-menu-panel select:not(:disabled), .reading-menu-panel a[href]",
    ));
    if (!items.length) return;
    event.preventDefault();
    event.stopPropagation();
    element.open = true;
    const index = items.indexOf(event.target);
    let next = (index + 1) % items.length;
    if (event.key === "Home") next = 0;
    if (event.key === "End") next = items.length - 1;
    if (event.key === "ArrowUp") next = index <= 0 ? items.length - 1 : index - 1;
    items[next].focus({ preventScroll: true });
  }

  return (
    <details className={`reading-menu ${className}`.trim()} ref={menu} onKeyDown={navigate} onToggle={position}>
      <summary ref={trigger} aria-label={title} title={title}>
        {label}<span aria-hidden="true">▾</span>
      </summary>
      <div className="reading-menu-panel" role="group" aria-label={title}
        onClick={(event) => {
          if ((event.target as HTMLElement).closest("button:not(:disabled)")) close(true);
        }}>
        {children}
      </div>
    </details>
  );
}
